//! FEATURE cpt-noter-feature-core-copilot (card half): admission, the stack of three stable
//! numbers, card actions, feedback and the snapshot-then-stream contract, behind the flag.

#[path = "common/events.rs"]
mod common_events;

use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use common_events::Events;
use noter_core::{Admission, DropReason};
use noter_core::{Clock, Core, CoreDeps, TickCandidate, TickInfo};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi, NativeSurface, Sink};
use noter_protocol::model::*;
use noter_protocol::*;

const NOW: i64 = 1_792_137_600_000;
const STARTED: i64 = NOW - 600_000;
const CALL: &str = "call_live";

struct StepClock(AtomicI64);

impl Clock for StepClock {
    fn now(&self) -> TimestampMs {
        TimestampMs(self.0.load(Ordering::SeqCst))
    }
}

struct World {
    core: Arc<Core>,
    clock: Arc<StepClock>,
    _events: Arc<Events>,
    _dir: tempfile::TempDir,
}

impl World {
    fn advance(&self, ms: i64) {
        self.clock.0.fetch_add(ms, Ordering::SeqCst);
    }
    fn now(&self) -> i64 {
        self.clock.0.load(Ordering::SeqCst)
    }
    fn call(&self) -> CallId {
        CallId::new(CALL)
    }
    fn sql(&self, sql: &str) {
        exec(self._dir.path(), sql);
    }
    fn text(&self, sql: &str) -> Option<String> {
        noter_db::rusqlite::Connection::open(self._dir.path().join("noter.db"))
            .unwrap()
            .query_row(sql, [], |r| r.get(0))
            .ok()
    }
    fn tick(&self, solicited: bool, trigger_ago: i64) -> TickInfo {
        TickInfo {
            tick_id: "tick_1".into(),
            solicited,
            trigger_at: TimestampMs(self.now() - trigger_ago),
            topic_moved: false,
        }
    }
    fn admit(&self, candidates: Vec<TickCandidate>) -> Admission {
        self.core
            .admit_cards(&self.call(), &self.tick(true, 0), candidates)
            .expect("admitted")
    }
}

fn exec(dir: &Path, sql: &str) {
    noter_db::rusqlite::Connection::open(dir.join("noter.db"))
        .unwrap()
        .execute_batch(sql)
        .unwrap();
}

fn world(copilot: bool) -> World {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(StepClock(AtomicI64::new(NOW)));
    let events = Arc::new(Events::default());
    let mut deps = CoreDeps::new(clock.clone(), events.clone());
    deps.features.copilot = copilot;
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    // Spawned work (display timers) needs the core as an `Arc`.
    core.start_first_run();
    exec(
        dir.path(),
        &format!(
            "INSERT INTO calls (id, rev, started_at, title, call_type, status, mode_used)
             VALUES ('{CALL}', 1, {STARTED}, 'Live', 'planning', 'recording', 'cloud_redacted');
             INSERT INTO calls (id, rev, started_at, ended_at, title, call_type, status, mode_used)
             VALUES ('call_old', 1, {STARTED}, {NOW}, 'Old', 'planning', 'ready', 'cloud_redacted');"
        ),
    );
    World {
        core,
        clock,
        _events: events,
        _dir: dir,
    }
}

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::CallScreen,
        },
    }
}

fn native() -> CommandCtx {
    CommandCtx {
        caller: Caller::Native {
            surface: NativeSurface::Hotkey,
        },
    }
}

fn agent(id: &str) -> AgentRef {
    AgentRef {
        id: AgentId::new(id),
        name: id.into(),
        badge: "person".into(),
    }
}

fn span(t0: u32, t1: u32) -> Provenance {
    Provenance::ThisCall {
        span: TimeSpan {
            call_id: CallId::new(CALL),
            channel: None,
            t0_ms: OffsetMs(t0),
            t1_ms: OffsetMs(t1),
        },
    }
}

fn cand(agent_id: &str, title: &str) -> TickCandidate {
    TickCandidate {
        kind: CardKind::Ask,
        agent: agent(agent_id),
        title: title.into(),
        body: Some("Who owns the rollout?".into()),
        provenance: Some(span(1_000, 2_000)),
        confidence: 0.9,
        lang: Lang::En,
        embedding: None,
        llm_run_id: Some(LlmRunId::new("run_1")),
        raw_decision: None,
    }
}

type Stream = Arc<Mutex<Vec<CardEvent>>>;

async fn subscribe(w: &World) -> (CardsSnapshot, Stream) {
    let seen: Stream = Arc::default();
    let sink = seen.clone();
    let snapshot = w
        .core
        .cards_subscribe(
            &ctx(),
            CardsSubscribeArgs { call_id: w.call() },
            Sink::new(move |m: CardMsg| {
                sink.lock().unwrap().push(m.event);
                true
            }),
        )
        .await
        .expect("subscribed");
    (snapshot, seen)
}

fn take(seen: &Stream) -> Vec<CardEvent> {
    std::mem::take(&mut *seen.lock().unwrap())
}

fn numbers(cards: &[CardView]) -> Vec<(String, Option<u8>)> {
    cards.iter().map(|c| (c.title.clone(), c.number)).collect()
}

fn code<T: std::fmt::Debug>(r: Result<T, CoreError>) -> ErrorCode {
    r.expect_err("refused").code
}

