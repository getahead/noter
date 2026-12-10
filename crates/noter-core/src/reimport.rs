//! Re-import after a restore (`cpt-noter-algo-core-maintenance-recover`, `inst-recover-import`):
//! calls and edits newer than the backup come back from the per-call files. Rows are keyed by
//! their stored ids and inserted only when missing, so a retry adds nothing.

use std::path::Path;

use noter_db::{rusqlite::params, ChangeMeta, Logged, Store};
use noter_protocol::model::Actor;
use noter_protocol::{internal, CoreError};
use serde_json::Value;

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn int(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

/// A call whose files are all that is left of it: the call row is rebuilt from the call
/// reference in `items.json`, or from the file times when the call had no items.
// shortcut: `summary.md` has no table to import into and the speakers' rows are not in the
// files, so segments come back without a speaker; naming them again is the user's.
pub(crate) fn run(store: &Store, audio: &Path, now: i64) -> Result<u32, CoreError> {
    let Ok(entries) = std::fs::read_dir(audio) else {
        return Ok(0);
    };
    let mut calls = vec![];
    for entry in entries.flatten() {
        let dir = entry.path();
        let id = entry.file_name().to_string_lossy().into_owned();
        let segments: Vec<Value> = std::fs::read_to_string(dir.join("transcript.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let items: Vec<Value> = std::fs::read(dir.join("items.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if segments.is_empty() && items.is_empty() {
            continue;
        }
        let modified = std::fs::metadata(dir.join("transcript.jsonl"))
            .or_else(|_| std::fs::metadata(&dir))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(now, |d| d.as_millis() as i64);
        calls.push((id, segments, items, modified));
    }
    if calls.is_empty() {
        return Ok(0);
    }
    let meta = ChangeMeta {
        actor: Actor::You,
        summary: "Recovered calls and edits from the per-call files".into(),
        reason: "recovery".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    };
    let done = store.write_with(meta, move |tx| {
        let mut logged = vec![];
        let mut added = 0u32;
        for (id, segments, items, modified) in &calls {
            let known = tx
                .query_row("SELECT 1 FROM calls WHERE id = ?1", [id], |_| Ok(()))
                .is_ok();
            let end = segments.iter().filter_map(|s| int(s, "t1_ms")).max().unwrap_or(0);
            let call = items.first().and_then(|i| i.get("call"));
            if !known {
                let title = call.and_then(|c| text(c, "title")).unwrap_or_else(|| "Recovered call".into());
                let kind = call.and_then(|c| text(c, "call_type")).unwrap_or_else(|| "general".into());
                let started = call.and_then(|c| int(c, "started_at")).unwrap_or(modified - end);
                tx.execute(
                    "INSERT INTO calls (id, rev, started_at, ended_at, title, call_type, status, mode_used)
                     VALUES (?1, 1, ?2, ?3, ?4, ?5, 'ready', 'local_only')",
                    params![id, started, started + end, title, kind],
                )
                .map_err(internal)?;
                added += 1;
                logged.push(Logged {
                    entity_type: "call",
                    entity_id: id.clone(),
                    field: Some("recovered".into()),
                    before: None,
                    after: Some("from files".into()),
                    delta: None,
                });
            }
            for s in segments {
                let (Some(sid), Some(body)) = (text(s, "id"), text(s, "text")) else {
                    continue;
                };
                tx.execute(
                    "INSERT OR IGNORE INTO segments
                       (id, call_id, channel, t0_ms, t1_ms, text, text_norm, lang, lang_p, pass, corrections)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        sid,
                        id,
                        text(s, "channel").unwrap_or_else(|| "mic".into()),
                        int(s, "t0_ms").unwrap_or(0),
                        int(s, "t1_ms").unwrap_or(0),
                        body,
                        body.to_lowercase(),
                        text(s, "lang"),
                        s.get("lang_p").and_then(Value::as_f64),
                        text(s, "pass").unwrap_or_else(|| "live".into()),
                        s.get("corrections").map_or("[]".into(), Value::to_string),
                    ],
                )
                .map_err(internal)?;
            }
            for i in items {
                let (Some(iid), Some(body)) = (text(i, "id"), text(i, "text")) else {
                    continue;
                };
                let inserted = tx
                    .execute(
                        "INSERT OR IGNORE INTO items
                           (id, rev, call_id, kind, text, lang, due_date, status, review_state,
                            created_by, is_engineering, linked_issue_key, done_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            iid,
                            int(i, "rev").unwrap_or(1),
                            id,
                            text(i, "kind").unwrap_or_else(|| "action_item".into()),
                            body,
                            text(i, "lang").unwrap_or_else(|| "en".into()),
                            text(i, "due"),
                            text(i, "status").unwrap_or_else(|| "open".into()),
                            text(i, "review").unwrap_or_else(|| "suggested".into()),
                            text(i, "created_by").unwrap_or_else(|| "llm".into()),
                            i.get("is_engineering").and_then(Value::as_bool).unwrap_or(false),
                            text(i, "linked_issue"),
                            int(i, "done_at"),
                        ],
                    )
                    .map_err(internal)?;
                if inserted == 0 {
                    continue;
                }
                for span in i.get("spans").and_then(Value::as_array).into_iter().flatten() {
                    tx.execute(
                        "INSERT OR IGNORE INTO item_spans (item_id, call_id, channel, t0_ms, t1_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            iid,
                            id,
                            text(span, "channel"),
                            int(span, "t0_ms").unwrap_or(0),
                            int(span, "t1_ms").unwrap_or(0),
                        ],
                    )
                    .map_err(internal)?;
                }
                added += 1;
                logged.push(Logged {
                    entity_type: "item",
                    entity_id: iid,
                    field: Some("recovered".into()),
                    before: None,
                    after: Some("from files".into()),
                    delta: None,
                });
            }
        }
        // Nothing new: the write reports no change and is refused; that is the retry case.
        Ok((added, logged))
    });
    Ok(done.map_or(0, |d| d.value))
}
