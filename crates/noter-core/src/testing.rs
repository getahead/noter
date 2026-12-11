//! Hooks for `noter-core-harness` only (feature `harness`); the app never enables it.

use noter_protocol::model::{
    CallDetection, CapturePhase, CaptureState, ModelsStatus, SelfTestState,
};
use noter_protocol::CoreError;

use crate::Core;

/// Reads the accounts again, as the launch read does: after a seed changed the settings and
/// keys that view stands on (issue 1139).
pub async fn refresh_accounts(core: &Core) {
    core.refresh_accounts().await;
}

/// Seeds the self-test state as `harness.world_set` asks; the setup status, the system-audio
/// row and the detection rule follow it.
pub fn seed_self_test(core: &Core, state: SelfTestState) {
    core.seed_self_test(state);
}

/// Whether a system-audio re-check (D-19) is running.
pub fn system_audio_probing(core: &Core) -> bool {
    crate::lock(&core.first_run).probing
}

/// Seeds the bundle states and error as `harness.world_set` asks, after the files were placed
/// for the ready ones: `checksum_failed` and a download part-way live in the core, not in
/// `models/`. A running download keeps its own states.
pub fn seed_models(core: &Core, wanted: &ModelsStatus) {
    core.seed_models(wanted);
}

/// Seeds the capture state as `harness.world_set` asks; the call it names gets its `calls` row.
pub async fn seed_capture(core: &Core, state: CaptureState) -> Result<(), CoreError> {
    core.seed_capture(state).await
}

/// Hidden for presenting, as `harness.world_set` asks.
/// The detection as `harness.world_set` seeds it: the prompt shows for one, closes for none.
pub fn seed_detection(core: &Core, detection: Option<CallDetection>) {
    core.seed_detection(detection);
}

/// The system-audio state the world's environment row reports, `None` for not asked.
pub fn seed_system_audio(core: &Core, heard: Option<noter_protocol::PermissionState>) {
    core.seed_system_audio(heard);
}

/// Ends a call's live transcript stream with `reason`, as the hub does when a subscriber lags.
pub fn end_transcript_stream(
    core: &Core,
    call_id: &noter_protocol::CallId,
    reason: noter_protocol::model::StreamEndReason,
) {
    core.end_transcript_stream(call_id, reason);
}

/// A section's running state (writing, failed) as `harness.world_set` seeds it, with its
/// `outputs:progress`; for any other state the stored row says.
pub fn seed_section(
    core: &Core,
    call: &noter_protocol::CallId,
    kind: noter_protocol::model::SectionKind,
    state: noter_protocol::model::SectionState,
) {
    core.seed_section(call, kind, state);
}

pub fn seed_presenting(core: &Core, hidden: bool) {
    core.seed_presenting(hidden);
}

/// Starts the engine as the first command that needs it would.
pub async fn engine_ready(core: &Core) {
    let _ = core.engine.ensure_ready().await;
}

/// Moves the media root, as the storage move's switch does.
pub async fn set_media_root(core: &Core, root: std::path::PathBuf) -> Result<(), crate::CoreError> {
    core.set_media_root(root).await
}

/// The session's event to its listeners, as capture sends it after a commit.
pub fn capture_event(core: &Core, event: crate::capture::CaptureEvent) {
    core.capture_event(event);
}

/// Whether a batch has left transcript memory for its writer commit, before publication.
pub fn transcript_has_unpublished(core: &Core, call_id: &noter_protocol::CallId) -> bool {
    core.transcript.has_unpublished(call_id)
}

/// The call's current hypotheses are dropped (a fixture world whose live call has none yet).
pub fn clear_hypotheses(core: &Core, call_id: &noter_protocol::CallId) {
    core.transcript.clear_hypotheses(call_id);
}

/// One pass of the scheduler's loop now, as its minute tick would (scheduled triggers).
pub fn jobs_tick(core: &Core) {
    core.jobs.tick();
}

