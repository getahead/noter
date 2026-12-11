import { describe, expect, it } from "vitest";
import type { ProposalOutcome, ProposalRow } from "../../core/bindings";
import { INITIAL, canAct, ruleVariants, shownProposals, spanSummary, step, type RowState } from "./proposal";

const outcome = { applied: 21, batch_id: "bat_1" } as ProposalOutcome;
const run = (events: Parameters<typeof step>[1][], from: RowState = INITIAL) => events.reduce(step, from);

describe("step (cpt-noter-state-ui-activity-proposal)", () => {
  it("expands, collapses and opens the rule from WAITING", () => {
    expect(run([{ t: "toggle" }]).phase).toBe("EXPANDED");
    expect(run([{ t: "toggle" }, { t: "toggle" }]).phase).toBe("WAITING");
    expect(run([{ t: "rule" }]).phase).toBe("RULE_OPEN");
    expect(run([{ t: "toggle" }, { t: "rule" }]).phase).toBe("RULE_OPEN");
  });
  it("accepts and rejects through APPLYING, and a rule save accepts too", () => {
    expect(run([{ t: "apply", op: "accept" }]).phase).toBe("APPLYING");
    const accepted = run([{ t: "apply", op: "accept" }, { t: "done", outcome }]);
    expect(accepted).toMatchObject({ phase: "ACCEPTED", batch_id: "bat_1" });
    expect(run([{ t: "apply", op: "reject" }, { t: "done", outcome }]).phase).toBe("REJECTED");
    expect(run([{ t: "rule" }, { t: "apply", op: "rule" }, { t: "done", outcome }]).phase).toBe("ACCEPTED");
  });
  it("a stale revision goes OUT_OF_DATE and only Dismiss leaves it, to DISMISSED", () => {
    const stale = run([{ t: "apply", op: "accept" }, { t: "stale" }]);
    expect(stale.phase).toBe("OUT_OF_DATE");
    expect(canAct(stale, "accept")).toBe(false);
    expect(canAct(stale, "dismiss")).toBe(true);
    expect(run([{ t: "apply", op: "dismiss" }, { t: "done", outcome: null }], stale).phase).toBe("DISMISSED");
  });
  it("a failure keeps the operation so Try Again repeats only that one", () => {
    const failed = run([{ t: "apply", op: "reject" }, { t: "fail" }]);
    expect(failed).toMatchObject({ phase: "FAILED", op: "reject" });
    expect(canAct(failed, "retry")).toBe(true);
    expect(run([{ t: "retry" }], failed)).toMatchObject({ phase: "APPLYING", op: "reject" });
  });
  it("an outcome becomes LOGGED after its 10 s and returns to WAITING when undone", () => {
    const accepted = run([{ t: "apply", op: "accept" }, { t: "done", outcome }]);
    expect(run([{ t: "log" }], accepted).phase).toBe("LOGGED");
    expect(run([{ t: "undone" }], accepted).phase).toBe("WAITING");
    expect(run([{ t: "log" }, { t: "undone" }], accepted).phase).toBe("WAITING");
  });
  it("ignores events the state does not list, and a second apply while APPLYING", () => {
    const applying = run([{ t: "apply", op: "accept" }]);
    expect(run([{ t: "apply", op: "reject" }], applying)).toBe(applying);
    expect(run([{ t: "log" }])).toBe(INITIAL);
    expect(canAct(applying, "accept")).toBe(false);
  });
});

describe("shownProposals", () => {
  const p = (id: string) => ({ id }) as ProposalRow;
  it("keeps a decided row visible after the core's queue dropped it, and nothing once logged or dismissed", () => {
    const rows = { a: run([{ t: "apply", op: "accept" }, { t: "done", outcome }]), b: run([{ t: "apply", op: "accept" }, { t: "done", outcome }, { t: "log" }]), c: { ...INITIAL, phase: "DISMISSED" as const } };
    const retained = { a: p("a"), b: p("b"), c: p("c") };
    expect(shownProposals([p("x")], rows, retained).map((r) => r.id)).toEqual(["x", "a"]);
    expect(shownProposals([p("a")], rows, retained).map((r) => r.id)).toEqual(["a"]);
  });
});

describe("ruleVariants", () => {
  it("lists the glossary term's variants and spoken forms without repeats", () => {
    expect(ruleVariants({ variants_latin: ["o-store", "O-Store"], variants_cyrillic: [], spoken_forms: ["o store", "o-store"] })).toEqual(["o-store", "O-Store", "o store"]);
    expect(ruleVariants(undefined)).toEqual([]);
  });
});

describe("spanSummary", () => {
  const row = (o: Partial<ProposalRow>) => ({ title: "Apply term “ostor” to 14 transcripts", count: 14, spans_total: 21, ...o }) as ProposalRow;
  it("says how many spans in how many transcripts when the title does not", () => {
    expect(spanSummary(row({}))).toBe("14 transcripts · 21 spans");
    expect(spanSummary(row({ count: 1, spans_total: 1 }))).toBe("1 transcript · 1 span");
  });
  it("adds nothing when the title already carries the spans, or the proposal has none", () => {
    expect(spanSummary(row({ title: "Apply term “ostor” to 14 older transcripts · 21 spans" }))).toBeNull();
    expect(spanSummary(row({ spans_total: 0 }))).toBeNull();
    expect(spanSummary(row({ spans_total: undefined }))).toBeNull();
  });
});
