//! The harness on the real core (`.plans/core-harness.md` P4): `--fixture world` seeds a fresh
//! `noter_core::Core` through its own write path, behind scripted platform seams, and the
//! scenario controls of docs/TEST-PLAN.md (W12–W15) work against it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use noter_core::Core;
use noter_core::Scripted;
use noter_core_harness::boot::{Harness, Options};
use noter_core_harness::{serve_with, Output};
use noter_engine_client::scripted::Script;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

#[path = "common/runner.rs"]
mod runner;
use runner::Runner as WireRunner;

struct Runner {
    wire: Option<WireRunner>,
    next: u64,
    core: Arc<Core>,
    data_dir: PathBuf,
}

#[tokio::test]
async fn dropping_topics_while_reseeding_calls_drops_item_links_too() {
    let mut r = start().await;
    let mut w = r.ok("main", "harness.world_get", json!({})).await;
    w["topics"] = json!([]);
    w["calls"][0]["title"] = json!("A changed fixture call");
    r.ok("main", "harness.world_set", json!({"world": w})).await;
    let linked: i64 = r
        .core
        .store()
        .read(|c| {
            c.query_row(
                "SELECT count(*) FROM items WHERE topic_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
        })
        .unwrap();
    assert_eq!(
        linked, 0,
        "a removed topic must not leave dangling item links"
    );
    r.finish().await;
}

#[tokio::test]
async fn topics_slice_and_centroids_drive_real_core_library_states() {
    let mut r = start().await;
    let original = r.ok("main", "harness.world_get", json!({})).await;
    let ids: Vec<Value> = original["topics"]
        .as_array()
        .unwrap()
        .iter()
        .take(2)
        .map(|t| t["id"].clone())
        .collect();
    assert_eq!(ids.len(), 2);
    for (args, expected) in [
        (json!({}), "invalid_input"),
        (json!({"topic_ids": [ids[0], ids[0]]}), "invalid_input"),
        (json!({"topic_ids": [ids[0], "missing"]}), "not_found"),
    ] {
        assert_eq!(
            r.code("main", "harness.topic_centroids", args).await,
            expected
        );
    }
    r.ok("main", "harness.topic_centroids", json!({"topic_ids": ids}))
        .await;
    let topics = r.ok("main", "topics_list", json!({})).await;
    assert!(
        topics["topics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| !t["merge_suggestion"].is_null()),
        "{topics}"
    );
    r.ok(
        "main",
        "topics_keep_separate",
        json!({"a": ids[0], "b": ids[1]}),
    )
    .await;
    let topics = r.ok("main", "topics_list", json!({})).await;
    assert!(topics["topics"]
        .as_array()
        .unwrap()
        .iter()
        .all(|t| t["merge_suggestion"].is_null()));
    let mut empty = r.ok("main", "harness.world_get", json!({})).await;
    empty["topics"] = json!([]);
    r.ok("main", "harness.world_set", json!({"world": empty}))
        .await;
    let got = r.ok("main", "harness.world_get", json!({})).await;
    assert_eq!(got["topics"], json!([]));
    assert_eq!(got["calls"], original["calls"]);
    assert_eq!(
        got["items"].as_array().unwrap().len(),
        original["items"].as_array().unwrap().len()
    );
    let mut restored = got;
    restored["topics"] = original["topics"].clone();
    restored["topics"][0]["aliases"] = json!(["Former subject"]);
    r.ok("main", "harness.world_set", json!({"world": restored}))
        .await;
    let read = r.ok("main", "topics_list", json!({})).await;
    assert!(read["topics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["aliases"] == json!(["Former subject"])));
    r.finish().await;
}

/// The fixture says the self-test passed, so detection runs an engine from boot; a test that needs
/// no engine running turns detection off (self-test `not_run`), stops the live call and kills the engine.
async fn without_detection(r: &mut Runner) {
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["setup"]["self_test"] = json!({ "type": "not_run" });
    world["app"]["setup"]["detection_enabled"] = json!(false);
    // the fixture records a live call, which also keeps an engine running
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    r.ok("main", "harness.engine_kill", json!({})).await;
}

async fn start() -> Runner {
    start_with(Options {
        fixture: true,
        fixed_clock: true,
        ..Options::default()
    })
    .await
}

async fn start_with(options: Options) -> Runner {
    let (input, core_in) = tokio::io::duplex(1 << 20);
    let (core_out, output) = tokio::io::duplex(1 << 20);
    let out = Output::new(core_out);
    let harness = Harness::start(options, out.lines())
        .await
        .expect("the harness boots on the fixture world");
    let core = harness.core();
    let served = tokio::spawn(serve_with(core.clone(), harness, core_in, out));
    let mut runner = Runner {
        wire: Some(WireRunner::new(input, output, served)),
        next: 1,
        core,
        data_dir: PathBuf::new(),
    };
    let data = runner.ok("main", "harness.data_dir", json!({})).await;
    runner.data_dir = PathBuf::from(data["path"].as_str().unwrap());
    runner
}

impl Runner {
    async fn line(&mut self) -> Value {
        self.wire
            .as_mut()
            .expect("runner wire is open")
            .line()
            .await
    }

    /// Sends one request and returns its answer, with the event lines written before it.
    async fn call(&mut self, window: &str, cmd: &str, args: Value) -> (Value, Vec<Value>) {
        let id = self.next;
        self.next += 1;
        let req = json!({ "id": id, "window": window, "cmd": cmd, "args": args });
        self.wire
            .as_mut()
            .expect("runner wire is open")
            .send(req)
            .await;
        let mut events = vec![];
        loop {
            let line = self.line().await;
            if line.get("event").is_some() {
                events.push(line);
            } else if line["id"] == id {
                return (line, events);
            }
        }
    }

    async fn ok(&mut self, window: &str, cmd: &str, args: Value) -> Value {
        let (line, _) = self.call(window, cmd, args).await;
        assert!(line.get("ok").is_some(), "{cmd}: {line}");
        line["ok"].clone()
    }

    async fn code(&mut self, window: &str, cmd: &str, args: Value) -> String {
        let (line, _) = self.call(window, cmd, args).await;
        line["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("{cmd} succeeded: {line}"))
            .to_string()
    }

    /// Sends one subscribing request (`channel: true`) and returns its answer; the stream's
    /// messages and event lines before it are skipped.
    async fn channel(&mut self, window: &str, cmd: &str, args: Value) -> Value {
        let id = self.next;
        self.next += 1;
        let req = json!({ "id": id, "window": window, "cmd": cmd, "args": args, "channel": true });
        self.wire
            .as_mut()
            .expect("runner wire is open")
            .send(req)
            .await;
        loop {
            let line = self.line().await;
            if line["id"] == id {
                assert!(line.get("ok").is_some(), "{cmd}: {line}");
                return line["ok"].clone();
            }
        }
    }

    async fn finish(mut self) {
        self.wire
            .take()
            .expect("runner wire is open")
            .finish()
            .await;
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        drop(self.wire.take());
        let _ = std::fs::remove_dir_all(&self.data_dir);
    }
}

#[tokio::test]
async fn real_core_answers_app_snapshot_from_main_and_refuses_a_settings_command_from_call_screen()
{
    let mut r = start().await;
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["window"],
        "main"
    );
    assert_eq!(
        r.code("call-screen", "settings_get", json!({})).await,
        "window_not_allowed"
    );
    r.finish().await;
}

#[tokio::test]
async fn scripted_hotkey_conflict_is_registered_by_the_real_core_at_startup() {
    let mut r = start_with(Options {
        fixture: true,
        fixed_clock: true,
        hotkey_conflict: Some(("Ctrl+Alt+Super+M".into(), "Zoom".into())),
        ..Options::default()
    })
    .await;

    let list = r.ok("settings", "hotkeys_list", json!({})).await;
    let binding = list["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|binding| binding["action"] == "mark_moment")
        .unwrap();
    assert_eq!(binding["shortcut"], "Ctrl+Alt+Super+M");
    assert_eq!(
        binding["status"],
        json!({"type": "conflict", "owner": "Zoom"})
    );
    let registered = list["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|binding| binding["action"] == "start_stop")
        .unwrap();
    assert_eq!(registered["status"]["type"], "registered");
    r.ok(
        "settings",
        "hotkey_set",
        json!({"action": "start_stop", "shortcut": null}),
    )
    .await;
    r.finish().await;
}

#[test]
fn hotkey_conflict_flag_parses_and_rejects_malformed_values() {
    let args = |value: &str| vec!["--hotkey-conflict".into(), value.into()];
    assert_eq!(
        Options::parse(&args("Ctrl+Alt+Super+M=Zoom"))
            .unwrap()
            .hotkey_conflict,
        Some(("Ctrl+Alt+Super+M".into(), "Zoom".into()))
    );
    for value in ["missing-owner", "=Zoom", "Ctrl+Alt+Super+M="] {
        assert!(Options::parse(&args(value)).is_err(), "accepted {value:?}");
    }
    assert!(Options::parse(&["--hotkey-conflict".into()]).is_err());
}

#[tokio::test]
async fn fixture_world_is_seeded_through_the_core() {
    let mut r = start().await;
    let settings = r.ok("settings", "settings_get", json!({})).await;
    assert_eq!(
        settings["general"]["ignored_apps"][0]["bundle_id"],
        "com.spotify.client"
    );
    let glossary = r.ok("settings", "glossary_list", json!({})).await;
    let fixture = serde_json::to_value(noter_protocol::fixtures::world().glossary).unwrap();
    assert_eq!(
        glossary["terms"].as_array().unwrap().len(),
        fixture["terms"].as_array().unwrap().len()
    );
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    assert!(
        setup["models"]["bundles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["state"] == "ready"),
        "{setup}"
    );
    assert_eq!(setup["call_display"], "dsp_studio");
    r.finish().await;
}

// W12
#[tokio::test]
async fn fail_next_fails_the_next_call_once() {
    let mut r = start().await;
    let args = json!({ "window": "settings", "cmd": "settings_get", "code": "storage_busy_retry", "detail": null });
    let (bad, _) = r.call("main", "harness.fail_next", args).await;
    assert_eq!(
        bad["error"]["code"], "invalid_input",
        "an unknown error code is refused"
    );
    r.ok(
        "main",
        "harness.fail_next",
        json!({ "window": "settings", "cmd": "settings_get", "code": "offline" }),
    )
    .await;
    assert_eq!(
        r.code("settings", "settings_get", json!({})).await,
        "offline"
    );
    r.ok("settings", "settings_get", json!({})).await;
    r.finish().await;
}

#[tokio::test]
async fn the_record_prompt_fit_reaches_the_scripted_native_layer() {
    let mut r = start().await;
    r.ok(
        "record-prompt",
        "window_fit",
        json!({ "width": 372, "height": 127 }),
    )
    .await;
    let calls = r.ok("main", "harness.surfaces", json!({})).await["calls"].clone();
    assert!(
        calls
            .as_array()
            .unwrap()
            .contains(&json!("fit_record_prompt 372x127")),
        "{calls}"
    );
    r.finish().await;
}

// W13
#[tokio::test]
async fn world_get_then_set_changes_nothing() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(events.is_empty(), "{events:?}");
    r.finish().await;
}

// W14
#[tokio::test]
async fn world_set_writes_owned_slices_through_the_core() {
    let mut r = start().await;
    let before = r.ok("settings", "settings_get", json!({})).await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    assert_eq!(before["menu_bar"]["title"], "none");
    world["settings"]["menu_bar"]["title"] = json!("elapsed_time");
    world["app"]["environment"]["online"] = json!(false);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    let names: Vec<&str> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"settings:changed") && names.contains(&"env:changed"),
        "{names:?}"
    );
    let after = r.ok("settings", "settings_get", json!({})).await;
    assert_eq!(after["rev"], before["rev"].as_u64().unwrap() + 1);
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["environment"]["online"],
        false
    );
    r.finish().await;
}

// cpt-noter-seq-agents-tune-council: the fixture's agents are the core's registry; world_set
// seeds a self-switch-off, and harness.agent_skill_missing deletes a skill file.
#[tokio::test]
async fn world_set_seeds_the_agents_and_a_skill_file_can_go_missing() {
    let mut r = start().await;
    let view = r.ok("main", "agents_get", json!({})).await;
    let fixture = r.ok("main", "harness.world_get", json!({})).await;
    let ids = |v: &Value| -> Vec<Value> {
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["id"].clone())
            .collect()
    };
    assert_eq!(ids(&view), ids(&fixture["agents"]));
    assert_eq!(
        view["agents"][0]["badge"],
        fixture["agents"]["agents"][0]["badge"]
    );
    let mut world = fixture.clone();
    world["agents"]["agents"][2]["status"] = json!({ "type": "switched_off", "call_type": "one_on_one", "after_calls": 10, "dismissed_pct": 82, "change_id": null, "acknowledged": false });
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let view = r.ok("main", "agents_get", json!({})).await;
    assert_eq!(view["agents"][2]["status"]["type"], "switched_off");
    assert_eq!(view["agents"][2]["status"]["call_type"], "one_on_one");
    let id = view["agents"][2]["id"].clone();
    r.ok(
        "main",
        "harness.agent_skill_missing",
        json!({ "agent_id": id }),
    )
    .await;
    let skill = r
        .ok("main", "agent_skill_get", json!({ "agent_id": id }))
        .await;
    assert_eq!(skill["missing"], true);
    let reset = r
        .ok("main", "agent_skill_reset", json!({ "agent_id": id }))
        .await;
    assert_eq!(reset["missing"], false);
    r.finish().await;
}

// The copilot flag (M4): `copilot.flag_on` turns `features.copilot` on and off on the real
// core (the fixture world has it on); the rest of the copilot status stays the copilot's own.
#[tokio::test]
async fn world_set_turns_the_copilot_flag_on_and_off() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    assert_eq!(
        world["copilot"]["flag_on"], true,
        "the fixture world has the copilot on"
    );
    assert_eq!(world["app"]["features"]["copilot"], true);
    assert_eq!(world["app"]["copilot"]["flag_on"], true);
    // On while on: nothing to do.
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    world["copilot"]["flag_on"] = json!(false);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(
        snap["features"]["copilot"], false,
        "the M1 specs turn it off"
    );
    assert_eq!(snap["copilot"]["flag_on"], false);
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    assert_eq!(world["copilot"]["flag_on"], false);
    world["copilot"]["flag_on"] = json!(true);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(snap["features"]["copilot"], true);
    assert_eq!(snap["copilot"]["flag_on"], true);
    // Any other copilot field is not the harness's to set yet.
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["copilot"]["single_agent"] = json!(!world["copilot"]["single_agent"].as_bool().unwrap());
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set["error"]["code"], "not_implemented", "{set}");
    assert!(
        set["error"]["message"]
            .as_str()
            .unwrap()
            .contains("copilot"),
        "{set}"
    );
    assert!(events.is_empty());
    r.finish().await;
}

// A card key another app holds (the settings story's warning): `copilot.card_keys.conflicts` is
// the harness's. The double holds the chords and the core registers the card keys again, so the
// value comes from the real registration path and `copilot:status` follows.
#[tokio::test]
async fn world_set_holds_card_keys_for_another_app_and_lets_them_go() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["copilot"]["card_keys"]["conflicts"] = json!(["Ctrl+Alt+Super+3"]);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    let status = |events: &[Value]| {
        events
            .iter()
            .rfind(|e| e["event"] == "copilot:status")
            .map(|e| e["payload"]["card_keys"]["conflicts"].clone())
    };
    assert_eq!(status(&events), Some(json!(["Ctrl+Alt+Super+3"])));
    let snap = r.ok("call-screen", "app_snapshot", json!({})).await;
    assert_eq!(
        snap["copilot"]["card_keys"]["conflicts"],
        json!(["Ctrl+Alt+Super+3"])
    );
    let press = json!({"call_id": "call_live", "key": 3});
    assert_eq!(
        r.ok("main", "harness.card_key", press.clone()).await,
        Value::Null
    );

    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["copilot"]["card_keys"]["conflicts"] = json!([]);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert_eq!(status(&events), Some(json!([])));
    let snap = r.ok("call-screen", "app_snapshot", json!({})).await;
    assert_eq!(snap["copilot"]["card_keys"]["conflicts"], json!([]));
    assert_eq!(
        r.ok("main", "harness.card_key", press).await["outcome"],
        "pinned"
    );
    r.finish().await;
}

// cpt-noter-seq-floating-panel-display-unplugged: the live clock can advance while the test
// reads and changes the displays.
#[tokio::test]
async fn changing_displays_keeps_the_live_cards_and_their_numbers() {
    let mut r = start().await;
    let args = json!({"call_id": "call_live"});
    let before = r
        .channel("call-screen", "cards_subscribe", args.clone())
        .await;
    let numbered = |snap: &Value| {
        snap["visible"]
            .as_array()
            .unwrap()
            .iter()
            .map(|card| (card["number"].clone(), card["id"].clone()))
            .collect::<Vec<_>>()
    };
    let expected = numbered(&before);
    assert!(expected.iter().any(|(number, _)| *number == json!(2)));

    r.ok("main", "harness.advance_clock", json!({"ms": 1000}))
        .await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let displays = world["app"]["environment"]["displays"]
        .as_array_mut()
        .unwrap();
    assert!(displays.len() > 1);
    displays.retain(|display| display["is_main"] == true);
    r.ok("main", "harness.advance_clock", json!({"ms": 1000}))
        .await;
    r.ok("main", "harness.world_set", json!({"world": world}))
        .await;
    let after = r.channel("call-screen", "cards_subscribe", args).await;
    assert_eq!(numbered(&after), expected);
    r.finish().await;
}

