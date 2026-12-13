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
    let reply = exchange_frame(socket, message).await;
    (!reply.is_empty()).then(|| {
        let frame = reply
            .strip_suffix('\n')
            .expect("unterminated external response");
        serde_json::from_str(frame).unwrap()
    })
}

async fn exchange_frame(socket: &mut BufStream<UnixStream>, message: Value) -> String {
    let line = format!("{}\n", message);
    socket.write_all(line.as_bytes()).await.unwrap();
    socket.flush().await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_line(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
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
    assert!(response["result"]["commands"].is_array(), "{response}");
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
    assert_eq!(response["result"]["error"]["code"], "not_found");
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
async fn external_discovery_returns_schemas_for_the_current_grant() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = create(&core, ExternalGrantLevel::Delete).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &created.token).await;
    let discovery = send(&mut socket, request("list_commands", json!({})))
        .await
        .unwrap();
    let rows = discovery["result"]["commands"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert!(row["args_schema"]
            .as_object()
            .is_some_and(|obj| !obj.is_empty()));
        assert!(row["result_schema"]
            .as_object()
            .is_some_and(|obj| !obj.is_empty()));
    }
    let review = rows
        .iter()
        .find(|row| row["name"] == "items_review_all")
        .unwrap();
    assert_eq!(
        review["args_schema"]["properties"]["kinds"]["type"],
        "array"
    );
    let item = rows.iter().find(|row| row["name"] == "item_get").unwrap();
    assert_eq!(item["result"], "ExternalItemDetail");
    assert!(!has_key(&item["result_schema"], "history"));
}

#[tokio::test]
async fn external_invalid_arguments_identify_the_field_without_echoing_values() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &created.token).await;
    for (command, malformed, path) in [
        (
            "items_review_all",
            json!({"call_id": "call_x", "kinds": "private text"}),
            "kinds",
        ),
        (
            "items_review_all",
            json!({"call_id": "call_x", "kinds": ["private text"]}),
            "kinds[0]",
        ),
        ("items_review_all", json!({"call_id": "call_x"}), "kinds"),
        (
            "item_edit",
            json!({"item_id": "itm_x", "rev": 1, "patch": {"text": ["private text"]}}),
            "patch.text",
        ),
    ] {
        let reply = invoke(&mut socket, command, malformed).await;
        assert_eq!(reply["result"]["error"]["code"], "invalid_input");
        assert_eq!(
            reply["result"]["error"]["detail"],
            json!({"type": "validation", "field": path, "rule": "invalid_format"})
        );
        let wire = reply.to_string();
        assert!(!wire.contains("private text"));
        assert!(!wire.contains("call_x"));
    }
}

#[tokio::test]
async fn external_calls_list_accepts_integral_decimals_and_exponents() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    for (number, accepted) in [
        ("1.0", true),
        ("10e-1", true),
        ("4294967295.0", true),
        ("1.5", false),
        ("4294967296.0", false),
        ("-1.0", false),
    ] {
        let message = request(
            "invoke_command",
            json!({"command": "calls_list", "args": {
                "filter": {}, "sort": "newest", "page": {"limit": "WIRE_NUMBER"}
            }}),
        )
        .to_string()
        .replace("\"WIRE_NUMBER\"", number);
        socket
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        socket.flush().await.unwrap();
        let mut frame = String::new();
        tokio::time::timeout(Duration::from_secs(3), socket.read_line(&mut frame))
            .await
            .unwrap()
            .unwrap();
        let reply: Value = serde_json::from_str(&frame).unwrap();
        if accepted {
            assert!(
                reply["result"]["result"]["rows"].is_array(),
                "{number}: {reply}"
            );
        } else {
            assert_eq!(
                reply["result"]["error"]["code"], "invalid_input",
                "{number}: {reply}"
            );
            assert_eq!(reply["result"]["error"]["detail"]["field"], "page.limit");
        }
    }
}

#[tokio::test]
async fn external_positional_structs_use_the_same_gate_as_named_structs() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    for (command, object, positional, sensitive) in [
        (
            "calls_list",
            json!({"filter": {}, "sort": "newest", "page": {"limit": 1}}),
            json!({"filter": [], "sort": "newest", "page": [null, 1]}),
            false,
        ),
        (
            "transcript_span",
            json!({"span": {"call_id": "call_visible", "t0_ms": 1, "t1_ms": 1000}}),
            json!({"span": ["call_visible", null, 1, 1000]}),
            false,
        ),
        (
            "transcript_span",
            json!({"span": {"call_id": "call_private", "t0_ms": 1, "t1_ms": 1000}}),
            json!({"span": ["call_private", null, 1, 1000]}),
            true,
        ),
    ] {
        if sensitive {
            core.capture_set_sensitive(
                &window(WindowLabel::Main),
                SensitiveArgs {
                    call_id: CallId::new("call_private"),
                    sensitive: true,
                },
            )
            .await
            .unwrap();
        }
        let mut expected = invoke(&mut socket, command, object).await;
        let mut actual = invoke(&mut socket, command, positional).await;
        if sensitive {
            assert_eq!(expected["result"]["error"]["code"], "permission_denied");
        } else {
            assert!(
                expected["result"]["result"].is_object(),
                "{command}: {expected}"
            );
        }
        for reply in [&mut expected, &mut actual] {
            if let Some(segments) = reply["result"]["result"]["segments"].as_array_mut() {
                for segment in segments {
                    assert!(segment["release_token"].is_string());
                    segment["release_token"] = Value::Null;
                }
            }
        }
        assert_eq!(actual, expected, "{command}");
    }
}

#[tokio::test]
async fn external_decode_error_is_compatible_with_the_2_50_typed_client() {
    #[derive(Debug, PartialEq, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum LegacyValidationRule {
        Required,
        TooLong,
        TooShort,
        Duplicate,
        InvalidFormat,
        OutOfRange,
        NoModifier,
    }

    #[derive(serde::Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum LegacyDetail {
        Validation {
            field: String,
            rule: LegacyValidationRule,
        },
    }

    #[derive(serde::Deserialize)]
    struct LegacyError {
        code: ErrorCode,
        detail: Option<LegacyDetail>,
    }

    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let reply = invoke(
        &mut socket,
        "item_get",
        json!({"item_id": ["private text"]}),
    )
    .await;
    let decoded: LegacyError = serde_json::from_value(reply["result"]["error"].clone()).unwrap();
    assert_eq!(decoded.code, ErrorCode::InvalidInput);
    let Some(LegacyDetail::Validation { field, rule }) = decoded.detail else {
        panic!("missing validation detail");
    };
    assert_eq!(field, "item_id");
    assert_eq!(rule, LegacyValidationRule::InvalidFormat);
}

