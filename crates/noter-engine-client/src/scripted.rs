//! A scripted engine over an in-memory pipe, for the supervisor's tests and for
//! `noter-core-harness` (decision D3: in M0 it answers `ready`, `ack`, `pong` and the
//! self-test; replaying recordings comes with the engine's file mode in M1). A [`Script`]
//! adds timed steps bound to commands (`.plans/engine-script-format.md`, TL-3). With a container,
//! `offline_pass`, `speaker_embedding` and `embed_texts` that no script step names get a built-in
//! answer: an empty archive result, or deterministic finite vectors, written there first.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use noter_protocol::engine::{
    ArchiveResult, EngineCommand, EngineCommandLine, EngineErrorCode, EngineEvent, EngineEventLine,
    EngineSegment, EngineSegmentState, ENGINE_PROTOCOL_VERSION,
};
use noter_protocol::model::{SegmentState, SegmentView, TranscriptPass};
use noter_protocol::{AudioChannel, PermissionState, TimestampMs};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use crate::launch::{EngineIo, EngineLauncher, LaunchFuture};
use crate::offline::{SPEAKER_DIMS, TEXT_DIMS};

/// The engine sends levels at most this often.
const LEVELS_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// What a script step does when it is due.
#[derive(Debug, Clone, PartialEq)]
enum Action {
    /// Send this event on the engine's stdout (the engine adds `seq` and `at`).
    Event(Box<EngineEvent>),
    /// End the engine as [`ScriptedEngine::kill_current`] does.
    Kill,
}

/// One step: `action` runs `after_ms` (tokio time) after each `ack` of the command `on` names.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    on: String,
    after_ms: u64,
    action: Action,
}

/// An engine script: JSON Lines steps bound to commands, in file order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Script {
    steps: Vec<Step>,
}

/// The first line of a script that does not parse (1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ScriptError {}

impl Script {
    /// Parses JSON Lines steps; blank lines and `//` lines are skipped; `Err` names the first bad line.
    pub fn parse(text: &str) -> Result<Script, ScriptError> {
        let mut steps = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            let fail = |message: String| ScriptError {
                line: i + 1,
                message,
            };
            // A plain JSON object, not a derived type: no serde dependency of our own.
            let step: serde_json::Map<String, Value> =
                serde_json::from_str(line).map_err(|e| fail(e.to_string()))?;
            if let Some(k) = step
                .keys()
                .find(|k| !["on", "after_ms", "event", "kill"].contains(&k.as_str()))
            {
                return Err(fail(format!("unknown field `{k}`")));
            }
            let on = step
                .get("on")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("`on` must name a command".into()))?;
            let after_ms = step
                .get("after_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| fail("`after_ms` must be a whole number".into()))?;
            // A known tag with missing fields fails differently from an unknown one: catches typos.
            if let Err(e) =
                serde_json::from_value::<EngineCommand>(serde_json::json!({ "type": on }))
            {
                if e.to_string().starts_with("unknown variant") {
                    return Err(fail(format!("`on`: {e}")));
                }
            }
            if matches!(on, "ping" | "shutdown") {
                // `ping` gets `pong`, not `ack`; after `shutdown` the engine is gone.
                return Err(fail(format!("`on`: a step after `{on}` never runs")));
            }
            let action = match (step.get("event"), step.get("kill")) {
                (Some(event), None) => Action::Event(Box::new(
                    serde_json::from_value(event.clone())
                        .map_err(|e| fail(format!("`event`: {e}")))?,
                )),
                (None, Some(Value::Bool(true))) => Action::Kill,
                _ => return Err(fail("a step has either `event` or `\"kill\": true`".into())),
            };
            steps.push(Step {
                on: on.to_string(),
                after_ms,
                action,
            });
        }
        Ok(Script { steps })
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    fn names(&self, tag: &str) -> bool {
        self.steps.iter().any(|s| s.on == tag)
    }

    fn answers(&self, tag: &str, is_answer: impl Fn(&EngineEvent) -> bool) -> bool {
        self.steps.iter().any(|step| {
            step.on == tag
                && matches!(&step.action, Action::Event(event) if is_answer(event.as_ref()))
        })
    }
}

