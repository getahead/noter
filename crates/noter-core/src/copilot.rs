//! FEATURE cpt-noter-feature-core-copilot, the loop half: signals and topic facts, one tick at a
//! time through the router and its egress gate, the degrade rules and the whole
//! `copilot:status`. Each tick's validated candidates go to the card half (rank, admit, stack);
//! the council a tick runs with comes from the agents feature.

// @cpt-component:cpt-noter-component-core-copilot:p1
// @cpt-dod:cpt-noter-dod-core-copilot-loop:p1
// @cpt-dod:cpt-noter-dod-core-copilot-controls:p1
// @cpt-principle:cpt-noter-principle-core-degrade:p1
mod signals;
mod tick;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_llm::{
    raw_html, Cancel, Failure, Packet, PacketContext, PacketItem, Provenance, RunOutcome,
    RunRequest, SessionId, Skill, SourceClass, TaskKind,
};
use noter_protocol::ipc::CommandCtx;
use noter_protocol::model::settings::AuditWhat;
use noter_protocol::model::*;
use noter_protocol::skills::{CandidateKind, CardCandidate, CouncilTickOutput, SourceKindHint};
use noter_protocol::*;
use serde_json::json;

use crate::agents::{CouncilAgent, CouncilPhase, EffectiveCouncil};
use crate::app::WholeState;
use crate::cards::{TickCandidate, TickInfo};
use crate::{lock, Core};
use noter_protocol::ipc::event_names;
use tick::{Cause, Scheduler, Trigger};

/// Lines kept for the packet's carry-over and Catch-up: the last three minutes.
const WINDOW_MS: u32 = 180_000;
/// The rolling window is embedded this often to find topic shifts.
const TOPIC_EVERY: Duration = Duration::from_secs(25);
/// Periodic work joins a tick no more often than this.
const PERIODIC_MS: i64 = 45_000;
/// Confirmed lines a Catch-up card shows while its summary is written.
const CATCH_UP_LINES: usize = 3;
/// A warm session is reset after this many turns (the router's `SESSION_TICKS`).
const SESSION_TICKS: u32 = 15;
/// A parallel agent later than this is skipped for the tick.
const PARALLEL_WINDOW: Duration = Duration::from_secs(8);
/// Signals at or above this confidence start a tick.
const TRIGGER_MIN: f32 = 0.6;
/// A question hypothesis this sure starts a speculative tick.
const SPECULATIVE_MIN: f32 = 0.9;
/// shortcut: fixed, not yet a setting; tune on recorded calls before the M4 gate.
const SPECULATIVE_EDITS: usize = 4;
/// Topic facts kept for the next ticks.
const FACTS: usize = 8;
/// A retrieved or carried fact with the id outputs cite.
#[derive(Debug, Clone, PartialEq)]
struct Fact {
    id: String,
    text: String,
    /// Where a cited fact comes from; `None` for carried items (shown as a model guess).
    source: Option<noter_protocol::Provenance>,
}

/// The copilot of the one live call.
struct Live {
    call_id: CallId,
    /// Tells this call's tasks from a later call's.
    generation: u64,
    sched: Scheduler,
    paused: bool,
    sensitive: bool,
    call_type: CallTypeId,
    mute: Option<MuteState>,
    agent_mutes: BTreeSet<AgentId>,
    cap_usd: f32,
    spent_usd: f64,
    on_account: bool,
    /// Confirmed lines of the last three minutes.
    lines: Vec<SegmentView>,
    /// The end of the last line a warm session consumed.
    cursor: Option<OffsetMs>,
    previous_channel: Option<AudioChannel>,
    last_speculative: Option<String>,
    facts: Vec<Fact>,
    carried: bool,
    topic: Option<Vec<f32>>,
    /// Counts topic shifts, so a tick can tell the topic moved while it ran.
    topic_gen: u64,
    session: Option<SessionId>,
    turns: u32,
    last_tick_ms: i64,
    /// Bumped by Make Sensitive: cloud output started before it is never shown.
    epoch: u64,
    cancel: Cancel,
    /// A card of this call was painted (or stamped shown): no longer "Listening".
    shown: bool,
}

#[derive(Default)]
pub(crate) struct Copilot {
    live: Mutex<Option<Live>>,
    generation: AtomicU64,
    /// The live call's effective council, read outside `live` (it reads the database) at call
    /// start and at each tick; guards and the status use this copy.
    council: Mutex<Option<EffectiveCouncil>>,
    /// The live call's type and its label for the menu bar, readable without `live`.
    call_type: Mutex<Option<(CallTypeId, Option<String>)>>,
    /// Card keys: wanted chords, the ones macOS accepted, the ones another app holds.
    keys: Mutex<CardKeys>,
}

#[derive(Default)]
struct CardKeys {
    call: Option<CallId>,
    wanted: Vec<String>,
    registered: Vec<String>,
    conflicts: Vec<String>,
}

impl WholeState for CopilotStatus {
    fn version(&mut self) -> &mut StateVersion {
        &mut self.version
    }
}

fn copilot_off(what: &str) -> CoreError {
    CoreError::new(ErrorCode::CopilotOff, what.to_string())
}

fn invalid(what: &str) -> CoreError {
    CoreError::new(ErrorCode::InvalidInput, what.to_string())
}

fn budget_level(spent: f64, cap: f32) -> BudgetLevel {
    let cap = f64::from(cap);
    if spent >= cap {
        BudgetLevel::Paused
    } else if spent > 0.9 * cap {
        BudgetLevel::Near
    } else {
        BudgetLevel::Ok
    }
}

fn card_kind(kind: CandidateKind) -> CardKind {
    match kind {
        CandidateKind::Ask => CardKind::Ask,
        CandidateKind::Answer => CardKind::Answer,
        CandidateKind::Context => CardKind::Context,
        CandidateKind::Pin => CardKind::Pin,
        CandidateKind::CatchUp => CardKind::CatchUp,
    }
}

/// A candidate's provenance by its kind: Ask, Pin and Catch-up cite this call (the lines they
/// cite, else the whole window), Context a past call and its span, and an Answer the source it
/// cites; a model guess, or nothing resolvable, is `None` (shown as Model guess, unverified).
// @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-schema
fn source_of(c: &CardCandidate, live: &Live) -> Option<noter_protocol::Provenance> {
    provenance_of(c, &live.lines, &live.facts, &live.call_id)
}

/// The stored text of the past decision a Context candidate cites, for the late-phrasing rule.
fn raw_decision_of(c: &CardCandidate, facts: &[Fact]) -> Option<String> {
    if !matches!(c.kind, CandidateKind::Context) {
        return None;
    }
    let cites = |f: &&Fact| {
        let ids = (c.evidence_chunk_ids.iter().map(|i| i.as_str()))
            .chain(c.evidence_segment_ids.iter().map(|i| i.as_str()));
        ids.into_iter().any(|i| i == f.id)
            && matches!(f.source, Some(noter_protocol::Provenance::PastCall { .. }))
    };
    facts.iter().find(cites).map(|f| f.text.clone())
}

// @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-provenance
fn provenance_of(
    c: &CardCandidate,
    lines: &[SegmentView],
    facts: &[Fact],
    call_id: &CallId,
) -> Option<noter_protocol::Provenance> {
    use noter_protocol::Provenance;
    let this_call = |lines: Vec<&SegmentView>| {
        let t0_ms = lines.iter().map(|l| l.t0_ms).min()?;
        let t1_ms = lines.iter().map(|l| l.t1_ms).max()?;
        Some(Provenance::ThisCall {
            span: TimeSpan {
                call_id: call_id.clone(),
                channel: None,
                t0_ms,
                t1_ms,
            },
        })
    };
    let cited_lines = || -> Vec<&SegmentView> {
        let cited = |l: &&SegmentView| c.evidence_segment_ids.contains(&l.id);
        lines.iter().filter(cited).collect()
    };
    let ids: Vec<&str> = (c.evidence_chunk_ids.iter().map(|i| i.as_str()))
        .chain(c.evidence_segment_ids.iter().map(|i| i.as_str()))
        .collect();
    let cited_facts = || facts.iter().filter(|f| ids.contains(&f.id.as_str()));
    match c.kind {
        // The cited segment ids of an Ask resolve to this call's spans.
        // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-stream
        CandidateKind::Ask | CandidateKind::Pin | CandidateKind::CatchUp => {
            this_call(cited_lines()).or_else(|| this_call(lines.iter().collect()))
        }
        // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-stream
        CandidateKind::Context => cited_facts()
            .filter_map(|f| f.source.clone())
            .find(|p| matches!(p, Provenance::PastCall { .. })),
        CandidateKind::Answer if c.source == SourceKindHint::ModelGuess => None,
        CandidateKind::Answer => {
            this_call(cited_lines()).or_else(|| cited_facts().find_map(|f| f.source.clone()))
        }
    }
}
// @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-provenance
// @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-schema