#[tokio::test]
async fn a_card_key_only_reaches_a_chord_the_core_registered() {
    let mut r = start().await;
    let dismiss = json!({"call_id": "call_live", "key": 2, "dismiss": true});
    assert_eq!(
        r.ok("main", "harness.card_key", dismiss.clone()).await,
        Value::Null
    );

    let settings = r.ok("settings", "settings_get", json!({})).await;
    let mut copilot = settings["copilot"].clone();
    copilot["dismiss_with_keys"] = json!(true);
    r.ok(
        "settings",
        "settings_update",
        json!({
            "rev": settings["rev"], "section": {"section": "copilot", "value": copilot}
        }),
    )
    .await;
    let result = r.ok("main", "harness.card_key", dismiss).await;
    assert_eq!(result["outcome"], "dismissed", "{result}");
    r.finish().await;
}

// cpt-noter-seq-call-screen-read-copilot-state, cpt-noter-seq-menu-bar-mute-copilot: the fixture's
// visible cards are on the live call's stack, a card key pins one, and world_set sets the status
// fields the stories read (budget at the cap, muted) and adds a card.
#[tokio::test]
async fn the_copilot_harness_controls_drive_the_real_core() {
    let mut r = start().await;
    let pinned = r
        .ok(
            "main",
            "harness.card_key",
            json!({ "call_id": "call_live", "key": 1 }),
        )
        .await;
    assert_eq!(pinned["outcome"], "pinned", "{pinned}");
    assert_eq!(pinned["mutation"]["card"]["state"], "pinned");
    let none = r
        .ok(
            "main",
            "harness.card_key",
            json!({ "window": "call-screen", "call_id": "call_live", "key": 1 }),
        )
        .await;
    assert_eq!(
        none["outcome"], "no_card",
        "number 1 is free once its card is pinned: {none}"
    );
    let bad = r
        .code(
            "main",
            "harness.card_key",
            json!({ "call_id": "call_live", "key": 4 }),
        )
        .await;
    assert_eq!(bad, "invalid_input");
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["copilot"]["budget"] =
        json!({ "spent_usd": 1.0, "cap_usd": 1.0, "level": "paused", "on_account": false });
    world["copilot"]["muted"] = json!({ "scope": { "type": "this_call" }, "until": null });
    let mut card = world["cards"][0].clone();
    card["id"] = json!("card_new");
    card["title"] = json!("Who owns the rollout plan?");
    world["cards"].as_array_mut().unwrap().push(card);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let copilot = r.ok("main", "app_snapshot", json!({})).await["copilot"].clone();
    assert_eq!(copilot["budget"]["level"], "paused", "{copilot}");
    assert_eq!(copilot["muted"]["scope"]["type"], "this_call");
    assert_eq!(copilot["listening"], world["copilot"]["listening"]);
    r.finish().await;
}

// cpt-noter-seq-call-screen-catch-up: a scripted council-tick answers Catch-up with a Catch-up
// card and an Answer that cites a line of this call; both reach the card stack, solicited.
#[tokio::test]
async fn a_scripted_tick_answers_catch_up_on_the_real_core() {
    let mut r = start().await;
    let card = |kind: &str, title: &str, cites: &str| {
        json!({
            "agent": "agt_architect", "kind": kind, "title": title, "body": null,
            "source": "this_call", "evidence_segment_ids": [cites], "evidence_chunk_ids": [],
            "jira_key": null, "confidence": 0.9, "reason": "asked", "lang": "en"
        })
    };
    let output = json!({ "cards": [
        card("catch_up", "Being asked now: who owns the drawer width?", "trigger"),
        card("answer", "Dmitri owns the drawer width", "seg_live_008"),
    ]});
    r.ok(
        "main",
        "harness.llm_next",
        json!({ "skill": "council-tick", "output": output }),
    )
    .await;
    r.ok(
        "call-screen",
        "copilot_catch_up",
        json!({ "call_id": "call_live" }),
    )
    .await;
    let mut visible = Value::Null;
    for _ in 0..50 {
        let snap = r
            .channel(
                "call-screen",
                "cards_subscribe",
                json!({ "call_id": "call_live" }),
            )
            .await;
        visible = snap["visible"].clone();
        let titles: Vec<&str> = (visible.as_array().into_iter().flatten())
            .filter_map(|c| c["title"].as_str())
            .collect();
        if titles.contains(&"Dmitri owns the drawer width") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let find = |t: &str| {
        (visible.as_array().into_iter().flatten())
            .find(|c| c["title"] == t)
            .cloned()
            .unwrap_or_else(|| panic!("{t} not admitted: {visible}"))
    };
    let catch_up = find("Being asked now: who owns the drawer width?");
    assert_eq!(catch_up["kind"], "catch_up");
    assert_eq!(catch_up["solicited"], true);
    let answer = find("Dmitri owns the drawer width");
    assert_eq!(answer["kind"], "answer");
    assert_eq!(answer["provenance"]["type"], "this_call", "{answer}");
    r.finish().await;
}

// cpt-noter-seq-call-screen-read-copilot-state: moving the clock past the 90 s display time
// expires the cards now, and harness.copilot_tick starts an unsolicited tick the script answers.
#[tokio::test]
async fn the_clock_expires_cards_and_a_tick_starts_on_request() {
    let mut r = start().await;
    let visible = |snap: &Value| snap["visible"].as_array().map_or(0, Vec::len);
    let before = r
        .channel(
            "call-screen",
            "cards_subscribe",
            json!({ "call_id": "call_live" }),
        )
        .await;
    assert!(visible(&before) > 0, "{before}");
    r.ok("main", "harness.advance_clock", json!({ "ms": 91_000 }))
        .await;
    let after = r
        .channel(
            "call-screen",
            "cards_subscribe",
            json!({ "call_id": "call_live" }),
        )
        .await;
    assert_eq!(visible(&after), 0, "{after}");
    let card = json!({
        "agent": "agt_architect", "kind": "ask", "title": "Who signs off the drawer copy?",
        "body": null, "source": "this_call", "evidence_segment_ids": ["trigger"],
        "evidence_chunk_ids": [], "jira_key": null, "confidence": 0.9, "reason": "open",
        "lang": "en"
    });
    r.ok(
        "main",
        "harness.llm_next",
        json!({ "skill": "council-tick", "output": { "cards": [card] } }),
    )
    .await;
    r.ok("main", "harness.copilot_tick", json!({})).await;
    let mut titles = vec![];
    for _ in 0..50 {
        let snap = r
            .channel(
                "call-screen",
                "cards_subscribe",
                json!({ "call_id": "call_live" }),
            )
            .await;
        titles = (snap["visible"].as_array().into_iter().flatten())
            .filter_map(|c| c["title"].as_str().map(str::to_string))
            .collect();
        if !titles.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(titles, vec!["Who signs off the drawer copy?".to_string()]);
    r.finish().await;
}

#[tokio::test]
async fn world_set_refuses_a_slice_no_service_owns_yet() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["ask_threads"] = json!([]);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set["error"]["code"], "not_implemented");
    assert!(
        set["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ask_threads"),
        "{set}"
    );
    assert!(
        events.is_empty(),
        "nothing is applied when a slice is refused"
    );
    r.finish().await;
}

#[tokio::test]
async fn the_fixture_calls_are_rows_the_library_serves_and_world_set_owns_them() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let ids: Vec<_> = world["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].clone())
        .collect();
    assert_eq!(ids, [json!("call_live"), json!("call_backend")]);
    assert_eq!(
        world["call_details"][0]["speakers"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(
        world["call_types"]["call_types"].as_array().unwrap().len(),
        8
    );
    let mut empty = world.clone();
    empty["calls"] = json!([]);
    empty["call_details"] = json!([]);
    r.ok("main", "harness.world_set", json!({ "world": empty }))
        .await;
    let after = r.ok("main", "harness.world_get", json!({})).await;
    assert_eq!(after["calls"], json!([]));
    r.finish().await;
}

#[tokio::test]
async fn an_item_the_fixture_user_owns_is_yours() {
    let mut r = start().await;
    let mine = r
        .ok("main", "item_get", json!({ "item_id": "itm_token" }))
        .await;
    assert_eq!(mine["item"]["owner"]["is_you"], json!(true));
    assert_eq!(mine["item"]["owed"], json!("by_you"));
    let anna = r
        .ok("main", "item_get", json!({ "item_id": "itm_spec" }))
        .await;
    assert_eq!(anna["item"]["owner"]["is_you"], json!(false));
    r.finish().await;
}

#[tokio::test]
async fn world_set_rereads_the_models_folder_for_the_bundles_it_changes() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let bundles = &mut world["app"]["setup"]["models"]["bundles"];
    bundles[0]["state"] = json!("pending");
    bundles[0]["done_mb"] = json!(0);
    world["app"]["setup"]["models"]["done_mb"] = json!(3);
    let set = r
        .ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set, json!({}));
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    assert_eq!(setup["models"]["bundles"][0]["state"], "pending");
    assert_eq!(setup["models"]["bundles"][1]["state"], "ready");
    r.finish().await;
}

#[tokio::test]
async fn the_scripted_engine_lets_the_self_test_pass() {
    let mut r = start().await;
    let id = r.next;
    r.next += 1;
    let req = json!({ "id": id, "window": "settings", "cmd": "self_test_run", "args": { "play_clip": false }, "channel": true });
    r.wire
        .as_mut()
        .expect("runner wire is open")
        .send(req)
        .await;
    let mut seen = vec![];
    loop {
        let line = r.line().await;
        seen.push(
            line["message"]["event"]["type"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        );
        if line["event"] == "setup:changed" && line["payload"]["self_test"]["type"] == "passed" {
            break;
        }
    }
    assert!(seen.iter().any(|t| t == "passed"), "{seen:?}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_seeds_the_self_test_state() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["setup"]["self_test"] = json!({ "type": "passed", "at": 1_700_000_000_000_u64 });
    world["app"]["setup"]["detection_enabled"] = json!(true); // the detection rule follows a pass
    let set = r
        .ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set, json!({}));
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    assert_eq!(setup["self_test"]["type"], "passed");
    r.finish().await;
}

#[tokio::test]
async fn an_external_grant_is_read_again_after_world_set() {
    let mut r = start().await;
    let set_mic = |world: &mut Value, state: &str| {
        for path in ["setup", "environment"] {
            for row in world["app"][path]["permissions"].as_array_mut().unwrap() {
                if row["kind"] == "microphone" {
                    row["state"] = json!(state);
                }
            }
        }
    };
    let mic = |setup: &Value| {
        setup["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["kind"] == "microphone")
            .unwrap()["state"]
            .clone()
    };
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    set_mic(&mut world, "denied");
    r.ok(
        "main",
        "harness.world_set",
        json!({ "world": world.clone() }),
    )
    .await;
    assert_eq!(
        mic(&r.ok("first-run", "setup_status", json!({})).await),
        "denied"
    );
    set_mic(&mut world, "granted");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(
        mic(&r.ok("first-run", "setup_status", json!({})).await),
        "granted"
    );
    r.finish().await;
}

#[tokio::test]
async fn silent_system_audio_remains_unverified_on_repeated_checks() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    for path in ["setup", "environment"] {
        for row in world["app"][path]["permissions"].as_array_mut().unwrap() {
            if row["kind"] == "system_audio" {
                row["state"] = json!("denied");
            }
        }
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    for _ in 0..2 {
        assert_eq!(
            r.ok(
                "first-run",
                "permission_request",
                json!({ "kind": "system_audio" })
            )
            .await["state"],
            "not_asked"
        );
    }
    r.finish().await;
}

#[tokio::test]
async fn world_set_models_ignore_sizes_and_progress_the_core_derives() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for b in world["app"]["setup"]["models"]["bundles"]
        .as_array_mut()
        .unwrap()
    {
        b["state"] = json!("pending");
        b["size_mb"] = json!(2100); // a preset's real sizes: the harness serves tiny bundles
        b["done_mb"] = json!(0);
    }
    world["app"]["environment"]["online"] = json!(false);
    world["app"]["setup"]["models"]["total_mb"] = json!(8400);
    world["app"]["setup"]["models"]["done_mb"] = json!(0);
    let set = r
        .ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set, json!({}));
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    assert!(setup["models"]["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .all(|b| b["state"] == "pending"));
    r.finish().await;
}

#[tokio::test]
async fn a_download_that_resumes_online_is_not_world_set_drift() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for b in world["app"]["setup"]["models"]["bundles"]
        .as_array_mut()
        .unwrap()
    {
        b["state"] = json!("pending");
    }
    world["app"]["environment"]["online"] = json!(false);
    r.ok(
        "main",
        "harness.world_set",
        json!({ "world": world.clone() }),
    )
    .await;
    let code = r
        .code("first-run", "models_download", json!({ "action": "start" }))
        .await;
    assert_eq!(code, "offline");
    // back online: the core starts the download itself, the world still says pending
    world["app"]["environment"]["online"] = json!(true);
    let set = r
        .ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set, json!({}));
    r.finish().await;
}

/// The world with every bundle pending, the harness serving big enough bundles to show progress.
async fn pending_models(r: &mut Runner) {
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for b in world["app"]["setup"]["models"]["bundles"]
        .as_array_mut()
        .unwrap()
    {
        b["state"] = json!("pending");
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
}

async fn speech_model(r: &mut Runner) -> Value {
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    setup["models"]["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["required_for_capture"] == true)
        .unwrap()
        .clone()
}

async fn until_speech(r: &mut Runner, ok: impl Fn(&Value) -> bool) -> Value {
    let mut model = json!({});
    for _ in 0..200 {
        model = speech_model(r).await;
        if ok(&model) {
            return model;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the speech model never got there: {model}");
}

#[tokio::test]
async fn hold_next_download_stops_at_the_fraction_until_released() {
    let mut r = start().await;
    pending_models(&mut r).await;
    r.ok(
        "main",
        "harness.hold_next_download",
        json!({ "at_percent": 50 }),
    )
    .await;
    r.ok("first-run", "models_download", json!({ "action": "start" }))
        .await;
    let held = until_speech(&mut r, |m| {
        m["done_mb"].as_u64().unwrap_or(0) >= m["size_mb"].as_u64().unwrap_or(u64::MAX) / 2
    })
    .await;
    assert_eq!(held["state"], "downloading", "{held}");
    assert!(held["done_mb"].as_u64().unwrap() < held["size_mb"].as_u64().unwrap());
    assert_eq!(held["done_mb"], held["size_mb"].as_u64().unwrap() / 2);
    r.ok("main", "harness.release_download", json!({})).await;
    let done = until_speech(&mut r, |m| m["state"] == "ready").await;
    assert_eq!(done["done_mb"], done["size_mb"]);
    r.finish().await;
}

#[tokio::test]
async fn a_release_before_the_fetch_starts_is_not_lost() {
    let mut r = start().await;
    pending_models(&mut r).await;
    r.ok(
        "main",
        "harness.hold_next_download",
        json!({ "at_percent": 50 }),
    )
    .await;
    r.ok("main", "harness.release_download", json!({})).await;
    r.ok("first-run", "models_download", json!({ "action": "start" }))
        .await;
    let done = until_speech(&mut r, |m| m["state"] == "ready").await;
    assert_eq!(done["done_mb"], done["size_mb"]);
    r.finish().await;
}

#[tokio::test]
async fn pausing_a_held_download_leaves_it_paused_with_its_progress() {
    let mut r = start().await;
    pending_models(&mut r).await;
    r.ok(
        "main",
        "harness.hold_next_download",
        json!({ "at_percent": 50 }),
    )
    .await;
    r.ok("first-run", "models_download", json!({ "action": "start" }))
        .await;
    until_speech(&mut r, |m| m["done_mb"].as_u64().unwrap_or(0) >= 1).await;
    r.ok("first-run", "models_download", json!({ "action": "pause" }))
        .await;
    let paused = until_speech(&mut r, |m| m["state"] == "paused").await;
    assert!(paused["done_mb"].as_u64().unwrap() >= 1, "{paused}");
    r.finish().await;
}

#[tokio::test]
async fn an_allowed_notifications_prompt_shows_in_the_environment() {
    let mut r = start().await;
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["environment"]["notifications"],
        "not_determined"
    );
    let (reply, events) = r
        .call(
            "main",
            "permission_request",
            json!({ "kind": "notifications" }),
        )
        .await;
    assert_eq!(reply["ok"]["state"], "granted", "{reply}");
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "env:changed" && e["payload"]["notifications"] == "authorized"),
        "{events:?}"
    );
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["environment"]["notifications"],
        "authorized"
    );
    r.finish().await;
}

#[tokio::test]
async fn a_native_permission_failure_reaches_the_core_as_permission_denied() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.native_fail",
        json!({ "op": "permission_request", "code": "permission_denied" }),
    )
    .await;
    assert_eq!(
        r.code(
            "settings",
            "permission_request",
            json!({ "kind": "notifications" }),
        )
        .await,
        "permission_denied"
    );
    let environment = r.ok("main", "app_snapshot", json!({})).await["environment"].clone();
    assert_eq!(environment["notifications"], "denied");
    r.finish().await;
}

