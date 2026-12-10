import { describe, expect, it } from "vitest";
import type { ActivityView, ChangeRow, JobRunRow, ProposalRow } from "../../core/bindings";
import { activityState, actorOf, failureReason, focusAfter, mergeRows, oldestBefore, openOf, proposalOf, runningJobs, sectionsOf, settingsTargetFor, WINDOW } from "./activity";
import { createBridge } from "../../app/bridge/bridge";
import { FakeCore } from "../../core/fake/fake-core";
import { decide, loadActivity, readCurrent, readEarlier, readTerm, saveRule } from "./actions";

const run = { id: "run_1" } as JobRunRow;
const prop = { id: "chg_p" } as ProposalRow;
const change = { id: "chg_1" } as ChangeRow;
const view = (o: Partial<ActivityView> = {}): ActivityView => ({ day: "2026-12-09", needs_attention: [run], proposals: [prop], groups: [{ run: null, changes: [change], total: 1 }], ...o });

describe("actorOf", () => {
  it("maps the Proposals filter to actor all, never a new ActorFilter value", () => {
    expect(actorOf("proposals")).toBe("all");
    expect(actorOf("jobs")).toBe("jobs");
    expect(actorOf("you")).toBe("you");
  });
});

describe("sectionsOf", () => {
  it("shows failures and waiting proposals only for All, and the day log for the rest", () => {
    expect(sectionsOf(view(), "all")).toEqual({ failures: [run], proposals: [prop], changes: [change] });
    expect(sectionsOf(view(), "jobs")).toEqual({ failures: [run], proposals: [], changes: [change] });
    expect(sectionsOf(view(), "models")).toEqual({ failures: [], proposals: [], changes: [change] });
  });
  it("under Proposals the day log is the proposal decisions the core lists, nothing else", () => {
    const decision = { id: "chg_d" } as ChangeRow;
    expect(sectionsOf(view(), "proposals", [decision])).toEqual({ failures: [], proposals: [prop], changes: [decision] });
    expect(sectionsOf(view(), "proposals")).toEqual({ failures: [], proposals: [prop], changes: [] });
    expect(sectionsOf(view(), "all", [decision]).changes).toEqual([change]);
  });
});

describe("activityState", () => {
  const empty = { failures: [], proposals: [], changes: [] };
  it("tells loading, failed read, empty and filter-empty apart", () => {
    expect(activityState({ loaded: false, failed: false, sections: empty, filtered: false })).toBe("LOADING");
    expect(activityState({ loaded: false, failed: true, sections: empty, filtered: false })).toBe("ERROR");
    expect(activityState({ loaded: true, failed: false, sections: empty, filtered: false })).toBe("EMPTY");
    expect(activityState({ loaded: true, failed: false, sections: empty, filtered: true })).toBe("FILTERED_EMPTY");
    expect(activityState({ loaded: true, failed: false, sections: { ...empty, proposals: [prop] }, filtered: false })).toBe("READY");
  });
});


describe("loadActivity", () => {
  const open = async () => {
    const fake = new FakeCore({ window: "main" });
    const bridge = createBridge("main", fake);
    await bridge.open();
    return { fake, bridge };
  };
  it("returns the day's view, a failure, or nothing once superseded", async () => {
    const { fake, bridge } = await open();
    expect(await loadActivity(bridge, "all", () => true)).toMatchObject({ view: { proposals: expect.any(Array) } });
    expect(await loadActivity(bridge, "proposals", () => false)).toBeNull();
    fake.failNext("activity_get", "change_log_unreadable");
    expect(await loadActivity(bridge, "jobs", () => true)).toEqual({ failed: true });
    bridge.close();
  });
});

describe("proposal commands", () => {
  const open = async () => {
    const fake = new FakeCore({ window: "main" });
    const bridge = createBridge("main", fake);
    await bridge.open();
    return { fake, bridge, row: fake.world.proposals[0]! };
  };
  it("decide sends the shown revision and tells ok, stale and failed apart", async () => {
    const { fake, bridge, row } = await open();
    expect(await decide(bridge, { ...row, rev: row.rev + 5 }, "accept")).toEqual({ kind: "stale" });
    fake.failNext("proposal_decide", "internal");
    expect(await decide(bridge, row, "accept")).toEqual({ kind: "failed" });
    expect(await decide(bridge, row, "accept")).toMatchObject({ kind: "ok", outcome: { proposal: { id: row.id } } });
    bridge.close();
  });
  it("saveRule saves the rule of a term proposal and a non-term proposal fails", async () => {
    const { fake, bridge } = await open();
    const term = fake.world.proposals.find((p) => p.term)!;
    const plain = fake.world.proposals.find((p) => !p.term)!;
    expect((await saveRule(bridge, term)).kind).toBe("ok");
    expect(fake.world.glossary.terms.find((t) => t.term === term.term)?.always_apply).toBe(true);
    expect(await saveRule(bridge, plain)).toEqual({ kind: "failed" });
    expect(await readTerm(bridge, term.term!)).toMatchObject({ term: term.term });
    expect(await readTerm(bridge, "no such term")).toBeNull();
    bridge.close();
  });
  it("readCurrent reads the item text, and nothing for another target", async () => {
    const { fake, bridge } = await open();
    const item = fake.world.proposals.find((p) => p.target.kind === "item")!;
    expect(await readCurrent(bridge, item)).toEqual(expect.any(String));
    expect(await readCurrent(bridge, fake.world.proposals.find((p) => p.target.kind !== "item")!)).toBeNull();
    bridge.close();
  });
});