fn off_council() -> EffectiveCouncil {
    EffectiveCouncil {
        mode: CouncilMode::Off,
        agents: vec![],
        paused: vec![],
        muted: vec![],
    }
}

/// Every assigned agent with its live state, in registry order.
fn live_agents(council: &EffectiveCouncil) -> Vec<AgentLiveState> {
    let state = |a: &AgentView, muted: bool| AgentLiveState {
        agent: AgentRef {
            id: a.id.clone(),
            name: a.name.clone(),
            badge: a.badge.clone(),
        },
        muted,
        paused_reason: match a.status {
            AgentStatus::Paused { reason, .. } => Some(reason),
            _ => None,
        },
    };
    let mut all: Vec<(u16, AgentLiveState)> = (council.agents.iter())
        .map(|c| (c.agent.order, state(&c.agent, false)))
        .chain(council.paused.iter().map(|a| (a.order, state(a, false))))
        .chain(council.muted.iter().map(|a| (a.order, state(a, true))))
        .collect();
    all.sort_by_key(|(order, _)| *order);
    all.into_iter().map(|(_, s)| s).collect()
}

fn is_account(runtime: RuntimeChoice) -> bool {
    matches!(
        runtime,
        RuntimeChoice::ClaudeAccount | RuntimeChoice::ChatgptAccount
    )
}

/// The speaker as a packet line names them; the gate pseudonymizes names when asked.
fn speaker_name(label: &SpeakerLabel) -> String {
    match label {
        SpeakerLabel::You => "You".into(),
        SpeakerLabel::Person { person } => person.display_name.clone(),
        SpeakerLabel::Unnamed { n } => format!("Speaker {n}"),
        SpeakerLabel::GuestYourSide => "Guest".into(),
    }
}

