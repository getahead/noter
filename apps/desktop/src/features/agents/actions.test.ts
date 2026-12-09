import { createElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import type { AgentView } from "../../core/bindings";
import { resetUndo, useUndo } from "../history/undo";
import { agentsState, applyAgent, ensureSettings, applyFix, cancelShareSave, createAgent, edit, editShare, SHARE_SETTLE_MS, loadAgents, removeAgent, reorder, resetAgents, select, setAgents, setEnabled, setMode, setRunsOn, agentIdOf, openAgent, takeNotices, toggleFilter, turnOn, ackNotice, announceSwitchedOff, undoSwitchOff } from "./actions";
import { rowState } from "./model";
import { agent, view } from "./model.test";

const ok = (data: unknown) => ({ status: "ok", data });
const fail = (code: string, detail: unknown = null) => ({ status: "error", error: { code, message: "", retryable: false, detail } });

function make(over: Record<string, (args: never) => unknown> = {}) {
  const a = agent({ id: "a", budget_share: 40 });
  const b = agent({ id: "b", name: "Backend", budget_share: 52, order: 2 });
  const s = agent({ id: "s", name: "Security reviewer", builtin: false, enabled: false, budget_share: 0, order: 3, stats: { cards_7d: 0, useful_share: null } });
  const v = view([a, b, s]);
  const bump = (x: AgentView, patch: object) => ({ ...x, ...patch, rev: x.rev + 1 });
  const core = {
    agentsGet: vi.fn(async () => ok(v)),
    callTypesList: vi.fn(async () => ok({ call_types: [{ id: "planning", label: "Planning" }, { id: "one_on_one", label: "1:1" }] })),
    agentCreate: vi.fn(async () => ok({ agent: agent({ id: "n", name: "QA", builtin: false, enabled: false, order: 4 }), change_id: "c1" })),
    agentUpdate: vi.fn(async ({ agent_id, patch }: { agent_id: string; patch: object }) => ok({ agent: bump(agentsState().view!.agents.find((x) => x.id === agent_id)!, patch), change_id: "c2" })),
    agentsSetShares: vi.fn(async ({ shares }: { shares: { agent_id: string; budget_share: number }[] }) => {
      const agents = agentsState().view!.agents.map((x) => { const r = shares.find((y) => y.agent_id === x.id); return r ? { ...x, budget_share: r.budget_share, rev: x.rev + 1 } : x; });
      return ok({ agents: view(agents), batch_id: "bat1" });
    }),
    agentsReorder: vi.fn(async ({ order }: { order: string[] }) => ok(view(order.map((id, i) => ({ ...v.agents.find((x) => x.id === id)!, order: i + 1 }))))),
    agentRemove: vi.fn(async () => ok({ deleted: 1 })),
    agentSwitchedOffAck: vi.fn(async () => ok(v.agents[0])),
    changeUndo: vi.fn(async () => ok({ undone: 1, skipped_edited_later: 0 })),
    councilSetMode: vi.fn(async () => ok(view([a], { council: [{ call_type: "planning", live: "parallel", post_call: "fused", agents: [] }] }))),
    ...over,
  };
  const bridge = { core, act: (_k: string, _c: string, f: () => unknown) => f() } as unknown as Bridge;
  return { bridge, core, a, b, s };
}

beforeEach(() => {
  resetAgents();
  resetUndo();
});

describe("load and select (cpt-noter-state-ui-agents-editor)", () => {
  it("reads the registry and call types, starting on Council; keeps a selection that still exists", async () => {
    const m = make();
    await loadAgents(m.bridge);
    expect(agentsState()).toMatchObject({ status: "READY", selected: "council", types: [{ id: "planning", label: "Planning" }, { id: "one_on_one", label: "1:1" }] });
    select("b");
    await loadAgents(m.bridge);
    expect(agentsState().selected).toBe("b");
    setAgents({ selected: "gone" });
    await loadAgents(m.bridge);
    expect(agentsState().selected).toBe("council");
  });
  it("a failed read is READ_ERROR and keeps what was shown", async () => {
    const m = make();
    await loadAgents(m.bridge);
    m.core.agentsGet.mockResolvedValueOnce(fail("internal") as never);
    await loadAgents(m.bridge);
    expect(agentsState().status).toBe("ERROR");
    expect(agentsState().view?.agents).toHaveLength(3);
  });
  it("selecting keeps the skill view only for the same agent", () => {
    setAgents({ selected: "a", pane: "skill" });
    select("a");
    expect(agentsState().pane).toBe("skill");
    select("b");
    expect(agentsState().pane).toBe("settings");
  });
});

describe("add an agent (cpt-noter-flow-ui-agents-add-edit)", () => {
  it("selects the core's new agent, opens Settings and focuses Name", async () => {
    const m = make();
    await loadAgents(m.bridge);
    toggleFilter("planning");
    await createAgent(m.bridge, "qa");
    expect(m.core.agentCreate).toHaveBeenCalledWith({ template: "qa" });
    expect(agentsState()).toMatchObject({ selected: "n", pane: "settings", focusName: "n", filter: null });
    expect(agentsState().view!.agents.at(-1)!.enabled).toBe(false);
  });
  it("a failed create adds no row", async () => {
    const m = make({ agentCreate: async () => fail("internal") });
    await loadAgents(m.bridge);
    await createAgent(m.bridge, "blank");
    expect(agentsState().view!.agents).toHaveLength(3);
    expect(agentsState().notice).toBe("Couldn’t save that change.");
  });
  it("drops an answer older than the held revision", async () => {
    const m = make();
    await loadAgents(m.bridge);
    applyAgent({ ...m.a, rev: 5, name: "New" });
    applyAgent({ ...m.a, rev: 3, name: "Old" });
    expect(agentsState().view!.agents[0]!.name).toBe("New");
  });
});

describe("save fields (cpt-noter-algo-ui-agents-save-fields)", () => {
  it("keeps 20 % over the total with its error, then saves the whole valid set once as one Undo batch", async () => {
    const m = make();
    await loadAgents(m.bridge);
    const say = vi.fn();
    await edit(m.bridge, "s", { budget_share: 20 }, true, say);
    expect(m.core.agentUpdate).not.toHaveBeenCalled();
    expect(agentsState().errors.s).toEqual({ field: "budget_share", text: "Shares add up to 112 %. Lower one to save." });
    expect(say).toHaveBeenCalledWith("Shares add up to 112 %. Lower one to save.");
    expect(agentsState().drafts.s).toEqual({ budget_share: 20 });
    await edit(m.bridge, "a", { budget_share: 28 });
    expect(m.core.agentUpdate).not.toHaveBeenCalled();
    expect(m.core.agentsSetShares).toHaveBeenCalledTimes(1);
    expect(m.core.agentsSetShares).toHaveBeenCalledWith({ shares: [{ agent_id: "a", rev: 1, budget_share: 28 }, { agent_id: "s", rev: 1, budget_share: 20 }] });
    expect(agentsState().drafts).toEqual({});
    expect(agentsState().errors).toEqual({});
    expect(agentsState().view!.agents.map((x) => x.budget_share)).toEqual([28, 52, 20]);
    const strip = { current: null as ReturnType<typeof useUndo> };
    const { renderToString } = await import("react-dom/server");
    renderToString(createElement(() => ((strip.current = useUndo()), null)));
    expect(strip.current).toMatchObject({ target: { type: "batch", batch_id: "bat1" }, message: "Budget shares updated" });
  });
  it("a refused share set rereads the registry, keeps every draft and its error", async () => {
    const m = make();
    m.core.agentsSetShares.mockResolvedValueOnce(fail("internal") as never);
    await loadAgents(m.bridge);
    await edit(m.bridge, "s", { budget_share: 20 }, false);
    await edit(m.bridge, "a", { budget_share: 28 });
    expect(m.core.agentsGet).toHaveBeenCalledTimes(2);
    expect(agentsState().drafts).toEqual({ a: { budget_share: 28 }, s: { budget_share: 20 } });
    expect(agentsState().errors.s).toEqual({ field: "form", text: "Couldn’t save that change." });
  });
  it("a dragged share is kept as a draft and saved once it settles", async () => {
    vi.useFakeTimers();
    try {
      const m = make();
      await loadAgents(m.bridge);
      void editShare(m.bridge, "a", 30);
      const settled = editShare(m.bridge, "a", 28);
      expect(agentsState().drafts.a).toEqual({ budget_share: 28 });
      expect(m.core.agentUpdate).not.toHaveBeenCalled();
      await vi.advanceTimersByTimeAsync(SHARE_SETTLE_MS);
      await settled;
      expect(m.core.agentsSetShares).toHaveBeenCalledTimes(1);
      expect(m.core.agentsSetShares).toHaveBeenCalledWith({ shares: [{ agent_id: "a", rev: 1, budget_share: 28 }] });
      void editShare(m.bridge, "a", 20);
      cancelShareSave();
      await vi.advanceTimersByTimeAsync(SHARE_SETTLE_MS);
      expect(m.core.agentsSetShares).toHaveBeenCalledTimes(1);
      expect(agentsState().drafts.a).toEqual({ budget_share: 20 });
    } finally {
      vi.useRealTimers();
    }
  });
  it("skips an agent removed while an earlier save ran", async () => {
    let release = () => {};
    const m = make();
    const answer = m.core.agentUpdate;
    m.core.agentUpdate = vi.fn((args: never) => new Promise((r) => (release = () => r(answer(args))))) as never;
    await loadAgents(m.bridge);
    await edit(m.bridge, "s", { name: "S2" }, false);
    const run = edit(m.bridge, "a", { effort: "high" });
    await vi.waitFor(() => expect(m.core.agentUpdate).toHaveBeenCalled());
    setAgents((x) => ({ view: { ...x.view!, agents: x.view!.agents.filter((g) => g.id !== "s") } }));
    release();
    await run;
    expect(m.core.agentUpdate).toHaveBeenCalledTimes(1);
  });
  it("saves each agent's draft with its revision and clears what was saved", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await edit(m.bridge, "s", { effort: "high" });
    expect(m.core.agentUpdate).toHaveBeenCalledWith({ agent_id: "s", rev: 1, patch: { effort: "high" } });
    expect(agentsState().drafts).toEqual({});
    expect(agentsState().errors).toEqual({});
    expect(agentsState().view!.agents[2]!.effort).toBe("high");
  });
  it("typing a name stays local until committed; a blank name is refused in place", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await edit(m.bridge, "a", { name: " " }, false);
    expect(agentsState().drafts.a).toEqual({ name: " " });
    await edit(m.bridge, "a", {});
    expect(agentsState().errors.a?.field).toBe("name");
    expect(m.core.agentUpdate).not.toHaveBeenCalled();
  });
  it("a conflict rereads the registry and keeps the draft for review", async () => {
    const m = make({ agentUpdate: async () => fail("conflict", { type: "conflict", current_rev: 2 }) });
    await loadAgents(m.bridge);
    await edit(m.bridge, "a", { effort: "high" });
    expect(agentsState().drafts.a).toEqual({ effort: "high" });
    expect(agentsState().errors.a).toEqual({ field: "form", text: "This agent changed elsewhere. Review your change and save it again." });
    expect(m.core.agentsGet).toHaveBeenCalledTimes(2);
  });
  it("invalid input names its field; other refusals are a form error", async () => {
    const m = make({ agentUpdate: async () => fail("invalid_input", { type: "validation", field: "name", rule: "too_long" }) });
    await loadAgents(m.bridge);
    await edit(m.bridge, "a", { name: "x".repeat(300) });
    expect(agentsState().errors.a).toEqual({ field: "name", text: "This value isn’t accepted." });
    m.core.agentUpdate = vi.fn(async () => fail("internal")) as never;
    await edit(m.bridge, "a", { effort: "max" });
    expect(agentsState().errors.a?.field).toBe("form");
  });
  it("runtime loss during save keeps the confirmed runtime and shows the reason", async () => {
    const m = make({ agentUpdate: async () => fail("runtime_unavailable", { type: "runtime", runtime: "local", reason: "local_model_not_ready", fix: null }) });
    await loadAgents(m.bridge);
    await edit(m.bridge, "a", { runtime: "local", model: "qwen3:8b", effort: "high" });
    expect(agentsState().drafts.a).toEqual({ effort: "high" });
    expect(agentsState().errors.a).toEqual({ field: "runtime", text: "Local model isn’t ready" });
  });
  it("a runtime change offers Undo in AG-R0", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await applyFix(m.bridge, m.a, "chatgpt_account");
    expect(m.core.agentUpdate).toHaveBeenCalledWith({ agent_id: "a", rev: 1, patch: { runtime: "chatgpt_account", model: "gpt-5" } });
    const strip = { current: null as ReturnType<typeof useUndo> };
    const { renderToString } = await import("react-dom/server");
    const Probe = () => ((strip.current = useUndo()), null);
    renderToString(createElement(Probe));
    expect(strip.current?.message).toBe("Architect now runs on Codex · your ChatGPT account");
  });
  it("Undo of a runtime change re-reads the agents and keeps another unsaved draft", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await applyFix(m.bridge, m.a, "chatgpt_account");
    setAgents({ drafts: { b: { name: "Later" } } });
    const { runUndo } = await import("../history/undo");
    await runUndo(m.bridge);
    expect(m.core.changeUndo).toHaveBeenCalledWith({ target: { type: "change", change_id: "c2" } });
    expect(m.core.agentsGet).toHaveBeenCalledTimes(2);
    expect(agentsState().drafts.b).toEqual({ name: "Later" }); // the skill draft lives in SkillView and is not part of the store
  });
  it("an agent deep link selects that agent once the registry has it, else lands on Council", async () => {
    expect(agentIdOf("agent:b")).toBe("b");
    expect(agentIdOf("root")).toBeNull();
    const m = make();
    await loadAgents(m.bridge);
    openAgent("b");
    expect(agentsState()).toMatchObject({ selected: "b", pane: "settings" });
    select("council");
    openAgent(null);
    expect(agentsState().selected).toBe("council");
    openAgent("gone");
    expect(agentsState().selected).toBe("council");
  });
  it("a newer edit made while a save runs stays in the draft", async () => {
    let release = () => {};
    const m = make();
    const answer = m.core.agentUpdate;
    m.core.agentUpdate = vi.fn((args: never) => new Promise((r) => (release = () => r(answer(args))))) as never;
    await loadAgents(m.bridge);
    const first = edit(m.bridge, "a", { effort: "high" });
    await vi.waitFor(() => expect(m.core.agentUpdate).toHaveBeenCalled());
    setAgents((s) => ({ drafts: { ...s.drafts, a: { ...s.drafts.a, name: "Later" } } }));
    release();
    await first;
    expect(agentsState().drafts.a).toEqual({ name: "Later" });
  });
});

