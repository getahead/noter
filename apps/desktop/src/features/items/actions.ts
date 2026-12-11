// The commands behind an item row. Each sends the item's current `rev` and the wanted state, writes what the core
// returns into the window store, and leaves what the row shows (outcome, error, draft) in `local.ts`.
// A failure shows its named error and no success; the draft stays where the user can fix it.
import type { Bridge } from "../../app/bridge/bridge";
import { applyRecord } from "../../app/store/window-store";
import type { ErrorCode, ItemKind, ItemMutation, ItemView, ReviewDecision, UndoTarget } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";
import { holdUndo } from "../history/undo";
import { localOf, patchLocal } from "./local";
import { draftOf, draftPatch, draftValid, type Draft } from "./review";
import type { EvidenceView, ItemPatch } from "../../core/bindings";
import { loadOutputs } from "../call-page/outputs-actions";

const ACCEPTED_MS = 4000;
const OUTCOME_MS = 10_000;
const SAVED_MS = 2000;

const ERRORS: Partial<Record<ErrorCode, MsgKey>> = { conflict: "items.err.conflict", invalid_input: "items.err.invalid", not_found: "items.err.gone" };
export const errorText = (code: ErrorCode) => t(ERRORS[code] ?? "items.err.other");

/** The item as the store holds it now (an edit or an event may have moved its `rev` since the row last rendered). */
const current = (bridge: Bridge, item: ItemView): ItemView => bridge.store.getState().entities.item[item.id] ?? item;
const changeOf = (m: ItemMutation): UndoTarget => ({ type: "change", change_id: m.change_id });

/** Seed a row-provided item once, without replacing an equally new store record on every refresh. */
export function rememberItem(bridge: Bridge, item: ItemView): void {
  bridge.store.setState((s) => {
    const held = s.entities.item[item.id];
    return held && held.rev >= item.rev ? s : applyRecord(s, "item", item);
  });
}

/** `item_get`: the core's current item into the store, after a conflict or an undo. */
export const refresh = (bridge: Bridge, id: string) => bridge.act(`item:get:${id}`, "item_get", () => bridge.core.itemGet({ item_id: id }), { entity: "item" });

// @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-error
// @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-failure
/** A refused command: its named error stays on the row, no success status; a conflict reads the item again. */
async function failed(bridge: Bridge, id: string, code: ErrorCode, local: Parameters<typeof patchLocal>[1] = {}) {
  patchLocal(id, { ...local, error: errorText(code) });
  // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-error
  if (code === "conflict") await refresh(bridge, id);
  // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-error
}
// @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-failure
// @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-error

// @cpt-flow:cpt-noter-flow-ui-items-review:p1
/** `items_list` for the call, page by page, every row into the store by identity. */
export async function loadItems(bridge: Bridge, callId: string): Promise<ItemView[]> {
  const all: ItemView[] = [];
  let cursor: string | undefined;
  do {
    // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-list
    const res = await bridge.act(`items:list:${callId}`, "items_list", () => bridge.core.itemsList({ filter: { call_id: callId }, page: cursor ? { cursor } : {} }));
    // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-list
    if (res.status !== "ok") break;
    all.push(...res.data.rows);
    bridge.store.setState((s) => res.data.rows.reduce((acc, r) => applyRecord(acc, "item", r), s));
    cursor = res.data.next_cursor ?? undefined;
  } while (cursor);
  return all;
}

const OUTCOME: Record<ReviewDecision, MsgKey | null> = { accept: "items.outcome.accepted", reject: "items.outcome.rejected", restore: null };

/** Accept, Reject or Restore one item; `text` replaces the outcome's wording (**Saved and accepted**). */
export async function review(bridge: Bridge, item: ItemView, decision: ReviewDecision, text?: MsgKey) {
  const it = current(bridge, item);
  const res = await bridge.act(`item:review:${it.id}`, "item_review", () => bridge.core.itemReview({ item_id: it.id, rev: it.rev, decision }), { entity: "item" });
  if (res.status !== "ok") {
    await failed(bridge, it.id, res.error.code);
    return res;
  }
  const key = text ?? OUTCOME[decision];
  // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-accept
  // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-reject
  // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-restore
  // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-accept
  // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-restore
  patchLocal(it.id, { error: undefined, retryAccept: undefined, outcome: key ? { text: t(key), target: changeOf(res.data), ms: decision === "accept" ? ACCEPTED_MS : OUTCOME_MS } : undefined });
  // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-restore
  // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-accept
  // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-restore
  // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-reject
  // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-accept
  holdUndo({ target: changeOf(res.data), message: t(key ?? "items.restore"), refresh: async () => { await refresh(bridge, it.id); } });
  return res;
}

