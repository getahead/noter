//! The one write path: a mutation and its `changes` row commit in one transaction.

use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::NativeSurface;
use noter_protocol::model::Actor;
use noter_protocol::{BatchId, ChangeId, CoreError, ErrorCode, ErrorDetail, EvidenceId, Rev};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{
    params, params_from_iter, Connection, OptionalExtension, Transaction, TransactionBehavior,
};
use serde_json::{Map, Value};

use crate::{internal, now_ms, Store};

/// The wanted state of one row: `values` are the columns to set. `id` and `rev` are the store's.
#[derive(Debug, Clone, PartialEq)]
pub struct Mutation {
    /// Written to `changes.entity_type` (`item`, `call`, …).
    pub entity_type: &'static str,
    pub table: &'static str,
    pub id: String,
    /// The `rev` the caller last saw, for user-editable records; `None` skips the check.
    pub base_rev: Option<Rev>,
    /// Whether the write moves the row's `rev`; `false` leaves it alone (or the table has none).
    pub bump_rev: bool,
    pub values: Vec<(&'static str, Value)>,
}

/// Who wrote, and why: the change row's metadata, shared by every row of a batch.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangeMeta {
    pub actor: Actor,
    pub summary: String,
    pub reason: String,
    pub evidence_ids: Vec<EvidenceId>,
    pub batch_id: Option<BatchId>,
    pub undoable: bool,
    /// The native surface (menu, menu bar, hotkey, notification) that sent the command, if any.
    pub surface: Option<NativeSurface>,
}

/// A committed write: the stored row, its new `rev` and its change row.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    pub entity_type: &'static str,
    pub id: String,
    /// The stored row, column by column.
    pub record: Value,
    pub rev: Rev,
    pub change_id: ChangeId,
    pub batch_id: Option<BatchId>,
}

struct Committed {
    record: Value,
    rev: Rev,
    change_id: ChangeId,
}

impl Store {
    /// Write one row with its change row.
    // @cpt-dod:cpt-noter-dod-core-storage-change-log:p1
    pub fn write(&self, mutation: Mutation, meta: ChangeMeta) -> Result<Written, CoreError> {
        let mut written = self.commit(vec![mutation], meta, |_| Ok(()))?;
        Ok(written.remove(0))
    }

    /// Write several rows in one transaction, every change row under one batch id
    /// (the caller's, or a new `bat_` id). One stale row fails them all.
    pub fn write_batch(
        &self,
        mutations: Vec<Mutation>,
        meta: ChangeMeta,
    ) -> Result<Vec<Written>, CoreError> {
        self.write_batch_checked(mutations, meta, |_| Ok(()))
    }

