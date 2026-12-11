#[allow(dead_code)]
#[path = "common/mod.rs"]
mod common;
#[path = "common/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_core::{
    BoxFuture, Core, CoreDeps, NativeOps, Notification, Placement, SaveKind, Surfaces, TrayModel,
};
use noter_engine_client::{EngineLauncher, LaunchFuture};
use noter_protocol::ipc::{dispatch_json, Caller, CommandCtx, CoreApi, ExternalAccess, COMMANDS};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufStream};
use tokio::net::UnixStream;

fn deps() -> CoreDeps {
    CoreDeps::new(
        Arc::new(test_support::FixedClock::at(1234)),
        Arc::new(common::Events::default()),
    )
}

fn open(path: &Path) -> Arc<Core> {
    Arc::new(Core::open(path, deps()).unwrap())
}

#[derive(Default)]
struct Actions(Mutex<Vec<&'static str>>);

impl Actions {
    fn record(&self, action: &'static str) {
        self.0.lock().unwrap().push(action);
    }
}

impl NativeOps for Actions {
    fn save_panel<'a>(&'a self, _: &'a str, _: SaveKind) -> BoxFuture<'a, Option<PathBuf>> {
        self.record("save panel");
        Box::pin(async { None })
    }

    fn open_panel(&self, _: SaveKind) -> BoxFuture<'_, Option<PathBuf>> {
        self.record("open panel");
        Box::pin(async { None })
    }

    fn clipboard_write(&self, _: &noter_core::ClipboardText) -> BoxFuture<'_, Result<(), String>> {
        self.record("clipboard write");
        Box::pin(async { Ok(()) })
    }

    fn launch(
        &self,
        _: LaunchPath,
        _: &noter_core::LaunchRequest,
    ) -> BoxFuture<'_, Result<(), ErrorCode>> {
        self.record("native launch");
        Box::pin(async { Ok(()) })
    }
}

impl Surfaces for Actions {
    fn show_record_prompt(&self, _: &Placement) {
        self.record("show record prompt");
    }
    fn close_record_prompt(&self) {
        self.record("close record prompt");
    }
    fn show_call_window(&self, _: &Placement) {
        self.record("show call window");
    }
    fn make_call_window_key(&self) {
        self.record("focus call window");
    }
    fn place_call_window(&self, _: &Placement, _: bool) {
        self.record("place call window");
    }
    fn hide_call_window(&self) {
        self.record("hide call window");
    }
    fn hide_all(&self) {
        self.record("hide windows");
    }
    fn restore_all(&self) {
        self.record("restore windows");
    }
    fn show_window(&self, _: WindowLabel) {
        self.record("show window");
    }
    fn hide_window(&self, _: WindowLabel) {
        self.record("hide window");
    }
    fn set_tray(&self, _: &TrayModel) {}
    fn announce(&self, _: &str, _: Politeness) {}
    fn open_external(&self, _: &ExternalTarget) {
        self.record("open external target");
    }
    fn call_surface_visible(&self) -> bool {
        false
    }
    fn post_notification(&self, _: &Notification) {}
}

impl EngineLauncher for Actions {
    fn launch(&self) -> LaunchFuture<'_> {
        self.record("engine launch");
        Box::pin(async { Err(std::io::Error::other("unexpected engine launch")) })
    }
}

fn window(label: WindowLabel) -> CommandCtx {
    CommandCtx {
        caller: Caller::Window { label },
    }
}

async fn create(core: &Core, access_level: ExternalGrantLevel) -> ExternalGrantCreated {
    core.external_grant_create(
        &window(WindowLabel::Settings),
        ExternalGrantCreateArgs {
            client_label: " Client ".into(),
            access_level,
        },
    )
    .await
    .unwrap()
}

async fn connect(core: &Arc<Core>) -> BufStream<UnixStream> {
    BufStream::new(
        UnixStream::connect(core.serve_socket().await.unwrap())
            .await
            .unwrap(),
    )
}

async fn send(socket: &mut BufStream<UnixStream>, message: Value) -> Option<Value> {
    let id = message["id"].as_u64().unwrap();
    let response = exchange(socket, message).await;
    if let Some(reply) = &response {
        assert_eq!(reply["id"], id);
    }
    response
}

