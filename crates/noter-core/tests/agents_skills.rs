//! FEATURE cpt-noter-feature-core-agents, the agents contract of #1299 against the real core:
//! skill versions and import, the switched-off notice's acknowledgement and the atomic share save.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common_events::Events;
use noter_core::testing;
use noter_core::{BoxFuture, Core, CoreDeps, NativeOps, SaveKind};
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{event_names, Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use test_support::FixedClock;

/// The open panel answers the file set here once; `None` is a closed panel.
#[derive(Default)]
struct Panel(Mutex<Option<PathBuf>>);

impl NativeOps for Panel {
    fn save_panel<'a>(&'a self, _: &'a str, _: SaveKind) -> BoxFuture<'a, Option<PathBuf>> {
        Box::pin(async { None })
    }

    fn open_panel<'a>(&'a self, _: SaveKind) -> BoxFuture<'a, Option<PathBuf>> {
        Box::pin(async { self.0.lock().unwrap().take() })
    }
}

struct World {
    core: Arc<Core>,
    events: Arc<Events>,
    panel: Arc<Panel>,
}

fn open(dir: &Path) -> World {
    let events = Arc::new(Events::default());
    let panel = Arc::new(Panel::default());
    let deps = CoreDeps {
        native_ops: panel.clone(),
        ..CoreDeps::new(Arc::new(FixedClock::at(1_790_000_000_000)), events.clone())
    };
    let core = Arc::new(Core::open(dir, deps).expect("core opens"));
    World {
        core,
        events,
        panel,
    }
}

fn main() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

fn id(s: &str) -> AgentId {
    AgentId::new(s)
}

fn agent_args(s: &str) -> AgentIdArgs {
    AgentIdArgs { agent_id: id(s) }
}

async fn agent(w: &World, agent: &str) -> AgentView {
    w.core
        .agents_get(&main(), NoArgs {})
        .await
        .unwrap()
        .agents
        .into_iter()
        .find(|a| a.id.as_str() == agent)
        .unwrap()
}

fn rule(e: &CoreError) -> Option<(String, ValidationRule)> {
    match &e.detail {
        Some(ErrorDetail::Validation { field, rule }) => Some((field.clone(), *rule)),
        _ => None,
    }
}

async fn versions(w: &World, agent: &str) -> Vec<AgentSkillVersion> {
    w.core
        .agent_skill_versions(&main(), agent_args(agent))
        .await
        .unwrap()
        .versions
}