#[tokio::test]
async fn flag_off_refuses_card_work_but_the_call_screen_still_subscribes() {
    let w = world(false);
    let (snapshot, _) = subscribe(&w).await;
    assert_eq!(snapshot.subscription_id, None);
    assert!(!snapshot.status.flag_on);
    assert!(snapshot.status.listening);
    let card = CardArgs {
        card_id: CardId::new("card_x"),
    };
    assert_eq!(
        code(w.core.card_pin(&ctx(), card.clone()).await),
        ErrorCode::FeatureDisabled
    );
    assert_eq!(
        code(w.core.admit_cards(&w.call(), &w.tick(true, 0), vec![])),
        ErrorCode::FeatureDisabled
    );
    let chip = ContextChipArgs {
        context_item_id: ContextItemId::new("ctx_1"),
        action: ContextChipAction::Pin,
    };
    assert_eq!(
        code(w.core.context_chip_set(&ctx(), chip.clone()).await),
        ErrorCode::FeatureDisabled
    );
    let on = world(true);
    assert_eq!(
        code(on.core.context_chip_set(&ctx(), chip).await),
        ErrorCode::FeatureDisabled
    );
}

#[tokio::test]
async fn unknown_call_and_card_are_not_found_and_an_ended_call_does_not_stream() {
    let w = world(true);
    let missing = w
        .core
        .cards_subscribe(
            &ctx(),
            CardsSubscribeArgs {
                call_id: CallId::new("call_none"),
            },
            Sink::new(|_| true),
        )
        .await;
    assert_eq!(code(missing), ErrorCode::NotFound);
    let ended = w
        .core
        .cards_subscribe(
            &ctx(),
            CardsSubscribeArgs {
                call_id: CallId::new("call_old"),
            },
            Sink::new(|_| true),
        )
        .await
        .unwrap();
    assert_eq!(ended.subscription_id, None);
    assert_eq!(
        code(
            w.core
                .admit_cards(&CallId::new("call_old"), &w.tick(true, 0), vec![])
        ),
        ErrorCode::NotRecording
    );
    let card = CardArgs {
        card_id: CardId::new("card_none"),
    };
    assert_eq!(
        code(w.core.card_pin(&ctx(), card.clone()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(w.core.card_dismiss(&ctx(), card.clone()).await),
        ErrorCode::NotFound
    );
    assert_eq!(
        code(w.core.card_unpin(&ctx(), card.clone()).await),
        ErrorCode::NotFound
    );
    let rate = CardRateArgs {
        card_id: card.card_id.clone(),
        rating: None,
    };
    assert_eq!(
        code(w.core.card_rate(&ctx(), rate).await),
        ErrorCode::NotFound
    );
    let undo = CallIdArgs { call_id: w.call() };
    assert_eq!(
        code(w.core.card_undo_last(&ctx(), undo).await),
        ErrorCode::NotFound
    );
}

#[tokio::test]
#[allow(non_snake_case)] // a double underscore ends the story ID (scripts/harness/e2e_coverage.py)
async fn cpt_noter_seq_call_screen_pin_card__native_pin_creates_one_accepted_item_with_unpin_and_undo(
) {
    let w = world(true);
    let (snapshot, seen) = subscribe(&w).await;
    assert!(snapshot.subscription_id.is_some());
    assert!(snapshot.visible.is_empty() && snapshot.status.listening);
    let admitted = w
        .admit(vec![cand("agt_pm", "Who owns the rollout?")])
        .admitted;
    let card = admitted[0].clone();
    assert_eq!((card.number, card.state), (Some(1), CardState::Shown));
    let events = take(&seen);
    let kinds: Vec<_> = events
        .iter()
        .map(|e| match e {
            CardEvent::Added { card } => format!("added {:?}", card.state),
            CardEvent::Updated { card } => format!("updated {:?}", card.state),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        kinds,
        ["added Streaming", "updated Shown"],
        "the first line streams before the body"
    );

    // A card key with no card: feedback only.
    assert!(w
        .core
        .card_key(&native(), &w.call(), 2, false)
        .unwrap()
        .is_none());
    assert!(matches!(
        take(&seen).as_slice(),
        [CardEvent::KeyFeedback {
            key: 2,
            outcome: KeyOutcome::NoCard,
            card_id: None
        }]
    ));

    // Pin card 1 from the native key: one accepted item, the stream confirms.
    let pinned = w
        .core
        .card_key(&native(), &w.call(), 1, false)
        .unwrap()
        .unwrap();
    let item = pinned.item.clone().expect("item");
    assert_eq!(pinned.card.state, CardState::Pinned);
    assert_eq!(pinned.card.number, None);
    assert_eq!(
        pinned.card.item_id,
        Some(item.id.clone()),
        "a pinned card names its item"
    );
    assert_eq!(
        (item.review, item.kind, item.spans.len()),
        (ReviewState::Accepted, ItemKind::OpenQuestion, 1)
    );
    assert!(pinned.change_id.is_some());
    assert_eq!(
        w.text(&format!(
            "SELECT created_by FROM items WHERE id = '{}'",
            item.id.as_str()
        )),
        Some("pin".into())
    );
    let events = take(&seen);
    assert!(
        matches!(&events[0], CardEvent::Updated { card }
            if card.state == CardState::Pinned && card.number.is_none()
                && card.item_id == Some(item.id.clone())),
        "Updated names the item first: {events:?}"
    );
    assert!(matches!(
        events[1],
        CardEvent::Removed {
            state: CardState::Pinned,
            ..
        }
    ));
    assert!(matches!(
        events[2],
        CardEvent::KeyFeedback {
            key: 1,
            outcome: KeyOutcome::Pinned,
            ..
        }
    ));

    // A repeated pin is the wanted state: no second item.
    let again = w
        .core
        .card_pin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(again.item.map(|i| i.id), Some(item.id.clone()));
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("1".into()));

    // Reload: snapshot shows the pin and the card in earlier cards.
    let (reloaded, _) = subscribe(&w).await;
    assert_eq!(reloaded.pinned.len(), 1);
    assert!(reloaded.visible.is_empty());
    assert_eq!(reloaded.earlier[0].state, CardState::Pinned);

    // Undo within 30 s: the item goes, the card is shown again.
    w.advance(10_000);
    let undone = w
        .core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    assert_eq!(
        (undone.card.state, undone.card.number),
        (CardState::Shown, Some(1))
    );
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("0".into()));

    // Pin from the panel, then Unpin.
    let pinned = w
        .core
        .card_pin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    assert!(pinned.item.is_some());
    let unpinned = w
        .core
        .card_unpin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (unpinned.card.state, unpinned.card.number),
        (CardState::Shown, Some(1))
    );
    assert!(unpinned.change_id.is_some());
    assert_eq!(unpinned.card.item_id, None);
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("0".into()));
    // History cannot replay the original pin once Unpin removed its item.
    let pin_change = pinned.change_id.clone().unwrap();
    for undo in [true, false] {
        let target = UndoTarget::Change {
            change_id: pin_change.clone(),
        };
        let replayed = if undo {
            w.core.change_undo(&ctx(), UndoArgs { target }).await
        } else {
            w.core.change_redo(&ctx(), RedoArgs { target }).await
        };
        assert!(replayed.is_err());
    }
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("0".into()));
    let unpin_again = w
        .core
        .card_unpin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(unpin_again.change_id, None);
    // Unpin cleared the undoable pin.
    assert_eq!(
        code(
            w.core
                .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
                .await
        ),
        ErrorCode::NotFound
    );

    // Dismiss with the key, then the dismissed card is gone for stack actions.
    let dismissed = w
        .core
        .card_key(&native(), &w.call(), 1, true)
        .unwrap()
        .unwrap();
    assert_eq!(dismissed.card.state, CardState::Dismissed);
    let hold = CardHeldArgs {
        card_id: card.id.clone(),
        held: true,
    };
    assert_eq!(
        code(w.core.card_set_held(&ctx(), hold).await),
        ErrorCode::CardGone
    );
}