async fn exchange(socket: &mut BufStream<UnixStream>, message: Value) -> Option<Value> {
    let line = format!("{}\n", message);
    socket.write_all(line.as_bytes()).await.unwrap();
    socket.flush().await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_line(&mut reply))
        .await
        .unwrap()
        .unwrap();
    (!reply.is_empty()).then(|| serde_json::from_str(&reply).unwrap())
}

fn request(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 42, "method": method, "params": params})
}

async fn auth(socket: &mut BufStream<UnixStream>, token: &str) -> Value {
    send(
        socket,
        request("external_authenticate", json!({"token": token})),
    )
    .await
    .unwrap()
}

async fn invoke(socket: &mut BufStream<UnixStream>, command: &str, args: Value) -> Value {
    send(
        socket,
        request("invoke_command", json!({"command": command, "args": args})),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn external_socket_rejects_positional_request_envelopes() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));

    for envelope in [
        json!(["2.0", 42, "list_commands", {}]),
        json!([42, "list_commands", {}]),
    ] {
        let reply = exchange(&mut socket, envelope).await.unwrap();
        assert_eq!(reply["error"]["code"], -32602);
    }
    let response = send(&mut socket, request("list_commands", json!({})))
        .await
        .unwrap();
    assert_eq!(response["result"]["error"]["code"], "not_implemented");
}

#[tokio::test]
async fn external_socket_rejects_positional_tool_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));

    for (method, params) in [
        ("list_commands", json!([])),
        (
            "invoke_command",
            json!(["transcript_snapshot", {"call_id": "call_unknown"}]),
        ),
    ] {
        let response = send(&mut socket, request(method, params)).await.unwrap();
        assert_eq!(response["error"]["code"], -32602, "{method}");
    }
    let response = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_unknown"}),
    )
    .await;
    assert_eq!(response["result"]["error"]["code"], "not_implemented");
}