describe("failed jobs", () => {
  it("names the tracker failure and keeps any other code general", () => {
    expect(failureReason("tracker_unreachable")).toBe("activity.reason.tracker_unreachable");
    expect(failureReason("internal")).toBe("activity.reason.other");
    expect(failureReason(null)).toBe("activity.reason.other");
  });
  it("a job is running while a run of it is unfinished or was just started here", () => {
    const r = (job_id: string, status: string) => ({ job_id, status }) as JobRunRow;
    expect([...runningJobs({ a: r("j1", "running"), b: r("j2", "succeeded"), c: r("j3", "paused") }, new Set(["j9"]))].sort()).toEqual(["j1", "j3", "j9"]);
  });
});

describe("earlier days", () => {
  const at = (id: string, at: number) => ({ id, at }) as ChangeRow;
  it("merges pages by id, first copy winning, and reads before the oldest row shown", () => {
    expect(mergeRows([at("a", 5), at("b", 4)], [at("b", 9), at("c", 3)]).map((r) => [r.id, r.at])).toEqual([["a", 5], ["b", 4], ["c", 3]]);
    expect(oldestBefore([at("a", 5), at("b", 4)])).toBe(3);
    expect(oldestBefore([])).toBeNull();
    expect(WINDOW).toBe(50);
  });
});

describe("readEarlier", () => {
  it("reads one page of earlier days before the given time, continuing with its cursor", async () => {
    const fake = new FakeCore({ window: "main" });
    const bridge = createBridge("main", fake);
    await bridge.open();
    const page = await readEarlier(bridge, "all", Date.now() + 1);
    expect(page).toMatchObject({ rows: expect.any(Array) });
    fake.failNext("history_list", "change_log_unreadable");
    expect(await readEarlier(bridge, "jobs", Date.now(), "cur")).toBeNull();
    bridge.close();
  });
});

describe("A-5 helpers", () => {
  it("reads the proposal a Today link names from the route key, and nothing from any other key", () => {
    expect(proposalOf("proposal:chg_9")).toBe("chg_9");
    expect(proposalOf("root")).toBeNull();
    expect(proposalOf("item:itm_1")).toBeNull();
  });
  it("after a row leaves, focus goes to the next row, else the one before it, else nothing", () => {
    expect(focusAfter(["a", "b", "c"], "b")).toBe("c");
    expect(focusAfter(["a", "b", "c"], "c")).toBe("b");
    expect(focusAfter(["a"], "a")).toBeNull();
    expect(focusAfter(["a", "b"], "z")).toBeNull();
  });
  it("Open routes an item to the inspector, a call to its page and a person to theirs; other records have none", () => {
    const row = (kind: string, id: string) => ({ entity: { kind, id } }) as ChangeRow;
    expect(openOf(row("item", "itm_1"))).toBe("inspector");
    expect(openOf(row("call", "call_1"))).toEqual({ type: "call_page", call_id: "call_1", tab: "summary" });
    expect(openOf(row("person", "per_1"))).toEqual({ type: "person", person_id: "per_1" });
    expect(openOf(row("segment", "seg_1"))).toBeNull();
    expect(openOf(row("glossary", "gls_1"))).toBeNull();
  });
  it("a failed sync opens Knowledge Sources, any other failed job Maintenance", () => {
    const run = (kind: string, source_id?: string | null) => ({ kind, source_id }) as JobRunRow;
    expect(settingsTargetFor(run("source_sync", "src_9"))).toEqual({ type: "settings", pane: "knowledge_sources", source_id: "src_9" });
    expect(settingsTargetFor(run("source_sync"))).toEqual({ type: "settings", pane: "knowledge_sources", source_id: null });
    expect(settingsTargetFor(run("evidence_collection", "src_9"))).toEqual({ type: "settings", pane: "maintenance" });
  });
});
