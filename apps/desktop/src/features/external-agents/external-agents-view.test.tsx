import { renderToString } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { ExternalGrant } from "../../core/bindings";
import { find, rendered } from "../../ui/testing";
import { CreationBody, ExternalAgentsView, type CreationBodyProps, type ExternalAgentsViewProps } from "./ExternalAgentsPane";
import { creationStep, INITIAL_CREATION, listState, type Creation } from "./grants";

const prefs = { time_format: "h24", first_weekday: 1, time_zone: "UTC" } as never;
const grant = (o: Partial<ExternalGrant> = {}): ExternalGrant => ({ id: "grt_1", client_label: "Claude Code", access_level: "read", rev: 1, created_at: 0, last_used_at: null, ...o });
const management = { rows: {}, changeLevel: vi.fn(), revoke: vi.fn(), retryRefresh: vi.fn() };
const view = (state: ExternalAgentsViewProps["state"], o: Partial<ExternalAgentsViewProps> = {}) =>
  renderToString(<ExternalAgentsView management={management} state={state} mode="cloud_allowed" prefs={prefs} onAdd={vi.fn()} onRetry={vi.fn()} onPrivacy={vi.fn()} {...o} />);

describe("ExternalAgentsView (cpt-noter-component-ui-external-agents-pane)", () => {
  it("LOADING shows neither rows nor the empty state", () => {
    const out = view({ phase: "LOADING" });
    expect(out).not.toContain("No external agents connected");
    expect(out).not.toContain("Claude Code");
  });
  it("EMPTY offers Add Grant… and the Privacy audit link", () => {
    const out = view(listState({ grants: [] }));
    for (const s of ["No external agents connected", "Add Grant…", "What left this Mac ›", "Every result an external agent received is listed in Settings"]) expect(out).toContain(s);
  });
  it("READY shows each grant's name, level, privacy mode, sensitive-data status and last use", () => {
    const out = view(listState({ grants: [grant(), grant({ id: "grt_2", client_label: "Codex", access_level: "delete", last_used_at: Date.UTC(2026, 11, 11, 9, 30) })] }), { mode: "local_only" });
    for (const s of ["Claude Code", "Codex", "Read, Edit and Delete", "Local only", "Sensitive data blocked", "Never used", "Add Grant…", "What left this Mac"]) expect(out).toContain(s);
    expect(out).toMatch(/last used Dec 11 09:30|last used today 09:30/);
    expect(out).toContain("Every result an external agent received is listed in Settings");
    expect(out.match(/>Revoke…</g)).toHaveLength(2);
    expect(out).toContain('aria-label="Level for Claude Code"');
  });
  it("a pending level change shows the confirmed value and disables both row actions", () => {
    const out = view(listState({ grants: [grant({ access_level: "edit" })] }), {
      management: { ...management, rows: { grt_1: { phase: "CHANGING_LEVEL" } } },
    });
    expect(out).toMatch(/<option value="edit" selected="">Read and Edit<\/option>/);
    expect(out).toMatch(/<select[^>]*disabled=""/);
    expect(out).toMatch(/<button[^>]*id="external-revoke-grt_1"[^>]*disabled=""/);
    expect(out).toContain('class="np-spin"');
  });
  it("LOAD_ERROR is an error banner that says so, and Try Again retries", () => {
    const onRetry = vi.fn();
    expect(view({ phase: "LOAD_ERROR" })).toContain("Couldn&#x27;t load external agents");
    expect(view({ phase: "LOAD_ERROR" })).toContain('data-component="cpt-noter-component-ui-inline-banner"');
    const tree = rendered(ExternalAgentsView, { management, state: { phase: "LOAD_ERROR" }, mode: "cloud_allowed", prefs, onAdd: vi.fn(), onRetry, onPrivacy: vi.fn() });
    const banner = find(tree, (p) => "banner" in p).props.banner as { actions: { label: string; onAction: () => void }[] };
    expect(banner.actions[0]!.label).toBe("Try Again");
    banner.actions[0]!.onAction();
    expect(onRetry).toHaveBeenCalledOnce();
  });
  it("the buttons call their handlers", () => {
    const onAdd = vi.fn();
    const onPrivacy = vi.fn();
    const tree = rendered(ExternalAgentsView, { management, state: listState({ grants: [grant()] }), mode: "cloud_allowed", prefs, onAdd, onRetry: vi.fn(), onPrivacy });
    (find(tree, (p) => p.label === "Add Grant…").props.onAction as () => void)();
    (find(tree, (p) => p.label === "What left this Mac ›").props.onAction as () => void)();
    expect(onAdd).toHaveBeenCalledOnce();
    expect(onPrivacy).toHaveBeenCalledOnce();
  });
});