#[tokio::test]
async fn external_grant_lifecycle_keeps_credentials_out_of_persisted_logs() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let settings = window(WindowLabel::Settings);
    let created = create(&core, ExternalGrantLevel::Edit).await;
    let digest_bytes = Sha256::digest(created.token.as_bytes());
    let digest = digest_bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let mut socket = connect(&core).await;

    assert_eq!(auth(&mut socket, &digest).await["error"]["code"], -32001);
    let malformed = send(
        &mut socket,
        request(
            "external_authenticate",
            json!({
                "token": created.token, "extra": true
            }),
        ),
    )
    .await
    .unwrap();
    assert_eq!(malformed["error"]["code"], -32602);
    assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));
    assert_eq!(
        auth(&mut socket, &created.token).await["error"]["code"],
        -32001
    );
    core.external_grant_set_level(
        &settings,
        ExternalGrantSetLevelArgs {
            grant_id: created.grant.id.clone(),
            access_level: ExternalGrantLevel::Read,
            rev: created.grant.rev,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        core.external_grant_list(&settings, NoArgs {})
            .await
            .unwrap()
            .grants
            .len(),
        1
    );
    core.external_grant_revoke(
        &settings,
        ExternalGrantIdArgs {
            grant_id: created.grant.id,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        auth(&mut connect(&core).await, &created.token).await["error"]["code"],
        -32001
    );

    // Check an actual persisted diagnostic even when the grant paths emit no records.
    core.log(
        serde_json::from_value(json!({"level": "info", "module": "external_mcp_test"})).unwrap(),
    );
    core.shutdown().await;
    drop(core);

    let logs = std::fs::read_to_string(dir.path().join("logs/noter.log")).unwrap();
    assert!(logs.contains("external_mcp_test"));
    assert!(
        !logs.contains(&created.token),
        "plaintext token leaked to noter.log"
    );
    assert!(
        !logs.to_ascii_lowercase().contains(&digest)
            && !logs.contains(&json!(digest_bytes.as_slice()).to_string()),
        "token digest leaked to noter.log"
    );
}

#[tokio::test]
async fn external_grants_persist_only_digests_and_check_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let settings = window(WindowLabel::Settings);
    let list_args = NoArgs {};
    for ctx in [
        window(WindowLabel::Main),
        CommandCtx {
            caller: Caller::External {
                grant_id: ExternalGrantId::new("grt_forged"),
            },
        },
    ] {
        assert!(core
            .external_grant_list(&ctx, list_args.clone())
            .await
            .is_err());
    }
    assert!(matches!(
        core.external_grant_create(&settings, ExternalGrantCreateArgs {
            client_label: "  ".into(), access_level: ExternalGrantLevel::Read,
        }).await,
        Err(e) if e.code == ErrorCode::InvalidInput
    ));

    let created = create(&core, ExternalGrantLevel::Edit).await;
    assert_eq!(created.grant.client_label, "Client");
    assert_eq!(created.grant.rev, Rev(1));
    let hash: Vec<u8> = core
        .store()
        .read(|c| {
            c.query_row("SELECT token_hash FROM external_mcp_grants", [], |row| {
                row.get(0)
            })
        })
        .unwrap();
    assert_eq!(hash, Sha256::digest(created.token.as_bytes()).to_vec());
    let edit = ExternalGrantSetLevelArgs {
        grant_id: created.grant.id.clone(),
        access_level: ExternalGrantLevel::Read,
        rev: created.grant.rev,
    };
    let confirmed = core
        .external_grant_set_level(&settings, edit.clone())
        .await
        .unwrap();
    assert_eq!(confirmed.rev, Rev(2));
    let stale = core
        .external_grant_set_level(
            &settings,
            ExternalGrantSetLevelArgs {
                access_level: ExternalGrantLevel::Delete,
                ..edit
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    assert_eq!(
        stale.detail,
        Some(ErrorDetail::Conflict {
            current_rev: confirmed.rev
        })
    );
    let list = core
        .external_grant_list(&settings, list_args)
        .await
        .unwrap();
    assert_eq!(list.grants, vec![confirmed]);
    let encoded = serde_json::to_value(list).unwrap();
    assert_eq!(encoded["grants"][0].as_object().unwrap().len(), 6);
    assert!(!encoded.to_string().contains(&created.token));
}

#[tokio::test]
async fn external_socket_binds_one_grant_and_revokes_open_and_future_connections() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = create(&core, ExternalGrantLevel::Read).await;
    let other = create(&core, ExternalGrantLevel::Read).await;
    drop(core);

    let core = open(dir.path());
    let mut socket = connect(&core).await;
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(core.serve_socket().await.unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let unauth = invoke(&mut socket, "storage_move", json!({})).await;
    assert_eq!(unauth["error"]["code"], -32001);
    let missing = send(&mut socket, request("external_authenticate", json!({})))
        .await
        .unwrap();
    assert_eq!(missing["error"]["code"], -32001);
    let malformed = send(
        &mut socket,
        request("external_authenticate", json!({"token": 7})),
    )
    .await
    .unwrap();
    assert_eq!(malformed["error"]["code"], -32602);
    assert_eq!(
        auth(&mut socket, "not-a-grant").await["error"]["code"],
        -32001
    );
    assert_eq!(
        auth(&mut socket, &"0".repeat(64)).await["error"]["code"],
        -32001
    );
    assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));
    assert_eq!(
        auth(&mut socket, &other.token).await["error"]["code"],
        -32001
    );
    let (run_token, _) = core
        .register_mcp_run(noter_core::McpRegistration {
            llm_run_id: "takeover".into(),
            call_id: None,
            cloud: false,
            tools: vec!["search_calls".into()],
            live: false,
        })
        .unwrap();
    let mut separate = connect(&core).await;
    assert_eq!(
        auth(&mut separate, &run_token).await["error"]["code"],
        -32001
    );
    for (stream, token) in [(&mut socket, &run_token), (&mut separate, &created.token)] {
        let denied = send(
            stream,
            json!({
                "jsonrpc": "2.0", "id": 42, "method": "search_calls",
                "context": {"token": token, "llm_run_id": "takeover", "cloud": false}, "params": {}
            }),
        )
        .await
        .unwrap();
        assert_eq!(denied["error"]["code"], -32001);
    }
    let per_run = send(
        &mut separate,
        json!({
            "jsonrpc": "2.0", "id": 42, "method": "search_calls",
            "context": {"token": run_token, "llm_run_id": "takeover", "cloud": false},
            "params": {"query": "absent"}
        }),
    )
    .await
    .unwrap();
    assert!(per_run["result"].is_object(), "{per_run}");
    assert_eq!(
        auth(&mut separate, &other.token).await["error"]["code"],
        -32001
    );
    let settings = window(WindowLabel::Settings);
    let revoke = ExternalGrantIdArgs {
        grant_id: created.grant.id,
    };
    for _ in 0..2 {
        core.external_grant_revoke(&settings, revoke.clone())
            .await
            .unwrap();
    }
    let mut reply = String::new();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), socket.read_line(&mut reply))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(
        auth(&mut connect(&core).await, &created.token).await["error"]["code"],
        -32001
    );
    assert_eq!(
        core.external_grant_list(&settings, NoArgs {})
            .await
            .unwrap()
            .grants,
        vec![other.grant]
    );
    core.shutdown().await;
    drop(core);
    let reopened = open(dir.path());
    assert_eq!(
        auth(&mut connect(&reopened).await, &created.token).await["error"]["code"],
        -32001
    );
}