#[tokio::test]
async fn external_decode_error_identifies_fields_inside_tagged_variants() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    for (command, args, field) in [
        (
            "transcript_rename_speaker",
            json!({"call_id": "call_x", "speaker_id": "spk_x", "scope": {"type": "whole_call"},
                "person": {"type": "new", "display_name": ["private text"]}}),
            "person.display_name",
        ),
        (
            "transcript_name_speakers",
            json!({"call_id": "call_x", "assignments": [{"speaker_id": "spk_x", "person":
                {"type": "existing", "person_id": ["private text"]}}]}),
            "assignments[0].person.person_id",
        ),
        (
            "transcript_rename_speaker",
            json!({"call_id": "call_x", "speaker_id": "spk_x", "scope": {"type": "private text"},
                "person": {"type": "existing", "person_id": "per_x"}}),
            "scope.type",
        ),
    ] {
        let reply = invoke(&mut socket, command, args).await;
        assert_eq!(reply["result"]["error"]["code"], "invalid_input");
        assert_eq!(
            reply["result"]["error"]["detail"]["field"], field,
            "{reply}"
        );
        assert!(!reply.to_string().contains("private text"));
    }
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
        let visible = discovery["result"]["commands"]
            .as_array()
            .unwrap_or_else(|| panic!("{discovery}"));
        for spec in COMMANDS {
            let expected = match spec.external_access {
                ExternalAccess::Read => true,
                ExternalAccess::Edit => may_edit,
                ExternalAccess::Delete => may_delete,
                ExternalAccess::Never => false,
            };
            assert_eq!(
                visible.iter().any(|entry| entry["name"] == spec.name),
                expected,
                "{}",
                spec.name
            );
        }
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
                "not_found"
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
        3 * (COMMANDS
            .iter()
            .filter(|spec| spec.external_access == ExternalAccess::Never)
            .count() as i64
            + 9)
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

    let counts = ["changes", "job_runs"]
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

    for (index, level) in [
        ExternalGrantLevel::Read,
        ExternalGrantLevel::Edit,
        ExternalGrantLevel::Delete,
    ]
    .into_iter()
    .enumerate()
    {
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
            ["changes", "job_runs"]
                .map(|table| common::count(dir.path(), &format!("SELECT COUNT(*) FROM {table}"))),
            counts
        );
        assert_eq!(
            common::count(
                dir.path(),
                "SELECT COUNT(*) FROM audit_log WHERE recipient_kind = 'external'"
            ),
            ((index + 1) * commands.len()) as i64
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

async fn set_mode(core: &Core, mode: PrivacyMode) {
    let settings = window(WindowLabel::Settings);
    let current = core.settings_get(&settings, NoArgs {}).await.unwrap();
    core.settings_update(
        &settings,
        SettingsUpdateArgs {
            rev: current.rev,
            section: SettingsSection::Privacy(PrivacySettings {
                mode,
                pseudonymise_names: mode == PrivacyMode::CloudRedacted,
                ..current.privacy
            }),
        },
    )
    .await
    .unwrap();
}

fn transcript_fixture(core: &Core) {
    core.store()
        .insert_batch(vec![
            common::call("call_visible", 1),
            common::call("call_private", 2),
            common::person("per_alex", "Alexandria Example"),
            common::speaker(
                "spk_alex",
                "call_visible",
                "Alexandria Example",
                Some("per_alex"),
                Some(1),
            ),
            common::speaker("spk_unknown", "call_visible", "Speaker 2", None, Some(2)),
            common::item("itm_a", "call_visible", "action_item", None),
            common::row(
                "segments",
                &[
                    ("id", json!("seg_a")),
                    ("call_id", json!("call_visible")),
                    ("speaker_id", json!("spk_alex")),
                    ("channel", json!("sys")),
                    ("pass", json!("live")),
                    ("t0_ms", json!(1)),
                    ("t1_ms", json!(1000)),
                    (
                        "text",
                        json!("Alexandria Example emailed alex@example.org about teh plan"),
                    ),
                    (
                        "text_norm",
                        json!("alexandria example emailed alex@example.org about teh plan"),
                    ),
                ],
            ),
        ])
        .unwrap();
}

#[tokio::test]
async fn external_snapshot_withholds_sensitive_calls_and_audits_redaction() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    core.capture_set_sensitive(
        &window(WindowLabel::Main),
        SensitiveArgs {
            call_id: CallId::new("call_private"),
            sensitive: true,
        },
    )
    .await
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let withheld = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_private"}),
    )
    .await;
    assert_eq!(
        withheld["result"]["error"]["code"], "permission_denied",
        "{withheld}"
    );
    let reply = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_visible"}),
    )
    .await;
    let segment = &reply["result"]["result"]["segments"][0];
    assert_eq!(segment["id"], "seg_a", "{reply}");
    let text = segment["text"].as_str().unwrap();
    assert!(!text.contains("alex@example.org"), "{text}");
    assert_eq!(common::count(dir.path(),
        "SELECT COUNT(*) FROM audit_log WHERE kind = 'tool_result' AND recipient_kind = 'external'
         AND command_or_tool_name = 'transcript_snapshot' AND destination = 'Client'
         AND llm_run_id IS NULL AND runtime_choice IS NULL"), 2);
    assert_eq!(
        core.external_grant_list(&window(WindowLabel::Settings), NoArgs {})
            .await
            .unwrap()
            .grants[0]
            .last_used_at,
        Some(TimestampMs(1234)),
    );
}

#[tokio::test]
async fn external_edit_and_delete_round_trip_history_after_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let main = window(WindowLabel::Main);
    let local = core
        .item_edit(
            &main,
            serde_json::from_value(json!({
                "item_id": "itm_a", "rev": 1, "patch": {"text": "Local edit"}
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let grant = create(&core, ExternalGrantLevel::Delete).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let edit = invoke(
        &mut socket,
        "item_edit",
        json!({
            "item_id": "itm_a", "rev": local.item.rev, "patch": {"text": "External edit"}
        }),
    )
    .await;
    assert!(edit["result"]["result"]["change_id"].is_string(), "{edit}");
    let deleted = invoke(
        &mut socket,
        "calls_delete",
        json!({"call_ids": ["call_private"]}),
    )
    .await;
    assert_eq!(
        deleted["result"],
        json!({"result":{"deleted": 1}}),
        "{deleted}"
    );
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT COUNT(*) FROM calls WHERE id = 'call_private'"
        ),
        0
    );
    assert_eq!(common::count(dir.path(),
        "SELECT COUNT(*) FROM audit_log WHERE recipient_kind = 'external' AND command_or_tool_name = 'calls_delete'"), 1);
    core.external_grant_revoke(
        &window(WindowLabel::Settings),
        ExternalGrantIdArgs {
            grant_id: grant.grant.id.clone(),
        },
    )
    .await
    .unwrap();
    let undone = dispatch_json(
        &*core,
        &main,
        "change_undo",
        json!({
            "target": {"type": "change", "change_id": edit["result"]["result"]["change_id"]}
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(undone["undone"], 1);
    assert_eq!(
        common::text(dir.path(), "SELECT text FROM items WHERE id = 'itm_a'").as_deref(),
        Some("Local edit")
    );
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT count(*) FROM changes WHERE entity_id = 'call_private' AND undoable = 0
         AND before IS NULL AND after IS NULL AND delta IS NULL AND surface IS NULL"
        ),
        1
    );
    let history = dispatch_json(
        &*core,
        &main,
        "history_list",
        json!({
            "target": {"type": "all"}, "actor": "all", "page": {"limit": 50}
        }),
        None,
    )
    .await
    .unwrap();
    let rows = history["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{history}"));
    let actor = serde_json::to_value(Actor::External {
        grant_id: grant.grant.id,
        client_label: "Client".into(),
    })
    .unwrap();
    assert_eq!(
        rows.iter().filter(|row| row["actor"] == actor).count(),
        2,
        "{history}"
    );
    assert!(
        rows.iter()
            .any(|row| row["actor"] == json!({"type": "you"})),
        "{history}"
    );
}

#[tokio::test]
async fn external_projection_omits_local_fields_and_audits_each_grant_level() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let main = window(WindowLabel::Main);
    core.item_edit(
        &main,
        serde_json::from_value(json!({
            "item_id": "itm_a", "rev": 1, "patch": {"text": "Local edit"}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    common::exec(dir.path(),
        "INSERT OR IGNORE INTO jobs (id, kind, trigger) VALUES
           ('job_archive_pass', 'archive_pass', 'after_call'), ('job_post_call', 'post_call', 'after_call');
         INSERT INTO job_runs (id, job_id, subject, started_at, finished_at, status, archive_rerun_rev)
         SELECT 'run_archive', id, 'call_visible', 1, 2, 'succeeded', 1 FROM jobs WHERE kind = 'archive_pass';
         INSERT INTO job_runs (id, job_id, subject, started_at, finished_at, status)
         SELECT 'run_output', id, 'call_visible', 1, 2, 'succeeded' FROM jobs WHERE kind = 'post_call';"
    ).unwrap();
    for level in [
        ExternalGrantLevel::Read,
        ExternalGrantLevel::Edit,
        ExternalGrantLevel::Delete,
    ] {
        let grant = create(&core, level).await;
        let mut socket = connect(&core).await;
        auth(&mut socket, &grant.token).await;
        for (command, args, local_only) in [
            ("item_get", json!({"item_id": "itm_a"}), "history"),
            (
                "call_get",
                json!({"call_id": "call_visible"}),
                "archive_rerun",
            ),
            (
                "outputs_get",
                json!({"call_id": "call_visible"}),
                "processing_run",
            ),
        ] {
            let local = dispatch_json(&*core, &main, command, args.clone(), None)
                .await
                .unwrap();
            let reply = invoke(&mut socket, command, args).await;
            let mut expected = local;
            let embedded = expected
                .as_object_mut()
                .unwrap()
                .remove(local_only)
                .unwrap();
            assert!(
                !embedded.is_null(),
                "{command} must exercise removal of a populated field"
            );
            assert_eq!(reply["result"]["result"], expected, "{reply}");
            let grant_id = grant.grant.id.clone();
            let audited: i64 = core
                .store()
                .read(move |conn| {
                    conn.query_row(
                        "SELECT count(*) FROM audit_log WHERE recipient_kind = 'external'
                     AND kind = 'tool_result' AND grant_id = ?1 AND command_or_tool_name = ?2",
                        [grant_id.as_str(), command],
                        |row| row.get(0),
                    )
                })
                .unwrap();
            assert_eq!(audited, 1, "{level:?} {command}");
        }
    }
}

#[tokio::test]
async fn external_release_tokens_translate_offsets_and_reject_other_views() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let args = json!({"call_id": "call_visible"});
    common::exec(dir.path(),
        r#"UPDATE segments SET corrections = '[{"range":{"start":28,"end":44},"original":"example"}]'
           WHERE id = 'seg_a'"#,
    ).unwrap();
    let first = invoke(&mut socket, "transcript_snapshot", args.clone()).await;
    let second = invoke(&mut socket, "transcript_snapshot", args).await;
    let older = &first["result"]["result"]["segments"][0];
    let segment = &second["result"]["result"]["segments"][0];
    let released = segment["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{second}"));
    let term = released.find("teh").unwrap();
    let start = released[..term].encode_utf16().count();
    let range = json!({"start": start, "end": start + 3});
    assert_eq!(segment["text"], older["text"]);
    assert_eq!(segment["corrections"], json!([]));
    assert_ne!(segment["release_token"], older["release_token"]);
    let mut fix = json!({
        "call_id": "call_visible", "segment_id": "seg_a", "range": range,
        "replacement": "the", "add_to_glossary": true,
    });
    for token in [
        Value::Null,
        older["release_token"].clone(),
        json!("unrecognized"),
    ] {
        fix["release_token"] = token;
        let refused = invoke(&mut socket, "transcript_fix_term", fix.clone()).await;
        assert_eq!(
            refused["result"]["error"]["code"], "invalid_input",
            "{refused}"
        );
    }
    let mut overlap = fix.clone();
    overlap["release_token"] = segment["release_token"].clone();
    overlap["range"] = json!({"start": 1, "end": 4});
    let refused = invoke(&mut socket, "transcript_fix_term", overlap).await;
    assert_eq!(
        refused["result"]["error"]["code"], "invalid_input",
        "{refused}"
    );
    fix["release_token"] = segment["release_token"].clone();
    let mut stale = fix.clone();
    let result = invoke(&mut socket, "transcript_fix_term", fix).await;
    stale["replacement"] = json!("BAD");
    let refused = invoke(&mut socket, "transcript_fix_term", stale).await;
    assert_eq!(
        refused["result"]["error"]["code"], "invalid_input",
        "{refused}"
    );
    assert!(
        result["result"]["result"]["segment"]["text"]
            .as_str()
            .unwrap_or("")
            .ends_with("the plan"),
        "{result}"
    );
    assert!(
        common::text(dir.path(), "SELECT text FROM segments WHERE id = 'seg_a'")
            .unwrap()
            .ends_with("the plan")
    );
    assert!(
        result["result"]["result"]["glossary_term_id"].is_string(),
        "{result}"
    );
    let updated = &result["result"]["result"]["segment"];
    let released = updated["text"].as_str().unwrap();
    let correction: TextRange =
        serde_json::from_value(updated["corrections"][0]["range"].clone()).unwrap();
    let units: Vec<_> = released.encode_utf16().collect();
    assert_eq!(
        String::from_utf16(&units[correction.start as usize..correction.end as usize]).unwrap(),
        "the"
    );
    let at = released[..released.find("the plan").unwrap()]
        .encode_utf16()
        .count();
    let split = invoke(
        &mut socket,
        "transcript_split_segment",
        json!({
            "call_id": "call_visible",
            "segment_id": "seg_a",
            "at": at,
            "speaker": {"type": "existing", "speaker_id": "spk_alex"},
            "expected_text": released,
            "release_token": updated["release_token"],
        }),
    )
    .await;
    assert_eq!(
        split["result"]["result"]["segments"][1]["text"], "the plan",
        "{split}"
    );
    assert!(split["result"]["result"]["change_id"].is_string());
}

#[tokio::test]
async fn external_today_and_proposals_project_nested_span_deltas() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    core.store()
        .insert_batch(vec![common::row(
            "changes",
            &[
                ("id", json!("chg_proposal")),
                ("ts", json!(1)),
                ("actor", json!("job:job_reconcile_terms")),
                ("entity_type", json!("segment")),
                ("entity_id", json!("seg_a")),
                ("field", json!("text")),
                ("before", json!("private before")),
                ("after", json!("private after")),
                ("summary", json!("Apply term")),
                ("reason", json!("Suggested fix")),
                ("status", json!("proposed")),
                ("batch_id", json!("bat_term")),
                ("proposal_kind", json!("apply_term")),
            ],
        )])
        .unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    for (command, args, collection) in [
        ("today_get", json!({}), "proposals"),
        ("proposals_list", json!({"kinds": [], "page": {}}), "rows"),
    ] {
        let mut local = dispatch_json(
            &*core,
            &window(WindowLabel::Main),
            command,
            args.clone(),
            None,
        )
        .await
        .unwrap();
        let reply = invoke(&mut socket, command, args).await;
        let span = local[collection][0]["spans"][0]
            .as_object_mut()
            .unwrap_or_else(|| panic!("missing local span in {command}"));
        assert_eq!(span.remove("before"), Some(json!("private before")));
        assert_eq!(span.remove("after"), Some(json!("private after")));
        let result = &reply["result"]["result"];
        assert_eq!(*result, local, "{reply}");
        for key in [
            "before",
            "after",
            "history",
            "embedding",
            "embeddings",
            "archive_rerun",
            "processing_run",
        ] {
            assert!(!has_key(result, key), "{key} in {reply}");
        }
    }
}

fn has_key(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(object) => {
            object.contains_key(name) || object.values().any(|value| has_key(value, name))
        }
        Value::Array(values) => values.iter().any(|value| has_key(value, name)),
        _ => false,
    }
}

#[tokio::test]
async fn external_name_pseudonyms_are_stable_restore_on_edit_and_end_with_the_connection() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    for _ in 0..2 {
        let reply = invoke(
            &mut socket,
            "transcript_snapshot",
            json!({"call_id": "call_visible"}),
        )
        .await;
        let segment = &reply["result"]["result"]["segments"][0];
        let text = segment["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        assert!(text.starts_with("Person 1 emailed"), "{text}");
        assert_eq!(segment["speaker"]["label"]["person"]["id"], "per_alex");
        assert_eq!(
            segment["speaker"]["label"]["person"]["display_name"],
            "Person 1"
        );
    }
    let edit = invoke(
        &mut socket,
        "item_edit",
        json!({
            "item_id": "itm_a", "rev": 1, "patch": {"text": "Ask Person 1"}
        }),
    )
    .await;
    assert_eq!(edit["result"]["result"]["item"]["rev"], 2, "{edit}");
    assert_eq!(
        common::text(dir.path(), "SELECT text FROM items WHERE id = 'itm_a'").as_deref(),
        Some("Ask Alexandria Example"),
    );
    let mut fresh = connect(&core).await;
    auth(&mut fresh, &grant.token).await;
    let refused = invoke(
        &mut fresh,
        "item_edit",
        json!({
            "item_id": "itm_a", "rev": 2, "patch": {"text": "Ask Person 1 again"}
        }),
    )
    .await;
    assert_eq!(
        refused["result"]["error"]["code"], "invalid_input",
        "{refused}"
    );
    assert_eq!(
        common::count(dir.path(), "SELECT rev FROM items WHERE id = 'itm_a'"),
        2
    );
}

#[tokio::test]
async fn external_large_snapshot_and_failed_audit_return_only_transport_errors() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    common::exec(
        dir.path(),
        "UPDATE segments SET text = replace(hex(zeroblob(524288)), '0', 'x') WHERE id = 'seg_a'",
    )
    .unwrap();
    let large = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_visible"}),
    )
    .await;
    assert_eq!(large["error"]["code"], -32003, "{large}");
    assert!(large["result"].is_null());
    assert_eq!(
        common::count(dir.path(), "SELECT count(*) FROM audit_log"),
        0
    );
    common::exec(dir.path(),
        "UPDATE segments SET text = 'small' WHERE id = 'seg_a';
        CREATE TRIGGER reject_external_audit BEFORE INSERT ON audit_log WHEN NEW.recipient_kind = 'external'
        BEGIN SELECT RAISE(ABORT, 'unable to write audit'); END;",
    ).unwrap();
    let failed = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_visible"}),
    )
    .await;
    assert_eq!(failed["error"]["code"], -32603, "{failed}");
    assert!(failed["result"].is_null());
    assert_eq!(
        common::count(dir.path(), "SELECT count(*) FROM audit_log"),
        0
    );
}

