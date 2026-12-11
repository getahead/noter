// The pure part of a proposal row: its state machine, which rows stay visible after a decision and the rule's variants.
import type { BatchId, GlossaryTerm, ProposalOutcome, ProposalRow } from "../../core/bindings";
import { t } from "../../i18n/format";

export type Phase = "WAITING" | "EXPANDED" | "RULE_OPEN" | "APPLYING" | "ACCEPTED" | "REJECTED" | "FAILED" | "OUT_OF_DATE" | "LOGGED" | "DISMISSED";
export type Op = "accept" | "reject" | "dismiss" | "rule";
export interface RowState {
  phase: Phase;
  /** The operation in flight or failed: Try Again repeats exactly this one. */
  op?: Op;
  /** The details are open in FAILED or OUT_OF_DATE (the phase itself says so in WAITING, EXPANDED and RULE_OPEN). */
  open?: boolean;
  batch_id?: BatchId | null;
  applied?: number;
}
export type Ev =
  | { t: "toggle" }
  | { t: "rule" }
  | { t: "apply"; op: Op }
  | { t: "retry" }
  | { t: "done"; outcome: ProposalOutcome | null }
  | { t: "stale" }
  | { t: "fail" }
  | { t: "log" }
  | { t: "undone" };

export const INITIAL: RowState = { phase: "WAITING" };

export function step(s: RowState, e: Ev): RowState {
  const { phase } = s;
  switch (e.t) {
    case "toggle":
      if (phase === "WAITING") return { ...s, phase: "EXPANDED" };
      if (phase === "EXPANDED") return { ...s, phase: "WAITING" };
      return phase === "FAILED" || phase === "OUT_OF_DATE" ? { ...s, open: !s.open } : s;
    case "rule":
      return phase === "WAITING" || phase === "EXPANDED" ? { ...s, phase: "RULE_OPEN" } : s;
    case "apply":
      // dismissal is the one operation an out-of-date row still offers
      return phase === "WAITING" || phase === "EXPANDED" || phase === "RULE_OPEN" || (phase === "OUT_OF_DATE" && e.op === "dismiss") ? { phase: "APPLYING", op: e.op } : s;
    case "retry":
      return phase === "FAILED" ? { phase: "APPLYING", op: s.op } : s;
    case "done":
      if (phase !== "APPLYING") return s;
      if (s.op === "dismiss") return { phase: "DISMISSED" };
      return { phase: s.op === "reject" ? "REJECTED" : "ACCEPTED", op: s.op, batch_id: e.outcome?.batch_id ?? null, applied: e.outcome?.applied };
    case "stale":
      return phase === "APPLYING" ? { phase: "OUT_OF_DATE" } : s;
    case "fail":
      return phase === "APPLYING" ? { phase: "FAILED", op: s.op } : s;
    case "log":
      return phase === "ACCEPTED" || phase === "REJECTED" ? { ...s, phase: "LOGGED" } : s;
    case "undone":
      return phase === "ACCEPTED" || phase === "REJECTED" || phase === "LOGGED" ? INITIAL : s;
  }
}

/** Only listed actions are enabled. */
export function canAct(s: RowState, what: "accept" | "reject" | "rule" | "dismiss" | "retry" | "undo"): boolean {
  switch (what) {
    case "accept":
    case "reject":
    case "rule":
      return s.phase === "WAITING" || s.phase === "EXPANDED" || s.phase === "RULE_OPEN";
    case "dismiss":
      return s.phase === "OUT_OF_DATE";
    case "retry":
      return s.phase === "FAILED";
    case "undo":
      return s.phase === "ACCEPTED" || s.phase === "REJECTED";
  }
}

/** The core's waiting queue plus the rows whose decision the user can still undo; merged by id, never counted as waiting. */
export function shownProposals(queue: ProposalRow[], rows: Record<string, RowState>, retained: Record<string, ProposalRow>): ProposalRow[] {
  const ids = new Set(queue.map((p) => p.id));
  const kept = Object.values(retained).filter((p) => !ids.has(p.id) && (rows[p.id]?.phase === "ACCEPTED" || rows[p.id]?.phase === "REJECTED"));
  return [...queue, ...kept];
}

/** What the rule preview names: the glossary term's written variants and spoken forms, each once. */
export const ruleVariants = (term: Pick<GlossaryTerm, "variants_latin" | "variants_cyrillic" | "spoken_forms"> | undefined): string[] =>
  term ? [...new Set([...term.variants_latin, ...term.variants_cyrillic, ...term.spoken_forms])] : [];

// @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-details
/** "14 transcripts · 21 spans": `count` is the transcripts a proposal with spans touches. Empty when the title already says it (the prototype's titles do) or there are no spans. */
export function spanSummary(row: ProposalRow): string | null {
  const spans = row.spans_total ?? 0;
  if (spans <= 0 || new RegExp(`\\b${spans} spans?\\b`).test(row.title)) return null;
  return [t("activity.transcripts", { count: row.count }), t("activity.spans_n", { count: spans })].join(" · ");
}
// @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-details
