import { describe, expect, it, vi } from "vitest";
import type { ExternalGrant } from "../../core/bindings";
import { t } from "../../i18n/format";
import { copyInstructions, creationStep, INITIAL_CREATION, instructionsFor, lastUseText, listState, type Creation } from "./grants";

const prefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" } as never;
const grant = (o: Partial<ExternalGrant> = {}): ExternalGrant => ({ id: "grt_1", client_label: "Claude Code", access_level: "read", rev: 1, created_at: 0, last_used_at: null, ...o });

describe("grant list state (cpt-noter-state-ui-external-agents-grant-list)", () => {
  it("is EMPTY for no grants, READY for some, LOAD_ERROR for a failed read", () => {
    expect(listState({ grants: [] })).toEqual({ phase: "EMPTY" });
    expect(listState({ grants: [grant()] })).toEqual({ phase: "READY", grants: [grant()] });
    expect(listState(null)).toEqual({ phase: "LOAD_ERROR" });
  });
});

describe("last use (cpt-noter-algo-ui-external-agents-load-pane)", () => {
  it("reads Never used until the core reports a last use, then today with its time or its day and time", () => {
    const now = Date.UTC(2026, 11, 11, 15, 0);
    expect(lastUseText(grant(), prefs, now)).toBe("Never used");
    expect(lastUseText(grant({ last_used_at: Date.UTC(2026, 11, 11, 9, 30) }), prefs, now)).toBe("last used today 09:30");
    expect(lastUseText(grant({ last_used_at: Date.UTC(2026, 11, 9, 17, 5) }), prefs, now)).toMatch(/^last used Dec 9 17:05$/);
  });
});

describe("creation view (cpt-noter-state-ui-external-agents-creation-view)", () => {
  const form = creationStep(INITIAL_CREATION, { t: "open" });
  it("opens a form with Read as the default level", () => {
    expect(form).toEqual({ phase: "FORM", name: "", level: "read", error: null });
  });
  it("keeps the typed name and level through a refusal and shows its error", () => {
    const typed = creationStep(creationStep(form, { t: "edit", name: "Claude Code" }), { t: "edit", level: "edit" });
    const creating = creationStep(typed, { t: "submit" });
    expect(creating).toEqual({ phase: "CREATING", name: "Claude Code", level: "edit" });
    expect(creationStep(creating, { t: "refused", error: "external.error.name" })).toEqual({ phase: "FORM", name: "Claude Code", level: "edit", error: "external.error.name" });
  });
  it("does not submit an empty name", () => {
    expect(creationStep(form, { t: "submit" })).toBe(form);
    expect(creationStep(creationStep(form, { t: "edit", name: "   " }), { t: "submit" }).phase).toBe("FORM");
  });
  it("reveals the token once and drops it on dismissal", () => {
    const creating = creationStep(creationStep(form, { t: "edit", name: "Codex" }), { t: "submit" });
    const shown = creationStep(creating, { t: "created", grant: grant({ client_label: "Codex" }), token: "secret-token" });
    expect(shown).toMatchObject({ phase: "REVEALED", token: "secret-token", copied: null, copyError: null });
    const closed = creationStep(shown, { t: "dismiss" });
    expect(closed).toEqual(INITIAL_CREATION);
    expect(JSON.stringify(closed)).not.toContain("secret-token");
  });
  it("discards the token of a submission that completes after the view closed", () => {
    const creating = creationStep(creationStep(form, { t: "edit", name: "Codex" }), { t: "submit" });
    const closed = creationStep(creating, { t: "dismiss" });
    expect(creationStep(closed, { t: "created", grant: grant(), token: "late" })).toEqual(INITIAL_CREATION);
  });
  it("tracks the copy result: failure keeps the content, the first success locks both copy controls", () => {
    const shown = creationStep(creationStep(creationStep(form, { t: "edit", name: "x" }), { t: "submit" }), { t: "created", grant: grant(), token: "tok" }) as Extract<Creation, { phase: "REVEALED" }>;
    expect(creationStep(shown, { t: "copy", client: "codex", result: "failed" })).toMatchObject({ copyError: "codex", copied: null });
    const retried = creationStep(creationStep(shown, { t: "copy", client: "codex", result: "failed" }), { t: "copy", client: "codex", result: "copied" });
    expect(retried).toMatchObject({ copyError: null, copied: "codex" });
  });
});

describe("connection instructions (cpt-noter-algo-ui-external-agents-copy-instructions)", () => {
  it("renders a separate template per client with the token and the keep-running advice", () => {
    const claude = instructionsFor("claude_code", "tok-1");
    const codex = instructionsFor("codex", "tok-1");
    for (const text of [claude, codex]) (expect(text).toContain("tok-1"), expect(text).toContain("noter-mcp"));
    expect(claude).not.toBe(codex);
    expect(claude).toContain("~/.claude.json");
    expect(codex).toContain("~/.codex/config.toml");
  });
  it("starts the bundled binary as noter-mcp --external SOCKET with the token in NOTER_MCP_TOKEN, naming the default socket and how to override it", () => {
    for (const text of [instructionsFor("claude_code", "tok-1"), instructionsFor("codex", "tok-1")]) {
      expect(text).toContain("NOTER_MCP_TOKEN");
      expect(text).not.toContain("NOTER_MCP_EXTERNAL_TOKEN");
      expect(text).toContain("--external");
      expect(text).toContain("Library/Application Support/Noter/run/core.sock");
      expect(text).toMatch(/shorter location/);
      expect(text).toContain("NOTER_MCP_SOCKET");
    }
    expect(instructionsFor("codex", "tok-1")).toContain('args = ["--external"');
  });
  it("puts the Claude token only in the user-scope JSON entry", () => {
    const text = instructionsFor("claude_code", "tok-1");
    const entryLine = text.split("\n").find((line) => line.includes("tok-1"))!;
    expect(JSON.parse(`{${entryLine}}`)).toEqual({
      noter: { type: "stdio", command: "/absolute/path/to/noter-mcp", args: ["--external"], env: { NOTER_MCP_TOKEN: "tok-1" } },
    });
    expect(text).toContain("top-level mcpServers object in ~/.claude.json");
    expect(text).toContain("replace its existing entry");
    expect(text).toContain("choose a unique name");
    expect(text).not.toContain("claude mcp add");
  });
  it("updates the existing Codex table for a replacement and renames both tables for an additional grant", () => {
    const text = instructionsFor("codex", "tok-1");
    expect(text).toContain("replace the existing [mcp_servers.noter] and [mcp_servers.noter.env] tables");
    expect(text).toContain("choose a unique name in both table headings");
    expect(instructionsFor("codex", "tok-1")).toContain(
      '[mcp_servers.noter]\ncommand = "/absolute/path/to/noter-mcp"\nargs = ["--external"]\n[mcp_servers.noter.env]\nNOTER_MCP_TOKEN = "tok-1"',
    );
  });
  it("copies that client's instructions once; a clipboard failure is reported, never thrown", async () => {
    const write = vi.fn(async () => undefined);
    expect(await copyInstructions("codex", "tok-2", write)).toBe("copied");
    expect(write).toHaveBeenCalledWith(instructionsFor("codex", "tok-2"));
    expect(await copyInstructions("codex", "tok-2", async () => { throw new Error("denied"); })).toBe("failed");
  });
  it("warns that other apps can read the clipboard", () => {
    expect(t("external.copy_warning")).toMatch(/other apps on this mac can read the clipboard/i);
  });
});
