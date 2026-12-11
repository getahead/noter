//! The external mode of the library, driven in this process (the real-binary tests in
//! `external.rs` run another process, which the unit coverage cannot see): MCP lines in over an
//! in-memory stream, a scripted core on a Unix socket in a temp folder, MCP lines out.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::net::UnixListener;

/// What the scripted core does; each test sets what it needs.
#[derive(Default)]
struct Script {
    /// Authentication is refused from now on (a revoked grant).
    revoked: AtomicBool,
    /// The next real request cuts its connection without an answer; with `revokes` the cut
    /// revokes the grant too.
    cut_next: AtomicBool,
    revokes: AtomicBool,
    /// Close the connection after answering the first real request on it.
    close_after_answer: AtomicBool,
    /// Answer real requests with this JSON-RPC error.
    error: Mutex<Option<(i64, &'static str)>>,
    /// Answer real requests with neither a result nor an error.
    empty: AtomicBool,
    authentications: AtomicUsize,
    requests: AtomicUsize,
}

struct Core {
    socket: PathBuf,
    script: Arc<Script>,
    _dir: tempfile::TempDir,
}

fn core() -> Core {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("core.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let script = Arc::new(Script::default());
    let shared = script.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let script = shared.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let id = request["id"].clone();
                    if request["method"] == "external_authenticate" {
                        script.authentications.fetch_add(1, Ordering::SeqCst);
                        let answer = if script.revoked.load(Ordering::SeqCst) {
                            json!({"jsonrpc": "2.0", "id": id,
                                   "error": {"code": -32001, "message": "unauthenticated"}})
                        } else {
                            json!({"jsonrpc": "2.0", "id": id, "result": {}})
                        };
                        write
                            .write_all(format!("{answer}\n").as_bytes())
                            .await
                            .unwrap();
                        continue;
                    }
                    script.requests.fetch_add(1, Ordering::SeqCst);
                    if script.cut_next.swap(false, Ordering::SeqCst) {
                        script
                            .revoked
                            .store(script.revokes.load(Ordering::SeqCst), Ordering::SeqCst);
                        return;
                    }
                    let error = *script.error.lock().unwrap();
                    let answer = if let Some((code, message)) = error {
                        json!({"jsonrpc": "2.0", "id": id,
                               "error": {"code": code, "message": message}})
                    } else if script.empty.load(Ordering::SeqCst) {
                        json!({"jsonrpc": "2.0", "id": id})
                    } else {
                        json!({"jsonrpc": "2.0", "id": id, "result": {"commands": []}})
                    };
                    write
                        .write_all(format!("{answer}\n").as_bytes())
                        .await
                        .unwrap();
                    if script.close_after_answer.swap(false, Ordering::SeqCst) {
                        return;
                    }
                }
            });
        }
    });
    Core {
        socket,
        script,
        _dir: dir,
    }
}

/// An MCP client on in-memory streams, the bridge running as a task.
struct Client {
    write: DuplexStream,
    read: BufReader<DuplexStream>,
    next: u64,
    bridge: tokio::task::JoinHandle<Result<(), &'static str>>,
}

fn client(socket: &Path, token: &str) -> Client {
    let (write, input) = tokio::io::duplex(1 << 16);
    let (output, read) = tokio::io::duplex(1 << 16);
    let bridge = tokio::spawn(noter_mcp::run_external(
        socket.to_path_buf(),
        token.to_owned(),
        input,
        output,
    ));
    Client {
        write,
        read: BufReader::new(read),
        next: 0,
        bridge,
    }
}

impl Client {
    async fn line(&mut self, text: &str) {
        self.write
            .write_all(format!("{text}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn reply(&mut self) -> Value {
        let mut line = String::new();
        self.read.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let request =
            json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params});
        self.line(&request.to_string()).await;
        let reply = self.reply().await;
        assert_eq!(reply["id"], self.next);
        reply
    }

    async fn call(&mut self, tool: &str, arguments: Value) -> Value {
        self.rpc("tools/call", json!({"name": tool, "arguments": arguments}))
            .await
    }
}

