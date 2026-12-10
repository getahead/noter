// core-agents on the real core (G-7): `agents_get` is readable from Main, Settings and First run,
// every mutation is Main only, errors are typed, and the nine agent commands plus skill versions,
// import, the switched-off ack and the budget shares keep their canonical shapes. The world
// fixture's agents live in the core's registry, so the file runs on NOTER_CORE=stdio only.
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { AgentMutation, AgentSharesMutation, AgentSkill, AgentSkillVersionBody, AgentSkillVersions, AgentsView, DeleteResult, WindowLabel } from "../../src/core/bindings";
import { isFake } from "../support/core";
import { StdioCore } from "../support/stdio-transport";

describe.skipIf(isFake)("agents on the real core (core-agents)", () => {
  let core: StdioCore;
  const call = <T>(window: WindowLabel, cmd: string, args: unknown = {}) => core.invoke(window, cmd as never, args as never) as Promise<T>;
  const get = () => call<AgentsView>("main", "agents_get");
  beforeEach(() => {
    core = new StdioCore({ command: `${process.env.NOTER_CORE_CMD}` });
  });
  afterEach(() => core.close());

  it("agents_get answers Main, Settings and First run alike and refuses the call screen", async () => {
    const main = await get();
    expect(main.agents.length).toBeGreaterThan(0);
    expect(main.agents[0]).toMatchObject({ builtin: true, rev: expect.any(Number), skill_path: expect.stringContaining("SKILL.md"), stats: { cards_7d: 0 }, status: { type: "ok" } });
    expect(main.council.length).toBeGreaterThan(0);
    expect(main.budget_total_pct).toBe(main.agents.reduce((n, a) => n + a.budget_share, 0));
    expect(main).toHaveProperty("runtimes");
    expect(main).toHaveProperty("live_call");
    expect(await call("settings", "agents_get")).toEqual(main);
    expect(await call("first-run", "agents_get")).toEqual(main);
    await expect(call("call-screen", "agents_get")).rejects.toMatchObject({ code: "window_not_allowed" });
  });

  // #1424: `reasons` lists every current reason beside the single `status`, which is its first.
  // The core answers an empty list until #1537 fills it; from then on every agent's status is
  // `reasons[0]`, or ok when the list is empty.
  it("reasons sit beside the status, and the status is the first of them", async () => {
    for (const a of (await get()).agents) {
      expect(Array.isArray(a.reasons)).toBe(true);
      if (a.reasons?.length) expect(a.status).toEqual(a.reasons[0]);
      if (a.status.type === "ok") expect(a.reasons).toEqual([]);
    }
  });

  it("every mutation is Main only", async () => {
    const [first] = (await get()).agents;
    const id = first.id;
    const calls: [string, unknown][] = [
      ["agent_create", { template: "qa" }],
      ["agent_update", { agent_id: id, rev: first.rev, patch: {} }],
      ["agents_reorder", { order: [id] }],
      ["agents_set_shares", { shares: [] }],
      ["agent_remove", { agent_id: id }],
      ["agent_skill_save", { agent_id: id, rev: 1, body_md: "x" }],
      ["agent_skill_reset", { agent_id: id }],
      ["agent_skill_import", { agent_id: id }],
      ["agent_switched_off_ack", { agent_id: id, call_type: "planning" }],
      ["council_set_mode", { call_type: "planning", live: "off", post_call: "off" }],
    ];
    for (const window of ["settings", "first-run", "call-screen"] as const)
      for (const [cmd, args] of calls) await expect(call(window, cmd, args), `${cmd} from ${window}`).rejects.toMatchObject({ code: "window_not_allowed" });
    expect(await get()).toEqual(await get());
  });

  it("agent_create adds a disabled agent that agent_remove deletes, built-in agents stay", async () => {
    const before = await get();
    const made = await call<AgentMutation>("main", "agent_create", { template: "qa", name: "Release QA" });
    expect(made.agent).toMatchObject({ name: "Release QA", builtin: false, enabled: false, budget_share: 0, rev: 1, status: { type: "disabled" } });
    expect(made.change_id).toMatch(/^chg_/);
    expect((await get()).agents.map((a) => a.id)).toContain(made.agent.id);
    await expect(call("main", "agent_remove", { agent_id: before.agents[0].id })).rejects.toMatchObject({ code: "invalid_input" });
    expect(await call<DeleteResult>("main", "agent_remove", { agent_id: made.agent.id })).toEqual({ deleted: 1 });
    expect((await get()).agents.map((a) => a.id)).toEqual(before.agents.map((a) => a.id));
  });

  it("agent_update bumps the rev, a stale rev is a conflict and a missing agent not_found", async () => {
    const [first] = (await get()).agents;
    const updated = await call<AgentMutation>("main", "agent_update", { agent_id: first.id, rev: first.rev, patch: { name: "Renamed PM" } });
    expect(updated.agent).toMatchObject({ name: "Renamed PM", rev: first.rev + 1 });
    await expect(call("main", "agent_update", { agent_id: first.id, rev: first.rev, patch: { name: "Late" } })).rejects.toMatchObject({ code: "conflict", detail: { type: "conflict", current_rev: first.rev + 1 } });
    await expect(call("main", "agent_update", { agent_id: "agt_nope", rev: 1, patch: {} })).rejects.toMatchObject({ code: "not_found" });
    await expect(call("main", "agent_update", { agent_id: first.id, rev: first.rev + 1, patch: { budget_share: 101 } })).rejects.toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "budget_share", rule: "out_of_range" } });
  });

  it("agents_reorder takes every agent once and agents_set_shares is all or nothing", async () => {
    const before = await get();
    await expect(call("main", "agents_reorder", { order: [before.agents[0].id] })).rejects.toMatchObject({ code: "invalid_input", detail: { field: "order" } });
    const reversed = await call<AgentsView>("main", "agents_reorder", { order: before.agents.map((a) => a.id).reverse() });
    expect(reversed.agents.map((a) => a.id)).toEqual(before.agents.map((a) => a.id).reverse());
    const [a, b] = reversed.agents;
    const bad = [{ agent_id: a.id, rev: a.rev, budget_share: 10 }, { agent_id: b.id, rev: b.rev, budget_share: 101 }];
    await expect(call("main", "agents_set_shares", { shares: bad })).rejects.toMatchObject({ code: "invalid_input", detail: { field: "budget_share" } });
    expect((await get()).agents.map((x) => x.budget_share)).toEqual(reversed.agents.map((x) => x.budget_share));
    const ok = await call<AgentSharesMutation>("main", "agents_set_shares", { shares: [{ agent_id: a.id, rev: a.rev, budget_share: a.budget_share - 5 }, { agent_id: b.id, rev: b.rev, budget_share: b.budget_share + 5 }] });
    expect(ok.batch_id).toMatch(/^bat/);
    expect(ok.agents.budget_total_pct).toBe(reversed.budget_total_pct);
  });

  it("the skill is saved, versioned, reset and imported through the core", async () => {
    const [first] = (await get()).agents;
    const skill = await call<AgentSkill>("main", "agent_skill_get", { agent_id: first.id });
    expect(skill).toMatchObject({ agent_id: first.id, is_default: true, missing: false, change_id: null });
    const saved = await call<AgentSkill>("main", "agent_skill_save", { agent_id: first.id, rev: skill.rev, body_md: "Be brief." });
    expect(saved).toMatchObject({ body_md: "Be brief.", is_default: false, rev: skill.rev + 1 });
    expect(saved.change_id).toMatch(/^chg_/);
    const versions = await call<AgentSkillVersions>("main", "agent_skill_versions", { agent_id: first.id });
    expect(versions.versions.map((v) => [v.rev, v.kind, v.current])).toEqual([[skill.rev + 1, "user_edit", true], [skill.rev, "built_in", false]]);
    const old = await call<AgentSkillVersionBody>("main", "agent_skill_version_get", { agent_id: first.id, rev: skill.rev });
    expect(old.body_md).toBe(skill.body_md);
    await expect(call("main", "agent_skill_version_get", { agent_id: first.id, rev: 99 })).rejects.toMatchObject({ code: "not_found" });
    const reset = await call<AgentSkill>("main", "agent_skill_reset", { agent_id: first.id });
    expect(reset).toMatchObject({ body_md: skill.body_md, is_default: true });
    expect(reset.change_id).toMatch(/^chg_/);
    // No open panel is scripted here: closing it is `cancelled`, and the skill stays.
    await expect(call("main", "agent_skill_import", { agent_id: first.id })).rejects.toMatchObject({ code: "cancelled" });
    expect((await call<AgentSkill>("main", "agent_skill_get", { agent_id: first.id })).body_md).toBe(skill.body_md);
  });

  it("council_set_mode changes one call type's row, an unknown call type is invalid and the ack needs a switch-off", async () => {
    const before = await get();
    const row = before.council[0];
    const next = row.live === "off" ? "fused" : "off";
    const view = await call<AgentsView>("main", "council_set_mode", { call_type: row.call_type, live: next, post_call: row.post_call });
    expect(view.council.find((r) => r.call_type === row.call_type)).toMatchObject({ live: next, post_call: row.post_call });
    expect(view.council.filter((r) => r.call_type !== row.call_type)).toEqual(before.council.filter((r) => r.call_type !== row.call_type));
    await expect(call("main", "council_set_mode", { call_type: "nope", live: "off", post_call: "off" })).rejects.toMatchObject({ code: "invalid_input", detail: { field: "call_type" } });
    await expect(call("main", "agent_switched_off_ack", { agent_id: before.agents[0].id, call_type: row.call_type })).rejects.toMatchObject({ code: "not_found" });
  });
});
