// Reads behind a batch row: its members 50 at a time, and the user's later edits that a partial undo kept.
import type { Bridge } from "../../app/bridge/bridge";
import type { BatchId, ChangeId, ChangeRow, HistoryListArgs } from "../../core/bindings";

export const BATCH_PAGE = 50;

// @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-diff
/** One page of a batch's changes, or null when the core could not read it. */
export async function readBatchPage(bridge: Bridge, batch_id: BatchId, cursor?: string): Promise<{ rows: ChangeRow[]; next: string | null } | null> {
  const res = await bridge.act("activity:batch", "history_list", () => bridge.core.historyList({ target: { type: "all" }, actor: "all", batch_id, page: { ...(cursor ? { cursor } : {}), limit: BATCH_PAGE } }));
  return res.status === "ok" ? { rows: res.data.rows, next: res.data.next_cursor } : null;
}
// @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-diff

async function allRows(bridge: Bridge, args: Omit<HistoryListArgs, "page">): Promise<ChangeRow[] | null> {
  const rows: ChangeRow[] = [];
  let cursor: string | undefined;
  do {
    const res = await bridge.act("activity:kept", "history_list", () => bridge.core.historyList({ ...args, page: { ...(cursor ? { cursor } : {}), limit: 100 } }));
    if (res.status !== "ok") return null;
    rows.push(...res.data.rows);
    cursor = res.data.next_cursor ?? undefined;
  } while (cursor);
  return rows;
}

// @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-kept
/** The user's later edits of the records a partial undo kept: the kept ids name batch rows, their records name the edits. */
export async function readKept(bridge: Bridge, batch_id: BatchId, skipped: ChangeId[]): Promise<ChangeRow[] | null> {
  const members = await allRows(bridge, { target: { type: "all" }, actor: "all", batch_id });
  if (!members) return null;
  const records = new Set(members.filter((r) => skipped.includes(r.id)).map((r) => r.entity.id));
  if (!records.size) return [];
  const mine = await allRows(bridge, { target: { type: "all" }, actor: "you" });
  return mine && mine.filter((r) => records.has(r.entity.id));
}
// @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-kept
