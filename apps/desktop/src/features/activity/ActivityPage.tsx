// Activity (⌘6): Needs attention, Waiting for you and the day log (prototype screen('activity')). A-1 reads and
// renders; deciding a proposal, undoing a batch and Maintenance arrive with A-2 to A-4.
import { useCallback, useEffect, useRef, useState } from "react";

import { useBridge } from "../../app/bridge/context";
import { useWindow } from "../../app/use-window";
import { afterTimer } from "../../app/use-after";
import type { ActivityView as View, ChangeRow as Change, UiPrefs } from "../../core/bindings";
import { t } from "../../i18n/format";
import { useSheet } from "../../ui/dialogs/host";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { PushButton } from "../../ui/primitives/push-button";
import { SegmentedControl } from "../../ui/primitives/segmented-control";
import { moveFocus } from "../../ui/primitives/roving";
import { ChangeRow } from "../history/ChangeRow";
import { groupByDay, sameTarget, undoTarget } from "../history/history";
import { holdUndo, runUndo, undoWorking, useUndo } from "../history/undo";
import "../history/history.css";
import { activityState, sectionsOf, type ActivityFilter, type ActivityState } from "./activity";
import { readActivity } from "./actions";

const FILTERS: { value: ActivityFilter; label: "history.all" | "activity.proposals" | "history.jobs" | "history.models" | "history.you" }[] = [
  { value: "all", label: "history.all" },
  { value: "proposals", label: "activity.proposals" },
  { value: "jobs", label: "history.jobs" },
  { value: "models", label: "history.models" },
  { value: "you", label: "history.you" },
];

// @cpt-dod:cpt-noter-dod-ui-activity-proposals:p6
// @cpt-component:cpt-noter-component-screen-activity:p6
export function ActivityPage({ filter, setFilter }: { filter: ActivityFilter; setFilter: (f: ActivityFilter) => void }) {
  const bridge = useBridge();
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const strip = useUndo();
  const sheets = useSheet();
  const [data, setData] = useState<{ filter: ActivityFilter; view: View } | null>(null);
  const [failedFor, setFailedFor] = useState<ActivityFilter | null>(null);
  const [late, setLate] = useState(false);
  const [exported, setExported] = useState<string | null>(null);
  const token = useRef(0);

  const load = useCallback(async () => {
    const mine = ++token.current;
    const res = await readActivity(bridge, filter);
    // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
    if (mine !== token.current) return; // a newer filter's read supersedes this one
    // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-preserve
    if (res.status === "ok") (setFailedFor(null), setData({ filter, view: res.data }));
    else setFailedFor(filter);
  }, [bridge, filter]);
  const reload = useRef(load);
  reload.current = load;
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-open
  useEffect(() => void load(), [load]);
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-open
  useEffect(() => () => void (reload.current = () => Promise.resolve()), []);

  const loaded = data?.filter === filter;
  const failed = failedFor === filter;
  useEffect(() => afterTimer(300, !loaded && !failed, setLate), [loaded, failed]);
  const sections = loaded ? sectionsOf(data.view, filter) : { failures: [], proposals: [], changes: [] };
  const state = activityState({ loaded, failed, sections, filtered: filter !== "all" });

  const reverse = (row: Change, mode: "undo" | "redo") => {
    if (undoWorking()) return;
    holdUndo({ target: undoTarget(row), message: row.summary, mode, refresh: () => reload.current() });
    void runUndo(bridge);
  };
  // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-export
  const exportLog = () => sheets.open("export-log", { bridge, onExported: setExported });
  // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-export
  if (!prefs) return null;
  return (
    <ActivityView
      state={state}
      late={late}
      sections={sections}
      prefs={prefs}
      filter={filter}
      exported={exported}
      busyTarget={strip?.phase === "WORKING" ? strip.target : null}
      onFilter={(f) => setFilter(f as ActivityFilter)}
      onExport={exportLog}
      // @cpt-begin:cpt-noter-flow-ui-activity-browse:p6:inst-log-retry
      onRetry={() => void load()}
      // @cpt-end:cpt-noter-flow-ui-activity-browse:p6:inst-log-retry
      onReverse={reverse}
    />
  );
}

