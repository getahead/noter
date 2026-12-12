// The fake's external grants hold what the core's do (crates/noter-core/src/mcp/external.rs, noter-db/src/external_grants.rs):
// the token only in the create reply, trimmed and validated names, a revision check with the current one in the detail,
// an idempotent revoke that ends access, and a list in creation order without revoked grants.
import { afterEach, describe, expect, it } from "vitest";

import type { AuditEntry, Page } from "../bindings";
import { listExternalCommands } from "./external-discovery";
import { FakeCore } from "./fake-core";
import { authenticateExternal, seedExternalGrants } from "./handlers/external-grants";

const cores: FakeCore[] = [];
const settings = (world?: FakeCore["world"]) => {
  const fake = new FakeCore({ window: "settings", ...(world ? { world } : {}) });
  cores.push(fake);
  return fake;
};
afterEach(() => cores.splice(0).forEach((fake) => fake.dispose()));

type Created = { grant: { id: string; client_label: string; access_level: string; rev: number; created_at: number; last_used_at: number | null }; token: string };
const create = (fake: FakeCore, client_label = "Claude Code laptop", access_level = "read") => fake.invoke("external_grant_create", { client_label, access_level }) as Promise<Created>;
const list = async (fake: FakeCore) => ((await fake.invoke("external_grant_list", {})) as { grants: Created["grant"][] }).grants;

