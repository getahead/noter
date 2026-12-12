//! The thin Tauri host (DESIGN-core › IPC host): a handler for every contract command (and no
//! other name), forwarding to the core through `dispatch_json`. No product logic and no state
//! beyond the booted core.

// @cpt-component:cpt-noter-component-core-ipc-host:p1

mod alert_keys;
pub mod e2e_log;
mod footprint;
mod keychain;
mod machine;
mod native;
#[cfg(target_os = "macos")]
mod objc_exceptions;
pub mod surfaces;
#[cfg(target_os = "macos")]
mod termination;
// @cpt-dod:cpt-noter-dod-core-harness-fixture:p1
#[cfg(all(debug_assertions, feature = "test-hooks"))]
mod test_hooks;
pub mod updater;
pub mod webview_watch;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::sync::{Arc, OnceLock};

use noter_core::{
    Adapters, CliAccounts, CliConfig, Core, CoreDeps, EventEmitter, HttpMcp, OllamaConfig,
    PinnedModels, ShortcutRegistrar, ShortcutTaken, Surfaces, SystemClock,
};
use noter_engine_client::ProcessLauncher;
use noter_protocol::ipc::{dispatch_json, Caller, CommandCtx, Sink};
use noter_protocol::model::WindowLabel;
use noter_protocol::{CoreError, ErrorCode};
use serde_json::Value;
use tauri::ipc::{Channel, Invoke, InvokeBody, InvokeError, JavaScriptChannelId};
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Listener, Manager, RunEvent, Runtime, Webview, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub use native::{Mac, MacOps, Windows};

/// The core, or why it did not start (then every command answers `internal`).
pub struct Booted(pub Result<Arc<Core>, String>);

/// The host's handlers and webview reloads and closes reported to the stream hub. The core is
/// managed as `Booted` once it started; until then every command answers `not_ready`.
pub fn builder<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder
        .manage(PendingNavigation::default())
        .invoke_handler(invoke::<R>)
        .on_page_load(|webview, payload| {
            let (label, event) = (webview.label(), payload.event());
            if event == PageLoadEvent::Finished {
                if let Some(pending) = webview.try_state::<PendingNavigation>() {
                    pending.page_loaded(webview);
                }
            }
            if event == PageLoadEvent::Started {
                if let Some(pending) = webview.try_state::<PendingNavigation>() {
                    pending.page_unloaded(label);
                }
                page_load_started(label, webview.try_state::<Booted>().as_deref());
            }
            // A page that never finishes gets a new web process (#521).
            if let Some(watch) = webview.try_state::<webview_watch::Watch>() {
                let mut loads = webview_watch::lock(&watch);
                match event {
                    PageLoadEvent::Started => loads.started(label, std::time::Instant::now()),
                    PageLoadEvent::Finished => loads.finished(label, std::time::Instant::now()),
                }
            }
            #[cfg(all(debug_assertions, feature = "test-hooks"))]
            if event == PageLoadEvent::Finished {
                test_hooks::stall_after_load(webview);
                test_hooks::terminate_after_load(webview);
                test_hooks::hold_status_outcomes(webview);
            }
        })
        .on_window_event(|window, event| match event {
            // @cpt-topology:cpt-noter-topology-ui-windows:p1
            WindowEvent::CloseRequested { api, .. }
                if window.label() == WindowLabel::Main.as_str() =>
            {
                api.prevent_close();
                let _ = window.hide();
                surfaces::main_window_will_hide(window.app_handle());
                if let Some(surfaces) = window.try_state::<Arc<surfaces::TauriSurfaces<R>>>() {
                    surfaces.save_frames();
                }
            }
            // A panel is never closed (#1083): the call panel hides through the core, and the
            // record prompt has no close button.
            WindowEvent::CloseRequested { api, .. }
                if window_label(window.label()).is_some_and(surfaces::is_panel) =>
            {
                api.prevent_close();
                if window.label() == WindowLabel::CallScreen.as_str() {
                    surfaces::call_window_close_requested(window.app_handle());
                }
            }
            WindowEvent::Destroyed => {
                if window.label() == WindowLabel::Settings.as_str() {
                    resume_hotkeys(window.try_state::<Booted>().as_deref());
                }
                window_destroyed(window.label(), window.try_state::<Booted>().as_deref());
                surfaces::update_activation_for_visible_windows(window.app_handle());
                if let Some(pending) = window.try_state::<PendingNavigation>() {
                    pending.page_unloaded(window.label());
                }
                if let Some(watch) = window.try_state::<webview_watch::Watch>() {
                    webview_watch::lock(&watch).closed(window.label());
                }
            }
            // The user moved or resized the call window: its frame is saved (inst-frame).
            WindowEvent::Moved(_) | WindowEvent::Resized(_)
                if window.label() == WindowLabel::Main.as_str() =>
            {
                if let Some(surfaces) = window.try_state::<Arc<surfaces::TauriSurfaces<R>>>() {
                    surfaces.main_window_changed(window);
                }
            }
            WindowEvent::Moved(_) | WindowEvent::Resized(_)
                if window.label() == WindowLabel::CallScreen.as_str() =>
            {
                if let Some(surfaces) = window.try_state::<Arc<surfaces::TauriSurfaces<R>>>() {
                    surfaces.call_window_changed(window);
                }
            }
            // a shortcut field never leaves the hotkeys released once Settings is left (issue 1104)
            WindowEvent::Focused(false) if window.label() == WindowLabel::Settings.as_str() => {
                resume_hotkeys(window.try_state::<Booted>().as_deref());
            }
            // @cpt-state:cpt-noter-state-core-native-surfaces-call-window:p1
            WindowEvent::Focused(focused) => {
                if let Some(Ok(core)) = window.try_state::<Booted>().map(|b| b.0.clone()) {
                    if window.label() == WindowLabel::CallScreen.as_str() {
                        core.call_window_focus_changed(*focused);
                    }
                    // Noter became active: re-check what macOS cannot report (D-19).
                    if *focused {
                        core.app_activated();
                    }
                }
            }
            _ => {}
        })
}