export interface ActivityViewProps {
  state: ActivityState;
  late: boolean;
  sections: ReturnType<typeof sectionsOf>;
  prefs: UiPrefs;
  filter: ActivityFilter;
  exported: string | null;
  busyTarget: Parameters<typeof sameTarget>[0] | null;
  onFilter: (f: string) => void;
  onExport: () => void;
  onRetry: () => void;
  onReverse: (row: Change, mode: "undo" | "redo") => void;
  now?: number;
}

/** The page's markup for a read state; data and commands stay with `ActivityPage`. */
export function ActivityView(p: ActivityViewProps) {
  const { state, sections, prefs } = p;
  const groups = groupByDay(sections.changes, p.now ?? Date.now(), prefs);
  const filterName = t(FILTERS.find((f) => f.value === p.filter)!.label).toLowerCase();
  return (
    <section data-component="cpt-noter-component-screen-activity" data-state={state.toLowerCase()} className="pc-hist" aria-label={t("activity.title")}>
      <div className="pc-hist__filters">
        <SegmentedControl variant="option" label={t("activity.filter")} items={FILTERS.map((f) => ({ value: f.value, label: t(f.label) }))} value={p.filter} onAction={p.onFilter} />
        {p.exported && <span className="np-dim pc-hist__count" role="status">{t("history.exported", { path: p.exported })}</span>}
        <span className="np-tb__spacer" />
        <PushButton label={t("history.export")} size="small" onAction={p.onExport} />
      </div>
      {state === "ERROR" && <InlineBanner banner={{ id: "activity-error", severity: "error", text: t("activity.log_error"), actions: [{ label: t("action.try_again"), onAction: p.onRetry }] }} />}
      {state === "LOADING" && p.late && (
        <div className="pc-skel" role="status" aria-label={t("activity.loading")}>
          {[0, 1, 2].map((i) => <div key={i} className="pc-skel__line" style={{ width: "90%" }} />)}
        </div>
      )}
      {state === "EMPTY" && <EmptyState variant="first-use" icon="inbox" title={t("activity.empty_log")} body={t("activity.empty_log_body")} />}
      {state === "FILTERED_EMPTY" && <EmptyState variant="filtered" title={t("activity.filter_empty", { filter: filterName })} />}
      {state === "READY" && (
        <div onKeyDown={(e) => moveFocus(e, ".pc-chg, .ac-prop", false)}>
          {sections.failures.length > 0 && (
            <div className="pc-hist__group" data-region="AC-R2">
              <h3 className="pc-hist__day">{t("activity.attention")}</h3>
              <ul className="pc-hist__list">
                {sections.failures.map((r, i) => (
                  <li key={r.id} className="pc-chg ac-prop" tabIndex={i === 0 ? 0 : -1}>
                    <span />
                    <div className="pc-chg__main"><span className="pc-chg__what">{t("activity.job_failed", { name: r.name })}</span></div>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {sections.proposals.length > 0 && (
            <div className="pc-hist__group" data-region="AC-R3">
              <h3 className="pc-hist__day">{t("activity.waiting")}</h3>
              <ul className="pc-hist__list">
                {sections.proposals.map((r) => (
                  <li key={r.id} className="pc-chg ac-prop" tabIndex={-1} data-component="cpt-noter-component-ui-proposal-row" data-variant="full">
                    <span />
                    <div className="pc-chg__main">
                      <span className="pc-chg__what">{r.title}</span>
                      <span className="pc-chg__meta">{[r.reason, t("activity.proposal_records", { count: r.count })].join(" · ")}</span>
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          )}
          {groups.map((g, gi) => (
            <div key={g.day} className="pc-hist__group" data-region="AC-R4">
              <h3 className="pc-hist__day">{g.day}</h3>
              <ul className="pc-hist__list">
                {g.rows.map((r, i) => (
                  <ChangeRow key={r.id} row={r} prefs={prefs} tabIndex={gi === 0 && i === 0 && !sections.failures.length && !sections.proposals.length ? 0 : -1} busy={p.busyTarget !== null && sameTarget(p.busyTarget, undoTarget(r))} onReverse={p.onReverse} />
                ))}
              </ul>
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
