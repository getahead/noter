//! FEATURE cpt-noter-feature-core-native-surfaces (core side): the call window's state and
//! placement, hide for presenting, the tray model, announcements, navigation and external opens,
//! over a native layer that records what the core asked of it.

#[path = "common/events.rs"]
mod common_events;
#[path = "common/test_support.rs"]
mod test_support;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use test_support::FixedClock;

use common_events::Events;
use noter_core::{
    Clock, Core, CoreDeps, EnvironmentReading, Placement, Surfaces, TrayAction, TrayGlyph,
    TrayModel,
};
use noter_protocol::ipc::{event_names, Caller, CommandCtx, CoreApi, NativeSurface};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

/// What the core asked of the native layer, in order.
#[derive(Default)]
struct Rec {
    calls: Mutex<Vec<String>>,
    tray: Mutex<Option<TrayModel>>,
    during_hide: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Rec {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
    fn note(&self, s: impl Into<String>) {
        self.calls.lock().unwrap().push(s.into());
    }
}

impl Surfaces for Rec {
    fn show_record_prompt(&self, _: &Placement) {}
    fn close_record_prompt(&self) {}
    fn show_call_window(&self, _placement: &Placement) {
        self.note("show_call_window");
    }
    fn make_call_window_key(&self) {
        self.note("make_call_window_key");
    }
    fn place_call_window(&self, _placement: &Placement, collapsed: bool) {
        self.note(format!("place_call_window collapsed={collapsed}"));
    }
    fn hide_call_window(&self) {
        self.note("hide_call_window");
    }
    fn hide_all(&self) {
        self.note("hide_all");
        if let Some(probe) = self.during_hide.lock().unwrap().clone() {
            probe();
        }
    }
    fn restore_all(&self) {
        self.note("restore_all");
    }
    fn set_tray(&self, tray: &TrayModel) {
        *self.tray.lock().unwrap() = Some(tray.clone());
        self.note("set_tray");
    }
    fn announce(&self, text: &str, _politeness: Politeness) {
        self.note(format!("announce {text}"));
    }
    fn open_external(&self, _target: &ExternalTarget) {
        self.note("open_external");
    }
    fn call_surface_visible(&self) -> bool {
        false
    }
    fn post_notification(&self, _: &noter_core::Notification) {}
    fn show_window(&self, window: WindowLabel) {
        self.note(format!("show_window {}", window.as_str()));
    }
    fn hide_window(&self, window: WindowLabel) {
        self.note(format!("hide_window {}", window.as_str()));
    }
    fn fit_record_prompt(&self, width: u32, height: u32) {
        self.note(format!("fit_record_prompt {width}x{height}"));
    }
    fn set_fix_term_enabled(&self, enabled: bool) {
        self.note(format!("set_fix_term_enabled {enabled}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn presenting_does_not_hold_window_lock_while_hiding_native_surfaces() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, rec) = open(dir.path());
    let core = Arc::new(core);
    displays(&core, vec![display("d_main", true)]);
    let call = window(WindowLabel::CallScreen);
    core.window_show_call(&call, NoArgs {}).await.unwrap();

    let runtime = tokio::runtime::Handle::current();
    let core_for_probe = core.clone();
    let completed_before_hide_returned = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completed = completed_before_hide_returned.clone();
    *rec.during_hide.lock().unwrap() = Some(Arc::new(move || {
        let (tx, rx) = std::sync::mpsc::channel();
        let core = core_for_probe.clone();
        runtime.spawn(async move {
            let _ = core
                .window_call_state(&window(WindowLabel::CallScreen), NoArgs {})
                .await;
            let _ = tx.send(());
        });
        completed.store(
            rx.recv_timeout(Duration::from_secs(2)).is_ok(),
            std::sync::atomic::Ordering::SeqCst,
        );
    }));

    core.app_set_hidden_for_presenting(&call, HiddenArgs { hidden: true })
        .await
        .unwrap();
    assert!(
        completed_before_hide_returned.load(std::sync::atomic::Ordering::SeqCst),
        "native hiding can rendezvous with main-thread focus handling, so the window lock must be free"
    );
}

fn open(dir: &Path) -> (Core, Arc<Events>, Arc<Rec>) {
    let events = Arc::new(Events::default());
    let rec = Arc::new(Rec::default());
    let deps = CoreDeps {
        surfaces: rec.clone(),
        ..CoreDeps::new(Arc::new(FixedClock::at(1_792_137_600_000)), events.clone())
    };
    (Core::open(dir, deps).expect("core opens"), events, rec)
}

fn window(label: WindowLabel) -> CommandCtx {
    CommandCtx {
        caller: Caller::Window { label },
    }
}

fn display(id: &str, main: bool) -> DisplayInfo {
    DisplayInfo {
        id: DisplayId::new(id),
        name: id.into(),
        is_main: main,
        holds_call_app: false,
        width_pt: 1440,
        height_pt: 900,
    }
}

fn displays(core: &Core, list: Vec<DisplayInfo>) {
    core.environment_changed(EnvironmentReading {
        displays: list,
        ..EnvironmentReading::default()
    });
}

async fn choose(core: &Core, id: Option<&str>) {
    let ctx = window(WindowLabel::Settings);
    let stored = core.settings_get(&ctx, NoArgs {}).await.unwrap();
    let mut call_screen = stored.call_screen;
    call_screen.display_id = id.map(DisplayId::new);
    let args = SettingsUpdateArgs {
        rev: stored.rev,
        section: SettingsSection::CallScreen(call_screen),
    };
    core.settings_update(&ctx, args).await.unwrap();
}

fn item(t: &TrayModel, a: TrayAction) -> Option<bool> {
    t.item(a).map(|i| i.enabled)
}

#[tokio::test]
async fn the_call_window_shows_without_focus_then_takes_it_and_hides() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    displays(
        &core,
        vec![display("d_main", true), display("d_side", false)],
    );
    choose(&core, Some("d_side")).await;
    rec.take();
    events.named(event_names::WINDOW_CALL);
    let main = window(WindowLabel::Main);
    let first = core.window_show_call(&main, NoArgs {}).await.unwrap();
    assert!(first.visible && !first.key);
    assert_eq!(first.layout, CallLayout::Dedicated);
    assert_eq!(first.display_id, Some(DisplayId::new("d_side")));
    assert!(!first.chosen_display_missing);
    assert_eq!(rec.take(), ["show_call_window"]);
    let second = core.window_show_call(&main, NoArgs {}).await.unwrap();
    assert!(second.visible && second.key);
    assert_eq!(rec.take(), ["make_call_window_key"]);
    // A third request changes nothing and says nothing.
    let third = core.window_show_call(&main, NoArgs {}).await.unwrap();
    assert_eq!(third, second);
    assert!(rec.take().is_empty());
    let sent = events.named(event_names::WINDOW_CALL);
    assert_eq!(sent.len(), 2);
    assert!(sent[1]["version"].as_u64() > sent[0]["version"].as_u64());
    let hidden = core
        .window_hide_call(&window(WindowLabel::CallScreen), NoArgs {})
        .await
        .unwrap();
    assert!(!hidden.visible && !hidden.key);
    assert_eq!(rec.take(), ["hide_call_window"]);
    assert_eq!(
        core.window_call_state(&main, NoArgs {}).await.unwrap(),
        hidden
    );
}

// cpt-noter-algo-ui-call-window-layout-content (#1162, #1163): Show latency and Text size reach the
// call window, which cannot read the settings, through its own state, and nothing moves the window.
#[tokio::test]
async fn show_latency_and_text_size_reach_the_call_window_state() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    let call = window(WindowLabel::CallScreen);
    let before = core.window_call_state(&call, NoArgs {}).await.unwrap();
    assert_eq!((before.show_latency, before.text_size_pct), (false, 100));
    rec.take();
    events.named(event_names::WINDOW_CALL);
    let ctx = window(WindowLabel::Settings);
    let stored = core.settings_get(&ctx, NoArgs {}).await.unwrap();
    let mut call_screen = stored.call_screen;
    (call_screen.show_latency, call_screen.text_size_pct) = (true, 130);
    let args = SettingsUpdateArgs {
        rev: stored.rev,
        section: SettingsSection::CallScreen(call_screen),
    };
    core.settings_update(&ctx, args).await.unwrap();
    let sent = events.named(event_names::WINDOW_CALL);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (
            sent[0]["show_latency"].clone(),
            sent[0]["text_size_pct"].clone()
        ),
        (json!(true), json!(130))
    );
    assert_eq!(sent[0]["layout"], json!(before.layout));
    assert!(rec.take().is_empty(), "nothing is placed again");
    let after = core.window_call_state(&call, NoArgs {}).await.unwrap();
    assert_eq!((after.show_latency, after.text_size_pct), (true, 130));
}

// cpt-noter-seq-call-screen-name-speaker: each rename can reclaim native focus.
#[tokio::test]
async fn repeated_live_rename_reclaims_focus_without_moving_the_panel() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    let call = window(WindowLabel::CallScreen);
    core.window_show_call(&call, NoArgs {}).await.unwrap();
    let first = core.window_show_call(&call, NoArgs {}).await.unwrap();
    assert!(first.key);
    rec.take();
    events.named(event_names::WINDOW_CALL);