/** ⇧A or Accept All: the suggestions of `kinds` (empty = every kind) as one batch, with one Undo for the returned batch. */
export async function reviewAll(bridge: Bridge, callId: string, kinds: ItemKind[]) {
  // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-all
  const res = await bridge.act(`items:review_all:${callId}`, "items_review_all", () => bridge.core.itemsReviewAll({ call_id: callId, kinds }));
  // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-all
  if (res.status !== "ok") return res;
  bridge.store.setState((s) => res.data.items.reduce((acc, r) => applyRecord(acc, "item", r), s));
  // @cpt-begin:cpt-noter-flow-ui-items-review:p1:inst-batch
  // the count is what the core returned; skipped items were not accepted
  if (res.data.batch_id && res.data.items.length)
    holdUndo({ target: { type: "batch", batch_id: res.data.batch_id }, message: t("items.accepted_n", { count: res.data.items.length }), refresh: () => void loadItems(bridge, callId) });
  // @cpt-end:cpt-noter-flow-ui-items-review:p1:inst-batch
  return res;
}

// @cpt-flow:cpt-noter-flow-ui-items-status:p1
/** The checkbox: the wanted state, never a toggle. Ticking a suggestion accepts it too. */
export async function setDone(bridge: Bridge, item: ItemView, done: boolean) {
  // @cpt-state:cpt-noter-state-ui-core-bridge-command:p1
  if (bridge.store.getState().commands[`item:done:${item.id}`]?.state === "WAITING") return;
  const it = current(bridge, item);
  const suggested = it.review === "suggested"; // read before the command: a fake core mutates the very record
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-done
  const res = await bridge.act(`item:done:${it.id}`, "item_set_done", () => bridge.core.itemSetDone({ item_id: it.id, rev: it.rev, done }), { entity: "item" });
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-done
  if (res.status !== "ok") return void (await failed(bridge, it.id, res.error.code));
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-result
  const key: MsgKey = suggested ? "items.outcome.accepted_done" : "items.outcome.done";
  patchLocal(it.id, { doneTarget: done ? changeOf(res.data) : undefined, error: undefined, outcome: done ? { text: t(key), target: changeOf(res.data), ms: OUTCOME_MS } : undefined });
  if (done) holdCompletion(bridge, it.id, changeOf(res.data), t(key));
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-result
}

/** **Yes, Landed**, **Done Another Way** or **Keep Open** (also Esc) on a handed-off item. */
export async function answerHandoff(bridge: Bridge, item: ItemView, answer: "landed" | "done_another_way" | "keep_open") {
  const it = current(bridge, item);
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-answer
  // @cpt-begin:cpt-noter-state-ui-items-completion:p1:inst-landed
  // @cpt-begin:cpt-noter-state-ui-items-completion:p1:inst-keep
  // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-handoff
  const res = await bridge.act(`item:handoff:${it.id}`, "item_answer_handoff_landed", () => bridge.core.itemAnswerHandoffLanded({ item_id: it.id, rev: it.rev, answer }), { entity: "item" });
  // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-handoff
  // @cpt-end:cpt-noter-state-ui-items-completion:p1:inst-keep
  // @cpt-end:cpt-noter-state-ui-items-completion:p1:inst-landed
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-answer
  if (res.status !== "ok") return void (await failed(bridge, it.id, res.error.code));
  patchLocal(it.id, { doneTarget: answer === "keep_open" ? undefined : changeOf(res.data), asking: undefined, error: undefined, outcome: answer === "keep_open" ? undefined : { text: t("items.outcome.done"), target: changeOf(res.data), ms: OUTCOME_MS } });
  if (answer !== "keep_open") holdCompletion(bridge, it.id, changeOf(res.data), t("items.outcome.done"));
}

