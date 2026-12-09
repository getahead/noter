//! FEATURE cpt-noter-feature-core-copilot, the loop half: signals start one tick at a time,
//! the council runs through the router (scripted runtime, TL-13) and its candidates go to the
//! card half; Catch-up and Ask, mute, agent mute, budget and the whole `copilot:status`. Time is
//! tokio's, paused (TL-4).
// @cpt-dod:cpt-noter-dod-core-copilot-validation:p1

#[path = "common/events.rs"]
mod events;
#[path = "common/test_support.rs"]
mod test_support;

use std::sync::Arc;
use std::time::Duration;

use events::Events;
use noter_core::{
    testing, Adapters, Core, CoreDeps, MemorySecrets, Scripted, ScriptedAccountCli, Secret,
    SecretStore, ShortcutRegistrar, ShortcutTaken, ToolScript,
};
use noter_engine_client::scripted::{Script, ScriptedEngine};
use noter_protocol::engine::{EngineCommand, EngineEvent, EngineSegment, EngineSegmentState};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi, NativeSurface};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};
use test_support::FixedClock;

const NOW: i64 = 1_793_404_800_000;
/// Built-in agents as (id, paused): a paused one runs on an account that is signed out.
const PM: (&str, bool) = ("agt_pm", false);
const ARCH: (&str, bool) = ("agt_architect", false);

/// The global shortcuts macOS holds for Noter; "Ctrl+Alt+Super+2" belongs to another app.
#[derive(Default)]
struct Keys(std::sync::Mutex<Vec<String>>);

impl ShortcutRegistrar for Keys {
    fn register(&self, chord: &str) -> Result<(), ShortcutTaken> {
        if chord == "Ctrl+Alt+Super+2" {
            return Err(ShortcutTaken {
                owner: Some("Other app".into()),
            });
        }
        self.0.lock().unwrap().push(chord.into());
        Ok(())
    }

    fn unregister(&self, chord: &str) {
        self.0.lock().unwrap().retain(|c| c != chord);
    }
}

struct Rig {
    keys: Arc<Keys>,
    core: Arc<Core>,
    /// What the council's agents run on: the API key when one is stored, else the account.
    runtime: RuntimeChoice,
    engine: ScriptedEngine,
    llm: Scripted,
    cli: ScriptedAccountCli,
    events: Arc<Events>,
    _dir: tempfile::TempDir,
}

fn rig(script: &str) -> Rig {
    rig_with(script, true)
}

/// `key`: an Anthropic API key is stored (runs are measured in dollars); without one the
/// router takes the own Claude account.
fn rig_with(script: &str, key: bool) -> Rig {
    rig_with_engine(script, key, ScriptedEngine::new())
}

fn rig_with_engine(script: &str, key: bool, engine: ScriptedEngine) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    if key {
        secrets
            .set("anthropic", &Secret::new("test-api-key".into()))
            .unwrap();
    }
    let llm = Scripted::parse(script).unwrap();
    let events = Arc::new(Events::default());
    let cli = ScriptedAccountCli::new();
    let keys = Arc::new(Keys::default());
    let deps = CoreDeps {
        shortcuts: keys.clone(),
        engine: Arc::new(engine.clone()),
        llm: Adapters::scripted(&llm),
        secrets,
        account_cli: Arc::new(cli.clone()),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), events.clone())
    };
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    let runtime = if key {
        RuntimeChoice::ClaudeApiKey
    } else {
        RuntimeChoice::ClaudeAccount
    };
    Rig {
        keys,
        core,
        runtime,
        engine,
        llm,
        cli,
        events,
        _dir: dir,
    }
}

fn call_id() -> CallId {
    CallId::new("call_live")
}

fn planning() -> CallTypeId {
    CallTypeId("planning".into())
}

fn main_window() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

/// The live call's row, classified as Planning before capture starts.
fn planning_call(core: &Core) {
    let meta = noter_db::ChangeMeta {
        actor: Actor::You,
        summary: "call".into(),
        reason: "test".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: true,
        surface: None,
    };
    let row = noter_db::Mutation {
        entity_type: "call",
        table: "calls",
        id: "call_live".into(),
        base_rev: None,
        bump_rev: true,
        values: vec![
            ("started_at", json!(NOW)),
            ("title", json!("Planning")),
            ("call_type", json!("planning")),
            ("status", json!("recording")),
            ("mode_used", json!("cloud_redacted")),
        ],
    };
    core.store().write(row, meta).unwrap();
}

fn call_screen() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::CallScreen,
        },
    }
}

fn menu_bar() -> CommandCtx {
    CommandCtx {
        caller: Caller::Native {
            surface: NativeSurface::MenuBar,
        },
    }
}

