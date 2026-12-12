use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use noter_llm::{ExternalAudit, ExternalGate};
use noter_protocol::{internal, ErrorDetail, PrivacyMode};
use tokio::net::unix::OwnedWriteHalf;
use tokio::time::Instant;

use super::external_policy::{denied, privacy, Provenance, DELETE_OPERATION};
use super::external_views::{self, Views};

use noter_protocol::error::{invalid, ValidationRule};
use noter_protocol::ipc::{
    command, dispatch_json, external_commands, validate_command_args, Caller, CommandCtx,
    CommandSpec, ExternalAccess,
};
use noter_protocol::{Ack, ExternalGrantId, Rev};

use super::*;

pub(super) const AUTH_FAILED: Rpc = (-32001, "external authentication failed");
pub(super) const DEADLINE: Rpc = (-32004, "response_deadline_exceeded");
const TOO_LARGE: Rpc = (-32003, "result_too_large");
const ASSEMBLY_BYTES: i64 = MAX_FRAME as i64 * 4;
pub(super) const RESPONSE_BUDGET: Duration = Duration::from_secs(10);

/// The last instant of the budget is available to a ready handoff.
pub(super) fn deadline_timer(deadline: Instant) -> Instant {
    deadline + Duration::from_nanos(1)
}

pub(super) struct ExternalSession {
    grant_id: ExternalGrantId,
    pub(super) revoked: watch::Receiver<()>,
    gate: ExternalGate,
    views: Views,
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
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-enter-gate
        let gate = self.llm.external_gate(grant_id.clone());
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-enter-gate
        Ok(ExternalSession {
            grant_id,
            revoked,
            gate,
            views: Views::default(),
        })
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-bind
    }

    pub(super) async fn answer_external(
        &self,
        line: &str,
        response_id: u64,
        bound: &mut Option<ExternalSession>,
        write: Arc<OwnedWriteHalf>,
        received: Instant,
    ) -> Delivery {
        // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-parse
        let Ok(request) = serde_json::from_str::<ExternalRequest>(line) else {
            return Delivery::reply(response_id, Err(PARAMS));
        };
        if request.jsonrpc != "2.0" {
            return Delivery::reply(request.id, Err(PARAMS));
        }
        // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-parse
        if request.method == "external_authenticate" {
            if bound.is_some() {
                return Delivery::reply(request.id, Err(AUTH_FAILED));
            }
            return Delivery::reply(
                request.id,
                self.authenticate_external(request.params).map(|session| {
                    // @cpt-begin:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-ready
                    *bound = Some(session);
                    json!({})
                    // @cpt-end:cpt-noter-flow-core-external-mcp-authenticate:p1:inst-authenticate-ready
                }),
            );
        }
        let Some(session) = bound.as_mut() else {
            return Delivery::reply(request.id, Err(AUTH_FAILED));
        };
        let id = request.id;
        let deadline = received + RESPONSE_BUDGET;
        let prepared = tokio::time::timeout_at(
            deadline_timer(deadline),
            self.external_request(session, request, deadline),
        )
        .await;
        let prepared = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(rpc)) => return Delivery::reply(id, Err(rpc)),
            Err(_) => return Delivery::reply(id, Err(DEADLINE)),
        };
        #[cfg(test)]
        tests::pause_at(self, tests::Checkpoint::BeforeRelease);
        self.release((session, write, deadline), prepared).await
    }

    async fn external_request(
        &self,
        session: &ExternalSession,
        request: ExternalRequest,
        deadline: Instant,
    ) -> Result<Prepared, Rpc> {
        #[cfg(test)]
        tests::pause_at(self, tests::Checkpoint::BeforeGrantLookup);
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
        let grant = self
            .store()
            .active_external_grant(&session.grant_id)
            .map_err(|_| INTERNAL)?
            .ok_or(AUTH_FAILED)?;
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
        if !request.params.is_object() {
            return Err(PARAMS);
        }
        let mut prepared = Prepared {
            id: request.id,
            command: None,
            result: Ok(Value::Null),
            provenance: Arc::new(Provenance::default()),
            delete_operation: None,
        };
        match request.method.as_str() {
            "list_commands" => {
                // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-request
                serde_json::from_value::<ListCommands>(request.params).map_err(|_| PARAMS)?;
                // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-request
            }
            "invoke_command" => {
                let input: InvokeCommandInput =
                    serde_json::from_value(request.params).map_err(|_| PARAMS)?;
                prepared.command = command(&input.command);
                prepared.result = self
                    .invoke_external(
                        session,
                        &grant,
                        input,
                        &mut prepared.provenance,
                        &mut prepared.delete_operation,
                        deadline,
                    )
                    .await;
                if prepared
                    .result
                    .as_ref()
                    .is_err_and(|e| e.message == "external snapshot exceeds assembly budget")
                {
                    return Err(TOO_LARGE);
                }
            }
            _ => return Err(PARAMS),
        }
        Ok(prepared)
    }

    async fn invoke_external(
        &self,
        session: &ExternalSession,
        grant: &ExternalGrant,
        input: InvokeCommandInput,
        provenance: &mut Arc<Provenance>,
        delete_operation: &mut Option<String>,
        deadline: Instant,
    ) -> Result<Value, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-external-mcp-read:p1:inst-read-request
        // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-request
        // @cpt-begin:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-request
        let mut args = to_json(&input.args);
        // @cpt-end:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-request
        // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-request
        // @cpt-end:cpt-noter-flow-core-external-mcp-read:p1:inst-read-request
        // @cpt-begin:cpt-noter-flow-core-external-mcp-read:p1:inst-read-authorize
        // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-authorize
        // @cpt-begin:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-authorize
        let spec = authorize_invocation(grant.access_level, &input.command)?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-authorize
        // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-authorize
        // @cpt-end:cpt-noter-flow-core-external-mcp-read:p1:inst-read-authorize
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-typed-dispatch
        let ctx = CommandCtx {
            caller: Caller::External {
                grant_id: grant.id.clone(),
            },
        };
        let mut track = serde_path_to_error::Track::new();
        let decoder = serde_path_to_error::Deserializer::new(&args, &mut track);
        if let Err(error) = validate_command_args(spec.name, decoder) {
            return Err(argument_decode_error(spec.name, track.path(), error));
        }
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-typed-dispatch
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-privacy
        let affected = self.store().read(|conn| {
            Ok(Provenance::from_args(
                conn,
                spec.name,
                &args,
                self.deps.clock.now().0,
            ))
        })??;
        *provenance = Arc::new(affected);
        let view = if spec.external_access != ExternalAccess::Read {
            external_views::restore(&session.gate, &session.views, spec.name, &mut args)?
        } else {
            None
        };
        let affected = provenance.clone();
        let writer_args = (spec.external_access != ExternalAccess::Read).then(|| args.clone());
        let clock = self.deps.clock.clone();
        let grant_id = grant.id.clone();
        let check: noter_db::WriterCheck = Arc::new(move |conn| {
            if Instant::now() > deadline {
                return Err(internal("external deadline elapsed"));
            }
            let grant = noter_db::active_grant(conn, &grant_id)
                .map_err(internal)?
                .ok_or_else(denied)?;
            authorize_invocation(grant.access_level, spec.name)?;
            if privacy(conn)?.0 == PrivacyMode::LocalOnly {
                return Err(denied());
            }
            affected.verify(conn, false)?;
            if let Some(args) = &writer_args {
                Provenance::from_args(conn, spec.name, args, clock.now().0)?.verify(conn, false)?;
            }
            if let Some(view) = &view {
                view.verify(conn)?;
            }
            Ok(())
        });
        self.store().read(|conn| Ok(check(conn)))??;
        if spec.name == "transcript_snapshot" {
            let call = args["call_id"].as_str().ok_or_else(denied)?;
            let over: bool = self.store().read(|conn| {
                conn.query_row(
                    "SELECT coalesce(sum(bytes + 200), 0) > ?2 FROM (
                   SELECT length(CAST(text AS BLOB)) + length(CAST(corrections AS BLOB)) AS bytes
                   FROM segments WHERE call_id = ?1 AND pass = (CASE WHEN EXISTS
                        (SELECT 1 FROM segments WHERE call_id = ?1 AND pass = 'archive')
                        THEN 'archive' ELSE 'live' END) LIMIT 24000
                 )",
                    noter_db::rusqlite::params![call, ASSEMBLY_BYTES],
                    |row| row.get(0),
                )
            })?;
            if over {
                return Err(internal("external snapshot exceeds assembly budget"));
            }
        }
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-privacy
        #[cfg(test)]
        tests::pause_at(self, tests::Checkpoint::BeforeDispatch);
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-enforce
        // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-dispatch
        let mut dispatch = std::pin::pin!(dispatch_json(self, &ctx, spec.name, args, None));
        let guarded = std::future::poll_fn(|poll| {
            noter_db::with_writer_check(check.clone(), || dispatch.as_mut().poll(poll))
        });
        let result = if spec.name == "calls_delete" {
            let operation = new_token().map_err(|_| internal("delete evidence id unavailable"))?;
            *delete_operation = Some(operation.clone());
            DELETE_OPERATION.scope(operation, guarded).await
        } else {
            guarded.await
        };
        // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-dispatch
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-enforce
        // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-commit
        // The owning service returns only after its logged write commits.
        let mut value = result?;
        // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-commit
        external_views::project(spec.name, &mut value);
        Ok(value)
    }

    // @cpt-algo:cpt-noter-algo-core-external-mcp-release:p1
    async fn release_external(
        &self,
        session: &mut ExternalSession,
        prepared: Prepared,
        socket: Arc<OwnedWriteHalf>,
        deadline: Instant,
    ) -> Delivery {
        let id = prepared.id;
        let grant = session.grant_id.clone();
        let mut gate = session.gate.clone();
        let mut views = session.views.clone();
        let store = self.store.clone();
        let clock = self.deps.clock.clone();
        let handle = tokio::runtime::Handle::current();
        // Idle, handing off, sent, cancelled. A deadline races only the idle-to-handoff
        // transition, so a concurrent timeout cannot inject an error into a written frame.
        let progress = Arc::new(AtomicU8::new(0));
        let progress_on_writer = progress.clone();
        let mut task = tokio::task::spawn_blocking(move || {
            // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-grant
            store.on_writer(move |conn| {
                let _runtime = handle.enter();
                if Instant::now() > deadline {
                    return Ok(Err(DEADLINE));
                }
                let tx = conn
                    .transaction_with_behavior(noter_db::rusqlite::TransactionBehavior::Immediate)
                    .map_err(internal)?;
                let live = noter_db::active_grant(&tx, &grant).map_err(internal)?;
                let Some(live) = live else {
                    return Ok(Err(AUTH_FAILED));
                };
                // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-grant
                let (payload, command, call) = prepared.payload(&tx, &live)?;
                if Instant::now() > deadline {
                    return Ok(Err(DEADLINE));
                }
                let (mode, pseudonyms) = privacy(&tx)?;
                let mut payload = payload;
                // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-redact
                let redacted = if let Some(data) = payload.get_mut("result") {
                    if pseudonyms {
                        gate.remember_names(people_in(data, true));
                        gate.remember_names(external_views::additional_names(&tx, command, data)?);
                    }
                    let segments = external_views::segment_rows(&tx, data)?;
                    let mut redactor = gate.redactor(mode, pseudonyms);
                    let redacted = external_views::redact(
                        &mut redactor,
                        &segments,
                        data,
                        &mut views,
                        deadline,
                    )?;
                    external_views::translate_split_times(data, &views);
                    redacted
                } else {
                    false
                };
                let bytes = match response_frame(id, payload, deadline) {
                    Ok(bytes) => bytes,
                    Err(rpc) => return Ok(Err(rpc)),
                };
                // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-redact
                // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-audit
                if Instant::now() > deadline {
                    return Ok(Err(DEADLINE));
                }
                gate.audit(
                    &tx,
                    ExternalAudit {
                        destination: &live.client_label,
                        command,
                        call: call.as_deref(),
                        payload: &bytes,
                        redacted,
                        at: clock.now(),
                    },
                )?;
                if Instant::now() > deadline {
                    return Ok(Err(DEADLINE));
                }
                if progress_on_writer
                    .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    return Ok(Err(DEADLINE));
                }
                tx.commit().map_err(internal)?;
                // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-audit
                // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-return
                let handoff = handle.block_on(write_frame(&socket, &bytes, deadline));
                progress_on_writer.store(2, Ordering::Release);
                Ok(Ok((handoff, gate, views)))
                // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-return
            })
        });
        let released = match tokio::time::timeout_at(deadline_timer(deadline), &mut task).await {
            Ok(result) => result,
            Err(_) => {
                if progress
                    .compare_exchange(0, 3, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    return Delivery::reply(id, Err(DEADLINE));
                }
                // The writer owns handoff now. It either completes the frame or closes on a stall.
                task.await
            }
        };
        // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-fail-closed
        match released {
            Ok(Ok(Ok((Handoff::Sent, gate, views)))) => {
                session.gate = gate;
                session.views = views;
                Delivery::Sent
            }
            Ok(Ok(Ok((Handoff::Expired, _, _)))) => Delivery::reply(id, Err(DEADLINE)),
            Ok(Ok(Ok((Handoff::Closed, _, _)))) => Delivery::Close,
            Ok(Ok(Err(rpc))) => Delivery::reply(id, Err(rpc)),
            _ if Instant::now() > deadline => Delivery::reply(id, Err(DEADLINE)),
            _ => Delivery::reply(id, Err(INTERNAL)),
        }
        // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-fail-closed
    }
}

