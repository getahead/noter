---
title: "Feature: External Agents"
description: "Create, limit and revoke access grants for external Claude Code and Codex clients in Settings."
status: DRAFT
version: "1.0"
date: "2026-12-11"
feature: cpt-noter-feature-ui-external-agents
milestone: M6
---

# Feature: External Agents

- [ ] `p7` - **ID**: `cpt-noter-featstatus-ui-external-agents`

## Changelog

- 2026-12-11: Specify the External Agents Settings pane and its grant management flows.

<!-- toc -->

- [Changelog](#changelog)
- [1. Feature Context](#1-feature-context)
  - [1.1 Overview](#11-overview)
  - [1.2 Purpose](#12-purpose)
  - [1.3 Actors](#13-actors)
  - [1.4 References](#14-references)
- [2. Actor Flows (CDSL)](#2-actor-flows-cdsl)
  - [Create and connect an external agent](#create-and-connect-an-external-agent)
  - [Change a grant's level](#change-a-grants-level)
  - [Revoke a grant](#revoke-a-grant)
- [3. Processes / Business Logic (CDSL)](#3-processes--business-logic-cdsl)
  - [Load and present grant metadata](#load-and-present-grant-metadata)
  - [Copy connection instructions](#copy-connection-instructions)
- [4. States (CDSL)](#4-states-cdsl)
  - [Grant list](#grant-list)
  - [Grant creation view](#grant-creation-view)
  - [Active grant row](#active-grant-row)
- [5. Definitions of Done](#5-definitions-of-done)
  - [Register the pane and show grant metadata](#register-the-pane-and-show-grant-metadata)
  - [Reveal and copy the token once](#reveal-and-copy-the-token-once)
  - [Apply confirmed permission changes and revocations](#apply-confirmed-permission-changes-and-revocations)
- [6. Acceptance Criteria](#6-acceptance-criteria)
  - [Test scenarios and screenshots](#test-scenarios-and-screenshots)
- [7. Additional Context](#7-additional-context)

<!-- /toc -->

## 1. Feature Context

- [ ] `p7` - `cpt-noter-feature-ui-external-agents`

### 1.1 Overview

Users create, limit and revoke access for external Claude Code and Codex clients in Settings. External Agents is the 12th pane added to Settings and appears fourth in the M6 list, immediately after Models & Runtimes.

### 1.2 Purpose

Users can see which clients have grants, what each grant permits and which privacy mode applies. The pane gives users a way to copy connection instructions at creation and find the audit trail later.

The core feature owns grant storage, command authorization, the result gate, audit writes and History attribution. The external client starts the stdio process.

**Requirements**: PRD › Scope › External agent access and PRD › Security, privacy and permissions.

**Principles**: `cpt-noter-principle-keyboard-first`, `cpt-noter-principle-privacy-visible`, `cpt-noter-principle-degrade-visibly`

### 1.3 Actors

| Actor | Role in Feature |
|-------|-----------------|
| Primary user | Creates a named grant, configures the client, changes its level and revokes it |
| Noter core | Owns grants and returns confirmed metadata through the Settings bridge |
| External Claude Code or Codex client | Starts the stdio process and uses the grant while Noter is running |

### 1.4 References

- **PRD**: [PRD.md](../../PRD.md) › Scope › External agent access and Security, privacy and permissions
- **Design**: [DESIGN.md](../../DESIGN.md) › Settings window, External Agents Settings pane and UI-core IPC
- **Design elements**: `cpt-noter-component-screen-settings`, `cpt-noter-component-ui-external-agents-pane`, `cpt-noter-interface-ui-core-ipc`, `cpt-noter-component-screen-dialogs`
- **Stories**: `cpt-noter-seq-settings-connect-external-agent`, `cpt-noter-seq-settings-revoke-external-agent`
- **Dependencies**: `cpt-noter-feature-ui-settings`, `cpt-noter-feature-ui-core-bridge`, `cpt-noter-feature-ui-dialogs-host`, `cpt-noter-feature-core-external-mcp`
- **Decision**: [ADR-0005](../../ADR/0005-external-mcp-access.md)
- **Commands**: `settings_get` (M0), `external_grant_list`, `external_grant_create`, `external_grant_set_level` and `external_grant_revoke` (M6)

## 2. Actor Flows (CDSL)

**Use cases**: PRD › Scope › External agent access.

### Create and connect an external agent

- [x] `p7` - **ID**: `cpt-noter-flow-ui-external-agents-create-and-connect`

**Actor**: Primary user

**Story**: `cpt-noter-seq-settings-connect-external-agent`

**Success Scenarios**:
- The user creates a named grant, copies the instructions for Claude Code or Codex and checks the first use in Settings.
- The user closes the creation view and can still see the grant's metadata.

**Error Scenarios**:
- A create refusal keeps the name and level in the open form and shows the typed error.
- A clipboard failure leaves the content selectable until the creation view closes.
- A lost token calls for revoking the old grant and creating a replacement.

**Steps**:
1. [x] - `p7` - User opens External Agents in Settings - `inst-open-pane`
2. [x] - `p7` - Run `cpt-noter-algo-ui-external-agents-load-pane` to show the current grants and privacy mode - `inst-load-pane`
3. [x] - `p7` - User selects **Add Grant…** and enters a name - `inst-open-form`
4. [x] - `p7` - Show **Read** as the default and offer **Read and Edit** and **Read, Edit and Delete** - `inst-show-levels`
5. [x] - `p7` - Explain that permitted edits and deletions take effect directly - `inst-explain-levels`
6. [x] - `p7` - API: `external_grant_create` with the name and selected level on submission - `inst-api-create`
7. [x] - `p7` - **IF** the core refuses creation - `inst-if-create-refused`
   1. [x] - `p7` - **RETURN** the open form with its values and a localized typed error - `inst-show-create-error`
8. [x] - `p7` - Add the confirmed row and show the token once in the creation view with separate connection instructions for each client - `inst-show-token`
9. [x] - `p7` - **IF** the user chooses a copy control - `inst-if-copy`
   1. [x] - `p7` - Run `cpt-noter-algo-ui-external-agents-copy-instructions` for the chosen client - `inst-copy-instructions`
10. [x] - `p7` - Clear the token and any content that includes it when the creation view closes - `inst-clear-token`
11. [x] - `p7` - User configures and starts the chosen client while Noter runs - `inst-connect-client`
12. [x] - `p7` - User sends a tool request from the connected client and receives the result the core releases through the gate - `inst-use-client`
13. [x] - `p7` - Refresh grant metadata when the user returns to check last use - `inst-refresh-last-use`
14. [x] - `p7` - **RETURN** the grant list with the last use the core reports - `inst-return-last-use`

### Change a grant's level

- [ ] `p7` - **ID**: `cpt-noter-flow-ui-external-agents-change-level`

**Actor**: Primary user

**Story**: Permission changed path in `cpt-noter-seq-settings-connect-external-agent`.

**Success Scenarios**:
- The row shows the new level once the core confirms it.

**Error Scenarios**:
- A refusal leaves the last confirmed level in place while the pane reports the typed error. On a stale revision the pane reloads current grant metadata and requires a new user selection.

**Steps**:
1. [ ] - `p7` - User selects a different level on an active grant row - `inst-select-level`
2. [ ] - `p7` - API: `external_grant_set_level` with the grant ID, selected level and confirmed `rev` - `inst-api-set-level`
3. [ ] - `p7` - Keep the confirmed level visible while the request runs and disable another change on that row - `inst-await-level`
4. [ ] - `p7` - **IF** the core refuses the change - `inst-if-level-refused`
   1. [ ] - `p7` - **RETURN** the active row with the localized typed error. For `conflict` with `detail.current_rev`, reload grant metadata, store its revision and show the latest confirmed level before another selection. Never resubmit the rejected choice automatically - `inst-show-level-error`
5. [ ] - `p7` - **RETURN** the active row with the confirmed level and new `rev` - `inst-return-level`

### Revoke a grant

- [ ] `p7` - **ID**: `cpt-noter-flow-ui-external-agents-revoke`

**Actor**: Primary user

**Story**: `cpt-noter-seq-settings-revoke-external-agent`

**Success Scenarios**:
- The pane removes the active row and announces revocation after the core confirms it.
- The core refuses a subsequent invocation from the revoked client, even on a connection that was already open.

**Error Scenarios**:
- Cancel returns focus to the row without sending a command.
- A revoke refusal keeps the row and shows the typed error.

**Steps**:
1. [ ] - `p7` - User selects **Revoke…** on the active row - `inst-choose-revoke`
2. [ ] - `p7` - Show a native alert naming the grant and explaining that future access ends and the client may keep data it already received - `inst-confirm-revoke`
3. [ ] - `p7` - **IF** the user cancels - `inst-if-revoke-cancelled`
   1. [ ] - `p7` - **RETURN** focus to the row without an IPC call - `inst-restore-row-focus`
4. [ ] - `p7` - API: `external_grant_revoke` with the grant ID after confirmation - `inst-api-revoke`
5. [ ] - `p7` - **IF** the core refuses revocation - `inst-if-revoke-refused`
   1. [ ] - `p7` - **RETURN** the active row with the localized typed error - `inst-show-revoke-error`
6. [ ] - `p7` - Remove the active row after confirmation and announce revocation - `inst-remove-row`
7. [ ] - `p7` - **RETURN** the active grant list with focus on the next available row or **Add Grant…** - `inst-return-grants`

## 3. Processes / Business Logic (CDSL)

### Load and present grant metadata

- [x] `p7` - **ID**: `cpt-noter-algo-ui-external-agents-load-pane`

**Input**: a pane open, return or retry and the Settings bridge

**Output**: current grant rows and privacy text, the empty state or a retryable load error

**Steps**:
1. [x] - `p7` - Read the current privacy mode from the Settings state backed by `settings_get` - `inst-read-privacy`
2. [x] - `p7` - API: `external_grant_list` for active grant metadata including `rev` - `inst-api-list`
3. [x] - `p7` - **IF** either read fails - `inst-if-load-failed`
   1. [x] - `p7` - **RETURN** a localized load error with retry - `inst-return-load-error`
4. [x] - `p7` - **IF** the core returns no active grants - `inst-if-empty`
   1. [x] - `p7` - **RETURN** the empty state with **Add Grant…** and the Privacy audit link - `inst-return-empty`
5. [x] - `p7` - **FOR EACH** active grant - `inst-for-each-grant`
   1. [x] - `p7` - Show its name, confirmed level, current privacy mode, **Sensitive data blocked**, last use and **Revoke…** - `inst-show-grant`
   2. [x] - `p7` - **IF** the core reports no last use - `inst-if-never-used`
      1. [x] - `p7` - Show **Never used** - `inst-show-never-used`
6. [x] - `p7` - **RETURN** the grant rows with **Add Grant…** and a link to **What left this Mac** in Settings › Privacy - `inst-return-rows`

### Copy connection instructions

- [x] `p7` - **ID**: `cpt-noter-algo-ui-external-agents-copy-instructions`

**Input**: the selected client and one-time token in the open creation view

**Output**: a clipboard result and localized text feedback

**Steps**:
1. [x] - `p7` - Resolve the catalogue template for the selected client and substitute the token for this view - `inst-render-client-instructions`
2. [x] - `p7` - **TRY** copying that client's instructions and token to the clipboard after warning that other apps can read the clipboard - `inst-try-copy`
3. [x] - `p7` - **CATCH** a clipboard failure - `inst-catch-copy`
   1. [x] - `p7` - **RETURN** a text error beside the copy control and keep the instructions selectable for retry or manual copy - `inst-return-copy-error`
4. [x] - `p7` - **RETURN** a text confirmation that the selected instructions were copied. Disable both copy controls after the first successful clipboard write - `inst-return-copied`

Both templates tell the user to keep Noter running and use the installed path to the bundled `noter-mcp` binary in external mode. The templates pass the token in the child environment described in the [core FEATURE](../core/core-external-mcp.md). Claude Code keeps the token in its private MCP entry in `~/.claude.json`. Codex keeps it in its own MCP entry in `~/.codex/config.toml` by default. Tell the user to keep the token out of shared project files. Follow the published client configuration syntax. [Claude Code MCP docs](https://code.claude.com/docs/en/mcp), [Codex MCP docs](https://learn.chatgpt.com/docs/extend/mcp?surface=cli)

## 4. States (CDSL)

### Grant list

- [ ] `p7` - **ID**: `cpt-noter-state-ui-external-agents-grant-list`

**States**: LOADING, EMPTY, READY, LOAD_ERROR

**Initial State**: LOADING

**Transitions**:
1. [ ] - `p7` - **FROM** LOADING **TO** EMPTY **WHEN** both reads succeed and the list has no active grants - `inst-load-empty`
2. [ ] - `p7` - **FROM** LOADING **TO** READY **WHEN** both reads succeed and the list has active grants - `inst-load-ready`
3. [ ] - `p7` - **FROM** LOADING **TO** LOAD_ERROR **WHEN** either read fails - `inst-load-error`
4. [ ] - `p7` - **FROM** LOAD_ERROR **TO** LOADING **WHEN** the user retries - `inst-retry-load`
5. [ ] - `p7` - **FROM** EMPTY or READY **TO** LOADING **WHEN** the user returns to check last use - `inst-reload-grants`
6. [ ] - `p7` - **FROM** EMPTY **TO** READY **WHEN** the core creates the first active grant - `inst-add-first-grant`
7. [ ] - `p7` - **FROM** READY **TO** EMPTY **WHEN** the core confirms revocation of the final active grant - `inst-revoke-last-grant`

### Grant creation view

- [x] `p7` - **ID**: `cpt-noter-state-ui-external-agents-creation-view`

**States**: CLOSED, FORM, CREATING, REVEALED

**Initial State**: CLOSED

**Transitions**:
1. [x] - `p7` - **FROM** CLOSED **TO** FORM **WHEN** the user chooses **Add Grant…** - `inst-open-creation`
2. [x] - `p7` - **FROM** FORM **TO** CREATING **WHEN** the user submits the name and level - `inst-submit-creation`
3. [x] - `p7` - **FROM** CREATING **TO** FORM **WHEN** the core refuses creation - `inst-return-to-form`
4. [x] - `p7` - **FROM** CREATING **TO** REVEALED **WHEN** the core returns the created grant and the one-time token for the open view - `inst-reveal-created-token`
5. [x] - `p7` - **FROM** REVEALED **TO** REVEALED **WHEN** the copy result changes the text feedback - `inst-update-copy-feedback`
6. [x] - `p7` - **FROM** FORM, CREATING or REVEALED **TO** CLOSED **WHEN** the view closes or the user leaves the pane - `inst-dismiss-creation`
7. [x] - `p7` - **FROM** any state **TO** the same state **WHEN** a dismissed submission completes. Discard its token and refresh confirmed grant metadata when the pane is available - `inst-handle-dismissed-submission`

### Active grant row

- [ ] `p7` - **ID**: `cpt-noter-state-ui-external-agents-grant-row`

**States**: ACTIVE, CHANGING_LEVEL, CONFIRMING_REVOKE, REVOKING, REMOVED

**Initial State**: ACTIVE

**Transitions**:
1. [ ] - `p7` - **FROM** ACTIVE **TO** CHANGING_LEVEL **WHEN** the user chooses a different level - `inst-start-level-change`
2. [ ] - `p7` - **FROM** CHANGING_LEVEL **TO** ACTIVE **WHEN** the core confirms or refuses the change - `inst-settle-level-change`
3. [ ] - `p7` - **FROM** ACTIVE **TO** CONFIRMING_REVOKE **WHEN** the user selects **Revoke…** - `inst-open-revoke-alert`
4. [ ] - `p7` - **FROM** CONFIRMING_REVOKE **TO** ACTIVE **WHEN** the user cancels - `inst-cancel-revoke`
5. [ ] - `p7` - **FROM** CONFIRMING_REVOKE **TO** REVOKING **WHEN** the user confirms - `inst-submit-revoke`
6. [ ] - `p7` - **FROM** REVOKING **TO** ACTIVE **WHEN** the core refuses revocation - `inst-retain-grant`
7. [ ] - `p7` - **FROM** REVOKING **TO** REMOVED **WHEN** the core confirms revocation - `inst-complete-revoke`

## 5. Definitions of Done

### Register the pane and show grant metadata

- [ ] `p7` - **ID**: `cpt-noter-dod-ui-external-agents-pane`

The pane **MUST** use the `external_agents` ID from the `SettingsPane` contract in the [core FEATURE](../core/core-external-mcp.md). Settings search and deep links **MUST** open the pane. Every user-facing string **MUST** use a key in the one message catalogue, `apps/desktop/src/i18n/en.ts`. This includes search keywords, client instruction templates, status and error text, and native alert copy. The pane **MUST** support keyboard navigation, VoiceOver and wrapping for longer translations.

**Implements**:
- `cpt-noter-algo-ui-external-agents-load-pane`
- `cpt-noter-state-ui-external-agents-grant-list`

**Constraints**: `cpt-noter-constraint-accessibility-baseline`

**Touches**:
- Commands: `settings_get`, `external_grant_list`
- Tests: pane registration, search, empty and populated panes, load failure and retry, privacy metadata and audit navigation

### Reveal and copy the token once

- [x] `p7` - **ID**: `cpt-noter-dod-ui-external-agents-token`

The creation view **MUST** show the plaintext token once from the create response. It **MUST** warn about clipboard access before copying and allow one successful copy of token-bearing instructions per creation. The pane **MUST** clear the token and rendered instructions on dismissal. The pane **MUST** keep plaintext out of later reads, persisted UI state, logs and errors. The core persists only the token hash under ADR-0005. The user can keep a saved copy of the plaintext token in their macOS Keychain. Settings keeps plaintext only for the open creation view.

**Implements**:
- `cpt-noter-flow-ui-external-agents-create-and-connect`
- `cpt-noter-algo-ui-external-agents-copy-instructions`
- `cpt-noter-state-ui-external-agents-creation-view`

**Touches**:
- Commands: `external_grant_create`, `external_grant_list`
- Tests: creation refusal, successful creation, both copy paths, clipboard failure, dismissal and token loss

### Apply confirmed permission changes and revocations

- [ ] `p7` - **ID**: `cpt-noter-dod-ui-external-agents-manage-grant`

The pane **MUST** show permission and revocation changes after core confirmation. The native alert **MUST** offer cancel and explain the consequences of revocation. A failed operation **MUST** preserve confirmed data and report the error. A stale revision **MUST** trigger a refresh of the grant metadata and require a new user selection before retrying. Past audit and History entries continue to identify the external client after revocation.

The row **MUST** accept one pending action at a time.

**Implements**:
- `cpt-noter-flow-ui-external-agents-change-level`
- `cpt-noter-flow-ui-external-agents-revoke`
- `cpt-noter-state-ui-external-agents-grant-row`

**Touches**:
- Commands: `external_grant_set_level`, `external_grant_revoke`
- Tests: accepted and refused level changes, native confirmation and cancel, revocation refusal and post-revocation denial

`just gate` passes

## 6. Acceptance Criteria

- [ ] The Settings navigation and search expose all 12 panes. A contract deep link selects External Agents after Models & Runtimes.
- [ ] Each active row shows its confirmed level, the current privacy mode, **Sensitive data blocked** and the last use or **Never used**. The Privacy link opens **What left this Mac**.
- [ ] The M6 External Agents feature updates the existing Privacy audit view to label external recipients as **External client** and show the client label and tool or command.
- [ ] The creation form defaults to **Read**. Each client has its own instructions and copy feedback. After dismissal or reopen, ordinary Settings reads expose grant metadata only.
- [ ] A refused write keeps confirmed data visible. Cancelled revocation returns focus to the row. Confirmed revocation removes the row and prevents further access on the open client connection.
- [ ] Keyboard and VoiceOver can reach controls and read feedback. All pane strings come from the catalogue. Labels wrap at the minimum Settings width in both pseudo-locales.

### Test scenarios and screenshots

| Evidence | Scenarios |
|----------|-----------|
| UI unit tests | Extend `search.test.ts` and `settings-window.test.tsx` for the pane count, order, search and deep links. Cover load and retry, current privacy mode, last-use formatting, default level, create refusal and token disposal in the pane unit tests. Verify both client copy paths warn about clipboard access, allow retry after failure and stop after the first successful copy. |
| UI conformance tests | Drive the two DESIGN stories through the bridge fake. Assert the exact grant commands and arguments. Cover confirmed and refused level changes, cancel without IPC, revoke refusal and success, and return of metadata without the token. |
| UI stale-revision conformance test | Assert that the pane sends grant ID, selected level and confirmed `rev`. Return `conflict` with `detail.current_rev` and assert that the pane reports it, refreshes the confirmed level and revision, and sends no repeat write until the user chooses again. |
| E2E `cpt-noter-seq-settings-connect-external-agent` | Use `noter-core-harness` to create a grant through Settings and read a cloud-eligible transcript through real stdio under Cloud allowed. Open the real Privacy view and verify the external recipient label, client label and tool or command from the audit row. Check last use, token lifetime after closure, level change and replacement after token loss. Cover creation and copy refusals through controlled test failures. |
| E2E `cpt-noter-seq-settings-revoke-external-agent` | Use `noter-core-harness` to cancel and confirm revocation. Confirm the row remains on refusal. Verify the core refuses the client's next invocation on its open connection after revocation. |
| Screenshot scenarios | Empty pane, populated pane, load error, Add Grant form, token and connect view with a test-only token, copy failure, row action error and native revoke confirmation. Exercise populated and creation views at minimum width with wrapped pseudo-locale labels. |

## 7. Additional Context

**Reuse.** Use the Settings shell, shared form controls and sheets, and the native alert host. Use the existing bridge for every Settings command.

**Privacy and History.** Local only blocks external data release. Cloud with redaction applies the core's redaction policy. Cloud allowed permits eligible results. The gate blocks sensitive data at every grant level. The audit entry names the external recipient and tool or command. History identifies the external client that made a write.

**Change log.** 1.0 establishes the M6 pane and its grant, copy and revocation behavior.