    /// Validate mutable prerequisites on the writer before applying any row in the batch.
    pub fn write_batch_checked(
        &self,
        mutations: Vec<Mutation>,
        mut meta: ChangeMeta,
        check: impl FnOnce(&Transaction<'_>) -> Result<(), CoreError> + Send + 'static,
    ) -> Result<Vec<Written>, CoreError> {
        meta.batch_id
            .get_or_insert_with(|| BatchId::new(format!("bat_{}", ulid::Ulid::generate())));
        self.commit(mutations, meta, check)
    }

    // @cpt-flow:cpt-noter-flow-core-storage-write:p1
    fn commit(
        &self,
        mutations: Vec<Mutation>,
        meta: ChangeMeta,
        check: impl FnOnce(&Transaction<'_>) -> Result<(), CoreError> + Send + 'static,
    ) -> Result<Vec<Written>, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-submit
        let targets: Vec<(&'static str, String)> = mutations
            .iter()
            .map(|m| (m.entity_type, m.id.clone()))
            .collect();
        let batch_id = meta.batch_id.clone();
        // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-submit
        // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-run-change-tx
        let result = self.on_writer(move |conn| change_tx(conn, &mutations, &meta, check));
        // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-run-change-tx
        let committed = match result {
            // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-if-conflict
            Err(e) if e.code == ErrorCode::Conflict => {
                // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-return-conflict
                return Err(e);
                // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-return-conflict
            }
            // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-if-conflict
            other => other?,
        };
        // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-after-commit
        let written = committed
            .into_iter()
            .zip(targets)
            .map(|(c, (entity_type, id))| Written {
                entity_type,
                id,
                record: c.record,
                rev: c.rev,
                change_id: c.change_id,
                batch_id: batch_id.clone(),
            })
            .collect();
        // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-after-commit
        // @cpt-begin:cpt-noter-flow-core-storage-write:p1:inst-return-written
        Ok(written)
        // @cpt-end:cpt-noter-flow-core-storage-write:p1:inst-return-written
    }
}

// @cpt-algo:cpt-noter-algo-core-storage-change-tx:p1
fn change_tx(
    conn: &mut rusqlite::Connection,
    mutations: &[Mutation],
    meta: &ChangeMeta,
    check: impl FnOnce(&Transaction<'_>) -> Result<(), CoreError>,
) -> Result<Vec<Committed>, CoreError> {
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-begin
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(internal)?;
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-begin
    check(&tx)?;
    let mut out = Vec::with_capacity(mutations.len());
    for m in mutations {
        let (after, rev, change) = apply_mutation(&tx, m)?;
        // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-insert-change
        let change_id = insert_change(&tx, meta, &change, None)?;
        // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-insert-change
        out.push(Committed {
            record: after,
            rev,
            change_id,
        });
    }
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-commit
    tx.commit().map_err(internal)?;
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-commit
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-return-tx
    Ok(out)
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-return-tx
}

/// Apply a row mutation inside an existing logged write. Return its change for `write_with`.
pub fn apply_mutation(
    tx: &Transaction<'_>,
    m: &Mutation,
) -> Result<(Value, Rev, Logged), CoreError> {
    check(m.table, &m.values)?;
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-select-current
    let before = select_row(tx, m).map_err(internal)?;
    let stored_rev = before.as_ref().and_then(rev_of);
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-select-current
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-if-stale
    if m.base_rev.is_some_and(|base| Some(base) != stored_rev) {
        // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-return-stale
        let current_rev = stored_rev.unwrap_or(Rev(0));
        return Err(CoreError::new(
            ErrorCode::Conflict,
            format!("{} {} changed since its rev", m.entity_type, m.id),
        )
        .with_detail(ErrorDetail::Conflict { current_rev }));
        // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-return-stale
    }
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-if-stale
    // @cpt-begin:cpt-noter-algo-core-storage-change-tx:p1:inst-write-row
    let new_rev = m.bump_rev.then(|| Rev(stored_rev.map_or(1, |r| r.0 + 1)));
    write_row(tx, m, new_rev, before.is_some()).map_err(|e| write_error(m, e))?;
    let after = select_row(tx, m).map_err(internal)?.unwrap_or(Value::Null);
    let rev = rev_of(&after).unwrap_or(Rev(0));
    // @cpt-end:cpt-noter-algo-core-storage-change-tx:p1:inst-write-row
    let (field, old, new, delta) = what_changed(m, before.as_ref(), &after);
    let change = Logged {
        entity_type: m.entity_type,
        entity_id: m.id.clone(),
        field: field.map(String::from),
        before: old,
        after: new,
        delta,
    };
    Ok((after, rev, change))
}

/// What a custom write changed, for its change row (DESIGN-core 3.7, table `changes`): one
/// changed value is `field`, `before` and `after` as text; several are a `delta` of
/// `{"name": [before, after]}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Logged {
    pub entity_type: &'static str,
    pub entity_id: String,
    pub field: Option<String>,
    pub before: Option<String>,
    pub after: Option<String>,
    pub delta: Option<Value>,
}

/// A committed custom write: what the closure returned and its change rows.
#[derive(Debug, Clone, PartialEq)]
pub struct Custom<T> {
    pub value: T,
    pub change_ids: Vec<ChangeId>,
    pub batch_id: Option<BatchId>,
}

/// One row of capture data (a segment, a live speaker, a gap or a mark), stored as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Insert {
    pub table: &'static str,
    /// Every column, `id` included: capture assigns its own ids.
    pub values: Vec<(&'static str, Value)>,
}

impl Store {
    /// A write the `Mutation` shape does not fit (key/value rows, deletes): `f` runs in one
    /// immediate transaction on the writer and reports what it changed; its change rows commit
    /// in the same transaction, and a write that reports nothing is refused. Several changes
    /// share a batch id (the caller's, or a new `bat_` id).
    // @cpt-algo:cpt-noter-algo-core-storage-custom-write:p1
    pub fn write_with<T: Send + 'static>(
        &self,
        meta: ChangeMeta,
        f: impl FnOnce(&Transaction<'_>) -> Result<(T, Vec<Logged>), CoreError> + Send + 'static,
    ) -> Result<Custom<T>, CoreError> {
        self.write_with_meta(meta, move |tx, _| f(tx))
    }

    /// Like `write_with`, with the change metadata available to the writer transaction.
    pub fn write_with_meta<T: Send + 'static>(
        &self,
        meta: ChangeMeta,
        f: impl FnOnce(&Transaction<'_>, &mut ChangeMeta) -> Result<(T, Vec<Logged>), CoreError>
            + Send
            + 'static,
    ) -> Result<Custom<T>, CoreError> {
        self.write_logged(meta, None, f)
    }

    /// `write_with` for work that only proposes (`cpt-noter-algo-core-mcp-stage-write`): `f`
    /// rechecks and changes nothing the user has decided on, and each change row it reports
    /// commits as `proposed` with `proposal_kind`, for the owning feature to apply or reject.
    pub fn write_proposed<T: Send + 'static>(
        &self,
        meta: ChangeMeta,
        proposal_kind: &'static str,
        f: impl FnOnce(&Transaction<'_>) -> Result<(T, Vec<Logged>), CoreError> + Send + 'static,
    ) -> Result<Custom<T>, CoreError> {
        self.write_logged(meta, Some(proposal_kind), move |tx, _| f(tx))
    }

    fn write_logged<T: Send + 'static>(
        &self,
        meta: ChangeMeta,
        proposal: Option<&'static str>,
        f: impl FnOnce(&Transaction<'_>, &mut ChangeMeta) -> Result<(T, Vec<Logged>), CoreError>
            + Send
            + 'static,
    ) -> Result<Custom<T>, CoreError> {
        self.on_writer(move |conn| Self::commit_logged(conn, meta, proposal, f))
    }

    /// Commit a logged write from within an already-authorized writer job. The job
    /// can coordinate in-memory effects with this write before the next job runs.
    pub fn write_with_on_connection<T>(
        conn: &mut Connection,
        meta: ChangeMeta,
        f: impl FnOnce(&Transaction<'_>) -> Result<(T, Vec<Logged>), CoreError>,
    ) -> Result<Custom<T>, CoreError> {
        Self::commit_logged(conn, meta, None, |tx, _| f(tx))
    }

    fn commit_logged<T>(
        conn: &mut Connection,
        mut meta: ChangeMeta,
        proposal: Option<&'static str>,
        f: impl FnOnce(&Transaction<'_>, &mut ChangeMeta) -> Result<(T, Vec<Logged>), CoreError>,
    ) -> Result<Custom<T>, CoreError> {
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-begin
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(internal)?;
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-begin
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-run-write
        let (value, logged) = f(&tx, &mut meta)?;
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-run-write
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-if-unlogged
        if logged.is_empty() {
            // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-return-unlogged
            return Err(internal("a write must log what it changed"));
            // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-return-unlogged
        }
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-if-unlogged
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-batch-id
        if logged.len() > 1 {
            meta.batch_id
                .get_or_insert_with(|| BatchId::new(format!("bat_{}", ulid::Ulid::generate())));
        }
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-batch-id
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-insert-changes
        let change_ids = logged
            .iter()
            .map(|change| insert_change(&tx, &meta, change, proposal))
            .collect::<Result<Vec<_>, _>>()?;
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-insert-changes
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-commit
        tx.commit().map_err(internal)?;
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-commit
        // @cpt-begin:cpt-noter-algo-core-storage-custom-write:p1:inst-return-custom
        Ok(Custom {
            value,
            change_ids,
            batch_id: meta.batch_id,
        })
        // @cpt-end:cpt-noter-algo-core-storage-custom-write:p1:inst-return-custom
    }

    /// Insert capture data in one transaction without change rows (Backend Teamlead M1-D1, M1-D5:
    /// the engine is not a user, a job or a model). One bad row fails them all.
    // @cpt-algo:cpt-noter-algo-core-storage-insert-batch:p1
    // @cpt-dod:cpt-noter-dod-core-storage-capture-writes:p1
    pub fn insert_batch(&self, rows: Vec<Insert>) -> Result<(), CoreError> {
        self.on_writer(move |conn| {
            // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-begin
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-begin
            // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-for-row
            for row in &rows {
                row.execute(&tx)?;
            }
            // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-for-row
            // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-commit
            // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-return-inserted
            tx.commit().map_err(internal)
            // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-return-inserted
            // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-commit
        })
    }

    /// Replaces a call's per-call measurement: the `metrics` rows of `call_id` named `name` are
    /// deleted and `rows` inserted in one transaction, so a call that ends twice (a resumed
    /// call) holds one total, not two.
    pub fn replace_call_metric(
        &self,
        call_id: String,
        name: &'static str,
        rows: Vec<Insert>,
    ) -> Result<(), CoreError> {
        self.on_writer(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            tx.execute(
                "DELETE FROM metrics WHERE call_id = ?1 AND name = ?2",
                params![call_id, name],
            )
            .map_err(internal)?;
            for row in rows.iter().filter(|r| r.table == "metrics") {
                row.execute(&tx)?;
            }
            tx.commit().map_err(internal)
        })
    }

    /// Replaces the roll-up groups of `days` in one transaction: their rows are deleted and `rows`
    /// inserted, so a retried roll-up of the same source window never double-counts and a failed
    /// one keeps the last valid rows.
    pub fn replace_rollups(&self, days: Vec<String>, rows: Vec<Insert>) -> Result<(), CoreError> {
        self.on_writer(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            for day in &days {
                tx.execute("DELETE FROM metric_rollups WHERE day = ?1", params![day])
                    .map_err(internal)?;
            }
            for row in rows.iter().filter(|r| r.table == "metric_rollups") {
                row.execute(&tx)?;
            }
            tx.commit().map_err(internal)
        })
    }

    /// One update of the copilot's `cards` rows (stack state, outcome, feedback) without a change
    /// row: History has no card entity, and a card action that changes a user record (a pinned
    /// item) still goes through `write_with`. Any other statement is refused. Returns the rows
    /// changed.
    pub fn update_cards_unlogged(
        &self,
        sql: &'static str,
        args: Vec<Sql>,
    ) -> Result<usize, CoreError> {
        if !sql.starts_with("UPDATE cards SET ") || sql.contains(';') {
            return Err(internal(format!("not a cards update: {sql:?}")));
        }
        self.on_writer(move |conn| conn.execute(sql, params_from_iter(args)).map_err(internal))
    }

    /// Delete records of one entity, with their cascades, in one transaction that writes one
    /// change row per deleted record: never undoable and without record content (PRD › Deletion).
    /// Returns each deleted id with its change id; an id that was not stored is skipped.
    // @cpt-algo:cpt-noter-algo-core-storage-delete:p1
    pub fn delete(
        &self,
        entity_type: &'static str,
        table: &'static str,
        ids: Vec<String>,
        meta: ChangeMeta,
    ) -> Result<Vec<(String, ChangeId)>, CoreError> {
        self.delete_checked(entity_type, table, ids, meta, |_, _| Ok(()), |_, _| Ok(()))
    }

    pub fn delete_checked(
        &self,
        entity_type: &'static str,
        table: &'static str,
        ids: Vec<String>,
        mut meta: ChangeMeta,
        check: impl FnOnce(&Transaction<'_>, &[String]) -> Result<(), CoreError> + Send + 'static,
        record: impl FnOnce(&Transaction<'_>, &[(String, ChangeId)]) -> Result<(), CoreError>
            + Send
            + 'static,
    ) -> Result<Vec<(String, ChangeId)>, CoreError> {
        if !ident(table) {
            return Err(internal(format!("invalid delete from {table:?}")));
        }
        meta.undoable = false;
        self.on_writer(move |conn| {
            // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-begin
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-begin
            check(&tx, &ids)?;
            let mut deleted = Vec::new();
            // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-for-id
            for id in ids {
                // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-delete-row
                let sql = format!("DELETE FROM {table} WHERE id = ?1");
                let removed = tx.execute(&sql, [&id]).map_err(internal)?;
                // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-delete-row
                // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-if-deleted
                if removed > 0 {
                    // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-insert-change
                    let tombstone = Logged {
                        entity_type,
                        entity_id: id.clone(),
                        field: None,
                        before: None,
                        after: None,
                        delta: None,
                    };
                    let change_id = insert_change(&tx, &meta, &tombstone, None)?;
                    // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-insert-change
                    deleted.push((id, change_id));
                }
                // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-if-deleted
            }
            // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-for-id
            record(&tx, &deleted)?;
            // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-commit
            tx.commit().map_err(internal)?;
            // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-commit
            // @cpt-begin:cpt-noter-algo-core-storage-delete:p1:inst-return-deleted
            Ok(deleted)
            // @cpt-end:cpt-noter-algo-core-storage-delete:p1:inst-return-deleted
        })
    }
}

impl Insert {
    pub fn execute(&self, tx: &Transaction<'_>) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-if-invalid
        check(self.table, &self.values)?;
        // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-if-invalid
        // @cpt-begin:cpt-noter-algo-core-storage-insert-batch:p1:inst-insert-row
        let names: Vec<&str> = self.values.iter().map(|(column, _)| *column).collect();
        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            self.table,
            names.join(", "),
            vec!["?"; names.len()].join(", ")
        );
        tx.execute(
            &sql,
            params_from_iter(self.values.iter().map(|(_, value)| to_sql(value))),
        )
        .map_err(internal)?;
        // @cpt-end:cpt-noter-algo-core-storage-insert-batch:p1:inst-insert-row
        Ok(())
    }
}

/// Logs a change a caller applied itself inside a writer transaction (`apply_mutation`).
pub fn log_change(
    tx: &Transaction,
    meta: &ChangeMeta,
    change: &Logged,
) -> Result<ChangeId, CoreError> {
    insert_change(tx, meta, change, None)
}

fn insert_change(
    tx: &Transaction,
    meta: &ChangeMeta,
    change: &Logged,
    proposal: Option<&'static str>,
) -> Result<ChangeId, CoreError> {
    let change_id = ChangeId::new(format!("chg_{}", ulid::Ulid::generate()));
    let delta = change
        .delta
        .as_ref()
        .map(serde_json::to_vec)
        .transpose()
        .map_err(internal)?;
    tx.execute(
        "INSERT INTO changes (id, ts, actor, entity_type, entity_id, field, before, after, delta, summary,
                              reason, evidence_ids, status, proposal_kind, batch_id, undoable, surface)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            change_id.as_str(),
            now_ms(),
            actor_column(&meta.actor),
            change.entity_type,
            change.entity_id,
            change.field,
            change.before,
            change.after,
            delta,
            meta.summary,
            meta.reason,
            serde_json::to_string(&meta.evidence_ids).map_err(internal)?,
            proposal.map_or("applied", |_| "proposed"),
            proposal,
            meta.batch_id.as_ref().map(BatchId::as_str),
            meta.undoable,
            meta.surface.map(surface_column),
        ],
    )
    .map_err(internal)?;
    Ok(change_id)
}

/// The change row's content (DESIGN-core 3.7, table `changes`): one changed column is
/// `field`, `before` and `after` as text; several are only a `delta` of
/// `{"column": [before, after]}` over the columns that changed.
#[allow(clippy::type_complexity)]
fn what_changed(
    m: &Mutation,
    before: Option<&Value>,
    after: &Value,
) -> (
    Option<&'static str>,
    Option<String>,
    Option<String>,
    Option<Value>,
) {
    let changed: Vec<(&'static str, Value, Value)> = m
        .values
        .iter()
        .filter(|(c, _)| !matches!(*c, "id" | "rev"))
        .map(|(c, _)| {
            (
                *c,
                before.map_or(Value::Null, |b| b[*c].clone()),
                after[*c].clone(),
            )
        })
        .filter(|(_, old, new)| old != new)
        .collect();
    match changed.as_slice() {
        [(column, old, new)] => (Some(*column), as_text(old), as_text(new), None),
        _ => {
            let delta: Map<String, Value> = changed
                .into_iter()
                .map(|(c, old, new)| (c.to_string(), Value::from(vec![old, new])))
                .collect();
            (None, None, None, Some(Value::Object(delta)))
        }
    }
}

/// A column value as `before`/`after` text: strings as they are, `NULL` stays `NULL`.
pub(crate) fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// A row the table's unique index refuses is a duplicate (two writers can race past a
/// caller's own check); anything else is `internal`.
fn write_error(m: &Mutation, e: rusqlite::Error) -> CoreError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            CoreError::new(
                ErrorCode::InvalidInput,
                format!("{} already has this value", m.table),
            )
            .with_detail(ErrorDetail::Validation {
                field: m.table.into(),
                rule: ValidationRule::Duplicate,
            })
        }
        _ => internal(e),
    }
}

