use std::collections::HashMap;

use noter_llm::{ExternalGate, ExternalRedactor, RedactedSpan};
use noter_protocol::internal;
use noter_protocol::TextRange;
use serde_json::{json, Value};
use tokio::time::Instant;

use super::{Connection, CoreError, ErrorCode, OptionalExtension};

#[derive(Clone)]
pub(super) struct ReleasedView {
    call: String,
    segment: String,
    token: String,
    revision: Vec<u8>,
    original: String,
    released: String,
    spans: Vec<RedactedSpan>,
}

pub(super) type Views = HashMap<String, ReleasedView>;

fn invalid_view() -> CoreError {
    CoreError::new(
        ErrorCode::InvalidInput,
        "select text from the current released segment",
    )
}

impl ReleasedView {
    pub fn verify(&self, conn: &Connection) -> Result<(), CoreError> {
        let revision: Option<Vec<u8>> = conn
            .query_row(
                "SELECT release_revision FROM segments WHERE id = ?1 AND call_id = ?2",
                [&self.segment, &self.call],
                |row| row.get(0),
            )
            .optional()
            .map_err(internal)?;
        if revision.as_ref() != Some(&self.revision) {
            return Err(invalid_view());
        }
        Ok(())
    }

    fn stored_offset(&self, pos: u32) -> Result<u32, CoreError> {
        if pos > self.released.encode_utf16().count() as u32 {
            return Err(invalid_view());
        }
        let mut delta = 0;
        for span in &self.spans {
            if pos <= span.released.start {
                break;
            }
            if pos < span.released.end {
                return Err(invalid_view());
            }
            delta = i64::from(span.stored.end) - i64::from(span.released.end);
        }
        u32::try_from(i64::from(pos) + delta).map_err(|_| invalid_view())
    }
}

fn released_offset(spans: &[RedactedSpan], pos: u32) -> Option<u32> {
    let mut delta = 0;
    for span in spans {
        if pos <= span.stored.start {
            break;
        }
        if pos < span.stored.end {
            return None;
        }
        delta = i64::from(span.released.end) - i64::from(span.stored.end);
    }
    u32::try_from(i64::from(pos) + delta).ok()
}