#[tokio::test]
async fn external_invocation_checks_exact_names_and_current_grant_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let destination = dir.path().join("outside");
    for (level, may_edit, may_delete) in [
        (ExternalGrantLevel::Read, false, false),
        (ExternalGrantLevel::Edit, true, false),
        (ExternalGrantLevel::Delete, true, true),
    ] {
        let created = create(&core, level).await;
        let mut socket = connect(&core).await;
        assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));
        let discovery = send(&mut socket, request("list_commands", json!({})))
            .await
            .unwrap();
        assert_eq!(discovery["result"]["error"]["code"], "not_implemented");
        assert!(discovery["result"].get("commands").is_none());
        for (command, args, allowed) in [
            (
                "transcript_snapshot",
                json!({"call_id": "call_unknown"}),
                true,
            ),
            (
                "item_edit",
                json!({"item_id": "itm_unknown", "rev": 1, "patch": {}}),
                may_edit,
            ),
            (
                "calls_delete",
                json!({"call_ids": ["call_unknown"]}),
                may_delete,
            ),
        ] {
            let code = if allowed {
                "not_implemented"
            } else {
                "permission_denied"
            };
            assert_eq!(
                invoke(&mut socket, command, args).await["result"]["error"]["code"],
                code,
                "{command}"
            );
        }
        for command in COMMANDS
            .iter()
            .filter(|spec| spec.external_access == ExternalAccess::Never)
        {
            assert_eq!(
                invoke(&mut socket, command.name, json!({"path": destination})).await["result"]
                    ["error"]["code"],
                "permission_denied",
                "{}",
                command.name
            );
        }
        for command in ["ITEM_EDIT", "item_edit ", "made_up_command"] {
            assert_eq!(
                invoke(&mut socket, command, json!({})).await["result"]["error"]["code"],
                "invalid_input"
            );
        }
        assert_eq!(
            invoke(&mut socket, "transcript_snapshot", json!({"call_id": []})).await["result"]
                ["error"]["code"],
            "invalid_input"
        );
        core.external_grant_set_level(
            &window(WindowLabel::Settings),
            ExternalGrantSetLevelArgs {
                grant_id: created.grant.id,
                access_level: ExternalGrantLevel::Read,
                rev: created.grant.rev,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            invoke(&mut socket, "item_edit", json!({})).await["result"]["error"]["code"],
            "permission_denied"
        );
    }
    assert!(!destination.exists());
    assert_eq!(common::count(dir.path(), "SELECT COUNT(*) FROM changes"), 0);
    assert_eq!(
        common::count(dir.path(), "SELECT COUNT(*) FROM job_runs"),
        0
    );
    assert_eq!(
        common::count(dir.path(), "SELECT COUNT(*) FROM audit_log"),
        0
    );
}

