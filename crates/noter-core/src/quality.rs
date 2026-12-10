//! Quality and usage rates over the calls an overview selects
//! (`cpt-noter-algo-core-metrics-performance-quality`). Every rate is a 0..1 fraction taken from rows
//! the core already stores; one with nothing to divide by is `None`, never zero. Nothing here reads
//! transcript text, and no rate is inferred from a proxy.

use noter_db::rusqlite::{Connection, Result};
use noter_protocol::model::QualityRate;

const WEEK_MS: i64 = 7 * 86_400_000;

/// The API-key runtimes: the only runs that carry a price.
pub(crate) const API_KEY_RUNTIMES: &str = "('claude_api_key', 'codex_api_key')";

fn rate(metric: &str, hit: i64, of: i64, calls: i64) -> QualityRate {
    let (rate, calls) = if of > 0 {
        (Some((hit as f64 / of as f64) as f32), calls as u32)
    } else {
        (None, 0)
    };
    QualityRate {
        metric: metric.into(),
        rate,
        calls,
    }
}

/// `ids` is the JSON array of selected call ids, `since` the oldest start among them and `now` the
/// injected clock. `calls` counts the calls a rate rests on (proposals belong to no call: they
/// report every selected call).
// @cpt-algo:cpt-noter-algo-core-metrics-performance-quality:p1
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-corrections
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-items
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-proposals
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-handoff
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-limits
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-return
pub(crate) fn rates(
    c: &Connection,
    ids: &str,
    selected: u32,
    since: i64,
    now: i64,
) -> Result<Vec<QualityRate>> {
    let two = |sql: &str, p: &[&dyn noter_db::rusqlite::ToSql]| -> Result<(i64, i64, i64)> {
        c.query_row(sql, p, |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    };
    // Corrected share of confirmed text.
    let (hit, of, calls) = two(
        "SELECT COALESCE(SUM(corrections <> '[]'), 0), COUNT(*), COUNT(DISTINCT call_id) \
         FROM segments WHERE call_id IN (SELECT value FROM json_each(?1))",
        &[&ids],
    )?;
    let corrections = rate("corrections", hit, of, calls);
    // Hand-ticked items judged once their week has passed; the newest tick counts, and a reopen
    // counts when it came within a week of it.
    let (hit, of, calls) = two(
        "WITH t AS (SELECT ch.entity_id AS id, MAX(ch.ts) AS ts FROM changes ch \
                    JOIN items i ON i.id = ch.entity_id \
                    WHERE ch.entity_type = 'item' AND ch.reason = 'item_set_done' AND ch.actor = 'you' \
                      AND ch.status = 'applied' AND i.call_id IN (SELECT value FROM json_each(?1)) \
                    GROUP BY ch.entity_id HAVING MAX(ch.ts) <= ?2 - ?3) \
         SELECT COALESCE(SUM(EXISTS (SELECT 1 FROM changes r WHERE r.entity_type = 'item' \
                  AND r.entity_id = t.id AND r.reason = 'item_reopen' AND r.status = 'applied' \
                  AND r.ts > t.ts AND r.ts <= t.ts + ?3)), 0), COUNT(*), \
                (SELECT COUNT(DISTINCT call_id) FROM items WHERE id IN (SELECT id FROM t)) FROM t",
        &[&ids, &now, &WEEK_MS],
    )?;
    let reopened = rate("reopened", hit, of, calls);
    // One proposal per batch; only decided ones are in the denominator.
    let (hit, of, _) = two(
        "WITH p AS (SELECT COALESCE(batch_id, id) AS b, MAX(status = 'applied') AS ok \
                    FROM changes WHERE proposal_kind IS NOT NULL AND status IN ('applied', 'rejected') \
                      AND ts >= ?1 GROUP BY 1) \
         SELECT COALESCE(SUM(ok), 0), COUNT(*), 0 FROM p",
        &[&since],
    )?;
    let proposals = rate("proposals_accepted", hit, of, i64::from(selected));
    // The thumbs on a cited answer are the recorded citation decision (`ask_rate`, PRD 12); an
    // unrated answer is no decision. Answers belong to no call, so the period bounds them.
    let (hit, of, _) = two(
        "SELECT COALESCE(SUM(rating = 'helpful'), 0), COUNT(*), 0 FROM ask_turns \
         WHERE rating IS NOT NULL AND found = 1 AND citations <> '[]' AND asked_at >= ?1",
        &[&since],
    )?;
    let citations = rate("citations_accepted", hit, of, i64::from(selected));
    // Handoff prompts used without a user edit, over items that have a generated prompt.
    let (hit, of, calls) = two(
        "WITH g AS (SELECT DISTINCT p.item_id AS id FROM prompt_versions p JOIN items i ON i.id = p.item_id \
                    WHERE p.kind = 'generated' AND i.call_id IN (SELECT value FROM json_each(?1))) \
         SELECT COALESCE(SUM(NOT EXISTS (SELECT 1 FROM prompt_versions e WHERE e.item_id = g.id \
                  AND e.kind = 'user_edit')), 0), COUNT(*), \
                (SELECT COUNT(DISTINCT call_id) FROM items WHERE id IN (SELECT id FROM g)) FROM g",
        &[&ids],
    )?;
    let prompt = rate("prompt_use", hit, of, calls);
    Ok(vec![corrections, reopened, proposals, citations, prompt])
}
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-return
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-limits
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-handoff
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-proposals
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-items
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-corrections

/// The counts and per-agent / per-runtime figures that have no `PerfOverview` field, as the brief's
/// "Quality and usage" section; empty when there is nothing to say.
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-cards
// @cpt-begin:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-models
pub(crate) fn notes(c: &Connection, ids: &str) -> Result<String> {
    let mut out = String::new();
    // Provenance: a propagation is one batch, and only the user's own actions are corrections.
    let (renames, edited, undone): (i64, i64, i64) = c.query_row(
        "SELECT (SELECT COUNT(DISTINCT COALESCE(batch_id, id)) FROM changes WHERE entity_type = 'speaker' \
                 AND actor = 'you' AND field = 'name' AND status = 'applied'), \
                (SELECT COUNT(*) FROM items WHERE review_state = 'accepted' AND generated_text IS NOT NULL \
                 AND call_id IN (SELECT value FROM json_each(?1))), \
                (SELECT COUNT(DISTINCT COALESCE(batch_id, id)) FROM changes WHERE status = 'undone' AND actor <> 'you')",
        [ids],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if renames + edited + undone > 0 {
        out.push_str(&format!(
            "- Speaker renames: {renames}; items edited on accept: {edited}; automated changes undone: {undone}.\n"
        ));
    }
    let mut q = c.prepare(
        "SELECT k.agent, a.call_type, SUM(k.rating = 'up'), SUM(k.rating = 'down'), \
                SUM(k.outcome = 'dismissed'), SUM(k.outcome = 'pinned'), SUM(k.used), COUNT(*) \
         FROM cards k JOIN calls a ON a.id = k.call_id \
         WHERE k.state <> 'queued' AND k.call_id IN (SELECT id FROM calls \
               WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY started_at DESC LIMIT 20) \
         GROUP BY k.agent_id, a.call_type ORDER BY k.agent, a.call_type",
    )?;
    let cards = q.query_map([ids], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            [2, 3, 4, 5, 6, 7].map(|i| r.get::<_, i64>(i).unwrap_or(0)),
        ))
    })?;
    for card in cards {
        let (agent, kind, [up, down, dismissed, pinned, used, shown]) = card?;
        out.push_str(&format!(
            "- Cards, {agent} in {kind} calls (last 20): {shown} shown; {up} up, {down} down, {dismissed} dismissed, {pinned} pinned, {used} used.\n"
        ));
    }
    let mut q = c.prepare(&format!(
        "SELECT runtime_choice, COUNT(*), SUM(tokens_in), SUM(tokens_out), SUM(schema_ok = 0), \
                SUM(CASE WHEN runtime_choice IN {API_KEY_RUNTIMES} THEN cost_usd END) \
         FROM llm_runs WHERE call_id IN (SELECT value FROM json_each(?1)) GROUP BY runtime_choice \
         ORDER BY runtime_choice"
    ))?;
    let runs = q.query_map([ids], |r| {
        Ok((
            r.get::<_, String>(0)?,
            [1, 2, 3, 4].map(|i| r.get::<_, i64>(i).unwrap_or(0)),
            r.get::<_, Option<f64>>(5)?,
        ))
    })?;
    for run in runs {
        let (runtime, [n, tin, tout, failed], cost) = run?;
        let price = cost.map_or(String::new(), |c| format!(", ${c:.2}"));
        out.push_str(&format!(
            "- Runs on {runtime}: {n} ({failed} failed), {tin} tokens in, {tout} out{price}.\n"
        ));
    }
    Ok(out)
}
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-models
// @cpt-end:cpt-noter-algo-core-metrics-performance-quality:p1:inst-quality-cards
