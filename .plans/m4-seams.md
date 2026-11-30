# M4 backend seams (agents, copilot-cards, copilot-loop)

Owner: architect (lane `contract`). Status 28 Nov 2026: agreed by agents, copilot-cards,
copilot-loop and teamlead-backend.

## Ownership

| Thing | Owner | File |
| --- | --- | --- |
| Agent registry, council modes, effective council | agents | `crates/noter-core/src/agents.rs` |
| Card machine, stack, admission, card commands, card hub | copilot-cards | `crates/noter-core/src/cards.rs` (not `copilot.rs`) |
| Signals, ticks, degrade, `CopilotStatus`, `copilot_*` commands | copilot-loop | `crates/noter-core/src/copilot.rs`, `copilot/` |

* Both halves created `copilot.rs`; the loop keeps it (it has submodules), the cards move to
  a top-level `cards.rs` (`mod cards;` in `lib.rs`). The `Core` field stays `cards`.
* `CopilotStatus` has one writer: the loop. It lives in `app.copilot`, one version counter.
  Only the loop has `impl WholeState for CopilotStatus` and publishes `copilot:status`.
  The cards drop `Stack.status`, `default_status`, `send_status`, `update_copilot_status`.
* Feature flag: the cards add `Deps.features: FeatureFlags`, copied into the app snapshot at
  boot. Everyone reads `self.app().features.copilot`.
* Migrations: fixed numbers, agents 18 (`0018_agents.sql`), cards 19 (`0019_cards.sql`),
  whichever merges first. `noter-db` applies every known migration not yet applied and only
  needs the list strictly increasing per owner, so a gap or a late 18 is fine.
* Merge order: agents and cards in any order, then the loop, which wires both seams in its
  own PR and deletes its `shortcut:` stand-ins (`Copilot.council` seed, `Copilot.handed`).

## Seam 1: agents -> loop (effective council)

```rust
// crates/noter-core/src/agents.rs
pub(crate) enum CouncilPhase { Live, PostCall }

pub(crate) struct CouncilAgent {
    pub agent: AgentView,   // runtime, model, effort, tools (empty live), order, status
    pub skill_md: String,
    pub skill_rev: Rev,     // the skill version of this agent
}

pub(crate) struct EffectiveCouncil {
    pub mode: CouncilMode,           // Off: flag off, phase mode off, or local needed and not ready
    pub agents: Vec<CouncilAgent>,   // eligible, council order
    pub paused: Vec<AgentView>,      // status is AgentStatus::Paused { reason, .. }
    pub muted: Vec<AgentView>,       // assigned but in `muted` (new field)
}

impl Core {
    pub(crate) fn effective_council(
        &self,
        call_type: &CallTypeId,
        phase: CouncilPhase,
        muted: &[AgentId],
        local_only: bool,            // was `sensitive`
    ) -> Result<EffectiveCouncil, CoreError>;
}
```

* `local_only` is the caller's reason to stay local: the loop passes sensitive or offline, the
  post-call pipeline the call's sensitivity. The function still adds `PrivacyMode::LocalOnly`.
* `muted` agents are left out of `agents` (spec step `inst-effective-select`) but returned in
  `muted`, so the loop can list them in `CopilotStatus.agents` with `muted: true`.
* The loop deletes its own `Council` and `CouncilAgent`. `AgentLiveState` is built from
  `agents`, `paused` and `muted` in `AgentView.order`; `paused_reason` comes from
  `AgentStatus::Paused { reason }`. `RunRequest`'s skill version is `skill_rev` (per agent in
  parallel; the fused request names the revisions of the skills it carries).
* The council flag (`FeatureFlags.council`, D9): when it is off, `effective_council` keeps at most
  one eligible agent. The loop sets `CopilotStatus.single_agent` from the council size
  (`agents + paused + muted <= 1`), not from the flag.
* The loop reads the council at call start and at the start of every tick, outside its lock,
  and keeps the result (`Copilot.council`); guards and status use the kept copy. No database
  read under the loop lock; a registry change reaches the next tick (spec: within a minute).

## Seam 2: loop -> cards