async fn settle(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

impl Rig {
    async fn capture(&self, phase: CapturePhase, sensitive: bool) {
        let mut c = self
            .core
            .app_snapshot(&call_screen(), NoArgs {})
            .await
            .unwrap()
            .capture;
        c.phase = phase;
        c.call_id = Some(call_id());
        c.started_at = Some(TimestampMs(NOW));
        c.sensitive = sensitive;
        testing::seed_capture(&self.core, c).await.unwrap();
    }

    /// The registry: only `agents`, assigned to Planning calls, with Planning's live mode.
    async fn council(&self, mode: CouncilMode, agents: &[(&str, bool)]) {
        // The council reads runtime availability: wait for the accounts read start began.
        testing::refresh_accounts(&self.core).await;
        let mut view = self
            .core
            .agents_get(&main_window(), NoArgs {})
            .await
            .unwrap();
        view.agents
            .retain(|a| agents.iter().any(|(id, _)| a.id.as_str() == *id));
        for a in &mut view.agents {
            let paused = agents.iter().any(|(id, p)| a.id.as_str() == *id && *p);
            a.enabled = true;
            a.call_types = vec![planning()];
            a.runtime = if paused {
                RuntimeChoice::ChatgptAccount
            } else {
                self.runtime
            };
        }
        view.council = vec![CouncilModeRow {
            call_type: planning(),
            live: mode,
            post_call: CouncilMode::Off,
            agents: agents.iter().map(|(id, _)| AgentId::new(*id)).collect(),
        }];
        // As the harness seeds a registry: emptied on a connection of its own, then written.
        let db = noter_db::rusqlite::Connection::open(self._dir.path().join("noter.db")).unwrap();
        db.busy_timeout(Duration::from_secs(10)).unwrap();
        db.execute_batch("DELETE FROM agents; DELETE FROM council_modes;")
            .unwrap();
        testing::seed_agents(&self.core, &view).unwrap();
    }

    /// A recording Planning call with the copilot on and `agents` in its council.
    async fn live(&self, mode: CouncilMode, agents: &[(&str, bool)]) {
        self.council(mode, agents).await;
        testing::set_copilot_flag(&self.core, true);
        planning_call(&self.core);
        self.capture(CapturePhase::Recording, false).await;
        testing::engine_ready(&self.core).await;
    }

    fn say(&self, state: EngineSegmentState, t0: u32, text: &str) {
        let segment = EngineSegment {
            id: format!("eng_{t0}"),
            call_id: call_id(),
            channel: AudioChannel::Sys,
            t0_ms: OffsetMs(t0),
            t1_ms: OffsetMs(t0 + 1000),
            state,
            lang: Lang::En,
            lang_p: 0.9,
            speaker_label: "spk_0".into(),
            text: text.into(),
            words_path: None,
            avg_logprob: -0.1,
            no_speech_p: 0.01,
            corrections: vec![],
            crosstalk_labels: vec![],
        };
        assert!(self.engine.inject(EngineEvent::Segment { segment }));
    }

    fn confirmed(&self, t0: u32, text: &str) {
        self.say(EngineSegmentState::Confirmed, t0, text);
    }

    fn ticks(&self) -> Vec<noter_llm::Received> {
        self.llm
            .received()
            .into_iter()
            .filter(|r| r.skill == "council-tick")
            .collect()
    }

    /// The visible cards the card half admitted from the loop's ticks, newest first.
    fn cards(&self) -> Vec<CardView> {
        self.core.visible_cards(&call_id()).unwrap()
    }

    async fn status(&self) -> CopilotStatus {
        self.core
            .app_snapshot(&call_screen(), NoArgs {})
            .await
            .unwrap()
            .copilot
            .expect("a copilot status")
    }
}

fn card(agent: &str, title: &str) -> Value {
    json!({
        "agent": agent, "kind": "ask", "title": title, "body": null, "source": "this_call",
        "evidence_segment_ids": ["trigger"], "evidence_chunk_ids": [], "jira_key": null,
        "confidence": 0.8, "reason": "asked now", "lang": "en"
    })
}

fn tick_line(cards: &[Value], extra: Value) -> String {
    let mut line = json!({"on": "council-tick", "output": {"cards": cards}});
    for (k, v) in extra.as_object().unwrap() {
        line[k] = v.clone();
    }
    line.to_string()
}

fn packet(r: &noter_llm::Received) -> String {
    String::from_utf8_lossy(&r.bytes).into_owned()
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_core_live_tick_a_question_runs_one_fused_tick_and_hands_its_candidates() {
    let script = tick_line(
        &[
            card("agt_pm", "Who signs off the scope?"),
            card("agt_unknown", "Not in the council"),
            card("agt_pm", "<b>raw html</b>"),
        ],
        json!({}),
    );
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    let status = r.status().await;
    assert!(status.flag_on && status.listening && status.call_id == Some(call_id()));
    assert!(status.single_agent, "one agent in the council");
    let all = Modifiers {
        control: true,
        option: true,
        command: true,
    };
    assert_eq!(
        status.card_keys.modifiers, all,
        "the default card-key modifiers"
    );
    // A card-key setting changed during the call: the status is sent again with it.
    let mut settings = r
        .core
        .settings_get(&call_screen(), NoArgs {})
        .await
        .unwrap();
    settings.copilot.card_keys.modifiers.command = false;
    let update = SettingsUpdateArgs {
        rev: settings.rev,
        section: SettingsSection::Copilot(settings.copilot.clone()),
    };
    r.core
        .settings_update(&main_window(), update)
        .await
        .unwrap();
    let status = r.status().await;
    assert!(!status.card_keys.modifiers.command);
    assert_eq!(status.mode, EffectiveMode::CloudRedacted);
    assert_eq!(status.budget.cap_usd, 1.0);
    r.confirmed(0, "The build is green.");
    settle(500).await;
    assert!(
        r.ticks().is_empty(),
        "a line without a signal starts no tick"
    );
    r.confirmed(2000, "What is the deadline for the release?");
    settle(500).await;
    let ticks = r.ticks();
    assert_eq!(ticks.len(), 1);
    let sent = packet(&ticks[0]);
    assert!(sent.contains("What is the deadline for the release?"));
    assert!(
        sent.contains("The build is green."),
        "a fresh session gets the last minutes"
    );
    assert!(ticks[0].tools.is_empty(), "a tick never gets lookup tools");
    assert!(ticks[0].session.is_some(), "fused runs in a warm session");
    let cards = r.cards();
    let titles: Vec<&str> = cards.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(
        titles,
        vec!["Who signs off the scope?"],
        "the council's card, admitted"
    );
    assert!(!cards[0].solicited);
    assert_eq!(cards[0].agent.id.as_str(), "agt_pm");
    assert!(
        r.status().await.listening,
        "listening until a card is painted"
    );
    let painted = CardShownArgs {
        card_id: cards[0].id.clone(),
        shown_at: TimestampMs(NOW),
    };
    r.core.card_shown(&call_screen(), painted).await.unwrap();
    let status = r.status().await;
    assert!(!status.listening);
    assert!(status.budget.spent_usd > 0.0 || status.budget.on_account);
    // The next tick sends only the delta through the same session.
    r.confirmed(4000, "Should we cut the beta?");
    settle(500).await;
    let ticks = r.ticks();
    assert_eq!(ticks.len(), 2);
    assert_eq!(ticks[1].session, ticks[0].session);
    let delta = packet(&ticks[1]);
    assert!(delta.contains("Should we cut the beta?") && !delta.contains("The build is green."));
}

#[tokio::test(start_paused = true)]
async fn triggers_during_a_tick_coalesce_into_one_next_tick() {
    let slow = tick_line(&[], json!({"after_ms": 3000}));
    let r = rig(&slow);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "What do we ship first?");
    settle(400).await;
    assert_eq!(r.ticks().len(), 1);
    r.confirmed(1000, "Who owns the migration?");
    r.confirmed(1500, "I'll take NOTE-42 tomorrow.");
    settle(400).await;
    assert_eq!(r.ticks().len(), 1, "one tick at a time");
    settle(3000).await;
    assert_eq!(r.ticks().len(), 2, "the coalesced triggers ran as one tick");
    settle(3000).await;
    assert_eq!(r.ticks().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn with_the_flag_off_no_session_starts_and_commands_say_so() {
    let r = rig("");
    r.council(CouncilMode::Fused, &[PM]).await;
    planning_call(&r.core);
    r.capture(CapturePhase::Recording, false).await;
    testing::engine_ready(&r.core).await;
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert!(r.ticks().is_empty());
    let snapshot = r
        .core
        .app_snapshot(&call_screen(), NoArgs {})
        .await
        .unwrap();
    assert!(snapshot.copilot.is_none());
    let err = r
        .core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::FeatureDisabled);
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_screen_catch_up_catch_up_and_ask_run_solicited_ticks() {
    let script = [
        tick_line(&[card("agt_pm", "Summary of the last minute")], json!({})),
        tick_line(
            &[card("agt_pm", "Anna owns the acceptance criteria")],
            json!({}),
        ),
    ]
    .join("\n");
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "The beta slips a week.");
    settle(400).await;
    let ack = r
        .core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await;
    assert!(ack.is_ok());
    settle(400).await;
    assert!(packet(&r.ticks()[0]).contains("catch me up"));
    assert!(
        r.cards()
            .iter()
            .any(|c| c.solicited && c.title == "Summary of the last minute"),
        "Catch-up is solicited"
    );
    let empty = AskAboutCallArgs {
        call_id: call_id(),
        question: "  ".into(),
    };
    let err = r.core.copilot_ask_about_call(&call_screen(), empty).await;
    assert_eq!(err.unwrap_err().code, ErrorCode::InvalidInput);
    let ask = AskAboutCallArgs {
        call_id: call_id(),
        question: "Who owns the acceptance criteria?".into(),
    };
    r.core
        .copilot_ask_about_call(&call_screen(), ask)
        .await
        .unwrap();
    settle(400).await;
    assert!(packet(&r.ticks()[1]).contains("Who owns the acceptance criteria?"));
    assert!(r
        .cards()
        .iter()
        .any(|c| c.solicited && c.title == "Anna owns the acceptance criteria"));
    let other = CallIdArgs {
        call_id: CallId::new("call_other"),
    };
    let err = r.core.copilot_catch_up(&call_screen(), other).await;
    assert_eq!(err.unwrap_err().code, ErrorCode::NotRecording);
}

/// The id of the packet item whose text holds `needle`.
fn packet_id(r: &noter_llm::Received, needle: &str) -> String {
    fn find(v: &Value, needle: &str) -> Option<String> {
        match v {
            Value::Object(o) => {
                let hit = o
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.contains(needle));
                match (hit, o.get("id").and_then(Value::as_str)) {
                    (true, Some(id)) => Some(id.to_string()),
                    _ => o.values().find_map(|c| find(c, needle)),
                }
            }
            Value::Array(a) => a.iter().find_map(|c| find(c, needle)),
            _ => None,
        }
    }
    find(&serde_json::from_slice(&r.bytes).unwrap(), needle).expect("the line is in the packet")
}

#[tokio::test(start_paused = true)]
async fn an_ask_after_a_catch_up_keeps_an_answer_citing_a_line_from_before_the_catch_up() {
    let r = rig(&tick_line(
        &[card("agt_pm", "Summary of the last minute")],
        json!({}),
    ));
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "The beta slips a week.");
    settle(400).await;
    r.core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap();
    settle(400).await;
    let early = packet_id(&r.ticks()[0], "The beta slips a week.");
    r.confirmed(20_000, "Anna owns the acceptance criteria.");
    settle(400).await;
    let mut answer = card("agt_pm", "The beta slips a week");
    answer["kind"] = json!("answer");
    answer["body"] = json!("Said earlier in this call.");
    answer["evidence_segment_ids"] = json!([early]);
    r.llm
        .answer_next(serde_json::from_str(&tick_line(&[answer], json!({}))).unwrap())
        .unwrap();
    let ask = AskAboutCallArgs {
        call_id: call_id(),
        question: "What slipped?".into(),
    };
    r.core
        .copilot_ask_about_call(&call_screen(), ask)
        .await
        .unwrap();
    settle(400).await;
    let shown = r.cards();
    let kept = shown.iter().find(|c| c.title == "The beta slips a week");
    let kept = kept.expect("the Answer citing the earlier line is kept");
    assert!(matches!(
        kept.provenance,
        Some(noter_protocol::Provenance::ThisCall { .. })
    ));
}

