//! The native UI tests' launch hooks, compiled into debug builds with `test-hooks` only: launched with
//! `NOTER_TEST_FIXTURE` (`noter_core_harness::boot::Options::from_env`), the app's core runs on
//! the harness's scripted Mac, engine and models, seeded with the fixture world and put in the
//! scenario the test names, behind the app's real windows, menu bar and notifications.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use noter_core::{CoreDeps, EventEmitter, ShortcutRegistrar};
use noter_core_harness::boot::{Harness, Options};
use tauri::{AppHandle, Manager, Runtime, Webview};

use crate::native::{MacOps, Windows};
use crate::surfaces::TauriSurfaces;
use crate::Booted;

#[cfg(target_os = "macos")]
const NATIVE_TEST_CLIPBOARD: &str = "org.getahead.noter.native-uitests";

#[cfg(target_os = "macos")]
fn no_test_save_panel(_: &noter_native::PanelRequest) -> Option<PathBuf> {
    None
}

#[cfg(target_os = "macos")]
fn write_native_test_clipboard(text: &noter_native::ClipboardText) -> Result<(), String> {
    noter_native::clipboard_write_to(NATIVE_TEST_CLIPBOARD, text)?;
    if let Some(path) = std::env::var_os("NOTER_TEST_CLIPBOARD_LOG") {
        use std::io::Write;
        let mut log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        writeln!(log, "write").map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Kept for the app's lifetime: it feeds the scripted engine's meters.
static HARNESS: OnceLock<Arc<Harness>> = OnceLock::new();

/// One failed host command lets the native suite verify that Quit preserves the running app.
pub fn quit_error_once(stage: &str) -> Option<noter_protocol::CoreError> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static USED: AtomicBool = AtomicBool::new(false);
    if HARNESS.get().is_none()
        || std::env::var("NOTER_TEST_QUIT_ERROR").ok().as_deref() != Some(stage)
        || USED.swap(true, Ordering::AcqRel)
    {
        return None;
    }
    Some(noter_protocol::CoreError::new(
        noter_protocol::ErrorCode::Internal,
        "injected native quit error",
    ))
}

/// `None` without the hooks; otherwise the core they booted, or why they could not.
pub fn boot<R: Runtime>(
    events: Arc<dyn EventEmitter>,
    shortcuts: Arc<dyn ShortcutRegistrar>,
    surfaces: &Arc<TauriSurfaces<R>>,
) -> Option<Booted> {
    let started = match Options::from_env(|k| std::env::var(k).ok()) {
        Ok(options) => {
            let host = surfaces.clone();
            // The windows are real, so the displays they are placed on are the Mac's own.
            let options = Options {
                displays: Some(noter_native::displays()),
                ..options?
            };
            tauri::async_runtime::block_on(Harness::start_with(options, events, move |deps| {
                #[cfg(target_os = "macos")]
                let deps = if std::env::var_os("NOTER_TEST_NATIVE_CLIPBOARD").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                {
                    let windows: Arc<dyn Windows> = host.clone();
                    CoreDeps {
                        native_ops: Arc::new(MacOps::with(
                            windows,
                            no_test_save_panel,
                            write_native_test_clipboard,
                        )),
                        ..deps
                    }
                } else {
                    deps
                };
                let deps = CoreDeps {
                    app_version: env!("CARGO_PKG_VERSION").into(),
                    shortcuts,
                    surfaces: host.clone(),
                    ..deps
                };
                if std::env::var_os("NOTER_TEST_NATIVE_FOLDER_PANEL").as_deref()
                    == Some(std::ffi::OsStr::new("1"))
                {
                    let windows: Arc<dyn Windows> = host;
                    CoreDeps {
                        native_ops: Arc::new(MacOps::new(windows)),
                        ..deps
                    }
                } else {
                    deps
                }
            }))
        }
        Err(e) => Err(e),
    };
    Some(Booted(match started {
        Ok(harness) => {
            let core = harness.core();
            surfaces.attach(&core);
            launch_controls(&harness);
            open_at_launch(&harness);
            let _ = HARNESS.set(harness);
            Ok(core)
        }
        Err(e) => {
            eprintln!("noter: test hooks: {e}");
            Err(format!("test hooks: {e}"))
        }
    }))
}

/// Launch presets for exploratory testing: `NOTER_TEST_CONTROLS` is a JSON array of
/// `[name, args]` harness controls run in order once the core is up, e.g.
/// `[["hold_next_download", {"at_percent": 40}], ["native_fail", {"op": "permission_request",
/// "code": "permission_denied"}]]`. Shorthands: `["permissions", {"microphone": "denied"}]`
/// sets those permission states in the scripted Mac; `["models", {"state": "pending"}]` puts
/// every model bundle in that state (pending: nothing downloaded yet);
/// `["release_download_after", {"ms": 90000}]` releases a held download after that long;
/// `["real_accent", {}]` follows this Mac's own accent colour (and the rest of its `native`
/// block), polled every 2 s, while everything else stays scripted.
/// A control that fails is reported and skipped.
fn launch_controls(harness: &Arc<Harness>) {
    use noter_core_harness::Controls;
    use serde_json::Value;
    let Ok(text) = std::env::var("NOTER_TEST_CONTROLS") else {
        return;
    };
    let controls: Vec<(String, Value)> = match serde_json::from_str(&text) {
        Ok(controls) => controls,
        Err(e) => return eprintln!("noter: test hooks: NOTER_TEST_CONTROLS: {e}"),
    };
    for (name, args) in controls {
        if name == "real_accent" {
            let follow = harness.clone();
            std::thread::spawn(move || {
                let mut last = None;
                loop {
                    let native = noter_native::environment(&std::env::temp_dir()).native;
                    if native.is_some() && native != last {
                        let set = tauri::async_runtime::block_on(async {
                            let mut world = follow.control("world_get", Value::Null).await?;
                            world["app"]["environment"]["native"] = serde_json::to_value(&native)
                                .map_err(|e| {
                                noter_protocol::CoreError::new(
                                    noter_protocol::ErrorCode::Internal,
                                    e.to_string(),
                                )
                            })?;
                            follow
                                .control("world_set", serde_json::json!({ "world": world }))
                                .await
                        });
                        match set {
                            Ok(_) => eprintln!(
                                "noter: test hooks: real accent {:?}",
                                native.as_ref().map(|n| n.accent_rgb)
                            ),
                            Err(e) => eprintln!("noter: test hooks: real accent: {}", e.message),
                        }
                        last = native;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                }
            });
            eprintln!("noter: test hooks: control {name} applied");
            continue;
        }
        if name == "release_download_after" {
            let ms = args["ms"].as_u64().unwrap_or(0);
            let later = harness.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(ms));
                let _ =
                    tauri::async_runtime::block_on(later.control("release_download", Value::Null));
                eprintln!("noter: test hooks: download released after {ms} ms");
            });
            eprintln!("noter: test hooks: control {name} applied");
            continue;
        }
        let done = tauri::async_runtime::block_on(async {
            if name != "permissions" && name != "models" {
                return harness.control(&name, args).await;
            }
            let mut world = harness.control("world_get", Value::Null).await?;
            if name == "models" {
                for bundle in world["app"]["setup"]["models"]["bundles"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    bundle["state"] = args["state"].clone();
                    bundle["done_mb"] = 0.into();
                }
            }
            for list in ["setup", "environment"] {
                if let Some(rows) = world["app"][list]["permissions"].as_array_mut() {
                    for row in rows.iter_mut().filter(|_| name == "permissions") {
                        let kind = row["kind"].as_str().unwrap_or_default().to_owned();
                        if let Some(state) = args.get(&kind) {
                            row["state"] = state.clone();
                        }
                    }
                }
            }
            harness
                .control("world_set", serde_json::json!({ "world": world }))
                .await
        });
        match done {
            Ok(_) => eprintln!("noter: test hooks: control {name} applied"),
            Err(e) => eprintln!("noter: test hooks: control {name}: {}", e.message),
        }
    }
}

