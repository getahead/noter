//! FEATURE cpt-noter-feature-core-evidence-proposals (E-2): the evidence collection job. Accepted
//! and suggested open items with a linked issue key are looked up through the user's own `acli`
//! and `gh`, under their login, each lookup behind an audit row. What a tool finds goes through the
//! close rule (`close_on_evidence`); a missing tool or an unreachable tracker fails the run.
//! shortcut: Bitbucket (`bkt`) and later-call speech judgements are not collected yet: `bkt`'s
//! search command line is unverified and the local speech judge needs a model run (E-2 follow-up).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use noter_jobs::{BoxFuture, JobHandler, RunCtx, Stop};
use noter_llm::{
    Failure, Packet, PacketContext, PacketItem, RunRequest, Skill, SourceClass, TaskKind,
};
use noter_protocol::model::*;
use noter_protocol::skills::{Judgement, ReconcileJudgementOutput};
use noter_protocol::*;

use crate::evidence::{span_ref, CloseOutcome, Completion, Fact, RunMeta, Utterance};
use crate::{lock, Core};

pub type ToolFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The user's own command-line tools the job may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceTool {
    /// Jira, through Atlassian's `acli`.
    Acli,
    /// GitHub, through `gh`.
    Gh,
    /// Bitbucket, through `bkt`: detected and signed-in checked, not collected yet.
    Bkt,
}

