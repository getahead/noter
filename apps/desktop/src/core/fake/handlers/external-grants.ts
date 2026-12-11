import type { ExternalGrantLevel } from "../../bindings";
import { coreError, type FakeCore, type Handlers } from "../fake-core";
import { checkRev, nextId, todayNow } from "./shared";

function checkLevel(level: ExternalGrantLevel): void {
  if (level !== "read" && level !== "edit" && level !== "delete") throw coreError("invalid_input", "access_level");
}

export function externalGrantHandlers(fake: FakeCore): Handlers {
  return {
    external_grant_list: () => ({ grants: [...fake.handlerState.externalGrants.values()] }),
    external_grant_create: (args, { world }) => {
      const clientLabel = args.client_label?.trim();
      if (!clientLabel) throw coreError("invalid_input", "client_label");
      checkLevel(args.access_level);
      const id = nextId(fake, "grt");
      const grant = { id, client_label: clientLabel, access_level: args.access_level, rev: 1, created_at: todayNow(world), last_used_at: null };
      fake.handlerState.externalGrants.set(id, grant);
      return { grant, token: `fake-token-${id}` };
    },
    external_grant_set_level: (args) => {
      checkLevel(args.access_level);
      const grants = fake.handlerState.externalGrants;
      const grant = grants.get(args.grant_id);
      if (!grant) throw coreError("not_found", "grant");
      checkRev(grant.rev, args.rev);
      const updated = { ...grant, access_level: args.access_level, rev: grant.rev + 1 };
      grants.set(grant.id, updated);
      return updated;
    },
    external_grant_revoke: (args) => {
      if (!args.grant_id) throw coreError("invalid_input", "grant_id");
      fake.handlerState.externalGrants.delete(args.grant_id);
      return {};
    },
  };
}
