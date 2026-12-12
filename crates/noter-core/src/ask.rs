//! Ask in the composition root (FEATURE `cpt-noter-feature-core-retrieval-ask`, slice 2): a
//! turn's handle before any message, its worker (retrieve, the `ask-answer` skill through the
//! router and gate, the citation check, the stream), Stop, the thread reads and delete. The
//! storage and the citation check are `noter-retrieval`'s.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_db::rusqlite::params;
use noter_db::{ChangeMeta, Logged, Store};
use noter_llm::{
    Cancel, Failure, Packet, PacketContext, PacketItem, RunRequest, Skill, SourceClass, TaskKind,
};
use noter_protocol::ipc::{Caller, CommandCtx, Sink};
use noter_protocol::model::settings::AuditWhat;
use noter_protocol::model::*;
use noter_protocol::skills::AskAnswerOutput;
use noter_protocol::*;
use noter_retrieval::{Checked, Ending, Hit, NewTurn};

use crate::{lock, Core, StreamHub, StreamMsg};

/// The whole turn, retrieval to the stored answer (DESIGN-core: Ask's task timeout).
pub(crate) const DEADLINE: Duration = Duration::from_secs(60);
const SKILL_VERSION: &str = "1.0.0";
/// Earlier turns a follow-up carries as context.
const PRIOR_TURNS: usize = 5;
/// The noter-mcp tools an answer run may refine its evidence with: reads only (TL-36).
const ASK_TOOLS: [&str; 4] = [
    "get_transcript_span",
    "get_person",
    "get_decisions",
    "get_open_items",
];

impl StreamMsg for AskMsg {
    fn set_seq(&mut self, seq: Seq) {
        self.seq = seq;
    }
    fn ended(reason: StreamEndReason) -> Option<Self> {
        Some(AskMsg {
            seq: Seq(0),
            event: AskEvent::Ended { reason },
        })
    }
}

/// The turn lifecycle (`cpt-noter-state-core-retrieval-ask-turn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TurnState {
    Accepted,
    Retrieving,
    Answering,
    Done,
    Failed,
    Cancelled,
}

impl TurnState {
    // @cpt-state:cpt-noter-state-core-retrieval-ask-turn:p1
    fn can(self, next: TurnState) -> bool {
        use TurnState::*;
        match (self, next) {
            // @cpt-begin:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-retrieve
            (Accepted, Retrieving) => true,
            // @cpt-end:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-retrieve
            // @cpt-begin:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-answer
            (Retrieving, Answering) => true,
            // @cpt-end:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-answer
            // @cpt-begin:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-done
            (Answering, Done) => true,
            // @cpt-end:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-done
            // @cpt-begin:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-failed
            (Retrieving | Answering, Failed) => true,
            // @cpt-end:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-failed
            // @cpt-begin:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-cancelled
            (Accepted | Retrieving | Answering, Cancelled) => true,
            // @cpt-end:cpt-noter-state-core-retrieval-ask-turn:p1:inst-turn-cancelled
            _ => false,
        }
    }
}

/// A turn that has not ended: whoever removes it sends its one terminal message.
struct Active {
    thread: AskThreadId,
    state: TurnState,
    cancel: Cancel,
    /// The answer text streamed so far, kept when the turn is stopped.
    partial: String,
    /// The citations streamed so far, kept with it.
    citations: Vec<Citation>,
    /// Installed before any answer text is streamed.
    evidence: Option<Box<AskEvidence>>,
}

struct AskEvidence {
    scope: AskScope,
    citations: Vec<Citation>,
    hits: Vec<Provenance>,
    prior: Vec<AskTurnId>,
}

/// The running turns, by turn id.
#[derive(Default)]
pub(crate) struct Turns(Arc<Mutex<HashMap<String, Active>>>, AtomicU64);

/// Why a worker ended without an answer.
enum Ended {
    Failed(CoreError),
    /// Stopped, deleted or nobody watches: the turn ended elsewhere, or nobody listens.
    Cancelled,
}

enum StopOutcome {
    Missing,
    Done,
    Stopped(Active),
}

impl From<CoreError> for Ended {
    fn from(e: CoreError) -> Self {
        Ended::Failed(e)
    }
}

