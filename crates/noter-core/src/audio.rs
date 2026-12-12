//! FEATURE cpt-noter-feature-core-speakers-audio (slice 3): permanent audio deletion, by call or
//! by age. The transcript, outputs and evidence stay; one change row per call says it happened and
//! cannot be undone. Nightly retention (M5) calls the same path.

use std::collections::HashSet;

use noter_db::rusqlite::OptionalExtension;
use noter_db::Mutation;
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::CommandCtx;
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

use crate::settings::invalid;
use crate::{internal, Core};

const DAY_MS: i64 = 86_400_000;
const MIB: u64 = 1_048_576;
/// The stored audio of a call: its M4A tracks, AAC parts and capture ring. Everything else in the call's
/// folder (transcript, constraints, item files) is text and stays.
const AUDIO_EXTENSIONS: [&str; 6] = ["m4a", "aac", "caf", "wav", "pcm", "ring"];

impl Core {
    // @cpt-flow:cpt-noter-flow-core-speakers-audio-delete:p1
    // @cpt-dod:cpt-noter-dod-core-speakers-audio-deletion:p1
    pub(crate) fn delete_audio(
        &self,
        ctx: &CommandCtx,
        args: DeleteAudioArgs,
    ) -> Result<DeleteAudioResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-request
        self.ready()?;
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-request
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-select
        let mut seen = HashSet::new();
        let ids: Vec<String> = args
            .call_ids
            .iter()
            .map(|id| id.as_str().to_string())
            .filter(|id| seen.insert(id.clone()))
            .collect();
        let picked = ids.clone();
        let found = self.store().read(move |c| {
            picked
                .iter()
                .map(|id| {
                    c.query_row(
                        "SELECT status IN ('recording', 'paused'),
                                audio_deleted = 0 AND audio_not_stored = 0
                         FROM calls WHERE id = ?1",
                        [id],
                        |r| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?)),
                    )
                    .optional()
                })
                .collect::<Result<Vec<_>, _>>()
        })?;
        let mut targets = vec![];
        for (id, state) in ids.into_iter().zip(found) {
            match state {
                None => return Err(CoreError::new(ErrorCode::NotFound, "no such call")),
                Some((true, _)) => {
                    return Err(invalid("call_ids", ValidationRule::OutOfRange));
                }
                // @cpt-begin:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-repeat
                // @cpt-begin:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-not-stored
                // Already deleted or never stored: nothing to remove, nothing counted.
                Some((false, false)) => {}
                // @cpt-end:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-not-stored
                // @cpt-end:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-repeat
                Some((false, true)) => targets.push(id),
            }
        }
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-select
        self.remove_audio(ctx, targets)
    }

    pub(crate) fn delete_audio_older(
        &self,
        ctx: &CommandCtx,
        args: DeleteOldAudioArgs,
    ) -> Result<DeleteAudioResult, CoreError> {
        self.ready()?;
        if args.older_than_days == 0 {
            return Err(invalid("older_than_days", ValidationRule::OutOfRange));
        }
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-select
        // A call that still captures keeps its audio whatever its age.
        let cutoff = self.deps.clock.now().0 - i64::from(args.older_than_days) * DAY_MS;
        let ids = self.store().read(move |c| audio_older_than(c, cutoff))?;
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-select
        self.remove_audio(ctx, ids)
    }

    /// The command path. A call whose files cannot all be removed stays "kept" and the
    /// error is returned; calls before it are done, and a retry skips what is already gone.
    fn remove_audio(
        &self,
        ctx: &CommandCtx,
        ids: Vec<String>,
    ) -> Result<DeleteAudioResult, CoreError> {
        let (mut calls, mut bytes) = (0u32, 0u64);
        for id in ids {
            let meta = self.change_meta(ctx, "Deleted the audio of a call".into(), "audio_delete");
            bytes += self.remove_audio_of(&id, meta)?;
            calls += 1;
        }
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-return
        Ok(DeleteAudioResult {
            calls,
            freed_mb: ((bytes + MIB / 2) / MIB) as u32,
        })
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-return
    }

    /// Deletes one call's audio and records the deletion as a change that cannot be undone;
    /// returns the bytes freed. A failed removal leaves the call as it was. Nightly retention
    /// calls this for each call, so a stuck file does not stop the others.
    // @cpt-state:cpt-noter-state-core-speakers-audio-availability:p1
    pub(crate) fn remove_audio_of(
        &self,
        id: &str,
        mut meta: noter_db::ChangeMeta,
    ) -> Result<u64, CoreError> {
        let _archive = crate::lock(&self.archive_audio_guard);
        let call_id = CallId::new(id.to_owned());
        if matches!(meta.actor, noter_protocol::model::Actor::External { .. }) {
            let path = self.call_dir(&call_id);
            let id = id.to_owned();
            let at = self.deps.clock.now().0;
            meta.undoable = false;
            let written = self.store().write_with(meta, move |tx| {
                if crate::mcp::external_policy::call_policy(tx, &id)?.is_none() {
                    return Err(CoreError::new(ErrorCode::NotFound, "call not found"));
                }
                let (_, _, changed) = noter_db::apply_mutation(tx, &audio_removed(&id, at))?;
                let bytes = remove_audio_files(&path)?;
                Ok((bytes, vec![changed]))
            })?;
            self.stop_playback_of(&call_id);
            if let Some(call) = self.call_row(call_id.as_str())? {
                self.emit_entity_changed(&EntityChanged::Call { call });
            }
            return Ok(written.value);
        }
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-lock
        self.stop_playback_of(&call_id);
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-lock
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-files
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-failure
        let bytes = remove_audio_files(&self.call_dir(&call_id))?;
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-failure
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-files
        // @cpt-begin:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-log
        // @cpt-begin:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-delete
        meta.undoable = false;
        self.store()
            .write(audio_removed(id, self.deps.clock.now().0), meta)?;
        // @cpt-end:cpt-noter-state-core-speakers-audio-availability:p1:inst-st-delete
        if let Some(call) = self.call_row(id)? {
            self.emit_entity_changed(&EntityChanged::Call { call });
        }
        // @cpt-end:cpt-noter-flow-core-speakers-audio-delete:p1:inst-delete-log
        Ok(bytes)
    }
}