#[tokio::test]
async fn a_native_login_item_failure_is_logged_and_the_core_keeps_serving() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.native_fail",
        json!({ "op": "set_login_item", "code": "offline" }),
    )
    .await;
    let settings = r.ok("settings", "settings_get", json!({})).await;
    let mut general = settings["general"].clone();
    general["launch_at_login"] = json!(true);
    r.ok(
        "settings",
        "settings_update",
        json!({ "rev": settings["rev"], "section": { "section": "general", "value": general } }),
    )
    .await;
    let data = r.ok("main", "harness.data_dir", json!({})).await;
    let log = std::fs::read_to_string(
        std::path::PathBuf::from(data["path"].as_str().unwrap()).join("logs/noter.log"),
    )
    .unwrap();
    assert!(
        log.lines().any(|line| {
            let row: Value = serde_json::from_str(line).unwrap();
            row["level"] == "warn" && row["module"] == "first_run"
        }),
        "the core logs the typed native failure: {log}"
    );
    let snapshot = r.ok("main", "app_snapshot", json!({})).await;
    assert!(snapshot["contract_version"].is_string(), "{snapshot}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_changes_the_free_disk_and_the_notifications_state() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["environment"]["disk_free_mb"] = json!(300);
    world["app"]["environment"]["notifications"] = json!("denied");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(snap["environment"]["disk_free_mb"], 300);
    assert_eq!(snap["environment"]["notifications"], "denied");
    r.finish().await;
}

#[tokio::test]
async fn corrupt_next_download_fails_one_check_then_the_retry_passes() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for b in world["app"]["setup"]["models"]["bundles"]
        .as_array_mut()
        .unwrap()
    {
        b["state"] = json!("pending");
        b["done_mb"] = json!(0);
    }
    world["app"]["setup"]["models"]["done_mb"] = json!(0);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    r.ok("main", "harness.corrupt_next_download", json!({}))
        .await;
    r.ok("first-run", "models_download", json!({ "action": "start" }))
        .await;
    let required_state = |setup: &Value| {
        setup["models"]["bundles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["required_for_capture"] == true)
            .unwrap()["state"]
            .clone()
    };
    let mut setup = json!({});
    for _ in 0..100 {
        setup = r.ok("first-run", "setup_status", json!({})).await;
        if required_state(&setup) == "checksum_failed" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(required_state(&setup), "checksum_failed", "{setup}");
    r.ok("first-run", "models_download", json!({ "action": "retry" }))
        .await;
    for _ in 0..100 {
        setup = r.ok("first-run", "setup_status", json!({})).await;
        if required_state(&setup) == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(required_state(&setup), "ready", "{setup}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_refuses_derived_setup_fields_the_core_would_compute_otherwise() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let complete = world["app"]["setup"]["complete"].as_bool().unwrap();
    world["app"]["setup"]["complete"] = json!(!complete);
    let (set, _) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set["error"]["code"], "invalid_input", "{set}");
    assert!(
        set["error"]["message"]
            .as_str()
            .unwrap()
            .contains("app.setup.complete"),
        "{set}"
    );
    r.finish().await;
}

#[tokio::test]
async fn the_fixture_seeds_every_setup_step_including_assistants() {
    let mut r = start().await;
    let setup = r.ok("first-run", "setup_status", json!({})).await;
    let fixture = serde_json::to_value(noter_protocol::fixtures::world().app.setup.steps).unwrap();
    assert_eq!(
        setup["steps"], fixture,
        "D10: the core accepts every fixture step"
    );
    r.finish().await;
}

#[tokio::test]
async fn update_install_answers_and_the_harness_keeps_serving() {
    let mut r = start().await;
    assert_eq!(
        r.code("settings", "update_install", json!({})).await,
        "not_found"
    );
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["environment"]["update"] =
        json!({ "version": "1.0.1", "notes_md": "Fixes.", "ready": true });
    world["app"]["banners"]["banners"] = json!([{ "type": "update_ready", "version": "1.0.1" }]);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let capture = r.ok("main", "app_snapshot", json!({})).await["capture"].clone();
    if capture["call_id"].is_string() {
        let stop = r
            .call(
                "main",
                "capture_stop",
                json!({ "call_id": capture["call_id"] }),
            )
            .await
            .0;
        assert!(stop.get("ok").is_some(), "{stop}");
    }
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["banners"]["banners"][0]["type"],
        "update_ready"
    );
    r.ok(
        "main",
        "harness.native_fail",
        json!({ "op": "updater_install", "code": "offline" }),
    )
    .await;
    assert_eq!(
        r.code("settings", "update_install", json!({})).await,
        "offline"
    );
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["banners"]["banners"][0]["type"],
        "update_ready",
        "a failed updater leaves the harness core serving with its update ready"
    );
    r.finish().await;
}

// M1-D3: the outside world moves the Mac's output route and its free disk.
#[tokio::test]
async fn set_output_route_switches_the_route_the_core_reports() {
    let mut r = start().await;
    let (set, events) = r
        .call(
            "main",
            "harness.set_output_route",
            json!({ "route": "speakers", "output_device": null }),
        )
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events.iter().any(|e| e["event"] == "env:changed"),
        "{events:?}"
    );
    let env = r.ok("main", "app_snapshot", json!({})).await["environment"].clone();
    assert_eq!(env["output_route"], "speakers");
    assert_eq!(env["output_device"], json!(null));
    let (bad, _) = r
        .call(
            "main",
            "harness.set_output_route",
            json!({ "route": "radio" }),
        )
        .await;
    assert_eq!(bad["error"]["code"], "invalid_input");
    r.finish().await;
}

#[tokio::test]
async fn set_free_disk_changes_the_free_space_the_core_reports() {
    let mut r = start().await;
    let (set, events) = r
        .call("main", "harness.set_free_disk", json!({ "mb": 300 }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events.iter().any(|e| e["event"] == "env:changed"),
        "{events:?}"
    );
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["environment"]["disk_free_mb"],
        300
    );
    let (bad, _) = r.call("main", "harness.set_free_disk", json!({})).await;
    assert_eq!(bad["error"]["code"], "invalid_input");
    r.finish().await;
}

#[tokio::test]
async fn data_dir_names_the_folder_the_running_core_keeps_its_database_in() {
    let mut r = start().await;
    let shown = r.ok("main", "harness.data_dir", json!({})).await;
    let path = std::path::PathBuf::from(shown["path"].as_str().expect("a path"));
    assert!(path.join("noter.db").is_file(), "{path:?}");
    r.finish().await;
}

#[tokio::test]
async fn dropping_a_runner_removes_its_harness_data_directory() {
    let r = start().await;
    let path = r.data_dir.clone();
    assert!(path.join("noter.db").is_file(), "{path:?}");
    drop(r);
    assert!(
        !path.exists(),
        "Runner leaked its harness directory: {path:?}"
    );
}

// W15
#[tokio::test]
async fn push_reaches_the_running_self_test_as_an_engine_fact() {
    let mut r = start().await;
    r.ok("main", "harness.hold_next_self_test", json!({})).await;
    let id = r.next;
    r.next += 1;
    let req = json!({ "id": id, "window": "settings", "cmd": "self_test_run", "args": { "play_clip": false }, "channel": true });
    r.wire
        .as_mut()
        .expect("runner wire is open")
        .send(req)
        .await;
    // The held script cannot report its own result, so this injected event controls the outcome.
    let push = r
        .call(
            "main",
            "harness.push",
            json!({ "cmd": "self_test_run", "body": { "event": { "type": "failed", "reason": { "type": "one_stream_silent", "channel": "sys" } } } }),
        )
        .await;
    assert!(push.0.get("ok").is_some(), "{push:?}");
    let mut failed = push
        .1
        .iter()
        .find(|line| {
            line["event"] == "setup:changed" && line["payload"]["self_test"]["type"] == "failed"
        })
        .map(|line| line["payload"]["self_test"].clone());
    while failed.is_none() {
        let line = r.line().await;
        if line["event"] == "setup:changed" && line["payload"]["self_test"]["type"] == "failed" {
            failed = Some(line["payload"]["self_test"].clone());
        }
    }
    let failed = failed.unwrap();
    assert_eq!(failed["type"], "failed", "{failed}");
    assert_eq!(failed["reason"]["type"], "one_stream_silent");
    assert_eq!(failed["reason"]["channel"], "sys");
    r.finish().await;
}

#[tokio::test]
async fn system_audio_permission_probes_never_interrupt_a_live_capture() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for path in ["setup", "environment"] {
        for row in world["app"][path]["permissions"].as_array_mut().unwrap() {
            if row["kind"] == "system_audio" {
                row["state"] = json!("denied");
            }
        }
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let (reply, _) = r
        .call(
            "first-run",
            "permission_request",
            json!({ "kind": "system_audio" }),
        )
        .await;
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    assert_eq!(
        r.ok("main", "app_snapshot", json!({})).await["capture"]["phase"],
        "recording"
    );
    r.finish().await;
}

#[tokio::test]
async fn engine_fact_reaches_a_running_engine_and_kill_is_accepted() {
    let mut r = start().await;
    without_detection(&mut r).await;
    let fact =
        json!({ "event": { "type": "levels", "call_id": null, "mic_db": -30.0, "sys_db": -30.0 } });
    // No command has started the engine yet.
    let (idle, _) = r.call("main", "harness.engine_fact", fact.clone()).await;
    assert_eq!(idle["ok"]["delivered"], false, "{idle}");
    let id = r.next;
    r.next += 1;
    let req = json!({ "id": id, "window": "settings", "cmd": "self_test_run", "args": { "play_clip": false }, "channel": true });
    r.wire
        .as_mut()
        .expect("runner wire is open")
        .send(req)
        .await;
    let mut delivered = json!(false);
    for _ in 0..50 {
        let (fact, _) = r.call("main", "harness.engine_fact", fact.clone()).await;
        delivered = fact["ok"]["delivered"].clone();
        if delivered == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(delivered, true);
    let (bad, _) = r.call("main", "harness.engine_fact", json!({})).await;
    assert_eq!(bad["error"]["code"], "invalid_input");
    let (kill, _) = r.call("main", "harness.engine_kill", json!({})).await;
    assert!(kill.get("ok").is_some(), "{kill}");
    r.finish().await;
}

#[tokio::test]
async fn capture_runs_on_the_real_core_and_the_scripted_surfaces_record_what_was_shown() {
    let mut r = start().await;
    // The fixture world records its live call; the test starts from idle.
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    // Windows only: the tray model is redrawn on every capture change.
    let windows = |shown: Value| -> Vec<String> {
        shown["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c.as_str().filter(|c| !c.starts_with("set_tray")))
            .map(String::from)
            .collect()
    };
    // Boot seeded the fixture's live call with its window up; the idle world took it down.
    let shown = r.ok("main", "harness.surfaces", json!({})).await;
    let before = windows(shown);
    assert_eq!(
        before,
        ["open_call_window_inactive", "hide_call_window"],
        "{before:?}"
    );
    // The scripted engine answers the session: the start records and the call window opens.
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({ "source": "today", "sensitive": false }),
        )
        .await;
    assert_eq!(started["phase"], "recording");
    let call_id = started["call_id"].clone();
    let stopped = r
        .ok("main", "capture_stop", json!({ "call_id": call_id }))
        .await;
    assert_eq!(stopped["phase"], "stopped");
    let shown = r.ok("main", "harness.surfaces", json!({})).await;
    let windows = windows(shown);
    assert_eq!(windows.len(), before.len() + 1, "{windows:?}");
    assert!(windows[2] == "open_call_window_inactive", "{windows:?}");
    r.finish().await;
}

// cpt-noter-seq-core-call-end-outputs
#[tokio::test]
async fn cpt_noter_seq_core_call_end_outputs_detects_the_type_at_stop_on_battery() {
    let mut r = start_with(Options {
        fixture: true,
        scenario: Some("idle".into()),
        battery: true,
        ..Options::default()
    })
    .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({"source": "today", "sensitive": false}),
        )
        .await;
    let call = json!({"call_id": started["call_id"]});
    let detail = r.ok("main", "call_get", call.clone()).await;
    r.ok(
        "main",
        "call_update",
        json!({
            "call_id": started["call_id"], "rev": detail["call"]["rev"],
            "title": "Product demo"
        }),
    )
    .await;
    r.ok("main", "capture_stop", call.clone()).await;
    let stopped = r.ok("main", "call_get", call).await;
    assert_eq!(stopped["call"]["call_type"], "presentation_demo");
    r.finish().await;
}

// cpt-noter-seq-core-call-end-outputs
#[tokio::test]
async fn cpt_noter_seq_core_call_end_outputs_detects_an_untitled_sensitive_call_from_speech() {
    let mut r = start_with(Options {
        fixture: true,
        scenario: Some("idle".into()),
        battery: true,
        ..Options::default()
    })
    .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({"source": "hotkey", "sensitive": true}),
        )
        .await;
    let id = &started["call_id"];
    let mut line =
        r.ok("main", "harness.world_get", json!({})).await["transcripts"][0]["segments"][0].clone();
    line["call_id"] = id.clone();
    line["id"] = json!("seg_outage");
    line["state"] = json!("confirmed");
    line["text"] = json!("Welcome to the incident bridge.");
    r.ok(
        "main",
        "harness.push",
        json!({
            "cmd": "transcript_subscribe",
            "body": {"event": {"type": "confirmed", "segment": line}}
        }),
    )
    .await;
    r.ok("main", "capture_stop", json!({"call_id": id})).await;
    let detail = r.ok("main", "call_get", json!({"call_id": id})).await;
    assert_eq!(detail["call"]["call_type"], "incident");
    r.finish().await;
}

// TL-13: with no `--llm-script` the scripted runtime answers the post-call skill with its
// built-in valid output, so a real-core call goes from `capture_stop` to its outputs.
#[tokio::test]
async fn a_stopped_call_gets_its_outputs_from_the_scripted_runtime_without_a_script() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({ "source": "today", "sensitive": false }),
        )
        .await;
    let call_id = started["call_id"].clone();
    r.ok("main", "capture_stop", json!({ "call_id": call_id }))
        .await;
    let mut outputs = Value::Null;
    for _ in 0..250 {
        outputs = r
            .ok("main", "outputs_get", json!({ "call_id": call_id }))
            .await;
        if outputs["status"] == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(outputs["status"], "ready", "{outputs}");
    assert_eq!(outputs["sections"][0]["kind"], "summary");
    let call = r
        .ok("main", "call_get", json!({ "call_id": call_id }))
        .await;
    assert_eq!(call["call"]["status"], "ready", "{call}");
    r.finish().await;
}

#[tokio::test]
async fn the_fixture_outputs_are_seeded_as_summary_rows() {
    let mut r = start().await;
    let outputs = r
        .ok("main", "outputs_get", json!({ "call_id": "call_backend" }))
        .await;
    let summary = &outputs["sections"][0];
    assert_eq!(summary["kind"], "summary");
    assert_eq!(summary["summary_id"], "sum_backend");
    assert_eq!(summary["rev"], 2);
    assert_eq!(summary["version_count"], 2);
    assert_eq!(summary["writer"]["runtime"], "claude_api_key");
    assert_eq!(summary["writer"]["model"], "claude-sonnet");
    assert!(summary["body_md"]
        .as_str()
        .unwrap()
        .starts_with("Backend and QA aligned"));
    let versions = r
        .ok(
            "main",
            "output_versions",
            json!({ "summary_id": "sum_backend" }),
        )
        .await;
    assert_eq!(versions["versions"].as_array().unwrap().len(), 2);
    r.finish().await;
}

#[tokio::test]
async fn a_capture_seeded_through_world_set_shows_the_call_window() {
    let mut r = start().await;
    // The fixture's live call was seeded at boot: its window is up, as after `capture_start`.
    let state = r.ok("call-screen", "window_call_state", json!({})).await;
    assert_eq!(state["visible"], true, "{state}");
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events.iter().any(|e| e["event"] == "window:call"),
        "{events:?}"
    );
    let state = r.ok("call-screen", "window_call_state", json!({})).await;
    assert_eq!(state["visible"], false, "{state}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_sets_the_degraded_set() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    // The core's own states (setup incomplete, refused hotkeys) stay as it computes them.
    let own: Vec<Value> = world["app"]["degraded"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| {
            matches!(
                s["type"].as_str(),
                Some("setup_incomplete" | "hotkey_not_registered")
            )
        })
        .cloned()
        .collect();
    // With the self-test not run, the core computes setup incomplete itself (the fixture's passed).
    world["app"]["setup"]["self_test"] = json!({ "type": "not_run" });
    world["app"]["setup"]["detection_enabled"] = json!(false);
    world["app"]["degraded"]["states"] = json!([{ "type": "disk_low", "free_mb": 1024 }]);
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events.iter().any(|e| e["event"] == "degraded:changed"),
        "{events:?}"
    );
    let states = r.ok("main", "app_snapshot", json!({})).await["degraded"]["states"].clone();
    let mut expected = vec![json!({ "type": "disk_low", "free_mb": 1024 })];
    expected.extend(own);
    expected.push(json!({ "type": "setup_incomplete" }));
    let states = states.as_array().unwrap();
    assert_eq!(states.len(), expected.len(), "{states:?}");
    assert!(expected.iter().all(|e| states.contains(e)), "{states:?}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_switches_to_local_through_the_degraded_set_and_privacy_follows() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["degraded"]["states"] = json!([{
        "type": "switched_to_local", "call_id": null, "reason": "offline", "retry_at": null
    }]);
    world["app"]["privacy"]["effective"] = json!("switched_to_local");
    let (set, events) = r
        .call(
            "main",
            "harness.world_set",
            json!({ "world": world.clone() }),
        )
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "privacy:changed"
                && e["payload"]["effective"] == "switched_to_local"),
        "{events:?}"
    );
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(snap["privacy"]["effective"], "switched_to_local");
    // Back online: the effective mode is the chosen one again.
    world["app"]["degraded"]["states"] = json!([]);
    world["app"]["privacy"]["effective"] = json!("cloud_redacted");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(snap["privacy"]["effective"], "cloud_redacted");
    r.finish().await;
}

