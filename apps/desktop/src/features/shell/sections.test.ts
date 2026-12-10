import { describe, expect, it } from "vitest";

import { GROUPS, SECTIONS, navRoute, searchRoute, searchWords, sectionOf } from "./sections";

describe("sections", () => {
  it("lists the eight sections in the prototype's order and groups, ⌘1 to ⌘8", () => {
    expect(SECTIONS.map((s) => s.key)).toEqual(["today", "ask", "library", "people", "topics", "activity", "agents", "performance"]);
    expect(SECTIONS.map((s) => s.digit)).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    expect(GROUPS.map((g) => g.sections.length)).toEqual([2, 3, 3]);
    expect(GROUPS.map((g) => g.title)).toEqual([null, "group.library", "group.workspace"]);
  });

  it("finds a section by key", () => {
    expect(sectionOf("library").label).toBe("section.library");
  });

  it("routes the core's navigation requests to a section page, and leaves the other windows' targets alone", () => {
    expect(navRoute({ type: "activity" })).toEqual({ section: "activity", key: "root" });
    expect(navRoute({ type: "call_page", call_id: "call_1", tab: "summary" })).toEqual({ section: "library", key: "call:call_1:summary" });
    // evidence opens the Transcript on a span: it rides in the route so the page can highlight it
    expect(navRoute({ type: "call_page", call_id: "call_1", tab: "transcript", span: { call_id: "call_1", channel: null, t0_ms: 5, t1_ms: 9 } })).toEqual({ section: "library", key: "call:call_1:transcript:5:9" });
    expect(navRoute({ type: "person", person_id: "p1" })).toEqual({ section: "people", key: "person:p1" });
    expect(navRoute({ type: "topic", topic_id: "t1" })).toEqual({ section: "topics", key: "topic:t1" });
    expect(navRoute({ type: "item", item_id: "i1" })).toEqual({ section: "activity", key: "item:i1" });
    expect(["today", "ask", "agents", "performance"].map((type) => navRoute({ type } as never)?.section)).toEqual(["today", "ask", "agents", "performance"]);
    expect(navRoute({ type: "agents", agent_id: "agt_a" })).toEqual({ section: "agents", key: "agent:agt_a" });
    expect(navRoute({ type: "agents" })).toEqual({ section: "agents", key: "root" });
    expect(navRoute({ type: "settings", pane: "privacy" })).toBeNull();
    expect(navRoute({ type: "delete_old_audio" })).toBeNull();
    expect(navRoute({ type: "first_run" })).toBeNull();
  });

  it("opens the search results of the Library", () => {
    expect(searchRoute("zoom")).toEqual({ section: "library", key: "search:zoom" });
  });
});

describe("searchWords (the toolbar field follows a search route)", () => {
  it("reads the words back from a search route, colons included, and nothing from any other route", () => {
    expect(searchWords(searchRoute("websocket уведомления"))).toBe("websocket уведомления");
    expect(searchWords(searchRoute("VSTOR-9912: reconnect"))).toBe("VSTOR-9912: reconnect");
    expect(searchWords(searchRoute(""))).toBe("");
    expect(searchWords({ section: "library", key: "root" })).toBeNull();
    expect(searchWords({ section: "ask", key: "search:x" })).toBeNull();
  });
  it("a performance nav target with a call id lands on that call's page", () => {
    expect(navRoute({ type: "performance", call_id: "c1" })).toEqual({ section: "performance", key: "call:c1" });
    expect(navRoute({ type: "performance" })).toEqual({ section: "performance", key: "root" });
  });
});
