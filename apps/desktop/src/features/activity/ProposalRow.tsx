// proposal-row (full variant, prototype C.proposalRow): a waiting proposal with its details, decisions and outcome.
// Return opens it; A, R and T act on it while it has focus. The core owns the decision; the row only shows its state.
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Bridge } from "../../app/bridge/bridge";
import type { ChangeRow, ConfidenceLevel, EvidenceSource, ProposalRow as Proposal, UiPrefs } from "../../core/bindings";
import { clock, t } from "../../i18n/format";
import { DiffView } from "../../ui/diff/DiffView";
import { PushButton } from "../../ui/primitives/push-button";
import { actorLabel } from "../history/history";
import { EvidenceRow } from "../items/ItemInspector";
import { canAct, spanSummary, type RowState } from "./proposal";

/** The outcome stays 10 s in Activity, paused while the pointer or focus is on the row. */
export const OUTCOME_MS = 10_000;

const SOURCE = { jira: "activity.evidence_source.jira", bitbucket: "activity.evidence_source.bitbucket", github: "activity.evidence_source.github", call: "activity.evidence_source.call" } as const satisfies Record<EvidenceSource, string>;
const CONFIDENCE = { high: "activity.evidence_confidence.high", medium: "activity.evidence_confidence.medium", low: "activity.evidence_confidence.low" } as const satisfies Record<ConfidenceLevel, string>;

export interface ProposalRowProps {
  /** Opens an evidence row's span; without it the span link is not drawn. */
  bridge?: Bridge;
  row: Proposal;
  state: RowState;
  prefs: UiPrefs | undefined;
  /** The target's text now, for an out-of-date row. */
  current: string | null;
  /** The variants the glossary rule would cover. */
  variants: string[];
  tabIndex: number;
  /** Take keyboard focus now: a Today link, or the row before this one left. */
  focus?: boolean;
  onToggle: () => void;
  onDecide: (op: "accept" | "reject") => void;
  onRule: () => void;
  onSaveRule: () => void;
  onDismiss: () => void;
  onRetry: () => void;
  onUndo: () => void;
  /** `hadFocus`: focus was inside the row, so the page moves it when the row leaves. */
  onLog: (hadFocus: boolean) => void;
}

