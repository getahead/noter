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

The user grants an external Claude Code or Codex client permission to call eligible core commands through `noter-mcp`. The core applies writes directly, identifies the client in History and gates every tool result as cloud-bound.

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
| External Claude Code or Codex client | Starts `noter-mcp` over stdio and uses the grant to discover and invoke commands. |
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
6. [ ] - `p1` - When the user changes an active grant's level, apply the wanted level with the current `rev` and **RETURN** `conflict` with `current_rev` for a stale edit - `inst-grant-set-level`
7. [ ] - `p1` - **RETURN** the confirmed metadata with its new revision after a level change. The change returns no undo `change_id` and leaves the token valid - `inst-grant-return-level`

### Authenticate a client connection

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-authenticate`

**Actor**: External client and its stdio bridge.

**Success Scenarios**:
- A client opens a grant-bound connection while Noter is running. It can reconnect with its active grant after a core restart.

**Error Scenarios**:
- The bridge reports `not_ready` when the core is unavailable. The socket returns `-32602` for malformed socket parameters and `-32001` for missing, invalid or revoked credentials.

**Steps**:
1. [ ] - `p1` - Client starts `noter-mcp` in external mode with the grant token and connects to the existing mode 0600 `run/core.sock` - `inst-authenticate-connect`
2. [ ] - `p1` - Core validates the external socket request before treating it as a grant request - `inst-authenticate-parse`
3. [ ] - `p1` - Core hashes the supplied token and compares digests in constant time to verify an active grant - `inst-authenticate-verify`
4. [ ] - `p1` - **IF** verification fails **RETURN** the generic authentication error without grant metadata - `inst-authenticate-refuse`
5. [ ] - `p1` - Bind the connection to the verified grant for its lifetime and reject a switch to another grant or to per-run authentication - `inst-authenticate-bind`
6. [ ] - `p1` - Open the external session in the shared result gate with an empty connection redaction map - `inst-authenticate-enter-gate`
7. [ ] - `p1` - Mark the connection ready to process external discovery and invocation - `inst-authenticate-ready`

### Discover allowed commands

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-discover`

**Actor**: External client.

**Success Scenarios**:
- MCP discovery exposes the two generic tools and `list_commands` lists commands within the current grant.

**Error Scenarios**:
- A revoked grant cannot discover commands. A failed gate check or audit prevents delivery.

**Steps**:
1. [ ] - `p1` - Bridge answers MCP initialization and `tools/list` with the protocol-generated schemas for `list_commands` and `invoke_command` - `inst-discover-schemas`
2. [ ] - `p1` - Client calls `list_commands` and the bridge forwards the call on the authenticated socket - `inst-discover-request`
3. [ ] - `p1` - Core runs `cpt-noter-algo-core-external-mcp-authorize` to select the currently permitted registry entries - `inst-discover-filter`
4. [ ] - `p1` - Core assembles the command names, argument and result type names, and access levels - `inst-discover-metadata`
5. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the gated and audited result - `inst-discover-return`

### Read a whole transcript

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-read`

**Actor**: External client with at least Read access.

**Success Scenarios**:
- An eligible call returns a complete `TranscriptSnapshot` by call ID, subject to the gate.

**Error Scenarios**:
- Invalid arguments or a missing call get the existing typed errors. Local-only or sensitive call data stays in the core. Unverifiable policy withholds the result.

**Steps**:
1. [ ] - `p1` - Client invokes `transcript_snapshot` with a call ID through the generic invocation tool - `inst-read-request`
2. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` before executing the read - `inst-read-authorize`
3. [ ] - `p1` - Assemble the whole snapshot from the current transcript data without starting the engine or creating a Channel or subscription - `inst-read-snapshot`
4. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the permitted result or safe typed error - `inst-read-return`

### Edit an eligible record

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-edit`

**Actor**: External client with at least Read and Edit access.

**Success Scenarios**:
- An edit commits through the owning core service and History attributes the change to the client. The user can undo a replayable edit.

**Error Scenarios**:
- Insufficient permissions, invalid arguments, unresolved name pseudonyms or stale revisions prevent the write. A failure after commit can leave an unknown outcome for the client.

**Steps**:
1. [ ] - `p1` - Client invokes a permitted edit such as `item_edit` with the record ID, changes and command's revision arguments - `inst-edit-request`
2. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` with the command and affected data - `inst-edit-authorize`
3. [ ] - `p1` - Restore recognized name pseudonyms in eligible input fields using the connection map. Preserve record IDs and revisions - `inst-edit-restore`
4. [ ] - `p1` - **IF** an eligible field needs restoration and its pseudonym is unknown **RETURN** a safe `invalid_input` through the gate before mutation - `inst-edit-unresolved`
5. [ ] - `p1` - Apply the edit through the core writer under `Caller::External` with the command's `rev` check - `inst-edit-dispatch`
6. [ ] - `p1` - **IF** the revision is stale **RETURN** the command's `conflict` with `current_rev` through the gate and commit no edit - `inst-edit-conflict`
7. [ ] - `p1` - Commit the edit and its `Actor::External` change row together - `inst-edit-commit`
8. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the typed success with the existing `change_id` or batch handle when supported - `inst-edit-return`

