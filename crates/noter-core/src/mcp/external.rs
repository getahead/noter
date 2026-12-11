use noter_protocol::error::{invalid, ValidationRule};
use noter_protocol::ipc::{
    command, dispatch_json, Caller, CommandCtx, CommandSpec, CoreApi, ExternalAccess, COMMANDS,
};
use noter_protocol::{Ack, ExternalGrantId, Rev};

use super::*;

pub(super) const AUTH_FAILED: Rpc = (-32001, "external authentication failed");

pub(super) struct ExternalSession {
    grant_id: ExternalGrantId,
    pub(super) revoked: watch::Receiver<()>,
}

#[derive(serde::Deserialize)]
pub(super) struct SocketRoute {
    pub(super) id: u64,
    method: String,
    #[serde(default)]
    pub(super) context: Option<serde::de::IgnoredAny>,
}

impl SocketRoute {
    pub(super) fn parse(line: &str) -> Option<Self> {
        // Serde accepts positional arrays for structs, including the routing envelope.
        if !line.trim_start().starts_with('{') {
            return None;
        }
        serde_json::from_str(line).ok()
    }

    pub(super) fn external(&self) -> bool {
        matches!(
            self.method.as_str(),
            "external_authenticate" | "list_commands" | "invoke_command"
        )
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ExternalRequest {
    jsonrpc: String,
    id: u64,
    method: String,
    params: Value,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Authenticate {
    token: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListCommands {}

/// Use the generated decoder with the contract's inert default methods until the gate can
/// authorize command-specific data and release results. No handler on this target can mutate.
struct ValidateArguments;
impl CoreApi for ValidateArguments {}

fn digest(token: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};

    Sha256::digest(token.as_bytes()).into()
}

fn require_settings(ctx: &CommandCtx) -> Result<(), CoreError> {
    match ctx.caller {
        Caller::Window {
            label: WindowLabel::Settings,
        } => Ok(()),
        _ => Err(CoreError::new(
            ErrorCode::WindowNotAllowed,
            "Settings window required",
        )),
    }
}

impl Core {
    pub(crate) fn list_external_grants(
        &self,
        ctx: &CommandCtx,
    ) -> Result<ExternalGrantList, CoreError> {
        require_settings(ctx)?;
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-list
        Ok(ExternalGrantList {
            grants: self.store().external_grants()?,
        })
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-list
    }

    // @cpt-flow:cpt-noter-flow-core-external-mcp-grant:p1
    pub(crate) fn create_external_grant(
        &self,
        ctx: &CommandCtx,
        args: ExternalGrantCreateArgs,
    ) -> Result<ExternalGrantCreated, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-validate
        require_settings(ctx)?;
        let label = args.client_label.trim();
        if label.is_empty() {
            return Err(invalid("client_label", ValidationRule::Required));
        }
        if label.chars().any(char::is_control) {
            return Err(invalid("client_label", ValidationRule::InvalidFormat));
        }
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-validate
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-store
        let token = new_token()?;
        let grant = self.store().create_external_grant(
            ExternalGrant {
                id: ExternalGrantId::new(crate::people::new_id("grt")),
                client_label: label.into(),
                access_level: args.access_level,
                rev: Rev(1),
                created_at: self.deps.clock.now(),
                last_used_at: None,
            },
            digest(&token),
        )?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-store
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-return-created
        Ok(ExternalGrantCreated { grant, token })
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-return-created
    }

    pub(crate) fn set_external_grant_level(
        &self,
        ctx: &CommandCtx,
        args: ExternalGrantSetLevelArgs,
    ) -> Result<ExternalGrant, CoreError> {
        require_settings(ctx)?;
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-set-level
        let grant = self.store().set_external_grant_level(args)?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-set-level
        // @cpt-begin:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-return-level
        Ok(grant)
        // @cpt-end:cpt-noter-flow-core-external-mcp-grant:p1:inst-grant-return-level
    }

    // @cpt-flow:cpt-noter-flow-core-external-mcp-revoke:p1
    pub(crate) fn revoke_external_grant(
        &self,
        ctx: &CommandCtx,
        args: ExternalGrantIdArgs,
    ) -> Result<Ack, CoreError> {
        // Keep token verification and connection registration on the same side of revocation.
        let mut connections = lock(&self.mcp.external);
        // @cpt-begin:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-commit
        require_settings(ctx)?;
        self.store()
            .revoke_external_grant(args.grant_id.clone(), self.deps.clock.now())?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-commit
        // @cpt-begin:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-invalidate
        connections.remove(&args.grant_id);
        // @cpt-end:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-invalidate
        // @cpt-begin:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-return
        Ok(Ack {})
        // @cpt-end:cpt-noter-flow-core-external-mcp-revoke:p1:inst-revoke-return
    }

    // @cpt-flow:cpt-noter-flow-core-external-mcp-authenticate:p1
    fn authenticate_external(&self, params: Value) -> Result<ExternalSession, Rpc> {
        let input: Authenticate = serde_json::from_value(params).map_err(|_| PARAMS)?;
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-refuse
        let token = input
            .token
            .filter(|token| token.len() == 64)
            .ok_or(AUTH_FAILED)?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-refuse
        let mut connections = lock(&self.mcp.external);
        if *self.mcp.stop.borrow() {
            return Err(AUTH_FAILED);
        }
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-verify
        let grant_id = self
            .store()
            .verify_external_grant(&digest(&token))
            .map_err(|_| INTERNAL)?
            .ok_or(AUTH_FAILED)?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-verify
        #[cfg(test)]
        tests::pause_at(self, tests::Checkpoint::VerifiedToken);
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-bind
        connections.retain(|_, signal| signal.receiver_count() > 0);
        let revoked = connections
            .entry(grant_id.clone())
            .or_insert_with(|| watch::channel(()).0)
            .subscribe();
        Ok(ExternalSession { grant_id, revoked })
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-bind
    }

    pub(super) async fn answer_external(
        &self,
        line: &str,
        response_id: u64,
        bound: &mut Option<ExternalSession>,
    ) -> CoreSocketResponse {
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-parse
        let Ok(request) = serde_json::from_str::<ExternalRequest>(line) else {
            return respond(response_id, Err(PARAMS));
        };
        if request.jsonrpc != "2.0" {
            return respond(request.id, Err(PARAMS));
        }
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-parse
        if request.method == "external_authenticate" {
            if bound.is_some() {
                return respond(request.id, Err(AUTH_FAILED));
            }
            return respond(
                request.id,
                self.authenticate_external(request.params).map(|session| {
                    // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-ready
                    *bound = Some(session);
                    json!({})
                    // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-ready
                }),
            );
        }
        let Some(session) = bound.as_ref() else {
            return respond(request.id, Err(AUTH_FAILED));
        };
        respond(
            request.id,
            self.external_request(session, request.method.as_str(), request.params)
                .await,
        )
    }

    async fn external_request(
        &self,
        session: &ExternalSession,
        method: &str,
        params: Value,
    ) -> Result<Value, Rpc> {
        #[cfg(test)]
        tests::pause_at(self, tests::Checkpoint::BeforeGrantLookup);
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
        let grant = self
            .store()
            .active_external_grant(&session.grant_id)
            .map_err(|_| INTERNAL)?
            .ok_or(AUTH_FAILED)?;
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
        if !params.is_object() {
            return Err(PARAMS);
        }
        let result = match method {
            "list_commands" => {
                // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-request
                serde_json::from_value::<ListCommands>(params).map_err(|_| PARAMS)?;
                // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-request
                Ok(to_json(&external_command_list(grant.access_level)))
            }
            "invoke_command" => {
                let input: InvokeCommandInput =
                    serde_json::from_value(params).map_err(|_| PARAMS)?;
                self.validate_external_invocation(&grant, input).await
            }
            _ => return Err(PARAMS),
        };
        // Discovery metadata and command results require the shared gate. Interim replies
        // contain only canned status errors, with no assembled payload or user data.
        let code = match result {
            Ok(_) => ErrorCode::NotImplemented,
            Err(error) => error.code,
        };
        let message = match code {
            ErrorCode::PermissionDenied => "command is outside the grant",
            ErrorCode::InvalidInput => "unknown command or invalid arguments",
            ErrorCode::NotImplemented => "external result release is not implemented",
            _ => return Err(INTERNAL),
        };
        Ok(json!({ "error": CoreError::new(code, message) }))
    }

    async fn validate_external_invocation(
        &self,
        grant: &ExternalGrant,
        input: InvokeCommandInput,
    ) -> Result<Value, CoreError> {
        let spec = authorize_invocation(grant.access_level, &input.command)?;
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-typed-dispatch
        let ctx = CommandCtx {
            caller: Caller::External {
                grant_id: grant.id.clone(),
            },
        };
        dispatch_json(
            &ValidateArguments,
            &ctx,
            spec.name,
            to_json(&input.args),
            None,
        )
        .await
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-typed-dispatch
    }
}

// @cpt-algo:cpt-noter-algo-core-external-mcp-authorize:p1
fn authorize_invocation(
    level: ExternalGrantLevel,
    name: &str,
) -> Result<&'static CommandSpec, CoreError> {
    // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-registry
    // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-unknown
    let spec =
        command(name).ok_or_else(|| CoreError::new(ErrorCode::InvalidInput, "unknown command"))?;
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-unknown
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-registry
    // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-insufficient
    if !permitted(level, spec.external_access) {
        return Err(CoreError::new(
            ErrorCode::PermissionDenied,
            "command is outside the grant",
        ));
    }
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-insufficient
    Ok(spec)
}

fn permitted(level: ExternalGrantLevel, command: ExternalAccess) -> bool {
    use ExternalAccess::*;
    // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-matrix
    match command {
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-fixed-exclusions
        Never => false,
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-fixed-exclusions
        Read => true,
        Edit => matches!(level, ExternalGrantLevel::Edit | ExternalGrantLevel::Delete),
        Delete => level == ExternalGrantLevel::Delete,
    }
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-matrix
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-discover:p1
fn external_command_list(level: ExternalGrantLevel) -> ListCommandsOutput {
    // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-discovery
    // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-filter
    let allowed = COMMANDS
        .iter()
        .filter(|spec| permitted(level, spec.external_access));
    // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-filter
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-discovery
    // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-metadata
    ListCommandsOutput {
        commands: allowed
            .map(|spec| ExternalCommand {
                name: spec.name.into(),
                args: spec.args.into(),
                result: match spec.name {
                    "item_get" => "ExternalItemDetail",
                    "call_get" => "ExternalCallDetail",
                    "outputs_get" => "ExternalCallOutputs",
                    "proposals_list" => "Page<ExternalProposalRow>",
                    _ => spec.result,
                }
                .into(),
                access_level: spec.external_access,
            })
            .collect(),
    }
    // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-metadata
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use tokio::io::BufStream;
    use tokio::sync::oneshot;

    const TIMEOUT: Duration = Duration::from_secs(5);

    #[derive(PartialEq, Eq)]
    pub(in crate::mcp) enum Checkpoint {
        VerifiedToken,
        BeforeGrantLookup,
    }

    pub(in crate::mcp) struct Pause {
        checkpoint: Checkpoint,
        reached: oneshot::Sender<()>,
        resume: mpsc::Receiver<()>,
    }

    pub(super) fn pause_at(core: &Core, checkpoint: Checkpoint) {
        let pause = {
            let mut slot = lock(&core.mcp.external_pause);
            if slot.as_ref().is_some_and(|p| p.checkpoint == checkpoint) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(pause) = pause {
            pause.reached.send(()).unwrap();
            pause.resume.recv_timeout(TIMEOUT).unwrap();
        }
    }

    fn pause_next(
        core: &Core,
        checkpoint: Checkpoint,
    ) -> (oneshot::Receiver<()>, mpsc::Sender<()>) {
        let (reached, signal) = oneshot::channel();
        let (release, resume) = mpsc::channel();
        *lock(&core.mcp.external_pause) = Some(Pause {
            checkpoint,
            reached,
            resume,
        });
        (signal, release)
    }

    async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(TIMEOUT, future)
            .await
            .expect("test step timed out")
    }

    struct Quiet;

    impl crate::EventEmitter for Quiet {
        fn emit(&self, _: &'static str, _: Value) {}
    }

    fn core_and_grant(path: &Path) -> (Arc<Core>, ExternalGrantCreated) {
        let core = Arc::new(
            Core::open(
                path,
                crate::CoreDeps::new(Arc::new(crate::SystemClock), Arc::new(Quiet)),
            )
            .unwrap(),
        );
        let created = core
            .create_external_grant(
                &settings(),
                ExternalGrantCreateArgs {
                    client_label: "Client".into(),
                    access_level: ExternalGrantLevel::Edit,
                },
            )
            .unwrap();
        (core, created)
    }

    fn settings() -> CommandCtx {
        CommandCtx {
            caller: Caller::Window {
                label: WindowLabel::Settings,
            },
        }
    }

    async fn connect(core: &Arc<Core>) -> BufStream<UnixStream> {
        BufStream::new(
            UnixStream::connect(core.serve_socket().await.unwrap())
                .await
                .unwrap(),
        )
    }

    async fn send(socket: &mut BufStream<UnixStream>, method: &str, params: Value) {
        let request = json!({"jsonrpc": "2.0", "id": 42, "method": method, "params": params});
        socket
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        socket.flush().await.unwrap();
    }

    async fn reply(socket: &mut BufStream<UnixStream>) -> Option<Value> {
        let mut line = String::new();
        within(socket.read_line(&mut line)).await.unwrap();
        (!line.is_empty()).then(|| serde_json::from_str(&line).unwrap())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_authentication_racing_revocation_closes_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let mut socket = connect(&core).await;
        let (verified, resume) = pause_next(&core, Checkpoint::VerifiedToken);
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        within(verified).await.unwrap();

        let (revoking, started) = oneshot::channel();
        let owner = core.clone();
        let revoke = tokio::task::spawn_blocking(move || {
            revoking.send(()).unwrap();
            owner.revoke_external_grant(
                &settings(),
                ExternalGrantIdArgs {
                    grant_id: created.grant.id,
                },
            )
        });
        within(started).await.unwrap();
        // Registration must still hold the mutex revocation takes before it commits.
        assert!(matches!(
            core.mcp.external.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ));
        resume.send(()).unwrap();
        within(revoke).await.unwrap().unwrap();

        // Authentication may already have written its reply by the time revocation commits.
        // In either ordering the connection must reach EOF.
        if let Some(response) = reply(&mut socket).await {
            assert_eq!(response["result"], json!({}));
            assert_eq!(reply(&mut socket).await, None);
        }
        let mut fresh = connect(&core).await;
        send(
            &mut fresh,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(
            reply(&mut fresh).await.unwrap()["error"]["code"],
            AUTH_FAILED.0
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_invocation_started_before_downgrade_checks_the_committed_level() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));

        // The same invalid arguments return invalid_input if typed dispatch is reached.
        let invocation = json!({"command": "item_edit", "args": {}});
        send(&mut socket, "invoke_command", invocation.clone()).await;
        assert_eq!(
            reply(&mut socket).await.unwrap()["result"]["error"]["code"],
            "invalid_input"
        );

        let (request_pending, resume) = pause_next(&core, Checkpoint::BeforeGrantLookup);
        send(&mut socket, "invoke_command", invocation).await;
        within(request_pending).await.unwrap();
        core.set_external_grant_level(
            &settings(),
            ExternalGrantSetLevelArgs {
                grant_id: created.grant.id,
                access_level: ExternalGrantLevel::Read,
                rev: created.grant.rev,
            },
        )
        .unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            reply(&mut socket).await.unwrap()["result"]["error"]["code"],
            "permission_denied"
        );
    }

    #[test]
    fn external_discovery_and_invocation_use_the_same_registry_matrix() {
        for (grant, accepted) in [
            (ExternalGrantLevel::Read, &[ExternalAccess::Read][..]),
            (
                ExternalGrantLevel::Edit,
                &[ExternalAccess::Read, ExternalAccess::Edit][..],
            ),
            (
                ExternalGrantLevel::Delete,
                &[
                    ExternalAccess::Read,
                    ExternalAccess::Edit,
                    ExternalAccess::Delete,
                ][..],
            ),
        ] {
            let listing = external_command_list(grant);
            for spec in COMMANDS {
                let expected = accepted.contains(&spec.external_access);
                let found = listing.commands.iter().find(|row| row.name == spec.name);
                assert_eq!(found.is_some(), expected, "{}", spec.name);
                assert_eq!(
                    authorize_invocation(grant, spec.name).is_ok(),
                    expected,
                    "{}",
                    spec.name
                );
                if let Some(row) = found {
                    assert_eq!(row.args, spec.args);
                    assert_eq!(row.access_level, spec.external_access);
                }
            }
            for (name, projection) in [
                ("item_get", "ExternalItemDetail"),
                ("call_get", "ExternalCallDetail"),
                ("outputs_get", "ExternalCallOutputs"),
                ("proposals_list", "Page<ExternalProposalRow>"),
            ] {
                assert!(listing
                    .commands
                    .iter()
                    .any(|spec| spec.name == name && spec.result == projection));
            }
        }
    }
}