// @cpt-component:cpt-noter-component-ui-proposal-row:p6
export function ProposalRow(p: ProposalRowProps) {
  const { row, state } = p;
  const [held, setHeld] = useState(false);
  const li = useRef<HTMLLIElement>(null);
  useEffect(() => void (p.focus && li.current?.focus()), [p.focus]);
  const decided = state.phase === "ACCEPTED" || state.phase === "REJECTED";
  // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-outcome
  // the handler is a new function each render: a ref keeps a re-render from restarting the 10 s
  const log = useRef(p.onLog);
  log.current = p.onLog;
  useEffect(() => {
    if (!decided || held) return;
    const id = setTimeout(() => log.current(!!li.current?.contains(globalThis.document?.activeElement ?? null)), OUTCOME_MS);
    return () => clearTimeout(id);
  }, [decided, held]);
  // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-outcome

  const onKey = (e: KeyboardEvent) => {
    if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey) return;
    // @cpt-begin:cpt-noter-flow-ui-activity-decide:p6:inst-expand
    const act = e.code === "Enter" ? p.onToggle : e.code === "KeyA" && canAct(state, "accept") ? () => p.onDecide("accept") : e.code === "KeyR" && canAct(state, "reject") ? () => p.onDecide("reject") : e.code === "KeyT" && row.term && canAct(state, "rule") ? p.onRule : e.code === "KeyU" && canAct(state, "undo") ? p.onUndo : null;
    // @cpt-end:cpt-noter-flow-ui-activity-decide:p6:inst-expand
    if (!act) return;
    e.preventDefault();
    act();
  };

  const open = state.phase === "EXPANDED" || state.phase === "RULE_OPEN" || !!state.open;
  const busy = state.phase === "APPLYING";
  const waiting = canAct(state, "accept");
  const spans = row.spans ?? [];
  // the evidence behind a proposal (a quote, its call span, the source and confidence) is read before Accept or Reject
  // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-inspect
  const evidence = row.evidence.length > 0 && (
    <ul className="ii-evidence-list">
      {row.evidence.map((e) => <EvidenceRow key={e.id} bridge={p.bridge} e={e} meta={t("activity.evidence_meta", { source: t(SOURCE[e.source]), confidence: t(CONFIDENCE[e.confidence]) })} />)}
    </ul>
  );
  // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-inspect
  return (
    <li
      ref={li}
      className="pc-chg ac-prop"
      data-component="cpt-noter-component-ui-proposal-row"
      data-variant="full"
      data-state={state.phase.toLowerCase()}
      tabIndex={p.tabIndex}
      aria-expanded={open}
      onKeyDown={onKey}
      onMouseEnter={() => setHeld(true)}
      onMouseLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      <span />
      <div className="pc-chg__main">
        <div className="pc-chg__line">
          <span className="pc-chg__time np-tnum">{clock(row.created_at, p.prefs)}</span>
          {row.actor && <span className="pc-chg__actor">{actorLabel({ actor: row.actor } as ChangeRow)}</span>}
          <span className="pc-chg__what">{row.title}</span>
          {row.editor && <span className="np-dim">{t("activity.edited_by", { who: row.editor.type === "you" ? t("history.actor_you") : t("history.jobs") })}</span>}
        </div>
        <div className="pc-chg__meta">{[row.reason, spanSummary(row) ?? (spans.length || row.spans_total ? null : t("activity.proposal_records", { count: row.count }))].filter(Boolean).join(" · ")}</div>
        {state.phase === "OUT_OF_DATE" && <div role="status">{t("activity.changed_since")}</div>}
        {state.phase === "FAILED" && <div role="status">{t("activity.cant_apply")}</div>}
        {decided && <div role="status">{t(state.phase === "ACCEPTED" ? "activity.accepted" : "activity.rejected")}</div>}
        {state.phase === "RULE_OPEN" && row.term && <div>{t("activity.rule_preview", { term: row.term, variants: p.variants.join(", ") })}</div>}
        {open && (
          <div className="ac-prop__details">
            {state.phase === "OUT_OF_DATE" && (
              <>
                {p.current !== null && <div>{t("activity.current_text", { text: p.current })}</div>}
                <div>{row.reason}</div>
              </>
            )}
            {spans.map((s, i) => <DiffView key={[s.call_id, s.t0_ms, i].join(":")} before={s.before} after={s.after} />)}
            {(row.spans_total ?? 0) > spans.length && <div className="np-dim">{t("activity.spans_shown", { shown: spans.length, total: row.spans_total ?? 0 })}</div>}
            {evidence}
          </div>
        )}
      </div>
      <div className="pc-chg__actions">
        {(waiting || (busy && state.op !== "dismiss")) && (
          <>
            {state.phase === "RULE_OPEN" ? (
              <PushButton label={t("activity.save_rule")} size="small" loading={busy} onAction={p.onSaveRule} />
            ) : (
              <>
                {row.term && <PushButton label={t("activity.always")} size="small" variant="quiet" disabled={busy} onAction={p.onRule} />}
                <PushButton label={t("activity.reject")} size="small" disabled={busy} onAction={() => p.onDecide("reject")} />
                <PushButton label={t("activity.accept")} size="small" disabled={busy} onAction={() => p.onDecide("accept")} />
              </>
            )}
          </>
        )}
        {state.phase === "OUT_OF_DATE" && <PushButton label={t("activity.dismiss")} size="small" onAction={p.onDismiss} />}
        {state.phase === "FAILED" && <PushButton label={t("action.try_again")} size="small" onAction={p.onRetry} />}
        {decided && <PushButton label={t("undo.undo")} size="small" onAction={p.onUndo} />}
      </div>
    </li>
  );
}