    core.call_window_focus_changed(false);
    let inactive = core.window_call_state(&call, NoArgs {}).await.unwrap();
    assert!(inactive.visible && !inactive.key);
    assert_eq!(events.named(event_names::WINDOW_CALL)[0]["key"], false);
    core.call_window_focus_changed(false);
    assert!(events.named(event_names::WINDOW_CALL).is_empty());
    assert!(rec.take().is_empty());

    let again = core.window_show_call(&call, NoArgs {}).await.unwrap();
    assert!(again.key);
    assert_eq!(again.layout, first.layout);
    assert_eq!(again.display_id, first.display_id);
    assert_eq!(rec.take(), ["make_call_window_key"]);
    events.named(event_names::WINDOW_CALL);
    core.call_window_focus_changed(true);
    assert!(events.named(event_names::WINDOW_CALL).is_empty());

    core.call_window_focus_changed(false);
    core.call_window_focus_changed(true);
    assert!(core.window_call_state(&call, NoArgs {}).await.unwrap().key);
    core.window_hide_call(&call, NoArgs {}).await.unwrap();
    events.named(event_names::WINDOW_CALL);
    core.call_window_focus_changed(true);
    assert!(!core.window_call_state(&call, NoArgs {}).await.unwrap().key);
    assert!(events.named(event_names::WINDOW_CALL).is_empty());
}