fn translate_corrections(corrections: &mut Value, spans: &[RedactedSpan]) {
    let Some(corrections) = corrections.as_array_mut() else {
        return;
    };
    corrections.retain_mut(|correction| {
        let Ok(range) = serde_json::from_value::<TextRange>(correction["range"].clone()) else {
            return false;
        };
        if spans
            .iter()
            .any(|span| range.start < span.stored.end && span.stored.start < range.end)
        {
            return false;
        }
        let (Some(start), Some(end)) = (
            released_offset(spans, range.start),
            released_offset(spans, range.end),
        ) else {
            return false;
        };
        correction["range"] = json!(TextRange { start, end });
        true
    });
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-edit:p1
pub(super) fn restore(
    gate: &ExternalGate,
    views: &Views,
    command: &str,
    args: &mut Value,
) -> Result<Option<ReleasedView>, CoreError> {
    // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-restore
    restore_fields(gate, args)?;
    // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-restore
    // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-offsets
    if !matches!(command, "transcript_split_segment" | "transcript_fix_term") {
        return Ok(None);
    }
    let segment = args["segment_id"].as_str().ok_or_else(invalid_view)?;
    let token = args["release_token"].as_str().ok_or_else(invalid_view)?;
    let view = views
        .get(segment)
        .filter(|view| view.token == token && args["call_id"].as_str() == Some(&view.call))
        .ok_or_else(invalid_view)?;
    if command == "transcript_split_segment" {
        if args
            .get("expected_text")
            .and_then(Value::as_str)
            .is_some_and(|text| text != view.released)
        {
            return Err(invalid_view());
        }
        let offset: u32 = serde_json::from_value(args["at"].clone()).map_err(|_| invalid_view())?;
        if view
            .spans
            .iter()
            .any(|span| span.released.contains(&offset))
        {
            return Err(invalid_view());
        }
        args["at"] = json!(view.stored_offset(offset)?);
        args["expected_text"] = json!(view.original);
    } else {
        let range: TextRange =
            serde_json::from_value(args["range"].clone()).map_err(|_| invalid_view())?;
        if range.start >= range.end
            || view
                .spans
                .iter()
                .any(|span| range.start < span.released.end && span.released.start < range.end)
        {
            return Err(invalid_view());
        }
        args["range"] = json!(TextRange {
            start: view.stored_offset(range.start)?,
            end: view.stored_offset(range.end)?,
        });
    }
    Ok(Some(view.clone()))
    // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-offsets
}

fn restore_fields(gate: &ExternalGate, value: &mut Value) -> Result<(), CoreError> {
    match value {
        Value::Object(object) => {
            for (field, value) in object {
                if matches!(
                    field.as_str(),
                    "display_name"
                        | "short_name"
                        | "text"
                        | "replacement"
                        | "note"
                        | "notes"
                        | "prompt_md"
                        | "body_md"
                        | "title"
                        | "name"
                        | "term"
                ) {
                    restore_text(gate, value)?;
                } else if matches!(
                    field.as_str(),
                    "aliases" | "variants_latin" | "variants_cyrillic" | "spoken_forms"
                ) {
                    if let Some(forms) = value.as_array_mut() {
                        for form in forms {
                            restore_text(gate, form)?;
                        }
                    }
                } else {
                    restore_fields(gate, value)?;
                }
            }
        }
        Value::Array(values) => {
            for entry in values {
                restore_fields(gate, entry)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn restore_text(gate: &ExternalGate, value: &mut Value) -> Result<(), CoreError> {
    if let Some(text) = value.as_str() {
        // @cpt-begin:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-unresolved
        *value =
            Value::String(gate.restore(text).ok_or_else(|| {
                CoreError::new(ErrorCode::InvalidInput, "unknown name pseudonym")
            })?);
        // @cpt-end:cpt-noter-flow-core-external-mcp-edit:p1:inst-edit-unresolved
    }
    Ok(())
}

pub(super) fn contains_protected_data(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, value)| {
            (matches!(
                key.as_str(),
                "audio_data"
                    | "audio_bytes"
                    | "audio_samples"
                    | "voice_embedding"
                    | "voice_centroids"
                    | "embedding"
                    | "embeddings"
                    | "api_key"
                    | "credential"
                    | "access_token"
                    | "refresh_token"
                    | "token"
            ) && !value.is_null())
                || contains_protected_data(value)
        }),
        Value::Array(values) => values.iter().any(contains_protected_data),
        _ => false,
    }
}

pub(super) fn project(command: &str, value: &mut Value) {
    if !matches!(
        command,
        "item_get" | "call_get" | "outputs_get" | "proposals_list" | "today_get"
    ) {
        return;
    }
    if command == "item_get" {
        if let Some(object) = value.as_object_mut() {
            object.remove("history");
        }
    }
    prune(value);
}

fn is_local_record(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        let has = |keys: &[&str]| keys.iter().all(|key| object.contains_key(*key));
        has(&["entity", "actor", "undoable", "reason", "status"])
            || has(&["job_id", "started_at", "finished_at", "status", "counts"])
    })
}

fn prune(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.retain(|key, value| {
                !matches!(
                    key.as_str(),
                    "before"
                        | "after"
                        | "archive_rerun"
                        | "processing_run"
                        | "embedding"
                        | "embeddings"
                ) && !is_local_record(value)
            });
            object.values_mut().for_each(prune);
        }
        Value::Array(array) => {
            array.retain(|value| !is_local_record(value));
            array.iter_mut().for_each(prune);
        }
        _ => {}
    }
}

type SegmentRows = HashMap<String, (String, String, Vec<u8>)>;

