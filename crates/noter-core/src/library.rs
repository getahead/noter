//! The Library: the call list, the call record, edits of a call's title and type, the call types
//! and deleting calls for good, over the rows capture writes (`calls`, `segments`, `speakers`,
//! `marks`, `gaps`, `call_tags`).

use std::collections::HashMap;
use std::path::Path;

use noter_db::rusqlite::types::Value as Sql;
use noter_db::rusqlite::{params_from_iter, Connection, OptionalExtension, Row};
use noter_db::{Mutation, StoreState};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::CommandCtx;
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::{json, Value};

use crate::settings::invalid;
use crate::{internal, lock, object, Core};

/// The call types Noter ships (D-25); the ids are the fixture's.
const BUILT_IN_TYPES: [&str; 8] = [
    "one_on_one",
    "standup",
    "planning",
    "presentation_demo",
    "cross_team",
    "vendor",
    "interview",
    "incident",
];

/// Their names as DESIGN writes them (1:1, Cross-team), one per type on every surface (issue 1055).
const BUILT_IN_LABELS: [&str; 8] = [
    "1:1",
    "Standup",
    "Planning",
    "Presentation/Demo",
    "Cross-team",
    "Vendor",
    "Interview",
    "Incident",
];

/// Capture writes this type for a call nobody classified yet; it is listed on calls and filters
/// but is not a choice (`call_types_list`).
const UNCLASSIFIED: &str = "unclassified";

const DEFAULT_PAGE: u32 = 100;
const MAX_PAGE: u32 = 500;

/// Call folders whose files could not be removed after their rows went; retried at the next start.
const PENDING_FILE: &str = "audio/.pending-delete";

/// A `calls` row as stored.
struct Stored {
    id: String,
    rev: u32,
    started_at: i64,
    ended_at: Option<i64>,
    title: String,
    call_type: String,
    platform: Option<String>,
    privacy_class: String,
    status: String,
    outputs_status: String,
    archive_status: String,
    audio_retention_until: Option<i64>,
    audio_deleted: bool,
    audio_not_stored: bool,
    mode_used: String,
    audio_deleted_at: Option<i64>,
    /// What a stopped call recorded, pauses excluded (written at Stop).
    recorded_ms: Option<i64>,
}

const STORED: &str = "c.id, c.rev, c.started_at, c.ended_at, c.title, c.call_type, c.platform, \
    c.privacy_class, c.status, c.outputs_status, c.archive_status, c.audio_retention_until, \
    c.audio_deleted, c.audio_not_stored, c.mode_used, c.audio_deleted_at, c.recorded_ms";

fn stored(r: &Row<'_>) -> noter_db::rusqlite::Result<Stored> {
    Ok(Stored {
        id: r.get(0)?,
        rev: r.get(1)?,
        started_at: r.get(2)?,
        ended_at: r.get(3)?,
        title: r.get(4)?,
        call_type: r.get(5)?,
        platform: r.get(6)?,
        privacy_class: r.get(7)?,
        status: r.get(8)?,
        outputs_status: r.get(9)?,
        archive_status: r.get(10)?,
        audio_retention_until: r.get(11)?,
        audio_deleted: r.get(12)?,
        audio_not_stored: r.get(13)?,
        mode_used: r.get(14)?,
        audio_deleted_at: r.get(15)?,
        recorded_ms: r.get(16)?,
    })
}

/// A stored snake_case word as its protocol enum.
pub(crate) fn word<T: serde::de::DeserializeOwned>(text: String) -> noter_db::rusqlite::Result<T> {
    serde_json::from_value(Value::String(text)).map_err(|e| {
        noter_db::rusqlite::Error::FromSqlConversionFailure(
            0,
            noter_db::rusqlite::types::Type::Text,
            Box::new(e),
        )
    })
}

pub(crate) fn lang_of(code: String) -> Lang {
    match code.as_str() {
        "en" => Lang::En,
        "ru" => Lang::Ru,
        "de" => Lang::De,
        _ => Lang::Other { code },
    }
}

pub(crate) fn lang_code(lang: &Lang) -> String {
    match lang {
        Lang::En => "en".into(),
        Lang::Ru => "ru".into(),
        Lang::De => "de".into(),
        Lang::Other { code } => code.clone(),
    }
}

/// The speakers a call shows: the archive pass once it exists, the live one until then.
pub(crate) const SHOWN_PASS: &str =
    "(CASE WHEN EXISTS (SELECT 1 FROM speakers WHERE call_id = ?1 AND pass = 'archive') \
    THEN 'archive' ELSE 'live' END)";