/// `NOTER_TEST_OPEN=settings:<pane>` (pane as the contract spells it: general, audio_and_transcription,
/// models_and_runtimes, privacy, call_screen_and_menu_bar, hotkeys, repositories, knowledge_sources,
/// maintenance, performance, updates) or `first_run` opens that window once the app is up, through the
/// core's own `window_navigate`, so a design pass needs no keystrokes. It is sent twice, 3 s apart:
/// the first opens the window, the second reaches its loaded page.
fn open_at_launch(harness: &Arc<Harness>) {
    use noter_protocol::ipc::{dispatch_json, Caller, CommandCtx};
    use noter_protocol::model::WindowLabel;
    let Ok(what) = std::env::var("NOTER_TEST_OPEN") else {
        return;
    };
    let target = match what.split_once(':') {
        Some(("settings", pane)) => {
            serde_json::json!({ "type": "settings", "pane": pane, "call_id": null })
        }
        None if what == "first_run" => serde_json::json!({ "type": "first_run", "step": null }),
        _ => {
            return eprintln!(
                "noter: test hooks: NOTER_TEST_OPEN={what} is not settings:<pane> or first_run"
            )
        }
    };
    let core = harness.core();
    std::thread::spawn(move || {
        let ctx = CommandCtx {
            caller: Caller::Window {
                label: WindowLabel::Main,
            },
        };
        for wait in [2, 3] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            let args = serde_json::json!({ "target": target });
            let sent = tauri::async_runtime::block_on(dispatch_json(
                &*core,
                &ctx,
                "window_navigate",
                args,
                None,
            ));
            if let Err(e) = sent {
                eprintln!("noter: test hooks: NOTER_TEST_OPEN: {}", e.message);
            }
        }
    });
}

