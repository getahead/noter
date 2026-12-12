// M2 history conformance (2.20): history_list, change_undo (partial undo too), change_redo and history_export answer
// the same on the fake and the real core — scopes, page shape, UndoResult and every typed error.
// @cpt-dod:cpt-noter-dod-core-history-undo-tests:p1
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { ChangeId, Core, HistoryListArgs } from "../../src/core/bindings";
import { exercised } from "../support/core";
import { ok, refused } from "../support/results";
import { openScenario, type Scenario } from "../support/scenario";
import { LIVE_CALL, PAST_CALL } from "../support/world-presets";
import { cancelNextSavePanel } from "./history-support";

let s: Scenario;
let main: Core;
beforeEach(() => {
  s = openScenario({ alsoRecord: exercised });
  main = s.core("main");
});
afterEach(async () => {
  await s.dispose();
});

const list = (over: Partial<HistoryListArgs> = {}) =>
  main.historyList({ target: { type: "all" }, actor: "all", job_id: null, from: null, to: null, page: {}, ...over });
const byChange = (change_id: ChangeId) => ({ target: { type: "change" as const, change_id } });

/** Renames the call and returns the change that logged it. */
async function rename(title: string): Promise<ChangeId> {
  const row = ok(await main.callsList({ filter: {}, sort: "newest", page: {} })).rows.find((r) => r.id === PAST_CALL)!;
  return ok(await main.callUpdate({ call_id: PAST_CALL, rev: row.rev, title })).change_id;
}

describe("history_list", () => {
  it("returns the page shape and filters by target and actor", async () => {
    const id = await rename("History A");
    const page = ok(await list());
    expect(page).toHaveProperty("rows");
    expect(page).toHaveProperty("next_cursor");
    const row = page.rows.find((r) => r.id === id)!;
    expect(row).toMatchObject({ actor: { type: "you" }, field: "title", after: "History A", status: "applied", undoable: true, redoable: false, batch_size: 1 });

    expect(ok(await list({ target: { type: "call", call_id: PAST_CALL } })).rows.some((r) => r.id === id)).toBe(true);
    expect(ok(await list({ target: { type: "call", call_id: "call_nobody" } })).rows).toEqual([]);
    expect(ok(await list({ actor: "you" })).rows.some((r) => r.id === id)).toBe(true);
    for (const actor of ["jobs", "models"] as const) expect(ok(await list({ actor })).rows.some((r) => r.id === id)).toBe(false);
  });

  // Both cores stamp change rows on a fixed clock here (the fake's world.now, the harness's fixture time), so two
  // changes share one instant: History and Activity list them by when they were written, newest first, not by luck.
  it("two changes at the same instant list newest first in History and Activity", async () => {
    const a = await rename("Same instant A");
    const b = await rename("Same instant B");
    const rows = ok(await list()).rows;
    const [first, second] = [rows.find((r) => r.id === b)!, rows.find((r) => r.id === a)!];
    // The real core stamps `at` with the wall clock until #1663 gives the store its clock; the order holds either way.
    if (s.target === "fake") expect(first.at).toBe(second.at);
    expect(rows.indexOf(first)).toBeLessThan(rows.indexOf(second));
    const mine = ok(await main.activityGet({ day: null, actor: "you" })).groups.flatMap((g) => g.changes.map((c) => c.id));
    expect(mine.indexOf(b)).toBeGreaterThanOrEqual(0);
    expect(mine.indexOf(b)).toBeLessThan(mine.indexOf(a));
  });

  it("pages newest first with a cursor", async () => {
    const a = await rename("First");
    const b = await rename("Second");
    const one = ok(await list({ page: { limit: 1 } }));
    expect(one.rows.map((r) => r.id)).toEqual([b]);
    expect(one.next_cursor).not.toBeNull();
    const two = ok(await list({ page: { limit: 1, cursor: one.next_cursor } }));
    expect(two.rows.map((r) => r.id)).toEqual([a]);
  });
});