struct AuditDestination(PathBuf);

impl NativeOps for AuditDestination {
    fn save_panel<'a>(&'a self, _: &'a str, kind: SaveKind) -> BoxFuture<'a, Option<PathBuf>> {
        let path = self.0.join(match kind {
            SaveKind::Markdown => "audit.md",
            _ => "audit.json",
        });
        Box::pin(async move { Some(path) })
    }

    fn open_panel(&self, _: SaveKind) -> BoxFuture<'_, Option<PathBuf>> {
        Box::pin(async { None })
    }

    fn clipboard_write(&self, _: &noter_core::ClipboardText) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }

    fn launch(
        &self,
        _: LaunchPath,
        _: &noter_core::LaunchRequest,
    ) -> BoxFuture<'_, Result<(), ErrorCode>> {
        Box::pin(async { Ok(()) })
    }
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
async fn audit_list_identifies_external_release_and_keeps_model_run_fields_null() {
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::open(
            dir.path(),
            CoreDeps {
                llm: noter_core::Adapters::scripted(&noter_core::Scripted::new()),
                ..deps()
            },
        )
        .unwrap(),
    );
    transcript_fixture(&core);
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let reply = invoke(&mut socket, "call_get", json!({"call_id": "call_visible"})).await;
    assert!(reply["result"]["result"].is_object(), "{reply}");
    let run = noter_core::testing::llm_run(
        &core,
        noter_llm::Skill::PostCall.id(),
        vec![("seg_1".into(), "Model run input".into())],
    )
    .await
    .unwrap();

    let page = dispatch_json(
        &*core,
        &window(WindowLabel::Settings),
        "audit_list",
        json!({"page": {}}),
        None,
    )
    .await
    .unwrap();
    let rows = page["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let external = rows
        .iter()
        .find(|row| row["kind"] == "tool_result")
        .unwrap();
    assert_eq!(external["destination"], grant.grant.client_label);
    assert_eq!(external["recipient_kind"], "external");
    assert_eq!(external["grant_id"], json!(grant.grant.id));
    assert_eq!(external["command_or_tool_name"], "call_get");
    assert_eq!(external.get("llm_run_id"), Some(&Value::Null));
    assert_eq!(external.get("runtime"), Some(&Value::Null));

    let model = rows.iter().find(|row| row["kind"] == "run").unwrap();
    assert_eq!(model["llm_run_id"], run["llm_run_id"]);
    for field in ["recipient_kind", "grant_id", "command_or_tool_name"] {
        assert_eq!(model.get(field), Some(&Value::Null), "{field}");
    }
}

