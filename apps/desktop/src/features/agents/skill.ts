// The Skill view's core calls: read, save with the skill's own revision, reset to built-in. The view keeps the
// draft; these return what to show next, never touching a newer file.
import type { Bridge } from "../../app/bridge/bridge";
import type { AgentSkill, AgentSkillVersion } from "../../core/bindings";
import { t } from "../../i18n/format";

export interface SkillState {
  status: "LOADING" | "READY" | "MISSING" | "ERROR";
  skill: AgentSkill | null;
  /** Typed text not saved yet; null when the editor shows the saved body. */
  draft: string | null;
  error: string | null;
  /** Newest first; empty until read or when the read failed. */
  versions: AgentSkillVersion[];
  /** The newest built-in text while **Compare with Built-In** is on, else null. */
  compare: string | null;
  /** The core's Undo for the last reset or import, handed to the Undo strip once. */
  undo: { change_id: string; message: string } | null;
}

export const SKILL_LOADING: SkillState = { status: "LOADING", skill: null, draft: null, error: null, versions: [], compare: null, undo: null };
const opts = { screen: "agents" };

const act2 = async <T>(bridge: Bridge, cmd: string, run: () => Promise<{ status: string; data?: T }>): Promise<T | null> => {
  const res = await bridge.act(`agents:${cmd}`, cmd as never, run as never, opts);
  return res.status === "ok" ? (res as { data: T }).data : null;
};

// @cpt-flow:cpt-noter-flow-ui-agents-skill:p1
export async function getSkill(bridge: Bridge, agentId: string, keep?: Partial<SkillState>): Promise<SkillState> {
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-get-skill
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-open-skill
  const res = await bridge.act("agents:skill", "agent_skill_get", () => bridge.core.agentSkillGet({ agent_id: agentId }), opts);
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-open-skill
  if (res.status !== "ok") return { ...SKILL_LOADING, status: "ERROR", error: t("agents.read_error") };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-get-skill
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-missing
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-skill-missing
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-skill-loaded
  const versions = await act2(bridge, "agent_skill_versions", () => bridge.core.agentSkillVersions({ agent_id: agentId }));
  return { ...SKILL_LOADING, ...keep, status: res.data.missing ? "MISSING" : "READY", skill: res.data, versions: versions?.versions ?? [] };
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-loaded
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-missing
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-missing
}

export async function saveSkill(bridge: Bridge, s: SkillState): Promise<SkillState> {
  const body = s.draft ?? "";
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-edit-skill
  if (!s.skill || !body.trim()) return { ...s, error: t("agents.skill_required") };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-edit-skill
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-save-skill
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-skill-save
  const res = await bridge.act("agents:skill_save", "agent_skill_save", () => bridge.core.agentSkillSave({ agent_id: s.skill!.agent_id, rev: s.skill!.rev, body_md: body }), opts);
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-return-skill
  if (res.status === "ok") return { ...s, status: "READY", skill: res.data, draft: null, error: null, compare: null, versions: await versionsOf(bridge, res.data.agent_id, s) };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-return-skill
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-save
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-save-skill
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-skill-failure
  if (res.error.code === "conflict") {
    // read the newer revision so the next deliberate save replaces it; the typed text stays
    const latest = await getSkill(bridge, s.skill.agent_id);
    return { ...s, skill: latest.skill ?? s.skill, error: t("agents.skill_conflict") };
  }
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-return-skill
  return { ...s, error: res.error.code === "invalid_input" ? t("agents.skill_required") : t("agents.write_error") };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-return-skill
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-skill-failure
}

export async function resetSkill(bridge: Bridge, s: SkillState, agentId: string, name = ""): Promise<SkillState> {
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-reset
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-skill-restored
  const res = await bridge.act("agents:skill_reset", "agent_skill_reset", () => bridge.core.agentSkillReset({ agent_id: agentId }), opts);
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-restored
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-reset
  if (res.status !== "ok") return { ...s, error: t("agents.write_error") };
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-reset-result
  // a missing file is restored quietly; a reset of a present one says so, with the core's Undo
  const undo = res.data.change_id && s.status === "READY" ? { change_id: res.data.change_id, message: t("agents.skill_reset_done", { name }) } : null;
  return { ...s, status: res.data.missing ? "MISSING" : "READY", skill: res.data, draft: null, error: null, compare: null, versions: await versionsOf(bridge, agentId, s), undo };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-reset-result
}

const versionsOf = async (bridge: Bridge, agentId: string, s: SkillState) =>
  (await act2<{ versions: AgentSkillVersion[] }>(bridge, "agent_skill_versions", () => bridge.core.agentSkillVersions({ agent_id: agentId })))?.versions ?? s.versions;

// @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-versions-file
/** Going back to a version puts its text in the editor as a draft; saving it makes it the current skill. */
export async function pickVersion(bridge: Bridge, s: SkillState, rev: number): Promise<SkillState> {
  if (!s.skill) return s;
  const got = await act2<{ body_md: string }>(bridge, "agent_skill_version_get", () => bridge.core.agentSkillVersionGet({ agent_id: s.skill!.agent_id, rev }));
  if (!got) return { ...s, error: t("agents.read_error") };
  return { ...s, draft: got.body_md === s.skill.body_md ? null : got.body_md, error: null };
}

/** Turn the comparison against the newest built-in version on or off. */
export async function toggleCompare(bridge: Bridge, s: SkillState): Promise<SkillState> {
  if (s.compare !== null) return { ...s, compare: null };
  const built = s.versions.find((v) => v.kind === "built_in");
  const got = s.skill && built && (await act2<{ body_md: string }>(bridge, "agent_skill_version_get", () => bridge.core.agentSkillVersionGet({ agent_id: s.skill!.agent_id, rev: built.rev })));
  return got ? { ...s, compare: got.body_md, error: null } : { ...s, error: t("agents.read_error") };
}

/** **Choose File…**: the core opens the native panel and stores the file; no path ever passes through the WebView. */
export async function importSkill(bridge: Bridge, s: SkillState, name: string): Promise<SkillState> {
  const agentId = s.skill?.agent_id;
  if (!agentId) return s;
  const res = await bridge.act("agents:skill_import", "agent_skill_import", () => bridge.core.agentSkillImport({ agent_id: agentId }), opts);
  if (res.status !== "ok") return res.error.code === "cancelled" ? s : { ...s, error: t("agents.write_error") };
  const undo = res.data.change_id ? { change_id: res.data.change_id, message: t("agents.skill_imported", { name }) } : null;
  return { ...s, status: "READY", skill: res.data, draft: null, error: null, compare: null, versions: await versionsOf(bridge, agentId, s), undo };
}
// @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-versions-file

export type DiffLine = { kind: "same" | "add" | "del"; text: string };
/** Line diff of `from` (built-in) to `to` (shown text): longest common subsequence, quadratic, fine for skill files. */
export function lineDiff(from: string, to: string): DiffLine[] {
  const a = from.split("\n");
  const b = to.split("\n");
  const n = a.length;
  const m = b.length;
  const l = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) l[i]![j] = a[i] === b[j] ? l[i + 1]![j + 1]! + 1 : Math.max(l[i + 1]![j]!, l[i]![j + 1]!);
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && a[i] === b[j]) (out.push({ kind: "same", text: a[i]! }), i++, j++);
    else if (j < m && (i === n || l[i]![j + 1]! >= l[i + 1]![j]!)) out.push({ kind: "add", text: b[j++]! });
    else out.push({ kind: "del", text: a[i++]! });
  }
  return out;
}
