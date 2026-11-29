// The Skill view's core calls: read, save with the skill's own revision, reset to built-in. The view keeps the
// draft; these return what to show next, never touching a newer file.
import type { Bridge } from "../../app/bridge/bridge";
import type { AgentSkill } from "../../core/bindings";
import { t } from "../../i18n/format";

export interface SkillState {
  status: "LOADING" | "READY" | "MISSING" | "ERROR";
  skill: AgentSkill | null;
  /** Typed text not saved yet; null when the editor shows the saved body. */
  draft: string | null;
  error: string | null;
  /** **Architect skill reset to built-in** · Undo is showing. */
  reset: boolean;
}

export const SKILL_LOADING: SkillState = { status: "LOADING", skill: null, draft: null, error: null, reset: false };
const opts = { screen: "agents" };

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
  return { ...SKILL_LOADING, ...keep, status: res.data.missing ? "MISSING" : "READY", skill: res.data };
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
  if (res.status === "ok") return { ...s, status: "READY", skill: res.data, draft: null, error: null, reset: false };
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-save
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-save-skill
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-skill-failure
  if (res.error.code === "conflict") {
    // read the newer revision so the next deliberate save replaces it; the typed text stays
    const latest = await getSkill(bridge, s.skill.agent_id);
    return { ...s, skill: latest.skill ?? s.skill, error: t("agents.skill_conflict") };
  }
  return { ...s, error: res.error.code === "invalid_input" ? t("agents.skill_required") : t("agents.write_error") };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-skill-failure
}

export async function resetSkill(bridge: Bridge, s: SkillState, agentId: string): Promise<SkillState> {
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-reset
  // @cpt-begin:cpt-noter-state-ui-agents-editor:p1:inst-skill-restored
  const res = await bridge.act("agents:skill_reset", "agent_skill_reset", () => bridge.core.agentSkillReset({ agent_id: agentId }), opts);
  // @cpt-end:cpt-noter-state-ui-agents-editor:p1:inst-skill-restored
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-reset
  if (res.status !== "ok") return { ...s, error: t("agents.write_error") };
  // @cpt-begin:cpt-noter-flow-ui-agents-skill:p1:inst-reset-result
  // a missing file is restored quietly; a reset of a present one says so (its Undo needs a change id the contract lacks, spec §7)
  return { ...s, status: res.data.missing ? "MISSING" : "READY", skill: res.data, draft: null, error: null, reset: s.status === "READY" };
  // @cpt-end:cpt-noter-flow-ui-agents-skill:p1:inst-reset-result
}
