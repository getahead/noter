import { describe, expect, it } from "vitest";

import type { AgentView, AgentsView, RuntimeAvailability } from "../../core/bindings";
import { councilRows, dropped, groups, money, hitText, moved, reasonText, rowState, runtimeOptions, subtitle, saveOrder, sharesTotal, summary, validate } from "./model";

export const agent = (o: Partial<AgentView> = {}): AgentView => ({
  id: "agt_a", rev: 1, name: "Architect", badge: "x", builtin: true, enabled: true, order: 1,
  runtime: "claude_api_key", model: "claude-haiku", effort: "low", tools: [], call_types: ["planning"],
  budget_share: 20, status: { type: "ok" }, skill_path: "skills/a/SKILL.md", stats: { cards_7d: 20, useful_share: 0.31 }, ...o,
});
export const runtimes: RuntimeAvailability[] = [
  { runtime: "claude_api_key", available: true, reason: null, models: [{ id: "claude-haiku", label: "Haiku", live_ok: true }] },
  { runtime: "claude_account", available: false, reason: "account_signed_out", models: [] },
  { runtime: "codex_api_key", available: false, reason: "no_key", models: [] },
  { runtime: "chatgpt_account", available: true, reason: null, models: [{ id: "gpt-5", label: "GPT-5", live_ok: true }] },
  { runtime: "local", available: true, reason: null, models: [{ id: "qwen3:8b", label: "Qwen3 8B", live_ok: true }] },
];
export const view = (agents: AgentView[], o: Partial<AgentsView> = {}): AgentsView => ({ agents, council: [], budget_total_pct: 100, runtimes, live_call: null, ...o });

describe("agent rows (cpt-noter-component-ui-agent-list-row)", () => {
  it("shows the core's status before the enabled switch", () => {
    expect(rowState(agent())).toBe("enabled");
    expect(rowState(agent({ enabled: false }))).toBe("disabled");
    expect(rowState(agent({ status: { type: "paused", reason: "no_key", fix: null } }))).toBe("runtime-unavailable");
    expect(rowState(agent({ status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false } }))).toBe("switched-itself-off");
    expect(rowState(agent({ status: { type: "disabled" } }))).toBe("disabled");
  });
  it("an ended account session pauses only the agents on that account", () => {
    const registry = [
      agent({ id: "arch", runtime: "claude_account", status: { type: "paused", reason: "account_signed_out", fix: "claude_api_key" } }),
      agent({ id: "pm", runtime: "claude_account", status: { type: "paused", reason: "account_signed_out", fix: null } }),
      agent({ id: "des", runtime: "codex_api_key" }),
      agent({ id: "fe", runtime: "chatgpt_account" }),
    ];
    expect(registry.map((a) => [a.id, rowState(a)])).toEqual([["arch", "runtime-unavailable"], ["pm", "runtime-unavailable"], ["des", "enabled"], ["fe", "enabled"]]);
  });
  it("hit rate is a locale percent, or No data yet without cards", () => {
    expect(hitText(agent())).toMatch(/^31\s?%$/);
    expect(hitText(agent({ stats: { cards_7d: 0, useful_share: null } }))).toBe("No data yet");
  });
  it("subtitle names the tool, an account, the lower-case model and effort", () => {
    expect(subtitle(agent(), runtimes)).toBe("Claude Code · haiku · low");
    expect(subtitle(agent({ runtime: "chatgpt_account", model: "gpt-5", effort: "medium" }), runtimes)).toBe("Codex · your account · gpt-5 · medium");
  });
  it("reasons name the provider or the tool", () => {
    expect(reasonText("codex_api_key", "no_key")).toBe("Codex key not set");
    expect(reasonText("claude_account", "account_signed_out")).toBe("Claude signed you out");
    expect(reasonText("chatgpt_account", "cli_missing")).toBe("Codex isn’t installed");
  });
  it("groups built-in and added rows by order and filters by call type", () => {
    const a = [agent({ id: "b", order: 2 }), agent({ id: "a", order: 1, call_types: [] }), agent({ id: "s", builtin: false, order: 3 })];
    expect(groups(a, null)).toEqual({ built: [a[1], a[0]], added: [a[2]] });
    expect(groups(a, "planning")).toEqual({ built: [a[0]], added: [a[2]] });
  });
});