#[tokio::test]
async fn pin_works_on_earlier_cards_and_undo_returns_them_to_earlier() {
    let w = world(true);
    let (_, seen) = subscribe(&w).await;
    let a = w.admit(vec![cand("agt_a", "Dismissed one")]).admitted[0].clone();
    let b = w.admit(vec![cand("agt_b", "Expired one")]).admitted[0].clone();
    let args = |c: &CardView| CardArgs {
        card_id: c.id.clone(),
    };
    w.core.card_dismiss(&ctx(), args(&a)).await.unwrap();
    w.core.expire_topic_cards(&w.call()).unwrap();
    take(&seen);
    // Pin the dismissed card from Earlier cards: one item, the card stays out of the stack.
    let pinned = w.core.card_pin(&ctx(), args(&a)).await.unwrap();
    assert_eq!(
        (pinned.card.state, pinned.card.number),
        (CardState::Pinned, None)
    );
    assert!(pinned.item.is_some());
    assert!(matches!(
        take(&seen).as_slice(),
        [CardEvent::Updated { card }] if card.state == CardState::Pinned
    ));
    // Undo puts it back to its earlier outcome, not on the stack.
    let undone = w
        .core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    assert_eq!(
        (undone.card.state, undone.card.number),
        (CardState::Dismissed, None)
    );
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("0".into()));
    assert!(w.core.visible_cards(&w.call()).unwrap().is_empty());
    // An expired card pins the same way.
    let pinned = w.core.card_pin(&ctx(), args(&b)).await.unwrap();
    assert_eq!(pinned.card.state, CardState::Pinned);
    let undone = w
        .core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    assert_eq!(undone.card.state, CardState::Expired);
    assert_eq!(
        w.text(&format!(
            "SELECT outcome FROM cards WHERE id = '{}'",
            b.id.as_str()
        )),
        Some("expired".into())
    );
}

#[tokio::test]
async fn a_history_redo_after_a_card_undo_never_makes_a_second_pinned_item() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_pm", "Owner?")]).admitted[0].clone();
    let pinned = w
        .core
        .card_pin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    let change = pinned.change_id.unwrap();
    w.core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    let redo = RedoArgs {
        target: UndoTarget::Change {
            change_id: change.clone(),
        },
    };
    // The card undo removed the item with its own change: History can neither redo nor undo
    // the original pin.
    assert!(w.core.change_redo(&ctx(), redo).await.is_err());
    let undo = UndoArgs {
        target: UndoTarget::Change {
            change_id: change.clone(),
        },
    };
    assert!(w.core.change_undo(&ctx(), undo).await.is_err());
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("0".into()));
    w.core
        .card_pin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        w.text("SELECT COUNT(*) || '' FROM items"),
        Some("1".into()),
        "the card's pin is the only item"
    );
}

