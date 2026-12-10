//! The one-time re-diarization (#1282): archives installed before #1280 kept every voice of
//! the system channel on one speaker. The first launch of a build with this job lists the calls
//! whose archive was installed then, and runs the archive pass of each again, one call at a time,
//! through the archive rerun: the rows are replaced in one transaction, the previous speakers'
//! names carry by time overlap, and a name the user gave is never overwritten.
//!
//! The list is the job's state, in `settings`: absent before the first launch, then the calls
//! still to do, and empty once done; so the job runs once. A call leaves it in the transaction
//! that installs its new archive, or when its pass cannot install one; a pass that was stopped
//! (the app quit, a call started) leaves it for the next launch.
//!
//! A call that leaves the list without a new archive is recorded with the reason in
//! `archive_rediarize_v1_skipped`, so a later per-call action can find it: mostly a speaker the
//! user renamed for the whole call, whose saved must-links keep its voices together (owner
//! decision on #1282: the job never overrules a user's correction).

use super::*;
use crate::internal;
use noter_db::rusqlite::{params, OptionalExtension};
use noter_db::{ChangeMeta, Logged};

const KEY: &str = "archive_rediarize_v1";
const SKIPPED: &str = "archive_rediarize_v1_skipped";

/// A call the job left as it was, and why (an error code).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Skipped {
    pub call_id: String,
    pub reason: String,
}

fn skipped(c: &Connection) -> noter_db::rusqlite::Result<Vec<Skipped>> {
    let value: Option<String> = c
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [SKIPPED],
            |r| r.get(0),
        )
        .optional()?;
    Ok(value
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

/// Records that `call` was left as it was, in the caller's transaction.
fn skip(c: &Connection, call: &CallId, reason: &str) -> noter_db::rusqlite::Result<Logged> {
    let mut all = skipped(c)?;
    all.retain(|s| s.call_id != call.as_str());
    all.push(Skipped {
        call_id: call.as_str().to_owned(),
        reason: reason.to_owned(),
    });
    let value = json!(all).to_string();
    c.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        params![SKIPPED, value],
    )?;
    Ok(Logged {
        entity_type: "job",
        entity_id: "job_archive_pass".into(),
        field: Some(SKIPPED.into()),
        before: None,
        after: Some(value),
        delta: None,
    })
}

fn list(c: &Connection) -> noter_db::rusqlite::Result<Option<Vec<String>>> {
    let value: Option<String> = c
        .query_row("SELECT value FROM settings WHERE key = ?1", [KEY], |r| {
            r.get(0)
        })
        .optional()?;
    // An unreadable list counts as done: the job must never run twice.
    Ok(value.map(|v| serde_json::from_str(&v).unwrap_or_default()))
}

fn save(c: &Connection, calls: &[String]) -> noter_db::rusqlite::Result<Logged> {
    let value = json!(calls).to_string();
    c.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        params![KEY, value],
    )?;
    Ok(Logged {
        // Job bookkeeping, not a setting the user changed: it stays out of History.
        entity_type: "job",
        entity_id: "job_archive_pass".into(),
        field: Some(KEY.into()),
        before: None,
        after: Some(value),
        delta: None,
    })
}

/// `call` is still to be re-diarized.
pub(super) fn pending(c: &Connection, call: &CallId) -> noter_db::rusqlite::Result<bool> {
    Ok(list(c)?.is_some_and(|calls| calls.iter().any(|id| id == call.as_str())))
}

/// Takes `call` off the list, in the caller's transaction.
pub(super) fn settle(c: &Connection, call: &CallId) -> noter_db::rusqlite::Result<Vec<Logged>> {
    let Some(mut calls) = list(c)? else {
        return Ok(vec![]);
    };
    let before = calls.len();
    calls.retain(|id| id != call.as_str());
    if calls.len() == before {
        return Ok(vec![]);
    }
    Ok(vec![save(c, &calls)?])
}

/// How a pass of a listed call ended, for the list.
#[derive(Debug, PartialEq)]
pub(super) enum Ended {
    /// Installed, or the call cannot get a new archive: off the list.
    Settled,
    /// The call changed before the pass could install: last on the list, to try again.
    Later,
    /// Stopped (the app quit, a call started, the user cancelled): the next launch resumes.
    Stopped,
}

