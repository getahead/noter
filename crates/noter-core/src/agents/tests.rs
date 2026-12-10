use super::*;

/// The agent's one status, as `view_of` sends it: the first of its reasons, `Ok` without one.
fn status_of(row: &Row, v: &AccountsView) -> AgentStatus {
    reasons_of(row, v)
        .into_iter()
        .next()
        .unwrap_or(AgentStatus::Ok)
}

fn cli(tool: CliTool, installed: bool) -> CliInfo {
    CliInfo {
        tool,
        installed,
        path: None,
        version: None,
        supported: installed,
        untested: false,
        tested: None,
    }
}

/// No keys, a ChatGPT account signed in, Claude signed out, the local model as given.
fn accounts(local_ready: bool) -> AccountsView {
    let signed_in = AccountStatus::SignedIn {
        identity: AccountIdentity {
            email: "bob@example.com".into(),
            plan: "Plus".into(),
        },
        since: TimestampMs(1),
    };
    AccountsView {
        version: StateVersion(1),
        keys: vec![
            KeyView {
                provider: KeyProvider::Anthropic,
                status: KeyStatus::Configured {
                    verified_at: TimestampMs(1),
                },
            },
            KeyView {
                provider: KeyProvider::Codex,
                status: KeyStatus::NotSet,
            },
        ],
        accounts: vec![
            AccountView {
                provider: AccountProvider::Claude,
                status: AccountStatus::NotSignedIn,
                cli: cli(CliTool::ClaudeCode, false),
                agents: vec![],
            },
            AccountView {
                provider: AccountProvider::Chatgpt,
                status: signed_in,
                cli: cli(CliTool::Codex, true),
                agents: vec![],
            },
        ],
        local: LocalRuntimeView {
            cli: cli(CliTool::Ollama, local_ready),
            running: local_ready,
            models: if local_ready {
                vec!["llama-8b".into()]
            } else {
                vec![]
            },
            default_model: local_ready.then(|| "llama-8b".into()),
        },
    }
}

fn row(id: &str, runtime: RuntimeChoice, types: &[&str]) -> Row {
    Row {
        id: id.into(),
        rev: 1,
        name: id.into(),
        badge: id.into(),
        builtin: true,
        template: None,
        skill_path: format!("{ROLES}/{}/SKILL.md", id.trim_start_matches("agt_")),
        skill_md: format!("# {id}"),
        skill_rev: 3,
        runtime,
        model: "sonnet".into(),
        effort: Effort::Low,
        tools: vec!["mcp__noter__search_calls".into()],
        call_types: types.iter().map(|t| CallTypeId((*t).into())).collect(),
        budget_share: 10,
        enabled: true,
        ord: 0,
        switched_off: vec![],
        switch_acks: vec![],
        switch_changes: vec![],
        useful_share: None,
    }
}

fn snapshot() -> Snapshot {
    let mut off = row("agt_designer", RuntimeChoice::ClaudeApiKey, &["planning"]);
    off.switched_off = vec![SwitchOff {
        call_type: CallTypeId("one_on_one".into()),
        at: 1,
        after_calls: 10,
        dismissed_pct: 82,
    }];
    let mut disabled = row("agt_pm", RuntimeChoice::ClaudeApiKey, &["one_on_one"]);
    disabled.enabled = false;
    Snapshot {
        rows: vec![
            row("agt_teamlead", RuntimeChoice::ClaudeApiKey, &["one_on_one"]),
            row("agt_architect", RuntimeChoice::CodexApiKey, &["one_on_one"]),
            off,
            disabled,
            row(
                "agt_backend",
                RuntimeChoice::ChatgptAccount,
                &["one_on_one"],
            ),
        ],
        modes: HashMap::new(),
    }
}

fn conditions<'a>(call_type: &'a CallTypeId, muted: &'a [AgentId]) -> Conditions<'a> {
    Conditions {
        call_type,
        phase: CouncilPhase::Live,
        muted,
        local_only: false,
        flag: true,
        council: true,
        defaults: (CouncilMode::Fused, CouncilMode::Parallel),
    }
}

fn ids(council: &EffectiveCouncil) -> Vec<&str> {
    council.agents.iter().map(|a| a.agent.id.as_str()).collect()
}