### Delete eligible records

- [ ] `p7` - **ID**: `cpt-noter-flow-core-external-mcp-delete`

**Actor**: External client with Read, Edit and Delete access.

**Success Scenarios**:
- A permitted whole-call deletion takes effect directly and leaves irreversible History entries that identify the client.

**Error Scenarios**:
- A lower grant cannot delete. A stale revision yields `conflict` on commands that take `rev`. A failure after commit can leave an unknown outcome for the client.

**Steps**:
1. [ ] - `p1` - Client invokes an eligible delete such as `calls_delete` with the command's target arguments - `inst-delete-request`
2. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-authorize` for Delete access and affected calls or sources before execution - `inst-delete-authorize`
3. [ ] - `p1` - Use the core writer and preserve any command-specific `rev` check. **RETURN** a stale-revision `conflict` through the gate before mutation where the command accepts `rev` - `inst-delete-dispatch`
4. [ ] - `p1` - Log each deleted call with `Actor::External` in the same transaction. Omit deleted content from those change rows - `inst-delete-commit`
5. [ ] - `p1` - Run `cpt-noter-algo-core-external-mcp-release` and **RETURN** the existing delete reply with any `change_id` it already defines. `calls_delete` takes no `rev` and returns no undo `change_id` - `inst-delete-return`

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

- [ ] `p7` - **ID**: `cpt-noter-algo-core-external-mcp-authorize`

**Input**: Verified connection identity, tool name and any exact command name and JSON arguments.

**Output**: Permitted discovery entries, authorized typed dispatch or a refusal.

**Steps**:
1. [ ] - `p1` - Load the current grant by the verified ID and refuse an inactive grant - `inst-authorize-current-grant`
2. [ ] - `p1` - Read command levels from `CommandSpec`. Treat any unclassified command as `never` - `inst-authorize-registry`
3. [ ] - `p1` - Apply the fixed exclusions at every level, including direct invocation by exact name - `inst-authorize-fixed-exclusions`
4. [ ] - `p1` - Apply the grant matrix. Read allows `read`, Read and Edit adds `edit`, and Read, Edit and Delete adds `delete`. `never` always denies - `inst-authorize-matrix`
5. [ ] - `p1` - **IF** the tool is Discovery **RETURN** only the registry entries allowed by the same matrix used for invocation - `inst-authorize-discovery`
6. [ ] - `p1` - **IF** the command name is unknown **RETURN** `invalid_input` - `inst-authorize-unknown`
7. [ ] - `p1` - **IF** the command is excluded or exceeds the current level **RETURN** `permission_denied` - `inst-authorize-insufficient`
8. [ ] - `p1` - Build `CommandCtx` with `Caller::External` from the verified grant. Use typed argument validation at dispatch entry and **RETURN** `invalid_input` for malformed command arguments - `inst-authorize-typed-dispatch`
9. [ ] - `p1` - Resolve affected calls and sources from validated arguments before executing the command. Apply current privacy policy and fail closed if policy cannot be verified - `inst-authorize-privacy`
10. [ ] - `p1` - Enforce current access when dispatching the authorized command and again at the mutation boundary so a completed revocation or downgrade cannot authorize a later mutation - `inst-authorize-enforce`

### Release an external tool result

- [ ] `p7` - **ID**: `cpt-noter-algo-core-external-mcp-release`

**Input**: Grant-bound gate session, tool or command name, data provenance and an assembled result or typed refusal.

**Output**: One audited result or a sanitized transport error without a tool payload.

**Steps**:
1. [ ] - `p1` - Recheck current grant liveness and level before release. Refuse revoked access and withhold results outside the current level - `inst-release-grant`
2. [ ] - `p1` - Recheck current privacy mode and sensitivity of affected and returned calls and sources. Resolve provenance for derived results even when the response has no call ID - `inst-release-policy`
3. [ ] - `p1` - Apply full cloud policy to results, discovery metadata and typed errors. Keep audio, voice profiles and secrets outside the release path - `inst-release-protected-data`
4. [ ] - `p1` - Substitute a safe typed refusal where policy permits one. Local only blocks external data and all cloud modes block sensitive data - `inst-release-refusal`
5. [ ] - `p1` - Apply the connection's redaction map when policy requires redaction. Preserve record IDs, revisions and allowed change handles - `inst-release-redact`
6. [ ] - `p1` - Commit exactly one `tool_result` row in `audit_log` for the final payload, including any safe typed refusal. Record the external recipient, stable grant ID and command or tool name. Leave model-run and runtime fields empty - `inst-release-audit`
7. [ ] - `p1` - **IF** policy verification, redaction or audit persistence fails **RETURN** socket error `-32603` without the tool payload - `inst-release-fail-closed`
8. [ ] - `p1` - **RETURN** the gated payload with its request ID after the audit commits. Order release with grant revocation and level changes so an access decision cannot outlive the effective grant - `inst-release-return`

## 4. States (CDSL)

### Grant lifecycle

- [ ] `p7` - **ID**: `cpt-noter-state-core-external-mcp-grant`

**States**: Absent, Active, Revoked.

**Initial State**: Absent before creation commits.

**Transitions**:
1. [ ] - `p1` - **FROM** Absent **TO** Active **WHEN** creation commits the grant and token digest - `inst-state-create`
2. [ ] - `p1` - **FROM** Active **TO** Active **WHEN** the current-revision level change commits - `inst-state-change-level`
3. [ ] - `p1` - **FROM** Active **TO** Revoked **WHEN** revocation commits - `inst-state-revoke`

A failed transaction preserves the previous state. Active grants survive restart and disconnect. Disconnect discards the connection redaction map. Revoked is terminal. A user who loses a token revokes the grant and creates a new grant with a fresh token and ID.

## 5. Definitions of Done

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

The core **MUST** deny `transcript_subscribe`, `levels_subscribe`, `cards_subscribe`, `ask_start` and `self_test_run`. It must also deny commands that require a window or OS action, manage grants or credentials, handle account sign-in or control privacy. `settings_update`, `change_undo` and `change_redo` are always `never`. Discovery and exact-name invocation enforce these exclusions at all grant levels.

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

The core **MUST** serve `external_grant_list`, `external_grant_create`, `external_grant_set_level` and `external_grant_revoke` to Settings. It persists only the unique token digest and returns the plaintext token only in the successful creation reply. The list returns grant metadata and last use when available. Use the timestamp of the most recent committed tool-result audit row for the grant. Settings list replies, logs, audit records and change records omit token material and digests. Revocation survives restart and preserves historical attribution.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-revoke`
- `cpt-noter-state-core-external-mcp-grant`