#[tokio::test]
async fn a_missing_call_display_falls_back_to_the_main_display_floating() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, _) = open(dir.path());
    displays(&core, vec![display("d_main", true)]);
    choose(&core, Some("d_gone")).await;
    let state = core
        .window_show_call(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap();
    assert_eq!(state.display_id, Some(DisplayId::new("d_main")));
    assert_eq!(state.layout, CallLayout::Floating);
    assert!(state.chosen_display_missing);
}

#[tokio::test]
async fn unplugging_and_docking_moves_the_open_window_between_layouts() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    displays(
        &core,
        vec![display("d_main", true), display("d_side", false)],
    );
    choose(&core, Some("d_side")).await;
    core.window_show_call(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap();
    events.named(event_names::WINDOW_CALL);
    rec.take();
    displays(&core, vec![display("d_main", true)]);
    let state = core
        .window_call_state(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap();
    assert_eq!(state.layout, CallLayout::Floating);
    assert!(state.chosen_display_missing && state.visible);
    assert_eq!(events.named(event_names::WINDOW_CALL).len(), 1);
    assert_eq!(rec.take(), ["place_call_window collapsed=false"]);
    displays(
        &core,
        vec![display("d_main", true), display("d_side", false)],
    );
    let back = core
        .window_call_state(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap();
    assert_eq!(back.layout, CallLayout::Dedicated);
    assert!(!back.chosen_display_missing);
    assert_eq!(back.display_id, Some(DisplayId::new("d_side")));
}

#[tokio::test]
async fn collapse_needs_the_floating_layout_and_the_layout_is_a_setting() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    displays(
        &core,
        vec![display("d_main", true), display("d_side", false)],
    );
    choose(&core, Some("d_side")).await;
    let call = window(WindowLabel::CallScreen);
    core.window_show_call(&call, NoArgs {}).await.unwrap();
    events.named(event_names::WINDOW_CALL);
    // Dedicated: collapse is returned unchanged, and the state still goes out whole so the
    // window that asked sees its answer as an event.
    let same = core
        .window_set_collapsed(&call, CollapseArgs { collapsed: true })
        .await
        .unwrap();
    assert!(!same.collapsed);
    assert_eq!(events.named(event_names::WINDOW_CALL).len(), 1);
    let floating = core
        .window_set_call_layout(
            &call,
            CallLayoutArgs {
                preference: CallLayoutPreference::Floating,
            },
        )
        .await
        .unwrap();
    assert_eq!(floating.layout, CallLayout::Floating);
    assert!(floating.show_share_warning);
    // Got It (D-18): the warning stays off, also after the window is shown again.
    let seen = core
        .window_share_warning_seen(&call, NoArgs {})
        .await
        .unwrap();
    assert!(!seen.show_share_warning);
    core.window_hide_call(&call, NoArgs {}).await.unwrap();
    let again = core.window_show_call(&call, NoArgs {}).await.unwrap();
    assert!(!again.show_share_warning);
    let stored = core.settings_get(&call, NoArgs {}).await.unwrap();
    assert_eq!(stored.call_screen.layout, CallLayoutPreference::Floating);
    rec.take();
    let strip = core
        .window_set_collapsed(&call, CollapseArgs { collapsed: true })
        .await
        .unwrap();
    assert!(strip.collapsed && strip.visible);
    assert_eq!(rec.take(), ["place_call_window collapsed=true"]);
    let open = core
        .window_set_collapsed(&call, CollapseArgs { collapsed: false })
        .await
        .unwrap();
    assert!(!open.collapsed);
}

#[tokio::test]
async fn hiding_for_presenting_hides_everything_and_restores_what_was_visible() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    displays(&core, vec![display("d_main", true)]);
    let call = window(WindowLabel::CallScreen);
    core.window_show_call(&call, NoArgs {}).await.unwrap();
    events.named(event_names::WINDOW_CALL);
    rec.take();
    let hidden = core
        .app_set_hidden_for_presenting(&call, HiddenArgs { hidden: true })
        .await
        .unwrap();
    assert!(hidden.hidden);
    assert_eq!(events.named(event_names::APP_PRESENTING).len(), 1);
    let state = core.window_call_state(&call, NoArgs {}).await.unwrap();
    assert!(!state.visible);
    assert!(rec.take().contains(&"hide_all".to_string()));
    // Asked again: the current state, nothing sent.
    let again = core
        .app_set_hidden_for_presenting(&call, HiddenArgs { hidden: true })
        .await
        .unwrap();
    assert_eq!(again, hidden);
    assert!(events.named(event_names::APP_PRESENTING).is_empty());
    // A show request while hidden stays hidden.
    let shown = core.window_show_call(&call, NoArgs {}).await.unwrap();
    assert!(!shown.visible);
    let back = core
        .app_set_hidden_for_presenting(&call, HiddenArgs { hidden: false })
        .await
        .unwrap();
    assert!(!back.hidden && back.version > hidden.version);
    assert!(
        core.window_call_state(&call, NoArgs {})
            .await
            .unwrap()
            .visible
    );
    assert!(rec.take().contains(&"restore_all".to_string()));
}

