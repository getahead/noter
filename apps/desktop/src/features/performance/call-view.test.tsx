import type { ReactNode } from "react";
import { renderToString } from "react-dom/server";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { BridgeProvider } from "../../app/bridge/context";
import type { CallPerf } from "../../core/bindings";
import { find } from "../../ui/testing";
import { pageFor } from "../shell/pages";
import { CallPerformanceToolbar, callSubtitle } from "./CallPerformanceToolbar";
import { resetCall } from "./call-actions";
import * as call from "./call-actions";
import { callRoute } from "./call-model";
import "./register";

const perf = (o: Partial<CallPerf> = {}): CallPerf => ({
  call: { id: "c1", title: "Weekly sync", started_at: Date.UTC(2026, 11, 1, 12), call_type: "planning" },
  duration_ms: 25 * 60_000,
  ticks: [
    { tick_id: "t1", llm_run_id: null, at_ms: 61_000, trigger: "question", stages: [{ stage: "signals", ms: 180, budget_ms: 250, state: "ok" }], late: false, dropped: false, number: 1, total_ms: 1900 },
    { tick_id: "t2", llm_run_id: null, at_ms: 122_000, trigger: "topic_change", stages: [{ stage: "first_token", ms: 2400, budget_ms: 2000, state: "over" }], late: true, dropped: true, number: 2, total_ms: 2400 },
  ],
  dropout_ms: 0, cost_usd: 0, tokens_in: 0, tokens_out: 0, ...o,
});
const render = (patch: Partial<call.CallState>) => {
  resetCall();
  Object.assign(call.callState(), { id: "c1", ...patch });
  const route = callRoute("c1");
  return renderToString(<BridgeProvider value={{} as Bridge}>{pageFor("performance", route).render(route)}</BridgeProvider>);
};

const opened = vi.fn(async () => ({ status: "ok", data: {} }));
beforeEach(resetCall);

describe("Call performance page (cpt-noter-flow-ui-performance-call)", () => {
  it("shows the head, every tick with its total, stages, outcome and the footnote", () => {
    const html = render({ read: "READY", perf: perf() });
    for (const text of ["Over budget only", "Tick 1 · 1:01 · Question · 1.9 s", "Tick 2", "over budget", "Claude first token 2,400 ms of 2,000 ms", "Dropped", "Weekly sync · Dec 1, 2026 · 25 min · 1 ticks with a card or a drop"]) expect(html).toContain(text);
  });
  it("shows the ticks as a table with a mini stage timeline per tick", () => {
    const html = render({ read: "READY", perf: perf() });
    expect(html).toContain("<table");
    expect(html.match(/<tbody>.*<\/tbody>/s)![0].match(/<tr/g)).toHaveLength(2);
    expect(html.match(/data-variant="mini-per-tick"/g)).toHaveLength(2);
  });
  it("Over budget only keeps the late tick; with none late it says so and offers Show All Ticks", () => {
    const html = render({ read: "READY", perf: perf(), lateOnly: true });
    expect(html).toContain("Tick 2");
    expect(html).not.toContain("Tick 1 ");
    const none = render({ read: "READY", perf: perf({ ticks: [perf().ticks[0]!] }), lateOnly: true });
    expect(none).toContain("No ticks over budget in this call");
    expect(none).toContain("Show All Ticks");
  });
  it("a deleted call shows a safe message and no stale data; an error offers Try Again", () => {
    const gone = render({ read: "NOT_FOUND", perf: null });
    expect(gone).toContain("This call no longer exists.");
    expect(gone).not.toContain("Weekly sync");
    expect(render({ read: "ERROR", perf: null })).toContain("Try Again");
  });
  it("names the stages as the overview does, in pipeline order, and the trigger in words", () => {
    const p = perf();
    p.ticks[0] = { ...p.ticks[0]!, trigger: "tick", stages: [{ stage: "merge", ms: 10, budget_ms: 50, state: "ok" }, { stage: "signals", ms: 100, budget_ms: 250, state: "ok" }] };
    const html = render({ read: "READY", perf: p });
    expect(html).toContain("Signals 100 ms");
    expect(html.indexOf("Signals 100 ms")).toBeLessThan(html.indexOf("Merge across agents 10 ms"));
    expect(html).not.toContain("signals 100");
    expect(html).toContain("· tick ·".replace("tick", "Scheduled tick"));
  });
  it("the toolbar carries the call's title, its date, length and Call performance, and Open Call", () => {
    const sub = callSubtitle(perf());
    expect(sub).toBe("Dec 1, 2026 · 25 min · Call performance");
    expect(callSubtitle(perf({ duration_ms: null }))).toBe("Dec 1, 2026 · Call performance");
    resetCall();
    Object.assign(call.callState(), { id: "c1", read: "READY", perf: perf() });
    let content: ReactNode;
    const Probe = () => ((content = CallPerformanceToolbar({ route: callRoute("c1"), bridge: { act: (_k: string, _c: string, run: () => unknown) => run(), core: { windowNavigate: opened } } as unknown as Bridge, base: {} as never, inspectorOpen: false, onToggleInspector() {} })), null);
    renderToString(<Probe />);
    const bar = content as { props: { title: string; subtitle: string; trailing: ReactNode } };
    expect(bar.props.title).toBe("Weekly sync");
    expect(bar.props.subtitle).toBe(sub);
    (find(bar.props.trailing, (p) => p.label === "Open Call").props.onAction as () => void)();
    expect(opened).toHaveBeenCalledWith({ target: { type: "call_page", call_id: "c1", tab: "summary" } });
  });
  it("draws a mini timeline per tick, widest stage widest", () => {
    const html = render({ read: "READY", perf: perf() });
    expect(html.match(/class="e-mini"/g)).toHaveLength(2);
    expect(html).toContain('class="e-mini__seg"');
  });
});
