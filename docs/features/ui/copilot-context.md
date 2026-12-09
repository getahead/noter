---
title: "Feature — Context chips"
description: "The In context chips of the call screen: pin, unpin and drop. Split out of the live copilot feature; v1.x, the core answers feature_disabled."
status: DRAFT
version: "1.0"
date: "2026-12-09"
feature: cpt-noter-feature-ui-copilot-context
milestone: v1.x
---

# Feature: Context chips

<!-- toc -->

- [1. Feature Context](#1-feature-context)
  - [1.1 Overview](#11-overview)
  - [1.2 Purpose](#12-purpose)
  - [1.3 Actors](#13-actors)
  - [1.4 References](#14-references)
- [2. Actor Flows (CDSL)](#2-actor-flows-cdsl)
  - [Change context chips](#change-context-chips)
- [3. Processes / Business Logic (CDSL)](#3-processes--business-logic-cdsl)
  - [Apply a chip change](#apply-a-chip-change)
- [4. States (CDSL)](#4-states-cdsl)
  - [Chip state](#chip-state)
- [5. Definitions of Done](#5-definitions-of-done)
  - [Context chips](#context-chips)
- [6. Acceptance Criteria](#6-acceptance-criteria)
- [7. Additional Context](#7-additional-context)

<!-- /toc -->

- [ ] `p5` - **ID**: `cpt-noter-featstatus-ui-copilot-context`

## 1. Feature Context

- [ ] `p5` - `cpt-noter-feature-ui-copilot-context`

### 1.1 Overview

Split out of `cpt-noter-feature-ui-copilot` (decision of 9 Dec 2026, issue #1387) so that feature can close at M4. Context chips are v1.x: the core answers `context_chip_set` with `feature_disabled`, the v1 spec has no **In context:** row, and the prototype's local chip edits cannot be reported as persisted. This feature stays open, not started, and ships with the core path for context chips (DESIGN-core, Copilot loop).

### 1.2 Purpose

Let the user see and change what the council reads, once the core can persist context chips.

### 1.3 Actors

| Actor | Role in Feature |
|-------|-----------------|
| Primary user | Pins, unpins and drops context chips during a call |
| Noter core (system) | Supplies chips and persists the change (v1.x) |

### 1.4 References

- **Design elements**: `cpt-noter-component-ui-context-chip`
- **Parent feature**: [copilot.md](copilot.md) (section 7, contract gaps)
- **Frozen command**: `context_chip_set` (delivered as a draft refusal by `cpt-noter-feature-ui-copilot`)

## 2. Actor Flows (CDSL)

### Change context chips

- [ ] `p5` - **ID**: `cpt-noter-flow-ui-copilot-context`

**Actor**: Primary user

**Success Scenarios**:
- **In context:** shows past calls, carried items and document sections; suggested items say **Not reviewed**

**Error Scenarios**:
- `context_chip_set` returns `feature_disabled` in v1; the prototype's local chip edits cannot be reported as persisted

**Steps**:
1. [ ] - `p1` - UI: render supplied context chips with source glyphs, truncated labels with full help tags, and the pin or **Not reviewed** tag - `inst-chips`
2. [ ] - `p1` - User opens a chip menu with click, Return or Space; ← and → move through the group; Delete selects **Drop from Context** - `inst-chip-menu`
3. [ ] - `p1` - API: `context_chip_set` with context item id and pin, unpin or drop action - `inst-chip-set`
4. [ ] - `p1` - **IF** the result is `feature_disabled`: keep the previous chip state and show the feature-unavailable status; screen picking remains v1.x - `inst-chip-disabled`
5. [ ] - `p1` - **IF** the core supports the action: apply its returned chip; drop shows **Dropped · Undo** only when a core-backed restoration path exists, as required by section 7 - `inst-chip-result`
6. [ ] - `p1` - **RETURN** confirmed context or its explicit contract limitation - `inst-return-context`

## 3. Processes / Business Logic (CDSL)

### Apply a chip change

Not applicable: no process beyond the flow above.

## 4. States (CDSL)

### Chip state

Not applicable: chip state follows the core's supplied list.

## 5. Definitions of Done

### Context chips

- [ ] `p5` - **ID**: `cpt-noter-dod-ui-copilot-context-chips`

The system **MUST** show the chips the core supplies and apply pin, unpin and drop only through a core that supports them; until then it keeps the previous chip state and says the feature is unavailable. Not started: v1.x.

**Implements**:
- `cpt-noter-flow-ui-copilot-context`

**Touches**:
- Commands: `context_chip_set`

## 6. Acceptance Criteria

- [ ] Contract gaps in section 7 of the copilot spec have an agreed core path and real-core tests before their affected UI is called delivered; no local simulation is accepted as persistence

## 7. Additional Context

Parent feature: [copilot.md](copilot.md). Tracked in issue #1387.
