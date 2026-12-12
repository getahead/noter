//! FEATURE cpt-noter-feature-core-agents: the council registry, role skills, runtime status and
//! council modes per call type. Every read is one snapshot, so the next live tick sees a
//! committed configuration; an in-flight tick keeps the one it read.

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use noter_db::rusqlite::{self, Connection, OptionalExtension};
use noter_db::{Insert, Logged, Mutation};
use noter_protocol::error::{RuntimeUnavailableReason, ValidationRule};
use noter_protocol::ipc::CommandCtx;
use noter_protocol::model::*;
use noter_protocol::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::{internal, invalid, lock, Core};

const COLUMNS: &str = "id, rev, name, badge, builtin, template, skill_path, skill_md, skill_rev, \
     runtime, model, effort, tools, call_types, budget_share, enabled, ord, switched_off_call_types, \
     switch_acks";

/// Role skills live under the data folder, one directory per agent id (never a user name).
const ROLES: &str = "skills/roles";

/// Tools an agent may hold: the core's read-only noter-mcp tools. Writing tools stay with the
/// router and the proposal flow, so an agent can never bypass either.
const PERMITTED_TOOLS: [&str; 7] = [
    "mcp__noter__search_calls",
    "mcp__noter__search_documents",
    "mcp__noter__get_transcript_span",
    "mcp__noter__get_person",
    "mcp__noter__get_decisions",
    "mcp__noter__get_open_items",
    "mcp__noter__get_screen_context",
];

/// The local two-agent policy for calls that must stay on this Mac (PRD › Routing policy).
const LOCAL_AGENTS: [&str; 2] = ["agt_teamlead", "agt_architect"];

/// The largest skill file Choose File… takes.
const MAX_SKILL_BYTES: u64 = 256 * 1024;

/// D4 counts the last ten calls of a type.
const SWITCH_OFF_CALLS: u16 = 10;

struct Role {
    id: &'static str,
    name: &'static str,
    badge: &'static str,
    budget_share: u8,
    skill: &'static str,
}

/// The six built-in roles (PRD › Role council). Their shares add up to 82 %, leaving room for
/// added agents.
const BUILT_IN: [Role; 6] = [
    Role {
        id: "pm",
        badge: "target",
        name: "Product manager",
        budget_share: 14,
        skill: "# Product manager\n\nRead the call as a sceptical product manager. Watch scope, user value, success measures and decisions made without data. Raise a card only when the call would miss something without it.\n",
    },
    Role {
        id: "designer",
        badge: "paintbrush",
        name: "Designer",
        budget_share: 12,
        skill: "# Designer\n\nRead the call as a sceptical designer. Watch user flows, edge states, accessibility and promises the interface cannot keep. Raise a card only when the call would miss something without it.\n",
    },
    Role {
        id: "backend",
        badge: "server.rack",
        name: "Backend engineer",
        budget_share: 14,
        skill: "# Backend engineer\n\nRead the call as a sceptical backend engineer. Watch data models, failure modes, migrations, load and hidden coupling. Raise a card only when the call would miss something without it.\n",
    },
    Role {
        id: "frontend",
        badge: "macwindow",
        name: "Frontend engineer",
        budget_share: 12,
        skill: "# Frontend engineer\n\nRead the call as a sceptical frontend engineer. Watch states the UI must show, performance, browser and platform limits. Raise a card only when the call would miss something without it.\n",
    },
    Role {
        id: "teamlead",
        badge: "person.2",
        name: "Teamlead",
        budget_share: 12,
        skill: "# Teamlead\n\nRead the call as a sceptical teamlead. Watch owners, dates, capacity, people overloaded or silent, and follow-through on past commitments. Raise a card only when the call would miss something without it.\n",
    },
    Role {
        id: "architect",
        badge: "building.columns",
        name: "Architect",
        budget_share: 18,
        skill: "# Architect\n\nRead the call as a sceptical architect. Watch boundaries, irreversible decisions, consistency with earlier decisions and operational cost. Raise a card only when the call would miss something without it.\n",
    },
];

/// Name, badge and starting skill of each template.
fn template_of(t: AgentTemplate) -> (&'static str, &'static str, &'static str) {
    match t {
        AgentTemplate::SecurityReviewer => ("Security reviewer", "lock.shield", "# Security reviewer\n\nRead the call as a sceptical security reviewer. Watch secrets, access, personal data and threats nobody named. Raise a card only when the call would miss something without it.\n"),
        AgentTemplate::Qa => ("QA", "checkmark.seal", "# QA\n\nRead the call as a sceptical QA engineer. Watch testability, acceptance criteria and the cases nobody will try. Raise a card only when the call would miss something without it.\n"),
        AgentTemplate::Customer => ("Customer", "person.crop.circle", "# Customer\n\nRead the call as the customer would. Watch what they were promised, what they will notice and what they will ask next. Raise a card only when the call would miss something without it.\n"),
        AgentTemplate::Finance => ("Finance", "dollarsign.circle", "# Finance\n\nRead the call as a sceptical finance partner. Watch cost, budget owners, commitments with a price and unclear returns. Raise a card only when the call would miss something without it.\n"),
        AgentTemplate::Blank => ("New agent", "sparkles", "# New agent\n\nDescribe what this agent watches for and when it should raise a card.\n"),
    }
}

/// A logged D4 self-switch-off for one call type (`agents.switched_off_call_types`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SwitchOff {
    call_type: CallTypeId,
    at: i64,
    after_calls: u16,
    /// 0..100: the share of its cards dismissed over those calls.
    #[serde(default)]
    dismissed_pct: u8,
}

/// One `agents` row.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: String,
    rev: u32,
    name: String,
    badge: String,
    builtin: bool,
    template: Option<String>,
    skill_path: String,
    skill_md: String,
    skill_rev: u32,
    runtime: RuntimeChoice,
    model: String,
    effort: Effort,
    tools: Vec<String>,
    call_types: Vec<CallTypeId>,
    budget_share: u8,
    enabled: bool,
    ord: i64,
    switched_off: Vec<SwitchOff>,
    /// The switch-offs (by their `at`) whose notice was shown. Kept apart from
    /// `switched_off_call_types` so the acknowledgement never blocks the switch-off's Undo, and a
    /// later switch-off of the same type gets its own notice.
    switch_acks: Vec<i64>,
    /// 0..1 of its rated output rated useful over its last 20 calls; `None` without ratings.
    useful_share: Option<f32>,
    /// For each switch-off, in `switched_off`'s order, the logged `agent_switch_off` change
    /// History still has, for its Undo.
    switch_changes: Vec<Option<String>>,
}

impl Row {
    /// The shipped text this agent's skill resets to.
    fn default_skill(&self) -> &'static str {
        if self.builtin {
            let slug = self.id.trim_start_matches("agt_");
            return BUILT_IN
                .iter()
                .find(|r| r.id == slug)
                .map_or("", |r| r.skill);
        }
        self.template
            .as_deref()
            .and_then(|t| serde_json::from_value(Value::String(t.into())).ok())
            .map_or("", |t| template_of(t).2)
    }

    fn runs_on(&self, call_type: &CallTypeId) -> bool {
        self.enabled
            && self.call_types.contains(call_type)
            && !self.switched_off.iter().any(|s| &s.call_type == call_type)
    }
}

/// The registry and council modes, read together.
#[derive(Debug, Clone, Default)]
struct Snapshot {
    rows: Vec<Row>,
    modes: HashMap<String, (CouncilMode, CouncilMode)>,
}

/// A replacement may reach disk before its SQLite transaction commits.
#[derive(Serialize, Deserialize)]
struct PendingSkill {
    rev: u32,
    previous: Option<Vec<u8>>,
}

/// Records `body` as the agent's skill version `rev`. A version at or after `rev` belongs to a
/// branch History undid, so the new one replaces it.
fn put_version(
    tx: &rusqlite::Transaction<'_>,
    agent: &str,
    rev: u32,
    kind: SkillVersionKind,
    body: &str,
    now: i64,
) -> Result<(), CoreError> {
    tx.execute(
        "DELETE FROM agent_skill_versions WHERE agent_id = ?1 AND rev >= ?2",
        rusqlite::params![agent, rev],
    )
    .map_err(internal)?;
    tx.execute(
        "INSERT INTO agent_skill_versions (agent_id, rev, kind, body_md, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            agent,
            rev,
            column(&kind).as_str().unwrap_or_default(),
            body,
            now
        ],
    )
    .map_err(internal)?;
    Ok(())
}

