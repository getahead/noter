import { describe, expect, expectTypeOf, it } from "vitest";

import { laterNote, paneLabel, PANES, searchPanes } from "./search";

describe("searchPanes", () => {
  it("lists all 12 panes in their fixed order for empty or blank text", () => {
    expect(PANES).toHaveLength(12);
    expect(PANES[3]!.id).toBe("external_agents"); // after Models & Runtimes
    expect(searchPanes("")).toEqual({ kind: "all", panes: PANES });
    expect(searchPanes("   ")).toEqual({ kind: "all", panes: PANES });
  });

  it("matches the pane name, ignoring case", () => {
    const r = searchPanes("HOTKEYS");
    expect(r.kind).toBe("matches");
    expect(r.panes.map((p) => p.id)).toEqual(["hotkeys"]);
  });

  it("matches keywords as substrings and keeps the pane order", () => {
    // the prototype's keyword lists put "login" in General and Models & Runtimes
    expect(searchPanes("login").panes.map((p) => p.id)).toEqual(["general", "models_and_runtimes"]);
    expect(searchPanes("zoom").panes.map((p) => p.id)).toEqual(["privacy", "call_screen_and_menu_bar"]);
  });

  it("finds External Agents by its name and its keywords", () => {
    expect(searchPanes("external").panes.map((p) => p.id)).toEqual(["external_agents"]);
    expect(searchPanes("codex token grant").panes.map((p) => p.id)).toEqual(["external_agents"]);
  });

  it("matches a text that spans a name and its keywords, as the prototype joins them", () => {
    expect(searchPanes("transcription archive").panes.map((p) => p.id)).toEqual(["audio_and_transcription"]);
  });

  it("returns the empty state with the typed text when no pane matches", () => {
    expect(searchPanes("  qqqq ")).toEqual({ kind: "none", panes: [], text: "qqqq" });
  });
});

describe("settings pane labels", () => {
  it("keeps implemented panes out of the later-feature messages", () => {
    expect(paneLabel("models_and_runtimes")).toBe("Models & Runtimes");
    expect(paneLabel("repositories")).toBe("Repositories");
    expect(laterNote("knowledge_sources")).toBeTruthy();
    expectTypeOf<"models_and_runtimes" extends Parameters<typeof laterNote>[0] ? true : false>().toEqualTypeOf<false>();
  });
});