// cpt-noter-flow-core-copilot-solicited step 5: an Ask card streams as Added (its first line)
// then Updated (body and provenance), the question comes first in the packet, and the cited
// segment resolves to that line's span in this call.
#[tokio::test(start_paused = true)]
async fn an_ask_card_streams_added_then_updated_and_cites_a_span_of_this_call() {
    let r = rig(&tick_line(&[card("agt_pm", "Summary")], json!({})));
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(4_000, "The beta slips a week.");
    settle(400).await;
    r.core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap();
    settle(400).await;
    let cited = packet_id(&r.ticks()[0], "The beta slips a week.");
    let mut answer = card("agt_pm", "A week");
    answer["body"] = json!("Said earlier.");
    answer["evidence_segment_ids"] = json!([cited]);
    r.llm
        .answer_next(serde_json::from_str(&tick_line(&[answer], json!({}))).unwrap())
        .unwrap();
    let seen = watch_cards(&r).await;
    let ask = AskAboutCallArgs {
        call_id: call_id(),
        question: "What slipped?".into(),
    };
    r.core
        .copilot_ask_about_call(&call_screen(), ask)
        .await
        .unwrap();
    settle(400).await;
    let packet = packet(&r.ticks()[1]);
    assert!(
        packet.contains("What slipped?"),
        "the question is in the packet"
    );
    let events = std::mem::take(&mut *seen.lock().unwrap());
    let mine = |e: &CardEvent| match e {
        CardEvent::Added { card } | CardEvent::Updated { card } if card.title == "A week" => {
            Some((matches!(e, CardEvent::Added { .. }), card.clone()))
        }
        _ => None,
    };
    let mine: Vec<_> = events.iter().filter_map(mine).collect();
    assert!(
        mine.first().is_some_and(|(added, _)| *added),
        "Added comes first"
    );
    let (_, last) = mine.last().unwrap();
    assert!(mine.iter().any(|(added, _)| !added), "then an Updated");
    let Some(noter_protocol::Provenance::ThisCall { span }) = &last.provenance else {
        panic!("the cited line resolves to a span of this call");
    };
    assert_eq!(
        (span.call_id.clone(), span.t0_ms),
        (call_id(), noter_protocol::OffsetMs(4_000))
    );
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_menu_bar_mute_copilot_mutes_for_ten_minutes_this_call_or_its_type() {
    let r = rig("");
    r.live(CouncilMode::Fused, &[PM]).await;
    let zero = MuteArgs {
        call_id: None,
        scope: MuteScope::ForMinutes { minutes: 0 },
    };
    let err = r.core.copilot_mute(&menu_bar(), zero).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    // The menu bar names no call: the live one is muted.
    let ten = MuteArgs {
        call_id: None,
        scope: MuteScope::ForMinutes { minutes: 10 },
    };
    let status = r.core.copilot_mute(&menu_bar(), ten).await.unwrap();
    let muted = status.muted.clone().expect("muted");
    assert_eq!(muted.until, Some(TimestampMs(NOW + 600_000)));
    assert!(!status.card_keys.registered);
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert!(r.ticks().is_empty(), "no card work while muted");
    let err = r
        .core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::CopilotOff);
    let before = r.events.named("copilot:status").len();
    settle(600_000).await;
    let after = r.events.named("copilot:status");
    assert!(before > 0 && !after.is_empty());
    assert_eq!(
        after.last().unwrap()["muted"],
        Value::Null,
        "the timer unmutes"
    );
    // This call, then unmute.
    let this = MuteArgs {
        call_id: Some(call_id()),
        scope: MuteScope::ThisCall,
    };
    let status = r.core.copilot_mute(&call_screen(), this).await.unwrap();
    assert_eq!(status.muted.unwrap().scope, MuteScope::ThisCall);
    let off = MuteArgs {
        call_id: Some(call_id()),
        scope: MuteScope::Off,
    };
    assert!(r
        .core
        .copilot_mute(&call_screen(), off)
        .await
        .unwrap()
        .muted
        .is_none());
    // Every call of its type: a logged preference.
    let wrong = MuteArgs {
        call_id: None,
        scope: MuteScope::CallType {
            call_type: CallTypeId("standup".into()),
        },
    };
    let err = r.core.copilot_mute(&menu_bar(), wrong).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    let kind = MuteArgs {
        call_id: None,
        scope: MuteScope::CallType {
            call_type: planning(),
        },
    };
    let status = r.core.copilot_mute(&menu_bar(), kind).await.unwrap();
    assert!(matches!(
        status.muted.unwrap().scope,
        MuteScope::CallType { .. }
    ));
    let settings = r
        .core
        .settings_get(&call_screen(), NoArgs {})
        .await
        .unwrap();
    assert_eq!(settings.copilot.muted_call_types, vec![planning()]);
    let off = MuteArgs {
        call_id: None,
        scope: MuteScope::Off,
    };
    assert!(r
        .core
        .copilot_mute(&menu_bar(), off)
        .await
        .unwrap()
        .muted
        .is_none());
    let settings = r
        .core
        .settings_get(&call_screen(), NoArgs {})
        .await
        .unwrap();
    assert!(settings.copilot.muted_call_types.is_empty());
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_screen_read_copilot_state_budget_pauses_and_a_higher_cap_resumes() {
    let script = tick_line(&[], json!({"cost_usd": 1.5}));
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    let lower = RaiseBudgetArgs {
        call_id: call_id(),
        cap_usd: 0.5,
    };
    let err = r.core.copilot_raise_budget(&call_screen(), lower).await;
    assert_eq!(err.unwrap_err().code, ErrorCode::InvalidInput);
    let nan = RaiseBudgetArgs {
        call_id: call_id(),
        cap_usd: f32::NAN,
    };
    let err = r.core.copilot_raise_budget(&call_screen(), nan).await;
    assert_eq!(err.unwrap_err().code, ErrorCode::InvalidInput);
    r.confirmed(0, "What is the plan?");
    settle(500).await;
    let status = r.status().await;
    assert_eq!(r.ticks()[0].runtime, RuntimeChoice::ClaudeApiKey);
    assert_eq!(status.budget.level, BudgetLevel::Paused);
    let err = r
        .core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::BudgetPaused);
    let raise = RaiseBudgetArgs {
        call_id: call_id(),
        cap_usd: 2.0,
    };
    let status = r
        .core
        .copilot_raise_budget(&call_screen(), raise)
        .await
        .unwrap();
    assert_eq!(status.budget.cap_usd, 2.0);
    assert_eq!(status.budget.level, BudgetLevel::Ok);
    assert!(r
        .core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .is_ok());
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_screen_read_copilot_state_a_sensitive_call_runs_locally() {
    let r = rig("");
    // A local call runs the local two-agent policy (Teamlead and Architect).
    r.live(CouncilMode::Fused, &[PM, ARCH]).await;
    r.capture(CapturePhase::Recording, true).await;
    let status = r.status().await;
    assert_eq!(status.mode, EffectiveMode::SensitiveLocal);
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    let ticks = r.ticks();
    assert_eq!(ticks.len(), 1);
    assert_eq!(
        ticks[0].runtime,
        RuntimeChoice::Local,
        "never cloud for a sensitive call"
    );
}

#[tokio::test(start_paused = true)]
async fn make_sensitive_during_a_cloud_tick_suppresses_its_output() {
    let script = tick_line(
        &[card("agt_pm", "Late cloud card")],
        json!({"after_ms": 2000}),
    );
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "What is the deadline?");
    settle(400).await;
    assert_eq!(r.ticks().len(), 1);
    r.capture(CapturePhase::Recording, true).await;
    settle(3000).await;
    assert!(
        r.cards().is_empty(),
        "cloud output started before Make Sensitive is dropped"
    );
}