/// Removes the audio files of one call and returns the bytes they held. A file already gone
/// is skipped (a retry); any other failure stops with the typed error and counts nothing.
fn remove_audio_files(dir: &std::path::Path) -> Result<u64, CoreError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(internal(e)),
    };
    let mut audio = vec![];
    for entry in entries {
        let path = entry.map_err(internal)?.path();
        let is_audio = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| AUDIO_EXTENSIONS.contains(&e));
        if is_audio {
            audio.push(path);
        }
    }
    audio.sort();
    let mut freed = 0;
    for path in audio {
        let len = std::fs::metadata(&path)
            .ok()
            .filter(|m| m.is_file())
            .map_or(0, |m| m.len());
        match std::fs::remove_file(&path) {
            Ok(()) => freed += len,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(internal(e)),
        }
    }
    Ok(freed)
}

fn audio_removed(id: &str, at: i64) -> Mutation {
    Mutation {
        entity_type: "call",
        table: "calls",
        id: id.into(),
        base_rev: None,
        bump_rev: true,
        values: vec![
            ("audio_deleted", json!(true)),
            ("audio_deleted_at", json!(at)),
            ("audio_retention_until", json!(null)),
        ],
    }
}

pub(crate) fn audio_older_than(
    conn: &noter_db::rusqlite::Connection,
    cutoff: i64,
) -> noter_db::rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM calls
         WHERE started_at < ?1 AND audio_deleted = 0 AND audio_not_stored = 0
           AND status NOT IN ('recording', 'paused')
         ORDER BY started_at, id",
    )?;
    let rows = stmt.query_map([cutoff], |row| row.get(0))?;
    rows.collect()
}
