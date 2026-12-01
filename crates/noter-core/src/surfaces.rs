//! Native surfaces, core side (TL-2): the call window's state and placement, hide for presenting,
//! the tray (its content is `tray`'s), announcements, navigation and external opens. The core
//! decides and keeps the state; the native layer behind [`crate::Surfaces`] only draws it.

use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{event_names, CommandCtx};
use noter_protocol::model::*;
use noter_protocol::*;

use crate::settings::invalid;
use crate::tray::{tray_model, TrayInputs, TrayModel};
use crate::{lock, to_json, Core};

/// Where the call window goes: the display, the layout and whether the chosen display is gone.
/// The frame on that display is the native layer's to restore (it keeps one per display and
/// layout), clamped to the visible frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub display_id: Option<DisplayId>,
    pub layout: CallLayout,
    pub chosen_display_missing: bool,
}

const MIC_OFF: &str = "Microphone off";

/// The core's bookkeeping for the windows it asks the native layer to show.
pub(crate) struct Windows {
    call: CallWindowState,
    /// The call window was visible when presenting started.
    was_visible: bool,
    /// The share warning goes out with the first floating layout of a run.
    warned: bool,
    tray: Option<TrayModel>,
    /// The capture state's version and when the tray first saw it: the clock runs from there.
    clock: (StateVersion, i64),
    /// The calendar's next event as of the last read (read at, title, start): read at most every 3 s
    /// (a calendar changes without an event), as the tray refreshes every second.
    next: Option<(std::time::Instant, Option<(String, i64)>)>,
}

impl Default for Windows {
    fn default() -> Self {
        Self {
            call: CallWindowState {
                version: StateVersion(1),
                visible: false,
                key: false,
                // No display is known yet: the floating layout, as the placement says.
                layout: CallLayout::Floating,
                collapsed: false,
                display_id: None,
                chosen_display_missing: false,
                show_share_warning: false,
                show_latency: false,
                text_size_pct: default_text_size_pct(),
            },
            was_visible: false,
            warned: false,
            tray: None,
            clock: (StateVersion(0), 0),
            next: None,
        }
    }
}

impl crate::app::WholeState for CallWindowState {
    fn version(&mut self) -> &mut StateVersion {
        &mut self.version
    }
}

pub(crate) fn place(
    displays: &[DisplayInfo],
    chosen: &Option<DisplayId>,
    preference: CallLayoutPreference,
) -> Placement {
    // @cpt-begin:cpt-noter-algo-core-native-surfaces-placement:p1:inst-chosen-display
    if let Some(id) = chosen
        .as_ref()
        .filter(|id| displays.iter().any(|d| d.id == **id))
    {
        let layout = match preference {
            CallLayoutPreference::Floating => CallLayout::Floating,
            CallLayoutPreference::Auto => CallLayout::Dedicated,
        };
        return Placement {
            display_id: Some(id.clone()),
            layout,
            chosen_display_missing: false,
        };
    }
    // @cpt-end:cpt-noter-algo-core-native-surfaces-placement:p1:inst-chosen-display
    // @cpt-begin:cpt-noter-algo-core-native-surfaces-placement:p1:inst-fallback-display
    // The main display stands for "the display with the main window".
    let main = displays.iter().find(|d| d.is_main).or(displays.first());
    // @cpt-begin:cpt-noter-algo-core-native-surfaces-placement:p1:inst-return-placement
    Placement {
        display_id: main.map(|d| d.id.clone()),
        layout: CallLayout::Floating,
        chosen_display_missing: chosen.is_some(),
    }
    // @cpt-end:cpt-noter-algo-core-native-surfaces-placement:p1:inst-return-placement
    // @cpt-end:cpt-noter-algo-core-native-surfaces-placement:p1:inst-fallback-display
}

fn placement_of(call: &CallWindowState) -> Placement {
    Placement {
        display_id: call.display_id.clone(),
        layout: call.layout,
        chosen_display_missing: call.chosen_display_missing,
    }
}

