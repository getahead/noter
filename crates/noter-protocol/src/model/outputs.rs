//! Post-call outputs, versions, regeneration, sharing and export.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::{ArchiveStatus, ItemView};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SectionKind {
    Summary,
    Decisions,
    ActionItems,
    OpenQuestions,
    PerParticipant,
    RoleReviews,
    Risks,
    /// Standup blockers, planning Jira-ready items, interview scorecard, incident timeline,
    /// presentation/demo: what was shown, questions asked, feedback and follow-ups.
    CallTypeExtras,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SectionState {
    Pending,
    Writing,
    Ready,
    Empty,
    Failed {
        code: crate::error::ErrorCode,
        local_fallback_available: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct WriterInfo {
    /// Recorded cost of this generation on an API key, when available.
    #[serde(default)]
    #[specta(optional)]
    pub cost_usd: Option<f64>,
    pub runtime: RuntimeChoice,
    pub model: String,
    pub skill: String,
    pub skill_version: String,
    pub generated_at: TimestampMs,
    pub from_pass: crate::model::TranscriptPass,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct RoleReview {
    pub agent: AgentRef,
    pub summary_id: SummaryId,
    pub rev: Rev,
    pub body_md: String,
    pub writer: WriterInfo,
    pub user_edited: bool,
    /// **Useful** or **Not useful** on the Call page (`role_review_rate`); absent until rated.
    #[serde(default)]
    #[specta(optional)]
    pub rating: Option<crate::model::Rating>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct RoleReviewRateArgs {
    pub summary_id: SummaryId,
    /// `null` clears the rating.
    #[serde(default)]
    pub rating: Option<crate::model::Rating>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct OutputSection {
    pub kind: SectionKind,
    pub state: SectionState,
    /// Text sections (summary, per participant, extras).
    pub summary_id: Option<SummaryId>,
    pub rev: Option<Rev>,
    /// Markdown without raw HTML; the UI renders it as such (PM-08).
    pub body_md: Option<String>,
    /// Item sections (decisions, action items, open questions, risks).
    pub items: Vec<ItemView>,
    pub reviews: Vec<RoleReview>,
    pub writer: Option<WriterInfo>,
    pub user_edited: bool,
    /// Regenerated while the user's edit was kept: a diff is available.
    pub regenerated_with_edits: bool,
    /// Speaker labels changed since generation; regeneration can improve wording.
    pub names_updated: bool,
    pub version_count: u32,
    /// Item sections: suggestions of this kind the user rejected, which a regeneration does not
    /// suggest again ("1 item not suggested again because you rejected it").
    #[serde(default)]
    pub suppressed_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutputsStatus {
    NotStarted,
    Writing,
    Ready,
    PartiallyFailed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct CallOutputs {
    /// The active output job for this call, or its most recent completed output job.
    #[serde(default)]
    #[specta(optional)]
    #[schemars(skip)]
    pub processing_run: Option<Box<crate::model::JobRunRow>>,
    /// Queued regeneration for this call waiting for external power. Run Now names this exact run.
    #[serde(default)]
    #[specta(optional)]
    pub waiting_for_power: Option<JobRunId>,
    pub call_id: CallId,
    pub status: OutputsStatus,
    pub sections: Vec<OutputSection>,
    pub archive: ArchiveStatus,
    pub review_waiting: u32,
    pub sensitive: bool,
    /// Written by the local model (cloud unavailable or sensitive).
    pub written_locally: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct OutputEditArgs {
    pub call_id: CallId,
    pub summary_id: SummaryId,
    pub rev: Rev,
    pub body_md: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct OutputMutation {
    pub section: OutputSection,
    pub change_id: ChangeId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct RegenerateArgs {
    /// Release only this queued regeneration on battery, retaining its original selections.
    #[serde(default)]
    #[specta(optional)]
    pub run_now_on_battery: Option<JobRunId>,
    pub call_id: CallId,
    /// Summary; decisions, action items and open questions; role reviews.
    pub sections: Vec<SectionKind>,
    #[serde(default)]
    pub runtime: Option<RuntimeChoice>,
    #[serde(default)]
    pub model: Option<String>,
    /// Skill (call type) to use instead of the call's own.
    #[serde(default)]
    pub skill: Option<CallTypeId>,
    /// Let the local model rewrite a failed section.
    pub local: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct JobAccepted {
    pub job_run_id: JobRunId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SummaryIdArgs {
    pub summary_id: SummaryId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    Generated,
    UserEdit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct VersionMeta {
    pub id: VersionId,
    pub n: u32,
    pub kind: VersionKind,
    pub writer: Option<WriterInfo>,
    pub created_at: TimestampMs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct VersionList {
    pub versions: Vec<VersionMeta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct VersionGetArgs {
    pub summary_id: SummaryId,
    pub version_id: VersionId,
}

/// Two bodies; the UI's diff view computes the diff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct VersionBody {
    pub meta: VersionMeta,
    pub body_md: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ShareFormat {
    Slack,
    Jira,
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ShareScope {
    /// Empty = every section.
    pub sections: Vec<SectionKind>,
    /// Empty = every item of the chosen sections.
    pub item_ids: Vec<ItemId>,
    /// Include suggested items that are not reviewed (marked "Not reviewed").
    pub include_unreviewed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ShareCopyArgs {
    pub call_id: CallId,
    pub scope: ShareScope,
    pub format: ShareFormat,
}

/// The core puts the text on the clipboard in rich and plain formats and returns a copy for
/// the scope line. (Plain-text copies such as Copy with Citations, Copy Code, Copy Link and
/// Copy as Prompt are written by the UI itself.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ShareResult {
    pub text: String,
    pub sections: u32,
    pub items: u32,
    pub unreviewed_in_scope: u32,
    pub sensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ExportInclude {
    pub summary_and_items: bool,
    pub transcript: bool,
    /// Only while audio is kept.
    pub audio: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ExportCallsArgs {
    pub call_ids: Vec<CallId>,
    pub include: ExportInclude,
    /// Export only these sections or items (Export Section…, Export Selection…);
    /// `null` exports whole calls.
    #[serde(default)]
    pub scope: Option<ShareScope>,
}

/// The core shows the save panel; `Cancelled` comes back as `ErrorCode::Cancelled`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ExportResult {
    pub path: String,
    pub files: u32,
}

/// Event `outputs:progress`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct OutputsProgress {
    pub call_id: CallId,
    pub status: OutputsStatus,
    pub section: SectionKind,
    pub state: SectionState,
}
