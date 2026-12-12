//! First run, models, permissions and the audio self-test.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::*;
use crate::model::{PermissionRow, StreamEndReason};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SetupStep {
    Welcome,
    Models,
    Permissions,
    CallDisplay,
    AudioStorage,
    Assistants,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Todo,
    Done,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct StepRow {
    pub step: SetupStep,
    pub state: StepState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BundleState {
    Pending,
    Downloading,
    Paused,
    Verifying,
    Ready,
    ChecksumFailed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ModelBundle {
    pub name: String,
    pub size_mb: u32,
    pub done_mb: u32,
    pub state: BundleState,
    /// Needed for the self-test and capture.
    pub required_for_capture: bool,
    /// Included in this download selection; omission in older snapshots means selected.
    #[serde(default = "selected_by_default")]
    pub selected: bool,
}

fn selected_by_default() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct ModelsStatus {
    pub bundles: Vec<ModelBundle>,
    pub total_mb: u32,
    pub done_mb: u32,
    pub error: Option<crate::error::ErrorCode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SelfTestState {
    NotRun,
    Running,
    Passed { at: TimestampMs },
    Failed { reason: SelfTestFailure },
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SelfTestFailure {
    OneStreamSilent {
        channel: AudioChannel,
    },
    /// System audio buffers are exact digital zeros. The System Audio Recording permission cannot be
    /// queried: silence is inconclusive and never establishes denial. The self-test requires
    /// non-zero buffers from another application.
    ZeroBuffers,
    OwnSoundsLeak,
    TimedOut,
    PermissionMissing {
        kind: PermissionKind,
    },
    /// The live speech model is not downloaded.
    ModelMissing,
    /// Neither the microphone nor system audio delivered a single buffer: macOS gave Noter no
    /// sound at all. After an update this is most often a stale permission grant (the ad-hoc
    /// signed build changed), which turning Noter off and on again in System Settings renews
    /// (#1211).
    NoAudio,
}

/// `setup_status` and event `setup:changed`. Setup state never gates a manual start (O1):
/// start controls always read **Record**; **Finish Setup…** is only a Today and menu-bar
/// link to the first-run window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, JsonSchema)]
pub struct SetupStatus {
    pub version: StateVersion,
    pub complete: bool,
    pub steps: Vec<StepRow>,
    pub models: ModelsStatus,
    pub permissions: Vec<PermissionRow>,
    pub self_test: SelfTestState,
    pub call_display: Option<DisplayId>,
    /// Automatic call detection: on when General › **Offer to record when a call starts** is on
    /// and the self-test passed. An unfinished self-test only keeps detection off.
    pub detection_enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DownloadAction {
    Select,
    Start,
    Pause,
    Resume,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct ModelsDownloadArgs {
    pub action: DownloadAction,
    /// Replace the stored selection; omitted keeps it. Capture-required bundles stay selected.
    #[serde(default)]
    pub bundles: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct PermissionArgs {
    pub kind: PermissionKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct CallDisplayArgs {
    #[serde(default)]
    pub display_id: Option<DisplayId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct StepArgs {
    pub step: SetupStep,
    pub state: StepState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct AudioStorageArgs {
    pub never_store_audio: bool,
    pub retention: crate::model::AudioRetention,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct SelfTestArgs {
    /// Play the short clip; any sound already playing in another app also counts.
    pub play_clip: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct SelfTestMsg {
    pub seq: Seq,
    pub event: SelfTestEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SelfTestEvent {
    Levels {
        mic_db: f32,
        sys_db: f32,
    },
    /// A live transcript line proving the pipeline end to end.
    Line {
        channel: AudioChannel,
        text: String,
    },
    StreamArrived {
        channel: AudioChannel,
    },
    /// macOS is showing its permission prompt for `kind`; the test window starts once it is
    /// answered, so the time spent on the prompt never counts against it (#1211).
    AwaitingPermission {
        kind: PermissionKind,
    },
    Passed,
    Failed {
        reason: SelfTestFailure,
    },
    Ended {
        reason: StreamEndReason,
    },
}
