import * as Bindings from "../../bindings";
import * as Core from "../fake-core";
import { coreError } from "../fake-core";
import * as shared from "./shared";

export function agentsHandlers(fake: Core.FakeCore): Core.Handlers {
  const newId = (prefix: string) => shared.nextId(fake, prefix);
  type Version = Core.HandlerState["skills"] extends Map<string, (infer V)[]> ? V : never;
  const versions = (ag: Bindings.AgentView): Version[] => {
    const state = fake.handlerState.skills;
    if (!state.has(ag.id)) state.set(ag.id, [{ rev: 1, kind: "built_in", body: shared.defaultSkill(ag), created_at: shared.now() }]);
    return state.get(ag.id)!;
  };
  const meta = (v: Version, i: number, all: Version[]): Bindings.AgentSkillVersion => ({ rev: v.rev, kind: v.kind, created_at: v.created_at, current: i === all.length - 1 });
  const skill = (id: string, change_id: string | null): Bindings.AgentSkill => {
    const ag = shared.agent(fake.world, id);
    const v = versions(ag).at(-1)!;
    return { agent_id: ag.id, rev: v.rev, body_md: v.body, is_default: v.kind === "built_in", missing: fake.handlerState.missingSkills.has(ag.id), change_id };
  };
  // A new version is the current skill; writing the file also brings a missing one back.
  const addVersion = (ag: Bindings.AgentView, kind: Version["kind"], body: string, summary: string) => {
    const all = versions(ag);
    all.push({ rev: all.at(-1)!.rev + 1, kind, body, created_at: shared.now() });
    fake.handlerState.missingSkills.delete(ag.id);
    return skill(ag.id, shared.logChange(fake, fake.world, { entity: { kind: "agent", id: ag.id, label: ag.name }, summary }));
  };
  const shareError = () => coreError("invalid_input", "shares add up to more than 100 %", { type: "validation", field: "budget_share", rule: "out_of_range" });
  // As the core's read model: one council row per call type, with the agents that run on it.
  const view = (world: Core.FakeCore["world"]): Bindings.AgentsView => {
    const { copilot } = world.settings;
    world.agents.agents.forEach((ag) => shared.settleAgent(world, ag));
    world.agents.council = world.call_types.call_types.map((t) => {
      const row = world.agents.council.find((r) => r.call_type === t.id);
      const agents = world.agents.agents.filter((ag) => ag.enabled && ag.call_types.includes(t.id) && !(ag.reasons ?? [ag.status]).some((r) => r.type === "switched_off" && r.call_type === t.id)).map((ag) => ag.id);
      return { call_type: t.id, live: row?.live ?? copilot.default_council_live, post_call: row?.post_call ?? copilot.default_council_post_call, agents };
    });
    world.agents.budget_total_pct = world.agents.agents.reduce((n, ag) => n + ag.budget_share, 0);
    return world.agents;
  };
  return {
  // ── Agents (draft) ───────────────────────────────────────────────────
  agents_get: (_a, { world }) => view(world),
  agent_create: (a, { world, emit }) => {
    const names = { security_reviewer: "Security reviewer", qa: "QA", customer: "Customer", finance: "Finance", blank: "New agent" } as const;
    const name = a.name?.trim() || names[a.template];
    const base = world.agents.agents[0];
    const ag: Bindings.AgentView = { ...base, runtime: fake.handlerState.newAgentRuntime ?? base.runtime, id: newId("agt"), rev: 1, name, badge: "person.crop.circle", builtin: false, enabled: false, order: world.agents.agents.length + 1, tools: [], call_types: [], budget_share: 0, status: { type: "disabled" }, reasons: [], skill_path: `skills/roles/${name.toLowerCase().replace(/\W+/g, "-")}/SKILL.md`, stats: { cards_7d: 0, useful_share: null } };
    shared.settleAgent(world, ag);
    world.agents.agents.push(ag);
    emit("entity:changed", { type: "agent", agent: ag });
    return { agent: ag, change_id: shared.logChange(fake, world, { entity: { kind: "agent", id: ag.id, label: ag.name }, summary: `Added agent ${ag.name}` }) };
  },
  agent_update: (a, { world, emit }) => {
    const ag = shared.agent(world, a.agent_id);
    shared.checkRev(ag.rev, a.rev);
    if (a.patch.runtime) {
      const rt = world.agents.runtimes.find((r) => r.runtime === a.patch.runtime);
      if (!rt?.available) throw coreError("runtime_unavailable", "runtime", { type: "runtime", runtime: a.patch.runtime, reason: rt?.reason ?? "no_key", fix: null });
    }
    const before = ag.runtime;
    const share = a.patch.budget_share;
    if (share != null && world.agents.agents.reduce((n, x) => n + (x === ag ? share : x.budget_share), 0) > 100) throw shareError();
    Object.assign(ag, Object.fromEntries(Object.entries(a.patch).filter(([, v]) => v != null)));
    // Ticking a self-switched-off call type again is Turn On, for each switched-off call type it names.
    const turnedOn = (r: Bindings.AgentStatus) => r.type === "switched_off" && !!a.patch.call_types?.includes(r.call_type);
    if (turnedOn(ag.status)) ag.status = { type: "ok" };
    ag.reasons = (ag.reasons ?? []).filter((r) => !turnedOn(r));
    ag.rev += 1;
    // Disabled wins over every other state; switched on, the state is derived again. A runtime that
    // is available takes the agent off pause (the one-click fix); Undo brings both back.
    if (a.patch.runtime || a.patch.enabled) shared.refreshAgents(world);
    else shared.settleAgent(world, ag);
    emit("entity:changed", { type: "agent", agent: ag });
    const runtime = a.patch.runtime ? { field: "runtime", before, after: ag.runtime } : {};
    return { agent: ag, change_id: shared.logChange(fake, world, { entity: { kind: "agent", id: ag.id, label: ag.name }, summary: `Changed ${ag.name}`, ...runtime }) };
  },
  agents_reorder: (a, { world }) => {
    const ids = new Set(world.agents.agents.map((x) => x.id));
    if (a.order.length !== ids.size || !a.order.every((id) => ids.has(id))) throw coreError("invalid_input", "order must list every agent once", { type: "validation", field: "order", rule: "invalid_format" });
    a.order.forEach((id, i) => (shared.agent(world, id).order = i + 1));
    world.agents.agents.sort((x, y) => x.order - y.order);
    return view(world);
  },
  agent_remove: (a, { world, emit }) => {
    const ag = shared.agent(world, a.agent_id);
    if (ag.builtin) throw coreError("invalid_input", "built-in agents can be disabled, not removed", { type: "validation", field: "agent_id", rule: "invalid_format" });
    world.agents.agents = world.agents.agents.filter((x) => x !== ag);
    emit("entity:changed", { type: "removed", kind: "agent", id: ag.id });
    return { deleted: 1 };
  },
  agent_skill_get: (a) => skill(a.agent_id, null),
  agent_skill_save: (a, { world }) => {
    const ag = shared.agent(world, a.agent_id);
    shared.checkRev(versions(ag).at(-1)!.rev, a.rev);
    if (!a.body_md.trim()) throw coreError("invalid_input", "skill", { type: "validation", field: "body_md", rule: "required" });
    return addVersion(ag, "user_edit", a.body_md, `Edited the ${ag.name} skill`);
  },
  agent_skill_reset: (a, { world }) => {
    const ag = shared.agent(world, a.agent_id);
    return addVersion(ag, "built_in", shared.defaultSkill(ag), `${ag.name} skill reset to built-in`);
  },
  agent_skill_versions: (a, { world }) => {
    const ag = shared.agent(world, a.agent_id);
    return { agent_id: ag.id, versions: versions(ag).map(meta).reverse() };
  },
  agent_skill_version_get: (a, { world }) => {
    const all = versions(shared.agent(world, a.agent_id));
    const at = all.findIndex((x) => x.rev === a.rev);
    if (at < 0) throw coreError("not_found", "skill version");
    return { version: meta(all[at], at, all), body_md: all[at].body };
  },
  // The fake has no file panel: Choose File… always picks the same file.
  agent_skill_import: (a, { world }) => {
    const ag = shared.agent(world, a.agent_id);
    return addVersion(ag, "imported", `---\nname: ${ag.name}\n---\n\nImported skill for the ${ag.name}.\n`, `Imported a skill for ${ag.name}`);
  },
  agent_switched_off_ack: (a, { world, emit }) => {
    const ag = shared.agent(world, a.agent_id);
    shared.settleAgent(world, ag);
    const off = ag.reasons!.find((r) => r.type === "switched_off" && r.call_type === a.call_type);
    if (off?.type !== "switched_off") throw coreError("not_found", "the agent is not switched off for this call type");
    if (!off.acknowledged) {
      ag.reasons = ag.reasons!.map((r) => (r === off ? { ...off, acknowledged: true } : r));
      ag.status = ag.reasons[0]!;
      emit("entity:changed", { type: "agent", agent: ag });
    }
    return ag;
  },
  agents_set_shares: (a, { world, emit }) => {
    const ids = a.shares.map((x) => x.agent_id);
    // The core's rules: an empty set is `required`, an agent named twice `duplicate`.
    if (!ids.length || new Set(ids).size !== ids.length) throw coreError("invalid_input", "shares", { type: "validation", field: "shares", rule: ids.length ? "duplicate" : "required" });
    const rows = a.shares.map((x) => ({ ...x, ag: shared.agent(world, x.agent_id) }));
    rows.forEach((r) => shared.checkRev(r.ag.rev, r.rev));
    const total = world.agents.agents.reduce((n, ag) => n + (rows.find((r) => r.ag === ag)?.budget_share ?? ag.budget_share), 0);
    if (total > 100) throw shareError();
    const batch_id = newId("bat");
    rows.forEach((r) => {
      shared.logChange(fake, world, { entity: { kind: "agent", id: r.ag.id, label: r.ag.name }, summary: `Changed ${r.ag.name}'s budget share`, batch_id, field: "budget_share", before: String(r.ag.budget_share), after: String(r.budget_share) });
      Object.assign(r.ag, { budget_share: r.budget_share, rev: r.ag.rev + 1 });
      emit("entity:changed", { type: "agent", agent: r.ag });
    });
    return { agents: view(world), batch_id };
  },
  role_review_rate: (a, { world, emit }) => {
    for (const out of world.outputs) {
      for (const section of out.sections) {
        const review = section.reviews.find((r) => r.summary_id === a.summary_id);
        if (!review) continue;
        review.rating = a.rating ?? null;
        emit("entity:changed", { type: "section", call_id: out.call_id, section });
        return review;
      }
    }
    throw coreError("not_found", "no such role review");
  },
  council_set_mode: (a, { world }) => {
    if (!world.call_types.call_types.some((t) => t.id === a.call_type)) throw coreError("invalid_input", "unknown call type", { type: "validation", field: "call_type", rule: "invalid_format" });
    const row = world.agents.council.find((r) => r.call_type === a.call_type);
    if (row) Object.assign(row, { live: a.live, post_call: a.post_call });
    else world.agents.council.push({ call_type: a.call_type, live: a.live, post_call: a.post_call, agents: [] });
    return view(world);
  },

  };
}