#[tokio::test]
async fn world_set_refuses_a_privacy_the_core_would_not_derive() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["privacy"]["effective"] = json!("switched_to_local");
    let (set, _) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert_eq!(set["error"]["code"], "invalid_input", "{set}");
    assert!(
        set["error"]["message"]
            .as_str()
            .unwrap()
            .contains("app.privacy"),
        "{set}"
    );
    r.finish().await;
}

#[tokio::test]
async fn reseeding_the_calls_leaves_no_change_the_user_never_made() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    // Any change to the calls re-seeds them all.
    world["calls"][0]["title"] = json!("Renamed by the world");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let page = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "all" }, "actor": "all", "page": {} }),
        )
        .await;
    assert!(
        page["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["summary"] != "harness world_set"),
        "{page}"
    );
    r.finish().await;
}

#[tokio::test]
async fn world_set_adds_change_rows_the_core_lists_and_undoes() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let call = world["calls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "call_backend")
        .unwrap()
        .clone();
    let row = |id: &str, field: &str, before: &str, after: &Value| {
        json!({
            "id": id, "batch_id": "bat_seeded", "batch_size": 2, "at": world["now"],
            "actor": { "type": "job", "job_id": "job_reconcile", "name": "Reconcile" },
            "entity": { "kind": "call", "id": "call_backend", "label": call["title"] },
            "field": field, "before": before, "after": after, "summary": "Renamed by a job",
            "reason": "Calendar title", "evidence": [], "confidence": "high",
            "status": "applied", "undoable": true, "redoable": false
        })
    };
    let rows = [
        row("chg_seeded_title", "title", "Old title", &call["title"]),
        row(
            "chg_seeded_type",
            "call_type",
            "planning",
            &call["call_type"],
        ),
    ];
    world["changes"].as_array_mut().unwrap().extend(rows);
    let (set, _) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    let page = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "call", "call_id": "call_backend" }, "actor": "jobs", "page": {} }),
        )
        .await;
    let seeded: Vec<&Value> = page["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["batch_id"] == "bat_seeded")
        .collect();
    assert_eq!(seeded.len(), 2, "{page}");
    assert_eq!(seeded[0]["batch_size"], 2);
    assert_eq!(seeded[0]["actor"]["job_id"], "job_reconcile");
    let undone = r
        .ok(
            "main",
            "change_undo",
            json!({ "target": { "type": "batch", "batch_id": "bat_seeded" } }),
        )
        .await;
    assert_eq!(undone["undone"], 2, "{undone}");
    let back = r
        .ok("main", "call_get", json!({ "call_id": "call_backend" }))
        .await;
    assert_eq!(back["call"]["title"], "Old title");
    r.finish().await;
}

#[tokio::test]
async fn world_set_puts_todays_events_in_the_calendar_the_core_reads() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    // The core's clock is the fixture's `now`.
    let now = world["now"].as_i64().unwrap();
    world["today"]["today"] = json!([{
        "event_id": "evt_seeded", "title": "Seeded sync", "starts_at": now + 60_000,
        "ends_at": now + 120_000, "platform": "zoom", "sensitive": false, "call_id": null,
        "last_time": null, "items": [], "questions": [], "handed_off": [], "open_count": 0,
        "attendees": [{ "person": null, "name": "Dmitri S.", "email": "dmitri@example.com" }]
    }]);
    world["today"]["this_week"] = json!([]);
    let (set, _) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    let today = r.ok("main", "today_get", json!({})).await;
    let cards: Vec<Value> = today["today"]
        .as_array()
        .unwrap()
        .iter()
        .chain(today["this_week"].as_array().unwrap())
        .cloned()
        .collect();
    assert!(
        cards
            .iter()
            .any(|c| c["event_id"] == "evt_seeded" && c["title"] == "Seeded sync"),
        "{today}"
    );
    r.finish().await;
}

#[tokio::test]
async fn capture_start_uses_overlapping_calendar_attendees_as_participants() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let now = world["now"].as_i64().unwrap();
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = Value::Null;
    world["today"]["today"] = json!([{
        "event_id": "evt_overlap",
        "title": "Seeded overlapping meeting",
        "starts_at": now - 60_000,
        "ends_at": now + 60_000,
        "platform": "zoom",
        "sensitive": false,
        "call_id": null,
        "last_time": null,
        "items": [],
        "questions": [],
        "handed_off": [],
        "open_count": 0,
        "attendees": [{ "person": null, "name": "Dmitri S.", "email": "dmitris@example.com" }]
    }]);
    world["today"]["this_week"] = json!([]);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let today = r.ok("main", "today_get", json!({})).await;
    assert!(
        today["today"].as_array().unwrap().iter().any(|event| {
            event["event_id"] == "evt_overlap" && event["starts_at"] == now - 60_000
        }),
        "{today}"
    );

    let started = r
        .ok(
            "main",
            "capture_start",
            json!({ "source": "today", "sensitive": false }),
        )
        .await;
    let call_id = started["call_id"].as_str().expect("started call id");
    let mut segment =
        r.ok("main", "harness.world_get", json!({})).await["transcripts"][0]["segments"][0].clone();
    segment["call_id"] = json!(call_id);
    segment["id"] = json!("seg_calendar_attendee");
    segment["state"] = json!("confirmed");
    let pushed = r
        .call(
            "main",
            "harness.push",
            json!({
                "cmd": "transcript_subscribe",
                "body": { "event": { "type": "confirmed", "segment": segment } }
            }),
        )
        .await
        .0;
    assert!(pushed.get("ok").is_some(), "{pushed}");
    let participants: Vec<String> = r
        .core
        .store()
        .read(|c| {
            let mut q = c.prepare(
                "SELECT person_id FROM call_participants WHERE call_id = ?1 ORDER BY person_id",
            )?;
            let rows = q.query_map([call_id], |row| row.get(0))?.collect();
            rows
        })
        .unwrap();
    assert_eq!(participants, ["per_dmitri"]);
    r.ok("main", "capture_stop", json!({ "call_id": call_id }))
        .await;
    r.finish().await;
}

#[tokio::test]
async fn an_edited_section_is_seeded_with_the_users_edit_as_its_current_version() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let summary = world["outputs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["call_id"] == "call_backend")
        .unwrap()["sections"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["kind"] == "summary")
        .unwrap();
    summary["user_edited"] = json!(true);
    let id = summary["summary_id"].clone();
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let versions = r
        .ok("main", "output_versions", json!({ "summary_id": id }))
        .await;
    let kinds: Vec<&Value> = versions["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| &v["kind"])
        .collect();
    assert_eq!(
        kinds.last().unwrap().as_str(),
        Some("user_edit"),
        "{versions}"
    );
    // The user's edit has no model behind it.
    assert_eq!(versions["versions"][kinds.len() - 1]["writer"], Value::Null);
    assert_eq!(
        kinds.first().unwrap().as_str(),
        Some("generated"),
        "{versions}"
    );
    r.finish().await;
}

#[tokio::test]
async fn world_set_removes_running_states_of_sections_dropped_from_the_world() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let outputs = world["outputs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["call_id"] == "call_backend")
        .unwrap();
    let summary = outputs["sections"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["kind"] == "summary")
        .unwrap();
    summary["state"] = json!({
        "type": "failed", "code": "runtime_unavailable", "local_fallback_available": true
    });
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["outputs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["call_id"] == "call_backend")
        .unwrap()["sections"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["kind"] != "summary");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let outputs = r
        .ok("main", "outputs_get", json!({ "call_id": "call_backend" }))
        .await;
    let summary = outputs["sections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["kind"] == "summary")
        .unwrap();
    assert_eq!(summary["state"]["type"], "pending", "{outputs}");
    r.finish().await;
}

#[tokio::test]
async fn world_set_seeds_output_sections_their_items_and_running_states() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    // A suggested decision on the ready call: its section lists it, and it waits for review.
    let mut decision = world["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["call"]["id"] == "call_backend")
        .unwrap()
        .clone();
    decision["id"] = json!("itm_seeded_decision");
    decision["kind"] = json!("decision");
    decision["review"] = json!("suggested");
    decision["status"] = json!("open");
    decision["done_at"] = Value::Null;
    world["items"].as_array_mut().unwrap().push(decision);
    let outputs = world["outputs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|o| o["call_id"] == "call_backend")
        .unwrap();
    let section = |kind: &str, state: Value| {
        json!({ "kind": kind, "state": state, "summary_id": null, "rev": null, "body_md": null,
                "items": [], "reviews": [], "writer": null, "user_edited": false,
                "regenerated_with_edits": false, "names_updated": false, "version_count": 0 })
    };
    let sections = outputs["sections"].as_array_mut().unwrap();
    sections.retain(|s| s["kind"] == "summary");
    sections.push(section("decisions", json!({ "type": "ready" })));
    sections.push(section(
        "open_questions",
        json!({ "type": "failed", "code": "runtime_unavailable", "local_fallback_available": true }),
    ));
    sections.push(section("per_participant", json!({ "type": "writing" })));
    let (set, events) = r
        .call("main", "harness.world_set", json!({ "world": world }))
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    let o = r
        .ok("main", "outputs_get", json!({ "call_id": "call_backend" }))
        .await;
    let of = |kind: &str| -> Value {
        o["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["kind"] == kind)
            .unwrap()
            .clone()
    };
    assert_eq!(of("summary")["state"]["type"], "ready", "{o}");
    assert_eq!(of("decisions")["state"]["type"], "ready", "{o}");
    assert!(of("decisions")["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["id"] == "itm_seeded_decision"));
    assert_eq!(of("open_questions")["state"]["type"], "failed", "{o}");
    assert_eq!(of("per_participant")["state"]["type"], "writing", "{o}");
    assert_eq!(o["status"], "writing", "{o}");
    assert_eq!(o["review_waiting"], 1, "{o}");
    // The UI hears the seeded states as the core's own progress.
    assert!(
        events.iter().any(|e| e["event"] == "outputs:progress"
            && e["payload"]["section"] == "per_participant"
            && e["payload"]["state"]["type"] == "writing"),
        "{events:?}"
    );
    r.finish().await;
}

#[tokio::test]
async fn world_set_accepts_transcripts_and_seeds_their_rows() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    // The past call's stored transcript, replaced by one archive line of its own.
    let transcripts = world["transcripts"].as_array_mut().unwrap();
    let mut line = transcripts[0]["segments"][0].clone();
    line["id"] = json!("seg_stored_0");
    line["call_id"] = json!("call_backend");
    line["text"] = json!("Stored line 0");
    line["pass"] = json!("archive");
    transcripts.retain(|t| t["call_id"] != "call_backend");
    let gap = json!({ "call_id": "call_backend", "t0_ms": 5_000, "t1_ms": 7_000, "reason": "device_changed" });
    transcripts.push(json!({
        "subscription_id": null, "call_id": "call_backend", "live": false, "pass": "archive",
        "archive": "done", "segments": [line], "hypotheses": [], "marks": [], "gaps": [gap],
        "speakers": [], "last_seq": 1, "audio_available": true
    }));
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let snapshot = r
        .channel(
            "main",
            "transcript_subscribe",
            json!({ "call_id": "call_backend" }),
        )
        .await;
    assert_eq!(snapshot["live"], false, "{snapshot}");
    assert_eq!(
        snapshot["segments"][0]["text"], "Stored line 0",
        "{snapshot}"
    );
    assert_eq!(snapshot["segments"][0]["pass"], "archive", "{snapshot}");
    assert_eq!(
        snapshot["gaps"][0]["reason"], "device_changed",
        "{snapshot}"
    );
    r.finish().await;
}

#[tokio::test]
async fn world_set_seeds_what_the_system_audio_tap_was_heard_to_be() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for path in ["setup", "environment"] {
        for row in world["app"][path]["permissions"].as_array_mut().unwrap() {
            if row["kind"] == "system_audio" {
                row["state"] = json!("denied");
            }
        }
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let rows = r.ok("main", "app_snapshot", json!({})).await["environment"]["permissions"].clone();
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == "system_audio")
        .unwrap();
    assert_eq!(row["state"], "denied", "{rows}");
    r.finish().await;
}

#[tokio::test]
async fn try_again_on_a_seeded_failure_clears_capture_failed() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let now = world["now"].as_i64().unwrap();
    world["app"]["capture"]["phase"] = json!("failed");
    world["app"]["degraded"]["states"] =
        json!([{ "type": "capture_failed", "call_id": "call_live", "since": now }]);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let resumed = r
        .ok(
            "call-screen",
            "capture_resume_interrupted",
            json!({ "call_id": "call_live" }),
        )
        .await;
    assert_eq!(resumed["phase"], "recording", "{resumed}");
    let states = r.ok("main", "app_snapshot", json!({})).await["degraded"]["states"].clone();
    assert!(
        !states
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["type"] == "capture_failed"),
        "{states}"
    );
    r.finish().await;
}

#[tokio::test]
async fn a_pushed_transcript_line_reaches_the_open_channel() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let mut line = world["transcripts"][0]["segments"][0].clone();
    line["call_id"] = json!("call_live");
    line["text"] = json!("Hello, can you hear me?");
    let snapshot = r
        .channel(
            "call-screen",
            "transcript_subscribe",
            json!({ "call_id": "call_live" }),
        )
        .await;
    assert_eq!(snapshot["live"], true, "{snapshot}");
    let push = r
        .call(
            "main",
            "harness.push",
            json!({ "cmd": "transcript_subscribe", "body": { "event": { "type": "confirmed", "segment": line } } }),
        )
        .await;
    assert!(push.0.get("ok").is_some(), "{push:?}");
    let mut seen = vec![];
    loop {
        let line = r.line().await;
        let event = &line["message"]["event"];
        seen.push(event["type"].as_str().unwrap_or("").to_string());
        if event["type"] == "confirmed" {
            assert_eq!(
                event["segment"]["text"], "Hello, can you hear me?",
                "{line}"
            );
            break;
        }
    }
    assert!(seen.contains(&"confirmed".to_string()), "{seen:?}");
    r.finish().await;
}

#[tokio::test]
async fn the_fixture_live_call_is_seeded_into_the_real_core() {
    let mut r = start().await;
    let capture = r.ok("main", "app_snapshot", json!({})).await["capture"].clone();
    assert_eq!(capture["phase"], "recording");
    assert_eq!(capture["call_id"], "call_live");
    // The seeded call answers capture commands like a recorded one.
    let paused = r
        .ok(
            "call-screen",
            "capture_set_paused",
            json!({ "call_id": "call_live", "paused": true }),
        )
        .await;
    assert_eq!(paused["phase"], "paused");
    let sensitive = r
        .ok(
            "call-screen",
            "capture_set_sensitive",
            json!({ "call_id": "call_live", "sensitive": true }),
        )
        .await;
    assert_eq!(sensitive["sensitive"], true);
    r.finish().await;
}

#[tokio::test]
async fn the_fixture_calls_are_seeded_as_capture_rows() {
    let (_input, _core_in) = tokio::io::duplex(1024);
    let (core_out, _output) = tokio::io::duplex(1 << 20);
    let harness = Harness::start(
        Options {
            fixture: true,
            fixed_clock: true,
            ..Options::default()
        },
        Output::new(core_out).lines(),
    )
    .await
    .unwrap();
    let world = serde_json::to_value(noter_protocol::fixtures::world()).unwrap();
    let count = |table: &str| -> i64 {
        harness
            .core()
            .store()
            .read(|c| c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
            .unwrap()
    };
    let len = |v: &Value| v.as_array().map_or(0, Vec::len) as i64;
    let details = world["call_details"].as_array().unwrap();
    let sum = |key: &str| details.iter().map(|d| len(&d[key])).sum::<i64>();
    assert_eq!(count("calls"), len(&world["calls"]));
    assert_eq!(count("speakers"), sum("speakers"));
    assert_eq!(count("marks"), sum("marks"));
    assert_eq!(count("gaps"), sum("gaps"));
    let segments: i64 = world["transcripts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| len(&t["segments"]))
        .sum();
    assert!(segments > 0);
    assert_eq!(count("segments"), segments);
    let expected: HashMap<String, (String, String)> = world["transcripts"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|transcript| {
            let call_id = transcript["call_id"].as_str().unwrap().to_owned();
            transcript["segments"]
                .as_array()
                .unwrap()
                .iter()
                .map(move |segment| {
                    (
                        segment["id"].as_str().unwrap().to_owned(),
                        (
                            call_id.clone(),
                            segment["speaker"]["speaker_id"]
                                .as_str()
                                .unwrap()
                                .to_owned(),
                        ),
                    )
                })
        })
        .collect();
    let actual: HashMap<String, (String, String)> = harness
        .core()
        .store()
        .read(|c| {
            let mut stmt = c.prepare("SELECT id, call_id, speaker_id FROM segments")?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (row.get::<_, String>(1)?, row.get::<_, String>(2)?),
                    ))
                })?
                .collect::<Result<_, _>>();
            rows
        })
        .unwrap();
    assert_eq!(
        actual, expected,
        "each segment keeps its fixture call and speaker"
    );
    let changes: i64 = harness
        .core()
        .store()
        .read(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM changes WHERE entity_type = 'call'",
                [],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(changes, 0, "capture rows carry no change rows (D-22)");
}

/// A replayed call: the harness answers the fresh session with its real call id; a restarted
/// session uses this script's event, then receives levels every 200 ms.
const REPLAYED_CALL: &str = r#"
{"on": "start_session", "after_ms": 0, "event": {"type": "session_started", "call_id": "call_replayed", "mic_device": "Scripted Microphone", "output_device": "Scripted Speakers"}}
{"on": "start_session", "after_ms": 200, "event": {"type": "levels", "call_id": "call_replayed", "mic_db": -30.0, "sys_db": -30.0}}
{"on": "start_session", "after_ms": 400, "event": {"type": "levels", "call_id": "call_replayed", "mic_db": -30.0, "sys_db": -30.0}}
{"on": "start_session", "after_ms": 600, "event": {"type": "levels", "call_id": "call_replayed", "mic_db": -30.0, "sys_db": -30.0}}
"#;

/// The fixture world with no call recording, on the real clock, the engine playing `script`.
async fn drill(script: &str) -> (Runner, Value) {
    let mut r = start_with(Options {
        fixture: true,
        engine_script: Some(Script::parse(script).unwrap()),
        ..Options::default()
    })
    .await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({ "source": "today", "sensitive": false }),
        )
        .await;
    assert_eq!(started["phase"], "recording", "{started}");
    let call_id = started["call_id"].clone();
    (r, call_id)
}