fn normalised(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Core {
    fn copilot_council(&self) -> EffectiveCouncil {
        lock(&self.copilot.council)
            .clone()
            .unwrap_or_else(off_council)
    }

    /// Reads the effective council again for the live call (never under `live`: it reads the
    /// database), keeps it and publishes the status.
    // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-claim
    fn copilot_reload_council(&self, generation: u64) {
        let wanted = {
            let slot = lock(&self.copilot.live);
            slot.as_ref()
                .filter(|l| l.generation == generation)
                .map(|l| {
                    let muted: Vec<AgentId> = l.agent_mutes.iter().cloned().collect();
                    (l.call_type.clone(), muted, self.forced_local(l))
                })
        };
        let Some((call_type, muted, local_only)) = wanted else {
            return;
        };
        let council = self
            .effective_council(&call_type, CouncilPhase::Live, &muted, local_only)
            .unwrap_or_else(|_| off_council());
        let mut slot = lock(&self.copilot.live);
        if let Some(live) = slot.as_mut().filter(|l| l.generation == generation) {
            *lock(&self.copilot.council) = Some(council);
            self.copilot_refresh(live);
        }
    }
    // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-claim

    /// Whether local work can run: Make Sensitive, Local only or offline need it.
    fn local_ready(&self) -> bool {
        self.llm()
            .availability()
            .iter()
            .any(|a| a.runtime == RuntimeChoice::Local && a.unavailable.is_none())
    }

    fn forced_local(&self, live: &Live) -> bool {
        let app = self.app();
        live.sensitive || app.privacy.mode == PrivacyMode::LocalOnly || !app.environment.online
    }

    /// The mute in force, after a timed one ran out; a muted call type mutes the call.
    fn mute_now(&self, live: &mut Live) -> Option<MuteState> {
        let now = self.deps.clock.now();
        if live
            .mute
            .as_ref()
            .and_then(|m| m.until)
            .is_some_and(|u| u <= now)
        {
            live.mute = None;
        }
        live.mute.clone().or_else(|| {
            let muted = lock(&self.settings)
                .copilot
                .muted_call_types
                .contains(&live.call_type);
            muted.then(|| MuteState {
                scope: MuteScope::CallType {
                    call_type: live.call_type.clone(),
                },
                until: None,
            })
        })
    }

    /// The agents a tick runs: the council already leaves out paused and muted ones.
    fn eligible(council: &EffectiveCouncil) -> Vec<CouncilAgent> {
        council.agents.clone()
    }

    /// Why no model run may start now, as the error a solicited request returns.
    // @cpt-algo:cpt-noter-algo-core-copilot-tick:p1
    fn copilot_guard(&self, live: &mut Live, council: &EffectiveCouncil) -> Option<CoreError> {
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-guards
        if !self.app().features.copilot {
            return Some(CoreError::new(ErrorCode::FeatureDisabled, "copilot"));
        }
        if live.paused {
            return Some(copilot_off("capture is paused"));
        }
        if council.mode == CouncilMode::Off || Self::eligible(council).is_empty() {
            return Some(copilot_off("the council is off"));
        }
        if self.mute_now(live).is_some() {
            return Some(copilot_off("muted"));
        }
        if budget_level(live.spent_usd, live.cap_usd) == BudgetLevel::Paused {
            return Some(CoreError::new(ErrorCode::BudgetPaused, "the call's cap"));
        }
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-privacy
        if self.forced_local(live) && !self.local_ready() {
            return Some(copilot_off("this call needs a local model"));
        }
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-privacy
        None
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-guards
    }

    /// The whole status of the live call's copilot.
    // @cpt-seq:cpt-noter-seq-call-screen-read-copilot-state:p1
    // @cpt-algo:cpt-noter-algo-core-copilot-degrade:p1
    fn copilot_status_of(&self, live: &mut Live, council: &EffectiveCouncil) -> CopilotStatus {
        let muted = self.mute_now(live);
        let (effective, flag_on, version) = {
            let app = self.app();
            let version = app.copilot.as_ref().map_or(StateVersion(0), |s| s.version);
            (app.privacy.effective, app.features.copilot, version)
        };
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-privacy
        let mode = if live.sensitive {
            EffectiveMode::SensitiveLocal
        } else {
            effective
        };
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-privacy
        // The key legend's modifiers come with the status, so the call screen reads no settings.
        let (dismiss_keys, modifiers) = {
            let copilot = &lock(&self.settings).copilot;
            (copilot.dismiss_with_keys, copilot.card_keys.modifiers)
        };
        CopilotStatus {
            version,
            call_id: Some(live.call_id.clone()),
            flag_on,
            // One configured agent (D9), counted from the council the run uses.
            single_agent: council.agents.len() + council.paused.len() + council.muted.len() <= 1,
            mode,
            council: council.mode,
            muted,
            // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
            // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-account
            budget: BudgetState {
                spent_usd: live.spent_usd as f32,
                cap_usd: live.cap_usd,
                level: budget_level(live.spent_usd, live.cap_usd),
                on_account: live.on_account,
            },
            // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-account
            // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
            // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-agent
            agents: live_agents(council),
            // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-agent
            card_keys: {
                let keys = lock(&self.copilot.keys);
                CardKeysState {
                    registered: !keys.registered.is_empty(),
                    dismiss_keys,
                    conflicts: keys.conflicts.clone(),
                    modifiers,
                }
            },
            listening: !live.shown,
        }
    }

    /// Recomputes the guards for the scheduler and publishes the whole status.
    fn copilot_refresh(&self, live: &mut Live) -> CopilotStatus {
        let council = self.copilot_council();
        let blocked = self.copilot_guard(live, &council).is_some();
        live.sched.set_blocked(blocked);
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-keys
        // Card keys only while capture runs, the flag and council are on, not muted, settings
        // enable them and Noter is not hidden for presenting.
        let (flag, hidden) = {
            let app = self.app();
            (app.features.copilot, app.presenting.hidden)
        };
        let keys_on = flag
            && !live.paused
            && council.mode != CouncilMode::Off
            && !council.agents.is_empty()
            && self.mute_now(live).is_none()
            && !hidden;
        self.copilot_sync_keys(keys_on.then(|| live.call_id.clone()));
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-keys
        let mut status = self.copilot_status_of(live, &council);
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-return
        let mut app = self.app();
        if let Some(current) = app.copilot.as_ref().filter(|s| **s == status) {
            // Nothing changed (capture publishes often): no new version.
            return current.clone();
        }
        let stamped = self.publish(event_names::COPILOT_STATUS, &mut status);
        app.copilot = Some(stamped.clone());
        drop(app);
        // The card stream gets the same version; never under the app lock (the stream hub's
        // snapshot reads the app). `live` keeps two refreshes in order.
        self.send_card_status(&live.call_id, &stamped);
        // The menu bar's Mute Copilot check and muted glyph follow the status.
        self.refresh_tray();
        stamped
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-return
    }

    /// The live call's copilot, after a check that it is `call_id`'s.
    fn with_live<T>(
        &self,
        call_id: Option<&CallId>,
        f: impl FnOnce(&Core, &mut Live) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        if !self.app().features.copilot {
            return Err(CoreError::new(ErrorCode::FeatureDisabled, "copilot"));
        }
        let mut slot = lock(&self.copilot.live);
        match slot.as_mut() {
            Some(live) if call_id.is_none() || call_id == Some(&live.call_id) => f(self, live),
            _ => Err(crate::capture::not_recording()),
        }
    }

    /// Follows the capture machine: a live call with the flag on starts its copilot; pause,
    /// Make Sensitive, stop and discard change or end it. Never blocks capture.
    // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-lifecycle
    pub(crate) fn copilot_follow(&self, c: &CaptureState) {
        let running = matches!(
            c.phase,
            CapturePhase::Starting | CapturePhase::Recording | CapturePhase::Paused
        );
        let call = c.call_id.clone().filter(|_| running);
        let flag = self.app().features.copilot;
        let mut slot = lock(&self.copilot.live);
        if slot.as_ref().map(|l| &l.call_id) != call.as_ref() || !flag {
            if let Some(mut old) = slot.take() {
                self.copilot_stop(&mut old);
            }
        }
        let Some(call_id) = call.filter(|_| flag) else {
            return;
        };
        let mut reload = slot.is_none();
        let live = match slot.as_mut() {
            Some(live) => live,
            None => {
                let started = self.copilot_start(call_id);
                let live = slot.insert(started);
                self.refresh_call_type(live);
                live
            }
        };
        if c.sensitive && !live.sensitive {
            reload = true;
            // Make Sensitive: cloud work in flight is cancelled and its output suppressed.
            live.epoch += 1;
            live.cancel.cancel();
            if let Some(s) = live.session.take() {
                self.llm().close_session(&s);
            }
            self.refresh_run_privacy(lock(&self.settings).privacy.mode);
        }
        live.sensitive = c.sensitive;
        // Pause stops consuming new speech; resume continues.
        live.paused = c.phase == CapturePhase::Paused;
        self.copilot_refresh(live);
        let generation = live.generation;
        drop(slot);
        if reload {
            // A new call, or one that must now stay local: the council as it applies now.
            self.copilot_reload_council(generation);
        }
    }
    // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-lifecycle

    fn copilot_start(&self, call_id: CallId) -> Live {
        let generation = self.copilot.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let cap_usd = lock(&self.settings).copilot.default_cap_usd;
        let call_type = self.call_type_of(&call_id);
        // A call that already has lines (Continue Recording, a restart) starts from its last
        // three minutes, so a tick can cite them.
        let mut lines = (self.store())
            .read(|c| crate::transcript::segments_of(c, &call_id, None))
            .unwrap_or_default();
        if let Some(last) = lines.iter().map(|l| l.t1_ms.0).max() {
            lines.retain(|l| l.t1_ms.0 + WINDOW_MS >= last);
        }
        let previous_channel = lines.last().map(|l| l.channel);
        if let Some(core) = self.this() {
            // The card half tells the loop when a card was first painted or stamped shown.
            let weak = Arc::downgrade(&core);
            self.on_card_shown(Arc::new(move |call, card, at| {
                if let Some(core) = weak.upgrade() {
                    core.copilot_card_shown(call, card, at);
                    // Outside the `live` lock: it reads and writes the database.
                    core.metrics_card_shown(call, card.as_str(), at.0);
                }
            }));
            self.spawn(async move { core.copilot_watch(generation).await });
        }
        Live {
            call_id,
            generation,
            sched: Scheduler::new(false),
            paused: false,
            sensitive: false,
            call_type,
            mute: None,
            agent_mutes: BTreeSet::new(),
            cap_usd,
            spent_usd: 0.0,
            on_account: false,
            lines,
            cursor: None,
            previous_channel,
            last_speculative: None,
            facts: Vec::new(),
            carried: false,
            topic: None,
            topic_gen: 0,
            session: None,
            turns: 0,
            last_tick_ms: 0,
            epoch: 0,
            cancel: Cancel::default(),
            shown: false,
        }
    }

    // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-lifecycle
    fn copilot_stop(&self, live: &mut Live) {
        *lock(&self.copilot.call_type) = None;
        self.copilot_sync_keys(None);
        live.sched.stop();
        live.cancel.cancel();
        if let Some(s) = live.session.take() {
            self.llm().close_session(&s);
            self.log(crate::object(json!({
                "level": "info", "module": "copilot", "code": "session_closed", "id": live.call_id.as_str()
            })));
        }
        let mut status = CopilotStatus {
            call_id: None,
            council: CouncilMode::Off,
            muted: None,
            listening: false,
            ..self.copilot_status_of(live, &off_council())
        };
        let mut app = self.app();
        let stamped = self.publish(event_names::COPILOT_STATUS, &mut status);
        app.copilot = Some(stamped.clone());
        drop(app);
        self.send_card_status(&live.call_id, &stamped);
    }
    // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-lifecycle

    /// The live call's type, for the menu bar's **For All <Type> Calls**.
    pub fn copilot_call_type(&self) -> Option<CallTypeId> {
        lock(&self.copilot.call_type).as_ref().map(|t| t.0.clone())
    }

    pub(crate) fn copilot_call_type_label(&self) -> Option<String> {
        lock(&self.copilot.call_type)
            .as_ref()
            .and_then(|t| t.1.clone())
    }

    /// Reads the live call's type again and keeps its label for the menu bar.
    fn refresh_call_type(&self, live: &mut Live) {
        let id = self.call_type_of(&live.call_id);
        let label = (self.call_types_now().call_types.into_iter())
            .find(|t| t.id == id)
            .map(|t| t.label);
        *lock(&self.copilot.call_type) = Some((id.clone(), label));
        live.call_type = id;
    }

    fn call_type_of(&self, call_id: &CallId) -> CallTypeId {
        let id = call_id.as_str().to_string();
        let found = self.store().read(move |c| {
            c.query_row("SELECT call_type FROM calls WHERE id = ?1", [id], |r| {
                r.get::<_, String>(0)
            })
        });
        CallTypeId(found.unwrap_or_default())
    }

    /// Named participants of the call other than you: ids and names.
    fn present(&self, call_id: &CallId) -> Vec<(String, String)> {
        let id = call_id.as_str().to_string();
        self.store()
            .read(move |c| {
                let mut stmt = c.prepare(
                    "SELECT p.id, p.display_name FROM call_participants cp
                     JOIN people p ON p.id = cp.person_id
                     WHERE cp.call_id = ?1 AND p.is_you = 0 ORDER BY p.display_name",
                )?;
                let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .unwrap_or_default()
    }

    /// Confirmed lines after their commit: kept for the packet, and their signals may start a
    /// tick.
    // @cpt-seq:cpt-noter-seq-core-live-tick:p1
    // @cpt-algo:cpt-noter-algo-core-copilot-signals:p1
    pub(crate) fn copilot_lines(&self, call_id: &CallId, lines: &[SegmentView]) {
        // The user's own words may use a shown card; never under the loop's lock.
        for line in lines {
            let _ = self.mark_cards_used(call_id, line.channel, &line.text, crate::USED_MATCH);
        }
        let now = self.deps.clock.now().0;
        let mut slot = lock(&self.copilot.live);
        let Some(live) = slot.as_mut().filter(|l| l.call_id == *call_id && !l.paused) else {
            return;
        };
        let people: Vec<String> = self.present(call_id).into_iter().map(|p| p.1).collect();
        let mut triggered = false;
        for line in lines {
            // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-confirmed
            let found = signals::detect(
                &line.text,
                line.channel,
                live.previous_channel,
                &people,
                line.t1_ms,
            );
            // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-confirmed
            live.previous_channel = Some(line.channel);
            live.lines.push(line.clone());
            triggered |= found.iter().any(|s| s.confidence >= TRIGGER_MIN);
        }
        if let Some(last) = live.lines.last().map(|l| l.t1_ms.0) {
            live.lines.retain(|l| l.t1_ms.0 + WINDOW_MS >= last);
        }
        if triggered {
            // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-return
            let trigger = Trigger {
                cause: Cause::Signal { speculative: None },
                at_ms: now,
            };
            self.copilot_trigger(live, trigger);
            // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-return
        }
    }

    /// A hypothesis runs question detection only; a sure question starts a speculative tick.
    pub(crate) fn copilot_hypothesis(&self, call_id: &CallId, line: &SegmentView) {
        let now = self.deps.clock.now().0;
        let mut slot = lock(&self.copilot.live);
        let Some(live) = slot.as_mut().filter(|l| l.call_id == *call_id && !l.paused) else {
            return;
        };
        // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-speculative
        let sure = signals::question(&line.text).is_some_and(|c| c >= SPECULATIVE_MIN);
        if !sure || live.last_speculative.as_deref() == Some(line.text.as_str()) {
            return;
        }
        live.last_speculative = Some(line.text.clone());
        let trigger = Trigger {
            cause: Cause::Signal {
                speculative: Some(line.text.clone()),
            },
            at_ms: now,
        };
        self.copilot_trigger(live, trigger);
        // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-speculative
    }

    /// Hands a trigger to the scheduler; one that claims the slot starts the tick.
    fn copilot_trigger(&self, live: &mut Live, trigger: Trigger) {
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-coalesce
        let Some(batch) = live.sched.trigger(trigger) else {
            return;
        };
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-coalesce
        let generation = live.generation;
        if let Some(core) = self.this() {
            self.spawn(async move { core.copilot_ticks(generation, batch).await });
        }
    }

    /// Embeds the rolling window every 25 s: a topic shift refreshes the facts and starts a
    /// tick; otherwise periodic work joins at most every 45 s.
    async fn copilot_watch(self: Arc<Self>, generation: u64) {
        loop {
            tokio::time::sleep(TOPIC_EVERY).await;
            let now = self.deps.clock.now().0;
            let (text, call_id, sensitive) = {
                let slot = lock(&self.copilot.live);
                let Some(live) = slot.as_ref().filter(|l| l.generation == generation) else {
                    return;
                };
                let text: Vec<&str> = live.lines.iter().map(|l| l.text.as_str()).collect();
                (text.join(" "), live.call_id.clone(), live.sensitive)
            };
            // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-topic
            let (vector, _) = self.query_vector(&text).await;
            let mut slot = lock(&self.copilot.live);
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                return;
            };
            let had_topic = live.topic.is_some();
            let shifted = match (&live.topic, &vector) {
                (Some(before), Some(now)) => signals::topic_shifted(before, now),
                (None, Some(_)) => true,
                _ => false,
            };
            if shifted && live.topic.is_some() {
                live.topic_gen += 1;
            }
            if vector.is_some() {
                live.topic = vector.clone();
            }
            // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-topic
            if shifted {
                drop(slot);
                // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-retrieve
                let facts = self.topic_facts(&call_id, &text, vector, sensitive);
                // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-topic-change
                // The card half expires unheld cards of the old topic and keeps held ones.
                // The first vector has no preceding topic to leave: facts only.
                if had_topic {
                    let _ = self.expire_topic_cards(&call_id);
                }
                // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-topic-change
                // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-retrieve
                let mut slot = lock(&self.copilot.live);
                let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                    return;
                };
                live.facts = facts;
                let trigger = Trigger {
                    cause: Cause::TopicShift,
                    at_ms: now,
                };
                self.copilot_trigger(live, trigger);
                continue;
            }
            let fresh = live.lines.last().map(|l| l.t1_ms) > live.cursor;
            if fresh && now - live.last_tick_ms >= PERIODIC_MS {
                let trigger = Trigger {
                    cause: Cause::Periodic,
                    at_ms: now,
                };
                self.copilot_trigger(live, trigger);
            }
        }
    }

    /// The top allowed related decisions, items and document chunks of the current topic,
    /// filtered by the people present and privacy; never this call's own lines.
    fn topic_facts(
        &self,
        call_id: &CallId,
        text: &str,
        vector: Option<Vec<f32>>,
        sensitive: bool,
    ) -> Vec<Fact> {
        let privacy = if sensitive {
            noter_retrieval::Privacy::Local
        } else {
            noter_retrieval::Privacy::Cloud
        };
        let people = self.present(call_id);
        let query = noter_retrieval::Query {
            text: text.to_string(),
            filter: CallFilter {
                people: people.into_iter().map(|p| PersonId::new(p.0)).collect(),
                ..CallFilter::default()
            },
            scope: noter_retrieval::Scope {
                call_id: None,
                topic_id: None,
                include_documents: true,
            },
            privacy,
            wanted: noter_retrieval::OVER_FETCH,
            vector: None,
        };
        let found = noter_retrieval::prepare(query, |d| self.local_time().start(d))
            .map(|p| p.with_vector(vector))
            .and_then(|p| {
                self.store()
                    .read(|c| noter_retrieval::retrieve(c, &p, &crate::retrieval::Documents))
            });
        let Ok(found) = found else {
            return Vec::new();
        };
        found
            .ranked(noter_retrieval::OVER_FETCH)
            .into_iter()
            .filter(|h| h.call.as_ref().map_or(true, |c| c.id != *call_id))
            .take(FACTS)
            .map(|h| Fact {
                id: noter_retrieval::evidence_id(h).to_string(),
                text: format!("{}: {}", h.title, h.text),
                source: Some(h.provenance.clone()),
            })
            .collect()
    }

    /// At the first tick: the open work carried from the last two calls with these people.
    fn carried_facts(&self, call_id: &CallId) -> Vec<Fact> {
        let people: Vec<String> = self.present(call_id).into_iter().map(|p| p.0).collect();
        let now = self.deps.clock.now().0;
        // @cpt-begin:cpt-noter-algo-core-copilot-signals:p1:inst-signal-initial
        // shortcut: Today's due items for the people present are not added yet (items-today).
        let carried = self
            .store()
            .read(|c| crate::today::carry_forward(c, &people, now))
            .unwrap_or_default();
        carried
            .items
            .into_iter()
            .chain(carried.questions)
            .chain(carried.handed_off)
            // shortcut: a carried item cites no span yet, so its card reads as a model guess.
            .map(|i| Fact {
                id: i.id.as_str().to_string(),
                text: format!("open from {}: {}", i.call.title, i.text),
                source: None,
            })
            .collect()
        // @cpt-end:cpt-noter-algo-core-copilot-signals:p1:inst-signal-initial
    }

    /// Runs the batch, then whatever coalesced while it ran, until the slot is free.
    async fn copilot_ticks(self: Arc<Self>, generation: u64, mut batch: Vec<Trigger>) {
        loop {
            self.copilot_tick(generation, &batch).await;
            if batch.iter().any(|t| matches!(t.cause, Cause::CatchUp)) {
                let call = lock(&self.copilot.live)
                    .as_ref()
                    .filter(|l| l.generation == generation)
                    .map(|l| l.call_id.clone());
                if let Some(call) = call {
                    let _ = self.abandon_catch_up(&call);
                }
            }
            // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-release
            let mut slot = lock(&self.copilot.live);
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                return;
            };
            let next = live.sched.finish();
            self.copilot_refresh(live);
            match next {
                Some(more) => batch = more,
                None => return,
            }
            // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-release
        }
    }

    fn tick_log(&self, code: &str, id: &str, since_ms: i64, count: usize) {
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-timeline
        // Stages and ids only: never transcript text in diagnostic logs.
        let now = self.deps.clock.now().0;
        self.log(crate::object(json!({
            "level": "info", "module": "copilot", "code": code, "id": id,
            "duration_ms": now - since_ms, "count": count,
        })));
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-timeline
    }

    /// One tick: guards, packet, the council run through the router, validation, cost and
    /// the privacy epoch, then the candidates go to the card half.
    async fn copilot_tick(&self, generation: u64, batch: &[Trigger]) {
        let tick_id = format!("tick_{}", ulid::Ulid::generate());
        let trigger_at_ms = batch.iter().map(|t| t.at_ms).min().unwrap_or_default();
        let solicited = batch.iter().any(Trigger::solicited);
        // The latest committed registry applies at this tick (agents: "the next tick").
        // @cpt-dod:cpt-noter-dod-core-agents-registry:p1
        let call_id = {
            let mut slot = lock(&self.copilot.live);
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                return;
            };
            self.refresh_call_type(live);
            live.call_id.clone()
        };
        // @cpt-begin:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-tick
        let mut trace = crate::metrics::TickTrace::new(self, call_id.clone(), &tick_id);
        let retrieval_from = trace.now();
        // @cpt-end:cpt-noter-algo-core-metrics-performance-record:p1:inst-record-tick
        self.copilot_reload_council(generation);
        // The cards on screen, so the council does not repeat them (read outside `live`).
        let shown = self.visible_cards(&call_id).unwrap_or_default();
        let council = self.copilot_council();
        let carry = {
            let slot = lock(&self.copilot.live);
            match slot.as_ref().filter(|l| l.generation == generation) {
                Some(live) if !live.carried => Some(live.call_id.clone()),
                Some(_) => None,
                None => return,
            }
        };
        let carried = carry.map(|call| self.carried_facts(&call));
        trace.stage_since("retrieval", retrieval_from);
        let signals_from = trace.now();
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-claim
        let prep = {
            let mut slot = lock(&self.copilot.live);
            let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
                return;
            };
            if let Some(facts) = carried {
                live.carried = true;
                live.facts.splice(0..0, facts);
            }
            if self.copilot_guard(live, &council).is_some() {
                self.tick_log("tick_skipped", &tick_id, trigger_at_ms, 0);
                trace.outcome("skipped");
                return;
            }
            live.last_tick_ms = self.deps.clock.now().0;
            live.cancel = Cancel::default();
            self.tick_prep(live, &council, batch, &shown)
        };
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-claim
        trace.stage_since("signals", signals_from);
        let people: Vec<String> = self
            .present(&prep.call_id)
            .into_iter()
            .map(|p| p.1)
            .collect();
        let packet = Packet {
            what: AuditWhat::TranscriptDelta,
            items: prep.items.clone(),
            people,
            context: PacketContext {
                call_type: Some(prep.call_type.0.clone()),
                language: None,
                glossary: vec![],
            },
        };
        let Ok(rx) = self.run_privacy(vec![prep.call_id.clone()]) else {
            self.tick_log("tick_failed", &tick_id, trigger_at_ms, 0);
            trace.outcome("failed");
            return;
        };
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-run
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-no-tools
        let request = |agent: Option<&CouncilAgent>, share: f64| {
            // Fused runs every eligible skill on the first agent's model and effort; parallel
            // runs each agent on its own.
            let lead = agent.or(prep.eligible.first());
            let skill_rev = lead.map_or_else(|| "0".to_string(), |a| a.skill_rev.0.to_string());
            let mut req = RunRequest::new(
                Skill::CouncilTick,
                &skill_rev,
                packet.clone(),
                TaskKind::Live,
                rx.clone(),
            );
            req.cancel = prep.cancel.clone();
            req.call_id = Some(prep.call_id.clone());
            req.agent_id = agent.map(|a| a.agent.id.clone());
            req.settings.configured = Some(lead.map_or(prep.runtime, |a| a.agent.runtime));
            req.settings.model = lead
                .map(|a| a.agent.model.clone())
                .filter(|m| !m.is_empty());
            req.settings.effort = lead.map_or(Effort::Medium, |a| a.agent.effort);
            req.settings.local_only = prep.local_only;
            req.settings.pseudonyms = prep.pseudonyms;
            // No live lookup tools, user hooks or MCP servers in a tick.
            req.settings.tools = Vec::new();
            // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
            req.budget.max_cost_usd = Some(share);
            // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
            req
        };
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-no-tools
        let mut kept: Option<SessionId> = None;
        let outcomes: Vec<(Option<AgentId>, RunOutcome)> = match council.mode {
            CouncilMode::Parallel => {
                // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-parallel-window
                // shortcut: one run per agent, not one warm session each; sessions come with
                // the M4 latency work.
                let share = prep.remaining / prep.eligible.len().max(1) as f64;
                let mut runs = tokio::task::JoinSet::new();
                for agent in &prep.eligible {
                    let llm = self.llm().clone();
                    let req = request(Some(agent), share);
                    let id = agent.agent.id.clone();
                    runs.spawn(async move {
                        let out = tokio::time::timeout(PARALLEL_WINDOW, llm.run_once(req)).await;
                        (Some(id), out.unwrap_or(Err(Failure::Timeout)))
                    });
                }
                runs.join_all().await
                // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-parallel-window
            }
            _ => {
                let req = request(None, prep.remaining);
                // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
                let session = match prep.session.clone() {
                    Some(s) => Ok(s),
                    None => self.llm().open_session(&req).await,
                };
                let out = match &session {
                    Ok(s) => self.llm().send_turn(s, req).await,
                    Err(f) => Err(f.clone()),
                };
                // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-process
                // A failed turn ends the session (the router closes a dead one); the next tick
                // opens a fresh one with the last three minutes. Two runtime failures in a row
                // switch the call to local in the router, which publishes it.
                kept = match (session, out.is_ok()) {
                    (Ok(s), true) => Some(s),
                    (Ok(s), false) => {
                        self.llm().close_session(&s);
                        None
                    }
                    (Err(_), _) => None,
                };
                // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-process
                // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
                vec![(None, out)]
            }
        };
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-run
        // A run's first token is a stage of its own; a run that failed has none.
        for (only, outcome) in &outcomes {
            match outcome {
                Ok(done) => {
                    if let Some(first) = done.provenance.first_token_ms {
                        let agent = only.as_ref().map(|a| a.as_str());
                        trace.stage(
                            "first_token",
                            first as f64,
                            Some(done.provenance.llm_run_id.as_str()),
                            agent,
                        );
                    }
                }
                Err(Failure::Cancelled) => trace.outcome("cancelled"),
                Err(_) => trace.outcome("failed"),
            }
        }
        let ran_ok = outcomes.iter().any(|(_, o)| o.is_ok());
        let validation_from = trace.now();
        let ran = Ran {
            tick_id,
            trigger_at_ms,
            solicited,
            session: kept,
            outcomes,
        };
        let Some((call_id, tick, mut candidates, cloud)) =
            self.tick_done(generation, batch, prep, ran)
        else {
            trace.outcome("dropped");
            return;
        };
        trace.stage_since("validation", validation_from);
        let merge_from = trace.now();
        // Outside every lock: embeddings for the near-duplicate merge, then the card half.
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-candidates
        for c in &mut candidates {
            c.embedding = self.query_vector(&c.title).await.0;
        }
        // Make Sensitive also holds the capture lock. Keep the final check and cloud card
        // admission together so the call cannot become sensitive between them.
        let _capture = if cloud {
            let capture = self.capture.lock().await;
            if self.capture_now().sensitive {
                self.tick_log("suppressed_sensitive", &tick.tick_id, tick.trigger_at.0, 0);
                trace.outcome("dropped");
                return;
            }
            Some(capture)
        } else {
            None
        };
        match self.admit_cards(&call_id, &tick, candidates) {
            Ok(done) => {
                trace.stage_since("merge", merge_from);
                let late = done
                    .dropped
                    .iter()
                    .any(|d| d.1 == crate::cards::DropReason::Late);
                if ran_ok {
                    trace.outcome(if late { "late" } else { "complete" });
                }
                self.tick_log(
                    "admitted",
                    &tick.tick_id,
                    tick.trigger_at.0,
                    done.admitted.len(),
                )
            }
            Err(e) => {
                trace.outcome("failed");
                self.log(crate::object(json!({
                    "level": "error", "module": "copilot", "code": e.code, "id": tick.tick_id
                })))
            }
        }
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-candidates
    }

    /// What a tick reads under the copilot lock before it runs.
    fn tick_prep(
        &self,
        live: &mut Live,
        council: &EffectiveCouncil,
        batch: &[Trigger],
        shown: &[CardView],
    ) -> Prep {
        let settings = lock(&self.settings);
        let (runtime, pseudonyms) = (
            settings.runtimes.live_copilot,
            settings.privacy.pseudonymise_names,
        );
        drop(settings);
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-packet
        let class = if live.sensitive {
            SourceClass::Sensitive
        } else {
            SourceClass::Normal
        };
        // A fresh or reset session gets the three-minute carry-over; a warm one the delta.
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
        // An Ask may cite any line of the call's window, so it carries them all (#1350).
        let asked = batch.iter().any(|t| matches!(t.cause, Cause::Ask { .. }));
        let fresh = live.session.is_none() || live.turns % SESSION_TICKS == 0 || asked;
        let cursor = if fresh { None } else { live.cursor };
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
        let mut items: Vec<PacketItem> = live
            .lines
            .iter()
            .filter(|l| cursor.map_or(true, |c| l.t1_ms > c))
            .map(|l| PacketItem {
                id: l.id.as_str().to_string(),
                source: class,
                text: format!(
                    "line {} {}: {}",
                    l.t0_ms.0 / 1000,
                    speaker_name(&l.speaker.label),
                    l.text
                ),
            })
            .collect();
        items.extend(live.facts.iter().map(|f| PacketItem {
            id: f.id.clone(),
            source: class,
            text: format!("fact: {}", f.text),
        }));
        // Screen context is empty in v1.
        items.extend(shown.iter().map(|c| PacketItem {
            id: c.id.as_str().to_string(),
            source: class,
            text: format!("shown card: {}", c.title),
        }));
        let causes: Vec<String> = batch
            .iter()
            .map(|t| match &t.cause {
                Cause::Signal { speculative: None } => "signal".to_string(),
                Cause::Signal {
                    speculative: Some(q),
                } => format!("likely question: {q}"),
                Cause::TopicShift => "topic shift".into(),
                Cause::Periodic => "periodic".into(),
                Cause::CatchUp => {
                    "catch me up: summarise the last minute and what is asked now".into()
                }
                Cause::Ask { question } => format!("the user asks about this call: {question}"),
            })
            .collect();
        items.push(PacketItem {
            id: "trigger".into(),
            source: class,
            text: format!("trigger: {}", causes.join("; ")),
        });
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-packet
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
        let remaining = (f64::from(live.cap_usd) - live.spent_usd).max(0.0);
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-cost
        Prep {
            call_id: live.call_id.clone(),
            call_type: live.call_type.clone(),
            items,
            upto: live.lines.last().map(|l| l.t1_ms),
            session: live.session.clone(),
            epoch: live.epoch,
            topic_gen: live.topic_gen,
            cancel: live.cancel.clone(),
            eligible: Self::eligible(council),
            runtime,
            local_only: self.forced_local(live),
            pseudonyms,
            remaining,
        }
    }

    /// After the runs: validation, speculation, cost, the privacy epoch, then the hand-off.
    fn tick_done(
        &self,
        generation: u64,
        batch: &[Trigger],
        prep: Prep,
        ran: Ran,
    ) -> Option<(CallId, TickInfo, Vec<TickCandidate>, bool)> {
        let Ran {
            tick_id,
            trigger_at_ms,
            solicited,
            session,
            outcomes,
        } = ran;
        let mut slot = lock(&self.copilot.live);
        let Some(live) = slot.as_mut().filter(|l| l.generation == generation) else {
            if let Some(s) = session {
                self.llm().close_session(&s);
            }
            return None;
        };
        let mut runs: Vec<Provenance> = Vec::new();
        let mut candidates: Vec<(CardCandidate, LlmRunId)> = Vec::new();
        let eligible: Vec<&AgentId> = prep.eligible.iter().map(|a| &a.agent.id).collect();
        for (only, outcome) in outcomes {
            match outcome {
                Ok(done) => {
                    // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-schema
                    let out: Option<CouncilTickOutput> = serde_json::from_value(done.output).ok();
                    let run = done.provenance.llm_run_id.clone();
                    let valid = out.into_iter().flat_map(|o| o.cards).filter(|c| {
                        let agent = AgentId::new(c.agent.clone());
                        let plain = !raw_html(&c.title) && !c.body.as_deref().is_some_and(raw_html);
                        eligible.contains(&&agent)
                            && only.as_ref().map_or(true, |a| *a == agent)
                            && plain
                    });
                    candidates.extend(valid.map(|c| (c, run.clone())));
                    // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-schema
                    self.tick_log(
                        "runtime_first_token",
                        done.provenance.llm_run_id.as_str(),
                        trigger_at_ms,
                        done.provenance.first_token_ms.unwrap_or_default() as usize,
                    );
                    runs.push(done.provenance);
                }
                Err(f) => {
                    let code = match f {
                        Failure::Timeout => "agent_skipped",
                        Failure::Cancelled => "tick_cancelled",
                        Failure::Budget => "budget",
                        _ => "tick_failed",
                    };
                    self.tick_log(code, &tick_id, trigger_at_ms, 0);
                }
            }
        }
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
        if session.is_some() && !runs.is_empty() {
            live.session = session;
            live.turns += 1;
            live.cursor = prep.upto.or(live.cursor);
        } else if prep.session.is_some() && runs.is_empty() {
            live.session = None;
            live.turns = 0;
        }
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-session
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-confirm
        let speculative: Vec<&String> = batch
            .iter()
            .filter_map(|t| match &t.cause {
                Cause::Signal { speculative } => speculative.as_ref(),
                _ => None,
            })
            .collect();
        let confirmed = |q: &String| {
            live.lines.iter().any(|l| {
                signals::edit_distance(&normalised(&l.text), &normalised(q)) <= SPECULATIVE_EDITS
            })
        };
        if !speculative.is_empty()
            && speculative.len() == batch.len()
            && !speculative.iter().any(|q| confirmed(q))
        {
            candidates.clear();
            self.tick_log("speculation_discarded", &tick_id, trigger_at_ms, 0);
        }
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-confirm
        // @cpt-begin:cpt-noter-algo-core-copilot-tick:p1:inst-tick-candidates
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-account
        for run in &runs {
            if is_account(run.runtime) {
                live.on_account = true;
            } else if let Some(cost) = run.usage.cost_usd {
                live.spent_usd += cost;
            }
        }
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-account
        let cloud = runs.iter().any(|r| r.runtime != RuntimeChoice::Local);
        if live.epoch != prep.epoch && cloud {
            candidates.clear();
            self.tick_log("suppressed_sensitive", &tick_id, trigger_at_ms, 0);
        }
        self.tick_log("validated", &tick_id, trigger_at_ms, candidates.len());
        if candidates.is_empty() {
            return None;
        }
        let agents: Vec<&AgentView> = prep.eligible.iter().map(|a| &a.agent).collect();
        let resolved = candidates
            .into_iter()
            .filter_map(|(c, run)| {
                let view = agents.iter().find(|a| a.id.as_str() == c.agent)?;
                Some(TickCandidate {
                    kind: card_kind(c.kind),
                    agent: AgentRef {
                        id: view.id.clone(),
                        name: view.name.clone(),
                        badge: view.badge.clone(),
                    },
                    provenance: source_of(&c, live),
                    raw_decision: raw_decision_of(&c, &live.facts),
                    title: c.title,
                    body: c.body,
                    confidence: c.confidence,
                    lang: c.lang,
                    embedding: None,
                    llm_run_id: Some(run),
                })
            })
            .collect();
        let tick = TickInfo {
            tick_id,
            solicited,
            trigger_at: TimestampMs(trigger_at_ms),
            topic_moved: live.topic_gen != prep.topic_gen,
        };
        Some((live.call_id.clone(), tick, resolved, cloud))
        // @cpt-end:cpt-noter-algo-core-copilot-tick:p1:inst-tick-candidates
    }

    /// `copilot_catch_up` and `copilot_ask_about_call`: checked now, answered by a tick.
    // @cpt-seq:cpt-noter-seq-call-screen-catch-up:p1
    // @cpt-flow:cpt-noter-flow-core-copilot-solicited:p1
    pub(crate) fn copilot_request(&self, call_id: &CallId, cause: Cause) -> Result<Ack, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-validate
        if matches!(&cause, Cause::Ask { question } if question.trim().is_empty()) {
            return Err(invalid("the question is empty"));
        }
        let council = self.copilot_council();
        let now = self.deps.clock.now().0;
        let catch_up = matches!(cause, Cause::CatchUp);
        let shown = self.with_live(Some(call_id), |core, live| {
            if let Some(e) = core.copilot_guard(live, &council) {
                return Err(e);
            }
            // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-validate
            // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-ack
            // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-tick
            // The user's trigger rides the next tick; the card half never drops it as late.
            core.copilot_trigger(live, Trigger { cause, at_ms: now });
            // The last confirmed lines, for the Catch-up card shown while the summary is written.
            let tail = live.lines.len().saturating_sub(CATCH_UP_LINES);
            let lines: Vec<String> = live.lines[tail..].iter().map(|l| l.text.clone()).collect();
            let lang = live.lines.last().map_or(Lang::En, |l| l.lang.clone());
            Ok((lines, lang))
            // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-tick
            // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-ack
        })?;
        if let (true, Some(lead)) = (catch_up, Self::eligible(&council).first()) {
            let agent = AgentRef {
                id: lead.agent.id.clone(),
                name: lead.agent.name.clone(),
                badge: lead.agent.badge.clone(),
            };
            let (lines, lang) = shown;
            self.open_catch_up(call_id, agent, &lines, lang)?;
        }
        Ok(Ack {})
    }

    /// **Ask About This Call…** (menu bar, ⌃⌥⌘A, `window_navigate { call_ask }`): checked as
    /// a solicited request is, then the call window comes up with its Ask field focused.
    // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-validate
    pub(crate) fn copilot_ask_focus(&self) -> Result<(), CoreError> {
        let council = self.copilot_council();
        self.with_live(None, |core, live| {
            match core.copilot_guard(live, &council) {
                Some(e) => Err(e),
                None => Ok(()),
            }
        })?;
        self.show_call(true);
        self.deps.events.emit(
            event_names::NAV_REQUEST,
            crate::to_json(&NavTarget::CallAsk),
        );
        Ok(())
    }
    // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-validate

    pub(crate) fn catch_up_copilot(&self, args: CallIdArgs) -> Result<Ack, CoreError> {
        self.copilot_request(&args.call_id, Cause::CatchUp)
    }

    pub(crate) fn ask_copilot(&self, args: AskAboutCallArgs) -> Result<Ack, CoreError> {
        let question = args.question.trim().to_string();
        self.copilot_request(&args.call_id, Cause::Ask { question })
    }

    /// `copilot_mute`: wanted state for 10 minutes, this call, its call type, or off.
    // @cpt-seq:cpt-noter-seq-menu-bar-mute-copilot:p1
    // @cpt-flow:cpt-noter-flow-core-copilot-controls:p1
    pub(crate) fn mute_copilot(
        &self,
        ctx: &CommandCtx,
        args: MuteArgs,
    ) -> Result<CopilotStatus, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-mute
        if matches!(args.scope, MuteScope::ForMinutes { minutes: 0 }) {
            return Err(invalid("a timed mute needs a duration"));
        }
        let now = self.deps.clock.now();
        let (call_type, generation) = self.with_live(args.call_id.as_ref(), |core, live| {
            core.refresh_call_type(live);
            Ok((live.call_type.clone(), live.generation))
        })?;
        if matches!(&args.scope, MuteScope::CallType { call_type: t } if *t != call_type) {
            return Err(invalid("not this call's type"));
        }
        // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-mute
        // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-scope
        // A call-type mute is a logged preference; Unmute lifts it for this type too.
        let wanted = matches!(args.scope, MuteScope::CallType { .. });
        let lifted = matches!(args.scope, MuteScope::Off);
        let mut settings = lock(&self.settings);
        let listed = settings.copilot.muted_call_types.contains(&call_type);
        if (wanted && !listed) || (lifted && listed) {
            let mut copilot = settings.copilot.clone();
            copilot.muted_call_types.retain(|t| *t != call_type);
            if wanted {
                copilot.muted_call_types.push(call_type.clone());
            }
            let section = SettingsSection::Copilot(copilot);
            let rev = self.write_section(ctx, &settings, &section, None, "copilot_mute")?;
            self.settings_written(&mut settings, section, rev);
        }
        drop(settings);
        let until = match args.scope {
            MuteScope::ForMinutes { minutes } => {
                Some(TimestampMs(now.0 + i64::from(minutes) * 60_000))
            }
            _ => None,
        };
        let mute = (!lifted).then(|| MuteState {
            scope: args.scope.clone(),
            until,
        });
        if let (Some(until), Some(core)) = (until, self.this()) {
            // The timer restores the council at its deadline; a later mute replaces it.
            self.spawn(async move {
                let wait = (until.0 - now.0).max(0) as u64;
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let mut slot = lock(&core.copilot.live);
                if let Some(live) = slot.as_mut().filter(|l| l.generation == generation) {
                    // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-unmute
                    if live.mute.as_ref().is_some_and(|m| m.until == Some(until)) {
                        live.mute = None;
                        core.copilot_refresh(live);
                    }
                    // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-unmute
                }
            });
        }
        // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-scope
        self.with_live(args.call_id.as_ref(), |core, live| {
            live.mute = mute;
            // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-muted-status
            // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-return
            // Recording, the transcript and the app hotkeys go on; only card emission stops.
            Ok(core.copilot_refresh(live))
            // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-return
            // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-muted-status
        })
    }

    /// `copilot_mute_agent`: this call only; the registry stays as it is.
    pub(crate) fn mute_copilot_agent(
        &self,
        args: AgentMuteArgs,
    ) -> Result<CopilotStatus, CoreError> {
        let council = self.copilot_council();
        // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-agent
        let generation = self.with_live(Some(&args.call_id), |_, live| {
            let assigned = (council.agents.iter().map(|a| &a.agent.id))
                .chain(council.paused.iter().map(|a| &a.id))
                .chain(council.muted.iter().map(|a| &a.id))
                .any(|id| *id == args.agent_id);
            if !assigned {
                return Err(CoreError::new(
                    ErrorCode::NotFound,
                    "no such agent in the council",
                ));
            }
            if args.muted {
                live.agent_mutes.insert(args.agent_id.clone());
            } else {
                live.agent_mutes.remove(&args.agent_id);
            }
            Ok(live.generation)
        })?;
        // The council is built again with this call's mutes; the registry stays as it is.
        self.copilot_reload_council(generation);
        let status = self.app().copilot.clone();
        status.ok_or_else(crate::capture::not_recording)
        // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-agent
    }

    /// `copilot_raise_budget`: a higher cap for this call resumes ticks if nothing else blocks.
    pub(crate) fn raise_copilot_budget(
        &self,
        args: RaiseBudgetArgs,
    ) -> Result<CopilotStatus, CoreError> {
        self.with_live(Some(&args.call_id), |core, live| {
            // @cpt-begin:cpt-noter-flow-core-copilot-controls:p1:inst-control-budget
            if !args.cap_usd.is_finite() || args.cap_usd <= live.cap_usd {
                return Err(invalid("the cap must be a higher amount"));
            }
            live.cap_usd = args.cap_usd;
            Ok(core.copilot_refresh(live))
            // @cpt-end:cpt-noter-flow-core-copilot-controls:p1:inst-control-budget
        })
    }

    /// Whether the live call's copilot is muted (the mute hotkey unmutes then).
    pub(crate) fn copilot_muted(&self) -> bool {
        self.app()
            .copilot
            .as_ref()
            .is_some_and(|s| s.call_id.is_some() && s.muted.is_some())
    }

    /// Registers the card keys for `call`, or releases them with `None`; a chord another app
    /// holds is reported and the others keep working.
    // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-keys
    fn copilot_sync_keys(&self, call: Option<CallId>) {
        let wanted: Vec<String> = match &call {
            Some(_) => crate::hotkeys::card_key_chords(&lock(&self.settings))
                .into_iter()
                .map(|(c, ..)| c)
                // The global Undo chord is held while the card keys are (hotkeys.rs skips it).
                .chain(self.undo_chord())
                .collect(),
            None => vec![],
        };
        let mut keys = lock(&self.copilot.keys);
        keys.call = call;
        if keys.wanted == wanted {
            return;
        }
        for chord in std::mem::take(&mut keys.registered) {
            self.deps.shortcuts.unregister(&chord);
        }
        keys.conflicts.clear();
        for chord in &wanted {
            match self.deps.shortcuts.register(chord) {
                Ok(()) => keys.registered.push(chord.clone()),
                Err(_) => keys.conflicts.push(chord.clone()),
            }
        }
        keys.wanted = wanted;
    }
    // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-keys

    /// Registers or releases the Undo chord after it was rebound, reset or cleared mid-call.
    pub(crate) fn copilot_resync_keys(&self) {
        let call = lock(&self.copilot.keys).call.clone();
        if call.is_some() {
            self.copilot_sync_keys(call);
        }
    }

    /// The call card keys act on, while they are registered.
    pub(crate) fn copilot_keys_call(&self) -> Option<CallId> {
        let keys = lock(&self.copilot.keys);
        keys.call.clone().filter(|_| !keys.registered.is_empty())
    }

    #[cfg(feature = "harness")]
    pub(crate) fn copilot_card_key_registered(
        &self,
        call: &CallId,
        key: u8,
        dismiss: bool,
    ) -> bool {
        let chord = crate::hotkeys::card_key_chords(&lock(&self.settings))
            .into_iter()
            .find(|(_, number, action)| *number == key && *action == dismiss);
        let keys = lock(&self.copilot.keys);
        keys.call.as_ref() == Some(call)
            && chord.is_some_and(|(chord, ..)| keys.registered.contains(&chord))
    }

    /// A card's first shown time: the stack is no longer quiet, and the shown stage closes the
    /// tick's timeline.
    fn copilot_card_shown(&self, call_id: &CallId, card: &CardId, at: TimestampMs) {
        let mut slot = lock(&self.copilot.live);
        let Some(live) = slot.as_mut().filter(|l| l.call_id == *call_id) else {
            return;
        };
        // @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-timeline
        self.tick_log("card_shown", card.as_str(), at.0, 0);
        // @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-timeline
        if !live.shown {
            live.shown = true;
            self.copilot_refresh(live);
        }
    }

    /// The status a card snapshot shows for a call with no live copilot (the cards' snapshot,
    /// read under the stream hub: it takes only the settings and the app).
    pub(crate) fn copilot_idle_status(&self, call_id: &CallId) -> CopilotStatus {
        let settings = lock(&self.settings).copilot.clone();
        let app = self.app();
        CopilotStatus {
            version: StateVersion(0),
            call_id: Some(call_id.clone()),
            flag_on: app.features.copilot,
            single_agent: false,
            mode: app.privacy.effective,
            council: settings.default_council_live,
            muted: None,
            budget: BudgetState {
                spent_usd: 0.0,
                cap_usd: settings.default_cap_usd,
                level: BudgetLevel::Ok,
                on_account: false,
            },
            agents: vec![],
            card_keys: CardKeysState {
                registered: false,
                dismiss_keys: settings.dismiss_with_keys,
                modifiers: settings.card_keys.modifiers,
                conflicts: vec![],
            },
            listening: true,
        }
    }

    /// Harness seeding (`harness.world_set` copilot): the live copilot takes the status's budget,
    /// mute and listening, then publishes it (switched to local comes from the degraded set). A
    /// mute whose `until` has passed is lifted at once, as its timer would.
    #[cfg(feature = "harness")]
    pub(crate) fn seed_copilot_status(&self, wanted: &CopilotStatus) -> Result<(), CoreError> {
        let mut slot = lock(&self.copilot.live);
        if let Some(live) = slot.as_mut() {
            live.cap_usd = wanted.budget.cap_usd;
            live.spent_usd = f64::from(wanted.budget.spent_usd);
            live.mute = wanted.muted.clone();
            live.shown = !wanted.listening;
            self.copilot_refresh(live);
        }
        Ok(())
    }

    /// Harness: the clock jumped (`harness.advance_clock`): due cards expire and a mute whose
    /// time passed is lifted now, as their timers would at that time.
    #[cfg(feature = "harness")]
    pub(crate) fn copilot_clock_moved(&self) {
        let call = lock(&self.copilot.live).as_ref().map(|l| l.call_id.clone());
        if let Some(call) = call {
            let _ = self.expire_due(&call);
            self.copilot_privacy_changed();
        }
    }

    /// Harness: the card keys are registered again (the shortcut host's held chords changed).
    #[cfg(feature = "harness")]
    pub(crate) fn copilot_rekey(&self) {
        lock(&self.copilot.keys).wanted.clear();
        if let Some(live) = lock(&self.copilot.live).as_mut() {
            self.copilot_refresh(live);
        }
    }

    /// Harness: an unsolicited tick starts now, as a signal in a confirmed line would start it.
    #[cfg(feature = "harness")]
    pub(crate) fn copilot_signal(&self) -> Result<(), CoreError> {
        let now = self.deps.clock.now().0;
        self.with_live(None, |core, live| {
            let trigger = Trigger {
                cause: Cause::Signal { speculative: None },
                at_ms: now,
            };
            core.copilot_trigger(live, trigger);
            Ok(())
        })
    }

    /// The privacy, degraded set or copilot settings changed: the whole status is sent again.
    pub(crate) fn copilot_privacy_changed(&self) {
        let mut slot = lock(&self.copilot.live);
        if let Some(live) = slot.as_mut() {
            self.copilot_refresh(live);
        }
    }
}