/// The latest summary: its call, title and start as a local wall clock (ms).
struct LastSummary {
    id: CallId,
    title: String,
    local_start: i64,
}

impl Core {
    pub(crate) fn placement_for(&self, call_screen: &CallScreenSettings) -> Placement {
        let displays = self.app().environment.displays.clone();
        place(&displays, &call_screen.display_id, call_screen.layout)
    }

    pub(crate) fn call_screen_now(&self) -> CallScreenSettings {
        lock(&self.settings).call_screen.clone()
    }

    fn publish_call(&self, w: &mut Windows) -> CallWindowState {
        self.publish(event_names::WINDOW_CALL, &mut w.call)
    }

    /// Takes a placement into the call window's state.
    fn set_placement(w: &mut Windows, p: &Placement) {
        w.call.layout = p.layout;
        w.call.display_id = p.display_id.clone();
        w.call.chosen_display_missing = p.chosen_display_missing;
        if p.layout == CallLayout::Dedicated {
            w.call.collapsed = false;
        }
    }

    /// The share warning goes out the first time the floating panel is on screen (PM-49).
    fn warn_if_first_floating(w: &mut Windows) {
        w.call.show_share_warning = w.call.layout == CallLayout::Floating && !w.warned;
        w.warned |= w.call.layout == CallLayout::Floating;
    }

    /// Shows the call window without focus; a second request (`key_if_visible`) makes it key.
    // @cpt-flow:cpt-noter-flow-core-native-surfaces-call-window:p1
    // @cpt-state:cpt-noter-state-core-native-surfaces-call-window:p1
    pub(crate) fn show_call(&self, key_if_visible: bool) -> CallWindowState {
        let placement = self.placement_for(&self.call_screen_now());
        let presenting = self.app().presenting.hidden;
        let mut w = lock(&self.windows);
        if presenting {
            // Hidden for presenting: it comes back with everything else.
            w.was_visible = true;
            return w.call.clone();
        }
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-show-or-key
        if w.call.visible {
            if !key_if_visible || w.call.key {
                return w.call.clone();
            }
            // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-key
            w.call.key = true;
            // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-key
            self.deps.surfaces.make_call_window_key();
        } else {
            // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-show
            w.call.visible = true;
            w.call.key = false;
            // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-show
            Self::set_placement(&mut w, &placement);
            Self::warn_if_first_floating(&mut w);
            self.deps.surfaces.show_call_window(&placement);
        }
        // @cpt-end:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-show-or-key
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-emit-window
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-return-window
        self.publish_call(&mut w)
        // @cpt-end:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-return-window
        // @cpt-end:cpt-noter-flow-core-native-surfaces-call-window:p1:inst-emit-window
    }

    /// Native focus can leave the panel between explicit editing requests.
    pub fn call_window_focus_changed(&self, focused: bool) {
        let mut w = lock(&self.windows);
        let key = focused && w.call.visible;
        if w.call.key != key {
            w.call.key = key;
            self.publish_call(&mut w);
        }
    }

    pub(crate) fn hide_call(&self) -> CallWindowState {
        let mut w = lock(&self.windows);
        if !w.call.visible && !w.was_visible {
            return w.call.clone();
        }
        // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-hide
        w.was_visible = false;
        w.call.visible = false;
        w.call.key = false;
        // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-hide
        self.deps.surfaces.hide_call_window();
        self.publish_call(&mut w)
    }

    /// **Got It** on the share warning (D-18): it is not shown again.
    /// shortcut: remembered for this run only, like the first floating show; store it under the
    /// call-screen settings when the warning must stay away across restarts.
    pub(crate) fn share_warning_seen(&self) -> CallWindowState {
        let mut w = lock(&self.windows);
        w.warned = true;
        w.call.show_share_warning = false;
        self.publish_call(&mut w)
    }

