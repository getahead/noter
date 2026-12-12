// The pure part of Settings › External Agents: the grant list and creation-view state machines, a grant's last use and
// the per-client connection instructions (docs/features/ui/external-agents.md).
import type { ExternalGrant, ExternalGrantLevel, ExternalGrantList, UiPrefs } from "../../core/bindings";
import { en, type MsgKey } from "../../i18n/en";
import { clock, dayOf, shortDay, t } from "../../i18n/format";

export const LEVELS: ExternalGrantLevel[] = ["read", "edit", "delete"];
export const LEVEL_NOTE_KEY = { read: "external.level_note.read", edit: "external.level_note.edit", delete: "external.level_note.delete" } as const satisfies Record<ExternalGrantLevel, MsgKey>;
export const LEVEL_KEY = { read: "external.level.read", edit: "external.level.edit", delete: "external.level.delete" } as const satisfies Record<ExternalGrantLevel, MsgKey>;

export type Client = "claude_code" | "codex";
export const CLIENTS: Client[] = ["claude_code", "codex"];
export const CLIENT_KEY = { claude_code: "external.client.claude_code", codex: "external.client.codex" } as const satisfies Record<Client, MsgKey>;
const INSTRUCTIONS_KEY = { claude_code: "external.instructions.claude_code", codex: "external.instructions.codex" } as const satisfies Record<Client, MsgKey>;

const COMMAND_KEY = { claude_code: "external.command.claude_code", codex: "external.command.codex" } as const satisfies Record<Client, MsgKey>;

export type ListState = { phase: "LOADING" } | { phase: "EMPTY" } | { phase: "READY"; grants: ExternalGrant[] } | { phase: "LOAD_ERROR" };
/** The list state a read leaves: null is a failed read. */
// @cpt-state:cpt-noter-state-ui-external-agents-grant-list:p7
export function listState(read: ExternalGrantList | null): ListState {
  // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-error
  if (!read) return { phase: "LOAD_ERROR" };
  // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-error
  // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-empty
  // @cpt-begin:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-ready
  return read.grants.length ? { phase: "READY", grants: read.grants } : { phase: "EMPTY" };
  // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-ready
  // @cpt-end:cpt-noter-state-ui-external-agents-grant-list:p7:inst-load-empty
}

/** **Never used** until the core reports a last use, then **last used today 14:32** or **last used** with its day and time. */
export const lastUseText = (g: ExternalGrant, prefs: UiPrefs | undefined, now = Date.now()): string => {
  const at = g.last_used_at;
  // @cpt-begin:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-never-used
  if (at === null) return t("external.never_used");
  // @cpt-end:cpt-noter-algo-ui-external-agents-load-pane:p7:inst-if-never-used
  if (dayOf(at, prefs) === dayOf(now, prefs)) return t("external.last_use_today", { time: clock(at, prefs) });
  return t("external.last_use", { when: `${shortDay(at, prefs)} ${clock(at, prefs)}` });
};

export type Creation =
  | { phase: "CLOSED" }
  | { phase: "FORM"; name: string; level: ExternalGrantLevel; error: MsgKey | null }
  | { phase: "CREATING"; name: string; level: ExternalGrantLevel }
  /** The only place the plaintext token lives: leaving this phase drops it. */
  | { phase: "REVEALED"; grant: ExternalGrant; token: string; copied: Client | null; /** The client whose copy the clipboard refused. */ copyError: Client | null };
export type CreationEvent =
  | { t: "open" }
  | { t: "edit"; name?: string; level?: ExternalGrantLevel }
  | { t: "submit" }
  | { t: "refused"; error: MsgKey }
  | { t: "created"; grant: ExternalGrant; token: string }
  | { t: "copy"; client: Client; result: "copied" | "failed" }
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
      return s.phase === "CREATING" ? { phase: "REVEALED", grant: e.grant, token: e.token, copied: null, copyError: null } : s; // a view closed meanwhile: the token is discarded here
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-handle-dismissed-submission
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-reveal-created-token
    case "copy":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-update-copy-feedback
      if (s.phase !== "REVEALED" || s.copied) return s;
      return e.result === "copied" ? { ...s, copied: e.client, copyError: null } : { ...s, copyError: e.client };
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-update-copy-feedback
    case "dismiss":
      // @cpt-begin:cpt-noter-state-ui-external-agents-creation-view:p7:inst-dismiss-creation
      return INITIAL_CREATION;
      // @cpt-end:cpt-noter-state-ui-external-agents-creation-view:p7:inst-dismiss-creation
  }
}

/** One client's connection instructions with this view's token substituted. */
export const instructionsFor = (client: Client, token: string): string => t(INSTRUCTIONS_KEY[client], {
  // Executable snippets are literal text even when the surrounding steps are pseudo-localized.
  command: en[COMMAND_KEY[client]].replace("{token}", () => token),
  socket_note: t("external.socket_note"),
});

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