// cpt-noter-seq-agents-tune-council (Error — Skill file missing): the versions a skill went
// through, the built-in text to compare with, Choose File… and Restore from Built-In.
#[tokio::test]
async fn a_skill_keeps_its_versions_newest_first_with_the_built_in_text() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let first = versions(&w, "agt_architect").await;
    assert_eq!(first.len(), 1);
    assert_eq!(
        (first[0].kind, first[0].current),
        (SkillVersionKind::BuiltIn, true)
    );

    let skill = w
        .core
        .agent_skill_get(&main(), agent_args("agt_architect"))
        .await
        .unwrap();
    assert_eq!(skill.change_id, None);
    let saved = w
        .core
        .agent_skill_save(
            &main(),
            AgentSkillSaveArgs {
                agent_id: id("agt_architect"),
                rev: skill.rev,
                body_md: "# Architect\n\nMine.\n".into(),
            },
        )
        .await
        .unwrap();
    assert!(saved.change_id.is_some());
    let list = versions(&w, "agt_architect").await;
    let kinds: Vec<(SkillVersionKind, bool)> = list.iter().map(|v| (v.kind, v.current)).collect();
    assert_eq!(
        kinds,
        [
            (SkillVersionKind::UserEdit, true),
            (SkillVersionKind::BuiltIn, false)
        ]
    );
    assert_eq!(list[0].rev, saved.rev);

    // The built-in body to diff against, and the edited one.
    let built_in = w
        .core
        .agent_skill_version_get(
            &main(),
            AgentSkillVersionArgs {
                agent_id: id("agt_architect"),
                rev: list[1].rev,
            },
        )
        .await
        .unwrap();
    assert!(built_in.body_md.starts_with("# Architect\n\nRead the call"));
    let missing = w
        .core
        .agent_skill_version_get(
            &main(),
            AgentSkillVersionArgs {
                agent_id: id("agt_architect"),
                rev: Rev(99),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);

    // Choose File…: the chosen Markdown becomes an Imported version and the current skill.
    let file = dir.path().join("mine.md");
    std::fs::write(&file, "# Imported\n\nFrom a file.\n").unwrap();
    *w.panel.0.lock().unwrap() = Some(file);
    let imported = w
        .core
        .agent_skill_import(&main(), agent_args("agt_architect"))
        .await
        .unwrap();
    assert_eq!(imported.body_md, "# Imported\n\nFrom a file.\n");
    assert!(imported.change_id.is_some());
    assert_eq!(
        versions(&w, "agt_architect").await[0].kind,
        SkillVersionKind::Imported
    );
    // A closed panel is `cancelled`; an empty file is refused on `body_md`.
    let closed = w
        .core
        .agent_skill_import(&main(), agent_args("agt_architect"))
        .await
        .unwrap_err();
    assert_eq!(closed.code, ErrorCode::Cancelled);
    let empty = dir.path().join("empty.md");
    std::fs::write(&empty, "  \n").unwrap();
    *w.panel.0.lock().unwrap() = Some(empty);
    let refused = w
        .core
        .agent_skill_import(&main(), agent_args("agt_architect"))
        .await
        .unwrap_err();
    assert_eq!(
        rule(&refused),
        Some(("body_md".into(), ValidationRule::Required))
    );
    let large = dir.path().join("large.md");
    std::fs::write(&large, "x".repeat(256 * 1024 + 1)).unwrap();
    *w.panel.0.lock().unwrap() = Some(large);
    let too_long = w
        .core
        .agent_skill_import(&main(), agent_args("agt_architect"))
        .await
        .unwrap_err();
    assert_eq!(
        rule(&too_long),
        Some(("body_md".into(), ValidationRule::TooLong))
    );

    // Restore from Built-In adds another built-in version; Undo brings the import back.
    let reset = w
        .core
        .agent_skill_reset(&main(), agent_args("agt_architect"))
        .await
        .unwrap();
    let list = versions(&w, "agt_architect").await;
    assert_eq!(
        (list[0].kind, list[0].current),
        (SkillVersionKind::BuiltIn, true)
    );
    assert_eq!(list.len(), 4);
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: reset.change_id.unwrap(),
                },
            },
        )
        .await
        .unwrap();
    let back = w
        .core
        .agent_skill_get(&main(), agent_args("agt_architect"))
        .await
        .unwrap();
    assert_eq!(back.body_md, "# Imported\n\nFrom a file.\n");
    let list = versions(&w, "agt_architect").await;
    assert!(list
        .iter()
        .any(|v| v.kind == SkillVersionKind::Imported && v.current));

    // A save after the undo replaces the undone branch rather than clashing with it.
    w.core
        .agent_skill_save(
            &main(),
            AgentSkillSaveArgs {
                agent_id: id("agt_architect"),
                rev: back.rev,
                body_md: "# Architect\n\nAgain.\n".into(),
            },
        )
        .await
        .unwrap();
    let list = versions(&w, "agt_architect").await;
    assert_eq!(list.iter().filter(|v| v.current).count(), 1);
    assert_eq!(list[0].kind, SkillVersionKind::UserEdit);
}

// cpt-noter-seq-agents-tune-council (Error — Agent switched itself off): the notice shows once.
#[tokio::test]
async fn the_switch_off_notice_is_acknowledged_once_and_stays_listed() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let args = |call_type: &str| AgentCallTypeArgs {
        agent_id: id("agt_designer"),
        call_type: CallTypeId(call_type.into()),
    };
    let not_off = w
        .core
        .agent_switched_off_ack(&main(), args("one_on_one"))
        .await
        .unwrap_err();
    assert_eq!(not_off.code, ErrorCode::NotFound);
    testing::switch_agent_off(&w.core, "agt_designer", "one_on_one", 82).unwrap();
    let rev = agent(&w, "agt_designer").await.rev;
    let acked = w
        .core
        .agent_switched_off_ack(&main(), args("one_on_one"))
        .await
        .unwrap();
    let AgentStatus::SwitchedOff {
        acknowledged,
        dismissed_pct,
        ..
    } = acked.status.clone()
    else {
        panic!("{:?}", acked.status)
    };
    assert_eq!((acknowledged, dismissed_pct), (true, 82));
    // Not an edit: the revision the editor holds still saves.
    assert_eq!(acked.rev, rev);
    assert!(w
        .events
        .named(event_names::ENTITY_CHANGED)
        .iter()
        .any(|e| e["agent"]["status"]["acknowledged"] == true));
    // Idempotent; another call type is not switched off.
    w.core
        .agent_switched_off_ack(&main(), args("one_on_one"))
        .await
        .unwrap();
    let other = w
        .core
        .agent_switched_off_ack(&main(), args("planning"))
        .await
        .unwrap_err();
    assert_eq!(other.code, ErrorCode::NotFound);
    // The notice's Undo still works after it was acknowledged.
    let AgentStatus::SwitchedOff { change_id, .. } = acked.status else {
        unreachable!()
    };
    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Change {
                    change_id: change_id.expect("the logged switch-off"),
                },
            },
        )
        .await
        .unwrap();
    let back = agent(&w, "agt_designer").await;
    assert!(!matches!(back.status, AgentStatus::SwitchedOff { .. }));
    assert!(back.call_types.contains(&CallTypeId("one_on_one".into())));
}

