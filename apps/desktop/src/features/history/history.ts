// The pure part of the History timeline: the read key, the day groups, the read state and the undo target of a row.
import type { ActorFilter, ChangeRow, EntityRef, HistoryTarget, UiPrefs, UndoTarget } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { clock, dayOf, shiftDay, shortDay, t } from "../../i18n/format";
import { runtimeLabel } from "../call-page/outputs-logic";

export type HistoryState = "LOADING" | "READY" | "EMPTY" | "FILTERED_EMPTY" | "ERROR";

const targetKey = (t: HistoryTarget) => (t.type === "all" ? "all" : `${t.type}:${Object.values(t)[1]}`);

/** The bridge command key of a read: one per target, actor and job, so a superseded read is told apart. */
export const historyKey = (target: HistoryTarget, actor: ActorFilter, jobId: string | null) => `history:${targetKey(target)}:${actor}:${jobId ?? ""}`;

// @cpt-flow:cpt-noter-flow-ui-history-undo-read:p1
/** Read pages for one filter and stop as soon as another read supersedes this one. */
export async function readHistoryPages<T extends { status: "ok"; data: { rows: ChangeRow[]; next_cursor: string | null } } | { status: "error" }>(
  read: (cursor?: string) => Promise<T>,
  current: () => boolean,
): Promise<{ rows: ChangeRow[]; failed: boolean } | null> {
  const rows: ChangeRow[] = [];
  let cursor: string | undefined;
  // @cpt-begin:cpt-noter-flow-ui-history-undo-read:p1:inst-read
  do {
    const page = await read(cursor);
    // @cpt-begin:cpt-noter-flow-ui-history-undo-read:p1:inst-filter
    if (!current()) return null;
    // @cpt-end:cpt-noter-flow-ui-history-undo-read:p1:inst-filter
    if (page.status !== "ok") return { rows: [], failed: true };
    rows.push(...page.data.rows);
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor);
  // @cpt-end:cpt-noter-flow-ui-history-undo-read:p1:inst-read
  return { rows, failed: false };
}

// @cpt-begin:cpt-noter-flow-ui-history-undo-read:p1:inst-open
/** One reread at a time: changes during a read ask for one more read when it ends, not one each. */
export function coalesce(run: () => Promise<unknown>): () => void {
  let running = false;
  let again = false;
  const go = (): void => {
    if (running) return void (again = true);
    running = true;
    again = false;
    const done = () => {
      running = false;
      if (again) go();
    };
    run().then(done, done);
  };
  return go;
}
// @cpt-end:cpt-noter-flow-ui-history-undo-read:p1:inst-open

// @cpt-begin:cpt-noter-flow-ui-history-undo-read:p1:inst-render
/** Newest first, grouped as Today, Yesterday, then dates. */
/** `today` is the core's own date when the read carries one (Activity); otherwise it comes from `now`. */
export function groupByDay(rows: ChangeRow[], now: number, prefs: UiPrefs, today = dayOf(now, prefs)): { day: string; rows: ChangeRow[] }[] {
  const groups: { key: string; day: string; rows: ChangeRow[] }[] = [];
  const yesterday = shiftDay(today, -1);
  for (const r of [...rows].sort((a, b) => b.at - a.at)) {
    const key = dayOf(r.at, prefs);
    let g = groups.find((x) => x.key === key);
    if (!g) groups.push((g = { key, day: key === today ? t("history.today") : key === yesterday ? t("history.yesterday") : shortDay(r.at, prefs), rows: [] }));
    g.rows.push(r);
  }
  return groups.map(({ day, rows }) => ({ day, rows }));
}
// @cpt-end:cpt-noter-flow-ui-history-undo-read:p1:inst-render

// @cpt-state:cpt-noter-state-ui-history-undo-read:p1
export function historyState(read: { loading: boolean; failed: boolean; rows: number; filtered: boolean }): HistoryState {
  // @cpt-begin:cpt-noter-state-ui-history-undo-read:p1:inst-error
  if (read.failed) return "ERROR";
  // @cpt-end:cpt-noter-state-ui-history-undo-read:p1:inst-error
  // @cpt-begin:cpt-noter-state-ui-history-undo-read:p1:inst-refilter
  if (read.loading) return "LOADING";
  // @cpt-end:cpt-noter-state-ui-history-undo-read:p1:inst-refilter
  // @cpt-begin:cpt-noter-state-ui-history-undo-read:p1:inst-ready
  if (read.rows) return "READY";
  // @cpt-end:cpt-noter-state-ui-history-undo-read:p1:inst-ready
  // @cpt-begin:cpt-noter-state-ui-history-undo-read:p1:inst-empty
  // @cpt-begin:cpt-noter-state-ui-history-undo-read:p1:inst-filtered
  return read.filtered ? "FILTERED_EMPTY" : "EMPTY";
  // @cpt-end:cpt-noter-state-ui-history-undo-read:p1:inst-filtered
  // @cpt-end:cpt-noter-state-ui-history-undo-read:p1:inst-empty
}

/** The jobs that made a change in these rows, for the job pop-up. */
export function jobsOf(rows: ChangeRow[]): { id: string; name: string }[] {
  const seen = new Map<string, string>();
  for (const r of rows) if (r.actor.type === "job") seen.set(r.actor.job_id, r.actor.name);
  return [...seen].map(([id, name]) => ({ id, name }));
}

/** The core's id of a row: its batch when it belongs to one, else the change; never a row index. */
export const undoTarget = (r: ChangeRow): UndoTarget => (r.batch_id && r.batch_size > 1 ? { type: "batch", batch_id: r.batch_id } : { type: "change", change_id: r.id });

export const sameTarget = (a: UndoTarget, b: UndoTarget) => JSON.stringify(a) === JSON.stringify(b);

export const actorLabel = (r: ChangeRow): string => (r.actor.type === "you" ? t("history.actor_you") : r.actor.type === "job" ? t("history.actor_job", { name: r.actor.name }) : r.actor.type === "external" ? r.actor.client_label : t("history.actor_model", { runtime: runtimeLabel(r.actor.runtime) }));

const FIELDS = new Set(["title", "call_type", "tags", "review_state", "text", "body", "status", "owner_person_id", "due_date", "topic_id", "current_version_id", "name", "person_id", "speakers", "prompt_md", "repos", "hotkeys", "general", "audio", "privacy", "runtimes", "copilot", "call_screen", "menu_bar", "today", "performance", "maintenance", "evidence", "updates", "setup"]);
/** A change's field in words (**Review**, **Version**); a field without words is left out, never shown as its column name (#1065). */
export const fieldLabel = (field: string | null): string | undefined => (field && FIELDS.has(field) ? t(`history.field.${field}` as MsgKey) : undefined);

/** An undone row's line: **Undone by you at 10:53**, or without the time when the core sends none (#1588); nothing for an applied row. */
export const undoneNote = (r: ChangeRow, prefs: UiPrefs | undefined): string | undefined =>
  r.status !== "undone" ? undefined : r.undone_at != null ? t("history.undone_by_you_at", { time: clock(r.undone_at, prefs) }) : t("history.undone_by_you");

/** What a row's record is called: a settings row is **Settings** (the core's label is its raw id), any other its own label. */
export const entityLabel = (e: EntityRef): string => (e.kind === "setting" ? t("history.settings") : e.label);
