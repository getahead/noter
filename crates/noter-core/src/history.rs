//! FEATURE cpt-noter-feature-core-history-undo (slice 1): the History read model and the
//! undo/redo commands. The replay itself is `noter_db::Store::reverse` on the single writer;
//! this module validates, assembles `ChangeRow`s and publishes what a reversal moved.

use std::collections::BTreeSet;

use noter_db::rusqlite::types::Value as Sql;
use noter_db::rusqlite::{params_from_iter, OptionalExtension};
use noter_db::{Direction, Handle};
use noter_protocol::error::ValidationRule;
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

use crate::local_time::{date_of, LocalTime, DAY_MS};
use crate::settings::{invalid, section_of};
use crate::{lock, object, Core, SaveKind};

const DEFAULT_PAGE: u32 = 100;
const MAX_PAGE: u32 = 500;

/// A `changes` row as selected for History, before its labels are looked up.
pub(crate) struct Raw {
    pub(crate) rowid: i64,
    pub(crate) id: String,
    batch_id: Option<String>,
    batch_size: u32,
    ts: i64,
    actor: String,
    job_name: Option<String>,
    client_label: Option<String>,
    runtime: Option<String>,
    model: Option<String>,
    entity_type: String,
    entity_id: String,
    field: Option<String>,
    before: Option<String>,
    after: Option<String>,
    has_delta: bool,
    summary: String,
    reason: String,
    confidence: Option<String>,
    status: String,
    undoable: bool,
    /// The record was deleted for good: its old values must not come back through History.
    gone: bool,
    redoable: bool,
    label: Option<String>,
    /// When the row was undone; NULL until an undo writes it.
    undone_at: Option<i64>,
}

fn unreadable(e: impl std::fmt::Display) -> CoreError {
    CoreError::new(ErrorCode::ChangeLogUnreadable, e.to_string())
}

