// M4 — Agents: add an agent and tune the council (DESIGN.md › Agents, docs/features/core/core-agents.md
// › Acceptance criteria, docs/TEST-PLAN.md › M4). One test per story path, at the contract, so each
// passes against the real core (`NOTER_CORE=stdio`). What the Agents page draws is m4-agents-ui.spec.ts;
// the copilot's use of the council during a call (cards per agent) is m4-copilot-loop.spec.ts.
import { writeFileSync } from "node:fs";
import type { AgentsView, AgentView, CallTypeId } from "../../src/core/bindings";
import { ok, refused, until } from "../support/results";
import * as W from "../support/world-presets";
import type { Scenario } from "../support/scenario";
import { expect, given, test } from "./support/fixtures";

const BOB = { email: "bob@example.com", plan: "Plus" }; // the signed-in ChatGPT account

const view = (s: Scenario) => s.core("main").agentsGet({}).then(ok);
const agent = (v: AgentsView, id: string): AgentView => v.agents.find((a) => a.id === id)!;
const total = (v: AgentsView) => v.agents.reduce((n, a) => n + a.budget_share, 0);
const shares = (v: AgentsView) => Object.fromEntries(v.agents.map((a) => [a.id, a.budget_share]));
const row = (v: AgentsView, type: CallTypeId) => v.council.find((r) => r.call_type === type)!;
/** One all-or-nothing save of several agents' budget shares, each at its current revision. */
async function setShares(s: Scenario, wanted: Record<string, number>) {
  const v = await view(s);
  return s.core("main").agentsSetShares({ shares: Object.entries(wanted).map(([id, budget_share]) => ({ agent_id: id, rev: agent(v, id).rev, budget_share })) });
}
/** One edit of an agent at its current revision, as the editor saves a field. */
async function edit(s: Scenario, id: string, patch: Parameters<ReturnType<Scenario["core"]>["agentUpdate"]>[0]["patch"]) {
  const current = agent(await view(s), id);
  return s.core("main").agentUpdate({ agent_id: id, rev: current.rev, patch });
}