#[tokio::test]
async fn a_surface_that_was_not_visible_stays_hidden_after_presenting() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, _) = open(dir.path());
    let main = window(WindowLabel::Main);
    core.app_set_hidden_for_presenting(&main, HiddenArgs { hidden: true })
        .await
        .unwrap();
    core.app_set_hidden_for_presenting(&main, HiddenArgs { hidden: false })
        .await
        .unwrap();
    assert!(
        !core
            .window_call_state(&main, NoArgs {})
            .await
            .unwrap()
            .visible
    );
}

#[tokio::test]
async fn the_tray_follows_capture_privacy_and_presenting() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, rec) = open(dir.path());
    let idle = rec.tray.lock().unwrap().clone().expect("a tray at start");
    assert_eq!(idle.glyph, TrayGlyph::Idle);
    assert_eq!(idle.lines(), ["Noter — Not recording"]);
    assert!(item(&idle, TrayAction::StartRecording).is_some());
    assert_eq!(item(&idle, TrayAction::StopRecording), None);
    assert_eq!(item(&idle, TrayAction::MarkMoment), None);

    let mut live = core
        .app_snapshot(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap()
        .capture;
    live.phase = CapturePhase::Recording;
    live.call_id = Some(CallId::new("call_x"));
    live.title = Some("Planning".into());
    // The clock is recorded time, pauses excluded, as the call window counts it.
    live.recorded_ms = DurationMs(83_000);
    noter_core::testing::seed_capture(&core, live)
        .await
        .unwrap();
    let recording = rec.tray.lock().unwrap().clone().unwrap();
    assert_eq!(recording.glyph, TrayGlyph::Recording);
    assert_eq!(recording.lines()[0], "Recording · Planning · 01:23");
    assert_eq!(recording.lines()[1], "Cloud, redacted");
    assert_eq!(item(&recording, TrayAction::StartRecording), None);
    assert_eq!(item(&recording, TrayAction::StopRecording), Some(true));
    assert_eq!(item(&recording, TrayAction::MarkMoment), Some(true));
    assert_eq!(item(&recording, TrayAction::Pause), Some(true));

    core.app_set_hidden_for_presenting(&window(WindowLabel::Main), HiddenArgs { hidden: true })
        .await
        .unwrap();
    let hidden = rec.tray.lock().unwrap().clone().unwrap();
    assert_eq!(item(&hidden, TrayAction::ShowAfterPresenting), Some(true));
    assert_eq!(item(&hidden, TrayAction::HideForPresenting), None);
}