impl<'a> ReleaseTarget<'a, Prepared> for (&'a mut ExternalSession, Arc<OwnedWriteHalf>, Instant) {
    type Output = std::pin::Pin<Box<dyn Future<Output = Delivery> + Send + 'a>>;

    fn release(self, core: &'a Core, prepared: Prepared) -> Self::Output {
        let (session, socket, deadline) = self;
        Box::pin(core.release_external(session, prepared, socket, deadline))
    }
}

struct Prepared {
    id: u64,
    command: Option<&'static CommandSpec>,
    result: Result<Value, CoreError>,
    provenance: Arc<Provenance>,
    delete_operation: Option<String>,
}

impl Prepared {
    fn payload(
        self,
        conn: &Connection,
        live: &ExternalGrant,
    ) -> Result<(Value, &'static str, Option<String>), CoreError> {
        let mode = privacy(conn)?.0;
        if self.command.is_none() && self.result.is_ok() {
            // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-return
            let payload = if mode == PrivacyMode::LocalOnly {
                safe_error(denied())?
            } else {
                to_json(&external_command_list(live.access_level))
            };
            return Ok((payload, "list_commands", None));
            // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-return
        }
        let name = self.command.map_or("invoke_command", |spec| spec.name);
        // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-protected-data
        let result = match self.result {
            Ok(mut value) => {
                if external_views::contains_protected_data(&value) {
                    return Err(internal("external result contains protected data"));
                }
                // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-policy
                let mut provenance = Arc::unwrap_or_clone(self.provenance);
                let check = authorize_invocation(live.access_level, name).and_then(|_| {
                    if mode == PrivacyMode::LocalOnly {
                        return Err(denied());
                    }
                    if name == "calls_delete" {
                        // @cpt-begin:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-return
                        let operation = self
                            .delete_operation
                            .ok_or_else(|| internal("missing delete evidence"))?;
                        let count: u32 = conn
                            .query_row(
                                "SELECT count(*) FROM external_mcp_delete_evidence
                             WHERE operation_id = ?1 AND grant_id = ?2 AND access_level = 'delete'
                               AND privacy_class = 'normal' AND sensitive = 0",
                                noter_db::rusqlite::params![operation, live.id.as_str()],
                                |row| row.get(0),
                            )
                            .map_err(internal)?;
                        if value["deleted"].as_u64() != Some(u64::from(count))
                            || count as usize != provenance.calls.len()
                        {
                            return Err(internal("unverified deletion acknowledgement"));
                        }
                        value = json!({"deleted": count});
                        provenance.calls.clear();
                        // @cpt-end:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-return
                    } else {
                        if name == "tags_list" {
                            // Assemble the delivered aggregate and resolve its contributors in
                            // the same release snapshot.
                            provenance.read_tag_calls(conn)?;
                            value = to_json(&crate::today::tags(conn).map_err(internal)?);
                        }
                        if name == "search" {
                            provenance.inspect_search(&value);
                        } else {
                            provenance.inspect(&value);
                        }
                        provenance.verify(conn, true)?;
                    }
                    Ok(())
                });
                // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-policy
                match check {
                    // @cpt-begin:cpt-noter-flow-core-external-mcp-read:p1:inst-read-return
                    // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-return
                    Ok(()) => {
                        return Ok((
                            json!({"result": value}),
                            name,
                            provenance.calls.into_iter().next(),
                        ))
                    }
                    // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-return
                    // @cpt-end:cpt-noter-flow-core-external-mcp-read:p1:inst-read-return
                    Err(error) => error,
                }
            }
            Err(error) => {
                if let Some(spec) = self.command {
                    if !permitted(live.access_level, spec.external_access)
                        || mode == PrivacyMode::LocalOnly
                    {
                        denied()
                    } else if error.code == ErrorCode::Conflict {
                        match self.provenance.verify(conn, true) {
                            Ok(()) => error,
                            Err(refused) => refused,
                        }
                    } else {
                        error
                    }
                } else {
                    error
                }
            }
        };
        // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-protected-data
        // @cpt-begin:cpt-noter-algo-core-external-mcp-release:p1:inst-release-refusal
        Ok((safe_error(result)?, name, None))
        // @cpt-end:cpt-noter-algo-core-external-mcp-release:p1:inst-release-refusal
    }
}