#[tokio::test]
async fn external_audit_export_keeps_grant_and_command_with_duplicate_labels() {
    let dir = tempfile::tempdir().unwrap();
    let core = Arc::new(
        Core::open(
            dir.path(),
            CoreDeps {
                native_ops: Arc::new(AuditDestination(dir.path().to_owned())),
                ..deps()
            },
        )
        .unwrap(),
    );
    transcript_fixture(&core);
    let first = create(&core, ExternalGrantLevel::Read).await;
    let second = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &first.token).await;
    let reply = invoke(&mut socket, "call_get", json!({"call_id": "call_visible"})).await;
    assert!(reply["result"]["result"].is_object(), "{reply}");
    let settings = window(WindowLabel::Settings);
    let list = core
        .external_grant_list(&settings, NoArgs {})
        .await
        .unwrap();
    for grant in list.grants {
        let expected = (grant.id == first.grant.id).then_some(TimestampMs(1234));
        assert_eq!(grant.last_used_at, expected);
        if expected.is_none() {
            assert_eq!(grant.id, second.grant.id);
        }
    }
    for format in [LogFormat::Json, LogFormat::Markdown] {
        let export = core
            .audit_export(
                &settings,
                AuditExportArgs {
                    from: None,
                    to: None,
                    call_id: None,
                    format,
                },
            )
            .await
            .unwrap();
        let body = std::fs::read_to_string(export.path).unwrap();
        if format == LogFormat::Json {
            let exported: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(exported[0]["destination"], "Client");
            assert_eq!(exported[0]["recipient_kind"], "external");
            assert_eq!(exported[0]["grant_id"], json!(first.grant.id));
            assert_eq!(exported[0]["command_or_tool_name"], "call_get");
            assert!(exported[0]["llm_run_id"].is_null() && exported[0]["runtime"].is_null());
        } else {
            assert!(body.contains("External client: Client"), "{body}");
            assert!(body.contains("call\\_get"), "{body}");
            assert!(
                body.contains(&first.grant.id.as_str().replace('_', "\\_")),
                "{body}"
            );
        }
    }
}

