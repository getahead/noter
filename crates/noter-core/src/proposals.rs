//! FEATURE cpt-noter-feature-core-evidence-proposals (E-1): the waiting-proposals read model
//! (`proposals_list`) and the global `proposals:counts`. A proposal is a `changes` row with status
//! `proposed` (a batch is one proposal); the rows are written by the jobs that propose.

use std::collections::HashMap;

use noter_db::rusqlite::types::Value as Sql;
use noter_db::rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use noter_db::{apply_mutation, log_change, Direction, Handle, Mutation};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{event_names, CommandCtx};
use noter_protocol::model::*;
use noter_protocol::*;

use crate::app::WholeState;
use crate::evidence::{evidence_view, EVIDENCE_COLUMNS};
use crate::history::{change_row, raw_rows, select_sql, LISTED};
use crate::settings::invalid;
use crate::Core;

type Db<T> = noter_db::rusqlite::Result<T>;

const DEFAULT_PAGE: u32 = 100;

/// The user's decision row: dated when the store writes it, never undoable, no batch.
fn decision_row(
    core: &Core,
    ctx: &CommandCtx,
    verb: &str,
    row: &ProposalRow,
) -> (noter_db::ChangeMeta, noter_db::Logged) {
    let meta = core.change_meta(ctx, format!("{verb}: {}", row.title), DECISION_REASON);
    // What the decision decided, so undoing it can find the proposal's rows again.
    let delta = serde_json::json!({
        "accepted": verb == "Accepted",
        "batch_id": row.batch_id,
        "change_id": row.id,
    });
    let logged = noter_db::Logged {
        entity_type: crate::history::entity_column(row.target.kind),
        entity_id: row.target.id.clone(),
        field: None,
        before: None,
        after: None,
        delta: Some(delta),
    };
    (meta, logged)
}

/// The change reason that marks a row as a proposal decision (`HistoryListArgs.proposal_decisions`).
pub(crate) const DECISION_REASON: &str = "proposal_decision";
const MAX_PAGE: u32 = 500;

impl WholeState for ProposalCounts {
    fn version(&mut self) -> &mut StateVersion {
        &mut self.version
    }
}

fn unreadable(e: impl std::fmt::Display) -> CoreError {
    CoreError::new(ErrorCode::ChangeLogUnreadable, e.to_string())
}

/// The kinds `ProposalKind` names, noter-mcp's staged `correction` among them. A row staged with
/// a kind the contract does not name is neither listed nor counted, so one such row cannot fail
/// the list or Today.
const KNOWN_KINDS: &str = "('close_item', 'apply_term', 'relink_reference', 'name_speaker', \
     'merge_topics', 'merge_people', 'correction')";

/// One proposal is the oldest proposed row of its batch (a row with no batch is its own).
/// `kinds` is the optional `AND proposal_kind IN (…)`.
fn firsts(kinds: &str) -> String {
    format!(
        "SELECT MIN(rowid) FROM changes
         WHERE status = 'proposed' AND proposal_kind IN {KNOWN_KINDS} AND entity_type IN {LISTED} {kinds}
         GROUP BY COALESCE(batch_id, id)"
    )
}

/// The newest failed run of each job and subject that no later success has cleared (one warning
/// per job and subject), newest first.
// @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-attention
pub(crate) fn uncleared_failures(c: &Connection) -> Db<Vec<String>> {
    c.prepare(
        "SELECT r.id, MAX(r.started_at) AS at FROM job_runs r
         WHERE r.status = 'failed'
           AND NOT EXISTS (SELECT 1 FROM job_runs s
                           WHERE s.job_id = r.job_id AND s.subject IS r.subject
                             AND s.status = 'succeeded' AND s.started_at >= r.started_at)
         GROUP BY r.job_id, r.subject ORDER BY at DESC",
    )?
    .query_map([], |r| r.get(0))?
    .collect()
}
// @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-attention

/// The waiting proposals count and the failed runs no later success has cleared.
// @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-counts
fn counts_of(c: &Connection) -> Db<(u32, u32)> {
    let waiting = c.query_row(&format!("SELECT count(*) FROM ({})", firsts("")), [], |r| {
        r.get(0)
    })?;
    Ok((waiting, uncleared_failures(c)?.len() as u32))
}
// @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-counts