/// Days the audio is kept under the stored retention setting (30 until one is saved); 0 for
/// forever and never store.
fn retention_days(c: &Connection) -> noter_db::rusqlite::Result<u32> {
    let stored: Option<String> = c
        .query_row("SELECT value FROM settings WHERE key = 'audio'", [], |r| {
            r.get(0)
        })
        .optional()?;
    let word = stored
        .and_then(|v| serde_json::from_str::<serde_json::Value>(&v).ok())
        .and_then(|v| v["retention"].as_str().map(String::from));
    Ok(match word.as_deref() {
        Some("days7") => 7,
        Some("days90") => 90,
        Some("forever" | "never_store") => 0,
        _ => 30,
    })
}

/// An item a call still has open: not done or handed off, and not rejected in review.
const OPEN_ITEM: &str = "i.status = 'open' AND i.review_state != 'rejected'";

#[derive(Default)]
struct RowDetails {
    languages: Vec<Lang>,
    unnamed_speakers: u32,
    tags: Vec<String>,
    open_items: u32,
    participants: Vec<PersonChip>,
    invited_ids: Vec<PersonId>,
    invited_guests: Vec<String>,
    review_waiting: u32,
}

// @cpt-algo:cpt-noter-algo-core-library-calls-row:p1
fn assemble(
    c: &Connection,
    s: Stored,
    now: i64,
    retention_days: u32,
) -> noter_db::rusqlite::Result<CallRow> {
    let details = details_of(c, &s.id)?;
    assemble_with_details(s, now, retention_days, details)
}