/// `harness.hold_rebuild`: `on` puts the indexes keyword-only at the rebuild's start (nothing
/// else rebuilds in the harness); the release checks and rebuilds them as an open does.
pub fn hold_rebuild(core: &Core, on: bool, progress: f32) {
    if on {
        core.index.rebuilding(progress);
    } else {
        core.check_index();
        core.start_rebuild();
    }
}

/// `harness.ask_pace`: an Ask answer pauses `ms` after each delta and citation, so a test can
/// stop it while it arrives. 0 (the default) streams without pauses.
pub fn ask_pace(core: &Core, ms: u64) {
    core.set_ask_pace(ms);
}

/// The next transcript commit "crashes" before it publishes (D-27: never in a release build).
pub fn fail_transcript_after_commit_once(core: &Core) {
    core.transcript.fail_after_commit_once();
}

/// The next post-call section commit reads no stored row, as when another writer inserts the
/// section between the read and the commit (issue 1355).
pub fn stale_section_read_once(core: &Core) {
    core.postcall.stale_read_once();
}

/// The call the capture machine is recording or has paused, if any.
pub fn capturing(core: &Core) -> Option<noter_protocol::CallId> {
    let capture = core.capture_now();
    matches!(
        capture.phase,
        CapturePhase::Recording | CapturePhase::Paused
    )
    .then_some(capture.call_id)
    .flatten()
}

/// `harness.llm_run`: one `skill` run through the router and its egress gate on a packet of
/// `items` (`(id, text)`), cloud allowed; answers the validated output, its runtime and
/// `llm_runs` id, and the run's `audit_log` rows.
pub async fn llm_run(
    core: &Core,
    skill: &str,
    items: Vec<(String, String)>,
) -> Result<serde_json::Value, CoreError> {
    llm_run_for(core, skill, items, None).await
}

/// [`llm_run`] on behalf of a call (`harness.llm_run { call_id }`): its audit rows name the call.
pub async fn llm_run_for(
    core: &Core,
    skill: &str,
    items: Vec<(String, String)>,
    call_id: Option<noter_protocol::CallId>,
) -> Result<serde_json::Value, CoreError> {
    use noter_llm::{
        Failure, Packet, PacketItem, Privacy, RunRequest, Skill, SourceClass, TaskKind,
    };
    use noter_protocol::model::settings::AuditWhat;
    use noter_protocol::{ErrorCode, PrivacyMode};
    let skill = Skill::from_id(skill)
        .ok_or_else(|| CoreError::new(ErrorCode::InvalidInput, format!("no skill {skill:?}")))?;
    let items = items.into_iter().map(|(id, text)| PacketItem {
        id,
        source: SourceClass::Normal,
        text,
    });
    let packet = Packet {
        what: AuditWhat::FullTranscript,
        items: items.collect(),
        people: Vec::new(),
        context: Default::default(),
    };
    let (_privacy, rx) = tokio::sync::watch::channel(Privacy {
        mode: PrivacyMode::CloudAllowed,
        sensitive: false,
        offline: false,
    });
    let mut req = RunRequest::new(skill, "harness", packet, TaskKind::PostCall, rx);
    req.call_id = call_id;
    let done = core.llm().run_once(req).await.map_err(|f| match f {
        Failure::Unavailable(e) | Failure::Storage(e) => e,
        other => CoreError::new(ErrorCode::Internal, format!("{other:?}")),
    })?;
    let run = done.provenance.llm_run_id.as_str().to_owned();
    let id = run.clone();
    let audit = core.store().read(move |c| {
        let mut stmt = c.prepare(
            "SELECT id, kind, what, destination, runtime_choice, llm_run_id, bytes_out \
             FROM audit_log WHERE llm_run_id = ?1 ORDER BY ts",
        )?;
        let rows = stmt.query_map([&id], |r| {
            Ok(serde_json::json!({
                "id": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "what": r.get::<_, String>(2)?,
                "destination": r.get::<_, String>(3)?,
                "runtime_choice": r.get::<_, String>(4)?,
                "llm_run_id": r.get::<_, String>(5)?,
                "bytes_out": r.get::<_, i64>(6)?,
            }))
        })?;
        rows.collect::<Result<Vec<_>, _>>()
    })?;
    Ok(serde_json::json!({
        "output": done.output,
        "runtime": done.provenance.runtime,
        "llm_run_id": run,
        "audit": audit,
    }))
}

