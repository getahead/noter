import type { Bridge } from "../../app/bridge/bridge";
import type { ErrorCode, ExternalGrant, ExternalGrantCreated, ExternalGrantLevel, ExternalGrantList } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";

/** The active grants, or null when the read failed (the pane then offers Retry). */
export async function loadGrants(bridge: Bridge): Promise<ExternalGrantList | null> {
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-api-list
  const res = await bridge.act("external:list", "external_grant_list", () => bridge.core.externalGrantList({}));
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-api-list
  return res.status === "ok" ? res.data : null;
}

/** Creates a grant; the token is in the reply only. A refusal is a localized error for the open form. */
export async function createGrant(bridge: Bridge, name: string, level: ExternalGrantLevel): Promise<{ created: ExternalGrantCreated } | { error: MsgKey }> {
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-api-create
  const res = await bridge.act("external:create", "external_grant_create", () => bridge.core.externalGrantCreate({ client_label: name, access_level: level }));
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-api-create
  if (res.status === "ok") return { created: res.data };
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-if-create-refused
  // @cpt-begin:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-create-error
  return { error: res.error.code === "invalid_input" ? "external.error.name" : "external.error.create" };
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-show-create-error
  // @cpt-end:cpt-noter-flow-ui-external-agents-create-and-connect:p7:inst-if-create-refused
}

export function setGrantLevel(bridge: Bridge, grant: ExternalGrant, level: ExternalGrantLevel) {
  // @cpt-begin:cpt-noter-flow-ui-external-agents-change-level:p7:inst-api-set-level
  return bridge.act(`external:level:${grant.id}`, "external_grant_set_level", () =>
    bridge.core.externalGrantSetLevel({ grant_id: grant.id, access_level: level, rev: grant.rev }), { retainForRetry: false });
  // @cpt-end:cpt-noter-flow-ui-external-agents-change-level:p7:inst-api-set-level
}

export function revokeGrant(bridge: Bridge, id: ExternalGrant["id"]) {
  // @cpt-begin:cpt-noter-flow-ui-external-agents-revoke:p7:inst-api-revoke
  return bridge.act(`external:revoke:${id}`, "external_grant_revoke", () => bridge.core.externalGrantRevoke({ grant_id: id }), { retainForRetry: false });
  // @cpt-end:cpt-noter-flow-ui-external-agents-revoke:p7:inst-api-revoke
}

export function grantError(code: ErrorCode, fallback: MsgKey): MsgKey {
  if (code === "not_found") return "external.error.missing";
  if (code === "permission_denied") return "external.error.permission";
  return fallback;
}