/// `NOTER_TEST_THEME=dark` (or `light`) sets the app's appearance, so a design pass can check dark
/// mode without changing the Mac's own setting.
pub fn apply_theme<R: Runtime>(app: &AppHandle<R>) {
    let theme = match std::env::var("NOTER_TEST_THEME").ok().as_deref() {
        Some("dark") => tauri::Theme::Dark,
        Some("light") => tauri::Theme::Light,
        _ => return,
    };
    app.set_theme(Some(theme));
}

/// The chord a test asked to press, once: the file is removed as it is read.
fn take_trigger(path: &Path) -> Option<String> {
    let chord = std::fs::read_to_string(path).ok()?;
    std::fs::remove_file(path).ok()?;
    Some(chord.trim().to_string())
}

/// Presses the chords a native test writes, e.g. `Ctrl+Alt+Super+0`, to the file it names in
/// `NOTER_TEST_HOTKEY_FILE`, through the same path a registered global shortcut takes
/// (`hotkey_pressed`). Typing the chord on the runner goes through Finder and is slow and flaky;
/// the registration and the delivery of a typed chord have their own tests. The path is given
/// whole, not under the app's temp folder: on the CI runner a trigger there was never taken (#536).
pub fn watch_hotkey_trigger<R: Runtime>(app: AppHandle<R>) {
    let Some(path) = std::env::var_os("NOTER_TEST_HOTKEY_FILE").map(PathBuf::from) else {
        return;
    };
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if let Some(chord) = take_trigger(&path) {
            crate::hotkey_pressed(&app, &chord);
        }
    });
}

/// How long a debug app waits for a test to ask for the stall.
const STALL_ASK_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);

/// With `NOTER_TEST_TERMINATE_APP_FILE`, asks AppKit to terminate once the test creates the file.
#[cfg(target_os = "macos")]
pub fn watch_termination_trigger<R: Runtime>(app: AppHandle<R>) {
    let Some(file) = std::env::var_os("NOTER_TEST_TERMINATE_APP_FILE").map(PathBuf::from) else {
        return;
    };
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + STALL_ASK_WINDOW;
        while !file.exists() {
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if let Err(error) = std::fs::remove_file(&file) {
            eprintln!("noter: test hook could not consume AppKit termination trigger: {error}");
            return;
        }
        if let Err(error) = app.run_on_main_thread(|| {
            use objc2::MainThreadMarker;
            use objc2_app_kit::NSApplication;
            if let Some(mtm) = MainThreadMarker::new() {
                NSApplication::sharedApplication(mtm).terminate(None);
            }
        }) {
            eprintln!("noter: test hook could not request AppKit termination: {error}");
        }
    });
}