test.describe("cpt-noter-seq-agents-add-agent", () => {
  test("happy path: Add Agent › Security Reviewer, Runs on Incident, Budget share 10, switched on — it joins the incident council", async ({ scenario }) => {
    const changed = await scenario.events("entity:changed");
    const before = await view(scenario);
    expect(before.agents.filter((a) => a.builtin)).toHaveLength(6); // the six built-in agents are set up

    const created = ok(await scenario.core("main").agentCreate({ template: "security_reviewer" }));
    expect(created.change_id).toBeTruthy();
    expect(created.agent).toMatchObject({ name: "Security reviewer", builtin: false, enabled: false, budget_share: 0 });
    expect(created.agent.stats.useful_share).toBeNull(); // No data yet, not 0 %
    const id = created.agent.id;

    ok(await edit(scenario, id, { call_types: ["incident"] }));
    // Budget share 10: Product manager gives up 10 in the same save, so the shares stay within 100 %
    ok(await setShares(scenario, { agt_pm: 10, [id]: 10 }));
    const on = ok(await edit(scenario, id, { enabled: true }));
    expect(on.agent).toMatchObject({ enabled: true, call_types: ["incident"], budget_share: 10 });

    const after = await view(scenario);
    expect(after.budget_total_pct).toBe(100);
    expect(total(after)).toBe(100);
    expect(row(after, "incident").agents).toContain(id); // in the council from the next incident call
    expect(row(after, "planning").agents).not.toContain(id);
    await until(() => changed.all.some((e) => e.type === "agent" && e.agent.id === id && e.agent.enabled), "entity:changed for the switched-on agent");
  });

  test("error path — Budget shares over 100 %: the save is refused and nothing moves; lowering Architect in the same save lets both stand", async ({ scenario }) => {
    const id = ok(await scenario.core("main").agentCreate({ template: "security_reviewer" })).agent.id;
    const before = await view(scenario);

    const over = refused(await setShares(scenario, { [id]: 30 })); // Shares add up to 130 %. Lower one to save.
    expect(over).toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "budget_share", rule: "out_of_range" } });
    expect(refused(await edit(scenario, id, { budget_share: 30 })).code).toBe("invalid_input"); // a single edit is held to the same total
    const unchanged = await view(scenario);
    expect(shares(unchanged)).toEqual(shares(before)); // the field keeps 30, the saved shares stay as they were
    expect(unchanged.budget_total_pct).toBe(before.budget_total_pct);

    const saved = ok(await setShares(scenario, { agt_architect: 14, [id]: 6 }));
    expect(agent(saved.agents, id).budget_share).toBe(6);
    expect(agent(saved.agents, "agt_architect").budget_share).toBe(14);
    expect(saved.agents.budget_total_pct).toBe(100); // the message is gone, both shares saved

    ok(await scenario.core("main").changeUndo({ target: { type: "batch", batch_id: saved.batch_id } })); // one History batch
    expect(shares(await view(scenario))).toEqual(shares(before));
  });

  test("error path — Runtime unavailable: Designer is paused for its missing Codex key, the others run; adding the key in Settings clears it", async ({ scenario }) => {
    const before = await view(scenario);
    expect(agent(before, "agt_designer").runtime).toBe("codex_api_key");
    expect(agent(before, "agt_designer").status).toMatchObject({ type: "paused", reason: "no_key" });
    expect(before.agents.filter((a) => a.id !== "agt_designer" && a.runtime === "claude_api_key").every((a) => a.status.type === "ok")).toBe(true);
    expect(before.runtimes.find((r) => r.runtime === "codex_api_key")).toMatchObject({ available: false, reason: "no_key" });

    // Open Settings › Models & Runtimes › Codex API key › Add… › Save
    const keys = ok(await scenario.core("settings").apiKeySet({ provider: "codex", key: "sk-codex-story-key-aaaaaaaaaaaa" }));
    expect(keys.keys.find((k) => k.provider === "codex")?.status.type).toBe("configured");
    const after = await view(scenario);
    expect(agent(after, "agt_designer").status).toEqual({ type: "ok" }); // the warning is gone in Agents
    expect(after.runtimes.find((r) => r.runtime === "codex_api_key")?.available).toBe(true);
  });

  test("other path — New agent on your own account: with the account offered first, Add Agent › Finance runs on the Claude account", async ({ scenario }) => {
    await scenario.signedInCli("claude", { email: "mikhail@example.com", plan: "Max" });
    ok(await scenario.core("settings").accountUseExisting({ provider: "claude", personal_use_confirmed: true }));
    ok(await scenario.core("settings").accountBindAgents({ provider: "claude", agent_ids: [], default_for_new_agents: true }));
    expect((await view(scenario)).runtimes.find((r) => r.runtime === "claude_account")?.available).toBe(true);

    const finance = ok(await scenario.core("main").agentCreate({ template: "finance" })).agent;
    expect(finance).toMatchObject({ name: "Finance", runtime: "claude_account", builtin: false });
    const on = ok(await edit(scenario, finance.id, { enabled: true }));
    expect(on.agent).toMatchObject({ enabled: true, runtime: "claude_account", status: { type: "ok" } });
  });

  test("other path — Fix with your signed-in account: Use Your ChatGPT Account moves Designer to the account, Undo puts the key runtime back", async ({ scenario }) => {
    await scenario.signedInCli("chatgpt", BOB);
    ok(await scenario.core("settings").accountUseExisting({ provider: "chatgpt" }));
    const paused = agent(await view(scenario), "agt_designer");
    expect(paused.status).toMatchObject({ type: "paused", reason: "no_key", fix: "chatgpt_account" }); // the one-click fix on its row

    const fixed = ok(await edit(scenario, "agt_designer", { runtime: "chatgpt_account" }));
    expect(fixed.agent).toMatchObject({ runtime: "chatgpt_account", status: { type: "ok" } });
    expect(fixed.change_id).toBeTruthy(); // Designer now runs on Codex · your ChatGPT account, with Undo

    ok(await scenario.core("main").changeUndo({ target: { type: "change", change_id: fixed.change_id } }));
    expect(agent(await view(scenario), "agt_designer")).toMatchObject({ runtime: "codex_api_key", status: { type: "paused", reason: "no_key" } });
  });
});