/// What the worker knows of the turn it runs.
struct Job {
    thread: AskThreadId,
    turn: AskTurnId,
    question: String,
    scope: AskScope,
    asked_at: TimestampMs,
}

/// The runtime and privacy a turn runs under, read when it starts.
struct Route {
    /// The runtime the answer is expected on (the router may still fall back to local).
    runtime: RuntimeChoice,
    pseudonyms: bool,
    /// The run stays on the Mac: sensitive calls may be retrieved and cited.
    local: bool,
}

impl Core {
    fn ask_hub(&self) -> Arc<StreamHub<AskMsg>> {
        self.ask_hub.get_or_init(|| self.stream_hub(None)).clone()
    }

    // @cpt-flow:cpt-noter-flow-core-retrieval-ask-answer:p1
    // @cpt-dod:cpt-noter-dod-core-retrieval-ask-answers:p1
    /// `ask_start`: checked, recorded and subscribed, then answered by a worker; the handle
    /// returns before any Channel message.
    pub(crate) fn start_ask(
        &self,
        ctx: &CommandCtx,
        args: AskStartArgs,
        channel: Sink<AskMsg>,
    ) -> Result<AskHandle, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-request
        self.ready()?;
        let core = self
            .this()
            .ok_or_else(|| CoreError::new(ErrorCode::NotReady, "the core is not started"))?;
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-request
        self.store()
            .read(|c| Ok(noter_retrieval::check_start(c, &args)))??;
        let privacy = noter_retrieval::Privacy::Cloud;
        noter_retrieval::prepare(
            noter_retrieval::ask_query(&args.question, &args.scope, privacy),
            |d| self.local_time().start(d),
        )?;
        let new_thread = args.thread_id.is_none();
        let thread = args
            .thread_id
            .clone()
            .unwrap_or_else(|| AskThreadId::new(format!("ask_{}", new_id())));
        let turn = AskTurnId::new(format!("turn_{}", new_id()));
        let asked_at = self.deps.clock.now();
        let mut meta = self.change_meta(ctx, "Asked a question".into(), "ask_start");
        meta.undoable = false;
        noter_retrieval::begin_turn(
            self.store(),
            meta,
            NewTurn {
                thread_id: thread.clone(),
                new_thread,
                turn_id: turn.clone(),
                question: args.question.clone(),
                scope: args.scope.clone(),
                now: asked_at,
            },
        )?;
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-handle
        let cancel = Cancel::default();
        let active = Active {
            thread: thread.clone(),
            state: TurnState::Accepted,
            cancel: cancel.clone(),
            partial: String::new(),
            citations: Vec::new(),
            evidence: None,
        };
        lock(&self.ask.0).insert(turn.as_str().to_owned(), active);
        let hub = self.ask_hub();
        let sub = match self.subscribe(&hub, turn.as_str(), ctx, channel, || Ok(())) {
            Ok(sub) => sub,
            Err(e) => {
                lock(&self.ask.0).remove(turn.as_str());
                return Err(e);
            }
        };
        let job = Job {
            thread: thread.clone(),
            turn: turn.clone(),
            question: args.question,
            scope: args.scope,
            asked_at,
        };
        self.spawn(async move { core.answer_turn(job, cancel).await });
        Ok(AskHandle {
            thread_id: thread,
            turn_id: turn,
            subscription_id: sub.subscription_id,
        })
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-handle
    }

    /// The worker: the turn within its deadline, then its terminal message.
    async fn answer_turn(self: Arc<Self>, job: Job, cancel: Cancel) {
        let outcome = tokio::time::timeout(DEADLINE, self.run_turn(&job, cancel.clone())).await;
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-failure
        let error = match outcome {
            Ok(Ok(())) | Ok(Err(Ended::Cancelled)) => return,
            Ok(Err(Ended::Failed(e))) => e,
            Err(_) => {
                // Dropping the turn's future dropped the runtime's: its output can reach nothing.
                cancel.cancel();
                CoreError::new(
                    ErrorCode::RuntimeUnavailable,
                    "the answer took longer than 60 seconds",
                )
            }
        };
        self.settle(&job.turn, TurnState::Failed, AskEvent::Failed { error });
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-failure
    }

    async fn run_turn(&self, job: &Job, cancel: Cancel) -> Result<(), Ended> {
        let began = tokio::time::Instant::now();
        self.enter(&job.turn, TurnState::Retrieving)?;
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-context
        let route = self.ask_route();
        let privacy = if route.local {
            noter_retrieval::Privacy::Local
        } else {
            noter_retrieval::Privacy::Cloud
        };
        let query = noter_retrieval::ask_query(&job.question, &job.scope, privacy);
        let request = noter_retrieval::prepare(query, |d| self.local_time().start(d))?;
        let (vector, mode) = self.query_vector(request.text()).await;
        let request = request.with_vector(vector);
        let found = self
            .store()
            .read(|c| noter_retrieval::retrieve(c, &request, &crate::retrieval::Documents))?;
        let hits: Vec<Hit> = (found.ranked(noter_retrieval::ASK_HITS).into_iter())
            .cloned()
            .collect();
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-context
        if !self.ask_hub().watched(job.turn.as_str()) {
            self.settle(&job.turn, TurnState::Cancelled, None);
            return Err(Ended::Cancelled);
        }
        self.enter(&job.turn, TurnState::Answering)?;
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-run
        let effective = self.app().privacy.effective;
        let started = AskEvent::Started {
            runtime: route.runtime,
            mode: effective,
        };
        self.emit(&job.turn, started)?;
        let mut prior = Vec::new();
        let (out, run) = if hits.is_empty() {
            // Nothing permitted to cite: no model run, never an answer from model knowledge.
            (None, None)
        } else {
            let (packet, calls, earlier) = self.ask_packet(job, &hits)?;
            prior = earlier;
            let rx = self.run_privacy(calls)?;
            let mut req =
                RunRequest::new(Skill::AskAnswer, SKILL_VERSION, packet, TaskKind::Ask, rx);
            req.cancel = cancel;
            req.settings.configured = Some(route.runtime);
            req.settings.pseudonyms = route.pseudonyms;
            // The router registers the run with the tool host: noter-mcp serves it these reads.
            req.settings.tools = ASK_TOOLS.map(String::from).to_vec();
            match self.llm().run_once(req).await {
                Ok(done) => {
                    let out: AskAnswerOutput = serde_json::from_value(done.output)
                        .map_err(|_| CoreError::new(ErrorCode::OutputInvalid, "ask-answer"))?;
                    (Some(out), Some(done.provenance))
                }
                // Citations still unknown after the router's repair retry: not found.
                Err(Failure::Invalid {
                    reason: "citations",
                }) => (None, None),
                Err(Failure::Cancelled) => return Err(Ended::Cancelled),
                Err(other) => return Err(Ended::Failed(failure(other))),
            }
        };
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-run
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-validate-answer
        let runtime = run.as_ref().map_or(route.runtime, |p| p.runtime);
        let cite_privacy = if runtime == RuntimeChoice::Local {
            noter_retrieval::Privacy::Local
        } else {
            noter_retrieval::Privacy::Cloud
        };
        let refs: Vec<&Hit> = hits.iter().collect();
        let checked = match &out {
            Some(out) => self.store().read(|c| {
                noter_retrieval::check_answer(c, out, &refs, cite_privacy, &segment_speaker)
            })?,
            None => Checked {
                answer_md: noter_retrieval::NOT_FOUND_MD.into(),
                citations: vec![],
                found: false,
            },
        };
        // @cpt-begin:cpt-noter-algo-core-retrieval-ask-citations:p1:inst-cite-flags
        let strengths: Vec<MatchStrength> = if checked.citations.is_empty() {
            hits.iter().map(Hit::strength).collect()
        } else {
            checked.citations.iter().map(|c| c.strength).collect()
        };
        let answer = AskAnswer {
            scope: Some(job.scope.clone()),
            meta: Some(AskMeta {
                call_hits: found.calls.len() as u32,
                item_hits: found.items.len() as u32,
                document_hits: found.documents.len() as u32,
                elapsed_ms: began.elapsed().as_millis().min(u32::MAX as u128) as u32,
            }),
            rating: None,
            turn_id: job.turn.clone(),
            question: job.question.clone(),
            answer_md: checked.answer_md,
            citations: checked.citations,
            found: checked.found,
            runtime,
            answered_locally: runtime == RuntimeChoice::Local,
            sensitive_sources_skipped: found.sensitive_skipped,
            keyword_only: !matches!(mode, SearchMode::Hybrid),
            only_weak_evidence: noter_retrieval::only_weak(strengths),
            stopped: false,
            asked_at: job.asked_at,
        };
        // @cpt-end:cpt-noter-algo-core-retrieval-ask-citations:p1:inst-cite-flags
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-validate-answer
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-finish
        // Until everything is delivered Stop wins and keeps what arrived; then the answer does.
        lock(&self.ask.0)
            .get_mut(job.turn.as_str())
            .ok_or(Ended::Cancelled)?
            .evidence = Some(Box::new(AskEvidence {
            scope: job.scope.clone(),
            citations: answer.citations.clone(),
            hits: hits.iter().map(|hit| hit.provenance.clone()).collect(),
            prior,
        }));
        for line in answer.answer_md.split_inclusive('\n') {
            self.emit(&job.turn, AskEvent::Delta { text: line.into() })?;
            self.ask_pace().await;
        }
        for citation in &answer.citations {
            let citation = citation.clone();
            self.emit(&job.turn, AskEvent::Citation { citation })?;
            self.ask_pace().await;
        }
        let Some(()) = self.claim(&job.turn, TurnState::Done) else {
            return Err(Ended::Cancelled);
        };
        let meta = run
            .as_ref()
            .map_or_else(ask_meta, |p| model_meta(&p.llm_run_id, p.runtime, &p.model));
        let stored = noter_retrieval::finish_turn(
            self.store(),
            meta,
            &job.thread,
            &answer,
            run.as_ref().map(|p| &p.llm_run_id),
            Ending::Answered,
            self.deps.clock.now(),
        );
        match stored {
            Ok(()) => {
                self.finish_claimed(&job.turn, AskEvent::Done { answer });
            }
            // The thread was deleted meanwhile: its late answer is dropped.
            Err(e) if e.code == ErrorCode::NotFound => {
                self.finish_claimed(&job.turn, None);
                return Err(Ended::Cancelled);
            }
            Err(e) => {
                self.finish_claimed(&job.turn, AskEvent::Failed { error: e.clone() });
                return Err(Ended::Failed(e));
            }
        }
        Ok(())
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-answer:p1:inst-ask-finish
    }

    /// The search-answers runtime and the privacy that applies now.
    fn ask_route(&self) -> Route {
        let offline = !self.app().environment.online;
        let settings = lock(&self.settings);
        let mode = settings.privacy.mode;
        let configured = settings.runtimes.search_answers;
        let local = offline || mode == PrivacyMode::LocalOnly || configured == RuntimeChoice::Local;
        Route {
            runtime: if local {
                RuntimeChoice::Local
            } else {
                configured
            },
            pseudonyms: settings.privacy.pseudonymise_names,
            local,
        }
    }

    /// The evidence, the thread's earlier turns and the question. Sensitive evidence and turns
    /// are marked so: the gate never lets them reach a cloud runtime.
    fn ask_packet(
        &self,
        job: &Job,
        hits: &[Hit],
    ) -> Result<(Packet, Vec<CallId>, Vec<AskTurnId>), CoreError> {
        let class = |sensitive: bool| {
            if sensitive {
                SourceClass::Sensitive
            } else {
                SourceClass::Normal
            }
        };
        let mut items = vec![];
        let mut people = vec![];
        let mut calls: Vec<CallId> = hits
            .iter()
            .filter_map(|hit| hit.call.as_ref().map(|call| call.id.clone()))
            .collect();
        for hit in hits {
            let (sensitive, speaker) = self.store().read(|c| {
                let sensitive = noter_retrieval::sensitive(c, hit)?.unwrap_or(true);
                let speaker = match &hit.evidence {
                    noter_retrieval::Evidence::Segment(id) => segment_speaker(c, id)?,
                    _ => None,
                };
                Ok((sensitive, speaker))
            })?;
            people.extend(speaker.map(|s| s.display_name));
            items.push(PacketItem {
                id: noter_retrieval::evidence_id(hit).to_owned(),
                source: class(sensitive),
                text: if hit.title == hit.text {
                    hit.text.clone()
                } else {
                    format!("{}: {}", hit.title, hit.text)
                },
            });
        }
        let prior = self
            .store()
            .read(|c| noter_retrieval::prior_turns(c, &job.thread, &job.turn))?;
        // shortcut: the last 5 turns only, so a long thread stays within the deadline and the
        // model's context; a summary of older turns is for when threads grow long.
        let recent = prior.len().saturating_sub(PRIOR_TURNS);
        let mut prior_ids = Vec::new();
        for p in prior.into_iter().skip(recent) {
            prior_ids.push(p.turn_id.clone());
            if !p.sensitive {
                calls.extend(p.calls);
            }
            items.push(PacketItem {
                id: p.turn_id.as_str().to_owned(),
                source: class(p.sensitive),
                text: format!(
                    "Earlier question: {}\nEarlier answer: {}",
                    p.question, p.answer_md
                ),
            });
        }
        items.push(PacketItem {
            id: "question".into(),
            source: SourceClass::Normal,
            text: job.question.clone(),
        });
        people.sort();
        people.dedup();
        Ok((
            Packet {
                what: AuditWhat::SearchQuestion,
                items,
                people,
                context: PacketContext::default(),
            },
            calls,
            prior_ids,
        ))
    }

    /// The pause after each streamed message: none, unless a test set one (`testing::ask_pace`).
    async fn ask_pace(&self) {
        let ms = self.ask.1.load(Ordering::Relaxed);
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
    }

    /// `testing::ask_pace`.
    pub(crate) fn set_ask_pace(&self, ms: u64) {
        self.ask.1.store(ms, Ordering::Relaxed);
    }

    /// Moves a running turn on; `Cancelled` when it ended meanwhile.
    fn enter(&self, turn: &AskTurnId, next: TurnState) -> Result<(), Ended> {
        let mut turns = lock(&self.ask.0);
        let active = turns.get_mut(turn.as_str()).ok_or(Ended::Cancelled)?;
        debug_assert!(
            active.state.can(next),
            "turn {:?} cannot become {next:?}",
            active.state
        );
        active.state = next;
        Ok(())
    }

    /// Sends a message of a running turn; `Cancelled` when it ended meanwhile (its late output
    /// goes nowhere).
    fn emit(&self, turn: &AskTurnId, event: AskEvent) -> Result<(), Ended> {
        let mut turns = lock(&self.ask.0);
        let active = turns.get_mut(turn.as_str()).ok_or(Ended::Cancelled)?;
        match &event {
            AskEvent::Delta { text } => active.partial.push_str(text),
            AskEvent::Citation { citation } => active.citations.push(citation.clone()),
            _ => {}
        }
        let msg = AskMsg { seq: Seq(0), event };
        self.ask_hub().publish(turn.as_str(), msg);
        Ok(())
    }

    /// Ends a running turn: its one terminal message (if any), then its runtime and
    /// subscription are released. `None` when it had already ended.
    fn settle(
        &self,
        turn: &AskTurnId,
        state: TurnState,
        terminal: impl Into<Option<AskEvent>>,
    ) -> Option<Active> {
        let mut turns = lock(&self.ask.0);
        let mut active = turns.remove(turn.as_str())?;
        debug_assert!(
            active.state.can(state),
            "turn {:?} cannot become {state:?}",
            active.state
        );
        active.state = state;
        active.cancel.cancel();
        let hub = self.ask_hub();
        if let Some(event) = terminal.into() {
            hub.publish(turn.as_str(), AskMsg { seq: Seq(0), event });
        }
        hub.close(turn.as_str());
        Some(active)
    }

    /// Atomically decides whether Stop or the final answer owns persistence.
    fn settle_stop(&self, turn: &AskTurnId, terminal: AskEvent) -> StopOutcome {
        let active = {
            let mut turns = lock(&self.ask.0);
            let Some(active) = turns.get(turn.as_str()) else {
                return StopOutcome::Missing;
            };
            if active.state == TurnState::Done {
                return StopOutcome::Done;
            }
            let Some(mut active) = turns.remove(turn.as_str()) else {
                return StopOutcome::Missing;
            };
            debug_assert!(active.state.can(TurnState::Cancelled));
            active.state = TurnState::Cancelled;
            active.cancel.cancel();
            active
        };
        let hub = self.ask_hub();
        hub.publish(
            turn.as_str(),
            AskMsg {
                seq: Seq(0),
                event: terminal,
            },
        );
        hub.close(turn.as_str());
        StopOutcome::Stopped(active)
    }

    /// Claims the final write before awaiting the store so Stop cannot race it.
    fn claim(&self, turn: &AskTurnId, state: TurnState) -> Option<()> {
        let mut turns = lock(&self.ask.0);
        let active = turns.get_mut(turn.as_str())?;
        debug_assert!(active.state.can(state));
        active.state = state;
        Some(())
    }

    /// Publishes the result after a claimed final write, then closes its channel.
    fn finish_claimed(&self, turn: &AskTurnId, terminal: impl Into<Option<AskEvent>>) {
        let mut turns = lock(&self.ask.0);
        if turns.remove(turn.as_str()).is_none() {
            return;
        }
        let hub = self.ask_hub();
        if let Some(event) = terminal.into() {
            hub.publish(turn.as_str(), AskMsg { seq: Seq(0), event });
        }
        hub.close(turn.as_str());
    }

    // @cpt-flow:cpt-noter-flow-core-retrieval-ask-threads:p1
    /// `ask_stop`: the turn and its runtime are cancelled, its partial answer kept as stopped.
    pub(crate) fn stop_ask(&self, ctx: &CommandCtx, args: AskTurnArgs) -> Result<Ack, CoreError> {
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-stop
        let stopped = AskEvent::Failed {
            error: CoreError::new(ErrorCode::AnswerStopped, "the answer was stopped"),
        };
        if matches!(ctx.caller, Caller::External { .. }) {
            return self.stop_external_ask(ctx, args.turn_id, stopped);
        }
        let active = match self.settle_stop(&args.turn_id, stopped) {
            StopOutcome::Done => return Ok(Ack {}),
            StopOutcome::Stopped(active) => active,
            StopOutcome::Missing => {
                let turn = args.turn_id.as_str().to_owned();
                let known = self.store().read(move |c| {
                    c.query_row(
                        "SELECT count(*) FROM ask_turns WHERE id = ?1",
                        [&turn],
                        |r| r.get::<_, i64>(0),
                    )
                })?;
                // A turn that already ended has nothing left to stop.
                return if known > 0 {
                    Ok(Ack {})
                } else {
                    Err(no_such_ask_turn())
                };
            }
        };
        let route = self.ask_route();
        let partial = AskAnswer {
            scope: None, // already recorded at acceptance; finish_turn preserves it
            meta: None,
            rating: None,
            turn_id: args.turn_id,
            question: String::new(),
            answer_md: active.partial,
            citations: active.citations,
            found: false,
            runtime: route.runtime,
            answered_locally: route.local,
            sensitive_sources_skipped: 0,
            keyword_only: false,
            only_weak_evidence: false,
            stopped: true,
            asked_at: self.deps.clock.now(),
        };
        let now = self.deps.clock.now();
        let kept = noter_retrieval::finish_turn(
            self.store(),
            ChangeMeta {
                actor: self.change_meta(ctx, String::new(), "ask_stop").actor,
                ..ask_meta()
            },
            &active.thread,
            &partial,
            None,
            Ending::Stopped,
            now,
        );
        match kept {
            Ok(()) => Ok(Ack {}),
            Err(e) if e.code == ErrorCode::NotFound => Ok(Ack {}),
            Err(e) => Err(e),
        }
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-stop
    }

    fn stop_external_ask(
        &self,
        ctx: &CommandCtx,
        turn: AskTurnId,
        terminal: AskEvent,
    ) -> Result<Ack, CoreError> {
        let turns = self.ask.0.clone();
        let hub = self.ask_hub();
        let runtime = serde_json::to_value(self.ask_route().runtime).map_err(internal)?;
        let now = self.deps.clock.now();
        let mut meta = self.change_meta(ctx, "Ask stopped".into(), "ask_stop");
        meta.undoable = false;

        // The socket's writer check runs before this job. Persist under the
        // active-turn lock so final-answer settlement cannot race the stop.
        self.store().on_writer(move |conn| {
            let mut turns = lock(&turns);
            let id = turn.as_str();
            let Some(active) = turns.get(id) else {
                let known = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM ask_turns WHERE id = ?1)",
                    [id],
                    |row| row.get::<_, bool>(0),
                ).map_err(internal)?;
                return if known { Ok(Ack {}) } else { Err(no_such_ask_turn()) };
            };
            if active.state == TurnState::Done {
                return Ok(Ack {});
            }
            let citations = serde_json::to_string(&active.citations).map_err(internal)?;
            Store::write_with_on_connection(conn, meta, |tx| {
                verify_active_evidence(tx, active)?;
                let written = tx.execute(
                    "UPDATE ask_turns SET answer_md = ?2, citations = ?3, found = NULL, runtime = ?4,
                         llm_run_id = NULL, sensitive_skipped = 0, keyword_only = 0, only_weak = 0,
                         meta = NULL
                     WHERE id = ?1 AND thread_id = ?5",
                    params![id, active.partial, citations, runtime.as_str(), active.thread.as_str()],
                ).map_err(internal)?;
                if written == 0 {
                    return Err(no_such_ask_turn());
                }
                tx.execute(
                    "UPDATE ask_threads SET updated_at = ?2 WHERE id = ?1",
                    params![active.thread.as_str(), now.0],
                ).map_err(internal)?;
                Ok(((), vec![Logged {
                    entity_type: "ask_turn",
                    entity_id: id.to_owned(),
                    field: Some("stopped".into()),
                    before: None,
                    after: None,
                    delta: None,
                }]))
            })?;
            active.cancel.cancel();
            turns.remove(id);
            drop(turns);
            hub.publish(id, AskMsg { seq: Seq(0), event: terminal });
            hub.close(id);
            Ok(Ack {})
        })
    }

    /// `ask_threads_list`.
    pub(crate) fn ask_threads(&self) -> Result<AskThreadList, CoreError> {
        self.ready()?;
        self.store().read(noter_retrieval::threads)
    }

    /// `ask_thread_get`.
    pub(crate) fn ask_thread(&self, args: AskThreadArgs) -> Result<AskThread, CoreError> {
        self.ready()?;
        self.store()
            .read(|c| Ok(noter_retrieval::thread(c, &args.thread_id)))?
    }

    /// `ask_thread_delete`: remove the thread and its turns and settle their live work.
    pub(crate) fn delete_ask_thread(
        &self,
        ctx: &CommandCtx,
        args: AskThreadArgs,
    ) -> Result<Ack, CoreError> {
        self.ready()?;
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-delete
        let mut meta = self.change_meta(ctx, "Deleted an Ask thread".into(), "ask_thread_delete");
        meta.undoable = false;
        if matches!(ctx.caller, Caller::External { .. }) {
            let turns = self.ask.0.clone();
            let hub = self.ask_hub();
            let thread = args.thread_id;
            return self.store().on_writer(move |conn| {
                let mut turns = lock(&turns);
                Store::write_with_on_connection(conn, meta, |tx| {
                    for active in turns.values().filter(|active| active.thread == thread) {
                        verify_active_evidence(tx, active)?;
                    }
                    noter_retrieval::delete_thread_rows(tx, &thread)
                })?;
                turns.retain(|id, active| {
                    if active.thread != thread {
                        return true;
                    }
                    active.cancel.cancel();
                    hub.publish(
                        id,
                        AskMsg {
                            seq: Seq(0),
                            event: AskEvent::Failed {
                                error: CoreError::new(
                                    ErrorCode::Cancelled,
                                    "the thread was deleted",
                                ),
                            },
                        },
                    );
                    hub.close(id);
                    false
                });
                Ok(Ack {})
            });
        }
        let running: Vec<String> = lock(&self.ask.0)
            .iter()
            .filter(|(_, a)| a.thread == args.thread_id && a.state != TurnState::Done)
            .map(|(turn, _)| turn.clone())
            .collect();
        for turn in running {
            let cancelled = AskEvent::Failed {
                error: CoreError::new(ErrorCode::Cancelled, "the thread was deleted"),
            };
            self.settle(&AskTurnId::new(turn), TurnState::Cancelled, cancelled);
        }
        if !noter_retrieval::delete_thread(self.store(), meta, &args.thread_id)? {
            return Err(CoreError::new(ErrorCode::NotFound, "no such Ask thread"));
        }
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-delete
        // @cpt-begin:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-deleted
        Ok(Ack {})
        // @cpt-end:cpt-noter-flow-core-retrieval-ask-threads:p1:inst-thread-deleted
    }

    /// Shutdown: running turns stop with their runtimes; the hub ends their streams.
    pub(crate) fn cancel_asks(&self) {
        for (_, active) in lock(&self.ask.0).drain() {
            active.cancel.cancel();
        }
    }
}