/// The stored versions of one agent's skill, newest first, with their bodies. A version above
/// the current revision belongs to a save History undid: hidden, and replaced by the next save.
// @cpt-dbtable:cpt-noter-dbtable-agent-skill-versions:p1
fn read_versions(
    c: &Connection,
    agent: &str,
    current: u32,
) -> rusqlite::Result<Vec<(AgentSkillVersion, String)>> {
    let mut stmt = c.prepare(
        "SELECT rev, kind, created_at, body_md FROM agent_skill_versions
         WHERE agent_id = ?1 AND rev <= ?2 ORDER BY rev DESC",
    )?;
    let rows = stmt.query_map(rusqlite::params![agent, current], |r| {
        let rev: u32 = r.get(0)?;
        Ok((
            AgentSkillVersion {
                rev: Rev(rev),
                kind: word(r.get(1)?)?,
                created_at: TimestampMs(r.get(2)?),
                current: rev == current,
            },
            r.get(3)?,
        ))
    })?;
    rows.collect()
}

fn optional_file(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn stage_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn settle_skill_file(file: &Path, rev: u32) -> Result<(), CoreError> {
    let journal = file.with_extension("md.pending");
    let Some(bytes) = optional_file(&journal).map_err(internal)? else {
        return Ok(());
    };
    let pending: PendingSkill = serde_json::from_slice(&bytes).map_err(internal)?;
    if rev == pending.rev {
        if let Some(previous) = pending.previous {
            let staged = file.with_extension("md.restore.tmp");
            stage_file(&staged, &previous).map_err(internal)?;
            std::fs::rename(&staged, file).map_err(internal)?;
        } else {
            match std::fs::remove_file(file) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(internal(e)),
            }
        }
    }
    std::fs::remove_file(&journal).map_err(internal)
}

fn bad(e: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(e))
}

/// An enum stored as its wire name.
fn word<T: DeserializeOwned>(s: String) -> rusqlite::Result<T> {
    serde_json::from_value(Value::String(s)).map_err(bad)
}

/// A list stored as JSON text.
fn list<T: DeserializeOwned>(s: String) -> rusqlite::Result<T> {
    serde_json::from_str(&s).map_err(bad)
}

/// A value as the column keeps it: enums as their wire name, lists as JSON text.
fn column<T: Serialize>(v: &T) -> Value {
    match serde_json::to_value(v).unwrap_or(Value::Null) {
        s @ Value::String(_) => s,
        other => Value::String(other.to_string()),
    }
}

fn read_rows(c: &Connection) -> rusqlite::Result<Vec<Row>> {
    let mut stmt = c.prepare(&format!("SELECT {COLUMNS} FROM agents ORDER BY ord, id"))?;
    let rows = stmt.query_map([], |r| {
        Ok(Row {
            id: r.get(0)?,
            rev: r.get(1)?,
            name: r.get(2)?,
            badge: r.get(3)?,
            builtin: r.get(4)?,
            template: r.get(5)?,
            skill_path: r.get(6)?,
            skill_md: r.get(7)?,
            skill_rev: r.get(8)?,
            runtime: word(r.get(9)?)?,
            model: r.get(10)?,
            effort: word(r.get(11)?)?,
            tools: list(r.get(12)?)?,
            call_types: list(r.get(13)?)?,
            budget_share: r.get(14)?,
            enabled: r.get(15)?,
            ord: r.get(16)?,
            switched_off: list(r.get(17)?)?,
            switch_acks: list(r.get(18)?)?,
            switch_changes: vec![],
            useful_share: None,
        })
    })?;
    rows.collect()
}

fn read_snapshot(c: &Connection) -> rusqlite::Result<Snapshot> {
    let mut rows = read_rows(c)?;
    // shortcut: review ratings only; add the cards' ratings and `used` here once the `cards`
    // table (core-copilot-cards, 2.28) is on main.
    for row in rows.iter_mut() {
        let (up, rated): (i64, i64) = c.query_row(
            "SELECT ifnull(sum(rating = 'up'), 0), count(rating) FROM (
               SELECT s.rating FROM summaries s JOIN calls c ON c.id = s.call_id
               WHERE s.agent_id = ?1 AND s.kind = 'role_reviews'
               ORDER BY c.started_at DESC LIMIT 20)",
            [&row.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        row.useful_share = (rated > 0).then(|| up as f32 / rated as f32);
    }
    for row in rows.iter_mut().filter(|r| !r.switched_off.is_empty()) {
        // Each switch-off's change: the one that added its call type.
        let mut found = Vec::with_capacity(row.switched_off.len());
        for off in &row.switched_off {
            let needle = format!("\"call_type\":\"{}\"", off.call_type.0);
            found.push(
                c.query_row(
                    "SELECT id FROM changes WHERE entity_type = 'agent' AND entity_id = ?1
                       AND reason = 'agent_switch_off' AND status = 'applied'
                       AND instr(ifnull(json_extract(CAST(delta AS TEXT), '$.switched_off_call_types[1]'), ''), ?2) > 0
                       AND instr(ifnull(json_extract(CAST(delta AS TEXT), '$.switched_off_call_types[0]'), ''), ?2) = 0
                     ORDER BY rowid DESC LIMIT 1",
                    [&row.id, &needle],
                    |r| r.get(0),
                )
                .optional()?,
            );
        }
        row.switch_changes = found;
    }
    let mut stmt = c.prepare("SELECT id, live, post_call FROM council_modes")?;
    let modes = stmt
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, (word(r.get(1)?)?, word(r.get(2)?)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Snapshot { rows, modes })
}

fn not_found() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "agent")
}

fn conflict(current: u32) -> CoreError {
    CoreError::new(ErrorCode::Conflict, "agent changed since its rev").with_detail(
        ErrorDetail::Conflict {
            current_rev: Rev(current),
        },
    )
}

/// The runtime as History names it ("Codex · your ChatGPT account").
fn runtime_label(runtime: RuntimeChoice) -> &'static str {
    match runtime {
        RuntimeChoice::ClaudeApiKey => "Claude Code · Claude API key",
        RuntimeChoice::ClaudeAccount => "Claude Code · your Claude account",
        RuntimeChoice::CodexApiKey => "Codex · Codex API key",
        RuntimeChoice::ChatgptAccount => "Codex · your ChatGPT account",
        RuntimeChoice::Local => "the local model",
    }
}

fn account_runtime(provider: AccountProvider) -> RuntimeChoice {
    match provider {
        AccountProvider::Claude => RuntimeChoice::ClaudeAccount,
        AccountProvider::Chatgpt => RuntimeChoice::ChatgptAccount,
    }
}

/// Whether a runtime can run now, or why not; derived from the credentials view, never stored.
// @cpt-state:cpt-noter-state-core-agents-availability:p1
fn runtime_state(v: &AccountsView, runtime: RuntimeChoice) -> Result<(), RuntimeUnavailableReason> {
    let key = |provider: KeyProvider| match v.keys.iter().find(|k| k.provider == provider) {
        Some(KeyView {
            status: KeyStatus::Configured { .. } | KeyStatus::Verifying,
            ..
        }) => Ok(()),
        Some(KeyView {
            status: KeyStatus::Rejected { reason },
            ..
        }) => Err(*reason),
        _ => Err(RuntimeUnavailableReason::NoKey),
    };
    let account =
        |provider: AccountProvider| match v.accounts.iter().find(|a| a.provider == provider) {
            Some(a) if matches!(a.status, AccountStatus::SignedIn { .. }) => Ok(()),
            Some(a) if !a.cli.installed => Err(RuntimeUnavailableReason::CliMissing),
            _ => Err(RuntimeUnavailableReason::AccountSignedOut),
        };
    match runtime {
        RuntimeChoice::ClaudeApiKey => key(KeyProvider::Anthropic),
        RuntimeChoice::CodexApiKey => key(KeyProvider::Codex),
        RuntimeChoice::ClaudeAccount => account(AccountProvider::Claude),
        RuntimeChoice::ChatgptAccount => account(AccountProvider::Chatgpt),
        RuntimeChoice::Local if v.local.running && !v.local.models.is_empty() => Ok(()),
        RuntimeChoice::Local => Err(RuntimeUnavailableReason::LocalModelNotReady),
    }
}