describe("fake external grants (cpt-noter-flow-core-external-mcp-grant)", () => {
  it("returns the token once, in the create reply, and never in a list, a level change or a revoke", async () => {
    const fake = settings();
    const { grant, token } = await create(fake);
    expect(token).toMatch(/^noter_test_\S+$/);
    expect(grant).toMatchObject({ client_label: "Claude Code laptop", access_level: "read", rev: 1, last_used_at: null });
    const changed = await fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "edit", rev: 1 });
    const replies = JSON.stringify([await list(fake), changed, await fake.invoke("external_grant_revoke", { grant_id: grant.id })]);
    expect(replies).not.toContain(token);
  });

  it("trims the name and refuses an empty one, a control character and an unknown level with the core's validation detail", async () => {
    const fake = settings();
    expect((await create(fake, "  Codex  ")).grant.client_label).toBe("Codex");
    await expect(create(fake, "   ")).rejects.toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "client_label", rule: "required" } });
    await expect(create(fake, "bad\nname")).rejects.toMatchObject({ code: "invalid_input", detail: { type: "validation", field: "client_label", rule: "invalid_format" } });
    await expect(create(fake, "Editor", "never")).rejects.toMatchObject({ code: "invalid_input" });
    expect(await list(fake)).toHaveLength(1);
  });

  it("lists grants in creation order", async () => {
    const fake = settings();
    for (const name of ["A", "B", "C"]) await create(fake, name);
    expect((await list(fake)).map((g) => g.client_label)).toEqual(["A", "B", "C"]);
  });

  it("changes the level by revision: it moves the revision on, and a stale one is a conflict that names the current revision", async () => {
    const fake = settings();
    const { grant } = await create(fake);
    expect(await fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "delete", rev: 1 })).toMatchObject({ access_level: "delete", rev: 2 });
    await expect(fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "read", rev: 1 })).rejects.toMatchObject({ code: "conflict", detail: { type: "conflict", current_rev: 2 } });
    expect((await list(fake))[0]).toMatchObject({ access_level: "delete", rev: 2 });
    await expect(fake.invoke("external_grant_set_level", { grant_id: "grt_missing", access_level: "read", rev: 1 })).rejects.toMatchObject({ code: "not_found" });
    await expect(fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "never", rev: 2 })).rejects.toMatchObject({ code: "invalid_input" });
  });

  it("revokes idempotently, hides the grant, and a revoked or unknown grant is not found", async () => {
    const fake = settings();
    const { grant } = await create(fake);
    await expect(fake.invoke("external_grant_revoke", { grant_id: "grt_missing" })).rejects.toMatchObject({ code: "not_found" });
    expect(await fake.invoke("external_grant_revoke", { grant_id: grant.id })).toEqual({});
    expect(await fake.invoke("external_grant_revoke", { grant_id: grant.id })).toEqual({});
    expect(await list(fake)).toEqual([]);
    await expect(fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "edit", rev: 1 })).rejects.toMatchObject({ code: "not_found" });
    await expect(fake.invoke("external_grant_revoke", {})).rejects.toMatchObject({ code: "invalid_input" });
  });

  it("a client's token works until the grant is revoked, and each use is the grant's last use", async () => {
    const fake = settings();
    const { grant, token } = await create(fake);
    expect(authenticateExternal(fake.world, "noter_test_wrong")).toBeNull();
    expect(authenticateExternal(fake.world, token, 1_790_000_123_000)).toMatchObject({ id: grant.id, last_used_at: 1_790_000_123_000 });
    expect((await list(fake))[0]).toMatchObject({ last_used_at: 1_790_000_123_000 });
    await fake.invoke("external_grant_revoke", { grant_id: grant.id });
    expect(authenticateExternal(fake.world, token)).toBeNull();
  });

  it("lists schemas for the current grant and refuses discovery in Local only", async () => {
    const fake = settings();
    const { grant, token } = await create(fake);
    const read = listExternalCommands(fake.world, token).commands;
    expect(read).toEqual(expect.arrayContaining([
      expect.objectContaining({ name: "item_get", args_schema: expect.any(Object), result_schema: expect.any(Object) }),
    ]));
    expect(read.every((command) => command.access_level === "read")).toBe(true);
    await fake.invoke("external_grant_set_level", { grant_id: grant.id, access_level: "edit", rev: grant.rev });
    const edit = listExternalCommands(fake.world, token).commands;
    expect(edit.some((command) => command.name === "items_review_all")).toBe(true);
    expect(edit.some((command) => command.access_level === "delete")).toBe(false);
    fake.setWorld((world) => { world.settings.privacy.mode = "local_only"; });
    expect(() => listExternalCommands(fake.world, token)).toThrow(expect.objectContaining({ code: "permission_denied" }));
  });

  it("is seeded through the world, with last use and revoked grants, and a seed carries no token in a list", async () => {
    const fake = settings();
    seedExternalGrants(fake.world, [
      { id: "grt_a", client_label: "Never used", access_level: "read", rev: 1, created_at: 1, last_used_at: null },
      { id: "grt_b", client_label: "Used today", access_level: "edit", rev: 3, created_at: 2, last_used_at: 99, token: "noter_test_seeded" },
      { id: "grt_c", client_label: "Gone", access_level: "delete", rev: 1, created_at: 3, last_used_at: null, revoked: true },
    ]);
    const grants = await list(fake);
    expect(grants.map((g) => g.client_label)).toEqual(["Never used", "Used today"]);
    expect(grants[1]).toMatchObject({ rev: 3, last_used_at: 99 });
    expect(JSON.stringify(grants)).not.toContain("noter_test_seeded");
    expect(authenticateExternal(fake.world, "noter_test_seeded", 5)).toMatchObject({ id: "grt_b", last_used_at: 5 });
  });

  it("keeps grants in the world: two windows of one world see them, another world does not, and only Settings may call", async () => {
    const first = settings();
    await create(first);
    expect(await list(settings(first.world))).toHaveLength(1);
    expect(await list(settings())).toEqual([]);
    const main = new FakeCore({ window: "main", world: first.world });
    cores.push(main);
    await expect(main.invoke("external_grant_list", {})).rejects.toMatchObject({ code: "window_not_allowed" });
  });
});

describe("fake external audit", () => {
  it("returns external audit metadata and normalizes legacy fake rows", async () => {
    const fake = settings();
    fake.setWorld((world) => {
      const [model] = world.audit;
      delete model.recipient_kind;
      delete model.grant_id;
      delete model.command_or_tool_name;
      world.audit.push({
        ...model,
        id: "aud_external",
        kind: "tool_result",
        destination: "Editor",
        llm_run_id: null,
        runtime: null,
        recipient_kind: "external",
        grant_id: "grt_editor",
        command_or_tool_name: "call_get",
      });
    });

    const { rows } = await fake.invoke("audit_list", { page: {} }) as Page<AuditEntry>;
    expect(rows.find((row) => row.kind === "run")).toMatchObject({
      recipient_kind: null,
      grant_id: null,
      command_or_tool_name: null,
    });
    expect(rows.find((row) => row.id === "aud_external")).toMatchObject({
      destination: "Editor",
      llm_run_id: null,
      runtime: null,
      recipient_kind: "external",
      grant_id: "grt_editor",
      command_or_tool_name: "call_get",
    });
  });
});
