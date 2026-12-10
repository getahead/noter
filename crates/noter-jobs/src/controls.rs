//! The job commands behind Settings › Maintenance (`cpt-noter-flow-core-maintenance-list-update`
//! and `-run-cancel`): list, switch, run now and cancel one job over the scheduler. The admit
//! pass stays where it is: run now only checks what it can refuse before queuing anything.

use super::*;
use noter_protocol::model::{Actor, JobRow};
use noter_protocol::JobId;

/// The jobs the Maintenance page lists (PRD › Self-maintenance): kind, name, trigger text.
const LISTED: [(JobKind, &str, &str); 13] = [
    (JobKind::AppUpdate, "App update", "Startup, then daily"),
    (JobKind::ModelUpdate, "Model update", "Weekly"),
    (
        JobKind::IntegrityCheck,
        "Integrity check",
        "Startup, nightly",
    ),
    (JobKind::IndexRebuild, "Index rebuild", "On demand"),
    (JobKind::ReDerive, "Re-derive", "On demand"),
    (
        JobKind::ReconcileTerms,
        "Reconcile terms and references",
        "After each call, nightly",
    ),
    (
        JobKind::ReconcilePeople,
        "Reconcile people",
        "After each call",
    ),
    (
        JobKind::EvidenceCollection,
        "Evidence collection",
        "Hourly, after each call",
    ),
    (JobKind::SourceSync, "Source sync", "Per source schedule"),
    (JobKind::MetricsRollUp, "Metrics roll-up", "Nightly"),
    (JobKind::Backup, "Backup", "Nightly"),
    (JobKind::Retention, "Retention", "Nightly"),
    (JobKind::PostCall, "Post-call analysis", "After each call"),
];

fn kind_of(id: &JobId) -> Result<JobKind, CoreError> {
    LISTED
        .iter()
        .map(|l| l.0)
        .find(|k| rows::job_id(*k) == *id)
        .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "no such job"))
}

fn blocked(why: &str) -> CoreError {
    CoreError::new(ErrorCode::JobBlocked, why)
}

impl Scheduler {
    // @cpt-begin:cpt-noter-flow-core-maintenance-list-update:p1:inst-list-read
    /// Every listed job with its settings and last run. Reads only: a job nobody has touched
    /// shows its defaults and has no row yet.
    // shortcut: loads every run to find each job's last; page it when runs pile up (M5 retention).
    // @cpt-dod:cpt-noter-dod-core-maintenance-controls:p1
    pub fn job_rows(&self) -> Result<Vec<JobRow>, CoreError> {
        let inner = &self.0;
        let defs = rows::defs(&inner.deps.store)?;
        let runs = rows::runs(&inner.deps.store, None, false)?;
        let live = inner.deps.guard.borrow().live;
        let open = lock(&inner.open);
        Ok(LISTED
            .iter()
            .map(|&(kind, name, trigger)| {
                let (enabled, allow_on_battery) = defs
                    .iter()
                    .find(|d| d.kind == kind)
                    .map_or((true, rows::default_def(kind).1), |d| {
                        (d.enabled, d.allow_on_battery)
                    });
                JobRow {
                    id: rows::job_id(kind),
                    kind,
                    name: name.into(),
                    enabled,
                    trigger: trigger.into(),
                    allow_on_battery,
                    last_run: runs
                        .iter()
                        .rfind(|r| r.row.kind == kind)
                        .map(|r| r.row.clone()),
                    running: open.values().any(|e| e.row.kind == kind),
                    blocked_by_call: live && kind != JobKind::PostCall,
                }
            })
            .collect())
    }
    // @cpt-end:cpt-noter-flow-core-maintenance-list-update:p1:inst-list-read

    // @cpt-begin:cpt-noter-flow-core-maintenance-list-update:p1:inst-update-check
    /// Saves the supplied switches only; nothing is queued.
    pub fn update_job(
        &self,
        id: &JobId,
        enabled: Option<bool>,
        allow_on_battery: Option<bool>,
    ) -> Result<(), CoreError> {
        let kind = kind_of(id)?;
        // @cpt-end:cpt-noter-flow-core-maintenance-list-update:p1:inst-update-check
        // @cpt-begin:cpt-noter-flow-core-maintenance-list-update:p1:inst-update-write
        let def = self.0.define(kind)?;
        let values: Vec<_> = [("enabled", enabled), ("allow_on_battery", allow_on_battery)]
            .into_iter()
            .filter_map(|(column, v)| v.map(|v| (column, json!(v))))
            .collect();
        if !values.is_empty() {
            let meta = ChangeMeta {
                actor: Actor::You,
                summary: format!("Changed the settings of {}", rows::name_of(kind)),
                reason: "settings".into(),
                evidence_ids: vec![],
                batch_id: None,
                undoable: false,
                surface: None,
            };
            let mutation = Mutation {
                entity_type: "job",
                table: "jobs",
                id: def.id.0,
                base_rev: None,
                bump_rev: false,
                values,
            };
            self.0.deps.store.write(mutation, meta)?;
        }
        // Runs already queued meet the new policy at once.
        self.0.apply();
        Ok(())
        // @cpt-end:cpt-noter-flow-core-maintenance-list-update:p1:inst-update-write
    }

    // @cpt-begin:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-find
    /// Queues the job now. Refused with `job_blocked`, queuing nothing, while a call is live
    /// (post-call analysis excepted), on battery without permission, or while it is switched off.
    pub fn run_job_now(&self, id: &JobId) -> Result<JobRunId, CoreError> {
        let kind = kind_of(id)?;
        // @cpt-end:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-find
        // @cpt-begin:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-block
        let (enabled, allow_on_battery) = rows::defs(&self.0.deps.store)?
            .iter()
            .find(|d| d.kind == kind)
            .map_or((true, rows::default_def(kind).1), |d| {
                (d.enabled, d.allow_on_battery)
            });
        if self.0.deps.guard.borrow().live && kind != JobKind::PostCall {
            return Err(blocked("a call is live"));
        }
        if !enabled {
            return Err(blocked("this job is switched off"));
        }
        if self.0.deps.power.on_battery() && !allow_on_battery {
            return Err(blocked("this job does not run on battery"));
        }
        // @cpt-end:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-block
        // @cpt-begin:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-accept
        // A run of this job already queued or active is the one accepted.
        self.trigger(Request::new(kind, Trigger::OnDemand))?
            .ok_or_else(|| blocked("this job is switched off"))
        // @cpt-end:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-run-accept
    }

    // @cpt-begin:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-cancel-stop
    /// Cancels the run the job's row shows (its last run) when it is still queued or active; a
    /// finished job is left as it is. Post-call analysis has one run per call, and cancelling its
    /// row must not stop the other calls' analysis.
    pub fn cancel_job(&self, id: &JobId) -> Result<(), CoreError> {
        let kind = kind_of(id)?;
        let last = rows::runs(&self.0.deps.store, None, false)?
            .iter()
            .rfind(|r| r.row.kind == kind)
            .map(|r| r.row.id.clone());
        if let Some(run) = last.filter(|run| lock(&self.0.open).contains_key(run)) {
            self.0.cancel(&run);
        }
        Ok(())
    }
    // @cpt-end:cpt-noter-flow-core-maintenance-run-cancel:p1:inst-cancel-stop
}