impl Runner {
    /// `(t0_ms, t1_ms)` of the call's `engine_restart` gap rows.
    fn restart_gaps(&self, call_id: &Value) -> Vec<(i64, i64)> {
        self.core
            .store()
            .read(|c| {
                let mut q = c.prepare(
                    "SELECT t0_ms, t1_ms FROM gaps WHERE call_id = ?1 AND reason = 'engine_restart'",
                )?;
                let rows = q.query_map([call_id.as_str().unwrap()], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect()
            })
            .unwrap()
    }

    /// Polls `app_snapshot` until `ok` holds, failing after 10 s.
    async fn until(&mut self, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..500 {
            let snapshot = self.ok("main", "app_snapshot", json!({})).await;
            if ok(&snapshot) {
                return snapshot;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{what} within 10 s");
    }
}

/// The capture states of the degraded set.
fn degraded(snapshot: &Value) -> Vec<String> {
    snapshot["degraded"]["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["type"].as_str().unwrap().to_string())
        .collect()
}

// Q7 engine-kill drill (DoD cpt-noter-dod-core-engine-capture-restart; feature acceptance
// criterion 2), first half: the engine dies during a replayed call, the capture-first restart
// brings it back on the same call with one `engine_restart` gap of at most 2 s, and the call goes on.
#[tokio::test(flavor = "multi_thread")]
async fn q7_an_engine_killed_during_a_replayed_call_comes_back_with_one_gap_of_at_most_2_s() {
    let (mut r, call_id) = drill(REPLAYED_CALL).await;
    assert!(r.restart_gaps(&call_id).is_empty());

    let (kill, _) = r.call("main", "harness.engine_kill", json!({})).await;
    assert!(kill.get("ok").is_some(), "{kill}");
    let gaps = match tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let gaps = r.restart_gaps(&call_id);
            if !gaps.is_empty() {
                break gaps;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    {
        Ok(gaps) => gaps,
        Err(_) => {
            let snapshot = r.ok("main", "app_snapshot", json!({})).await;
            panic!("the restarted engine records its gap; current state: {snapshot}");
        }
    };
    assert_eq!(gaps.len(), 1, "one gap per restart: {gaps:?}");
    let (t0, t1) = gaps[0];
    assert!(t0 <= t1, "the gap has ordered timestamps: {t0}..{t1}");

    let snapshot = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(
        snapshot["capture"]["phase"], "recording",
        "the call goes on"
    );
    assert_eq!(snapshot["capture"]["call_id"], call_id, "on the same call");
    assert!(!degraded(&snapshot).contains(&"capture_failed".to_string()));
    let stopped = r
        .ok("main", "capture_stop", json!({ "call_id": call_id }))
        .await;
    assert_eq!(stopped["phase"], "stopped");
    r.finish().await;
}

// Q7 drill, second half: an engine that dies on every restart gives up after three tries in
// 30 s; the call fails with `capture_failed` and is not ended.
#[tokio::test(flavor = "multi_thread")]
async fn q7_an_engine_that_dies_on_every_restart_fails_the_call_with_capture_failed() {
    let script = format!(
        "{REPLAYED_CALL}\n{{\"on\": \"start_session\", \"after_ms\": 300, \"kill\": true}}\n"
    );
    let (mut r, call_id) = drill(&script).await;
    let failed = r
        .until("phase failed", |s| s["capture"]["phase"] == "failed")
        .await;
    assert_eq!(
        failed["capture"]["call_id"], call_id,
        "the call is not ended"
    );
    assert!(
        degraded(&failed).contains(&"capture_failed".to_string()),
        "{failed}"
    );
    r.finish().await;
}

#[tokio::test]
async fn pushed_hypotheses_gaps_and_marks_reach_the_open_channel() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let live = &world["transcripts"][0];
    assert_eq!(live["call_id"], "call_live");
    r.channel(
        "call-screen",
        "transcript_subscribe",
        json!({ "call_id": "call_live" }),
    )
    .await;
    // One hypothesis per speaker label the engine can report, then the session's own events.
    let mut pushes = vec![];
    for (n, label) in [
        json!({ "type": "you" }),
        json!({ "type": "guest_your_side" }),
        json!({ "type": "person", "person": { "id": "per_1", "display_name": "Ann", "short_name": "Ann", "initials": "A", "is_you": false } }),
    ]
    .into_iter()
    .enumerate()
    {
        let mut segment = live["segments"][0].clone();
        segment["id"] = json!(format!("hyp_{n}"));
        segment["state"] = json!("hypothesis");
        segment["speaker"]["label"] = label;
        pushes.push(json!({ "type": "hypothesis", "segment": segment }));
    }
    pushes.push(json!({ "type": "gap", "gap": live["gaps"][0] }));
    pushes.push(json!({ "type": "mark", "mark": live["marks"][0] }));
    // Written without reading the answers: the stream's messages must not be skipped.
    for event in &pushes {
        let id = r.next;
        r.next += 1;
        let req = json!({ "id": id, "window": "main", "cmd": "harness.push", "args": { "cmd": "transcript_subscribe", "body": { "event": event } } });
        r.wire
            .as_mut()
            .expect("runner wire is open")
            .send(req)
            .await;
    }
    let mut seen: Vec<String> = vec![];
    let all = |seen: &[String]| {
        ["hypothesis", "gap", "mark"]
            .iter()
            .all(|t| seen.iter().any(|s| s == t))
    };
    while !all(&seen) {
        let line = r.line().await;
        assert!(line.get("error").is_none(), "{line}");
        if let Some(t) = line["message"]["event"]["type"].as_str() {
            seen.push(t.to_string());
        }
    }
    for t in ["hypothesis", "gap", "mark"] {
        assert!(seen.iter().any(|s| s == t), "{t} in {seen:?}");
    }
    r.finish().await;
}

#[tokio::test]
async fn a_pushed_hypothesis_replaces_the_repeating_one_and_ended_closes_the_stream() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let live = &world["transcripts"][0];
    let mut hyp = live["hypotheses"][0].clone();
    assert!(
        !hyp.is_null(),
        "the fixture's live call repeats a hypothesis"
    );
    hyp["text"] = json!("Then the buffer…");
    r.channel(
        "call-screen",
        "transcript_subscribe",
        json!({ "call_id": "call_live" }),
    )
    .await;
    r.ok(
        "main",
        "harness.push",
        json!({ "cmd": "transcript_subscribe", "body": { "event": { "type": "hypothesis", "segment": hyp } } }),
    )
    .await;
    // Once the pushed line has gone out, every repeat on its channel is the pushed one.
    let mut texts = vec![];
    while texts.iter().filter(|t| *t == "Then the buffer…").count() < 3 {
        let line = r.line().await;
        let event = &line["message"]["event"];
        if event["type"] == "hypothesis" && event["segment"]["channel"] == hyp["channel"] {
            texts.push(event["segment"]["text"].as_str().unwrap_or("").to_string());
        }
    }
    let first = texts.iter().position(|t| t == "Then the buffer…").unwrap();
    assert!(
        texts[first..].iter().all(|t| t == "Then the buffer…"),
        "{texts:?}"
    );
    // Written without reading the answer: the end goes out before it.
    let id = r.next;
    r.next += 1;
    let req = json!({ "id": id, "window": "main", "cmd": "harness.push", "args": { "cmd": "transcript_subscribe", "body": { "event": { "type": "ended", "reason": "lagged" } } } });
    r.wire
        .as_mut()
        .expect("runner wire is open")
        .send(req)
        .await;
    loop {
        let line = r.line().await;
        if line["message"]["event"]["type"] == "ended" {
            assert_eq!(line["message"]["event"]["reason"], "lagged", "{line}");
            break;
        }
    }
    // The call goes on: the stream ended, not the capture.
    let capture = r.ok("main", "app_snapshot", json!({})).await["capture"].clone();
    assert_eq!(capture["phase"], "recording");
    r.finish().await;
}

#[tokio::test]
async fn push_refuses_streams_and_events_nothing_scripted_plays() {
    let mut r = start().await;
    let code = r
        .code(
            "main",
            "harness.push",
            json!({ "cmd": "levels_subscribe", "body": { "event": {} } }),
        )
        .await;
    assert_eq!(code, "not_implemented");
    let code = r
        .code(
            "main",
            "harness.push",
            json!({ "cmd": "transcript_subscribe", "body": { "event": { "type": "segments_updated", "segments": [] } } }),
        )
        .await;
    assert_eq!(code, "not_implemented");
    r.finish().await;
}

#[tokio::test]
async fn a_push_with_no_engine_running_is_refused() {
    // A fixture line, pushed to a core booted without the fixture: no call records and the
    // self-test hasn't run, so no engine runs to take the line.
    let segment = {
        let mut f = start().await;
        let world = f.ok("main", "harness.world_get", json!({})).await;
        f.finish().await;
        world["transcripts"][0]["segments"][0].clone()
    };
    let mut r = start_with(Options {
        fixture: false,
        fixed_clock: true,
        ..Options::default()
    })
    .await;
    let code = r
        .code(
            "main",
            "harness.push",
            json!({ "cmd": "transcript_subscribe", "body": { "event": { "type": "confirmed", "segment": segment } } }),
        )
        .await;
    assert_eq!(code, "invalid_input");
    r.finish().await;
}

#[tokio::test]
async fn world_set_seeds_a_detection_and_the_record_prompt_follows_it() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    let now = world["now"].as_i64().unwrap();
    world["app"]["detection"]["detection"] = json!({
        "id": "det_com.microsoft.teams2", "app_name": "Microsoft Teams",
        "bundle_id": "com.microsoft.teams2", "matched_event": null,
        "detected_at": now, "prompt_until": now + 30_000, "blocked": null
    });
    let (set, events) = r
        .call(
            "main",
            "harness.world_set",
            json!({ "world": world.clone() }),
        )
        .await;
    assert!(set.get("ok").is_some(), "{set}");
    assert!(
        events.iter().any(|e| e["event"] == "capture:detected"),
        "{events:?}"
    );
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(
        snap["detection"]["detection"]["id"],
        "det_com.microsoft.teams2"
    );
    // The seeded detection is the one a start from the prompt names.
    let started = r
        .ok(
            "record-prompt",
            "capture_start",
            json!({ "source": "record_prompt", "sensitive": false, "detection_id": "det_com.microsoft.teams2" }),
        )
        .await;
    assert_eq!(started["phase"], "recording", "{started}");
    let shown = r.ok("main", "harness.surfaces", json!({})).await;
    let calls: Vec<&str> = shown["calls"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(calls.contains(&"show_record_prompt"), "{calls:?}");
    r.finish().await;
}

#[tokio::test]
async fn a_start_from_the_menu_uses_up_a_seeded_detection() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["app"]["capture"]["phase"] = json!("idle");
    world["app"]["capture"]["call_id"] = json!(null);
    let now = world["now"].as_i64().unwrap();
    world["app"]["detection"]["detection"] = json!({
        "id": "det_com.microsoft.teams2", "app_name": "Microsoft Teams",
        "bundle_id": "com.microsoft.teams2", "matched_event": null,
        "detected_at": now, "prompt_until": now + 30_000, "blocked": null
    });
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({ "source": "menu_bar", "sensitive": false }),
        )
        .await;
    assert_eq!(started["phase"], "recording", "{started}");
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert_eq!(snap["detection"]["detection"], Value::Null, "{snap}");
    r.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn power_battery_holds_the_jobs_that_need_mains_and_the_flag_parses() {
    use noter_core::{Request, Trigger};
    use noter_protocol::model::{JobKind, JobRunStatus};
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(
        Options::parse(&args(&["--power", "battery"]))
            .unwrap()
            .battery
    );
    assert!(!Options::parse(&args(&["--power", "ac"])).unwrap().battery);
    assert!(Options::parse(&args(&["--power", "solar"])).is_err());
    for (battery, wanted) in [
        (true, JobRunStatus::Queued),
        (false, JobRunStatus::Succeeded),
    ] {
        let r = start_with(Options {
            fixture: false,
            fixed_clock: true,
            battery,
            ..Options::default()
        })
        .await;
        let req = Request::for_call(
            JobKind::ArchivePass,
            Trigger::AfterCall,
            &noter_protocol::CallId::new("call_1"),
        );
        let id = r.core.scheduler().trigger(req).unwrap().expect("queued");
        let run = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(run) = r
                    .core
                    .scheduler()
                    .runs()
                    .unwrap()
                    .into_iter()
                    .find(|x| x.id == id)
                {
                    if (battery && run.status == JobRunStatus::Queued)
                        || (!battery
                            && matches!(
                                run.status,
                                JobRunStatus::Succeeded
                                    | JobRunStatus::Failed
                                    | JobRunStatus::Cancelled
                            ))
                    {
                        break run;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the archive job reaches a terminal state");
        assert_eq!(run.status, wanted, "battery = {battery}");
        r.finish().await;
    }
}

// TL-13: `--llm-script` feeds the scripted runtime and the harness keeps the Keychain stand-in;
// a skill answer crosses the egress gate with its audit row (2.15 AC 7).
#[tokio::test]
async fn keys_and_skill_runs_go_through_the_scripted_runtime_and_keychain() {
    let script = r#"{"on": "ask-answer", "fail": "key_rejected"}"#;
    let mut r = start_with(Options {
        fixture: true,
        fixed_clock: true,
        llm_script: Some(Scripted::parse(script).unwrap()),
        ..Options::default()
    })
    .await;
    let key = json!({"provider": "anthropic", "key": "sk-ant-harness"});
    assert_eq!(
        r.code("settings", "api_key_set", key.clone()).await,
        "key_rejected"
    );
    let view = r.ok("settings", "api_key_set", key).await;
    assert_eq!(view["keys"][0]["status"]["type"], "configured");
    assert!(!view.to_string().contains("sk-ant-harness"));

    let ran = r
        .ok("main", "harness.llm_run", json!({"skill": "post-call"}))
        .await;
    assert_eq!(ran["runtime"], "claude_api_key");
    assert_eq!(ran["output"]["summary_md"], "Scripted summary.");
    let audit = ran["audit"].as_array().unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0]["llm_run_id"], ran["llm_run_id"]);
    assert_eq!(audit[0]["destination"], "api.anthropic.com");
    assert_eq!(audit[0]["kind"], "run");

    r.ok("main", "harness.keychain", json!({"locked": true}))
        .await;
    let view = r.ok("main", "accounts_get", json!({})).await;
    assert_eq!(view["keys"][0]["status"]["type"], "keychain_locked");
    assert_eq!(
        r.code("main", "harness.llm_run", json!({"skill": "nope"}))
            .await,
        "invalid_input"
    );
}

#[tokio::test]
async fn advance_clock_moves_the_core_clock_so_a_late_browser_sign_in_is_refused() {
    let mut r = start().await;
    let claude = |login: Value| {
        json!({
            "tool": "claude_code", "installed": true, "path": "/bin/claude", "version": "2.1.296",
            "login_identity": {"email": "ann@example.com", "plan": "Max"}, "login": login,
        })
    };
    r.ok("main", "harness.account_cli", claude(json!({"hold": true})))
        .await;
    let start = json!({"provider": "claude", "personal_use_confirmed": true});
    let session = r
        .ok("settings", "account_signin_start", start.clone())
        .await;
    let now = r.ok("main", "harness.world_get", json!({})).await["now"]
        .as_i64()
        .unwrap();
    assert_eq!(session["expires_at"], now + 300_000);
    let moved = r
        .ok("main", "harness.advance_clock", json!({"ms": 301_000}))
        .await;
    assert_eq!(moved["now"], now + 301_000);
    r.ok(
        "main",
        "harness.account_cli_release",
        json!({"provider": "claude"}),
    )
    .await;
    for _ in 0..250 {
        let view = r.ok("main", "accounts_get", json!({})).await;
        if view["accounts"][0]["status"]["type"] != "signing_in" {
            assert_eq!(view["accounts"][0]["status"]["type"], "not_signed_in");
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the late sign-in was never refused");
}

#[test]
fn llm_script_flag_reads_the_scripted_runtime_or_names_the_bad_line() {
    let dir = std::env::temp_dir().join(format!("llm-script-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("llm.jsonl");
    std::fs::write(
        &file,
        "{\"on\": \"post-call\", \"fail\": \"rate_limited\"}\n",
    )
    .unwrap();
    let args = ["--llm-script".to_string(), file.display().to_string()];
    assert!(Options::parse(&args).unwrap().llm_script.is_some());
    std::fs::write(&file, "{\"on\": \"post-call\"}\nnot json\n").unwrap();
    let err = Options::parse(&args).unwrap_err();
    assert!(err.contains("line 2"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

/// Polls `handoff_get` until the prompt is ready (the scripted runtime answers at once).
async fn handoff_ready(r: &mut Runner, item: &str) -> Value {
    for _ in 0..250 {
        let view = r
            .ok("main", "handoff_get", json!({ "item_id": item }))
            .await;
        if view["state"]["type"] == "ready" {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the {item} prompt never became ready");
}

#[tokio::test]
async fn scripted_native_ops_record_launches_and_clipboard_writes_and_follow_the_launch_world() {
    let mut r = start().await;
    let args = json!({ "item_id": "itm_replay" });
    let generating = r
        .ok(
            "main",
            "handoff_generate",
            json!({ "item_id": "itm_replay", "regenerate": false }),
        )
        .await;
    assert_eq!(generating["state"]["type"], "generating");
    let ready = handoff_ready(&mut r, "itm_replay").await;
    assert_eq!(ready["launch"]["path"], "claude_cli_link");
    assert_eq!(ready["unmapped_key"], "VSTOR");

    // No folder given: the scripted folder panel answers one under the data folder.
    let repos = r
        .ok(
            "main",
            "repo_upsert",
            json!({ "key": "VSTOR", "local_path": null, "default_tool": "claude_code" }),
        )
        .await;
    assert_eq!(repos["mappings"][0]["path_exists"], true);
    r.ok("main", "harness.cancel_next_save_panel", json!({}))
        .await;
    assert_eq!(
        r.code(
            "main",
            "repo_upsert",
            json!({ "key": "UI", "default_tool": "codex" })
        )
        .await,
        "cancelled"
    );

    // Automation denied for the planned terminal: the typed error, nothing launched.
    let denied = json!({ "plan": { "path": "terminal", "needs_automation": false, "automation_denied": true } });
    r.ok("main", "harness.launch_world", denied).await;
    assert_eq!(
        r.code("main", "handoff_open", args.clone()).await,
        "automation_denied"
    );
    let log = r.ok("main", "harness.native_log", json!({})).await;
    assert_eq!(log["launches"], json!([]));

    // The link fails and Terminal opens.
    let fallback = json!({
        "plan": { "path": "claude_cli_link", "needs_automation": false, "automation_denied": false },
        "fail": [{ "path": "claude_cli_link", "code": "no_link_handler" }, { "path": "iterm", "code": "no_link_handler" }],
    });
    r.ok("main", "harness.launch_world", fallback).await;
    let opened = r.ok("main", "handoff_open", args.clone()).await;
    assert_eq!(opened["path_used"], "terminal");
    assert_eq!(opened["item"]["status"], "handed_off");
    let copied = r.ok("main", "handoff_copy", args).await;
    assert!(copied["chars"].as_u64().unwrap() > 0);

    let log = r.ok("main", "harness.native_log", json!({})).await;
    let launch = &log["launches"][0];
    assert_eq!(launch["path"], "terminal");
    assert_eq!(launch["target"], "claude_code");
    assert!(launch["prompt_file"]
        .as_str()
        .unwrap()
        .ends_with("handoffs/itm_replay.md"));
    assert_eq!(log["clipboard"][0]["markdown"], ready["prompt_md"]);
    assert_eq!(
        r.code("main", "harness.launch_world", json!({ "plan": "nope" }))
            .await,
        "invalid_input"
    );
    r.finish().await;
}

#[tokio::test]
async fn the_scripted_folder_panel_answers_a_folder_under_the_data_dir_and_the_clipboard_log_starts_empty(
) {
    let mut r = start().await;
    assert_eq!(
        r.ok("main", "harness.native_log", json!({})).await,
        json!({ "launches": [], "clipboard": [] })
    );
    let data = r.ok("main", "harness.data_dir", json!({})).await;
    let shown = r
        .ok(
            "main",
            "calls_export",
            json!({
                "call_ids": ["call_backend"],
                "include": { "summary_and_items": false, "transcript": true, "audio": false }
            }),
        )
        .await;
    let path = std::path::PathBuf::from(shown["path"].as_str().unwrap());
    assert!(
        path.starts_with(data["path"].as_str().unwrap()) && path.is_dir(),
        "{path:?}"
    );
    // call.json and the transcript as Markdown, SRT and JSON (#1146)
    assert_eq!(shown["files"], 4);
    r.finish().await;
}

#[tokio::test]
async fn the_scripted_share_test_answers_fixed_rows_and_the_probe_states() {
    let mut r = start().await;
    let ask = |capture: bool| json!({ "run_capture_test": capture });
    // The fixture's live call blocks the probe.
    let live = r.ok("settings", "share_test_run", ask(true)).await;
    assert_eq!(live["capture_test"], json!({ "type": "blocked_by_call" }));
    assert_eq!(live["rows"].as_array().unwrap().len(), 5);
    assert_eq!(live["rows"][4]["surface"], "menu_bar_title");
    assert_eq!(
        r.ok("settings", "share_test_run", ask(false)).await["capture_test"],
        json!({ "type": "not_run" })
    );
    r.ok("main", "capture_stop", json!({ "call_id": "call_live" }))
        .await;
    let passed = r.ok("settings", "share_test_run", ask(true)).await;
    assert_eq!(passed["capture_test"]["type"], "passed");
    assert!(passed["capture_test"]["at"].as_i64().unwrap() > 0);
    r.ok(
        "main",
        "harness.share_test_probe",
        json!({ "fail": "permission_denied" }),
    )
    .await;
    let failed = r.ok("settings", "share_test_run", ask(true)).await;
    assert_eq!(
        failed["capture_test"],
        json!({ "type": "failed", "code": "permission_denied" })
    );
    assert_eq!(
        r.code("main", "share_test_run", ask(false)).await,
        "window_not_allowed"
    );
    assert_eq!(
        r.code("main", "harness.share_test_probe", json!({ "fail": 3 }))
            .await,
        "invalid_input"
    );
    r.finish().await;
}

// D-33: the scripted plan names Claude's link; Codex has none that carries the prompt.
#[tokio::test]
async fn a_codex_handoff_plans_the_terminal() {
    let mut r = start().await;
    let args = json!({ "item_id": "itm_virt", "target": "codex" });
    let view = r.ok("main", "handoff_set_target", args).await;
    assert_eq!(view["launch"]["path"], "terminal", "{view}");
    r.finish().await;
}

#[tokio::test]
async fn native_launch_environment_drives_denial_copy_and_terminal_fallback() {
    let worlds = [
        (
            json!({"plan":{"path":"terminal","needs_automation":false,"automation_denied":true}}),
            true,
        ),
        (
            json!({"plan":{"path":"claude_cli_link","needs_automation":false,"automation_denied":false},
            "fail":[{"path":"claude_cli_link","code":"no_link_handler"},{"path":"iterm","code":"no_link_handler"}]}),
            false,
        ),
    ];
    for (world, denied) in worlds {
        let options = Options::from_env(|key| match key {
            "NOTER_TEST_FIXTURE" => Some("world".into()),
            "NOTER_TEST_SCENARIO" => Some("handoff".into()),
            "NOTER_TEST_LAUNCH_WORLD" => Some(world.to_string()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        let mut r = start_with(options).await;
        let args = json!({"item_id":"itm_replay"});
        r.ok(
            "main",
            "repo_upsert",
            json!({"key":"VSTOR","default_tool":"claude_code"}),
        )
        .await;
        r.ok(
            "main",
            "handoff_generate",
            json!({"item_id":"itm_replay","regenerate":false}),
        )
        .await;
        let ready = handoff_ready(&mut r, "itm_replay").await;
        let before = ready["item"].clone();
        if denied {
            assert_eq!(ready["launch"]["automation_denied"], true);
            assert_eq!(
                r.code("main", "handoff_open", args.clone()).await,
                "automation_denied"
            );
            let after = r.ok("main", "handoff_get", args.clone()).await;
            assert_eq!(
                after["item"], before,
                "denied launch must not accept or hand off the item"
            );
            let log = r.ok("main", "harness.native_log", json!({})).await;
            assert_eq!(log["launches"], json!([]));
            let copied = r.ok("main", "handoff_copy", args).await;
            assert_eq!(copied["item"]["status"], "handed_off");
            let log = r.ok("main", "harness.native_log", json!({})).await;
            assert_eq!(log["clipboard"][0]["markdown"], ready["prompt_md"]);
        } else {
            let opened = r.ok("main", "handoff_open", args).await;
            assert_eq!(opened["path_used"], "terminal");
            let log = r.ok("main", "harness.native_log", json!({})).await;
            assert_eq!(log["launches"].as_array().unwrap().len(), 1);
            assert_eq!(log["launches"][0]["path"], "terminal");
        }
        r.finish().await;
    }
}

// TL-38: `harness.mcp_run` registers a run as the router will and serves the core socket, so a
// conformance test can speak to it; `harness.mcp_close` revokes it.
#[tokio::test]
async fn mcp_run_registers_a_run_on_the_core_socket_and_mcp_close_revokes_it() {
    use tokio::io::AsyncReadExt;
    let mut r = start().await;
    let run = r
        .ok(
            "main",
            "harness.mcp_run",
            json!({ "tools": ["get_screen_context", "emit_card"] }),
        )
        .await;
    let config = std::path::PathBuf::from(run["config"].as_str().unwrap());
    let body: Value = serde_json::from_slice(&std::fs::read(&config).unwrap()).unwrap();
    assert_eq!(body["tools"], json!(["get_screen_context"]));
    assert_eq!(body["socket"], run["socket"]);

    let ask = |id: u64| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "get_screen_context",
                "params": { "call_id": "call_backend" },
                "context": { "token": run["token"], "llm_run_id": run["run_id"],
                             "call_id": null, "cloud": false } })
    };
    let call = |req: Value| {
        let socket = run["socket"].as_str().unwrap().to_owned();
        async move {
            let mut s = tokio::net::UnixStream::connect(socket).await.unwrap();
            s.write_all(format!("{req}\n").as_bytes()).await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            serde_json::from_slice::<Value>(&buf[..n]).unwrap()
        }
    };
    assert_eq!(call(ask(1)).await["result"], json!({ "chips": [] }));

    let closed = r
        .ok(
            "main",
            "harness.mcp_close",
            json!({ "run_id": run["run_id"] }),
        )
        .await;
    assert_eq!(closed["closed"], true);
    assert!(!config.exists());
    assert_eq!(call(ask(2)).await["error"]["code"], -32001);
    let again = r
        .ok(
            "main",
            "harness.mcp_close",
            json!({ "run_id": run["run_id"] }),
        )
        .await;
    assert_eq!(again["closed"], false);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scripted_mcp_server_signs_in_and_its_pages_are_indexed() {
    let mut r = start().await;
    let page = json!({ "uri": "notion://roadmap", "title": "Roadmap", "hash": "h1",
        "text": "# Roadmap\n\n## Launch\n\nThe launch is on Friday.\n" });
    r.ok(
        "main",
        "harness.mcp_server",
        json!({ "server": "notion", "pages": [page] }),
    )
    .await;
    assert_eq!(
        r.code("main", "harness.mcp_server", json!({ "pages": [] }))
            .await,
        "invalid_input"
    );
    let args = json!({ "server": "notion", "mode": "indexed", "privacy": "normal",
        "scope": { "type": "all_calls" } });
    let row = r.ok("settings", "source_add_mcp", args).await;
    assert_eq!(
        (&row["has_token"], &row["kind"]),
        (&json!(true), &json!("mcp"))
    );
    let mut documents = json!(0);
    for _ in 0..500 {
        let list = r.ok("settings", "sources_list", json!({})).await;
        documents = list["sources"][0]["documents"].clone();
        if documents == json!(1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(documents, json!(1));
    let revoked = r
        .ok(
            "settings",
            "source_revoke_token",
            json!({ "source_id": row["id"] }),
        )
        .await;
    assert_eq!(revoked["has_token"], json!(false));
    r.finish().await;
}

// 2.22 ACs on the real core (TL-48): the rebuild held keyword-only, then released to hybrid.
#[tokio::test]
async fn hold_rebuild_keeps_search_keyword_only_until_the_release_rebuilds() {
    let mut r = start().await;
    // An item's own text: hybrid finds it by meaning too once the rebuild gave it a vector.
    let search = json!({"query": "Rotate the staging Jira token", "filter": {}, "limit": null});
    r.ok("main", "harness.hold_rebuild", json!({"on": true}))
        .await;
    let held = r.ok("main", "search", search.clone()).await;
    assert_eq!(
        held["mode"],
        json!({"type": "keyword_only", "rebuild_progress": 0.0})
    );
    assert_eq!(held["explain"]["semantic_hits"], 0);
    r.ok("main", "harness.hold_rebuild", json!({"on": false}))
        .await;
    for _ in 0..250 {
        let found = r.ok("main", "search", search.clone()).await;
        if found["mode"]["type"] == "hybrid" {
            assert!(
                found["explain"]["semantic_hits"].as_u64() > Some(0),
                "{found}"
            );
            return r.finish().await;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the released rebuild never made search hybrid");
}

#[tokio::test]
async fn hold_rebuild_needs_on() {
    let mut r = start().await;
    assert_eq!(
        r.code("main", "harness.hold_rebuild", json!({})).await,
        "invalid_input"
    );
}

// The next answers of one skill, once each in order; then the script (here: the built-in output).
#[tokio::test]
async fn llm_next_answers_the_next_run_of_its_skill_once() {
    let mut r = start().await;
    let summary = |md: &str| json!({"lang": "en", "summary_md": md, "decisions": [], "action_items": [], "open_questions": [], "risks": [], "per_participant": [], "extras_md": null});
    let run = json!({"skill": "post-call"});
    for md in ["First.", "Second."] {
        let next = json!({"skill": "post-call", "output": summary(md)});
        r.ok("main", "harness.llm_next", next).await;
    }
    for md in ["First.", "Second."] {
        let ran = r.ok("main", "harness.llm_run", run.clone()).await;
        assert_eq!(ran["output"]["summary_md"], md, "in the order given");
    }
    let ran = r.ok("main", "harness.llm_run", run.clone()).await;
    assert_eq!(ran["output"]["summary_md"], "Scripted summary.");
    r.ok(
        "main",
        "harness.llm_next",
        json!({"skill": "post-call", "fail": "rate_limited"}),
    )
    .await;
    assert_ne!(
        r.call("main", "harness.llm_run", run).await.0["error"],
        Value::Null
    );
}

#[tokio::test]
async fn llm_next_refuses_an_unknown_skill_or_both_output_and_fail() {
    let mut r = start().await;
    for bad in [
        json!({"skill": "nope", "fail": "rate_limited"}),
        json!({"skill": "post-call", "output": {}, "fail": "rate_limited"}),
        json!({"output": {}}),
    ] {
        assert_eq!(
            r.code("main", "harness.llm_next", bad).await,
            "invalid_input"
        );
    }
}

// #1056 (cpt-noter-seq-first-run-complete-setup): Finish's hand-over to Today shows the main
// window and hides the setup window; the scripted surfaces record both for the E2E tests.
#[tokio::test]
async fn the_scripted_surfaces_record_the_setup_window_handing_over_to_today() {
    let mut r = start().await;
    r.ok(
        "first-run",
        "window_navigate",
        json!({ "target": { "type": "today" } }),
    )
    .await;
    let shown = r.ok("main", "harness.surfaces", json!({})).await;
    let calls: Vec<&str> = shown["calls"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let at = calls.iter().position(|c| *c == "show_window main");
    assert!(at.is_some(), "{calls:?}");
    assert_eq!(
        calls.get(at.unwrap() + 1),
        Some(&"hide_window first-run"),
        "{calls:?}"
    );
    r.finish().await;
}

#[tokio::test]
// issue 1141: a fresh install restarted mid-download needs its data to outlive the launch.
async fn a_data_dir_from_the_launch_hooks_keeps_the_core_data_across_launches() {
    let path = std::env::temp_dir().join(format!("noter-data-dir-{}", std::process::id()));
    let env = |key: &str| match key {
        "NOTER_TEST_FIXTURE" => Some("none".to_string()),
        "NOTER_TEST_DATA_DIR" => Some(path.display().to_string()),
        _ => None,
    };
    let mut r = start_with(Options::from_env(env).unwrap().unwrap()).await;
    assert_eq!(r.data_dir, path);
    r.data_dir = PathBuf::new(); // the runner removes its data folder when dropped: keep this one
    r.ok(
        "first-run",
        "setup_set_step",
        json!({"step":"welcome","state":"done"}),
    )
    .await;
    r.finish().await;
    // a download left half done: the relaunch must find it, not the fixture's installed models
    let models = path.join("models");
    for entry in std::fs::read_dir(&models).unwrap().flatten() {
        std::fs::remove_dir_all(entry.path()).unwrap();
    }
    std::fs::create_dir_all(models.join("whisper-turbo.partial")).unwrap();
    let mut again = start_with(Options::from_env(env).unwrap().unwrap()).await;
    let setup = again.ok("first-run", "setup_status", json!({})).await;
    assert_eq!(setup["steps"][0], json!({"step":"welcome","state":"done"}));
    let left: Vec<_> = std::fs::read_dir(&models)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        left,
        vec!["whisper-turbo.partial"],
        "issue 1141: the relaunch placed models"
    );
    again.finish().await;
    let relative = Options::from_env(|key| match key {
        "NOTER_TEST_FIXTURE" => Some("none".to_string()),
        "NOTER_TEST_DATA_DIR" => Some("noter".to_string()),
        _ => None,
    });
    assert!(relative.unwrap_err().contains("absolute"));
    let _ = std::fs::remove_dir_all(&path);
}

#[tokio::test]
async fn cpt_noter_seq_call_page_review_outputs_today_and_export_share_local_midnight() {
    let mut r = start().await;
    r.ok("main", "harness.set_utc_offset", json!({"minutes": 60}))
        .await;
    // Fixture clock is 08:00 UTC on Oct 16. Move to Oct 17 00:30:00.123 local.
    let moved = r
        .ok(
            "main",
            "harness.advance_clock",
            json!({"ms": 15 * 3_600_000 + 1_800_123}),
        )
        .await;
    let today = r.ok("main", "today_get", json!({})).await;
    assert_eq!(today["date"], "2026-10-17");

    // Seed a change at this exact instant. The change log is append-only and its storage
    // clock is independent of the scripted service clock.
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let mut row = world["changes"][0].clone();
    row["id"] = json!("chg_after_local_midnight");
    row["at"] = moved["now"].clone();
    world["changes"].as_array_mut().unwrap().push(row);
    r.ok("main", "harness.world_set", json!({"world": world}))
        .await;

    for format in ["markdown", "json"] {
        let export = r
            .ok(
                "main",
                "history_export",
                json!({"scope": {"type": "today"}, "format": format}),
            )
            .await;
        let path = export["path"].as_str().unwrap();
        assert!(path.contains("noter-history-2026-10-17."));
        let body = std::fs::read_to_string(path).unwrap();
        if format == "markdown" {
            assert!(body.contains("2026-10-17 00:30"));
        } else {
            let rows: Vec<Value> = serde_json::from_str(&body).unwrap();
            let row = rows
                .iter()
                .find(|v| v["id"] == "chg_after_local_midnight")
                .unwrap();
            assert_eq!(row["at"], moved["now"]);
            assert_eq!(row["at_iso"], "2026-10-17T00:30:00.123+01:00");
        }
    }
    r.finish().await;
}

// X-4: the Activity story seeds. `harness.scenario` puts the real core in a named state of the
// story (the rows are real: History lists them and `change_undo` works on their segments).
async fn shaman_rows(r: &mut Runner) -> Vec<Value> {
    let page = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "all" }, "actor": "jobs", "page": { "limit": 200 } }),
        )
        .await;
    let rows = page["rows"].as_array().unwrap().iter();
    rows.filter(|c| c["batch_id"] == "bat_shaman")
        .cloned()
        .collect()
}

#[tokio::test]
async fn the_shaman_batch_scenario_seeds_37_changes_that_undo_as_one_batch() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-batch-37" }),
    )
    .await;
    let rows = shaman_rows(&mut r).await;
    assert_eq!(rows.len(), 37);
    assert!(rows
        .iter()
        .all(|c| c["batch_size"] == 37 && c["entity"]["kind"] == "segment"));
    let undone = r
        .ok(
            "main",
            "change_undo",
            json!({ "target": { "type": "batch", "batch_id": "bat_shaman" } }),
        )
        .await;
    assert_eq!(
        (
            undone["undone"].as_u64(),
            undone["skipped_edited_later"].as_u64()
        ),
        (Some(37), Some(0))
    );
    r.finish().await;
}

#[tokio::test]
async fn the_edited_shaman_batch_keeps_the_two_spans_the_user_edited_later() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-batch-37-edited" }),
    )
    .await;
    assert_eq!(shaman_rows(&mut r).await.len(), 37);
    let undone = r
        .ok(
            "main",
            "change_undo",
            json!({ "target": { "type": "batch", "batch_id": "bat_shaman" } }),
        )
        .await;
    assert_eq!(
        (
            undone["undone"].as_u64(),
            undone["skipped_edited_later"].as_u64()
        ),
        (Some(35), Some(2))
    );
    r.finish().await;
}

#[tokio::test]
async fn an_unknown_scenario_is_refused_by_name() {
    let mut r = start().await;
    let (answer, _) = r
        .call("main", "harness.scenario", json!({ "name": "nope" }))
        .await;
    assert_eq!(answer["error"]["code"], "invalid_input", "{answer}");
    r.finish().await;
}

// Seeding people replaces the rows a call's participants point at, so a world_set that changes a
// person must leave every call with the participants it had (#1447).
#[tokio::test]
async fn world_set_that_changes_a_person_keeps_the_participants_of_every_call() {
    let mut r = start().await;
    let chips = |page: &Value| {
        let rows = page["rows"].as_array().unwrap().iter();
        rows.map(|c| (c["id"].clone(), c["participants"].clone()))
            .collect::<Vec<_>>()
    };
    let list = json!({ "filter": {}, "sort": "newest", "page": { "limit": 500 } });
    let before = chips(&r.ok("main", "calls_list", list.clone()).await);
    assert!(
        before
            .iter()
            .any(|(_, p)| p.as_array().is_some_and(|p| p.len() > 1)),
        "the fixture has calls with several participants: {before:?}"
    );
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    let person = world["people"]
        .as_array()
        .unwrap()
        .iter()
        .position(|p| p["you"] != true)
        .unwrap();
    world["people"][person]["role"] = json!("Changed by the world");
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let after = chips(&r.ok("main", "calls_list", list).await);
    assert_eq!(before.len(), after.len());
    for ((id, was), (_, now)) in before.iter().zip(&after) {
        assert_eq!(
            was.as_array().map(Vec::len),
            now.as_array().map(Vec::len),
            "{id}"
        );
    }
    r.finish().await;
}

// X-4: `activity-proposals` puts three waiting proposals in the real core (`proposed` change
// rows, a batch being one proposal): the “ostor” term over 14 transcripts, a close item with
// Bitbucket and Jira evidence, and a close item whose target the user edited after the proposal.
#[tokio::test]
async fn the_activity_proposals_scenario_puts_three_waiting_proposals_in_the_core() {
    let mut r = start().await;
    let empty = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    assert_eq!(empty["total"], 0, "the default world has none waiting");
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-proposals" }),
    )
    .await;
    let page = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    assert_eq!(page["total"], 3, "{page}");
    let rows = page["rows"].as_array().unwrap();
    let of = |kind: &str| {
        rows.iter()
            .filter(|p| p["kind"] == kind)
            .collect::<Vec<_>>()
    };
    let ostor = of("apply_term");
    assert_eq!(
        (
            ostor.len(),
            ostor[0]["count"].as_u64(),
            ostor[0]["spans_total"].as_u64(),
            ostor[0]["term"].as_str()
        ),
        (1, Some(14), Some(21), Some("ostor"))
    );
    // The 21 spans are lines of 14 different transcripts: "14 transcripts" next to "21 spans".
    let spans = ostor[0]["spans"].as_array().unwrap();
    let calls: std::collections::BTreeSet<&str> = spans
        .iter()
        .map(|s| s["call_id"].as_str().unwrap())
        .collect();
    assert_eq!((spans.len(), calls.len()), (21, 14), "{spans:?}");
    let closes = of("close_item");
    assert_eq!(closes.len(), 2);
    let sources: Vec<&str> = closes
        .iter()
        .flat_map(|p| p["evidence"].as_array().unwrap())
        .map(|e| e["source"].as_str().unwrap())
        .collect();
    assert!(
        sources.contains(&"bitbucket") && sources.contains(&"jira"),
        "{sources:?}"
    );
    r.finish().await;
}

// X-4: the failed runs the Activity page lists as needing attention are real `job_runs` rows the
// scheduler reads: a failed evidence run and a failed metrics roll-up.
#[tokio::test]
async fn the_failed_run_scenarios_leave_a_failed_last_run_on_the_job() {
    let mut r = start().await;
    let last = |list: &Value, kind: &str| {
        let job = list["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["kind"] == kind);
        job.map(|j| j["last_run"]["status"].clone())
    };
    let list = r.ok("main", "jobs_list", json!({})).await;
    assert_ne!(last(&list, "evidence_collection"), Some(json!("failed")));
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-failed-evidence" }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(
        last(&list, "evidence_collection"),
        Some(json!("failed")),
        "{list}"
    );
    // The row Activity shows reads "Jira not reachable", with Try Again and Open Settings.
    let evidence = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "evidence_collection");
    assert_eq!(
        evidence.unwrap()["last_run"]["error"],
        "tracker_unreachable",
        "{list}"
    );
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-failed-rollup" }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(
        last(&list, "metrics_roll_up"),
        Some(json!("failed")),
        "{list}"
    );
    assert_eq!(
        last(&list, "evidence_collection"),
        Some(json!("failed")),
        "the first failure stays"
    );
    r.finish().await;
}

// X-4: the seeded proposals are decidable on the real core: accepting replays their rows on real
// lines and items, and the term can be saved as an always-rule.
#[tokio::test]
async fn the_seeded_proposals_can_be_accepted_and_the_term_saved_as_a_rule() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-proposals" }),
    )
    .await;
    let page = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    let of = |kind: &str| {
        let rows = page["rows"].as_array().unwrap();
        rows.iter().find(|p| p["kind"] == kind).unwrap().clone()
    };
    let rows = page["rows"].as_array().unwrap();
    let close = rows
        .iter()
        .find(|p| p["kind"] == "close_item" && p["target"]["id"] == "itm_virt")
        .unwrap()
        .clone();
    let accepted = r
        .ok(
            "main",
            "proposal_decide",
            json!({ "proposal_id": close["id"], "rev": close["rev"], "decision": "accept" }),
        )
        .await;
    assert_eq!(accepted["status"], "applied", "{accepted}");
    let item = r
        .ok(
            "main",
            "item_get",
            json!({ "item_id": close["target"]["id"] }),
        )
        .await;
    assert_eq!(item["item"]["status"], "closed_by_evidence", "{item}");
    // The acceptance carries the evidence that closed it (the inspector's "Closed: …" line).
    assert!(item["item"]["closed_by"]["summary"].is_string(), "{item}");
    let term = of("apply_term");
    let rule = r
        .ok(
            "main",
            "proposal_always_for_term",
            json!({ "proposal_id": term["id"], "always": true }),
        )
        .await;
    assert_eq!(
        (rule["term"].as_str(), rule["always_apply"].as_bool()),
        (Some("ostor"), Some(true)),
        "{rule}"
    );
    let after = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    assert_eq!(
        after["total"], 1,
        "the two decided proposals are gone: {after}"
    );
    r.finish().await;
}

// X-4, Performance: seven days of measured ticks on the real core. `performance-bottleneck` has
// three measured calls: Release planning (the example: normal ticks, four late ones after a session
// reset, two slow ones), a 1:1 on 9 Oct and a standup that are on budget on every stage.
async fn overview(r: &mut Runner, call_type: Value) -> Value {
    let args = json!({ "period": "days7", "call_type": call_type });
    r.ok("main", "perf_overview", args).await
}

fn tile(overview: &Value, metric: &str) -> Value {
    let tiles = overview["tiles"].as_array().unwrap();
    tiles
        .iter()
        .find(|t| t["metric"] == metric)
        .unwrap()
        .clone()
}

#[tokio::test]
async fn the_performance_bottleneck_scenario_measures_the_answer_card_over_its_budget() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "performance-bottleneck" }),
    )
    .await;
    let all = overview(&mut r, Value::Null).await;
    let answer = tile(&all, "answer_card");
    assert!(
        (answer["p95"].as_f64().unwrap() - 9.8).abs() < 0.001,
        "{answer}"
    );
    assert_eq!(
        (answer["target"].as_f64(), answer["state"].as_str()),
        (Some(9.0), Some("over"))
    );
    assert_eq!(answer["calls_needed"], 0, "three calls are measured");
    let first_token = all["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "first_token")
        .unwrap();
    assert_eq!(
        (
            first_token["p95_ms"].as_u64(),
            first_token["budget_ms"].as_u64()
        ),
        (Some(4400), Some(1500))
    );
    let top = &all["bottlenecks"][0];
    assert_eq!(
        (top["stage"].as_str(), top["component"].as_str()),
        (Some("first_token"), Some("claude"))
    );
    assert_eq!(top["example_calls"][0]["id"], "call_release_planning");
    assert_eq!(all["roll_up_failed"], false);
    // The 1:1 of 9 Oct is on budget on every stage: it is the separate all-on-budget call.
    let one = overview(&mut r, json!("one_on_one")).await;
    assert_eq!(one["bottlenecks"].as_array().unwrap().len(), 0, "{one}");
    assert_eq!(tile(&one, "answer_card")["state"], "ok");
    r.finish().await;
}

