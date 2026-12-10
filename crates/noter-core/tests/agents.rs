//! FEATURE cpt-noter-feature-core-agents against the real core: the registry and its built-in
//! roles, both M4 stories, role skills on disk, window scopes and History.
// @cpt-dod:cpt-noter-dod-core-agents-validation:p1

#[path = "common/events.rs"]
mod common_events;
#[path = "common/postcall.rs"]
mod postcall_common;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::Arc;

use common_events::Events;
use noter_core::testing::{self, CouncilPhase};
use noter_core::{
    Adapters, Core, CoreDeps, MemorySecrets, Scripted, ScriptedAccountCli, ToolScript,
};
use noter_protocol::error::{RuntimeUnavailableReason, ValidationRule};
use noter_protocol::ipc::{dispatch_json, event_names, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;
use test_support::FixedClock;

struct World {
    core: Arc<Core>,
    events: Arc<Events>,
    cli: ScriptedAccountCli,
    llm: Scripted,
}

fn open(dir: &Path) -> World {
    let events = Arc::new(Events::default());
    let cli = ScriptedAccountCli::new();
    let llm = Scripted::new();
    let deps = CoreDeps {
        llm: Adapters::scripted(&llm),
        secrets: Arc::new(MemorySecrets::default()),
        account_cli: Arc::new(cli.clone()),
        ..CoreDeps::new(Arc::new(FixedClock::at(1_790_000_000_000)), events.clone())
    };
    let core = Arc::new(Core::open(dir, deps).expect("core opens"));
    core.start_first_run();
    World {
        core,
        events,
        cli,
        llm,
    }
}

fn from(label: WindowLabel) -> CommandCtx {
    CommandCtx {
        caller: Caller::Window { label },
    }
}

fn main() -> CommandCtx {
    from(WindowLabel::Main)
}

fn id(s: &str) -> AgentId {
    AgentId::new(s)
}

fn ct(s: &str) -> CallTypeId {
    CallTypeId(s.into())
}

async fn view(w: &World) -> AgentsView {
    w.core.agents_get(&main(), NoArgs {}).await.unwrap()
}

async fn agent(w: &World, agent: &str) -> AgentView {
    view(w)
        .await
        .agents
        .into_iter()
        .find(|a| a.id.as_str() == agent)
        .unwrap()
}

async fn update(w: &World, agent: &str, patch: AgentPatch) -> Result<AgentMutation, CoreError> {
    let rev = self::agent(w, agent).await.rev;
    w.core
        .agent_update(
            &main(),
            AgentUpdateArgs {
                agent_id: id(agent),
                rev,
                patch,
            },
        )
        .await
}

fn rule(e: &CoreError) -> Option<(String, ValidationRule)> {
    match &e.detail {
        Some(ErrorDetail::Validation { field, rule }) => Some((field.clone(), *rule)),
        _ => None,
    }
}

fn row<'a>(v: &'a AgentsView, call_type: &str) -> &'a CouncilModeRow {
    v.council
        .iter()
        .find(|r| r.call_type.0 == call_type)
        .unwrap()
}

/// A signed-in account through its scripted CLI.
async fn sign_in(w: &World, provider: AccountProvider) {
    let tool = match provider {
        AccountProvider::Claude => {
            r#"{"tool":"claude_code","installed":true,"version":"2.1.296",
            "identity":{"email":"ann@example.com","plan":"Max"}}"#
        }
        AccountProvider::Chatgpt => {
            r#"{"tool":"codex","installed":true,"version":"0.163.0",
            "identity":{"email":"bob@example.com","plan":"Enterprise"}}"#
        }
    };
    w.cli.set(serde_json::from_str::<ToolScript>(tool).unwrap());
    w.core
        .account_use_existing(
            &from(WindowLabel::Settings),
            AccountProviderArgs {
                provider,
                personal_use_confirmed: Some(true),
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn the_six_built_in_roles_are_seeded_with_their_skill_files() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let v = view(&w).await;
    let names: Vec<&str> = v.agents.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Product manager",
            "Designer",
            "Backend engineer",
            "Frontend engineer",
            "Teamlead",
            "Architect"
        ]
    );
    assert!(v.agents.iter().all(|a| a.builtin && a.enabled));
    assert_eq!(v.budget_total_pct, 82);
    assert_eq!(v.live_call, None);
    let architect = &v.agents[5];
    assert_eq!(architect.skill_path, "skills/roles/architect/SKILL.md");
    assert!(dir.path().join(&architect.skill_path).exists());
    // One council row per call type, with the settings' default modes.
    let one = row(&v, "one_on_one");
    assert_eq!(
        (one.live, one.post_call),
        (CouncilMode::Fused, CouncilMode::Parallel)
    );
    assert_eq!(one.agents.len(), 6);
    // Reopening seeds nothing again.
    drop(w);
    let w = open(dir.path());
    assert_eq!(view(&w).await.agents.len(), 6);
}

