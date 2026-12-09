//! The scripted runtime (TL-13): answers from a JSON Lines script, like the engine script.
//! A line is `{"on": "<skill id>", "output": {...}}` or `{"on": ..., "fail": "<code>"}`, with
//! optional `after_ms` (answer delay) and `cost_usd`; each line answers once, in order. A skill
//! with no line left answers a built-in output that passes schema and citation validation.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_protocol::error::RuntimeUnavailableReason;
use noter_protocol::model::CliTool;
use noter_protocol::skills::{
    AnswerCitation, AskAnswerOutput, CouncilTickOutput, ExtractedItem, FusedRoleReviewsOutput,
    HandoffPromptOutput, Judgement, PostCallOutput, ReconcileJudgementOutput, RoleReviewOutput,
};
use noter_protocol::{Effort, Lang, RuntimeChoice, SegmentId};
use serde::Deserialize;
use serde_json::Value;

use super::{Invocation, Reply, RuntimeAdapter};
use crate::account_cli::ScriptedAccountCli;
use crate::runtime::{lock, Availability, BoxFuture, Skill, Tested};
use crate::secrets::Secret;
use crate::tools::McpLaunch;

const RUNTIMES: [RuntimeChoice; 5] = [
    RuntimeChoice::ClaudeApiKey,
    RuntimeChoice::ClaudeAccount,
    RuntimeChoice::CodexApiKey,
    RuntimeChoice::ChatgptAccount,
    RuntimeChoice::Local,
];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    on: String,
    output: Option<Value>,
    fail: Option<String>,
    after_ms: Option<u64>,
    #[serde(default = "default_cost")]
    cost_usd: Option<f64>,
}

// Omitted uses the fixture price; explicit null models a provider that reports no price.
fn default_cost() -> Option<f64> {
    Some(0.001)
}

/// One packet the scripted runtime received, as the gate released it.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    /// The API key the call carried (redacted when printed).
    pub key: Option<Secret>,
    pub runtime: RuntimeChoice,
    pub skill: String,
    pub bytes: Vec<u8>,
    pub session: Option<String>,
    /// The app-owned output schema, model, effort and tools the call was started with.
    pub schema: Value,
    pub model: String,
    pub effort: Effort,
    pub tools: Vec<String>,
    /// The noter-mcp launch the run was given, if it may use tools.
    pub mcp: Option<McpLaunch>,
}

#[derive(Debug, Default)]
struct State {
    lines: Vec<Option<Line>>,
    received: Vec<Received>,
    opened: u32,
    closed: Vec<String>,
    /// Lines `answer_next` put ahead of the script: the next one goes after them.
    pinned: usize,
    /// The scripted tools: an Ollama scripted as not installed takes the local runtime away.
    tools: Option<ScriptedAccountCli>,
}

/// Every runtime choice, available, answered from the script. Cloning shares it.
#[derive(Debug, Clone, Default)]
pub struct Scripted(Arc<Mutex<State>>);

impl Scripted {
    /// No script: every skill answers its built-in output.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn parse(script: &str) -> Result<Self, String> {
        let mut lines = Vec::new();
        for (n, text) in script.lines().enumerate() {
            if text.trim().is_empty() {
                continue;
            }
            let line = serde_json::from_str(text)
                .map_err(|e| e.to_string())
                .and_then(checked)
                .map_err(|e| format!("line {}: {e}", n + 1))?;
            lines.push(Some(line));
        }
        let state = State {
            lines,
            ..State::default()
        };
        Ok(Self(Arc::new(Mutex::new(state))))
    }

    /// `line` (a script line as JSON) answers the next run of its skill, ahead of the script and
    /// after the lines given here before it.
    pub fn answer_next(&self, line: Value) -> Result<(), String> {
        let line = serde_json::from_value(line)
            .map_err(|e| e.to_string())
            .and_then(checked)?;
        let mut state = lock(&self.0);
        let at = state.pinned;
        state.lines.insert(at, Some(line));
        state.pinned += 1;
        Ok(())
    }

    /// Every packet received so far.
    pub fn received(&self) -> Vec<Received> {
        lock(&self.0).received.clone()
    }

    /// Every session closed so far, in order.
    pub fn closed_sessions(&self) -> Vec<String> {
        lock(&self.0).closed.clone()
    }

    /// The local runtime is there only while `tools` has Ollama installed (or does not script it).
    pub fn follow(&self, tools: &ScriptedAccountCli) {
        lock(&self.0).tools = Some(tools.clone());
    }

    pub(crate) fn availability_all(&self) -> Vec<Availability> {
        RUNTIMES.iter().map(|r| self.availability(*r)).collect()
    }
}