#[tokio::test]
async fn the_record_prompt_fits_its_content_within_the_designed_width() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _events, rec) = open(dir.path());
    rec.take();
    let prompt = window(WindowLabel::RecordPrompt);
    let fit = |width, height| FitArgs { width, height };
    let empty = core.window_fit(&prompt, fit(0, 120)).await.unwrap_err();
    assert_eq!(empty.code, ErrorCode::InvalidInput);
    core.window_fit(&prompt, fit(372, 127)).await.unwrap();
    core.window_fit(&prompt, fit(300, 2000)).await.unwrap();
    core.window_fit(&prompt, fit(900, 140)).await.unwrap();
    assert_eq!(
        rec.take(),
        [
            "fit_record_prompt 372x127",
            "fit_record_prompt 360x480",
            "fit_record_prompt 440x140"
        ]
    );
}

#[tokio::test]
async fn without_a_native_layer_the_fit_is_accepted_and_shows_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let deps = CoreDeps::new(
        Arc::new(FixedClock::at(1_792_137_600_000)),
        Arc::new(Events::default()),
    );
    let core = Core::open(dir.path(), deps).expect("core opens");
    let prompt = window(WindowLabel::RecordPrompt);
    let fit = FitArgs {
        width: 372,
        height: 127,
    };
    core.window_fit(&prompt, fit).await.unwrap();
}