#[tokio::test]
async fn undo_expires_after_30_seconds_and_respects_a_later_item_edit() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_pm", "First")]).admitted[0].clone();
    w.core
        .card_dismiss(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    w.advance(30_001);
    assert_eq!(
        code(
            w.core
                .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
                .await
        ),
        ErrorCode::UndoExpired
    );

    let card = w.admit(vec![cand("agt_pm", "Second")]).admitted[0].clone();
    w.core
        .card_dismiss(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    w.advance(30_000);
    let back = w
        .core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    assert_eq!(back.card.state, CardState::Shown);

    let pinned = w
        .core
        .card_pin(
            &ctx(),
            CardArgs {
                card_id: card.id.clone(),
            },
        )
        .await
        .unwrap();
    let item = pinned.item.unwrap();
    w.sql(&format!(
        "UPDATE items SET text = 'Edited', rev = rev + 1 WHERE id = '{}'",
        item.id.as_str()
    ));
    assert_eq!(
        code(
            w.core
                .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
                .await
        ),
        ErrorCode::EditedLater
    );
    assert_eq!(w.text("SELECT text FROM items"), Some("Edited".into()));
    assert_eq!(
        w.text(&format!(
            "SELECT state FROM cards WHERE id = '{}'",
            card.id.as_str()
        )),
        Some("pinned".into())
    );
}

#[tokio::test]
async fn admission_filters_confidence_shape_duplicates_and_ranks_cited_first() {
    let w = world(true);
    let mut low = cand("agt_a", "Low");
    low.confidence = 0.599;
    let mut edge = cand("agt_a", "Edge");
    edge.confidence = 0.6;
    let mut long = cand("agt_a", &"x".repeat(121));
    long.confidence = 0.9;
    let mut wordy = cand("agt_a", "Wordy");
    wordy.body = Some("One. Two. Three.".into());
    let mut odd = cand("agt_a", "Odd");
    odd.confidence = 1.5;
    let mut guess = cand("agt_b", "Guess");
    guess.provenance = None;
    let out = w.admit(vec![low, guess, edge, long, wordy, odd]);
    assert_eq!(
        out.dropped.iter().map(|d| d.1).collect::<Vec<_>>(),
        [
            DropReason::LowConfidence,
            DropReason::Malformed,
            DropReason::Malformed,
            DropReason::Malformed
        ]
    );
    // Cited before unverified, whatever the arrival order.
    assert_eq!(
        out.admitted
            .iter()
            .map(|c| c.title.as_str())
            .collect::<Vec<_>>(),
        ["Edge", "Guess"]
    );
    assert_eq!(out.admitted[1].provenance, None);

    // Same agent, same normalized title: duplicate. Another agent: merged into the visible card.
    let (_, seen) = subscribe(&w).await;
    let dup = w.admit(vec![cand("agt_a", "edge!")]);
    assert_eq!(
        dup.dropped,
        vec![(AgentId::new("agt_a"), DropReason::Duplicate)]
    );
    let merged = w.admit(vec![cand("agt_c", "EDGE"), cand("agt_c", "Edge.")]);
    assert_eq!(merged.merged.len(), 2);
    let events = take(&seen);
    assert_eq!(events.len(), 1, "one Merged for the new agent: {events:?}");
    assert!(
        matches!(&events[0], CardEvent::Merged { merged_agents, .. } if merged_agents.len() == 1)
    );

    // Within one tick: cross-agent near-duplicates merge by embedding above 0.85.
    let mut a = cand("agt_a", "Rollout owner");
    a.embedding = Some(vec![1.0, 0.0]);
    let mut b = cand("agt_b", "Who owns rollout");
    b.embedding = Some(vec![0.9, 0.3]);
    let mut c = cand("agt_c", "Unrelated");
    c.embedding = Some(vec![0.0, 1.0]);
    let mut d = cand("agt_a", "Rollout owner again");
    d.embedding = Some(vec![1.0, 0.01]);
    let out = w.admit(vec![a, b, c, d]);
    assert_eq!(out.admitted.len(), 2);
    assert_eq!(out.admitted[0].merged_agents, vec![agent("agt_b")]);
    assert_eq!(
        out.dropped,
        vec![(AgentId::new("agt_a"), DropReason::Duplicate)]
    );
}

// @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-filter
// @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-publish
// @cpt-begin:cpt-noter-algo-core-copilot-rank:p1:inst-rank-return
#[tokio::test]
async fn a_duplicate_is_rejected_for_ten_minutes_and_a_card_is_a_first_line_then_complete() {
    let w = world(true);
    let (_, seen) = subscribe(&w).await;
    let mut first = cand("agt_a", "Who owns rollout");
    first.body = Some("Dana.".into());
    let out = w.admit(vec![first]);
    // The first line goes out alone; body and provenance follow, never batched.
    match take(&seen).as_slice() {
        [CardEvent::Added { card: line }, CardEvent::Updated { card: full }] => {
            assert!(line.body.is_none() && line.provenance.is_none());
            assert!(full.body.is_some() && full.provenance.is_some());
        }
        other => panic!("expected Added then Updated: {other:?}"),
    }
    // The card rows carry the tick and the run that produced them.
    let id = out.admitted[0].id.as_str();
    let sql = |col: &str| format!("SELECT {col} FROM cards WHERE id = '{id}'");
    assert_eq!(w.text(&sql("tick_id")), Some("tick_1".into()));
    assert_eq!(w.text(&sql("llm_run_id")), Some("run_1".into()));
    w.advance(600_000);
    let same = w.admit(vec![cand("agt_a", "Who owns rollout")]);
    assert_eq!(same.dropped[0].1, DropReason::Duplicate, "at 10 minutes");
    w.advance(1);
    let later = w.admit(vec![cand("agt_a", "Who owns rollout")]);
    assert_eq!(later.admitted.len(), 1, "after 10 minutes");
}
// @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-return
// @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-publish
// @cpt-end:cpt-noter-algo-core-copilot-rank:p1:inst-rank-filter

#[tokio::test]
async fn unsolicited_cards_obey_the_45_second_rate_and_the_12_second_answer_window() {
    let w = world(true);
    let (_, seen) = subscribe(&w).await;
    let unsolicited = |ago| w.tick(false, ago);
    let first = w
        .core
        .admit_cards(
            &w.call(),
            &unsolicited(0),
            vec![cand("agt_a", "One"), cand("agt_b", "Two")],
        )
        .unwrap();
    assert_eq!(first.admitted.len(), 1);
    assert_eq!(
        first.dropped,
        vec![(AgentId::new("agt_b"), DropReason::RateLimited)]
    );
    w.advance(44_999);
    let early = w
        .core
        .admit_cards(&w.call(), &unsolicited(0), vec![cand("agt_b", "Three")])
        .unwrap();
    assert_eq!(early.dropped[0].1, DropReason::RateLimited);
    // Solicited cards neither wait for nor consume the limit.
    assert_eq!(w.admit(vec![cand("agt_b", "Asked")]).admitted.len(), 1);
    w.advance(1);
    let mut answer = cand("agt_b", "Answer on time");
    answer.kind = CardKind::Answer;
    let on_time = w
        .core
        .admit_cards(&w.call(), &unsolicited(12_000), vec![answer])
        .unwrap();
    assert_eq!(on_time.admitted.len(), 1);

    take(&seen);
    w.advance(45_000);
    let mut late = cand("agt_b", "Answer too late");
    late.kind = CardKind::Answer;
    let dropped = w
        .core
        .admit_cards(&w.call(), &unsolicited(12_001), vec![late.clone()])
        .unwrap();
    assert_eq!(dropped.dropped[0].1, DropReason::Late);
    assert!(matches!(
        take(&seen).as_slice(),
        [CardEvent::DroppedLate { trigger_at_ms, .. }] if trigger_at_ms.0 > 0
    ));
    assert_eq!(
        w.text("SELECT outcome FROM cards WHERE title = 'Answer too late'"),
        Some("dropped_late".into())
    );
    // A solicited answer is never dropped for lateness.
    late.title = "Asked late".into();
    let kept = w
        .core
        .admit_cards(&w.call(), &w.tick(true, 60_000), vec![late])
        .unwrap();
    assert_eq!(kept.admitted.len(), 1);
    let (snapshot, _) = subscribe(&w).await;
    assert!(snapshot
        .earlier
        .iter()
        .all(|c| c.title != "Answer too late"));
}

#[tokio::test]
async fn a_late_context_card_shows_the_raw_past_decision_and_an_on_time_one_keeps_its_phrasing() {
    let w = world(true);
    let context = |title: &str| {
        let mut c = cand("agt_a", title);
        c.kind = CardKind::Context;
        c.raw_decision = Some("We decided to ship on Friday".into());
        c
    };
    let on_time = w
        .core
        .admit_cards(
            &w.call(),
            &w.tick(false, 12_000),
            vec![context("Phrased well")],
        )
        .unwrap();
    assert_eq!(on_time.admitted[0].title, "Phrased well");
    w.advance(45_000);
    let late = w
        .core
        .admit_cards(
            &w.call(),
            &w.tick(false, 12_001),
            vec![context("Phrased late")],
        )
        .unwrap();
    assert_eq!(
        late.admitted.len(),
        1,
        "a Context card is never dropped for lateness"
    );
    assert_eq!(late.admitted[0].title, "We decided to ship on Friday");
    assert_eq!(late.admitted[0].body, None);
}

#[tokio::test]
async fn an_unsolicited_ask_whose_topic_moved_is_skipped_and_a_solicited_one_is_not() {
    let w = world(true);
    let mut moved = w.tick(false, 0);
    moved.topic_moved = true;
    let skipped = w
        .core
        .admit_cards(&w.call(), &moved, vec![cand("agt_a", "Obsolete question")])
        .unwrap();
    assert!(skipped.admitted.is_empty());
    assert_eq!(
        skipped.dropped,
        vec![(AgentId::new("agt_a"), DropReason::TopicMoved)]
    );
    assert_eq!(
        w.text("SELECT title FROM cards WHERE title = 'Obsolete question'"),
        None,
        "a skipped Ask leaves no card behind"
    );
    let mut asked = w.tick(true, 0);
    asked.topic_moved = true;
    let kept = w
        .core
        .admit_cards(&w.call(), &asked, vec![cand("agt_a", "Asked anyway")])
        .unwrap();
    assert_eq!(kept.admitted.len(), 1);
}

#[tokio::test]
async fn three_stable_numbers_hold_queue_release_and_expiry() {
    let w = world(true);
    let shown: Arc<Mutex<Vec<(CardId, i64)>>> = Arc::default();
    let hook = shown.clone();
    w.core.on_card_shown(Arc::new(move |_, card, at| {
        hook.lock().unwrap().push((card.clone(), at.0));
    }));
    for title in ["A", "B", "C"] {
        w.admit(vec![cand("agt_a", title)]);
        w.advance(1_000);
    }
    let visible = w.core.visible_cards(&w.call()).unwrap();
    assert_eq!(
        numbers(&visible),
        [
            ("C".into(), Some(3)),
            ("B".into(), Some(2)),
            ("A".into(), Some(1))
        ]
    );
    // Dismiss B: its number is free; the next card takes it, nobody is renumbered.
    let b = visible[1].id.clone();
    w.core
        .card_dismiss(&ctx(), CardArgs { card_id: b })
        .await
        .unwrap();
    w.admit(vec![cand("agt_a", "D")]);
    let visible = w.core.visible_cards(&w.call()).unwrap();
    assert_eq!(
        numbers(&visible),
        [
            ("D".into(), Some(2)),
            ("C".into(), Some(3)),
            ("A".into(), Some(1))
        ]
    );
    // Full: the oldest unheld card (A) moves to earlier with its state, E reuses number 1.
    let (_, seen) = subscribe(&w).await;
    w.admit(vec![cand("agt_a", "E")]);
    assert!(matches!(
        take(&seen)[0],
        CardEvent::Removed {
            state: CardState::Shown,
            ..
        }
    ));
    let visible = w.core.visible_cards(&w.call()).unwrap();
    assert_eq!(visible[0].number, Some(1));

    // Hold C: it never expires and new cards queue.
    let c = visible.iter().find(|v| v.title == "C").unwrap().id.clone();
    let held = CardHeldArgs {
        card_id: c.clone(),
        held: true,
    };
    w.core.card_set_held(&ctx(), held.clone()).await.unwrap();
    w.core.card_set_held(&ctx(), held).await.unwrap();
    let queued = w.admit(vec![cand("agt_a", "F")]).admitted[0].clone();
    assert_eq!((queued.state, queued.number), (CardState::Queued, None));
    let held_view = w.core.visible_cards(&w.call()).unwrap();
    let c_view = held_view.iter().find(|v| v.id == c).unwrap();
    assert_eq!((c_view.state, c_view.expires_at), (CardState::Held, None));
    assert_eq!(
        w.core.expire_topic_cards(&w.call()).unwrap().len(),
        2,
        "D and E expire, C is held"
    );
    w.advance(91_000);
    w.core.expire_due(&w.call()).unwrap();
    assert!(w
        .core
        .visible_cards(&w.call())
        .unwrap()
        .iter()
        .any(|v| v.id == c));

    // Release: C's remaining time is still there; F streams in, stamped by the core.
    let release = CardHeldArgs {
        card_id: c.clone(),
        held: false,
    };
    w.core.card_set_held(&ctx(), release).await.unwrap();
    let visible = w.core.visible_cards(&w.call()).unwrap();
    assert_eq!(visible[0].title, "F");
    assert_eq!(
        shown.lock().unwrap().clone(),
        vec![(queued.id.clone(), w.now())]
    );
    w.advance(90_000);
    w.core.expire_due(&w.call()).unwrap();
    assert!(w.core.visible_cards(&w.call()).unwrap().is_empty());
    assert_eq!(
        w.text(&format!(
            "SELECT expiry_reason FROM cards WHERE id = '{}'",
            c.as_str()
        )),
        Some("timeout".into())
    );
    assert_eq!(
        code(
            w.core
                .card_set_held(
                    &ctx(),
                    CardHeldArgs {
                        card_id: c,
                        held: true
                    }
                )
                .await
        ),
        ErrorCode::CardGone
    );
}

#[tokio::test]
async fn a_card_restored_while_held_waits_and_is_never_dropped_late_or_counted_twice() {
    let w = world(true);
    let heard: Arc<Mutex<Vec<CardId>>> = Arc::default();
    let hook = heard.clone();
    w.core.on_card_shown(Arc::new(move |_, card, _| {
        hook.lock().unwrap().push(card.clone());
    }));
    let unsolicited = w.tick(false, 0);
    let mut answer = cand("agt_a", "Answer");
    answer.kind = CardKind::Answer;
    let a = w
        .core
        .admit_cards(&w.call(), &unsolicited, vec![answer])
        .unwrap()
        .admitted[0]
        .clone();
    let held = w.admit(vec![cand("agt_b", "Held")]).admitted[0].clone();
    let painted = CardShownArgs {
        card_id: a.id.clone(),
        shown_at: TimestampMs(NOW + 1),
    };
    w.core.card_shown(&ctx(), painted.clone()).await.unwrap();
    w.core.card_shown(&ctx(), painted).await.unwrap();
    w.core
        .card_dismiss(
            &ctx(),
            CardArgs {
                card_id: a.id.clone(),
            },
        )
        .await
        .unwrap();
    let hold = |on| CardHeldArgs {
        card_id: held.id.clone(),
        held: on,
    };
    w.core.card_set_held(&ctx(), hold(true)).await.unwrap();
    // Undo while the other card is held: the answer waits in the queue.
    let back = w
        .core
        .card_undo_last(&ctx(), CallIdArgs { call_id: w.call() })
        .await
        .unwrap();
    assert_eq!(
        (back.card.state, back.card.number),
        (CardState::Queued, None)
    );
    w.advance(20_000);
    w.core.card_set_held(&ctx(), hold(false)).await.unwrap();
    let visible = w.core.visible_cards(&w.call()).unwrap();
    assert!(
        visible.iter().any(|c| c.id == a.id),
        "shown before, so never dropped late"
    );
    assert_eq!(
        heard.lock().unwrap().clone(),
        vec![a.id],
        "one shown time per card"
    );
}

#[tokio::test]
async fn a_late_queued_answer_is_dropped_on_release() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_a", "Held")]).admitted[0].clone();
    let held = CardHeldArgs {
        card_id: card.id.clone(),
        held: true,
    };
    w.core.card_set_held(&ctx(), held).await.unwrap();
    let mut answer = cand("agt_b", "Waiting answer");
    answer.kind = CardKind::Answer;
    let queued = w
        .core
        .admit_cards(&w.call(), &w.tick(false, 0), vec![answer])
        .unwrap();
    assert_eq!(queued.admitted[0].state, CardState::Queued);
    w.advance(13_000);
    // Pinning the held card ends the hold: the queue is rechecked.
    w.core
        .card_pin(&ctx(), CardArgs { card_id: card.id })
        .await
        .unwrap();
    assert!(w.core.visible_cards(&w.call()).unwrap().is_empty());
    assert_eq!(
        w.text("SELECT outcome FROM cards WHERE title = 'Waiting answer'"),
        Some("dropped_late".into())
    );
}