fn verify_active_evidence(
    conn: &noter_db::rusqlite::Connection,
    active: &Active,
) -> Result<(), CoreError> {
    let evidence = active.evidence.as_deref().ok_or_else(|| {
        CoreError::new(ErrorCode::PermissionDenied, "live Ask evidence unavailable")
    })?;
    crate::mcp::external_policy::verify_ask_evidence(
        conn,
        &evidence.scope,
        &evidence.citations,
        &evidence.hits,
        &evidence.prior,
    )
}

fn new_id() -> String {
    ulid::Ulid::generate().to_string().to_lowercase()
}

/// A named segment speaker's chip, from the person row.
fn segment_speaker(
    c: &noter_db::rusqlite::Connection,
    segment: &SegmentId,
) -> noter_db::rusqlite::Result<Option<PersonChip>> {
    use noter_db::rusqlite::OptionalExtension;
    let person: Option<Option<String>> = c
        .query_row(
            "SELECT sp.person_id FROM segments s JOIN speakers sp ON sp.id = s.speaker_id
             WHERE s.id = ?1",
            [segment.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    match person.flatten() {
        Some(person) => crate::people::chip_of(c, &person),
        None => Ok(None),
    }
}

fn no_such_ask_turn() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "no such Ask turn")
}

/// A turn ended by the user (stopped), or answered without a model run.
fn ask_meta() -> ChangeMeta {
    ChangeMeta {
        actor: Actor::You,
        summary: "Ask answered".into(),
        reason: "ask_start".into(),
        evidence_ids: vec![],
        batch_id: None,
        undoable: false,
        surface: None,
    }
}

