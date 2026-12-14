use noter_protocol::ipc::{command, Caller, ExternalAccess, COMMANDS};
use noter_protocol::model::{
    Actor, AuditEntry, FixTermArgs, SegmentView, SettingsPane, SplitSegmentArgs,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

#[test]
fn every_eligible_command_exports_nonempty_schemas() {
    let exported: Value = serde_json::from_str(include_str!(
        "../../../contracts/external-commands.schema.json"
    ))
    .unwrap();
    let commands = exported["commands"].as_array().unwrap();
    assert_eq!(
        exported["commands"],
        json!(noter_protocol::ipc::external_commands())
    );
    assert_eq!(
        commands.len(),
        COMMANDS
            .iter()
            .filter(|spec| spec.external_access != ExternalAccess::Never)
            .count()
    );
    for spec in COMMANDS {
        let row = commands.iter().find(|row| row["name"] == spec.name);
        if spec.external_access == ExternalAccess::Never {
            assert!(row.is_none(), "{}", spec.name);
        } else {
            let row = row.unwrap_or_else(|| panic!("missing {}", spec.name));
            for field in ["args_schema", "result_schema"] {
                assert!(
                    row[field].as_object().is_some_and(|obj| !obj.is_empty()),
                    "{} has no {field}",
                    spec.name
                );
            }
        }
    }
}

#[test]
fn legacy_discovery_rows_deserialize_with_empty_schema_objects() {
    let command = serde_json::from_value::<noter_protocol::mcp::ExternalCommand>(json!({
        "name": "item_get", "args": "ItemIdArgs", "result": "ExternalItemDetail", "access_level": "read"
    }))
    .unwrap();
    let json = serde_json::to_value(command).unwrap();
    assert_eq!(json["args_schema"], json!({}));
    assert_eq!(json["result_schema"], json!({}));
}

#[test]
fn every_command_exports_its_access_level() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../../contracts/ipc.manifest.json")).unwrap();
    let exported = manifest["commands"].as_array().unwrap();
    assert_eq!(exported.len(), COMMANDS.len());
    for (spec, entry) in COMMANDS.iter().zip(exported) {
        assert_eq!(entry["name"], spec.name);
        assert!(
            matches!(
                entry["external_access"].as_str(),
                Some("read" | "edit" | "delete" | "never")
            ),
            "{} has no valid exported level",
            spec.name
        );
        assert_eq!(entry["external_access"], json!(spec.external_access));
    }
    assert_eq!(ExternalAccess::default(), ExternalAccess::Never);

    for (name, level) in [
        ("transcript_snapshot", ExternalAccess::Read),
        ("item_get", ExternalAccess::Read),
        ("call_get", ExternalAccess::Read),
        ("outputs_get", ExternalAccess::Read),
        ("proposals_list", ExternalAccess::Read),
        ("transcript_span", ExternalAccess::Read),
        ("item_edit", ExternalAccess::Edit),
        ("role_review_rate", ExternalAccess::Edit),
        ("agent_switched_off_ack", ExternalAccess::Edit),
        ("agent_skill_reset", ExternalAccess::Edit),
        ("agent_skill_save", ExternalAccess::Edit),
        ("transcript_rename_speaker", ExternalAccess::Edit),
        ("transcript_name_speakers", ExternalAccess::Edit),
        ("transcript_split_segment", ExternalAccess::Edit),
        ("transcript_fix_term", ExternalAccess::Edit),
        ("calls_delete", ExternalAccess::Delete),
        ("archive_rerun", ExternalAccess::Never),
        ("people_merge", ExternalAccess::Never),
        ("agent_update", ExternalAccess::Never),
        ("council_set_mode", ExternalAccess::Never),
        ("topics_merge", ExternalAccess::Delete),
    ] {
        assert_eq!(command(name).unwrap().external_access, level, "{name}");
    }
}