/// The same tool's other way in: an API key's signed-in account, or an account's key.
fn same_tool(runtime: RuntimeChoice) -> Option<RuntimeChoice> {
    match runtime {
        RuntimeChoice::ClaudeApiKey => Some(RuntimeChoice::ClaudeAccount),
        RuntimeChoice::ClaudeAccount => Some(RuntimeChoice::ClaudeApiKey),
        RuntimeChoice::CodexApiKey => Some(RuntimeChoice::ChatgptAccount),
        RuntimeChoice::ChatgptAccount => Some(RuntimeChoice::CodexApiKey),
        RuntimeChoice::Local => None,
    }
}

/// Every current reason the agent is not running, in order: Disabled, each switched-off call
/// type, then Paused for an unavailable runtime (#1424).
fn reasons_of(row: &Row, v: &AccountsView) -> Vec<AgentStatus> {
    let mut reasons = vec![];
    // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-disable
    if !row.enabled {
        reasons.push(AgentStatus::Disabled);
    }
    // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-disable
    // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-self-off
    for (i, off) in row.switched_off.iter().enumerate() {
        reasons.push(AgentStatus::SwitchedOff {
            call_type: off.call_type.clone(),
            after_calls: off.after_calls,
            dismissed_pct: off.dismissed_pct,
            change_id: row
                .switch_changes
                .get(i)
                .cloned()
                .flatten()
                .map(ChangeId::new),
            acknowledged: row.switch_acks.contains(&off.at),
        });
    }
    // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-self-off
    match runtime_state(v, row.runtime) {
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-enable
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-repair
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-turn-on
        Ok(()) => {}
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-turn-on
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-repair
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-enable
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-enable-paused
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-unavailable
        // @cpt-begin:cpt-noter-state-core-agents-availability:p1:inst-st-turn-on-paused
        // @cpt-begin:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-status
        Err(reason) => reasons.push(AgentStatus::Paused {
            reason,
            // @cpt-begin:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-offer
            // No fix means the UI offers Settings to repair the key, CLI or account.
            fix: same_tool(row.runtime).filter(|r| runtime_state(v, *r).is_ok()),
            // @cpt-end:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-offer
        }),
        // @cpt-end:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-status
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-turn-on-paused
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-unavailable
        // @cpt-end:cpt-noter-state-core-agents-availability:p1:inst-st-enable-paused
    }
    reasons
}

fn view_of(row: &Row, order: usize, v: &AccountsView) -> AgentView {
    let reasons = reasons_of(row, v);
    AgentView {
        id: AgentId::new(row.id.clone()),
        rev: Rev(row.rev),
        name: row.name.clone(),
        badge: row.badge.clone(),
        builtin: row.builtin,
        enabled: row.enabled,
        order: u16::try_from(order).unwrap_or(u16::MAX),
        runtime: row.runtime,
        model: row.model.clone(),
        effort: row.effort,
        tools: row.tools.clone(),
        call_types: row.call_types.clone(),
        budget_share: row.budget_share,
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-status
        status: reasons.first().cloned().unwrap_or(AgentStatus::Ok),
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-status
        reasons,
        skill_path: row.skill_path.clone(),
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-return
        // shortcut: `cards_7d` stays 0 until the `cards` table (core-copilot-cards, 2.28) lands.
        stats: AgentStats {
            cards_7d: 0,
            useful_share: row.useful_share,
        },
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-return
    }
}

// shortcut: a fixed model list per cloud runtime; read it from the CLIs when they report one.
fn models_of(runtime: RuntimeChoice, v: &AccountsView) -> Vec<ModelOption> {
    let option = |id: &str, live_ok: bool| ModelOption {
        id: id.into(),
        label: id.into(),
        live_ok,
    };
    match runtime {
        RuntimeChoice::ClaudeApiKey | RuntimeChoice::ClaudeAccount => vec![
            option("haiku", true),
            option("sonnet", true),
            option("opus", false),
        ],
        RuntimeChoice::CodexApiKey | RuntimeChoice::ChatgptAccount => {
            vec![
                option("gpt-5-codex-mini", true),
                option("gpt-5-codex", false),
            ]
        }
        RuntimeChoice::Local => v.local.models.iter().map(|m| option(m, true)).collect(),
    }
}

const RUNTIMES: [RuntimeChoice; 5] = [
    RuntimeChoice::ClaudeApiKey,
    RuntimeChoice::ClaudeAccount,
    RuntimeChoice::CodexApiKey,
    RuntimeChoice::ChatgptAccount,
    RuntimeChoice::Local,
];

/// Which phase of a call the council runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CouncilPhase {
    Live,
    PostCall,
}

/// One agent as a tick or a post-call review runs it: its view (runtime, model, effort, tools,
/// status) and the skill revision it reads.
#[derive(Debug, Clone, PartialEq)]
pub struct CouncilAgent {
    pub agent: AgentView,
    pub skill_md: String,
    pub skill_rev: Rev,
}

/// The effective council for one call type and phase (`cpt-noter-algo-core-agents-effective`).
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveCouncil {
    /// `Off` when the copilot flag or this phase's mode is off, or no local model is ready for a
    /// call that must stay local: then `agents` is empty.
    pub mode: CouncilMode,
    /// Eligible agents in council order. Fused: the router sends their ordered skills in one
    /// request for one model and effort. Parallel: one session per agent on its own runtime.
    pub agents: Vec<CouncilAgent>,
    /// Assigned agents whose runtime is unavailable; they wait, the council runs without them.
    pub paused: Vec<AgentView>,
    /// Assigned agents muted for this call; left out of `agents`, listed for the copilot status.
    pub muted: Vec<AgentView>,
}

/// What the council needs besides the registry snapshot.
struct Conditions<'a> {
    call_type: &'a CallTypeId,
    phase: CouncilPhase,
    muted: &'a [AgentId],
    local_only: bool,
    flag: bool,
    /// Several agents (`FeatureFlags.council`); off is the single-agent copilot (PM-01, D9).
    council: bool,
    defaults: (CouncilMode, CouncilMode),
}

// @cpt-algo:cpt-noter-algo-core-agents-effective:p1
fn select(snap: &Snapshot, v: &AccountsView, k: &Conditions<'_>) -> EffectiveCouncil {
    // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-off
    let (live, post_call) = snap
        .modes
        .get(k.call_type.0.as_str())
        .copied()
        .unwrap_or(k.defaults);
    let mode = match k.phase {
        CouncilPhase::Live => live,
        CouncilPhase::PostCall => post_call,
    };
    let off = EffectiveCouncil {
        mode: CouncilMode::Off,
        agents: vec![],
        paused: vec![],
        muted: vec![],
    };
    // @cpt-constraint:cpt-noter-constraint-core-copilot-flag:p1
    if !k.flag || mode == CouncilMode::Off {
        return off;
    }
    // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-off
    // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-select
    let assigned = snap
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.runs_on(k.call_type));
    // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-select
    let mut council = EffectiveCouncil {
        mode,
        agents: vec![],
        paused: vec![],
        muted: vec![],
    };
    for (order, row) in assigned {
        if !k.council && !council.agents.is_empty() {
            // Single-agent copilot: the first eligible agent in council order runs alone.
            break;
        }
        let mut agent = view_of(row, order, v);
        if k.muted.iter().any(|m| m.as_str() == row.id) {
            council.muted.push(agent);
            continue;
        }
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-local
        if k.local_only {
            if !LOCAL_AGENTS.contains(&row.id.as_str()) {
                continue;
            }
            if runtime_state(v, RuntimeChoice::Local).is_err() {
                return off;
            }
            agent.runtime = RuntimeChoice::Local;
            agent.model = v
                .local
                .default_model
                .clone()
                .or_else(|| v.local.models.first().cloned())
                .unwrap_or_default();
            agent.status = AgentStatus::Ok;
        } else if runtime_state(v, row.runtime).is_err() {
            // A paused agent is reported, never fails the council.
            council.paused.push(agent);
            continue;
        }
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-local
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-mode
        if k.phase == CouncilPhase::Live {
            // No lookup tools live, in either mode.
            agent.tools.clear();
        }
        council.agents.push(CouncilAgent {
            agent,
            skill_md: row.skill_md.clone(),
            skill_rev: Rev(row.skill_rev),
        });
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-mode
    }
    // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-return
    council
    // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-return
}