#[tokio::test]
async fn a_queued_context_card_that_waits_past_12_seconds_shows_the_raw_decision_on_release() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_a", "Held")]).admitted[0].clone();
    let held = CardHeldArgs {
        card_id: card.id.clone(),
        held: true,
    };
    w.core.card_set_held(&ctx(), held).await.unwrap();
    let mut context = cand("agt_b", "Phrased while waiting");
    context.kind = CardKind::Context;
    context.raw_decision = Some("We decided to ship on Friday".into());
    let queued = w
        .core
        .admit_cards(&w.call(), &w.tick(false, 0), vec![context])
        .unwrap();
    assert_eq!(queued.admitted[0].state, CardState::Queued);
    w.advance(13_000);
    w.core
        .card_pin(&ctx(), CardArgs { card_id: card.id })
        .await
        .unwrap();
    let shown = w.core.visible_cards(&w.call()).unwrap();
    assert_eq!(shown[0].title, "We decided to ship on Friday");
}

#[tokio::test]
async fn feedback_keeps_the_first_paint_and_ratings() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_a", "Rated")]).admitted[0].clone();
    let painted = |at| CardShownArgs {
        card_id: card.id.clone(),
        shown_at: TimestampMs(at),
    };
    assert_eq!(
        code(w.core.card_shown(&ctx(), painted(0)).await),
        ErrorCode::InvalidInput
    );
    w.core.card_shown(&ctx(), painted(NOW + 5)).await.unwrap();
    w.core.card_shown(&ctx(), painted(NOW + 9)).await.unwrap();
    assert_eq!(
        w.text("SELECT shown_at || '' FROM cards"),
        Some((NOW + 5).to_string())
    );
    let rate = |rating| CardRateArgs {
        card_id: card.id.clone(),
        rating,
    };
    let up = w
        .core
        .card_rate(&ctx(), rate(Some(Rating::Up)))
        .await
        .unwrap();
    assert_eq!(up.card.rating, Some(Rating::Up));
    let cleared = w.core.card_rate(&ctx(), rate(None)).await.unwrap();
    assert_eq!(cleared.card.rating, None);
    assert_eq!(
        code(
            w.core
                .card_shown(
                    &ctx(),
                    CardShownArgs {
                        card_id: CardId::new("card_x"),
                        shown_at: TimestampMs(1)
                    }
                )
                .await
        ),
        ErrorCode::NotFound
    );
}

