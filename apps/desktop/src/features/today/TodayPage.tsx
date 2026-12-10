// Today projects core-ranked cards, due work, proposals and completed items through the shared Items rows.
import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";

import type { Bridge } from "../../app/bridge/bridge";
import type { UiPrefs } from "../../core/bindings";
import { useWindow } from "../../app/use-window";
import { useAfter } from "../../app/use-after";
import { openReview } from "../items/review-banner";
import { ActionItemRow } from "../items/ActionItemRow";
import { Disclosure } from "../../ui/primitives/disclosure";
import { moveFocus } from "../../ui/primitives/roving";
import { positionOf, restorePosition } from "./position";
import { t, untilNextDay } from "../../i18n/format";
import { EmptyState } from "../../ui/feedback/empty-state";
import { InlineBanner } from "../../ui/feedback/inline-banner";
import { Link } from "../../ui/primitives/link";
import { allowCalendar, CALENDAR_KEY, loadToday, openCalendarSettings, READ_KEY } from "./actions";
import { useToday } from "./cache";
import { expandLive, calendarState, cards, isExpanded, nothingOpen, proposalPreview, reviewLine, weekCards } from "./model";
import { openSpan } from "../items/evidence";
import { proposalKey } from "../activity/activity";
import { ProposalRow } from "./ProposalRow";
import { navigate } from "../shell/navigate";
import { UpcomingCallCard } from "./UpcomingCallCard";
import "./today.css";

/** A pointer press outside a focusable Today row ends keyboard focus recovery for that row. */
export function shouldClearFocusedRow(target: EventTarget | null, root: Pick<HTMLElement, "contains"> | null): boolean {
  const element = target instanceof Element ? target : null;
  const row = element?.closest<HTMLElement>("[data-item-id]");
  const control = element?.closest("button, a[href], input, select, textarea, [tabindex]:not([tabindex='-1'])");
  return !row || !control || !root?.contains(row);
}

// @cpt-begin:cpt-noter-state-ui-today-calendar:p1:inst-date
/** Refresh the Today projection when its configured calendar day rolls over or the window returns. */
export function watchTodayDate(refresh: () => void, prefs: UiPrefs | undefined, focusTarget: Pick<Window, "addEventListener" | "removeEventListener"> = window) {
  let timer: ReturnType<typeof setTimeout>;
  const schedule = () => {
    timer = setTimeout(() => {
      refresh();
      schedule();
    }, untilNextDay(Date.now(), prefs));
  };
  const onFocus = () => refresh();
  schedule();
  focusTarget.addEventListener("focus", onFocus);
  return () => {
    clearTimeout(timer);
    focusTarget.removeEventListener("focus", onFocus);
  };
}
// @cpt-end:cpt-noter-state-ui-today-calendar:p1:inst-date

