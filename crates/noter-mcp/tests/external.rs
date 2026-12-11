//! FEATURE cpt-noter-feature-core-external-mcp: the bundled `noter-mcp` in external mode, a real
//! core on a temp data folder, the built binary speaking MCP over its stdio. The grant token
//! comes in the child environment; the binary forwards `list_commands` and `invoke_command`
//! over the core's Unix socket and never replays a request.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use noter_core::{Clock, Core, CoreDeps, EventEmitter};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::{
    ExternalGrantCreateArgs, ExternalGrantCreated, ExternalGrantIdArgs, ExternalGrantLevel,
    WindowLabel,
};
use noter_protocol::TimestampMs;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

struct Quiet;

impl EventEmitter for Quiet {
    fn emit(&self, _: &'static str, _: Value) {}
}

struct FixedClock;

impl Clock for FixedClock {
    fn now(&self) -> TimestampMs {
        TimestampMs(1_792_137_600_000)
    }
}

fn open(dir: &Path) -> Arc<Core> {
    Arc::new(Core::open(dir, CoreDeps::new(Arc::new(FixedClock), Arc::new(Quiet))).unwrap())
}

fn settings() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Settings,
        },
    }
}

async fn grant(core: &Core, level: ExternalGrantLevel) -> ExternalGrantCreated {
    core.external_grant_create(
        &settings(),
        ExternalGrantCreateArgs {
            client_label: "Claude Code".into(),
            access_level: level,
        },
    )
    .await
    .unwrap()
}

/// The binary in external mode on `socket`, its stdio as MCP lines.
struct Bridge {
    _child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    next: u64,
}

impl Bridge {
    async fn start(socket: &Path, token: &str) -> Bridge {
        let mut child = Command::new(env!("CARGO_BIN_EXE_noter-mcp"))
            .arg("--external")
            .arg(socket)
            .env("NOTER_MCP_TOKEN", token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Bridge {
            _child: child,
            stdin,
            out,
            next: 0,
        }
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
        self.stdin.flush().await.unwrap();
        let mut reply = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            self.out.read_line(&mut reply),
        )
        .await
        .expect("the bridge answers")
        .unwrap();
        let reply: Value = serde_json::from_str(&reply).expect("one JSON line");
        assert_eq!(reply["id"], id);
        reply
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.rpc("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }
}

fn schemas() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/mcp-tools.schema.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-discover:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn initialize_and_tools_list_serve_the_two_generated_schemas_without_a_core() {
    let nowhere: PathBuf = "/nonexistent/run/core.sock".into();
    let mut bridge = Bridge::start(&nowhere, "token").await;
    let init = bridge
        .rpc("initialize", json!({"protocolVersion": "2025-06-18"}))
        .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "noter");
    let list = bridge.rpc("tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["list_commands", "invoke_command"]);
    let contract = schemas();
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["inputSchema"], contract[name]["input"]);
        assert_eq!(tool["outputSchema"], contract[name]["output"]);
        assert!(!tool["description"].as_str().unwrap().is_empty());
    }
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-authenticate:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_forwards_over_the_socket_and_a_bad_token_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = grant(&core, ExternalGrantLevel::Read).await;
    let socket = core.serve_socket().await.unwrap();

    let mut bridge = Bridge::start(&socket, &created.token).await;
    let answer = bridge.call("list_commands", json!({})).await;
    assert!(answer["error"].is_null(), "{answer}");
    assert!(
        answer["result"]["structuredContent"].is_object(),
        "{answer}"
    );

    let mut stranger = Bridge::start(&socket, "not-a-token").await;
    let refused = stranger.call("list_commands", json!({})).await;
    assert_eq!(refused["error"]["code"], -32001);
    assert!(!refused.to_string().contains("not-a-token"));
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-revoke:p1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_token_stops_working_at_the_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = grant(&core, ExternalGrantLevel::Read).await;
    let socket = core.serve_socket().await.unwrap();
    let mut bridge = Bridge::start(&socket, &created.token).await;
    assert!(bridge.call("list_commands", json!({})).await["error"].is_null());

    core.external_grant_revoke(
        &settings(),
        ExternalGrantIdArgs {
            grant_id: created.grant.id.clone(),
        },
    )
    .await
    .unwrap();

    let after = bridge.call("list_commands", json!({})).await;
    assert_eq!(after["error"]["code"], -32001, "{after}");
    // A new bridge with the same token is refused as well.
    let mut fresh = Bridge::start(&socket, &created.token).await;
    let refused = fresh
        .call(
            "invoke_command",
            json!({"command": "app_snapshot", "args": {}}),
        )
        .await;
    assert_eq!(refused["error"]["code"], -32001);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_core_calls_say_not_ready_and_the_bridge_reconnects_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = grant(&core, ExternalGrantLevel::Read).await;
    let socket = core.serve_socket().await.unwrap();
    let mut bridge = Bridge::start(&socket, &created.token).await;
    assert!(bridge.call("list_commands", json!({})).await["error"].is_null());