#[tokio::test]
async fn excluded_external_commands_leave_policy_and_native_actions_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let actions = Arc::new(Actions::default());
    let core = Arc::new(
        Core::open(
            dir.path(),
            CoreDeps {
                native_ops: actions.clone(),
                engine: actions.clone(),
                surfaces: actions.clone(),
                ..deps()
            },
        )
        .unwrap(),
    );
    let settings = window(WindowLabel::Settings);
    let original = core.settings_get(&settings, NoArgs {}).await.unwrap();
    let protected = core
        .settings_update(
            &settings,
            SettingsUpdateArgs {
                rev: original.rev,
                section: SettingsSection::Privacy(PrivacySettings {
                    mode: PrivacyMode::LocalOnly,
                    ..original.privacy
                }),
            },
        )
        .await
        .unwrap();
    let source_scope = SourceScope::Limited {
        call_types: vec![CallTypeId("planning".into())],
        people: vec![],
    };
    core.store()
        .insert_batch(vec![
            common::call("call_protected", 1),
            common::call("call_share", 2),
            common::item("itm_share", "call_share", "action_item", None),
            common::row(
                "sources",
                &[
                    ("id", json!("src_protected")),
                    ("rev", json!(1)),
                    ("kind", json!("folder")),
                    ("mode", json!("indexed")),
                    ("name", json!("Protected folder")),
                    ("location", json!(dir.path())),
                    ("privacy_class", json!("sensitive")),
                    (
                        "scope",
                        json!(serde_json::to_string(&source_scope).unwrap()),
                    ),
                    ("status", json!(json!({"type": "idle"}).to_string())),
                ],
            ),
        ])
        .unwrap();
    core.capture_set_sensitive(
        &window(WindowLabel::Main),
        SensitiveArgs {
            call_id: CallId::new("call_protected"),
            sensitive: true,
        },
    )
    .await
    .unwrap();

    common::exec(
        dir.path(),
        "UPDATE calls SET outputs_status = 'ready' WHERE id = 'call_share'",
    )
    .unwrap();

    let counts = ["changes", "job_runs", "audit_log"]
        .map(|table| common::count(dir.path(), &format!("SELECT COUNT(*) FROM {table}")));
    let _ = std::mem::take(&mut *actions.0.lock().unwrap());
    let commands = [
        (
            "settings_update",
            json!(SettingsUpdateArgs {
                rev: protected.rev,
                section: SettingsSection::Privacy(PrivacySettings {
                    mode: PrivacyMode::CloudAllowed,
                    ..protected.privacy.clone()
                }),
            }),
        ),
        (
            "capture_set_sensitive",
            json!(SensitiveArgs {
                call_id: CallId::new("call_protected"),
                sensitive: false,
            }),
        ),
        (
            "source_update",
            json!(SourceUpdateArgs {
                source_id: SourceId::new("src_protected"),
                rev: Rev(1),
                name: None,
                schedule: None,
                privacy: Some(PrivacyClass::Normal),
                scope: Some(SourceScope::AllCalls),
            }),
        ),
        (
            "storage_move",
            json!(StorageMoveArgs {
                path: Some(destination.path().display().to_string())
            }),
        ),
        (
            "share_copy",
            json!(ShareCopyArgs {
                call_id: CallId::new("call_share"),
                scope: ShareScope {
                    sections: vec![],
                    item_ids: vec![],
                    include_unreviewed: false
                },
                format: ShareFormat::Markdown,
            }),
        ),
        (
            "open_external",
            json!({"target": {"type": "url", "url": "https://example.com"}}),
        ),
        ("window_show_call", json!({})),
        (
            "permission_request",
            json!(PermissionArgs {
                kind: PermissionKind::SystemAudio
            }),
        ),
    ];

    for level in [
        ExternalGrantLevel::Read,
        ExternalGrantLevel::Edit,
        ExternalGrantLevel::Delete,
    ] {
        let created = create(&core, level).await;
        let mut socket = connect(&core).await;
        assert_eq!(auth(&mut socket, &created.token).await["result"], json!({}));
        for (command, args) in &commands {
            assert_eq!(
                invoke(&mut socket, command, args.clone()).await["result"]["error"]["code"],
                "permission_denied",
                "{level:?} {command}"
            );
        }

        let current = core.settings_get(&settings, NoArgs {}).await.unwrap();
        assert_eq!(current.privacy, protected.privacy);
        assert_eq!(current.rev, protected.rev);
        assert_eq!(current.general.storage_path, protected.general.storage_path);
        assert_eq!(
            common::text(
                dir.path(),
                "SELECT privacy_class FROM calls WHERE id = 'call_protected'"
            )
            .as_deref(),
            Some("sensitive")
        );
        let sources = core.sources_list(&settings, NoArgs {}).await.unwrap();
        let source = &sources.sources[0];
        assert_eq!(source.id, SourceId::new("src_protected"));
        assert_eq!(source.privacy, PrivacyClass::Sensitive);
        assert_eq!(source.scope, source_scope);
        assert_eq!(source.rev, Rev(1));
        assert!(destination.path().read_dir().unwrap().next().is_none());
        assert_eq!(
            ["changes", "job_runs", "audit_log"]
                .map(|table| common::count(dir.path(), &format!("SELECT COUNT(*) FROM {table}"))),
            counts
        );
        let recorded = actions.0.lock().unwrap();
        assert!(recorded.is_empty(), "{level:?} triggered {recorded:?}");
    }

    // The local path exercises the same fixtures and confirms all four recording seams work.
    let main = window(WindowLabel::Main);
    for command in [
        "share_copy",
        "open_external",
        "window_show_call",
        "permission_request",
    ] {
        let (_, args) = commands.iter().find(|(name, _)| *name == command).unwrap();
        dispatch_json(&*core, &main, command, args.clone(), None)
            .await
            .unwrap();
    }
    assert_eq!(
        *actions.0.lock().unwrap(),
        [
            "clipboard write",
            "open external target",
            "show call window",
            "engine launch"
        ]
    );
}