#[tokio::test]
async fn the_fix_term_menu_item_follows_the_selection_the_window_reports() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _events, rec) = open(dir.path());
    rec.take();
    for enabled in [true, false] {
        core.window_set_fix_term_enabled(
            &window(WindowLabel::Main),
            FixTermEnabledArgs { enabled },
        )
        .await
        .unwrap();
        assert_eq!(rec.take(), [format!("set_fix_term_enabled {enabled}")]);
    }
}

#[tokio::test]
async fn announce_navigate_and_external_opens_are_checked_before_the_native_layer() {
    let dir = tempfile::tempdir().unwrap();
    let (core, events, rec) = open(dir.path());
    rec.take();
    let main = window(WindowLabel::Main);
    let screen = window(WindowLabel::CallScreen);
    let announce = |text: &str| AnnounceArgs {
        text: text.into(),
        politeness: Politeness::Polite,
    };
    let blank = core
        .window_announce(&screen, announce(" "))
        .await
        .unwrap_err();
    assert_eq!(blank.code, ErrorCode::InvalidInput);
    core.window_announce(&screen, announce("Recording started"))
        .await
        .unwrap();
    assert_eq!(rec.take(), ["announce Recording started"]);

    let target = NavTarget::Settings {
        pane: SettingsPane::Privacy,
        call_id: None,
        unmapped_key: None,
        source_id: None,
    };
    core.window_navigate(
        &main,
        NavigateArgs {
            target: Some(target),
        },
    )
    .await
    .unwrap();
    assert_eq!(rec.take(), ["show_window settings"]);
    let nav = events.named(event_names::NAV_REQUEST);
    assert_eq!(nav.len(), 1);
    assert_eq!(nav[0]["type"], "settings");
    core.window_navigate(&main, NavigateArgs { target: None })
        .await
        .unwrap();
    assert_eq!(rec.take(), ["show_window main"]);
    assert!(events.named(event_names::NAV_REQUEST).is_empty());

    let url = |u: &str| ExternalTarget::Url { url: u.into() };
    let reveal = |p: &str| ExternalTarget::RevealInFinder { path: p.into() };
    for bad in [
        url("file:///etc/passwd"),
        url("http://example.com"),
        reveal("relative/path"),
        reveal("/tmp/../etc"),
    ] {
        let err = core
            .open_external(&main, OpenExternalArgs { target: bad })
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidInput);
    }
    assert!(rec.take().is_empty());
    for good in [
        url("https://example.com/docs"),
        ExternalTarget::SystemSettings {
            permission: PermissionKind::Microphone,
        },
        reveal(&dir.path().to_string_lossy()),
    ] {
        core.open_external(&main, OpenExternalArgs { target: good })
            .await
            .unwrap();
    }
    assert_eq!(rec.take().len(), 3);
}

#[tokio::test]
async fn a_native_caller_may_show_the_call_window_and_hide_for_presenting() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, rec) = open(dir.path());
    let menu = CommandCtx {
        caller: Caller::Native {
            surface: NativeSurface::MenuBar,
        },
    };
    assert!(
        core.window_show_call(&menu, NoArgs {})
            .await
            .unwrap()
            .visible
    );
    rec.take();
    let already_open = core.window_show_call(&menu, NoArgs {}).await.unwrap();
    assert!(
        !already_open.key,
        "the menu bar does not activate an already-open call panel"
    );
    assert!(
        rec.take().is_empty(),
        "the menu bar leaves the call panel non-key"
    );
    let hidden = core
        .app_set_hidden_for_presenting(&menu, HiddenArgs { hidden: true })
        .await
        .unwrap();
    assert!(hidden.hidden);
}

#[tokio::test]
async fn microphone_off_is_announced_once_when_no_surface_is_visible() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, rec) = open(dir.path());
    let call_id = CallId::new("call_x");
    let mut live = core
        .app_snapshot(&window(WindowLabel::Main), NoArgs {})
        .await
        .unwrap()
        .capture;
    live.phase = CapturePhase::Recording;
    live.call_id = Some(call_id.clone());
    noter_core::testing::seed_capture(&core, live)
        .await
        .unwrap();
    rec.take();
    core.set_degraded(vec![DegradedState::MicrophoneOff { call_id }]);
    core.refresh_tray();
    core.refresh_tray();
    let tray = rec.tray.lock().unwrap().clone().unwrap();
    assert!(tray.lines().contains(&"Microphone off"));
    let said: Vec<String> = rec
        .take()
        .into_iter()
        .filter(|c| c.starts_with("announce"))
        .collect();
    assert_eq!(said, ["announce Microphone off"]);
}