impl Core {
    // @cpt-flow:cpt-noter-flow-core-history-undo-read:p1
    pub(crate) fn history_page(&self, args: HistoryListArgs) -> Result<Page<ChangeRow>, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-read-request
        self.ready()?;
        if args.from.zip(args.to).is_some_and(|(from, to)| from > to) {
            return Err(invalid("to", ValidationRule::OutOfRange));
        }
        let limit = args.page.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let cursor = args
            .page
            .cursor
            .as_ref()
            .map(|c| c.0.parse::<i64>())
            .transpose()
            .map_err(|_| invalid("cursor", ValidationRule::InvalidFormat))?;
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-read-request
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-read-select
        let (filter, mut binds) = filter_of(&args);
        if let Some(cursor) = cursor {
            binds.push(Sql::Integer(cursor));
        }
        let cursor_clause = if cursor.is_some() {
            " AND c.rowid < ?"
        } else {
            ""
        };
        binds.push(Sql::Integer(i64::from(limit) + 1));
        let sql = select_sql(
            &format!("{filter}{cursor_clause}"),
            "ORDER BY c.rowid DESC LIMIT ?",
        );
        let mut found = self
            .store()
            .read(move |c| raw_rows(c, &sql, binds, true))
            .map_err(|e| unreadable(e.message))?;
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-read-select
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-read-return
        let next_cursor = if found.len() > limit as usize {
            found.truncate(limit as usize);
            found.last().map(|r| Cursor(r.rowid.to_string()))
        } else {
            None
        };
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-read-return
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-read-assemble
        let rows = found
            .into_iter()
            .map(change_row)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Page {
            rows,
            next_cursor,
            total: None,
        })
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-read-assemble
    }

    // @cpt-flow:cpt-noter-flow-core-history-undo-reverse:p1
    // @cpt-dod:cpt-noter-dod-core-history-undo-reversal:p1
    pub(crate) async fn reverse_change(
        &self,
        dir: Direction,
        target: UndoTarget,
    ) -> Result<UndoResult, CoreError> {
        self.ready()?;
        if let UndoTarget::Change { change_id } = &target {
            if let Some(done) = self.reverse_decision(dir, change_id).await? {
                return Ok(done);
            }
        }
        self.reverse_rows(dir, target).await
    }

    /// The reversal of change rows themselves (a decision row is `reverse_decision`'s).
    pub(crate) async fn reverse_rows(
        &self,
        dir: Direction,
        target: UndoTarget,
    ) -> Result<UndoResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-request
        let noted = target.clone();
        let handle = match target {
            // A naming or term fix is several rows: its handle takes them all.
            UndoTarget::Change { change_id } => match self.action_batch(&change_id)? {
                Some(batch) => Handle::Batch(batch),
                None => Handle::Change(change_id),
            },
            UndoTarget::Batch { batch_id } => Handle::Batch(batch_id),
        };
        // @cpt-end:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-request
        // @cpt-begin:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-apply
        // Items an undone creation removes cannot be found afterwards: note their calls first.
        let item_calls = self
            .store()
            .read(move |c| crate::items::calls_of_target(c, &noted))?;
        let split_call = match &handle {
            Handle::Batch(batch) => self.store().read(|c| {
                c.query_row(
                    "SELECT s.call_id FROM changes ch LEFT JOIN segments s ON s.id = ch.entity_id
                     WHERE ch.batch_id = ?1 AND ch.reason = ?2 AND ch.entity_type = 'segment'
                     ORDER BY s.call_id IS NULL LIMIT 1",
                    (batch.as_str(), crate::speakers::SPLIT_REASON),
                    |r| r.get::<_, Option<String>>(0),
                )
                .optional()
            })?,
            Handle::Change(_) => None,
        };
        let split_call = match split_call {
            Some(Some(call)) => Some(CallId::new(call)),
            Some(None) => {
                return Err(CoreError::new(
                    ErrorCode::Conflict,
                    "the split lines were replaced",
                ))
            }
            None => None,
        };
        let index_call = split_call.clone();
        let reversed = {
            let _skill_files = lock(&self.agent_skill_files);
            let reversed = self.store().reverse_with(
                dir,
                handle,
                self.deps.clock.now().0,
                move |tx, reversed| {
                    if reversed.touched.iter().any(|(kind, _)| kind == "agent") {
                        crate::agents::validate_budget_total(tx)?;
                    }
                    if let Some(call) = split_call {
                        if reversed.skipped > 0 {
                            return Err(CoreError::new(
                                ErrorCode::Conflict,
                                "a split line was edited later",
                            ));
                        }
                        crate::chunks::reindex_split(tx, &call).map_err(crate::internal)?;
                    }
                    Ok(())
                },
            )?;
            // @cpt-end:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-apply
            // @cpt-begin:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-publish
            if let Err(e) =
                self.publish_reversed(&reversed.touched, &reversed.agent_skills, item_calls)
            {
                // The change is committed; a window that missed the event catches up on its next read.
                self.log(object(json!({
                "level": "error", "module": "history", "code": "publish", "message_len": e.message.len()
            })));
            }
            reversed
        };
        if let Some(call) = index_call {
            self.embed_split_chunks(&call).await;
        }
        // @cpt-end:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-publish
        // @cpt-begin:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-return
        Ok(UndoResult {
            undone: reversed.done,
            skipped_edited_later: reversed.skipped,
            skipped_change_ids: reversed
                .skipped_ids
                .into_iter()
                .map(ChangeId::new)
                .collect(),
        })
        // @cpt-end:cpt-noter-flow-core-history-undo-reverse:p1:inst-reverse-return
    }

    /// Whole changed entities through `entity:changed`, settings through `settings:changed`,
    /// the glossary through its live hooks, transcript files rewritten for transcript changes.
    pub(crate) fn publish_reversed(
        &self,
        touched: &[(String, String)],
        agent_skills: &BTreeSet<String>,
        mut item_calls: BTreeSet<String>,
    ) -> Result<(), CoreError> {
        let mut settings_keys = BTreeSet::new();
        let mut accounts = false;
        let mut glossary = false;
        let mut transcripts = BTreeSet::new();
        let mut speakers = BTreeSet::new();
        // Calls whose participants a naming added or removed: their row goes out again (1097).
        let mut participant_calls = BTreeSet::new();
        let mut participants_moved = false;
        let mut topics = vec![];
        for (kind, id) in touched {
            match kind.as_str() {
                "call" => {
                    self.refresh_run_privacy(lock(&self.settings).privacy.mode);
                    if let Some(call) = self.call_row(id)? {
                        self.emit_entity_changed(&EntityChanged::Call { call });
                    }
                }
                // The account metadata is not a settings section: Accounts reads its row again.
                "setting" if id == crate::accounts::ROW => accounts = true,
                "setting" => {
                    settings_keys.insert(id.clone());
                }
                "glossary" => glossary = true,
                "agent" if agent_skills.contains(id) => self.agent_skill_reversed(id)?,
                "agent" => self.publish_agents([id.as_str()])?,
                // @cpt-begin:cpt-noter-flow-core-items-today-tick:p1:inst-tick-undo
                "item" => {
                    if let Some(item) = self.item_view(id)? {
                        item_calls.insert(item.call.id.as_str().to_string());
                        self.emit_entity_changed(&EntityChanged::Item { item });
                    }
                }
                // @cpt-end:cpt-noter-flow-core-items-today-tick:p1:inst-tick-undo
                // A merge undone brings the removed person back, a naming undone removes one.
                "person" => match self.person_row(id)? {
                    Some(person) => self.emit_entity_changed(&EntityChanged::Person { person }),
                    None => self.emit_entity_changed(&EntityChanged::Removed {
                        kind: EntityKind::Person,
                        id: id.clone(),
                    }),
                },
                "topic" => topics.push(id.clone()),
                // A redo brings the row back; an undone one is gone, its naming's speaker names the call.
                "call_participant" => {
                    participants_moved = true;
                    let id = id.clone();
                    let call_id: Option<String> = self.store().read(move |c| {
                        c.query_row(
                            "SELECT call_id FROM call_participants WHERE id = ?1",
                            [id],
                            |r| r.get(0),
                        )
                        .optional()
                    })?;
                    participant_calls.extend(call_id);
                }
                "summary" => self.publish_section(id)?,
                "segment" | "speaker" => {
                    let table = if kind == "segment" {
                        "segments"
                    } else {
                        "speakers"
                    };
                    let id = id.clone();
                    let call_id: Option<String> = self.store().read(move |c| {
                        c.query_row(
                            &format!("SELECT call_id FROM {table} WHERE id = ?1"),
                            [id],
                            |r| r.get(0),
                        )
                        .optional()
                    })?;
                    if let Some(call_id) = call_id {
                        // A line moved to a speaker the undo removes: both views change.
                        if kind == "segment" {
                            transcripts.insert(call_id.clone());
                        }
                        speakers.insert(call_id);
                    }
                }
                _ => {}
            }
        }
        // A merge undone moves links back: centroids follow, then the topics go out whole.
        if !topics.is_empty() {
            self.topics_reversed(&topics)?;
        }
        if accounts {
            self.accounts.reload();
        }
        if !settings_keys.is_empty() || accounts {
            let mut settings = lock(&self.settings);
            let fresh = crate::settings::load(self.store())?;
            // Undo bumped the revision whichever row it restored.
            settings.rev = fresh.rev;
            for key in settings_keys {
                let tagged = json!({ "section": key, "value": section_of(&fresh, &key)? });
                let section = serde_json::from_value(tagged).map_err(crate::internal)?;
                self.settings_written(&mut settings, section, fresh.rev);
            }
        }
        if glossary {
            self.glossary_written()?;
        }
        self.items_files(item_calls);
        for call_id in transcripts {
            self.write_transcript_file(&CallId::new(call_id))?;
        }
        if participants_moved {
            participant_calls.extend(speakers.iter().cloned());
        }
        for call_id in participant_calls {
            if let Some(call) = self.call_row(&call_id)? {
                self.emit_entity_changed(&EntityChanged::Call { call });
            }
        }
        for call_id in speakers {
            self.write_constraints_file(&CallId::new(call_id.clone()))?;
            let views = {
                let call_id = call_id.clone();
                self.store()
                    .read(move |c| crate::library::speakers_of(c, &call_id))?
            };
            self.refresh_live_speakers(&CallId::new(&call_id), &views);
            self.emit_entity_changed(&EntityChanged::Speakers {
                call_id: CallId::new(call_id),
                speakers: views,
            });
        }
        Ok(())
    }
}