    pub(crate) fn call_window_now(&self) -> CallWindowState {
        self.sync_call_window();
        lock(&self.windows).call.clone()
    }

    /// At start the state takes the placement without announcing it.
    pub(crate) fn init_call_window(&self) {
        let call_screen = self.call_screen_now();
        let placement = self.placement_for(&call_screen);
        let mut w = lock(&self.windows);
        Self::set_placement(&mut w, &placement);
        Self::set_text(&mut w, &call_screen);
    }

    /// Takes **Show latency** and **Text size** into the call window's state; `true` when they changed.
    fn set_text(w: &mut Windows, call_screen: &CallScreenSettings) -> bool {
        let text = (call_screen.show_latency, call_screen.text_size_pct);
        let changed = (w.call.show_latency, w.call.text_size_pct) != text;
        (w.call.show_latency, w.call.text_size_pct) = text;
        changed
    }

    /// The state's layout and display follow the displays and settings even while the window is
    /// hidden: a command answers where the window would go.
    fn sync_call_window(&self) {
        let call_screen = self.call_screen_now();
        self.follow_call_screen(&call_screen);
    }

    pub(crate) fn set_call_layout(
        &self,
        ctx: &CommandCtx,
        args: CallLayoutArgs,
    ) -> Result<CallWindowState, CoreError> {
        let stored = lock(&self.settings).clone();
        let mut call_screen = stored.call_screen;
        if call_screen.layout != args.preference {
            call_screen.layout = args.preference;
            // The setting is the preference; its write re-places an open window.
            self.update_settings(
                ctx,
                SettingsUpdateArgs {
                    rev: stored.rev,
                    section: SettingsSection::CallScreen(call_screen),
                },
            )?;
        }
        Ok(self.call_window_now())
    }

    pub(crate) fn set_call_collapsed(&self, collapsed: bool) -> CallWindowState {
        self.sync_call_window();
        let mut w = lock(&self.windows);
        // Only the floating panel has a strip; the state goes out whole either way (the flow's
        // last step), so a window that asked sees its answer as an event too.
        if w.call.layout != CallLayout::Floating || w.call.collapsed == collapsed {
            return self.publish_call(&mut w);
        }
        // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-collapse
        // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-expand
        w.call.collapsed = collapsed;
        // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-expand
        // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-collapse
        if w.call.visible {
            self.deps
                .surfaces
                .place_call_window(&placement_of(&w.call), collapsed);
        }
        self.publish_call(&mut w)
    }

    /// The displays or the call-screen settings changed: an open window is placed again.
    // @cpt-flow:cpt-noter-flow-core-native-surfaces-display-change:p1
    pub(crate) fn follow_call_screen(&self, call_screen: &CallScreenSettings) {
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-read-displays
        let placement = self.placement_for(call_screen);
        // @cpt-end:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-read-displays
        let mut w = lock(&self.windows);
        let moved = placement_of(&w.call) != placement;
        let text = Self::set_text(&mut w, call_screen);
        if !moved && !text {
            return;
        }
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-replace
        if moved {
            Self::set_placement(&mut w, &placement);
            if w.call.visible {
                Self::warn_if_first_floating(&mut w);
                self.deps
                    .surfaces
                    .place_call_window(&placement, w.call.collapsed);
            }
        }
        // @cpt-end:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-replace
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-emit-displays
        self.publish_call(&mut w);
        // @cpt-end:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-emit-displays
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-return-display
        drop(w);
        // @cpt-end:cpt-noter-flow-core-native-surfaces-display-change:p1:inst-return-display
    }

