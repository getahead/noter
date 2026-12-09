---
title: "Feature: Copilot measured gate"
description: "Recorded-call latency, the 60-minute council cost and the PRD usefulness targets measured with a real Claude. Split out of the copilot loop; owner-gated, issue #1418."
status: PROPOSED
version: "0.1"
date: "2026-12-09"
milestone: M4
lane: core
decomposition: docs/DECOMPOSITION-core.md
design: docs/DESIGN-core.md
---

# Feature: Copilot measured gate

<!-- toc -->

- [1. Feature Context](#1-feature-context)
  - [1.1 Overview](#11-overview)
  - [1.2 Purpose](#12-purpose)
  - [1.3 Actors](#13-actors)
  - [1.4 References](#14-references)
- [2. Actor Flows (CDSL)](#2-actor-flows-cdsl)
  - [Measure the copilot](#measure-the-copilot)
- [3. Processes / Business Logic (CDSL)](#3-processes--business-logic-cdsl)
  - [Measurement process](#measurement-process)
- [4. States (CDSL)](#4-states-cdsl)
  - [Measurement state](#measurement-state)
- [5. Definitions of Done](#5-definitions-of-done)
  - [Measured gate](#measured-gate)
- [6. Acceptance Criteria](#6-acceptance-criteria)
- [7. Additional Context](#7-additional-context)

<!-- /toc -->

- [ ] `p5` - **ID**: `cpt-noter-featstatus-core-copilot-measures`

## 1. Feature Context

- [ ] `p5` - `cpt-noter-feature-core-copilot-measures`

### 1.1 Overview

Split out of `cpt-noter-feature-core-copilot` (9 Dec 2026, issue #1418) so the loop can close with its scripted perf scenarios. The measurements here need a real Claude runtime on a Mac and are owner-gated. Not started.

### 1.2 Purpose

Prove the copilot meets its latency and cost budgets and its usefulness targets before the flag is enabled and the draft surface frozen.

### 1.3 Actors

| Actor | Role in Feature |
|-------|-----------------|
| Owner | Runs the measured session and reads the result |
| Noter core (system) | Records stage timings, cost and card outcomes |

### 1.4 References

- **Parent feature**: [core-copilot.md](core-copilot.md)
- **Issue**: #1418

## 2. Actor Flows (CDSL)

### Measure the copilot

- [ ] `p5` - **ID**: `cpt-noter-flow-core-copilot-measures-run`

**Actor**: Owner

**Steps**:
1. [ ] - `p1` - Replay recorded calls with a real Claude runtime and record per-path latency - `inst-measure-latency`
2. [ ] - `p1` - Run the 60-minute default API-key council and record its cost - `inst-measure-cost`
3. [ ] - `p1` - Compute useful-or-used, unhelpful, per-agent useful and merge shares - `inst-measure-shares`

## 3. Processes / Business Logic (CDSL)

### Measurement process

Not applicable: the loop already records stage timings and outcomes (`cpt-noter-feature-core-copilot`).

## 4. States (CDSL)

### Measurement state

Not applicable.

## 5. Definitions of Done

### Measured gate

- [ ] `p5` - **ID**: `cpt-noter-dod-core-copilot-measures`

The latency gate **MUST** measure Answer p50 at most 5 s, p95 at most 9 s; Context and Ask p50 at most 6 s, p95 at most 10 s; Catch-up p50 at most 5 s, p95 at most 8 s. Q3's selected output path **MUST** pass those checks before enabling the flag and freezing the draft surface.

**Implements**:
- `cpt-noter-flow-core-copilot-measures-run`

## 6. Acceptance Criteria

- [ ] Recorded-call latency meets the path budgets; the 60-minute default API-key council costs at most $1. Useful-or-used share, unhelpful share, per-agent useful share and merge share are measured against the PRD targets (30 %, 10 %, 25 % and 15 % respectively).

## 7. Additional Context

Owner-gated: needs a Mac with a Claude key. Tracked in issue #1418.