/// How one launched engine behaves.
#[derive(Debug, Clone)]
pub struct Behaviour {
    /// The launch itself fails (binary missing, spawn refused).
    pub launch_fails: bool,
    /// The version `ready` reports; `None` never sends `ready`.
    pub protocol_version: Option<String>,
    /// Answers `ping` with `pong`.
    pub answer_ping: bool,
    /// Answers capture start and stop commands with deterministic session events and files.
    pub answer_capture_sessions: bool,
    /// Answers every command but `ping` and `shutdown` with `error { code: bad_command }`.
    pub reject: bool,
    /// Answers nothing (a hung engine).
    pub hang: bool,
    /// The self-test fails with this reason; only the microphone stream arrives.
    pub self_test_failure: Option<EngineErrorCode>,
    /// Raw stdout lines sent right after `ready`; a line that parses sets the next `seq`.
    pub raw_after_ready: Vec<String>,
    /// Milliseconds (tokio time) before each self-test event after the `ack`, with levels every
    /// 100 ms in between; 0 sends them all at once, without levels.
    pub self_test_pace_ms: u64,
    /// A `self_test_line` with this text follows each stream that arrives.
    pub self_test_line: Option<String>,
    /// Milliseconds (tokio time) a `start_session` waits for macOS's permission prompts before
    /// its `ack` and `session_started`; `ping` is still answered meanwhile (#1167).
    pub start_session_delay_ms: u64,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            launch_fails: false,
            protocol_version: Some(ENGINE_PROTOCOL_VERSION.to_string()),
            answer_ping: true,
            answer_capture_sessions: false,
            reject: false,
            hang: false,
            self_test_failure: None,
            raw_after_ready: Vec::new(),
            self_test_pace_ms: 0,
            self_test_line: None,
            start_session_delay_ms: 0,
        }
    }
}

struct State {
    queue: VecDeque<Behaviour>,
    default: Behaviour,
    launches: usize,
    commands: Vec<EngineCommand>,
    last_id: Option<u64>,
    container: Option<PathBuf>,
    kill: Option<oneshot::Sender<()>>,
    inject: Option<mpsc::UnboundedSender<EngineEvent>>,
    system_audio: PermissionState,
    hold_next_self_test: bool,
    script: Arc<Script>,
}

impl Default for State {
    fn default() -> Self {
        State {
            queue: VecDeque::new(),
            default: Behaviour::default(),
            launches: 0,
            commands: Vec::new(),
            last_id: None,
            container: None,
            kill: None,
            inject: None,
            system_audio: PermissionState::Granted,
            hold_next_self_test: false,
            script: Arc::default(),
        }
    }
}

/// An [`EngineLauncher`] whose engines follow a script: queued behaviours for the next
/// launches, then the default one.
#[derive(Clone, Default)]
pub struct ScriptedEngine {
    state: Arc<Mutex<State>>,
}

impl ScriptedEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next launch behaves like this (queued in order).
    pub fn then(self, behaviour: Behaviour) -> Self {
        self.lock().queue.push_back(behaviour);
        self
    }

    /// Launches after the queue is used up behave like this.
    pub fn with_default(self, behaviour: Behaviour) -> Self {
        self.lock().default = behaviour;
        self
    }

    /// Engines of this launcher play `script` on top of their behaviour.
    pub fn with_script(self, script: Script) -> Self {
        self.lock().script = Arc::new(script);
        self
    }

    /// The data folder its engines write offline results and vectors into.
    pub fn with_container(self, dir: impl Into<PathBuf>) -> Self {
        self.lock().container = Some(dir.into());
        self
    }

    /// The id of the last command any engine of this script received.
    pub fn last_command_id(&self) -> Option<u64> {
        self.lock().last_id
    }

    pub fn launches(&self) -> usize {
        self.lock().launches
    }

    /// Every command any engine of this script received, in order.
    pub fn commands(&self) -> Vec<EngineCommand> {
        self.lock().commands.clone()
    }

    /// The current engine dies: its stdout closes.
    pub fn kill_current(&self) {
        let mut state = self.lock();
        if let Some(kill) = state.kill.take() {
            // The dying engine takes no more events: `inject` is false until the next one runs.
            state.inject = None;
            let _ = kill.send(());
        }
    }

    /// Sends `event` now on the engine's stdout; `false` before launch or a held self-test starts.
    pub fn inject(&self, event: EngineEvent) -> bool {
        let state = self.lock();
        // The core's self-test receiver must exist before a scenario sends its first event.
        if state.hold_next_self_test {
            return false;
        }
        state
            .inject
            .as_ref()
            .is_some_and(|tx| tx.send(event).is_ok())
    }

    /// What the system-audio tap hears in later self-tests: `Granted` both streams, `Denied`
    /// only zeros (`zero_buffers`), `NotAsked` nothing at all (`device_unavailable`).
    pub fn set_system_audio(&self, state: PermissionState) {
        self.lock().system_audio = state;
    }

    /// The next self-test acknowledges the command but waits for injected events.
    pub fn hold_next_self_test(&self) {
        // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
        self.lock().hold_next_self_test = true;
        // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

// @cpt-dod:cpt-noter-dod-core-harness-fixture:p1
impl EngineLauncher for ScriptedEngine {
    fn launch(&self) -> LaunchFuture<'_> {
        Box::pin(self.start())
    }

    fn container(&self) -> Option<PathBuf> {
        self.lock().container.clone()
    }

    fn set_container(&self, dir: PathBuf) {
        self.lock().container = Some(dir);
    }
}

