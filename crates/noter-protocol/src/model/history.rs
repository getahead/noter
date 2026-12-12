//! Change log, undo and redo, proposals, Activity.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::{EvidenceView, JobRunRow};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Actor {
    You,
    Job {
        job_id: JobId,
        name: String,
    },
    Model {
        llm_run_id: LlmRunId,
        runtime: RuntimeChoice,
        model: String,
    },
    // @cpt-dod:cpt-noter-dod-core-external-mcp-contract-identity:p1
    External {
        grant_id: ExternalGrantId,
        client_label: String,
    },
}

/// The change machine: `proposed → applied | rejected`, `applied → undone` (undo) and
/// `undone → applied` (redo, which writes new change rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeStatus {
    Applied,
    Proposed,
    Rejected,
    Undone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    Call,
    Segment,
    Speaker,
    Person,
    Item,
    Summary,
    Topic,
    Agent,
    Source,
    Glossary,
    Setting,
    Handoff,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct EntityRef {
    pub kind: EntityKind,
    pub id: String,
    pub label: String,
}

/// One row of a History timeline or the Activity day log. A batch is one row
/// with `batch_size` > 1 that expands on Enter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ChangeRow {
    pub id: ChangeId,
    pub batch_id: Option<BatchId>,
    pub batch_size: u32,
    pub at: TimestampMs,
    pub actor: Actor,
    pub entity: EntityRef,
    pub field: Option<String>,
    /// Text before and after, for the inline diff; `null` for non-text fields.
    pub before: Option<String>,
    pub after: Option<String>,
    /// Plain words: "Accepted 3 action items".
    pub summary: String,
    pub reason: Option<String>,
    pub evidence: Vec<EvidenceView>,
    pub confidence: Option<ConfidenceLevel>,
    pub status: ChangeStatus,
    pub undoable: bool,
    /// Undone and not edited later since, so **Redo** is offered (any time, `change_redo`).
    pub redoable: bool,
    /// When the change was undone ("Undone by you at 10:53"), while `status` is `undone`;
    /// absent otherwise and in older payloads (#1588).
    #[serde(default)]
    #[specta(optional)]
    pub undone_at: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryTarget {
    All,
    Call { call_id: CallId },
    Item { item_id: ItemId },
    Person { person_id: PersonId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActorFilter {
    All,
    You,
    Jobs,
    Models,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct HistoryListArgs {
    pub target: HistoryTarget,
    pub actor: ActorFilter,
    #[serde(default)]
    pub job_id: Option<JobId>,
    #[serde(default)]
    pub from: Option<TimestampMs>,
    #[serde(default)]
    pub to: Option<TimestampMs>,
    /// Only the changes of this batch ("Show 43 changes" in Activity).
    #[serde(default)]
    #[specta(optional)]
    pub batch_id: Option<BatchId>,
    /// Only the rows that record a proposal decision (accepted or rejected), for Activity's
    /// **Proposals** filter; the core marks them from the change record, never from the summary.
    #[serde(default)]
    #[specta(optional)]
    pub proposal_decisions: bool,
    pub page: PageRequest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UndoTarget {
    Change {
        change_id: ChangeId,
    },
    /// Undoing a propagation undoes the whole batch.
    Batch {
        batch_id: BatchId,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct UndoArgs {
    pub target: UndoTarget,
}

/// Result of `change_undo` and `change_redo`: "Undone 37 changes · Redo". A partial undo or
/// redo is a success: rows edited later are kept and counted in `skipped_edited_later`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct UndoResult {
    /// Rows undone (`change_undo`) or applied again (`change_redo`).
    pub undone: u32,
    /// Changes edited later and therefore kept ("Some changes edited later").
    pub skipped_edited_later: u32,
    /// The kept changes themselves, for Activity's "Show" (empty when none were kept).
    #[serde(default)]
    #[specta(optional)]
    pub skipped_change_ids: Vec<ChangeId>,
}

/// `change_redo`: redo an undone change or batch, at any time while its rows were not
/// edited later. Writes new change rows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct RedoArgs {
    pub target: UndoTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProposalKind {
    CloseItem,
    ApplyTerm,
    RelinkReference,
    NameSpeaker,
    MergeTopics,
    MergePeople,
    /// A correction a model staged through noter-mcp's `propose_correction`: one field of a
    /// segment, item, speaker or glossary term, `before` to `after`, applied only when accepted.
    Correction,
}

/// A proposal is a change with status `proposed` (PRD › Data model, `changes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ProposalRow {
    pub id: ChangeId,
    /// Sent back with `proposal_decide`; a stale `rev` is a `conflict`.
    pub rev: Rev,
    pub batch_id: Option<BatchId>,
    pub kind: ProposalKind,
    pub title: String,
    pub reason: String,
    pub target: EntityRef,
    pub confidence: ConfidenceLevel,
    /// Records the proposal would change.
    pub count: u32,
    pub evidence: Vec<EvidenceView>,
    pub created_at: TimestampMs,
    /// The term this proposal is about, for **Always for this term**.
    pub term: Option<String>,
    /// Who made the proposal (a job or a model run).
    #[serde(default)]
    #[specta(optional)]
    pub actor: Option<Actor>,
    /// Who last edited the target, when someone did ("Edited by you").
    #[serde(default)]
    #[specta(optional)]
    pub editor: Option<Actor>,
    /// What the proposal would change in the transcript, at most `SPAN_DELTAS_MAX` of them.
    #[serde(default)]
    #[specta(optional)]
    pub spans: Vec<SpanDelta>,
    /// All the spans the proposal would change (`spans` may hold fewer).
    #[serde(default)]
    #[specta(optional)]
    pub spans_total: u32,
}

/// The most span deltas a `ProposalRow` carries.
pub const SPAN_DELTAS_MAX: usize = 25;

/// One transcript span a proposal would change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpanDelta {
    pub call_id: CallId,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ProposalsListArgs {
    pub kinds: Vec<ProposalKind>,
    pub page: PageRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ProposalDecision {
    Accept,
    Reject,
    /// Leave it for now: removed from the list without a rule or a change (Dismiss).
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ProposalDecideArgs {
    pub proposal_id: ChangeId,
    /// The proposal's `rev` as shown; `conflict` if its target changed since.
    pub rev: Rev,
    pub decision: ProposalDecision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ProposalOutcome {
    pub proposal: ProposalRow,
    pub status: ChangeStatus,
    pub applied: u32,
    pub batch_id: Option<BatchId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AlwaysForTermArgs {
    pub proposal_id: ChangeId,
    /// Apply future matches of the term without asking (opens the glossary rule inline).
    pub always: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LogFormat {
    Markdown,
    Json,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LogScope {
    Call { call_id: CallId },
    Today,
    Last7Days,
    Last30Days,
    Period { from: LocalDate, to: LocalDate },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct HistoryExportArgs {
    pub scope: LogScope,
    pub format: LogFormat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityArgs {
    /// `null` = today.
    #[serde(default)]
    pub day: Option<LocalDate>,
    pub actor: ActorFilter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityGroup {
    /// `null` for the user's own changes.
    pub run: Option<JobRunRow>,
    pub changes: Vec<ChangeRow>,
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityView {
    pub day: LocalDate,
    pub needs_attention: Vec<JobRunRow>,
    pub proposals: Vec<ProposalRow>,
    pub groups: Vec<ActivityGroup>,
}

/// Sidebar counts (event `proposals:counts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProposalCounts {
    pub version: StateVersion,
    pub waiting: u32,
    pub needs_attention: u32,
}