pub(super) fn ended(result: &Result<(), Stop>) -> Ended {
    match result {
        Ok(()) => Ended::Settled,
        Err(Stop::Cancelled) => Ended::Stopped,
        Err(Stop::Failed(e)) if matches!(e.detail, Some(ErrorDetail::Conflict { .. })) => {
            Ended::Later
        }
        Err(Stop::Failed(_)) => Ended::Settled,
    }
}

/// The wire word of an error code (`conflict`, `audio_deleted`).
fn code_word(code: ErrorCode) -> String {
    json!(code).as_str().unwrap_or_default().to_owned()
}

fn meta() -> ChangeMeta {
    ChangeMeta {
        actor: Actor::Job {
            job_id: JobId::new("job_archive_pass"),
            name: "Archive pass".into(),
        },
        summary: "Updated the calls the archive pass runs again".into(),
        reason: "archive_rediarize".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    }
}

impl Core {
    /// At launch, after the scheduler started: lists the calls on the first launch, then queues
    /// the next pass. Reads and queues only; the passes run in the scheduler, which holds them
    /// while a call is live.
    // @cpt-flow:cpt-noter-flow-core-postcall-regenerate:p1
    pub(crate) fn start_rediarize(&self) -> Result<(), CoreError> {
        if self.runtime.get().is_none() {
            return Ok(());
        }
        // @cpt-begin:cpt-noter-flow-core-postcall-regenerate:p1:inst-regen-archive
        if self.store().read(|c| list(c))?.is_none() {
            self.store().write_with(meta(), |tx| {
                // Every installed archive is from before this build; the newest calls go first.
                let calls = match list(tx).map_err(internal)? {
                    Some(calls) => calls,
                    None => tx
                        .prepare(
                            "SELECT id FROM calls WHERE archive_status = 'done'
                             ORDER BY COALESCE(ended_at, started_at) DESC, id",
                        )
                        .and_then(|mut q| {
                            q.query_map([], |r| r.get::<_, String>(0))?
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .map_err(internal)?,
                };
                Ok(((), vec![save(tx, &calls).map_err(internal)?]))
            })?;
        }
        self.rediarize_next()
        // @cpt-end:cpt-noter-flow-core-postcall-regenerate:p1:inst-regen-archive
    }

    /// Queues the pass of the first listed call that can still get one; calls that cannot
    /// (deleted, audio gone, recording again) leave the list.
    pub(super) fn rediarize_next(&self) -> Result<(), CoreError> {
        loop {
            let Some(call) = self
                .store()
                .read(|c| list(c))?
                .and_then(|calls| calls.into_iter().next())
                .map(CallId::new)
            else {
                return Ok(());
            };
            // A pass of this call is queued or running: its end queues the next.
            if self.jobs.archive_rerun_run(&call)?.is_some_and(|run| {
                matches!(
                    run.status,
                    JobRunStatus::Queued | JobRunStatus::Running | JobRunStatus::Paused
                )
            }) {
                return Ok(());
            }
            let id = call.as_str().to_owned();
            let head = self.store().read(move |c| audio(c, &id))?;
            let why = match &head {
                None => Some(ErrorCode::NotFound),
                Some(h) => rerun::check_head(h, h.rev).err().map(|e| e.code),
            }
            .or_else(|| {
                (!rerun::has_audio(&self.call_dir(&call))).then_some(ErrorCode::AudioDeleted)
            });
            let (Some(head), None) = (head, why) else {
                let reason = why.map_or_else(String::new, |code| code_word(code));
                self.rediarize_settled(&call, Some(&reason))?;
                continue;
            };
            let rev = head.rev;
            return match self.in_runtime(|| self.jobs.rerun_archive(&call, rev)) {
                // Queued; or archive passes are off, and a later launch tries again.
                Ok(_) => Ok(()),
                // Another archive pass of the call is active; a later launch tries again.
                Err(e) if e.code == ErrorCode::JobBlocked => Ok(()),
                Err(e) => Err(e),
            };
        }
    }

    /// Takes `call` off the list; `skipped` records why it keeps the archive it had.
    fn rediarize_settled(&self, call: &CallId, skipped: Option<&str>) -> Result<(), CoreError> {
        if let Some(reason) = skipped {
            self.log(object(json!({
                "level": "warn", "module": "postcall", "code": "archive_rediarize_skipped",
                "call_id": call.as_str(), "reason": reason
            })));
        }
        let (call, reason) = (call.clone(), skipped.map(str::to_owned));
        self.store().write_with(meta(), move |tx| {
            let mut calls = list(tx).map_err(internal)?.unwrap_or_default();
            calls.retain(|id| id != call.as_str());
            let mut logged = vec![save(tx, &calls).map_err(internal)?];
            if let Some(reason) = reason {
                logged.push(skip(tx, &call, &reason).map_err(internal)?);
            }
            Ok(((), logged))
        })?;
        Ok(())
    }

    /// Puts `call` last on the list, to try again.
    fn rediarize_later(&self, call: &CallId) -> Result<(), CoreError> {
        let call = call.clone();
        self.store().write_with(meta(), move |tx| {
            let mut calls = list(tx).map_err(internal)?.unwrap_or_default();
            calls.retain(|id| id != call.as_str());
            calls.push(call.0);
            Ok(((), vec![save(tx, &calls).map_err(internal)?]))
        })?;
        Ok(())
    }

    /// The end of an archive rerun: a listed call leaves the list or goes last, then the next
    /// pass is queued.
    pub(super) fn rediarize_ended(&self, call: &CallId, result: &Result<(), Stop>) {
        let outcome = (|| -> Result<(), CoreError> {
            let id = call.clone();
            if !self.store().read(move |c| pending(c, &id))? {
                return self.rediarize_next();
            }
            match (ended(result), result) {
                (Ended::Stopped, _) => return Ok(()),
                (Ended::Later, _) => self.rediarize_later(call)?,
                (Ended::Settled, Err(Stop::Failed(e))) => {
                    self.rediarize_settled(call, Some(&code_word(e.code)))?
                }
                (Ended::Settled, _) => self.rediarize_settled(call, None)?,
            }
            self.rediarize_next()
        })();
        if let Err(e) = outcome {
            self.log(object(json!({
                "level": "error", "module": "postcall", "code": "archive_rediarize",
                "error": e.code
            })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        c
    }

    #[test]
    fn a_call_leaves_the_list_once_and_an_absent_list_has_nothing_pending() {
        let c = settings();
        let a = CallId::new("call_a");
        assert_eq!(list(&c).unwrap(), None);
        assert!(!pending(&c, &a).unwrap());
        assert!(
            settle(&c, &a).unwrap().is_empty(),
            "no list, nothing to log"
        );
        save(&c, &["call_a".into(), "call_b".into()]).unwrap();
        assert!(pending(&c, &a).unwrap());
        assert_eq!(settle(&c, &a).unwrap().len(), 1);
        assert!(!pending(&c, &a).unwrap());
        assert!(settle(&c, &a).unwrap().is_empty(), "already off the list");
        assert_eq!(list(&c).unwrap(), Some(vec!["call_b".to_owned()]));
        c.execute("UPDATE settings SET value = 'not json'", [])
            .unwrap();
        assert_eq!(list(&c).unwrap(), Some(vec![]), "unreadable counts as done");
    }

    #[test]
    fn a_skipped_call_is_recorded_once_with_its_latest_reason() {
        let c = settings();
        let a = CallId::new("call_a");
        assert!(skipped(&c).unwrap().is_empty());
        skip(&c, &a, "conflict").unwrap();
        skip(&c, &CallId::new("call_b"), "not_found").unwrap();
        skip(&c, &a, "audio_deleted").unwrap();
        let reasons: Vec<_> = skipped(&c)
            .unwrap()
            .into_iter()
            .map(|s| (s.call_id, s.reason))
            .collect();
        assert_eq!(
            reasons,
            vec![
                ("call_b".to_owned(), "not_found".to_owned()),
                ("call_a".to_owned(), "audio_deleted".to_owned())
            ]
        );
        assert_eq!(code_word(ErrorCode::Conflict), "conflict");
    }

    #[test]
    fn a_pass_stopped_resumes_a_changed_call_goes_last_and_any_other_end_settles() {
        let changed = CoreError::new(ErrorCode::Conflict, "the call changed").with_detail(
            ErrorDetail::Conflict {
                current_rev: Rev(2),
            },
        );
        let ambiguous = CoreError::new(ErrorCode::Conflict, "a constraint");
        assert_eq!(ended(&Ok(())), Ended::Settled);
        assert_eq!(ended(&Err(Stop::Cancelled)), Ended::Stopped);
        assert_eq!(ended(&Err(Stop::Failed(changed))), Ended::Later);
        assert_eq!(ended(&Err(Stop::Failed(ambiguous))), Ended::Settled);
    }
}
