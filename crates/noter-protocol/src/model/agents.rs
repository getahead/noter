//! Agents of the role council and their skills (stability: draft).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::CouncilMode;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentStatus {
    Ok,
    /// Runtime unavailable; `fix` is the one-click switch the UI may offer (with Undo).
    Paused {
        reason: crate::error::RuntimeUnavailableReason,
        fix: Option<RuntimeChoice>,
    },
    /// Switched itself off for a call type because at least 80 % of its cards were dismissed
    /// over the last 10 calls of that type (D4). Logged in History, undoable, announced once
    /// on the Agents page.
    SwitchedOff {
        call_type: CallTypeId,
        after_calls: u16,
        /// 0..100: the share of its cards dismissed over those calls.
        dismissed_pct: u8,
        /// The logged switch, for Undo; `None` when History no longer has it.
        change_id: Option<ChangeId>,
        /// The one-time notice was shown (`agent_switched_off_ack`).
        acknowledged: bool,
    },
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentStats {
    pub cards_7d: u32,
    /// 0..1 of its cards rated useful or used and of its reviews rated useful
    /// (`role_review_rate`), over the last 20 calls.
    pub useful_share: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentView {
    pub id: AgentId,
    pub rev: Rev,
    pub name: String,
    pub badge: String,
    pub builtin: bool,
    pub enabled: bool,
    pub order: u16,
    pub runtime: RuntimeChoice,
    pub model: String,
    pub effort: Effort,
    pub tools: Vec<String>,
    pub call_types: Vec<CallTypeId>,
    /// Percent of the per-call budget.
    pub budget_share: u8,
    pub status: AgentStatus,
    /// Every current reason the agent is not running, in `status`'s order: `Disabled`, one
    /// `SwitchedOff` per switched-off call type, then `Paused` for an unavailable runtime.
    /// `status` is the first of them, or `Ok` when the list is empty (#1424). Absent in older
    /// payloads: no reasons.
    #[serde(default)]
    #[specta(optional)]
    pub reasons: Vec<AgentStatus>,
    pub skill_path: String,
    pub stats: AgentStats,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct CouncilModeRow {
    pub call_type: CallTypeId,
    pub live: CouncilMode,
    pub post_call: CouncilMode,
    pub agents: Vec<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ModelOption {
    pub id: String,
    pub label: String,
    /// Fast class suggested for live use.
    pub live_ok: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct RuntimeAvailability {
    pub runtime: RuntimeChoice,
    pub available: bool,
    pub reason: Option<crate::error::RuntimeUnavailableReason>,
    pub models: Vec<ModelOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentsView {
    pub agents: Vec<AgentView>,
    pub council: Vec<CouncilModeRow>,
    pub budget_total_pct: u16,
    pub runtimes: Vec<RuntimeAvailability>,
    /// Changes apply at the next tick, within a minute.
    pub live_call: Option<CallId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentTemplate {
    SecurityReviewer,
    Qa,
    Customer,
    Finance,
    Blank,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentCreateArgs {
    pub template: AgentTemplate,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentIdArgs {
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub runtime: Option<RuntimeChoice>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub call_types: Option<Vec<CallTypeId>>,
    #[serde(default)]
    pub budget_share: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentUpdateArgs {
    pub agent_id: AgentId,
    pub rev: Rev,
    pub patch: AgentPatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentMutation {
    pub agent: AgentView,
    pub change_id: ChangeId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentsReorderArgs {
    pub order: Vec<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentShare {
    pub agent_id: AgentId,
    pub rev: Rev,
    /// 0..100.
    pub budget_share: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentSharesArgs {
    pub shares: Vec<AgentShare>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentSharesMutation {
    pub agents: AgentsView,
    /// One History batch: Undo restores every share.
    pub batch_id: BatchId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkill {
    pub agent_id: AgentId,
    pub rev: Rev,
    pub body_md: String,
    pub is_default: bool,
    /// The skill file is missing on disk.
    pub missing: bool,
    /// Set by save, reset and import: History's Undo brings the previous version back.
    pub change_id: Option<ChangeId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentCallTypeArgs {
    pub agent_id: AgentId,
    pub call_type: CallTypeId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillVersionKind {
    /// The shipped text of a built-in agent or a template; a reset adds another.
    BuiltIn,
    UserEdit,
    Imported,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkillVersion {
    pub rev: Rev,
    pub kind: SkillVersionKind,
    pub created_at: TimestampMs,
    pub current: bool,
}

/// Newest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkillVersions {
    pub agent_id: AgentId,
    pub versions: Vec<AgentSkillVersion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkillVersionArgs {
    pub agent_id: AgentId,
    pub rev: Rev,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkillVersionBody {
    pub version: AgentSkillVersion,
    pub body_md: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct AgentSkillSaveArgs {
    pub agent_id: AgentId,
    pub rev: Rev,
    pub body_md: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct CouncilModeArgs {
    pub call_type: CallTypeId,
    pub live: CouncilMode,
    pub post_call: CouncilMode,
}
