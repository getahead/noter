//! FEATURE cpt-noter-feature-core-evidence-proposals (E-2): the real `CliTools` run against fake
//! `acli` and `gh` executables on `PATH`, so the argument vectors and the JSON parsing are
//! exercised without a live tracker.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use noter_core::{CliTools, Completion, EvidenceTool, EvidenceTools, ToolError};
use noter_protocol::model::*;

fn script(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const GH: &str = r#"
case "$1 $2" in
  "auth status") exit 0 ;;
  "search prs") echo '[{"url":"https://example.test/o/r/pull/1","title":"VSTOR-1 export","repository":{"nameWithOwner":"o/r"}},{"title":"no url"}]' ;;
  "pr view") echo '{"mergedAt":"2026-10-16T09:30:00Z","baseRefName":"BASE"}' ;;
  "repo view") echo main ;;
esac
"#;

const ACLI: &str = r#"
case "$1 $2" in
  "jira auth") exit 0 ;;
  "jira workitem") echo '{"fields":{"status":{"statusCategory":{"key":"STATUS"}},"statuscategorychangedate":"2026-10-16T09:30:00.000Z"}}' ;;
esac
"#;

#[tokio::test]
async fn the_real_tools_parse_what_acli_and_gh_print_and_report_a_missing_or_failing_tool() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    // Only the fake tools are on PATH, so a host's own acli or gh is never found. The scripts
    // need nothing else: `#!/bin/sh` is an absolute path and `case` and `echo` are builtins.
    std::env::set_var("PATH", path);
    let tools = CliTools;

    script(path, "acli", &ACLI.replace("STATUS", "done"));
    script(path, "gh", &GH.replace("BASE", "main"));
    assert!(tools.version(EvidenceTool::Acli).await.is_some());
    assert!(tools.version(EvidenceTool::Gh).await.is_some());

    let jira = tools.lookup(EvidenceTool::Acli, "VSTOR-1").await.unwrap();
    assert_eq!(jira.len(), 1);
    assert_eq!(jira[0].completion, Completion::JiraDone);
    assert_eq!(jira[0].dated_at.0, 1_792_143_000_000);
    assert_eq!(jira[0].key.as_deref(), Some("VSTOR-1"));

    let prs = tools.lookup(EvidenceTool::Gh, "VSTOR-1").await.unwrap();
    assert_eq!(prs.len(), 1, "the hit without a URL is dropped");
    assert_eq!(
        prs[0].completion,
        Completion::MergedPr {
            default_branch: true
        }
    );
    assert_eq!(prs[0].reference, "https://example.test/o/r/pull/1");
    assert_eq!(prs[0].source, EvidenceSource::Github);

    // A pull request into another branch is not a default-branch merge.
    script(path, "gh", &GH.replace("BASE", "release"));
    let prs = tools.lookup(EvidenceTool::Gh, "VSTOR-1").await.unwrap();
    assert_eq!(
        prs[0].completion,
        Completion::MergedPr {
            default_branch: false
        }
    );

    // An issue that is not Done is no fact.
    script(path, "acli", &ACLI.replace("STATUS", "indeterminate"));
    assert!(tools
        .lookup(EvidenceTool::Acli, "VSTOR-1")
        .await
        .unwrap()
        .is_empty());

    // A tool that exits with an error is unreachable; output that is not JSON is too.
    script(path, "acli", "exit 1");
    assert_eq!(
        tools.lookup(EvidenceTool::Acli, "VSTOR-1").await,
        Err(ToolError::Unreachable)
    );
    script(path, "gh", "echo not json");
    assert_eq!(
        tools.lookup(EvidenceTool::Gh, "VSTOR-1").await,
        Err(ToolError::Unreachable)
    );
    // Signed out: the check exits non-zero, so the tool counts as missing.
    assert!(tools.version(EvidenceTool::Acli).await.is_none());

    // No executable at all.
    std::fs::remove_file(path.join("acli")).unwrap();
    assert!(tools.version(EvidenceTool::Acli).await.is_none());
    assert_eq!(
        tools.lookup(EvidenceTool::Acli, "VSTOR-1").await,
        Err(ToolError::Missing)
    );
}
