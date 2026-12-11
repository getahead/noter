import { describe, expect, it } from "vitest";

import type { BriefResult } from "../../core/bindings";
import { briefArgs, briefFailure, canOpen, previewFor } from "./brief-model";

const scope = { period: "days7" as const, callType: null };
const result = (o: Partial<BriefResult> = {}): BriefResult => ({ path: "", markdown: "# Brief", opened_with: null, ...o });

describe("improvement brief rules (cpt-noter-state-ui-performance-brief)", () => {
  it("asks for the exact scope and action; All calls is a null call type", () => {
    expect(briefArgs(scope, { type: "preview" })).toEqual({ period: "days7", call_type: null, action: { type: "preview" } });
    expect(briefArgs({ period: "days30", callType: "planning" }, { type: "open_in", target: "codex" })).toEqual({ period: "days30", call_type: "planning", action: { type: "open_in", target: "codex" } });
  });
  it("a missing mapping moves to NO_MAPPING; a cancel changes nothing; other failures stay named FAILED", () => {
    expect(briefFailure("open", "repo_not_mapped")).toEqual({ phase: "NO_MAPPING", failed: null });
    expect(briefFailure("open", "repo_path_missing")).toEqual({ phase: "NO_MAPPING", failed: null });
    expect(briefFailure("save", "cancelled")).toEqual({ phase: "READY", failed: null });
    expect(briefFailure("open", "automation_denied")).toEqual({ phase: "FAILED", failed: "open" });
    expect(briefFailure("open", "no_link_handler")).toEqual({ phase: "FAILED", failed: "open" });
    expect(briefFailure("save", "disk_full")).toEqual({ phase: "FAILED", failed: "save" });
    expect(briefFailure("preview", "internal")).toEqual({ phase: "FAILED", failed: "preview" });
  });
  it("Open needs a preview of this scope and a valid mapping, and never while busy", () => {
    expect(canOpen({ phase: "READY", mapped: true, previewScope: scope, scope })).toBe(true);
    expect(canOpen({ phase: "COPIED", mapped: true, previewScope: scope, scope })).toBe(true);
    expect(canOpen({ phase: "NO_MAPPING", mapped: false, previewScope: scope, scope })).toBe(false);
    expect(canOpen({ phase: "READY", mapped: true, previewScope: { ...scope, period: "days30" }, scope })).toBe(false);
    expect(canOpen({ phase: "OPENING", mapped: true, previewScope: scope, scope })).toBe(false);
    expect(canOpen({ phase: "FAILED", mapped: true, previewScope: scope, scope })).toBe(true);
  });
  it("only the core's Markdown is a preview; an empty one is none", () => {
    expect(previewFor(result())).toBe("# Brief");
    expect(previewFor(result({ markdown: "" }))).toBeNull();
    expect(previewFor(result({ markdown: null }))).toBeNull();
  });
});