#[test]
fn fixed_exclusions_are_never_exposed() {
    let exclusions = "
        app_snapshot
        stream_unsubscribe
        stream_ack
        log_ui
        banner_dismiss
        capture_start
        capture_stop
        capture_set_paused
        capture_set_language
        capture_answer_call_end
        capture_hold_notice
        capture_continue
        capture_resume_interrupted
        capture_answer_new_meeting
        capture_keep_recording
        capture_discard
        capture_set_sensitive
        capture_exclude_source
        capture_keep_source
        capture_dismiss_detection
        capture_ignore_app
        transcript_subscribe
        levels_subscribe
        audio_play
        audio_stop
        cards_subscribe
        card_undo_last
        card_set_held
        card_shown
        copilot_catch_up
        copilot_ask_about_call
        copilot_mute
        copilot_mute_agent
        copilot_raise_budget
        context_chip_set
        outputs_regenerate
        share_copy
        calls_export
        handoff_generate
        handoff_open
        handoff_copy
        ask_start
        history_list
        change_undo
        change_redo
        proposal_decide
        proposal_always_for_term
        history_export
        activity_get
        voice_profile_create
        voice_profile_delete
        voice_profile_rematch
        agent_skill_import
        settings_update
        settings_unignore_app
        storage_move
        hotkeys_list
        hotkey_set
        hotkeys_reset
        hotkeys_pause
        repo_upsert
        repo_folder_pick
        audit_list
        audit_export
        share_test_run
        update_install
        accounts_get
        api_key_set
        api_key_remove
        account_signin_prepare
        cli_install
        account_signin_start
        account_signin_cancel
        account_signin_code
        account_use_existing
        account_bind_agents
        account_test
        account_sign_out
        source_add_folder
        source_add_mcp
        source_update
        source_reindex
        source_remove
        source_revoke_token
        jobs_list
        job_run_now
        job_cancel
        job_update
        perf_brief
        models_download
        permission_request
        self_test_run
        setup_set_call_display
        setup_set_audio_storage
        setup_set_step
        window_show_call
        window_hide_call
        window_call_state
        window_set_call_layout
        window_set_collapsed
        window_share_warning_seen
        window_set_fix_term_enabled
        app_set_hidden_for_presenting
        window_navigate
        window_report_view
        window_announce
        window_fit
        open_external
        external_grant_list
        external_grant_create
        external_grant_set_level
        external_grant_revoke
        agent_update
        council_set_mode
        people_merge
        archive_rerun
        agent_create
        agents_reorder
        agents_set_shares
        agent_remove
        call_update
        person_delete
        repo_remove
        handoff_set_target
    ";
    let mut expected = exclusions.split_whitespace().collect::<Vec<_>>();
    expected.sort_unstable();
    let mut actual = COMMANDS
        .iter()
        .filter(|command| command.external_access == ExternalAccess::Never)
        .map(|command| command.name)
        .collect::<Vec<_>>();
    actual.sort_unstable();
    assert_eq!(actual, expected);
}

fn round_trip<T: DeserializeOwned + Serialize>(wire: Value) {
    let decoded: T = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), wire);
}

#[test]
fn legacy_audit_entry_round_trips_with_null_external_fields() {
    let legacy = json!({
        "id": "aud_legacy",
        "kind": "run",
        "llm_run_id": "llm_legacy",
        "at": 1234,
        "call": null,
        "runtime": "claude_api_key",
        "destination": "api.anthropic.com",
        "what": "full_transcript",
        "bytes_out": 100,
        "redacted": true
    });
    let decoded: AuditEntry = serde_json::from_value(legacy.clone()).unwrap();

    let mut expected = legacy;
    expected["recipient_kind"] = Value::Null;
    expected["grant_id"] = Value::Null;
    expected["command_or_tool_name"] = Value::Null;
    assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
    round_trip::<AuditEntry>(expected);
}

#[test]
fn external_identity_and_pane_round_trip() {
    round_trip::<Caller>(json!({"type": "external", "grant_id": "grt_client"}));
    round_trip::<Caller>(json!({"type": "window", "label": "main"}));
    round_trip::<Caller>(json!({"type": "native", "surface": "menu_bar"}));
    round_trip::<Actor>(
        json!({"type": "external", "grant_id": "grt_client", "client_label": "Editor"}),
    );
    round_trip::<Actor>(json!({"type": "you"}));
    round_trip::<Actor>(json!({"type": "job", "job_id": "job_1", "name": "Job"}));
    round_trip::<Actor>(
        json!({"type": "model", "llm_run_id": "llm_1", "runtime": "claude_account", "model": "Model"}),
    );
    for pane in [
        "general",
        "audio_and_transcription",
        "models_and_runtimes",
        "privacy",
        "call_screen_and_menu_bar",
        "hotkeys",
        "repositories",
        "knowledge_sources",
        "maintenance",
        "performance",
        "updates",
        "external_agents",
    ] {
        round_trip::<SettingsPane>(json!(pane));
    }
}

