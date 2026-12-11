import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { ahead, ok, refused } from "../support/results";
import { openScenario, type Scenario } from "../support/scenario";
import { LIVE_CALL } from "../support/world-presets";

let s: Scenario;
beforeEach(() => {
  s = openScenario();
});
afterEach(async () => {
  await s.dispose();
});

describe("M6 external MCP contract", () => {
  it("scopes every grant command to Settings", async () => {
    const main = s.core("main");
    const attempts = [
      main.externalGrantList({}),
      main.externalGrantCreate({ client_label: "Editor", access_level: "read" }),
      main.externalGrantSetLevel({ grant_id: "grt_test", access_level: "edit", rev: 1 }),
      main.externalGrantRevoke({ grant_id: "grt_test" }),
    ];
    for (const result of await Promise.all(attempts)) {
      expect(result.status).toBe("error");
      if (result.status === "error") expect(result.error.code).toBe("window_not_allowed");
    }
  });

  it("returns a token only when creating a grant and checks level revisions", async () => {
    const settings = s.core("settings");
    const created = ahead(await settings.externalGrantCreate({ client_label: "Editor", access_level: "read" }));
    if (!created) return;

    const { grant, token } = created;
    expect(token).toBeTruthy();
    expect(grant).toMatchObject({ client_label: "Editor", access_level: "read", rev: 1, last_used_at: null });
    expect(ok(await settings.externalGrantList({})).grants).toEqual([grant]);
    expect(grant).not.toHaveProperty("token");
    expect(grant).not.toHaveProperty("token_hash");

    const args = { grant_id: grant.id, access_level: "edit" as const, rev: grant.rev };
    const changed = ok(await settings.externalGrantSetLevel(args));
    expect(changed).toEqual({ ...grant, access_level: "edit", rev: grant.rev + 1 });
    const error = refused(await settings.externalGrantSetLevel({ ...args, access_level: "delete" }));
    expect(error).toMatchObject({ code: "conflict", detail: { current_rev: changed.rev } });
    expect(ok(await settings.externalGrantList({})).grants).toEqual([changed]);

    ok(await settings.externalGrantRevoke({ grant_id: grant.id }));
    ok(await settings.externalGrantRevoke({ grant_id: grant.id }));
    expect(ok(await settings.externalGrantList({})).grants).toEqual([]);
  });

  it("trims and validates the name, keeps creation order, and a revoked or unknown grant is not found", async () => {
    const settings = s.core("settings");
    const named = ahead(await settings.externalGrantCreate({ client_label: "  Codex  ", access_level: "edit" }));
    if (!named) return;
    expect(named.grant.client_label).toBe("Codex");
    expect(refused(await settings.externalGrantCreate({ client_label: "   ", access_level: "read" }))).toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "client_label", rule: "required" } });
    expect(refused(await settings.externalGrantCreate({ client_label: "bad\nname", access_level: "read" }))).toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "client_label", rule: "invalid_format" } });
    const second = ok(await settings.externalGrantCreate({ client_label: "Claude Code", access_level: "read" }));
    expect(ok(await settings.externalGrantList({})).grants.map((g) => g.client_label)).toEqual(["Codex", "Claude Code"]);

    expect(refused(await settings.externalGrantRevoke({ grant_id: "grt_missing" })).code).toBe("not_found");
    ok(await settings.externalGrantRevoke({ grant_id: second.grant.id }));
    expect(refused(await settings.externalGrantSetLevel({ grant_id: second.grant.id, access_level: "edit", rev: 1 })).code).toBe("not_found");
    expect(refused(await settings.externalGrantSetLevel({ grant_id: "grt_missing", access_level: "edit", rev: 1 })).code).toBe("not_found");
  });

  it("reads a snapshot for a live call without opening a subscription", async () => {
    const main = s.core("main");
    const snapshot = ahead(await main.transcriptSnapshot({ call_id: LIVE_CALL }));
    if (!snapshot) return;
    expect(snapshot.call_id).toBe(LIVE_CALL);
    expect(snapshot.subscription_id).toBeNull();
    expect(snapshot.segments.length).toBeGreaterThan(0);
    expect(refused(await main.transcriptSnapshot({ call_id: "call_missing" })).code).toBe("not_found");
  });
});