struct Prep {
    call_id: CallId,
    call_type: CallTypeId,
    items: Vec<PacketItem>,
    upto: Option<OffsetMs>,
    session: Option<SessionId>,
    epoch: u64,
    topic_gen: u64,
    cancel: Cancel,
    eligible: Vec<CouncilAgent>,
    runtime: RuntimeChoice,
    local_only: bool,
    pseudonyms: bool,
    remaining: f64,
}

struct Ran {
    tick_id: String,
    trigger_at_ms: i64,
    solicited: bool,
    session: Option<SessionId>,
    outcomes: Vec<(Option<AgentId>, RunOutcome)>,
}

#[cfg(test)]
mod provenance_tests {
    use super::*;
    use noter_protocol::model::transcript::SpeakerRef;
    use noter_protocol::model::transcript::{SegmentState, TranscriptPass};
    use noter_protocol::{CallRef, Provenance, SpeakerId};

    fn line(id: &str, t0: u32, t1: u32) -> SegmentView {
        SegmentView {
            id: SegmentId::new(id),
            release_token: None,
            call_id: CallId::new("call_now"),
            channel: AudioChannel::Sys,
            speaker: SpeakerRef {
                speaker_id: SpeakerId::new("spk_0"),
                label: SpeakerLabel::You,
            },
            crosstalk_with: vec![],
            t0_ms: OffsetMs(t0),
            t1_ms: OffsetMs(t1),
            text: "text".into(),
            lang: Lang::En,
            lang_p: 0.9,
            confidence: 0.9,
            state: SegmentState::Confirmed,
            pass: TranscriptPass::Live,
            corrections: vec![],
        }
    }