test("cpt-noter-seq-call-page-review-outputs — rate an agent's review, reopen the call, then clear the rating", async ({ scenario }) => {
  let main = scenario.core("main");
  let call_id = W.LIVE_CALL;
  if (scenario.target === "stdio") {
    // #1396: archive regeneration can finish even if the post-call job that writes the reviews failed.
    const jobs = await scenario.events("jobs:progress");
    expect(ok(await main.captureStop({ call_id })).phase).toBe("stopped");
    const finished = await until(
      () => jobs.all.find(({ run }) => run.call_id === call_id && run.kind === "post_call" && run.finished_at !== null),
      "the stopped call's post-call job to finish",
    );
    expect(finished.run).toMatchObject({ status: "succeeded", error: null });
  } else {
    // The fake has no post-call worker. Give it a written review as the start of the rating flow.
    call_id = W.PAST_CALL;
    await given(scenario, (world) => {
      const output = world.outputs.find((row) => row.call_id === call_id)!;
      const section = output.sections.find((row) => row.kind === "role_reviews")!;
      section.state = { type: "ready" };
      section.reviews = [{
        agent: world.cards[0]!.agent, summary_id: "sum_arch_review", rev: 1,
        body_md: "The dependencies are documented.", user_edited: false,
        writer: output.sections.find((row) => row.writer)!.writer!,
      }];
    });
  }
  const reviews = async () => ok(await main.outputsGet({ call_id })).sections.find((s) => s.kind === "role_reviews")?.reviews ?? [];
  const [review] = await reviews();
  expect(review, "the completed call has a written role review").toBeDefined();
  const summary_id = review!.summary_id;
  expect(ok(await main.roleReviewRate({ summary_id, rating: "up" }))).toMatchObject({ summary_id, rating: "up" });
  main = scenario.reopen("main");
  expect((await reviews()).find((r) => r.summary_id === summary_id)?.rating).toBe("up");
  ok(await main.roleReviewRate({ summary_id, rating: null }));
  expect((await reviews()).find((r) => r.summary_id === summary_id)).toMatchObject({ rating: null });
});

