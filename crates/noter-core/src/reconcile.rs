//! Retroactive reconciliation (`cpt-noter-algo-core-maintenance-reconcile`): earlier items that
//! still use a glossary term's Latin, Cyrillic or spoken variant come back as one `apply_term`
//! proposal per term. Nothing is applied here: the proposals are the owning feature's to decide,
//! an item the user edited is never proposed, and a candidate already proposed, applied or
//! rejected is not proposed again.

use std::sync::{Arc, Weak};

use noter_db::rusqlite::Connection;
use noter_db::Logged;
use noter_jobs::{BoxFuture, JobHandler, RunCtx, Stop, BATCH_MAX};
use noter_protocol::model::{CountEntry, JobKind};
use noter_protocol::CoreError;

use crate::Core;

struct TermsJob(Weak<Core>);

impl JobHandler for TermsJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            core.reconcile(ctx).await
        })
    }
}

struct ReDeriveJob(Weak<Core>);

impl JobHandler for ReDeriveJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            core.re_derive(ctx).await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::ReconcileTerms,
        Arc::new(TermsJob(Arc::downgrade(core))),
    );
    core.jobs.register(
        JobKind::ReDerive,
        Arc::new(ReDeriveJob(Arc::downgrade(core))),
    );
}

struct Term {
    id: String,
    term: String,
    variants: Vec<String>,
}

/// An item whose text would read `after` with the term in place of its variants.
struct Candidate {
    id: String,
    before: String,
    after: String,
}