fn argument_decode_error(
    name: &str,
    path: serde_path_to_error::Path,
    error: serde_json::Error,
) -> CoreError {
    use serde_path_to_error::Segment;
    use std::fmt::Write as _;

    fn has_field(schema: &serde_json::Map<String, Value>, field: &str) -> bool {
        fn walk(value: &Value, field: &str) -> bool {
            match value {
                Value::Object(object) => has_field(object, field),
                Value::Array(values) => values.iter().any(|value| walk(value, field)),
                _ => false,
            }
        }
        schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|properties| properties.contains_key(field))
            || schema.values().any(|value| walk(value, field))
    }

    // Serde paths can include user-supplied map keys or enum values. Only publish
    // names declared by this command's schema and array positions from the tracker.
    let command = external_commands().iter().find(|row| row.name == name);
    let known = |field: &str| command.is_some_and(|row| has_field(&row.args_schema, field));
    let mut field = String::new();
    let push = |field: &mut String, key: &str| {
        if !field.is_empty() {
            field.push('.');
        }
        field.push_str(key);
    };
    for segment in &path {
        match segment {
            Segment::Map { key } if known(key) => push(&mut field, key),
            Segment::Seq { index } => write!(&mut field, "[{index}]").expect("write to string"),
            _ => break,
        }
    }
    // A missing field has no value for the tracker to visit.
    if let Some(key) = error
        .to_string()
        .strip_prefix("missing field `")
        .and_then(|message| message.strip_suffix('`'))
        .filter(|key| known(key))
    {
        push(&mut field, key);
    }
    if field.is_empty() {
        field.push('$');
    }
    invalid(&field, ValidationRule::ArgumentDecode)
}

fn safe_error(error: CoreError) -> Result<Value, CoreError> {
    if matches!(
        error.code,
        ErrorCode::Internal | ErrorCode::ChangeLogUnreadable
    ) {
        return Err(internal("could not verify external result"));
    }
    let message = match error.code {
        ErrorCode::PermissionDenied => "external access refused",
        ErrorCode::InvalidInput => "unknown command or invalid arguments",
        ErrorCode::NotFound => "record not found",
        ErrorCode::Conflict => "record changed",
        _ => "command failed",
    };
    let mut safe = CoreError::new(error.code, message);
    safe.retryable = error.retryable;
    // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-conflict
    safe.detail = error.detail.filter(|detail| {
        matches!(
            (error.code, detail),
            (_, ErrorDetail::Conflict { .. })
                | (
                    ErrorCode::InvalidInput,
                    ErrorDetail::Validation {
                        rule: ValidationRule::ArgumentDecode,
                        ..
                    }
                )
        )
    });
    // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-conflict
    Ok(json!({ "error": safe }))
}

pub(super) enum Delivery {
    Reply(CoreSocketResponse),
    Sent,
    Close,
}

impl Delivery {
    fn reply(id: u64, result: Result<Value, Rpc>) -> Self {
        Self::Reply(respond(id, result))
    }
}