#[tokio::test(start_paused = true)]
async fn make_sensitive_during_card_embedding_suppresses_the_cloud_card() {
    let title = "Late cloud card";
    let script = tick_line(&[card("agt_pm", title)], json!({}));
    let engine_dir = tempfile::tempdir().unwrap();
    let engine = ScriptedEngine::new()
        .with_container(engine_dir.path())
        .with_script(
            Script::parse(r#"{"on":"embed_texts","after_ms":60000,"kill":true}"#).unwrap(),
        );
    let r = rig_with_engine(&script, true, engine);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    let request_id = r
        .engine
        .commands()
        .into_iter()
        .find_map(|command| match command {
            EngineCommand::EmbedTexts {
                request_id, texts, ..
            } if texts == [title] => Some(request_id),
            _ => None,
        })
        .expect("the completed cloud tick is waiting for its card embedding");

    r.capture(CapturePhase::Recording, true).await;
    assert!(r.engine.inject(EngineEvent::Embeddings {
        request_id,
        inline: Some(vec![0.1; noter_retrieval::DIMS]),
        out_path: None,
        count: 1,
    }));
    settle(500).await;
    assert!(r.cards().is_empty(), "the cloud card was invalidated");
}

#[tokio::test(start_paused = true)]
async fn an_agent_muted_for_the_call_leaves_the_council_and_unknown_agents_are_not_found() {
    let r = rig("");
    r.live(CouncilMode::Fused, &[PM]).await;
    let unknown = AgentMuteArgs {
        call_id: call_id(),
        agent_id: AgentId::new("agt_nobody"),
        muted: true,
    };
    let err = r.core.copilot_mute_agent(&call_screen(), unknown).await;
    assert_eq!(err.unwrap_err().code, ErrorCode::NotFound);
    let pm = AgentMuteArgs {
        call_id: call_id(),
        agent_id: AgentId::new("agt_pm"),
        muted: true,
    };
    let status = r
        .core
        .copilot_mute_agent(&call_screen(), pm.clone())
        .await
        .unwrap();
    assert!(status.agents[0].muted);
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert!(r.ticks().is_empty(), "no eligible agent, no run");
    let back = AgentMuteArgs { muted: false, ..pm };
    let status = r
        .core
        .copilot_mute_agent(&call_screen(), back)
        .await
        .unwrap();
    assert!(!status.agents[0].muted);
}

#[tokio::test(start_paused = true)]
async fn a_paused_agent_keeps_its_reason_while_the_others_run() {
    let r = rig("");
    let signed_out = ("agt_designer", true);
    r.live(CouncilMode::Fused, &[PM, signed_out]).await;
    let status = r.status().await;
    assert!(!status.single_agent, "two configured agents, one paused");
    let designer = status
        .agents
        .iter()
        .find(|a| a.agent.id.as_str() == "agt_designer");
    assert!(designer.unwrap().paused_reason.is_some(), "{status:?}");
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert_eq!(r.ticks().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn parallel_agents_run_on_one_packet_and_a_late_one_is_skipped() {
    let both = [
        card("agt_pm", "From the PM"),
        card("agt_architect", "From the architect"),
    ];
    let script = [
        tick_line(&both, json!({})),
        tick_line(&both, json!({"after_ms": 9000})),
    ]
    .join("\n");
    let r = rig(&script);
    r.live(CouncilMode::Parallel, &[PM, ARCH]).await;
    r.confirmed(0, "What is the deadline?");
    settle(10_000).await;
    let ticks = r.ticks();
    assert_eq!(ticks.len(), 2);
    assert_eq!(
        packet(&ticks[0]),
        packet(&ticks[1]),
        "one packet for every agent"
    );
    assert_eq!(r.cards().len(), 1, "only the agent that answered in time");
}

#[tokio::test(start_paused = true)]
async fn a_speculative_question_is_kept_only_when_confirmed() {
    let script = [
        tick_line(&[card("agt_pm", "Speculated")], json!({"after_ms": 1000})),
        tick_line(&[card("agt_pm", "Confirmed")], json!({"after_ms": 1000})),
    ]
    .join("\n");
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.say(
        EngineSegmentState::Hypothesis,
        0,
        "Who owns the rollout plan?",
    );
    settle(2000).await;
    assert_eq!(r.ticks().len(), 1);
    assert!(r.cards().is_empty(), "never confirmed: discarded");
    r.say(
        EngineSegmentState::Hypothesis,
        5000,
        "Who signs off the budget?",
    );
    settle(100).await;
    r.confirmed(5000, "Who signs off the budget");
    settle(3000).await;
    let cards = r.cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].title, "Confirmed");
}

/// A speculative question and the confirmed line it is matched against: kept at the configured
/// edit distance (4), discarded one edit beyond it.
async fn speculation_survives(confirmed: &str) -> bool {
    let r = rig(&tick_line(
        &[card("agt_pm", "Speculated")],
        json!({"after_ms": 1000}),
    ));
    r.live(CouncilMode::Fused, &[PM]).await;
    r.say(
        EngineSegmentState::Hypothesis,
        0,
        "Who owns the rollout plan?",
    );
    settle(100).await;
    r.confirmed(0, confirmed);
    settle(3000).await;
    !r.cards().is_empty()
}

#[tokio::test(start_paused = true)]
async fn a_speculative_question_is_kept_at_the_configured_edit_distance_and_discarded_beyond_it() {
    assert!(
        speculation_survives("Who owns the rollout xxxx").await,
        "4 edits"
    );
    assert!(
        !speculation_survives("Who owns the rollout xxxxx").await,
        "5 edits"
    );
}

#[tokio::test(start_paused = true)]
async fn a_warm_session_is_reset_with_fresh_carry_over_on_the_fifteenth_tick() {
    let script = vec![tick_line(&[], json!({})); 16].join("\n");
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    for n in 0..16 {
        r.confirmed(n * 20_000, &format!("What is item {n}?"));
        settle(5_000).await;
    }
    let ticks = r.ticks();
    assert_eq!(ticks.len(), 16, "one tick per question");
    // A fresh session carries the last three minutes; a warm one only the lines since its cursor.
    let carries = |k: usize, n: usize| packet(&ticks[k]).contains(&format!("What is item {n}?"));
    assert!(carries(0, 0), "the first session starts fresh");
    assert!(!carries(14, 12), "a warm session sends only the delta");
    assert!(carries(15, 13), "the session is reset after 15 ticks");
}

// AC "no text in diagnostic logs": a tick that carries transcript text and shows a card leaves
// stage records with ids and counts only.
#[tokio::test(start_paused = true)]
async fn a_tick_logs_its_stages_without_any_transcript_or_card_text() {
    let mut shown = card("agt_pm", "Hidden card title");
    shown["body"] = json!("Hidden card body.");
    let r = rig(&tick_line(&[shown], json!({})));
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "Secret transcript words about Berlin?");
    settle(2_000).await;
    assert!(!r.cards().is_empty(), "a card was shown");
    let log = std::fs::read_to_string(r._dir.path().join("logs").join("noter.log")).unwrap();
    assert!(
        log.contains("\"code\":\"validated\""),
        "the tick's stages are logged: {log}"
    );
    for text in ["Secret transcript", "Berlin", "Hidden card"] {
        assert!(!log.contains(text), "{text} reached the log");
    }
}

