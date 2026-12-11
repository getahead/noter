// The pure part of Settings › External Agents: the grant list and creation-view state machines, a grant's last use and
// the per-client connection instructions (docs/features/ui/external-agents.md).
import type { ExternalGrant, ExternalGrantLevel, ExternalGrantList, UiPrefs } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { clock, shortDay, t } from "../../i18n/format";

export const LEVELS: ExternalGrantLevel[] = ["read", "edit", "delete"];
export const LEVEL_KEY = { read: "external.level.read", edit: "external.level.edit", delete: "external.level.delete" } as const satisfies Record<ExternalGrantLevel, MsgKey>;

export type Client = "claude_code" | "codex";
export const CLIENTS: Client[] = ["claude_code", "codex"];
export const CLIENT_KEY = { claude_code: "external.client.claude_code", codex: "external.client.codex" } as const satisfies Record<Client, MsgKey>;
const INSTRUCTIONS_KEY = { claude_code: "external.instructions.claude_code", codex: "external.instructions.codex" } as const satisfies Record<Client, MsgKey>;

export type ListState = { phase: "LOADING" } | { phase: "EMPTY" } | { phase: "READY"; grants: ExternalGrant[] } | { phase: "LOAD_ERROR" };

// @cpt-state:cpt-noter-state-ui-external-agents-grant-list:p7
/** The list state a read leaves: null is a failed read. */
export function listState(read: ExternalGrantList | null): ListState {
  // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-error
  if (!read) return { phase: "LOAD_ERROR" };
  // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-error
  // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-empty
  return read.grants.length ? { phase: "READY", grants: read.grants } : { phase: "EMPTY" };
  // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-empty
}

/** **Never used** until the core reports a last use, then its day and time. */
export const lastUseText = (g: ExternalGrant, prefs: UiPrefs | undefined): string =>
  g.last_used_at === null ? t("external.never_used") : t("external.last_use", { when: `${shortDay(g.last_used_at, prefs)}, ${clock(g.last_used_at, prefs)}` });

export type Creation =
  | { phase: "CLOSED" }
  | { phase: "FORM"; name: string; level: ExternalGrantLevel; error: MsgKey | null }
  | { phase: "CREATING"; name: string; level: ExternalGrantLevel }
  /** The only place the plaintext token lives: leaving this phase drops it. */
  | { phase: "REVEALED"; grant: ExternalGrant; token: string; copied: boolean; copyError: boolean };
export type CreationEvent =
  | { t: "open" }
  | { t: "edit"; name?: string; level?: ExternalGrantLevel }
  | { t: "submit" }
  | { t: "refused"; error: MsgKey }
  | { t: "created"; grant: ExternalGrant; token: string }
  | { t: "copy"; result: "copied" | "failed" }
  | { t: "dismiss" };
export const INITIAL_CREATION: Creation = { phase: "CLOSED" };

// @cpt-state:cpt-noter-state-ui-external-agents-creation-view:p7
export function creationStep(s: Creation, e: CreationEvent): Creation {
  switch (e.t) {
    case "open":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-open-creation
      return s.phase === "CLOSED" ? { phase: "FORM", name: "", level: "read", error: null } : s;
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-open-creation
    case "edit":
      return s.phase === "FORM" ? { ...s, name: e.name ?? s.name, level: e.level ?? s.level, error: null } : s;
    case "submit":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-submit-creation
      return s.phase === "FORM" && s.name.trim() ? { phase: "CREATING", name: s.name.trim(), level: s.level } : s;
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-submit-creation
    case "refused":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-return-to-form
      return s.phase === "CREATING" ? { phase: "FORM", name: s.name, level: s.level, error: e.error } : s;
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-return-to-form
    case "created":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-reveal-created-token
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-handle-dismissed-submission
      return s.phase === "CREATING" ? { phase: "REVEALED", grant: e.grant, token: e.token, copied: false, copyError: false } : s; // a view closed meanwhile: the token is discarded here
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-handle-dismissed-submission
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-reveal-created-token
    case "copy":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-update-copy-feedback
      if (s.phase !== "REVEALED" || s.copied) return s;
      return e.result === "copied" ? { ...s, copied: true, copyError: false } : { ...s, copyError: true };
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-update-copy-feedback
    case "dismiss":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-dismiss-creation
      return INITIAL_CREATION;
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-dismiss-creation
  }
}

/** One client's connection instructions with this view's token substituted. */
export const instructionsFor = (client: Client, token: string): string => t(INSTRUCTIONS_KEY[client], { token, path: t("external.path") });

// @cpt-algo:cpt-noter-algo-ui-external-agents-copy-instructions:p7
/** Copies the chosen client's instructions; a rejected write is reported, never thrown. */
export async function copyInstructions(client: Client, token: string, write: (text: string) => Promise<void>): Promise<"copied" | "failed"> {
  // @cpt-begin:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-render-client-instructions
  const text = instructionsFor(client, token);
  // @cpt-end:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-render-client-instructions
  try {
    // @cpt-begin:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-try-copy
    await write(text);
    // @cpt-end:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-try-copy
    // @cpt-begin:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-return-copied
    return "copied";
    // @cpt-end:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-return-copied
  } catch {
    // @cpt-begin:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-catch-copy
    // @cpt-begin:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-return-copy-error
    return "failed";
    // @cpt-end:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-return-copy-error
    // @cpt-end:cpt-noter-algo-ui-external-agents-copy-instructions:p7:inst-catch-copy
  }
}