pub(super) fn segment_rows(conn: &Connection, result: &Value) -> Result<SegmentRows, CoreError> {
    fn ids(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                if object.contains_key("release_token") {
                    if let Some(id) = object.get("id").and_then(Value::as_str) {
                        out.push(id.to_owned());
                    }
                }
                object.values().for_each(|entry| ids(entry, out));
            }
            Value::Array(values) => values.iter().for_each(|entry| ids(entry, out)),
            _ => {}
        }
    }
    let mut segments = Vec::new();
    ids(result, &mut segments);
    if segments.is_empty() {
        return Ok(HashMap::new());
    }
    let wanted = serde_json::to_string(&segments).map_err(internal)?;
    let mut query = conn.prepare(
        "SELECT id, call_id, text, release_revision FROM segments WHERE id IN (SELECT value FROM json_each(?1))",
    ).map_err(internal)?;
    let rows = query
        .query_map([wanted], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?)))
        })
        .map_err(internal)?;
    rows.collect::<Result<_, _>>().map_err(internal)
}

pub(super) fn redact(
    redactor: &mut ExternalRedactor<'_>,
    stored_segments: &SegmentRows,
    value: &mut Value,
    views: &mut Views,
    deadline: Instant,
) -> Result<bool, CoreError> {
    if Instant::now() > deadline {
        return Err(internal("external deadline elapsed"));
    }
    let mut changed = false;
    match value {
        Value::Object(object) => {
            if object.contains_key("short_name") && object.contains_key("initials") {
                if let Some(alias) = object
                    .get("display_name")
                    .and_then(Value::as_str)
                    .and_then(|name| redactor.name_pseudonym(name))
                    .map(str::to_owned)
                {
                    object.insert("short_name".into(), json!(alias));
                    object.insert("initials".into(), json!(alias));
                    if let Some(aliases) = object.get_mut("aliases").and_then(Value::as_array_mut) {
                        aliases.fill(json!(alias));
                    }
                    changed = true;
                }
            }
            if object.contains_key("release_token") && object.contains_key("state") {
                if let (Some(call), Some(segment), Some(text)) = (
                    object
                        .get("call_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    object.get("id").and_then(Value::as_str).map(str::to_owned),
                    object.get("text").and_then(Value::as_str),
                ) {
                    let stored = stored_segments.get(segment.as_str()).filter(
                        |(stored_call, stored_text, _)| &call == stored_call && text == stored_text,
                    );
                    let (released, spans) = redactor.redact(text);
                    changed |= !spans.is_empty();
                    if let Some(corrections) = object.get_mut("corrections") {
                        translate_corrections(corrections, &spans);
                    }
                    if let Some((_, original, revision)) = stored {
                        let token = super::new_token()
                            .map_err(|_| internal("release token unavailable"))?;
                        views.insert(
                            segment.clone(),
                            ReleasedView {
                                call,
                                segment,
                                token: token.clone(),
                                revision: revision.clone(),
                                original: original.clone(),
                                released: released.clone(),
                                spans,
                            },
                        );
                        object.insert("release_token".into(), json!(token));
                    }
                    object.insert("text".into(), json!(released));
                }
            }
            let segment = object.contains_key("release_token");
            for (key, entry) in object {
                if key == "id"
                    || key.ends_with("_id")
                    || key.ends_with("_ids")
                    || matches!(
                        key.as_str(),
                        "release_token" | "next_cursor" | "type" | "code"
                    )
                    || (segment && key == "text")
                {
                    continue;
                }
                changed |= redact(redactor, stored_segments, entry, views, deadline)?;
            }
        }
        Value::Array(array) => {
            for entry in array {
                changed |= redact(redactor, stored_segments, entry, views, deadline)?;
            }
        }
        Value::String(text) => {
            let (released, spans) = redactor.redact(text);
            if !spans.is_empty() {
                *text = released;
                changed = true;
            }
        }
        _ => {}
    }
    Ok(changed)
}

/// Measured split offsets are part of the released view too.
pub(super) fn translate_split_times(value: &mut Value, views: &Views) {
    let Some(times) = value.get_mut("split_times").and_then(Value::as_object_mut) else {
        return;
    };

    times.retain(|segment, offsets| {
        let Some(view) = views.get(segment.as_str()) else {
            return false;
        };
        let Some(offsets) = offsets.as_object_mut() else {
            return false;
        };
        *offsets = std::mem::take(offsets)
            .into_iter()
            .filter_map(|(offset, at)| {
                let released = released_offset(&view.spans, offset.parse().ok()?)?;
                Some((released.to_string(), at))
            })
            .collect();
        !offsets.is_empty()
    });
}