fn kind_of(text: &str) -> Result<ProposalKind, CoreError> {
    serde_json::from_value(serde_json::Value::String(text.to_string()))
        .map_err(|_| unreadable(format!("unknown proposal kind {text:?}")))
}

/// The target's current revision, sent back with the decision. Records without one are 1.
fn rev_of(c: &Connection, entity: &EntityRef) -> Db<Rev> {
    let table = match entity.kind {
        EntityKind::Item => "items",
        EntityKind::Call => "calls",
        EntityKind::Person => "people",
        EntityKind::Glossary => "glossary",
        _ => return Ok(Rev(1)),
    };
    let rev = c
        .query_row(
            &format!("SELECT rev FROM {table} WHERE id = ?"),
            params![entity.id],
            |r| r.get(0),
        )
        .or_else(|e| match e {
            noter_db::rusqlite::Error::QueryReturnedNoRows => Ok(1),
            e => Err(e),
        })?;
    Ok(Rev(rev))
}

fn evidence_of(c: &Connection, group: &str) -> Db<Vec<EvidenceView>> {
    let mut stmt = c.prepare(&format!(
        "SELECT {EVIDENCE_COLUMNS}
         FROM evidence e
         WHERE e.id IN (SELECT j.value FROM changes p, json_each(p.evidence_ids) j
                        WHERE p.status = 'proposed' AND COALESCE(p.batch_id, p.id) = ?)
         ORDER BY e.dated_at, e.id"
    ))?;
    let rows = stmt.query_map(params![group], evidence_view)?;
    rows.collect()
}

