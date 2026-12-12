import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { ChangeRow, ProposalRow, UiPrefs } from "../../core/bindings";
import { find, rendered } from "../../ui/testing";
import { ActivityView, type ActivityViewProps } from "./ActivityPage";

vi.mock("../../ui/dialogs/host", () => ({ useSheet: () => ({ open: vi.fn() }) }));

const prefs: UiPrefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" };
const NOW = Date.UTC(2026, 11, 9, 12);
const change = { id: "c1", at: NOW - 1000, actor: { type: "you" }, entity: { id: "i1", kind: "item", label: "Item" }, field: "title", before: "a", after: "b", summary: "Renamed", evidence: [], batch_id: null, batch_size: 1, status: "applied", undoable: true, redoable: false } as unknown as ChangeRow;
const proposal = { id: "p1", title: "Apply term “ostor”", reason: "heard 14 times", count: 21 } as ProposalRow;
const run = { id: "r1", name: "Evidence check" } as never;
const props = (o: Partial<ActivityViewProps> = {}): ActivityViewProps => ({
  state: "READY", late: false, sections: { failures: [run], proposals: [proposal], changes: [change] }, prefs, filter: "all", exported: null, busyTarget: null, now: NOW,
  renderProposal: (r, tabIndex) => <li key={r.id} tabIndex={tabIndex}>{r.title}</li>, onFilter: vi.fn(), onExport: vi.fn(), onRetry: vi.fn(), onReverse: vi.fn(), ...o,
});
const html = (o?: Partial<ActivityViewProps>) => renderToString(<ActivityView {...props(o)} />);

