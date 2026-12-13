---
status: accepted
date: 2026-12-11
description: "External MCP clients use Settings grants over the local core socket. The core authorizes commands, attributes writes and gates every result."
decision-makers: Product owner
priority: p1
---

# External MCP access through local grants and the cloud egress gate


<!-- toc -->

- [Context and Problem Statement](#context-and-problem-statement)
- [Decision Drivers](#decision-drivers)
- [Considered Options](#considered-options)
- [Decision Outcome](#decision-outcome)
  - [Tool schemas](#tool-schemas)
  - [Access level per command](#access-level-per-command)
  - [Never list](#never-list)
  - [Gate entry and audit identity](#gate-entry-and-audit-identity)
  - [Redaction and writes](#redaction-and-writes)
  - [Token storage](#token-storage)
  - [Caller, actor and undo](#caller-actor-and-undo)
  - [Whole-transcript read](#whole-transcript-read)
  - [Free-text transcript edit](#free-text-transcript-edit)
  - [Consequences](#consequences)
  - [Confirmation](#confirmation)
- [Pros and Cons of the Options](#pros-and-cons-of-the-options)
  - [Client-started stdio and existing Unix socket](#client-started-stdio-and-existing-unix-socket)
  - [Local HTTP port](#local-http-port)
  - [Full cloud gate](#full-cloud-gate)
  - [Audit every result and hide sensitive data](#audit-every-result-and-hide-sensitive-data)
  - [Audit only](#audit-only)
- [More Information](#more-information)
- [Traceability](#traceability)

<!-- /toc -->

**ID**: `cpt-noter-adr-external-mcp-access`

## Context and Problem Statement

Noter-started model runs use a local MCP child with a per-run token and stage their writes for review. Users also want Claude Code and Codex sessions they start themselves to read and change Noter data within permissions they choose. An external client can forward local tool results to a cloud provider, so its proximity to the core gives no assurance about where the data ends up.

## Decision Drivers

- Let users grant, limit and revoke access independently for each client.
- Keep the core as the sole database writer and identify the external client in the change log.
- Enforce current privacy settings on every result and leave a durable record of each release.
- Reuse the local socket, command contract and egress gate.
- Preserve the per-run authentication and staged writes of Noter-started runs.

## Considered Options

| Area | Option | Verdict |
| --- | --- | --- |
| Transport | Client-started stdio binary and existing Unix socket | Chosen |
| Transport | Local HTTP port | Rejected |
| Privacy | Full cloud gate | Chosen |
| Privacy | Audit every result and hide sensitive data | Rejected |
| Privacy | Audit only | Rejected |

## Decision Outcome

Use a separate external MCP path over stdio and the existing Unix socket. The client starts the bundled `noter-mcp` binary in external mode. The binary forwards requests over `run/core.sock` (mode 0600) with a long-lived token. The user creates and revokes that token in Settings. The binary opens no TCP port and needs Noter running. This reuses the core's local transport and avoids a new listener on the local network stack.

Treat every external result as cloud-bound and apply the full cloud egress gate. The gate checks privacy mode, call sensitivity and privacy class, and source privacy and scope. It applies the required redaction and commits one `audit_log` row per tool result before release. Noter cannot verify how an external client uses the result after release.

Eligible clients read, edit and delete directly through the core as single writer. Settings grants offer read, read and edit, or read, edit and delete. The core records the external client as the actor for every write. Owner decision O2 applies to Noter-started runs, which keep their per-run tokens and staged writes. This ADR supersedes no earlier ADR.

### Tool schemas

Use generic MCP tools to discover available commands and invoke one by name with JSON arguments. Discovery draws on the contract and lists only commands the grant permits. Each entry includes type names and separate `args_schema` and `result_schema` JSON Schema objects. The result schema describes the released projection for commands that remove local-only fields. Invocation uses typed argument decoding. A decoding failure returns `invalid_input` with the failing field path and omits submitted values. Argument schemas include positional forms for nested structs and describe the external edit constraints, including required release tokens and references to people already named on a speaker of the same call. The core normalizes integral JSON numbers within the destination type’s range and checks record-dependent rules during invocation. Typed decoding errors use the existing `invalid_format` validation rule. Redaction preserves typed enum values in released results.

### Access level per command

Add an external access level to each `CommandSpec` in the command registry and export it in the contract manifest. The registry classifies eligible CoreApi commands as `read`, `edit` or `delete`. An unclassified command defaults to `never`. Classify by actual effects, including indirect deletion in merge commands. The core checks the current grant and the command's level before dispatch. A test covers every registry entry and verifies the default and fixed exclusions. Keeping this metadata in the registry prevents policy drift between discovery and enforcement.

### Never list

Always deny the five Channel commands (`transcript_subscribe`, `levels_subscribe`, `cards_subscribe`, `ask_start` and `self_test_run`) and commands that require a window or OS action. Deny every command that manages grants, credentials including API keys, or account sign-in. Deny `change_undo` and `change_redo`. In M6 every command that can change egress policy is `never`. This includes `settings_update`, `capture_set_sensitive`, `source_update` and any other command that can change privacy mode, a call's sensitivity or privacy class, or a source's privacy or scope. It also includes `agent_update` and `council_set_mode`, which can change where model calls go or turn on model processing for a call type, and `people_merge`, which can carry a biometric opt-in onto another person. Agent writes that choose which agents run, their order, budget or model route are `never`: `agent_create`, `agents_reorder`, `agents_set_shares` and `agent_remove`. `call_update` (council eligibility and source scope), `person_delete` (it erases a voice profile), `repo_remove` and `handoff_set_target` (an outbound destination) are `never`. `archive_rerun` is `never` in M6, because the rerun replaces the speaker rows that source authorization reads.

Some edits stay available with a field rule for `Caller::External`. The core checks the rule before mutation and refuses with `invalid_input` through the gate.
- `item_edit` refuses a patch that sets `linked_issue` or `is_engineering`, because these fields choose a handoff's project, tool and availability. Text, kind, owner, due date and topic stay editable.
- `transcript_rename_speaker`, `transcript_name_speakers` and `transcript_split_segment` may assign only a person who is already named on a speaker of the same call. Assigning a new person to the call is refused, because speaker rows set the people that source authorization uses.

A command is eligible only if every argument variant and every deferred job it starts keep their effects inside the core's data folder and pass any release through the egress gate. Classify `storage_move` and every command that can write files outside the data folder, use the clipboard, open a URL or start a process as `never`. Deny excluded commands at every grant level before any side effect, even when a client invokes them by exact name. The process rule covers programs that can act outside the core's trust boundary, such as a shell, a browser, a CLI runtime or an evidence tool. It does not cover Noter's own offline engine (`noter-engine`). That engine has no network access and no networking code (PRD, ADR-0004). It runs only the local work of the core, so a command's normal local follow-up may start it, for example the chunk-vector refresh or the voice suggestion after `transcript_split_segment`.

Classify `history_list`, `history_export`, `activity_get`, `jobs_list`, `job_cancel` and `job_update` as `never` in M6. Classify `proposal_decide` as `never` because accepting a proposal can replay a staged batch whose effects cross access levels.

### Gate entry and audit identity

Use a grant-bound gate session for each authenticated socket connection. The core binds the gate session to the verified grant and reads current privacy and grant state throughout the connection. Today `release_tool_result` requires a registered model run and derives the destination from the selected runtime. Add an external entry to the same result gate so that the core can reuse its release checks and redaction without creating an artificial model run. Record the external MCP client as the destination and retain its stable grant ID and the command or tool name on the `tool_result` audit row. Leave model-run and runtime fields empty. This attributes the release to the known recipient even when its model provider is unknown.

Use the external result projection for `item_get`, `call_get`, `outputs_get`, `proposals_list` and `today_get` at Read access. Before release, omit local-only fields at any nesting depth. These include whole change-log records (`ChangeRow`) at every embedding point, such as `ItemDetail.history`, proposal span before and after values, embedded job run records and embeddings. Preserve all other fields and apply the full cloud gate to the projected result. Commands that can return local-only fields require an approved projection to be eligible.

Check privacy and affected data before dispatch. At release, re-read privacy mode, each affected or returned call's sensitivity and privacy class, and each affected or returned source's privacy and scope. Use the same ordering boundary as grant revocation and level changes. A restrictive change committed before release wins and the gate withholds the protected result. Resolve policy from the data the command touches or returns, including derived records. A response that lacks a call ID still requires a sensitivity check when it contains call data. Evaluate current source scope against the call, call types or people that the core resolves for the result. Withhold source-derived data if the scope does not permit that context or the core cannot establish the applicable scope. Keep audio, voice profiles and secrets outside the release path. Every tool result, including a safe typed refusal, goes through the gate and has one committed audit row before delivery. The gate fails closed for data-bearing results with missing or unverifiable provenance. It withholds any result if audit persistence fails. It rechecks the grant's liveness and level before each invocation and at release.

For `calls_delete`, check the current grant and each target call's policy inside the delete transaction before deleting any target. Record the grant and per-target policy evidence in that transaction. At release, use that evidence for the committed deletion's count-only acknowledgement, which carries no user text. Recheck current privacy mode and grant liveness and level at release. A revocation or downgrade below Delete ordered before release prevents acknowledgement. Commit the audit row before handing off the acknowledgement.

### Redaction and writes

Keep the redaction map in the grant-bound connection session. Apply the same mapping to results and restore recognized name pseudonyms in eligible input fields inside the core before applying a direct write. Keep record identifiers and revisions intact. Reject unresolved pseudonyms in fields that need restoration to avoid persisting a placeholder or applying it to the wrong record. Discard the map on disconnect or revocation and resolve pseudonyms again from a fresh read on reconnect. A session-scoped map provides consistent names during a connection and avoids persisting original names for every long-lived grant. Direct writes use the normal revision checks and return the normal typed errors through the gate. For an external client, character offsets and ranges in `transcript_split_segment` and `transcript_fix_term` refer to the released, redacted text of the segment at the given revision. The connection session keeps, per released segment and revision, the map from released offsets to stored offsets. The core maps the offsets before validation. **IF** the segment revision changed, the selection overlaps a redaction placeholder, or no map exists for that segment and revision, the core refuses with `invalid_input` through the gate before any mutation. Offsets outside every placeholder map one to one with the placeholder length differences applied. The contract adds an optional `release_token` field to `SegmentView`, `SplitSegmentArgs` and `FixTermArgs` (an additive minor change). The core sets it only on segments released to an external client. It names one released view of that segment on that connection. An external split or term fix **MUST** send the `release_token` of the view it selected from. The core finds the offset map by that token. It refuses a request with a missing, unknown or superseded token with `invalid_input` before mutation. For an external split, `expected_text` is compared with the released text of that view, not with stored text. Window and native callers never send the field and keep today's behaviour.

### Token storage

Generate a high-entropy random token and persist only its cryptographic hash with the grant. Compare digests in constant time. Reveal the token once at creation and require a replacement token if the user loses it. Keep the token out of logs and future Settings reads. A hash lets the grant survive a restart and prevents a copy of the grant database from supplying usable credentials.

Settings copies the token once when the user chooses the client instructions and warns that other apps can read the clipboard. Claude Code and Codex keep the token in their own private MCP configuration and pass it in the stdio child's environment. The mode 0600 socket limits access to the logged-in user. Within that account the grant trusts any process holding the token, including one that reads the clipboard or client configuration. Noter-started runs use a separate credential that expires when the run ends.

### Caller, actor and undo

Add both an external `Caller` and an external `Actor`. The caller carries the verified grant identity into authorization and mutation paths. The actor carries the stable grant ID and client label into the persisted change log, where they remain intelligible after revocation. Today `change_meta` records `Actor::You` and distinguishes native surfaces only, so either addition alone would leave authorization or historical attribution incomplete.

Use the command's existing undo semantics. The user can undo a replayable external edit through History. Whole-call deletions remain irreversible and their change rows carry no deleted record content. Keep `change_undo` and `change_redo` unavailable to external callers because replay can cross command access levels. Existing revision checks and `change_id` handles apply where the command supports them.

### Whole-transcript read

Add a read-level request-response command that returns the transcript snapshot by call ID. Reuse snapshot assembly and omit subscription state. The live `transcript_subscribe` path sets up a Channel and can start the engine. A dedicated snapshot read avoids those effects and keeps the Channel exclusion intact.

### Free-text transcript edit

M6 exposes four existing edit commands from the contract: `transcript_rename_speaker`, `transcript_name_speakers`, `transcript_split_segment` and `transcript_fix_term`. Keep free-text segment replacement outside M6. The four existing commands cover the agreed workflows without adding a mutation with new revision and undo semantics.

### Consequences

- Users can access the library from their own clients and see which client made a change. Noter must be running for each request.
- Generic schemas limit client-side validation. The core remains authoritative for argument types and error details.
- A grant database migration and an external audit identity extend persistence. Existing model audit rows and history actors retain their meaning.
- Per-result privacy checks and audit writes add work proportional to the released payload. A failed transfer can leave a committed edit in History, so clients must treat connection failure as an unknown outcome and check state before retrying.
- Revocation prevents future access. The gate controls what leaves Noter, while the recipient controls any copy it already received.

### Confirmation

Verify the access matrix against the real core in M6, including direct calls to forbidden commands and revocation on an open connection. Verify that every delivered result has exactly one audit row and that privacy, sensitivity and audit failures withhold protected output. Exercise large snapshots to check release cost. Check revision conflicts, actor attribution, user undo of replayable edits and irreversible deletion. Verify that Noter-started runs still stage writes and lose tool access when their run ends. Confirm that the copied instructions connect Claude Code and Codex over stdio from an installed release.

## Pros and Cons of the Options

### Client-started stdio and existing Unix socket

- Reuses the existing mode 0600 socket and keeps the core as the only process with database access.
- Requires a local binary and a running Noter process.

### Local HTTP port

- Lets HTTP-capable clients connect without starting a local bridge.
- Adds a listener, port management and another transport to secure. It still needs application-level authentication.

### Full cloud gate

- Applies the user's current privacy mode, sensitivity and redaction policy before delivery.
- Requires a gate session and adds an audit write for every result.

### Audit every result and hide sensitive data

- Blocks sensitive data and retains an audit trail.
- Would let a result bypass the local-only or cloud-redacted policy. That could expose ordinary call content against the user's choice.

### Audit only

- Records each release with fewer policy checks.
- Would record the disclosure of a sensitive result after allowing it. An audit row cannot prevent the disclosure.

## More Information

M6 is named External agents. Its External Agents pane follows Models & Runtimes in Settings. The product owner accepted the phase defaults on 2026-12-11.

ADR-0001 describes the contract source of truth. ADR-0002 specifies typed errors, revisions and undo handles that continue to apply through external MCP. [ADR-0001](0001-contract-source-of-truth.md), [ADR-0002](0002-ipc-conventions.md)

## Traceability

- **PRD**: [PRD.md](../PRD.md)
- **DESIGN**: [DESIGN-core.md](../DESIGN-core.md), [DESIGN.md](../DESIGN.md)

* `cpt-noter-principle-core-egress-gate` covers the external result path with a grant-bound gate session and one audit row per result.
* `cpt-noter-principle-core-single-writer` covers direct writes through the core with the external client as the change-log actor.
* `cpt-noter-interface-core-ipc` gains per-command external access metadata, the external caller and actor, and a request-response transcript read.
* `cpt-noter-component-core-mcp` distinguishes the existing per-run path from the external path that shares its local socket.