describe("switch, Turn On and the one-time notice (cpt-noter-algo-ui-agents-auto-off-notice)", () => {
  it("the switch sends the wanted state with the revision", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await setEnabled(m.bridge, m.s, true);
    expect(m.core.agentUpdate).toHaveBeenCalledWith({ agent_id: "s", rev: 1, patch: { enabled: true } });
    expect(agentsState().view!.agents[2]!.enabled).toBe(true);
  });
  it("the switch off sends enabled false and the confirmed agent is shown disabled", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await setEnabled(m.bridge, m.a, false);
    expect(m.core.agentUpdate).toHaveBeenCalledWith({ agent_id: "a", rev: 1, patch: { enabled: false } });
    expect(rowState(agentsState().view!.agents[0]!)).toBe("disabled");
  });
  it("Turn On restores only the switched-off type and shows its status", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await turnOn(m.bridge, m.a, "one_on_one");
    expect(m.core.agentUpdate).toHaveBeenCalledWith({ agent_id: "a", rev: 1, patch: { call_types: ["planning", "one_on_one"] } });
    expect(agentsState().turnedOn).toEqual({ id: "a", type: "one_on_one" });
  });
  it("an error during Turn On keeps the warning and says so", async () => {
    const m = make({ agentUpdate: async () => fail("conflict") });
    await loadAgents(m.bridge);
    await turnOn(m.bridge, m.a, "one_on_one");
    expect(agentsState().turnedOn).toBeNull();
    expect(agentsState().notice).toMatch(/changed elsewhere/);
  });
  it("announces each switched-off agent once", () => {
    const off = agent({ status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false } });
    expect(takeNotices([off, agent({ id: "x" })])).toEqual([off]);
    expect(takeNotices([off])).toEqual([]);
  });
  it("does not announce a notice the core marked acknowledged", () => {
    const acked = agent({ id: "k", status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: true } });
    expect(takeNotices([acked])).toEqual([]);
  });
  it("acknowledges the shown notice for its call type", async () => {
    const m = make();
    const off = agent({ id: "a", status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false } });
    await ackNotice(m.bridge, off);
    expect(m.core.agentSwitchedOffAck).toHaveBeenCalledWith({ agent_id: "a", call_type: "one_on_one" });
  });
  it("announceSwitchedOff returns only new notices and acknowledges each once", async () => {
    const m = make();
    const off = agent({ id: "a", status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false } });
    expect(announceSwitchedOff(m.bridge, [off])).toEqual([off]);
    expect(announceSwitchedOff(m.bridge, [off])).toEqual([]);
    expect(m.core.agentSwitchedOffAck).toHaveBeenCalledTimes(1);
  });
  it("Undo sends the core's change id through History and re-reads; without one it turns the type on", async () => {
    const m = make();
    await loadAgents(m.bridge);
    const off = (change_id: string | null) => agent({ id: "a", status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id, acknowledged: false } });
    await undoSwitchOff(m.bridge, off("chg_off"));
    expect(m.core.changeUndo).toHaveBeenCalledWith({ target: { type: "change", change_id: "chg_off" } });
    expect(m.core.agentsGet).toHaveBeenCalledTimes(2);
    setAgents((st) => ({ view: { ...st.view!, agents: st.view!.agents.map((x) => (x.id === "a" ? agent({ id: "a", rev: 1 }) : x)) } }));
    await undoSwitchOff(m.bridge, off(null));
    expect(m.core.agentUpdate).toHaveBeenCalledWith(expect.objectContaining({ agent_id: "a", rev: 1, patch: { call_types: ["planning", "one_on_one"] } }));
  });
});