#[tokio::test]
async fn external_tags_require_policy_for_every_contributing_call() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    common::exec(
        dir.path(),
        "INSERT INTO call_tags VALUES ('call_private', 'Private tag', 'private tag')",
    )
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let allowed = invoke(&mut socket, "tags_list", json!({})).await;
    assert_eq!(allowed["result"]["result"]["tags"][0]["tag"], "Private tag");
    core.capture_set_sensitive(
        &window(WindowLabel::Main),
        SensitiveArgs {
            call_id: CallId::new("call_private"),
            sensitive: true,
        },
    )
    .await
    .unwrap();
    let refused = invoke(&mut socket, "tags_list", json!({})).await;
    assert_eq!(refused["result"]["error"]["code"], "permission_denied");
    assert!(refused["result"].get("result").is_none());
}

#[tokio::test]
async fn external_ask_verifies_source_scope_per_originating_turn() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let citation = json!([{
        "n": 1, "strength": "strong", "quote": "A document excerpt", "deleted": false,
        "provenance": {
            "type": "document", "source_id": "src_fixture", "document_id": "doc_fixture",
            "chunk_id": "dch_fixture", "title": "Notes", "source_name": "Folder"
        }
    }]);
    let scoped = json!({"call_id": "call_visible", "include_documents": true});
    let unscoped = json!({"include_documents": true});
    core.store().on_writer(move |conn| {
        conn.execute_batch(
            "INSERT INTO sources (id, rev, kind, mode, name, location, privacy_class, scope, status)
               VALUES ('src_fixture', 1, 'folder', 'indexed', 'Folder', '/fixture', 'normal',
                       '{\"type\":\"all_calls\"}', '{}');
             INSERT INTO documents (id, source_id, uri, title, mime, content_hash, indexed_at)
               VALUES ('doc_fixture', 'src_fixture', 'notes.md', 'Notes', 'text/markdown', 'hash', 1);
             INSERT INTO doc_chunks (id, document_id, heading_path, text, text_norm, token_count)
               VALUES ('dch_fixture', 'doc_fixture', '[]', 'A document excerpt', 'a document excerpt', 3);",
        ).map_err(internal)?;
        conn.execute("INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', ?1, 2)", [scoped.to_string()])
            .map_err(internal)?;
        for (id, scope, at) in [("turn_first", unscoped, 1), ("turn_second", scoped, 2)] {
            conn.execute(
                "INSERT INTO ask_turns (id, thread_id, question, answer_md, citations, found, asked_at, scope)
                 VALUES (?1, 'ask_fixture', 'Question', 'Answer', ?2, 1, ?3, ?4)",
                noter_db::rusqlite::params![id, citation.to_string(), at, scope.to_string()],
            ).map_err(internal)?;
        }
        Ok(())
    }).unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let args = json!({"thread_id": "ask_fixture"});
    let allowed = invoke(&mut socket, "ask_thread_get", args.clone()).await;
    assert_eq!(
        allowed["result"]["result"]["turns"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let limited = SourceScope::Limited {
        call_types: vec![CallTypeId("planning".into())],
        people: vec![],
    };
    core.store()
        .on_writer(move |conn| {
            conn.execute(
                "UPDATE sources SET scope = ?1 WHERE id = 'src_fixture'",
                [serde_json::to_string(&limited).unwrap()],
            )
            .map_err(internal)?;
            Ok(())
        })
        .unwrap();
    let refused = invoke(&mut socket, "ask_thread_get", args.clone()).await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    assert!(refused["result"].get("result").is_none());

    common::exec(dir.path(), "DELETE FROM ask_turns WHERE id = 'turn_first'").unwrap();
    let scoped = invoke(&mut socket, "ask_thread_get", args).await;
    assert_eq!(
        scoped["result"]["result"]["turns"][0]["turn_id"], "turn_second",
        "{scoped}"
    );
}

#[tokio::test]
async fn external_call_reads_pseudonymise_unconfirmed_invitees() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    common::exec(
        dir.path(),
        "INSERT INTO call_guests (id, call_id, display_name)
         VALUES ('invite_fixture', 'call_visible', 'Flora Example')",
    )
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let detail = invoke(&mut socket, "call_get", json!({"call_id": "call_visible"})).await;
    let list_args = json!({"filter": {}, "sort": "newest", "page": {}});
    let listing = invoke(&mut socket, "calls_list", list_args).await;
    fn invite(value: &Value) -> Option<&str> {
        if let Some(name) = value["invited_guests"]
            .as_array()
            .and_then(|names| names.first())
        {
            return name.as_str();
        }
        match value {
            Value::Object(object) => object.values().find_map(invite),
            Value::Array(values) => values.iter().find_map(invite),
            _ => None,
        }
    }
    let alias = invite(&detail["result"]["result"]).unwrap_or_else(|| panic!("{detail}"));
    assert!(alias.starts_with("Person "), "{detail}");
    assert_eq!(
        invite(&listing["result"]["result"]),
        Some(alias),
        "{listing}"
    );
}