**Touches**:
- Settings grant API, `cpt-noter-dbtable-external-mcp-grants` and `audit_log`.

### Whole-transcript request and response

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-transcript-snapshot`

The core **MUST** return the existing `TranscriptSnapshot` by call ID through the read-level `transcript_snapshot` command. It reuses snapshot assembly without engine startup or subscription state. The whole response passes through the gate. Use the existing snapshot read path to avoid per-segment lookups. The response is a single snapshot, so no subscription or pagination rules apply.

**Implements**:
- `cpt-noter-flow-core-external-mcp-read`
- `cpt-noter-algo-core-external-mcp-release`

**Constraints**: `cpt-noter-constraint-core-external-mcp-transcript-snapshot`.

**Touches**:
- `transcript_snapshot`, `TranscriptSnapshot` and transcript read services.

### Generic MCP tool schemas

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-tool-schemas`

`noter-protocol` **MUST** define and export schemas for `list_commands` and `invoke_command`. The bridge serves those schemas through `tools/list`. The command registry supplies discovery metadata and typed dispatch validates each actual command's arguments.

**Implements**:
- `cpt-noter-flow-core-external-mcp-discover`
- `cpt-noter-algo-core-external-mcp-authorize`

**Constraints**: `cpt-noter-constraint-core-external-mcp-tool-schemas`.

**Touches**:
- Protocol MCP types, contract exporter and `cpt-noter-interface-external-mcp-tools`.

### External Agents pane contract

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-pane`

The contract **MUST** serialize the External Agents `SettingsPane` as `external_agents` and include it in generated bindings. The External Agents UI feature owns its position after Models & Runtimes, copyable instructions and accessibility behavior.

**Implements**:
- `cpt-noter-flow-core-external-mcp-grant`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- `SettingsPane`, generated bindings and `cpt-noter-component-ui-external-agents-pane`.

### Socket authentication

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-socket-auth`

The core **MUST** bind each external connection to one active grant on the existing mode 0600 socket. Token comparison uses constant-time digest comparison. The socket retains the existing JSON-RPC framing, request size bound and request IDs. External and per-run credentials cannot authenticate for one another's requests. The core drops external connection state on disconnect or revocation and preserves the grant across a restart until the user revokes it.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-revoke`

**Touches**:
- `run/core.sock`, core socket handler and grant lookup.