    fn candidate(kind: CandidateKind, source: SourceKindHint, evidence: &[&str]) -> CardCandidate {
        CardCandidate {
            agent: "agt_pm".into(),
            kind,
            title: "t".into(),
            body: None,
            source,
            evidence_segment_ids: evidence.iter().map(|e| SegmentId::new(*e)).collect(),
            evidence_chunk_ids: vec![],
            jira_key: None,
            confidence: 0.8,
            reason: "r".into(),
            lang: Lang::En,
        }
    }

    fn past() -> Provenance {
        Provenance::PastCall {
            call: CallRef {
                id: CallId::new("call_old"),
                title: "Old".into(),
                started_at: TimestampMs(1),
                call_type: CallTypeId("ct_planning".into()),
            },
            span: TimeSpan {
                call_id: CallId::new("call_old"),
                channel: None,
                t0_ms: OffsetMs(5),
                t1_ms: OffsetMs(9),
            },
        }
    }

    fn fact(id: &str, source: Option<Provenance>) -> Fact {
        Fact {
            id: id.into(),
            text: "fact".into(),
            source,
        }
    }

    fn resolve(c: &CardCandidate, facts: &[Fact]) -> Option<Provenance> {
        let lines = [line("s1", 1_000, 2_000), line("s2", 3_000, 4_000)];
        provenance_of(c, &lines, facts, &CallId::new("call_now"))
    }