#[tokio::test]
async fn external_glossary_arrays_restore_known_names_and_refuse_unknown_names() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let fields = ["variants_latin", "variants_cyrillic", "spoken_forms"];
    let mut fixture = json!({"term": "Project name", "always_apply": false});
    for field in fields {
        fixture[field] = json!(["Alexandria Example"]);
    }
    dispatch_json(
        &*core,
        &window(WindowLabel::Settings),
        "glossary_upsert",
        fixture,
        None,
    )
    .await
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let learned = invoke(
        &mut socket,
        "transcript_snapshot",
        json!({"call_id": "call_visible"}),
    )
    .await;
    assert!(learned["result"]["result"]["segments"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("Person 1"));
    let list = invoke(&mut socket, "glossary_list", json!({})).await;
    let term = &list["result"]["result"]["terms"][0];
    let mut edit = json!({
        "id": term["id"], "rev": term["rev"], "term": "Updated project name", "always_apply": false,
    });
    for field in fields {
        assert_eq!(term[field], json!(["Person 1"]), "{list}");
        edit[field] = term[field].clone();
    }
    let saved = invoke(&mut socket, "glossary_upsert", edit.clone()).await;
    let local = dispatch_json(
        &*core,
        &window(WindowLabel::Settings),
        "glossary_list",
        json!({}),
        None,
    )
    .await
    .unwrap();
    for field in fields {
        assert_eq!(
            local["terms"][0][field],
            json!(["Alexandria Example"]),
            "{saved}"
        );
    }
    edit["rev"] = local["terms"][0]["rev"].clone();
    for field in fields {
        let known = std::mem::replace(&mut edit[field], json!(["Person 999"]));
        let refused = invoke(&mut socket, "glossary_upsert", edit.clone()).await;
        assert_eq!(
            refused["result"]["error"]["code"], "invalid_input",
            "{refused}"
        );
        edit[field] = known;
    }
    let after = dispatch_json(
        &*core,
        &window(WindowLabel::Settings),
        "glossary_list",
        json!({}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(after, local);
}

#[tokio::test]
async fn external_frame_limit_counts_redacted_payload_envelope_and_newline() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let snapshot = request(
        "invoke_command",
        json!({
            "command": "transcript_snapshot", "args": {"call_id": "call_visible"}
        }),
    );
    let sample = exchange_frame(&mut socket, snapshot.clone()).await;
    let capacity = 1_048_576 - sample.len();
    for (padding, expected) in [(capacity, None), (capacity + 1, Some(-32003))] {
        let sample_text = "Alexandria Example emailed alex@example.org about teh plan";
        core.store()
            .on_writer(move |conn| {
                conn.execute(
                    "UPDATE segments SET text = ?1 WHERE id = 'seg_a'",
                    [format!("{sample_text}{}", "x".repeat(padding))],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        let frame = exchange_frame(&mut socket, snapshot.clone()).await;
        let reply: Value = serde_json::from_str(&frame).unwrap();
        if let Some(error) = expected {
            assert_eq!(reply["error"]["code"], error);
            assert!(reply["result"].is_null());
        } else {
            assert_eq!(frame.len(), 1_048_576, "{:?}", reply["error"]);
            assert!(!reply.to_string().contains("alex@example.org"));
        }
    }
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT count(*) FROM audit_log WHERE recipient_kind = 'external'
         AND bytes_out = 1048576 AND redaction_map_id IS NOT NULL"
        ),
        1
    );
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT count(*) FROM audit_log WHERE recipient_kind = 'external'"
        ),
        2
    );
}