/// Runs the app: opens the core on Application Support once the app exists (its hotkeys need the
/// global-shortcut plugin), serves the windows, shuts the core down on exit.
pub fn run() {
    #[cfg(target_os = "macos")]
    objc_exceptions::install();
    let events = Arc::new(TauriEvents::default());
    let app = builder(tauri::Builder::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_nspanel::init())
        .menu(surfaces::app_menu)
        // @cpt-dod:cpt-noter-dod-ui-main-window-shell-navigation:p1
        .on_menu_event(|app, event| {
            if event.id() == surfaces::APP_QUIT {
                surfaces::quit(app);
            } else if event.id() == surfaces::APP_FIX_TERM {
                surfaces::fix_term_chosen(app);
            } else if event.id() == surfaces::APP_SETTINGS {
                surfaces::navigate_from_menu(
                    app,
                    noter_protocol::model::NavTarget::Settings {
                        pane: noter_protocol::model::SettingsPane::General,
                        call_id: None,
                        unmapped_key: None,
                        source_id: None,
                    },
                );
            } else if event.id() == surfaces::APP_SETUP {
                surfaces::navigate_from_menu(
                    app,
                    noter_protocol::model::NavTarget::FirstRun { step: None },
                );
            } else if let Some(edit) = match event.id().as_ref() {
                "menu.undo" => Some("undo"),
                "menu.redo" => Some("redo"),
                _ => None,
            } {
                // Edit › Undo and Redo go to the window in front (issue 1064): the main page undoes the
                // change log or its text field; any other window gets its text field's own undo.
                let focused = app
                    .webview_windows()
                    .into_values()
                    .find(|w| w.is_focused().unwrap_or(false));
                match focused {
                    Some(w) if w.label() == WindowLabel::Main.as_str() => {
                        let _ = w.emit(surfaces::APP_MENU_ACTION, event.id().as_ref());
                    }
                    Some(w) => {
                        let _ = w.eval(format!("document.execCommand('{edit}')"));
                    }
                    None => {}
                }
            } else if surfaces::app_menu_action(app, event.id().as_ref()) {
                // Core-backed Call items keep their own native context and focus policy.
            } else if let Some(main) = app.get_webview_window(WindowLabel::Main.as_str()) {
                let context_command = matches!(
                    event.id().as_ref(),
                    "menu.export"
                        | "menu.select_all"
                        | "menu.split_line"
                        | "menu.delete"
                        | "menu.copy_for_slack"
                        | "menu.copy_for_jira"
                        | "menu.copy_as_markdown"
                );
                if !context_command || main.is_focused().unwrap_or(false) {
                    if !context_command {
                        let _ = main.show();
                        let _ = main.set_focus();
                    }
                    let _ = main.emit(surfaces::APP_MENU_ACTION, event.id().as_ref());
                }
            }
        })
        .setup(move |app| {
            let _ = events.0.set(app.handle().clone());
            alert_keys::return_chooses_cancel();
            #[cfg(target_os = "macos")]
            termination::install(app.handle());
            // Once, before the event loop: noter-native runs the handler on the main thread.
            let clicked = app.handle().clone();
            noter_native::on_notification_click(Box::new(move |target| {
                surfaces::notification_clicked(&clicked, target)
            }));
            let shortcuts = Arc::new(TauriShortcuts(app.handle().clone()));
            let updater = Arc::new(updater::TauriUpdater::new(app.handle().clone()));
            // D14 (ADR-0004): app, core and engine share the data folder; no App Group.
            let group = noter_core::default_data_dir().unwrap_or_default();
            let surfaces = surfaces::TauriSurfaces::new(app.handle().clone(), group.clone());
            app.manage(surfaces.clone());
            surfaces.restore_main_window();
            let menu_context_app = app.handle().clone();
            app.listen(surfaces::APP_MENU_CONTEXT, move |event| {
                surfaces::update_app_menu_context(&menu_context_app, event.payload());
            });
            app.manage(webview_watch::start(app.handle()));
            app.manage(boot(
                events.clone(),
                shortcuts,
                updater.clone(),
                surfaces,
                group,
            ));
            // @cpt-begin:cpt-noter-flow-ui-first-run-complete-setup:p1:inst-open
            if let Ok(core) = app.state::<Booted>().0.clone() {
                let app = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    match startup_setup_target(&core).await {
                        Ok(Some(target)) => surfaces::navigate_from_menu(&app, target),
                        Ok(None) => {}
                        Err(error) => eprintln!("noter: startup setup status: {error}"),
                    }
                });
            }
            // @cpt-end:cpt-noter-flow-ui-first-run-complete-setup:p1:inst-open
            #[cfg(all(debug_assertions, feature = "test-hooks"))]
            test_hooks::watch_hotkey_trigger(app.handle().clone());
            #[cfg(all(debug_assertions, feature = "test-hooks", target_os = "macos"))]
            test_hooks::watch_termination_trigger(app.handle().clone());
            // Without a feed the check ends at once and nothing is ever ready.
            tauri::async_runtime::spawn(async move {
                let _ = updater.check().await;
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Noter could not build its windows");
    // The core shuts down while the event loop still runs: WebKit answers IPC from tokio's workers
    // by waiting on the main thread, so a main thread blocked on the shutdown deadlocks them (#1232).
    let shutting = AtomicBool::new(false);
    let down = Arc::new(AtomicBool::new(false));
    app.run(move |app, event| match event {
        // A restart cannot be prevented: it shuts down on Exit below.
        RunEvent::ExitRequested { code, api, .. }
            if code != Some(tauri::RESTART_EXIT_CODE) && !down.load(Ordering::Acquire) =>
        {
            let Some(Ok(core)) = app.try_state::<Booted>().map(|b| b.0.clone()) else {
                return;
            };
            api.prevent_exit();
            if shutting.swap(true, Ordering::AcqRel) {
                return;
            }
            let (app, down) = (app.clone(), down.clone());
            tauri::async_runtime::spawn(async move {
                core.shutdown().await;
                down.store(true, Ordering::Release);
                app.exit(code.unwrap_or(0));
            });
        }
        RunEvent::Exit => {
            e2e_log::write_on_quit();
            if let Some(surfaces) = app.try_state::<Arc<surfaces::TauriSurfaces<tauri::Wry>>>() {
                surfaces.save_frames();
            }
            if down.load(Ordering::Acquire) {
                return;
            }
            if let Some(Ok(core)) = app.try_state::<Booted>().map(|b| b.0.clone()) {
                tauri::async_runtime::block_on(core.shutdown());
            }
        }
        _ => {}
    });
}

// @cpt-flow:cpt-noter-flow-ui-first-run-complete-setup:p1
async fn startup_setup_target(
    core: &Core,
) -> Result<Option<noter_protocol::model::NavTarget>, CoreError> {
    use noter_protocol::ipc::{CoreApi, NativeSurface};
    let ctx = CommandCtx {
        caller: Caller::Native {
            surface: NativeSurface::Menu,
        },
    };
    let setup = core.setup_status(&ctx, noter_protocol::NoArgs {}).await?;
    Ok((!setup.complete).then_some(noter_protocol::model::NavTarget::FirstRun { step: None }))
}

fn boot<R: Runtime>(
    events: Arc<dyn EventEmitter>,
    shortcuts: Arc<dyn ShortcutRegistrar>,
    updater: Arc<dyn noter_core::Updater>,
    surfaces: Arc<surfaces::TauriSurfaces<R>>,
    group: PathBuf,
) -> Booted {
    // The native UI tests opt in to a debug build on the harness's scripted Mac.
    #[cfg(all(debug_assertions, feature = "test-hooks"))]
    if let Some(booted) = test_hooks::boot(events.clone(), shortcuts.clone(), &surfaces) {
        return booted;
    }
    let Some(dir) = noter_core::default_data_dir() else {
        return Booted(Err("no home folder".into()));
    };
    // The engine sits next to the app binary (Contents/MacOS) or at NOTER_ENGINE_PATH in
    // development.
    let exe = std::env::current_exe().ok();
    let bundled = exe
        .as_deref()
        .and_then(Path::parent)
        .map(|dir| dir.join("noter-engine"))
        .unwrap_or_else(|| "noter-engine".into());
    let engine = ProcessLauncher::from_env(bundled).data_dir(&group);
    // The app's version (this crate's, as tauri.conf.json), for app_snapshot.
    let accounts = account_cli();
    let deps = CoreDeps {
        power: Arc::new(native::MacPower),
        app_version: env!("CARGO_PKG_VERSION").into(),
        shortcuts,
        engine: Arc::new(engine),
        native: Arc::new(Mac::new(&group)),
        native_ops: Arc::new(MacOps::new(surfaces.clone())),
        models_dir: Some(group.join("models")),
        models: Arc::new(PinnedModels::new()),
        updater,
        surfaces: surfaces.clone(),
        llm: runtimes(&dir, &accounts),
        secrets: Arc::new(keychain::Keychain),
        account_cli: Arc::new(accounts),
        mcp_source: Arc::new(HttpMcp::new(browser(surfaces.clone()))),
        mcp_binary: exe.as_deref().and_then(bundled_mcp),
        machine: machine::read(),
        footprint: Arc::new(footprint::MacFootprint::new()),
        ..CoreDeps::new(Arc::new(SystemClock), events)
    };
    match Core::open(&dir, deps) {
        Ok(core) => {
            let core = Arc::new(core);
            surfaces.attach(&core);
            let socket_core = core.clone();
            // @cpt-flow:cpt-noter-flow-core-external-mcp-authenticate:p1
            tauri::async_runtime::spawn(async move {
                if socket_core.serve_socket().await.is_err() {
                    eprintln!("noter: could not start the MCP socket");
                }
            });
            // On the async runtime, which first run keeps for macOS's notices (other threads).
            tauri::async_runtime::block_on(async { core.start_first_run() });
            if let Some(main) = objc2::MainThreadMarker::new() {
                let weak = Arc::downgrade(&core);
                noter_native::watch_calendar(main, move || {
                    if let Some(core) = weak.upgrade() {
                        core.calendar_changed();
                    }
                });
            }
            Booted(Ok(core))
        }
        Err(e) => {
            eprintln!("noter: {e}");
            Booted(Err(e.to_string()))
        }
    }
}

// @cpt-flow:cpt-noter-flow-core-mcp-start:p1
fn bundled_mcp(exe: &Path) -> Option<PathBuf> {
    let binary = exe.parent()?.join("noter-mcp");
    binary.is_file().then_some(binary)
}

/// Opens an indexed MCP server's sign-in page in the user's browser.
fn browser<R: Runtime>(
    surfaces: Arc<surfaces::TauriSurfaces<R>>,
) -> Arc<dyn Fn(&str) + Send + Sync> {
    Arc::new(move |url: &str| {
        let target = noter_protocol::model::ExternalTarget::Url { url: url.into() };
        surfaces.open_external(&target);
    })
}

/// The real runtimes: Claude Code and Codex run locked down from `<data>/runtimes`, Ollama on
/// this Mac. `signed_in` starts false: Claude Code's own status sets it on each availability
/// refresh. Codex has no verified status signal yet, so its account runtime stays signed out.
fn runtimes(data: &std::path::Path, accounts: &CliAccounts) -> Adapters {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let cli = |program: &std::path::Path| CliConfig {
        program: program.to_path_buf(),
        home: home.clone(),
        run_root: data.join("runtimes"),
        signed_in: false,
        models: Vec::new(),
    };
    let ollama = OllamaConfig {
        url: "http://127.0.0.1:11434".into(),
        models: Vec::new(),
    };
    Adapters::real(cli(&accounts.claude), cli(&accounts.codex), ollama)
}

/// The pinned CLIs as accounts and installs, probed once per start and shared with `runtimes`.
fn account_cli() -> CliAccounts {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    CliAccounts {
        claude: find_cli(&home, "claude"),
        codex: find_cli(&home, "codex"),
        ollama: find_cli(&home, "ollama"),
        codex_home: home.join(".codex"),
    }
}

/// shortcut: an app started from Finder has no shell PATH, so the usual install folders are
/// tried first; a CLI elsewhere is found by name on PATH (a recorded CLI install path would replace the search).
fn find_cli(home: &std::path::Path, name: &str) -> std::path::PathBuf {
    let system_dirs = ["/opt/homebrew/bin".into(), "/usr/local/bin".into()];
    find_cli_in(home, name, &system_dirs)
}

fn find_cli_in(
    home: &std::path::Path,
    name: &str,
    system_dirs: &[std::path::PathBuf],
) -> std::path::PathBuf {
    let mut dirs = vec![home.join(".local/bin"), home.join(".claude/local")];
    dirs.extend_from_slice(system_dirs);
    dirs.iter()
        .map(|d| d.join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| name.into())
}

/// Tauri's invoke handler: a name in `COMMANDS` is answered (one handler per command, with
/// `{ args, channel? }` as the generated transport sends it); any other name is not handled.
fn invoke<R: Runtime>(invoke: Invoke<R>) -> bool {
    let Some(spec) = noter_protocol::ipc::command(invoke.message.command()) else {
        return false;
    };
    let webview = invoke.message.webview();
    let body = match invoke.message.payload() {
        InvokeBody::Json(body) => body.clone(),
        InvokeBody::Raw(_) => Value::Null,
    };
    let args = body.get("args").cloned().unwrap_or(Value::Null);
    let channel = spec
        .channel
        .and_then(|_| body.get("channel").cloned())
        .and_then(|id| serde_json::from_value::<JavaScriptChannelId>(id).ok())
        .map(|id| id.channel_on(webview.clone()));
    let Some(booted) = webview.try_state::<Booted>().map(|b| Booted(b.0.clone())) else {
        let starting = CoreError::new(ErrorCode::NotReady, "the core is starting");
        invoke
            .resolver
            .respond_async(async move { Err::<Value, _>(InvokeError::from(starting)) });
        return true;
    };
    invoke.resolver.respond_async(async move {
        let answer = handle(&webview, &booted, spec.name, args, channel).await;
        answer.map_err(InvokeError::from)
    });
    true
}

/// One contract command from a window.
// @cpt-flow:cpt-noter-flow-core-ipc-host-command:p1
// @cpt-dod:cpt-noter-dod-core-ipc-host-handlers:p1
pub async fn handle<R: Runtime>(
    webview: &Webview<R>,
    booted: &Booted,
    name: &str,
    args: Value,
    channel: Option<Channel<Value>>,
) -> Result<Value, CoreError> {
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-invoke
    let core = booted
        .0
        .as_ref()
        .map_err(|why| CoreError::new(ErrorCode::Internal, why.clone()))?;
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-invoke
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-build-ctx
    let label = window_label(webview.label()).ok_or_else(|| {
        CoreError::new(
            ErrorCode::WindowNotAllowed,
            format!("{name} from {}", webview.label()),
        )
    })?;
    let ctx = CommandCtx {
        caller: Caller::Window { label },
    };
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-build-ctx
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-adapt-sink
    let sink = channel.map(|c| Sink::new(move |m: Value| c.send(m).is_ok()));
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-adapt-sink
    // `dispatch_json` (noter-protocol) runs the scope check (`CommandSpec::check_caller`: a native
    // caller passes, a listed window passes, anything else is refused), then parses the arguments
    // and calls the core, so every transport shares one scope check and one parse path.
    // @cpt-algo:cpt-noter-algo-core-ipc-host-scope-check:p1
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-scope-check
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-if-refused
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-return-not-allowed
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-parse-args
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-call-core
    // @cpt-begin:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-if-native
    // @cpt-begin:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-native
    // @cpt-begin:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-if-in-scope
    // @cpt-begin:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-allowed
    // @cpt-begin:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-refused
    let result = dispatch_json(core.as_ref(), &ctx, name, args, sink).await;
    if result.is_ok() {
        e2e_log::record(name);
    }
    // @cpt-end:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-refused
    // @cpt-end:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-allowed
    // @cpt-end:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-if-in-scope
    // @cpt-end:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-return-native
    // @cpt-end:cpt-noter-algo-core-ipc-host-scope-check:p1:inst-if-native
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-call-core
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-parse-args
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-return-not-allowed
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-if-refused
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-scope-check
    // @cpt-begin:cpt-noter-flow-core-ipc-host-command:p1:inst-return-result
    result
    // @cpt-end:cpt-noter-flow-core-ipc-host-command:p1:inst-return-result
}

/// The app's windows by label; any other webview (devtools, a stray page) is no window.
fn window_label(label: &str) -> Option<WindowLabel> {
    WindowLabel::ALL.into_iter().find(|w| w.as_str() == label)
}

/// A webview loaded a page or closed: its subscriptions end and the page subscribes again.
fn reset(label: &str, booted: Option<&Booted>) {
    if let (Some(label), Some(Booted(Ok(core)))) = (window_label(label), booted) {
        core.webview_reset(label);
    }
}

/// The app's hotkeys back, if a shortcut field had them released (`hotkeys_pause`).
fn resume_hotkeys(booted: Option<&Booted>) {
    if let Some(Booted(Ok(core))) = booted {
        core.pause_hotkeys(false);
    }
}

fn page_load_started(label: &str, booted: Option<&Booted>) {
    reset(label, booted);
}

fn window_destroyed(label: &str, booted: Option<&Booted>) {
    reset(label, booted);
}

/// The app's global shortcuts, through the Tauri global-shortcut plugin: each registered chord's
/// press goes to the core as `Caller::Native { surface: hotkey }`.
struct TauriShortcuts<R: Runtime>(AppHandle<R>);

impl<R: Runtime> ShortcutRegistrar for TauriShortcuts<R> {
    fn register(&self, chord: &str) -> Result<(), ShortcutTaken> {
        let pressed = chord.to_string();
        let handler =
            move |app: &AppHandle<R>,
                  _: &tauri_plugin_global_shortcut::Shortcut,
                  event: tauri_plugin_global_shortcut::ShortcutEvent| {
                if event.state() == ShortcutState::Pressed {
                    hotkey_pressed(app, &pressed);
                }
            };
        // macOS refuses a chord another app holds without naming that app.
        self.0
            .global_shortcut()
            .on_shortcut(chord, handler)
            .map_err(|_| ShortcutTaken { owner: None })
    }

    fn unregister(&self, chord: &str) {
        let _ = self.0.global_shortcut().unregister(chord);
    }
}

/// A pressed hotkey: the core runs its action's command as `Caller::Native { surface: hotkey }`
/// (commands of later milestones answer `not_implemented`). `None` while the core is not up.
pub fn hotkey_pressed<R: Runtime>(
    app: &AppHandle<R>,
    chord: &str,
) -> Option<tauri::async_runtime::JoinHandle<Result<Value, CoreError>>> {
    let core = app.try_state::<Booted>()?.0.clone().ok()?;
    let chord = chord.to_string();
    Some(tauri::async_runtime::spawn(async move {
        let answer = core.hotkey_pressed(&chord).await;
        if let (Ok(_), Ok((_, name, _))) = (&answer, core.hotkey_command(&chord)) {
            e2e_log::record(name);
        }
        // Refusals (not_recording, not_implemented) are expected; a failure leaves a trace without content.
        if matches!(&answer, Err(e) if e.code == ErrorCode::Internal) {
            eprintln!("noter: the hotkey {chord} failed (internal)");
        }
        answer
    }))
}

/// Core events to every window, through Tauri's `emit`, once the app exists.
#[derive(Default)]
struct TauriEvents(OnceLock<tauri::AppHandle>);

#[derive(Default)]
struct PendingNavigation {
    state: Mutex<NavigationState>,
}

#[derive(Default)]
struct NavigationState {
    loaded: HashSet<String>,
    targets: HashMap<String, Value>,
}

impl NavigationState {
    // @cpt-begin:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-navigate
    fn queue_or_deliver(&mut self, label: &str, payload: Value) -> Option<Value> {
        if self.loaded.contains(label) {
            Some(payload)
        } else {
            self.targets.insert(label.to_owned(), payload);
            None
        }
    }

    fn loaded(&mut self, label: &str) -> Option<Value> {
        self.loaded.insert(label.to_owned());
        self.targets.remove(label)
    }

    fn unloaded(&mut self, label: &str) {
        self.loaded.remove(label);
    }
    // @cpt-end:cpt-noter-flow-core-native-surfaces-navigation:p2:inst-navigate
}

impl PendingNavigation {
    fn label(target: &noter_protocol::model::NavTarget) -> &'static str {
        use noter_protocol::model::NavTarget;
        match target {
            NavTarget::Settings { .. } => WindowLabel::Settings.as_str(),
            NavTarget::FirstRun { .. } => WindowLabel::FirstRun.as_str(),
            _ => WindowLabel::Main.as_str(),
        }
    }

    fn emit_or_queue<R: Runtime>(&self, app: &AppHandle<R>, payload: Value) {
        let Ok(target) = serde_json::from_value(payload.clone()) else {
            return;
        };
        let label = Self::label(&target);
        if let Some(payload) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queue_or_deliver(label, payload)
        {
            if let Some(window) = app.get_webview_window(label) {
                let _ = window.emit(noter_protocol::ipc::event_names::NAV_REQUEST, payload);
            }
        }
    }

    fn page_loaded<R: Runtime>(&self, webview: &tauri::Webview<R>) {
        let label = webview.label();
        if let Some(payload) = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .loaded(label)
        {
            let _ = webview.emit(noter_protocol::ipc::event_names::NAV_REQUEST, payload);
        }
    }

    fn page_unloaded(&self, label: &str) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unloaded(label);
    }
}