// cpt-noter-seq-agents-add-agent (Error — Budget shares over 100 %): lowering one share makes
// room for raising another in one save, and Undo restores both.
#[tokio::test]
async fn shares_are_saved_together_all_or_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = open(dir.path());
    let share = |agent: &str, rev: Rev, budget_share: u8| AgentShare {
        agent_id: id(agent),
        rev,
        budget_share,
    };
    let pm = agent(&w, "agt_pm").await;
    let architect = agent(&w, "agt_architect").await;
    // 82 % now: architect 18 → 6 and pm 14 → 44 lands on exactly 100 %.
    let saved = w
        .core
        .agents_set_shares(
            &main(),
            AgentSharesArgs {
                shares: vec![
                    share("agt_architect", architect.rev, 6),
                    share("agt_pm", pm.rev, 44),
                ],
            },
        )
        .await
        .unwrap();
    assert_eq!(saved.agents.budget_total_pct, 100);
    assert_eq!(agent(&w, "agt_pm").await.rev, Rev(pm.rev.0 + 1));

    let pm = agent(&w, "agt_pm").await;
    let over = w
        .core
        .agents_set_shares(
            &main(),
            AgentSharesArgs {
                shares: vec![share("agt_pm", pm.rev, 45)],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        rule(&over),
        Some(("budget_share".into(), ValidationRule::OutOfRange))
    );
    let stale = w
        .core
        .agents_set_shares(
            &main(),
            AgentSharesArgs {
                shares: vec![share("agt_pm", Rev(1), 10)],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(stale.code, ErrorCode::Conflict);
    let unknown = w
        .core
        .agents_set_shares(
            &main(),
            AgentSharesArgs {
                shares: vec![share("agt_nobody", Rev(1), 1)],
            },
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    for shares in [
        vec![],
        vec![share("agt_pm", pm.rev, 1), share("agt_pm", pm.rev, 2)],
    ] {
        let err = w
            .core
            .agents_set_shares(&main(), AgentSharesArgs { shares })
            .await
            .unwrap_err();
        assert_eq!(rule(&err).map(|r| r.0), Some("shares".into()));
    }
    assert_eq!(agent(&w, "agt_pm").await.budget_share, 44);

    w.core
        .change_undo(
            &main(),
            UndoArgs {
                target: UndoTarget::Batch {
                    batch_id: saved.batch_id,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (
            agent(&w, "agt_pm").await.budget_share,
            agent(&w, "agt_architect").await.budget_share
        ),
        (14, 18)
    );
}

// A skill file History could not restore (a folder in its place, a full disk) is restored at the
// next launch instead of staying out of step with the registry.
#[tokio::test]
async fn a_failed_restore_after_undo_is_retried_at_launch() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("skills/roles/pm/SKILL.md");
    {
        let w = open(dir.path());
        let skill = w
            .core
            .agent_skill_get(&main(), agent_args("agt_pm"))
            .await
            .unwrap();
        let saved = w
            .core
            .agent_skill_save(
                &main(),
                AgentSkillSaveArgs {
                    agent_id: id("agt_pm"),
                    rev: skill.rev,
                    body_md: "# PM\n\nMine.\n".into(),
                },
            )
            .await
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("blocker")).unwrap();
        w.core
            .change_undo(
                &main(),
                UndoArgs {
                    target: UndoTarget::Change {
                        change_id: saved.change_id.unwrap(),
                    },
                },
            )
            .await
            .unwrap();
        w.core.shutdown().await;
    }
    // Still blocked at launch: Noter opens anyway and keeps the journal for the next try.
    drop(open(dir.path()));
    std::fs::remove_dir_all(&file).unwrap();
    let w = open(dir.path());
    let restored = std::fs::read_to_string(&file).unwrap();
    assert!(restored.starts_with("# Product manager"));
    let skill = w
        .core
        .agent_skill_get(&main(), agent_args("agt_pm"))
        .await
        .unwrap();
    assert!(!skill.missing);
}
