//! FEATURE cpt-noter-feature-core-evidence-proposals (E-3): the close rule. A collected fact
//! closes an accepted item only when it is a linked Jira Done or a linked default-branch merged
//! pull request dated strictly after the item; anything weaker is a proposal. The evidence row, the
//! item and its change row commit in one transaction.

use noter_db::rusqlite::{params, OptionalExtension, Row, Transaction};
use noter_db::{apply_mutation, ChangeMeta, Insert, Logged, Mutation};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

use crate::Core;

/// The evidence columns `evidence_view` reads, in its order, over `e` (evidence).
pub(crate) const EVIDENCE_COLUMNS: &str =
    "e.id, e.source, e.ref, e.summary, e.confidence, e.dated_at, e.collected_at, e.closed_item";

/// A call's evidence cites the span it was said in, as `cal_x@83000-90000` (DESIGN-core: `ref` is a
/// key, a pull request URL or a span).
/// A call span as an evidence reference (`span_of` reads it back).
pub(crate) fn span_ref(line: &Utterance) -> String {
    format!("{}@{}-{}", line.call_id, line.t0_ms.0, line.t1_ms.0)
}

pub(crate) fn span_of(reference: &str) -> Option<TimeSpan> {
    let (call, range) = reference.split_once('@')?;
    let (t0, t1) = range.split_once('-')?;
    Some(TimeSpan {
        call_id: CallId::new(call),
        channel: None,
        t0_ms: OffsetMs(t0.parse().ok()?),
        t1_ms: OffsetMs(t1.parse().ok()?),
    })
}

/// A line a person said in a call, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Utterance {
    /// The segment: what the model cites.
    pub segment_id: String,
    pub call_id: CallId,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    /// When it was said, epoch ms.
    pub at: TimestampMs,
    pub text: String,
}

/// The most lines `later_owner_speech` returns for one item.
const SPEECH_LINES_MAX: i64 = 200;

impl Core {
    /// What the item's owner said in later calls on the item's topic, by call then time: the
    /// words the local model judges for completion. An item with no topic or no owner has none.
    pub fn later_owner_speech(&self, item_id: &str) -> Result<Vec<Utterance>, CoreError> {
        let id = item_id.to_string();
        self.store()
            .read(move |c| {
                c.prepare(
                    "SELECT s.id, s.call_id, s.t0_ms, s.t1_ms, later.started_at + s.t0_ms, s.text
                     FROM items i
                     JOIN calls home ON home.id = i.call_id
                     JOIN items other ON other.topic_id = i.topic_id AND other.call_id <> i.call_id
                     JOIN calls later ON later.id = other.call_id AND later.started_at > home.started_at
                     JOIN speakers sp ON sp.call_id = later.id AND sp.person_id = i.owner_person_id
                     JOIN segments s ON s.call_id = later.id AND s.speaker_id = sp.id
                     WHERE i.id = ?1 AND i.topic_id IS NOT NULL AND i.owner_person_id IS NOT NULL
                       AND later.status = 'ready'
                     GROUP BY s.id
                     ORDER BY later.started_at, s.t0_ms
                     LIMIT ?2",
                )?
                .query_map(params![id, SPEECH_LINES_MAX], |r| {
                    Ok(Utterance {
                        segment_id: r.get(0)?,
                        call_id: CallId::new(r.get::<_, String>(1)?),
                        t0_ms: OffsetMs(r.get(2)?),
                        t1_ms: OffsetMs(r.get(3)?),
                        at: TimestampMs(r.get(4)?),
                        text: r.get(5)?,
                    })
                })?
                .collect()
            })
            .map_err(|e| CoreError::new(ErrorCode::Internal, e.message))
    }
}

/// An evidence row as the views show it; a pull request's reference is its URL.
pub(crate) fn evidence_view(r: &Row<'_>) -> noter_db::rusqlite::Result<EvidenceView> {
    let source: String = r.get(1)?;
    let reference: String = r.get(2)?;
    let confidence: String = r.get(4)?;
    // A call's evidence cites the span it was said in (`span_ref`).
    let span = (source == "call").then(|| span_of(&reference)).flatten();
    Ok(EvidenceView {
        id: EvidenceId::new(r.get::<_, String>(0)?),
        source: match source.as_str() {
            "jira" => EvidenceSource::Jira,
            "bitbucket" => EvidenceSource::Bitbucket,
            "github" => EvidenceSource::Github,
            _ => EvidenceSource::Call,
        },
        url: reference.starts_with("http").then(|| reference.clone()),
        reference,
        span,
        summary: r.get(3)?,
        confidence: match confidence.as_str() {
            "high" => ConfidenceLevel::High,
            "medium" => ConfidenceLevel::Medium,
            _ => ConfidenceLevel::Low,
        },
        dated_at: TimestampMs(r.get(5)?),
        collected_at: TimestampMs(r.get(6)?),
        closed_item: r.get(7)?,
    })
}