impl EvidenceTool {
    fn name(self) -> &'static str {
        match self {
            EvidenceTool::Acli => "acli",
            EvidenceTool::Gh => "gh",
            EvidenceTool::Bkt => "bkt",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolError {
    /// Missing, signed out or too old.
    Missing,
    /// The tracker did not answer.
    Unreachable,
}

/// Where an installed tool was found and what it calls itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInfo {
    /// `None` when the tool only answered the sign-in check (a test double or an old runner).
    pub path: Option<String>,
    pub version: Option<String>,
}

/// The tools as the job sees them; tests script it, the app runs the real ones.
pub trait EvidenceTools: Send + Sync + 'static {
    /// The tool's version under the user's login, `None` when it is missing or signed out.
    fn version(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<String>>;
    /// Whether the tool is installed, wherever it is signed in (Maintenance's "Detected"): the
    /// one detection `jobs_list` reads. Runners that only know the sign-in check answer from it.
    fn detect(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<ToolInfo>> {
        Box::pin(async move {
            self.version(tool).await.map(|version| ToolInfo {
                path: None,
                version: Some(version),
            })
        })
    }
    /// What the tool finds for an issue key: completions, newest facts only.
    fn lookup(&self, tool: EvidenceTool, key: &str)
        -> ToolFuture<'_, Result<Vec<Fact>, ToolError>>;
}

/// The batch size of one pass over the candidates (DESIGN-core: batches of at most 200 rows).
const BATCH: usize = 200;

struct EvidenceJob(Weak<Core>);

impl JobHandler for EvidenceJob {
    fn run<'a>(&'a self, ctx: &'a mut RunCtx) -> BoxFuture<'a, Result<(), Stop>> {
        Box::pin(async move {
            let Some(core) = self.0.upgrade() else {
                return Err(Stop::Cancelled);
            };
            core.collect_evidence(ctx).await
        })
    }
}

pub(crate) fn register(core: &Arc<Core>) {
    core.jobs.register(
        JobKind::EvidenceCollection,
        Arc::new(EvidenceJob(Arc::downgrade(core))),
    );
}

fn count(label: &str, n: u32) -> CountEntry {
    CountEntry {
        label: label.into(),
        n,
    }
}

impl Core {
    /// Replaces the tools the evidence job runs (tests, the harness).
    pub fn set_evidence_tools(&self, tools: Arc<dyn EvidenceTools>) {
        *lock(&self.evidence_tools) = tools;
    }

    // @cpt-dod:cpt-noter-dod-core-evidence-proposals-evidence:p1
    /// What the owner said about each open item in later calls on its topic, judged by the local
    /// model: a yes that cites one of those lines becomes a fact, which can only be proposed.
    /// Returns the proposals so far and the items the model could not judge.
    // shortcut: an item that already has call evidence is not judged again, so a newer call on the
    // topic is not heard until that evidence is decided; judge again when evidence can be superseded.
    async fn collect_speech(
        &self,
        ctx: &mut RunCtx,
        run: &RunMeta,
        mut proposed: u32,
    ) -> Result<(u32, u32), Stop> {
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-speech
        let items: Vec<(String, u32, String)> = self
            .store()
            .read(|c| {
                c.prepare(
                    "SELECT id, rev, text FROM items i
                     WHERE status IN ('open', 'handed_off') AND review_state IN ('accepted', 'suggested')
                       AND topic_id IS NOT NULL AND owner_person_id IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM evidence e WHERE e.item_id = i.id AND e.source = 'call')
                     ORDER BY id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .map_err(Stop::Failed)?;
        let mut skipped = 0u32;
        for (id, rev, text) in items {
            ctx.checkpoint().await?;
            let said = self.later_owner_speech(&id).map_err(Stop::Failed)?;
            if said.is_empty() {
                continue;
            }
            match self.judge_speech(&id, &text, &said).await {
                Ok(Some(fact)) => match self.close_on_evidence(&id, Rev(rev), fact, run.clone()) {
                    Ok(CloseOutcome::Proposed { .. }) => proposed += 1,
                    Ok(_) => {}
                    Err(e) => return Err(Stop::Failed(e)),
                },
                Ok(None) => {}
                Err(Failure::Cancelled) => return Err(Stop::Cancelled),
                // The local model is missing, refused or answered nothing usable: no evidence.
                Err(_) => skipped += 1,
            }
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-speech
        Ok((proposed, skipped))
    }

    /// One local-model run on the item and the owner's lines (never a cloud runtime, even for a
    /// call that is not sensitive): the fact of the first line the model cites, when it says yes.
    async fn judge_speech(
        &self,
        item_id: &str,
        text: &str,
        said: &[Utterance],
    ) -> Result<Option<Fact>, Failure> {
        let mut calls: Vec<CallId> = said.iter().map(|u| u.call_id.clone()).collect();
        calls.dedup();
        let rx = self.run_privacy(calls.clone()).map_err(Failure::Storage)?;
        let mut items = vec![PacketItem {
            id: item_id.to_string(),
            source: SourceClass::Normal,
            text: format!("Action item: {text}"),
        }];
        items.extend(said.iter().map(|u| PacketItem {
            id: u.segment_id.clone(),
            source: SourceClass::Normal,
            text: u.text.clone(),
        }));
        let packet = Packet {
            what: AuditWhat::TranscriptDelta,
            items,
            people: vec![],
            context: PacketContext::default(),
        };
        let mut req = RunRequest::new(Skill::Reconcile, "1", packet, TaskKind::PostCall, rx);
        req.settings.configured = Some(RuntimeChoice::Local);
        req.settings.local_only = true;
        req.call_id = calls.first().cloned();
        self.llm().refresh().await;
        let done = self.llm().run_once(req).await?;
        let out: ReconcileJudgementOutput = serde_json::from_value(done.output)
            .map_err(|_| Failure::Invalid { reason: "schema" })?;
        if out.judgement != Judgement::Yes {
            return Ok(None);
        }
        let line = out
            .evidence_segment_ids
            .iter()
            .find_map(|id| said.iter().find(|u| u.segment_id == id.as_str()));
        Ok(line.map(|line| Fact {
            source: EvidenceSource::Call,
            reference: span_ref(line),
            summary: format!("“{}”", line.text),
            dated_at: line.at,
            confidence: ConfidenceLevel::Low,
            completion: Completion::Speech,
            key: None,
        }))
    }

    // @cpt-algo:cpt-noter-algo-core-evidence-proposals-collect:p1
    async fn collect_evidence(&self, ctx: &mut RunCtx) -> Result<(), Stop> {
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-tools
        let settings = lock(&self.settings).evidence.clone();
        let mut wanted: Vec<EvidenceTool> = [
            settings.jira.then_some(EvidenceTool::Acli),
            settings.github.then_some(EvidenceTool::Gh),
        ]
        .into_iter()
        .flatten()
        .collect();
        let tools = lock(&self.evidence_tools).clone();
        // Bitbucket is asked when it is on and `bkt` is installed and signed in; without it the
        // run goes on with the other trackers (Maintenance shows "Not configured").
        if settings.bitbucket && tools.version(EvidenceTool::Bkt).await.is_some() {
            wanted.push(EvidenceTool::Bkt);
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-tools
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-tool-error
        for tool in &wanted {
            if tools.version(*tool).await.is_none() {
                return Err(Stop::Failed(CoreError::new(
                    ErrorCode::EvidenceToolMissing,
                    format!("{} is missing or signed out", tool.name()),
                )));
            }
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-tool-error
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-select
        let candidates: Vec<(String, u32, String)> = self
            .store()
            .read(|c| {
                c.prepare(
                    "SELECT id, rev, linked_issue_key FROM items
                     WHERE status IN ('open', 'handed_off') AND review_state IN ('accepted', 'suggested')
                       AND linked_issue_key IS NOT NULL AND linked_issue_key <> '' ORDER BY id",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect()
            })
            .map_err(Stop::Failed)?;
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-select
        let run = RunMeta {
            actor: Actor::Job {
                job_id: JobId::new("job_evidence_collection"),
                name: "Evidence collection".into(),
            },
            batch_id: Some(BatchId::new(format!("bat_{}", ctx.run_id()))),
        };
        let (mut closed, mut proposed) = (0u32, 0u32);
        let total = candidates.len().max(1) as f32;
        let mut done = 0usize;
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-loop
        for batch in candidates.chunks(BATCH) {
            for (id, rev, key) in batch {
                ctx.checkpoint().await?;
                for tool in &wanted {
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-egress
                    // The audit row commits before the request may leave.
                    let meta = ctx.change_meta("Evidence lookup").ok_or(Stop::Cancelled)?;
                    noter_llm::audit_lookup(
                        self.store(),
                        meta,
                        self.deps.clock.now(),
                        tool.name(),
                        format!("{} {key}", tool.name()).as_bytes(),
                        None,
                    )
                    .map_err(Stop::Failed)?;
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-egress
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-external
                    // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-unreachable
                    let facts = match tools.lookup(*tool, key).await {
                        Ok(facts) => facts,
                        Err(e) => {
                            // Earlier committed batches and their counts stay.
                            let code = if e == ToolError::Missing {
                                ErrorCode::EvidenceToolMissing
                            } else {
                                ErrorCode::TrackerUnreachable
                            };
                            ctx.commit_batch(
                                vec![],
                                vec![count("closed", closed), count("proposed", proposed)],
                                Some(done as f32 / total),
                            )
                            .await?;
                            return Err(Stop::Failed(CoreError::new(code, tool.name())));
                        }
                    };
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-unreachable
                    // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-external
                    for fact in facts {
                        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-classify
                        match self.close_on_evidence(id, Rev(*rev), fact, run.clone()) {
                            Ok(CloseOutcome::Closed { .. }) => closed += 1,
                            Ok(CloseOutcome::Proposed { .. }) => proposed += 1,
                            Ok(CloseOutcome::Skipped(_)) => {}
                            Err(e) => return Err(Stop::Failed(e)),
                        }
                        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-classify
                    }
                }
                done += 1;
            }
            ctx.commit_batch(
                vec![],
                vec![count("closed", closed), count("proposed", proposed)],
                Some(done as f32 / total),
            )
            .await?;
        }
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-loop
        if settings.later_calls {
            let (proposed, skipped) = self.collect_speech(ctx, &run, proposed).await?;
            ctx.commit_batch(
                vec![],
                vec![
                    count("closed", closed),
                    count("proposed", proposed),
                    count("speech_skipped", skipped),
                ],
                Some(1.0),
            )
            .await?;
        }
        // @cpt-begin:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-return
        Ok(())
        // @cpt-end:cpt-noter-algo-core-evidence-proposals-collect:p1:inst-collect-return
    }
}

/// The real tools: `acli` for Jira and `gh` for GitHub, run as the user.
// shortcut: the JSON shapes are those the tools document; neither has been run against a live
// tracker by this change, and only a clean exit with parsable output counts as an answer.
pub struct CliTools;

impl CliTools {
    async fn run(tool: &'static str, args: Vec<String>) -> Result<String, ToolError> {
        let out = tokio::task::spawn_blocking(move || {
            std::process::Command::new(tool).args(args).output()
        })
        .await
        .map_err(|_| ToolError::Unreachable)?
        .map_err(|_| ToolError::Missing)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(ToolError::Unreachable)
        }
    }
}

/// `2026-10-16T09:30:00.000Z` (or an offset) as epoch ms.
pub(crate) fn iso_ms(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let (clock, zone) = rest
        .find(['Z', '+', '-'])
        .map_or((rest, ""), |i| rest.split_at(i));
    let mut t = clock.split(':');
    let (hh, mm) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
    );
    let secs = t.next().unwrap_or("0");
    let (s, frac) = secs.split_once('.').unwrap_or((secs, "0"));
    let ms = format!("{frac:0<3}")[..3].parse::<i64>().ok()?;
    // Days from civil date (Howard Hinnant's algorithm).
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let offset = match zone.as_bytes().first() {
        Some(b'+') | Some(b'-') => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let (oh, om) = zone[1..].split_once(':')?;
            sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60)
        }
        _ => 0,
    };
    Some((days * 86_400 + hh * 3600 + mm * 60 + s.parse::<i64>().ok()? - offset) * 1000 + ms)
}

/// The first executable called `name` on `PATH`.
fn on_path(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

/// The first word of the `--version` text that starts like a version (`gh version 2.40.1 (…)`).
fn version_in(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|w| w.trim_start_matches('v'))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
        .map(str::to_string)
}

impl EvidenceTools for CliTools {
    fn detect(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<ToolInfo>> {
        Box::pin(async move {
            let path = on_path(tool.name())?;
            // Installed even when `--version` fails: the version is then unknown.
            let version = Self::run(tool.name(), vec!["--version".into()])
                .await
                .ok()
                .and_then(|out| version_in(&out));
            Some(ToolInfo {
                path: Some(path.to_string_lossy().into_owned()),
                version,
            })
        })
    }

    fn version(&self, tool: EvidenceTool) -> ToolFuture<'_, Option<String>> {
        Box::pin(async move {
            // A signed-out tool is as good as a missing one: never guess completion from it.
            let args = match tool {
                EvidenceTool::Acli => vec!["jira".into(), "auth".into(), "status".into()],
                EvidenceTool::Gh | EvidenceTool::Bkt => vec!["auth".into(), "status".into()],
            };
            Self::run(tool.name(), args)
                .await
                .ok()
                .map(|_| "signed in".to_string())
        })
    }

    fn lookup(
        &self,
        tool: EvidenceTool,
        key: &str,
    ) -> ToolFuture<'_, Result<Vec<Fact>, ToolError>> {
        let key = key.to_string();
        Box::pin(async move {
            match tool {
                EvidenceTool::Acli => {
                    let out = Self::run(
                        "acli",
                        [
                            "jira",
                            "workitem",
                            "view",
                            &key,
                            "--json",
                            "--fields",
                            "status,statuscategorychangedate",
                        ]
                        .map(String::from)
                        .to_vec(),
                    )
                    .await?;
                    let v: serde_json::Value =
                        serde_json::from_str(&out).map_err(|_| ToolError::Unreachable)?;
                    let f = &v["fields"];
                    let done = f["status"]["statusCategory"]["key"].as_str() == Some("done");
                    let at = f["statuscategorychangedate"].as_str().and_then(iso_ms);
                    Ok(match (done, at) {
                        (true, Some(at)) => vec![Fact {
                            source: EvidenceSource::Jira,
                            reference: key.clone(),
                            summary: format!("{key} moved to Done"),
                            dated_at: TimestampMs(at),
                            confidence: ConfidenceLevel::High,
                            completion: Completion::JiraDone,
                            key: Some(key),
                        }],
                        _ => vec![],
                    })
                }
                // shortcut: `bkt`'s search command line is unverified, so it finds nothing yet.
                EvidenceTool::Bkt => Ok(vec![]),
                EvidenceTool::Gh => {
                    // No repository is needed: search finds the pull requests, then each one and
                    // its repository are read by URL and name (the app runs outside any checkout).
                    let out = Self::run(
                        "gh",
                        [
                            "search",
                            "prs",
                            &key,
                            "--merged",
                            "--json",
                            "url,title,repository",
                            "--limit",
                            "20",
                        ]
                        .map(String::from)
                        .to_vec(),
                    )
                    .await?;
                    let hits: Vec<serde_json::Value> =
                        serde_json::from_str(&out).map_err(|_| ToolError::Unreachable)?;
                    let mut facts = Vec::new();
                    for hit in &hits {
                        let (Some(url), Some(title), Some(repo)) = (
                            hit["url"].as_str(),
                            hit["title"].as_str(),
                            hit["repository"]["nameWithOwner"].as_str(),
                        ) else {
                            continue;
                        };
                        let pr = Self::run(
                            "gh",
                            ["pr", "view", url, "--json", "mergedAt,baseRefName"]
                                .map(String::from)
                                .to_vec(),
                        )
                        .await?;
                        let default = Self::run(
                            "gh",
                            [
                                "repo",
                                "view",
                                repo,
                                "--json",
                                "defaultBranchRef",
                                "-q",
                                ".defaultBranchRef.name",
                            ]
                            .map(String::from)
                            .to_vec(),
                        )
                        .await?;
                        let pr: serde_json::Value =
                            serde_json::from_str(&pr).map_err(|_| ToolError::Unreachable)?;
                        let Some(at) = pr["mergedAt"].as_str().and_then(iso_ms) else {
                            continue;
                        };
                        facts.push(Fact {
                            source: EvidenceSource::Github,
                            reference: url.to_string(),
                            summary: title.to_string(),
                            dated_at: TimestampMs(at),
                            confidence: ConfidenceLevel::High,
                            completion: Completion::MergedPr {
                                default_branch: pr["baseRefName"].as_str() == Some(default.trim()),
                            },
                            key: Some(key.clone()),
                        });
                    }
                    Ok(facts)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::iso_ms;

    #[test]
    fn iso_dates_become_epoch_ms() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_ms("2026-10-16T09:30:00.500Z"), Some(1_792_143_000_500));
        // The same instant with an offset.
        assert_eq!(
            iso_ms("2026-10-16T11:30:00.500+02:00"),
            Some(1_792_143_000_500)
        );
        assert_eq!(iso_ms("not a date"), None);
    }
}