fn details_of(c: &Connection, call_id: &str) -> noter_db::rusqlite::Result<RowDetails> {
    // @cpt-begin:cpt-noter-algo-core-library-calls-row:p1:inst-row-derive
    let query = noter_retrieval::spoken_languages_sql("s.call_id = ?1");
    let languages = c
        .prepare(&format!("{query} ORDER BY first_at, lang"))?
        .query_map([call_id], |r| r.get::<_, String>(1).map(lang_of))?
        .collect::<Result<Vec<_>, _>>()?;
    let unnamed_speakers: u32 = c.query_row(
        &format!(
            "SELECT count(*) FROM speakers
             WHERE call_id = ?1 AND person_id IS NULL AND n IS NOT NULL AND pass = {SHOWN_PASS}"
        ),
        [call_id],
        |r| r.get(0),
    )?;
    let mut tags = c.prepare("SELECT tag FROM call_tags WHERE call_id = ?1 ORDER BY tag_norm")?;
    let tags = tags
        .query_map([call_id], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let open_items: u32 = c.query_row(
        &format!("SELECT count(*) FROM items i WHERE i.call_id = ?1 AND {OPEN_ITEM}"),
        [call_id],
        |r| r.get(0),
    )?;
    // @cpt-end:cpt-noter-algo-core-library-calls-row:p1:inst-row-derive
    // @cpt-begin:cpt-noter-algo-core-library-calls-row:p1:inst-row-later
    let mut people = RowDetails::default();
    read_call_people(c, &[call_id.to_owned()], |_, chip, invited| {
        people.add_person(chip, invited)
    })?;
    read_guests(c, &[call_id.to_owned()], |_, name| {
        people.invited_guests.push(name)
    })?;
    let review_waiting: u32 = c.query_row(
        "SELECT count(*) FROM items WHERE call_id = ?1 AND review_state = 'suggested'",
        [call_id],
        |r| r.get(0),
    )?;
    // @cpt-end:cpt-noter-algo-core-library-calls-row:p1:inst-row-later
    Ok(RowDetails {
        languages,
        unnamed_speakers,
        tags,
        open_items,
        review_waiting,
        ..people
    })
}

impl RowDetails {
    fn add_person(&mut self, chip: PersonChip, invited: bool) {
        if invited {
            self.invited_ids.push(chip.id.clone());
        }
        self.participants.push(chip);
    }
}

fn read_guests(
    c: &Connection,
    ids: &[String],
    mut add: impl FnMut(String, String),
) -> noter_db::rusqlite::Result<()> {
    let query = format!(
        "SELECT call_id, display_name FROM unconfirmed_guests
         WHERE call_id IN ({}) ORDER BY call_id, display_name, id",
        crate::util::marks(ids.len())
    );
    for row in c
        .prepare(&query)?
        .query_map(params_from_iter(ids.iter()), |r| Ok((r.get(0)?, r.get(1)?)))?
    {
        let (call, name) = row?;
        add(call, name);
    }
    Ok(())
}

fn read_call_people(
    c: &Connection,
    ids: &[String],
    mut add: impl FnMut(String, PersonChip, bool),
) -> noter_db::rusqlite::Result<()> {
    let marks = crate::util::marks(ids.len());
    let query = format!(
        "SELECT call_id, id, display_name, short_name, is_you, invited_only
             FROM call_people_labels WHERE call_id IN ({marks}) ORDER BY call_id, id"
    );
    for row in c
        .prepare(&query)?
        .query_map(params_from_iter(ids.iter()), |r| {
            let display_name: String = r.get(2)?;
            Ok((
                r.get::<_, String>(0)?,
                PersonChip {
                    id: PersonId::new(r.get::<_, String>(1)?),
                    display_name: display_name.clone(),
                    short_name: r.get(3)?,
                    initials: crate::people::initials_of(&display_name),
                    is_you: r.get(4)?,
                },
                r.get::<_, bool>(5)?,
            ))
        })?
    {
        let (id, chip, invited) = row?;
        add(id, chip, invited);
    }
    Ok(())
}

// @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-assemble
fn details_for_calls(
    c: &Connection,
    call_ids: &[String],
) -> noter_db::rusqlite::Result<HashMap<String, RowDetails>> {
    const BATCH: usize = 400;
    let mut details: HashMap<String, RowDetails> = call_ids
        .iter()
        .map(|id| (id.clone(), RowDetails::default()))
        .collect();

    for ids in call_ids.chunks(BATCH) {
        let marks = crate::util::marks(ids.len());
        let languages = noter_retrieval::spoken_languages_sql(&format!("s.call_id IN ({marks})"));
        let query = format!("{languages} ORDER BY call_id, first_at, lang");
        for row in c
            .prepare(&query)?
            .query_map(params_from_iter(ids.iter()), |r| {
                Ok((r.get::<_, String>(0)?, lang_of(r.get(1)?)))
            })?
        {
            let (id, lang) = row?;
            details.entry(id).or_default().languages.push(lang);
        }

        let shown_pass = SHOWN_PASS.replace("?1", "s.call_id");
        let query = format!(
            "SELECT s.call_id, count(*) FROM speakers s
             WHERE s.call_id IN ({marks}) AND s.person_id IS NULL AND s.n IS NOT NULL
               AND s.pass = {shown_pass}
             GROUP BY s.call_id"
        );
        for row in c
            .prepare(&query)?
            .query_map(params_from_iter(ids.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
            })?
        {
            let (id, count) = row?;
            details.entry(id).or_default().unnamed_speakers = count;
        }

        let query = format!(
            "SELECT call_id, tag FROM call_tags WHERE call_id IN ({marks})
             ORDER BY call_id, tag_norm"
        );
        for row in c
            .prepare(&query)?
            .query_map(params_from_iter(ids.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
        {
            let (id, tag) = row?;
            details.entry(id).or_default().tags.push(tag);
        }

        let query = format!(
            "SELECT call_id,
                    sum(CASE WHEN status = 'open' AND review_state != 'rejected' THEN 1 ELSE 0 END),
                    sum(CASE WHEN review_state = 'suggested' THEN 1 ELSE 0 END)
             FROM items WHERE call_id IN ({marks}) GROUP BY call_id"
        );
        for row in c
            .prepare(&query)?
            .query_map(params_from_iter(ids.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, u32>(2)?,
                ))
            })?
        {
            let (id, open_items, review_waiting) = row?;
            let row = details.entry(id).or_default();
            row.open_items = open_items;
            row.review_waiting = review_waiting;
        }

        read_guests(c, ids, |id, name| {
            details.entry(id).or_default().invited_guests.push(name)
        })?;
        read_call_people(c, ids, |id, chip, invited| {
            details.entry(id).or_default().add_person(chip, invited)
        })?;
    }

    Ok(details)
}
// @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-assemble

fn assemble_with_details(
    s: Stored,
    now: i64,
    retention_days: u32,
    details: RowDetails,
) -> noter_db::rusqlite::Result<CallRow> {
    // @cpt-begin:cpt-noter-algo-core-library-calls-row:p1:inst-row-fields
    let row = CallRow {
        id: CallId::new(s.id),
        rev: Rev(s.rev),
        title: s.title,
        call_type: CallTypeId(s.call_type),
        started_at: TimestampMs(s.started_at),
        // What it recorded once stopped; a call still recording lasts until the clock's now (and
        // `live_length` gives it its recorded time); older calls, end minus start.
        duration_ms: DurationMs(
            s.recorded_ms
                .unwrap_or(s.ended_at.unwrap_or(now) - s.started_at)
                .clamp(0, u32::MAX.into()) as u32,
        ),
        platform: s
            .platform
            .map(|name| crate::call_platform::display_name("", &name)),
        invited_ids: details.invited_ids,
        invited_guests: details.invited_guests,
        participants: details.participants,
        unnamed_speakers: details.unnamed_speakers,
        languages: details.languages,
        tags: details.tags,
        privacy: word(s.privacy_class)?,
        status: word(s.status)?,
        outputs: word(s.outputs_status)?,
        archive: word(s.archive_status)?,
        audio_kept_until: s.audio_retention_until.map(TimestampMs),
        audio_deleted: s.audio_deleted,
        audio_deleted_at: s.audio_deleted_at.map(TimestampMs),
        audio_retention_days: retention_days,
        open_items: details.open_items,
        review_waiting: details.review_waiting,
    };
    // @cpt-end:cpt-noter-algo-core-library-calls-row:p1:inst-row-fields
    // @cpt-begin:cpt-noter-algo-core-library-calls-row:p1:inst-row-return
    Ok(row)
    // @cpt-end:cpt-noter-algo-core-library-calls-row:p1:inst-row-return
}

fn select_call(c: &Connection, id: &str) -> noter_db::rusqlite::Result<Option<Stored>> {
    c.query_row(
        &format!("SELECT {STORED} FROM calls c WHERE c.id = ?1"),
        [id],
        stored,
    )
    .optional()
}

pub(crate) use noter_retrieval::day_number;

/// What the list's `WHERE` clause needs, with its bound values (`?1` is the clock's now).
pub(crate) struct Where {
    pub(crate) sql: String,
    pub(crate) params: Vec<Sql>,
}

impl Where {
    pub(crate) fn bind(&mut self, v: impl Into<Sql>) -> String {
        self.params.push(v.into());
        format!("?{}", self.params.len())
    }

    pub(crate) fn bind_all<T: Into<Sql>>(&mut self, values: impl IntoIterator<Item = T>) -> String {
        let marks: Vec<String> = values.into_iter().map(|v| self.bind(v)).collect();
        marks.join(", ")
    }
}

/// How a sort orders the rows: its key expression, whether it runs downward.
fn order_of(sort: CallSort) -> (&'static str, bool) {
    match sort {
        CallSort::Newest => ("c.started_at", true),
        CallSort::Oldest => ("c.started_at", false),
        CallSort::Longest => (
            "COALESCE(c.recorded_ms, COALESCE(c.ended_at, ?1) - c.started_at)",
            true,
        ),
        CallSort::Title => ("c.title COLLATE NOCASE", false),
    }
}

/// A page cursor: the last row's sort key and id.
pub(crate) fn cursor_of(key: Value, id: &str) -> Cursor {
    Cursor(json!([key, id]).to_string())
}

pub(crate) fn parse_cursor(c: &Cursor) -> Result<(Sql, String), CoreError> {
    let bad = || invalid("page.cursor", ValidationRule::InvalidFormat);
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(&c.0) else {
        return Err(bad());
    };
    match parts.as_slice() {
        [Value::Number(n), Value::String(id)] => {
            Ok((Sql::Integer(n.as_i64().ok_or_else(bad)?), id.clone()))
        }
        [Value::String(k), Value::String(id)] => Ok((Sql::Text(k.clone()), id.clone())),
        _ => Err(bad()),
    }
}

impl Core {
    pub(crate) fn ready(&self) -> Result<(), CoreError> {
        if self.store().state() == StoreState::Ready {
            Ok(())
        } else {
            Err(CoreError::new(
                ErrorCode::NotReady,
                "the core is still starting",
            ))
        }
    }

    // @cpt-flow:cpt-noter-flow-core-library-calls-list:p1
    // @cpt-dod:cpt-noter-dod-core-library-calls-read:p1
    pub(crate) fn list_calls(&self, args: CallsListArgs) -> Result<Page<CallRow>, CoreError> {
        let mut page = self.list_calls_stored(args)?;
        page.rows = page.rows.into_iter().map(|r| self.live_length(r)).collect();
        Ok(page)
    }

    fn list_calls_stored(&self, args: CallsListArgs) -> Result<Page<CallRow>, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-call
        self.ready()?;
        // @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-call
        // @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-validate
        let now = self.deps.clock.now().0;
        let mut w = Where {
            sql: String::new(),
            params: vec![Sql::Integer(now)],
        };
        // `?1` (the clock's now) is always bound, so every statement must mention it.
        let mut clauses: Vec<String> = vec!["?1 IS NOT NULL".into()];
        let f = &args.filter;
        if !f.call_types.is_empty() {
            let known = self.call_types_now().call_types;
            for t in &f.call_types {
                if t.0 != UNCLASSIFIED && !known.iter().any(|k| k.id == *t) {
                    return Err(invalid("filter.call_types", ValidationRule::InvalidFormat));
                }
            }
            let marks = w.bind_all(f.call_types.iter().map(|t| t.0.clone()));
            clauses.push(format!("c.call_type IN ({marks})"));
        }
        if !f.languages.is_empty() {
            let marks = w.bind_all(f.languages.iter().map(lang_code));
            clauses.push(noter_retrieval::spoken_language_filter(&marks));
        }
        if !f.tags.is_empty() {
            let marks = w.bind_all(f.tags.iter().map(|t| t.to_lowercase()));
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM call_tags t WHERE t.call_id = c.id AND t.tag_norm IN ({marks}))"
            ));
        }
        if !f.people.is_empty() {
            let marks = w.bind_all(f.people.iter().map(|p| p.0.clone()));
            clauses.push(format!(
                "EXISTS (SELECT 1 FROM speakers p WHERE p.call_id = c.id AND p.person_id IN ({marks}))"
            ));
        }
        // The two local midnight boundaries can have different UTC offsets.
        let day = |d: &Option<LocalDate>, field: &str| match d {
            None => Ok(None),
            Some(d) => day_number(d)
                .map(Some)
                .ok_or_else(|| invalid(field, ValidationRule::InvalidFormat)),
        };
        let (from, to) = (day(&f.from, "filter.from")?, day(&f.to, "filter.to")?);
        if from.zip(to).is_some_and(|(from, to)| from > to) {
            return Err(invalid("filter.to", ValidationRule::OutOfRange));
        }
        if let Some(from) = from {
            let mark = w.bind(self.local_time().start(from));
            clauses.push(format!("c.started_at >= {mark}"));
        }
        if let Some(to) = to {
            let mark = w.bind(self.local_time().start(to + 1));
            clauses.push(format!("c.started_at < {mark}"));
        }
        if let Some(open) = f.has_open_items {
            let not = if open { "" } else { "NOT " };
            clauses.push(format!(
                "{not}EXISTS (SELECT 1 FROM items i WHERE i.call_id = c.id AND {OPEN_ITEM})"
            ));
        }
        w.sql = clauses.join(" AND ");
        let limit = args.page.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE) as usize;
        let after = args.page.cursor.as_ref().map(parse_cursor).transpose()?;
        // @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-validate
        let (key, down) = order_of(args.sort);
        self.store().read(|c| {
            let retention_days = retention_days(c)?;
            // @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-select
            let total: u32 = c.query_row(
                &format!("SELECT count(*) FROM calls c WHERE {}", w.sql),
                params_from_iter(w.params.iter()),
                |r| r.get(0),
            )?;
            let mut page = Where {
                sql: w.sql.clone(),
                params: w.params.clone(),
            };
            if let Some((k, id)) = after {
                let (k, id) = (page.bind(k), page.bind(id));
                let op = if down { "<" } else { ">" };
                page.sql = format!(
                    "{} AND ({key} {op} {k} OR ({key} = {k} AND c.id {op} {id}))",
                    page.sql
                );
            }
            let dir = if down { "DESC" } else { "ASC" };
            let sql = format!(
                "SELECT {STORED}, {key} FROM calls c WHERE {} ORDER BY {key} {dir}, c.id {dir} LIMIT {}",
                page.sql,
                limit + 1
            );
            let mut stmt = c.prepare(&sql)?;
            let mut rows = stmt
                .query_map(params_from_iter(page.params.iter()), |r| {
                    Ok((stored(r)?, r.get::<_, Sql>(17)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            // @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-select
            let more = rows.len() > limit;
            rows.truncate(limit);
            let next_cursor = match (more, rows.last()) {
                (true, Some((s, k))) => Some(cursor_of(
                    match k {
                        Sql::Integer(i) => json!(i),
                        Sql::Text(t) => json!(t),
                        _ => Value::Null,
                    },
                    &s.id,
                )),
                _ => None,
            };
            // @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-assemble
            let call_ids = rows.iter().map(|(s, _)| s.id.clone()).collect::<Vec<_>>();
            let mut details = details_for_calls(c, &call_ids)?;
            let rows = rows
                .into_iter()
                .map(|(s, _)| {
                    let row_details = details.remove(&s.id).unwrap_or_default();
                    assemble_with_details(s, now, retention_days, row_details)
                })
                .collect::<Result<Vec<_>, _>>()?;
            // @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-assemble
            // @cpt-begin:cpt-noter-flow-core-library-calls-list:p1:inst-list-return
            Ok(Page {
                rows,
                next_cursor,
                total: Some(total),
            })
            // @cpt-end:cpt-noter-flow-core-library-calls-list:p1:inst-list-return
        })
    }

    // @cpt-flow:cpt-noter-flow-core-library-calls-get:p1
    pub(crate) fn get_call(&self, args: CallIdArgs) -> Result<CallDetail, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-library-calls-get:p1:inst-get-call
        self.ready()?;
        let now = self.deps.clock.now().0;
        let id = args.call_id.0;
        let folder = self.audio_dir().join(&id).display().to_string();
        // @cpt-end:cpt-noter-flow-core-library-calls-get:p1:inst-get-call
        let found = self.store().read(|c| {
            // @cpt-begin:cpt-noter-flow-core-library-calls-get:p1:inst-get-select
            let Some(s) = select_call(c, &id)? else {
                return Ok(None);
            };
            let calendar_event_id: Option<String> = c.query_row(
                "SELECT calendar_event_id FROM calls WHERE id = ?1",
                [&id],
                |r| r.get(0),
            )?;
            let (mode_used, audio_not_stored) = (word(s.mode_used.clone())?, s.audio_not_stored);
            let call = assemble(c, s, now, retention_days(c)?)?;
            let speakers = speakers_of(c, &id)?;
            let call_id = CallId::new(&id);
            let marks = crate::transcript::marks_of(c, &call_id)?;
            let gaps = crate::transcript::gaps_of(c, &call_id)?;
            // The first saved call supplies the notification opt-in banner (D68).
            let calls: u32 = c.query_row("SELECT count(*) FROM calls", [], |r| r.get(0))?;
            Ok(Some((
                CallDetail {
                    call,
                    archive_rerun: None,
                    calendar_event: None,
                    speakers,
                    marks,
                    gaps,
                    mode_used,
                    audio_not_stored,
                    first_recorded_call: calls == 1,
                    folder,
                },
                calendar_event_id,
            )))
            // @cpt-end:cpt-noter-flow-core-library-calls-get:p1:inst-get-select
        })?;
        // @cpt-begin:cpt-noter-flow-core-library-calls-get:p1:inst-get-missing
        // @cpt-begin:cpt-noter-flow-core-library-calls-get:p1:inst-get-return
        let (mut detail, calendar_event_id) = found
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "this call no longer exists"))?;
        detail.calendar_event = calendar_event_id.and_then(|id| {
            self.start_event(None, Some(&CalendarEventId(id)), detail.call.started_at.0)
        });
        detail.call = self.live_length(detail.call);
        detail.archive_rerun = self.jobs.archive_rerun_run(&detail.call.id)?;
        Ok(detail)
        // @cpt-end:cpt-noter-flow-core-library-calls-get:p1:inst-get-return
        // @cpt-end:cpt-noter-flow-core-library-calls-get:p1:inst-get-missing
    }

    // @cpt-flow:cpt-noter-flow-core-library-calls-update:p1
    // @cpt-dod:cpt-noter-dod-core-library-calls-edit:p1
    pub(crate) fn update_call(
        &self,
        ctx: &CommandCtx,
        args: CallUpdateArgs,
    ) -> Result<CallMutation, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-call
        self.ready()?;
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-call
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-validate
        let mut values: Vec<(&'static str, Value)> = vec![];
        if let Some(title) = &args.title {
            let title = title.trim();
            if title.is_empty() {
                return Err(invalid("title", ValidationRule::Required));
            }
            values.push(("title", json!(title)));
            values.push(("title_pending", json!(0)));
        }
        if let Some(kind) = &args.call_type {
            if !self
                .call_types_now()
                .call_types
                .iter()
                .any(|t| t.id == *kind)
            {
                return Err(invalid("call_type", ValidationRule::InvalidFormat));
            }
            values.push(("call_type", json!(kind.0.as_str())));
        }
        if values.is_empty() {
            return Err(invalid("title", ValidationRule::Required));
        }
        let id = args.call_id.0;
        // The write path inserts a row it does not find, so a missing call is refused first.
        let exists = self
            .store()
            .read(|c| select_call(c, &id).map(|s| s.is_some()))?;
        if !exists {
            return Err(CoreError::new(
                ErrorCode::NotFound,
                "this call no longer exists",
            ));
        }
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-validate
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-write
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-conflict
        let written = self.store().write(
            Mutation {
                entity_type: "call",
                table: "calls",
                id: id.clone(),
                base_rev: Some(args.rev),
                bump_rev: true,
                values,
            },
            self.change_meta(ctx, "Changed call info".into(), "call_update"),
        )?;
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-conflict
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-write
        let now = self.deps.clock.now().0;
        let call = self
            .store()
            .read(|c| {
                select_call(c, &id)?
                    .map(|s| assemble(c, s, now, retention_days(c)?))
                    .transpose()
            })?
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "this call no longer exists"))?;
        let call = self.live_length(call);
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-emit
        self.emit_entity_changed(&EntityChanged::Call { call: call.clone() });
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-emit
        // @cpt-begin:cpt-noter-flow-core-library-calls-update:p1:inst-update-return
        Ok(CallMutation {
            call,
            change_id: written.change_id,
        })
        // @cpt-end:cpt-noter-flow-core-library-calls-update:p1:inst-update-return
    }

    /// A call still recording lasts as long as it has recorded (pauses excluded), as its clocks say,
    /// not the wall-clock time since it started (issues 1077, 1081).
    pub(crate) fn live_length(&self, mut row: CallRow) -> CallRow {
        let capture = self.capture_for_reader(self.capture_now());
        let live = matches!(
            capture.phase,
            CapturePhase::Recording | CapturePhase::Paused
        );
        if live && capture.call_id.as_ref() == Some(&row.id) {
            row.duration_ms = capture.recorded_ms;
        }
        row
    }

    /// The call as the Library shows it, `None` when it is gone.
    pub(crate) fn call_row(&self, id: &str) -> Result<Option<CallRow>, CoreError> {
        let now = self.deps.clock.now().0;
        let row = self.store().read(|c| {
            let retention_days = retention_days(c)?;
            select_call(c, id)?
                .map(|s| assemble(c, s, now, retention_days))
                .transpose()
        })?;
        Ok(row.map(|r| self.live_length(r)))
    }

    // @cpt-flow:cpt-noter-flow-core-library-calls-types:p2
    pub(crate) fn call_types_now(&self) -> CallTypeList {
        // @cpt-begin:cpt-noter-flow-core-library-calls-types:p2:inst-types-call
        // @cpt-begin:cpt-noter-flow-core-library-calls-types:p2:inst-types-read
        let mut call_types: Vec<CallTypeInfo> = BUILT_IN_TYPES
            .iter()
            .zip(BUILT_IN_LABELS)
            .map(|(id, label)| CallTypeInfo {
                id: CallTypeId((*id).into()),
                label: label.into(),
                builtin: true,
                skill_path: format!("skills/{id}/SKILL.md"),
            })
            .collect();
        let skills = self.data_dir.join("skills");
        let mut user: Vec<_> = std::fs::read_dir(&skills)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                plain_id(n)
                    && n != UNCLASSIFIED
                    // Role skills, not a call type (core-agents).
                    && n != "roles"
                    && !BUILT_IN_TYPES.contains(&n.as_str())
                    && n.bytes().all(|b| !b.is_ascii_uppercase())
            })
            .collect();
        user.sort();
        for id in user {
            let file = skills.join(&id).join("SKILL.md");
            // An unreadable folder is left out and logged; the built-in list is always returned.
            if std::fs::read(&file).is_err() {
                self.log(object(
                    json!({ "level": "warn", "module": "library", "code": "skill_unreadable" }),
                ));
                continue;
            }
            call_types.push(CallTypeInfo {
                label: id.replace('_', " "),
                id: CallTypeId(id),
                builtin: false,
                skill_path: file.to_string_lossy().into_owned(),
            });
        }
        // @cpt-end:cpt-noter-flow-core-library-calls-types:p2:inst-types-read
        // @cpt-begin:cpt-noter-flow-core-library-calls-types:p2:inst-types-return
        CallTypeList { call_types }
        // @cpt-end:cpt-noter-flow-core-library-calls-types:p2:inst-types-return
        // @cpt-end:cpt-noter-flow-core-library-calls-types:p2:inst-types-call
    }

    // @cpt-flow:cpt-noter-flow-core-library-calls-delete:p1
    // @cpt-dod:cpt-noter-dod-core-library-calls-delete:p1
    pub(crate) fn delete_calls(
        &self,
        ctx: &CommandCtx,
        args: CallsDeleteArgs,
    ) -> Result<DeleteResult, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-call
        self.ready()?;
        let mut ids: Vec<String> = args.call_ids.into_iter().map(|id| id.0).collect();
        ids.sort();
        ids.dedup();
        // @cpt-end:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-call
        // @cpt-begin:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-live
        {
            let app = lock(&self.app);
            let live = matches!(
                app.capture.phase,
                CapturePhase::Starting
                    | CapturePhase::Recording
                    | CapturePhase::Paused
                    | CapturePhase::Failed
            );
            if live
                && app
                    .capture
                    .call_id
                    .as_ref()
                    .is_some_and(|c| ids.contains(&c.0))
            {
                return Err(CoreError::new(
                    ErrorCode::AlreadyRecording,
                    "a call being recorded cannot be deleted; stop it first",
                ));
            }
        }
        // @cpt-end:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-live
        let prompt_files = self.store().read(|c| {
            let mut paths = Vec::new();
            for id in &ids {
                let mut q = c.prepare("SELECT i.call_id, pv.file_path FROM prompt_versions pv JOIN items i ON i.id = pv.item_id WHERE i.call_id = ?1")?;
                paths.extend(q.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()?);
            }
            Ok(paths)
        })?;
        // @cpt-begin:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-run
        // @cpt-begin:cpt-noter-algo-core-library-calls-delete:p1:inst-del-for
        // @cpt-begin:cpt-noter-algo-core-library-calls-delete:p1:inst-del-tx
        let meta = self.change_meta(ctx, "Deleted a call".into(), "calls_delete");
        let deleted = if let noter_protocol::ipc::Caller::External { grant_id } = &ctx.caller {
            crate::mcp::external_policy::delete_calls(self.store(), grant_id, ids, meta)?
        } else {
            self.store().delete("call", "calls", ids, meta)?
        };
        if self.store().incremental_vacuum().is_err() {
            self.log(object(json!({
                "level": "warn",
                "module": "library",
                "code": "incremental_vacuum_failed"
            })));
        }
        // @cpt-end:cpt-noter-algo-core-library-calls-delete:p1:inst-del-tx
        let deleted_ids: std::collections::HashSet<_> =
            deleted.iter().map(|(id, _)| id.as_str()).collect();
        for (id, relative) in prompt_files {
            if !deleted_ids.contains(id.as_str()) {
                continue;
            }
            let path = Path::new(&relative);
            if !path.starts_with("handoffs")
                || !path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return Err(internal("stored handoff prompt path is invalid"));
            }
            if let Err(error) = std::fs::remove_file(self.data_dir.join(path)) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(internal(error));
                }
            }
        }
        for (id, _) in &deleted {
            // @cpt-begin:cpt-noter-algo-core-library-calls-delete:p1:inst-del-files
            // @cpt-begin:cpt-noter-algo-core-library-calls-delete:p1:inst-del-catch
            if !remove_call_files(&self.audio_dir(), id) {
                self.log(object(
                    json!({ "level": "warn", "module": "library", "code": "audio_not_removed", "id": id }),
                ));
                note_pending(&self.data_dir, id);
            }
            // @cpt-end:cpt-noter-algo-core-library-calls-delete:p1:inst-del-catch
            // @cpt-end:cpt-noter-algo-core-library-calls-delete:p1:inst-del-files
        }
        // @cpt-end:cpt-noter-algo-core-library-calls-delete:p1:inst-del-for
        // @cpt-end:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-run
        // @cpt-begin:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-emit
        for (id, _) in &deleted {
            self.emit_entity_changed(&EntityChanged::Removed {
                kind: EntityKind::Call,
                id: id.clone(),
            });
        }
        // @cpt-end:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-emit
        // @cpt-begin:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-return
        // @cpt-begin:cpt-noter-algo-core-library-calls-delete:p1:inst-del-return
        Ok(DeleteResult {
            deleted: deleted.len() as u32,
        })
        // @cpt-end:cpt-noter-algo-core-library-calls-delete:p1:inst-del-return
        // @cpt-end:cpt-noter-flow-core-library-calls-delete:p1:inst-delete-return
    }

    /// Removes the call folders an earlier delete could not remove (their rows are long gone).
    pub(crate) fn retry_audio_removals(&self) {
        let file = self.data_dir.join(PENDING_FILE);
        let Ok(text) = std::fs::read_to_string(&file) else {
            return;
        };
        let left: Vec<&str> = text
            .lines()
            .filter(|id| !id.is_empty() && !remove_call_files(&self.audio_dir(), id))
            .collect();
        let _ = if left.is_empty() {
            std::fs::remove_file(&file)
        } else {
            std::fs::write(&file, left.join("\n") + "\n")
        };
    }
}