describe("change_undo and change_redo", () => {
  it("undo then redo with the same handle returns exact counts and flips the row", async () => {
    const id = await rename("Undo me");
    expect(ok(await main.changeUndo(byChange(id)))).toMatchObject({ undone: 1, skipped_edited_later: 0 });
    const undone = ok(await list()).rows.find((r) => r.id === id)!;
    expect(undone).toMatchObject({ status: "undone", redoable: true });
    expect(ok(await main.changeRedo(byChange(id)))).toMatchObject({ undone: 1, skipped_edited_later: 0 });
  });

  // #1588: an undone row says when it was undone, after the change itself; a row that is not
  // undone (the fake's redone row; the core's redo writes a new applied row) has no undo time.
  it("an undone row carries the undo time and a row that is not undone has none", async () => {
    const id = await rename("Undo me at a time");
    const applied = ok(await list()).rows.find((r) => r.id === id)!;
    expect(applied.undone_at ?? null).toBeNull();
    ok(await main.changeUndo(byChange(id)));
    const undone = ok(await list()).rows.find((r) => r.id === id)!;
    expect(undone.undone_at).toBeGreaterThanOrEqual(applied.at);
    ok(await main.changeRedo(byChange(id)));
    for (const r of ok(await list()).rows) if (r.status !== "undone") expect(r.undone_at ?? null).toBeNull();
  });

  // #1647: a redo appends an applied row with the same summary and batch; the original stays undone with its undo
  // time. The original's handle then acts on the newest row of its chain, and both rows read the chain's state.
  it("a redo appends a row and the original handle acts on the newest row of its chain", async () => {
    const id = await rename("Chain");
    const at = ok(await list()).rows.find((r) => r.id === id)!;
    const row = async (change_id: ChangeId) => ok(await list()).rows.find((r) => r.id === change_id)!;
    ok(await main.changeUndo(byChange(id)));
    const undoneAt = (await row(id)).undone_at;

    expect(ok(await main.changeRedo(byChange(id)))).toMatchObject({ undone: 1, skipped_edited_later: 0 });
    const redone = ok(await list()).rows[0]!;
    expect(redone.id).not.toBe(id);
    expect(redone).toMatchObject({ summary: at.summary, batch_id: at.batch_id, status: "applied", undoable: true, redoable: false });
    expect(redone.undone_at ?? null).toBeNull();
    expect(await row(id)).toMatchObject({ status: "undone", undoable: false, redoable: false, undone_at: undoneAt });
    expect(refused(await main.changeRedo(byChange(id))).code).toBe("not_undone");

    expect(ok(await main.changeUndo(byChange(id)))).toMatchObject({ undone: 1 });
    expect(await row(redone.id)).toMatchObject({ status: "undone", undoable: false, redoable: true });
    expect((await row(redone.id)).undone_at).toEqual(expect.any(Number));
    expect(await row(id)).toMatchObject({ status: "undone", redoable: true, undone_at: undoneAt });
    expect(refused(await main.changeUndo(byChange(redone.id))).code).toBe("already_undone");

    expect(ok(await main.changeRedo(byChange(redone.id)))).toMatchObject({ undone: 1 });
    const again = ok(await list()).rows[0]!;
    expect(again).toMatchObject({ summary: at.summary, status: "applied", undoable: true });
    for (const old of [id, redone.id]) expect(await row(old)).toMatchObject({ status: "undone", redoable: false });
  });

  it("a redone batch keeps its size and undoes again as one batch", async () => {
    const set = ok(await main.callTagsSet({ call_ids: [LIVE_CALL, PAST_CALL], add: ["Chain"], remove: [] }));
    const batch = { target: { type: "batch" as const, batch_id: set.batch_id! } };
    ok(await main.changeUndo(batch));
    expect(ok(await main.changeRedo(batch))).toMatchObject({ undone: 2, skipped_edited_later: 0 });
    const rows = ok(await list({ batch_id: set.batch_id! })).rows;
    expect(rows.map((r) => r.status).sort()).toEqual(["applied", "applied", "undone", "undone"]);
    for (const r of rows) expect(r.batch_size).toBe(2);
    expect(ok(await main.changeUndo(batch))).toMatchObject({ undone: 2, skipped_edited_later: 0 });
    expect(ok(await list({ batch_id: set.batch_id! })).rows.every((r) => r.status === "undone")).toBe(true);
  });

  it("a batch with one row edited later reverses the rest and counts the kept row", async () => {
    const set = ok(await main.callTagsSet({ call_ids: [LIVE_CALL, PAST_CALL], add: ["Launch"], remove: [] }));
    const batch = { target: { type: "batch" as const, batch_id: set.batch_id! } };
    ok(await main.callTagsSet({ call_ids: [PAST_CALL], add: ["Later"], remove: [] }));
    expect(ok(await main.changeUndo(batch))).toMatchObject({ undone: 1, skipped_edited_later: 1 });
    const tags = async (call_id: string) => ok(await main.callGet({ call_id })).call.tags.map((t) => t.toLowerCase());
    expect(await tags(LIVE_CALL)).not.toContain("launch");
    expect(await tags(PAST_CALL)).toEqual(expect.arrayContaining(["launch", "later"]));
    // only the kept row is left, and it was edited later
    expect(refused(await main.changeUndo(batch)).code).toBe("edited_later");
    // redo applies the undone row again and leaves the kept one alone
    const previous = new Set(ok(await list()).rows.map((r) => r.id));
    expect(ok(await main.changeRedo(batch))).toMatchObject({ undone: 1, skipped_edited_later: 0 });
    expect(await tags(LIVE_CALL)).toContain("launch");
    const redone = ok(await list()).rows.filter((r) => !previous.has(r.id));
    expect(redone).toHaveLength(1);
    expect(redone[0].entity.id).toBe(LIVE_CALL);
    expect(await tags(PAST_CALL)).toEqual(expect.arrayContaining(["launch", "later"]));
  });

  it("undo and redo preserve a tag containing a comma and space", async () => {
    ok(await main.callTagsSet({ call_ids: [PAST_CALL], add: ["design, review"], remove: [] }));
    const before = ok(await main.callGet({ call_id: PAST_CALL })).call.tags;
    const changed = ok(await main.callTagsSet({ call_ids: [PAST_CALL], add: ["launch"], remove: [] }));
    const after = ok(await main.callGet({ call_id: PAST_CALL })).call.tags;
    ok(await main.changeUndo(byChange(changed.change_id)));
    expect(ok(await main.callGet({ call_id: PAST_CALL })).call.tags).toEqual(before);
    ok(await main.changeRedo(byChange(changed.change_id)));
    expect(ok(await main.callGet({ call_id: PAST_CALL })).call.tags).toEqual(after);
  });

  it("every wrong state is its typed error", async () => {
    const missing = byChange("chg_missing" as ChangeId);
    expect(refused(await main.changeUndo(missing)).code).toBe("not_found");
    expect(refused(await main.changeRedo(missing)).code).toBe("not_found");

    const id = await rename("Errors");
    expect(refused(await main.changeRedo(byChange(id))).code).toBe("not_undone");
    ok(await main.changeUndo(byChange(id)));
    expect(refused(await main.changeUndo(byChange(id))).code).toBe("already_undone");
    await rename("Later edit");
    expect(refused(await main.changeRedo(byChange(id))).code).toBe("edited_later");

    ok(await main.callsDelete({ call_ids: [PAST_CALL] }));
    const tombstone = ok(await list()).rows.find((r) => r.entity.id === PAST_CALL && r.summary === "Deleted a call")!;
    expect(tombstone.undoable).toBe(false);
    expect(refused(await main.changeUndo(byChange(tombstone.id))).code).toBe("not_undoable");
  });
});