/// `harness.mcp_run`: registers a run as the router will and serves the socket (once); answers
/// `{ run_id, token, socket, config }`.
pub async fn mcp_run(
    core: &std::sync::Arc<Core>,
    call_id: Option<noter_protocol::CallId>,
    cloud: bool,
    tools: Vec<String>,
) -> Result<serde_json::Value, CoreError> {
    let socket = core.serve_socket().await?;
    let run_id = format!("run_{}", ulid::Ulid::generate().to_string().to_lowercase());
    let (token, config) = core.register_mcp_run(crate::McpRegistration {
        llm_run_id: run_id.clone(),
        call_id,
        cloud,
        tools,
        live: false,
    })?;
    Ok(serde_json::json!({ "run_id": run_id, "token": token, "socket": socket, "config": config }))
}

/// A centroid as the core stores one: encrypted with the voice profile key.
pub fn seal_centroid(core: &Core, vector: &[f32]) -> Result<Vec<u8>, CoreError> {
    core.seal_centroid(vector)
}

/// Runs the speaker matching the archive install runs; returns how many speakers it named.
pub fn match_profiles(core: &Core, call: &noter_protocol::CallId) -> Result<usize, CoreError> {
    core.match_profiles(call)
}

/// Runs the people step of the reconciliation job; returns how many voices it proposed naming.
pub fn reconcile_people(core: &Core) -> Result<u32, CoreError> {
    core.reconcile_people_now()
}

/// The first segment of a live call and the stop of one, as the capture machine runs them.
pub fn carry_start(core: &Core, call: &noter_protocol::CallId) -> Result<usize, CoreError> {
    core.carry_start(call)
}

pub fn carry_end(core: &Core, call: &noter_protocol::CallId) -> Result<(), CoreError> {
    core.carry_end(call)?;
    core.keep_talk_time(call)
}

/// A cloud run as the router starts it, for tests that speak the socket as `noter-mcp` would:
/// a Claude run whose packet names `people` (pseudonyms on), started through the router so its
/// tool server is registered by the host. Answers `{ run_id, token, socket, config }` once the
/// run is up; the run goes on in the background for as long as the runtime (the scripted one,
/// slow) takes to answer.
pub async fn mcp_cloud_run(
    core: &std::sync::Arc<Core>,
    call_id: Option<noter_protocol::CallId>,
    tools: Vec<String>,
    people: Vec<String>,
) -> Result<serde_json::Value, CoreError> {
    use noter_llm::{Privacy, TaskKind};
    let privacy = Privacy {
        mode: noter_protocol::PrivacyMode::CloudAllowed,
        sensitive: false,
        offline: false,
    };
    mcp_run_under(core, call_id, tools, people, TaskKind::Ask, privacy)
        .await
        .map(|(run, _)| run)
}

/// [`mcp_cloud_run`] for a task kind and a privacy of the caller's choosing; the sender changes
/// the run's privacy while it runs.
pub async fn mcp_run_under(
    core: &std::sync::Arc<Core>,
    call_id: Option<noter_protocol::CallId>,
    tools: Vec<String>,
    people: Vec<String>,
    task: noter_llm::TaskKind,
    privacy: noter_llm::Privacy,
) -> Result<
    (
        serde_json::Value,
        std::sync::Arc<tokio::sync::watch::Sender<noter_llm::Privacy>>,
    ),
    CoreError,
