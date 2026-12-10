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
            core.reconcile_terms(ctx).await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::ReconcileTerms,
        Arc::new(TermsJob(Arc::downgrade(core))),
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

impl Core {
    async fn reconcile_terms(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        ctx.checkpoint().await?;
        // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-terms
        let all = self.store().read(terms).map_err(Stop::Failed)?;
        let (mut checked, mut items, mut batches) = (0u32, 0u32, 0u32);
        for term in all {
            checked += 1;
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
                    items += done.value;
                    batches += 1;
                }
                // @cpt-begin:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-return
                let entry = |label: &str, n| CountEntry {
                    label: label.into(),
                    n,
                };
                let counts = vec![
                    entry("terms checked", checked),
                    entry("items proposed", items),
                    entry("proposals", batches),
                ];
                ctx.commit_batch(vec![], counts, None).await?;
                // @cpt-end:cpt-noter-algo-core-maintenance-reconcile:p1:inst-reconcile-return
            }
        }
        Ok(())
    }
}