test.describe("cpt-noter-seq-agents-tune-council", () => {
  const architect = { agent_id: "agt_architect" };

  test("skill versions list the latest edit first and keep the previous revision", async ({ scenario }) => {
    const main = scenario.core("main");
    const original = ok(await main.agentSkillGet(architect));
    const saved = ok(await main.agentSkillSave({ ...architect, rev: original.rev, body_md: "Check changes to the deployment plan." }));
    const { versions } = ok(await main.agentSkillVersions(architect));
    expect(versions.slice(0, 2)).toMatchObject([
      { rev: saved.rev, kind: "user_edit", current: true },
      { rev: original.rev, current: false },
    ]);
  });

  test("viewing a previous skill revision reads its own text and preserves the current edit", async ({ scenario }) => {
    const main = scenario.core("main");
    const original = ok(await main.agentSkillGet(architect));
    const saved = ok(await main.agentSkillSave({ ...architect, rev: original.rev, body_md: "Check the rollback procedure." }));
    const previous = ok(await main.agentSkillVersionGet({ ...architect, rev: original.rev }));
    expect(previous).toMatchObject({ version: { rev: original.rev, current: false }, body_md: original.body_md });
    expect(ok(await main.agentSkillGet(architect))).toMatchObject({ rev: saved.rev, body_md: saved.body_md });
  });

  test.describe("Choose File", () => {
    const markdown = "# Architect\n\nCheck cross-service rollback dependencies.\n";
    test.use({
      scenarioOptions: async ({}, use, testInfo) => {
        const path = testInfo.outputPath("architect.md");
        writeFileSync(path, markdown);
        await use({ openPanels: [path, null] });
      },
    });

    test("import Markdown as the current revision and preserve it on cancellation", async ({ scenario }) => {
      const main = scenario.core("main");
      const original = ok(await main.agentSkillGet(architect));
      const imported = ok(await main.agentSkillImport(architect));
      expect(imported.rev).toBeGreaterThan(original.rev);
      expect(ok(await main.agentSkillVersionGet({ ...architect, rev: imported.rev }))).toMatchObject({
        version: { kind: "imported", current: true }, body_md: imported.body_md,
      });
      if (scenario.target === "stdio") {
        expect(imported.body_md).toBe(markdown);
        expect(refused(await main.agentSkillImport(architect)).code).toBe("cancelled");
        expect(ok(await main.agentSkillGet(architect))).toMatchObject({ rev: imported.rev, body_md: markdown });
      }
    });
  });

  test("happy path: Designer leaves 1:1 calls only; the council keeps its order and per-type modes (fused live, parallel after the call)", async ({ scenario }) => {
    ok(await edit(scenario, "agt_designer", { call_types: ["planning", "cross_team", "one_on_one"] })); // runs on 1:1 today
    const before = await view(scenario);
    expect(row(before, "one_on_one").agents).toContain("agt_designer");
    expect(new Set(before.council.map((r) => r.call_type)).size).toBe(before.council.length); // one row per call type

    ok(await edit(scenario, "agt_designer", { call_types: ["planning", "cross_team"] })); // Runs on › 1:1 cleared
    const narrowed = await view(scenario);
    expect(row(narrowed, "one_on_one").agents).not.toContain("agt_designer");
    expect(row(narrowed, "planning").agents).toContain("agt_designer"); // keeps running on planning calls

    const modes = ok(await scenario.core("main").councilSetMode({ call_type: "one_on_one", live: "fused", post_call: "parallel" }));
    expect(row(modes, "one_on_one")).toMatchObject({ live: "fused", post_call: "parallel" });
    const order = [...narrowed.agents].reverse().map((a) => a.id);
    const reordered = ok(await scenario.core("main").agentsReorder({ order }));
    expect(reordered.agents.map((a) => a.id)).toEqual(order);
    expect(refused(await scenario.core("main").agentsReorder({ order: order.slice(1) })).code).toBe("invalid_input"); // every agent exactly once
    expect(refused(await scenario.core("main").councilSetMode({ call_type: "no_such_type", live: "fused", post_call: "off" })).code).toBe("invalid_input");

    const added = ok(await scenario.core("main").agentCreate({ template: "qa" })).agent; // an added agent can be removed
    expect(ok(await scenario.core("main").agentRemove({ agent_id: added.id })).deleted).toBe(1);
    expect((await view(scenario)).agents.map((a) => a.id)).not.toContain(added.id);
    expect(refused(await scenario.core("main").agentRemove({ agent_id: "agt_designer" })).code).toBe("invalid_input"); // a built-in is switched off, not removed
  });

  test("error path — Agent switched itself off: Designer is off for 1:1 calls, Turn On puts it back on that type", async ({ scenario }) => {
    await given(scenario, (w) => {
      const d = w.agents.agents.find((a) => a.id === "agt_designer")!;
      d.runtime = "claude_api_key"; // a runnable agent, so Turn On ends at ok
      d.call_types = ["planning", "cross_team"]; // the switch-off removed 1:1
      d.status = { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 80, change_id: null, acknowledged: false };
    });
    const before = await view(scenario);
    expect(agent(before, "agt_designer").status).toMatchObject({ type: "switched_off", call_type: "one_on_one" });
    expect(row(before, "one_on_one").agents).not.toContain("agt_designer");
    const seen = ok(await scenario.core("main").agentSwitchedOffAck({ agent_id: "agt_designer", call_type: "one_on_one" })); // the notice, once
    expect(seen.status).toMatchObject({ type: "switched_off", acknowledged: true });
    expect(ok(await scenario.core("main").agentSwitchedOffAck({ agent_id: "agt_designer", call_type: "one_on_one" })).status).toMatchObject({ acknowledged: true }); // idempotent

    const on = ok(await edit(scenario, "agt_designer", { call_types: ["planning", "cross_team", "one_on_one"] })); // Turn On
    expect(on.agent.status).toEqual({ type: "ok" });
    expect(on.change_id).toBeTruthy(); // a logged user change
    expect(row(await view(scenario), "one_on_one").agents).toContain("agt_designer");
  });

  test("error path — Skill file missing: Architect's skill reports missing, Restore from Built-In brings the built-in text back", async ({ scenario }) => {
    const shipped = ok(await scenario.core("main").agentSkillGet({ agent_id: "agt_architect" }));
    expect(shipped).toMatchObject({ is_default: true, missing: false });

    await scenario.skillMissing("agt_architect");
    const gone = ok(await scenario.core("main").agentSkillGet({ agent_id: "agt_architect" }));
    expect(gone.missing).toBe(true); // reported, never silently replaced

    const restored = ok(await scenario.core("main").agentSkillReset({ agent_id: "agt_architect" }));
    expect(restored).toMatchObject({ missing: false, is_default: true, body_md: shipped.body_md });
    expect(restored.rev).toBeGreaterThan(gone.rev);
    expect(ok(await scenario.core("main").agentSkillGet({ agent_id: "agt_architect" }))).toMatchObject({ missing: false, body_md: shipped.body_md });

    const edited = ok(await scenario.core("main").agentSkillSave({ agent_id: "agt_architect", rev: restored.rev, body_md: `${shipped.body_md}\n\nAsk about failure modes first.` }));
    expect(edited).toMatchObject({ is_default: false, missing: false });
    expect(refused(await scenario.core("main").agentSkillSave({ agent_id: "agt_architect", rev: restored.rev, body_md: "stale" })).code).toBe("conflict");
  });

  test("other path — During a live call: Agents names the live call, switching Designer off reaches the next tick's council and keeps its call types", async ({ scenario }) => {
    const before = await view(scenario);
    expect(before.live_call).toBe(W.LIVE_CALL); // Changes apply within a minute

    const off = ok(await edit(scenario, "agt_designer", { enabled: false }));
    expect(off.agent).toMatchObject({ enabled: false, status: { type: "disabled" } });
    const after = await view(scenario);
    expect(after.live_call).toBe(W.LIVE_CALL);
    expect(row(after, "planning").agents).not.toContain("agt_designer"); // the next tick's council
    expect(agent(after, "agt_designer").call_types).toEqual(agent(before, "agt_designer").call_types); // off for later calls, its types kept
  });
});
