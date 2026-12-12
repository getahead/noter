import { describe, expect, it, vi } from "vitest";
import type { ChangeRow, UiPrefs } from "../../core/bindings";
import { actorLabel, coalesce, entityLabel, fieldLabel, groupByDay, historyKey, historyState, jobsOf, readHistoryPages, sameTarget, undoneNote, undoTarget } from "./history";

const prefs: UiPrefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" };
const NOW = Date.UTC(2026, 10, 5, 12);
const row = (id: string, at: number, over: Partial<ChangeRow> = {}) => ({ id, at, actor: { type: "you" }, batch_id: null, batch_size: 1, ...over }) as ChangeRow;

describe("history (cpt-noter-flow-ui-history-undo-read)", () => {
  it("groups newest first as Today, Yesterday, then dates", () => {
    const g = groupByDay([row("a", NOW - 86_400_000 * 5), row("b", NOW), row("c", NOW - 86_400_000), row("d", NOW - 1000)], NOW, prefs);
    expect(g.map((x) => x.day)).toEqual(["Today", "Yesterday", "Oct 31"]);
    expect(g[0]!.rows.map((r) => r.id)).toEqual(["b", "d"]);
  });

  it("keys a read by target, actor and job", () => {
    const k = (a: "all" | "you", j: string | null) => historyKey({ type: "call", call_id: "c1" }, a, j);
    expect(k("all", null)).not.toBe(k("you", null));
    expect(k("all", null)).not.toBe(k("all", "job_1"));
    expect(historyKey({ type: "all" }, "all", null)).toBe("history:all:all:");
  });

  it("reads each cursor and discards a superseded filter answer", async () => {
    const calls: (string | undefined)[] = [];
    const pages = await readHistoryPages(async (cursor) => {
      calls.push(cursor);
      return calls.length === 1
        ? { status: "ok" as const, data: { rows: [row("new", NOW)], next_cursor: "older" } }
        : { status: "ok" as const, data: { rows: [row("old", NOW - 1)], next_cursor: null } };
    }, () => true);
    expect(calls).toEqual([undefined, "older"]);
    expect(pages?.rows.map((r) => r.id)).toEqual(["new", "old"]);

    let release!: (value: { status: "ok"; data: { rows: ChangeRow[]; next_cursor: string | null } }) => void;
    let current = 1;
    const stale = readHistoryPages(() => new Promise<{ status: "ok"; data: { rows: ChangeRow[]; next_cursor: string | null } }>((resolve) => (release = resolve)), () => current === 1);
    current = 2;
    release({ status: "ok", data: { rows: [row("stale", NOW)], next_cursor: null } });
    expect(await stale).toBeNull();
  });

  it("names the read state", () => {
    const s = (o: Partial<Parameters<typeof historyState>[0]>) => historyState({ loading: false, failed: false, rows: 0, filtered: false, ...o });
    expect(s({ loading: true })).toBe("LOADING");
    expect(s({ rows: 3 })).toBe("READY");
    expect(s({})).toBe("EMPTY");
    expect(s({ filtered: true })).toBe("FILTERED_EMPTY");
    expect(s({ failed: true, loading: true })).toBe("ERROR");
  });

  it("lists each job once and targets a batch by its id, a single change by its own", () => {
    const job = { type: "job", job_id: "job_1", name: "Reconcile" } as const;
    expect(jobsOf([row("a", 1, { actor: job }), row("b", 2, { actor: job }), row("c", 3)])).toEqual([{ id: "job_1", name: "Reconcile" }]);
    expect(undoTarget(row("a", 1, { batch_id: "bat_1", batch_size: 37 }))).toEqual({ type: "batch", batch_id: "bat_1" });
    expect(undoTarget(row("a", 1, { batch_id: "bat_1", batch_size: 1 }))).toEqual({ type: "change", change_id: "a" });
    expect(sameTarget({ type: "change", change_id: "a" }, { type: "change", change_id: "a" })).toBe(true);
    expect(sameTarget({ type: "change", change_id: "a" }, { type: "batch", batch_id: "a" })).toBe(false);
  });

  it("labels the actor", () => {
    expect(actorLabel(row("a", 1))).toBe("you");
    expect(actorLabel(row("a", 1, { actor: { type: "job", job_id: "j", name: "Reconcile" } }))).toBe("job: Reconcile");
    expect(actorLabel(row("a", 1, { actor: { type: "model", llm_run_id: "r", runtime: "claude_account", model: "m" } }))).toBe("model: Claude Code");
  });

  // #1065
  it("names a field in words and leaves out one it has no words for", () => {
    expect(fieldLabel("review_state")).toBe("Review");
    expect(fieldLabel("current_version_id")).toBe("Version");
    expect(fieldLabel("cleanup_progress")).toBeUndefined();
    // a settings section in words, never its snake_case key
    expect(fieldLabel("call_screen")).toBe("Call screen");
    expect(fieldLabel("menu_bar")).toBe("Menu bar");
    expect(fieldLabel("setup")).toBe("Setup");
    expect(fieldLabel(null)).toBeUndefined();
  });
});