#[tokio::test]
async fn external_people_aggregates_require_policy_for_attendance_and_owned_items() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    core.store()
        .insert_batch(vec![
            common::speaker(
                "spk_private",
                "call_private",
                "Alexandria Example",
                Some("per_alex"),
                Some(1),
            ),
            common::item(
                "itm_private",
                "call_private",
                "action_item",
                Some("per_alex"),
            ),
        ])
        .unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let allowed = invoke(&mut socket, "people_list", json!({"query": "Alexandria"})).await;
    assert_eq!(
        allowed["result"]["result"]["people"][0]["last_call_at"], 2,
        "{allowed}"
    );
    core.capture_set_sensitive(
        &window(WindowLabel::Main),
        SensitiveArgs {
            call_id: CallId::new("call_private"),
            sensitive: true,
        },
    )
    .await
    .unwrap();
    let refused = invoke(&mut socket, "people_list", json!({"query": "Alexandria"})).await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    common::exec(dir.path(), "DELETE FROM speakers WHERE id = 'spk_private'").unwrap();
    let refused = invoke(&mut socket, "person_get", json!({"person_id": "per_alex"})).await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
}

#[tokio::test]
async fn external_call_tags_restore_released_names_in_add_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    common::exec(
        dir.path(),
        "INSERT INTO call_tags VALUES ('call_visible', 'Alexandria Example', 'alexandria example')",
    )
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let released = invoke(&mut socket, "tags_list", json!({})).await;
    let name = &released["result"]["result"]["tags"][0]["tag"];
    assert_eq!(name, "Person 1");
    let edit = json!({"call_ids": ["call_visible"], "add": [format!("Review {name}", name = name.as_str().unwrap())], "remove": [name]});
    let result = invoke(&mut socket, "call_tags_set", edit).await;
    assert!(result["result"].get("result").is_some(), "{result}");
    let local = || {
        core.store()
            .read(|conn| {
                conn.prepare("SELECT tag FROM call_tags ORDER BY tag")?
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .unwrap()
    };
    assert_eq!(local(), ["Review Alexandria Example"]);
    for (add, remove) in [
        (json!(["Person 999"]), json!([])),
        (json!(["New"]), json!(["Person 999"])),
    ] {
        let refused = invoke(
            &mut socket,
            "call_tags_set",
            json!({
                "call_ids": ["call_visible"], "add": add, "remove": remove,
            }),
        )
        .await;
        assert_eq!(
            refused["result"]["error"]["code"], "invalid_input",
            "{refused}"
        );
        assert_eq!(local(), ["Review Alexandria Example"]);
    }
}

#[tokio::test]
async fn external_aggregate_reads_refuse_unlisted_protected_calls() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    core.store()
        .insert_batch(vec![common::item(
            "itm_hidden",
            "call_private",
            "action_item",
            None,
        )])
        .unwrap();
    let requests = [
        ("today_get", json!({})),
        ("ask_scope_presets", json!({})),
        ("perf_overview", json!({"period": "days30"})),
        (
            "calls_list",
            json!({"filter": {}, "sort": "newest", "page": {"limit": 1}}),
        ),
        ("items_list", json!({"filter": {}, "page": {"limit": 1}})),
        ("agents_get", json!({})),
    ];
    for (command, args) in &requests {
        let response = invoke(&mut socket, command, args.clone()).await;
        assert!(
            response["result"].get("result").is_some(),
            "{command}: {response}"
        );
    }
    // This older call is neither the latest preset nor a dashboard review row.
    common::exec(
        dir.path(),
        "UPDATE calls SET started_at = 0, privacy_class = 'sensitive' WHERE id = 'call_private'",
    )
    .unwrap();
    for (command, args) in requests {
        let refused = invoke(&mut socket, command, args).await;
        assert_eq!(
            refused["result"]["error"]["code"], "permission_denied",
            "{command}: {refused}"
        );
    }
}

#[tokio::test]
async fn external_scope_presets_pseudonymise_speaker_labels() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let response = invoke(&mut socket, "ask_scope_presets", json!({})).await;
    let presets = response["result"]["result"]["presets"].as_array().unwrap();
    let preset = presets
        .iter()
        .find(|row| row["id"] == "person:per_alex")
        .unwrap();
    assert_eq!(preset["label"], "Calls with Person 1", "{preset}");
}

#[tokio::test]
async fn external_search_highlights_use_released_snippet_offsets() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudRedacted).await;
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let response = invoke(
        &mut socket,
        "search",
        json!({"query": "plan", "filter": {}}),
    )
    .await;
    let hit = &response["result"]["result"]["calls"][0];
    let snippet = hit["snippet"]
        .as_str()
        .unwrap_or_else(|| panic!("{response}"));
    assert!(!snippet.contains('@'));
    assert!(snippet.starts_with("Person 1"), "{snippet}");
    let units: Vec<_> = snippet.encode_utf16().collect();
    let range = &hit["highlights"][0];
    let start = range["start"].as_u64().unwrap() as usize;
    let end = range["end"].as_u64().unwrap() as usize;
    assert_eq!(String::from_utf16(&units[start..end]).unwrap(), "plan");
}

#[tokio::test]
async fn external_topics_withhold_protected_merge_suggestions() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    let centroid: Vec<u8> = [1.0_f32, 0.0]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect();
    core.store().on_writer(move |conn| {
        conn.execute("INSERT INTO topics VALUES ('top_source', 1, 'Visible project', ?1, 1, 1),
                                                ('top_target', 1, 'Protected project', ?1, 1, 1)",
            [centroid],
        ).map_err(internal)?;
        conn.execute_batch("UPDATE items SET topic_id = 'top_source' WHERE id = 'itm_a';
            INSERT INTO items (id, rev, call_id, kind, text, lang, status, review_state, created_by, topic_id)
                VALUES ('itm_target', 1, 'call_private', 'action_item', 'Private', 'en', 'open', 'accepted', 'user', 'top_target');")
            .map_err(internal)?;
        Ok(())
    }).unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let args = json!({"topic_id": "top_source"});
    let allowed = invoke(&mut socket, "topic_get", args.clone()).await;
    assert_eq!(
        allowed["result"]["result"]["topic"]["merge_suggestion"]["id"], "top_target",
        "{allowed}"
    );
    common::exec(
        dir.path(),
        "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_private'",
    )
    .unwrap();
    let refused = invoke(&mut socket, "topic_get", args).await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
}