    /// Hide for presenting (wanted state): every surface goes, recording carries on.
    // @cpt-flow:cpt-noter-flow-core-native-surfaces-presenting:p1
    pub(crate) fn set_hidden_for_presenting(&self, hidden: bool) -> PresentingState {
        let _transition = lock(&self.presenting_transition);
        let state = {
            let mut app = self.app();
            if app.presenting.hidden == hidden {
                return app.presenting;
            }
            app.presenting.hidden = hidden;
            // @cpt-begin:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-emit-presenting
            self.publish(event_names::APP_PRESENTING, &mut app.presenting)
            // @cpt-end:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-emit-presenting
        };
        // Card keys are released while hidden for presenting (the copilot status says so).
        self.copilot_privacy_changed();
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-hide-restore
        if hidden {
            {
                let mut w = lock(&self.windows);
                // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-presenting
                w.was_visible = w.call.visible;
                w.call.visible = false;
                w.call.key = false;
                // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-presenting
            }
            // Native visibility queries rendezvous with the main thread, whose focus handler may
            // take `windows`; never hold that lock across the host call.
            self.deps.surfaces.hide_all();
            {
                let mut w = lock(&self.windows);
                self.publish_call(&mut w);
            }
        } else {
            let was_visible = {
                let mut w = lock(&self.windows);
                std::mem::take(&mut w.was_visible)
            };
            self.deps.surfaces.restore_all();
            if was_visible {
                let mut w = lock(&self.windows);
                // @cpt-begin:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-unhide
                w.call.visible = true;
                self.publish_call(&mut w);
                // @cpt-end:cpt-noter-state-core-native-surfaces-call-window:p1:inst-st-unhide
            }
        }
        // @cpt-end:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-hide-restore
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-tell-session
        if !hidden {
            // Notifications held back while presenting go out now.
            self.release_held();
        }
        // @cpt-end:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-tell-session
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-menu-new-meeting
        self.refresh_tray();
        // @cpt-end:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-menu-new-meeting
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-return-presenting
        state
        // @cpt-end:cpt-noter-flow-core-native-surfaces-presenting:p1:inst-return-presenting
    }

    /// `share_test_run`: the native layer measures the surfaces and runs the probe; the core
    /// tells it whether a call is live, whether the menu bar shows a title, and the time.
    // @cpt-flow:cpt-noter-flow-core-native-services-share-test:p1
    // @cpt-dod:cpt-noter-dod-core-native-services-share-test:p1
    pub(crate) async fn share_test(
        &self,
        args: ShareTestArgs,
    ) -> Result<ShareTestResult, CoreError> {
        let call_live = matches!(
            self.capture_now().phase,
            CapturePhase::Starting | CapturePhase::Recording | CapturePhase::Paused
        );
        // The tray as it is now: the title follows the setting, the call and presenting.
        self.refresh_tray();
        let title_shown = lock(&self.windows)
            .tray
            .as_ref()
            .is_some_and(|t| t.title.is_some());
        let now = self.deps.clock.now();
        self.deps
            .native_ops
            .share_test(&args, call_live, title_shown, now)
            .await
            .map_err(|code| CoreError::new(code, "the Screen Share Test could not run"))
    }