#[tokio::test]
async fn external_field_rules_refuse_item_policy_fields_and_new_speaker_people() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    core.store()
        .insert_batch(vec![
            common::call("call_a", 1),
            common::person("per_a", "Named"),
            common::person("per_b", "Other"),
            common::speaker("spk_a", "call_a", "Named", Some("per_a"), Some(1)),
            common::speaker("spk_b", "call_a", "Unknown", None, Some(2)),
            common::item("itm_a", "call_a", "action_item", None),
            common::row(
                "segments",
                &[
                    ("id", json!("seg_a")),
                    ("call_id", json!("call_a")),
                    ("speaker_id", json!("spk_b")),
                    ("channel", json!("sys")),
                    ("pass", json!("live")),
                    ("t0_ms", json!(1)),
                    ("t1_ms", json!(1000)),
                    ("text", json!("Hello world")),
                    ("text_norm", json!("hello world")),
                ],
            ),
        ])
        .unwrap();
    let created = create(&core, ExternalGrantLevel::Edit).await;
    let ext = CommandCtx {
        caller: Caller::External {
            grant_id: created.grant.id,
        },
    };
    let person = json!({"type": "existing", "person_id": "per_b"});
    let commands = [
        (
            "item_edit",
            json!({"item_id":"itm_a","rev":1,"patch":{"text":"Should stay unchanged","is_engineering":false}}),
        ),
        (
            "item_edit",
            json!({"item_id":"itm_a","rev":1,"patch":{"linked_issue":{"type":"clear"}}}),
        ),
        (
            "transcript_rename_speaker",
            json!({"call_id":"call_a","speaker_id":"spk_b","person":person,"scope":{"type":"whole_call"}}),
        ),
        (
            "transcript_name_speakers",
            json!({"call_id":"call_a","assignments":[{"speaker_id":"spk_b","person":person}]}),
        ),
        (
            "transcript_split_segment",
            json!({"call_id":"call_a","segment_id":"seg_a","at":6,"speaker":{"type":"person","person":person}}),
        ),
        (
            "transcript_rename_speaker",
            json!({"call_id":"call_a","speaker_id":"spk_b","person":{"type":"new","display_name":"New name"},"scope":{"type":"whole_call"}}),
        ),
    ];
    for (command, args) in commands {
        let error = dispatch_json(&*core, &ext, command, args, None)
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidInput, "{command}");
        assert!(
            matches!(error.detail, Some(ErrorDetail::Validation { .. })),
            "{command}: {error}"
        );
    }
    assert_eq!(common::count(dir.path(), "SELECT COUNT(*) FROM changes"), 0);
    let known = json!({"type":"existing","person_id":"per_a"});
    dispatch_json(
        &*core,
        &ext,
        "transcript_split_segment",
        json!({"call_id":"call_a","segment_id":"seg_a","at":6,"speaker":{"type":"person","person":known}}),
        None,
    )
    .await
    .unwrap();
    dispatch_json(
        &*core,
        &ext,
        "transcript_rename_speaker",
        json!({"call_id":"call_a","speaker_id":"spk_b","person":known,"scope":{"type":"whole_call"}}),
        None,
    )
    .await
    .unwrap();
    dispatch_json(
        &*core,
        &ext,
        "transcript_name_speakers",
        json!({
            "call_id":"call_a","assignments":[{"speaker_id":"spk_b","person":known}]
        }),
        None,
    )
    .await
    .unwrap();
    dispatch_json(
        &*core,
        &ext,
        "item_edit",
        json!({
            "item_id":"itm_a","rev":1,"patch":{
                "text":"Allowed edit",
                "owner":{"type":"set","person":known},
                "due":{"type":"set","date":"2026-12-11"}
            }
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        common::text(dir.path(), "SELECT text FROM items WHERE id = 'itm_a'").as_deref(),
        Some("Allowed edit"),
    );
}

fn revoked_at(core: &Core, id: &ExternalGrantId) -> Option<i64> {
    let id = id.as_str().to_owned();
    core.store()
        .read(move |c| {
            c.query_row(
                "SELECT revoked_at FROM external_mcp_grants WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
        })
        .unwrap()
}

/// A clock the test moves.
struct Tick(std::sync::atomic::AtomicI64);

impl noter_core::Clock for Tick {
    fn now(&self) -> TimestampMs {
        TimestampMs(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}

#[tokio::test]
async fn a_revoked_grant_is_terminal_and_stays_refused_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Tick(std::sync::atomic::AtomicI64::new(1_000)));
    let core = Arc::new(
        Core::open(
            dir.path(),
            CoreDeps::new(clock.clone(), Arc::new(common::Events::default())),
        )
        .unwrap(),
    );
    let settings = window(WindowLabel::Settings);
    let created = create(&core, ExternalGrantLevel::Edit).await;
    // Active to Active: the level changes and the token stays the same.
    let level = core
        .external_grant_set_level(
            &settings,
            ExternalGrantSetLevelArgs {
                grant_id: created.grant.id.clone(),
                access_level: ExternalGrantLevel::Read,
                rev: created.grant.rev,
            },
        )
        .await
        .unwrap();
    let id = ExternalGrantIdArgs {
        grant_id: created.grant.id.clone(),
    };
    // Active to Revoked, once: a repeat keeps the first revocation time.
    core.external_grant_revoke(&settings, id.clone())
        .await
        .unwrap();
    assert_eq!(revoked_at(&core, &created.grant.id), Some(1_000));
    clock.0.store(9_000, std::sync::atomic::Ordering::SeqCst);
    core.external_grant_revoke(&settings, id.clone())
        .await
        .unwrap();
    assert_eq!(revoked_at(&core, &created.grant.id), Some(1_000));
    // Revoked is terminal: no level change, no listing, no new connection.
    let refused = core
        .external_grant_set_level(
            &settings,
            ExternalGrantSetLevelArgs {
                grant_id: created.grant.id.clone(),
                access_level: ExternalGrantLevel::Delete,
                rev: level.rev,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotFound);
    assert!(core
        .external_grant_list(&settings, NoArgs {})
        .await
        .unwrap()
        .grants
        .is_empty());
    // It stays refused after the core restarts, and a new grant is a new identity.
    drop(core);
    let core = open(dir.path());
    let mut socket = connect(&core).await;
    let reply = auth(&mut socket, &created.token).await;
    assert_eq!(reply["error"]["code"], -32001);
    let fresh = create(&core, ExternalGrantLevel::Read).await;
    assert_ne!(fresh.grant.id, created.grant.id);
    assert_ne!(fresh.token, created.token);
}