#[tokio::test]
async fn the_performance_scopes_hold_nothing_or_two_calls() {
    let mut r = start().await;
    let none = overview(&mut r, Value::Null).await;
    assert_eq!(none["calls_measured"], 0);
    // The stories read the machine under the title even before the first measured call.
    assert_eq!(
        none["machine"],
        json!({ "chip": "MacBook Pro M5", "memory_gb": 24, "os_version": "macOS 15" })
    );
    let answer = tile(&none, "answer_card");
    assert_eq!(
        (answer["p95"].is_null(), answer["calls_needed"].as_u64()),
        (true, Some(3))
    );
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "performance-two-calls" }),
    )
    .await;
    let two = overview(&mut r, Value::Null).await;
    // The sparse tiles carry the labels DESIGN.md gives them.
    let labels: Vec<String> = (two["tiles"].as_array().unwrap().iter())
        .filter(|t| t["state"] == "not_enough_data")
        .map(|t| t["label"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(labels, ["Confirmed text lag", "Outputs ready, cloud"]);
    assert_eq!(two["calls_measured"], 2);
    // Last Call is the newest call, and that one is measured.
    let last = r
        .ok("main", "perf_overview", json!({ "period": "last_call" }))
        .await;
    assert_eq!(last["calls_measured"], 1, "{last}");
    assert_eq!(
        tile(&two, "answer_card")["calls_needed"],
        1,
        "Needs 1 more call"
    );
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "performance-empty" }),
    )
    .await;
    assert_eq!(overview(&mut r, Value::Null).await["calls_measured"], 0);
    r.finish().await;
}