enum Handoff {
    Sent,
    Expired,
    Closed,
}

const FRAME_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

async fn write_frame(socket: &OwnedWriteHalf, bytes: &[u8], deadline: Instant) -> Handoff {
    // Keep the closing brace out of every potentially short payload write. Linux
    // queues the two-byte suffix in one Unix socket buffer, and macOS checks the
    // Unix stream send low-water mark before writing when space is short.
    let (mut payload, suffix) = bytes.split_at(bytes.len() - b"}\n".len());
    debug_assert_eq!(suffix, b"}\n");
    let mut write_deadline = None;
    loop {
        let limit = write_deadline.unwrap_or(deadline);
        let expired = || match write_deadline {
            Some(_) => Handoff::Closed,
            None => Handoff::Expired,
        };
        match tokio::time::timeout_at(deadline_timer(limit), socket.writable()).await {
            Err(_) => return expired(),
            Ok(Err(_)) => return Handoff::Closed,
            Ok(Ok(())) => {}
        }
        let now = Instant::now();
        if now > limit {
            return expired();
        }
        let bytes = if payload.is_empty() { suffix } else { payload };
        match socket.try_write(bytes) {
            Ok(n) if payload.is_empty() && n == suffix.len() => return Handoff::Sent,
            Ok(n) if !payload.is_empty() && n > 0 => {
                write_deadline.get_or_insert(now + FRAME_WRITE_TIMEOUT);
                payload = &payload[n..];
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            _ => return Handoff::Closed,
        }
    }
}

fn response_frame(id: u64, payload: Value, deadline: Instant) -> Result<Vec<u8>, Rpc> {
    struct Frame(Vec<u8>, Instant);
    impl io::Write for Frame {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if Instant::now() > self.1 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if self.0.len().saturating_add(data.len()) > MAX_FRAME as usize {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut frame = Frame(Vec::new(), deadline);
    let status = serde_json::to_writer(&mut frame, &respond(id, Ok(payload)))
        .map_err(|err| err.io_error_kind())
        .and_then(|()| frame.write_all(b"\n").map_err(|err| Some(err.kind())));
    match status {
        Ok(()) => Ok(frame.0),
        Err(Some(io::ErrorKind::TimedOut)) => Err(DEADLINE),
        Err(Some(io::ErrorKind::InvalidData)) => Err(TOO_LARGE),
        _ => Err(INTERNAL),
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
    let allowed = external_commands()
        .iter()
        .filter(|row| permitted(level, row.access_level));
    // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-filter
    // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-discovery
    // @cpt-begin:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-metadata
    ListCommandsOutput {
        commands: allowed.cloned().collect(),
    }
    // @cpt-end:cpt-noter-flow-core-external-mcp-discover:p1:inst-discover-metadata
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use noter_protocol::ipc::COMMANDS;
    use std::sync::mpsc;
    use std::time::Duration;
    use tokio::io::BufStream;
    use tokio::sync::oneshot;

    const TIMEOUT: Duration = Duration::from_secs(5);

    #[derive(PartialEq, Eq)]
    pub(in crate::mcp) enum Checkpoint {
        VerifiedToken,
        BeforeGrantLookup,
        BeforeDispatch,
        BeforeRelease,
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

    #[tokio::test]
    async fn one_booted_socket_serves_external_and_per_run_clients() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let path = core.serve_socket().await.unwrap();

        let mut external = BufStream::new(UnixStream::connect(&path).await.unwrap());
        send(
            &mut external,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut external).await.unwrap()["result"], json!({}));

        let run_id = "boot_test";
        let (token, config) = core
            .register_mcp_run(super::super::McpRegistration {
                llm_run_id: run_id.into(),
                call_id: None,
                cloud: false,
                tools: vec!["search_documents".into()],
                live: false,
            })
            .unwrap();
        let config: Value = serde_json::from_slice(&std::fs::read(config).unwrap()).unwrap();
        assert_eq!(config["socket"].as_str(), path.to_str());
        let mut per_run = BufStream::new(UnixStream::connect(&path).await.unwrap());
        let request = json!({
            "jsonrpc": "2.0", "id": 43, "method": "search_documents",
            "params": {"query": "notes"},
            "context": {"token": token, "llm_run_id": run_id, "call_id": null, "cloud": false}
        });
        per_run
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        per_run.flush().await.unwrap();
        let response = reply(&mut per_run).await.unwrap();
        assert_eq!(response["id"], 43);
        assert_eq!(response["result"]["hits"], json!([]));

        core.shutdown().await;
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_delayed_socket_start_cannot_reopen_after_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let (core, _) = core_and_grant(dir.path());
        core.shutdown().await;
        assert!(core.serve_socket().await.is_err());
        assert!(!core.socket_path().exists());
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

    fn seed_calls(core: &Core, ids: &[&str]) {
        let calls = ids
            .iter()
            .map(|id| noter_db::Insert {
                table: "calls",
                values: vec![
                    ("id", json!(id)),
                    ("rev", json!(1)),
                    ("title", json!("Project update")),
                    ("started_at", json!(1)),
                    ("ended_at", json!(2)),
                    ("call_type", json!("planning")),
                    ("status", json!("ready")),
                    ("mode_used", json!("cloud_redacted")),
                ],
            })
            .collect();
        core.store().insert_batch(calls).unwrap();
    }

    fn count(core: &Core, sql: &str) -> i64 {
        core.store()
            .read(|conn| conn.query_row(sql, [], |row| row.get(0)))
            .unwrap()
    }

    fn enable_delete(core: &Core, grant: &ExternalGrantCreated) -> ExternalGrant {
        core.set_external_grant_level(
            &settings(),
            ExternalGrantSetLevelArgs {
                grant_id: grant.grant.id.clone(),
                access_level: ExternalGrantLevel::Delete,
                rev: grant.grant.rev,
            },
        )
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_delete_rechecks_every_target_before_any_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let _grant = enable_delete(&core, &created);
        seed_calls(&core, &["call_first", "call_second"]);
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));

        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        send(
            &mut socket,
            "invoke_command",
            json!({
                "command": "calls_delete", "args": {"call_ids": ["call_first", "call_second"]}
            }),
        )
        .await;
        within(authorized).await.unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_second'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        resume.send(()).unwrap();
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(
            refused["result"]["error"]["code"], "permission_denied",
            "{refused}"
        );
        assert_eq!(count(&core, "SELECT count(*) FROM calls"), 2);
        assert_eq!(
            count(&core, "SELECT count(*) FROM external_mcp_delete_evidence"),
            0
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_committed_delete_loses_ack_after_revocation_or_downgrade() {
        for revoke in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (core, created) = core_and_grant(dir.path());
            let grant = enable_delete(&core, &created);
            seed_calls(&core, &["call_deleted"]);
            let mut socket = connect(&core).await;
            send(
                &mut socket,
                "external_authenticate",
                json!({"token": created.token}),
            )
            .await;
            assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
            let (committed, resume) = pause_next(&core, Checkpoint::BeforeRelease);
            send(
                &mut socket,
                "invoke_command",
                json!({
                    "command": "calls_delete", "args": {"call_ids": ["call_deleted"]}
                }),
            )
            .await;
            within(committed).await.unwrap();
            assert_eq!(count(&core, "SELECT count(*) FROM calls"), 0);
            assert_eq!(
                count(&core, "SELECT count(*) FROM external_mcp_delete_evidence"),
                1
            );
            assert_eq!(count(&core, "SELECT count(*) FROM audit_log"), 0);
            if revoke {
                core.revoke_external_grant(&settings(), ExternalGrantIdArgs { grant_id: grant.id })
                    .unwrap();
            } else {
                core.set_external_grant_level(
                    &settings(),
                    ExternalGrantSetLevelArgs {
                        grant_id: grant.id,
                        access_level: ExternalGrantLevel::Read,
                        rev: grant.rev,
                    },
                )
                .unwrap();
            }
            resume.send(()).unwrap();
            let response = reply(&mut socket).await;
            if revoke {
                assert!(response.is_none(), "{response:?}");
                assert_eq!(count(&core, "SELECT count(*) FROM audit_log"), 0);
            } else {
                let response = response.unwrap();
                assert_eq!(response["result"]["error"]["code"], "permission_denied");
                assert!(response["result"].get("result").is_none());
                assert_eq!(count(&core, "SELECT count(*) FROM audit_log"), 1);
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_release_rechecks_call_policy_and_global_mode_after_dispatch() {
        for change in [
            "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_visible'",
            "UPDATE calls SET mode_used = 'local_only' WHERE id = 'call_visible'",
            r#"INSERT OR REPLACE INTO settings (key, value) VALUES ('privacy', '{"mode":"local_only"}')"#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (core, created) = core_and_grant(dir.path());
            seed_calls(&core, &["call_visible"]);
            let mut socket = connect(&core).await;
            send(
                &mut socket,
                "external_authenticate",
                json!({"token": created.token}),
            )
            .await;
            assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
            let (pending, resume) = pause_next(&core, Checkpoint::BeforeRelease);
            send(
                &mut socket,
                "invoke_command",
                json!({
                    "command": "call_get", "args": {"call_id": "call_visible"}
                }),
            )
            .await;
            within(pending).await.unwrap();
            core.store()
                .on_writer(move |conn| {
                    conn.execute(change, []).map_err(internal)?;
                    Ok(())
                })
                .unwrap();
            resume.send(()).unwrap();
            let response = reply(&mut socket).await.unwrap();
            assert_eq!(
                response["result"]["error"]["code"], "permission_denied",
                "{response}"
            );
            assert!(response["result"].get("result").is_none());
            assert_eq!(count(&core, "SELECT count(*) FROM audit_log"), 1);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_source_hit_rechecks_privacy_and_scope_after_search() {
        for (restriction, filter, sibling_call) in [
            (
                "UPDATE sources SET privacy_class = 'sensitive' WHERE id = 'src_notes'",
                json!({"call_types": ["planning"]}),
                false,
            ),
            (
                r#"UPDATE sources SET scope = '{"type":"limited","call_types":["interview"],"people":[]}' WHERE id = 'src_notes'"#,
                json!({"call_types": ["planning"]}),
                false,
            ),
            (
                r#"UPDATE sources SET scope = '{"type":"limited","call_types":["planning"],"people":[]}' WHERE id = 'src_notes'"#,
                json!({}),
                true,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (core, created) = core_and_grant(dir.path());
            core.store().on_writer(|conn| {
                conn.execute_batch(r#"
                    INSERT INTO sources (id, rev, kind, name, location, mode, privacy_class, scope, status)
                    VALUES ('src_notes', 1, 'folder', 'Notes', '/notes', 'indexed', 'normal',
                            '{"type":"all_calls"}', '{"type":"idle"}');
                    INSERT INTO documents (id, source_id, uri, title, mime, content_hash, indexed_at)
                    VALUES ('doc_notes', 'src_notes', 'notes.md', 'Release notes', 'text/markdown', 'hash', 1);
                    INSERT INTO doc_chunks (id, document_id, heading_path, text, text_norm, token_count)
                    VALUES ('chk_notes', 'doc_notes', '[]', 'Protected lantern plan', 'protected lantern plan', 3);
                "#).map_err(internal)?;
                Ok(())
            }).unwrap();
            if sibling_call {
                seed_calls(&core, &["call_sibling"]);
                core.store().on_writer(|conn| {
                    conn.execute_batch("INSERT INTO segments (id, call_id, channel, pass, t0_ms, t1_ms, text, text_norm)
                        VALUES ('seg_sibling', 'call_sibling', 'sys', 'live', 1, 2, 'Lantern', 'lantern');")
                        .map_err(internal)?;
                    Ok(())
                }).unwrap();
            }
            let mut socket = connect(&core).await;
            send(
                &mut socket,
                "external_authenticate",
                json!({"token": created.token}),
            )
            .await;
            assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
            let search = json!({
                "command": "search", "args": {"query": "lantern", "filter": filter}
            });
            send(&mut socket, "invoke_command", search.clone()).await;
            let response = reply(&mut socket).await.unwrap();
            assert!(
                response["result"]["result"]["documents"][0]["snippet"].is_string(),
                "{response}"
            );

            if sibling_call {
                assert!(
                    response["result"]["result"]["calls"][0]["snippet"].is_string(),
                    "{response}"
                );
            }
            let (pending, resume) = pause_next(&core, Checkpoint::BeforeRelease);
            send(&mut socket, "invoke_command", search).await;
            within(pending).await.unwrap();
            core.store()
                .on_writer(move |conn| {
                    conn.execute(restriction, []).map_err(internal)?;
                    Ok(())
                })
                .unwrap();
            resume.send(()).unwrap();
            let response = reply(&mut socket).await.unwrap();
            assert_eq!(
                response["result"]["error"]["code"], "permission_denied",
                "{response}"
            );
            assert!(response["result"].get("result").is_none());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_mark_rechecks_call_policy_and_attributes_a_permitted_mark() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        seed_calls(&core, &["call_recording"]);
        core.set_capture(|state| {
            state.phase = noter_protocol::model::CapturePhase::Recording;
            state.call_id = Some(noter_protocol::CallId::new("call_recording"));
        });
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));

        let invocation = json!({"command": "capture_mark_moment",
            "args": {"call_id": "call_recording", "note": "Check the plan"}});
        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        send(&mut socket, "invoke_command", invocation.clone()).await;
        within(authorized).await.unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_recording'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        resume.send(()).unwrap();
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(refused["result"]["error"]["code"], "permission_denied");
        assert_eq!(count(&core, "SELECT count(*) FROM marks"), 0);

        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE calls SET privacy_class = 'normal' WHERE id = 'call_recording'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        send(&mut socket, "invoke_command", invocation).await;
        let allowed = reply(&mut socket).await.unwrap();
        assert_eq!(
            allowed["result"]["result"]["call_id"], "call_recording",
            "{allowed}"
        );
        assert_eq!(count(&core, "SELECT count(*) FROM marks"), 1);
        let id = created.grant.id.clone();
        let attributed: i64 = core.store().read(move |conn| {
            conn.query_row("SELECT count(*) FROM changes WHERE actor = ?1
                 AND entity_id = 'call_recording' AND reason = 'capture_mark_moment' AND undoable = 0",
                 [format!("external:{id}")], |row| row.get(0))
        }).unwrap();
        assert_eq!(attributed, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_ask_stop_keeps_the_turn_running_when_edit_is_downgraded() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        core.store()
            .on_writer(|conn| {
                conn.execute_batch(
                    "INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', '{}', 1);
                INSERT INTO ask_turns (id, thread_id, question, asked_at)
                VALUES ('turn_fixture', 'ask_fixture', 'Question', 1);",
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        let cancel = core.seed_running_ask_for_test("turn_fixture", "ask_fixture");
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));

        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        let invocation = json!({"command": "ask_stop", "args": {"turn_id": "turn_fixture"}});
        send(&mut socket, "invoke_command", invocation.clone()).await;
        within(authorized).await.unwrap();
        let read = core
            .set_external_grant_level(
                &settings(),
                ExternalGrantSetLevelArgs {
                    grant_id: created.grant.id.clone(),
                    access_level: ExternalGrantLevel::Read,
                    rev: created.grant.rev,
                },
            )
            .unwrap();
        resume.send(()).unwrap();
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(refused["result"]["error"]["code"], "permission_denied");
        assert!(!cancel.is_cancelled());
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM ask_turns WHERE answer_md IS NOT NULL"
            ),
            0
        );

        core.set_external_grant_level(
            &settings(),
            ExternalGrantSetLevelArgs {
                grant_id: read.id,
                access_level: ExternalGrantLevel::Edit,
                rev: read.rev,
            },
        )
        .unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute_batch(
                    "CREATE TRIGGER reject_ask_finish BEFORE UPDATE ON ask_turns
                 BEGIN SELECT RAISE(ABORT, 'unable to persist stop'); END;",
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        send(&mut socket, "invoke_command", invocation.clone()).await;
        assert_eq!(
            reply(&mut socket).await.unwrap()["error"]["code"],
            INTERNAL.0
        );
        assert!(!cancel.is_cancelled());
        core.store()
            .on_writer(|conn| {
                conn.execute_batch("DROP TRIGGER reject_ask_finish")
                    .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        send(&mut socket, "invoke_command", invocation).await;
        let allowed = reply(&mut socket).await.unwrap();
        assert_eq!(allowed["result"]["result"], json!({}), "{allowed}");
        assert!(cancel.is_cancelled());
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM ask_turns WHERE answer_md = 'A partial answer'"
            ),
            1
        );
        let grant = created.grant.id;
        let attributed: i64 = core
            .store()
            .read(move |conn| {
                conn.query_row(
                    "SELECT count(*) FROM changes WHERE actor = ?1
                 AND entity_id = 'turn_fixture' AND field = 'stopped' AND undoable = 0",
                    [format!("external:{grant}")],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(attributed, 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_ask_stop_checks_live_evidence_before_streamed_citations() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        core.store().on_writer(|conn| {
            conn.execute_batch(
                "INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', '{}', 1);
                 INSERT INTO ask_turns (id, thread_id, question, asked_at)
                   VALUES ('turn_fixture', 'ask_fixture', 'Question', 1);
                 INSERT INTO sources (id, rev, kind, mode, name, location, privacy_class, scope, status)
                   VALUES ('src_fixture', 1, 'folder', 'indexed', 'Folder', '/fixture', 'sensitive',
                           '{\"type\":\"all_calls\"}', '{}');
                 INSERT INTO documents (id, source_id, uri, title, mime, content_hash, indexed_at)
                   VALUES ('doc_fixture', 'src_fixture', 'notes.md', 'Notes', 'text/markdown', 'hash', 1);",
            ).map_err(internal)?;
            Ok(())
        }).unwrap();
        let cancel = core.seed_running_ask_for_test("turn_fixture", "ask_fixture");
        let citation: Citation = serde_json::from_value(json!({
            "n": 1, "strength": "strong", "quote": "A document excerpt", "deleted": false,
            "provenance": {
                "type": "document", "source_id": "src_fixture", "document_id": "doc_fixture",
                "chunk_id": "dch_fixture", "title": "Notes", "source_name": "Folder"
            }
        }))
        .unwrap();

        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
        for (citations, hits) in [
            (vec![citation.clone()], vec![]),
            (vec![], vec![citation.provenance.clone()]),
        ] {
            core.seed_ask_evidence_for_test("turn_fixture", citations, hits);
            send(
                &mut socket,
                "invoke_command",
                json!({"command": "ask_stop", "args": {"turn_id": "turn_fixture"}}),
            )
            .await;
            let refused = reply(&mut socket).await.unwrap();
            assert_eq!(
                refused["result"]["error"]["code"], "permission_denied",
                "{refused}"
            );
            assert!(!cancel.is_cancelled());
            assert_eq!(
                count(
                    &core,
                    "SELECT count(*) FROM ask_turns WHERE answer_md IS NULL AND citations = '[]'"
                ),
                1
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_ask_thread_delete_preserves_running_turn_on_downgrade() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let grant = core
            .set_external_grant_level(
                &settings(),
                ExternalGrantSetLevelArgs {
                    grant_id: created.grant.id.clone(),
                    access_level: ExternalGrantLevel::Delete,
                    rev: created.grant.rev,
                },
            )
            .unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute_batch(
                    "INSERT INTO ask_threads VALUES ('ask_fixture', 'Notes', '{}', 1);
                 INSERT INTO ask_turns (id, thread_id, question, asked_at)
                   VALUES ('turn_fixture', 'ask_fixture', 'Question', 1);",
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        let cancel = core.seed_running_ask_for_test("turn_fixture", "ask_fixture");
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        let invocation =
            json!({"command": "ask_thread_delete", "args": {"thread_id": "ask_fixture"}});
        send(&mut socket, "invoke_command", invocation.clone()).await;
        within(authorized).await.unwrap();
        let lower = core
            .set_external_grant_level(
                &settings(),
                ExternalGrantSetLevelArgs {
                    grant_id: grant.id,
                    access_level: ExternalGrantLevel::Edit,
                    rev: grant.rev,
                },
            )
            .unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            reply(&mut socket).await.unwrap()["result"]["error"]["code"],
            "permission_denied"
        );
        assert!(!cancel.is_cancelled());
        assert_eq!(count(&core, "SELECT count(*) FROM ask_threads"), 1);
        assert_eq!(count(&core, "SELECT count(*) FROM ask_turns"), 1);

        core.set_external_grant_level(
            &settings(),
            ExternalGrantSetLevelArgs {
                grant_id: lower.id,
                access_level: ExternalGrantLevel::Delete,
                rev: lower.rev,
            },
        )
        .unwrap();
        send(&mut socket, "invoke_command", invocation).await;
        assert_eq!(
            reply(&mut socket).await.unwrap()["result"]["result"],
            json!({})
        );
        assert!(cancel.is_cancelled());
        assert_eq!(count(&core, "SELECT count(*) FROM ask_threads"), 0);
        assert_eq!(count(&core, "SELECT count(*) FROM ask_turns"), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_topics_merge_rechecks_membership_on_writer() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        core.set_external_grant_level(
            &settings(),
            ExternalGrantSetLevelArgs {
                grant_id: created.grant.id,
                access_level: ExternalGrantLevel::Delete,
                rev: created.grant.rev,
            },
        )
        .unwrap();
        core.store().on_writer(|conn| {
            conn.execute_batch(
                "INSERT INTO topics VALUES ('top_source', 1, 'Source', NULL, 1, 1),
                                           ('top_target', 1, 'Target', NULL, 1, 1);
                 INSERT INTO calls (id, rev, started_at, title, call_type, status, mode_used, privacy_class)
                    VALUES ('call_allowed', 1, 1, 'Allowed', 'planning', 'ready', 'cloud', 'normal'),
                           ('call_sensitive', 1, 2, 'Sensitive', 'planning', 'ready', 'cloud', 'sensitive');
                 INSERT INTO items (id, rev, call_id, kind, text, lang, status, review_state, created_by, topic_id)
                    VALUES ('itm_allowed', 1, 'call_allowed', 'action_item', 'Allowed', 'en', 'open', 'accepted', 'user', 'top_source'),
                           ('itm_sensitive', 1, 'call_sensitive', 'action_item', 'Sensitive', 'en', 'open', 'accepted', 'user', NULL);",
            ).map_err(internal)?;
            Ok(())
        }).unwrap();
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        send(&mut socket, "invoke_command", json!({"command": "topics_merge", "args": {"source": "top_source", "target": "top_target"}})).await;
        within(authorized).await.unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE items SET topic_id = 'top_source' WHERE id = 'itm_sensitive'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        resume.send(()).unwrap();
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(
            refused["result"]["error"]["code"], "permission_denied",
            "{refused}"
        );
        assert_eq!(count(&core, "SELECT count(*) FROM topics"), 2);
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM items WHERE topic_id = 'top_source' AND rev = 1"
            ),
            2
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_handoff_cancel_rechecks_writer_policy() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        seed_calls(&core, &["call_fixture"]);
        core.store().on_writer(|conn| {
            conn.execute_batch("INSERT INTO items
                (id, rev, call_id, kind, text, lang, status, review_state, created_by, is_engineering)
                VALUES ('itm_fixture', 1, 'call_fixture', 'action_item', 'Test', 'en', 'open', 'accepted', 'user', 1);")
                .map_err(internal)?;
            Ok(())
        }).unwrap();
        let noter_handoff::Begin::Started { cancel, .. } = core.handoffs.begin("itm_fixture")
        else {
            panic!("expected generation");
        };
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
        let (authorized, resume) = pause_next(&core, Checkpoint::BeforeDispatch);
        let args = json!({"command": "handoff_cancel", "args": {"item_id": "itm_fixture"}});
        send(&mut socket, "invoke_command", args.clone()).await;
        within(authorized).await.unwrap();
        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_fixture'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        resume.send(()).unwrap();
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(
            refused["result"]["error"]["code"], "permission_denied",
            "{refused}"
        );
        assert!(!cancel.is_cancelled());
        assert_eq!(
            count(
                &core,
                "SELECT count(*) FROM changes WHERE reason = 'handoff_cancel'"
            ),
            0
        );

        core.store()
            .on_writer(|conn| {
                conn.execute(
                    "UPDATE calls SET privacy_class = 'normal' WHERE id = 'call_fixture'",
                    [],
                )
                .map_err(internal)?;
                Ok(())
            })
            .unwrap();
        send(&mut socket, "invoke_command", args).await;
        let allowed = reply(&mut socket).await.unwrap();
        assert_eq!(
            allowed["result"]["result"]["state"]["type"], "not_generated",
            "{allowed}"
        );
        assert!(cancel.is_cancelled());
        assert_eq!(count(&core, "SELECT count(*) FROM changes WHERE reason = 'handoff_cancel' AND actor LIKE 'external:%'"), 1);
    }

    #[tokio::test]
    async fn external_card_pin_requires_its_evidence_call_policy() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        core.app().features.copilot = true;
        seed_calls(&core, &["call_fixture", "call_evidence"]);
        core.store().on_writer(|conn| {
            conn.execute_batch(r#"UPDATE calls SET privacy_class = 'sensitive' WHERE id = 'call_evidence';
                INSERT INTO cards (id, call_id, agent_id, agent, kind, title, provenance, state, lang, created_at)
                   VALUES ('card_fixture', 'call_fixture', 'agent_fixture', 'Agent', 'pin', 'A task',
                           '{"type":"past_call","call":{"id":"call_evidence","title":"Private","started_at":1,"call_type":"planning"},
                             "span":{"call_id":"call_evidence","t0_ms":1,"t1_ms":2}}', 'shown', 'en', 1);"#)
                .map_err(internal)?;
            Ok(())
        }).unwrap();
        let mut socket = connect(&core).await;
        send(
            &mut socket,
            "external_authenticate",
            json!({"token": created.token}),
        )
        .await;
        assert_eq!(reply(&mut socket).await.unwrap()["result"], json!({}));
        send(
            &mut socket,
            "invoke_command",
            json!({"command":"card_pin","args":{"card_id":"card_fixture"}}),
        )
        .await;
        let refused = reply(&mut socket).await.unwrap();
        assert_eq!(
            refused["result"]["error"]["code"], "permission_denied",
            "{refused}"
        );
        assert_eq!(
            count(&core, "SELECT count(*) FROM cards WHERE state = 'shown'"),
            1
        );
        assert_eq!(count(&core, "SELECT count(*) FROM items"), 0);
    }

    #[test]
    fn external_agent_skill_checks_writer_before_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let view = core.agents_view().unwrap();
        let agent = &view.agents[0];
        let ctx = CommandCtx {
            caller: Caller::External {
                grant_id: created.grant.id,
            },
        };
        let local = core
            .agent_skill(AgentIdArgs {
                agent_id: agent.id.clone(),
            })
            .unwrap();
        let staged = dir.path().join(&agent.skill_path).with_extension("md.tmp");
        let check: noter_db::WriterCheck = Arc::new(move |_| {
            if staged.exists() {
                return Err(internal("staged file was created before authorization"));
            }
            Err(denied())
        });
        let result = noter_db::with_writer_check(check, || {
            core.save_agent_skill(
                &ctx,
                AgentSkillSaveArgs {
                    agent_id: agent.id.clone(),
                    rev: local.rev,
                    body_md: "# New skill".into(),
                },
            )
        });
        assert_eq!(result.unwrap_err().code, ErrorCode::PermissionDenied);
        assert_eq!(
            core.agent_skill(AgentIdArgs {
                agent_id: agent.id.clone()
            })
            .unwrap(),
            local
        );
    }

    #[tokio::test(start_paused = true)]
    async fn external_started_frame_can_finish_after_response_deadline() {
        let (mut client, socket) = UnixStream::pair().unwrap();
        let (_, socket) = socket.into_split();
        let deadline = Instant::now() + RESPONSE_BUDGET;
        tokio::time::advance(RESPONSE_BUDGET - Duration::from_millis(1)).await;
        let frame = response_frame(42, json!({"result": "x".repeat(900_000)}), deadline).unwrap();
        let expected = frame.clone();
        let write = tokio::spawn(async move { write_frame(&socket, &frame, deadline).await });
        let mut prefix = [0; 1];
        client.read_exact(&mut prefix).await.unwrap();
        tokio::time::advance(Duration::from_millis(2)).await;
        let mut actual = prefix.to_vec();
        client.read_to_end(&mut actual).await.unwrap();
        assert!(matches!(write.await.unwrap(), Handoff::Sent));
        assert_eq!(actual, expected);
    }

    #[tokio::test(start_paused = true)]
    async fn external_stalled_frame_closes_without_a_complete_result() {
        let (mut client, socket) = UnixStream::pair().unwrap();
        let (_, socket) = socket.into_split();
        let deadline = Instant::now() + RESPONSE_BUDGET;
        let frame = response_frame(42, json!({"result": "x".repeat(900_000)}), deadline).unwrap();
        let write = tokio::spawn(async move { write_frame(&socket, &frame, deadline).await });
        let mut prefix = [0; 1];
        client.read_exact(&mut prefix).await.unwrap();
        assert!(matches!(write.await.unwrap(), Handoff::Closed));
        assert!(Instant::now() < deadline);
        let mut actual = prefix.to_vec();
        client.read_to_end(&mut actual).await.unwrap();
        assert!(!actual.ends_with(b"\n"));
        assert!(serde_json::from_slice::<Value>(&actual).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn external_stalled_frame_with_only_newline_pending_never_leaves_json() {
        let (_peer, probe) = std::os::unix::net::UnixStream::pair().unwrap();
        probe.set_nonblocking(true).unwrap();
        let capacity = (&probe).write(&vec![0; MAX_FRAME as usize]).unwrap();
        let deadline = Instant::now() + RESPONSE_BUDGET;
        let overhead = response_frame(42, json!({"result": ""}), deadline)
            .unwrap()
            .len();
        let payload = json!({"result": "x".repeat(capacity + 1 - overhead)});
        let frame = response_frame(42, payload, deadline).unwrap();
        assert_eq!(frame.len(), capacity + 1);

        let (mut client, socket) = UnixStream::pair().unwrap();
        let (_, socket) = socket.into_split();
        let handoff = write_frame(&socket, &frame, deadline).await;
        drop(socket);
        assert!(matches!(handoff, Handoff::Closed));
        let mut actual = Vec::new();
        client.read_to_end(&mut actual).await.unwrap();
        assert!(!actual.is_empty());
        assert!(!actual.ends_with(b"\n"));
        assert!(serde_json::from_slice::<Value>(&actual).is_err());
    }

    #[test]
    fn external_denied_skill_save_and_reset_preserve_recovery_files() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        let view = core.agents_view().unwrap();
        let agent = &view.agents[0];
        let args = AgentIdArgs {
            agent_id: agent.id.clone(),
        };
        let rev = core.agent_skill(args.clone()).unwrap().rev;
        let path = dir.path().join(&agent.skill_path);
        let files = [
            (path.clone(), b"Uncommitted skill".to_vec()),
            (
                path.with_extension("md.pending"),
                serde_json::to_vec(&json!({"rev": rev, "previous": b"Previous skill"})).unwrap(),
            ),
            (path.with_extension("md.tmp"), b"Staged skill".to_vec()),
            (
                path.with_extension("md.pending.tmp"),
                b"Staged journal".to_vec(),
            ),
        ];
        let ctx = CommandCtx {
            caller: Caller::External {
                grant_id: created.grant.id,
            },
        };
        for reset in [false, true] {
            for (file, bytes) in &files {
                std::fs::write(file, bytes).unwrap();
            }
            let result = noter_db::with_writer_check(Arc::new(|_| Err(denied())), || {
                if reset {
                    core.reset_agent_skill(&ctx, args.clone())
                } else {
                    core.save_agent_skill(
                        &ctx,
                        AgentSkillSaveArgs {
                            agent_id: agent.id.clone(),
                            rev,
                            body_md: "# New skill".into(),
                        },
                    )
                }
            });
            assert_eq!(result.unwrap_err().code, ErrorCode::PermissionDenied);
            for (file, bytes) in &files {
                assert_eq!(
                    &std::fs::read(file).unwrap(),
                    bytes,
                    "{file:?}, reset={reset}"
                );
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn external_release_hands_off_at_ten_seconds_and_refuses_after_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let (core, created) = core_and_grant(dir.path());
        for overdue in [false, true] {
            let mut session = core
                .authenticate_external(json!({"token": created.token}))
                .unwrap();
            let (mut client, socket) = UnixStream::pair().unwrap();
            let (_, socket) = socket.into_split();
            let received = tokio::time::Instant::now();
            let deadline = received + RESPONSE_BUDGET;
            let delay = if overdue {
                RESPONSE_BUDGET + Duration::from_millis(1)
            } else {
                RESPONSE_BUDGET
            };
            tokio::time::advance(delay).await;
            let prepared = Prepared {
                id: 42,
                command: command("people_list"),
                result: Ok(json!({"label": "Contact example@example.org"})),
                provenance: Arc::default(),
                delete_operation: None,
            };
            let delivery = core
                .release_external(&mut session, prepared, Arc::new(socket), deadline)
                .await;
            if overdue {
                let Delivery::Reply(response) = delivery else {
                    panic!("expected deadline refusal");
                };
                let response = to_json(&response);
                assert_eq!(response["error"]["code"], DEADLINE.0);
                assert!(response["result"].is_null());
                let mut byte = [0];
                assert_eq!(within(client.read(&mut byte)).await.unwrap(), 0);
            } else {
                assert!(matches!(delivery, Delivery::Sent));
                let mut raw = String::new();
                tokio::io::BufReader::new(&mut client)
                    .read_line(&mut raw)
                    .await
                    .unwrap();
                let response: Value = serde_json::from_str(&raw).unwrap();
                assert!(!response["result"]["result"]["label"]
                    .as_str()
                    .unwrap()
                    .contains('@'));
                assert_eq!(
                    count(
                        &core,
                        "SELECT count(*) FROM audit_log WHERE redaction_map_id IS NOT NULL"
                    ),
                    1
                );
            }
        }
        assert_eq!(count(&core, "SELECT count(*) FROM audit_log"), 1);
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