/// What a proposal over transcript segments would change: the first `SPAN_DELTAS_MAX` spans (by
/// call, then time), how many there are and how many calls they lie in.
fn spans_of(c: &Connection, group: &str) -> Db<(Vec<SpanDelta>, u32, u32)> {
    const FROM: &str = "FROM changes c JOIN segments s ON s.id = c.entity_id
         WHERE c.entity_type = 'segment' AND c.status = 'proposed'
           AND COALESCE(c.batch_id, c.id) = ?1";
    let (total, calls) = c.query_row(
        &format!("SELECT count(*), count(DISTINCT s.call_id) {FROM}"),
        params![group],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let spans = c
        .prepare(&format!(
            "SELECT s.call_id, s.t0_ms, s.t1_ms, c.before, c.after {FROM}
             ORDER BY s.call_id, s.t0_ms LIMIT {SPAN_DELTAS_MAX}"
        ))?
        .query_map(params![group], |r| {
            Ok(SpanDelta {
                call_id: CallId::new(r.get::<_, String>(0)?),
                t0_ms: OffsetMs(r.get(1)?),
                t1_ms: OffsetMs(r.get(2)?),
                before: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                after: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            })
        })?
        .collect::<Db<Vec<_>>>()?;
    Ok((spans, total, calls))
}

pub(crate) type Found = Vec<(i64, Result<ProposalRow, CoreError>)>;

/// The first `limit` proposals after `cursor` (plus one more, to tell whether a page follows)
/// and the total for the kind filter.
pub(crate) fn waiting(
    c: &Connection,
    kinds: &[ProposalKind],
    cursor: Option<i64>,
    limit: u32,
) -> Db<(Found, u32)> {
    let mut binds: Vec<Sql> = Vec::new();
    let mut kind_clause = String::new();
    if !kinds.is_empty() {
        let names = kinds
            .iter()
            .filter_map(|k| serde_json::to_value(k).ok()?.as_str().map(str::to_string))
            .collect::<Vec<_>>();
        kind_clause = format!("AND proposal_kind IN ({})", crate::util::marks(names.len()));
        binds.extend(names.into_iter().map(Sql::Text));
    }
    let total: u32 = c.query_row(
        &format!("SELECT count(*) FROM ({})", firsts(&kind_clause)),
        params_from_iter(binds.clone()),
        |r| r.get(0),
    )?;
    let cursor_clause = if let Some(cursor) = cursor {
        binds.push(Sql::Integer(cursor));
        "AND c.rowid < ?"
    } else {
        ""
    };
    binds.push(Sql::Integer(i64::from(limit) + 1));
    let heads: Vec<(i64, String, String)> = c
        .prepare(&format!(
            "SELECT c.rowid, c.id, c.proposal_kind FROM changes c
             WHERE c.rowid IN ({}) {cursor_clause} ORDER BY c.rowid DESC LIMIT ?",
            firsts(&kind_clause)
        ))?
        .query_map(params_from_iter(binds), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Db<_>>()?;
    // The History select gives the labels and the batch size; read the heads' rows once.
    let ids: Vec<Sql> = heads
        .iter()
        .map(|(_, id, _)| Sql::Text(id.clone()))
        .collect();
    let sql = select_sql(&format!("c.id IN ({})", crate::util::marks(ids.len())), "");
    let mut by_id: HashMap<String, ChangeRow> = HashMap::new();
    for raw in raw_rows(c, &sql, ids, false)? {
        if let Ok(row) = change_row(raw) {
            by_id.insert(row.id.as_str().to_string(), row);
        }
    }
    let mut found = Vec::new();
    for (rowid, id, kind) in heads {
        let Some(head) = by_id.remove(&id) else {
            continue;
        };
        let group = head
            .batch_id
            .as_ref()
            .map_or(id, |b| b.as_str().to_string());
        let proposal = kind_of(&kind).and_then(|kind| {
            let evidence = evidence_of(c, &group).map_err(unreadable)?;
            // The change row carries no confidence: a proposal is as sure as its best evidence.
            let confidence = head.confidence.or_else(|| {
                [ConfidenceLevel::High, ConfidenceLevel::Medium]
                    .into_iter()
                    .find(|l| evidence.iter().any(|e| e.confidence == *l))
            });
            // Over transcript spans the records are the transcripts they lie in ("14 transcripts").
            let (spans, spans_total, calls) = spans_of(c, &group).map_err(unreadable)?;
            Ok(ProposalRow {
                rev: rev_of(c, &head.entity).map_err(unreadable)?,
                evidence,
                term: (kind == ProposalKind::ApplyTerm).then(|| head.entity.label.clone()),
                id: head.id,
                batch_id: head.batch_id,
                kind,
                title: head.summary,
                reason: head.reason.unwrap_or_default(),
                confidence: confidence.unwrap_or(ConfidenceLevel::Low),
                count: if spans_total > 0 {
                    calls
                } else {
                    head.batch_size
                },
                created_at: head.at,
                target: head.entity,
                // The actor and editor are not read yet (E-4 follow-up).
                actor: None,
                editor: None,
                spans,
                spans_total,
            })
        });
        found.push((rowid, proposal));
    }
    Ok((found, total))
}

/// The page's rows and the cursor of the next page, from `limit` + 1 found rows.
pub(crate) fn paged(
    found: Found,
    limit: u32,
) -> Result<(Vec<ProposalRow>, Option<Cursor>), CoreError> {
    let limit = limit as usize;
    let next = (found.len() > limit)
        .then(|| {
            found
                .get(limit - 1)
                .map(|(rowid, _)| Cursor(rowid.to_string()))
        })
        .flatten();
    let rows = found
        .into_iter()
        .take(limit)
        .map(|(_, p)| p)
        .collect::<Result<Vec<_>, _>>()?;
    Ok((rows, next))
}

impl Core {
    // @cpt-flow:cpt-noter-flow-core-evidence-proposals-read:p1
    pub(crate) fn proposals_page(
        &self,
        args: ProposalsListArgs,
    ) -> Result<Page<ProposalRow>, CoreError> {
        self.ready()?;
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-proposals
        let limit = args.page.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let cursor = args
            .page
            .cursor
            .as_ref()
            .map(|c| c.0.parse::<i64>())
            .transpose()
            .map_err(|_| invalid("cursor", ValidationRule::InvalidFormat))?;
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-proposals
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-page
        let (found, total) = self
            .store()
            .read(move |c| waiting(c, &args.kinds, cursor, limit))
            .map_err(|e| unreadable(e.message))?;
        let (rows, next_cursor) = paged(found, limit)?;
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-page
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-return
        Ok(Page {
            rows,
            next_cursor,
            total: Some(total),
        })
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-return
    }

    /// Up to `limit` newest waiting proposals and the total, for Today.
    pub(crate) fn waiting_proposals(
        &self,
        limit: u32,
    ) -> Result<(Vec<ProposalRow>, u32), CoreError> {
        let (found, total) = self
            .store()
            .read(move |c| waiting(c, &[], None, limit))
            .map_err(|e| unreadable(e.message))?;
        Ok((paged(found, limit)?.0, total))
    }

    /// Sends a newer `proposals:counts` when the waiting or needs-attention count moved. The
    /// writers of proposals and the observers of run outcomes call it after their commit.
    // @cpt-algo:cpt-noter-algo-core-evidence-proposals-activity:p1
    pub fn proposals_changed(&self) {
        let Ok((waiting, needs_attention)) = self.store().read(counts_of) else {
            return;
        };
        let mut app = self.app();
        if (app.proposals.waiting, app.proposals.needs_attention) != (waiting, needs_attention) {
            app.proposals.waiting = waiting;
            app.proposals.needs_attention = needs_attention;
            self.publish(event_names::PROPOSALS_COUNTS, &mut app.proposals);
        }
    }

    /// Reads the counts into the snapshot at start: no event, the first version stays.
    pub(crate) fn load_proposal_counts(&self) {
        if let Ok((waiting, needs_attention)) = self.store().read(counts_of) {
            let mut app = self.app();
            app.proposals.waiting = waiting;
            app.proposals.needs_attention = needs_attention;
        }
    }
}

/// Whether the proposal's target row no longer exists (a correction's segment, item or speaker
/// was deleted). Kinds without their own table are never gone.
fn target_gone(c: &Connection, entity: &EntityRef) -> Db<bool> {
    let table = match entity.kind {
        EntityKind::Segment => "segments",
        EntityKind::Speaker => "speakers",
        EntityKind::Item => "items",
        EntityKind::Call => "calls",
        EntityKind::Person => "people",
        EntityKind::Glossary => "glossary",
        _ => return Ok(false),
    };
    let found: Option<i64> = c
        .query_row(
            &format!("SELECT 1 FROM {table} WHERE id = ?"),
            params![entity.id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_none())
}

/// The conflict a stale or moved target answers with, carrying the revision now.
fn conflict(current_rev: Rev) -> CoreError {
    CoreError::new(ErrorCode::Conflict, "the target changed since the proposal")
        .with_detail(ErrorDetail::Conflict { current_rev })
}

#[derive(serde::Deserialize)]
struct Decided {
    accepted: bool,
    batch_id: Option<String>,
    change_id: String,
    /// The glossary rule Always for This Term saved with the acceptance (#1645).
    #[serde(default)]
    rule_change_id: Option<String>,
}

impl Core {
    /// `change_undo` on a decision row: an acceptance undoes the batch it applied, a rejection
    /// puts the proposal back to waiting. `None` when `id` is not a decision row.
    pub(crate) async fn reverse_decision(
        &self,
        dir: Direction,
        id: &ChangeId,
    ) -> Result<Option<UndoResult>, CoreError> {
        let key = id.as_str().to_string();
        let found = self
            .store()
            .read(move |c| {
                c.query_row(
                    "SELECT status, delta FROM changes WHERE id = ?1 AND reason = ?2",
                    params![key, DECISION_REASON],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<Vec<u8>>>(1)?)),
                )
                .optional()
            })
            .map_err(|e| unreadable(e.message))?;
        let Some((status, delta)) = found else {
            return Ok(None);
        };
        if dir == Direction::Redo {
            return Err(CoreError::new(
                ErrorCode::NotUndoable,
                "a decision is undone by deciding again",
            ));
        }
        match status.as_str() {
            "applied" => {}
            "undone" => return Err(CoreError::new(ErrorCode::AlreadyUndone, "already undone")),
            _ => return Err(CoreError::new(ErrorCode::NotUndoable, "not undoable")),
        }
        let decided: Decided = delta
            .and_then(|d| serde_json::from_slice(&d).ok())
            .ok_or_else(|| unreadable("a decision row without its proposal"))?;
        let handle = match &decided.batch_id {
            Some(batch_id) => Handle::Batch(BatchId::new(batch_id.clone())),
            None => Handle::Change(ChangeId::new(decided.change_id.clone())),
        };
        if decided.accepted {
            // The rule was logged after the batch it accepted: it is restored first.
            if let Some(rule) = decided.rule_change_id.clone() {
                self.reverse_rows(
                    Direction::Undo,
                    UndoTarget::Change {
                        change_id: ChangeId::new(rule),
                    },
                )
                .await?;
            }
            let target = match decided.batch_id {
                Some(batch_id) => UndoTarget::Batch {
                    batch_id: BatchId::new(batch_id),
                },
                None => UndoTarget::Change {
                    change_id: ChangeId::new(decided.change_id),
                },
            };
            let done = self.reverse_rows(Direction::Undo, target).await?;
            // shortcut: the decision row is marked in a later write; a crash between the two
            // leaves it applied over an undone batch (its next undo says already_undone).
            if decided.rule_change_id.is_none() {
                self.store().mark_undone(id.as_str())?;
                return Ok(Some(done));
            }
            // Always for This Term returns to the state before the decision: the proposal waits again.
            self.store()
                .requeue_proposed(handle, id.as_str(), "undone")?;
            self.proposals_changed();
            return Ok(Some(done));
        }
        let undone = self
            .store()
            .requeue_proposed(handle, id.as_str(), "rejected")?;
        self.proposals_changed();
        Ok(Some(UndoResult {
            undone,
            skipped_edited_later: 0,
            skipped_change_ids: vec![],
        }))
    }

    /// The waiting proposal `id` belongs to: what a decision acts on, and the row to answer with.
    fn pending_proposal(&self, id: &ChangeId) -> Result<(Handle, ProposalRow), CoreError> {
        let id = id.as_str().to_string();
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-load
        let found = self
            .store()
            .read(move |c| {
                let head: Option<(String, Option<String>)> = c
                    .query_row(
                        "SELECT status, batch_id FROM changes WHERE id = ?",
                        [&id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((status, batch)) = head else {
                    return Ok(Err(CoreError::new(ErrorCode::NotFound, "proposal")));
                };
                if status != "proposed" {
                    return Ok(Err(CoreError::new(
                        ErrorCode::ProposalNotApplicable,
                        "the proposal is no longer waiting",
                    )));
                }
                let first: i64 = match &batch {
                    Some(b) => c.query_row(
                        "SELECT MIN(rowid) FROM changes
                         WHERE batch_id = ? AND status = 'proposed' AND redo_of IS NULL",
                        [b],
                        |r| r.get(0),
                    )?,
                    None => c.query_row("SELECT rowid FROM changes WHERE id = ?", [&id], |r| {
                        r.get(0)
                    })?,
                };
                // The first row of the waiting list at or below the batch's first row is its own.
                let (found, _) = waiting(c, &[], Some(first + 1), 1)?;
                Ok(match found.into_iter().next() {
                    Some((rowid, Ok(row))) if rowid == first => {
                        let handle = match batch {
                            Some(b) => Handle::Batch(BatchId::new(b)),
                            None => Handle::Change(ChangeId::new(id)),
                        };
                        Ok((handle, row))
                    }
                    // A kind the contract cannot name cannot be decided.
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-valid
                    _ => Err(CoreError::new(
                        ErrorCode::ProposalNotApplicable,
                        "the proposal cannot be applied",
                    )),
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-valid
                })
            })
            .map_err(|e| unreadable(e.message))?;
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-load
        found
    }

    // @cpt-dod:cpt-noter-dod-core-evidence-proposals-decisions:p1
    // @cpt-flow:cpt-noter-flow-core-evidence-proposals-decide:p1
    pub(crate) fn decide_proposal(
        &self,
        ctx: &CommandCtx,
        args: ProposalDecideArgs,
    ) -> Result<ProposalOutcome, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-call
        self.ready()?;
        let (handle, row) = self.pending_proposal(&args.proposal_id)?;
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-call
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-apply
        self.settle_proposal(ctx, handle, row, args.decision, Some(args.rev), None)
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-apply
    }

    pub(crate) fn always_for_term(
        &self,
        ctx: &CommandCtx,
        args: AlwaysForTermArgs,
    ) -> Result<GlossaryTerm, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-always
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-call
        self.ready()?;
        let (handle, row) = self.pending_proposal(&args.proposal_id)?;
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-call
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-check
        if row.kind != ProposalKind::ApplyTerm || row.target.kind != EntityKind::Glossary {
            return Err(
                CoreError::new(ErrorCode::InvalidInput, "not a term proposal").with_detail(
                    ErrorDetail::Validation {
                        field: "proposal_id".into(),
                        rule: ValidationRule::InvalidFormat,
                    },
                ),
            );
        }
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-check
        let term_id = row.target.id.clone();
        let shown = row.rev;
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-write
        let outcome = self.settle_proposal(
            ctx,
            handle,
            row,
            ProposalDecision::Accept,
            Some(shown),
            Some(args.always),
        )?;
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-write
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-return
        let mut term = self
            .glossary()?
            .terms
            .into_iter()
            .find(|t| t.id.as_str() == term_id)
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "glossary term"))?;
        term.accepted = Some(outcome);
        Ok(term)
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-rule-return
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-always
    }

    /// Applies a decision: accepting runs the batch whole (and saves the term rule in the same
    /// transaction when `rule` is given), rejecting and dismissing move no target.
    // @cpt-algo:cpt-noter-algo-core-evidence-proposals-apply:p1
    fn settle_proposal(
        &self,
        ctx: &CommandCtx,
        handle: Handle,
        row: ProposalRow,
        decision: ProposalDecision,
        shown: Option<Rev>,
        rule: Option<bool>,
    ) -> Result<ProposalOutcome, CoreError> {
        let (status, applied) = if decision == ProposalDecision::Accept {
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-revision
            if shown.is_some_and(|s| s != row.rev) {
                return Err(conflict(row.rev));
            }
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-revision
            let target = match &handle {
                Handle::Batch(b) => UndoTarget::Batch {
                    batch_id: b.clone(),
                },
                Handle::Change(c) => UndoTarget::Change {
                    change_id: c.clone(),
                },
            };
            let item_calls = self
                .store()
                .read(move |c| crate::items::calls_of_target(c, &target))?;
            let saved = rule.map(|always| {
                (
                    always,
                    self.change_meta(
                        ctx,
                        "Saved the rule for the term".into(),
                        "proposal_always_for_term",
                    ),
                    row.target.id.clone(),
                )
            });
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-try
            let (decision_meta, decision) = decision_row(self, ctx, "Accepted", &row);
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-accept
            let reversed = self
                .store()
                .reverse_with(
                    Direction::Accept,
                    handle,
                    self.deps.clock.now().0,
                    move |tx, _| {
                        let mut decision = decision;
                        if let Some((always, meta, id)) = saved {
                            let (_, _, logged) = apply_mutation(
                                tx,
                                &Mutation {
                                    entity_type: "glossary",
                                    table: "glossary",
                                    id,
                                    base_rev: None,
                                    bump_rev: true,
                                    values: vec![("always_apply", serde_json::json!(always))],
                                },
                            )?;
                            let rule = log_change(tx, &meta, &logged)?;
                            // undoing the decision replays this row too (#1645)
                            if let Some(serde_json::Value::Object(d)) = decision.delta.as_mut() {
                                d.insert("rule_change_id".into(), rule.as_str().into());
                            }
                        }
                        // The decision is its own row, dated now: the applied rows keep the
                        // proposal's day.
                        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-commit
                        log_change(tx, &decision_meta, &decision)?;
                        // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-commit
                        Ok(())
                    },
                )
                // The writer transaction rolls back whole on any error: the proposal keeps waiting.
                // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-catch
                .map_err(|e| {
                    if e.code != ErrorCode::Conflict || e.detail.is_some() {
                        return e;
                    }
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-valid
                    // A target that is gone is not a later edit: the change cannot be applied.
                    let target = row.target.clone();
                    match self.store().read(move |c| target_gone(c, &target)) {
                        Ok(true) => CoreError::new(
                            ErrorCode::ProposalNotApplicable,
                            "the proposal's target no longer exists",
                        ),
                        _ => conflict(row.rev),
                    }
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-valid
                })?;
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-catch
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-accept
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-try
            // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-return
            if let Err(e) =
                self.publish_reversed(&reversed.touched, &reversed.agent_skills, item_calls)
            {
                // Committed: a window that missed the event catches up on its next read.
                self.log(crate::object(serde_json::json!({
                    "level": "error", "module": "proposals", "code": "publish", "message_len": e.message.len()
                })));
            }
            // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-return
            (ChangeStatus::Applied, reversed.done)
        } else {
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-try
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-reject
            // The user's decision is its own row, dated now, whatever day the proposal came on.
            let log = decision_row(self, ctx, "Rejected", &row);
            self.store().reject_proposed(handle, Some(log))?;
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-reject
            // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-try
            (ChangeStatus::Rejected, 0)
        };
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-return
        self.proposals_changed();
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-decide:p1:inst-decide-return
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-return
        Ok(ProposalOutcome {
            batch_id: row.batch_id.clone(),
            proposal: row,
            status,
            applied,
        })
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-apply:p1:inst-apply-return
    }
}