    fn this_call(t0: u32, t1: u32) -> Option<Provenance> {
        Some(Provenance::ThisCall {
            span: TimeSpan {
                call_id: CallId::new("call_now"),
                channel: None,
                t0_ms: OffsetMs(t0),
                t1_ms: OffsetMs(t1),
            },
        })
    }

    #[test]
    fn the_raw_decision_is_the_cited_past_call_fact_of_a_context_candidate_only() {
        let facts = [fact("f1", Some(past())), fact("f2", None)];
        let context = candidate(CandidateKind::Context, SourceKindHint::PastCall, &["f1"]);
        assert_eq!(raw_decision_of(&context, &facts), Some("fact".into()));
        let carried = candidate(CandidateKind::Context, SourceKindHint::PastCall, &["f2"]);
        assert_eq!(raw_decision_of(&carried, &facts), None);
        let ask = candidate(CandidateKind::Ask, SourceKindHint::PastCall, &["f1"]);
        assert_eq!(raw_decision_of(&ask, &facts), None);
    }

    #[test]
    fn ask_pin_and_catch_up_cite_this_call_even_without_a_resolvable_id() {
        for kind in [
            CandidateKind::Ask,
            CandidateKind::Pin,
            CandidateKind::CatchUp,
        ] {
            let cited = candidate(kind, SourceKindHint::ThisCall, &["s2"]);
            assert_eq!(resolve(&cited, &[]), this_call(3_000, 4_000));
            let unresolved = candidate(kind, SourceKindHint::ModelGuess, &["trigger"]);
            assert_eq!(resolve(&unresolved, &[]), this_call(1_000, 4_000));
        }
    }

