//! FEATURE cpt-noter-feature-core-evidence-proposals (E-2 follow-up): `jobs_list.evidence_tools`
//! tells Maintenance which of `acli`, `bkt` and `gh` are installed, from fake executables on `PATH`.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use common_events::Events;
use noter_core::{Core, CoreDeps, EvidenceTool, EvidenceTools, Fact, ToolError, ToolFuture};
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use test_support::FixedClock;

fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn tools(core: &Core) -> Vec<CliInfo> {
    core.jobs_list(
        &CommandCtx {
            caller: Caller::Window {
                label: WindowLabel::Main,
            },
        },
        NoArgs {},
    )
    .await
    .unwrap()
    .evidence_tools
}

fn of(list: &[CliInfo], tool: CliTool) -> &CliInfo {
    list.iter().find(|t| t.tool == tool).expect("listed")
}

#[tokio::test]
async fn the_job_list_reports_which_evidence_tools_are_installed_and_their_versions() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    // Only the fake tools are on PATH, so a host's own acli, bkt or gh is never found. The
    // scripts need nothing else: `#!/bin/sh` is an absolute path and `echo` is a builtin.
    std::env::set_var("PATH", &bin);
    let deps = CoreDeps::new(
        Arc::new(FixedClock::at(1_792_137_600_000)),
        Arc::new(Events::default()),
    );
    let core = Core::open(dir.path(), deps).unwrap();

    script(&bin, "acli", "echo 'acli version 1.3.2-stable'");
    script(&bin, "gh", "echo 'gh version 2.40.1 (2024-01-01)'");
    let list = tools(&core).await;
    assert_eq!(list.len(), 3, "acli, bkt and gh, always");
    let acli = of(&list, CliTool::Acli);
    assert!(acli.installed && acli.supported);
    assert_eq!(acli.version.as_deref(), Some("1.3.2-stable"));
    assert_eq!(
        acli.path.as_deref(),
        Some(bin.join("acli").to_str().unwrap())
    );
    assert_eq!(of(&list, CliTool::Gh).version.as_deref(), Some("2.40.1"));
    let bkt = of(&list, CliTool::Bkt);
    assert_eq!(
        (
            bkt.installed,
            bkt.supported,
            bkt.path.clone(),
            bkt.version.clone()
        ),
        (false, false, None, None)
    );

    // Installing bkt outside Noter is seen by the next read ("Check Again").
    script(&bin, "bkt", "echo 'bkt 0.5.0'");
    let bkt = tools(&core)
        .await
        .into_iter()
        .find(|t| t.tool == CliTool::Bkt)
        .unwrap();
    assert!(bkt.installed);
    assert_eq!(bkt.version.as_deref(), Some("0.5.0"));
}

/// A runner that only knows the sign-in check: `acli` answers, `gh` does not.
struct SignInOnly;

impl EvidenceTools for SignInOnly {
    fn version(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<String>> {
        Box::pin(async move { (tool == EvidenceTool::Acli).then(|| "1.2.3".to_string()) })
    }
    fn lookup(&self, _: EvidenceTool, _: &str) -> ToolFuture<'_, Result<Vec<Fact>, ToolError>> {
        Box::pin(async { Ok(vec![]) })
    }
}

#[tokio::test]
async fn a_runner_that_only_answers_the_sign_in_check_still_fills_the_list_through_the_one_detection(
) {
    let dir = tempfile::tempdir().unwrap();
    let deps = CoreDeps::new(
        Arc::new(FixedClock::at(1_792_137_600_000)),
        Arc::new(Events::default()),
    );
    let core = Core::open(dir.path(), deps).unwrap();
    core.set_evidence_tools(Arc::new(SignInOnly));
    let list = tools(&core).await;
    let seen: Vec<_> = list
        .iter()
        .map(|t| (t.tool, t.installed, t.version.clone(), t.path.clone()))
        .collect();
    assert_eq!(
        seen,
        [
            (CliTool::Acli, true, Some("1.2.3".to_string()), None),
            (CliTool::Bkt, false, None, None),
            (CliTool::Gh, false, None, None),
        ]
    );
}
