//! Transcript, speakers, levels and playback.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::{MarkView, OutputRoute};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SegmentState {
    /// Grey text; replaced in place until confirmed.
    Hypothesis,
    /// Full colour; never moves or changes once shown, except by a correction or the archive pass.
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptPass {
    Live,
    /// Offline Large v3 pass; replaces the live transcript as the archive copy.
    Archive,
}

/// How a speaker is labelled on screen (DESIGN 3.1 › Speaker label).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SpeakerLabel {
    You,
    Person {
        person: PersonChip,
    },
    /// "Speaker 2".
    Unnamed {
        n: u16,
    },
    /// Another voice on the user's microphone.
    GuestYourSide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpeakerRef {
    pub speaker_id: SpeakerId,
    pub label: SpeakerLabel,
}

/// A term the hallucination/term filter corrected; the original shows in the help tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
pub struct TermCorrection {
    pub range: TextRange,
    pub original: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SegmentView {
    pub id: SegmentId,
    pub call_id: CallId,
    pub channel: AudioChannel,
    pub speaker: SpeakerRef,
    /// Both candidate speakers on a crosstalk row; empty otherwise.
    pub crosstalk_with: Vec<SpeakerRef>,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    pub text: String,
    pub lang: Lang,
    /// Language-ID probability; below 0.7 the speaker prior decided.
    pub lang_p: f32,
    /// 0..1, from the average log-probability; under 0.7 the row reads low confidence.
    pub confidence: f32,
    pub state: SegmentState,
    pub pass: TranscriptPass,
    pub corrections: Vec<TermCorrection>,
    /// Identifies one view of this segment released to an external client.
    #[serde(default)]
    #[specta(optional)]
    // @cpt-dod:cpt-noter-dod-core-external-mcp-contract-transcript:p1
    pub release_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpeakerView {
    pub id: SpeakerId,
    pub call_id: CallId,
    pub label: SpeakerLabel,
    pub channel: AudioChannel,
    pub segment_count: u32,
    /// Present only when behaviour metrics are on (D47).
    pub talk_ms: Option<DurationMs>,
    /// A short span to replay when naming the speaker.
    pub sample: Option<TimeSpan>,
    /// The core's suggestion from an opted-in voice profile or the calendar.
    pub suggestion: Option<PersonChip>,
    pub named_by: Option<NamedBy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NamedBy {
    You,
    VoiceProfile,
    Calendar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GapReason {
    Paused,
    /// The audio device changed mid-call.
    DeviceChanged,
    SystemAudioSilent,
    /// The engine crashed and the supervisor restarted it in capture-first mode (expected ≤ 2 s).
    EngineRestart,
    /// No audio buffers arrived for a while although capture was running.
    Stalled,
    /// Noter quit or crashed during the recording and **Resume Recording** continued the call.
    Interrupted,
    /// Continue Recording appended to the same call after a stop.
    Continued,
}

/// A gap in the recording. A dropout (the "99 % of calls without dropouts" metric) is a gap
/// with reason `interrupted`, `engine_restart`, `device_changed` or `stalled` longer than 2 s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct GapView {
    pub call_id: CallId,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    pub reason: GapReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveStatus {
    /// Live call, or nothing scheduled yet.
    NotStarted,
    Pending,
    Running,
    Done,
    /// "Archive transcript pending": retried in the nightly window.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ArchiveRerunArgs {
    pub call_id: CallId,
    pub expected_rev: crate::Rev,
}

/// `transcript_subscribe` result: everything up to `last_seq`. The Channel then
/// delivers strictly after `last_seq` (snapshot, then stream; DESIGN 3.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct TranscriptSnapshot {
    /// `null` on a snapshot-only read or when the call is not live.
    pub subscription_id: Option<SubscriptionId>,
    pub call_id: CallId,
    pub live: bool,
    pub pass: TranscriptPass,
    pub archive: ArchiveStatus,
    pub segments: Vec<SegmentView>,
    /// Current hypothesis per channel (at most two).
    pub hypotheses: Vec<SegmentView>,
    pub marks: Vec<MarkView>,
    pub gaps: Vec<GapView>,
    pub speakers: Vec<SpeakerView>,
    pub last_seq: Seq,
    pub audio_available: bool,
    /// The newest lag of a hypothesis and of a confirmed line while the call is live (the call
    /// screen's latency line); `null` before the first one and for a call that is not live.
    #[serde(default)]
    #[specta(optional)]
    pub hypothesis_lag: Option<Lag>,
    #[serde(default)]
    #[specta(optional)]
    pub confirmed_lag: Option<Lag>,
    /// Measured word starts for stored segments, indexed by the UTF-16 offset into the line.
    #[serde(default)]
    #[specta(optional)]
    pub split_times:
        std::collections::BTreeMap<SegmentId, std::collections::BTreeMap<u32, OffsetMs>>,
}

/// How far a live line trails the speech it shows: call time when the core took the line from
/// the engine (confirmed: when it published it) minus the line's end, against the PRD budget
/// (PRD › Success metrics: hypothesis ≤ 2 s, confirmed ≤ 4 s, provisional). Over budget when
/// `ms > budget_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
pub struct Lag {
    pub ms: u32,
    pub budget_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TranscriptSubscribeArgs {
    pub call_id: CallId,
}

/// One Channel message of the transcript stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TranscriptMsg {
    pub seq: Seq,
    pub event: TranscriptEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TranscriptEvent {
    /// Replace the current hypothesis of `segment.channel`.
    Hypothesis {
        segment: SegmentView,
        /// `null` when the core cannot place the line in call time (no running session).
        #[serde(default)]
        #[specta(optional)]
        lag: Option<Lag>,
    },
    /// Append; removes the hypothesis it confirms.
    Confirmed {
        segment: SegmentView,
        #[serde(default)]
        #[specta(optional)]
        lag: Option<Lag>,
    },
    /// A correction changed confirmed rows (term fix, rename): replace by id.
    SegmentsUpdated {
        segments: Vec<SegmentView>,
    },
    /// Speaker labels changed (rename, or the archive pass relabelled them: "Transcript upgraded").
    SpeakersUpdated {
        speakers: Vec<SpeakerView>,
        relabelled_by_archive: bool,
    },
    Gap {
        gap: GapView,
    },
    Mark {
        mark: MarkView,
    },
    /// The stream ended; the snapshot stays valid.
    Ended {
        reason: StreamEndReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StreamEndReason {
    /// Capture stopped normally.
    CallStopped,
    Discarded,
    /// The UI called `stream_unsubscribe`.
    Unsubscribed,
    /// The core dropped the subscriber at 2 000 unacknowledged messages, or the webview
    /// reloaded or closed; resubscribe.
    Lagged,
    /// The core is shutting down.
    Shutdown,
}

/// Levels Channel: at most one message per 100 ms.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
pub struct LevelsMsg {
    pub seq: Seq,
    pub at_ms: OffsetMs,
    /// dBFS, -90..0.
    pub mic_db: f32,
    pub sys_db: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct SubscribeLevelsArgs {
    /// `null` for the self-test or the Today self-test sheet (no call yet).
    #[serde(default)]
    pub call_id: Option<CallId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct SubscriptionHandle {
    pub subscription_id: SubscriptionId,
    /// The Channel starts strictly after this stream sequence, including on resubscribe.
    pub last_seq: Seq,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct UnsubscribeArgs {
    pub subscription_id: SubscriptionId,
}

/// `stream_ack`: the UI has handled every message of the subscription up to `seq`.
/// Sent every 100 messages or after 1 s; at 2 000 unacknowledged messages the core ends
/// the subscription with `ended { reason: lagged }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct StreamAckArgs {
    pub subscription_id: SubscriptionId,
    pub seq: Seq,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RenameScope {
    WholeCall,
    OneSegment { segment_id: SegmentId },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct RenameSpeakerArgs {
    pub call_id: CallId,
    pub speaker_id: SpeakerId,
    pub person: PersonRef,
    pub scope: RenameScope,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpeakerMutation {
    pub speakers: Vec<SpeakerView>,
    pub change_id: ChangeId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SplitSegmentArgs {
    pub call_id: CallId,
    pub segment_id: SegmentId,
    /// UTF-16 offset of a word start in the stored line, or in the released view for external callers.
    pub at: u32,
    pub speaker: SplitSpeaker,
    /// The text being previewed, to reject edits made while the popover is open.
    #[serde(default)]
    #[specta(optional)]
    pub expected_text: Option<String>,
    /// Identifies the released text used for an external split.
    #[serde(default)]
    #[specta(optional)]
    pub release_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SplitSpeaker {
    Existing { speaker_id: SpeakerId },
    Person { person: PersonRef },
    New,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SplitSegmentResult {
    pub segments: [SegmentView; 2],
    pub speakers: Vec<SpeakerView>,
    pub change_id: ChangeId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct FixTermArgs {
    pub call_id: CallId,
    pub segment_id: SegmentId,
    pub range: TextRange,
    pub replacement: String,
    /// Add to the glossary so future decoding is biased (default on).
    pub add_to_glossary: bool,
    /// Identifies the released text used for an external term fix.
    #[serde(default)]
    #[specta(optional)]
    pub release_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct FixTermResult {
    pub segment: SegmentView,
    pub change_id: ChangeId,
    pub glossary_term_id: Option<GlossaryTermId>,
    /// The reconciliation job will propose applying the term to earlier calls.
    pub proposal_queued: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpeakerAssignment {
    pub speaker_id: SpeakerId,
    /// `null` = skip this speaker for now.
    #[serde(default)]
    pub person: Option<PersonRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct NameSpeakersArgs {
    pub call_id: CallId,
    pub assignments: Vec<SpeakerAssignment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpanArgs {
    pub span: TimeSpan,
}

/// Segments of a span for the evidence popover and the span preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SpanPreview {
    pub span: TimeSpan,
    pub call: CallRef,
    pub segments: Vec<SegmentView>,
    pub audio_available: bool,
    /// The archive pass changed the words at this span since the evidence was taken.
    pub upgraded_by_archive: bool,
    /// The span's words before (live pass) and after (archive pass) the upgrade, for the
    /// Show/Hide Archive Changes diff; `null` when nothing changed or the archive is pending.
    pub archive_change: Option<ArchiveChange>,
}

/// A span's text in the live pass and in the archive pass that replaced it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ArchiveChange {
    pub before: String,
    pub after: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct PlayAudioArgs {
    pub call_id: CallId,
    pub from_ms: OffsetMs,
    /// `null` plays to the end of the segment that contains `from_ms`.
    #[serde(default)]
    pub to_ms: Option<OffsetMs>,
    #[serde(default)]
    pub channel: Option<AudioChannel>,
}

/// Replay is played natively by the engine at the core's request (D6; no media in the
/// WebView). Event `playback:state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct PlaybackState {
    pub version: StateVersion,
    pub playing: bool,
    pub call_id: Option<CallId>,
    pub position_ms: OffsetMs,
    pub to_ms: Option<OffsetMs>,
    pub route: OutputRoute,
    /// Why playback last stopped; `null` while playing or before any playback.
    pub stopped_reason: Option<PlaybackStopReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStopReason {
    /// Reached `to_ms` or the end of the audio.
    Ended,
    /// `audio_stop`, or another replay replaced it.
    User,
    /// During capture the output switched to detected speakers.
    OutputSwitchedToSpeakers,
    /// A capture started while replay played.
    CaptureStarted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct DeleteAudioArgs {
    pub call_ids: Vec<CallId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct DeleteOldAudioArgs {
    pub older_than_days: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct DeleteAudioResult {
    pub calls: u32,
    pub freed_mb: u32,
}