#[test]
fn a_missing_key_pauses_with_the_signed_in_same_tool_account_as_its_fix() {
    let v = accounts(false);
    let mut codex = row("agt_architect", RuntimeChoice::CodexApiKey, &[]);
    assert_eq!(
        status_of(&codex, &v),
        AgentStatus::Paused {
            reason: RuntimeUnavailableReason::NoKey,
            fix: Some(RuntimeChoice::ChatgptAccount),
        }
    );
    // Claude Code's account is not signed in and its CLI is missing: Settings, no fix.
    let claude = row("agt_pm", RuntimeChoice::ClaudeAccount, &[]);
    assert_eq!(
        status_of(&claude, &v),
        AgentStatus::Paused {
            reason: RuntimeUnavailableReason::CliMissing,
            fix: Some(RuntimeChoice::ClaudeApiKey),
        }
    );
    let local = row("agt_qa", RuntimeChoice::Local, &[]);
    assert_eq!(
        status_of(&local, &v),
        AgentStatus::Paused {
            reason: RuntimeUnavailableReason::LocalModelNotReady,
            fix: None,
        }
    );
    codex.runtime = RuntimeChoice::ChatgptAccount;
    assert_eq!(status_of(&codex, &v), AgentStatus::Ok);
    codex.enabled = false;
    assert_eq!(status_of(&codex, &v), AgentStatus::Disabled);
}

#[test]
fn the_council_takes_enabled_assigned_agents_in_order_and_reports_paused_ones() {
    let v = accounts(false);
    let one = CallTypeId("one_on_one".into());
    let council = select(&snapshot(), &v, &conditions(&one, &[]));
    assert_eq!(council.mode, CouncilMode::Fused);
    // Switched off for 1:1, disabled and paused agents do not run; the council still does.
    assert_eq!(ids(&council), ["agt_teamlead", "agt_backend"]);
    assert_eq!(council.paused.len(), 1);
    assert_eq!(council.paused[0].id.as_str(), "agt_architect");
    // Live means no lookup tools, in either mode; the skill revision comes along.
    assert!(council.agents.iter().all(|a| a.agent.tools.is_empty()));
    assert_eq!(council.agents[0].skill_rev, Rev(3));

    let muted = [AgentId::new("agt_teamlead")];
    let council = select(&snapshot(), &v, &conditions(&one, &muted));
    assert_eq!(ids(&council), ["agt_backend"]);
    assert_eq!(council.muted.len(), 1);
    assert_eq!(council.muted[0].id.as_str(), "agt_teamlead");

    let planning = CallTypeId("planning".into());
    let mut post = conditions(&planning, &[]);
    post.phase = CouncilPhase::PostCall;
    let council = select(&snapshot(), &v, &post);
    assert_eq!(council.mode, CouncilMode::Parallel);
    assert_eq!(ids(&council), ["agt_designer"]);
    assert_eq!(council.agents[0].agent.tools, ["mcp__noter__search_calls"]);
}

#[test]
fn the_flag_or_an_off_mode_selects_no_agents() {
    let v = accounts(false);
    let one = CallTypeId("one_on_one".into());
    let mut flag_off = conditions(&one, &[]);
    flag_off.flag = false;
    let council = select(&snapshot(), &v, &flag_off);
    assert_eq!((council.mode, council.agents.len()), (CouncilMode::Off, 0));

    let mut snap = snapshot();
    snap.modes
        .insert("one_on_one".into(), (CouncilMode::Off, CouncilMode::Fused));
    let council = select(&snap, &v, &conditions(&one, &[]));
    assert_eq!((council.mode, council.agents.len()), (CouncilMode::Off, 0));
}

#[test]
fn a_local_only_call_runs_teamlead_and_architect_locally_or_nothing() {
    let one = CallTypeId("one_on_one".into());
    let mut local = conditions(&one, &[]);
    local.local_only = true;
    let council = select(&snapshot(), &accounts(true), &local);
    assert_eq!(ids(&council), ["agt_teamlead", "agt_architect"]);
    assert!(council
        .agents
        .iter()
        .all(|a| a.agent.runtime == RuntimeChoice::Local && a.agent.model == "llama-8b"));
    let council = select(&snapshot(), &accounts(false), &local);
    assert_eq!((council.mode, council.agents.len()), (CouncilMode::Off, 0));
}

#[test]
fn a_skill_resets_to_its_role_or_template_text() {
    let builtin = row("agt_architect", RuntimeChoice::Local, &[]);
    assert!(builtin.default_skill().starts_with("# Architect"));
    let mut added = row("agt_01", RuntimeChoice::Local, &[]);
    added.builtin = false;
    added.template = Some("security_reviewer".into());
    assert!(added.default_skill().starts_with("# Security reviewer"));
    added.template = None;
    assert_eq!(added.default_skill(), "");
}

#[test]
fn shares_of_the_built_in_roles_leave_room_for_added_agents() {
    let total: u32 = BUILT_IN.iter().map(|r| u32::from(r.budget_share)).sum();
    assert_eq!(total, 82);
}

#[test]
fn with_the_council_off_the_first_eligible_agent_runs_alone() {
    let v = accounts(false);
    let one = CallTypeId("one_on_one".into());
    let mut single = conditions(&one, &[]);
    single.council = false;
    let council = select(&snapshot(), &v, &single);
    assert_eq!(ids(&council), ["agt_teamlead"]);
    // Nothing beyond that one is reported: the paused Architect comes after it.
    assert!(council.paused.is_empty() && council.muted.is_empty());
}
