import discovery from "../../../../../contracts/external-commands.schema.json";
import { coreError, type World } from "./fake-core";
import { authenticateExternal } from "./handlers/external-grants";

export interface ExternalDiscovery {
  commands: {
    name: string;
    args: string;
    result: string;
    access_level: string;
    args_schema: Record<string, unknown>;
    result_schema: Record<string, unknown>;
  }[];
}

/** Discovery uses the same generated metadata as the production core. */
export function listExternalCommands(world: World, token: string): ExternalDiscovery {
  const grant = authenticateExternal(world, token);
  if (!grant || world.settings.privacy.mode === "local_only") throw coreError("permission_denied", "external access refused");
  return {
    commands: structuredClone(discovery.commands.filter(({ access_level }) =>
      access_level === "read" || access_level === grant.access_level || grant.access_level === "delete")),
  };
}
