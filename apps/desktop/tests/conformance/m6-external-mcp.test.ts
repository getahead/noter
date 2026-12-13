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
      const example = EXAMPLE_ARGS[command.name as CommandName];
      const args = command.name === "transcript_split_segment" || command.name === "transcript_fix_term"
        ? { ...example, release_token: "released-view-token" }
        : example;
      expect(validate(args), `${command.name}: ${ajv.errorsText(validate.errors)}`).toBe(true);
      expect(ajv.compile(command.result_schema), command.name).toBeTypeOf("function");
    }
    const review = listing.commands.find((row) => row.name === "items_review_all")!;
    expect(ajv.validate(review.args_schema, { call_id: "call_x", kinds: ["decision", "action_item", "open_question", "risk"] })).toBe(true);
    expect(ajv.validate(review.args_schema, { call_id: "call_x", kinds: ["unknown"] })).toBe(false);
    expect(ajv.validate(review.args_schema, { call_id: "call_x" })).toBe(false);
    const edit = listing.commands.find((row) => row.name === "item_edit")!;
    expect(ajv.validate(edit.args_schema, { ...EXAMPLE_ARGS.item_edit, rev: 2 ** 32 })).toBe(false);
    const calls = listing.commands.find((row) => row.name === "calls_list")!;
    for (const [limit, accepted] of [["1.0", true], ["10e-1", true], ["1.5", false], ["4294967296.0", false]] as const) {
      expect(ajv.validate(calls.args_schema, JSON.parse(`{"filter":{},"sort":"newest","page":{"limit":${limit}}}`)), limit).toBe(accepted);
    }
  });

  it("accepts positional paging and transcript spans in discovery and on the socket", async () => {
    const { token } = ok(await s.core("settings").externalGrantCreate({ client_label: "Positional client", access_level: "read" }));
    const listing = await s.listExternalCommands(token);
    const ajv = new Ajv2020({ validateFormats: false });
    const client = await s.externalSocket?.(token);
    try {
      for (const [command, args, invalid] of [
        ["calls_list", { filter: [], sort: "newest", page: [null, 10] }, { filter: {}, sort: "newest", page: [null, 10, 20] }],
        ["calls_list", { filter: [[], [], [], [{ code: "fr" }]], sort: "newest", page: [] }, { filter: [[], [], [], [["fr"]]], sort: "newest", page: [] }],
        ["transcript_span", { span: ["call_backend", null, 0, 1000] }, { span: ["call_backend", null, 0] }],
      ] as const) {
        const { args_schema } = listing.commands.find((row) => row.name === command)!;
        const validate = ajv.compile(args_schema);
        expect(validate(args), ajv.errorsText(validate.errors)).toBe(true);
        expect(validate(invalid)).toBe(false);
        if (client) {
          const reply = await client.send("invoke_command", { command, args });
          expect(reply?.result, `${command} ${JSON.stringify(args)}: ${JSON.stringify(reply?.result)}`).toHaveProperty("result");
          expect((await client.send("invoke_command", { command, args: invalid }))?.result).toMatchObject({ error: { code: "invalid_input" } });
        }
      }
    } finally {
      client?.close();
    }
  });

  it("advertises the static rules for external edits", async () => {
    const { token } = ok(await s.core("settings").externalGrantCreate({ client_label: "Edit client", access_level: "edit" }));
    const listing = await s.listExternalCommands(token);
    const ajv = new Ajv2020({ validateFormats: false });
    const client = await s.externalSocket?.(token);
    const newPerson = { type: "new", display_name: "New Person" };
    const release_token = "released-view-token";
    try {
      for (const [command, args] of [
        ["item_edit", { ...EXAMPLE_ARGS.item_edit, patch: { linked_issue: { type: "clear" } } }],
        ["item_edit", { ...EXAMPLE_ARGS.item_edit, patch: { is_engineering: false } }],
        ["transcript_split_segment", EXAMPLE_ARGS.transcript_split_segment],
        ["transcript_fix_term", EXAMPLE_ARGS.transcript_fix_term],
        ["transcript_rename_speaker", { ...EXAMPLE_ARGS.transcript_rename_speaker, person: newPerson }],
        ["transcript_name_speakers", { ...EXAMPLE_ARGS.transcript_name_speakers, assignments: [["noter", newPerson]] }],
        ["transcript_split_segment", { ...EXAMPLE_ARGS.transcript_split_segment, release_token, speaker: { type: "person", person: newPerson } }],
      ] as const) {
        const { args_schema } = listing.commands.find((row) => row.name === command)!;
        expect(ajv.validate(args_schema, args), command).toBe(false);
        if (client) {
          expect((await client.send("invoke_command", { command, args }))?.result, command).toMatchObject({ error: { code: "invalid_input" } });
        }
      }
      for (const command of ["transcript_split_segment", "transcript_fix_term"] as const) {
        const { args_schema } = listing.commands.find((row) => row.name === command)!;
        expect(ajv.validate(args_schema, { ...EXAMPLE_ARGS[command], release_token })).toBe(true);
        expect(ajv.validate(args_schema, { ...EXAMPLE_ARGS[command], release_token: null })).toBe(false);
      }
      const { args_schema } = listing.commands.find((row) => row.name === "item_edit")!;
      expect(ajv.validate(args_schema, { ...EXAMPLE_ARGS.item_edit, patch: { linked_issue: null, is_engineering: null } })).toBe(true);
    } finally {
      client?.close();
    }
  });

  it("preserves result enum values that collide with pseudonymised names", async () => {
    const settings = s.core("settings");
    const { token } = ok(await settings.externalGrantCreate({ client_label: "Redaction client", access_level: "read" }));
    const client = await s.externalSocket?.(token);
    if (!client) return;
    try {
      const main = s.core("main");
      const { person } = ok(await main.personCreate({ display_name: "open", email: null, role: null, org: null }));
      const { item } = ok(await main.itemGet(EXAMPLE_ARGS.item_get));
      ok(await main.itemEdit({ item_id: item.id, rev: item.rev, patch: { owner: { type: "set", person: { type: "existing", person_id: person.id } }, text: "open" } }));
      const current = ok(await settings.settingsGet({}));
      ok(await settings.settingsUpdate({ rev: current.rev, section: { section: "privacy", value: { ...current.privacy, mode: "cloud_redacted", pseudonymise_names: true } } }));
      const listing = await s.listExternalCommands(token);
      const { result_schema } = listing.commands.find((row) => row.name === "item_get")!;
      const reply = await client.send("invoke_command", { command: "item_get", args: EXAMPLE_ARGS.item_get });
      expect(reply?.result).toMatchObject({ result: { item: { status: "open", text: "Person 1", owner: { display_name: "Person 1" } } } });
      const ajv = new Ajv2020({ validateFormats: false });
      expect(ajv.validate(result_schema, (reply!.result as { result: unknown }).result), ajv.errorsText()).toBe(true);
    } finally {
      client.close();
    }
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
