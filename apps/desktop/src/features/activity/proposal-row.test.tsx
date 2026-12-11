import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { ProposalRow as Proposal } from "../../core/bindings";
import { find, rendered } from "../../ui/testing";
import { INITIAL, type RowState } from "./proposal";
import { ProposalRow, type ProposalRowProps } from "./ProposalRow";

const row = { id: "p1", rev: 1, created_at: Date.UTC(2026, 11, 9, 10, 52), actor: { type: "job", job_id: "j1", name: "evidence" }, title: "Apply term “ostor” to 14 older transcripts · 21 spans", reason: "You corrected it", term: "ostor", count: 14, target: { kind: "glossary", id: "g", label: "ostor" },
  spans: [{ call_id: "c", t0_ms: 0, t1_ms: 1, before: "Check o-store", after: "Check ostor" }], spans_total: 21, evidence: [] } as unknown as Proposal;
const props = (state: RowState = INITIAL, o: Partial<ProposalRowProps> = {}): ProposalRowProps => ({
  row, state, prefs: { time_format: "h24", first_weekday: 1, time_zone: "UTC" }, current: null, variants: ["o-store", "o store"], tabIndex: 0,
  onToggle: vi.fn(), onDecide: vi.fn(), onRule: vi.fn(), onSaveRule: vi.fn(), onDismiss: vi.fn(), onRetry: vi.fn(), onUndo: vi.fn(), onLog: vi.fn(), focus: false, ...o,
});
const html = (state?: RowState, o?: Partial<ProposalRowProps>) => renderToString(<ProposalRow {...props(state, o)} />);
const key = (p: ProposalRowProps, code: string, extra: object = {}) => {
  const li = {};
  (rendered(ProposalRow, p).props.onKeyDown as (e: unknown) => void)({ target: li, currentTarget: li, code, metaKey: false, ctrlKey: false, altKey: false, preventDefault: vi.fn(), ...extra });
};

describe("ProposalRow evidence (cpt-noter-flow-core-evidence-proposals-decide: inspect evidence before deciding)", () => {
  const evidence = [{ id: "e1", source: "call", reference: "", url: null, span: null, summary: "Dmitri: the refactor shipped yesterday", confidence: "low", dated_at: 0, collected_at: 0 }];
  const close = { ...row, kind: "close_item", title: "Close “Move the refactor”", spans: [], spans_total: 0, evidence } as unknown as Proposal;
  it("the details list each evidence row with its summary, source and confidence; closed details hide them", () => {
    const open = html({ phase: "EXPANDED" }, { row: close });
    for (const s of ["Dmitri: the refactor shipped yesterday", "Call", "Low confidence"]) expect(open).toContain(s);
    expect(html(INITIAL, { row: close })).not.toContain("the refactor shipped yesterday");
  });
  it("a proposal without evidence draws no evidence list", () => {
    expect(html({ phase: "EXPANDED" }, { row: { ...close, evidence: [] } as never })).not.toContain("ii-evidence");
  });
});

describe("ProposalRow (cpt-noter-component-ui-proposal-row)", () => {
  it("WAITING shows the title and Accept, Reject and Always for This Term…; EXPANDED shows every span and the count", () => {
    const out = html();
    for (const s of ["21 spans", "Accept", "Reject", "Always for This Term…"]) expect(out).toContain(s);
    expect(out).toContain('aria-expanded="false"');
    const open = html({ phase: "EXPANDED" });
    expect(open).toContain('aria-expanded="true"');
    expect(open).toContain("Showing 1 of 21 spans");
    expect(open).toContain("<del");
  });
  it("actions read Always for This Term…, Reject, Accept left to right, Accept last (DESIGN)", () => {
    const out = html();
    expect(out.indexOf("Always for This Term…")).toBeLessThan(out.indexOf(">Reject<"));
    expect(out.indexOf(">Reject<")).toBeLessThan(out.indexOf(">Accept<"));
  });
  it("a real core row, whose title has no span count, reads 14 transcripts · 21 spans after its reason", () => {
    const out = html(INITIAL, { row: { ...row, title: "Apply term “ostor” to 14 transcripts", reason: "You corrected it", spans: [], spans_total: 21 } as never });
    expect(out).toMatch(/ostor.*14.*You corrected it.*14 transcripts · 21 spans/);
    expect(html()).not.toContain("14 transcripts · 21 spans");
  });
  it("shows the time and the actor before the title", () => {
    const out = html();
    expect(out).toContain("10:52");
    expect(out.indexOf("job: evidence")).toBeLessThan(out.indexOf("Apply term"));
    expect(html(INITIAL, { row: { ...row, actor: null } as never })).not.toContain("job: evidence");
  });
  it("RULE_OPEN shows the rule text above the spans so it is the first thing seen", () => {
    const out = html({ phase: "RULE_OPEN" });
    expect(out.indexOf("Glossary rule: always write")).toBeLessThan(out.indexOf("<del"));
  });
  it("RULE_OPEN previews the rule with its variants and offers Save Rule", () => {
    const out = html({ phase: "RULE_OPEN" });
    expect(out).toContain("Glossary rule: always write ostor for o-store, o store. New calls use it at once.");
    expect(out).toContain("Save Rule");
    expect(out).not.toContain(">Accept<");
  });
  it("outcomes keep an Undo; a failure offers Try Again; out of date offers only Dismiss and shows the current text", () => {
    expect(html({ phase: "ACCEPTED", op: "accept" })).toMatch(/Accepted[\s\S]*Undo/);
    expect(html({ phase: "REJECTED", op: "reject" })).toContain("Rejected");
    expect(html({ phase: "FAILED", op: "accept" })).toMatch(/Couldn’t apply[\s\S]*Try Again/);
    const stale = html({ phase: "OUT_OF_DATE", open: true }, { current: "Later text" });
    expect(stale).toContain("The item changed since");
    expect(stale).toContain("Now: Later text");
    expect(stale).toContain("Dismiss");
    expect(stale).not.toContain(">Accept<");
  });
  it("A, R, T, Return and U act only on the row itself and only where the state allows", () => {
    const p = props();
    key(p, "KeyA");
    expect(p.onDecide).toHaveBeenLastCalledWith("accept");
    key(p, "KeyR");
    expect(p.onDecide).toHaveBeenLastCalledWith("reject");
    key(p, "KeyT");
    expect(p.onRule).toHaveBeenCalledOnce();
    key(p, "Enter");
    expect(p.onToggle).toHaveBeenCalledOnce();
    key(p, "KeyA", { metaKey: true });
    key(p, "KeyA", { target: {} });
    expect(p.onDecide).toHaveBeenCalledTimes(2);
    const applying = props({ phase: "APPLYING", op: "accept" });
    key(applying, "KeyA");
    expect(applying.onDecide).not.toHaveBeenCalled();
    const done = props({ phase: "ACCEPTED", op: "accept" });
    key(done, "KeyU");
    expect(done.onUndo).toHaveBeenCalledOnce();
  });
  it("the buttons call the row's handlers", () => {
    const p = props({ phase: "RULE_OPEN" });
    (find(rendered(ProposalRow, p), (x) => x.label === "Save Rule").props.onAction as () => void)();
    expect(p.onSaveRule).toHaveBeenCalledOnce();
  });
});