#[test]
fn snapshot_and_grants_have_the_expected_command_shapes() {
    use noter_protocol::model::WindowLabel::{Main, Settings};
    for (name, args, result) in [
        ("external_grant_list", "NoArgs", "ExternalGrantList"),
        (
            "external_grant_create",
            "ExternalGrantCreateArgs",
            "ExternalGrantCreated",
        ),
        (
            "external_grant_set_level",
            "ExternalGrantSetLevelArgs",
            "ExternalGrant",
        ),
        ("external_grant_revoke", "ExternalGrantIdArgs", "Ack"),
    ] {
        let spec = command(name).unwrap();
        assert_eq!((spec.args, spec.result, spec.channel), (args, result, None));
        assert_eq!(spec.windows, &[Settings]);
    }
    let snapshot = command("transcript_snapshot").unwrap();
    assert_eq!(
        (
            snapshot.args,
            snapshot.result,
            snapshot.channel,
            snapshot.windows
        ),
        (
            "CallIdArgs",
            "TranscriptSnapshot",
            None,
            &[Main, noter_protocol::model::WindowLabel::CallScreen][..]
        ),
    );

    use noter_protocol::model::{ExternalGrant, ExternalGrantCreated, ExternalGrantSetLevelArgs};
    let level = json!({"grant_id":"grt_client", "access_level":"edit", "rev":1});
    round_trip::<ExternalGrantSetLevelArgs>(level.clone());
    let mut missing_rev = level;
    missing_rev.as_object_mut().unwrap().remove("rev");
    assert!(serde_json::from_value::<ExternalGrantSetLevelArgs>(missing_rev).is_err());
    let grant = json!({"id":"grt_client", "client_label":"Editor", "access_level":"edit", "rev":2, "created_at":1, "last_used_at":null});
    round_trip::<ExternalGrant>(grant.clone());
    round_trip::<ExternalGrantCreated>(json!({"grant":grant, "token":"one-time"}));
}

#[test]
fn transcript_release_tokens_are_optional_on_the_wire() {
    fn check<T: DeserializeOwned + Serialize>(mut wire: Value) {
        let omitted: T = serde_json::from_value(wire.clone()).unwrap();
        wire["release_token"] = Value::Null;
        assert_eq!(serde_json::to_value(omitted).unwrap(), wire);
        wire["release_token"] = json!("released-view");
        round_trip::<T>(wire);
    }
    check::<SplitSegmentArgs>(json!({
        "call_id":"call_1", "segment_id":"seg_1", "at":3, "speaker":{"type":"new"}, "expected_text":null
    }));
    check::<FixTermArgs>(json!({
        "call_id":"call_1", "segment_id":"seg_1", "range":{"start":0,"end":3}, "replacement":"term", "add_to_glossary":false
    }));
    check::<SegmentView>(json!({
        "id":"seg_1", "call_id":"call_1", "channel":"mic", "speaker":{"speaker_id":"spk_1","label":{"type":"you"}},
        "crosstalk_with":[], "t0_ms":0,"t1_ms":10,"text":"the line", "lang":"en", "lang_p":1.0,
        "confidence":1.0, "state":"confirmed", "pass":"live", "corrections":[]
    }));
}

#[test]
fn external_tools_export_two_generic_schemas() {
    let schemas: Value =
        serde_json::from_str(include_str!("../../../contracts/mcp-tools.schema.json")).unwrap();
    let schema_names = schemas.as_object().unwrap();
    assert_eq!(schema_names.len(), noter_protocol::mcp::TOOLS.len() + 3);
    assert!(schema_names.contains_key("$socket"));
    for (name, _) in noter_protocol::mcp::TOOLS {
        assert!(
            schema_names.contains_key(*name),
            "missing per-run schema for {name}"
        );
    }

    let list = &schemas["list_commands"];
    assert_eq!(list["input"]["type"], "object");
    assert_eq!(list["output"]["properties"]["commands"]["type"], "array");
    let invoke = &schemas["invoke_command"];
    assert_eq!(invoke["input"]["properties"]["command"]["type"], "string");
    assert_eq!(invoke["input"]["properties"]["args"]["type"], "object");
    assert_eq!(invoke["input"]["required"], json!(["command", "args"]));
    assert_eq!(invoke["output"]["type"], "object");
    assert_eq!(invoke["output"]["required"], json!(["result"]));
    assert_eq!(invoke["output"]["properties"]["result"], json!({}));
    use noter_protocol::mcp::InvokeCommandOutput;
    round_trip::<InvokeCommandOutput>(json!({"result": {"call_id": "call_1", "segments": []}}));
    use noter_protocol::mcp::InvokeCommandInput;
    round_trip::<InvokeCommandInput>(
        json!({"command":"transcript_snapshot", "args":{"call_id":"call_1"}}),
    );
    assert!(serde_json::from_value::<InvokeCommandInput>(
        json!({"command":"transcript_snapshot", "args":[]})
    )
    .is_err());
}
