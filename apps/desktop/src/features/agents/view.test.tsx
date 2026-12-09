import { Children, isValidElement, type ReactElement, type ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import { createWindowStore } from "../../app/store/window-store";
import { find, rendered } from "../../ui/testing";
import { pageFor } from "../shell/pages";
import { agentsState, resetAgents, setAgents } from "./actions";
import { AgentEditor, type AgentEditorProps } from "./AgentEditor";
import { AgentRow, type AgentRowProps } from "./AgentRow";
import { AgentsPage, OffNotice, OffNotices } from "./AgentsPage";
import { AgentsToolbar } from "./AgentsToolbar";
import { CouncilPane } from "./CouncilPane";
import { agent, view } from "./model.test";
import { SkillBody, SkillView, type SkillBodyProps } from "./SkillView";
import { SKILL_LOADING } from "./skill";
import "./register";

type P = Record<string, unknown> & { children?: ReactNode };
const all = (tree: ReactNode, test: (p: P) => boolean): ReactElement<P>[] => {
  const out: ReactElement<P>[] = [];
  const walk = (n: ReactNode) => {
    if (!isValidElement<P>(n)) return;
    if (test(n.props)) out.push(n);
    Children.toArray(n.props.children).forEach(walk);
  };
  walk(tree);
  return out;
};
const ok = (data: unknown) => ({ status: "ok", data });
const bridgeOf = () => {
  const core = {
    agentUpdate: vi.fn(async () => ok({ agent: agent({ rev: 2 }), change_id: "c" })),
    agentsReorder: vi.fn(async () => ok(view([agent()]))),
    agentCreate: vi.fn(async () => ok({ agent: agent({ id: "n", builtin: false }), change_id: "c" })),
    councilSetMode: vi.fn(async () => ok(view([agent()]))),
    windowNavigate: vi.fn(async () => ok(null)),
    agentSkillVersions: vi.fn(async () => ok({ agent_id: "agt_a", versions: [] })),
    agentSkillGet: vi.fn(async () => ok({ agent_id: "agt_a", rev: 1, body_md: "# A", is_default: true, missing: false, change_id: null })),
    agentsGet: vi.fn(async () => ok(view([agent()]))),
    callTypesList: vi.fn(async () => ok({ call_types: [] })),
  };
  return { core, bridge: { label: "main", core, store: createWindowStore("main"), act: (_k: string, _c: string, f: () => unknown) => f() } as unknown as Bridge };
};
/** The page's element tree, its hooks run inside the bridge provider. */
const page = (bridge: Bridge) => {
  let out: ReactNode = null;
  const Probe = () => ((out = AgentsPage()), null);
  renderToString(<BridgeProvider value={bridge}><Probe /></BridgeProvider>);
  return out as unknown as ReactElement<P>;
};
const types = [{ id: "planning", label: "Planning", builtin: true, skill_path: "" }, { id: "one_on_one", label: "1:1", builtin: true, skill_path: "" }];

beforeEach(() => resetAgents());

describe("Agents registration (cpt-noter-component-screen-agents)", () => {
  it("gives the shell the Agents page with its own toolbar", () => {
    const def = pageFor("agents");
    expect(def.title({ section: "agents", key: "root" } as never)).toBe("Agents");
    expect(def.render({ section: "agents", key: "root" } as never)).toBeTruthy();
    expect(def.toolbar).toBe(AgentsToolbar);
  });
});

describe("Agents page (cpt-noter-state-ui-agents-editor)", () => {
  it("LOADING shows the skeleton region; READ_ERROR offers Try Again", () => {
    const { bridge, core } = bridgeOf();
    expect(renderToString(<BridgeProvider value={bridge}><AgentsPage /></BridgeProvider>)).toContain('data-state="loading"');
    setAgents({ status: "ERROR" });
    const tree = page(bridge);
    expect(renderToString(tree)).toContain("Couldn’t read the agents.");
    (find(tree, (p) => !!p.banner).props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction();
    expect(core.agentsGet).toHaveBeenCalled();
  });
  it("COUNCIL: the pinned row, groups without an empty Added by you, the footnote and the council pane", () => {
    const { bridge } = bridgeOf();
    setAgents({ status: "READY", view: view([agent({ id: "a" }), agent({ id: "b", name: "Backend", order: 2 })], { live_call: "call_1" }), types });
    const h = renderToString(page(bridge));
    expect(h).toContain('aria-pressed="true"');
    expect(h).toContain("Built-in agents");
    expect(h).not.toContain("Agents added by you");
    expect(h).toContain("Percentages: cards rated useful");
    expect(h).toContain("Council mode per call type");
    expect(h).toContain("Changes apply within a minute");
  });
  it("SETTINGS: the selected agent's header, view switch, move and remove controls; Skill swaps the view", () => {
    const { bridge, core } = bridgeOf();
    const s = agent({ id: "s", name: "Security reviewer", builtin: false, order: 2 });
    setAgents({ status: "READY", view: view([agent({ id: "a" }), s]), types, selected: "s", filter: "planning", turnedOn: { id: "s", type: "planning" }, notice: "Couldn’t save that change." });
    const tree = page(bridge);
    const h = renderToString(tree);
    expect(h).toContain("Added by you");
    expect(h).toContain("Agents on Planning calls");
    expect(h).toContain("Turned on for Planning calls");
    expect(h).toContain("Couldn’t save that change.");
    expect(h).toContain('data-component="cpt-noter-component-ui-agent-editor"');
    const btn = (label: string) => find(tree, (p) => p.label === label);
    expect(btn("Move Down").props.disabled).toBe(true);
    (btn("Move Up").props.onAction as () => void)();
    expect(core.agentsReorder).toHaveBeenCalledWith({ order: ["s", "a"] });
    (btn("Show All").props.onAction as () => void)();
    expect(agentsState().filter).toBeNull();
    const editor = find(tree, (p) => typeof p.onFix === "function" && "draft" in p); // the editor's own links, not the rows
    (editor.props.onOpenSettings as () => void)();
    expect(core.windowNavigate).toHaveBeenCalledWith({ target: { type: "settings", pane: "models_and_runtimes" } });
    (editor.props.onFix as (r: string) => void)("local");
    expect(agentsState().drafts.s).toMatchObject({ runtime: "local" });
    (find(tree, (p) => p.label === "Editor view").props.onAction as (v: string) => void)("skill");
    expect(agentsState().pane).toBe("skill");
    expect(renderToString(page(bridge))).toContain("security-reviewer".length ? "skills/a/SKILL.md" : "");
  });
  it("with Council selected the first row takes Tab, and ↓ on Council enters the list", () => {
    const { bridge } = bridgeOf();
    setAgents({ status: "READY", view: view([agent({ id: "a" }), agent({ id: "b", name: "Backend", order: 2 })]), types });
    const tree = page(bridge);
    expect(all(tree, (p) => typeof p.onKey === "function").map((r) => r.props.tabbable)).toEqual([true, false]);
    const e = { key: "ArrowDown", preventDefault: vi.fn() };
    (find(tree, (p) => String(p.className).startsWith("ag-council")).props.onKeyDown as (e: object) => void)(e);
    expect(e.preventDefault).toHaveBeenCalled();
    expect(agentsState().selected).toBe("a");
    (find(tree, (p) => String(p.className).startsWith("ag-council")).props.onKeyDown as (e: object) => void)({ key: "Tab", preventDefault: vi.fn() });
    expect(renderToString(<AgentRow agent={agent()} runtimes={[]} selected={false} tabbable typeLabel={(x) => x} onSelect={vi.fn()} onToggle={vi.fn()} onFix={vi.fn()} onOpenSettings={vi.fn()} onTurnOn={vi.fn()} onKey={vi.fn()} onDrop={vi.fn()} />)).toContain('tabindex="0"');
  });
  it("rows: ↑/↓ select, Space switches, ⌥⌘↓ reorders, a drop reorders; Back returns from the pushed pane", () => {
    const { bridge, core } = bridgeOf();
    setAgents({ status: "READY", view: view([agent({ id: "a" }), agent({ id: "b", name: "Backend", order: 2 })]), types, selected: "a" });
    const tree = page(bridge);
    const rows = all(tree, (p) => typeof p.onKey === "function");
    const key = (o: object) => { const e: Record<string, unknown> = { preventDefault: vi.fn(), altKey: false, metaKey: false, ...o }; e.target = e.currentTarget = e.target ?? 1; return e; };
    (rows[0]!.props.onKey as (e: object) => void)({ key: " ", target: 1, currentTarget: 2, preventDefault: vi.fn() });
    expect(core.agentUpdate).not.toHaveBeenCalled();
    (rows[0]!.props.onKey as (e: object) => void)(key({ key: "Enter" }));
    (rows[0]!.props.onKey as (e: object) => void)(key({ key: "ArrowDown" }));
    expect(agentsState().selected).toBe("b");
    (rows[0]!.props.onKey as (e: object) => void)(key({ key: " " }));
    expect(core.agentUpdate).toHaveBeenCalledWith({ agent_id: "a", rev: 1, patch: { enabled: false } });
    (rows[0]!.props.onKey as (e: object) => void)(key({ key: "ArrowDown", altKey: true, metaKey: true }));
    expect(core.agentsReorder).toHaveBeenCalledWith({ order: ["b", "a"] });
    (rows[1]!.props.onDrop as (id: string) => void)("a");
    expect(core.agentsReorder).toHaveBeenCalledTimes(2);
    (rows[1]!.props.onSelect as () => void)();
    (rows[1]!.props.onOpenSettings as () => void)();
    expect(core.windowNavigate).toHaveBeenCalledWith({ target: { type: "settings", pane: "models_and_runtimes" } });
    (rows[1]!.props.onToggle as (on: boolean) => void)(true);
    (rows[1]!.props.onTurnOn as (t: string) => void)("planning");
    (rows[1]!.props.onFix as (r: string) => void)("local");
    (find(tree, (p) => p.label === "Back").props.onAction as () => void)();
    (find(tree, (p) => p.className === "ag-council" || String(p.className).startsWith("ag-council")).props.onClick as () => void)();
    expect(agentsState().selected).toBe("council");
  });
});

describe("switched-off notices (cpt-noter-algo-ui-agents-auto-off-notice)", () => {
  const off = agent({ id: "d", name: "Designer", status: { type: "switched_off", call_type: "planning", after_calls: 10, dismissed_pct: 82, change_id: "chg_1", acknowledged: false } });
  it("names the agent and the core's dismissed percent; Undo closes the notice and sends the change", () => {
    setAgents({ types });
    const onUndo = vi.fn();
    const onClose = vi.fn();
    const h = renderToString(<OffNotices notices={[off, agent({ id: "x" })]} onUndo={onUndo} onClose={onClose} />);
    expect(h).toContain("Designer switched itself off for Planning calls");
    expect(h).toContain("82 % of its cards in the last 10 Planning calls were dismissed");
    const list = rendered(OffNotices, { notices: [off], onUndo, onClose });
    (find(list, (p) => typeof p.onClose === "function").props.onClose as () => void)();
    expect(onClose).toHaveBeenCalledWith(off);
    const one = rendered(OffNotice, { agent: off, type: "planning", after: 10, pct: 82, onUndo, onClose });
    (find(one, (p) => !!p.banner).props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction();
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(onUndo).toHaveBeenCalledTimes(1);
  });
});

describe("agent row (cpt-noter-component-ui-agent-list-row)", () => {
  const props = (o: Partial<AgentRowProps>): AgentRowProps => ({ agent: agent(), runtimes: view([]).runtimes, selected: false, tabbable: false, typeLabel: (id) => (id === "one_on_one" ? "1:1" : id), onSelect: vi.fn(), onToggle: vi.fn(), onFix: vi.fn(), onOpenSettings: vi.fn(), onTurnOn: vi.fn(), onKey: vi.fn(), onDrop: vi.fn(), ...o });
  it("labels the row with name, state, hit rate and runtime; a paused row offers the fix or Open Settings", () => {
    const h = renderToString(<AgentRow {...props({ selected: true })} />);
    expect(h).toMatch(/aria-label="Architect, on, 31\s?%, Claude Code · haiku · low"/);
    expect(h).toContain('data-state="selected enabled"');
    const fixed = props({ agent: agent({ status: { type: "paused", reason: "no_key", fix: "chatgpt_account" }, runtime: "codex_api_key" }) });
    expect(renderToString(<AgentRow {...fixed} />)).toContain("Use Your ChatGPT Account");
    (find(AgentRow(fixed), (p) => p.label === "Use Your ChatGPT Account").props.onAction as () => void)();
    expect(fixed.onFix).toHaveBeenCalledWith("chatgpt_account");
    const settings = props({ agent: agent({ status: { type: "paused", reason: "no_key", fix: null }, runtime: "codex_api_key" }) });
    (find(AgentRow(settings), (p) => p.label === "Open Settings").props.onAction as () => void)();
    expect(settings.onOpenSettings).toHaveBeenCalled();
  });
  it("a switched-off row keeps Turn On; a new added row reads No data yet; drag carries the id", () => {
    const off = props({ agent: agent({ status: { type: "switched_off", call_type: "one_on_one", after_calls: 10, dismissed_pct: 82, change_id: null, acknowledged: false } }) });
    expect(renderToString(<AgentRow {...off} />)).toContain("Switched itself off for 1:1 calls");
    (find(AgentRow(off), (p) => p.label === "Turn On").props.onAction as () => void)();
    expect(off.onTurnOn).toHaveBeenCalledWith("one_on_one");
    const fresh = props({ agent: agent({ builtin: false, enabled: false, status: { type: "disabled" }, stats: { cards_7d: 0, useful_share: null } }) });
    const tree = AgentRow(fresh) as ReactElement<P>;
    expect(renderToString(tree)).toContain("No data yet");
    expect(tree.props["data-variant"]).toBe("new");
    const data = { setData: vi.fn(), getData: () => "x" };
    (tree.props.onDragStart as (e: object) => void)({ dataTransfer: data });
    expect(data.setData).toHaveBeenCalledWith("text/plain", "agt_a");
    (tree.props.onDragOver as (e: object) => void)({ preventDefault: vi.fn() });
    (tree.props.onDrop as (e: object) => void)({ preventDefault: vi.fn(), dataTransfer: data });
    expect(fresh.onDrop).toHaveBeenCalledWith("x");
    const stop = { stopPropagation: vi.fn() };
    all(tree, (p) => typeof p.onClick === "function" && p.className !== "e-agrow").forEach((e) => (e.props.onClick as (x: object) => void)(stop));
    (find(tree, (p) => typeof p.ariaLabel === "string").props.onAction as (on: boolean) => void)(true);
    expect(fresh.onToggle).toHaveBeenCalledWith(true);
  });
});

describe("agent editor (cpt-noter-component-ui-agent-editor)", () => {
  const props = (o: Partial<AgentEditorProps>): AgentEditorProps => ({ agent: agent({ tools: ["mcp__noter__search_calls", "jira"] }), view: view([agent({ tools: ["mcp__noter__search_calls", "jira"] })]), types, draft: {}, error: null, focusName: false, onFocused: vi.fn(), onEdit: vi.fn(), onRunsOn: vi.fn(), onOpenSettings: vi.fn(), onFix: vi.fn(), ...o });
  it("renders the fields from the draft over the record, with the over-budget error on the share", () => {
    const h = renderToString(<AgentEditor {...props({ draft: { budget_share: 30 }, error: { field: "budget_share", text: "Shares add up to 112 %. Lower one to save." } })} />);
    expect(h).toContain('data-state="validation-error"');
    expect(h).toContain("Shares add up to 112 %. Lower one to save.");
    expect(h).toContain("Noter library");
    expect(h).toContain("skills/a/SKILL.md");
    expect(h).toContain('<optgroup label="Your accounts">');
  });
  it("FIELD_INVALID: any failed field, not only the share, puts the editor in validation-error; a form error does not", () => {
    for (const field of ["name", "runtime", "model"] as const) expect(renderToString(<AgentEditor {...props({ draft: { name: " " }, error: { field, text: "x" } })} />)).toContain('data-state="validation-error"');
    expect(renderToString(<AgentEditor {...props({ error: { field: "form", text: "x" } })} />)).toContain('data-state="default"');
  });
  it("sends each field change; Name is local until Return; a form error offers Save Again", () => {
    const p = props({ error: { field: "form", text: "This agent changed elsewhere. Review your change and save it again." }, draft: { name: "A" } });
    const tree = rendered(AgentEditor, p);
    const by = (label: string) => find(tree, (x) => (x.label === label || x.ariaLabel === label) && !x.children);
    (by("Name").props.onChange as (v: string) => void)("B");
    expect(p.onEdit).toHaveBeenLastCalledWith({ name: "B" }, false);
    (by("Name").props.onEnter as () => void)();
    expect(p.onEdit).toHaveBeenLastCalledWith({}, true);
    (find(tree, (x) => typeof x.onBlur === "function").props.onBlur as () => void)();
    (by("Runtime").props.onAction as (v: string) => void)("local");
    expect(p.onEdit).toHaveBeenLastCalledWith({ runtime: "local", model: "qwen3:8b" });
    (by("Runtime").props.onAction as (v: string) => void)("claude_account");
    expect(p.onEdit).toHaveBeenLastCalledWith({ runtime: "claude_account", model: "claude-haiku" });
    (by("Model").props.onAction as (v: string) => void)("claude-haiku");
    (by("Effort").props.onAction as (v: string) => void)("high");
    expect(p.onEdit).toHaveBeenLastCalledWith({ effort: "high" });
    (find(tree, (x) => x.unit === "%").props.onAction as (v: number) => void)(30);
    expect(p.onEdit).toHaveBeenLastCalledWith({ budget_share: 30 });
    (by("jira").props.onAction as (v: boolean) => void)(false);
    expect(p.onEdit).toHaveBeenLastCalledWith({ tools: ["mcp__noter__search_calls"] });
    (by("jira").props.onAction as (v: boolean) => void)(true);
    (by("1:1").props.onAction as (v: boolean) => void)(true);
    expect(p.onRunsOn).toHaveBeenCalledWith("one_on_one", true);
    (by("Save Again").props.onAction as () => void)();
    expect(p.onEdit).toHaveBeenLastCalledWith({}, true);
  });
  it("an account runtime explains plan limits; a paused one says why", () => {
    const h = renderToString(<AgentEditor {...props({ agent: agent({ runtime: "chatgpt_account", status: { type: "paused", reason: "account_signed_out", fix: null } }) })} />);
    expect(h).toContain("the per-call budget share doesn’t apply");
    expect(h).toContain("ChatGPT signed you out");
    expect(h).toContain('data-state="runtime-unavailable"');
  });
  it("a paused runtime offers Open Settings under Runtime, or the core's one-click fix", () => {
    const stuck = props({ agent: agent({ runtime: "codex_api_key", status: { type: "paused", reason: "no_key", fix: null } }) });
    const openSettings = find(rendered(AgentEditor, stuck), (x) => x.label === "Open Settings");
    (openSettings.props.onAction as () => void)();
    expect(stuck.onOpenSettings).toHaveBeenCalledTimes(1);
    const fixable = props({ agent: agent({ runtime: "codex_api_key", status: { type: "paused", reason: "no_key", fix: "claude_api_key" } }) });
    const tree = rendered(AgentEditor, fixable);
    (find(tree, (x) => x.label === "Use Your Anthropic Key").props.onAction as () => void)();
    expect(fixable.onFix).toHaveBeenCalledWith("claude_api_key");
    expect(() => find(tree, (x) => x.label === "Open Settings")).toThrow();
  });
});

describe("council pane (cpt-noter-component-ui-council-mode-table)", () => {
  it("renders one row per type with Opt-in only for live Parallel, and keeps the other column on change", () => {
    const onMode = vi.fn();
    const onFilter = vi.fn();
    const v = view([agent()], { council: [{ call_type: "planning", live: "parallel", post_call: "parallel", agents: [] }] });
    const p = { view: v, types, capUsd: 2, onMode, onFilter };
    const h = renderToString(<CouncilPane {...p} />);
    expect(h).toContain("Opt-in");
    expect(h).toContain('data-state="parallel-live-chosen"');
    expect(h).toContain("$2.00");
    expect(renderToString(<CouncilPane {...p} capUsd={null} />)).toContain("No cap");
    expect(h).not.toContain(">Off<");
    const tree = rendered(CouncilPane, p);
    (find(tree, (x) => x.label === "Live mode for 1:1").props.onAction as (v: string) => void)("parallel");
    expect(onMode).toHaveBeenCalledWith("one_on_one", "parallel", "parallel");
    (find(tree, (x) => x.label === "After the call for Planning").props.onAction as (v: string) => void)("fused");
    expect(onMode).toHaveBeenCalledWith("planning", "parallel", "fused");
    (find(tree, (x) => x.label === "Architect").props.onAction as () => void)();
    expect(onFilter).toHaveBeenCalledWith("planning");
    expect(find(tree, (x) => x.ariaLabel === "Budget per call").props.readonly).toBe(true);
  });
});

describe("skill view (cpt-noter-flow-ui-agents-skill)", () => {
  it("starts loading with the path and no sample text", () => {
    const { bridge } = bridgeOf();
    const h = renderToString(<SkillView bridge={bridge} agent={agent()} />);
    expect(h).toContain("skills/a/SKILL.md");
    expect(h).not.toContain("Reset to Built-In");
  });
});

describe("toolbar (AG-R1)", () => {
  it("shows the live count and the Add Agent templates", async () => {
    const { bridge, core } = bridgeOf();
    setAgents({ view: view([agent(), agent({ id: "b" })]) });
    const base = { title: "", actions: [], hasSearch: false, narrow: false, canBack: false, canForward: false, showToggle: false, search: "", searchOpen: false } as never;
    const tree = rendered(AgentsToolbar, { base, bridge, route: { section: "agents", key: "root" } as never, inspectorOpen: false, onToggleInspector: vi.fn() });
    expect(tree.props.subtitle).toBe("2 agents · fused live, parallel after the call");
    (find(tree.props.trailing as ReactNode, (p) => p.label === "Add Agent").props.onAction as () => void)();
    expect(core.agentCreate).not.toHaveBeenCalled();
  });
});

describe("skill body (cpt-noter-state-ui-agents-editor)", () => {
  const skill = { agent_id: "agt_a", rev: 1, body_md: "# A", is_default: true, missing: false, change_id: null };
  const props = (o: Partial<SkillBodyProps>): SkillBodyProps => ({ agent: agent(), s: { ...SKILL_LOADING, status: "READY", skill }, busy: false, onEdit: vi.fn(), onSave: vi.fn(), onRevert: vi.fn(), onRestore: vi.fn(), onImport: vi.fn(), onVersion: vi.fn(), onCompare: vi.fn(), onRetry: vi.fn(), onDismiss: vi.fn(), ...o });
  it("READY: the body, Reset to Built-In for a built-in, Save and Revert for a draft", () => {
    const p = props({ s: { ...SKILL_LOADING, status: "READY", skill, draft: "# B", error: "x" } });
    const h = renderToString(<SkillBody {...p} />);
    expect(h).toContain("# B");
    const tree = SkillBody(p) as ReactElement<P>;
    for (const label of ["Reset to Built-In", "Save", "Revert"]) (find(tree, (x) => x.label === label).props.onAction as () => void)();
    (find(tree, (x) => typeof x.ariaLabel === "string" && String(x.ariaLabel).startsWith("Skill for")).props.onChange as (v: string) => void)("# C");
    (find(tree, (x) => !!x.banner && (x.banner as { id: string }).id === "ag-skill-err").props.onDismiss as () => void)();
    for (const f of [p.onRestore, p.onSave, p.onRevert, p.onDismiss]) expect(f).toHaveBeenCalledTimes(1);
    expect(p.onEdit).toHaveBeenCalledWith("# C");
  });
  it("READY: versions, comparison and Choose File… call back; the diff marks changed lines or says it is the same", () => {
    const versions = [{ rev: 3, kind: "user_edit" as const, created_at: 3, current: true }, { rev: 2, kind: "built_in" as const, created_at: 2, current: false }];
    const p = props({ s: { ...SKILL_LOADING, status: "READY", skill, versions, compare: "# Old", draft: "# A" } });
    const h = renderToString(<SkillBody {...p} />);
    expect(h).toContain("ag-diff__add");
    expect(h).toContain("ag-diff__del");
    const tree = SkillBody(p) as ReactElement<P>;
    expect((find(tree, (x) => x.label === "Version").props.options as { label: string }[])[0]!.label).toMatch(/^Your edit · .* \(current\)$/);
    (find(tree, (x) => x.label === "Version").props.onAction as (v: string) => void)("2");
    (find(tree, (x) => x.label === "Hide Comparison").props.onAction as () => void)();
    (find(tree, (x) => x.label === "Choose File…").props.onAction as () => void)();
    expect(p.onVersion).toHaveBeenCalledWith(2);
    expect(p.onCompare).toHaveBeenCalledTimes(1);
    expect(p.onImport).toHaveBeenCalledTimes(1);
    expect(renderToString(<SkillBody {...props({ s: { ...SKILL_LOADING, status: "READY", skill, versions, compare: "# A" } })} />)).toContain("Same as the built-in skill.");
  });
  it("MISSING: the banner with Restore from Built-In and the empty state, never sample text", () => {
    const p = props({ s: { ...SKILL_LOADING, status: "MISSING", skill: { ...skill, missing: true, body_md: "" } } });
    const h = renderToString(<SkillBody {...p} />);
    expect(h).toContain("The skill file is missing");
    expect(h).toContain("No skill text to show.");
    expect(h).not.toContain("textarea");
    ((find(SkillBody(p) as ReactElement<P>, (x) => (x.banner as { id?: string } | undefined)?.id === "ag-missing").props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction)();
    expect(p.onRestore).toHaveBeenCalled();
    ((find(SkillBody(p) as ReactElement<P>, (x) => (x.banner as { id?: string } | undefined)?.id === "ag-missing").props.banner as { actions: { onAction: () => void }[] }).actions[1]!.onAction)();
    expect(p.onImport).toHaveBeenCalled();
  });
  it("ERROR: Try Again rereads", () => {
    const p = props({ s: { ...SKILL_LOADING, status: "ERROR" } });
    ((find(SkillBody(p) as ReactElement<P>, (x) => !!x.banner).props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction)();
    expect(p.onRetry).toHaveBeenCalled();
  });
});
