//! Copilot cards (FEATURE `cpt-noter-feature-core-copilot`, card half): the card machine, the
//! per-call stack of three stable numbers, admission of a tick's validated candidates, card
//! actions and feedback, and the `cards_subscribe` stream. Everything here is behind the copilot
//! flag (`cpt-noter-constraint-core-copilot-flag`). The tick loop (signals, scheduling, council,
//! degrade rules) calls [`Core::admit_cards`] and the other seams below.
// @cpt-dod:cpt-noter-dod-core-copilot-cards:p1
// @cpt-state:cpt-noter-state-core-copilot-card:p1

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use noter_db::rusqlite::{params, Connection, OptionalExtension, Row};
use noter_db::{Logged, Mutation};
use noter_protocol::error::{invalid, ValidationRule};
use noter_protocol::ipc::{CommandCtx, Sink};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};

use crate::hub::{StreamHub, StreamMsg};
use crate::library::{lang_code, lang_of, word};
use crate::{internal, lock, Core};

/// A shown card's display time (PRD › Live copilot).
const DISPLAY_MS: i64 = 90_000;
/// An unsolicited Answer whose first line would arrive later than this after its trigger is dropped.
const LATE_MS: i64 = 12_000;
/// At most one unsolicited card per this window, across all agents.
const RATE_MS: i64 = 45_000;
/// Cards created this recently count as duplicates of a similar candidate.
const RECENT_MS: i64 = 600_000;
/// The last pin or dismiss can be undone this long after it.
const UNDO_MS: i64 = 30_000;
const MIN_CONFIDENCE: f32 = 0.6;
/// Above this similarity a candidate is a near-duplicate (merged across agents, else dropped).
const MERGE_SIMILARITY: f32 = 0.85;
const TITLE_MAX: usize = 120;
const SLOTS: usize = 3;
/// A mic line counts as using a card for this long after the card was shown.
const USED_WINDOW_MS: i64 = 120_000;
/// Default share of a card's words a mic line must repeat to mark it used; the designs fix no
/// number, so callers pass it (tune on recorded calls and ratings before the M4 gate).
pub const USED_MATCH: f32 = 0.6;

/// Called once per card with its first shown time, reported by the window or stamped by the core;
/// never while the card lock is held, so it may call back into the core.
pub type CardShownHook = Arc<dyn Fn(&CallId, &CardId, TimestampMs) + Send + Sync>;

/// One validated candidate of a tick, its evidence already resolved against the tick's packet.
#[derive(Debug, Clone, PartialEq)]
pub struct TickCandidate {
    pub kind: CardKind,
    pub agent: AgentRef,
    pub title: String,
    pub body: Option<String>,
    /// `None` is "Model guess · unverified".
    pub provenance: Option<Provenance>,
    pub confidence: f32,
    pub lang: Lang,
    /// The candidate's text embedding, for near-duplicate merging; without one only an equal
    /// normalized title counts as a duplicate.
    pub embedding: Option<Vec<f32>>,
    pub llm_run_id: Option<LlmRunId>,
    /// The past decision a Context card cites, as it was stored: shown instead of the model's
    /// phrasing when that arrives late.
    pub raw_decision: Option<String>,
}

/// The tick a batch of candidates came from.
#[derive(Debug, Clone, PartialEq)]
pub struct TickInfo {
    pub tick_id: String,
    /// Asked for (Catch-up, Ask About This Call): no 12 s drop and no 45 s rate.
    pub solicited: bool,
    /// When the triggering utterance ended.
    pub trigger_at: TimestampMs,
    /// The call's topic moved after this tick started, so its Ask cards are obsolete.
    pub topic_moved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropReason {
    /// Title over 120 characters or empty, body over two sentences, confidence outside 0..1.
    Malformed,
    LowConfidence,
    /// Near-duplicate of a card of the same agent, or of one no longer visible, in the last 10 min.
    Duplicate,
    /// An unsolicited Answer too late for its first line (`DroppedLate`).
    Late,
    /// Another unsolicited card was admitted in the last 45 s.
    RateLimited,
    /// An unsolicited Ask whose topic moved on while the tick ran.
    TopicMoved,
}

/// Which cards [`Core::card_outcomes`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeScope {
    /// Cards created at or after this time (the seven-day counts).
    Since(TimestampMs),
    /// Cards of the newest calls that have any (the last-20 useful share, post-call last 10).
    LastCalls(u32),
}

/// What happened to the cards of one kind and agent on one call type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardOutcomeRow {
    pub kind: String,
    pub agent_id: String,
    pub call_type: String,
    pub shown: u32,
    pub pinned: u32,
    pub dismissed: u32,
    pub expired: u32,
    pub used: u32,
    pub rated_up: u32,
    pub rated_down: u32,
}

/// What [`Core::admit_cards`] did with a tick's candidates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Admission {
    /// Streamed or queued, in rank order.
    pub admitted: Vec<CardView>,
    /// Visible cards a candidate from another agent merged into.
    pub merged: Vec<CardId>,
    pub dropped: Vec<(AgentId, DropReason)>,
}

impl StreamMsg for CardMsg {
    fn set_seq(&mut self, seq: Seq) {
        self.seq = seq;
    }
    fn ended(reason: StreamEndReason) -> Option<Self> {
        Some(CardMsg {
            seq: Seq(0),
            event: CardEvent::Ended { reason },
        })
    }
}

/// The card stacks of live calls; timers and holds live here, outcomes in `cards`.
#[derive(Default)]
pub(crate) struct Cards {
    calls: Mutex<HashMap<String, Stack>>,
    hub: OnceLock<Arc<StreamHub<CardMsg>>>,
    shown_hook: Mutex<Option<CardShownHook>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Undoable {
    /// A pin; for a card pinned from Earlier cards, the stored state and outcome it returns to.
    Pin(Option<(String, Option<String>)>),
    Dismiss,
}

struct Recent {
    id: CardId,
    agent: AgentId,
    title: String,
    embedding: Option<Vec<f32>>,
    at: i64,
}

/// One live call's stack: numbers 1–3, holds, display deadlines and the held queue.
struct Stack {
    /// `(card, placement order)`; a card keeps its number while visible.
    slots: [Option<(CardId, u64)>; SLOTS],
    placed: u64,
    held: HashSet<CardId>,
    /// Display deadline of each visible unheld card.
    deadlines: HashMap<CardId, i64>,
    /// Display time left of each held card, restored when the hold ends.
    remaining: HashMap<CardId, i64>,
    /// Admitted while held, in rank order, with each card's trigger time; `None` for a card
    /// shown before (unpin, undo), which is never dropped for lateness.
    queue: Vec<(CardId, Option<i64>)>,
    last: Option<(CardId, Undoable, i64)>,
    last_unsolicited: Option<i64>,
    /// The Catch-up card shown from confirmed lines while its summary is written.
    pending_catch_up: Option<CardId>,
    /// The stored decision of each queued Context card, for the recheck after the wait.
    raw: HashMap<CardId, String>,
    recent: Vec<Recent>,
    /// Shown times the core stamped, for the hook once the lock is released.
    stamped: Vec<(CardId, i64)>,
}

impl Stack {
    fn new() -> Self {
        Stack {
            slots: Default::default(),
            placed: 0,
            held: HashSet::new(),
            deadlines: HashMap::new(),
            remaining: HashMap::new(),
            queue: Vec::new(),
            last: None,
            last_unsolicited: None,
            pending_catch_up: None,
            raw: HashMap::new(),
            recent: Vec::new(),
            stamped: Vec::new(),
        }
    }

    fn number(&self, id: &CardId) -> Option<u8> {
        self.slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|(c, _)| c == id))
            .map(|i| i as u8 + 1)
    }

    fn free(&mut self, id: &CardId) {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|(c, _)| c == id) {
                *slot = None;
            }
        }
        self.held.remove(id);
        self.deadlines.remove(id);
        self.remaining.remove(id);
    }

    fn visible(&self) -> impl Iterator<Item = &CardId> {
        self.slots.iter().flatten().map(|(c, _)| c)
    }
}

/// A stored card and the columns the view leaves out.
struct Stored {
    view: CardView,
    item_id: Option<String>,
    outcome: Option<String>,
}