describe("availability returns (cpt-noter-state-ui-agents-availability)", () => {
  it("a paused agent shows its reason until the core reports it available again", async () => {
    const m = make();
    await loadAgents(m.bridge);
    const paused = agent({ id: "a", status: { type: "paused", reason: "no_key", fix: null } });
    expect(rowState(paused)).toBe("runtime-unavailable");
    expect(rowState({ ...paused, status: { type: "ok" } })).toBe("enabled");
  });
  it("enabling that returns a paused status shows the paused row, not a switched-on one", async () => {
    const paused = { status: { type: "paused", reason: "no_key", fix: null } };
    const m = make({ agentUpdate: async ({ agent_id, patch }: { agent_id: string; patch: object }) => ok({ agent: { ...agentsState().view!.agents.find((x) => x.id === agent_id)!, ...patch, ...paused, rev: 2 }, change_id: "c9" }) });
    await loadAgents(m.bridge);
    await setEnabled(m.bridge, m.s, true);
    expect(rowState(agentsState().view!.agents[2]!)).toBe("runtime-unavailable");
  });
});

describe("reorder and remove (cpt-noter-flow-ui-agents-order-remove)", () => {
  it("sends the full order, applies the core's and announces the position", async () => {
    const m = make();
    await loadAgents(m.bridge);
    const say = vi.fn();
    expect(await reorder(m.bridge, ["b", "a", "s"], "a", say)).toBe(true);
    expect(m.core.agentsReorder).toHaveBeenCalledWith({ order: ["b", "a", "s"] });
    expect(say).toHaveBeenCalledWith("Moved Architect to position 2 of 3");
  });
  it("a refused reorder rereads instead of resending", async () => {
    const m = make({ agentsReorder: async () => fail("invalid_input") });
    await loadAgents(m.bridge);
    expect(await reorder(m.bridge, ["b", "a"], "a")).toBe(false);
    expect(m.core.agentsGet).toHaveBeenCalledTimes(2);
  });
  it("removes an added agent only after the alert, then selects Council", async () => {
    const m = make();
    await loadAgents(m.bridge);
    select("s");
    const ask = vi.fn(async () => false);
    await removeAgent(m.bridge, m.s, ask);
    expect(ask).toHaveBeenCalledWith(expect.objectContaining({ title: "Remove “Security reviewer”?", message: "Its skill file moves to the Trash. Past cards and reviews keep its name.", okLabel: "Remove" }));
    expect(m.core.agentRemove).not.toHaveBeenCalled();
    await removeAgent(m.bridge, m.s, async () => true);
    expect(m.core.agentRemove).toHaveBeenCalledWith({ agent_id: "s" });
    expect(agentsState()).toMatchObject({ selected: "council" });
    expect(agentsState().view!.agents).toHaveLength(2);
    await removeAgent(m.bridge, m.a, async () => true);
    expect(m.core.agentRemove).toHaveBeenCalledTimes(1);
  });
  it("a refused removal keeps the row", async () => {
    const m = make({ agentRemove: async () => fail("internal") });
    await loadAgents(m.bridge);
    await removeAgent(m.bridge, m.s, async () => true);
    expect(agentsState().view!.agents).toHaveLength(3);
    expect(agentsState().notice).not.toBeNull();
  });
});