/// The column values of a whole row, for a delete that History can undo.
fn row_values(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
) -> rusqlite::Result<Option<Map<String, Value>>> {
    let mut stmt = tx.prepare("SELECT * FROM agents WHERE id = ?1")?;
    let names: Vec<String> = stmt.column_names().map(String::from).collect();
    stmt.query_row([id], |r| {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                Ok((
                    name.clone(),
                    json!([crate::glossary::stored(r.get_ref(i)?), null]),
                ))
            })
            .collect()
    })
    .optional()
}

pub(crate) fn validate_budget_total(tx: &rusqlite::Transaction<'_>) -> Result<(), CoreError> {
    let total: i64 = tx
        .query_row(
            "SELECT COALESCE(SUM(budget_share), 0) FROM agents",
            [],
            |row| row.get(0),
        )
        .map_err(internal)?;
    if total > 100 {
        return Err(invalid("budget_share", ValidationRule::OutOfRange));
    }
    Ok(())
}

/// Switch only the named agents inside the account preference's logged transaction.
pub(crate) fn bind_agents_runtime(
    tx: &rusqlite::Transaction<'_>,
    ids: &[AgentId],
    provider: AccountProvider,
) -> Result<Vec<Logged>, CoreError> {
    let runtime = column(&account_runtime(provider));
    let mut logged = Vec::with_capacity(ids.len());
    for id in ids {
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?1)",
                [id.as_str()],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if !exists {
            return Err(not_found());
        }
        let (_, _, change) = noter_db::apply_mutation(
            tx,
            &Mutation {
                entity_type: "agent",
                table: "agents",
                id: id.0.clone(),
                base_rev: None,
                bump_rev: true,
                values: vec![("runtime", runtime.clone())],
            },
        )?;
        logged.push(change);
    }
    Ok(logged)
}

impl Core {
    fn agents_snapshot(&self) -> Result<Snapshot, CoreError> {
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-effective-read
        self.store().read(read_snapshot)
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-effective-read
    }

    fn agent_row(&self, id: &AgentId) -> Result<Row, CoreError> {
        self.agents_snapshot()?
            .rows
            .into_iter()
            .find(|r| r.id == id.as_str())
            .ok_or_else(not_found)
    }

    /// The skill file of an agent, refusing a stored path outside the role directory.
    fn skill_file(&self, row: &Row) -> Result<PathBuf, CoreError> {
        // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-path
        let owned = format!("{ROLES}/{}/SKILL.md", row.id.trim_start_matches("agt_"));
        let added = format!("{ROLES}/{}/SKILL.md", row.id);
        if row.skill_path != owned && row.skill_path != added || row.id.contains(['/', '.']) {
            return Err(internal("a skill path outside the role directory"));
        }
        Ok(self.data_dir.join(&row.skill_path))
        // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-path
    }