describe("ActivityView (cpt-noter-flow-ui-activity-browse)", () => {
  it("READY shows Needs attention, Waiting for you, then the day log", () => {
    const out = html();
    expect(out.indexOf("Needs attention")).toBeLessThan(out.indexOf("Waiting for you"));
    expect(out.indexOf("Waiting for you")).toBeLessThan(out.indexOf(">Today</h3>"));
    expect(out).toContain("Evidence check failed");
    expect(out).toContain("Needs attention · 1");
    expect(out).toContain("Waiting for you · 1");
    expect(out).toContain("A Accept · R Reject · T Always for This Term · Return details");
    expect(out).toContain("Apply term");
    expect(out).toContain("Export Log…");
  });
  it("exactly one row is the tab stop, whichever section comes first", () => {
    const stops = (sections: ActivityViewProps["sections"]) => (html({ sections }).match(/<li[^>]*tabindex="0"/g) ?? []).length;
    expect(stops({ failures: [run], proposals: [proposal], changes: [change] })).toBe(1);
    expect(stops({ failures: [], proposals: [proposal], changes: [change] })).toBe(1);
    expect(stops({ failures: [], proposals: [], changes: [change] })).toBe(1);
  });
  it("Waiting for you stays under All and Proposals and says so when the queue is empty; Jobs has none", () => {
    const none = { failures: [], proposals: [], changes: [change] };
    expect(html({ sections: none })).toContain("Nothing waiting. Noter asks before it changes older records.");
    expect(html({ sections: none, filter: "proposals" })).toContain("Waiting for you");
    expect(html({ sections: none, filter: "jobs" })).not.toContain("Waiting for you");
  });
  it("shows the saved rule above the list and the Models filter's own empty text", () => {
    expect(html({ saved: "ostor" })).toContain("Saved the glossary rule for “ostor”");
    expect(html({ state: "FILTERED_EMPTY", sections: { failures: [], proposals: [], changes: [] }, filter: "models" })).toContain("No model changes in this period.");
  });
  it("a decision made here reads Accepted: or Rejected: in the log row, once and without doubling the core's own words", () => {
    const decided = { ...change, batch_id: "bat_1", summary: "Apply term “ostor”" } as ChangeRow;
    const lead = (r: ChangeRow) => (r.batch_id === "bat_1" ? "Accepted" : undefined);
    expect(html({ sections: { failures: [], proposals: [], changes: [decided] }, lead })).toContain("Accepted: Apply term “ostor”");
    expect(html({ sections: { failures: [], proposals: [], changes: [{ ...decided, summary: "Accepted 3 items" }] }, lead })).not.toContain("Accepted: Accepted");
    expect(html({ sections: { failures: [], proposals: [], changes: [change] }, lead })).not.toContain("Accepted:");
  });
  it("a partial undo's Show opens the kept edits with Close; undone rows say who undid them; closures offer Open", () => {
    const kept = { ...change, id: "k1", after: "Later edit to span 5.", entity: { id: "seg5", kind: "segment", label: "span 5" } } as ChangeRow;
    const out = html({ kept: [kept] });
    expect(out).toContain("Kept because you edited them later · 1");
    expect(out).toContain("Later edit to span 5.");
    expect(out).toContain("Close");
    expect(html()).not.toContain("Kept because");
    const undone = { ...change, status: "undone", redoable: true } as ChangeRow;
    expect(html({ sections: { failures: [], proposals: [], changes: [undone] } })).toContain("Undone by you");
    // #1588: with the time it was undone, said once (the change row says it, Activity does not repeat it)
    const timed = html({ sections: { failures: [], proposals: [], changes: [{ ...undone, undone_at: Date.UTC(2026, 10, 5, 10, 53) }] } });
    expect(timed).toContain("Undone by you at 10:53");
    expect(timed.split("Undone by you").length - 1).toBe(1);
    const closure = { ...change, entity: { id: "i1", kind: "item", label: "10k" }, evidence: [] } as unknown as ChangeRow;
    expect(html({ sections: { failures: [], proposals: [], changes: [closure] }, onOpen: vi.fn() })).toContain("Open");
    expect(html({ sections: { failures: [], proposals: [], changes: [closure] } })).not.toContain(">Open<");
    const segment = { ...closure, entity: { id: "s1", kind: "segment", label: "span" } } as ChangeRow;
    expect(html({ sections: { failures: [], proposals: [], changes: [segment] }, onOpen: vi.fn() })).not.toContain(">Open<");
  });
  it("a batch row offers Show N changes", () => {
    const batch = { ...change, batch_id: "bat_1", batch_size: 37 } as ChangeRow;
    expect(html({ sections: { failures: [], proposals: [], changes: [batch] }, bridge: {} as never })).toContain("Show 37 changes");
  });
  it("a failed job shows its reason with Try Again and Open Settings, and keeps it with Running… while it runs", () => {
    const failed = { id: "r1", job_id: "j1", name: "Evidence collection", error: "tracker_unreachable" } as never;
    const sections = { failures: [failed], proposals: [], changes: [] };
    const out = html({ sections, onRetryJob: vi.fn(), onOpenSettings: vi.fn() });
    expect(out).toContain("Evidence collection failed: Jira not reachable");
    expect(out).toContain("Try Again");
    expect(out).toContain("Open Settings");
    const going = html({ sections, running: new Set(["j1"]), onRetryJob: vi.fn(), onOpenSettings: vi.fn() });
    expect(going).toContain("Evidence collection failed: Jira not reachable");
    expect(going).toContain("Running…");
    expect(going).not.toContain("Try Again");
    const p = props({ sections, onRetryJob: vi.fn(), onOpenSettings: vi.fn() });
    (find(rendered(ActivityView, p), (x) => x.label === "Try Again").props.onAction as () => void)();
    expect(p.onRetryJob).toHaveBeenCalledWith(failed);
  });
  it("Show 50 More appears only when more can be shown, and a failed read offers Try Again", () => {
    expect(html({ hasMore: true, onMore: vi.fn() })).toContain("Show 50 More");
    expect(html({ hasMore: false, onMore: vi.fn() })).not.toContain("Show 50 More");
    const p = props({ moreFailed: true, onMore: vi.fn() });
    expect(renderToString(<ActivityView {...p} />)).toContain("Couldn’t read the change log");
    (find(rendered(ActivityView, p), (x) => "banner" in x && (x.banner as { id: string }).id === "more-error").props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction();
    expect(p.onMore).toHaveBeenCalledOnce();
  });
  it("the header counts only the proposals still waiting, not a decided one kept for its Undo", () => {
    const out = html({ waiting: 2, sections: { failures: [], proposals: [proposal, proposal, proposal], changes: [change] } });
    expect(out).toContain("Waiting for you · 2");
    expect(out).not.toContain("Waiting for you · 3");
  });
  it("a closure row says why it closed, from the core's reason", () => {
    const closed = { ...change, entity: { id: "i1", kind: "item", label: "10k" }, field: "status", reason: "PR #448 merged on 14 Oct", evidence: [] } as unknown as ChangeRow;
    expect(html({ sections: { failures: [], proposals: [], changes: [closed] } })).toContain("Closed: PR #448 merged on 14 Oct");
    expect(html({ sections: { failures: [], proposals: [], changes: [{ ...closed, field: "title" } as ChangeRow] } })).not.toContain("Closed:");
  });
  it("a single change offers Undo and Open, never Diff; Diff belongs to the batch row", () => {
    const out = html({ sections: { failures: [], proposals: [], changes: [change] } });
    expect(out).toContain("Undo");
    expect(out).not.toContain(">Diff<");
  });
  it("the day group follows the core's today, not the browser clock", () => {
    const out = html({ today: "2026-10-16", now: Date.UTC(2031, 0, 1), sections: { failures: [], proposals: [], changes: [{ ...change, at: Date.UTC(2026, 9, 16, 6) }] } });
    expect(out).toContain(">Today<");
  });
  it("empty, filtered and loading states each have their own text", () => {
    const none = { failures: [], proposals: [], changes: [] };
    const empty = html({ state: "EMPTY", sections: none });
    expect(empty).toContain("Nothing has changed yet");
    expect(empty).toContain("Changes from your calls, jobs and models appear here, each with Undo.");
    expect(empty).toContain("Nothing waiting. Noter asks before it changes older records.");
    expect(html({ state: "EMPTY", sections: none, filter: "jobs" })).not.toContain("Nothing waiting");
    expect(html({ state: "FILTERED_EMPTY", sections: none, filter: "jobs" })).toContain("Nothing to show under jobs");
    expect(html({ state: "LOADING", late: true, sections: none })).toContain("Loading Activity");
    expect(html({ state: "LOADING", late: false, sections: none })).not.toContain("Loading Activity");
  });
  it("ERROR keeps the filters and Try Again repeats the read", () => {
    const p = props({ state: "ERROR" });
    const tree = rendered(ActivityView, p);
    expect(renderToString(<ActivityView {...p} />)).toContain("Couldn’t read the change log");
    (find(tree, (x) => "banner" in x).props.banner as { actions: { onAction: () => void }[] }).actions[0]!.onAction();
    expect(p.onRetry).toHaveBeenCalledOnce();
  });
});