#[tokio::test]
async fn the_snapshot_status_is_the_idle_one_and_a_stopped_call_ends_its_streams() {
    let w = world(true);
    let (snapshot, seen) = subscribe(&w).await;
    assert!(snapshot.status.flag_on && snapshot.status.listening);
    assert!(
        snapshot.status.card_keys.modifiers.command,
        "the default card-key modifiers"
    );
    assert_eq!(snapshot.status.call_id, Some(w.call()));
    w.admit(vec![cand("agt_a", "Before stop")]);
    take(&seen);
    noter_core::testing::capture_event(
        &w.core,
        noter_core::CaptureEvent::Stopped {
            call_id: w.call(),
            reason: StreamEndReason::Discarded,
        },
    );
    assert!(matches!(
        take(&seen).last(),
        Some(CardEvent::Ended {
            reason: StreamEndReason::Discarded
        })
    ));
    assert!(w.core.visible_cards(&w.call()).unwrap().is_empty());
}

#[tokio::test]
async fn a_mic_line_repeating_a_shown_card_marks_it_used_once_and_only_within_two_minutes() {
    let w = world(true);
    let shown = w
        .admit(vec![cand("agt_a", "Who owns the rollout plan")])
        .admitted[0]
        .id
        .clone();
    let (_, seen) = subscribe(&w).await;
    let used = |w: &World| w.core.visible_cards(&w.call()).unwrap()[0].used;
    let said = |w: &World, channel, text: &str, threshold| {
        w.core
            .mark_cards_used(&w.call(), channel, text, threshold)
            .unwrap()
    };
    // Another participant saying it (the system channel) is not the user using the card.
    assert!(said(&w, AudioChannel::Sys, "who owns the rollout plan", 0.6).is_empty());
    assert!(!used(&w));
    // Three of the card's five words are 0.6: at the default, under 0.7 (both sides).
    assert!(said(&w, AudioChannel::Mic, "so who owns plan", 0.7).is_empty());
    assert!(!used(&w));
    assert_eq!(
        said(&w, AudioChannel::Mic, "so who owns plan", 0.6),
        vec![shown.clone()]
    );
    assert!(used(&w));
    assert!(matches!(
        take(&seen).last(),
        Some(CardEvent::Updated { card }) if card.used
    ));
    // Once: a second match changes nothing and publishes nothing.
    assert!(said(&w, AudioChannel::Mic, "who owns the rollout plan", 0.6).is_empty());
    assert!(take(&seen).is_empty());
    // A card shown more than two minutes ago is no longer matched.
    let late = w
        .admit(vec![cand("agt_b", "Does QA sign off the beta")])
        .admitted[0]
        .id
        .clone();
    w.advance(121_000);
    assert!(said(&w, AudioChannel::Mic, "does qa sign off the beta", 0.6).is_empty());
    let all = w
        .core
        .card_outcomes(noter_core::OutcomeScope::Since(TimestampMs(0)))
        .unwrap();
    assert_eq!(all.iter().map(|r| r.used).sum::<u32>(), 1, "{late:?}");
}