describe("settings for the council cap", () => {
  it("asks once while settings are not held, never when they are, and again after a failed read", async () => {
    const good = make({ settingsGet: vi.fn(async () => ok({})) }) as ReturnType<typeof make> & { core: { settingsGet: ReturnType<typeof vi.fn> } };
    ensureSettings(good.bridge, { copilot: {} });
    expect(good.core.settingsGet).not.toHaveBeenCalled();
    ensureSettings(good.bridge, null);
    ensureSettings(good.bridge, null);
    expect(good.core.settingsGet).toHaveBeenCalledTimes(1);
    resetAgents();
    const bad = make({ settingsGet: vi.fn(async () => fail("internal")) }) as ReturnType<typeof make> & { core: { settingsGet: ReturnType<typeof vi.fn> } };
    ensureSettings(bad.bridge, null);
    await new Promise((r) => setTimeout(r, 0));
    ensureSettings(bad.bridge, null);
    expect(bad.core.settingsGet).toHaveBeenCalledTimes(2);
  });
});

describe("council (cpt-noter-flow-ui-agents-council)", () => {
  it("sets both modes and applies the returned view; a refusal says so", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await setMode(m.bridge, "planning", "parallel", "fused");
    expect(m.core.councilSetMode).toHaveBeenCalledWith({ call_type: "planning", live: "parallel", post_call: "fused" });
    expect(agentsState().view!.council[0]!.live).toBe("parallel");
    m.core.councilSetMode.mockResolvedValueOnce(fail("invalid_input") as never);
    await setMode(m.bridge, "planning", "fused", "fused");
    expect(agentsState().notice).not.toBeNull();
  });
  it("Runs on sends the full wanted list", async () => {
    const m = make();
    await loadAgents(m.bridge);
    await setRunsOn(m.bridge, m.a, "one_on_one", true);
    expect(m.core.agentUpdate).toHaveBeenLastCalledWith({ agent_id: "a", rev: 1, patch: { call_types: ["planning", "one_on_one"] } });
    await setRunsOn(m.bridge, agentsState().view!.agents[0]!, "planning", false);
    expect(m.core.agentUpdate).toHaveBeenLastCalledWith({ agent_id: "a", rev: 2, patch: { call_types: ["one_on_one"] } });
  });
  it("the summary toggles the filter; Show All clears it", () => {
    toggleFilter("planning");
    expect(agentsState().filter).toBe("planning");
    toggleFilter("planning");
    expect(agentsState().filter).toBeNull();
    toggleFilter("planning");
    toggleFilter(null);
    expect(agentsState().filter).toBeNull();
  });
  it("changing a field, a membership or rereading keeps the filter and the selection", async () => {
    const m = make();
    await loadAgents(m.bridge);
    select("a");
    toggleFilter("planning");
    await edit(m.bridge, "a", { effort: "high" });
    await setRunsOn(m.bridge, m.a, "one_on_one", true);
    await loadAgents(m.bridge);
    expect(agentsState()).toMatchObject({ selected: "a", filter: "planning" });
  });
});