/// The entity types History lists, the ones an `EntityKind` names. The bookkeeping beside them
/// (model runs, the egress audit, jobs and their runs, a section's versions, speaker constraints)
/// is not a user-facing entity: it stays out of History even under the model filter.
pub(crate) const LISTED: &str =
    "('call', 'segment', 'speaker', 'person', 'item', 'summary', 'topic', 'agent', \
                      'source', 'glossary', 'setting', 'handoff')";

/// The History select over `filter`, then `tail` (order, limit).
pub(crate) fn select_sql(filter: &str, tail: &str) -> String {
    format!(
        "SELECT c.rowid, c.id, c.batch_id,
                CASE WHEN c.batch_id IS NULL THEN 1
                     ELSE (SELECT count(*) FROM changes b WHERE b.batch_id = c.batch_id AND b.redo_of IS NULL
                                                             AND b.entity_type IN {LISTED}) END,
                c.ts, c.actor, c.entity_type, c.entity_id, c.field, c.before, c.after, c.delta IS NOT NULL,
                c.summary, c.reason, c.confidence, c.status, c.undoable,
                (EXISTS (SELECT 1 FROM changes d WHERE d.entity_type = c.entity_type AND d.entity_id = c.entity_id
                            AND d.rowid > c.rowid AND d.undoable = 0 AND d.field IS NULL AND d.delta IS NULL)
                 OR (c.entity_type = 'segment' AND NOT EXISTS (SELECT 1 FROM segments s WHERE s.id = c.entity_id))
                 OR (c.entity_type = 'speaker' AND NOT EXISTS (SELECT 1 FROM speakers s WHERE s.id = c.entity_id)))
                , j.kind, lr.runtime_choice, lr.model,
                CASE c.entity_type
                    WHEN 'call' THEN cl.title
                    WHEN 'glossary' THEN g.term
                    WHEN 'item' THEN (SELECT text FROM items WHERE id = c.entity_id)
                    WHEN 'topic' THEN (SELECT name FROM topics WHERE id = c.entity_id)
                    WHEN 'person' THEN (SELECT display_name FROM people WHERE id = c.entity_id)
                    WHEN 'speaker' THEN (SELECT label FROM speakers WHERE id = c.entity_id)
                    WHEN 'summary' THEN (SELECT CASE kind WHEN 'summary' THEN 'Summary' WHEN 'decisions' THEN 'Decisions'
                                           WHEN 'action_items' THEN 'Action items' WHEN 'open_questions' THEN 'Open questions'
                                           WHEN 'per_participant' THEN 'Per participant' WHEN 'role_reviews' THEN 'Role reviews'
                                           WHEN 'risks' THEN 'Risks' ELSE 'Extras' END
                                         FROM summaries WHERE id = c.entity_id)
                END, eg.client_label, c.undone_at
         FROM changes c
         LEFT JOIN jobs j ON c.actor = 'job:' || j.id
         LEFT JOIN llm_runs lr ON c.actor = 'llm_run:' || lr.id
         LEFT JOIN external_mcp_grants eg ON c.actor = 'external:' || eg.id
         LEFT JOIN calls cl ON c.entity_type = 'call' AND c.entity_id = cl.id
         LEFT JOIN glossary g ON c.entity_type = 'glossary' AND c.entity_id = g.id
         WHERE {filter} {tail}"
    )
}

