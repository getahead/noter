import type { SettingsPane } from "../../core/bindings";
import type { MsgKey } from "../../i18n/en";
import { t } from "../../i18n/format";

export interface PaneEntry {
  id: SettingsPane;
  label: string;
  /** The prototype's `PANES` keyword list (docs/prototype/clickable/src/js/50-e-5-settings.js). */
  keywords: string;
}

/** The 12 panes in DESIGN's fixed order. */
export const PANES: readonly PaneEntry[] = [
  { id: "general", label: "General", keywords: "launch login record notifications apps language storage calendars horizon ranking setup" },
  { id: "audio_and_transcription", label: "Audio & Transcription", keywords: "microphone output devices headphones speakers transcription archive languages glossary permission self-test models whisper" },
  { id: "models_and_runtimes", label: "Models & Runtimes", keywords: "api key anthropic codex claude chatgpt account sign in login ollama local runtime spend" },
  { id: "external_agents", label: "External Agents", keywords: "claude code codex token grant client mcp agent access permission revoke" },
  { id: "privacy", label: "Privacy", keywords: "privacy mode redaction retention audio calendar talk-time silent voice profiles left mac audit share screen test zoom teams" },
  { id: "call_screen_and_menu_bar", label: "Call Screen & Menu Bar", keywords: "display layout floating automatically latency text size menu bar title quick actions zoom" },
  { id: "hotkeys", label: "Hotkeys", keywords: "shortcut hotkey card keys pin dismiss undo restore" },
  { id: "repositories", label: "Repositories", keywords: "repository jira mapping folder tool handoff launch" },
  { id: "knowledge_sources", label: "Knowledge Sources", keywords: "source folder mcp confluence index sync" },
  { id: "maintenance", label: "Maintenance", keywords: "nightly battery backups jobs evidence bitbucket jira github" },
  { id: "performance", label: "Performance", keywords: "stages sampled metrics thresholds bottleneck" },
  { id: "updates", label: "Updates", keywords: "version channel beta install check" },
];

export type SearchResult =
  | { kind: "all"; panes: readonly PaneEntry[] }
  | { kind: "matches"; panes: readonly PaneEntry[] }
  /** The empty state reads **No settings match “text”**. */
  | { kind: "none"; panes: readonly []; text: string };

// @cpt-algo:cpt-noter-algo-ui-settings-search:p1
export function searchPanes(text: string): SearchResult {
  const q = text.trim().toLowerCase();
  // @cpt-begin:cpt-noter-algo-ui-settings-search:p1:inst-if-empty
  if (!q) return { kind: "all", panes: PANES };
  // @cpt-end:cpt-noter-algo-ui-settings-search:p1:inst-if-empty
  // @cpt-begin:cpt-noter-algo-ui-settings-search:p1:inst-match-keywords
  const panes = PANES.filter((p) => `${p.label} ${p.keywords}`.toLowerCase().includes(q));
  // @cpt-end:cpt-noter-algo-ui-settings-search:p1:inst-match-keywords
  // @cpt-begin:cpt-noter-algo-ui-settings-search:p1:inst-if-none
  // @cpt-begin:cpt-noter-algo-ui-settings-search:p1:inst-return-none
  // @cpt-begin:cpt-noter-algo-ui-settings-search:p1:inst-return-matches
  return panes.length ? { kind: "matches", panes } : { kind: "none", panes: [], text: text.trim() };
  // @cpt-end:cpt-noter-algo-ui-settings-search:p1:inst-return-matches
  // @cpt-end:cpt-noter-algo-ui-settings-search:p1:inst-return-none
  // @cpt-end:cpt-noter-algo-ui-settings-search:p1:inst-if-none
}

/** A pane's name, as the pane list and the pane title show it. */
export const paneLabel = (id: SettingsPane): string => t(`settings.pane.${id}` satisfies MsgKey);

/** What a pane that a later feature fills says instead of a blank area. */
export const laterNote = (id: Extract<SettingsPane, "knowledge_sources">): string => t(`settings.later.${id}` satisfies MsgKey);