#[tokio::test]
async fn outcomes_are_counted_by_card_kind_agent_and_call_type_for_a_window_or_the_last_calls() {
    let w = world(true);
    let a = w.admit(vec![cand("agt_a", "Pinned one")]).admitted[0]
        .id
        .clone();
    let b = w.admit(vec![cand("agt_a", "Dismissed one")]).admitted[0]
        .id
        .clone();
    w.admit(vec![cand("agt_b", "Other agent card")]);
    w.core
        .card_pin(&ctx(), CardArgs { card_id: a })
        .await
        .unwrap();
    w.core
        .card_dismiss(&ctx(), CardArgs { card_id: b })
        .await
        .unwrap();
    let since = noter_core::OutcomeScope::Since(TimestampMs(NOW - 1));
    let rows = w.core.card_outcomes(since).unwrap();
    let row = |agent: &str| rows.iter().find(|r| r.agent_id == agent).unwrap().clone();
    assert_eq!(
        (
            row("agt_a").shown,
            row("agt_a").pinned,
            row("agt_a").dismissed
        ),
        (2, 1, 1)
    );
    assert_eq!((row("agt_b").shown, row("agt_b").pinned), (1, 0));
    assert_eq!(
        (row("agt_a").kind.as_str(), row("agt_a").call_type.as_str()),
        ("ask", "planning")
    );
    // Outside the window nothing counts; the last calls reach back to the same cards.
    let later = noter_core::OutcomeScope::Since(TimestampMs(NOW + 1));
    assert!(w.core.card_outcomes(later).unwrap().is_empty());
    let last = w
        .core
        .card_outcomes(noter_core::OutcomeScope::LastCalls(20))
        .unwrap();
    assert_eq!(last, rows);
}