```rust
// crates/noter-core/src/cards.rs
pub struct TickInfo { pub tick_id: String, pub solicited: bool, pub trigger_at: TimestampMs }

pub struct TickCandidate {
    pub kind: CardKind,
    pub agent: AgentRef,
    pub title: String,
    pub body: Option<String>,
    pub provenance: Option<Provenance>,   // None: "Model guess, unverified"
    pub confidence: f32,
    pub lang: Lang,
    pub embedding: Option<Vec<f32>>,
    pub llm_run_id: Option<LlmRunId>,     // the run that produced this candidate
}

pub type CardShownHook = Arc<dyn Fn(&CallId, &CardId, TimestampMs) + Send + Sync>;

impl Core {
    pub fn admit_cards(&self, call_id: &CallId, tick: &TickInfo, candidates: Vec<TickCandidate>)
        -> Result<Admission, CoreError>;
    pub fn expire_topic_cards(&self, call_id: &CallId) -> Result<Vec<CardId>, CoreError>;
    pub fn visible_cards(&self, call_id: &CallId) -> Result<Vec<CardView>, CoreError>;
    pub fn on_card_shown(&self, hook: CardShownHook);   // every card's first shown time
    pub fn card_key(&self, ctx: &CommandCtx, call_id: &CallId, key: u8, dismiss: bool)
        -> Result<Option<CardMutation>, CoreError>;
    pub(crate) fn cards_call_ended(&self, call_id: &CallId, reason: StreamEndReason);
    /// New. `CardEvent::Status` on the call's card stream; touches only the hub.
    /// `pub` until the loop calls it (dead-code lint), then `pub(crate)`.
    pub fn send_card_status(&self, call_id: &CallId, status: &CopilotStatus);
}
```

* The loop converts `skills::CardCandidate` to `TickCandidate` (it has the packet to resolve
  evidence ids, the council for `AgentRef`, the embedder) and deletes `TickOutput`. Run ids
  travel per candidate, the tick id and trigger time in `TickInfo`.
* The cards keep all admission rules (0.6, duplicates, merge, 12 s late, 45 s rate, rank).
  The loop keeps speculation, the privacy epoch and the "Ask skipped if the topic moved" rule.
* Status on the card stream: in `copilot_refresh` the loop stores the new status in
  `app.copilot`, releases the app lock, then calls `send_card_status` (still under
  `copilot.live`, so two refreshes cannot send out of order).
* `cards_subscribe` snapshot: status is `self.app().copilot.clone()`, read inside the
  subscribe snapshot closure (under the hub lock); with none (flag off, no live copilot) the
  loop's `pub(crate) fn copilot_idle_status(&self) -> CopilotStatus`, which takes no loop
  lock. Until the loop merges the cards carry a private `idle_status_standin`, which the
  loop's PR replaces.
* `listening` turns false in the loop's `CardShownHook`, not when candidates are handed over.
  The same hook records the first-card latency for the M4 gate.
* Card keys: the loop (hotkeys) registers them and routes presses to `card_key`;
  `CardKeysState` is filled by the loop.
* Call end: the loop's `copilot_stop` calls `cards_call_ended`.

## Locks

`copilot.live` and `cards.calls` are never nested, in either direction. Under either one the
order is `settings`, then the card hub, then `app`. Nothing that holds `settings`, the hub or
`app` takes `copilot.live` or `cards.calls`, and nothing that holds `app` takes the hub.

1. The loop calls `admit_cards`, `expire_topic_cards`, `visible_cards`, `card_key` and
   `cards_call_ended` only after it released `copilot.live` (today's tick hands candidates
   over under the lock: collect under the lock, release, then admit).
2. The cards call the `CardShownHook` only after they released `cards.calls` (already so).
   The hook may take `copilot.live`.
3. `send_card_status` is the one cards call allowed under `copilot.live`: it takes the hub
   only, and the loop never holds `app` when it calls it (the cards read `app` under the hub).
4. `effective_council` takes `settings` then `app` and reads the database; never under
   `copilot.live`.

## Contract

No change to `crates/noter-protocol` is needed by these seams. Conformance: the example
arguments of `council_set_mode` name a real call type (`planning`), because the core refuses
an unknown one with `invalid_input` (core-agents, Tune the council); the fake does the same. A needed change is requested
from the architect and lands as its own PR before the PR that uses it.