    /// Builds the tray model and hands it to the native layer when it changed; the app calls it
    /// every second for the clock, the countdowns and the states that change without an event.
    /// It takes the app, settings, hotkeys and downloads locks: no caller may hold one.
    pub fn refresh_tray(&self) {
        let (capture, hidden, detected, degraded, copilot) = {
            let app = self.app();
            let detected = app.detection.detection.is_some();
            // Only the live call's status, and only while the copilot flag is on.
            let copilot = app.copilot.clone().filter(|c| {
                app.features.copilot && c.call_id.is_some() && c.call_id == app.capture.call_id
            });
            (
                app.capture.clone(),
                app.presenting.hidden,
                detected,
                app.degraded.states.clone(),
                copilot,
            )
        };
        let (privacy, title, layout) = {
            let s = lock(&self.settings);
            (s.privacy.mode, s.menu_bar.title, s.call_screen.layout)
        };
        let hotkeys = lock(&self.hotkeys).bindings.clone();
        let call_type_label = self.copilot_call_type_label();
        let start_blocked = self.start_guard(CapturePhase::Idle).is_err();
        let speakers = capture
            .call_id
            .as_ref()
            .map_or(0, |id| self.live_speakers(id));
        let now = self.deps.clock.now().0;
        // Recorded time as the call window shows it: `recorded_ms` plus the time since that
        // state arrived while recording.
        let since = {
            let mut w = lock(&self.windows);
            if w.clock.0 != capture.version {
                w.clock = (capture.version, now);
            }
            w.clock.1
        };
        let running = match capture.phase {
            CapturePhase::Recording => now - since,
            _ => 0,
        };
        let elapsed_ms = i64::from(capture.recorded_ms.0) + running;
        let next_event = self.next_calendar_event(now);
        let last_summary = self.last_summary();
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-menu-bar:p1:inst-build-menu
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-menu-bar:p1:inst-glyph
        let model = tray_model(&TrayInputs {
            capture: &capture,
            hidden,
            privacy,
            title,
            layout,
            detected,
            degraded: &degraded,
            hotkeys: &hotkeys,
            start_blocked,
            speakers,
            elapsed_ms,
            now,
            next_event: next_event.as_ref().map(|(t, at)| (t.as_str(), *at)),
            last_summary: last_summary
                .as_ref()
                .map(|s| (s.title.as_str(), s.local_start)),
            copilot: copilot.as_ref(),
            call_type_label: call_type_label.as_deref(),
        });
        // @cpt-end:cpt-noter-flow-core-native-surfaces-menu-bar:p1:inst-glyph
        // @cpt-end:cpt-noter-flow-core-native-surfaces-menu-bar:p1:inst-build-menu
        let mut w = lock(&self.windows);
        if w.tray.as_ref() == Some(&model) {
            return;
        }
        let mic_off = |m: Option<&TrayModel>| m.is_some_and(|m| m.lines().contains(&MIC_OFF));
        let newly_off = mic_off(Some(&model)) && !mic_off(w.tray.as_ref());
        w.tray = Some(model.clone());
        drop(w);
        self.deps.surfaces.set_tray(&model);
        // @cpt-begin:cpt-noter-algo-ui-menu-bar-build-menu:p1:inst-mbr2-degraded
        // With no surface visible the menu bar is the only trace: VoiceOver hears it at once.
        if newly_off && !self.deps.surfaces.call_surface_visible() {
            self.deps.surfaces.announce(MIC_OFF, Politeness::Assertive);
        }
        // @cpt-end:cpt-noter-algo-ui-menu-bar-build-menu:p1:inst-mbr2-degraded
    }

    /// The earliest event starting within a day, when calendar access is granted; never prompts, and
    /// a failed read shows no line.
    fn next_calendar_event(&self, now: i64) -> Option<(String, i64)> {
        if self.deps.native.permission(PermissionKind::Calendar) != PermissionState::Granted {
            return None;
        }
        if let Some((at, found)) = &lock(&self.windows).next {
            // Real time, not the injected clock: a fixed test clock never ages the cache.
            if at.elapsed() < std::time::Duration::from_secs(3) {
                return found.clone();
            }
        }
        let day = 24 * 3_600_000;
        let found = self
            .deps
            .native
            .calendar_events(TimestampMs(now), TimestampMs(now + day))
            .ok()
            .and_then(|events| {
                events
                    .into_iter()
                    .map(|e| e.event)
                    .filter(|e| e.starts_at.0 > now)
                    .min_by_key(|e| e.starts_at.0)
            })
            // The start as a local wall clock, which is what the menu shows.
            .map(|e| {
                let offset = self.deps.native.utc_offset_minutes(e.starts_at);
                (e.title, e.starts_at.0 + i64::from(offset) * 60_000)
            });
        lock(&self.windows).next = Some((std::time::Instant::now(), found.clone()));
        found
    }