impl RuntimeAdapter for Scripted {
    fn name(&self) -> &'static str {
        "scripted"
    }

    fn availability(&self, runtime: RuntimeChoice) -> Availability {
        let cli = runtime != RuntimeChoice::Local;
        let tools = lock(&self.0).tools.clone();
        if !cli && tools.is_some_and(|t| t.script(CliTool::Ollama).is_some_and(|s| !s.installed)) {
            return Availability {
                runtime,
                unavailable: Some(RuntimeUnavailableReason::CliMissing),
                version: None,
                path: None,
                tested: None,
                models: vec![],
            };
        }
        Availability {
            runtime,
            unavailable: None,
            version: cli.then(|| "1.0.0".to_owned()),
            path: Some("scripted".into()),
            tested: Some(Tested {
                min: [1, 0, 0],
                below: [2, 0, 0],
                version: "1.0.0",
            }),
            models: vec!["scripted".into()],
        }
    }

    fn invoke(&self, call: Invocation) -> BoxFuture<'static, Result<Reply, String>> {
        let line = {
            let mut state = lock(&self.0);
            state.received.push(Received {
                key: call.key.clone(),
                runtime: call.runtime,
                skill: call.skill.id().into(),
                bytes: call.packet.clone(),
                session: call.session.clone(),
                schema: call.schema.clone(),
                model: call.model.clone(),
                effort: call.effort,
                tools: call.tools.clone(),
                mcp: call.mcp.clone(),
            });
            let next = state
                .lines
                .iter_mut()
                .find(|l| l.as_ref().is_some_and(|l| l.on == call.skill.id()));
            next.and_then(Option::take)
        };
        Box::pin(async move {
            let after_ms = line.as_ref().and_then(|l| l.after_ms);
            if let Some(ms) = after_ms {
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            if let Some(code) = line.as_ref().and_then(|l| l.fail.clone()) {
                return Err(code);
            }
            let output = match line.as_ref().and_then(|l| l.output.clone()) {
                Some(output) => output,
                None => built_in(call.skill, &packet_ids(&call.packet)),
            };
            let tokens_out = output.to_string().len() as u64 / 4 + 1;
            Ok(Reply {
                output,
                tokens_in: call.packet.len() as u64 / 4 + 1,
                tokens_out,
                cost_usd: line.map_or_else(default_cost, |l| l.cost_usd),
                first_token_ms: Some(after_ms.unwrap_or(0)),
                session_id: call.session,
            })
        })
    }

    fn open_session(&self, _: RuntimeChoice, resume: Option<&str>) -> Result<String, String> {
        let mut state = lock(&self.0);
        state.opened += 1;
        Ok(resume.map_or_else(
            || format!("scripted-session-{}", state.opened),
            String::from,
        ))
    }

    fn close_session(&self, _: RuntimeChoice, session: &str) {
        lock(&self.0).closed.push(session.into());
    }
}

fn checked(line: Line) -> Result<Line, String> {
    if Skill::from_id(&line.on).is_none() {
        return Err(format!("unknown skill {:?}", line.on));
    }
    if line.output.is_some() && line.fail.is_some() {
        return Err("both output and fail".into());
    }
    Ok(line)
}

/// The evidence ids of a released packet (`{"items": [{"id": …}]}`).
fn packet_ids(packet: &[u8]) -> Vec<String> {
    let packet: Value = serde_json::from_slice(packet).unwrap_or_default();
    let items = packet["items"].as_array().cloned().unwrap_or_default();
    items
        .iter()
        .filter_map(|i| i["id"].as_str().map(String::from))
        .collect()
}

/// A valid output for `skill` that cites the first of `ids`.
pub(crate) fn built_in(skill: Skill, ids: &[String]) -> Value {
    let cited: Vec<SegmentId> = ids.iter().take(1).cloned().map(SegmentId::new).collect();
    let item = |text: &str| ExtractedItem {
        text: text.into(),
        owner_hint: None,
        due: None,
        quote: "scripted quote".into(),
        evidence_segment_ids: cited.clone(),
        is_engineering: false,
        linked_issue: None,
        topic_hint: None,
        lang: Lang::En,
    };
    let found = !cited.is_empty();
    let output = match skill {
        Skill::PostCall => serde_json::to_value(PostCallOutput {
            lang: Lang::En,
            title: None,
            call_type: None,
            summary_md: "Scripted summary.".into(),
            decisions: vec![item("Scripted decision")],
            action_items: vec![item("Scripted action item")],
            open_questions: Vec::new(),
            risks: Vec::new(),
            per_participant: Vec::new(),
            extras_md: None,
        }),
        Skill::CouncilTick => serde_json::to_value(CouncilTickOutput { cards: Vec::new() }),
        Skill::RoleReview => serde_json::to_value(RoleReviewOutput {
            agent: "scripted".into(),
            review_md: "Scripted review.".into(),
            evidence_segment_ids: cited.clone(),
        }),
        // One review per role whose skill leads the packet (`skill_<agent id>`), each citing the
        // first evidence id.
        Skill::RoleReviewsFused => serde_json::to_value(FusedRoleReviewsOutput {
            reviews: ids
                .iter()
                .filter_map(|id| id.strip_prefix("skill_"))
                .map(|agent| RoleReviewOutput {
                    agent: agent.into(),
                    review_md: "Scripted review.".into(),
                    evidence_segment_ids: cited.clone(),
                })
                .collect(),
        }),
        Skill::Handoff => serde_json::to_value(HandoffPromptOutput {
            goal: "Scripted goal".into(),
            context: "Scripted context".into(),
            constraints: Vec::new(),
            acceptance: Vec::new(),
            links: Vec::new(),
            repo: None,
            guardrails: "Scripted guardrails".into(),
        }),
        Skill::AskAnswer => serde_json::to_value(AskAnswerOutput {
            answer_md: if found {
                "Scripted answer [1].".into()
            } else {
                "Nothing in the calls answers that.".into()
            },
            citations: found
                .then(|| AnswerCitation {
                    n: 1,
                    segment_ids: cited.clone(),
                    chunk_ids: Vec::new(),
                    quote: "scripted quote".into(),
                })
                .into_iter()
                .collect(),
            found,
        }),
        Skill::Reconcile => serde_json::to_value(ReconcileJudgementOutput {
            judgement: Judgement::Unsure,
            confidence: 0.5,
            reason: "scripted".into(),
            evidence_segment_ids: cited,
        }),
    };
    output.expect("contract types serialize")
}