// @cpt-component:cpt-noter-component-screen-today:p1
// @cpt-dod:cpt-noter-dod-ui-today-dashboard:p1
// @cpt-dod:cpt-noter-dod-ui-today-items:p1
// @cpt-flow:cpt-noter-flow-ui-today-tick:p1
export function TodayPage({ bridge }: { bridge: Bridge }) {
  const view = useToday();
  const root = useRef<HTMLDivElement>(null);
  const position = positionOf(bridge);
  const read = useWindow(bridge, (s) => s.commands[READ_KEY]) ?? { state: "IDLE" };
  const ask = useWindow(bridge, (s) => s.commands[CALENDAR_KEY]);
  // the same read again when what it shows can have changed: capture, setup or environment, and an item or call
  const ready = useWindow(bridge, (s) => s.status === "READY"); // the snapshot is the window's first command
  const prefs = useWindow(bridge, (s) => s.app?.prefs);
  const live = useWindow(bridge, (s) => s.whole.capture?.phase === "recording" || s.whole.capture?.phase === "paused");
  const capture = useWindow(bridge, (s) => s.whole.capture?.version);
  const env = useWindow(bridge, (s) => s.whole.environment);
  const items = useWindow(bridge, (s) => s.entities.item);
  const settings = useWindow(bridge, (s) => s.whole.settings);
  const calls = useWindow(bridge, (s) => s.entities.call);
  // @cpt-begin:cpt-noter-algo-ui-today-project:p1:inst-refresh
  // @cpt-begin:cpt-noter-state-ui-today-calendar:p1:inst-settings
  // @cpt-begin:cpt-noter-state-ui-today-calendar:p1:inst-date
  // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-refresh
  useEffect(() => void (ready && loadToday(bridge)), [bridge, ready, capture, env, settings, items, calls]);
  useEffect(() => {
    if (!ready) return;
    return watchTodayDate(() => void loadToday(bridge), prefs);
  }, [bridge, ready, prefs?.time_zone]);
  // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-refresh
  // @cpt-end:cpt-noter-state-ui-today-calendar:p1:inst-date
  // @cpt-end:cpt-noter-state-ui-today-calendar:p1:inst-settings
  // @cpt-end:cpt-noter-algo-ui-today-project:p1:inst-refresh
  // @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-calendar
  const state = calendarState(read, view, ask?.state === "WAITING");
  // @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-calendar
  const showCalendarPrompt = state === "NOT_ASKED" || state === "ASKING";
  const calendarStillOff = state === "NOT_ASKED" && (ask?.state === "DONE" || ask?.state === "ERROR");
  const skeleton = useAfter(300, state === "LOADING" || (state === "ERROR" && read.state === "WAITING"));
  // the user's own open/closed choice by event id; the next call is the first card that is not live
  const [user, setUser] = useState<ReadonlyMap<string, boolean>>(position.expanded);
  const toggle = (id: string, now: boolean) => {
    position.expanded = new Map(position.expanded).set(id, !now);
    setUser(position.expanded);
  };
  const [doneOpen, setDoneOpen] = useState<boolean | undefined>(position.doneOpen);
  // @cpt-begin:cpt-noter-state-ui-today-calendar:p1:inst-retry
  const tryAgain = () => void loadToday(bridge);
  // @cpt-end:cpt-noter-state-ui-today-calendar:p1:inst-retry
  const review = view ? reviewLine(view) : null;
  const reviewFrom = review?.suggestedCalls ? t("today.review_from", { count: review.suggestedCalls }) : "";
  const proposals = view ? proposalPreview(view) : null;
  const day = view ? cards(view) : [];
  const next = day.findIndex((c) => c.variant !== "live" && c.variant !== "unmatched");
  const week = view ? weekCards(view) : [];
  const liveEvent = day.find((card) => card.variant === "live")?.event?.event_id;
  useEffect(() => {
    position.expanded = expandLive(position.expanded, liveEvent);
    setUser(position.expanded);
  }, [position, liveEvent]);

  // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-return
  useLayoutEffect(() => restorePosition(root.current, position));
  // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-return
  const rowKey = (event: KeyboardEvent<HTMLDivElement>) => {
    // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-tick
    if (moveFocus(event, "[data-item-id]", false)) return;
    // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-tick
    const target = event.target as HTMLElement;
    if (!target.matches("[data-item-id]") || event.metaKey || event.ctrlKey || event.altKey || event.nativeEvent.isComposing) return;
    if (event.key === " ") {
      event.preventDefault();
      // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-tick
      target.querySelector<HTMLElement>('[role="checkbox"], input[type="checkbox"]')?.click();
      // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-tick
    } else if (event.key === "Enter") {
      const item = view && [...view.due_without_call, ...view.done_today, ...view.today.flatMap((c) => [...c.items, ...c.questions, ...c.handed_off]), ...view.this_week.flatMap((c) => [...c.items, ...c.questions, ...c.handed_off])].find((it) => it.id === target.dataset.itemId);
      const span = item?.spans[0];
      if (span) {
        event.preventDefault();
        // @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-links
        void openSpan(bridge, span, "main-window-shell");
        // @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-links
      }
    }
  };
  const clearFocusedRowOnExit = (event: FocusEvent<HTMLDivElement>) => {
    const next = event.relatedTarget;
    if (next && !event.currentTarget.contains(next as Node)) {
      position.focused = null;
      position.group = undefined;
    }
  };
  useEffect(() => {
    const onPointerDown = (event: globalThis.PointerEvent) => {
      if (shouldClearFocusedRow(event.target, root.current)) {
        position.focused = null;
        position.group = undefined;
      }
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => document.removeEventListener("pointerdown", onPointerDown, true);
  }, [position]);
  // @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-return
  // @cpt-begin:cpt-noter-algo-ui-today-project:p1:inst-return
  // @cpt-begin:cpt-noter-algo-ui-today-project:p1:inst-layout
  return (
    <div ref={root} onKeyDown={rowKey} onBlur={clearFocusedRowOnExit} onFocus={(event) => {
      const row = (event.target as HTMLElement).closest<HTMLElement>("[data-item-id]");
      if (row) {
        position.focused = row.dataset.itemId!;
        position.group = row.closest<HTMLElement>("[data-today-group]")?.dataset.todayGroup;
        // only focus on the row itself moves the roving stop; a control inside a row is reached by Tab without making its row one
        if (event.target === row) {
          position.stop = { id: row.dataset.itemId!, group: position.group };
          root.current?.querySelectorAll<HTMLElement>("[data-item-id]").forEach((it) => { it.tabIndex = it === row ? 0 : -1; });
        }
      }
    }} className="td" data-component="cpt-noter-component-screen-today">
      {/* @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-regions */}
      {review && (
        <section data-region="TD-R8" className="td-review">
          <div>
            <strong>{review.count > 0
              ? review.unnamed > 0
                ? t("today.review_summary_unnamed", { items: t("today.review_items", { count: review.count }), calls: reviewFrom, speakers: t("today.unnamed", { count: review.unnamed }) })
                : t("today.review_summary", { items: t("today.review_items", { count: review.count }), calls: reviewFrom })
              : review.unnamed > 0
                ? t("today.review_speakers_only", { speakers: t("today.unnamed", { count: review.unnamed }) })
                : t("today.to_review")}</strong>
          </div>
          <div className="td-review__links">
            {review.calls.map((c) => <Link key={c.id} label={`${c.title} ›`} onAction={() => void openReview(bridge, c.id)} />)}
          </div>
        </section>
      )}
      {/* @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-regions */}
      {view && nothingOpen(view) && <EmptyState variant="first-use" icon="inbox" title={t("today.first_use_title")} body={t("today.first_use_body")} />}
      <section data-region="TD-R3" className="td-calendar" aria-label={t("today.title")}>
        {(showCalendarPrompt || state === "NO_CALLS") && <h2 className="td-h">{t("today.title")}</h2>}
        {skeleton && <div role="status" aria-label={t("today.loading")}><div className="td-skel" /><div className="td-skel" /></div>}
        {showCalendarPrompt && (
          <EmptyState
            variant="first-use"
            icon="calendar"
            title={t("today.not_asked_title")}
            body={t(calendarStillOff ? "today.calendar_still_off" : "today.not_asked_body")}
            actionLabel={live ? undefined : t("today.allow_calendar")}
            actionLoading={state === "ASKING"}
            onAction={() => void allowCalendar(bridge)}
            linkLabel={calendarStillOff ? t("today.open_settings") : undefined}
            onLink={() => void openCalendarSettings(bridge)}
          />
        )}
        {/* @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-failed */}
        {state === "ERROR" && <InlineBanner banner={{ id: "today-error", severity: "error", text: t("today.read_failed"), actions: [{ label: t("action.try_again"), onAction: tryAgain }] }} />}
        {/* @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-failed */}
        {/* @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-allowed */}
        {state === "NO_CALLS" && <p className="td-empty">{t("today.no_calls")}</p>}
        {state === "READY" && view && <h2 className="td-h">{t("today.title")} <span className="np-dim">{t("today.calls", { count: day.length })}</span></h2>}
        {/* @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-allowed */}
        {/* @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-cards */}
        {/* the live call card comes from live_call, so it shows whatever the calendar says */}
        {(state === "READY" ? day : day.filter((c) => c.variant === "live" || c.variant === "unmatched")).map((c, i) => (
          <UpcomingCallCard key={c.event?.event_id ?? "live"} bridge={bridge} card={c} expanded={isExpanded(c.event?.event_id ?? "", user, i === next)} next={i === next} onToggle={() => c.event && toggle(c.event.event_id, isExpanded(c.event.event_id, user, i === next))} />
        ))}
        {/* @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-cards */}
      </section>
      {week.length > 0 && state !== "DENIED" && state !== "NOT_ASKED" && (
        <section data-region="TD-R4" className="td-week">
          <h2 className="td-h">{t("today.this_week")}</h2>
          {week.map((c) => (
            <UpcomingCallCard key={c.event!.event_id} bridge={bridge} card={c} expanded={isExpanded(c.event!.event_id, user, false)} onToggle={() => toggle(c.event!.event_id, isExpanded(c.event!.event_id, user, false))} />
          ))}
        </section>
      )}
      {/* @cpt-begin:cpt-noter-flow-ui-today-review:p1:inst-regions */}
      {/* @cpt-begin:cpt-noter-algo-ui-today-project:p1:inst-empty */}
      {view && (
        <section data-region="TD-R5" data-today-group="due" className="td-due">
          <h2 className="td-h">{t("today.due")}</h2>
          {view.due_without_call.length === 0 ? <EmptyState variant="section" title={t("today.nothing_due")} /> : <div className="td-list np-card">{view.due_without_call.map((it) => <ActionItemRow key={it.id} bridge={bridge} item={it} variant="compact" />)}</div>}
        </section>
      )}
      {proposals && (
        <section data-region="TD-R6" className="td-proposals">
          <h2 className="td-h">{t("today.proposals")} <span className="np-dim">{t("today.count", { count: proposals.total })}</span></h2>
          {proposals.rows.length === 0 ? (
            <p className="td-empty">{t("today.nothing_waiting")}</p>
          ) : (
            <div className="td-props">
              {proposals.rows.map((p) => <ProposalRow key={p.id} proposal={p} onOpen={() => navigate({ section: "activity", key: proposalKey(p.id) })} />)}
            </div>
          )}
          <Link label={t("today.show_all_activity")} onAction={() => navigate({ section: "activity", key: "root" })} />
        </section>
      )}
      {view && (
        <section data-region="TD-R7" data-today-group="done" className="td-done">
          <Disclosure label={<>{t("today.done_today")} <span className="np-dim">{t("today.count", { count: view.done_today.length })}</span></>} open={doneOpen ?? view.done_today.length === 0} onAction={() => {
            position.doneOpen = !(doneOpen ?? view.done_today.length === 0);
            setDoneOpen(position.doneOpen);
          }} />
          {(doneOpen ?? view.done_today.length === 0) && (view.done_today.length === 0 ? <EmptyState variant="section" title={t("today.nothing_ticked")} /> : view.done_today.map((it) => <ActionItemRow key={it.id} bridge={bridge} item={it} variant="done" />))}
        </section>
      )}
      {/* @cpt-end:cpt-noter-algo-ui-today-project:p1:inst-empty */}
      {/* @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-regions */}
    </div>
  );
  // @cpt-end:cpt-noter-algo-ui-today-project:p1:inst-layout
  // @cpt-end:cpt-noter-algo-ui-today-project:p1:inst-return
  // @cpt-end:cpt-noter-flow-ui-today-review:p1:inst-return
}