impl ScriptedEngine {
    async fn start(&self) -> io::Result<EngineIo> {
        let (behaviour, kill, inject, script) = {
            let mut s = self.lock();
            s.launches += 1;
            let b = s.queue.pop_front().unwrap_or_else(|| s.default.clone());
            if b.launch_fails {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "scripted launch failure",
                ));
            }
            let (tx, rx) = oneshot::channel();
            s.kill = Some(tx);
            let (inject_tx, inject_rx) = mpsc::unbounded_channel();
            s.inject = Some(inject_tx);
            (b, rx, inject_rx, s.script.clone())
        };
        let (core, engine) = tokio::io::duplex(1 << 16);
        let (stdout, stdin) = tokio::io::split(core);
        tokio::spawn(run(self.clone(), behaviour, script, engine, kill, inject));
        Ok(EngineIo {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
        })
    }
}

struct Out<W> {
    w: W,
    seq: u64,
}

impl<W: AsyncWrite + Unpin> Out<W> {
    async fn emit(&mut self, event: EngineEvent) {
        self.seq += 1;
        let line = EngineEventLine {
            seq: self.seq,
            at: TimestampMs(0),
            event,
        };
        let text = serde_json::to_string(&line).unwrap_or_default();
        self.raw(&text).await;
    }

    async fn raw(&mut self, line: &str) {
        let _ = self.w.write_all(format!("{line}\n").as_bytes()).await;
    }
}

/// The wire name of a command (`offline_pass`).
fn tag(cmd: &EngineCommand) -> &'static str {
    match cmd {
        // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-session
        EngineCommand::StartSession(_) => "start_session",
        // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-session
        // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-stop
        EngineCommand::Stop { .. } => "stop",
        // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-stop
        EngineCommand::OfflinePass { .. } => "offline_pass",
        EngineCommand::SpeakerEmbedding { .. } => "speaker_embedding",
        EngineCommand::EmbedTexts { .. } => "embed_texts",
        _ => "",
    }
}

/// The voice `speaker_embedding` reports for every speaker of `call_id`, for scenarios that
/// give another speaker the same voice.
pub fn speaker_vector(call_id: &str) -> Vec<f32> {
    vector_of(call_id, SPEAKER_DIMS)
}

/// A deterministic vector of finite values in 0..1, its own for each text.
fn vector_of(text: &str, dims: usize) -> Vec<f32> {
    let seed = text
        .bytes()
        .fold(17u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    (0..dims as u32)
        .map(|i| (seed.wrapping_add(i.wrapping_mul(2_654_435_761)) >> 8) % 1000)
        .map(|v| v as f32 / 1000.0)
        .collect()
}

fn write_file(root: &Path, rel: &str, bytes: &[u8]) -> io::Result<()> {
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, bytes)
}

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