/// The change rows of a stored answer name the run that wrote it.
fn model_meta(run: &LlmRunId, runtime: RuntimeChoice, model: &str) -> ChangeMeta {
    ChangeMeta {
        actor: Actor::Model {
            llm_run_id: run.clone(),
            runtime,
            model: model.into(),
        },
        ..ask_meta()
    }
}

/// The router's failure as the turn's typed error.
fn failure(f: Failure) -> CoreError {
    let code = crate::postcall::code_of(&f).unwrap_or(ErrorCode::Cancelled);
    match f {
        Failure::Unavailable(e) | Failure::Storage(e) => e,
        _ => CoreError::new(code, "the answer could not be written"),
    }
}

#[cfg(test)]
impl Core {
    pub(crate) fn seed_ask_evidence_for_test(
        &self,
        turn: &str,
        citations: Vec<Citation>,
        hits: Vec<Provenance>,
    ) {
        lock(&self.ask.0).get_mut(turn).unwrap().evidence = Some(Box::new(AskEvidence {
            scope: AskScope::default(),
            citations,
            hits,
            prior: vec![],
        }));
    }

    pub(crate) fn seed_running_ask_for_test(&self, turn: &str, thread: &str) -> Cancel {
        let cancel = Cancel::default();
        lock(&self.ask.0).insert(
            turn.to_owned(),
            Active {
                thread: AskThreadId::new(thread),
                state: TurnState::Answering,
                cancel: cancel.clone(),
                partial: "A partial answer".into(),
                citations: vec![],
                evidence: Some(Box::new(AskEvidence {
                    scope: AskScope::default(),
                    citations: vec![],
                    hits: vec![],
                    prior: vec![],
                })),
            },
        );
        cancel
    }
}