#[tokio::test(start_paused = true)]
async fn pause_blocks_ticks_and_stop_closes_the_session_and_clears_the_status() {
    let r = rig("");
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert_eq!(r.ticks().len(), 1);
    r.capture(CapturePhase::Paused, false).await;
    r.confirmed(2000, "Who owns it?");
    settle(500).await;
    assert_eq!(r.ticks().len(), 1, "a paused call consumes no speech");
    r.capture(CapturePhase::Recording, false).await;
    r.capture(CapturePhase::Stopped, false).await;
    assert!(
        !r.llm.closed_sessions().is_empty(),
        "the warm session is closed"
    );
    let status = r.status().await;
    assert_eq!(status.call_id, None);
    assert_eq!(status.council, CouncilMode::Off);
}

#[tokio::test(start_paused = true)]
async fn an_own_account_run_counts_as_plan_usage_not_dollars() {
    let script = tick_line(&[], json!({"cost_usd": 1.5}));
    let r = rig_with(&script, false);
    // Signed in with an own Claude account; no API key is stored.
    let claude = r#"{"tool":"claude_code","installed":true,"version":"2.1.296",
        "identity":{"email":"ann@example.com","plan":"Max"}}"#;
    r.cli
        .set(serde_json::from_str::<ToolScript>(claude).unwrap());
    let args = AccountProviderArgs {
        provider: AccountProvider::Claude,
        personal_use_confirmed: Some(true),
    };
    r.core
        .account_use_existing(&main_window(), args)
        .await
        .unwrap();
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "What is the plan?");
    settle(500).await;
    assert_eq!(r.ticks()[0].runtime, RuntimeChoice::ClaudeAccount);
    let status = r.status().await;
    assert!(status.budget.on_account);
    assert_eq!(status.budget.spent_usd, 0.0);
    assert_eq!(status.budget.level, BudgetLevel::Ok);
}