const COLUMNS: &str = "id, call_id, agent, kind, title, body, provenance, merged_agents, state, \
    solicited, lang, created_at, rating, used, item_id, outcome";

fn json_col<T: serde::de::DeserializeOwned>(text: String) -> noter_db::rusqlite::Result<T> {
    serde_json::from_str(&text).map_err(|e| {
        noter_db::rusqlite::Error::FromSqlConversionFailure(
            0,
            noter_db::rusqlite::types::Type::Text,
            Box::new(e),
        )
    })
}

fn stored(r: &Row<'_>) -> noter_db::rusqlite::Result<Stored> {
    Ok(Stored {
        view: CardView {
            id: CardId::new(r.get::<_, String>(0)?),
            call_id: CallId::new(r.get::<_, String>(1)?),
            number: None,
            kind: word(r.get(3)?)?,
            agent: json_col(r.get(2)?)?,
            merged_agents: json_col(r.get(7)?)?,
            title: r.get(4)?,
            body: r.get(5)?,
            provenance: r.get::<_, Option<String>>(6)?.map(json_col).transpose()?,
            state: word(r.get(8)?)?,
            solicited: r.get(9)?,
            lang: lang_of(r.get(10)?),
            created_at: TimestampMs(r.get(11)?),
            expires_at: None,
            rating: r.get::<_, Option<String>>(12)?.map(word).transpose()?,
            carry_forward: None,
            used: r.get(13)?,
            item_id: r.get::<_, Option<String>>(14)?.map(ItemId::new),
        },
        item_id: r.get(14)?,
        outcome: r.get(15)?,
    })
}

fn select(c: &Connection, id: &str) -> noter_db::rusqlite::Result<Option<Stored>> {
    c.query_row(
        &format!("SELECT {COLUMNS} FROM cards WHERE id = ?1"),
        [id],
        stored,
    )
    .optional()
}

fn name<T: serde::Serialize>(v: &T) -> String {
    match serde_json::to_value(v) {
        Ok(Value::String(s)) => s,
        _ => String::new(),
    }
}

/// Lowercase letters and digits, single-spaced: two titles that differ only in case or
/// punctuation are the same card.
fn normalized(title: &str) -> String {
    title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn similarity(a: (&str, Option<&[f32]>), b: (&str, Option<&[f32]>)) -> f32 {
    match (a.1, b.1) {
        (Some(x), Some(y)) if x.len() == y.len() && !x.is_empty() => {
            let dot: f32 = x.iter().zip(y).map(|(p, q)| p * q).sum();
            let norm = |v: &[f32]| v.iter().map(|p| p * p).sum::<f32>().sqrt();
            let n = norm(x) * norm(y);
            if n > 0.0 {
                dot / n
            } else {
                0.0
            }
        }
        _ if a.0 == b.0 => 1.0,
        _ => 0.0,
    }
}

fn sentences(text: &str) -> usize {
    text.split(['.', '!', '?'])
        .filter(|s| !s.trim().is_empty())
        .count()
}

/// Why a candidate cannot be admitted at all, before any ranking.
fn rejected(c: &TickCandidate) -> Option<DropReason> {
    let title = c.title.trim();
    let malformed = title.is_empty()
        || title.chars().count() > TITLE_MAX
        || c.body.as_deref().is_some_and(|b| sentences(b) > 2)
        || !(0.0..=1.0).contains(&c.confidence);
    if malformed {
        Some(DropReason::Malformed)
    } else if c.confidence < MIN_CONFIDENCE {
        Some(DropReason::LowConfidence)
    } else {
        None
    }
}

fn uncited(p: &Option<Provenance>) -> bool {
    matches!(p, None | Some(Provenance::ModelGuess))
}

fn gone() -> CoreError {
    CoreError::new(ErrorCode::CardGone, "the card is no longer shown")
}

fn not_found() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "no such card")
}

/// The item a pin creates: a question stays a question, anything else is recorded as a decision.
fn item_kind(kind: CardKind) -> &'static str {
    match kind {
        CardKind::Ask => "open_question",
        _ => "decision",
    }
}

impl Core {
    fn card_hub(&self) -> Arc<StreamHub<CardMsg>> {
        self.cards.hub.get_or_init(|| self.stream_hub(None)).clone()
    }

    fn copilot_on(&self) -> Result<(), CoreError> {
        if self.app().features.copilot {
            Ok(())
        } else {
            Err(CoreError::new(
                ErrorCode::FeatureDisabled,
                "the copilot is off",
            ))
        }
    }

