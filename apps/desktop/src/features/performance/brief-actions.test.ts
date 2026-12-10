import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Bridge } from "../../app/bridge/bridge";
import { briefState, closeBrief, copyBrief, endCopied, refreshMapping, openBrief, openIn, resetBrief, saveBrief } from "./brief-actions";

const scope = { period: "days7" as const, callType: null };
const ok = (data: unknown) => ({ status: "ok", data });
const err = (code: string) => ({ status: "error", error: { code } });
const deferred = <T,>() => { let resolve!: (v: T) => void; const promise = new Promise<T>((r) => (resolve = r)); return { promise, resolve }; };
const bridgeOf = (perfBrief: ReturnType<typeof vi.fn>, mapped = true) =>
  ({ act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfBrief, reposList: async () => ok({ mappings: mapped ? [{ id: "r1", key: "Noter", local_path: "/x", default_tool: "claude_code", path_exists: true }] : [] }) } }) as unknown as Bridge;
const preview = vi.fn(async (a: { action: { type: string } }) => ok(a.action.type === "preview" ? { path: "", markdown: "# Brief", opened_with: null } : { path: "/x/brief.md", opened_with: null }));

beforeEach(() => { resetBrief(); preview.mockClear(); });

describe("improvement brief store (cpt-noter-state-ui-performance-brief)", () => {
  it("opens PREPARING, then READY with the core's Markdown and a known mapping", async () => {
    const p = openBrief(bridgeOf(preview), scope);
    expect(briefState()).toMatchObject({ open: true, phase: "PREPARING" });
    await p;
    expect(preview).toHaveBeenCalledWith({ period: "days7", call_type: null, action: { type: "preview" } });
    expect(briefState()).toMatchObject({ phase: "READY", markdown: "# Brief", mapped: true, previewScope: scope });
  });
  it("without a Noter mapping the sheet is NO_MAPPING and keeps the preview", async () => {
    await openBrief(bridgeOf(preview, false), scope);
    expect(briefState()).toMatchObject({ phase: "NO_MAPPING", markdown: "# Brief", mapped: false });
  });
  it("a failed preview is FAILED with no Markdown and never reuses an older one", async () => {
    await openBrief(bridgeOf(preview), scope);
    await openBrief(bridgeOf(vi.fn(async () => err("internal"))), { ...scope, period: "days30" });
    expect(briefState()).toMatchObject({ phase: "FAILED", failed: "preview", markdown: null, previewScope: null });
  });
  it("Open in sends the exact action and closes on success; a missing mapping moves to NO_MAPPING and keeps the preview", async () => {
    const perf = vi.fn(async (a: { action: { type: string } }) => (a.action.type === "preview" ? ok({ path: "", markdown: "# Brief" }) : ok({ path: "", opened_with: "terminal" })));
    await openBrief(bridgeOf(perf), scope);
    await openIn(bridgeOf(perf), "codex");
    expect(perf).toHaveBeenLastCalledWith({ period: "days7", call_type: null, action: { type: "open_in", target: "codex" } });
    expect(briefState().open).toBe(false);
    await openBrief(bridgeOf(perf), scope);
    await openIn(bridgeOf(vi.fn(async () => err("repo_path_missing"))), "claude_code");
    expect(briefState()).toMatchObject({ open: true, phase: "NO_MAPPING", markdown: "# Brief" });
  });
  it("a launch failure keeps the preview and names the tool; no retry by itself", async () => {
    await openBrief(bridgeOf(preview), scope);
    const fail = vi.fn(async () => err("automation_denied"));
    await openIn(bridgeOf(fail), "claude_code");
    expect(fail).toHaveBeenCalledTimes(1);
    expect(briefState()).toMatchObject({ phase: "FAILED", failed: "open", tool: "claude_code", markdown: "# Brief" });
  });
  it("Save keeps the sheet: cancel changes nothing, a write failure is FAILED, success returns to READY", async () => {
    await openBrief(bridgeOf(preview), scope);
    await saveBrief(bridgeOf(vi.fn(async () => err("cancelled"))));
    expect(briefState()).toMatchObject({ phase: "READY", failed: null });
    await saveBrief(bridgeOf(vi.fn(async () => err("disk_full"))));
    expect(briefState()).toMatchObject({ phase: "FAILED", failed: "save", markdown: "# Brief" });
    await saveBrief(bridgeOf(preview));
    expect(briefState()).toMatchObject({ phase: "READY", failed: null });
  });
  it("Copy shows COPIED only after the write succeeds, a failure is FAILED copy, and the next copy works", async () => {
    await openBrief(bridgeOf(preview), scope);
    await copyBrief(async () => { throw new Error("denied"); });
    expect(briefState()).toMatchObject({ phase: "FAILED", failed: "copy" });
    const written: string[] = [];
    await copyBrief(async (text) => void written.push(text));
    expect(written).toEqual(["# Brief"]);
    expect(briefState().phase).toBe("COPIED");
  });
  it("the Copied feedback ends back at the settled phase, keeping the mapping state", async () => {
    await openBrief(bridgeOf(preview, false), scope);
    await copyBrief(async () => {});
    endCopied();
    expect(briefState().phase).toBe("NO_MAPPING");
    endCopied();
    expect(briefState().phase).toBe("NO_MAPPING");
  });
  it("a mapping added elsewhere enables Open in the same sheet once the readiness is reread", async () => {
    let mappings: unknown[] = [];
    const bridge = { act: (_k: string, _c: string, run: () => unknown) => run(), core: { perfBrief: preview, reposList: async () => ok({ mappings }) } } as unknown as Bridge;
    await openBrief(bridge, scope);
    expect(briefState()).toMatchObject({ phase: "NO_MAPPING", mapped: false });
    await refreshMapping(bridge);
    expect(briefState().phase).toBe("NO_MAPPING");
    mappings = [{ id: "r1", key: "noter", local_path: "/x", default_tool: "claude_code", path_exists: true }];
    await refreshMapping(bridge);
    expect(briefState()).toMatchObject({ phase: "READY", mapped: true, markdown: "# Brief" });
  });
  it("closing ignores a late preview", async () => {
    const late = deferred<unknown>();
    const p = openBrief(bridgeOf(vi.fn(() => late.promise as never)), scope);
    closeBrief();
    late.resolve(ok({ path: "", markdown: "# late" }));
    await p;
    expect(briefState()).toMatchObject({ open: false, markdown: null });
  });
});