    /// First open: the six built-in roles with their skill files. Later opens change nothing, so
    /// a skill file the user deleted stays missing until they restore it.
    // @cpt-dbtable:cpt-noter-dbtable-agents:p1
    pub(crate) fn seed_agents(&self) -> Result<(), CoreError> {
        let seeded: bool = self
            .store()
            .read(|c| c.query_row("SELECT EXISTS(SELECT 1 FROM agents)", [], |r| r.get(0)))?;
        if seeded {
            for row in self.agents_snapshot()?.rows {
                // A file that cannot be settled now (a folder in its place) must not stop
                // Noter from opening: its journal stays for the next try.
                if let Err(e) = settle_skill_file(&self.skill_file(&row)?, row.skill_rev) {
                    self.log(crate::object(json!({
                        "level": "warn", "module": "agents", "step": "settle_skill", "code": e.code
                    })));
                }
            }
            return self.ensure_skill_versions();
        }
        let all_types: Vec<CallTypeId> = self
            .call_types_now()
            .call_types
            .into_iter()
            .filter(|t| t.builtin)
            .map(|t| t.id)
            .collect();
        let mut rows = vec![];
        for (ord, role) in BUILT_IN.iter().enumerate() {
            let skill_path = format!("{ROLES}/{}/SKILL.md", role.id);
            let file = self.data_dir.join(&skill_path);
            // A file that cannot be written is reported as missing, with Restore.
            if let Some(dir) = file.parent() {
                let _ =
                    std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, role.skill));
            }
            rows.push(Insert {
                table: "agents",
                values: vec![
                    ("id", json!(format!("agt_{}", role.id))),
                    ("rev", json!(1)),
                    ("name", json!(role.name)),
                    ("badge", json!(role.badge)),
                    ("builtin", json!(true)),
                    ("skill_path", json!(skill_path)),
                    ("skill_md", json!(role.skill)),
                    ("runtime", column(&RuntimeChoice::ClaudeApiKey)),
                    ("model", json!("sonnet")),
                    ("effort", column(&Effort::Low)),
                    ("tools", json!("[]")),
                    ("call_types", column(&all_types)),
                    ("budget_share", json!(role.budget_share)),
                    ("enabled", json!(true)),
                    ("ord", json!(ord)),
                ],
            });
        }
        self.store().insert_batch(rows)?;
        self.ensure_skill_versions()
    }

    /// Replaces the registry with a world's agents and council rows as they are stored, each
    /// skill file written when absent (feature `harness`; the harness empties both tables first).
    #[cfg(feature = "harness")]
    pub(crate) fn seed_agent_views(&self, view: &AgentsView) -> Result<(), CoreError> {
        let mut rows = vec![];
        for agent in &view.agents {
            let builtin = BUILT_IN
                .iter()
                .find(|r| agent.id.as_str() == format!("agt_{}", r.id));
            let skill = builtin.map_or("", |r| r.skill);
            let file = self.data_dir.join(&agent.skill_path);
            if !file.exists() {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)
                        .and_then(|()| std::fs::write(&file, skill))
                        .map_err(internal)?;
                }
            }
            let now = self.deps.clock.now().0;
            let mut acks: Vec<i64> = vec![];
            let switched_off: Vec<SwitchOff> = match &agent.status {
                AgentStatus::SwitchedOff {
                    call_type,
                    after_calls,
                    dismissed_pct,
                    acknowledged,
                    ..
                } => {
                    if *acknowledged {
                        acks.push(now);
                    }
                    vec![SwitchOff {
                        call_type: call_type.clone(),
                        at: now,
                        after_calls: *after_calls,
                        dismissed_pct: *dismissed_pct,
                    }]
                }
                _ => vec![],
            };
            rows.push(Insert {
                table: "agents",
                values: vec![
                    ("id", json!(agent.id.as_str())),
                    ("rev", json!(agent.rev.0)),
                    ("name", json!(agent.name)),
                    ("badge", json!(agent.badge)),
                    ("builtin", json!(agent.builtin)),
                    ("skill_path", json!(agent.skill_path)),
                    ("skill_md", json!(skill)),
                    ("runtime", column(&agent.runtime)),
                    ("model", json!(agent.model)),
                    ("effort", column(&agent.effort)),
                    ("tools", column(&agent.tools)),
                    ("call_types", column(&agent.call_types)),
                    ("budget_share", json!(agent.budget_share)),
                    ("enabled", json!(agent.enabled)),
                    ("ord", json!(agent.order)),
                    ("switched_off_call_types", column(&switched_off)),
                    ("switch_acks", column(&acks)),
                ],
            });
        }
        for row in &view.council {
            rows.push(Insert {
                table: "council_modes",
                values: vec![
                    ("id", json!(row.call_type.0)),
                    ("live", column(&row.live)),
                    ("post_call", column(&row.post_call)),
                ],
            });
        }
        self.store().insert_batch(rows)?;
        self.ensure_skill_versions()
    }

    /// Deletes an agent's skill file, as a user would outside Noter (feature `harness`).
    #[cfg(feature = "harness")]
    pub(crate) fn remove_skill_file(&self, id: &AgentId) -> Result<(), CoreError> {
        let file = self.skill_file(&self.agent_row(id)?)?;
        std::fs::remove_file(file).map_err(internal)
    }

    /// Agents with no stored version (seeded, or older than the versions table) get theirs: the
    /// current skill, and the shipped text as a built-in version when the skill differs from it.
    fn ensure_skill_versions(&self) -> Result<(), CoreError> {
        let now = self.deps.clock.now().0;
        let mut rows = vec![];
        let missing: Vec<String> = self.store().read(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM agents a WHERE NOT EXISTS
                 (SELECT 1 FROM agent_skill_versions v WHERE v.agent_id = a.id)",
            )?;
            let ids = stmt.query_map([], |r| r.get(0))?;
            ids.collect()
        })?;
        for row in self
            .agents_snapshot()?
            .rows
            .into_iter()
            .filter(|r| missing.contains(&r.id))
        {
            let shipped = row.default_skill();
            let version = |rev: u32, kind: SkillVersionKind, body: &str| Insert {
                table: "agent_skill_versions",
                values: vec![
                    ("agent_id", json!(row.id)),
                    ("rev", json!(rev)),
                    ("kind", column(&kind)),
                    ("body_md", json!(body)),
                    ("created_at", json!(now)),
                ],
            };
            if !shipped.is_empty() && row.skill_md == shipped {
                rows.push(version(row.skill_rev, SkillVersionKind::BuiltIn, shipped));
                continue;
            }
            if !shipped.is_empty() {
                rows.push(version(0, SkillVersionKind::BuiltIn, shipped));
            }
            rows.push(version(
                row.skill_rev,
                SkillVersionKind::UserEdit,
                &row.skill_md,
            ));
        }
        if rows.is_empty() {
            return Ok(());
        }
        self.store().insert_batch(rows)
    }

    // @cpt-flow:cpt-noter-flow-core-agents-council:p1
    pub(crate) fn agents_view(&self) -> Result<AgentsView, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-read-agents
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-read
        let snap = self.agents_snapshot()?;
        let accounts = self.accounts.view();
        let defaults = {
            let s = lock(&self.settings);
            (
                s.copilot.default_council_live,
                s.copilot.default_council_post_call,
            )
        };
        let council = self
            .call_types_now()
            .call_types
            .into_iter()
            .map(|t| {
                let (live, post_call) =
                    snap.modes.get(t.id.0.as_str()).copied().unwrap_or(defaults);
                let agents = snap
                    .rows
                    .iter()
                    .filter(|r| r.runs_on(&t.id))
                    .map(|r| AgentId::new(r.id.clone()))
                    .collect();
                CouncilModeRow {
                    call_type: t.id,
                    live,
                    post_call,
                    agents,
                }
            })
            .collect();
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-live
        // During a call the UI says changes apply within a minute: the next tick reads this.
        let live_call = {
            let app = self.app();
            let capture = &app.capture;
            matches!(
                capture.phase,
                CapturePhase::Recording | CapturePhase::Paused
            )
            .then(|| capture.call_id.clone())
            .flatten()
        };
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-live
        Ok(AgentsView {
            agents: snap
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| view_of(r, i, &accounts))
                .collect(),
            council,
            budget_total_pct: snap.rows.iter().map(|r| u16::from(r.budget_share)).sum(),
            runtimes: RUNTIMES
                .iter()
                .map(|&runtime| {
                    let state = runtime_state(&accounts, runtime);
                    RuntimeAvailability {
                        runtime,
                        available: state.is_ok(),
                        reason: state.err(),
                        models: models_of(runtime, &accounts),
                    }
                })
                .collect(),
            live_call,
        })
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-read
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-read-agents
    }

    /// The view of one agent as stored now.
    fn agent_view(&self, id: &str) -> Result<Option<AgentView>, CoreError> {
        let rows = self.agents_snapshot()?.rows;
        let accounts = self.accounts.view();
        Ok(rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.id == id)
            .map(|(i, r)| view_of(r, i, &accounts)))
    }

    /// Publish whole changed agents after commit (`entity:changed`).
    pub(crate) fn publish_agents<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-publish
        for id in ids {
            match self.agent_view(id)? {
                Some(agent) => self.emit_entity_changed(&EntityChanged::Agent { agent }),
                None => self.emit_entity_changed(&EntityChanged::Removed {
                    kind: EntityKind::Agent,
                    id: id.to_string(),
                }),
            }
        }
        Ok(())
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-publish
    }

    /// History restored an agent or a saved skill. Restore the file and publish the agent.
    pub(crate) fn agent_skill_reversed(&self, id: &str) -> Result<(), CoreError> {
        let row = self
            .agents_snapshot()?
            .rows
            .into_iter()
            .find(|r| r.id == id);
        if let Some(row) = &row {
            let file = self.skill_file(row)?;
            let bytes = row.skill_md.as_bytes();
            // An unreadable file (a folder in its place) differs too: the restore below says why.
            if optional_file(&file).ok().flatten().as_deref() != Some(bytes) {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(internal)?;
                }
                let staged = file.with_extension("md.restore.tmp");
                let restored =
                    stage_file(&staged, bytes).and_then(|()| std::fs::rename(&staged, &file));
                if let Err(e) = restored {
                    // Retried by the next settle (launch, or the agent's next skill write).
                    let pending = PendingSkill {
                        rev: row.skill_rev,
                        previous: Some(bytes.to_vec()),
                    };
                    let journal = serde_json::to_vec(&pending).map_err(internal)?;
                    stage_file(&file.with_extension("md.pending"), &journal).map_err(internal)?;
                    return Err(internal(e));
                }
            }
        }
        self.ensure_skill_versions()?;
        self.publish_agents([id])
    }

    /// The runtime a new agent starts on: the account the user chose to offer first, when it is
    /// signed in; else Claude Code with an API key.
    fn new_agent_runtime(&self) -> RuntimeChoice {
        let view = self.accounts.view();
        [AccountProvider::Claude, AccountProvider::Chatgpt]
            .into_iter()
            .filter(|p| {
                self.accounts
                    .connection(*p)
                    .is_some_and(|c| c.default_for_new_agents && c.ended_at.is_none())
            })
            .map(account_runtime)
            .find(|r| runtime_state(&view, *r).is_ok())
            .unwrap_or(RuntimeChoice::ClaudeApiKey)
    }

    fn known_call_types(&self) -> Vec<CallTypeId> {
        self.call_types_now()
            .call_types
            .into_iter()
            .map(|t| t.id)
            .collect()
    }

    /// A call type as every surface names it ("1:1").
    fn call_type_label(&self, id: &str) -> String {
        self.call_types_now()
            .call_types
            .into_iter()
            .find(|t| t.id.0 == id)
            .map_or_else(|| id.to_string(), |t| t.label)
    }

    // @cpt-flow:cpt-noter-flow-core-agents-create:p1
    // @cpt-algo:cpt-noter-algo-core-agents-write:p1
    pub(crate) fn create_agent(
        &self,
        ctx: &CommandCtx,
        args: AgentCreateArgs,
    ) -> Result<AgentMutation, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-create-template
        let (label, badge, skill) = template_of(args.template);
        let name = match args.name.as_deref().map(str::trim) {
            Some("") => return Err(invalid("name", ValidationRule::Required)),
            Some(name) => name.to_string(),
            None => label.to_string(),
        };
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-create-template
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-create-row
        let id = format!("agt_{}", ulid::Ulid::generate());
        let skill_path = format!("{ROLES}/{id}/SKILL.md");
        let dir = self.data_dir.join(ROLES).join(&id);
        let ord = self
            .agents_snapshot()?
            .rows
            .iter()
            .map(|r| r.ord + 1)
            .max()
            .unwrap_or(0);
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-stage
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(dir.join("SKILL.md"), skill))
            .map_err(internal)?;
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-stage
        let mutation = Mutation {
            entity_type: "agent",
            table: "agents",
            id: id.clone(),
            base_rev: None,
            bump_rev: true,
            values: vec![
                ("name", json!(name)),
                ("badge", json!(badge)),
                ("builtin", json!(false)),
                ("template", column(&args.template)),
                ("skill_path", json!(skill_path)),
                ("skill_md", json!(skill)),
                ("skill_rev", json!(1)),
                ("runtime", column(&self.new_agent_runtime())),
                ("model", json!("sonnet")),
                ("effort", column(&Effort::Low)),
                ("tools", json!("[]")),
                ("call_types", json!("[]")),
                ("budget_share", json!(0)),
                ("enabled", json!(false)),
                ("ord", json!(ord)),
            ],
        };
        let meta = self.change_meta(ctx, format!("Added agent {name}"), "agent_create");
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-commit
        let written = self.store().write(mutation, meta);
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-commit
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-failure
        let written = written.inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&dir);
        })?;
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-failure
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-create-row
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-created-result
        self.ensure_skill_versions()?;
        self.publish_agents([id.as_str()])?;
        let agent = self.agent_view(&id)?.ok_or_else(not_found)?;
        Ok(AgentMutation {
            agent,
            change_id: written.change_id,
        })
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-created-result
    }

    // @cpt-flow:cpt-noter-flow-core-agents-runtime-fix:p1
    pub(crate) fn update_agent(
        &self,
        ctx: &CommandCtx,
        args: AgentUpdateArgs,
    ) -> Result<AgentMutation, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-update-agent
        // @cpt-begin:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-update
        let rows = self.agents_snapshot()?.rows;
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-scope
        // The manifest lets only the main window send this; every write goes through the store.
        let p = &args.patch;
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-scope
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-revision
        let row = rows
            .iter()
            .find(|r| r.id == args.agent_id.as_str())
            .ok_or_else(not_found)?;
        if row.rev != args.rev.0 {
            return Err(conflict(row.rev));
        }
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-revision
        // @cpt-end:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-update
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-update-agent
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-validate-update
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-fields
        let mut values: Vec<(&'static str, Value)> = vec![];
        if let Some(name) = &p.name {
            let name = name.trim();
            if name.is_empty() {
                return Err(invalid("name", ValidationRule::Required));
            }
            values.push(("name", json!(name)));
        }
        if let Some(model) = &p.model {
            let model = model.trim();
            if model.is_empty() {
                return Err(invalid("model", ValidationRule::Required));
            }
            values.push(("model", json!(model)));
        }
        if let Some(tools) = &p.tools {
            if tools.iter().any(|t| !PERMITTED_TOOLS.contains(&t.as_str())) {
                return Err(invalid("tools", ValidationRule::InvalidFormat));
            }
            values.push(("tools", column(tools)));
        }
        let mut turned_on = vec![];
        if let Some(types) = &p.call_types {
            let known = self.known_call_types();
            if types.iter().any(|t| !known.contains(t)) {
                return Err(invalid("call_types", ValidationRule::InvalidFormat));
            }
            values.push(("call_types", column(types)));
            // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-membership
            // Ticking a self-switched-off type again is the user turning it back on (logged here).
            let (on, kept): (Vec<SwitchOff>, Vec<SwitchOff>) = row
                .switched_off
                .iter()
                .cloned()
                .partition(|s| types.contains(&s.call_type));
            if !on.is_empty() {
                turned_on = on.into_iter().map(|s| s.call_type.0).collect();
                values.push(("switched_off_call_types", column(&kept)));
            }
            // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-membership
        }
        if let Some(runtime) = p.runtime {
            values.push(("runtime", column(&runtime)));
        }
        if let Some(effort) = p.effort {
            values.push(("effort", column(&effort)));
        }
        if let Some(enabled) = p.enabled {
            values.push(("enabled", json!(enabled)));
        }
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-fields
        let share = p.budget_share;
        if let Some(share) = share {
            values.push(("budget_share", json!(share)));
        }
        if values.is_empty() {
            return Err(invalid("patch", ValidationRule::Required));
        }
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-validate-update
        let summary = match (p.runtime, turned_on.first()) {
            (_, Some(call_type)) => format!(
                "Turned {} on for {} calls",
                row.name,
                self.call_type_label(call_type)
            ),
            (Some(runtime), None) => format!("{} now runs on {}", row.name, runtime_label(runtime)),
            (None, None) => format!("Edited agent {}", row.name),
        };
        let mutation = Mutation {
            entity_type: "agent",
            table: "agents",
            id: row.id.clone(),
            base_rev: Some(args.rev),
            bump_rev: true,
            values,
        };
        // @cpt-begin:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-return
        // The view's status is recomputed from the credentials now, after the commit.
        let meta = self.change_meta(ctx, summary, "agent_update");
        let written = self.store().write_with(meta, move |tx| {
            let (_, _, change) = noter_db::apply_mutation(tx, &mutation)?;
            // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-shares
            if share.is_some() {
                validate_budget_total(tx)?;
            }
            // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-shares
            Ok(((), vec![change]))
        })?;
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-updated-result
        self.publish_agents([row.id.as_str()])?;
        let agent = self.agent_view(&row.id)?.ok_or_else(not_found)?;
        Ok(AgentMutation {
            agent,
            change_id: written
                .change_ids
                .into_iter()
                .next()
                .ok_or_else(|| internal("the agent update logged nothing"))?,
        })
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-updated-result
        // @cpt-end:cpt-noter-flow-core-agents-runtime-fix:p1:inst-fix-return
    }

    pub(crate) fn reorder_agents(
        &self,
        ctx: &CommandCtx,
        args: AgentsReorderArgs,
    ) -> Result<AgentsView, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-order
        let rows = self.agents_snapshot()?.rows;
        if args
            .order
            .iter()
            .any(|id| !rows.iter().any(|r| r.id == id.as_str()))
        {
            return Err(not_found());
        }
        // @cpt-begin:cpt-noter-algo-core-agents-write:p1:inst-write-invariants
        let mut seen: Vec<&str> = args.order.iter().map(AgentId::as_str).collect();
        seen.sort_unstable();
        seen.dedup();
        if seen.len() != args.order.len() || seen.len() != rows.len() {
            return Err(invalid("order", ValidationRule::InvalidFormat));
        }
        // @cpt-end:cpt-noter-algo-core-agents-write:p1:inst-write-invariants
        let moved: Vec<Mutation> = args
            .order
            .iter()
            .enumerate()
            .filter(|(i, id)| {
                rows.iter()
                    .any(|r| r.id == id.as_str() && r.ord != *i as i64)
            })
            .map(|(i, id)| Mutation {
                entity_type: "agent",
                table: "agents",
                id: id.0.clone(),
                base_rev: None,
                bump_rev: true,
                values: vec![("ord", json!(i))],
            })
            .collect();
        if !moved.is_empty() {
            let ids: Vec<String> = moved.iter().map(|m| m.id.clone()).collect();
            let meta = self.change_meta(ctx, "Reordered agents".into(), "agents_reorder");
            self.store().write_batch(moved, meta)?;
            self.publish_agents(ids.iter().map(String::as_str))?;
        }
        self.agents_view()
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-order
    }

    pub(crate) fn remove_agent(
        &self,
        ctx: &CommandCtx,
        args: AgentIdArgs,
    ) -> Result<DeleteResult, CoreError> {
        let _files = lock(&self.agent_skill_files);
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-remove
        let row = self.agent_row(&args.agent_id)?;
        if row.builtin {
            // A built-in agent can be disabled, not removed.
            return Err(invalid("agent_id", ValidationRule::InvalidFormat));
        }
        let file = self.skill_file(&row)?;
        settle_skill_file(&file, row.skill_rev)?;
        let dir = file.parent().map(PathBuf::from).ok_or_else(not_found)?;
        let archived = self.data_dir.join(ROLES).join(".archive").join(format!(
            "{}-{}",
            row.id,
            self.deps.clock.now().0
        ));
        let meta = self.change_meta(ctx, format!("Removed agent {}", row.name), "agent_remove");
        let (from, to, id) = (dir.clone(), archived.clone(), row.id.clone());
        // Past cards keep their agent id and badge; only the registry row goes.
        let removed = self.store().write_with(meta, move |tx| {
            let values = row_values(tx, &id)
                .map_err(internal)?
                .ok_or_else(not_found)?;
            // Its versions go with it; an undone removal starts again from the restored skill.
            tx.execute(
                "DELETE FROM agent_skill_versions WHERE agent_id = ?1",
                [&id],
            )
            .map_err(internal)?;
            tx.execute("DELETE FROM agents WHERE id = ?1", [&id])
                .map_err(internal)?;
            if from.exists() {
                std::fs::create_dir_all(to.parent().unwrap_or(&to))
                    .and_then(|()| std::fs::rename(&from, &to))
                    .map_err(internal)?;
            }
            let logged = Logged {
                entity_type: "agent",
                entity_id: id,
                field: None,
                before: None,
                after: None,
                delta: Some(Value::Object(values)),
            };
            Ok(((), vec![logged]))
        });
        if removed.is_err() && archived.exists() {
            // The commit failed after the move: put the skill back.
            let _ = std::fs::rename(&archived, &dir);
        }
        removed?;
        self.publish_agents([row.id.as_str()])?;
        Ok(DeleteResult { deleted: 1 })
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-remove
    }

    pub(crate) fn set_council_mode(
        &self,
        ctx: &CommandCtx,
        args: CouncilModeArgs,
    ) -> Result<AgentsView, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-mode
        if !self.known_call_types().contains(&args.call_type) {
            return Err(invalid("call_type", ValidationRule::InvalidFormat));
        }
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-mode
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-result
        let mutation = Mutation {
            entity_type: "council_mode",
            table: "council_modes",
            id: args.call_type.0.clone(),
            base_rev: None,
            bump_rev: true,
            values: vec![
                ("live", column(&args.live)),
                ("post_call", column(&args.post_call)),
            ],
        };
        let summary = format!(
            "Changed the council mode for {} calls",
            self.call_type_label(&args.call_type.0)
        );
        self.store()
            .write(mutation, self.change_meta(ctx, summary, "council_set_mode"))?;
        self.agents_view()
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-result
    }

    // @cpt-flow:cpt-noter-flow-core-agents-skill:p1
    // @cpt-dod:cpt-noter-dod-core-agents-skills-status:p1
    pub(crate) fn agent_skill(&self, args: AgentIdArgs) -> Result<AgentSkill, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-read
        let _files = lock(&self.agent_skill_files);
        let row = self.agent_row(&args.agent_id)?;
        let file = self.skill_file(&row)?;
        settle_skill_file(&file, row.skill_rev)?;
        let (body_md, missing) = match std::fs::read_to_string(&file) {
            Ok(body) => (body, false),
            // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-missing
            // Reported, never replaced: the last committed body comes back with `missing`.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (row.skill_md.clone(), true),
            // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-missing
            Err(e) => return Err(internal(e)),
        };
        Ok(AgentSkill {
            agent_id: args.agent_id,
            rev: Rev(row.skill_rev),
            is_default: body_md == row.default_skill(),
            body_md,
            missing,
            change_id: None,
        })
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-read
    }

    pub(crate) fn save_agent_skill(
        &self,
        ctx: &CommandCtx,
        args: AgentSkillSaveArgs,
    ) -> Result<AgentSkill, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-save
        self.write_skill(
            ctx,
            args.agent_id,
            Some(args.rev),
            None,
            args.body_md,
            SkillVersionKind::UserEdit,
        )
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-save
    }

    pub(crate) fn reset_agent_skill(
        &self,
        ctx: &CommandCtx,
        args: AgentIdArgs,
    ) -> Result<AgentSkill, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-reset
        let row = self.agent_row(&args.agent_id)?;
        let body = row.default_skill().to_string();
        let summary = format!("{} skill reset to built-in", row.name);
        self.write_skill(
            ctx,
            args.agent_id,
            None,
            Some(summary),
            body,
            SkillVersionKind::BuiltIn,
        )
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-reset
    }

    /// The versions an agent's skill went through, newest first.
    pub(crate) fn agent_skill_versions(
        &self,
        args: AgentIdArgs,
    ) -> Result<AgentSkillVersions, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-versions
        let row = self.agent_row(&args.agent_id)?;
        let id = row.id.clone();
        let versions = self
            .store()
            .read(move |c| read_versions(c, &id, row.skill_rev))?
            .into_iter()
            .map(|(version, _)| version)
            .collect();
        Ok(AgentSkillVersions {
            agent_id: args.agent_id,
            versions,
        })
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-versions
    }

    /// One stored version with its body, to compare or to save again.
    pub(crate) fn agent_skill_version(
        &self,
        args: AgentSkillVersionArgs,
    ) -> Result<AgentSkillVersionBody, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-versions
        let row = self.agent_row(&args.agent_id)?;
        let id = row.id.clone();
        let (version, body_md) = self
            .store()
            .read(move |c| read_versions(c, &id, row.skill_rev))?
            .into_iter()
            .find(|(v, _)| v.rev == args.rev)
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "skill version"))?;
        Ok(AgentSkillVersionBody { version, body_md })
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-versions
    }

    /// Choose File…: the chosen Markdown file becomes an imported version and the current skill.
    pub(crate) async fn import_agent_skill(
        &self,
        ctx: &CommandCtx,
        args: AgentIdArgs,
    ) -> Result<AgentSkill, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-import
        let row = self.agent_row(&args.agent_id)?;
        let path = self
            .deps
            .native_ops
            .open_panel(crate::SaveKind::Markdown)
            .await
            .ok_or_else(|| CoreError::new(ErrorCode::Cancelled, "no file chosen"))?;
        // A skill is a page of Markdown: a wrong pick (a log, a binary) never lands whole in the
        // registry or in a review packet.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_SKILL_BYTES) {
            return Err(invalid("body_md", ValidationRule::TooLong));
        }
        // An unreadable or empty file is refused like an empty edit; nothing changes.
        let body = std::fs::read_to_string(&path)
            .ok()
            .filter(|b| !b.trim().is_empty())
            .ok_or_else(|| invalid("body_md", ValidationRule::Required))?;
        let summary = format!("Imported the {} skill from a file", row.name);
        self.write_skill(
            ctx,
            args.agent_id,
            None,
            Some(summary),
            body,
            SkillVersionKind::Imported,
        )
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-import
    }

    /// The one-time Agents notice was shown: not an edit (no revision, not undoable), and
    /// asking again changes nothing.
    pub(crate) fn ack_switch_off(
        &self,
        ctx: &CommandCtx,
        args: AgentCallTypeArgs,
    ) -> Result<AgentView, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-council:p1:inst-council-ack
        let row = self.agent_row(&args.agent_id)?;
        let at = row
            .switched_off
            .iter()
            .find(|s| s.call_type == args.call_type)
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "switch-off"))?
            .at;
        if !row.switch_acks.contains(&at) {
            let mut acks = row.switch_acks.clone();
            acks.push(at);
            let mutation = Mutation {
                entity_type: "agent",
                table: "agents",
                id: row.id.clone(),
                base_rev: None,
                bump_rev: false,
                values: vec![("switch_acks", column(&acks))],
            };
            let mut meta = self.change_meta(
                ctx,
                format!("Saw that {} switched itself off", row.name),
                "agent_switched_off_ack",
            );
            meta.undoable = false;
            self.store().write(mutation, meta)?;
            self.publish_agents([row.id.as_str()])?;
        }
        self.agent_view(&row.id)?.ok_or_else(not_found)
        // @cpt-end:cpt-noter-flow-core-agents-council:p1:inst-council-ack
    }

    /// Several shares in one transaction: every revision current, the total after the whole
    /// set within 100 %, one History batch.
    pub(crate) fn set_agent_shares(
        &self,
        ctx: &CommandCtx,
        args: AgentSharesArgs,
    ) -> Result<AgentSharesMutation, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-agents-create:p1:inst-update-shares
        if args.shares.is_empty() {
            return Err(invalid("shares", ValidationRule::Required));
        }
        let mut ids: Vec<&str> = args.shares.iter().map(|s| s.agent_id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != args.shares.len() {
            return Err(invalid("shares", ValidationRule::Duplicate));
        }
        if args.shares.iter().any(|s| s.budget_share > 100) {
            return Err(invalid("budget_share", ValidationRule::OutOfRange));
        }
        let rows = self.agents_snapshot()?.rows;
        if args
            .shares
            .iter()
            .any(|s| !rows.iter().any(|r| r.id == s.agent_id.as_str()))
        {
            return Err(not_found());
        }
        let mutations: Vec<Mutation> = args
            .shares
            .iter()
            .map(|s| Mutation {
                entity_type: "agent",
                table: "agents",
                id: s.agent_id.0.clone(),
                base_rev: Some(s.rev),
                bump_rev: true,
                values: vec![("budget_share", json!(s.budget_share))],
            })
            .collect();
        let batch_id = BatchId::new(format!("bat_{}", ulid::Ulid::generate()));
        let mut meta = self.change_meta(ctx, "Changed budget shares".into(), "agents_set_shares");
        meta.batch_id = Some(batch_id.clone());
        self.store().write_with(meta, move |tx| {
            let mut logged = vec![];
            for m in &mutations {
                logged.push(noter_db::apply_mutation(tx, m)?.2);
            }
            validate_budget_total(tx)?;
            Ok(((), logged))
        })?;
        self.publish_agents(ids)?;
        Ok(AgentSharesMutation {
            agents: self.agents_view()?,
            batch_id,
        })
        // @cpt-end:cpt-noter-flow-core-agents-create:p1:inst-update-shares
    }

    /// Save a skill body: the logged version and the file replace together, or neither does.
    /// `rev` is checked for a save; a reset applies to whatever is current when it runs.
    // @cpt-algo:cpt-noter-algo-core-agents-skill-write:p1
    fn write_skill(
        &self,
        ctx: &CommandCtx,
        agent_id: AgentId,
        rev: Option<Rev>,
        summary: Option<String>,
        body: String,
        kind: SkillVersionKind,
    ) -> Result<AgentSkill, CoreError> {
        let _files = lock(&self.agent_skill_files);
        let row = self.agent_row(&agent_id)?;
        let file = self.skill_file(&row)?;
        // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-rev
        if rev.is_some_and(|r| r.0 != row.skill_rev) {
            return Err(conflict(row.skill_rev));
        }
        // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-rev
        let summary = summary.unwrap_or_else(|| format!("Edited the {} skill", row.name));
        let meta = self.change_meta(ctx, summary, "agent_skill_save");
        let (id, after) = (row.id.clone(), body.clone());
        let now = self.deps.clock.now().0;
        // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-commit
        let (committed, recovery_error, cleanup_failed) = self.store().on_writer(move |conn| {
            let staged = file.with_extension("md.tmp");
            let journal_stage = file.with_extension("md.pending.tmp");
            let mut staged_files = Vec::new();
            let mut stage = |path, bytes: &[u8]| {
                let mut file = std::fs::File::create(path)?;
                staged_files.push(path);
                file.write_all(bytes)?;
                file.sync_all()
            };
            let mut journal_for = None;
            let committed = noter_db::Store::write_with_on_connection(conn, meta, |tx| {
                let current: Option<(u32, String)> = tx
                    .query_row(
                        "SELECT skill_rev, skill_md FROM agents WHERE id = ?1",
                        [&id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(internal)?;
                let (current, before) = current.ok_or_else(not_found)?;
                if rev.is_some_and(|r| r.0 != current) {
                    return Err(conflict(current));
                }
                // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-stage
                settle_skill_file(&file, current)?;
                file.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| stage(&staged, after.as_bytes()))
                    .map_err(internal)?;
                // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-stage
                tx.execute(
                    "UPDATE agents SET skill_md = ?2, skill_rev = skill_rev + 1 WHERE id = ?1",
                    [&id, &after],
                )
                .map_err(internal)?;
                put_version(tx, &id, current + 1, kind, &after, now)?;
                let previous = optional_file(&file).map_err(internal)?;
                let pending = PendingSkill {
                    rev: current,
                    previous,
                };
                let journal = serde_json::to_vec(&pending).map_err(internal)?;
                stage(&journal_stage, &journal).map_err(internal)?;
                std::fs::rename(&journal_stage, file.with_extension("md.pending"))
                    .map_err(internal)?;
                // On restart the database revision says whether the replacement committed.
                journal_for = Some(current);
                std::fs::rename(&staged, &file).map_err(internal)?;
                let logged = Logged {
                    entity_type: "agent",
                    entity_id: id,
                    field: None,
                    before: None,
                    after: None,
                    delta: Some(json!({
                        "skill_md": [before, after],
                        "skill_rev": [current, current + 1],
                    })),
                };
                Ok((current + 1, vec![logged]))
            });
            // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-commit
            // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-failure
            let recovery_error = journal_for.and_then(|previous| {
                let rev = committed.as_ref().map_or(previous, |saved| saved.value);
                settle_skill_file(&file, rev).err()
            });
            let mut cleanup_failed = false;
            if committed.is_err() {
                for path in staged_files {
                    if let Err(e) = std::fs::remove_file(path) {
                        cleanup_failed |= e.kind() != ErrorKind::NotFound;
                    }
                }
            }
            Ok((committed, recovery_error, cleanup_failed))
        })?;
        if let Some(e) = recovery_error {
            self.log(crate::object(json!({
                "level": "warn", "module": "agents", "step": "recover_skill", "code": e.code
            })));
        }
        if cleanup_failed {
            self.log(crate::object(json!({
                "level": "warn", "module": "agents", "step": "clean_skill_stage"
            })));
        }
        let committed = committed?;
        // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-failure
        // @cpt-begin:cpt-noter-algo-core-agents-skill-write:p1:inst-file-return
        // @cpt-begin:cpt-noter-flow-core-agents-skill:p1:inst-skill-result
        // No cache to invalidate: the next tick reads this revision from the registry.
        Ok(AgentSkill {
            agent_id,
            rev: Rev(committed.value),
            is_default: body == row.default_skill(),
            body_md: body,
            missing: false,
            change_id: committed.change_ids.first().cloned(),
        })
        // @cpt-end:cpt-noter-flow-core-agents-skill:p1:inst-skill-result
        // @cpt-end:cpt-noter-algo-core-agents-skill-write:p1:inst-file-return
    }

    /// The effective council for one call type and phase, read as one registry snapshot: what
    /// the copilot loop runs at each tick and the post-call pipeline for role reviews.
    /// `muted` are the agents muted for this call; `local_only` (a sensitive or offline call)
    /// keeps it on this Mac, as the LocalOnly privacy mode does. Takes `settings`, then `app`.
    pub(crate) fn effective_council(
        &self,
        call_type: &CallTypeId,
        phase: CouncilPhase,
        muted: &[AgentId],
        local_only: bool,
    ) -> Result<EffectiveCouncil, CoreError> {
        let snap = self.agents_snapshot()?;
        let (local_mode, defaults) = {
            let s = lock(&self.settings);
            (
                s.privacy.mode == PrivacyMode::LocalOnly,
                (
                    s.copilot.default_council_live,
                    s.copilot.default_council_post_call,
                ),
            )
        };
        let features = self.app().features;
        let conditions = Conditions {
            call_type,
            phase,
            muted,
            local_only: local_mode || local_only,
            flag: features.copilot,
            council: features.council,
            defaults,
        };
        Ok(select(&snap, &self.accounts.view(), &conditions))
    }

    /// D4, from the post-call pipeline: the agent stops running on this call type, logged and
    /// undoable; Turn On (ticking the type again) or History's Undo brings it back.
    pub(crate) fn switch_agent_off(
        &self,
        agent: &str,
        call_type: &str,
        dismissed_pct: u8,
    ) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-algo-core-agents-effective:p1:inst-notify-switch
        let Some(row) = self
            .agents_snapshot()?
            .rows
            .into_iter()
            .find(|r| r.id == agent)
        else {
            return Ok(());
        };
        let call_type = CallTypeId(call_type.into());
        if !row.runs_on(&call_type) {
            return Ok(());
        }
        let mut off = row.switched_off.clone();
        // `at` keys the notice's acknowledgement, so it is unique per agent: a second switch-off
        // in the same millisecond takes the next one.
        let at = off
            .iter()
            .map(|o| o.at + 1)
            .fold(self.deps.clock.now().0, i64::max);
        off.push(SwitchOff {
            call_type: call_type.clone(),
            at,
            after_calls: SWITCH_OFF_CALLS,
            dismissed_pct,
        });
        let types: Vec<&CallTypeId> = row.call_types.iter().filter(|t| **t != call_type).collect();
        let mutation = Mutation {
            entity_type: "agent",
            table: "agents",
            id: row.id.clone(),
            base_rev: Some(Rev(row.rev)),
            bump_rev: true,
            values: vec![
                ("call_types", column(&types)),
                ("switched_off_call_types", column(&off)),
            ],
        };
        let meta = noter_db::ChangeMeta {
            actor: Actor::Job {
                job_id: JobId::new("job_postcall"),
                name: "Post-call analysis".into(),
            },
            summary: format!(
                "{} switched itself off for {} calls",
                row.name,
                self.call_type_label(&call_type.0)
            ),
            reason: "agent_switch_off".into(),
            evidence_ids: vec![],
            batch_id: None,
            undoable: true,
            surface: None,
        };
        self.store().write(mutation, meta)?;
        self.publish_agents([row.id.as_str()])
        // @cpt-end:cpt-noter-algo-core-agents-effective:p1:inst-notify-switch
    }
}

#[cfg(test)]
mod tests;
