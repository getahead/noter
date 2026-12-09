import { describe, expect, it } from "vitest";
import type { ActivityView, ChangeRow, JobRunRow, ProposalRow } from "../../core/bindings";
import { activityState, actorOf, sectionsOf } from "./activity";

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
  it("shows no day log under Proposals: decisions cannot be told apart yet (contract gap)", () => {
    expect(sectionsOf(view(), "proposals")).toEqual({ failures: [], proposals: [prop], changes: [] });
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