### External command dispatch

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-dispatch`

The core **MUST** check the grant and privacy before dispatch and invoke an eligible command through `dispatch_json` with no Channel. It uses the owning service's normal validation, writer and post-commit notifications. Authenticated command failures keep their typed error codes where safe. M6 exposes `transcript_rename_speaker`, `transcript_name_speakers`, `transcript_split_segment` and `transcript_fix_term` as edits. Free-text replacement of a segment is deferred.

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

The gate **MUST** commit one durable audit row before each released tool result, including discovery and safe typed refusals. The row identifies the client, grant and command or tool without recording a model-run or runtime ID. The core releases no result payload if audit or policy verification fails. Logs and transport errors expose no protected result content. If transport fails after mutation commit, the bridge avoids automatic replay. The client can read current state or the user can inspect History before retrying.

**Implements**:
- `cpt-noter-algo-core-external-mcp-release`

**Touches**:
- `audit_log`, result gate and socket response.

### External stdio mode

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-binary`

The client **MUST** start `noter-mcp` in external mode over MCP stdio and supply its Settings token. The binary forwards discovery and invocation over `run/core.sock` while Noter is running. It uses stdout for MCP frames and scrubbed stderr for diagnostics. It has no database access, network crate or TCP listener. Per `cpt-noter-dod-core-mcp-transport`, Noter starts the per-run child with a token that ends with the run. The external client starts its own child and its grant lasts until the user revokes it.

**Implements**:
- `cpt-noter-flow-core-external-mcp-authenticate`
- `cpt-noter-flow-core-external-mcp-discover`

**Touches**:
- `crates/noter-mcp`, MCP stdio and `cpt-noter-interface-external-mcp-tools`.

### Verification and gate

- [ ] `p7` - **ID**: `cpt-noter-dod-core-external-mcp-verify`

The delivered feature **MUST** pass the unit, conformance and real-core E2E criteria below. Contract changes follow ADR-0001. Update the generated contract through `just contract-regen` and put the five new commands in M6. Retain the existing milestone placements of reused commands. Manual client compatibility is verified against Claude Code and Codex over stdio. The existing binary signing and bundling work belongs to the release owner.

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

- [ ] Protocol unit tests enumerate the complete IPC registry, check the exported level of every command, verify the default `never` and enforce every fixed exclusion. Cover destructive side effects during merges, the four transcript edits, and read-level `transcript_snapshot`.
- [ ] Protocol unit tests check the two generated tool schemas, external caller and actor serialization, the four Settings grant commands and the `external_agents` pane ID. Existing callers, actors and pane IDs still deserialize.
- [ ] Core unit and integration tests verify one-time token return, digest-only persistence, active grants after restart, stale level edits, revocation after restart and missing or wrong tokens. Verify open connections lose access on revocation and use the new level after a downgrade. Race revoke and downgrade against dispatch and result release.
- [ ] Core integration tests exercise the three grant levels against both discovery and exact-name invocation. They cover forbidden commands, malformed arguments, unknown commands, missing records and stale revisions. They verify the same refusal even when the client skips discovery.
- [ ] Gate tests exercise Local only, Cloud with redaction and Cloud allowed. They cover sensitive calls and sources, derived results without a call ID, nested content and safe typed refusals. Force policy and audit failures and verify that no tool payload is delivered. Successful delivery has exactly one preceding audit row with the external identity and command or tool name.
- [ ] Core integration tests confirm pseudonym consistency during a connection and recognized-name restoration before writing. Unknown pseudonyms fail before mutation. Reconnecting clears the map. IDs, revisions and change handles survive redaction.
- [ ] Core integration tests verify a direct item edit and whole-call deletion with external History actors. Replayable edits can be undone by the user. Whole-call deletions have no undo handle and the change rows retain no deleted record content. Force a disconnect after commit and verify the bridge does not replay the write.
- [ ] Desktop conformance tests exercise all five M6 commands against the generated contract and real core. Check Settings scope, token omission on list, current grant metadata and error shapes. Check snapshot parity with the existing transcript assembly and verify that snapshot reads create no subscription or engine startup. Exercise a large snapshot with the gate and audit active.
- [ ] A binary integration test starts the built `noter-mcp` against the real core over stdio. Verify schema exchange, exactly one request-correlated result or error, the unavailable-core result and separation from per-run tokens and staged writes. Verify socket mode 0600 and absence of a TCP listener.
- [ ] Real-core E2E `cpt-noter-seq-settings-connect-external-agent` creates a grant in Settings, checks the one-time token, invokes an eligible transcript read through external stdio and refreshes the last-use metadata. Cover level change and call the client with its current level.
- [ ] Real-core E2E `cpt-noter-seq-settings-revoke-external-agent` confirms revocation in Settings and checks that a subsequent request on the open connection and a fresh connection both fail. Past audit and change records still identify the client. Include the cancellation path.