#[tokio::test]
async fn the_performance_failed_rollup_scenario_flags_it_and_a_retry_clears_it() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "performance-failed-rollup" }),
    )
    .await;
    assert_eq!(overview(&mut r, Value::Null).await["roll_up_failed"], true);
    r.ok(
        "main",
        "job_run_now",
        json!({ "job_id": "job_metrics_roll_up" }),
    )
    .await;
    for _ in 0..50 {
        if overview(&mut r, Value::Null).await["roll_up_failed"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        overview(&mut r, Value::Null).await["roll_up_failed"],
        false,
        "the retry succeeded"
    );
    r.finish().await;
}

// X-4, Activity: `activity-job-held` makes the Backup job work until it is cancelled: accepted,
// running, then cancelled by `job_cancel`.
#[tokio::test]
async fn the_job_held_scenario_accepts_a_backup_run_that_waits_until_it_is_cancelled() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-job-held" }),
    )
    .await;
    let accepted = r
        .ok("main", "job_run_now", json!({ "job_id": "job_backup" }))
        .await;
    assert!(accepted["job_run_id"].is_string(), "{accepted}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    let backup = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == "job_backup")
        .unwrap()
        .clone();
    assert_eq!(backup["running"], true, "held: {backup}");
    r.ok("main", "job_cancel", json!({ "job_id": "job_backup" }))
        .await;
    // The run stops at its next boundary.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    let backup = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == "job_backup")
        .unwrap()
        .clone();
    assert_eq!(backup["last_run"]["status"], "cancelled", "{backup}");
    r.finish().await;
}

// X-4: the item closed by mistake. `activity-batch-37-edited` also has the 10k-row item closed by
// the evidence job (PR #448 merged on 14 Oct): the item reads closed, History lists the closure
// under the job, and Reopen puts it back.
#[tokio::test]
async fn the_edited_batch_scenario_has_the_10k_row_item_closed_by_pr_448_and_it_reopens() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-batch-37-edited" }),
    )
    .await;
    let detail = r
        .ok("main", "item_get", json!({ "item_id": "itm_virt" }))
        .await;
    let item = &detail["item"];
    assert_eq!(item["status"], "closed_by_evidence", "{item}");
    // shortcut: the core does not fill `closed_by` yet (items.rs), so the closing evidence is
    // seeded (evidence row and `closed_by_evidence_id`) but cannot be read back here.
    let closure = detail["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["actor"]["type"] == "job" && c["after"] == "closed_by_evidence");
    assert!(
        closure.is_some(),
        "the job's closure is in the item's history: {detail}"
    );
    let rev = item["rev"].clone();
    let reopened = r
        .ok(
            "main",
            "item_reopen",
            json!({ "item_id": "itm_virt", "rev": rev }),
        )
        .await;
    assert_eq!(reopened["item"]["status"], "open", "{reopened}");
    r.finish().await;
}

// X-4: a world with no changes, no proposals and no job runs is an empty log on the real core:
// the harness clears those rows in its own store (the production log is append-only).
#[tokio::test]
async fn a_world_with_an_empty_log_leaves_no_changes_proposals_or_job_runs() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-proposals" }),
    )
    .await;
    let page = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "all" }, "actor": "all", "page": {} }),
        )
        .await;
    assert!(
        page["rows"].as_array().unwrap().len() > 3,
        "the log has rows to start with"
    );
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    world["changes"] = json!([]);
    world["proposals"] = json!([]);
    for job in world["jobs"]["jobs"].as_array_mut().unwrap() {
        job["last_run"] = Value::Null;
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let page = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "all" }, "actor": "all", "page": {} }),
        )
        .await;
    assert_eq!(page["rows"].as_array().unwrap().len(), 0, "{page}");
    let waiting = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    assert_eq!(waiting["total"], 0);
    let jobs = r.ok("main", "jobs_list", json!({})).await;
    assert!(
        jobs["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|j| j["last_run"].is_null()),
        "{jobs}"
    );
    r.finish().await;
}