it("cpt-noter-seq-call-page-check-evidence — Yesterday follows the local calendar after a short DST day", () => {
  const now = Date.parse("2026-03-30T00:15:00+02:00");
  const previous = row("a", Date.parse("2026-03-29T12:00:00+02:00"));
  expect(groupByDay([previous], now, { ...prefs, time_zone: "Europe/Berlin" })[0]?.day).toBe("Yesterday");
});

describe("coalesce (History rereads once per burst of call changes)", () => {
  /** A read that ends when the test says so. */
  function reads() {
    const ends: (() => void)[] = [];
    const run = vi.fn(() => new Promise<void>((resolve) => ends.push(resolve)));
    return { run, end: async () => (ends.shift()!(), await Promise.resolve(), await Promise.resolve()) };
  }

  it("101 rev changes while a read runs give one more read, not 101", async () => {
    const { run, end } = reads();
    const reread = coalesce(run);
    for (let i = 0; i < 101; i++) reread();
    expect(run).toHaveBeenCalledTimes(1);
    await end();
    expect(run).toHaveBeenCalledTimes(2); // the changes during the first read
    await end();
    expect(run).toHaveBeenCalledTimes(2); // nothing changed during the second
  });

  it("a change after the read ends starts a new read", async () => {
    const { run, end } = reads();
    const reread = coalesce(run);
    reread();
    await end();
    reread();
    expect(run).toHaveBeenCalledTimes(2);
  });

  it("a failed read still runs the one a change asked for", async () => {
    const run = vi.fn().mockRejectedValueOnce(new Error("read failed")).mockResolvedValue(undefined);
    const reread = coalesce(run);
    reread();
    reread();
    await vi.waitFor(() => expect(run).toHaveBeenCalledTimes(2));
  });
});

describe("groupByDay with the core's own today", () => {
  it("labels the core's day Today and the one before it Yesterday, whatever the browser clock says", () => {
    const at = Date.UTC(2026, 9, 16, 6);
    const later = Date.UTC(2030, 0, 1); // the browser clock
    const day = (rows: ChangeRow[], today?: string) => groupByDay(rows, later, prefs, today).map((g) => g.day);
    expect(day([row("a", at)])).not.toContain("Today");
    expect(day([row("a", at)], "2026-10-16")).toEqual(["Today"]);
    expect(day([row("a", at - 86_400_000)], "2026-10-16")).toEqual(["Yesterday"]);
  });
});

describe("entityLabel", () => {
  it("names a setting row Settings, and any other record by its own label", () => {
    expect(entityLabel({ kind: "setting", id: "settings", label: "settings" })).toBe("Settings");
    expect(entityLabel({ kind: "call", id: "c", label: "Backend sync" })).toBe("Backend sync");
  });
});

describe("undoneNote (cpt-noter-component-ui-change-row, undone)", () => {
  const at = Date.UTC(2026, 10, 5, 10, 53);
  it("says when you undid the change, in the user's clock", () => {
    expect(undoneNote(row("a", NOW, { status: "undone", undone_at: at }), prefs)).toBe("Undone by you at 10:53");
    expect(undoneNote(row("a", NOW, { status: "undone", undone_at: at }), { ...prefs, time_format: "h12" })).toMatch(/^Undone by you at 10:53\sAM$/);
  });
  it("keeps the words without a time when the core sends none", () => {
    expect(undoneNote(row("a", NOW, { status: "undone" }), prefs)).toBe("Undone by you");
    expect(undoneNote(row("a", NOW, { status: "undone", undone_at: null }), prefs)).toBe("Undone by you");
  });
  it("says nothing for an applied change", () => {
    expect(undoneNote(row("a", NOW, { status: "applied" }), prefs)).toBeUndefined();
  });
});