pub(crate) fn emit_navigation<R: Runtime>(app: &AppHandle<R>, payload: Value) {
    if let Some(pending) = app.try_state::<PendingNavigation>() {
        pending.emit_or_queue(app, payload);
    } else {
        let _ = app.emit(noter_protocol::ipc::event_names::NAV_REQUEST, payload);
    }
}

impl EventEmitter for TauriEvents {
    fn emit(&self, event: &'static str, payload: Value) {
        if let Some(app) = self.0.get() {
            if event == noter_protocol::ipc::event_names::NAV_REQUEST {
                emit_navigation(app, payload);
                return;
            }
            let _ = app.emit(event, payload);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use noter_core::{StreamMsg, SystemClock};
    use noter_protocol::ipc::Sink;
    use noter_protocol::model::{StreamEndReason, WindowLabel};
    use noter_protocol::Seq;
    use std::sync::Mutex;

    #[test]
    fn bundled_mcp_requires_a_file_next_to_the_app_executable() {
        let dir = tempfile::tempdir().unwrap();
        let macos = dir.path().join("Noter.app/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        let exe = macos.join("Noter");
        let mcp = macos.join("noter-mcp");

        assert_eq!(bundled_mcp(&exe), None);
        std::fs::create_dir(&mcp).unwrap();
        assert_eq!(bundled_mcp(&exe), None);
        std::fs::remove_dir(&mcp).unwrap();
        std::fs::write(&mcp, []).unwrap();
        assert_eq!(bundled_mcp(&exe), Some(mcp));
    }

    #[test]
    fn startup_setup_target_follows_persisted_setup_completion() {
        use noter_protocol::ipc::{CoreApi, NativeSurface};
        use noter_protocol::model::{NavTarget, SetupStep, StepArgs, StepState};
        use noter_protocol::NoArgs;

        let dir = tempfile::tempdir().unwrap();
        let open = || {
            Core::open(
                dir.path(),
                CoreDeps::new(Arc::new(SystemClock), Arc::new(NoEvents)),
            )
            .unwrap()
        };
        let core = open();
        let ctx = CommandCtx {
            caller: Caller::Native {
                surface: NativeSurface::Menu,
            },
        };
        tauri::async_runtime::block_on(async {
            assert_eq!(
                startup_setup_target(&core).await.unwrap(),
                Some(NavTarget::FirstRun { step: None })
            );
            for step in [
                SetupStep::Welcome,
                SetupStep::Models,
                SetupStep::Permissions,
                SetupStep::CallDisplay,
                SetupStep::AudioStorage,
                SetupStep::Assistants,
            ] {
                core.setup_set_step(
                    &ctx,
                    StepArgs {
                        step,
                        state: StepState::Done,
                    },
                )
                .await
                .unwrap();
            }
            assert!(core.setup_status(&ctx, NoArgs {}).await.unwrap().complete);
            assert_eq!(startup_setup_target(&core).await.unwrap(), None);
        });
        drop(core);
        let restored = open();
        assert_eq!(
            tauri::async_runtime::block_on(startup_setup_target(&restored)).unwrap(),
            None
        );
    }

    #[test]
    fn navigation_waits_for_the_target_webview_to_finish_loading() {
        let mut state = NavigationState::default();
        let target = serde_json::json!({ "type": "today" });

        assert_eq!(
            state.queue_or_deliver(WindowLabel::Main.as_str(), target.clone()),
            None
        );
        assert_eq!(
            state.loaded(WindowLabel::Main.as_str()),
            Some(target.clone())
        );
        assert_eq!(
            state.queue_or_deliver(WindowLabel::Main.as_str(), target.clone()),
            Some(target)
        );
    }

    #[test]
    fn navigation_load_completion_only_drains_its_own_window() {
        let mut state = NavigationState::default();
        let main = serde_json::json!({ "type": "today" });
        let settings = serde_json::json!({ "type": "settings", "pane": "privacy" });
        state.queue_or_deliver(WindowLabel::Main.as_str(), main.clone());
        state.queue_or_deliver(WindowLabel::Settings.as_str(), settings.clone());

        assert_eq!(state.loaded(WindowLabel::Settings.as_str()), Some(settings));
        assert_eq!(state.loaded(WindowLabel::Main.as_str()), Some(main));
    }

    #[test]
    fn a_recreated_window_waits_for_its_new_page_load() {
        let mut state = NavigationState::default();
        let target = serde_json::json!({ "type": "today" });
        state.loaded(WindowLabel::Main.as_str());
        state.unloaded(WindowLabel::Main.as_str());

        assert_eq!(
            state.queue_or_deliver(WindowLabel::Main.as_str(), target.clone()),
            None
        );
        assert_eq!(state.loaded(WindowLabel::Main.as_str()), Some(target));
    }

    #[test]
    fn notification_navigation_is_queued_for_a_new_main_window() {
        let app = tauri::test::mock_builder()
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        app.manage(PendingNavigation::default());

        crate::surfaces::notification_clicked(
            app.handle(),
            noter_protocol::model::NavTarget::Today,
        );

        let pending = app.state::<PendingNavigation>();
        let state = pending.state.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(
            state.targets.get(WindowLabel::Main.as_str()),
            Some(&serde_json::json!({ "type": "today" }))
        );
    }

    struct NoEvents;

    impl EventEmitter for NoEvents {
        fn emit(&self, _: &'static str, _: Value) {}
    }

    #[derive(Debug, Clone, PartialEq)]
    enum TestMsg {
        Ended { seq: Seq, reason: StreamEndReason },
    }

    impl StreamMsg for TestMsg {
        fn set_seq(&mut self, seq: Seq) {
            match self {
                Self::Ended { seq: current, .. } => *current = seq,
            }
        }

        fn ended(reason: StreamEndReason) -> Option<Self> {
            Some(Self::Ended {
                seq: Seq(0),
                reason,
            })
        }
    }

    #[test]
    fn cli_lookup_uses_private_home_and_system_install_order_then_path_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let private = home.join(".local/bin");
        let claude = home.join(".claude/local");
        let homebrew = temp.path().join("homebrew");
        let system = temp.path().join("system");
        for dir in [&private, &claude, &homebrew, &system] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("codex"), "test placeholder").unwrap();
        }
        let system_dirs = [homebrew.clone(), system.clone()];
        assert_eq!(
            find_cli_in(&home, "codex", &system_dirs),
            private.join("codex")
        );
        std::fs::remove_file(private.join("codex")).unwrap();
        assert_eq!(
            find_cli_in(&home, "codex", &system_dirs),
            claude.join("codex")
        );
        std::fs::remove_file(claude.join("codex")).unwrap();
        assert_eq!(
            find_cli_in(&home, "codex", &system_dirs),
            homebrew.join("codex")
        );
        std::fs::remove_file(homebrew.join("codex")).unwrap();
        assert_eq!(
            find_cli_in(&home, "codex", &system_dirs),
            system.join("codex")
        );
        std::fs::remove_file(system.join("codex")).unwrap();
        assert_eq!(
            find_cli_in(&home, "codex", &[]),
            std::path::PathBuf::from("codex")
        );
    }

    #[test]
    fn page_load_and_destroy_callbacks_end_subscriptions_as_unsubscribed() {
        let dir = tempfile::tempdir().unwrap();
        let core = Arc::new(
            Core::open(
                dir.path(),
                CoreDeps::new(Arc::new(SystemClock), Arc::new(NoEvents)),
            )
            .unwrap(),
        );
        let hub = core.stream_hub::<TestMsg>(None);
        let page_messages = Arc::new(Mutex::new(Vec::new()));
        let sink_messages = page_messages.clone();
        hub.subscribe(
            "call_1",
            Some(WindowLabel::Main),
            Sink::new(move |message| {
                sink_messages.lock().unwrap().push(message);
                true
            }),
            || Ok(()),
        )
        .unwrap();
        let destroyed_messages = Arc::new(Mutex::new(Vec::new()));
        let sink_messages = destroyed_messages.clone();
        hub.subscribe(
            "call_1",
            Some(WindowLabel::CallScreen),
            Sink::new(move |message| {
                sink_messages.lock().unwrap().push(message);
                true
            }),
            || Ok(()),
        )
        .unwrap();
        let booted = Booted(Ok(core));

        page_load_started(WindowLabel::Main.as_str(), Some(&booted));
        window_destroyed(WindowLabel::CallScreen.as_str(), Some(&booted));

        assert!(matches!(
            page_messages.lock().unwrap().last(),
            Some(TestMsg::Ended {
                reason: StreamEndReason::Unsubscribed,
                ..
            })
        ));
        assert!(matches!(
            destroyed_messages.lock().unwrap().last(),
            Some(TestMsg::Ended {
                reason: StreamEndReason::Unsubscribed,
                ..
            })
        ));
    }
}