/// What a tool or an analysis found, and how strong it is.
#[derive(Debug, Clone, PartialEq)]
pub enum Completion {
    /// A Jira issue whose status category is Done.
    JiraDone,
    /// A merged pull request; only one into the default branch can close.
    MergedPr {
        default_branch: bool,
    },
    Commit,
    Keyword,
    /// The owner said it in a later call.
    Speech,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub source: EvidenceSource,
    /// The issue key, the pull request URL or a span.
    pub reference: String,
    pub summary: String,
    pub dated_at: TimestampMs,
    pub confidence: ConfidenceLevel,
    pub completion: Completion,
    /// The issue key the issue, title, branch or description carries.
    pub key: Option<String>,
}

/// The run the fact came from: who is logged and the batch the run's changes share.
#[derive(Debug, Clone, PartialEq)]
pub struct RunMeta {
    pub actor: Actor,
    pub batch_id: Option<BatchId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The item is gone.
    Missing,
    /// Rejected, or already done, closed or answered.
    NotEligible,
    /// This evidence is already stored for the item.
    Duplicate,
    /// The item changed since the collector read it.
    Stale,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloseOutcome {
    Closed {
        change_id: ChangeId,
        evidence_id: EvidenceId,
    },
    Proposed {
        change_id: ChangeId,
        evidence_id: EvidenceId,
    },
    Skipped(Skip),
}

/// The item as the rule reads it.
struct Seen {
    rev: u32,
    status: String,
    review: String,
    linked_key: Option<String>,
    /// The call's end: an item is no older than the call it came from.
    created: i64,
    /// This evidence is already stored for the item.
    known: bool,
}

fn seen(tx: &Transaction<'_>, id: &str, fact: &Fact) -> noter_db::rusqlite::Result<Option<Seen>> {
    tx.query_row(
        "SELECT i.rev, i.status, i.review_state, i.linked_issue_key, COALESCE(c.ended_at, c.started_at),
                EXISTS (SELECT 1 FROM evidence e WHERE e.item_id = i.id AND e.source = ?2 AND e.ref = ?3)
         FROM items i JOIN calls c ON c.id = i.call_id WHERE i.id = ?1",
        params![id, source_text(fact.source), fact.reference],
        |r| {
            Ok(Seen {
                rev: r.get(0)?,
                status: r.get(1)?,
                review: r.get(2)?,
                linked_key: r.get(3)?,
                created: r.get(4)?,
                known: r.get(5)?,
            })
        },
    )
    .optional()
}

/// Whether the fact may close the item by itself.
// @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-rule
fn closes(fact: &Fact, item: &Seen) -> bool {
    let completed = matches!(
        (&fact.completion, fact.source),
        (Completion::JiraDone, EvidenceSource::Jira)
            | (
                Completion::MergedPr {
                    default_branch: true
                },
                EvidenceSource::Bitbucket | EvidenceSource::Github
            )
    );
    let linked = item
        .linked_key
        .as_deref()
        .zip(fact.key.as_deref())
        .is_some_and(|(wanted, found)| wanted.eq_ignore_ascii_case(found));
    item.review == "accepted" && completed && linked && fact.dated_at.0 > item.created
}
// @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-rule

fn source_text(source: EvidenceSource) -> &'static str {
    match source {
        EvidenceSource::Jira => "jira",
        EvidenceSource::Bitbucket => "bitbucket",
        EvidenceSource::Github => "github",
        EvidenceSource::Call => "call",
    }
}

fn confidence_text(level: ConfidenceLevel) -> &'static str {
    match level {
        ConfidenceLevel::High => "high",
        ConfidenceLevel::Medium => "medium",
        ConfidenceLevel::Low => "low",
    }
}

/// The item may take evidence: not rejected, and still open or handed off.
// A weaker match is never promoted and a rejected suggestion never revives.
// @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-weak
fn eligible(item: &Seen) -> bool {
    item.review != "rejected" && matches!(item.status.as_str(), "open" | "handed_off")
}
// @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-weak

