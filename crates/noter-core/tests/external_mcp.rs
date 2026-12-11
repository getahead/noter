#[allow(dead_code)]
#[path = "common/mod.rs"]
mod common;
#[path = "common/test_support.rs"]
mod test_support;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use noter_core::{Core, CoreDeps};
use noter_protocol::ipc::{dispatch_json, Caller, CommandCtx, CoreApi, ExternalAccess, COMMANDS};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufStream};
use tokio::net::UnixStream;

fn open(path: &Path) -> Arc<Core> {
    Arc::new(
        Core::open(
            path,
            CoreDeps::new(
                Arc::new(test_support::FixedClock::at(1234)),
                Arc::new(common::Events::default()),
            ),
        )
        .unwrap(),
    )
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
    let line = format!("{}\n", message);
    socket.write_all(line.as_bytes()).await.unwrap();
    socket.flush().await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(3), socket.read_line(&mut reply))
        .await
        .unwrap()
        .unwrap();
    (!reply.is_empty()).then(|| {
        let response: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(response["id"], message["id"]);
        response
    })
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