/// With `NOTER_TEST_STALL_FILE`, stalls the main window's page once, when the test creates that
/// file (after it has seen the page; a timer was too short on a slow runner, #578): its web process
/// is stopped and the page reloaded, so the load hangs like the CI runner's (#521) until the watch
/// (`webview_watch`) gives the page a new process. "stalled" is written into the file once the page
/// is stalled. The path is given whole, like `NOTER_TEST_HOTKEY_FILE`. Nothing is stalled if the
/// file never appears: the polling stops after `STALL_ASK_WINDOW`.
pub fn stall_after_load<R: Runtime>(webview: &Webview<R>) {
    static STALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(file) = std::env::var_os("NOTER_TEST_STALL_FILE").map(PathBuf::from) else {
        return;
    };
    if webview.label() != "main" || STALLED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let webview = webview.clone();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + STALL_ASK_WINDOW;
        while !file.exists() {
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // The reload never reports its start from a stopped process: it is reported here.
        if let Some(watch) = webview.try_state::<crate::webview_watch::Watch>() {
            crate::webview_watch::lock(&watch).started(webview.label(), std::time::Instant::now());
        }
        let reload = webview.clone();
        let _ = webview.with_webview(move |platform| {
            stop_content_process(platform.inner());
            let _ = reload.reload();
            let _ = std::fs::write(&file, "stalled");
        });
    });
}

/// With `NOTER_TEST_HOLD_STATUS`, the page's inline statuses (row outcomes with their Undo link) stay until
/// they are used: a UI test's accessibility queries take longer than the 4 s an Accepted outcome shows.
pub fn hold_status_outcomes<R: Runtime>(webview: &Webview<R>) {
    if std::env::var_os("NOTER_TEST_HOLD_STATUS").is_some() {
        let _ = webview.eval("window.__NOTER_TEST_HOLD_STATUS__ = true");
    }
}

/// With `NOTER_TEST_TERMINATE_WEB_PROCESS_FILE`, terminates the loaded call page when the test
/// creates the file. The watcher must then reload the page and restore its snapshot and stream.
// @cpt-flow:cpt-noter-flow-ui-call-window-hide-reopen:p1
pub fn terminate_after_load<R: Runtime>(webview: &Webview<R>) {
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(file) = std::env::var_os("NOTER_TEST_TERMINATE_WEB_PROCESS_FILE").map(PathBuf::from)
    else {
        return;
    };
    if webview.label() != "call-screen" || WAITING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let webview = webview.clone();
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + STALL_ASK_WINDOW;
        while !file.exists() {
            if std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let result = file.clone();
        let _ = webview.with_webview(move |platform| {
            let pid = crate::webview_watch::web_process_id(platform.inner()).unwrap_or_default();
            let killed = pid > 0
                && std::process::Command::new("kill")
                    .args(["-KILL", &pid.to_string()])
                    .status()
                    .is_ok_and(|status| status.success());
            if killed {
                let _ = std::fs::write(result, "terminated");
            }
        });
    });
}

/// shortcut: private WebKit API (WKWebViewPrivate `_webProcessIdentifier`), debug builds only: a
/// test has no other way to find the web view's content process.
fn stop_content_process(webview: *mut std::ffi::c_void) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    // SAFETY: `webview` is the WKWebView Tauri hands to `with_webview`, used on the main thread;
    // `_webProcessIdentifier` takes nothing and returns a pid_t.
    let pid: i32 = match unsafe { (webview as *const AnyObject).as_ref() } {
        Some(webview) => unsafe { msg_send![webview, _webProcessIdentifier] },
        None => 0,
    };
    if pid > 0 {
        let _ = std::process::Command::new("kill")
            .args(["-STOP", &pid.to_string()])
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trigger_is_taken_once_and_trimmed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("noter-test-hotkey");
        assert_eq!(take_trigger(&file), None);
        std::fs::write(&file, "Ctrl+Alt+Super+0\n").unwrap();
        assert_eq!(take_trigger(&file).as_deref(), Some("Ctrl+Alt+Super+0"));
        assert_eq!(take_trigger(&file), None);
    }
}