fn list(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

fn terms(c: &Connection) -> noter_db::rusqlite::Result<Vec<Term>> {
    c.prepare(
        "SELECT id, term, variants_latin, variants_cyrillic, spoken_forms FROM glossary ORDER BY id",
    )?
    .query_map([], |r| {
        let term: String = r.get(1)?;
        let mut variants: Vec<String> = [2, 3, 4]
            .into_iter()
            .flat_map(|i| r.get::<_, String>(i).map(|j| list(&j)).unwrap_or_default())
            .filter(|v| !v.trim().is_empty() && !v.eq_ignore_ascii_case(&term))
            .collect();
        // Longest first, so a variant inside a longer one is not replaced on its own.
        variants.sort_by_key(|v| std::cmp::Reverse(v.chars().count()));
        Ok(Term {
            id: r.get(0)?,
            term,
            variants,
        })
    })?
    .collect()
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// `text` with every whole-word, case-insensitive occurrence of a variant replaced by `term`;
/// `None` when nothing was replaced.
fn replace_variants(text: &str, term: &str, variants: &[String]) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let (mut i, mut changed) = (0, false);
    while i < chars.len() {
        let hit = variants.iter().find_map(|v| {
            let v: Vec<char> = v.chars().collect();
            let end = i + v.len();
            let same = end <= chars.len()
                && chars[i..end]
                    .iter()
                    .zip(&v)
                    .all(|(a, b)| fold(*a) == fold(*b));
            let before = i == 0 || !chars[i - 1].is_alphanumeric();
            let after = end >= chars.len() || !chars[end].is_alphanumeric();
            (same && before && after).then_some(v.len())
        });
        match hit {
            Some(n) => {
                out.push_str(term);
                i += n;
                changed = true;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    changed.then_some(out)
}

/// Items never edited by the user (`generated_text` is kept only once the text is edited) that
/// use a variant and have no proposal for this very change in any state.
fn candidates(c: &Connection, term: &Term) -> noter_db::rusqlite::Result<Vec<Candidate>> {
    let mut found = vec![];
    let mut stmt =
        c.prepare("SELECT id, text FROM items WHERE generated_text IS NULL ORDER BY id")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, before) = row?;
        let Some(after) = replace_variants(&before, &term.term, &term.variants) else {
            continue;
        };
        let known: i64 = c.query_row(
            "SELECT count(*) FROM changes WHERE proposal_kind = 'apply_term'
               AND entity_type = 'item' AND entity_id = ?1 AND field = 'text' AND after = ?2",
            [&id, &after],
            |r| r.get(0),
        )?;
        if known == 0 {
            found.push(Candidate { id, before, after });
        }
    }
    Ok(found)
}

/// What one run found, as the run row's counts (numbers only, never text).
#[derive(Default)]
struct Counts {
    terms: u32,
    items: u32,
    proposals: u32,
    references: u32,
    voices: u32,
}

impl Counts {
    fn entries(&self) -> Vec<CountEntry> {
        let entry = |label: &str, n| CountEntry {
            label: label.into(),
            n,
        };
        vec![
            entry("terms checked", self.terms),
            entry("items proposed", self.items),
            entry("references proposed", self.references),
            entry("voices proposed", self.voices),
            entry("proposals", self.proposals),
        ]
    }
}

/// The project prefixes (`OST` of `OST-12`) the user already links items to: only a key of such
/// a project is taken for an issue reference, so `ISO-27001` or `SHA-256` are not.
fn known_projects(c: &Connection) -> noter_db::rusqlite::Result<Vec<String>> {
    let keys: Vec<String> = c
        .prepare("SELECT DISTINCT linked_issue_key FROM items WHERE linked_issue_key <> ''")?
        .query_map([], |r| r.get(0))?
        .collect::<noter_db::rusqlite::Result<_>>()?;
    let mut projects: Vec<String> = keys
        .iter()
        .filter_map(|k| k.split_once('-').map(|(p, _)| p.to_owned()))
        .collect();
    projects.sort();
    projects.dedup();
    Ok(projects)
}

/// The issue keys of `text` that belong to one of `projects`: `PROJ-123` as a whole word.
fn keys_in(text: &str, projects: &[String]) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut keys = vec![];
    for project in projects {
        let p: Vec<char> = project.chars().collect();
        let mut i = 0;
        while i + p.len() + 2 <= chars.len() {
            let at = chars[i..i + p.len()] == p[..]
                && (i == 0 || !chars[i - 1].is_alphanumeric())
                && chars[i + p.len()] == '-';
            if at {
                let digits: String = chars[i + p.len() + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                let end = i + p.len() + 1 + digits.len();
                if !digits.is_empty() && (end == chars.len() || !chars[end].is_alphanumeric()) {
                    keys.push(format!("{project}-{digits}"));
                }
            }
            i += 1;
        }
    }
    keys
}

/// Items the user never linked to an issue that name a key of a known project, by key. An
/// item with a link of its own is the user's and is never proposed, nor is a candidate with a
/// proposal for the same link in any state.
fn reference_candidates(
    c: &Connection,
) -> noter_db::rusqlite::Result<std::collections::BTreeMap<String, Vec<String>>> {
    let projects = known_projects(c)?;
    let mut found: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    if projects.is_empty() {
        return Ok(found);
    }
    let mut stmt = c.prepare(
        "SELECT id, text FROM items WHERE linked_issue_key IS NULL OR linked_issue_key = '' ORDER BY id",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, text) = row?;
        let Some(key) = keys_in(&text, &projects).into_iter().next() else {
            continue;
        };
        let known: i64 = c.query_row(
            "SELECT count(*) FROM changes WHERE proposal_kind = 'relink_reference'
               AND entity_type = 'item' AND entity_id = ?1 AND field = 'linked_issue_key'
               AND after = ?2",
            [&id, &key],
            |r| r.get(0),
        )?;
        if known == 0 {
            found.entry(key).or_default().push(id);
        }
    }
    Ok(found)
}

impl Core {
    /// Re-derives what an owning service can rebuild on demand: each finished call's chunks and
    /// their vectors, from its transcript.
    // Topics and person statistics have no on-demand service (issues #1543, #1544): out of scope.
    async fn re_derive(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-derived
        ctx.checkpoint().await?;
        let calls: Vec<String> = self
            .store()
            .read(|c| {
                c.prepare("SELECT id FROM calls WHERE status = 'ready' ORDER BY started_at, id")?
                    .query_map([], |r| r.get(0))?
                    .collect()
            })
            .map_err(Stop::Failed)?;
        let total = calls.len().max(1) as f32;
        let (mut done, mut chunks) = (0u32, 0u32);
        for id in calls {
            let indexed = self.rechunk(ctx, &noter_protocol::CallId::new(id)).await?;
            done += 1;
            chunks += indexed.chunks as u32;
            let entry = |label: &str, n| CountEntry {
                label: label.into(),
                n,
            };
            let counts = vec![entry("calls re-chunked", done), entry("chunks", chunks)];
            ctx.commit_batch(vec![], counts, Some(done as f32 / total))
                .await?;
        }
        // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-derived
        Ok(())
    }

    async fn reconcile(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        let mut counts = Counts::default();
        self.terms_pass(ctx, &mut counts).await?;
        self.references_pass(ctx, &mut counts).await?;
        self.people_pass(ctx, &mut counts).await?;
        // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-return
        ctx.commit_batch(vec![], counts.entries(), Some(1.0)).await
        // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-return
    }

    /// Stages one `name_speaker` proposal for a past voice: the person and how it was named,
    /// written only when accepted and only while the speaker is still unnamed.
    // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-people
    pub(crate) fn stage_voice(
        &self,
        candidate: &crate::profiles::VoiceCandidate,
        mut meta: noter_db::ChangeMeta,
    ) -> Result<bool, CoreError> {
        meta.summary = "Proposed naming a past voice".into();
        meta.reason = if candidate.attended {
            "Its voice matches an opted-in voice profile and the person was on the invite"
        } else {
            "Its voice matches an opted-in voice profile"
        }
        .into();
        meta.undoable = true;
        let (speaker, person) = (candidate.speaker.clone(), candidate.person.clone());
        let written = self
            .store()
            .write_proposed(meta, "name_speaker", move |tx| {
                // Rechecked in the writer: a name given meanwhile is never overwritten.
                let unnamed: bool = tx
                    .query_row(
                        "SELECT person_id IS NULL FROM speakers WHERE id = ?1",
                        [&speaker],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                if !unnamed {
                    return Err(CoreError::new(
                        noter_protocol::ErrorCode::Conflict,
                        "named meanwhile",
                    ));
                }
                let row = |field: &str, after: &str| Logged {
                    entity_type: "speaker",
                    entity_id: speaker.clone(),
                    field: Some(field.into()),
                    before: None,
                    after: Some(after.into()),
                    delta: None,
                };
                Ok((
                    (),
                    vec![row("person_id", &person), row("named_by", "voice_profile")],
                ))
            });
        Ok(written.is_ok())
    }
    // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-people

    /// One `relink_reference` proposal per issue key: the items that name it, linked to it only
    /// when accepted.
    async fn references_pass(&self, ctx: &mut RunCtx, counts: &mut Counts) -> Result<(), Stop> {
        ctx.checkpoint().await?;
        let by_key = self
            .store()
            .read(reference_candidates)
            .map_err(Stop::Failed)?;
        for (key, ids) in by_key {
            for batch in ids.chunks(BATCH_MAX) {
                ctx.checkpoint().await?;
                let mut meta = ctx
                    .change_meta("Proposed the issue link for earlier items")
                    .ok_or(Stop::Cancelled)?;
                meta.reason = "The items name the issue but are not linked to it".into();
                meta.undoable = true;
                let (key_now, ids) = (key.clone(), batch.to_vec());
                let written = self
                    .store()
                    .write_proposed(meta, "relink_reference", move |tx| {
                        // Rechecked in the writer: an item linked meanwhile is left alone.
                        let mut logged = vec![];
                        for id in ids {
                            let link: Option<Option<String>> = tx
                                .query_row(
                                    "SELECT linked_issue_key FROM items WHERE id = ?1",
                                    [&id],
                                    |r| r.get(0),
                                )
                                .ok();
                            if link.is_some_and(|l| l.as_deref().unwrap_or("").is_empty()) {
                                logged.push(Logged {
                                    entity_type: "item",
                                    entity_id: id,
                                    field: Some("linked_issue_key".into()),
                                    before: None,
                                    after: Some(key_now.clone()),
                                    delta: None,
                                });
                            }
                        }
                        if logged.is_empty() {
                            return Err(CoreError::new(
                                noter_protocol::ErrorCode::Conflict,
                                "nothing left to propose",
                            ));
                        }
                        Ok((logged.len() as u32, logged))
                    });
                if let Ok(done) = written {
                    counts.references += done.value;
                    counts.proposals += 1;
                }
                ctx.commit_batch(vec![], counts.entries(), None).await?;
            }
        }
        Ok(())
    }

    /// The people step: unnamed past voices that match an opted-in profile, proposed for naming.
    async fn people_pass(&self, ctx: &mut RunCtx, counts: &mut Counts) -> Result<(), Stop> {
        ctx.checkpoint().await?;
        let found = self.voice_candidates().map_err(Stop::Failed)?;
        for candidate in found {
            ctx.checkpoint().await?;
            let meta = ctx
                .change_meta("Proposed naming a past voice")
                .ok_or(Stop::Cancelled)?;
            if self.stage_voice(&candidate, meta).map_err(Stop::Failed)? {
                counts.voices += 1;
                counts.proposals += 1;
            }
            ctx.commit_batch(vec![], counts.entries(), None).await?;
        }
        Ok(())
    }

    async fn terms_pass(&self, ctx: &mut RunCtx, counts: &mut Counts) -> Result<(), Stop> {
        ctx.checkpoint().await?;
        // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-terms
        let all = self.store().read(terms).map_err(Stop::Failed)?;
        for term in all {
            counts.terms += 1;
            let found = {
                let term = Term {
                    id: term.id.clone(),
                    term: term.term.clone(),
                    variants: term.variants.clone(),
                };
                self.store()
                    .read(move |c| candidates(c, &term))
                    .map_err(Stop::Failed)?
            };
            // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-terms
            for batch in found.chunks(BATCH_MAX) {
                ctx.checkpoint().await?;
                let mut meta = ctx
                    .change_meta("Proposed the term for earlier items")
                    .ok_or(Stop::Cancelled)?;
                meta.reason = "Earlier items still use a variant of the term".into();
                // Accepting the proposal is the user's change, and it can be undone.
                meta.undoable = true;
                let (id, name) = (term.id.clone(), term.term.clone());
                let rows: Vec<(String, String, String)> = batch
                    .iter()
                    .map(|c| (c.id.clone(), c.before.clone(), c.after.clone()))
                    .collect();
                // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-propose
                // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-boundary
                let written = self.store().write_proposed(meta, "apply_term", move |tx| {
                    // Rechecked in the writer: an item edited since it was read is left alone.
                    let mut logged = vec![Logged {
                        entity_type: "glossary",
                        entity_id: id,
                        field: Some("term".into()),
                        before: Some(name.clone()),
                        after: Some(name),
                        delta: None,
                    }];
                    for (item, before, after) in rows {
                        let now: Option<(String, Option<String>)> = tx
                            .query_row(
                                "SELECT text, generated_text FROM items WHERE id = ?1",
                                [&item],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .ok();
                        if now
                            .as_ref()
                            .is_some_and(|(t, g)| *t == before && g.is_none())
                        {
                            logged.push(Logged {
                                entity_type: "item",
                                entity_id: item,
                                field: Some("text".into()),
                                before: Some(before),
                                after: Some(after),
                                delta: None,
                            });
                        }
                    }
                    let n = logged.len() as u32 - 1;
                    if n == 0 {
                        return Err(CoreError::new(
                            noter_protocol::ErrorCode::Conflict,
                            "nothing left to propose",
                        ));
                    }
                    Ok((n, logged))
                });
                // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-boundary
                // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-propose
                // Every candidate edited meanwhile: the next run looks again.
                if let Ok(done) = written {
                    counts.items += done.value;
                    counts.proposals += 1;
                }
                ctx.commit_batch(vec![], counts.entries(), None).await?;
            }
        }
        Ok(())
    }
}