#[tokio::test]
async fn external_ask_reads_refuse_unverified_stopped_answers_and_hidden_counts() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    transcript_fixture(&core);
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    common::exec(
        dir.path(),
        "INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', '{}', 1);
         INSERT INTO ask_turns (id, thread_id, question, answer_md, asked_at, citations)
         VALUES ('turn_fixture', 'ask_fixture', 'Question', 'Uncited partial answer', 1, '[]');",
    )
    .unwrap();
    let refused = invoke(
        &mut socket,
        "ask_thread_get",
        json!({"thread_id": "ask_fixture"}),
    )
    .await;
    assert_eq!(refused["error"]["code"], -32603, "{refused}");
    common::exec(
        dir.path(),
        "UPDATE ask_turns SET answer_md = 'No answer found', found = 0, sensitive_skipped = 1",
    )
    .unwrap();
    let refused = invoke(
        &mut socket,
        "ask_thread_get",
        json!({"thread_id": "ask_fixture"}),
    )
    .await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    common::exec(
        dir.path(),
        r#"
        UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_private';
        UPDATE ask_turns SET runtime = 'local', sensitive_skipped = 0,
            meta = '{"call_hits":1,"item_hits":0,"document_hits":0,"elapsed_ms":1}';
    "#,
    )
    .unwrap();
    let refused = invoke(
        &mut socket,
        "ask_thread_get",
        json!({"thread_id": "ask_fixture"}),
    )
    .await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
}

#[tokio::test]
async fn external_item_edit_checks_the_call_that_closed_the_item() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    common::exec(dir.path(),
        "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_private';
         INSERT INTO evidence (id, item_id, source, ref, summary, confidence, dated_at, collected_at, closed_item)
            VALUES ('ev_fixture', 'itm_a', 'call', 'call_private@1-2', 'Closed', 'high', 1, 1, 1);
         UPDATE items SET status = 'closed_by_evidence', closed_by_evidence_id = 'ev_fixture' WHERE id = 'itm_a';",
    ).unwrap();
    let grant = create(&core, ExternalGrantLevel::Edit).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let refused = invoke(
        &mut socket,
        "item_edit",
        json!({
            "item_id": "itm_a", "rev": 1, "patch": {"text": "Updated"}
        }),
    )
    .await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    assert_eq!(
        common::count(dir.path(), "SELECT rev FROM items WHERE id = 'itm_a'"),
        1
    );
}

#[tokio::test]
async fn external_topics_merge_preserves_items_with_protected_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    transcript_fixture(&core);
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    common::exec(
        dir.path(),
        "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_private';
         INSERT INTO topics VALUES ('top_source', 1, 'Source', NULL, 1, 1),
                                  ('top_target', 1, 'Target', NULL, 1, 1);
         INSERT INTO evidence (id, item_id, source, ref, summary, confidence, dated_at, collected_at, closed_item)
            VALUES ('ev_fixture', 'itm_a', 'call', 'call_private@1-2', 'Closed', 'high', 1, 1, 1);
         UPDATE items SET status = 'closed_by_evidence', closed_by_evidence_id = 'ev_fixture',
                          topic_id = 'top_source' WHERE id = 'itm_a';",
    )
    .unwrap();
    let grant = create(&core, ExternalGrantLevel::Delete).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let refused = invoke(
        &mut socket,
        "topics_merge",
        json!({"source": "top_source", "target": "top_target"}),
    )
    .await;
    assert_eq!(
        refused["result"]["error"]["code"], "permission_denied",
        "{refused}"
    );
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT count(*) FROM topics WHERE id IN ('top_source', 'top_target') AND rev = 1",
        ),
        2
    );
    assert_eq!(
        common::count(
            dir.path(),
            "SELECT count(*) FROM items WHERE id = 'itm_a' AND rev = 1
                AND topic_id = 'top_source' AND closed_by_evidence_id = 'ev_fixture'",
        ),
        1
    );
}

#[tokio::test]
async fn external_ask_refuses_a_document_citation_to_a_stale_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    set_mode(&core, PrivacyMode::CloudAllowed).await;
    common::exec(dir.path(), r#"
        INSERT INTO sources (id, rev, kind, mode, name, location, privacy_class, scope, status)
           VALUES ('src_fixture', 1, 'folder', 'indexed', 'Folder', '/fixture', 'normal',
                   '{"type":"all_calls"}', '{}');
        INSERT INTO documents (id, source_id, uri, title, mime, content_hash, indexed_at)
           VALUES ('doc_fixture', 'src_fixture', 'notes.md', 'Notes', 'text/markdown', 'hash', 1);
        INSERT INTO doc_chunks (id, document_id, heading_path, text, text_norm, token_count)
           VALUES ('dch_fixture', 'doc_fixture', '[]', 'A document excerpt', 'a document excerpt', 3);
        INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', '{}', 1);
        INSERT INTO ask_turns (id, thread_id, question, answer_md, asked_at, found, citations)
           VALUES ('turn_fixture', 'ask_fixture', 'Question', 'Answer [1]', 1, 1,
                   '[{"n":1,"strength":"strong","quote":"A document excerpt","deleted":false,
                      "provenance":{"type":"document","source_id":"src_fixture","document_id":"doc_fixture",
                                    "chunk_id":"dch_fixture","title":"Notes","source_name":"Folder"}}]');
    "#).unwrap();
    let grant = create(&core, ExternalGrantLevel::Read).await;
    let mut socket = connect(&core).await;
    auth(&mut socket, &grant.token).await;
    let args = json!({"thread_id": "ask_fixture"});
    let allowed = invoke(&mut socket, "ask_thread_get", args.clone()).await;
    assert_eq!(
        allowed["result"]["result"]["turns"][0]["answer_md"], "Answer [1]",
        "{allowed}"
    );
    common::exec(
        dir.path(),
        "DELETE FROM doc_chunks WHERE id = 'dch_fixture'",
    )
    .unwrap();
    let refused = invoke(&mut socket, "ask_thread_get", args).await;
    assert_eq!(refused["error"]["code"], -32603, "{refused}");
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