/// `you`, `job:<id>`, `llm_run:<id>` (DESIGN-core 3.7, table `changes`).
fn actor_column(actor: &Actor) -> String {
    match actor {
        Actor::You => "you".into(),
        Actor::Job { job_id, .. } => format!("job:{job_id}"),
        Actor::Model { llm_run_id, .. } => format!("llm_run:{llm_run_id}"),
        Actor::External { grant_id, .. } => format!("external:{grant_id}"),
    }
}

fn surface_column(surface: NativeSurface) -> &'static str {
    match surface {
        NativeSurface::Menu => "menu",
        NativeSurface::MenuBar => "menu_bar",
        NativeSurface::Hotkey => "hotkey",
        NativeSurface::Notification => "notification",
    }
}

fn rev_of(row: &Value) -> Option<Rev> {
    row["rev"].as_u64().map(|r| Rev(r as u32))
}

/// Table and column names are spliced into SQL, so they must be plain identifiers.
pub(crate) fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A table and at least one column, all plain identifiers.
fn check(table: &str, values: &[(&'static str, Value)]) -> Result<(), CoreError> {
    if ident(table) && !values.is_empty() && values.iter().all(|(c, _)| ident(c)) {
        Ok(())
    } else {
        Err(internal(format!("invalid write to {table:?}")))
    }
}

fn select_row(tx: &Transaction, m: &Mutation) -> rusqlite::Result<Option<Value>> {
    let mut stmt = tx.prepare(&format!("SELECT * FROM {} WHERE id = ?1", m.table))?;
    let names: Vec<String> = stmt.column_names().map(String::from).collect();
    stmt.query_row([&m.id], |row| {
        let mut record = Map::new();
        for (i, name) in names.iter().enumerate() {
            record.insert(name.clone(), from_sql(row.get_ref(i)?));
        }
        Ok(Value::Object(record))
    })
    .optional()
}

/// Sets the given columns, and `rev` when one is given; `id` and `rev` from the caller are ignored.
fn write_row(
    tx: &Transaction,
    m: &Mutation,
    rev: Option<Rev>,
    exists: bool,
) -> rusqlite::Result<usize> {
    let mut columns: Vec<&str> = Vec::new();
    let mut args: Vec<Sql> = Vec::new();
    for (column, value) in m.values.iter().filter(|(c, _)| !matches!(*c, "id" | "rev")) {
        columns.push(column);
        args.push(to_sql(value));
    }
    if let Some(rev) = rev {
        columns.push("rev");
        args.push(Sql::Integer(rev.0.into()));
    }
    args.push(Sql::Text(m.id.clone()));
    let sql = if exists {
        let sets: Vec<String> = columns.iter().map(|c| format!("{c} = ?")).collect();
        format!("UPDATE {} SET {} WHERE id = ?", m.table, sets.join(", "))
    } else {
        let names: String = columns.iter().map(|c| format!("{c}, ")).collect();
        format!(
            "INSERT INTO {} ({names}id) VALUES ({}?)",
            m.table,
            "?, ".repeat(columns.len())
        )
    };
    tx.execute(&sql, params_from_iter(args))
}

pub fn to_sql(v: &Value) -> Sql {
    match v {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer((*b).into()),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Sql::Real(n.as_f64().unwrap_or_default()), Sql::Integer),
        Value::String(s) => Sql::Text(s.clone()),
        other => Sql::Text(other.to_string()),
    }
}

pub(crate) fn from_sql(v: ValueRef) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => i.into(),
        ValueRef::Real(f) => f.into(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
        ValueRef::Blob(b) => b.to_vec().into(),
    }
}

#[cfg(test)]
mod conversion_tests {
    use super::to_sql;
    use rusqlite::types::Value as Sql;
    use serde_json::json;

    #[test]
    fn shared_sql_conversion_preserves_booleans_numbers_and_structured_values() {
        assert_eq!(to_sql(&json!(true)), Sql::Integer(1));
        assert_eq!(to_sql(&json!(2.5)), Sql::Real(2.5));
        assert_eq!(
            to_sql(&json!({"ok": true})),
            Sql::Text("{\"ok\":true}".into())
        );
    }
}
