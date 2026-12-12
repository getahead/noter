use std::collections::BTreeSet;

use noter_protocol::model::SourceScope;
use noter_protocol::{internal, CoreError, ErrorCode, PrivacyMode};
use serde_json::Value;

use super::{Connection, OptionalExtension};

const ASK_THREAD_TURNS: &str =
    "SELECT CASE WHEN a.id IS NULL THEN t.scope ELSE a.scope END, a.citations,
     a.found IS NULL AND coalesce(a.answer_md, '') <> '', coalesce(a.sensitive_skipped, 0)
     FROM ask_threads t LEFT JOIN ask_turns a ON a.thread_id = t.id WHERE t.id = ?1";

const ASK_TURN: &str = "SELECT scope, citations, found IS NULL AND coalesce(answer_md, '') <> '',
     sensitive_skipped FROM ask_turns WHERE id = ?1";

#[derive(Clone, Default)]
pub(super) struct Provenance {
    pub calls: BTreeSet<String>,
    sources: BTreeSet<String>,
    documents: BTreeSet<String>,
    document_sources: BTreeSet<(String, String)>,
    document_chunks: BTreeSet<(String, String)>,
    people: BTreeSet<String>,
    call_types: BTreeSet<String>,
    entities: BTreeSet<(String, String)>,
    ask_threads: BTreeSet<String>,
    scoped_sources: Vec<Self>,
    hidden_counts: bool,
    library_calls: bool,
    proposal_targets: bool,
    ask_ratings: bool,
    candidate_sources: bool,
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
            "items_list" => args["filter"]["call_id"].as_str(),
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
            "person_get" | "person_update" => {
                if let Some(id) = args.get("person_id").and_then(Value::as_str) {
                    provenance.calls.extend(person_calls(conn, id)?);
                    provenance.entities.insert(("person".into(), id.to_owned()));
                }
            }
            "topic_get" | "topic_rename" => resolve(
                "topic_id",
                "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1",
            )?,
            "topics_merge" => {
                let mut stmt = conn
                    .prepare("SELECT id FROM items WHERE topic_id = ?1 OR topic_id = ?2")
                    .map_err(internal)?;
                if let (Some(source), Some(target)) =
                    (args["source"].as_str(), args["target"].as_str())
                {
                    let items = stmt
                        .query_map([source, target], |row| row.get::<_, String>(0))
                        .map_err(internal)?;
                    for item in items {
                        provenance
                            .calls
                            .extend(item_calls(conn, &item.map_err(internal)?)?);
                    }
                }
            }
            "topics_keep_separate" => {
                let sql = "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1";
                resolve("a", sql)?;
                resolve("b", sql)?;
            }
            _ => {}
        }
        if matches!(
            command,
            "today_get"
                | "ask_scope_presets"
                | "perf_overview"
                | "agents_get"
                | "agent_switched_off_ack"
                | "calls_list"
                | "proposals_list"
                | "search"
        ) || (command == "items_list" && direct_call.is_none())
        {
            // These aggregates read across the library, including summaries without call IDs.
            provenance.library_calls = true;
            provenance.calls.extend(library_calls(conn)?);
        }
        provenance.proposal_targets =
            matches!(command, "today_get" | "proposals_list" | "perf_overview");
        provenance.ask_ratings = command == "perf_overview";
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
                ("turn_id", ASK_TURN)
            };
            if let Some(id) = args.get(field).and_then(Value::as_str) {
                provenance.read_ask_turns(conn, sql, id)?;
            }
        }
        if matches!(
            command,
            "card_pin" | "card_dismiss" | "card_unpin" | "card_rate"
        ) {
            if let Some(id) = args.get("card_id").and_then(Value::as_str) {
                let record: Option<(String, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT call_id, provenance, item_id FROM cards WHERE id = ?1",
                        [id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(internal)?;
                if let Some((call, evidence, item)) = record {
                    if let Some(evidence) = evidence {
                        provenance.inspect_ask_turn(
                            &serde_json::json!({"call_id": call}),
                            &serde_json::from_str(&evidence).map_err(internal)?,
                        );
                    }
                    if let Some(item) = item {
                        provenance.calls.extend(item_calls(conn, &item)?);
                    }
                }
            }
        }
        if let Some((key, _)) = reference {
            if key == "item_id" {
                if let Some(id) = args.get(key).and_then(Value::as_str) {
                    provenance.calls.extend(item_calls(conn, id)?);
                }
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
                self.unresolved |= row.get::<_, bool>(2).map_err(internal)?;
                self.hidden_counts |= row.get::<_, i64>(3).map_err(internal)? > 0;
            } else {
                self.inspect(&scope);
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
            document_sources: cited.document_sources,
            document_chunks: cited.document_chunks,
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
        self.scoped_sources.push(context);
    }

    pub fn inspect_search(&mut self, value: &Value) {
        if let Some(object) = value.as_object() {
            for (section, value) in object {
                if section == "documents" {
                    let mut scope = Self {
                        people: self.people.clone(),
                        call_types: self.call_types.clone(),
                        ..Self::default()
                    };
                    scope.inspect(value);
                    self.scoped_sources.push(scope);
                } else {
                    self.inspect(value);
                }
            }
        }
    }

    pub fn inspect(&mut self, value: &Value) {
        match value {
            Value::Object(object) => {
                if let (Some(Value::String(_)), Some(citations)) =
                    (object.get("turn_id"), object.get("citations"))
                {
                    self.inspect_ask_turn(&value["scope"], citations);
                    self.unresolved |= value["stopped"] == Value::Bool(true)
                        && value["answer_md"]
                            .as_str()
                            .is_some_and(|text| !text.is_empty());
                    self.hidden_counts |=
                        value["sensitive_sources_skipped"].as_u64().unwrap_or(0) > 0;
                    let meta = &value["meta"];
                    if value["scope"]["call_id"].is_null()
                        && ["call_hits", "item_hits"]
                            .into_iter()
                            .any(|key| meta[key].as_u64().unwrap_or(0) != 0)
                    {
                        self.library_calls = true;
                    }
                    if meta["document_hits"].as_u64().unwrap_or(0) != 0 {
                        if let Some(scope) = self.scoped_sources.last_mut() {
                            scope.candidate_sources = true;
                        }
                    }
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
                    if object.contains_key("last_call_at") && object.contains_key("you_owe") {
                        self.entities.insert(("person".into(), id.to_owned()));
                    }
                    if let Some(id) = value["merge_suggestion"]["id"].as_str() {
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
                if let (Some(document), Some(source)) =
                    (value["document_id"].as_str(), value["source_id"].as_str())
                {
                    self.document_sources
                        .insert((document.to_owned(), source.to_owned()));
                }
                if let (Some(document), Some(chunk)) =
                    (value["document_id"].as_str(), value["chunk_id"].as_str())
                {
                    self.document_chunks
                        .insert((document.to_owned(), chunk.to_owned()));
                }
                if let Some(id) = value["topic"]["id"].as_str() {
                    self.entities.insert(("topic".into(), id.to_owned()));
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
                        "topic_id" => {
                            if let Some(id) = value.as_str() {
                                self.entities.insert(("topic".into(), id.to_owned()));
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
        if self.hidden_counts {
            return Err(denied());
        }
        for scope in &self.scoped_sources {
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
        if self.library_calls {
            calls.extend(library_calls(conn)?);
        }
        let mut sources = self.sources.clone();
        if self.candidate_sources {
            let candidates: BTreeSet<String> = conn
                .prepare("SELECT id FROM sources WHERE mode = 'indexed'")
                .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
                .map_err(internal)?;
            sources.extend(candidates);
        }
        let mut entities = self.entities.clone();
        if self.proposal_targets {
            entities.extend(proposal_targets(conn)?);
        }
        if self.ask_ratings {
            let ids: Vec<String> = conn.prepare(
                "SELECT id FROM ask_turns WHERE rating IS NOT NULL AND found = 1 AND citations <> '[]'",
            ).and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
                .map_err(internal)?;
            let mut turns = Self::default();
            for id in ids {
                turns.read_ask_turns(conn, ASK_TURN, &id)?;
            }
            turns.verify(conn, require_rows)?;
        }
        for (kind, id) in &entities {
            let sql = match kind.as_str() {
                "call" => {
                    calls.insert(id.clone());
                    continue;
                }
                "source" => {
                    sources.insert(id.clone());
                    continue;
                }
                "item" => {
                    let references = item_calls(conn, id)?;
                    if references.is_empty() {
                        return Err(internal("unavailable external provenance item"));
                    }
                    calls.extend(references);
                    continue;
                }
                "segment" => "SELECT call_id FROM segments WHERE id = ?1",
                "speaker" => "SELECT call_id FROM speakers WHERE id = ?1",
                "summary" => "SELECT call_id FROM summaries WHERE id = ?1",
                "topic" => "SELECT DISTINCT call_id FROM items WHERE topic_id = ?1",
                "person" => {
                    calls.extend(person_calls(conn, id)?);
                    continue;
                }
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
            if self
                .document_sources
                .iter()
                .any(|(id, expected)| id == document && expected != &source)
            {
                return Err(internal("external document source changed"));
            }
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
        for (document, chunk) in &self.document_chunks {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM doc_chunks WHERE id = ?1 AND document_id = ?2)",
                    [chunk, document],
                    |row| row.get(0),
                )
                .map_err(internal)?;
            if !exists {
                return Err(internal("external citation chunk is unavailable"));
            }
        }
        Ok(())
    }
}

fn proposal_targets(conn: &Connection) -> Result<BTreeSet<(String, String)>, CoreError> {
    conn.prepare(
        "SELECT DISTINCT entity_type, entity_id FROM changes
         WHERE status = 'proposed' AND proposal_kind IS NOT NULL
           AND entity_type IN ('call', 'item', 'segment', 'speaker', 'summary', 'source', 'topic', 'person')",
    ).and_then(|mut stmt| stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
        .map_err(internal)
}

fn item_calls(conn: &Connection, item: &str) -> Result<BTreeSet<String>, CoreError> {
    let mut calls: BTreeSet<String> = conn.prepare(
        "SELECT call_id FROM items WHERE id = ?1
         UNION SELECT carried_from_call_id FROM items WHERE id = ?1 AND carried_from_call_id IS NOT NULL
         UNION SELECT call_id FROM item_spans WHERE item_id = ?1",
    ).and_then(|mut stmt| stmt.query_map([item], |row| row.get(0))?.collect())
        .map_err(internal)?;
    let mut statement = conn
        .prepare_cached(
            "SELECT ref FROM evidence WHERE item_id = ?1 AND source = 'call'
             UNION
             SELECT e.ref FROM items i JOIN evidence e ON e.id = i.closed_by_evidence_id
             WHERE i.id = ?1 AND e.source = 'call'",
        )
        .map_err(internal)?;
    let evidence = statement
        .query_map([item], |row| row.get::<_, String>(0))
        .map_err(internal)?;
    for reference in evidence {
        let reference = reference.map_err(internal)?;
        let span = crate::evidence::span_of(&reference)
            .ok_or_else(|| internal("unavailable external item evidence"))?;
        calls.insert(span.call_id.0);
    }
    Ok(calls)
}

fn library_calls(conn: &Connection) -> Result<BTreeSet<String>, CoreError> {
    conn.prepare("SELECT id FROM calls")
        .and_then(|mut stmt| stmt.query_map([], |row| row.get(0))?.collect())
        .map_err(internal)
}

fn person_calls(conn: &Connection, person: &str) -> Result<BTreeSet<String>, CoreError> {
    conn.prepare(&format!(
        "{} UNION
         SELECT i.call_id FROM items i WHERE i.owner_person_id = ?1
           AND i.kind = 'action_item' AND {}",
        crate::people::THEIR_CALLS,
        crate::people::OPEN
    ))
    .and_then(|mut stmt| stmt.query_map([person], |row| row.get(0))?.collect())
    .map_err(internal)
}

pub(crate) fn verify_person_calls(conn: &Connection, person: &str) -> Result<(), CoreError> {
    Provenance {
        calls: person_calls(conn, person)?,
        ..Provenance::default()
    }
    .verify(conn, true)
}

pub(crate) fn verify_ask_evidence(
    conn: &Connection,
    scope: &noter_protocol::model::AskScope,
    citations: &[noter_protocol::model::Citation],
    hits: &[noter_protocol::Provenance],
    prior: &[noter_protocol::AskTurnId],
) -> Result<(), CoreError> {
    let mut provenance = Provenance::default();
    let scope = serde_json::to_value(scope).map_err(internal)?;
    provenance.inspect_ask_turn(&scope, &serde_json::to_value(citations).map_err(internal)?);
    provenance.inspect_ask_turn(&scope, &serde_json::to_value(hits).map_err(internal)?);
    for id in prior {
        if !provenance.read_ask_turns(conn, ASK_TURN, id.as_str())? {
            return Err(internal("external prior Ask evidence disappeared"));
        }
    }
    provenance.verify(conn, true)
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
