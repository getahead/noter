---
title: "Feature: Core external MCP access"
description: "Persistent access grants, typed command dispatch and gated results for external MCP clients."
status: PROPOSED
version: "0.1"
date: "2026-12-11"
milestone: M6
lane: owner
decomposition: docs/DECOMPOSITION-core.md
design: docs/DESIGN-core.md
---

# Feature: Core external MCP access

- [ ] `p7` - **ID**: `cpt-noter-featstatus-core-external-mcp`

<!-- toc -->

- [1. Feature Context](#1-feature-context)
  - [1.1 Overview](#11-overview)
  - [1.2 Purpose](#12-purpose)
  - [1.3 Actors](#13-actors)
  - [1.4 References](#14-references)
- [2. Actor Flows (CDSL)](#2-actor-flows-cdsl)
  - [Grant access and set the permission level](#grant-access-and-set-the-permission-level)
  - [Authenticate a client connection](#authenticate-a-client-connection)
  - [Discover allowed commands](#discover-allowed-commands)
  - [Read a whole transcript](#read-a-whole-transcript)
  - [Edit an eligible record](#edit-an-eligible-record)
  - [Delete eligible records](#delete-eligible-records)
  - [Revoke access](#revoke-access)
- [3. Processes / Business Logic (CDSL)](#3-processes--business-logic-cdsl)
  - [Authorize discovery and invocation](#authorize-discovery-and-invocation)
  - [Release an external tool result](#release-an-external-tool-result)
- [4. States (CDSL)](#4-states-cdsl)
  - [Grant lifecycle](#grant-lifecycle)
- [5. Definitions of Done](#5-definitions-of-done)
  - [Command access metadata contract](#command-access-metadata-contract)
  - [External identity contract](#external-identity-contract)
  - [Settings grant contract](#settings-grant-contract)
  - [Transcript request and release token contract](#transcript-request-and-release-token-contract)
  - [Generic tool schema contract](#generic-tool-schema-contract)
  - [Command access levels](#command-access-levels)
  - [Fixed command exclusions](#fixed-command-exclusions)
  - [Verified external caller](#verified-external-caller)
  - [Attributed external writes](#attributed-external-writes)
  - [Persistent grants and one-time tokens](#persistent-grants-and-one-time-tokens)
  - [Whole-transcript request and response](#whole-transcript-request-and-response)
  - [Generic MCP tool schemas](#generic-mcp-tool-schemas)
  - [External Agents pane contract](#external-agents-pane-contract)
  - [Socket authentication](#socket-authentication)
  - [External command dispatch](#external-command-dispatch)
  - [Grant-bound gate entry and redaction](#grant-bound-gate-entry-and-redaction)
  - [Audit before delivery](#audit-before-delivery)
  - [External stdio mode](#external-stdio-mode)
  - [Verification and gate](#verification-and-gate)
- [6. Acceptance Criteria](#6-acceptance-criteria)

<!-- /toc -->

- [ ] `p7` - `cpt-noter-feature-core-external-mcp`

## 1. Feature Context

### 1.1 Overview

The user grants an external Claude Code or Codex client permission to call eligible core commands through the bundled `noter-mcp` binary in external mode. The core applies writes directly, identifies the client in History and gates every tool result as cloud-bound.

### 1.2 Purpose

Users can set or withdraw access for each client in Settings. The core applies those permissions and the same privacy policy to discovery and to commands called directly by name.

**Requirements**: PRD › Scope › External agent access, PRD › LLM orchestration › One way out and PRD › Security, privacy and permissions.

**Principles**: `cpt-noter-principle-core-single-writer`, `cpt-noter-principle-core-egress-gate`, `cpt-noter-principle-core-external-mcp-gate`, `cpt-noter-principle-core-external-mcp-redaction`.

**Delivers**:

- M6 IPC commands `external_grant_list`, `external_grant_create`, `external_grant_set_level`, `external_grant_revoke` and `transcript_snapshot`.
- The `external_agents` Settings pane ID and two generic MCP tool schemas.
- Core support for `cpt-noter-seq-settings-connect-external-agent` and `cpt-noter-seq-settings-revoke-external-agent` against the real core. The External Agents UI feature owns the Settings controls and client instructions.

### 1.3 Actors

| Actor | Role in Feature |
| --- | --- |
| Primary user | Creates a named grant, changes its level and revokes access in Settings. |
| External Claude Code or Codex client | Starts the bundled `noter-mcp` binary in external mode over MCP stdio and uses the grant to discover and invoke commands. |
| Core | Authenticates clients, dispatches commands, records changes and controls result release. |

### 1.4 References

- **Decomposition**: [DECOMPOSITION-core.md](../../DECOMPOSITION-core.md), entry 2.34.
- **Design**: [DESIGN-core.md](../../DESIGN-core.md), `cpt-noter-component-core-external-mcp`, `cpt-noter-component-core-mcp`, `cpt-noter-interface-core-ipc` and `cpt-noter-interface-external-mcp-tools`.
- **Settings**: [DESIGN.md](../../DESIGN.md), `cpt-noter-component-ui-external-agents-pane`.
- **PRD**: [PRD.md](../../PRD.md).
- **ADRs**: [ADR-0005](../../ADR/0005-external-mcp-access.md), [ADR-0002](../../ADR/0002-ipc-conventions.md) and [ADR-0001](../../ADR/0001-contract-source-of-truth.md).
- **Dependencies**: `cpt-noter-feature-core-mcp`, `cpt-noter-feature-core-speakers-audio`, `cpt-noter-feature-core-library-calls`.

## 2. Actor Flows (CDSL)

### Grant access and set the permission level

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-grant`

**Actor**: Primary user in Settings.

**Success Scenarios**:
- The user creates a named grant and receives a token once. The user can later change the permission level while keeping the same token.

**Error Scenarios**:
- The core returns a typed error for invalid input, stale edits or failed persistence. Settings retains its last confirmed state.

**Steps**:
1. [ ] - `p1` - User opens External Agents and reads active grant metadata and current privacy mode - `inst-grant-list`
2. [ ] - `p1` - User submits a client label and permission level with Read as the pane default - `inst-grant-request`
3. [ ] - `p1` - Validate the Settings caller, label and grant level before creating the grant - `inst-grant-validate`
4. [ ] - `p1` - Generate a high-entropy random token and commit the grant with only its unique cryptographic digest - `inst-grant-store`
5. [ ] - `p1` - **RETURN** the new grant metadata and the plaintext token once after commit. Creation has no prior `rev` and returns no undo `change_id` - `inst-grant-return-created`
6. [ ] - `p1` - When the user changes an active grant's level, apply the desired level for the grant ID with the supplied `rev` and **RETURN** `conflict` with `detail.current_rev` for a stale edit without mutating the grant - `inst-grant-set-level`
7. [ ] - `p1` - **RETURN** the confirmed metadata with its new revision after a level change. The change returns no undo `change_id` and leaves the token valid - `inst-grant-return-level`

### Authenticate a client connection

- [x] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-authenticate`

**Actor**: External client and its stdio bridge.

**Success Scenarios**:
- A client opens a grant-bound connection while Noter is running. It can reconnect with its active grant after a core restart.

**Error Scenarios**:
- The bridge reports `not_ready` when the core is unavailable. The socket returns `-32602` for malformed socket parameters and `-32001` for missing, invalid or revoked credentials.

**Steps**:
1. [x] - `p1` - Client starts the bundled `noter-mcp` binary in external mode with the grant token and connects to the existing mode 0600 `run/core.sock` - `inst-authenticate-connect`
2. [x] - `p1` - Core validates the external socket request before treating it as a grant request - `inst-authenticate-parse`
3. [x] - `p1` - Core hashes the supplied token and compares digests in constant time to verify an active grant - `inst-authenticate-verify`
4. [x] - `p1` - **IF** verification fails **RETURN** the generic authentication error without grant metadata - `inst-authenticate-refuse`
5. [x] - `p1` - Bind the connection to the verified grant for its lifetime and reject a switch to another grant or to per-run authentication - `inst-authenticate-bind`
6. [x] - `p1` - Open the external session in the shared result gate with an empty connection redaction map - `inst-authenticate-enter-gate`
7. [x] - `p1` - Mark the connection ready to process external discovery and invocation - `inst-authenticate-ready`

### Discover allowed commands

- [x] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-discover`

**Actor**: External client.

**Success Scenarios**:
- MCP discovery exposes the two generic tools and `list_commands` lists commands within the current grant.

**Error Scenarios**:
- A revoked grant cannot discover commands. A failed gate check or audit prevents delivery.

**Steps**:
1. [x] - `p1` - Bridge answers MCP initialization and `tools/list` with the protocol-generated schemas for `list_commands` and `invoke_command` - `inst-discover-schemas`
2. [x] - `p1` - Client calls `list_commands` and the bridge forwards the call on the authenticated socket - `inst-discover-request`
3. [x] - `p1` - Core runs `cpt-noter-algo-core-external-mcp-authorize` to select the currently permitted registry entries - `inst-discover-filter`
4. [x] - `p1` - Core lists each permitted command with its name, access level, argument and result type names, and separate `args_schema` and `result_schema` JSON Schema objects. Use the released result type and its schema for projected commands - `inst-discover-metadata`
5. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the gated and audited result - `inst-discover-return`

### Read a whole transcript

- [x] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-read`

**Actor**: External client with at least Read access.

**Success Scenarios**:
- An eligible call returns a complete `TranscriptSnapshot` by call ID, subject to the gate.

**Error Scenarios**:
- Invalid arguments or a missing call get the existing typed errors. Local-only or sensitive call data stays in the core. Unverifiable policy withholds the result.

**Steps**:
1. [x] - `p1` - Client invokes `transcript_snapshot` with a call ID through the generic invocation tool - `inst-read-request`
2. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` before executing the read - `inst-read-authorize`
3. [x] - `p1` - Assemble the whole snapshot from the current transcript data without starting the engine or creating a Channel or subscription - `inst-read-snapshot`
4. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the permitted result or safe typed error - `inst-read-return`

### Edit an eligible record

- [x] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-edit`

**Actor**: External client with at least Read and Edit access.

**Success Scenarios**:
- An edit commits through the owning core service and History attributes the change to the client. The user can undo a replayable edit.

**Error Scenarios**:
- Insufficient permissions, invalid arguments, unresolved name pseudonyms or stale revisions prevent the write. A failure after commit can leave an unknown outcome for the client.

**Steps**:
1. [x] - `p1` - Client invokes a permitted edit such as `item_edit` with the record ID, changes and command's revision arguments - `inst-edit-request`
2. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` with the command and affected data - `inst-edit-authorize`
3. [x] - `p1` - Restore recognized name pseudonyms in eligible input fields using the connection map. Preserve record IDs and revisions - `inst-edit-restore`
4. [x] - `p1` - **IF** an eligible field needs restoration and its pseudonym is unknown **RETURN** a safe `invalid_input` through the gate before mutation - `inst-edit-unresolved`
5. [x] - `p1` - For `transcript_split_segment` and `transcript_fix_term`, map released offsets to stored offsets with the connection map named by the request's `release_token`. **IF** the mapping is unavailable or the selection overlaps a placeholder **RETURN** a safe `invalid_input` through the gate before mutation - `inst-edit-offsets`
6. [x] - `p1` - Apply the edit through the core writer under `Caller::External` with the command's `rev` check - `inst-edit-dispatch`
7. [x] - `p1` - **IF** the revision is stale **RETURN** the command's `conflict` with `current_rev` through the gate and commit no edit - `inst-edit-conflict`
8. [x] - `p1` - Commit the edit and its `Actor::External` change row together - `inst-edit-commit`
9. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the typed success with the existing `change_id` or batch handle when supported - `inst-edit-return`

### Delete eligible records

- [x] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-delete`

**Actor**: External client with Read, Edit and Delete access.

**Success Scenarios**:
- A permitted whole-call deletion returns an audited count-only acknowledgement. The deletion leaves irreversible History entries that identify the client.

**Error Scenarios**:
- A lower grant cannot delete. A stale revision yields `conflict` on commands that take `rev`. A failure after commit can leave an unknown outcome for the client.

**Steps**:
1. [x] - `p1` - Client invokes an eligible delete such as `calls_delete` with the command's target arguments - `inst-delete-request`
2. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` for Delete access and affected calls or sources before execution - `inst-delete-authorize`
3. [x] - `p1` - Use the core writer and preserve any command-specific `rev` check. **RETURN** a stale-revision `conflict` through the gate before mutation where the command accepts `rev`. For `calls_delete`, check the current grant and every target call's policy inside the delete transaction before deleting any target. **RETURN** a safe refusal without deleting any calls if the grant or policy check fails - `inst-delete-dispatch`
4. [x] - `p1` - Log each deleted call with `Actor::External` in the same transaction. Omit deleted content from those change rows. For `calls_delete`, record internal evidence of the grant level, privacy mode and each target call's sensitivity and privacy class that authorized the deletion. Bind the evidence to the grant and the committed deletion - `inst-delete-commit`
5. [x] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the existing delete reply. For `calls_delete`, return only `DeleteResult.deleted`. The reply carries no user text or undo handle - `inst-delete-return`

### Revoke access

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-revoke`

**Actor**: Primary user in Settings.

**Success Scenarios**:
- Revocation takes effect on open and future connections. Past audit and History records still identify the client.

**Error Scenarios**:
- Cancel leaves the grant active. A failed write leaves Settings with the last confirmed state.

**Steps**:
1. [ ] - `p1` - User confirms revocation for the selected grant in Settings - `inst-revoke-confirm`
2. [ ] - `p1` - Core validates the Settings caller and applies revocation to the grant by ID. Serialize it with concurrent grant mutations and preserve an existing revocation on repeat - `inst-revoke-commit`
3. [ ] - `p1` - Invalidate the grant on existing connections and discard their redaction maps - `inst-revoke-invalidate`
4. [ ] - `p1` - Refuse new authentication and prevent pending tool results from releasing after revocation takes effect - `inst-revoke-refuse`
5. [ ] - `p1` - **RETURN** committed revocation. This terminal action takes no editable `rev` and returns no undo `change_id` - `inst-revoke-return`

## 3. Processes / Business Logic (CDSL)

### Authorize discovery and invocation

- [x] `p7` - **ID**: `cpt-noter-algo-core-external-mcp-authorize`

**Input**: Verified connection identity, tool name and any exact command name and JSON arguments.

**Output**: Permitted discovery entries, authorized typed dispatch or a refusal.

**Steps**:
1. [x] - `p1` - Load the current grant by the verified ID and refuse an inactive grant - `inst-authorize-current-grant`
2. [x] - `p1` - Read command levels from `CommandSpec`. Treat any unclassified command as `never` - `inst-authorize-registry`
3. [x] - `p1` - Apply the fixed exclusions at every level before dispatch or any side effect, including job creation. Apply them to direct invocation by exact name - `inst-authorize-fixed-exclusions`
4. [x] - `p1` - Apply the grant matrix. Read allows `read`, Read and Edit adds `edit`, and Read, Edit and Delete adds `delete`. `never` always denies - `inst-authorize-matrix`
5. [x] - `p1` - **IF** the tool is Discovery **RETURN** only the registry entries allowed by the same matrix used for invocation - `inst-authorize-discovery`
6. [x] - `p1` - **IF** the command name is unknown **RETURN** `invalid_input` - `inst-authorize-unknown`
7. [x] - `p1` - **IF** the command is excluded or exceeds the current level **RETURN** `permission_denied` - `inst-authorize-insufficient`
8. [x] - `p1` - Build `CommandCtx` with `Caller::External` from the verified grant. Use typed argument validation at dispatch entry and **RETURN** `invalid_input` with the failing field path and no submitted values for malformed command arguments - `inst-authorize-typed-dispatch`
9. [x] - `p1` - Resolve affected calls and sources from validated arguments before executing the command. Apply current privacy policy and fail closed if policy cannot be verified - `inst-authorize-privacy`
10. [x] - `p1` - Enforce current access when dispatching the authorized command and again at the mutation boundary so a completed revocation or downgrade cannot authorize a later mutation - `inst-authorize-enforce`

### Release an external tool result

- [x] `p7` - **ID**: `cpt-noter-algo-core-external-mcp-release`

**Input**: Grant-bound gate session, tool or command name, data provenance and an assembled result or typed refusal. A whole-call deletion acknowledgement includes internal policy evidence from the committed delete transaction.

**Output**: One audited result or a sanitized transport error without a tool payload.

**Steps**:
1. [x] - `p1` - Enter the release ordering boundary shared by grant revocation, grant level changes and privacy changes. Recheck current grant liveness and level. Refuse revoked access and withhold results outside the current level - `inst-release-grant`
2. [x] - `p1` - Re-read privacy mode within that boundary. Re-read each affected or returned call's sensitivity and privacy class and each affected or returned source's privacy and scope. Evaluate current source scope against the call, call types or people that the core resolves for the result. Withhold source-derived data if the scope does not permit that context or the core cannot establish the applicable scope. Resolve provenance for derived results even when the response has no call ID. For the count-only `calls_delete` acknowledgement, verify the recorded policy evidence for the grant and the committed deletion in place of reading the deleted rows. Withhold the protected result if a restrictive change committed before release - `inst-release-policy`
3. [x] - `p1` - Project results for eligible reads that require it. Apply full cloud policy to results, discovery metadata and typed errors. Keep audio, voice profiles and secrets outside the release path - `inst-release-protected-data`
4. [x] - `p1` - Substitute a safe typed refusal where policy permits one. Local only blocks external data and all cloud modes block sensitive data - `inst-release-refusal`
5. [x] - `p1` - Apply the connection's redaction map when policy requires redaction. Preserve record IDs, revisions and allowed change handles. Check the encoded response size before committing the audit row - `inst-release-redact`
6. [x] - `p1` - Commit exactly one `tool_result` row in `audit_log` for the final payload, including any safe typed refusal. Set `recipient_kind` to `external` and record the client label as destination, the stable grant ID and the command or tool name. Leave model-run and runtime fields empty - `inst-release-audit`
7. [x] - `p1` - **IF** policy verification, redaction or audit persistence fails **RETURN** socket error `-32603` without the tool payload. Missing or unverifiable provenance on a data-bearing result fails policy verification - `inst-release-fail-closed`
8. [x] - `p1` - **RETURN** the gated payload with its request ID after the audit commits and before leaving the ordering boundary. Apply the response deadline at handoff - `inst-release-return`

Grant revocation, level changes and restrictive policy writes cannot commit between the final check and the handoff of the complete frame to the authenticated connection. If preparation runs outside the ordering boundary, revalidate its policy inputs inside the boundary before handoff. Any queued payload stays inside the gate until handoff.

## 4. States (CDSL)

### Grant lifecycle

- [x] `p7` - **ID**: `cpt-noter-state-core-external-mcp-grant`

**States**: Absent, Active, Revoked.

**Initial State**: Absent before creation commits.

**Transitions**:
1. [x] - `p1` - **FROM** Absent **TO** Active **WHEN** creation commits the grant and token digest - `inst-state-create`
2. [x] - `p1` - **FROM** Active **TO** Active **WHEN** the current-revision level change commits - `inst-state-change-level`
3. [x] - `p1` - **FROM** Active **TO** Revoked **WHEN** revocation commits - `inst-state-revoke`

A failed transaction preserves the previous state. Active grants survive restart and disconnect. Disconnect discards the connection redaction map. Revoked is terminal. A user who loses a token revokes the grant and creates a new grant with a fresh token and ID.

## 5. Definitions of Done

### Command access metadata contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-contract-access`

Every registry entry declares and exports an external access level. The effective level defaults to `never` when omitted. Registry tests require explicit classification and pin the fixed exclusions.

**Implements**:
- `cpt-noter-algo-core-external-mcp-authorize`

**Touches**:
- Command registry and IPC manifest.

### External identity contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-contract-identity`

`Caller::External` carries a stable grant ID. `Actor::External` carries the grant ID and client label. Existing caller and actor wire forms continue to deserialize.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-edit`
- `cpt-noter-flow-core-external-mcp-delete`

**Touches**:
- `Caller` and `Actor`.

### Settings grant contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-contract-grants`

The four grant commands are scoped to Settings and classified `never` for external access. List returns active grant metadata, including `rev` and the optional last-use timestamp. Only creation returns the token. Setting the level requires `rev` and returns confirmed metadata. Revocation takes a grant ID and returns an acknowledgement.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- Grant IPC arguments and reply types.

### Transcript request and release token contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-contract-transcript`

`transcript_snapshot` is a read-level command that takes a call ID and returns the existing `TranscriptSnapshot` without requiring a Channel. `SegmentView`, `SplitSegmentArgs` and `FixTermArgs` accept an optional `release_token`.

**Implements**:
- `cpt-noter-flow-core-external-mcp-read`
- `cpt-noter-flow-core-external-mcp-edit`

**Touches**:
- Transcript IPC registry and models.

### Generic tool schema contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-contract-tool-schemas`

Generate JSON schemas from protocol types for `list_commands` and `invoke_command`. Discovery describes command names, argument and released result types with their JSON Schemas, and access levels. Invocation takes a command name and a JSON object of arguments. The existing per-run tool schemas stay available.

**Implements**:
- `cpt-noter-flow-core-external-mcp-discover`

**Touches**:
- Protocol MCP types and contract exporter.

### Command access levels

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-access-levels`

The contract **MUST** export an effective `read`, `edit`, `delete` or `never` level for every registry command. An omitted classification defaults to `never`. Explicit levels reflect actual effects, including indirect deletion in merge commands. The same metadata drives discovery and invocation.

**Implements**:
- `cpt-noter-algo-core-external-mcp-authorize`

**Constraints**: `cpt-noter-constraint-core-external-mcp-access-levels`.

**Touches**:
- Contract registry and generated IPC manifest.

### Fixed command exclusions

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-never-list`

The core **MUST** deny `transcript_subscribe`, `levels_subscribe`, `cards_subscribe`, `ask_start` and `self_test_run`. It **MUST** also deny commands that require a window or OS action, manage grants or credentials, handle account sign-in, or replay changes through `change_undo` or `change_redo`. In M6 every command that can change egress policy **MUST** be `never`. This includes `settings_update`, `capture_set_sensitive`, `source_update` and every other command that can change privacy mode, a call's sensitivity or privacy class, or a source's privacy or scope. It also includes `agent_update` and `council_set_mode`, which can change where model calls go or turn on model processing for a call type, and `people_merge`, which can carry a biometric opt-in onto another person. Agent writes that choose which agents run, their order, budget or model route are `never`: `agent_create`, `agents_reorder`, `agents_set_shares` and `agent_remove`. `call_update` (council eligibility and source scope), `person_delete` (it erases a voice profile), `repo_remove` and `handoff_set_target` (an outbound destination) are `never`. `archive_rerun` is `never` in M6, because the rerun replaces the speaker rows that source authorization reads.

Some edits stay available with a field rule for `Caller::External`. The core checks the rule before mutation and refuses with `invalid_input` through the gate.
- `item_edit` refuses a patch that sets `linked_issue` or `is_engineering`, because these fields choose a handoff's project, tool and availability. Text, kind, owner, due date and topic stay editable.
- `transcript_rename_speaker`, `transcript_name_speakers` and `transcript_split_segment` may assign only a person who is already named on a speaker of the same call. Assigning a new person to the call is refused, because speaker rows set the people that source authorization uses.

A command is eligible only if every argument variant and every deferred job it starts keep their effects inside the core's data folder and pass any release through the egress gate. The core **MUST** classify `storage_move` and any command that can write files outside the data folder, use the clipboard, open a URL or start a process as `never`. Discovery excludes these commands at all grant levels. The core denies exact-name invocation before dispatch, job creation or any other side effect. The process rule covers programs that can act outside the core's trust boundary, such as a shell, a browser, a CLI runtime or an evidence tool. It does not cover Noter's own offline engine (`noter-engine`). That engine has no network access and no networking code (PRD, ADR-0004). It runs only the local work of the core, so a command's normal local follow-up may start it, for example the chunk-vector refresh or the voice suggestion after `transcript_split_segment`.

Classify `history_list`, `history_export`, `activity_get`, `jobs_list`, `job_cancel` and `job_update` as `never` in M6. Classify `proposal_decide` as `never` because accepting a proposal can replay a staged batch whose effects cross access levels.

**Implements**:
- `cpt-noter-flow-core-external-mcp-discover`
- `cpt-noter-algo-core-external-mcp-authorize`

**Constraints**: `cpt-noter-constraint-core-external-mcp-never-list`.

**Touches**:
- Registry exclusions and external command scope.

### Verified external caller

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-caller`

The core **MUST** construct `Caller::External` from the authenticated grant and pass that identity in `CommandCtx`. The external dispatch path enforces the grant scope. Window and native callers continue to use their existing scope rules.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-algo-core-external-mcp-authorize`

**Constraints**: `cpt-noter-constraint-core-external-mcp-caller`.

**Touches**:
- `Caller`, `CommandCtx` and `dispatch_json`.

### Attributed external writes

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-actor`

The core **MUST** commit every external write and its `Actor::External` change record together. Each actor records the stable grant ID and client label with a null native surface. History can display the label after revocation. The user can undo replayable edits from History. Whole-call deletions are irreversible and their change rows omit deleted record content. Per `cpt-noter-dod-core-mcp-staging`, per-run tools create staged proposals. External tools apply authorized writes directly and preserve the command's revision and result contract.

**Implements**:
- `cpt-noter-flow-core-external-mcp-edit`
- `cpt-noter-flow-core-external-mcp-delete`

**Constraints**: `cpt-noter-constraint-core-external-mcp-actor`.

**Touches**:
- `Actor`, mutation metadata and `cpt-noter-dbtable-changes`.

### Persistent grants and one-time tokens

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-grants`

The core **MUST** serve `external_grant_list`, `external_grant_create`, `external_grant_set_level` and `external_grant_revoke` to Settings. It persists only the unique token digest and returns the plaintext token only in the successful creation reply. Grant metadata includes the persisted `rev`. A successful level change increments `rev` atomically and returns it in the confirmed metadata. The list also returns last use when available. Query the latest committed external `tool_result` timestamp by stable grant ID. Settings list replies, logs, audit records and change records omit token material and digests. Revocation survives restart and preserves historical attribution.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-revoke`
- `cpt-noter-state-core-external-mcp-grant`

**Touches**:
- Settings grant API, `cpt-noter-dbtable-external-mcp-grants` and `audit_log`.

### Whole-transcript request and response

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-transcript-snapshot`

The core **MUST** return the existing `TranscriptSnapshot` by call ID through the read-level `transcript_snapshot` command. It reuses snapshot assembly without engine startup or subscription state. The whole response passes through the gate. Use the existing snapshot read path to avoid per-segment lookups. The response is a single snapshot, so no subscription or pagination rules apply.

**Implements**:
- `cpt-noter-flow-core-external-mcp-read`
- `cpt-noter-algo-core-external-mcp-release`

**Constraints**: `cpt-noter-constraint-core-external-mcp-transcript-snapshot`.

**Touches**:
- `transcript_snapshot`, `TranscriptSnapshot` and transcript read services.

### Generic MCP tool schemas

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-tool-schemas`

`noter-protocol` **MUST** define and export schemas for `list_commands` and `invoke_command`. `invoke_command` returns the command's typed result inside an object, `{ "result": … }`, so its output schema has an object root as MCP requires. The bridge serves those schemas through `tools/list`. The command registry supplies discovery metadata, including a JSON Schema for each command’s arguments and released result. Typed decoding errors return `invalid_input` with the failing field path and omit submitted values. Argument schemas include positional forms for nested structs and describe the external edit constraints, including required release tokens and references to people already named on a speaker of the same call. The core normalizes integral JSON numbers within the destination type’s range and checks record-dependent rules during invocation. Typed decoding errors use the existing `invalid_format` validation rule. Redaction preserves typed enum values in released results.

**Implements**:
- `cpt-noter-flow-core-external-mcp-discover`
- `cpt-noter-algo-core-external-mcp-authorize`

**Constraints**: `cpt-noter-constraint-core-external-mcp-tool-schemas`.

**Touches**:
- Protocol MCP types, contract exporter and `cpt-noter-interface-external-mcp-tools`.

### External Agents pane contract

- [x] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-pane`

The contract **MUST** serialize the External Agents `SettingsPane` as `external_agents` and include it in generated bindings. The External Agents UI feature owns its position after Models & Runtimes, copyable instructions and accessibility behavior.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- `SettingsPane`, generated bindings and `cpt-noter-component-ui-external-agents-pane`.

### Socket authentication

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-socket-auth`

The core **MUST** bind each external connection to one active grant on the existing mode 0600 socket. Token comparison uses constant-time digest comparison. The socket retains the existing JSON-RPC framing, 1 MiB request frame limit and request IDs. External and per-run credentials cannot authenticate for one another's requests. The core drops external connection state on disconnect or revocation and preserves the grant across a restart until the user revokes it.

The core **MUST** limit each complete encoded external response frame to 1 MiB (1,048,576 bytes), including the JSON-RPC envelope and framing. The core **MUST** hand off the response within 10 seconds of receiving the complete request frame. This budget includes dispatch, result assembly, redaction, policy checks, audit and handoff. Bound assembly and encoding while they run and stop pending result work when the budget expires. Using the established request frame limit in both directions bounds buffering per frame. The deadline bounds how long a whole result can occupy the release path.

A frame larger than the limit yields a sanitized, request-correlated JSON-RPC error `-32003` (`result_too_large`). Missing the deadline yields `-32004` (`response_deadline_exceeded`). The bridge returns the corresponding typed MCP error. These transport errors carry no protected data or partial result. The gate writes no tool-result audit row for a transport error. If expiry interrupts handoff after the audit commits, retain the committed row, as for a failed connection. If the socket cannot deliver the deadline error, the bridge reports it locally. A timeout after a mutation commits can leave an unknown outcome. The client can read current state before retrying.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- `run/core.sock`, core socket handler and grant lookup.

### External command dispatch

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-dispatch`

The core **MUST** check the grant and privacy before dispatch and invoke an eligible command through `dispatch_json` with no Channel. It uses the owning service's normal validation, writer and post-commit notifications. Authenticated command failures keep their typed error codes where safe. M6 exposes `transcript_rename_speaker`, `transcript_name_speakers`, `transcript_split_segment` and `transcript_fix_term` as edits. Free-text replacement of a segment is deferred. For an external client, character offsets and ranges in `transcript_split_segment` and `transcript_fix_term` refer to the released, redacted text of the segment at the given revision. The connection session keeps, per released segment and revision, the map from released offsets to stored offsets. The core maps the offsets before validation. **IF** the segment revision changed, the selection overlaps a redaction placeholder, or no map exists for that segment and revision, the core refuses with `invalid_input` through the gate before any mutation. Offsets outside every placeholder map one to one with the placeholder length differences applied. The contract adds an optional `release_token` field to `SegmentView`, `SplitSegmentArgs` and `FixTermArgs` (an additive minor change). The core sets it only on segments released to an external client. It names one released view of that segment on that connection. An external split or term fix **MUST** send the `release_token` of the view it selected from. The core finds the offset map by that token. It refuses a request with a missing, unknown or superseded token with `invalid_input` before mutation. For an external split, `expected_text` is compared with the released text of that view, not with stored text. Window and native callers never send the field and keep today's behaviour.

The core **MUST** use the external result projection for `item_get`, `call_get`, `outputs_get`, `proposals_list` and `today_get` at Read access. Remove local-only fields before release at every nesting depth. Omit whole change-log records (`ChangeRow`) at every embedding point, such as `ItemDetail.history`. Omit before and after values from proposal span deltas. Omit job run records from `archive_rerun` and `processing_run`. Omit embeddings. Preserve all remaining fields and apply the full cloud gate to the projected result. Commands that can return local-only fields require an approved projection to be eligible.

**Implements**:
- `cpt-noter-algo-core-external-mcp-authorize`
- `cpt-noter-flow-core-external-mcp-read`
- `cpt-noter-flow-core-external-mcp-edit`
- `cpt-noter-flow-core-external-mcp-delete`

**Constraints**: `cpt-noter-constraint-core-external-mcp-transcript-edits`.

**Touches**:
- `dispatch_json`, core IPC and existing command services.

### Grant-bound gate entry and redaction

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-gate-entry`

The core **MUST** enter the shared result gate with a verified grant session for each external connection. It uses no artificial model run. Every external tool result follows the full cloud policy. The session keeps redaction consistent across reads and restores known name pseudonyms before writes. The core drops the map on disconnect or revocation. A fresh connection learns names through fresh reads.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-edit`
- `cpt-noter-algo-core-external-mcp-release`

**Touches**:
- The shared egress gate, external session and connection redaction map.

### Audit before delivery

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-audit`

The gate **MUST** commit one durable audit row before each released tool result, including discovery and safe typed refusals. The row identifies the client, grant and command or tool. Model-run and runtime fields stay null. The Privacy view and export label external results as **External client** and identify the command or tool. The export includes the grant ID. The core releases no result payload if audit or policy verification fails. Logs and transport errors expose no protected result content. If transport fails after mutation commit, the bridge avoids automatic replay. The client can read current state or the user can inspect History before retrying.

**Implements**:
- `cpt-noter-algo-core-external-mcp-release`

**Touches**:
- `audit_log`, result gate and socket response.

### External stdio mode

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-binary`

The client **MUST** start the bundled `noter-mcp` binary in external mode over MCP stdio and pass the Settings token in the child environment from its own private MCP configuration. The binary forwards discovery and invocation over `run/core.sock` while Noter is running. It uses stdout for MCP frames and scrubbed stderr for diagnostics. It has no database access, network crate or TCP listener. Per `cpt-noter-dod-core-mcp-transport`, Noter starts the per-run child with a token that ends with the run. The external client starts its own child and its grant lasts until the user revokes it.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-discover`

**Touches**:
- `crates/noter-mcp`, MCP stdio and `cpt-noter-interface-external-mcp-tools`.

### Verification and gate

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-verify`

The delivered feature **MUST** pass the unit, conformance and real-core E2E criteria below. Contract changes follow ADR-0001. Update the generated contract through `just contract-regen` and put the five new commands in M6. Retain the existing milestone placements of reused commands. M6 depends on the release owner to sign and bundle `noter-mcp` at the installed path used by the Settings instructions. Verify that the copied instructions connect Claude Code and Codex over stdio from an installed release.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-discover`
- `cpt-noter-flow-core-external-mcp-read`
- `cpt-noter-flow-core-external-mcp-edit`
- `cpt-noter-flow-core-external-mcp-delete`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- Protocol and core tests, desktop conformance, external stdio integration, real-core E2E and `harness/milestones.toml`.

`just gate` passes

## 6. Acceptance Criteria

- [x] Protocol unit tests enumerate the complete IPC registry, check the exported level of every command, verify the default `never` and enforce every fixed exclusion. Cover destructive side effects during merges, the four transcript edits, and read-level `transcript_snapshot`.
- [x] Protocol unit tests check the two generated tool schemas, external caller and actor serialization, the four Settings grant commands and the `external_agents` pane ID. Existing callers, actors and pane IDs still deserialize.
- [ ] Core unit and integration tests verify one-time token return, digest-only persistence, active grants after restart, stale level edits, revocation after restart and missing or wrong tokens. Verify open connections lose access on revocation and use the new level after a downgrade. Race revoke and downgrade against dispatch and result release.
- [ ] Core integration tests exercise the three grant levels against both discovery and exact-name invocation. They check both schemas on each discovery row and cover forbidden commands, malformed arguments, unknown commands, missing records and stale revisions. Typed decoding failures identify the failing field path and omit submitted values. They verify the same refusal even when the client skips discovery.
- [ ] Real-core tests try to weaken call sensitivity and source privacy or scope through `capture_set_sensitive` and `source_update` at each grant level. Assert exact-name denials and unchanged call and source policy. Verify `settings_update` cannot change privacy mode at any grant level.
- [ ] Real-core tests invoke `storage_move` by exact name with a supplied destination at each grant level. Assert denial before job creation or any file write. Verify other excluded commands cannot trigger clipboard writes, URL opens or process starts.
- [ ] Real-core tests populate History with before and after values, job run records and embeddings under Cloud allowed. Use a Read, Edit and Delete grant. Verify discovery omits `history_list`, `history_export`, `activity_get`, `jobs_list`, `job_cancel`, `job_update`, `change_undo`, `change_redo` and `proposal_decide`. Verify exact-name invocation refuses each one without a protected payload. Verify eligible retrieval results contain no embeddings.
- [ ] A real-core test uses a Read, Edit and Delete grant under Cloud allowed. Seed a call with an archive rerun, outputs with a processing run and an action item with History before and after values. Invoke `item_get`, `call_get` and `outputs_get` through external stdio. Assert all three succeed and their payloads preserve all other fields from their corresponding local replies. Assert that the replies omit local-only fields entirely, including nested before and after values, `archive_rerun`, `processing_run` and any embeddings. Verify a committed audit row for each reply. Assert `item_get` returns no `ChangeRow` record at any depth.
- [ ] A real-core test invokes `proposals_list` with the same grant and mode. Seed proposal span deltas. Assert the read succeeds, preserves the other fields and omits the before and after values from every span delta.
- [ ] A real-core test invokes `today_get` with the same grant and mode. Seed a proposal with span deltas. Assert the read succeeds and returns no before or after value and no other local-only field at any depth.
- [ ] Gate tests exercise Local only, Cloud with redaction and Cloud allowed. They cover sensitive calls and sources, derived results without a call ID, nested content and safe typed refusals. Force policy and audit failures and verify that no tool payload is delivered. Every released result has exactly one preceding audit row with the external identity and command or tool name. Create two grants with the same label and release results at distinct times. Verify each grant reports its own last-use timestamp and that Privacy and its export label the rows as external.
- [ ] Gate tests pause a result before release. In one case commit a change to Local only. In separate cases reclassify the affected call or source to block release. Resume delivery and assert that the client receives no protected result. Exercise call sensitivity, call privacy class and source privacy.
- [ ] Gate tests pause an otherwise cloud-eligible source-derived result before release. Narrow its source scope so that it excludes the result's call context. Keep the source privacy class unchanged. Resume release and verify that no source-derived data reaches the client. Verify the gate also withholds the data when it cannot establish the applicable scope.
- [ ] A real-core test splits a segment and fixes a term after a length-changing redaction earlier in the same segment, and verifies the stored change lands on the selected text. Tests cover a missing token, a token from an earlier read after the transcript changed, an unmapped segment and a selection that overlaps a placeholder: each is refused before mutation. A contract test proves window callers that omit `release_token` keep today's behaviour.
- [ ] Real-core tests send `item_edit` with `linked_issue` and with `is_engineering` through an Edit grant and assert `invalid_input` before mutation. A text, owner and due-date edit of the same item commits.
- [ ] Real-core tests name and split speakers through an Edit grant with a person already named in the call, which commits, and with a person absent from the call, which is refused before mutation.
- [ ] A real-core test runs `transcript_split_segment` through external stdio with the offline engine stopped, with and without the new-speaker variant. The split commits, the engine starts for the local follow-up, and no other process starts.
- [ ] Core integration tests confirm pseudonym consistency during a connection and recognized-name restoration before writing. Unknown pseudonyms fail before mutation. Reconnecting clears the map. IDs, revisions and change handles survive redaction.
- [ ] Core integration tests verify a direct item edit and whole-call deletion with external History actors. Replayable edits can be undone by the user. Whole-call deletions have no undo handle and the change rows retain no deleted record content. Force a disconnect after commit and verify the bridge does not replay the write.
- [ ] A real-core test invokes `calls_delete` for permitted targets and receives only the number of calls it deleted. Verify the calls are gone. Verify exactly one `tool_result` audit row for the grant and command committed before the acknowledgement reached the client.
- [ ] A real-core test pauses `calls_delete` after dispatch authorization and before the delete transaction. Mark one of several target calls sensitive and commit the change. Resume the delete and assert a refusal with every target still present.
- [ ] Real-core tests pause a permitted `calls_delete` after its transaction commits and before result release. Revoke the grant in one case and downgrade it below Delete in another. Resume release and verify that neither case delivers the success acknowledgement.
- [ ] Desktop conformance tests exercise all five M6 commands against the generated contract and real core. Check Settings scope, token omission on list, current grant metadata and error shapes. Check fake and real discovery against the generated contract, validate argument examples for every eligible command and validate the projected results from the real core. Check snapshot parity with the existing transcript assembly and verify that snapshot reads create no subscription or engine startup. Exercise a large snapshot with the gate and audit active.
- [ ] Desktop conformance sends the grant ID, desired level and current `rev` to `external_grant_set_level`. Assert success returns the incremented revision. Resubmit the stale revision and assert `conflict` reports `detail.current_rev` and leaves the grant level and revision unchanged.
- [ ] Budget tests release a response of exactly 1 MiB and refuse one byte more with `result_too_large`. With a controlled clock, verify release at the 10-second boundary and `response_deadline_exceeded` past it. Assert neither failure sends a partial result. The deadline covers the work up to the moment the core starts writing the frame. If that write then stalls past a write timeout, the core closes the connection, so the client never receives a parseable partial result. Verify the limits apply with redaction and audit active.
- [ ] A binary integration test starts the built `noter-mcp` binary in external mode against the real core over stdio. Verify schema exchange, exactly one request-correlated result or error, the unavailable-core result and separation from per-run tokens and staged writes. Verify socket mode 0600 and absence of a TCP listener.
- [ ] Real-core E2E `cpt-noter-seq-settings-connect-external-agent` creates a grant in Settings, checks the one-time token, invokes an eligible transcript read through external stdio and refreshes the last-use metadata. Cover level change and call the client with its current level.
- [ ] Real-core E2E `cpt-noter-seq-settings-revoke-external-agent` confirms revocation in Settings and checks that a subsequent request on the open connection and a fresh connection both fail. Past audit and change records still identify the client. Include the cancellation path.