/** **Reopen** on an item closed by evidence or answered in a call. */
export async function reopen(bridge: Bridge, item: ItemView) {
  const it = current(bridge, item);
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-reopen
  // @cpt-begin:cpt-noter-state-ui-items-completion:p1:inst-reopen
  // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-reopen
  // @cpt-begin:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-reopen
  const res = await bridge.act(`item:reopen:${it.id}`, "item_reopen", () => bridge.core.itemReopen({ item_id: it.id, rev: it.rev }), { entity: "item" });
  // @cpt-end:cpt-noter-state-ui-items-completion:p1:inst-reopen
  // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-reopen
  // @cpt-end:cpt-noter-flow-core-evidence-proposals-undo:p1:inst-undo-reopen
  // @cpt-begin:cpt-noter-flow-ui-activity-undo-batch:p6:inst-return
  if (res.status !== "ok") return void (await failed(bridge, it.id, res.error.code));
  patchLocal(it.id, { error: undefined, outcome: { text: t("items.outcome.reopened"), target: changeOf(res.data), ms: OUTCOME_MS } });
  holdUndo({ target: changeOf(res.data), message: t("items.outcome.reopened"), refresh: async () => { await refresh(bridge, it.id); } });
  // @cpt-end:cpt-noter-flow-ui-activity-undo-batch:p6:inst-return
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-reopen
}

/** **Add Action Item**: trimmed non-empty text, no owner (the core has none to default to yet; contract gap). Null when nothing was sent. */
export async function create(bridge: Bridge, callId: string, text: string) {
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-create
  if (!text.trim()) return null;
  return bridge.act(`item:create:${callId}`, "item_create", () => bridge.core.itemCreate({ call_id: callId, kind: "action_item", text: text.trim() }), { entity: "item" });
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-create
}

export type SaveResult = "ok" | "invalid" | "conflict" | "failed" | "partial";

// @cpt-algo:cpt-noter-algo-ui-items-save:p1
/** Save an edit draft: `item_edit` with the changed fields, then (inline review) `item_review accept` with the new rev. */
export async function saveDraft(bridge: Bridge, item: ItemView, draft: Draft, thenAccept: boolean): Promise<SaveResult> {
  const it = localOf(item.id).draftBase ?? item;
  if (!draftValid(draft)) return patchLocal(it.id, { error: errorText("invalid_input") }), "invalid";
  // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-save
  patchLocal(it.id, { phase: "saving", error: undefined });
  // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-save
  const patch = draftPatch(draft, it);
  if (Object.keys(patch).length) {
    // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-edit
    const res = await bridge.act(`item:edit:${it.id}`, "item_edit", () => bridge.core.itemEdit({ item_id: it.id, rev: it.rev, patch }), { entity: "item" });
    // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-edit
    if (res.status !== "ok") {
      // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-conflict
      // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-error
      // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-failed
      await failed(bridge, it.id, res.error.code, { phase: "editing", draft });
      if (res.error.code === "conflict") patchLocal(it.id, { draftBase: { ...current(bridge, it) } });
      // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-failed
      // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-error
      return res.error.code === "conflict" ? "conflict" : "failed";
      // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-conflict
    }
    holdUndo({ target: changeOf(res.data), message: t("items.outcome.saved"), refresh: async () => { await refresh(bridge, it.id); } });
  }
  // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-return
  // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-separate
  if (!thenAccept) return patchLocal(it.id, { phase: undefined, draft: undefined, draftBase: undefined, outcome: { text: t("items.outcome.saved"), target: null, ms: SAVED_MS } }), "ok";
  // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-separate
  // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-return
  return acceptSaved(bridge, it);
}

/** The second half of an inline save, and the retry after its acceptance failed: `item_review accept` on the saved item. */
export async function acceptSaved(bridge: Bridge, item: ItemView): Promise<SaveResult> {
  const id = item.id;
  // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-accept
  // @cpt-begin:cpt-noter-state-ui-items-review:p1:inst-saved
  const res = await review(bridge, item, "accept", "items.outcome.saved_accepted");
  // @cpt-end:cpt-noter-state-ui-items-review:p1:inst-saved
  // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-accept
  if (res.status === "ok") return patchLocal(id, { phase: undefined, draft: undefined, draftBase: undefined }), "ok";
  // @cpt-begin:cpt-noter-algo-ui-items-save:p1:inst-partial
  patchLocal(id, { phase: undefined, draft: undefined, draftBase: undefined, retryAccept: true, error: t("items.err.partial") });
  // @cpt-end:cpt-noter-algo-ui-items-save:p1:inst-partial
  return "partial";
}