describe("save fields (cpt-noter-algo-ui-agents-save-fields)", () => {
  const all = [agent({ id: "a", budget_share: 40 }), agent({ id: "b", budget_share: 52 }), agent({ id: "s", budget_share: 0 })];
  it("totals the shares with drafts where present", () => {
    expect(sharesTotal(all, {})).toBe(92);
    expect(sharesTotal(all, { s: { budget_share: 20 } })).toBe(112);
  });
  it("validates name, share range, runtime/model and the total", () => {
    expect(validate(all[0]!, { name: " " }, all, {}, runtimes)).toEqual({ field: "name", text: "Enter a name." });
    expect(validate(all[0]!, { budget_share: 101 }, all, {}, runtimes)?.field).toBe("budget_share");
    expect(validate(all[0]!, { runtime: "local", model: "gpt-5" }, all, {}, runtimes)?.field).toBe("model");
    expect(validate(all[0]!, { runtime: "codex_api_key", model: "x" }, all, {}, runtimes)).toEqual({ field: "runtime", text: "Codex key not set" });
    expect(validate(all[0]!, { model: "nope" }, all, {}, runtimes)?.field).toBe("model");
    expect(validate(all[2]!, { budget_share: 20 }, all, { s: { budget_share: 20 } }, runtimes)).toEqual({ field: "budget_share", text: "Shares add up to 112 %. Lower one to save." });
    expect(validate(all[0]!, { budget_share: 30 }, all, { a: { budget_share: 30 } }, runtimes)).toBeNull();
  });
  it("saves decreases before increases, only for changed shares", () => {
    const drafts = { s: { budget_share: 20 }, a: { budget_share: 28 }, b: { name: "B" } };
    expect(saveOrder(all, drafts)).toEqual(["a", "s", "b"]);
  });
});

describe("reorder (cpt-noter-flow-ui-agents-order-remove)", () => {
  it("forms the full order with the agent moved, or null at an end", () => {
    expect(moved(["a", "b", "c"], "c", -1)).toEqual(["a", "c", "b"]);
    expect(moved(["a", "b", "c"], "a", -1)).toBeNull();
    expect(moved(["a", "b", "c"], "c", 1)).toBeNull();
    expect(moved(["a", "b", "c"], "x", 1)).toBeNull();
  });
});

describe("council table (cpt-noter-component-ui-council-mode-table)", () => {
  const types = [{ id: "one_on_one", label: "1:1" }, { id: "planning", label: "Planning" }];
  it("lists every call type, keeping supplied modes and defaulting to fused live, parallel after", () => {
    const v = view([], { council: [{ call_type: "planning", live: "parallel", post_call: "fused", agents: [] }] });
    expect(councilRows(v, types)).toEqual([
      { call_type: "one_on_one", label: "1:1", live: "fused", post_call: "parallel" },
      { call_type: "planning", label: "Planning", live: "parallel", post_call: "fused" },
    ]);
    expect(councilRows(v, [])).toEqual([{ call_type: "planning", label: "planning", live: "parallel", post_call: "fused" }]);
  });
  it("summarises members: names up to three, else a count", () => {
    const a = [agent({ name: "A" }), agent({ name: "B", enabled: false }), agent({ name: "C" }), agent({ name: "D" })];
    expect(summary("planning", a.slice(0, 2))).toBe("A, B");
    expect(summary("planning", a)).toBe("4 agents");
    expect(summary("incident", a)).toBe("No agents");
  });
});

describe("runtime field (cpt-noter-flow-ui-agents-runtime)", () => {
  it("groups the five choices and disables the unavailable ones", () => {
    expect(runtimeOptions(runtimes)).toEqual([
      { value: "claude_account", label: "Claude Code · your Claude account — not connected", disabled: true, group: "Your accounts" },
      { value: "chatgpt_account", label: "Codex · your ChatGPT account", disabled: false, group: "Your accounts" },
      { value: "claude_api_key", label: "Claude Code · Anthropic key", disabled: false, group: "API keys" },
      { value: "codex_api_key", label: "Codex · Codex key — not connected", disabled: true, group: "API keys" },
      { value: "local", label: "Local model · Ollama", disabled: false, group: "On this Mac" },
    ]);
  });
});

describe("drag and the budget cap", () => {
  it("drops an agent onto another's place", () => {
    expect(dropped(["a", "b", "c"], "a", "c")).toEqual(["b", "c", "a"]);
    expect(dropped(["a", "b", "c"], "c", "a")).toEqual(["c", "a", "b"]);
    expect(dropped(["a", "b"], "a", "a")).toBeNull();
    expect(dropped(["a", "b"], "x", "a")).toBeNull();
  });
  it("formats dollars by locale", () => expect(money(1)).toBe("$1.00"));
});