// cpt-noter-dod-core-agents-registry: a registry change during a live call applies at the next
// tick (the agents feature's "next tick" rule), with no restart of the call.
#[tokio::test(start_paused = true)]
async fn a_registry_change_applies_at_the_next_tick() {
    let r = rig("");
    r.live(CouncilMode::Parallel, &[PM, ARCH]).await;
    r.confirmed(0, "What is the deadline?");
    settle(500).await;
    assert_eq!(r.ticks().len(), 2, "one run per agent");
    let view = r.core.agents_get(&main_window(), NoArgs {}).await.unwrap();
    let architect = view
        .agents
        .iter()
        .find(|a| a.id.as_str() == "agt_architect")
        .unwrap();
    let off = AgentUpdateArgs {
        agent_id: AgentId::new("agt_architect"),
        rev: architect.rev,
        patch: AgentPatch {
            enabled: Some(false),
            ..AgentPatch::default()
        },
    };
    r.core.agent_update(&main_window(), off).await.unwrap();
    r.confirmed(2000, "Who owns the migration?");
    settle(500).await;
    assert_eq!(
        r.ticks().len(),
        3,
        "the next tick runs without the disabled agent"
    );
    let status = r.status().await;
    assert!(status
        .agents
        .iter()
        .all(|a| a.agent.id.as_str() != "agt_architect"));
}

// cpt-noter-seq-menu-bar-mute-copilot (Card keys stop while muted): card keys are registered
// while the call records with the copilot on, released while muted, a taken chord is reported,
// and a key pins the card with that number.
#[tokio::test(start_paused = true)]
async fn card_keys_follow_the_copilot_and_a_key_pins_its_card() {
    let script = tick_line(&[card("agt_pm", "Who signs off the scope?")], json!({}));
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    let status = r.status().await;
    assert!(status.card_keys.registered);
    assert_eq!(
        status.card_keys.conflicts,
        vec!["Ctrl+Alt+Super+2".to_string()]
    );
    assert!(r
        .keys
        .0
        .lock()
        .unwrap()
        .contains(&"Ctrl+Alt+Super+1".to_string()));
    let this = MuteArgs {
        call_id: None,
        scope: MuteScope::ThisCall,
    };
    let muted = r.core.copilot_mute(&menu_bar(), this).await.unwrap();
    assert!(!muted.card_keys.registered);
    assert!(
        !r.keys
            .0
            .lock()
            .unwrap()
            .contains(&"Ctrl+Alt+Super+1".to_string()),
        "released while muted; the app hotkeys stay"
    );
    let off = MuteArgs {
        call_id: None,
        scope: MuteScope::Off,
    };
    assert!(
        r.core
            .copilot_mute(&menu_bar(), off)
            .await
            .unwrap()
            .card_keys
            .registered
    );
    r.confirmed(0, "Who signs off the scope?");
    settle(500).await;
    assert_eq!(r.cards().len(), 1);
    let pinned = r.core.hotkey_pressed("Ctrl+Alt+Super+1").await.unwrap();
    assert_eq!(pinned["card"]["state"], "pinned", "{pinned}");
    assert!(r.cards().is_empty());
}

// cpt-noter-seq-menu-bar-mute-copilot (Card keys stop while muted): the global Undo chord is
// registered with the card keys while the call records, released with them, follows a rebind
// during the call, and a press brings the last pin back.
#[tokio::test(start_paused = true)]
async fn the_undo_chord_is_held_with_the_card_keys_and_undoes_the_last_pin() {
    let script = tick_line(&[card("agt_pm", "Who signs off the scope?")], json!({}));
    let r = rig(&script);
    let held = |chord: &str| r.keys.0.lock().unwrap().contains(&chord.to_string());
    assert!(!held("Ctrl+Alt+Super+Z"), "not while nothing records");
    r.live(CouncilMode::Fused, &[PM]).await;
    assert!(held("Ctrl+Alt+Super+Z"), "registered with the card keys");
    let this = MuteArgs {
        call_id: None,
        scope: MuteScope::ThisCall,
    };
    r.core.copilot_mute(&menu_bar(), this).await.unwrap();
    assert!(!held("Ctrl+Alt+Super+Z"), "released with them");
    let off = MuteArgs {
        call_id: None,
        scope: MuteScope::Off,
    };
    r.core.copilot_mute(&menu_bar(), off).await.unwrap();
    assert!(held("Ctrl+Alt+Super+Z"));
    r.confirmed(0, "Who signs off the scope?");
    settle(500).await;
    r.core.hotkey_pressed("Ctrl+Alt+Super+1").await.unwrap();
    assert!(r.cards().is_empty());
    let undone = r.core.hotkey_pressed("Ctrl+Alt+Super+Z").await.unwrap();
    assert_eq!(undone["card"]["state"], "shown", "{undone}");
    assert_eq!(r.cards().len(), 1, "the pinned card is back");
    let settings = CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    };
    let rebind = HotkeySetArgs {
        action: HotkeyAction::UndoCardAction,
        shortcut: Some("Ctrl+Alt+Super+U".into()),
    };
    r.core.hotkey_set(&settings, rebind).await.unwrap();
    assert!(
        held("Ctrl+Alt+Super+U") && !held("Ctrl+Alt+Super+Z"),
        "a rebind follows"
    );
}

// cpt-noter-algo-core-copilot-signals (inst-signal-topic): a shift is a comparison with the
// preceding topic, so the first topic vector of a call retrieves facts but expires nothing.
#[tokio::test(start_paused = true)]
async fn the_first_topic_vector_is_not_a_shift_and_keeps_the_shown_cards() {
    let script = tick_line(&[card("agt_pm", "Who signs off the scope?")], json!({}));
    let engine_dir = tempfile::tempdir().unwrap();
    let engine = ScriptedEngine::new().with_container(engine_dir.path());
    let r = rig_with_engine(&script, true, engine);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "Who signs off the scope?");
    settle(500).await;
    assert_eq!(r.cards().len(), 1);
    settle(26_000).await;
    assert_eq!(r.cards().len(), 1, "the first scan keeps the card");
    // The scripted engine's vectors are hashes of the window text; this line moves the window's
    // cosine to 0.64, under the 0.75 shift threshold.
    r.confirmed(30_000, "Totally different subject now.");
    settle(26_000).await;
    assert!(r.cards().is_empty(), "a real shift still expires it");
}

