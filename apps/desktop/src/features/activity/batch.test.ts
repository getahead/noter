import { describe, expect, it, vi } from "vitest";
import type { Bridge } from "../../app/bridge/bridge";
import type { ChangeRow, HistoryListArgs } from "../../core/bindings";
import { BATCH_PAGE, readBatchPage, readKept } from "./batch";

const row = (id: string, entity: string, over: Partial<ChangeRow> = {}) => ({ id, entity: { id: entity, kind: "segment", label: entity }, ...over }) as ChangeRow;
/** A bridge whose history_list answers from `answer` and records the arguments. */
const bridgeFor = (answer: (a: HistoryListArgs) => unknown) => {
  const calls: HistoryListArgs[] = [];
  const bridge = { act: (_k: string, _c: string, run: () => unknown) => run(), core: { historyList: async (a: HistoryListArgs) => (calls.push(a), answer(a)) } } as unknown as Bridge;
  return { bridge, calls };
};
const ok = (rows: ChangeRow[], next: string | null = null) => ({ status: "ok", data: { rows, next_cursor: next } });

describe("readBatchPage", () => {
  it("asks for 50 changes of the batch and returns the next cursor", async () => {
    const { bridge, calls } = bridgeFor(() => ok([row("a", "e1")], "c2"));
    expect(await readBatchPage(bridge, "bat_1", "c1")).toEqual({ rows: [expect.objectContaining({ id: "a" })], next: "c2" });
    expect(calls[0]).toMatchObject({ batch_id: "bat_1", page: { cursor: "c1", limit: BATCH_PAGE } });
  });
  it("is null when the core cannot read it", async () => {
    expect(await readBatchPage(bridgeFor(() => ({ status: "error" })).bridge, "bat_1")).toBeNull();
  });
});

describe("readKept", () => {
  it("lists the user's later edits of the records the kept change ids name", async () => {
    const answer = vi.fn((a: HistoryListArgs) => a.batch_id ? ok([row("s5", "seg5"), row("s6", "seg6")], null) : ok([row("later5", "seg5"), row("other", "seg9")]));
    const { bridge, calls } = bridgeFor(answer);
    expect((await readKept(bridge, "bat_1", ["s5"]))?.map((r) => r.id)).toEqual(["later5"]);
    expect(calls.map((c) => c.actor)).toEqual(["all", "you"]);
  });
  it("follows pages, and reads nothing of the user when no id matches", async () => {
    const pages = [ok([row("s1", "r1")], "p2"), ok([row("s2", "r2")], null)];
    const { bridge, calls } = bridgeFor(() => pages.shift());
    expect(await readKept(bridge, "bat_1", ["nope"])).toEqual([]);
    expect(calls).toHaveLength(2);
  });
  it("is null when either read fails", async () => {
    expect(await readKept(bridgeFor(() => ({ status: "error" })).bridge, "bat_1", ["x"])).toBeNull();
    const first = [ok([row("s1", "r1")]), { status: "error" }];
    expect(await readKept(bridgeFor(() => first.shift()).bridge, "bat_1", ["s1"])).toBeNull();
  });
});
