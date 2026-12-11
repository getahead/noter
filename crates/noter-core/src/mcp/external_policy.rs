use std::collections::BTreeSet;

use noter_protocol::model::SourceScope;
use noter_protocol::{internal, CoreError, ErrorCode, PrivacyMode};
use serde_json::Value;

use super::{Connection, OptionalExtension};

const ASK_THREAD_TURNS: &str = "SELECT a.scope, a.citations FROM ask_threads t
     LEFT JOIN ask_turns a ON a.thread_id = t.id WHERE t.id = ?1";

#[derive(Clone, Default)]
pub(super) struct Provenance {
    pub calls: BTreeSet<String>,
    sources: BTreeSet<String>,
    documents: BTreeSet<String>,
    people: BTreeSet<String>,
    call_types: BTreeSet<String>,
    entities: BTreeSet<(String, String)>,
    ask_threads: BTreeSet<String>,
    ask_scopes: Vec<Self>,
    pub unresolved: bool,
}

impl Provenance {
    pub fn from_args(
        conn: &Connection,
        command: &str,
        args: &Value,
        now: i64,
    ) -> Result<Self, CoreError> {
        let mut provenance = Self::default();
        let direct_call = match command {
            "transcript_span" => args["span"]["call_id"].as_str(),
            "transcript_snapshot"
            | "transcript_rename_speaker"
            | "transcript_split_segment"
            | "transcript_fix_term"
            | "transcript_name_speakers"
            | "items_review_all"
            | "item_create"
            | "outputs_get"
            | "output_edit"
            | "capture_mark_moment"
            | "call_get"
            | "perf_call" => args["call_id"].as_str(),
            _ => None,
        };
        provenance.calls.extend(direct_call.map(str::to_owned));
        if matches!(command, "calls_delete" | "audio_delete" | "call_tags_set") {
            if let Some(ids) = args["call_ids"].as_array() {
                provenance
                    .calls
                    .extend(ids.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
        let reference = match command {
            "item_get" | "item_edit" | "item_set_done" | "item_review" | "item_reopen"
            | "item_answer_handoff_landed" | "handoff_get" | "handoff_edit" | "handoff_cancel" =>
                Some(("item_id", "SELECT call_id FROM items WHERE id = ?1")),
            "card_pin" | "card_dismiss" | "card_unpin" | "card_rate" =>
                Some(("card_id", "SELECT call_id FROM cards WHERE id = ?1")),
            "output_edit" | "output_versions" | "role_review_rate" =>
                Some(("summary_id", "SELECT call_id FROM summaries WHERE id = ?1")),
            "output_version_get" => Some(("version_id",
                "SELECT s.call_id FROM summary_versions v JOIN summaries s ON s.id = v.summary_id WHERE v.id = ?1")),
            _ => None,
        };
        if let Some((key, sql)) = reference {
            if let Some(id) = args.get(key).and_then(Value::as_str) {
                if let Some(call) = conn
                    .query_row(sql, [id], |r| r.get(0))
                    .optional()
                    .map_err(internal)?
                {
                    provenance.calls.insert(call);
                }
            }
        }
        let mut resolve = |key: &str, sql: &str| -> Result<(), CoreError> {
            if let Some(id) = args.get(key).and_then(Value::as_str) {
                let mut stmt = conn.prepare(sql).map_err(internal)?;
                let rows = stmt
                    .query_map([id], |row| row.get::<_, String>(0))
                    .map_err(internal)?;
                for call in rows {
                    provenance.calls.insert(call.map_err(internal)?);
                }
            }
            Ok(())
        };
        match command {
            "person_get" => resolve(
                "person_id",
                "SELECT DISTINCT call_id FROM speakers WHERE person_id = ?1",
            )?,
            "topic_get" | "topic_rename" => resolve(
                "topic_id",
                "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1",
            )?,
            "topics_merge" => {
                let sql = "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1";
                resolve("source", sql)?;
                resolve("target", sql)?;
            }
            "topics_keep_separate" => {
                let sql = "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1";
                resolve("a", sql)?;
                resolve("b", sql)?;
            }
            _ => {}
        }
        if command == "audio_delete_older" {
            if let Some(days) = args["older_than_days"].as_i64().filter(|days| *days > 0) {
                let cutoff = now.saturating_sub(days * 86_400_000);
                provenance
                    .calls
                    .extend(crate::audio::audio_older_than(conn, cutoff).map_err(internal)?);
            }
        }
        if command == "search" {
            let filter = &args["filter"];
            for (field, output) in [
                ("people", &mut provenance.people),
                ("call_types", &mut provenance.call_types),
            ] {
                if let Some(values) = filter[field].as_array() {
                    output.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
                }
            }
        }
        if matches!(
            command,
            "ask_thread_get" | "ask_thread_delete" | "ask_rate" | "ask_stop"
        ) {
            let (field, sql) = if matches!(command, "ask_thread_get" | "ask_thread_delete") {
                ("thread_id", ASK_THREAD_TURNS)
            } else {
                (
                    "turn_id",
                    "SELECT scope, citations FROM ask_turns WHERE id = ?1",
                )
            };
            if let Some(id) = args.get(field).and_then(Value::as_str) {
                provenance.read_ask_turns(conn, sql, id)?;
            }
        }
        if command == "tags_list" {
            provenance.read_tag_calls(conn)?;
        }
        Ok(provenance)
    }

    pub fn read_tag_calls(&mut self, conn: &Connection) -> Result<(), CoreError> {
        self.calls = conn
            .prepare("SELECT DISTINCT call_id FROM call_tags")
            .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
            .map_err(internal)?;
        Ok(())
    }

    fn read_ask_turns(
        &mut self,
        conn: &Connection,
        sql: &str,
        id: &str,
    ) -> Result<bool, CoreError> {
        let mut stmt = conn.prepare(sql).map_err(internal)?;
        let mut rows = stmt.query([id]).map_err(internal)?;
        let mut found = false;
        while let Some(row) = rows.next().map_err(internal)? {
            found = true;
            let stored: Option<String> = row.get(0).map_err(internal)?;
            let scope = stored
                .map(|scope| serde_json::from_str(&scope).map_err(internal))
                .transpose()?
                .unwrap_or(Value::Null);
            if let Some(stored) = row.get::<_, Option<String>>(1).map_err(internal)? {
                self.inspect_ask_turn(&scope, &serde_json::from_str(&stored).map_err(internal)?);
            }
        }
        Ok(found)
    }

    fn inspect_ask_turn(&mut self, scope: &Value, citations: &Value) {
        let mut cited = Self::default();
        cited.inspect(citations);
        self.calls.extend(cited.calls);
        self.entities.extend(cited.entities);
        self.unresolved |= cited.unresolved;

        // Only this turn's recorded scope can authorize its document citations.
        let mut context = Self {
            documents: cited.documents,
            sources: cited.sources,
            ..Self::default()
        };
        context.inspect(scope);
        if let Some(values) = scope["call_types"].as_array() {
            context
                .call_types
                .extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        if let Some(values) = scope["people"].as_array() {
            context
                .people
                .extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        self.ask_scopes.push(context);
    }

    pub fn inspect(&mut self, value: &Value) {
        match value {
            Value::Object(object) => {
                if let (Some(Value::String(_)), Some(citations)) =
                    (object.get("turn_id"), object.get("citations"))
                {
                    self.inspect_ask_turn(&value["scope"], citations);
                    return;
                }
                if let Some(id) = object.get("id").and_then(Value::as_str) {
                    if ["updated_at", "turns", "title"]
                        .iter()
                        .all(|key| object.contains_key(*key))
                    {
                        self.ask_threads.insert(id.to_owned());
                    }
                    if object.contains_key("label") {
                        if let Some(kind) = object.get("kind").and_then(Value::as_str) {
                            if matches!(
                                kind,
                                "call"
                                    | "item"
                                    | "segment"
                                    | "speaker"
                                    | "summary"
                                    | "source"
                                    | "topic"
                            ) {
                                self.entities.insert((kind.to_owned(), id.to_owned()));
                            }
                        }
                    }
                    if ["aliases", "calls", "open_items", "decisions"]
                        .iter()
                        .all(|key| object.contains_key(*key))
                    {
                        self.entities.insert(("topic".into(), id.to_owned()));
                    }
                    if object.contains_key("started_at") && object.contains_key("call_type") {
                        self.calls.insert(id.to_owned());
                    }
                    if object.contains_key("scope")
                        && object.contains_key("privacy")
                        && object.contains_key("location")
                    {
                        self.sources.insert(id.to_owned());
                    }
                }
                if object.contains_key("quote") && object.get("deleted") == Some(&Value::Bool(true))
                {
                    self.unresolved = true;
                }
                if object.get("type").and_then(Value::as_str) == Some("live_lookup") {
                    // Historic live lookups have only a mutable server name, not a source ID.
                    self.unresolved = true;
                }
                for (key, value) in object {
                    match key.as_str() {
                        "call_id" | "carried_from_call_id" => {
                            if let Some(id) = value.as_str() {
                                self.calls.insert(id.to_owned());
                            }
                        }
                        "call_ids" | "recent_calls" => {
                            if let Some(ids) = value.as_array() {
                                self.calls.extend(
                                    ids.iter().filter_map(Value::as_str).map(str::to_owned),
                                );
                            }
                        }
                        "document_id" => {
                            if let Some(id) = value.as_str() {
                                self.documents.insert(id.to_owned());
                            }
                        }
                        "source_id" => {
                            if let Some(id) = value.as_str() {
                                self.sources.insert(id.to_owned());
                            }
                        }
                        _ => self.inspect(value),
                    }
                }
            }
            Value::Array(values) => values.iter().for_each(|value| self.inspect(value)),
            _ => {}
        }
    }

    pub fn verify(&self, conn: &Connection, require_rows: bool) -> Result<(), CoreError> {
        if self.unresolved {
            return Err(internal("external provenance is unavailable"));
        }
        for scope in &self.ask_scopes {
            scope.verify(conn, require_rows)?;
        }
        for thread in &self.ask_threads {
            let mut turns = Self::default();
            if !turns.read_ask_turns(conn, ASK_THREAD_TURNS, thread)? {
                return Err(internal("external thread provenance disappeared"));
            }
            turns.verify(conn, require_rows)?;
        }
        let mut calls = self.calls.clone();
        let mut sources = self.sources.clone();
        for (kind, id) in &self.entities {
            let sql = match kind.as_str() {
                "call" => {
                    calls.insert(id.clone());
                    continue;
                }
                "source" => {
                    sources.insert(id.clone());
                    continue;
                }
                "item" => "SELECT call_id FROM items WHERE id = ?1",
                "segment" => "SELECT call_id FROM segments WHERE id = ?1",
                "speaker" => "SELECT call_id FROM speakers WHERE id = ?1",
                "summary" => "SELECT call_id FROM summaries WHERE id = ?1",
                "topic" => "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1",
                _ => return Err(internal("unknown external provenance entity")),
            };
            let mut query = conn.prepare(sql).map_err(internal)?;
            let rows = query
                .query_map([id], |row| row.get::<_, String>(0))
                .map_err(internal)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(internal)?;
            if rows.is_empty() && kind != "topic" {
                return Err(internal("unavailable external provenance entity"));
            }
            calls.extend(rows);
        }
        for call in &calls {
            match call_policy(conn, call)? {
                Some(()) => {}
                None if require_rows => {
                    return Err(internal("external call provenance disappeared"))
                }
                None => return Err(CoreError::new(ErrorCode::NotFound, "call not found")),
            }
        }
        for document in &self.documents {
            let source: String = conn
                .query_row(
                    "SELECT source_id FROM documents WHERE id = ?1",
                    [document],
                    |row| row.get(0),
                )
                .map_err(internal)?;
            sources.insert(source);
        }
        for source in &sources {
            let (privacy, scope): (String, String) = conn
                .query_row(
                    "SELECT privacy_class, scope FROM sources WHERE id = ?1",
                    [source],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(internal)?;
            if privacy != "normal" {
                return Err(denied());
            }
            match serde_json::from_str::<SourceScope>(&scope).map_err(internal)? {
                SourceScope::AllCalls => {}
                SourceScope::Limited { call_types, people } => {
                    if calls.is_empty()
                        && !call_types.iter().any(|id| self.call_types.contains(&id.0))
                        && !people.iter().any(|id| self.people.contains(id.as_str()))
                    {
                        return Err(denied());
                    }
                    for call in &calls {
                        let call_type: String = conn
                            .query_row("SELECT call_type FROM calls WHERE id = ?1", [call], |row| {
                                row.get(0)
                            })
                            .map_err(internal)?;
                        let mut speakers = conn.prepare(
                            "SELECT person_id FROM speakers WHERE call_id = ?1 AND person_id IS NOT NULL",
                        ).map_err(internal)?;
                        let names = speakers
                            .query_map([call], |row| row.get::<_, String>(0))
                            .map_err(internal)?;
                        let named: BTreeSet<_> =
                            names.collect::<Result<_, _>>().map_err(internal)?;
                        if !call_types.iter().any(|id| id.0 == call_type)
                            && !people.iter().any(|id| named.contains(id.as_str()))
                        {
                            return Err(denied());
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn call_policy(conn: &Connection, call: &str) -> Result<Option<()>, CoreError> {
    let stored: Option<(String, String)> = conn
        .query_row(
            "SELECT privacy_class, mode_used FROM calls WHERE id = ?1",
            [call],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(internal)?;
    match stored
        .as_ref()
        .map(|(class, mode)| (class.as_str(), mode.as_str()))
    {
        Some(("normal", "local_only" | "sensitive_local") | ("sensitive", _)) => Err(denied()),
        Some(("normal", "cloud" | "cloud_redacted" | "switched_to_local")) => Ok(Some(())),
        Some(_) => Err(internal("unrecognized external call policy")),
        None => Ok(None),
    }
}

pub(crate) fn privacy(conn: &Connection) -> Result<(PrivacyMode, bool), CoreError> {
    let stored: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'privacy'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(internal)?;
    let Some(stored) = stored else {
        let defaults = crate::settings::default_settings().privacy;
        return Ok((defaults.mode, defaults.pseudonymise_names));
    };
    let value: Value = serde_json::from_str(&stored).map_err(internal)?;
    let mode = serde_json::from_value(value["mode"].clone()).map_err(internal)?;
    let pseudonyms = value
        .get("pseudonymise_names")
        .map(|field| {
            field
                .as_bool()
                .ok_or_else(|| internal("unrecognized name redaction setting"))
        })
        .transpose()?
        .unwrap_or(false);
    Ok((mode, pseudonyms))
}

pub(super) fn denied() -> CoreError {
    CoreError::new(ErrorCode::PermissionDenied, "external access refused")
}

tokio::task_local! {
    pub(super) static DELETE_OPERATION: String;
}

// @cpt-flow:cpt-noter-flow-core-external-mcp-delete:p1
pub(crate) fn delete_calls(
    store: &noter_db::Store,
    grant: &noter_protocol::ExternalGrantId,
    ids: Vec<String>,
    meta: noter_db::ChangeMeta,
) -> Result<Vec<(String, noter_protocol::ChangeId)>, CoreError> {
    use noter_protocol::model::ExternalGrantLevel;
    let operation = DELETE_OPERATION
        .try_with(Clone::clone)
        .map_err(|_| denied())?;
    let grant_id = grant.clone();
    let audit_grant = grant.clone();
    store.delete_checked(
        "call", "calls", ids, meta,
        // @cpt-begin:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-dispatch
        move |tx, ids| {
            let grant = noter_db::active_grant(tx, &grant_id).map_err(internal)?.ok_or_else(denied)?;
            if grant.access_level != ExternalGrantLevel::Delete || privacy(tx)?.0 == PrivacyMode::LocalOnly {
                return Err(denied());
            }
            for id in ids {
                if call_policy(tx, id)?.is_none() {
                    return Err(CoreError::new(ErrorCode::NotFound, "call not found"));
                }
            }
            Ok(())
        },
        // @cpt-end:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-dispatch
        // @cpt-begin:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-commit
        move |tx, deleted| {
            let mode = match privacy(tx)?.0 {
                PrivacyMode::CloudAllowed => "cloud_allowed",
                PrivacyMode::CloudRedacted => "cloud_redacted",
                PrivacyMode::LocalOnly => return Err(denied()),
            };
            for (call, change) in deleted {
                tx.execute(
                    "INSERT INTO external_mcp_delete_evidence
                     (operation_id, grant_id, change_id, call_id, access_level, privacy_mode, privacy_class, sensitive)
                     VALUES (?1, ?2, ?3, ?4, 'delete', ?5, 'normal', 0)",
                    noter_db::rusqlite::params![operation, audit_grant.as_str(), change.as_str(), call, mode],
                ).map_err(internal)?;
            }
            Ok(())
        },
        // @cpt-end:cpt-noter-flow-core-external-mcp-delete:p1:inst-delete-commit
    )
}