    /// The latest call whose outputs are ready, for the menu bar's Open Last Summary.
    // shortcut: one indexed read per tray refresh (1 s); cache it like the calendar line if it shows up in profiles.
    fn last_summary(&self) -> Option<LastSummary> {
        let (id, title, started) = self
            .store()
            .read(|c| {
                c.query_row(
                    "SELECT id, title, started_at FROM calls WHERE outputs_status = 'ready'
                     ORDER BY started_at DESC LIMIT 1",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    },
                )
                .map(Some)
                .or_else(|e| match e {
                    noter_db::rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e),
                })
            })
            .ok()??;
        let offset = self.deps.native.utc_offset_minutes(TimestampMs(started));
        Some(LastSummary {
            id: CallId::new(id),
            title,
            local_start: started + i64::from(offset) * 60_000,
        })
    }

    // @cpt-flow:cpt-noter-flow-core-native-surfaces-navigation:p2
    pub(crate) fn navigate(&self, target: Option<NavTarget>) {
        // Open Last Summary: the call's Summary, or nothing while no call has one.
        let target = match target {
            Some(NavTarget::LastSummary) => self.last_summary().map(|s| NavTarget::CallPage {
                call_id: s.id,
                tab: CallPageTab::Summary,
                span: None,
            }),
            other => other,
        };
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-navigate
        let window = match &target {
            Some(NavTarget::Settings { .. }) => WindowLabel::Settings,
            Some(NavTarget::FirstRun { .. }) => WindowLabel::FirstRun,
            _ => WindowLabel::Main,
        };
        self.deps.surfaces.show_window(window);
        if let Some(target) = target {
            self.deps
                .events
                .emit(event_names::NAV_REQUEST, to_json(&target));
        }
        // @cpt-end:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-navigate
    }

    /// The record prompt fits its content: as wide as DESIGN allows (360 to 440 pt), at most
    /// 480 pt high.
    pub(crate) fn fit_record_prompt(&self, args: FitArgs) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-algo-core-native-surfaces-panels:p1:inst-fit
        for (field, value) in [("width", args.width), ("height", args.height)] {
            if value == 0 {
                return Err(invalid(field, ValidationRule::Required));
            }
        }
        self.deps
            .surfaces
            .fit_record_prompt(args.width.clamp(360, 440), args.height.min(480));
        // @cpt-end:cpt-noter-algo-core-native-surfaces-panels:p1:inst-fit
        Ok(())
    }

    pub(crate) fn announce(&self, args: AnnounceArgs) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-announce
        if args.text.trim().is_empty() {
            return Err(invalid("text", ValidationRule::Required));
        }
        self.deps.surfaces.announce(&args.text, args.politeness);
        // @cpt-end:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-announce
        Ok(())
    }

    pub(crate) fn open_external(&self, target: ExternalTarget) -> Result<(), CoreError> {
        // @cpt-begin:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-open-external
        match &target {
            ExternalTarget::Url { url } => {
                let https = url
                    .get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("https://"));
                if !https || url.len() == 8 || url.chars().any(char::is_whitespace) {
                    return Err(invalid("url", ValidationRule::InvalidFormat));
                }
            }
            // Documents arrive with the knowledge sources (M3); no citation exists before.
            ExternalTarget::Document { .. } => {
                return Err(CoreError::new(ErrorCode::NotFound, "this document"));
            }
            ExternalTarget::SystemSettings { .. } => {}
            ExternalTarget::RevealInFinder { path } => {
                let p = std::path::Path::new(path);
                let plain = p.is_absolute()
                    && !p
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir));
                if !plain {
                    return Err(invalid("path", ValidationRule::InvalidFormat));
                }
                if !p.exists() {
                    return Err(CoreError::new(ErrorCode::NotFound, "this location"));
                }
            }
        }
        self.deps.surfaces.open_external(&target);
        // @cpt-end:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-open-external
        Ok(())
    }
}