/// The tick was asked before a topic shift and answers after it: an unsolicited question
/// about the old topic is dropped, never shown.
#[tokio::test(start_paused = true)]
async fn an_unsolicited_question_answered_after_a_topic_shift_is_dropped() {
    // The first scan's own tick answers the first line; the question's tick the second.
    let script = format!(
        "{}\n{}",
        tick_line(&[], json!({})),
        tick_line(
            &[card("agt_pm", "Who signs off the scope?")],
            json!({"after_ms": 7_000})
        )
    );
    let engine_dir = tempfile::tempdir().unwrap();
    let engine = ScriptedEngine::new().with_container(engine_dir.path());
    let r = rig_with_engine(&script, true, engine);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "The build is green.");
    // The first scan (25 s) only sets the topic; the next (50 s) finds the shift.
    settle(45_000).await;
    r.confirmed(
        45_000,
        "Totally different subject now. What is the deadline?",
    );
    settle(500).await;
    assert_eq!(r.ticks().len(), 2, "the question started its own tick");
    settle(20_000).await;
    assert!(r.cards().is_empty(), "the card of the old topic is dropped");
}

// cpt-noter-seq-call-screen-catch-up (Other path — Ask about this call): Ask About This Call…
// and ⌃⌥⌘A bring the call window up with its Ask field focused, only while the copilot runs.
#[tokio::test(start_paused = true)]
async fn ask_about_this_call_opens_the_call_screen_on_its_ask_field() {
    let r = rig("");
    let ask = NavigateArgs {
        target: Some(NavTarget::CallAsk),
    };
    let off = r.core.window_navigate(&menu_bar(), ask.clone()).await;
    assert_eq!(off.unwrap_err().code, ErrorCode::FeatureDisabled);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.events.named("nav:request");
    r.core.window_navigate(&menu_bar(), ask).await.unwrap();
    let sent = r.events.named("nav:request");
    assert_eq!(sent, vec![json!({ "type": "call_ask" })]);
    r.core.hotkey_pressed("Ctrl+Alt+Super+A").await.unwrap();
    assert_eq!(
        r.events.named("nav:request").len(),
        1,
        "the hotkey does the same"
    );
    let this = MuteArgs {
        call_id: None,
        scope: MuteScope::ThisCall,
    };
    r.core.copilot_mute(&menu_bar(), this).await.unwrap();
    let muted = r.core.hotkey_pressed("Ctrl+Alt+Super+A").await.unwrap_err();
    assert_eq!(muted.code, ErrorCode::CopilotOff);
}

/// What the card stream of the live call carried, in order.
async fn watch_cards(r: &Rig) -> Arc<std::sync::Mutex<Vec<CardEvent>>> {
    let seen: Arc<std::sync::Mutex<Vec<CardEvent>>> = Arc::default();
    let sink = seen.clone();
    r.core
        .cards_subscribe(
            &call_screen(),
            CardsSubscribeArgs { call_id: call_id() },
            noter_protocol::ipc::Sink::new(move |m: CardMsg| {
                sink.lock().unwrap().push(m.event);
                true
            }),
        )
        .await
        .unwrap();
    seen
}

