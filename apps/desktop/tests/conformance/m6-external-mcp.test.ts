import Ajv2020 from "ajv/dist/2020";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import discovery from "../../../../contracts/external-commands.schema.json";
import type { CommandName } from "../../src/core/bindings";
import { ahead, ok, refused } from "../support/results";
import { openScenario, type Scenario } from "../support/scenario";
import { LIVE_CALL } from "../support/world-presets";
import { EXAMPLE_ARGS } from "./example-args";

let s: Scenario;
beforeEach(() => {
  s = openScenario();
});
afterEach(async () => {
  await s.dispose();
});

describe("M6 external MCP contract", () => {
  it("discovers schemas that validate every permitted command example", async () => {
    const { token } = ok(await s.core("settings").externalGrantCreate({ client_label: "Schema client", access_level: "delete" }));
    const listing = await s.listExternalCommands(token);
    expect(listing).toEqual(discovery);
    const ajv = new Ajv2020({ validateFormats: false });
    for (const command of listing.commands) {
      expect(command.args_schema).not.toEqual({});
      expect(command.result_schema).not.toEqual({});
      const validate = ajv.compile(command.args_schema);
      expect(validate(EXAMPLE_ARGS[command.name as CommandName]), `${command.name}: ${ajv.errorsText(validate.errors)}`).toBe(true);
      expect(ajv.compile(command.result_schema), command.name).toBeTypeOf("function");
    }
    const review = listing.commands.find((row) => row.name === "items_review_all")!;
    expect(ajv.validate(review.args_schema, { call_id: "call_x", kinds: ["decision", "action_item", "open_question", "risk"] })).toBe(true);
    expect(ajv.validate(review.args_schema, { call_id: "call_x", kinds: ["unknown"] })).toBe(false);
    expect(ajv.validate(review.args_schema, { call_id: "call_x" })).toBe(false);
    const edit = listing.commands.find((row) => row.name === "item_edit")!;
    expect(ajv.validate(edit.args_schema, { ...EXAMPLE_ARGS.item_edit, rev: 2 ** 32 })).toBe(false);
  });

  it("advertises only the released fields for the five projected results", async () => {
    const { token } = ok(await s.core("settings").externalGrantCreate({ client_label: "Projection client", access_level: "read" }));
    const listing = await s.listExternalCommands(token);
    expect(listing.commands).toEqual(discovery.commands.filter((entry) => entry.access_level === "read"));
    const ajv = new Ajv2020({ validateFormats: false });
    const client = await s.externalSocket?.(token);
    try {
      for (const [name, localFields] of [
        ["item_get", ["history"]],
        ["call_get", ["archive_rerun"]],
        ["outputs_get", ["processing_run"]],
        ["proposals_list", ["before", "after"]],
        ["today_get", ["before", "after"]],
      ] as const) {
        const { result_schema } = listing.commands.find((entry) => entry.name === name)!;
        for (const key of localFields) {
          expect(JSON.stringify(result_schema)).not.toContain(`"${key}":`);
        }
        if (client) {
          const reply = await client.send("invoke_command", { command: name, args: EXAMPLE_ARGS[name] });
          expect(reply?.result, name).toHaveProperty("result");
          const value = (reply!.result as { result: unknown }).result;
          const validate = ajv.compile(result_schema);
          expect(validate(value), `${name}: ${ajv.errorsText(validate.errors)}`).toBe(true);
          if (name === "item_get") {
            expect(validate({ ...value as object, history: [] })).toBe(false);
          }
        }
      }
    } finally {
      client?.close();
    }
  });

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