    #[test]
    fn context_cites_a_past_call_and_nothing_else() {
        let c = candidate(
            CandidateKind::Context,
            SourceKindHint::PastCall,
            &["chunk_1"],
        );
        let facts = [fact("chunk_1", Some(past()))];
        assert_eq!(resolve(&c, &facts), Some(past()));
        let from_this_call = candidate(CandidateKind::Context, SourceKindHint::ThisCall, &["s1"]);
        assert_eq!(resolve(&from_this_call, &facts), None);
    }

    #[test]
    fn an_answer_cites_a_source_or_is_a_model_guess() {
        let facts = [fact("chunk_1", Some(past())), fact("carried", None)];
        let sourced = candidate(
            CandidateKind::Answer,
            SourceKindHint::Document,
            &["chunk_1"],
        );
        assert_eq!(resolve(&sourced, &facts), Some(past()));
        let this_call_line = candidate(CandidateKind::Answer, SourceKindHint::ThisCall, &["s1"]);
        assert_eq!(resolve(&this_call_line, &facts), this_call(1_000, 2_000));
        let guess = candidate(
            CandidateKind::Answer,
            SourceKindHint::ModelGuess,
            &["chunk_1"],
        );
        assert_eq!(resolve(&guess, &facts), None);
        let carried = candidate(
            CandidateKind::Answer,
            SourceKindHint::Document,
            &["carried"],
        );
        assert_eq!(resolve(&carried, &facts), None);
    }
}
