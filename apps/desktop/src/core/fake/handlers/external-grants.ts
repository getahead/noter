// Grants to external MCP clients, as the core keeps them (crates/noter-core/src/mcp/external.rs, noter-db/src/external_grants.rs).
// The grants live in the fake world as an optional extension (`external_grants`), so a scenario seeds them through
// `plan.world` or `steer.change` and a world reset clears them; the generated FakeWorld type has no field for them.
import type { ExternalGrant, ExternalGrantLevel } from "../../bindings";
import { coreError, type FakeCore, type Handlers, type World } from "../fake-core";
import { checkRev, nextId, todayNow } from "./shared";

/** A grant as the world keeps it: the test-only token (for `authenticateExternal`) and the revoked mark never leave this file. */
export interface FakeGrant extends ExternalGrant {
  token?: string;
  revoked?: boolean;
}
type Seeded = World & { external_grants?: FakeGrant[] };

const rows = (world: World): FakeGrant[] => ((world as Seeded).external_grants ??= []);
const active = (world: World, id: string) => rows(world).find((g) => g.id === id && !g.revoked);
const open = ({ token: _token, revoked: _revoked, ...grant }: FakeGrant): ExternalGrant => grant;
const invalid = (field: string, rule: "required" | "invalid_format") => coreError("invalid_input", field, { type: "validation", field, rule });

/** Add grants to a world; a scenario's way to show last use, many levels or a revoked grant. */
export const seedExternalGrants = (world: World, grants: FakeGrant[]): void => void rows(world).push(...grants);

/** A client presents its token: the grant it opens, and its last use now; nothing once the grant is revoked. */
export function authenticateExternal(world: World, token: string, at: number = todayNow(world)): ExternalGrant | null {
  const grant = rows(world).find((g) => !g.revoked && g.token === token);
  if (!grant) return null;
  grant.last_used_at = at;
  return open(grant);
}

function checkLevel(level: ExternalGrantLevel): void {
  if (level !== "read" && level !== "edit" && level !== "delete") throw coreError("invalid_input", "access_level");
}

export function externalGrantHandlers(fake: FakeCore): Handlers {
  return {
    external_grant_list: (_args, { world }) => ({ grants: rows(world).filter((g) => !g.revoked).map(open) }),
    external_grant_create: (args, { world }) => {
      const clientLabel = args.client_label?.trim();
      if (!clientLabel) throw invalid("client_label", "required");
      if (/\p{Cc}/u.test(clientLabel)) throw invalid("client_label", "invalid_format");
      checkLevel(args.access_level);
      const id = nextId(fake, "grt");
      const token = `noter_test_${id}`;
      const grant: FakeGrant = { id, client_label: clientLabel, access_level: args.access_level, rev: 1, created_at: todayNow(world), last_used_at: null, token };
      rows(world).push(grant);
      return { grant: open(grant), token };
    },
    external_grant_set_level: (args, { world }) => {
      checkLevel(args.access_level);
      const grant = active(world, args.grant_id);
      if (!grant) throw coreError("not_found", "grant");
      checkRev(grant.rev, args.rev);
      grant.access_level = args.access_level;
      grant.rev += 1;
      return open(grant);
    },
    external_grant_revoke: (args, { world }) => {
      if (!args.grant_id) throw coreError("invalid_input", "grant_id");
      const grant = rows(world).find((g) => g.id === args.grant_id);
      if (!grant) throw coreError("not_found", "grant");
      grant.revoked = true;
      return {};
    },
  };
}