/** **Undo** on a row's outcome: `change_undo` of the change the command returned, then the core's item again; nothing is rebuilt locally. */
export async function undoRow(bridge: Bridge, id: string, target: UndoTarget) {
  const outcome = localOf(id).outcome;
  const res = await bridge.act(`item:undo:${id}`, "change_undo", () => bridge.core.changeUndo({ target }));
  if (res.status !== "ok") return patchLocal(id, { outcome, error: errorText(res.error.code === "conflict" ? "conflict" : "internal") });
  // @cpt-begin:cpt-noter-flow-ui-items-status:p1:inst-return
  patchLocal(id, { outcome: undefined, doneTarget: undefined, error: undefined });
  await refresh(bridge, id); // the core's item again, with its prior review and handoff state
  const row = Array.from(globalThis.document?.querySelectorAll<HTMLElement>("[data-item-id]") ?? [])
    .find((element) => element.dataset.itemId === id);
  row?.focus(); // restore keyboard/native-menu context to the item the user just restored
  // @cpt-end:cpt-noter-flow-ui-items-status:p1:inst-return
  holdUndo({ target, mode: "redo", message: t("undo.undone", { count: res.data.undone }), refresh: () => refreshCompletion(bridge, id, target) });
}

export type EditResult = "ok" | "invalid" | "conflict" | "failed";

/** Item inspector edit: preserve the caller's base revision; a conflict reads the item again and the user saves anew. */
export async function editItem(bridge: Bridge, item: ItemView, patch: ItemPatch): Promise<EditResult> {
  // @cpt-begin:cpt-noter-flow-ui-items-evidence:p1:inst-edit
  const res = await bridge.act(`item:edit:${item.id}`, "item_edit", () => bridge.core.itemEdit({ item_id: item.id, rev: item.rev, patch }), { entity: "item" });
  // @cpt-end:cpt-noter-flow-ui-items-evidence:p1:inst-edit
  if (res.status === "ok") {
    holdUndo({ target: changeOf(res.data), message: t("items.outcome.saved"), refresh: async () => { await refresh(bridge, item.id); } });
    return "ok";
  }
  if (res.error.code === "conflict") await refresh(bridge, item.id);
  return res.error.code === "conflict" ? "conflict" : res.error.code === "invalid_input" ? "invalid" : "failed";
}

/** **Add Action Item**: null when the item was added and the section read again, else the error to show (the text stays). */
export async function addItem(bridge: Bridge, callId: string, text: string): Promise<string | null> {
  const res = await create(bridge, callId, text);
  if (!res) return errorText("invalid_input");
  if (res.status !== "ok") return errorText(res.error.code);
  await loadOutputs(bridge, callId); // the section lists the new row
  return null;
}

/** The inspector's `item_get`: the item lands in the store, its evidence is returned; null when the read failed. */
export async function loadDetail(bridge: Bridge, id: string): Promise<EvidenceView[] | null> {
  const res = await refresh(bridge, id);
  return res.status === "ok" ? res.data.evidence : null;
}

/** One inspector edit: null when saved, else the error text. */
export async function applyPatch(bridge: Bridge, item: ItemView, patch: ItemPatch): Promise<string | null> {
  const r = await editItem(bridge, item, patch);
  return r === "ok" ? null : errorText(r === "conflict" ? "conflict" : r === "invalid" ? "invalid_input" : "internal");
}

/** Inspector **Save**: text, Due and Linked issue as one edit of the changed fields; null when saved (nothing changed counts), else the error text. */
export async function saveFields(bridge: Bridge, item: ItemView, fields: Pick<Draft, "text" | "due" | "linked_issue">): Promise<string | null> {
  const draft = { ...draftOf(item), ...fields };
  if (!draftValid(draft)) return errorText("invalid_input");
  const patch = draftPatch(draft, item);
  return Object.keys(patch).length ? applyPatch(bridge, item, patch) : null;
}

async function refreshCompletion(bridge: Bridge, id: string, target: UndoTarget) {
  await refresh(bridge, id);
  const done = bridge.store.getState().entities.item[id]?.status === "done";
  patchLocal(id, { outcome: undefined, doneTarget: done ? target : undefined, error: undefined });
}

/** Completion shares History's keyboard Undo, while the row keeps its own persistent target. */
function holdCompletion(bridge: Bridge, id: string, target: UndoTarget, message: string) {
  // @cpt-begin:cpt-noter-flow-ui-today-tick:p1:inst-undo
  holdUndo({ target, message, refresh: () => refreshCompletion(bridge, id, target) });
  // @cpt-end:cpt-noter-flow-ui-today-tick:p1:inst-undo
}