describe("history_export", () => {
  it("exports every scope and format and returns the file", async () => {
    await rename("Export me");
    const scopes = [
      { type: "call" as const, call_id: PAST_CALL },
      { type: "today" as const },
      { type: "last7_days" as const },
      { type: "last30_days" as const },
      { type: "period" as const, from: "2020-01-01", to: "2999-12-31" },
    ];
    for (const scope of scopes) for (const format of ["markdown", "json"] as const) {
      const done = ok(await main.historyExport({ scope, format }));
      expect(done.files).toBe(1);
      expect(done.path.endsWith(format === "json" ? ".json" : ".md")).toBe(true);
      if (s.target === "stdio") {
        const text = readFileSync(done.path, "utf8");
        if (format === "json") {
          const rows = JSON.parse(text) as Array<{ entity: { id: string }; after: string | null }>;
          expect(rows).toEqual(expect.arrayContaining([expect.objectContaining({ entity: expect.objectContaining({ id: PAST_CALL }), after: "Export me" })]));
        } else {
          expect(text).toContain("Export me");
        }
      }
    }
  });

  it("refuses a bad scope with invalid_input or not_found before any panel", async () => {
    const period = (from: string, to: string) => ({ scope: { type: "period" as const, from, to }, format: "markdown" as const });
    expect(refused(await main.historyExport(period("2026-10-17", "2026-10-16"))).code).toBe("invalid_input");
    expect(refused(await main.historyExport(period("2026-13-01", "2026-13-02"))).code).toBe("invalid_input");
    expect(refused(await main.historyExport(period("yesterday", "today"))).code).toBe("invalid_input");
    expect(refused(await main.historyExport({ scope: { type: "call", call_id: "call_nobody" }, format: "json" })).code).toBe("not_found");
  });

  it("a cancelled panel is cancelled", async () => {
    await cancelNextSavePanel(s);
    expect(refused(await main.historyExport({ scope: { type: "today" }, format: "markdown" })).code).toBe("cancelled");
  });
});

describe("call revisions", () => {
  it("call_get answers the live rev after a change, so an edit from the call page is not stale", async () => {
    await rename("History rev");
    const got = ok(await main.callGet({ call_id: PAST_CALL }));
    expect(got.call.title).toBe("History rev");
    ok(await main.callUpdate({ call_id: PAST_CALL, rev: got.call.rev, title: "Renamed again" }));
  });
});