#[tokio::test]
async fn tray_next_event_uses_only_permitted_upcoming_calendar_data() {
    use noter_core::{BoxFuture, CalendarEvent, NativeServices};
    struct Calendar {
        access: PermissionState,
        failed: bool,
    }
    impl NativeServices for Calendar {
        fn permission(&self, _: PermissionKind) -> PermissionState {
            self.access
        }
        fn request_permission(&self, _: PermissionKind) -> BoxFuture<'_, PermissionState> {
            panic!("building a menu must never request permission")
        }
        fn environment(&self) -> EnvironmentReading {
            EnvironmentReading::default()
        }
        fn set_login_item(&self, _: bool) -> Result<(), CoreError> {
            Ok(())
        }
        // A Mac three hours ahead of UTC: the line shows its local time.
        fn utc_offset_minutes(&self, _: TimestampMs) -> i32 {
            180
        }
        fn calendar_events(
            &self,
            _: TimestampMs,
            _: TimestampMs,
        ) -> Result<Vec<CalendarEvent>, CoreError> {
            assert_eq!(self.access, PermissionState::Granted);
            if self.failed {
                return Err(CoreError::new(
                    ErrorCode::CalendarUnavailable,
                    "read failed",
                ));
            }
            let now = FixedClock::at(1_792_137_600_000).now().0;
            Ok([(2, "Later"), (-1, "Past"), (1, "Next meeting")]
                .into_iter()
                .map(|(hours, title)| CalendarEvent {
                    event: CalendarEventRef {
                        id: CalendarEventId(title.into()),
                        title: title.into(),
                        starts_at: TimestampMs(now + hours * 3_600_000),
                        ends_at: TimestampMs(now + (hours + 1) * 3_600_000),
                    },
                    platform: None,
                    attendees: vec![],
                })
                .collect())
        }
    }
    for (access, failed, expected) in [
        (
            PermissionState::Granted,
            false,
            Some("Next: Next meeting 12:00"),
        ),
        (PermissionState::Granted, true, None),
        (PermissionState::Denied, false, None),
        (PermissionState::NotAsked, false, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let rec = Arc::new(Rec::default());
        let deps = CoreDeps {
            surfaces: rec.clone(),
            native: Arc::new(Calendar { access, failed }),
            ..CoreDeps::new(
                Arc::new(FixedClock::at(1_792_137_600_000)),
                Arc::new(Events::default()),
            )
        };
        let core = Core::open(dir.path(), deps).unwrap();
        core.refresh_tray();
        let model = rec.tray.lock().unwrap();
        let next = model
            .as_ref()
            .unwrap()
            .lines()
            .into_iter()
            .find(|line| line.starts_with("Next:"));
        assert_eq!(next, expected);
    }
}

// cpt-noter-seq-first-run-complete-setup, #1056: Finish in setup asks for Today; the main window shows it and the setup window closes.
#[tokio::test]
async fn the_setup_window_closes_when_it_hands_over_to_the_main_window() {
    let dir = tempfile::tempdir().unwrap();
    let (core, _, rec) = open(dir.path());
    rec.take();
    let today = || NavigateArgs {
        target: Some(NavTarget::Today),
    };
    core.window_navigate(&window(WindowLabel::FirstRun), today())
        .await
        .unwrap();
    assert_eq!(rec.take(), ["show_window main", "hide_window first-run"]);
    core.window_navigate(&window(WindowLabel::Main), today())
        .await
        .unwrap();
    assert_eq!(
        rec.take(),
        ["show_window main"],
        "other windows are left alone"
    );
}