/// Call ids come from stored rows, but they are spliced into a path: only plain ones.
fn plain_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Removes `audio/<call_id>/`; `true` when it is gone (or never was).
fn remove_call_files(audio_dir: &Path, id: &str) -> bool {
    if !plain_id(id) {
        return true;
    }
    let dir = audio_dir.join(id);
    match std::fs::symlink_metadata(&dir) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => std::fs::remove_dir_all(&dir).is_ok(),
    }
}

fn note_pending(data_dir: &Path, id: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join(PENDING_FILE))
    {
        let _ = writeln!(f, "{id}");
    }
}

/// Speakers of a call use the same current-pass mapping as transcript events.
pub(crate) fn speakers_of(
    c: &Connection,
    call_id: &str,
) -> noter_db::rusqlite::Result<Vec<SpeakerView>> {
    let mut speakers = crate::transcript::speaker_views(c, &CallId::new(call_id))?;
    for speaker in &mut speakers {
        let id = speaker.id.as_str();
        speaker.segment_count = c.query_row(
            "SELECT count(*) FROM segments WHERE speaker_id = ?1",
            [id],
            |r| r.get(0),
        )?;
        if !matches!(speaker.label, SpeakerLabel::You) {
            speaker.sample = c
                .query_row(
                    "SELECT t0_ms, t1_ms FROM segments WHERE speaker_id = ?1 ORDER BY t0_ms LIMIT 1",
                    [id],
                    |r| Ok(TimeSpan {
                        call_id: CallId::new(call_id),
                        channel: None,
                        t0_ms: OffsetMs(r.get(0)?),
                        t1_ms: OffsetMs(r.get(1)?),
                    }),
                )
                .optional()?;
        }
    }
    Ok(speakers)
}