pub(crate) fn raw_rows(
    c: &noter_db::rusqlite::Connection,
    sql: &str,
    binds: Vec<Sql>,
    compute_redoable: bool,
) -> noter_db::rusqlite::Result<Vec<Raw>> {
    let mut stmt = c.prepare(sql)?;
    let rows = stmt
        .query_map(params_from_iter(binds), |r| {
            let id: String = r.get(1)?;
            let status: String = r.get(15)?;
            let entity_type: String = r.get(6)?;
            let entity_id: String = r.get(7)?;
            let gone: bool = r.get(17)?;
            let label: Option<String> = r.get(21)?;
            Ok(Raw {
                rowid: r.get(0)?,
                batch_id: r.get(2)?,
                batch_size: r.get(3)?,
                ts: r.get(4)?,
                actor: r.get(5)?,
                job_name: r.get(18)?,
                client_label: r.get(22)?,
                runtime: r.get(19)?,
                model: r.get(20)?,
                field: r.get(8)?,
                before: r.get(9)?,
                after: r.get(10)?,
                has_delta: r.get(11)?,
                summary: r.get(12)?,
                reason: r.get(13)?,
                confidence: r.get(14)?,
                undoable: r.get(16)?,
                // A decision is undone by deciding again, never redone.
                redoable: compute_redoable
                    && status == "undone"
                    && r.get::<_, String>(13)? != crate::proposals::DECISION_REASON
                    && noter_db::redoable(c, &id),
                label: label
                    .or_else(|| (entity_type == "call" && gone).then(|| "Deleted call".into())),
                undone_at: r.get(23)?,
                id,
                status,
                entity_type,
                entity_id,
                gone,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The WHERE clause and its binds for a target, actor, job and period.
pub(crate) fn filter_of(args: &HistoryListArgs) -> (String, Vec<Sql>) {
    let mut clauses = vec![format!("c.entity_type IN {LISTED}")];
    let mut binds: Vec<Sql> = Vec::new();
    let text = |s: &str| Sql::Text(s.to_string());
    match &args.target {
        HistoryTarget::All => {}
        HistoryTarget::Call { call_id } => {
            clauses.push(
                "((c.entity_type = 'call' AND c.entity_id = ?)
                  OR (c.entity_type = 'segment' AND c.entity_id IN (SELECT id FROM segments WHERE call_id = ?))
                  OR (c.entity_type = 'speaker' AND c.entity_id IN (SELECT id FROM speakers WHERE call_id = ?))
                  OR (c.entity_type = 'item' AND c.entity_id IN (SELECT id FROM items WHERE call_id = ?))
                  OR (c.entity_type = 'summary' AND c.entity_id IN (SELECT id FROM summaries WHERE call_id = ?)))"
                    .into(),
            );
            binds.extend(std::iter::repeat_with(|| text(call_id.as_str())).take(5));
        }
        HistoryTarget::Item { item_id } => {
            clauses.push("(c.entity_type = 'item' AND c.entity_id = ?)".into());
            binds.push(text(item_id.as_str()));
        }
        // A naming is logged on its speaker: the person lists the speakers linked to it now (issue 1092).
        HistoryTarget::Person { person_id } => {
            clauses.push(
                "((c.entity_type = 'person' AND c.entity_id = ?)
                  OR (c.entity_type = 'speaker' AND c.entity_id IN (SELECT id FROM speakers WHERE person_id = ?)))"
                    .into(),
            );
            binds.extend(std::iter::repeat_with(|| text(person_id.as_str())).take(2));
        }
    }
    match args.actor {
        ActorFilter::All => {}
        ActorFilter::You => clauses.push("c.actor = 'you'".into()),
        ActorFilter::Jobs => clauses.push("c.actor LIKE 'job:%'".into()),
        ActorFilter::Models => clauses.push("c.actor LIKE 'llm_run:%'".into()),
    }
    if let Some(job) = &args.job_id {
        clauses.push("c.actor = ?".into());
        binds.push(Sql::Text(format!("job:{job}")));
    }
    if let Some(batch) = &args.batch_id {
        clauses.push("c.batch_id = ?".into());
        binds.push(Sql::Text(batch.as_str().to_string()));
    }
    // A decision is the row logged when a proposal was accepted, rejected or dismissed: read from
    // the change record, never from the summary.
    if args.proposal_decisions {
        clauses.push(format!(
            "c.reason = '{}'",
            crate::proposals::DECISION_REASON
        ));
    }
    if let Some(from) = args.from {
        clauses.push("c.ts >= ?".into());
        binds.push(Sql::Integer(from.0));
    }
    if let Some(to) = args.to {
        clauses.push("c.ts <= ?".into());
        binds.push(Sql::Integer(to.0));
    }
    (clauses.join(" AND "), binds)
}

/// The `changes.entity_type` of an entity kind.
pub(crate) fn entity_column(kind: EntityKind) -> &'static str {
    match kind {
        EntityKind::Call => "call",
        EntityKind::Segment => "segment",
        EntityKind::Speaker => "speaker",
        EntityKind::Person => "person",
        EntityKind::Item => "item",
        EntityKind::Summary => "summary",
        EntityKind::Topic => "topic",
        EntityKind::Agent => "agent",
        EntityKind::Source => "source",
        EntityKind::Glossary => "glossary",
        EntityKind::Setting => "setting",
        EntityKind::Handoff => "handoff",
    }
}

pub(crate) fn change_row(r: Raw) -> Result<ChangeRow, CoreError> {
    let actor = match r.actor.split_once(':') {
        None if r.actor == "you" => Actor::You,
        Some(("job", id)) => Actor::Job {
            job_id: JobId::new(id),
            name: r
                .job_name
                .and_then(|kind| noter_jobs::name_for_id(&format!("job_{kind}")))
                .unwrap_or_else(|| id.to_string()),
        },
        Some(("llm_run", id)) => Actor::Model {
            llm_run_id: LlmRunId::new(id),
            runtime: r
                .runtime
                .as_deref()
                .and_then(runtime_choice)
                .unwrap_or(RuntimeChoice::Local),
            model: r.model.unwrap_or_else(|| id.to_string()),
        },
        Some(("external", id)) => Actor::External {
            grant_id: ExternalGrantId::new(id),
            client_label: r
                .client_label
                .ok_or_else(|| unreadable("missing external actor label"))?,
        },
        _ => return Err(unreadable(format!("unknown actor {:?}", r.actor))),
    };
    let kind = match r.entity_type.as_str() {
        "call" => EntityKind::Call,
        "segment" => EntityKind::Segment,
        "speaker" => EntityKind::Speaker,
        "person" => EntityKind::Person,
        "item" => EntityKind::Item,
        "summary" => EntityKind::Summary,
        "topic" => EntityKind::Topic,
        "agent" | "council_mode" => EntityKind::Agent,
        "source" => EntityKind::Source,
        "glossary" => EntityKind::Glossary,
        "setting" => EntityKind::Setting,
        "handoff" => EntityKind::Handoff,
        other => return Err(unreadable(format!("unknown entity type {other:?}"))),
    };
    let status = match r.status.as_str() {
        "applied" => ChangeStatus::Applied,
        "proposed" => ChangeStatus::Proposed,
        "rejected" => ChangeStatus::Rejected,
        "undone" => ChangeStatus::Undone,
        other => return Err(unreadable(format!("unknown status {other:?}"))),
    };
    let confidence = match r.confidence.as_deref() {
        Some("high") => Some(ConfidenceLevel::High),
        Some("medium") => Some(ConfidenceLevel::Medium),
        Some("low") => Some(ConfidenceLevel::Low),
        _ => None,
    };
    // Inline diffs are for text fields: a JSON section, a several-column change or a deleted
    // record carries none. A text field whose delta also moves a derived column (a segment
    // correction's keyword shadow) keeps its diff.
    let several = r.has_delta && r.field.is_none();
    let text = !(r.gone || several || kind == EntityKind::Setting);
    let replayable = noter_db::replayable(&r.entity_type, r.field.as_deref());
    Ok(ChangeRow {
        id: ChangeId::new(r.id),
        batch_id: r.batch_id.map(BatchId::new),
        batch_size: r.batch_size,
        at: TimestampMs(r.ts),
        actor,
        entity: EntityRef {
            kind,
            label: r.label.unwrap_or_else(|| r.entity_id.clone()),
            id: r.entity_id,
        },
        field: r.field,
        before: r.before.filter(|_| text),
        after: r.after.filter(|_| text),
        summary: r.summary,
        reason: Some(r.reason).filter(|s| !s.is_empty()),
        // shortcut: evidence views need the evidence table of 2.17/2.18; the row keeps the ids.
        evidence: Vec::new(),
        confidence,
        status,
        undoable: r.undoable && replayable && status == ChangeStatus::Applied,
        redoable: r.redoable,
        // The contract sends it only while the row is undone. No write moves an undone row back
        // today (a redo appends a new row), so this guards a future one.
        undone_at: r
            .undone_at
            .filter(|_| status == ChangeStatus::Undone)
            .map(TimestampMs),
    })
}

fn runtime_choice(value: &str) -> Option<RuntimeChoice> {
    Some(match value {
        "claude_api_key" => RuntimeChoice::ClaudeApiKey,
        "claude_account" => RuntimeChoice::ClaudeAccount,
        "codex_api_key" => RuntimeChoice::CodexApiKey,
        "chatgpt_account" => RuntimeChoice::ChatgptAccount,
        "local" => RuntimeChoice::Local,
        _ => return None,
    })
}

/// What an export scope selects: a target and a closed period in ms.
struct Selection {
    target: HistoryTarget,
    from: Option<i64>,
    to: Option<i64>,
    /// The part of the suggested file name that says which scope.
    name: String,
}

impl Core {
    // @cpt-dod:cpt-noter-dod-core-history-undo-history:p1
    pub(crate) async fn export_history(
        &self,
        args: HistoryExportArgs,
    ) -> Result<ExportResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-export-request
        self.ready()?;
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-export-request
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-export-panel
        let selection = self.selection_of(&args.scope)?;
        let (ext, kind) = match args.format {
            LogFormat::Markdown => ("md", SaveKind::Markdown),
            LogFormat::Json => ("json", SaveKind::Json),
        };
        let name = format!("noter-history-{}.{ext}", selection.name);
        let panel = self.deps.native_ops.save_panel(&name, kind).await;
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-export-panel
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-export-cancel
        let Some(path) = panel else {
            return Err(CoreError::new(ErrorCode::Cancelled, "export cancelled"));
        };
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-export-cancel
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-export-write
        let list = HistoryListArgs {
            target: selection.target,
            actor: ActorFilter::All,
            job_id: None,
            batch_id: None,
            proposal_decisions: false,
            from: selection.from.map(TimestampMs),
            to: selection.to.map(TimestampMs),
            page: PageRequest {
                cursor: None,
                limit: None,
            },
        };
        let tmp = path.with_extension("noter-tmp");
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .map_err(export_write_error)?;
        let result: Result<(), CoreError> = async {
            use tokio::io::AsyncWriteExt;
            let mut cursor = None;
            let mut first = true;
            loop {
                let (mut filter, mut binds) = filter_of(&list);
                if let Some(rowid) = cursor {
                    filter.push_str(" AND c.rowid > ?");
                    binds.push(Sql::Integer(rowid));
                }
                binds.push(Sql::Integer(501));
                let sql = select_sql(&filter, "ORDER BY c.rowid ASC LIMIT ?");
                let mut raw = self
                    .store()
                    .read(move |c| raw_rows(c, &sql, binds, args.format == LogFormat::Json))
                    .map_err(|e| unreadable(e.message))?;
                let more = raw.len() > 500;
                if more {
                    raw.truncate(500);
                }
                cursor = raw.last().map(|row| row.rowid);
                let rows = raw
                    .into_iter()
                    .map(change_row)
                    .collect::<Result<Vec<_>, _>>()?;
                if rows.is_empty() {
                    break;
                }
                let mut text = String::new();
                match args.format {
                    LogFormat::Json => {
                        if first {
                            text.push_str("[\n");
                        }
                        for row in rows {
                            if !first {
                                text.push_str(",\n");
                            }
                            let mut value = serde_json::to_value(&row).map_err(crate::internal)?;
                            value["at_iso"] = self.local_time().iso(row.at.0).into();
                            let pretty =
                                serde_json::to_string_pretty(&value).map_err(crate::internal)?;
                            text.push_str("  ");
                            text.push_str(&pretty.replace('\n', "\n  "));
                            first = false;
                        }
                        if !more {
                            text.push_str("\n]");
                        }
                    }
                    LogFormat::Markdown => {
                        let page = markdown_of(&selection.name, &rows, self.local_time());
                        if first {
                            text.push_str(&page);
                            first = false;
                        } else if let Some(body) =
                            page.strip_prefix(&format!("# Noter history: {}\n\n", selection.name))
                        {
                            text.push_str(body);
                        }
                    }
                }
                file.write_all(text.as_bytes())
                    .await
                    .map_err(export_write_error)?;
                if !more {
                    break;
                }
            }
            if first {
                let empty = match args.format {
                    LogFormat::Json => "[]".to_owned(),
                    LogFormat::Markdown => format!("# Noter history: {}\n\n", selection.name),
                };
                file.write_all(empty.as_bytes())
                    .await
                    .map_err(export_write_error)?;
            }
            file.flush().await.map_err(export_write_error)
        }
        .await;
        drop(file);
        if let Err(error) = result {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(error);
        }
        if let Err(error) = tokio::fs::rename(&tmp, &path).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(export_write_error(error));
        }
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-export-write
        // @cpt-begin:cpt-noter-flow-core-history-undo-read:p1:inst-export-result
        Ok(ExportResult {
            path: path.display().to_string(),
            files: 1,
        })
        // @cpt-end:cpt-noter-flow-core-history-undo-read:p1:inst-export-result
    }

    /// Resolve each civil boundary independently, including across offset changes.
    fn selection_of(&self, scope: &LogScope) -> Result<Selection, CoreError> {
        let local = self.local_time();
        let today = local.day(self.deps.clock.now().0);
        let period = |first: i64, last: i64, name: String| Selection {
            target: HistoryTarget::All,
            from: Some(local.start(first)),
            to: Some(local.start(last + 1) - 1),
            name,
        };
        Ok(match scope {
            LogScope::Call { call_id } => {
                let id = call_id.as_str().to_string();
                let known = self
                    .store()
                    .read(move |c| {
                        c.query_row("SELECT 1 FROM calls WHERE id = ?1", [id], |_| Ok(()))
                            .optional()
                    })?
                    .is_some();
                if !known {
                    return Err(CoreError::new(ErrorCode::NotFound, "no such call"));
                }
                Selection {
                    target: HistoryTarget::Call {
                        call_id: call_id.clone(),
                    },
                    from: None,
                    to: None,
                    name: format!("call-{call_id}"),
                }
            }
            LogScope::Today => period(today, today, date_of(today * DAY_MS)),
            LogScope::Last7Days => period(today - 6, today, "last-7-days".into()),
            LogScope::Last30Days => period(today - 29, today, "last-30-days".into()),
            LogScope::Period { from, to } => {
                let day = |d: &LocalDate, field| {
                    crate::library::day_number(d)
                        .ok_or_else(|| invalid(field, ValidationRule::InvalidFormat))
                };
                let (a, b) = (day(from, "scope.from")?, day(to, "scope.to")?);
                if a > b {
                    return Err(invalid("scope.to", ValidationRule::OutOfRange));
                }
                period(a, b, format!("{}-to-{}", from.0, to.0))
            }
        })
    }
}

/// One plain-language line per change, oldest first.
fn markdown_of(scope: &str, rows: &[ChangeRow], local: LocalTime) -> String {
    let mut out = format!("# Noter history: {scope}\n\n");
    for r in rows {
        let who = match &r.actor {
            Actor::You => "You".to_string(),
            Actor::Job { name, .. } => format!("Job {name}"),
            Actor::Model { model, .. } => format!("Model {model}"),
            Actor::External { client_label, .. } => client_label.clone(),
        };
        out.push_str(&format!(
            "- {} · {who} · {}: {}",
            local.date_time(r.at.0),
            r.summary,
            r.entity.label
        ));
        if let (Some(before), Some(after)) = (&r.before, &r.after) {
            out.push_str(&format!(" (“{before}” → “{after}”)"));
        }
        if r.status == ChangeStatus::Undone {
            out.push_str(" [undone]");
        }
        out.push('\n');
    }
    out
}

fn export_write_error(error: std::io::Error) -> CoreError {
    CoreError::new(
        ErrorCode::Internal,
        format!("cannot write the export: {error}"),
    )
}