    // The core goes away: the call fails as not ready and is not replayed later.
    drop(core);
    let down = bridge.call("list_commands", json!({})).await;
    assert_eq!(down["error"]["message"], "not_ready", "{down}");
    assert_eq!(down["error"]["code"], -32002);
    // Discovery of the tools still works.
    assert!(bridge.rpc("tools/list", json!({})).await["result"]["tools"].is_array());

    // The core comes back: the grant is still active and the same bridge connects again.
    let core = open(dir.path());
    let again = core.serve_socket().await.unwrap();
    assert_eq!(again, socket);
    let back = bridge.call("list_commands", json!({})).await;
    assert!(back["error"].is_null(), "{back}");
    drop(core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_tool_and_a_bad_method_are_refused_by_the_bridge() {
    let nowhere: PathBuf = "/nonexistent/run/core.sock".into();
    let mut bridge = Bridge::start(&nowhere, "token").await;
    let unknown = bridge.call("search_calls", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32602);
    let method = bridge.rpc("resources/list", json!({})).await;
    assert_eq!(method["error"]["code"], -32601);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_restart_between_two_calls_is_not_seen_by_the_next_call() {
    let dir = tempfile::tempdir().unwrap();
    let core = open(dir.path());
    let created = grant(&core, ExternalGrantLevel::Read).await;
    let socket = core.serve_socket().await.unwrap();
    let mut bridge = Bridge::start(&socket, &created.token).await;
    assert!(bridge.call("list_commands", json!({})).await["error"].is_null());

    // The core restarts while the bridge is idle: the next call finds the dead connection before
    // writing to it, connects again and authenticates with the same active grant.
    drop(core);
    let core = open(dir.path());
    assert_eq!(core.serve_socket().await.unwrap(), socket);
    let next = bridge.call("list_commands", json!({})).await;
    assert!(next["error"].is_null(), "{next}");
}

/// A core that authenticates a connection, then cuts it on the first real request without
/// answering, as a core does when the grant is revoked while the request is in flight. With
/// `revokes` the token is refused afterwards; without it the cut is a transient failure.
struct CuttingCore {
    socket: PathBuf,
    requests: Arc<std::sync::atomic::AtomicUsize>,
    _dir: tempfile::TempDir,
}

async fn cutting_core(revokes: bool) -> CuttingCore {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("core.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let revoked = Arc::new(AtomicBool::new(false));
    let requests = Arc::new(AtomicUsize::new(0));
    let counted = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (revoked, counted) = (revoked.clone(), counted.clone());
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    if request["method"] != "external_authenticate" {
                        counted.fetch_add(1, Ordering::SeqCst);
                        revoked.store(revokes, Ordering::SeqCst);
                        return;
                    }
                    let answer = if revoked.load(Ordering::SeqCst) {
                        json!({"jsonrpc": "2.0", "id": request["id"],
                               "error": {"code": -32001, "message": "unauthenticated"}})
                    } else {
                        json!({"jsonrpc": "2.0", "id": request["id"], "result": {}})
                    };
                    write
                        .write_all(format!("{answer}\n").as_bytes())
                        .await
                        .unwrap();
                }
            });
        }
    });
    CuttingCore {
        socket,
        requests,
        _dir: dir,
    }
}

// @cpt-begin:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-refuse
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_cut_by_a_revocation_is_refused_as_unauthenticated_and_not_replayed() {
    let core = cutting_core(true).await;
    let mut bridge = Bridge::start(&core.socket, "token").await;
    let reply = bridge.call("list_commands", json!({})).await;
    // The connection died with the request in flight; the token is refused now, so the client
    // is told its credentials stopped working, not that the core is not ready.
    assert_eq!(reply["error"]["code"], -32001, "{reply}");
    assert_eq!(core.requests.load(std::sync::atomic::Ordering::SeqCst), 1);
}
// @cpt-end:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-refuse

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_cut_without_a_revocation_is_not_ready_and_not_replayed() {
    let core = cutting_core(false).await;
    let mut bridge = Bridge::start(&core.socket, "token").await;
    let reply = bridge.call("list_commands", json!({})).await;
    assert_eq!(reply["error"]["code"], -32002, "{reply}");
    assert_eq!(reply["error"]["message"], "not_ready");
    assert_eq!(core.requests.load(std::sync::atomic::Ordering::SeqCst), 1);
}