// cpt-noter-seq-agents-add-agent: Security reviewer from its template, on Incident with 10 %,
// switched on; an over-budget share is refused with the saved totals kept; a missing Codex key
// is repaired with the signed-in ChatGPT account, and Undo puts the old runtime back.
#[tokio::test]
async fn cpt_noter_seq_agents_add_agent() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let created = w
        .core
        .agent_create(
            &main(),
            AgentCreateArgs {
                template: AgentTemplate::SecurityReviewer,
                name: None,
            },
        )
        .await
        .unwrap();
    let sec = created.agent.id.as_str().to_string();
    assert!(sec.starts_with("agt_"));
    assert_eq!(created.agent.name, "Security reviewer");
    assert!(!created.agent.enabled && !created.agent.builtin);
    assert_eq!(created.agent.status, AgentStatus::Disabled);
    assert_eq!(created.agent.stats.useful_share, None);
    assert_eq!(created.agent.order, 6);
    let skill = w
        .core
        .agent_skill_get(&main(), AgentIdArgs { agent_id: id(&sec) })
        .await
        .unwrap();
    assert!(skill.body_md.starts_with("# Security reviewer") && skill.is_default);
    assert!(w
        .events
        .named(event_names::ENTITY_CHANGED)
        .iter()
        .any(|e| e["agent"]["id"] == sec));

    let incident = update(
        &w,
        &sec,
        AgentPatch {
            call_types: Some(vec![ct("incident")]),
            budget_share: Some(10),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(incident.agent.rev, Rev(2));
    let on = update(
        &w,
        &sec,
        AgentPatch {
            enabled: Some(true),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    // No Anthropic key and no Claude account: paused with a reason, Settings repairs it.
    assert_eq!(
        on.agent.status,
        AgentStatus::Paused {
            reason: RuntimeUnavailableReason::NoKey,
            fix: None
        }
    );
    let v = view(&w).await;
    assert_eq!(v.budget_total_pct, 92);
    assert!(row(&v, "incident").agents.contains(&id(&sec)));

    // Error — Budget shares over 100 %: nothing saved.
    let over = update(
        &w,
        &sec,
        AgentPatch {
            budget_share: Some(30),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(over.code, ErrorCode::InvalidInput);
    assert_eq!(
        rule(&over),
        Some(("budget_share".into(), ValidationRule::OutOfRange))
    );
    assert_eq!(view(&w).await.budget_total_pct, 92);
    update(
        &w,
        "agt_architect",
        AgentPatch {
            budget_share: Some(6),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    update(
        &w,
        &sec,
        AgentPatch {
            budget_share: Some(30),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(view(&w).await.budget_total_pct, 100);

    // A stale revision is a conflict with the current one.
    let stale = w
        .core
        .agent_update(
            &main(),
            AgentUpdateArgs {
                agent_id: id(&sec),
                rev: Rev(1),
                patch: AgentPatch {
                    name: Some("Sec".into()),
                    ..AgentPatch::default()
                },
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        stale.detail,
        Some(ErrorDetail::Conflict {
            current_rev: Rev(4)
        })
    );

    // Other path — Fix with your signed-in account.
    update(
        &w,
        "agt_designer",
        AgentPatch {
            runtime: Some(RuntimeChoice::CodexApiKey),
            model: Some("gpt-5-codex".into()),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    sign_in(&w, AccountProvider::Chatgpt).await;
    let designer = agent(&w, "agt_designer").await;
    let AgentStatus::Paused { reason, fix } = designer.status.clone() else {
        panic!("{:?}", designer.status)
    };
    assert_eq!(
        (reason, fix),
        (
            RuntimeUnavailableReason::NoKey,
            Some(RuntimeChoice::ChatgptAccount)
        )
    );
    let fixed = update(
        &w,
        "agt_designer",
        AgentPatch {
            runtime: fix,
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(fixed.agent.status, AgentStatus::Ok);
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: fixed.change_id,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        agent(&w, "agt_designer").await.runtime,
        RuntimeChoice::CodexApiKey
    );

    // Other path — New agent on your own account, once it is offered first. Binding switches
    // the existing agents it names; an unknown one writes nothing.
    let bind = |agent_ids: Vec<AgentId>| AccountBindArgs {
        provider: AccountProvider::Chatgpt,
        agent_ids,
        default_for_new_agents: true,
    };
    let unknown = w
        .core
        .account_bind_agents(&main(), bind(vec![id("agt_frontend"), id("agt_nobody")]))
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    assert_eq!(
        agent(&w, "agt_frontend").await.runtime,
        RuntimeChoice::ClaudeApiKey
    );
    let bound = w
        .core
        .account_bind_agents(&main(), bind(vec![id("agt_frontend")]))
        .await
        .unwrap();
    let frontend = agent(&w, "agt_frontend").await;
    assert_eq!(frontend.runtime, RuntimeChoice::ChatgptAccount);
    assert_eq!(frontend.status, AgentStatus::Ok);
    let finance = w
        .core
        .agent_create(
            &main(),
            AgentCreateArgs {
                template: AgentTemplate::Finance,
                name: Some("Finance".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(finance.agent.runtime, RuntimeChoice::ChatgptAccount);
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: bound.change_id,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        agent(&w, "agt_frontend").await.runtime,
        RuntimeChoice::ClaudeApiKey
    );
}

// cpt-noter-seq-agents-tune-council: Designer leaves 1:1 only; reorder; fused live and parallel
// post-call; restore a missing built-in skill; turn a logged self-switch-off back on; a live
// edit reaches the next tick.
#[tokio::test]
async fn cpt_noter_seq_agents_tune_council() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let all = agent(&w, "agt_designer").await.call_types;
    let without: Vec<CallTypeId> = all.into_iter().filter(|t| t.0 != "one_on_one").collect();
    update(
        &w,
        "agt_designer",
        AgentPatch {
            call_types: Some(without),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    let v = view(&w).await;
    assert!(!row(&v, "one_on_one").agents.contains(&id("agt_designer")));
    assert!(row(&v, "planning").agents.contains(&id("agt_designer")));

    // Reorder: a full permutation only.
    let mut order: Vec<AgentId> = v.agents.iter().map(|a| a.id.clone()).collect();
    order.reverse();
    let reordered = w
        .core
        .agents_reorder(
            &main(),
            AgentsReorderArgs {
                order: order.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(reordered.agents[0].id.as_str(), "agt_architect");
    assert_eq!(reordered.agents[0].order, 0);
    let mut missing = order.clone();
    missing.pop();
    let err = w
        .core
        .agents_reorder(&main(), AgentsReorderArgs { order: missing })
        .await
        .unwrap_err();
    assert_eq!(
        rule(&err),
        Some(("order".into(), ValidationRule::InvalidFormat))
    );
    let mut twice = order.clone();
    twice[1] = twice[0].clone();
    let err = w
        .core
        .agents_reorder(&main(), AgentsReorderArgs { order: twice })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidInput);
    let mut unknown = order.clone();
    unknown[0] = id("agt_nobody");
    let err = w
        .core
        .agents_reorder(&main(), AgentsReorderArgs { order: unknown })
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);

    // Council modes per call type.
    let v = w
        .core
        .council_set_mode(
            &main(),
            CouncilModeArgs {
                call_type: ct("planning"),
                live: CouncilMode::Fused,
                post_call: CouncilMode::Parallel,
            },
        )
        .await
        .unwrap();
    let planning = row(&v, "planning");
    assert_eq!(
        (planning.live, planning.post_call),
        (CouncilMode::Fused, CouncilMode::Parallel)
    );
    let v = w
        .core
        .council_set_mode(
            &main(),
            CouncilModeArgs {
                call_type: ct("standup"),
                live: CouncilMode::Off,
                post_call: CouncilMode::Fused,
            },
        )
        .await
        .unwrap();
    assert_eq!(row(&v, "standup").live, CouncilMode::Off);
    let err = w
        .core
        .council_set_mode(
            &main(),
            CouncilModeArgs {
                call_type: ct("party"),
                live: CouncilMode::Fused,
                post_call: CouncilMode::Fused,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        rule(&err),
        Some(("call_type".into(), ValidationRule::InvalidFormat))
    );

    // Error — Skill file missing: reported, then restored from the built-in text.
    let architect = AgentIdArgs {
        agent_id: id("agt_architect"),
    };
    std::fs::remove_file(dir.path().join("skills/roles/architect/SKILL.md")).unwrap();
    let gone = w
        .core
        .agent_skill_get(&main(), architect.clone())
        .await
        .unwrap();
    assert!(gone.missing);
    assert!(!dir.path().join("skills/roles/architect/SKILL.md").exists());
    let reset = w
        .core
        .agent_skill_reset(&main(), architect.clone())
        .await
        .unwrap();
    assert!(!reset.missing && reset.is_default);
    assert_eq!(reset.rev, Rev(gone.rev.0 + 1));
    let back = w
        .core
        .agent_skill_get(&main(), architect.clone())
        .await
        .unwrap();
    assert!(!back.missing && back.body_md.starts_with("# Architect"));

    // Error — Agent switched itself off: Turn On ticks 1:1 again and clears the switch-off.
    testing::switch_agent_off(&w.core, "agt_teamlead", "one_on_one", 82).unwrap();
    let teamlead = agent(&w, "agt_teamlead").await;
    let AgentStatus::SwitchedOff {
        call_type,
        after_calls,
        dismissed_pct,
        change_id,
        acknowledged,
    } = teamlead.status.clone()
    else {
        panic!("{:?}", teamlead.status)
    };
    assert_eq!(
        (call_type, after_calls, dismissed_pct, acknowledged),
        (ct("one_on_one"), 10, 82, false)
    );
    // The logged switch is the change History's Undo takes.
    assert!(change_id.is_some());
    // A later switch-off for another type leaves the notice on the first one, with its change.
    testing::switch_agent_off(&w.core, "agt_teamlead", "standup", 90).unwrap();
    let both = agent(&w, "agt_teamlead").await;
    let AgentStatus::SwitchedOff {
        change_id: first,
        call_type: shown,
        ..
    } = both.status.clone()
    else {
        panic!("{:?}", both.status)
    };
    assert_eq!((shown, first), (ct("one_on_one"), change_id.clone()));
    let teamlead = both;
    assert!(!teamlead.call_types.contains(&ct("one_on_one")));
    assert!(!row(&view(&w).await, "one_on_one")
        .agents
        .contains(&id("agt_teamlead")));
    let mut again = teamlead.call_types.clone();
    again.push(ct("one_on_one"));
    let on = update(
        &w,
        "agt_teamlead",
        AgentPatch {
            call_types: Some(again),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    // 1:1 is back on; the standup switch-off is now the one the notice names.
    assert!(matches!(
        on.agent.status,
        AgentStatus::SwitchedOff { ref call_type, .. } if *call_type == ct("standup")
    ));
    assert!(row(&view(&w).await, "one_on_one")
        .agents
        .contains(&id("agt_teamlead")));

    // Other path — During a live call: the next tick reads the committed registry.
    sign_in(&w, AccountProvider::Chatgpt).await;
    update(
        &w,
        "agt_designer",
        AgentPatch {
            runtime: Some(RuntimeChoice::ChatgptAccount),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    testing::set_copilot_flag(&w.core, true);
    let tick = |w: &World| {
        testing::effective_council(&w.core, &ct("planning"), CouncilPhase::Live, &[], false)
            .unwrap()
    };
    let before = tick(&w);
    assert_eq!(before.mode, CouncilMode::Fused);
    assert!(before
        .agents
        .iter()
        .any(|a| a.agent.id.as_str() == "agt_designer"));
    assert!(before.agents.iter().all(|a| a.agent.tools.is_empty()));
    update(
        &w,
        "agt_designer",
        AgentPatch {
            enabled: Some(false),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    let after = tick(&w);
    assert!(!after
        .agents
        .iter()
        .any(|a| a.agent.id.as_str() == "agt_designer"));
    // The standup council is off live, and the flag off turns every council off.
    let standup =
        testing::effective_council(&w.core, &ct("standup"), CouncilPhase::Live, &[], false)
            .unwrap();
    assert_eq!((standup.mode, standup.agents.len()), (CouncilMode::Off, 0));
    testing::set_copilot_flag(&w.core, false);
    assert_eq!(tick(&w).mode, CouncilMode::Off);
}

/// One word per reason, to compare lists: the switch-offs by their call type.
fn reason_words(a: &AgentView) -> Vec<String> {
    a.reasons
        .iter()
        .map(|r| match r {
            AgentStatus::Ok => "ok".into(),
            AgentStatus::Paused { .. } => "paused".into(),
            AgentStatus::SwitchedOff { call_type, .. } => format!("off:{}", call_type.0),
            AgentStatus::Disabled => "disabled".into(),
        })
        .collect()
}

// #1537 (contract #1424): `reasons` lists every current reason in `status`'s order, Disabled,
// each switched-off call type, Paused, and `status` is the first of them.
#[tokio::test]
async fn an_agent_lists_every_current_reason_and_its_status_is_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    // A fresh install has no key: the unavailable runtime is the one reason.
    let fresh = agent(&w, "agt_teamlead").await;
    assert_eq!(reason_words(&fresh), ["paused"]);
    assert_eq!(fresh.status, fresh.reasons[0]);

    testing::switch_agent_off(&w.core, "agt_teamlead", "one_on_one", 82).unwrap();
    testing::switch_agent_off(&w.core, "agt_teamlead", "standup", 90).unwrap();
    let both = agent(&w, "agt_teamlead").await;
    // Paused stays listed behind the switch-offs that hide it from `status`.
    let expected = ["off:one_on_one", "off:standup", "paused"];
    assert_eq!(reason_words(&both), expected);
    assert_eq!(both.status, both.reasons[0]);
    // Each switch-off names the change that made it, for its own Undo.
    let changes: Vec<_> = both.reasons[..2]
        .iter()
        .map(|r| match r {
            AgentStatus::SwitchedOff { change_id, .. } => change_id.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(changes.iter().all(Option::is_some), "{changes:?}");
    assert_ne!(changes[0], changes[1]);

    // The second switch-off's notice is acknowledged on its own.
    let acked = w
        .core
        .agent_switched_off_ack(
            &main(),
            AgentCallTypeArgs {
                agent_id: id("agt_teamlead"),
                call_type: ct("standup"),
            },
        )
        .await
        .unwrap();
    let acks: Vec<bool> = acked.reasons[..2]
        .iter()
        .map(|r| {
            matches!(
                r,
                AgentStatus::SwitchedOff {
                    acknowledged: true,
                    ..
                }
            )
        })
        .collect();
    assert_eq!(acks, [false, true]);

    // Disabled comes first and hides nothing.
    let off = update(
        &w,
        "agt_teamlead",
        AgentPatch {
            enabled: Some(false),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        reason_words(&off.agent),
        ["disabled", "off:one_on_one", "off:standup", "paused"]
    );
    assert_eq!(off.agent.status, AgentStatus::Disabled);
}

#[tokio::test]
async fn an_added_agent_is_removed_with_its_skill_archived_and_undo_brings_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let err = w
        .core
        .agent_remove(
            &main(),
            AgentIdArgs {
                agent_id: id("agt_pm"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        rule(&err),
        Some(("agent_id".into(), ValidationRule::InvalidFormat))
    );
    assert_eq!(view(&w).await.agents.len(), 6);

    let qa = w
        .core
        .agent_create(
            &main(),
            AgentCreateArgs {
                template: AgentTemplate::Qa,
                name: Some(" QA lead ".into()),
            },
        )
        .await
        .unwrap()
        .agent;
    assert_eq!(qa.name, "QA lead");
    let skill_dir = dir.path().join("skills/roles").join(qa.id.as_str());
    assert!(skill_dir.join("SKILL.md").exists());
    let removed = w
        .core
        .agent_remove(
            &main(),
            AgentIdArgs {
                agent_id: qa.id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(removed.deleted, 1);
    assert!(!skill_dir.exists());
    let archive = std::fs::read_dir(dir.path().join("skills/roles/.archive"))
        .unwrap()
        .count();
    assert_eq!(archive, 1);
    assert_eq!(view(&w).await.agents.len(), 6);
    let gone = w.events.named(event_names::ENTITY_CHANGED);
    assert!(gone
        .iter()
        .any(|e| e["type"] == "removed" && e["id"] == qa.id.as_str()));
    let again = w
        .core
        .agent_remove(
            &main(),
            AgentIdArgs {
                agent_id: qa.id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::NotFound);

    // History: the removal is one undoable change; Undo restores the row and its skill file.
    let page = w
        .core
        .history_list(
            &main(),
            serde_json::from_value(
                json!({ "target": { "type": "all" }, "actor": "all", "page": {} }),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let change = page
        .rows
        .iter()
        .find(|c| c.summary == "Removed agent QA lead")
        .unwrap();
    assert_eq!(change.entity.kind, EntityKind::Agent);
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: change.id.clone(),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(view(&w).await.agents.len(), 7);
    assert!(skill_dir.join("SKILL.md").exists());
}

#[tokio::test]
async fn a_skill_save_is_versioned_and_a_failed_replace_keeps_the_last_saved_body() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let pm = AgentIdArgs {
        agent_id: id("agt_pm"),
    };
    let first = w.core.agent_skill_get(&main(), pm.clone()).await.unwrap();
    let saved = w
        .core
        .agent_skill_save(
            &main(),
            AgentSkillSaveArgs {
                agent_id: id("agt_pm"),
                rev: first.rev,
                body_md: "# PM\n\nMine.\n".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!((saved.rev, saved.is_default), (Rev(first.rev.0 + 1), false));
    let file = dir.path().join("skills/roles/pm/SKILL.md");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# PM\n\nMine.\n");
    let stale = w
        .core
        .agent_skill_save(
            &main(),
            AgentSkillSaveArgs {
                agent_id: id("agt_pm"),
                rev: first.rev,
                body_md: "# Old".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        stale.detail,
        Some(ErrorDetail::Conflict {
            current_rev: saved.rev
        })
    );
    let unknown = w
        .core
        .agent_skill_get(
            &main(),
            AgentIdArgs {
                agent_id: id("agt_nobody"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);

    // The replace cannot happen (a folder stands where the file goes): nothing is committed.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("blocker")).unwrap();
    let failed = w
        .core
        .agent_skill_save(
            &main(),
            AgentSkillSaveArgs {
                agent_id: id("agt_pm"),
                rev: saved.rev,
                body_md: "# Lost".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(failed.code, ErrorCode::Internal);
    std::fs::remove_dir_all(&file).unwrap();
    let after = w.core.agent_skill_get(&main(), pm.clone()).await.unwrap();
    assert_eq!(
        (after.rev, after.missing, after.body_md.as_str()),
        (saved.rev, true, "# PM\n\nMine.\n")
    );
    let staged = std::fs::read_dir(dir.path().join("skills/roles/pm")).unwrap();
    assert!(staged
        .flatten()
        .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")));

    // History holds the previous body: Undo of the save rewrites the file with it.
    std::fs::write(
        dir.path().join("skills/roles/pm/SKILL.md"),
        "# PM\n\nMine.\n",
    )
    .unwrap();
    let page = w
        .core
        .history_list(
            &main(),
            serde_json::from_value(
                json!({ "target": { "type": "all" }, "actor": "all", "page": {} }),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let change = page
        .rows
        .iter()
        .find(|c| c.summary == "Edited the Product manager skill")
        .unwrap();
    assert_eq!(change.entity.kind, EntityKind::Agent);
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: change.id.clone(),
                },
            },
        )
        .await
        .unwrap();
    assert!(
        std::fs::read_to_string(dir.path().join("skills/roles/pm/SKILL.md"))
            .unwrap()
            .starts_with("# Product manager")
    );
    // The undone save takes its revision back, so a save from the old editor is a conflict.
    let undone = w.core.agent_skill_get(&main(), pm.clone()).await.unwrap();
    assert_eq!(undone.rev, first.rev);

    // Undoing an unrelated edit leaves the user's direct file edit alone.
    let renamed = update(
        &w,
        "agt_pm",
        AgentPatch {
            name: Some("PM".into()),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    std::fs::write(&file, "# Edited outside Noter").unwrap();
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: renamed.change_id.clone(),
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "# Edited outside Noter"
    );

    // Undoing an unrelated edit also leaves a skill file the user deleted missing.
    std::fs::remove_file(&file).unwrap();
    w.core
        .change_redo(
            &main(),
            RedoArgs {
                target: UndoTarget::Change {
                    change_id: renamed.change_id,
                },
            },
        )
        .await
        .unwrap();
    assert!(!file.exists());
}

#[tokio::test]
async fn reopening_rolls_back_an_interrupted_skill_replace() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let pm = AgentIdArgs {
        agent_id: id("agt_pm"),
    };
    let original = w.core.agent_skill_get(&main(), pm.clone()).await.unwrap();
    drop(w);

    let skill = dir.path().join("skills/roles/pm/SKILL.md");
    let pending = skill.with_extension("md.pending");
    std::fs::write(
        &pending,
        json!({"rev": original.rev.0, "previous": original.body_md.as_bytes()}).to_string(),
    )
    .unwrap();
    std::fs::write(&skill, "# Interrupted save").unwrap();

    let w = open(dir.path());
    assert_eq!(w.core.agent_skill_get(&main(), pm).await.unwrap(), original);
    assert!(!pending.exists());
}

#[tokio::test]
async fn account_binding_rolls_back_agents_when_the_preference_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    sign_in(&w, AccountProvider::Chatgpt).await;
    let conn = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    conn.execute_batch(
        "CREATE TRIGGER block_account_change BEFORE INSERT ON changes
         WHEN NEW.reason = 'account_bind_agents' AND NEW.entity_type = 'setting'
         BEGIN SELECT RAISE(ABORT, 'account write failed'); END;",
    )
    .unwrap();
    w.core
        .account_bind_agents(
            &main(),
            AccountBindArgs {
                provider: AccountProvider::Chatgpt,
                agent_ids: vec![id("agt_frontend")],
                default_for_new_agents: true,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        agent(&w, "agt_frontend").await.runtime,
        RuntimeChoice::ClaudeApiKey
    );
}

#[tokio::test]
async fn concurrent_agent_shares_cannot_exceed_the_total_cap() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let conn = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let launched = Arc::new(std::sync::Barrier::new(3));
    let mut updates = vec![];
    for name in ["agt_teamlead", "agt_architect"] {
        let current = agent(&w, name).await;
        let core = w.core.clone();
        let launched = launched.clone();
        let runtime = tokio::runtime::Handle::current();
        updates.push(std::thread::spawn(move || {
            launched.wait();
            runtime.block_on(core.agent_update(
                &main(),
                AgentUpdateArgs {
                    agent_id: current.id,
                    rev: current.rev,
                    patch: AgentPatch {
                        budget_share: Some(current.budget_share + 15),
                        ..AgentPatch::default()
                    },
                },
            ))
        }));
    }
    launched.wait();
    std::thread::sleep(std::time::Duration::from_millis(300));
    conn.execute_batch("COMMIT").unwrap();
    let mut accepted = 0;
    for update in updates {
        match update.join().unwrap() {
            Ok(_) => accepted += 1,
            Err(error) => assert_eq!(
                rule(&error),
                Some(("budget_share".into(), ValidationRule::OutOfRange))
            ),
        }
    }
    assert_eq!(accepted, 1);
    assert_eq!(view(&w).await.budget_total_pct, 97);
}

#[tokio::test]
async fn undo_cannot_restore_a_share_that_no_longer_fits_the_total_cap() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let reduced = update(
        &w,
        "agt_teamlead",
        AgentPatch {
            budget_share: Some(0),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    let architect = agent(&w, "agt_architect").await;
    update(
        &w,
        architect.id.as_str(),
        AgentPatch {
            budget_share: Some(architect.budget_share + 19),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();

    let before = view(&w).await;
    let err = w
        .core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: reduced.change_id,
                },
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        rule(&err),
        Some(("budget_share".into(), ValidationRule::OutOfRange))
    );
    assert_eq!(view(&w).await.agents, before.agents);
}

#[tokio::test]
async fn edits_are_checked_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    for (patch, field) in [
        (
            AgentPatch {
                name: Some("  ".into()),
                ..AgentPatch::default()
            },
            "name",
        ),
        (
            AgentPatch {
                model: Some(String::new()),
                ..AgentPatch::default()
            },
            "model",
        ),
        (
            AgentPatch {
                tools: Some(vec!["mcp__noter__pin_item".into()]),
                ..AgentPatch::default()
            },
            "tools",
        ),
        (
            AgentPatch {
                call_types: Some(vec![ct("party")]),
                ..AgentPatch::default()
            },
            "call_types",
        ),
        (
            AgentPatch {
                budget_share: Some(101),
                ..AgentPatch::default()
            },
            "budget_share",
        ),
        (AgentPatch::default(), "patch"),
    ] {
        let err = update(&w, "agt_pm", patch).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput, "{field}");
        assert_eq!(rule(&err).map(|r| r.0), Some(field.to_string()));
    }
    assert_eq!(agent(&w, "agt_pm").await.rev, Rev(1));
    let ok = update(
        &w,
        "agt_pm",
        AgentPatch {
            name: Some("PM".into()),
            tools: Some(vec!["mcp__noter__search_calls".into()]),
            effort: Some(Effort::High),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (ok.agent.name.as_str(), ok.agent.effort),
        ("PM", Effort::High)
    );
    let missing = w
        .core
        .agent_update(
            &main(),
            AgentUpdateArgs {
                agent_id: id("agt_nobody"),
                rev: Rev(1),
                patch: AgentPatch::default(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    let blank = w
        .core
        .agent_create(
            &main(),
            AgentCreateArgs {
                template: AgentTemplate::Blank,
                name: Some(" ".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        rule(&blank),
        Some(("name".into(), ValidationRule::Required))
    );
}

#[tokio::test]
async fn the_registry_is_read_from_main_settings_and_first_run_and_changed_from_main_only() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    for label in [
        WindowLabel::Main,
        WindowLabel::Settings,
        WindowLabel::FirstRun,
    ] {
        let v = dispatch_json(&*w.core, &from(label), "agents_get", json!({}), None)
            .await
            .unwrap();
        assert_eq!(v["agents"].as_array().unwrap().len(), 6);
    }
    for (name, args) in [
        ("agent_create", json!({ "template": "qa" })),
        (
            "agent_update",
            json!({ "agent_id": "agt_pm", "rev": 1, "patch": {} }),
        ),
        ("agents_reorder", json!({ "order": [] })),
        ("agent_remove", json!({ "agent_id": "agt_pm" })),
        ("agent_skill_get", json!({ "agent_id": "agt_pm" })),
        (
            "agent_skill_save",
            json!({ "agent_id": "agt_pm", "rev": 1, "body_md": "" }),
        ),
        ("agent_skill_reset", json!({ "agent_id": "agt_pm" })),
        (
            "council_set_mode",
            json!({ "call_type": "planning", "live": "off", "post_call": "off" }),
        ),
    ] {
        let err = dispatch_json(&*w.core, &from(WindowLabel::Settings), name, args, None)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::WindowNotAllowed, "{name}");
    }
    let created = dispatch_json(
        &*w.core,
        &main(),
        "agent_create",
        json!({ "template": "customer" }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(created["agent"]["name"], "Customer");
    assert!(created["change_id"].is_string());
}

/// Runs the post-call job of `call` and returns its last section (the role reviews).
async fn post_call_last_section(w: &World, call: &str) -> OutputSection {
    postcall_common::seed_live_call(&w.core, call, 3, 1_790_000_000_000, None);
    let req = noter_core::Request::for_call(
        JobKind::PostCall,
        noter_core::Trigger::AfterCall,
        &CallId::new(call),
    );
    let run = w.core.scheduler().trigger(req).unwrap().expect("queued");
    for _ in 0..200 {
        let status = w.core.scheduler().runs().unwrap();
        let status = status.iter().find(|r| r.id == run).map(|r| r.status);
        if matches!(status, Some(JobRunStatus::Succeeded | JobRunStatus::Failed)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let outputs = w
        .core
        .outputs_get(
            &main(),
            CallIdArgs {
                call_id: CallId::new(call),
            },
        )
        .await
        .unwrap();
    outputs.sections.last().unwrap().clone()
}

async fn post_call_reviews(w: &World, call: &str) -> Vec<RoleReview> {
    post_call_last_section(w, call).await.reviews
}

fn received(w: &World, skill: &str) -> usize {
    w.llm.received().iter().filter(|r| r.skill == skill).count()
}

#[tokio::test]
async fn a_fused_post_call_council_makes_one_request_and_a_parallel_one_makes_one_per_agent() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    testing::set_copilot_flag(&w.core, true);
    sign_in(&w, AccountProvider::Chatgpt).await;
    for agent in [
        "agt_teamlead",
        "agt_pm",
        "agt_architect",
        "agt_frontend",
        "agt_backend",
        "agt_designer",
    ] {
        let patch = AgentPatch {
            runtime: Some(RuntimeChoice::ChatgptAccount),
            ..AgentPatch::default()
        };
        update(&w, agent, patch).await.unwrap();
    }
    let set = |mode| CouncilModeArgs {
        call_type: ct("planning"),
        live: CouncilMode::Off,
        post_call: mode,
    };
    w.core
        .council_set_mode(&main(), set(CouncilMode::Parallel))
        .await
        .unwrap();
    let parallel = post_call_reviews(&w, "call_par").await;
    assert!(parallel.len() > 1, "several agents can review");
    assert_eq!(received(&w, "role-review"), parallel.len());
    assert_eq!(received(&w, "role-reviews-fused"), 0);

    w.core
        .council_set_mode(&main(), set(CouncilMode::Fused))
        .await
        .unwrap();
    let fused = post_call_reviews(&w, "call_fus").await;
    assert_eq!(received(&w, "role-reviews-fused"), 1, "one shared request");
    assert_eq!(
        received(&w, "role-review"),
        parallel.len(),
        "no per-agent request"
    );
    assert_eq!(fused.len(), parallel.len());
}

#[tokio::test]
async fn after_a_call_each_eligible_agent_writes_its_role_review_last() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    testing::set_copilot_flag(&w.core, true);
    sign_in(&w, AccountProvider::Chatgpt).await;
    // Only Architect has a runtime that can run; the other roles wait paused.
    update(
        &w,
        "agt_architect",
        AgentPatch {
            runtime: Some(RuntimeChoice::ChatgptAccount),
            ..AgentPatch::default()
        },
    )
    .await
    .unwrap();
    postcall_common::seed_live_call(&w.core, "call_rev", 3, 1_790_000_000_000, None);
    let req = noter_core::Request::for_call(
        JobKind::PostCall,
        noter_core::Trigger::AfterCall,
        &CallId::new("call_rev"),
    );
    let run = w.core.scheduler().trigger(req).unwrap().expect("queued");
    let done = |w: &World| {
        w.core
            .scheduler()
            .runs()
            .unwrap()
            .into_iter()
            .find(|r| r.id == run)
            .map(|r| r.status)
    };
    for _ in 0..200 {
        if matches!(
            done(&w),
            Some(JobRunStatus::Succeeded | JobRunStatus::Failed)
        ) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(done(&w), Some(JobRunStatus::Succeeded));
    let outputs = w
        .core
        .outputs_get(
            &main(),
            CallIdArgs {
                call_id: CallId::new("call_rev"),
            },
        )
        .await
        .unwrap();
    let last = outputs.sections.last().unwrap();
    assert_eq!(
        (last.kind, last.state.clone()),
        (SectionKind::RoleReviews, SectionState::Ready)
    );
    assert_eq!(last.reviews.len(), 1);
    let review = &last.reviews[0];
    assert_eq!(
        (review.agent.id.as_str(), review.agent.name.as_str()),
        ("agt_architect", "Architect")
    );
    assert_eq!(review.writer.runtime, RuntimeChoice::ChatgptAccount);
    assert!(review.writer.skill_version.starts_with("role-"));
    assert!(!review.body_md.is_empty());
    assert_eq!(outputs.status, OutputsStatus::Ready);
    assert_eq!(review.rating, None);
    assert_eq!(agent(&w, "agt_architect").await.stats.useful_share, None);

    // Rating a review: stored, read back with the section, counted in the agent's share.
    let rate = |rating: Option<Rating>| RoleReviewRateArgs {
        summary_id: review.summary_id.clone(),
        rating,
    };
    let up = w
        .core
        .role_review_rate(&main(), rate(Some(Rating::Up)))
        .await
        .unwrap();
    assert_eq!(
        (up.rating, up.agent.id.as_str()),
        (Some(Rating::Up), "agt_architect")
    );
    assert!(w
        .events
        .named(event_names::ENTITY_CHANGED)
        .iter()
        .any(|e| e["type"] == "section" && e["section"]["reviews"][0]["rating"] == "up"));
    assert_eq!(
        agent(&w, "agt_architect").await.stats.useful_share,
        Some(1.0)
    );
    w.core
        .role_review_rate(&main(), rate(Some(Rating::Down)))
        .await
        .unwrap();
    assert_eq!(
        agent(&w, "agt_architect").await.stats.useful_share,
        Some(0.0)
    );
    let cleared = w.core.role_review_rate(&main(), rate(None)).await.unwrap();
    assert_eq!(cleared.rating, None);
    assert_eq!(agent(&w, "agt_architect").await.stats.useful_share, None);
    let outputs = w
        .core
        .outputs_get(
            &main(),
            CallIdArgs {
                call_id: CallId::new("call_rev"),
            },
        )
        .await
        .unwrap();
    assert_eq!(outputs.sections.last().unwrap().reviews[0].rating, None);
    // Only a role review can be rated.
    let summary = outputs.sections[0].summary_id.clone().unwrap();
    let not_review = w
        .core
        .role_review_rate(
            &main(),
            RoleReviewRateArgs {
                summary_id: summary,
                rating: Some(Rating::Up),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(not_review.code, ErrorCode::NotFound);
}

/// Council agents on a signed-in ChatGPT account, the council fused for post-call reviews.
async fn fused_council(w: &World, local: &[&str]) {
    testing::set_copilot_flag(&w.core, true);
    sign_in(w, AccountProvider::Chatgpt).await;
    for agent in ["agt_teamlead", "agt_pm", "agt_architect"] {
        let runtime = if local.contains(&agent) {
            RuntimeChoice::Local
        } else {
            RuntimeChoice::ChatgptAccount
        };
        let patch = AgentPatch {
            runtime: Some(runtime),
            ..AgentPatch::default()
        };
        update(w, agent, patch).await.unwrap();
    }
    let set = CouncilModeArgs {
        call_type: ct("planning"),
        live: CouncilMode::Off,
        post_call: CouncilMode::Fused,
    };
    w.core.council_set_mode(&main(), set).await.unwrap();
}

#[tokio::test]
async fn a_fused_review_naming_the_wrong_roles_fails_the_section_as_output_invalid() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    fused_council(&w, &[]).await;
    // A bad answer gets a repair retry and a simpler fallback; all three are as wrong.
    for _ in 0..3 {
        w.llm
            .answer_next(json!({
                "on": "role-reviews-fused",
                "output": {"reviews": [
                    {"agent": "agt_ghost", "review_md": "x", "evidence_segment_ids": []}
                ]}
            }))
            .unwrap();
    }

    let last = post_call_last_section(&w, "call_bad").await;

    // The job settles the section state away, so the failure is read from its progress event.
    let failed = (w.events.snapshot().into_iter())
        .filter(|(name, _)| *name == event_names::OUTPUTS_PROGRESS)
        .map(|(_, payload)| payload)
        .find(|p| p["section"] == "role_reviews" && p["state"].to_string().contains("failed"))
        .expect("the role reviews section reports a failure");
    assert!(failed.to_string().contains("output_invalid"), "{failed}");
    assert!(last.reviews.is_empty(), "no review is kept");
}

#[tokio::test]
async fn one_local_agent_sends_the_whole_fused_request_to_the_local_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    fused_council(&w, &["agt_architect"]).await;

    let reviews = post_call_reviews(&w, "call_loc").await;

    let fused: Vec<_> = (w.llm.received().into_iter())
        .filter(|r| r.skill == "role-reviews-fused")
        .collect();
    assert_eq!(fused.len(), 1);
    assert_eq!(fused[0].runtime, RuntimeChoice::Local);
    assert!(!reviews.is_empty());
}
