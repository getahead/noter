//! FEATURE cpt-noter-feature-core-evidence-proposals (E-1): the waiting-proposals read model
//! (`proposals_list`) and the global `proposals:counts`. A proposal is a `changes` row with status
//! `proposed` (a batch is one proposal); the rows are written by the jobs that propose.

use std::collections::HashMap;

use noter_db::rusqlite::types::Value as Sql;
use noter_db::rusqlite::{params, params_from_iter, Connection};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::event_names;
use noter_protocol::model::*;
use noter_protocol::*;

use crate::app::WholeState;
use crate::history::{change_row, raw_rows, select_sql, LISTED};
use crate::settings::invalid;
use crate::Core;

type Db<T> = noter_db::rusqlite::Result<T>;

const DEFAULT_PAGE: u32 = 100;
const MAX_PAGE: u32 = 500;

impl WholeState for ProposalCounts {
    fn version(&mut self) -> &mut StateVersion {
        &mut self.version
    }
}

fn unreadable(e: impl std::fmt::Display) -> CoreError {
    CoreError::new(ErrorCode::ChangeLogUnreadable, e.to_string())
}

/// The kinds `ProposalKind` names. A row staged with another kind (noter-mcp's `correction`, which
/// has no variant until the contract adds one) is neither listed nor counted, so one such row
/// cannot fail the list or Today.
const KNOWN_KINDS: &str =
    "('close_item', 'apply_term', 'relink_reference', 'name_speaker', 'merge_topics', 'merge_people')";

/// One proposal is the oldest proposed row of its batch (a row with no batch is its own).
/// `kinds` is the optional `AND proposal_kind IN (…)`.
fn firsts(kinds: &str) -> String {
    format!(
        "SELECT MIN(rowid) FROM changes
         WHERE status = 'proposed' AND proposal_kind IN {KNOWN_KINDS} AND entity_type IN {LISTED} {kinds}
         GROUP BY COALESCE(batch_id, id)"
    )
}

/// The waiting proposals count and the failed runs no later success has cleared.
fn counts_of(c: &Connection) -> Db<(u32, u32)> {
    let waiting = c.query_row(&format!("SELECT count(*) FROM ({})", firsts("")), [], |r| {
        r.get(0)
    })?;
    // One warning per job and subject, cleared by a later successful run of the same.
    let attention = c.query_row(
        "SELECT count(*) FROM (
           SELECT 1 FROM job_runs r
           WHERE r.status = 'failed'
             AND NOT EXISTS (SELECT 1 FROM job_runs s
                             WHERE s.job_id = r.job_id AND s.subject IS r.subject
                               AND s.status = 'succeeded' AND s.started_at >= r.started_at)
           GROUP BY r.job_id, r.subject)",
        [],
        |r| r.get(0),
    )?;
    Ok((waiting, attention))
}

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
    let mut stmt = c.prepare(
        "SELECT e.id, e.source, e.ref, e.summary, e.confidence, e.dated_at, e.collected_at, e.closed_item
         FROM evidence e
         WHERE e.id IN (SELECT j.value FROM changes p, json_each(p.evidence_ids) j
                        WHERE p.status = 'proposed' AND COALESCE(p.batch_id, p.id) = ?)
         ORDER BY e.dated_at, e.id",
    )?;
    let rows = stmt.query_map(params![group], |r| {
        let source: String = r.get(1)?;
        let reference: String = r.get(2)?;
        let confidence: String = r.get(4)?;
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
            // shortcut: a call span is not stored on the evidence row yet; E-2 writes it with the
            // first evidence from a later call and fills this in.
            span: None,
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
    })?;
    rows.collect()
}

type Found = Vec<(i64, Result<ProposalRow, CoreError>)>;

/// The first `limit` proposals after `cursor` (plus one more, to tell whether a page follows)
/// and the total for the kind filter.
fn waiting(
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
                count: head.batch_size,
                created_at: head.at,
                target: head.entity,
                // The actor, editor and span preview are filled by the decide flow (E-4).
                actor: None,
                editor: None,
                spans: vec![],
                spans_total: 0,
            })
        });
        found.push((rowid, proposal));
    }
    Ok((found, total))
}

/// The page's rows and the cursor of the next page, from `limit` + 1 found rows.
fn paged(found: Found, limit: u32) -> Result<(Vec<ProposalRow>, Option<Cursor>), CoreError> {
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
        let limit = args.page.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let cursor = args
            .page
            .cursor
            .as_ref()
            .map(|c| c.0.parse::<i64>())
            .transpose()
            .map_err(|_| invalid("cursor", ValidationRule::InvalidFormat))?;
        let (found, total) = self
            .store()
            .read(move |c| waiting(c, &args.kinds, cursor, limit))
            .map_err(|e| unreadable(e.message))?;
        let (rows, next_cursor) = paged(found, limit)?;
        Ok(Page {
            rows,
            next_cursor,
            total: Some(total),
        })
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
