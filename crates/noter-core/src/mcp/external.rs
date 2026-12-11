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
        // @cpt-begin:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
        let grant = self
            .store()
            .active_external_grant(&session.grant_id)
            .map_err(|_| INTERNAL)?
            .ok_or(AUTH_FAILED)?;
        // @cpt-end:cpt-noter-algo-core-external-mcp-authorize:p1:inst-authorize-current-grant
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
mod tests {
    use super::*;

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