// @cpt-algo:cpt-noter-algo-core-harness-scripted-engine:p1
fn live_segments(
    root: &Path,
    call_dir: &str,
    call_id: &noter_protocol::CallId,
) -> Result<Vec<EngineSegment>, EngineErrorCode> {
    const AUDIO_EXTENSIONS: [&str; 6] = ["m4a", "aac", "caf", "wav", "pcm", "ring"];
    let dir = root.join(call_dir);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(EngineErrorCode::ZeroBuffers);
        }
        Err(_) => return Err(EngineErrorCode::Internal),
    };
    let mut has_audio = false;
    for entry in entries {
        let entry = entry.map_err(|_| EngineErrorCode::Internal)?;
        let file_type = entry.file_type().map_err(|_| EngineErrorCode::Internal)?;
        let path = entry.path();
        if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    AUDIO_EXTENSIONS
                        .iter()
                        .any(|audio| ext.eq_ignore_ascii_case(audio))
                })
        {
            has_audio = true;
            break;
        }
    }
    if !has_audio {
        return Err(EngineErrorCode::ZeroBuffers);
    }

    let transcript = match std::fs::read_to_string(dir.join("transcript.jsonl")) {
        Ok(transcript) => transcript,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(EngineErrorCode::Internal),
    };
    transcript
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let segment: SegmentView =
                serde_json::from_str(line).map_err(|_| EngineErrorCode::Internal)?;
            if segment.call_id != *call_id
                || segment.pass != TranscriptPass::Live
                || segment.state != SegmentState::Confirmed
            {
                return Ok(None);
            }
            Ok(Some(EngineSegment {
                id: segment.id.to_string(),
                call_id: segment.call_id,
                channel: segment.channel,
                t0_ms: segment.t0_ms,
                t1_ms: segment.t1_ms,
                state: EngineSegmentState::Confirmed,
                lang: segment.lang,
                lang_p: segment.lang_p,
                speaker_label: segment.speaker.speaker_id.to_string(),
                text: segment.text,
                words_path: None,
                avg_logprob: segment.confidence.max(f32::MIN_POSITIVE).ln(),
                no_speech_p: 0.0,
                corrections: Vec::new(),
                crosstalk_labels: Vec::new(),
            }))
        })
        .filter_map(|result| match result {
            Ok(Some(segment)) => Some(Ok(segment)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// The built-in answer to an offline command: its file first, then its events.
fn answer_offline(root: &Path, cmd: EngineCommand) -> Vec<EngineEvent> {
    match cmd {
        EngineCommand::OfflinePass {
            call_id,
            session_dir,
            result_path,
            backend,
            ..
        } => {
            let segments = match live_segments(root, &session_dir, &call_id) {
                Ok(segments) => segments,
                Err(code) => return vec![EngineEvent::OfflineFailed { call_id, code }],
            };
            let result = ArchiveResult {
                call_id: call_id.clone(),
                backend,
                segments,
            };
            let bytes = serde_json::to_vec(&result).unwrap_or_default();
            let progress = |progress| EngineEvent::OfflineProgress {
                call_id: call_id.clone(),
                progress,
            };
            match write_file(root, &result_path, &bytes) {
                Ok(()) => vec![
                    progress(0.5),
                    progress(1.0),
                    EngineEvent::OfflineDone {
                        call_id,
                        result_path,
                    },
                ],
                Err(_) => vec![EngineEvent::OfflineFailed {
                    call_id,
                    code: EngineErrorCode::DiskFull,
                }],
            }
        }
        EngineCommand::SpeakerEmbedding {
            request_id,
            call_id,
            out_path,
            ..
        } => {
            let _ = write_file(
                root,
                &out_path,
                &f32_bytes(&vector_of(call_id.as_str(), SPEAKER_DIMS)),
            );
            vec![EngineEvent::SpeakerEmbeddingDone {
                request_id,
                out_path,
            }]
        }
        EngineCommand::EmbedTexts {
            request_id,
            texts,
            out_path,
        } => {
            let rows: Vec<f32> = texts.iter().flat_map(|t| vector_of(t, TEXT_DIMS)).collect();
            let count = texts.len() as u32;
            let inline = match &out_path {
                Some(p) => {
                    let _ = write_file(root, p, &f32_bytes(&rows));
                    None
                }
                None => Some(rows),
            };
            vec![EngineEvent::Embeddings {
                request_id,
                inline,
                out_path,
                count,
            }]
        }
        _ => Vec::new(),
    }
}

/// A scripted `offline_done` naming an absolute file plays that recorded result for the pass `cmd`
/// asks for: copied into the pass's own result file with the call id set, as the engine would
/// write it; a file that cannot be read fails the pass. Anything else plays as written.
fn played(action: &Action, cmd: &EngineCommand, container: Option<&Path>) -> Action {
    if let (Action::Event(event), EngineCommand::StartSession(start)) = (action, cmd) {
        if let EngineEvent::SessionStarted {
            mic_device,
            output_device,
            ..
        } = event.as_ref()
        {
            return Action::Event(Box::new(EngineEvent::SessionStarted {
                call_id: start.call_id.clone(),
                mic_device: mic_device.clone(),
                output_device: output_device.clone(),
            }));
        }
    }
    if let (Action::Event(event), EngineCommand::Stop { call_id }) = (action, cmd) {
        if let EngineEvent::SessionStopped {
            timeline_path,
            mic_path,
            sys_path,
            ..
        } = event.as_ref()
        {
            return Action::Event(Box::new(EngineEvent::SessionStopped {
                call_id: call_id.clone(),
                timeline_path: timeline_path.clone(),
                mic_path: mic_path.clone(),
                sys_path: sys_path.clone(),
            }));
        }
    }
    let (
        Action::Event(event),
        EngineCommand::OfflinePass {
            call_id,
            result_path,
            ..
        },
        Some(root),
    ) = (action, cmd, container)
    else {
        return action.clone();
    };
    let EngineEvent::OfflineDone {
        result_path: fixture,
        ..
    } = event.as_ref()
    else {
        return action.clone();
    };
    if !Path::new(fixture).is_absolute() {
        return action.clone();
    }
    let installed = std::fs::read(fixture)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ArchiveResult>(&bytes).ok())
        .and_then(|mut result| {
            result.call_id = call_id.clone();
            for s in &mut result.segments {
                s.call_id = call_id.clone();
            }
            let bytes = serde_json::to_vec(&result).ok()?;
            write_file(root, result_path, &bytes).ok()
        });
    Action::Event(Box::new(match installed {
        Some(()) => EngineEvent::OfflineDone {
            call_id: call_id.clone(),
            result_path: result_path.clone(),
        },
        None => EngineEvent::OfflineFailed {
            call_id: call_id.clone(),
            code: EngineErrorCode::BadCommand,
        },
    }))
}

/// Queues the script's steps bound to `cmd`, due `after_ms` from now; same instant keeps file order.
fn schedule(
    due: &mut Vec<(Instant, Action)>,
    script: &Script,
    cmd: &EngineCommand,
    container: Option<&Path>,
) {
    let tag = serde_json::to_value(cmd).ok();
    let tag = tag.as_ref().and_then(|v| v["type"].as_str());
    let now = Instant::now();
    for step in script.steps.iter().filter(|s| Some(s.on.as_str()) == tag) {
        due.push((
            now + std::time::Duration::from_millis(step.after_ms),
            played(&step.action, cmd, container),
        ));
    }
    due.sort_by_key(|(at, _)| *at);
}

async fn run(
    engine: ScriptedEngine,
    b: Behaviour,
    script: Arc<Script>,
    io: DuplexStream,
    mut kill: oneshot::Receiver<()>,
    mut inject: mpsc::UnboundedReceiver<EngineEvent>,
) {
    let (r, w) = tokio::io::split(io);
    let mut out = Out { w, seq: 0 };
    // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-ready
    if let Some(version) = &b.protocol_version {
        out.emit(EngineEvent::Ready {
            protocol_version: version.clone(),
            engine_version: "scripted".into(),
            models: Vec::new(),
            sandboxed: true,
        })
        .await;
    }
    // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-ready
    for raw in &b.raw_after_ready {
        if let Ok(line) = serde_json::from_str::<EngineEventLine>(raw) {
            out.seq = line.seq;
        }
        out.raw(raw).await;
    }
    let mut lines = BufReader::new(r).lines();
    // Paced self-test events, each due at its instant, in order.
    let mut due: VecDeque<(Instant, EngineEvent)> = VecDeque::new();
    // Script steps, each due at its instant, in order.
    let mut steps: Vec<(Instant, Action)> = Vec::new();
    // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-for-commands
    loop {
        let next_due = due.front().map(|(at, _)| *at);
        let next_step = steps.first().map(|(at, _)| *at);
        let next = tokio::select! {
            biased;
            _ = &mut kill => return,
            _ = async { tokio::time::sleep_until(next_due.unwrap_or_else(Instant::now)).await }, if next_due.is_some() => {
                if let Some((_, event)) = due.pop_front() {
                    out.emit(event).await;
                }
                continue;
            }
            _ = async { tokio::time::sleep_until(next_step.unwrap_or_else(Instant::now)).await }, if next_step.is_some() => {
                match steps.remove(0).1 {
                    Action::Event(event) => out.emit(*event).await,
                    // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
                    Action::Kill => return,
                    // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
                }
                continue;
            }
            Some(event) = inject.recv() => {
                out.emit(event).await;
                continue;
            }
            next = lines.next_line() => next,
        };
        // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
        let Ok(Some(line)) = next else { return };
        // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
        let Ok(EngineCommandLine { id, cmd }) = serde_json::from_str(&line) else {
            continue;
        };
        let container = {
            let mut s = engine.lock();
            s.commands.push(cmd.clone());
            s.last_id = Some(id);
            s.container.clone()
        };
        if b.hang {
            continue;
        }
        // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-ack-command
        let ack = EngineEvent::Ack { cmd_id: id };
        let command_tag = tag(&cmd);
        let scripted_start = script.answers(command_tag, |event| {
            matches!(event, EngineEvent::SessionStarted { .. })
        });
        let scripted_stop = script.answers(command_tag, |event| {
            matches!(event, EngineEvent::SessionStopped { .. })
        });
        match cmd {
            EngineCommand::Ping => {
                if b.answer_ping {
                    out.emit(EngineEvent::Pong).await;
                }
            }
            // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
            EngineCommand::Shutdown => {
                out.emit(ack).await;
                return;
            }
            // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-return-engine
            _ if b.reject => {
                out.emit(EngineEvent::Error {
                    cmd_id: Some(id),
                    code: EngineErrorCode::BadCommand,
                    message: "scripted rejection".into(),
                })
                .await;
            }
            // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-session
            EngineCommand::StartSession(ref start)
                if b.answer_capture_sessions && !scripted_start =>
            {
                let started = EngineEvent::SessionStarted {
                    call_id: start.call_id.clone(),
                    mic_device: "Scripted Microphone".into(),
                    output_device: "Scripted Speakers".into(),
                };
                if b.start_session_delay_ms > 0 {
                    let at =
                        Instant::now() + std::time::Duration::from_millis(b.start_session_delay_ms);
                    due.push_back((at, ack));
                    due.push_back((at, started));
                } else {
                    out.emit(ack).await;
                    out.emit(started).await;
                }
                schedule(&mut steps, &script, &cmd, container.as_deref());
            }
            // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-session
            // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-stop
            EngineCommand::Stop { ref call_id } if b.answer_capture_sessions && !scripted_stop => {
                out.emit(ack).await;
                let session =
                    engine
                        .commands()
                        .into_iter()
                        .rev()
                        .find_map(|command| match command {
                            EngineCommand::StartSession(start) if &start.call_id == call_id => {
                                Some((start.session_dir, start.store_audio))
                            }
                            _ => None,
                        });
                let (session_dir, store_audio) =
                    session.unwrap_or_else(|| (format!("audio/{call_id}"), false));
                let result = container
                    .as_deref()
                    .ok_or_else(|| "no data folder".to_string())
                    .and_then(|root| {
                        answer_stop(root, &session_dir, call_id, store_audio)
                            .map_err(|code| format!("scripted stop failed: {code:?}"))
                    });
                match result {
                    Ok(event) => out.emit(event).await,
                    Err(message) => {
                        out.emit(EngineEvent::Error {
                            cmd_id: Some(id),
                            code: EngineErrorCode::Internal,
                            message,
                        })
                        .await;
                    }
                }
                schedule(&mut steps, &script, &cmd, container.as_deref());
            }
            // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-answer-stop
            EngineCommand::SelfTest { .. } => {
                // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
                // A new self-test cancels the rest of the previous one, as the real engine does.
                due.clear();
                let held = std::mem::take(&mut engine.lock().hold_next_self_test);
                out.emit(ack).await;
                if held {
                    continue;
                }
                schedule(&mut steps, &script, &cmd, container.as_deref());
                let failure = b.self_test_failure.or(match engine.lock().system_audio {
                    PermissionState::Granted => None,
                    PermissionState::Denied => Some(EngineErrorCode::ZeroBuffers),
                    // A channel that delivers nothing, as the engine reports it.
                    _ => Some(EngineErrorCode::DeviceUnavailable),
                });
                let mut events = Vec::new();
                let channels = [AudioChannel::Mic, AudioChannel::Sys];
                for channel in &channels[..if failure.is_none() { 2 } else { 1 }] {
                    events.push(EngineEvent::SelfTestStream { channel: *channel });
                    if let Some(text) = &b.self_test_line {
                        events.push(EngineEvent::SelfTestLine {
                            channel: *channel,
                            text: text.clone(),
                        });
                    }
                }
                events.push(EngineEvent::SelfTestResult {
                    passed: failure.is_none(),
                    failure,
                    own_sounds_leak: false,
                });
                if b.self_test_pace_ms == 0 {
                    for event in events {
                        out.emit(event).await;
                    }
                } else {
                    let step = std::time::Duration::from_millis(b.self_test_pace_ms);
                    let now = Instant::now();
                    let mut timed: Vec<_> = events
                        .into_iter()
                        .enumerate()
                        .map(|(i, e)| (step * (i as u32 + 1), e))
                        .collect();
                    // Level meters move while the test runs, at most every 100 ms like the engine's.
                    let end = timed.last().map_or(step, |(t, _)| *t);
                    let sys_db = if failure.is_none() { -30.0 } else { -120.0 };
                    let mut t = LEVELS_EVERY;
                    while t < end {
                        timed.push((
                            t,
                            EngineEvent::Levels {
                                call_id: None,
                                mic_db: -30.0,
                                sys_db,
                            },
                        ));
                        t += LEVELS_EVERY;
                    }
                    timed.sort_by_key(|(t, _)| *t); // stable: a stream comes before a level at its instant
                    due.extend(timed.into_iter().map(|(t, e)| (now + t, e)));
                }
                // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
            }
            EngineCommand::OfflinePass { .. }
            | EngineCommand::SpeakerEmbedding { .. }
            | EngineCommand::EmbedTexts { .. }
                if !script.names(tag(&cmd)) =>
            {
                let Some(root) = container else {
                    out.emit(EngineEvent::Error {
                        cmd_id: Some(id),
                        code: EngineErrorCode::BadCommand,
                        message: "no data folder".into(),
                    })
                    .await;
                    continue;
                };
                out.emit(ack).await;
                for event in answer_offline(&root, cmd) {
                    out.emit(event).await;
                }
            }
            _ => {
                out.emit(ack).await;
                // @cpt-begin:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
                schedule(&mut steps, &script, &cmd, container.as_deref());
                // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-start-section
            }
        }
        // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-ack-command
    }
    // @cpt-end:cpt-noter-algo-core-harness-scripted-engine:p1:inst-for-commands
}

fn answer_stop(
    root: &Path,
    session_dir: &str,
    call_id: &noter_protocol::CallId,
    store_audio: bool,
) -> Result<EngineEvent, EngineErrorCode> {
    if store_audio {
        write_file(
            root,
            &format!("{session_dir}/mic.m4a"),
            b"scripted microphone recording",
        )
        .map_err(|_| EngineErrorCode::Internal)?;
        write_file(
            root,
            &format!("{session_dir}/sys.m4a"),
            b"scripted system recording",
        )
        .map_err(|_| EngineErrorCode::Internal)?;
    }
    let timeline_path = format!("{session_dir}/timeline.json");
    let timeline = serde_json::to_vec(&serde_json::json!({
        "call_id": call_id,
        "duration_ms": 1,
        "gaps": [],
        "parts": 1
    }))
    .map_err(|_| EngineErrorCode::Internal)?;
    write_file(root, &timeline_path, &timeline).map_err(|_| EngineErrorCode::Internal)?;
    Ok(EngineEvent::SessionStopped {
        call_id: call_id.clone(),
        timeline_path,
        mic_path: store_audio.then(|| format!("{session_dir}/mic.m4a")),
        sys_path: store_audio.then(|| format!("{session_dir}/sys.m4a")),
    })
}