    fn stacks(&self) -> MutexGuard<'_, HashMap<String, Stack>> {
        lock(&self.cards.calls)
    }

    /// Harness seeding (`harness.world_set` cards): the next unsolicited card is not rate limited.
    #[cfg(feature = "harness")]
    pub(crate) fn forget_card_rate(&self, call_id: &CallId) {
        if let Some(stack) = self.stacks().get_mut(call_id.as_str()) {
            stack.last_unsolicited = None;
        }
    }

    /// The call's start time and whether it records now; `None` when there is no such call.
    fn call_live(&self, call_id: &CallId) -> Result<Option<(i64, bool)>, CoreError> {
        let id = call_id.as_str().to_string();
        self.store().read(move |c| {
            c.query_row(
                "SELECT started_at, status FROM calls WHERE id = ?1",
                [id],
                |r| {
                    let status: String = r.get(1)?;
                    Ok((r.get(0)?, status == "recording" || status == "paused"))
                },
            )
            .optional()
        })
    }

    fn stored_card(&self, id: &CardId) -> Result<Stored, CoreError> {
        let id = id.as_str().to_string();
        self.store()
            .read(move |c| select(c, &id))?
            .ok_or_else(not_found)
    }

    /// The stored card as a window sees it: number, hold and deadline from the live stack.
    fn view_of(&self, stack: Option<&Stack>, mut view: CardView) -> CardView {
        if let Some(stack) = stack {
            view.number = stack.number(&view.id);
            if stack.held.contains(&view.id) {
                view.state = CardState::Held;
            }
            view.expires_at = stack.deadlines.get(&view.id).map(|t| TimestampMs(*t));
        }
        view
    }

    fn card_view(&self, stack: Option<&Stack>, id: &CardId) -> Result<CardView, CoreError> {
        Ok(self.view_of(stack, self.stored_card(id)?.view))
    }

    fn send_card(&self, call_id: &CallId, event: CardEvent) {
        self.card_hub()
            .publish(call_id.as_str(), CardMsg { seq: Seq(0), event });
    }

    /// Runs one card update on the writer; returns how many rows it changed.
    fn update_card(&self, sql: &'static str, args: Vec<Value>) -> Result<usize, CoreError> {
        self.store()
            .update_cards_unlogged(sql, args.iter().map(noter_db::to_sql).collect())
    }

    /// The copilot status as the loop last published it, or the idle one.
    fn current_status(&self, call_id: &CallId) -> CopilotStatus {
        // `app.copilot` is the live call's status; another call shows the idle one.
        let published = self.app().copilot.clone();
        published
            .filter(|s| s.call_id.as_ref() == Some(call_id))
            .unwrap_or_else(|| self.copilot_idle_status(call_id))
    }

    /// The live call's stack, created on first need.
    fn live_stack<'a>(
        &self,
        stacks: &'a mut HashMap<String, Stack>,
        call_id: &CallId,
    ) -> &'a mut Stack {
        stacks
            .entry(call_id.as_str().to_string())
            .or_insert_with(Stack::new)
    }

    /// Sends the loop's whole status on the call's card stream, with the version it carries on
    /// `copilot:status`. Takes only the hub, so the loop may call it under its own lock.
    // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-status
    pub fn send_card_status(&self, call_id: &CallId, status: &CopilotStatus) {
        self.send_card(
            call_id,
            CardEvent::Status {
                status: status.clone(),
            },
        );
    }
    // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-status

    /// Releases the stack lock, then tells the shown hook about times the core stamped.
    fn finish_cards(&self, call_id: &CallId, mut stacks: MutexGuard<'_, HashMap<String, Stack>>) {
        let stamped = stacks
            .get_mut(call_id.as_str())
            .map(|s| std::mem::take(&mut s.stamped))
            .unwrap_or_default();
        drop(stacks);
        let hook = lock(&self.cards.shown_hook).clone();
        if let Some(hook) = hook {
            for (card, at) in stamped {
                hook(call_id, &card, TimestampMs(at));
            }
        }
    }

    /// Wakes the stack at a display deadline; the clock decides what is due, so an early or
    /// repeated wake changes nothing.
    fn arm_card_timer(&self, call_id: &CallId, at: i64) {
        // A weak handle: a pending timer never keeps a shut-down core alive.
        let Some(core) = self.this.get().cloned() else {
            return;
        };
        let wait = (at - self.deps.clock.now().0).max(0) as u64;
        let call = call_id.clone();
        self.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            if let Some(core) = core.upgrade() {
                let _ = core.expire_due(&call);
            }
        });
    }

    // ---------------------------------------------------------------- the stack

    /// The lowest free number, or the oldest unheld card's number after moving that card to
    /// earlier cards (its stored state unchanged); `None` when all three are held.
    // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-slot
    fn place_card(&self, call_id: &CallId, stack: &mut Stack, id: &CardId) -> Option<u8> {
        if let Some(number) = stack.number(id) {
            return Some(number);
        }
        let index = match stack.slots.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                let (i, oldest) = stack
                    .slots
                    .iter()
                    .enumerate()
                    .filter_map(|(i, s)| s.as_ref().map(|(c, n)| (i, c, *n)))
                    .filter(|(_, c, _)| !stack.held.contains(*c))
                    .min_by_key(|(_, _, n)| *n)
                    .map(|(i, c, _)| (i, c.clone()))?;
                let state = self
                    .stored_card(&oldest)
                    .map(|s| s.view.state)
                    .unwrap_or(CardState::Shown);
                stack.free(&oldest);
                self.send_card(
                    call_id,
                    CardEvent::Removed {
                        card_id: oldest,
                        state,
                    },
                );
                i
            }
        };
        stack.placed += 1;
        stack.slots[index] = Some((id.clone(), stack.placed));
        Some(index as u8 + 1)
    }
    // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-slot

    /// A stored card enters the visible stack: `Added` with its first line, then `Updated` with
    /// body and provenance once shown. `stamp` is the core's shown time for a card released
    /// from the held queue (it was never painted while queued).
    // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-complete
    fn stream_in(
        &self,
        call_id: &CallId,
        stack: &mut Stack,
        id: &CardId,
        stamp: bool,
    ) -> Result<Option<CardView>, CoreError> {
        let Some(number) = self.place_card(call_id, stack, id) else {
            return Ok(None);
        };
        let now = self.deps.clock.now().0;
        self.update_card(
            "UPDATE cards SET state = 'shown' WHERE id = ?1",
            vec![json!(id.as_str())],
        )?;
        // Only the first shown time counts: the hook hears of a card once.
        if stamp && self.stamp_shown(id, now)? {
            stack.stamped.push((id.clone(), now));
        }
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-deadline
        stack.deadlines.insert(id.clone(), now + DISPLAY_MS);
        self.arm_card_timer(call_id, now + DISPLAY_MS);
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-deadline
        let full = self.card_view(Some(stack), id)?;
        // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-publish
        let first_line = CardView {
            number: Some(number),
            state: CardState::Streaming,
            body: None,
            provenance: None,
            expires_at: None,
            ..full.clone()
        };
        self.send_card(call_id, CardEvent::Added { card: first_line });
        self.send_card(call_id, CardEvent::Updated { card: full.clone() });
        // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-publish
        Ok(Some(full))
    }
    // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-complete

    /// Tells the stream a late unsolicited card was dropped, never shown.
    fn drop_late(&self, call_id: &CallId, started: i64, agent: AgentRef, trigger_at: i64) {
        let offset = (trigger_at - started).clamp(0, i64::from(u32::MAX)) as u32;
        self.send_card(
            call_id,
            CardEvent::DroppedLate {
                agent,
                trigger_at_ms: OffsetMs(offset),
            },
        );
    }

    // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-expire
    // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-expire
    fn expire_card(
        &self,
        call_id: &CallId,
        stack: &mut Stack,
        id: &CardId,
        reason: ExpiryReason,
    ) -> Result<(), CoreError> {
        let now = self.deps.clock.now().0;
        self.update_card(
            "UPDATE cards SET state = 'expired', outcome = 'expired', expiry_reason = ?2,
             expired_at = ?3 WHERE id = ?1",
            vec![json!(id.as_str()), json!(name(&reason)), json!(now)],
        )?;
        stack.free(id);
        self.send_card(
            call_id,
            CardEvent::Expired {
                card_id: id.clone(),
                reason,
            },
        );
        Ok(())
    }
    // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-expire
    // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-expire

    /// Expires due unheld cards; with no card held, releases the queue in rank order.
    fn settle_stack(
        &self,
        call_id: &CallId,
        stack: &mut Stack,
        started: i64,
    ) -> Result<(), CoreError> {
        let now = self.deps.clock.now().0;
        let due: Vec<CardId> = stack
            .deadlines
            .iter()
            .filter(|(id, at)| **at <= now && !stack.held.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.expire_card(call_id, stack, &id, ExpiryReason::Timeout)?;
        }
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-release
        // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-queued
        while stack.held.is_empty() && !stack.queue.is_empty() {
            let (id, trigger) = stack.queue.remove(0);
            let card = self.stored_card(&id)?.view;
            let raw = stack.raw.remove(&id);
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-recheck
            let late = trigger.filter(|t| now - t > LATE_MS);
            if let (Some(_), false, CardKind::Context, Some(raw)) =
                (late, card.solicited, card.kind, raw)
            {
                self.update_card(
                    "UPDATE cards SET title = ?2, body = NULL WHERE id = ?1",
                    vec![
                        json!(id.as_str()),
                        json!(raw.chars().take(TITLE_MAX).collect::<String>()),
                    ],
                )?;
            }
            if let (Some(trigger_at), false, CardKind::Answer) = (late, card.solicited, card.kind) {
                self.update_card(
                    "UPDATE cards SET outcome = 'dropped_late' WHERE id = ?1",
                    vec![json!(id.as_str())],
                )?;
                self.drop_late(call_id, started, card.agent, trigger_at);
                continue;
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-recheck
            // @cpt-begin:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-core-shown
            self.stream_in(call_id, stack, &id, true)?;
            // @cpt-end:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-core-shown
        }
        // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-queued
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-release
        Ok(())
    }

    /// The card a direct action names, while it is visible on its live call's stack.
    fn visible_target<'a>(
        &self,
        stacks: &'a mut HashMap<String, Stack>,
        id: &CardId,
    ) -> Result<(&'a mut Stack, Stored), CoreError> {
        let card = self.stored_card(id)?;
        let stack = stacks
            .get_mut(card.view.call_id.as_str())
            .filter(|s| s.number(id).is_some())
            .ok_or_else(gone)?;
        Ok((stack, card))
    }

    // ---------------------------------------------------------------- seams for the tick loop

    /// Admits a tick's validated candidates: drops malformed, low-confidence, duplicate, late
    /// and rate-limited ones, merges cross-agent near-duplicates, ranks cited before unverified
    /// (ties keep the given agent order), then streams each card into the stack, or queues it
    /// while any visible card is held.
    // @cpt-algo:cpt-noter-algo-core-copilot-rank:p1
    pub fn admit_cards(
        &self,
        call_id: &CallId,
        tick: &TickInfo,
        candidates: Vec<TickCandidate>,
    ) -> Result<Admission, CoreError> {
        self.copilot_on()?;
        // Checked under the stack lock, so a stop that ends the call cannot leave a stack behind.
        let mut stacks = self.stacks();
        let (started, live) = self.call_live(call_id)?.ok_or_else(not_found)?;
        if !live {
            return Err(CoreError::new(
                ErrorCode::NotRecording,
                "the call does not record",
            ));
        }
        let now = self.deps.clock.now().0;
        let stack = self.live_stack(&mut stacks, call_id);
        stack.recent.retain(|r| now - r.at <= RECENT_MS);
        let mut out = Admission::default();
        // Each kept candidate with the agents whose near-duplicates merged into it.
        let mut kept: Vec<(TickCandidate, Vec<AgentRef>)> = Vec::new();
        for mut c in candidates {
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-validate
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-filter
            if let Some(reason) = rejected(&c) {
                out.dropped.push((c.agent.id.clone(), reason));
                continue;
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-validate
            c.title = c.title.trim().to_string();
            let title = normalized(&c.title);
            let me = (title.as_str(), c.embedding.as_deref());
            let earlier = stack
                .recent
                .iter()
                .find(|r| similarity(me, (&r.title, r.embedding.as_deref())) > MERGE_SIMILARITY);
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-filter
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-merge
            if let Some(r) = earlier {
                let target = r.id.clone();
                let merge = r.agent != c.agent.id && stack.number(&target).is_some();
                if merge {
                    let mut card = self.stored_card(&target)?.view;
                    if !card.merged_agents.iter().any(|a| a.id == c.agent.id) {
                        card.merged_agents.push(c.agent.clone());
                        self.update_card(
                            "UPDATE cards SET merged_agents = ?2 WHERE id = ?1",
                            vec![
                                json!(target.as_str()),
                                json!(serde_json::to_string(&card.merged_agents)
                                    .map_err(internal)?),
                            ],
                        )?;
                        self.send_card(
                            call_id,
                            CardEvent::Merged {
                                card_id: target.clone(),
                                merged_agents: card.merged_agents,
                            },
                        );
                    }
                    out.merged.push(target);
                } else {
                    out.dropped
                        .push((c.agent.id.clone(), DropReason::Duplicate));
                }
                continue;
            }
            let twin = kept.iter_mut().find(|(k, _)| {
                similarity(me, (&normalized(&k.title), k.embedding.as_deref())) > MERGE_SIMILARITY
            });
            if let Some((twin, merged)) = twin {
                if twin.agent.id == c.agent.id || merged.iter().any(|a| a.id == c.agent.id) {
                    out.dropped
                        .push((c.agent.id.clone(), DropReason::Duplicate));
                } else {
                    // The earliest agent keeps its badge; the others are listed as text.
                    merged.push(c.agent);
                }
                continue;
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-merge
            kept.push((c, vec![]));
        }
        // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-order
        kept.sort_by_key(|(c, _)| uncited(&c.provenance));
        // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-order
        for (mut c, merged) in kept {
            if tick.solicited && c.kind == CardKind::CatchUp {
                if let Some(view) =
                    self.complete_catch_up(call_id, stack, tick, &c, &merged, now)?
                {
                    out.admitted.push(view);
                    continue;
                }
            }
            let id = CardId::new(format!("card_{}", ulid::Ulid::generate()));
            let trigger_at = tick.trigger_at.0;
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-path
            let late = !tick.solicited && c.kind == CardKind::Answer && now - trigger_at > LATE_MS;
            // An Ask whose topic moved is skipped before it can take the 45 s slot.
            if !tick.solicited && c.kind == CardKind::Ask && tick.topic_moved {
                out.dropped
                    .push((c.agent.id.clone(), DropReason::TopicMoved));
                continue;
            }
            // Phrasing that arrives late is replaced by the stored decision itself.
            let phrasing_late =
                !tick.solicited && c.kind == CardKind::Context && now - trigger_at > LATE_MS;
            if let (true, Some(raw)) = (phrasing_late, c.raw_decision.take_if(|_| phrasing_late)) {
                c.title = raw.chars().take(TITLE_MAX).collect();
                c.body = None;
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-path
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-rate
            if !late && !tick.solicited {
                if stack.last_unsolicited.is_some_and(|t| now - t < RATE_MS) {
                    out.dropped
                        .push((c.agent.id.clone(), DropReason::RateLimited));
                    continue;
                }
                stack.last_unsolicited = Some(now);
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-rate
            let queued = !late && !stack.held.is_empty();
            if let (true, CardKind::Context, Some(raw)) = (queued, c.kind, &c.raw_decision) {
                stack.raw.insert(id.clone(), raw.clone());
            }
            let state = if queued { "queued" } else { "streaming" };
            self.insert_card(call_id, &id, (&c, &merged), tick, state, late, now)?;
            if late {
                self.drop_late(call_id, started, c.agent.clone(), trigger_at);
                out.dropped.push((c.agent.id, DropReason::Late));
                continue;
            }
            stack.recent.push(Recent {
                id: id.clone(),
                agent: c.agent.id.clone(),
                title: normalized(&c.title),
                embedding: c.embedding.clone(),
                at: now,
            });
            // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-queue
            if queued {
                stack.queue.push((id.clone(), Some(trigger_at)));
                out.admitted.push(self.card_view(Some(stack), &id)?);
                continue;
            }
            // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-queue
            if let Some(view) = self.stream_in(call_id, stack, &id, false)? {
                out.admitted.push(view);
            }
        }
        self.finish_cards(call_id, stacks);
        // @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-return
        Ok(out)
        // @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-return
    }

    /// Shows the Catch-up card from the last confirmed lines while its summary is written:
    /// `Added` now (queued behind a held card), completed in place by [`Self::complete_catch_up`].
    // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-placeholder
    pub(crate) fn open_catch_up(
        &self,
        call_id: &CallId,
        agent: AgentRef,
        lines: &[String],
        lang: Lang,
    ) -> Result<(), CoreError> {
        let Some(last) = lines.last() else {
            return Ok(());
        };
        self.copilot_on()?;
        let mut stacks = self.stacks();
        let (_, live) = self.call_live(call_id)?.ok_or_else(not_found)?;
        if !live {
            return Ok(());
        }
        let now = self.deps.clock.now().0;
        let stack = self.live_stack(&mut stacks, call_id);
        if stack.pending_catch_up.is_some() {
            return Ok(());
        }
        let id = CardId::new(format!("card_{}", ulid::Ulid::generate()));
        let first: String = last.chars().take(TITLE_MAX).collect();
        let candidate = TickCandidate {
            kind: CardKind::CatchUp,
            agent,
            title: first,
            body: Some(lines.join(" ")),
            provenance: None,
            confidence: 1.0,
            lang,
            embedding: None,
            llm_run_id: None,
            raw_decision: None,
        };
        let tick = TickInfo {
            tick_id: format!("catch_up_{}", id.as_str()),
            solicited: true,
            trigger_at: TimestampMs(now),
            topic_moved: false,
        };
        // @cpt-begin:cpt-noter-flow-core-copilot-solicited:p1:inst-request-held
        let queued = !stack.held.is_empty();
        let state = if queued { "queued" } else { "streaming" };
        self.insert_card(call_id, &id, (&candidate, &[]), &tick, state, false, now)?;
        stack.pending_catch_up = Some(id.clone());
        if queued {
            stack.queue.push((id, None));
        } else if let Some(number) = self.place_card(call_id, stack, &id) {
            let card = CardView {
                number: Some(number),
                ..self.card_view(Some(stack), &id)?
            };
            self.send_card(call_id, CardEvent::Added { card });
        }
        // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-held
        self.finish_cards(call_id, stacks);
        Ok(())
    }
    // @cpt-end:cpt-noter-flow-core-copilot-solicited:p1:inst-request-placeholder

    /// The summary replaces the placeholder's lines in place: `Updated`, or just stored while
    /// the card still waits in the held queue. `None` when no placeholder is waiting.
    fn complete_catch_up(
        &self,
        call_id: &CallId,
        stack: &mut Stack,
        tick: &TickInfo,
        c: &TickCandidate,
        merged: &[AgentRef],
        now: i64,
    ) -> Result<Option<CardView>, CoreError> {
        let Some(id) = stack.pending_catch_up.take() else {
            return Ok(None);
        };
        let provenance = c
            .provenance
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(internal)?;
        self.update_card(
            "UPDATE cards SET agent_id = ?2, agent = ?3, title = ?4, body = ?5, provenance = ?6,
             merged_agents = ?7, llm_run_id = ?8, tick_id = ?9 WHERE id = ?1",
            vec![
                json!(id.as_str()),
                json!(c.agent.id.as_str()),
                json!(serde_json::to_string(&c.agent).map_err(internal)?),
                json!(c.title),
                json!(c.body),
                json!(provenance),
                json!(serde_json::to_string(merged).map_err(internal)?),
                json!(c.llm_run_id.as_ref().map(|r| r.as_str())),
                json!(tick.tick_id),
            ],
        )?;
        stack.recent.push(Recent {
            id: id.clone(),
            agent: c.agent.id.clone(),
            title: normalized(&c.title),
            embedding: c.embedding.clone(),
            at: now,
        });
        if stack.queue.iter().any(|(q, _)| *q == id) {
            return Ok(Some(self.card_view(Some(stack), &id)?));
        }
        if stack.number(&id).is_none() {
            return Ok(None);
        }
        self.update_card(
            "UPDATE cards SET state = 'shown' WHERE id = ?1",
            vec![json!(id.as_str())],
        )?;
        if self.stamp_shown(&id, now)? {
            stack.stamped.push((id.clone(), now));
        }
        stack.deadlines.insert(id.clone(), now + DISPLAY_MS);
        self.arm_card_timer(call_id, now + DISPLAY_MS);
        let full = self.card_view(Some(stack), &id)?;
        self.send_card(call_id, CardEvent::Updated { card: full.clone() });
        Ok(Some(full))
    }

    /// The solicited tick ended without a summary: the placeholder goes, as an expired card.
    pub(crate) fn abandon_catch_up(&self, call_id: &CallId) -> Result<(), CoreError> {
        let mut stacks = self.stacks();
        let Some(stack) = stacks.get_mut(call_id.as_str()) else {
            return Ok(());
        };
        let Some(id) = stack.pending_catch_up.take() else {
            return Ok(());
        };
        stack.queue.retain(|(q, _)| *q != id);
        self.expire_card(call_id, stack, &id, ExpiryReason::Timeout)?;
        self.finish_cards(call_id, stacks);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_card(
        &self,
        call_id: &CallId,
        id: &CardId,
        (c, merged): (&TickCandidate, &[AgentRef]),
        tick: &TickInfo,
        state: &'static str,
        late: bool,
        now: i64,
    ) -> Result<(), CoreError> {
        let provenance = c
            .provenance
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(internal)?;
        let values = vec![
            ("id", json!(id.as_str())),
            ("call_id", json!(call_id.as_str())),
            ("agent_id", json!(c.agent.id.as_str())),
            (
                "agent",
                json!(serde_json::to_string(&c.agent).map_err(internal)?),
            ),
            ("kind", json!(name(&c.kind))),
            ("title", json!(c.title)),
            ("body", json!(c.body)),
            ("provenance", json!(provenance)),
            (
                "merged_agents",
                json!(serde_json::to_string(merged).map_err(internal)?),
            ),
            ("state", json!(state)),
            ("solicited", json!(tick.solicited)),
            ("lang", json!(lang_code(&c.lang))),
            ("created_at", json!(now)),
            ("outcome", json!(late.then_some("dropped_late"))),
            (
                "llm_run_id",
                json!(c.llm_run_id.as_ref().map(|r| r.as_str())),
            ),
            ("tick_id", json!(tick.tick_id)),
        ];
        self.store().insert_batch(vec![noter_db::Insert {
            table: "cards",
            values,
        }])
    }

    /// A line the user said on the microphone: marks the shown questions and answers it repeats
    /// as used, once each. Other participants' speech never does. `threshold` is the share of
    /// the card's words the line must contain.
    // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-used
    pub fn mark_cards_used(
        &self,
        call_id: &CallId,
        channel: AudioChannel,
        text: &str,
        threshold: f32,
    ) -> Result<Vec<CardId>, CoreError> {
        if channel != AudioChannel::Mic {
            return Ok(vec![]);
        }
        self.copilot_on()?;
        let since = self.deps.clock.now().0 - USED_WINDOW_MS;
        let call = call_id.as_str().to_string();
        let candidates: Vec<(String, String)> = self.store().read(move |c| {
            let mut q = c.prepare(
                "SELECT id, title FROM cards WHERE call_id = ?1 AND used = 0
                 AND kind IN ('ask', 'answer') AND state IN ('shown', 'held', 'pinned')
                 AND COALESCE(shown_at, created_at) >= ?2",
            )?;
            let rows = q.query_map(params![call, since], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })?;
        let said: HashSet<String> = normalized(text)
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let mut marked = Vec::new();
        for (id, title) in candidates {
            let words: Vec<String> = normalized(&title)
                .split_whitespace()
                .map(str::to_string)
                .collect();
            let hits = words.iter().filter(|w| said.contains(*w)).count();
            if words.is_empty() || (hits as f32) / (words.len() as f32) < threshold {
                continue;
            }
            let changed = self.update_card(
                "UPDATE cards SET used = 1 WHERE id = ?1 AND used = 0",
                vec![json!(id)],
            )?;
            if changed == 1 {
                let id = CardId::new(id);
                let stacks = self.stacks();
                let view = self.card_view(stacks.get(call_id.as_str()), &id)?;
                self.send_card(call_id, CardEvent::Updated { card: view });
                marked.push(id);
            }
        }
        Ok(marked)
    }
    // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-used

    /// Shown cards grouped by kind, agent and call type with their outcomes: the data for the
    /// seven-day counts, last-20-call useful shares and the post-call last-10 rule, which
    /// Performance and post-call apply, not this module.
    // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-stats
    pub fn card_outcomes(&self, scope: OutcomeScope) -> Result<Vec<CardOutcomeRow>, CoreError> {
        let (filter, arg) = match scope {
            OutcomeScope::Since(t) => ("k.created_at >= ?1", t.0),
            OutcomeScope::LastCalls(n) => (
                "k.call_id IN (SELECT call_id FROM cards GROUP BY call_id
                               ORDER BY MAX(created_at) DESC LIMIT ?1)",
                i64::from(n),
            ),
        };
        let sql = format!(
            "SELECT k.kind, k.agent_id, COALESCE(c.call_type, ''), COUNT(*),
                    COALESCE(SUM(k.outcome = 'pinned'), 0), COALESCE(SUM(k.outcome = 'dismissed'), 0),
                    COALESCE(SUM(k.outcome = 'expired'), 0), COALESCE(SUM(k.used), 0), COALESCE(SUM(k.rating = 'up'), 0),
                    COALESCE(SUM(k.rating = 'down'), 0)
             FROM cards k JOIN calls c ON c.id = k.call_id
             WHERE k.state IN ('shown', 'held', 'pinned', 'dismissed', 'expired')
               AND COALESCE(k.outcome, '') != 'dropped_late' AND {filter}
             GROUP BY k.kind, k.agent_id, c.call_type ORDER BY k.agent_id, k.kind"
        );
        self.store().read(move |c| {
            let mut q = c.prepare(&sql)?;
            let rows = q.query_map([arg], |r| {
                Ok(CardOutcomeRow {
                    kind: r.get(0)?,
                    agent_id: r.get(1)?,
                    call_type: r.get(2)?,
                    shown: r.get(3)?,
                    pinned: r.get(4)?,
                    dismissed: r.get(5)?,
                    expired: r.get(6)?,
                    used: r.get(7)?,
                    rated_up: r.get(8)?,
                    rated_down: r.get(9)?,
                })
            })?;
            rows.collect()
        })
    }
    // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-stats

    /// Expires the visible unheld cards because the topic moved on; held and queued cards stay.
    /// Returns the expired cards.
    pub fn expire_topic_cards(&self, call_id: &CallId) -> Result<Vec<CardId>, CoreError> {
        self.copilot_on()?;
        let mut stacks = self.stacks();
        let Some(stack) = stacks.get_mut(call_id.as_str()) else {
            return Ok(vec![]);
        };
        let shown: Vec<CardId> = stack
            .visible()
            .filter(|c| !stack.held.contains(*c))
            .cloned()
            .collect();
        for id in &shown {
            self.expire_card(call_id, stack, id, ExpiryReason::TopicChanged)?;
        }
        self.finish_cards(call_id, stacks);
        Ok(shown)
    }

    /// Expires cards whose display time ran out and releases the queue; the display timers
    /// call this, and so may anything that moved the clock.
    pub fn expire_due(&self, call_id: &CallId) -> Result<(), CoreError> {
        let Some((started, _)) = self.call_live(call_id)? else {
            return Ok(());
        };
        let mut stacks = self.stacks();
        if let Some(stack) = stacks.get_mut(call_id.as_str()) {
            self.settle_stack(call_id, stack, started)?;
        }
        self.finish_cards(call_id, stacks);
        Ok(())
    }

    /// The visible cards in display order (newest first), for the tick packet.
    pub fn visible_cards(&self, call_id: &CallId) -> Result<Vec<CardView>, CoreError> {
        let stacks = self.stacks();
        let Some(stack) = stacks.get(call_id.as_str()) else {
            return Ok(vec![]);
        };
        let mut ids: Vec<(u64, CardId)> = stack
            .slots
            .iter()
            .flatten()
            .map(|(c, n)| (*n, c.clone()))
            .collect();
        ids.sort_by_key(|v| std::cmp::Reverse(v.0));
        ids.into_iter()
            .map(|(_, id)| self.card_view(Some(stack), &id))
            .collect()
    }

    /// Sets the hook told about each card's first shown time.
    pub fn on_card_shown(&self, hook: CardShownHook) {
        *lock(&self.cards.shown_hook) = Some(hook);
    }

    /// The call stopped or was discarded: its stack is dropped and its card streams end.
    // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-end
    pub(crate) fn cards_call_ended(&self, call_id: &CallId, reason: StreamEndReason) {
        self.stacks().remove(call_id.as_str());
        if let Some(hub) = self.cards.hub.get() {
            hub.end_stream(call_id.as_str(), reason);
        }
    }
    // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-end

    // ---------------------------------------------------------------- commands

    // @cpt-flow:cpt-noter-flow-core-copilot-subscribe:p1
    pub(crate) fn subscribe_cards(
        &self,
        ctx: &CommandCtx,
        args: CardsSubscribeArgs,
        channel: Sink<CardMsg>,
    ) -> Result<CardsSnapshot, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-call
        let call_id = &args.call_id;
        // Locks in order: the stack, then the hub, then the status (read inside the snapshot), so
        // neither a card event, a stop nor the loop's `Status` falls between snapshot and stream.
        let mut stacks = self.stacks();
        let (_, live) = self
            .call_live(call_id)?
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "no such call"))?;
        if !live || !self.app().features.copilot {
            // Nothing will stream: a flag-off or ended call shows its stored cards, if any.
            return self.cards_snapshot(call_id, None, self.current_status(call_id));
        }
        // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-call
        // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-snapshot
        let stack = &*self.live_stack(&mut stacks, call_id);
        let subscribed =
            self.subscribe(&self.card_hub(), call_id.as_str(), ctx, channel, || {
                self.cards_snapshot(call_id, Some(stack), self.current_status(call_id))
            })?;
        drop(stacks);
        // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-snapshot
        // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-return
        // @cpt-begin:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-stream
        Ok(CardsSnapshot {
            subscription_id: Some(subscribed.subscription_id),
            last_seq: subscribed.last_seq,
            ..subscribed.snapshot
        })
        // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-stream
        // @cpt-end:cpt-noter-flow-core-copilot-subscribe:p1:inst-subscribe-return
    }

    fn cards_snapshot(
        &self,
        call_id: &CallId,
        stack: Option<&Stack>,
        status: CopilotStatus,
    ) -> Result<CardsSnapshot, CoreError> {
        let id = call_id.as_str().to_string();
        let rows = self.store().read(move |c| {
            c.prepare(&format!(
                "SELECT {COLUMNS} FROM cards WHERE call_id = ?1 ORDER BY created_at DESC, id DESC"
            ))?
            .query_map([id], stored)?
            .collect::<noter_db::rusqlite::Result<Vec<_>>>()
        })?;
        let mut visible: Vec<(u64, CardView)> = vec![];
        let mut earlier = vec![];
        let mut pinned = vec![];
        for row in rows {
            let order = stack.and_then(|s| {
                s.slots
                    .iter()
                    .flatten()
                    .find(|(c, _)| *c == row.view.id)
                    .map(|(_, n)| *n)
            });
            if row.view.state == CardState::Pinned {
                if let Some(item) = row.item_id.as_deref().map(|i| self.item_view(i)) {
                    pinned.extend(item?);
                }
            }
            let queued = row.view.state == CardState::Queued;
            let dropped = row.outcome.as_deref() == Some("dropped_late");
            let view = self.view_of(stack, row.view);
            match order {
                Some(n) => visible.push((n, view)),
                None if !queued && !dropped => earlier.push(view),
                None => {}
            }
        }
        visible.sort_by_key(|v| std::cmp::Reverse(v.0));
        Ok(CardsSnapshot {
            subscription_id: None,
            call_id: call_id.clone(),
            visible: visible.into_iter().map(|(_, v)| v).collect(),
            earlier,
            pinned,
            status,
            last_seq: Seq(0),
        })
    }

    // @cpt-flow:cpt-noter-flow-core-copilot-card-actions:p1
    // @cpt-algo:cpt-noter-algo-core-copilot-stack:p1
    pub(crate) fn pin_card(
        &self,
        ctx: &CommandCtx,
        args: CardArgs,
    ) -> Result<CardMutation, CoreError> {
        self.copilot_on()?;
        let card = self.stored_card(&args.card_id)?;
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-serialise
        if card.view.state == CardState::Pinned {
            // Wanted state: a repeated pin creates no second item.
            return Ok(CardMutation {
                item: card
                    .item_id
                    .as_deref()
                    .map(|i| self.item_view(i))
                    .transpose()?
                    .flatten(),
                card: card.view,
                change_id: None,
            });
        }
        let mut stacks = self.stacks();
        // Read under the stack lock; a visible card leaves the stack, an Earlier card (expired,
        // dismissed or moved out by newer cards) stays in Earlier cards (DESIGN.md D27).
        let card = self.stored_card(&args.card_id)?;
        let call_id = card.view.call_id.clone();
        let stack = stacks.get_mut(call_id.as_str());
        let visible = stack
            .as_ref()
            .is_some_and(|s| s.number(&card.view.id).is_some());
        let earlier = matches!(
            card.view.state,
            CardState::Shown | CardState::Expired | CardState::Dismissed
        ) && card.outcome.as_deref() != Some("dropped_late");
        if !visible && !earlier {
            return Err(gone());
        }
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-serialise
        let result = self.pin_locked(ctx, stack, card, visible);
        self.finish_cards(&call_id, stacks);
        result
    }

    fn pin_locked(
        &self,
        ctx: &CommandCtx,
        mut stack: Option<&mut Stack>,
        card: Stored,
        visible: bool,
    ) -> Result<CardMutation, CoreError> {
        let prior = (!visible).then(|| (name(&card.view.state), card.outcome.clone()));
        let view = card.view;
        let call_id = view.call_id.clone();
        // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-pin
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-items
        // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-pin
        let item_id = format!("itm_{}", ulid::Ulid::generate());
        let columns: Vec<(&'static str, Value)> = vec![
            ("call_id", json!(call_id.as_str())),
            ("kind", json!(item_kind(view.kind))),
            ("text", json!(view.title)),
            ("lang", json!(lang_code(&view.lang))),
            ("status", json!("open")),
            ("review_state", json!("accepted")),
            ("created_by", json!("pin")),
            ("is_engineering", json!(0)),
        ];
        let span = match &view.provenance {
            Some(Provenance::ThisCall { span }) if span.call_id == call_id => Some(span.clone()),
            _ => None,
        };
        let (card_id, item) = (view.id.as_str().to_string(), item_id.clone());
        let meta = self.change_meta(ctx, "Pinned card".into(), "card_pin");
        let custom = self.store().write_with(meta, move |tx| {
            let logged = crate::items::insert_item(tx, item.clone(), columns, span)?;
            tx.execute(
                "UPDATE cards SET state = 'pinned', outcome = 'pinned', item_id = ?2 WHERE id = ?1",
                params![card_id, item],
            )
            .map_err(internal)?;
            Ok(((), vec![logged]))
        })?;
        let change_id = custom.change_ids.into_iter().next();
        // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-pin
        let now = self.deps.clock.now().0;
        if let Some(stack) = stack.as_deref_mut() {
            stack.free(&view.id);
            stack.last = Some((view.id.clone(), Undoable::Pin(prior), now));
        }
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-items
        // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-pin
        // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-pin-feedback
        // `Updated` first: it names the item, so the window can match the pin to its card;
        // a visible card then leaves the stack with `Removed`.
        let pinned = self.card_view(stack.as_deref(), &view.id)?;
        self.send_card(
            &call_id,
            CardEvent::Updated {
                card: pinned.clone(),
            },
        );
        if visible {
            self.send_card(
                &call_id,
                CardEvent::Removed {
                    card_id: view.id.clone(),
                    state: CardState::Pinned,
                },
            );
        }
        let item = self.item_view(&item_id)?;
        if let Some(item) = &item {
            self.items_published(std::slice::from_ref(item));
        }
        // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-pin-feedback
        if let Some(stack) = stack {
            self.after_hold_change(&call_id, stack)?;
        }
        // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-result
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-return
        // The write committed above, before any event: a reload cannot lose this pin, and a
        // repeated pin returns the pinned card (`inst-stack-serialise`).
        Ok(CardMutation {
            card: pinned,
            item,
            change_id,
        })
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-return
        // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-result
    }

    /// A card left the stack: if it was the last held one, queued cards may now show.
    fn after_hold_change(&self, call_id: &CallId, stack: &mut Stack) -> Result<(), CoreError> {
        let started = self.call_live(call_id)?.map_or(0, |(s, _)| s);
        self.settle_stack(call_id, stack, started)
    }

    pub(crate) fn dismiss_card(
        &self,
        ctx: &CommandCtx,
        args: CardArgs,
    ) -> Result<CardMutation, CoreError> {
        self.copilot_on()?;
        let mut stacks = self.stacks();
        let (stack, card) = self.visible_target(&mut stacks, &args.card_id)?;
        let call_id = card.view.call_id.clone();
        let result = self.dismiss_locked(ctx, stack, card.view);
        self.finish_cards(&call_id, stacks);
        result
    }

    // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-dismiss
    // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-dismiss
    fn dismiss_locked(
        &self,
        ctx: &CommandCtx,
        stack: &mut Stack,
        view: CardView,
    ) -> Result<CardMutation, CoreError> {
        if matches!(ctx.caller, noter_protocol::ipc::Caller::External { .. }) {
            self.external_card_change(
                ctx,
                &view,
                "card_dismiss",
                "Dismissed a card",
                vec![
                    ("state", json!("dismissed")),
                    ("outcome", json!("dismissed")),
                ],
            )?;
        } else {
            self.update_card(
                "UPDATE cards SET state = 'dismissed', outcome = 'dismissed' WHERE id = ?1",
                vec![json!(view.id.as_str())],
            )?;
        }
        stack.free(&view.id);
        stack.last = Some((view.id.clone(), Undoable::Dismiss, self.deps.clock.now().0));
        self.send_card(
            &view.call_id,
            CardEvent::Removed {
                card_id: view.id.clone(),
                state: CardState::Dismissed,
            },
        );
        self.after_hold_change(&view.call_id, stack)?;
        Ok(CardMutation {
            card: self.card_view(Some(stack), &view.id)?,
            item: None,
            change_id: None,
        })
    }
    // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-dismiss
    // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-dismiss

    /// A native card key: pin (or dismiss) the visible card with that number, resolved under
    /// the stack lock; with no such card, `KeyFeedback { no_card }` and nothing changes.
    pub fn card_key(
        &self,
        ctx: &CommandCtx,
        call_id: &CallId,
        key: u8,
        dismiss: bool,
    ) -> Result<Option<CardMutation>, CoreError> {
        self.copilot_on()?;
        // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-resolve-key
        let mut stacks = self.stacks();
        let target = stacks.get_mut(call_id.as_str()).and_then(|stack| {
            let index = usize::from(key).checked_sub(1)?;
            let id = stack.slots.get(index)?.as_ref()?.0.clone();
            Some((stack, id))
        });
        let Some((stack, id)) = target else {
            self.send_card(
                call_id,
                CardEvent::KeyFeedback {
                    key,
                    outcome: KeyOutcome::NoCard,
                    card_id: None,
                },
            );
            self.finish_cards(call_id, stacks);
            return Ok(None);
        };
        // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-resolve-key
        let card = self.stored_card(&id)?;
        let (mutation, outcome) = if dismiss {
            (
                self.dismiss_locked(ctx, stack, card.view),
                KeyOutcome::Dismissed,
            )
        } else {
            (
                self.pin_locked(ctx, Some(stack), card, true),
                KeyOutcome::Pinned,
            )
        };
        if mutation.is_ok() {
            self.send_card(
                call_id,
                CardEvent::KeyFeedback {
                    key,
                    outcome,
                    card_id: Some(id),
                },
            );
        }
        self.finish_cards(call_id, stacks);
        mutation.map(Some)
    }

    // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-unpin
    // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-unpin
    pub(crate) fn unpin_card(
        &self,
        ctx: &CommandCtx,
        args: CardArgs,
    ) -> Result<CardMutation, CoreError> {
        self.copilot_on()?;
        // Read under the stack lock: a second unpin racing the first sees it already done.
        let mut stacks = self.stacks();
        let card = self.stored_card(&args.card_id)?;
        let call_id = card.view.call_id.clone();
        if card.view.state != CardState::Pinned {
            // Wanted state: not pinned already.
            let view = self.view_of(stacks.get(call_id.as_str()), card.view);
            drop(stacks);
            return Ok(CardMutation {
                card: view,
                item: None,
                change_id: None,
            });
        }
        let id = card.view.id.as_str().to_string();
        let item = card.item_id.clone();
        let shown = ("shown".to_string(), None);
        let change_id = self.remove_pin(
            ctx,
            id,
            item.clone(),
            shown,
            false,
            ("Unpinned card", "card_unpin"),
        )?;
        if let Some(item) = item {
            self.item_removed(&call_id, item);
        }
        let stack = stacks.get_mut(call_id.as_str());
        let view = match stack {
            Some(stack) => {
                if stack
                    .last
                    .as_ref()
                    .is_some_and(|(c, _, _)| *c == args.card_id)
                {
                    stack.last = None;
                }
                self.restore_locked(stack, &args.card_id)?
            }
            None => self.card_view(None, &args.card_id)?,
        };
        self.finish_cards(&call_id, stacks);
        Ok(CardMutation {
            card: view,
            item: None,
            change_id,
        })
    }
    // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-unpin
    // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-unpin

    /// Removes a pin in one writer transaction: deletes its item with a change row (not
    /// undoable) and gives the card back `restore` (state, outcome). With `guard`, an item
    /// edited since the pin (its rev moved) is kept and the write refused (`edited_later`),
    /// checked inside the same transaction. An item already gone (undone in History) leaves
    /// only the card to restore.
    fn remove_pin(
        &self,
        ctx: &CommandCtx,
        card: String,
        item: Option<String>,
        restore: (String, Option<String>),
        guard: bool,
        (summary, reason): (&str, &str),
    ) -> Result<Option<ChangeId>, CoreError> {
        let sql = "UPDATE cards SET state = ?2, outcome = ?3, item_id = NULL WHERE id = ?1";
        let Some(item) = item.filter(|i| self.item_view(i).ok().flatten().is_some()) else {
            self.update_card(sql, vec![json!(card), json!(restore.0), json!(restore.1)])?;
            return Ok(None);
        };
        let mut meta = self.change_meta(ctx, summary.into(), reason);
        meta.undoable = false;
        let custom = self.store().write_with(meta, move |tx| {
            let rev: Option<i64> = tx
                .query_row("SELECT rev FROM items WHERE id = ?1", [&item], |r| r.get(0))
                .optional()
                .map_err(internal)?;
            if guard && rev.is_some_and(|r| r > 1) {
                return Err(CoreError::new(
                    ErrorCode::EditedLater,
                    "the pinned item was edited later",
                ));
            }
            tx.execute("DELETE FROM items WHERE id = ?1", [&item])
                .map_err(internal)?;
            tx.execute(sql, params![card, restore.0, restore.1])
                .map_err(internal)?;
            Ok((
                (),
                vec![Logged {
                    entity_type: "item",
                    entity_id: item,
                    field: None,
                    before: None,
                    after: None,
                    delta: None,
                }],
            ))
        })?;
        Ok(custom.change_ids.into_iter().next())
    }

    fn item_removed(&self, call_id: &CallId, item: String) {
        self.emit_entity_changed(&EntityChanged::Removed {
            kind: EntityKind::Item,
            id: item,
        });
        self.items_files([call_id.as_str().to_string()]);
    }

    /// A card shown again (unpin, undo): it takes a number with a fresh display time, or waits
    /// at the front of the queue while all three numbers are held.
    fn restore_locked(&self, stack: &mut Stack, id: &CardId) -> Result<CardView, CoreError> {
        let call_id = self.stored_card(id)?.view.call_id;
        if stack.held.is_empty() && self.stream_in(&call_id, stack, id, false)?.is_some() {
            return self.card_view(Some(stack), id);
        }
        self.update_card(
            "UPDATE cards SET state = 'queued' WHERE id = ?1",
            vec![json!(id.as_str())],
        )?;
        stack.queue.insert(0, (id.clone(), None));
        self.card_view(Some(stack), id)
    }

    // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-undo
    // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-undo
    pub(crate) fn undo_last_card(
        &self,
        ctx: &CommandCtx,
        args: CallIdArgs,
    ) -> Result<CardMutation, CoreError> {
        self.copilot_on()?;
        let call_id = args.call_id;
        let now = self.deps.clock.now().0;
        let mut stacks = self.stacks();
        let stack = stacks
            .get_mut(call_id.as_str())
            .filter(|s| s.last.is_some())
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "no card action to undo"))?;
        let Some((id, action, at)) = stack.last.clone() else {
            return Err(internal("no card action"));
        };
        if now - at > UNDO_MS {
            return Err(CoreError::new(
                ErrorCode::UndoExpired,
                "card actions can be undone for 30 seconds",
            ));
        }
        let card = id.as_str().to_string();
        let restore =
            "UPDATE cards SET state = 'shown', outcome = NULL, item_id = NULL WHERE id = ?1";
        match action {
            Undoable::Pin(prior) => {
                let item = self.stored_card(&id)?.item_id;
                let restore = prior.clone().unwrap_or(("shown".to_string(), None));
                self.remove_pin(
                    ctx,
                    card,
                    item.clone(),
                    restore,
                    true,
                    ("Undid card pin", "card_undo_last"),
                )?;
                if let Some(item) = item {
                    self.item_removed(&call_id, item);
                }
                if prior.is_some() {
                    // Pinned from Earlier cards: it goes back there, not to the stack.
                    stack.last = None;
                    let view = self.card_view(Some(stack), &id)?;
                    self.send_card(&call_id, CardEvent::Updated { card: view.clone() });
                    self.finish_cards(&call_id, stacks);
                    return Ok(CardMutation {
                        card: view,
                        item: None,
                        change_id: None,
                    });
                }
            }
            Undoable::Dismiss => {
                self.update_card(restore, vec![json!(card)])?;
            }
        }
        stack.last = None;
        let view = self.restore_locked(stack, &id)?;
        self.finish_cards(&call_id, stacks);
        Ok(CardMutation {
            card: view,
            item: None,
            change_id: None,
        })
    }
    // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-undo
    // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-undo

    // @cpt-begin:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-hold
    pub(crate) fn hold_card(&self, args: CardHeldArgs) -> Result<Ack, CoreError> {
        self.copilot_on()?;
        let now = self.deps.clock.now().0;
        let mut stacks = self.stacks();
        let (stack, card) = self.visible_target(&mut stacks, &args.card_id)?;
        let call_id = card.view.call_id.clone();
        let id = args.card_id.clone();
        let changed = if args.held {
            // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-hold
            let fresh = stack.held.insert(id.clone());
            if fresh {
                let left = stack.deadlines.remove(&id).map_or(DISPLAY_MS, |t| t - now);
                stack.remaining.insert(id.clone(), left);
            }
            // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-hold
            fresh
        } else {
            // @cpt-begin:cpt-noter-state-core-copilot-card:p1:inst-st-release
            let released = stack.held.remove(&id);
            if released {
                let left = stack.remaining.remove(&id).unwrap_or(DISPLAY_MS);
                stack.deadlines.insert(id.clone(), now + left);
                self.arm_card_timer(&call_id, now + left);
            }
            // @cpt-end:cpt-noter-state-core-copilot-card:p1:inst-st-release
            released
        };
        if changed {
            let view = self.view_of(Some(stack), card.view);
            self.send_card(&call_id, CardEvent::Updated { card: view });
            self.after_hold_change(&call_id, stack)?;
        }
        self.finish_cards(&call_id, stacks);
        Ok(Ack {})
    }
    // @cpt-end:cpt-noter-flow-core-copilot-card-actions:p1:inst-action-hold

    fn external_card_change(
        &self,
        ctx: &CommandCtx,
        card: &CardView,
        command: &str,
        summary: &str,
        values: Vec<(&'static str, Value)>,
    ) -> Result<(), CoreError> {
        let mut meta = self.change_meta(ctx, summary.into(), command);
        meta.undoable = false;
        let call = card.call_id.0.clone();
        let card = card.id.0.clone();
        self.store().write_with(meta, move |tx| {
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM cards WHERE id = ?1 AND call_id = ?2)",
                    [&card, &call],
                    |row| row.get(0),
                )
                .map_err(internal)?;
            if !exists {
                return Err(CoreError::new(ErrorCode::CardGone, "card is gone"));
            }
            let (_, _, mut change) = noter_db::apply_mutation(
                tx,
                &Mutation {
                    entity_type: "call",
                    table: "cards",
                    id: card,
                    base_rev: None,
                    bump_rev: false,
                    values,
                },
            )?;
            change.entity_id = call;
            Ok(((), vec![change]))
        })?;
        Ok(())
    }

    // @cpt-flow:cpt-noter-flow-core-copilot-feedback:p1
    pub(crate) fn rate_card(
        &self,
        ctx: &CommandCtx,
        args: CardRateArgs,
    ) -> Result<CardMutation, CoreError> {
        self.copilot_on()?;
        let card = self.stored_card(&args.card_id)?;
        // @cpt-begin:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-rate
        // @cpt-begin:cpt-noter-algo-core-copilot-stack:p1:inst-stack-feedback
        let rating = json!(args.rating.map(|r| name(&r)));
        if matches!(ctx.caller, noter_protocol::ipc::Caller::External { .. }) {
            self.external_card_change(
                ctx,
                &card.view,
                "card_rate",
                "Rated a card",
                vec![("rating", rating)],
            )?;
        } else {
            self.update_card(
                "UPDATE cards SET rating = ?2 WHERE id = ?1",
                vec![json!(args.card_id.as_str()), rating],
            )?;
        }
        // @cpt-end:cpt-noter-algo-core-copilot-stack:p1:inst-stack-feedback
        // @cpt-end:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-rate
        // @cpt-begin:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-return
        let stacks = self.stacks();
        let view = self.card_view(stacks.get(card.view.call_id.as_str()), &args.card_id)?;
        self.send_card(&view.call_id, CardEvent::Updated { card: view.clone() });
        drop(stacks);
        Ok(CardMutation {
            card: view,
            item: None,
            change_id: None,
        })
        // @cpt-end:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-return
    }

    // @cpt-begin:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-shown
    pub(crate) fn card_painted(&self, args: CardShownArgs) -> Result<Ack, CoreError> {
        self.copilot_on()?;
        if args.shown_at.0 <= 0 {
            return Err(invalid("shown_at", ValidationRule::OutOfRange));
        }
        let card = self.stored_card(&args.card_id)?;
        // Repeated reports and reloads keep the first paint, and the hook hears it once.
        if self.stamp_shown(&args.card_id, args.shown_at.0)? {
            let hook = lock(&self.cards.shown_hook).clone();
            if let Some(hook) = hook {
                hook(&card.view.call_id, &args.card_id, args.shown_at);
            }
        }
        Ok(Ack {})
    }

    /// Records the card's first shown time; false when it already had one.
    fn stamp_shown(&self, id: &CardId, at: i64) -> Result<bool, CoreError> {
        let changed = self.update_card(
            "UPDATE cards SET shown_at = ?2 WHERE id = ?1 AND shown_at IS NULL",
            vec![json!(id.as_str()), json!(at)],
        )?;
        Ok(changed == 1)
    }
    // @cpt-end:cpt-noter-flow-core-copilot-feedback:p1:inst-feedback-shown
}