// X-4: the example call of the bottleneck has some, not all, ticks late (the 4.4 s first token
// against 1.5 s after a session reset); the 1:1 has none.
#[tokio::test]
async fn the_bottleneck_example_call_has_some_late_ticks_and_the_one_on_one_has_none() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "performance-bottleneck" }),
    )
    .await;
    let late = |detail: &Value| {
        let ticks = detail["ticks"].as_array().unwrap();
        (
            ticks.iter().filter(|t| t["late"] == true).count(),
            ticks.len(),
        )
    };
    let example = r
        .ok(
            "main",
            "perf_call",
            json!({ "call_id": "call_release_planning" }),
        )
        .await;
    let (n, all) = late(&example);
    assert!(n > 0 && n < all, "{n} late of {all}: {example}");
    // Ticks come at offsets from the call's start (+60 s, +125 s, ...), not all at 0:00.
    let at: Vec<u64> = (example["ticks"].as_array().unwrap().iter())
        .map(|t| t["at_ms"].as_u64().unwrap())
        .collect();
    assert_eq!(&at[..3], &[60_000, 125_000, 190_000], "{at:?}");
    assert!(at.windows(2).all(|w| w[0] < w[1]), "ascending: {at:?}");
    let one = r
        .ok("main", "perf_call", json!({ "call_id": "call_1on1_anna" }))
        .await;
    assert_eq!(late(&one).0, 0, "{one}");
    r.finish().await;
}

// X-4: the harness core's evidence tools are scripted (Jira and GitHub signed in, nothing found),
// so retrying the failed evidence run succeeds and clears the attention row.
#[tokio::test]
async fn retrying_the_failed_evidence_run_succeeds_on_the_scripted_tools() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-failed-evidence" }),
    )
    .await;
    let status = |list: &Value| {
        let jobs = list["jobs"].as_array().unwrap().iter();
        jobs.filter(|j| j["kind"] == "evidence_collection")
            .map(|j| j["last_run"]["status"].clone())
            .next()
    };
    let before = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(status(&before), Some(json!("failed")));
    let id = before["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "evidence_collection")
        .unwrap()["id"]
        .clone();
    r.ok("main", "job_run_now", json!({ "job_id": id })).await;
    // The run is visible for a moment (the tools take about a second to answer), so a page can
    // show it running before the row clears.
    let during = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(status(&during), Some(json!("running")), "{during}");
    let mut now = Value::Null;
    for _ in 0..100 {
        now = r.ok("main", "jobs_list", json!({})).await;
        if status(&now) == Some(json!("succeeded")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status(&now), Some(json!("succeeded")), "{now}");
    r.finish().await;
}

// X-4: the harness core's evidence tools are a scripted Mac. The world lists them (Jira and GitHub
// signed in, Bitbucket missing), a world that installs `bkt` is detected by `jobs_list`, and a
// scripted merge is what the next evidence run finds.
fn evidence_tool(list: &Value, tool: &str) -> Value {
    let tools = list["evidence_tools"].as_array().unwrap();
    tools.iter().find(|t| t["tool"] == tool).unwrap().clone()
}

#[tokio::test]
async fn the_world_lists_the_evidence_tools_with_bkt_missing() {
    let mut r = start().await;
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let tools = &world["jobs"];
    assert_eq!(evidence_tool(tools, "acli")["installed"], true);
    assert_eq!(evidence_tool(tools, "gh")["installed"], true);
    assert_eq!(evidence_tool(tools, "bkt")["installed"], false, "{tools}");
    // Maintenance reads "Detected · <version>": the versions are those of real tools.
    assert_eq!(evidence_tool(tools, "acli")["version"], "acli 1.2.3");
    assert_eq!(evidence_tool(tools, "gh")["version"], "gh 2.40.1");
    r.finish().await;
}

#[tokio::test]
async fn a_world_that_installs_bkt_is_detected_and_one_that_removes_it_is_not() {
    let mut r = start().await;
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for tool in world["jobs"]["evidence_tools"].as_array_mut().unwrap() {
        if tool["tool"] == "bkt" {
            tool["installed"] = json!(true);
            tool["supported"] = json!(true);
            tool["path"] = json!("/fixture/bin/bkt");
        }
    }
    r.ok(
        "main",
        "harness.world_set",
        json!({ "world": world.clone() }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    let bkt = evidence_tool(&list, "bkt");
    assert_eq!(
        (bkt["installed"].clone(), bkt["path"].clone()),
        (json!(true), json!("/fixture/bin/bkt")),
        "{list}"
    );
    r.ok(
        "main",
        "harness.evidence_tool",
        json!({ "tool": "bkt", "installed": false }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(evidence_tool(&list, "bkt")["installed"], false, "{list}");
    r.finish().await;
}

#[tokio::test]
async fn a_scripted_merge_is_what_the_next_evidence_run_closes_the_linked_item_on() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-proposals" }),
    )
    .await;
    let before = r
        .ok("main", "item_get", json!({ "item_id": "itm_virt" }))
        .await;
    assert_eq!(before["item"]["status"], "open", "{before}");
    // The job asks only the tools the user switched on.
    let settings = r.ok("settings", "settings_get", json!({})).await;
    let mut evidence = settings["evidence"].clone();
    evidence["jira"] = json!(true);
    r.ok(
        "settings",
        "settings_update",
        json!({ "rev": settings["rev"], "section": { "section": "evidence", "value": evidence } }),
    )
    .await;
    r.ok(
        "main",
        "harness.evidence_merge",
        json!({ "tool": "acli", "key": "VSTOR-1234", "reference": "VSTOR-1234 on 16 Oct", "summary": "Moved to Done" }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    let job = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "evidence_collection")
        .unwrap()["id"]
        .clone();
    r.ok("main", "job_run_now", json!({ "job_id": job })).await;
    let mut item = Value::Null;
    for _ in 0..100 {
        item = r
            .ok("main", "item_get", json!({ "item_id": "itm_virt" }))
            .await;
        if item["item"]["status"] != "open" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(item["item"]["status"], "closed_by_evidence", "{item}");
    r.finish().await;
}

// X-4: the replay item was marked done after its close proposal was staged: accepting the proposal
// is a conflict, nothing is written, and dismissing keeps the item's later text.
#[tokio::test]
async fn the_stale_replay_proposal_conflicts_on_accept_and_dismiss_keeps_the_later_text() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-proposals" }),
    )
    .await;
    let page = r
        .ok("main", "proposals_list", json!({ "kinds": [], "page": {} }))
        .await;
    assert_eq!(page["total"], 3, "{page}");
    let rows = page["rows"].as_array().unwrap();
    let stale = rows
        .iter()
        .find(|p| p["target"]["id"] == "itm_replay")
        .unwrap()
        .clone();
    let item = r
        .ok("main", "item_get", json!({ "item_id": "itm_replay" }))
        .await;
    let later = item["item"]["text"].clone();
    let (answer, _) = r
        .call(
            "main",
            "proposal_decide",
            json!({ "proposal_id": stale["id"], "rev": stale["rev"], "decision": "accept" }),
        )
        .await;
    assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    r.ok(
        "main",
        "proposal_decide",
        json!({ "proposal_id": stale["id"], "rev": stale["rev"], "decision": "dismiss" }),
    )
    .await;
    let after = r
        .ok("main", "item_get", json!({ "item_id": "itm_replay" }))
        .await;
    assert_eq!(after["item"]["text"], later);
    assert_eq!(after["item"]["status"], item["item"]["status"]);
    r.finish().await;
}

/// `YYYY-MM-DD` (UTC) of epoch milliseconds.
fn ymd(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

// X-4: `activity-failed-evidence` has the Bitbucket merge of PR #448 scripted for the 10k item:
// once the user installs `bkt` (as the Detect story does), the next evidence run closes the item
// on it, with Bitbucket evidence and an undoable closure.
#[tokio::test]
async fn the_failed_evidence_scenario_closes_the_10k_item_on_the_scripted_bkt_merge() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-failed-evidence" }),
    )
    .await;
    let before = r
        .ok("main", "item_get", json!({ "item_id": "itm_virt" }))
        .await;
    assert_ne!(before["item"]["status"], "closed_by_evidence", "{before}");
    r.ok(
        "main",
        "harness.evidence_tool",
        json!({ "tool": "bkt", "installed": true, "path": "/fixture/bin/bkt" }),
    )
    .await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    assert_eq!(
        evidence_tool(&list, "bkt")["version"],
        "bkt 0.9.0",
        "{list}"
    );
    let job = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "evidence_collection")
        .unwrap()["id"]
        .clone();
    r.ok("main", "job_run_now", json!({ "job_id": job })).await;
    let mut item = Value::Null;
    for _ in 0..100 {
        item = r
            .ok("main", "item_get", json!({ "item_id": "itm_virt" }))
            .await;
        if item["item"]["status"] == "closed_by_evidence" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(item["item"]["status"], "closed_by_evidence", "{item}");
    // As the Activity page reads it, on the day the job wrote the closure (the store's clock is
    // the wall clock, the fixed core clock is the fixture's day).
    let history = r
        .ok(
            "main",
            "history_list",
            json!({ "target": { "type": "all" }, "actor": "jobs", "page": { "limit": 1 } }),
        )
        .await;
    let day = ymd(history["rows"][0]["at"].as_i64().unwrap());
    let activity = r
        .ok(
            "main",
            "activity_get",
            json!({ "actor": "jobs", "day": day }),
        )
        .await;
    let changes: Vec<&Value> = (activity["groups"].as_array().unwrap().iter())
        .flat_map(|g| g["changes"].as_array().unwrap())
        .collect();
    let closure = changes.iter().find(|c| {
        c["undoable"] == true
            && c["entity"]["kind"] == "item"
            && (c["evidence"].as_array().unwrap().iter())
                .any(|e| e["source"] == "bitbucket" && e["closed_item"] == true)
    });
    assert!(
        closure.is_some(),
        "a Bitbucket closure the user can undo: {activity}"
    );
    r.finish().await;
}

// X-4: the roll-up retry of both failed-rollup scenarios. The failed run has measured calls behind
// it (the retry reads the seven days), and the retry shows progress for a moment (`running`, a
// part-way fraction) before it succeeds, as the fake's quarter steps do.
#[tokio::test]
async fn the_activity_failed_rollup_scenario_has_measured_calls_and_a_retry_that_shows_progress() {
    let mut r = start().await;
    r.ok(
        "main",
        "harness.scenario",
        json!({ "name": "activity-failed-rollup" }),
    )
    .await;
    let before = overview(&mut r, Value::Null).await;
    assert_eq!(before["roll_up_failed"], true, "{before}");
    assert!(before["calls_measured"].as_u64().unwrap() > 0, "{before}");
    r.ok(
        "main",
        "job_run_now",
        json!({ "job_id": "job_metrics_roll_up" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let list = r.ok("main", "jobs_list", json!({})).await;
    let run = list["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "metrics_roll_up")
        .unwrap()["last_run"]
        .clone();
    assert_eq!(run["status"], "running", "{run}");
    let mut seen_part_way = false;
    for _ in 0..100 {
        let list = r.ok("main", "jobs_list", json!({})).await;
        let run = list["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["kind"] == "metrics_roll_up")
            .unwrap()["last_run"]
            .clone();
        seen_part_way |= run["progress"].as_f64().is_some_and(|p| p > 0.0 && p < 1.0);
        if run["status"] == "succeeded" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(seen_part_way, "the run reported progress part-way");
    let after = overview(&mut r, Value::Null).await;
    assert_eq!(after["roll_up_failed"], false, "{after}");
    assert!(after["calls_measured"].as_u64().unwrap() > 0, "{after}");
    r.finish().await;
}

// X-4: the local-model double for speech evidence. It answers the `reconcile` skill (the local
// judgement of low-confidence cases), once each, in order, through `llm_next`; `speech.packets` in
// the world lists what the model was shown.
#[tokio::test]
async fn the_speech_double_answers_verdicts_a_cited_span_and_a_refusal_in_order() {
    let mut r = start().await;
    let run =
        json!({ "skill": "reconcile", "items": [{ "id": "seg_9", "text": "We shipped it." }] });
    r.ok(
        "main",
        "harness.speech_verdicts",
        json!({ "verdicts": [
            { "judgement": "no", "confidence": 0.4, "reason": "Not about the importer.", "evidence_segment_ids": ["seg_9"] },
            { "judgement": "unsure", "evidence_segment_ids": ["seg_9"] },
        ] }),
    )
    .await;
    r.ok(
        "main",
        "harness.speech_spans",
        json!({ "segment_ids": ["seg_9"], "reason": "Ann says it shipped." }),
    )
    .await;
    r.ok("main", "harness.speech_refuse", json!({})).await;
    let first = r.ok("main", "harness.llm_run", run.clone()).await;
    assert_eq!(first["output"]["judgement"], "no", "{first}");
    assert_eq!(first["output"]["reason"], "Not about the importer.");
    let second = r.ok("main", "harness.llm_run", run.clone()).await;
    assert_eq!(second["output"]["judgement"], "unsure", "{second}");
    assert_eq!(second["output"]["evidence_segment_ids"], json!(["seg_9"]));
    let third = r.ok("main", "harness.llm_run", run.clone()).await;
    assert_eq!(third["output"]["judgement"], "yes", "{third}");
    assert_eq!(third["output"]["evidence_segment_ids"], json!(["seg_9"]));
    let refused = r.call("main", "harness.llm_run", run).await;
    assert_ne!(refused.0["error"], Value::Null, "{:?}", refused.0);
    let world = r.ok("main", "harness.world_get", json!({})).await;
    let packets = world["speech"]["packets"].as_array().unwrap();
    assert_eq!(packets.len(), 4, "{world}");
    assert_eq!(packets[0]["items"][0]["id"], "seg_9");
}

#[tokio::test]
async fn the_speech_double_refuses_a_bad_verdict() {
    let mut r = start().await;
    for bad in [
        (
            "harness.speech_verdicts",
            json!({ "verdicts": [{ "judgement": "maybe" }] }),
        ),
        ("harness.speech_verdicts", json!({})),
        // The gate's validator rejects an answer that cites nothing.
        (
            "harness.speech_verdicts",
            json!({ "verdicts": [{ "judgement": "yes" }] }),
        ),
        ("harness.speech_spans", json!({ "segment_ids": [] })),
    ] {
        assert_eq!(r.code("main", bad.0, bad.1).await, "invalid_input");
    }
}

// #1492: the engine's ambient meters (a reading every 100 ms) must not overwrite a reading a test
// injected: microphone off, raised by a silent mic, stays until the next injected reading.
#[tokio::test]
async fn an_injected_levels_reading_holds_against_the_ambient_meters() {
    let mut r = start_with(Options {
        fixture: true,
        scenario: Some("idle".into()),
        ..Options::default()
    })
    .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({"source": "today", "sensitive": false}),
        )
        .await;
    let call = started["call_id"].clone();
    let mut world = r.ok("main", "harness.world_get", json!({})).await;
    for p in world["app"]["setup"]["permissions"].as_array_mut().unwrap() {
        if p["kind"] == "microphone" {
            p["state"] = json!("denied");
        }
    }
    r.ok("main", "harness.world_set", json!({ "world": world }))
        .await;
    let degraded = |snap: &Value| {
        snap["degraded"]["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["type"] == "microphone_off")
    };
    let levels = |mic: f64| json!({ "event": { "type": "levels", "call_id": call, "mic_db": mic, "sys_db": -30.0 } });
    let sent = r.ok("main", "harness.engine_fact", levels(-120.0)).await;
    assert_eq!(sent["delivered"], true, "{sent}");
    // Three ambient ticks pass: the injected reading is still what the meters say.
    tokio::time::sleep(Duration::from_millis(350)).await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert!(degraded(&snap), "microphone off held: {snap}");
    // The next injected reading replaces it.
    r.ok("main", "harness.engine_fact", levels(-30.0)).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert!(!degraded(&snap), "microphone off cleared: {snap}");
    r.finish().await;
}

// #1492: the same for system audio silent: the ambient meters hear the system audio again 100 ms
// later and would clear it, so the injected fact holds until the next injected reading.
#[tokio::test]
async fn an_injected_silent_system_audio_holds_against_the_ambient_meters() {
    let mut r = start_with(Options {
        fixture: true,
        scenario: Some("idle".into()),
        ..Options::default()
    })
    .await;
    let started = r
        .ok(
            "main",
            "capture_start",
            json!({"source": "today", "sensitive": false}),
        )
        .await;
    let call = started["call_id"].clone();
    let silent = |snap: &Value| {
        snap["degraded"]["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["type"] == "system_audio_silent")
    };
    let fact = json!({ "event": { "type": "system_audio_silent", "call_id": call, "since_ms": 1_802_000, "confidence": 0.9 } });
    r.ok("main", "harness.engine_fact", fact).await;
    tokio::time::sleep(Duration::from_millis(350)).await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert!(silent(&snap), "system audio silent held: {snap}");
    let heard =
        json!({ "event": { "type": "levels", "call_id": call, "mic_db": -30.0, "sys_db": -30.0 } });
    r.ok("main", "harness.engine_fact", heard).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let snap = r.ok("main", "app_snapshot", json!({})).await;
    assert!(!silent(&snap), "system audio silent cleared: {snap}");
    r.finish().await;
}