describe("CreationBody (cpt-noter-state-ui-external-agents-creation-view)", () => {
  const handlers = { onEdit: vi.fn(), onSubmit: vi.fn(), onCopy: vi.fn() };
  const body = (creation: Creation, o: Partial<CreationBodyProps> = {}) => renderToString(<CreationBody creation={creation} {...handlers} {...o} />);
  const form = creationStep(INITIAL_CREATION, { t: "open" });
  const creating = creationStep(creationStep(form, { t: "edit", name: "Codex" }), { t: "submit" });
  const revealed = (extra: object = {}) => ({ ...creationStep(creating, { t: "created", grant: grant({ client_label: "Codex" }), token: "tok-secret" }), ...extra }) as Creation;

  it("each client's copy feedback sits in its own section, beside its Copy button", () => {
    const copied = body(revealed({ copied: "claude_code" }));
    expect(copied.indexOf("Copied the Claude Code instructions.")).toBeGreaterThan(copied.indexOf("Copy for Claude Code"));
    expect(copied.indexOf("Copied the Claude Code instructions.")).toBeLessThan(copied.indexOf("<h4", copied.indexOf("Copy for Claude Code")));
    const failed = body(revealed({ copyError: "codex" }));
    expect(failed.indexOf("select the text and copy it by hand")).toBeGreaterThan(failed.indexOf("Copy for Codex"));
    expect(failed.match(/select the text and copy it by hand/g)).toHaveLength(1);
  });
  it("the token is a wrapping field, not a single-line input", () => {
    expect(body(revealed())).toMatch(/<textarea[^>]*>tok-secret<\/textarea>/);
  });
  it("the form defaults to Read, offers the two other levels and explains that edits take effect directly", () => {
    const out = body(form);
    for (const s of ["Read", "Read and Edit", "Read, Edit and Delete", "take effect directly and appear in History", "Reads what the privacy mode allows", "Also deletes records"]) expect(out).toContain(s);
    expect(out).toMatch(/value="read"[^>]*checked|checked[^>]*value="read"/);
  });
  it("a refusal keeps the typed name and shows the error", () => {
    const out = body({ ...form, name: "My client", error: "external.error.create" } as Creation);
    expect(out).toContain("My client");
    expect(out).toContain("Couldn&#x27;t create the grant");
  });
  it("the token view shows the token once, separate instructions per client and the clipboard warning", () => {
    const out = body(revealed());
    for (const s of ["tok-secret", "Copy for Claude Code", "Copy for Codex", "other apps on this mac can read the clipboard", "keeps only a hash"]) expect(out.toLowerCase()).toContain(s.toLowerCase());
  });
  it("copy failure leaves the content selectable and says so; the first success disables both copy controls", () => {
    expect(body(revealed({ copyError: "codex" }))).toContain("select the text and copy it by hand");
    const done = body(revealed({ copied: "claude_code" }));
    expect(done).toContain("Copied the Claude Code instructions.");
    expect(done.match(/disabled=""/g)?.length ?? 0).toBeGreaterThanOrEqual(2);
  });
});