impl Core {
    /// Applies the close rule to one collected fact for the item at revision `rev`.
    // @cpt-algo:cpt-noter-algo-core-evidence-proposals-close:p1
    pub fn close_on_evidence(
        &self,
        item_id: &str,
        rev: Rev,
        fact: Fact,
        run: RunMeta,
    ) -> Result<CloseOutcome, CoreError> {
        self.ready()?;
        let id = item_id.to_string();
        // The first look picks the way to write and the skips; the writer looks again.
        let first = self.store().read({
            let (id, fact) = (id.clone(), fact.clone());
            move |c| seen(&c.unchecked_transaction()?, &id, &fact)
        })?;
        let Some(first) = first else {
            return Ok(CloseOutcome::Skipped(Skip::Missing));
        };
        if first.rev != rev.0 {
            return Ok(CloseOutcome::Skipped(Skip::Stale));
        }
        if !eligible(&first) {
            return Ok(CloseOutcome::Skipped(Skip::NotEligible));
        }
        if first.known {
            return Ok(CloseOutcome::Skipped(Skip::Duplicate));
        }
        let auto = closes(&fact, &first);
        let evidence_id = EvidenceId::new(format!("evd_{}", ulid::Ulid::generate()));
        let collected = self.deps.clock.now().0;
        let meta = ChangeMeta {
            actor: run.actor,
            summary: if auto {
                "Closed by evidence"
            } else {
                "Proposed closing the item"
            }
            .into(),
            reason: format!("{} ({})", fact.summary, fact.reference),
            evidence_ids: vec![evidence_id.clone()],
            batch_id: run.batch_id,
            undoable: true,
            surface: None,
        };
        let work = {
            let (id, evidence_id) = (id.clone(), evidence_id.clone());
            move |tx: &Transaction<'_>| -> Result<((), Vec<Logged>), CoreError> {
                // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-recheck
                // The item moved or the evidence arrived since the first look: write nothing.
                let again = seen(tx, &id, &fact).map_err(crate::internal)?;
                let Some(item) = again.filter(|i| i.rev == rev.0 && eligible(i) && !i.known) else {
                    return Err(CoreError::new(ErrorCode::Conflict, "the item changed"));
                };
                // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-recheck
                // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-transaction
                // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-proposal-write
                Insert {
                    table: "evidence",
                    values: vec![
                        ("id", json!(evidence_id.as_str())),
                        ("item_id", json!(id)),
                        ("source", json!(source_text(fact.source))),
                        ("ref", json!(fact.reference)),
                        ("summary", json!(fact.summary)),
                        ("confidence", json!(confidence_text(fact.confidence))),
                        ("dated_at", json!(fact.dated_at.0)),
                        ("collected_at", json!(collected)),
                        ("closed_item", json!(auto)),
                    ],
                }
                .execute(tx)?;
                let logged = if auto {
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-auto
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-st-evidence
                    apply_mutation(
                        tx,
                        &Mutation {
                            entity_type: "item",
                            table: "items",
                            id: id.clone(),
                            base_rev: Some(rev),
                            bump_rev: true,
                            values: vec![
                                ("status", json!("closed_by_evidence")),
                                ("closed_by_evidence_id", json!(evidence_id.as_str())),
                            ],
                        },
                    )?
                    .2
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-st-evidence
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-auto
                } else {
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-propose
                    // The item stays as it is: the proposal records what accepting would do.
                    Logged {
                        entity_type: "item",
                        entity_id: id.clone(),
                        field: None,
                        before: None,
                        after: None,
                        // Accepting sets both columns, undoing it restores both.
                        delta: Some(json!({
                            "status": [item.status, "closed_by_evidence"],
                            "closed_by_evidence_id": [null, evidence_id.as_str()],
                        })),
                    }
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-propose
                };
                // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-proposal-write
                // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-transaction
                Ok(((), vec![logged]))
            }
        };
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-return
        let written = if auto {
            self.store().write_with(meta, work)
        } else {
            self.store().write_proposed(meta, "close_item", work)
        };
        let written = match written {
            Ok(w) => w,
            Err(e) if e.code == ErrorCode::Conflict => {
                return Ok(CloseOutcome::Skipped(Skip::Stale))
            }
            Err(e) => return Err(e),
        };
        let change_id = written
            .change_ids
            .first()
            .cloned()
            .ok_or_else(|| crate::internal("a write must log what it changed"))?;
        if auto {
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-publish
            if let Ok(Some(item)) = self.item_view(&id) {
                self.items_published(std::slice::from_ref(&item));
            }
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-publish
            Ok(CloseOutcome::Closed {
                change_id,
                evidence_id,
            })
        } else {
            self.proposals_changed();
            Ok(CloseOutcome::Proposed {
                change_id,
                evidence_id,
            })
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-close:p1:inst-close-return
    }
}