#[tokio::test]
async fn the_session_answers_mcp_without_a_core() {
    let nowhere = PathBuf::from("/nonexistent/core.sock");
    let mut c = client(&nowhere, "token");
    let init = c
        .rpc("initialize", json!({"protocolVersion": "2025-06-18"}))
        .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let bare = c.rpc("initialize", json!({})).await;
    assert_eq!(bare["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(c.rpc("ping", json!({})).await["result"], json!({}));
    let list = c.rpc("tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["list_commands", "invoke_command"]);
    assert_eq!(
        c.rpc("resources/list", json!({})).await["error"]["code"],
        -32601
    );
    // A notification gets no answer, a broken line gets a parse error.
    c.line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .await;
    c.line("not json").await;
    let parse = c.reply().await;
    assert_eq!(parse["error"]["code"], -32700);
    // A call that names nothing, or a tool this mode does not have.
    assert_eq!(
        c.rpc("tools/call", json!({})).await["error"]["code"],
        -32602
    );
    assert_eq!(
        c.call("search_calls", json!({})).await["error"]["code"],
        -32602
    );
    // Without a core a real tool is not ready; the bridge ends when its input does.
    let down = c.call("list_commands", json!({})).await;
    assert_eq!(
        down["error"],
        json!({"code": -32002, "message": "not_ready"})
    );
    drop(c.write);
    assert_eq!(c.bridge.await.unwrap(), Ok(()));
}

#[tokio::test]
async fn a_call_forwards_and_the_core_answer_or_error_passes_through() {
    let core = core();
    let mut c = client(&core.socket, "token");
    // Missing arguments mean an empty object.
    let ok = c
        .rpc(
            "tools/call",
            json!({"name": "list_commands", "arguments": null}),
        )
        .await;
    assert_eq!(ok["result"]["structuredContent"], json!({"commands": []}));
    assert_eq!(
        ok["result"]["content"][0]["text"],
        json!({"commands": []}).to_string()
    );
    let invoked = c
        .call(
            "invoke_command",
            json!({"command": "app_snapshot", "args": {}}),
        )
        .await;
    assert!(invoked["error"].is_null());
    // One connection serves both calls: one authentication, two requests.
    assert_eq!(core.script.authentications.load(Ordering::SeqCst), 1);
    assert_eq!(core.script.requests.load(Ordering::SeqCst), 2);

    *core.script.error.lock().unwrap() = Some((-32602, "bad arguments"));
    let refused = c.call("invoke_command", json!({"command": 1})).await;
    assert_eq!(
        refused["error"],
        json!({"code": -32602, "message": "bad arguments"})
    );

    *core.script.error.lock().unwrap() = None;
    core.script.empty.store(true, Ordering::SeqCst);
    let empty = c.call("list_commands", json!({})).await;
    assert_eq!(empty["error"]["code"], -32603);
}

#[tokio::test]
async fn a_refused_token_is_the_clients_to_see_and_keeps_nothing_open() {
    let core = core();
    core.script.revoked.store(true, Ordering::SeqCst);
    let mut c = client(&core.socket, "token");
    for _ in 0..2 {
        let refused = c.call("list_commands", json!({})).await;
        assert_eq!(refused["error"]["code"], -32001);
    }
    // Each call authenticated again; no request ever went past the refusal.
    assert_eq!(core.script.authentications.load(Ordering::SeqCst), 2);
    assert_eq!(core.script.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_connection_the_core_closed_while_idle_is_replaced_before_the_next_request() {
    let core = core();
    core.script.close_after_answer.store(true, Ordering::SeqCst);
    let mut c = client(&core.socket, "token");
    assert!(c.call("list_commands", json!({})).await["error"].is_null());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    // The second call finds the dead connection before writing, so nothing is lost or replayed.
    assert!(c.call("list_commands", json!({})).await["error"].is_null());
    assert_eq!(core.script.authentications.load(Ordering::SeqCst), 2);
    assert_eq!(core.script.requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_request_cut_in_flight_is_unauthenticated_after_a_revocation_and_not_ready_otherwise() {
    let core = core();
    let mut c = client(&core.socket, "token");
    // A transient cut: the token is still good, so the client hears not_ready, once.
    core.script.cut_next.store(true, Ordering::SeqCst);
    let transient = c.call("list_commands", json!({})).await;
    assert_eq!(transient["error"]["code"], -32002);
    assert_eq!(core.script.requests.load(Ordering::SeqCst), 1);
    // The re-authentication left a working connection: the next call needs no new one.
    let authentications = core.script.authentications.load(Ordering::SeqCst);
    assert!(c.call("list_commands", json!({})).await["error"].is_null());
    assert_eq!(
        core.script.authentications.load(Ordering::SeqCst),
        authentications
    );

    // A cut by a revocation: the token is refused now, so that is what the client hears.
    core.script.revokes.store(true, Ordering::SeqCst);
    core.script.cut_next.store(true, Ordering::SeqCst);
    let revoked = c.call("list_commands", json!({})).await;
    assert_eq!(revoked["error"]["code"], -32001);
    assert_eq!(core.script.requests.load(Ordering::SeqCst), 3);
}

#[test]
fn the_socket_comes_from_the_argument_then_the_environment_then_the_default() {
    let home = || Some(std::ffi::OsString::from("/Users/me"));
    assert_eq!(
        noter_mcp::external_socket(Some("/a.sock".into()), Some("/b.sock".into()), home()),
        Some(PathBuf::from("/a.sock"))
    );
    assert_eq!(
        noter_mcp::external_socket(None, Some("/b.sock".into()), home()),
        Some(PathBuf::from("/b.sock"))
    );
    assert_eq!(
        noter_mcp::external_socket(None, None, home()),
        Some(PathBuf::from(
            "/Users/me/Library/Application Support/Noter/run/core.sock"
        ))
    );
    assert_eq!(noter_mcp::external_socket(None, None, None), None);
}