// AC "Reload restores cards, earlier outcomes and accepted pins without duplication": a WebView
// reload is a new subscribe; every one answers with the same stack and the pin is still one item.
#[tokio::test]
async fn a_webview_reload_restores_cards_outcomes_and_pins_without_duplicating_any() {
    let w = world(true);
    let a = w.admit(vec![cand("agt_a", "Pinned one")]).admitted[0]
        .id
        .clone();
    let b = w.admit(vec![cand("agt_b", "Dismissed one")]).admitted[0]
        .id
        .clone();
    w.admit(vec![cand("agt_c", "Still visible")]);
    w.core
        .card_pin(&ctx(), CardArgs { card_id: a.clone() })
        .await
        .unwrap();
    w.core
        .card_dismiss(&ctx(), CardArgs { card_id: b.clone() })
        .await
        .unwrap();
    let rate = CardRateArgs {
        card_id: a.clone(),
        rating: Some(Rating::Up),
    };
    w.core.card_rate(&ctx(), rate).await.unwrap();
    let shape = |s: &CardsSnapshot| {
        let ids = |v: &[CardView]| v.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        (
            ids(&s.visible),
            ids(&s.earlier),
            s.pinned.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
        )
    };
    let (first, _) = subscribe(&w).await;
    let (second, _) = subscribe(&w).await;
    assert_eq!(
        shape(&first),
        shape(&second),
        "a reload shows the same stack"
    );
    assert_eq!(first.visible.len(), 1);
    assert_eq!(first.pinned.len(), 1, "one accepted pin");
    assert_eq!(
        first.earlier.len(),
        2,
        "the pinned and the dismissed card are earlier"
    );
    let rated = second.earlier.iter().find(|c| c.id == a).unwrap();
    assert_eq!(rated.rating, Some(Rating::Up), "ratings survive");
    assert_eq!(w.text("SELECT COUNT(*) || '' FROM items"), Some("1".into()));
    let rows = w
        .core
        .card_outcomes(noter_core::OutcomeScope::Since(TimestampMs(NOW - 1)))
        .unwrap();
    assert_eq!(
        rows.iter().map(|r| r.shown).sum::<u32>(),
        3,
        "earlier outcomes still count"
    );
}

// AC "confidence 0.6 boundary": a candidate at 0.6 is admitted, just under it is dropped.
#[tokio::test]
async fn a_card_at_confidence_0_6_is_admitted_and_one_just_under_it_is_dropped() {
    let w = world(true);
    let mut under = cand("agt_a", "Under");
    under.confidence = 0.599;
    let mut at = cand("agt_b", "At");
    at.confidence = 0.6;
    let out = w.admit(vec![under, at]);
    assert_eq!(
        out.dropped.iter().map(|d| d.1).collect::<Vec<_>>(),
        [DropReason::LowConfidence]
    );
    assert_eq!(
        out.admitted
            .iter()
            .map(|c| c.title.as_str())
            .collect::<Vec<_>>(),
        ["At"]
    );
}

// AC "lag termination": a window that stops acknowledging the card stream is ended as lagged.
#[tokio::test]
async fn a_card_stream_that_is_never_acknowledged_ends_lagged() {
    let w = world(true);
    let card = w.admit(vec![cand("agt_a", "Rated")]).admitted[0].id.clone();
    let (_, seen) = subscribe(&w).await;
    for n in 0..noter_core::LAG_LIMIT {
        let rating = if n % 2 == 0 { Some(Rating::Up) } else { None };
        let rate = CardRateArgs {
            card_id: card.clone(),
            rating,
        };
        w.core.card_rate(&ctx(), rate).await.unwrap();
    }
    let ended = take(&seen).into_iter().find_map(|e| match e {
        CardEvent::Ended { reason } => Some(reason),
        _ => None,
    });
    assert_eq!(ended, Some(StreamEndReason::Lagged));
}