fn catch_up_card(title: &str) -> Value {
    let mut c = card("agt_pm", title);
    c["kind"] = json!("catch_up");
    c
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_screen_catch_up_shows_the_last_lines_while_the_summary_is_written() {
    let script = tick_line(
        &[catch_up_card("The beta slips a week")],
        json!({"after_ms": 3000}),
    );
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "The beta slips a week.");
    r.confirmed(2000, "Anna will tell QA.");
    settle(400).await;
    let seen = watch_cards(&r).await;
    r.core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap();
    settle(500).await;
    let events = std::mem::take(&mut *seen.lock().unwrap());
    let placeholder = events.iter().find_map(|e| match e {
        CardEvent::Added { card } => Some(card.clone()),
        _ => None,
    });
    let placeholder = placeholder.expect("the placeholder is Added before the runtime answers");
    assert_eq!(placeholder.kind, CardKind::CatchUp);
    assert_eq!(placeholder.state, CardState::Streaming);
    assert!(placeholder.solicited);
    let text = format!(
        "{} {}",
        placeholder.title,
        placeholder.body.clone().unwrap_or_default()
    );
    assert!(
        text.contains("Anna will tell QA."),
        "the last confirmed line: {text}"
    );
    assert!(!events
        .iter()
        .any(|e| matches!(e, CardEvent::Updated { .. })));
    settle(4000).await;
    let events = std::mem::take(&mut *seen.lock().unwrap());
    let updated = events.iter().find_map(|e| match e {
        CardEvent::Updated { card } => Some(card.clone()),
        _ => None,
    });
    let updated = updated.expect("the summary arrives as Updated");
    assert_eq!(
        updated.id, placeholder.id,
        "the same card, not a second one"
    );
    assert_eq!(updated.title, "The beta slips a week");
    assert_eq!(updated.state, CardState::Shown);
    assert!(!events.iter().any(|e| matches!(e, CardEvent::Added { .. })));
    assert_eq!(r.cards().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_screen_catch_up_waits_behind_a_held_card_and_never_removes_it() {
    let script = [
        tick_line(&[card("agt_pm", "Who signs off the scope?")], json!({})),
        tick_line(
            &[catch_up_card("Summary of the last minute")],
            json!({"after_ms": 1000}),
        ),
    ]
    .join("\n");
    let r = rig(&script);
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "Who signs off the scope?");
    settle(600).await;
    let held = r.cards().first().cloned().expect("the first card is shown");
    let hold = |on| CardHeldArgs {
        card_id: held.id.clone(),
        held: on,
    };
    r.core
        .card_set_held(&call_screen(), hold(true))
        .await
        .unwrap();
    let seen = watch_cards(&r).await;
    r.core
        .copilot_catch_up(&call_screen(), CallIdArgs { call_id: call_id() })
        .await
        .unwrap();
    settle(3000).await;
    assert!(
        seen.lock().unwrap().iter().all(|e| !matches!(
            e,
            CardEvent::Added { .. } | CardEvent::Updated { .. } | CardEvent::Removed { .. }
        )),
        "the result waits: nothing is painted and the held card stays"
    );
    assert_eq!(r.cards().len(), 1);
    r.core
        .card_set_held(&call_screen(), hold(false))
        .await
        .unwrap();
    let events = std::mem::take(&mut *seen.lock().unwrap());
    let added = events.iter().find_map(|e| match e {
        CardEvent::Added { card } => Some(card.title.clone()),
        _ => None,
    });
    assert!(added.is_some(), "released with the hold: {events:?}");
    assert!(events.iter().any(|e| matches!(
        e, CardEvent::Updated { card } if card.title == "Summary of the last minute"
    )));
}

// ---------------------------------------------------------------- metrics (P-1)

/// Every `metrics` row as (name, stage, tick_id, call_id, value).
type MetricRow = (String, String, Option<String>, Option<String>, f64);

fn metric_rows(core: &Core) -> Vec<MetricRow> {
    core.store()
        .read(|c| {
            let mut q = c.prepare(
                "SELECT name, stage, tick_id, call_id, value FROM metrics ORDER BY ts, id",
            )?;
            let rows = q.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            rows.collect()
        })
        .unwrap()
}

#[tokio::test(start_paused = true)]
async fn a_tick_records_its_stages_and_a_card_shown_once_without_any_text() {
    let mut shown = card("agt_pm", "Hidden card title");
    shown["body"] = json!("Hidden card body.");
    let r = rig(&tick_line(&[shown], json!({})));
    r.live(CouncilMode::Fused, &[PM]).await;
    r.confirmed(0, "Secret transcript words about Berlin?");
    settle(2_000).await;
    let cards = r.cards();
    assert!(!cards.is_empty(), "a card was shown");
    // The window paints the card, then reports it again after a reload: one display.
    for _ in 0..2 {
        let painted = CardShownArgs {
            card_id: cards[0].id.clone(),
            shown_at: TimestampMs(NOW),
        };
        r.core.card_shown(&call_screen(), painted).await.unwrap();
    }
    let rows = metric_rows(&r.core);
    let stages: Vec<&str> = rows
        .iter()
        .filter(|m| m.0 == "tick_stage")
        .map(|m| m.1.as_str())
        .collect();
    for want in ["signals", "retrieval", "validation", "merge"] {
        assert!(stages.contains(&want), "{want} missing from {stages:?}");
    }
    let tick = rows.iter().find(|m| m.0 == "tick_stage").unwrap().2.clone();
    assert!(tick.is_some());
    assert!(
        rows.iter()
            .filter(|m| m.0 == "tick_stage" || m.0 == "tick_outcome")
            .all(|m| m.2 == tick && m.3.as_deref() == Some("call_live")),
        "one tick id and the call on every stage row"
    );
    assert_eq!(
        rows.iter().filter(|m| m.0 == "tick_outcome").count(),
        1,
        "one outcome per tick"
    );
    assert_eq!(
        rows.iter().filter(|m| m.0 == "card_shown").count(),
        1,
        "two reports of one paint are one display"
    );
    let text: String = r
        .core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT group_concat(id || name || stage || component || unit || COALESCE(agent_id, '') \
                 || COALESCE(tick_id, '') || COALESCE(call_id, ''), ' ') FROM metrics",
                [],
                |row| row.get(0),
            )
        })
        .unwrap();
    for secret in ["Secret transcript", "Berlin", "Hidden card"] {
        assert!(!text.contains(secret), "{secret} reached metrics");
    }
}

#[tokio::test(start_paused = true)]
async fn a_dropout_is_a_gap_over_two_seconds_of_the_right_reason_summed_once_per_call() {
    let r = rig("");
    planning_call(&r.core);
    let gap = |t0: i64, ms: i64, reason: &str| noter_db::Insert {
        table: "gaps",
        values: vec![
            ("call_id", json!("call_live")),
            ("t0_ms", json!(t0)),
            ("t1_ms", json!(t0 + ms)),
            ("reason", json!(reason)),
        ],
    };
    r.core
        .store()
        .insert_batch(vec![
            gap(0, 2_000, "interrupted"),
            gap(10_000, 2_001, "engine_restart"),
            gap(20_000, 3_000, "stalled"),
            gap(30_000, 9_000, "paused"),
        ])
        .unwrap();
    // A resumed call ends twice: the total is replaced, not added to.
    testing::record_dropouts(&r.core, &call_id()).unwrap();
    testing::record_dropouts(&r.core, &call_id()).unwrap();
    let rows: Vec<Option<i64>> = r
        .core
        .store()
        .read(|c| {
            let mut q = c.prepare("SELECT dropout_ms FROM metrics WHERE name = 'dropout'")?;
            let rows = q.query_map([], |row| row.get(0))?;
            rows.collect()
        })
        .unwrap();
    assert_eq!(
        rows,
        vec![Some(5_001)],
        "2.001 s and 3 s count, 2 s and a pause do not"
    );
}

/// A footprint source that counts its samples.
struct Meter(Arc<std::sync::atomic::AtomicUsize>);

impl noter_core::Footprint for Meter {
    fn sample(&self) -> Option<noter_core::FootprintSample> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(noter_core::FootprintSample {
            memory_mb: 512.0,
            cpu_percent: 12.5,
            thermal: 0,
        })
    }
}

#[tokio::test(start_paused = true)]
async fn the_footprint_is_sampled_every_ten_seconds_during_capture_and_stops_with_it() {
    let samples = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dir = tempfile::tempdir().unwrap();
    let deps = CoreDeps {
        footprint: Arc::new(Meter(samples.clone())),
        ..CoreDeps::new(Arc::new(FixedClock::at(NOW)), Arc::new(Events::default()))
    };
    let core = Arc::new(Core::open(dir.path(), deps).expect("core opens"));
    core.start_first_run();
    planning_call(&core);
    let mut c = core
        .app_snapshot(&call_screen(), NoArgs {})
        .await
        .unwrap()
        .capture;
    c.phase = CapturePhase::Recording;
    c.call_id = Some(call_id());
    c.started_at = Some(TimestampMs(NOW));
    testing::seed_capture(&core, c.clone()).await.unwrap();
    settle(25_000).await;
    let seen = samples.load(std::sync::atomic::Ordering::SeqCst);
    assert_eq!(seen, 2, "10 s and 20 s");
    let memory = metric_rows(&core)
        .iter()
        .filter(|m| m.0 == "footprint" && m.1 == "memory_mb")
        .count();
    assert_eq!(memory, 2);
    c.phase = CapturePhase::Stopped;
    testing::seed_capture(&core, c).await.unwrap();
    settle(60_000).await;
    assert_eq!(samples.load(std::sync::atomic::Ordering::SeqCst), seen);
    assert_eq!(
        testing::samplers_running(&core),
        0,
        "no sampler outlives capture"
    );
}
