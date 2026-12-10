//! FEATURE cpt-noter-feature-core-evidence-proposals (E-5): `activity_get`, the Activity day view.
//! One local day of the change log (a batch is one row, the newest of its rows, with the batch
//! size on it; the batch's changes come from `history_list` by batch id), grouped under the job
//! run that made them, plus the waiting proposals and the failed runs that need attention.

use noter_db::rusqlite::types::Value as Sql;
use noter_protocol::error::ValidationRule;
use noter_protocol::model::*;
use noter_protocol::*;

use crate::evidence::{evidence_view, EVIDENCE_COLUMNS};
use crate::history::{change_row, filter_of, raw_rows, select_sql};
use crate::local_time::DAY_MS;
use crate::proposals::{paged, uncleared_failures, waiting};
use crate::settings::invalid;
use crate::Core;

/// The most rows (batches) one day shows; older ones page through `history_list`.
const DAY_ROWS: i64 = 200;
/// The most waiting proposals the view carries; `proposals_list` pages the rest.
const WAITING: u32 = 100;

fn unreadable(e: impl std::fmt::Display) -> CoreError {
    CoreError::new(ErrorCode::ChangeLogUnreadable, e.to_string())
}

impl Core {
    // @cpt-flow:cpt-noter-flow-core-evidence-proposals-read:p1
    // @cpt-algo:cpt-noter-algo-core-evidence-proposals-activity:p1
    pub(crate) fn activity_view(&self, args: ActivityArgs) -> Result<ActivityView, CoreError> {
        self.ready()?;
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-activity
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-range
        let local = self.local_time();
        let day = match &args.day {
            Some(day) => crate::library::day_number(day)
                .ok_or_else(|| invalid("day", ValidationRule::InvalidFormat))?,
            None => local.day(self.deps.clock.now().0),
        };
        let range = HistoryListArgs {
            target: HistoryTarget::All,
            actor: args.actor,
            job_id: None,
            from: Some(TimestampMs(local.start(day))),
            to: Some(TimestampMs(local.start(day + 1) - 1)),
            batch_id: None,
            proposal_decisions: false,
            page: PageRequest::default(),
        };
        let (filter, mut binds) = filter_of(&range);
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-range
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-activity
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-read
        binds.push(Sql::Integer(DAY_ROWS));
        // A proposal waits outside the log; a batch is its newest row inside the day.
        let sql = select_sql(
            &format!(
                "c.rowid IN (SELECT MAX(c.rowid) FROM changes c
                             WHERE {filter} AND c.status IN ('applied', 'undone')
                             GROUP BY COALESCE(c.batch_id, c.id))"
            ),
            "ORDER BY c.rowid DESC LIMIT ?",
        );
        let (raws, evidence, found, failed) = self
            .store()
            .read(move |c| {
                let raws = raw_rows(c, &sql, binds, true)?;
                let ids: Vec<Sql> = raws.iter().map(|r| Sql::Text(r.id.clone())).collect();
                let mut evidence: Vec<(String, EvidenceView)> = Vec::new();
                if !ids.is_empty() {
                    evidence = c
                        .prepare(&format!(
                            "SELECT {EVIDENCE_COLUMNS}, c.id FROM changes c, json_each(c.evidence_ids) j
                             JOIN evidence e ON e.id = j.value
                             WHERE c.id IN ({}) ORDER BY e.dated_at, e.id",
                            crate::util::marks(ids.len())
                        ))?
                        .query_map(noter_db::rusqlite::params_from_iter(ids), |r| {
                            Ok((r.get(8)?, evidence_view(r)?))
                        })?
                        .collect::<Result<_, _>>()?;
                }
                // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-attention
                let (found, _) = waiting(c, &[], None, WAITING)?;
                // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-attention
                Ok((raws, evidence, found, uncleared_failures(c)?))
            })
            // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-error
            .map_err(|e| unreadable(e.message))?;
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-error
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-read
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-group
        // shortcut: a change row names its job, not its run, so a job change belongs to the job's
        // newest run that had started by then and had not finished; give the row the run id when
        // the jobs table starts logging it.
        let runs = self.scheduler().runs()?;
        let mut groups: Vec<ActivityGroup> = Vec::new();
        for raw in raws {
            let mut row = change_row(raw)?;
            row.evidence = evidence
                .iter()
                .filter(|(change, _)| change == row.id.as_str())
                .map(|(_, e)| e.clone())
                .collect();
            let run = match &row.actor {
                Actor::Job { job_id, .. } => runs
                    .iter()
                    .filter(|r| {
                        r.job_id == *job_id
                            && r.started_at <= row.at
                            && r.finished_at.map_or(true, |end| row.at <= end)
                    })
                    .max_by_key(|r| r.started_at),
                _ => None,
            };
            let at = groups
                .iter()
                .position(|g| g.run.as_ref().map(|r| &r.id) == run.map(|r| &r.id));
            let group = match at {
                Some(i) => &mut groups[i],
                None => {
                    groups.push(ActivityGroup {
                        run: run.cloned(),
                        changes: vec![],
                        total: 0,
                    });
                    groups.last_mut().expect("just pushed")
                }
            };
            group.total += row.batch_size;
            group.changes.push(row);
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-group
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-build
        // @cpt-begin:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-return
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-return
        let needs_attention = failed
            .iter()
            .filter_map(|id| runs.iter().find(|r| r.id.as_str() == id).cloned())
            .collect();
        Ok(ActivityView {
            day: LocalDate(crate::local_time::date_of(day * DAY_MS)),
            needs_attention,
            proposals: paged(found, WAITING)?.0,
            groups,
        })
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-activity:p1:inst-activity-return
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-return
        // @cpt-end:cpt-noter-flow-core-evidence-proposals-read:p1:inst-read-build
    }
}