> {
    use noter_llm::{Packet, PacketItem, RunRequest, Skill, SourceClass};
    use noter_protocol::model::settings::AuditWhat;
    use noter_protocol::{ErrorCode, RuntimeChoice};
    let socket = core.serve_socket().await?;
    let known: Vec<String> = core.mcp_launches().into_iter().map(|(id, ..)| id).collect();
    let packet = Packet {
        what: AuditWhat::FullTranscript,
        items: vec![PacketItem {
            id: "seg_context".into(),
            source: SourceClass::Normal,
            text: format!("{} met.", people.join(" and ")),
        }],
        people,
        context: Default::default(),
    };
    let (privacy, rx) = tokio::sync::watch::channel(privacy);
    let privacy = std::sync::Arc::new(privacy);
    let mut req = RunRequest::new(Skill::RoleReview, "harness", packet, task, rx);
    req.settings.configured = Some(RuntimeChoice::ClaudeAccount);
    req.settings.tools = tools;
    req.settings.pseudonyms = true;
    req.call_id = call_id;
    let llm = core.llm().clone();
    let keep = privacy.clone();
    tokio::spawn(async move {
        let _keep = keep;
        let _ = llm.run_once(req).await;
    });
    for _ in 0..200 {
        let launches = core.mcp_launches();
        if let Some((run_id, token, config)) =
            launches.into_iter().find(|(id, ..)| !known.contains(id))
        {
            let run = serde_json::json!({
                "run_id": run_id, "token": token, "socket": socket, "config": config
            });
            return Ok((run, privacy));
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    Err(CoreError::new(
        ErrorCode::Internal,
        "the run did not start a tool server",
    ))
}

pub use crate::agents::{CouncilAgent, CouncilPhase, EffectiveCouncil};

/// The effective council the copilot loop and the post-call reviews read (core-agents).
pub fn effective_council(
    core: &Core,
    call_type: &noter_protocol::CallTypeId,
    phase: CouncilPhase,
    muted: &[noter_protocol::AgentId],
    local_only: bool,
) -> Result<EffectiveCouncil, CoreError> {
    core.effective_council(call_type, phase, muted, local_only)
}

/// Turns the copilot and its council (several agents) on or off, as a build with them would.
pub fn set_copilot_flag(core: &Core, on: bool) {
    {
        let features = &mut crate::lock(&core.app).features;
        features.copilot = on;
        features.council = on;
    }
    // The live call's copilot follows at once.
    let capture = core.capture_now();
    core.copilot_follow(&capture);
}

/// The post-call pipeline's D4 switch-off for one agent and call type, logged and undoable.
pub fn switch_agent_off(
    core: &Core,
    agent: &str,
    call_type: &str,
    dismissed_pct: u8,
) -> Result<(), CoreError> {
    core.switch_agent_off(agent, call_type, dismissed_pct)
}

/// Replaces the registry with the world's agents and council modes (the harness empties the
/// `agents` and `council_modes` tables first). A `switched_off` status seeds that switch-off.
pub fn seed_agents(core: &Core, view: &noter_protocol::model::AgentsView) -> Result<(), CoreError> {
    core.seed_agent_views(view)
}

/// Deletes an agent's skill file, for the "skill file missing" path.
pub fn remove_skill_file(core: &Core, agent: &noter_protocol::AgentId) -> Result<(), CoreError> {
    core.remove_skill_file(agent)
}

/// Seeds the live copilot's status fields `harness.world_set` owns: budget, mute and listening
/// (switched to local comes from the degraded set).
pub fn seed_copilot_status(
    core: &Core,
    status: &noter_protocol::model::CopilotStatus,
) -> Result<(), CoreError> {
    core.seed_copilot_status(status)
}

/// Registers the live call's card keys again, as at the start of the call, and publishes
/// `copilot:status` (the shortcut host's held chords changed).
pub fn reregister_card_keys(core: &Core) {
    core.copilot_rekey();
}

/// Admits `cards` to the call's stack through the card half, oldest first, as one tick each and
/// never rate limited; the card half assigns their ids and numbers.
pub fn seed_cards(
    core: &Core,
    call_id: &noter_protocol::CallId,
    cards: &[noter_protocol::model::CardView],
) -> Result<(), CoreError> {
    for card in cards.iter().rev() {
        core.forget_card_rate(call_id);
        let tick = crate::TickInfo {
            tick_id: format!("tick_seed_{}", card.id.as_str()),
            solicited: card.solicited,
            trigger_at: core.deps.clock.now(),
            topic_moved: false,
        };
        let candidate = crate::TickCandidate {
            kind: card.kind,
            agent: card.agent.clone(),
            title: card.title.clone(),
            body: card.body.clone(),
            provenance: card.provenance.clone(),
            confidence: 0.9,
            lang: card.lang.clone(),
            embedding: None,
            llm_run_id: None,
            raw_decision: None,
        };
        core.admit_cards(call_id, &tick, vec![candidate])?;
    }
    Ok(())
}

/// Whether the exact chord would reach the real card-key handler for `call`.
pub fn card_key_registered(
    core: &Core,
    call: &noter_protocol::CallId,
    key: u8,
    dismiss: bool,
) -> bool {
    core.copilot_card_key_registered(call, key, dismiss)
}

/// The clock jumped: due cards expire and an elapsed mute is lifted now.
pub fn copilot_clock_moved(core: &Core) {
    core.copilot_clock_moved();
}

/// Starts an unsolicited copilot tick on the live call now.
pub fn copilot_signal(core: &Core) -> Result<(), CoreError> {
    core.copilot_signal()
}

/// Writes the call's dropout total as the call's end does.
pub fn record_dropouts(core: &Core, call: &noter_protocol::CallId) -> Result<(), CoreError> {
    core.record_dropouts(call)
}

/// Footprint samplers still alive.
pub fn samplers_running(core: &Core) -> usize {
    core.samplers_running()
}

/// Runs the nightly metrics roll-up now.
pub fn roll_up(core: &Core) -> Result<u32, CoreError> {
    core.roll_up_metrics()
}

/// Makes the Backup job work until it is cancelled (`activity-job-held`): a run is accepted, shows
/// as running and ends only on `job_cancel`, yielding at a safe boundary each round.
pub fn hold_backup_until_cancelled(core: &Core) {
    struct Held;
    impl noter_jobs::JobHandler for Held {
        fn run<'a>(
            &'a self,
            ctx: &'a mut noter_jobs::RunCtx,
        ) -> noter_jobs::BoxFuture<'a, Result<(), noter_jobs::Stop>> {
            Box::pin(async move {
                loop {
                    ctx.checkpoint().await?;
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
        }
    }
    core.scheduler().register(
        noter_protocol::model::JobKind::Backup,
        std::sync::Arc::new(Held),
    );
}

/// Makes the metrics roll-up show progress (the harness core): three steps a moment apart, then the
/// real roll-up, so a page can show the run as running with a part-way fraction before it ends
/// (the real one finishes in a few milliseconds).
pub fn slow_roll_up(core: &std::sync::Arc<Core>) {
    use noter_jobs::Stop;
    struct Steps(std::sync::Weak<Core>);
    impl noter_jobs::JobHandler for Steps {
        fn run<'a>(
            &'a self,
            ctx: &'a mut noter_jobs::RunCtx,
        ) -> noter_jobs::BoxFuture<'a, Result<(), Stop>> {
            Box::pin(async move {
                let Some(core) = self.0.upgrade() else {
                    return Err(Stop::Cancelled);
                };
                for step in 1..=3u32 {
                    ctx.checkpoint().await?;
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    ctx.commit_batch(vec![], vec![], Some(step as f32 / 4.0))
                        .await?;
                }
                ctx.checkpoint().await?;
                let groups = tokio::task::spawn_blocking(move || core.roll_up_metrics())
                    .await
                    .map_err(|_| Stop::Cancelled)?
                    .map_err(Stop::Failed)?;
                ctx.commit_batch(
                    vec![],
                    vec![noter_protocol::model::CountEntry {
                        label: "groups rolled up".into(),
                        n: groups,
                    }],
                    Some(0.9),
                )
                .await
            })
        }
    }
    core.scheduler().register(
        noter_protocol::model::JobKind::MetricsRollUp,
        std::sync::Arc::new(Steps(std::sync::Arc::downgrade(core))),
    );
}
