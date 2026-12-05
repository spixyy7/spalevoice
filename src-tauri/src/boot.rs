//! THE LAUNCH SEQUENCE — the lifecycle half of `src/main/index.ts`.
//!
//! The ORDER here is the Electron one, and it is deliberate at every step:
//!
//!   1. crash handlers, before anything else can throw — an uncaught exception
//!      during startup is exactly the crash nobody ever sees, because the app
//!      dies before it has a window to say so with;
//!   2. the splash, so it is on screen while everything below is constructed;
//!   3. the engine, because the recorder is the app;
//!   4. the tray, the hotkeys and the foreground tracker;
//!   5. the watchers — the fullscreen suppressor and the monitor layout;
//!   6. and only then the one window that gets the foreground: setup on a first
//!      run, Settings otherwise.

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Everything the engine window needs wired to it.
///
/// A function rather than a block because it has to be done TWICE — once for the
/// window created at launch, and again for the one that replaces it after a
/// crash. It used to be inline, so the replacement got the watchdog but not the
/// death handler, and a second crash was reported and never revived: the
/// microphone gone, the hotkey still working, nothing transcribing until a
/// restart. Which is precisely the silent failure this code exists to prevent.
pub fn create_engine(app: &AppHandle, first: bool) -> tauri::Result<()> {
    if app.get_webview_window("engine").is_some() {
        return Ok(());
    }
    let engine = WebviewWindowBuilder::new(
        app,
        "engine",
        WebviewUrl::App("index.html?role=engine".into()),
    )
    // The injector's foreground tracker skips any window with this title.
    .title("SpaleVoice")
    .inner_size(320.0, 200.0)
    .visible(false)
    .skip_taskbar(true)
    .initialization_script(crate::bridge::INIT)
    .on_navigation(crate::bridge::navigation_allowed)
    .on_new_window(|url, _| {
        crate::logline(&format!("[security] window.open refused: {url}"));
        tauri::webview::NewWindowResponse::Deny
    })
    .build()?;

    // The one thing the SpaleStudio port never needed. Without it WebView2 puts
    // its own permission prompt in front of a window that has no visible
    // surface, and dictation never starts.
    crate::mic::allow_microphone(&engine);

    // The recorder dying is the failure that matters most: the microphone goes
    // with it and dictation simply stops working, silently, until a restart. So
    // it is watched, and brought back.
    let handle = app.clone();
    engine.on_window_event(move |e| {
        if let tauri::WindowEvent::Destroyed = e {
            let h = handle.clone();
            std::thread::spawn(move || {
                // Delayed for the same reason a crash report is: if this was the
                // app shutting down, there is nothing to rebuild.
                std::thread::sleep(std::time::Duration::from_secs(3));
                if crate::crash::is_quitting() {
                    return;
                }
                crate::logline("[engine] the recorder died — bringing it back");
                crate::crash::renderer_gone("engine", "destroyed", 0);
                let _ = create_engine(&h, false);
            });
        }
    });

    if first {
        crate::logline("[engine] renderer window created");
    }
    Ok(())
}

/// Everything that happens once, at launch.
pub fn run(app: &AppHandle) {
    // Before anything else can throw.
    crate::crash::install_crash_handlers();

    crate::config::load();
    // Everything that has to be told what the settings say before the first
    // dictation: output.rs keeps its own copy, and the Run key follows the
    // setting on EVERY launch so an update that moved the executable does not
    // leave it pointing at a file that is gone.
    crate::dispatch::sync_output_settings();
    crate::startup::apply_from_settings();
    crate::relay::set_dictation_lang(app, &crate::config::lang());
    crate::relay::set_paused(
        app,
        crate::config::settings()
            .get("paused")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    );

    // Splash FIRST, so it is on screen while everything below is constructed. It
    // dismisses itself once the engine reports ready, or on its own timeout.
    crate::splash::open(app);

    if let Err(e) = create_engine(app, true) {
        crate::logline(&format!("[boot] the engine window could not be created: {e}"));
    }

    if crate::config::settings()
        .get("cloudEnabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
    {
        let _ = crate::bubble::open(app);
    }

    crate::tray::apply(app);
    crate::relay::register_all_hotkeys(app);
    crate::inject::start_foreground_tracking();

    start_fullscreen_watch();
    start_display_watch(app);
    wire_model_progress(app);

    // A first run gets the setup window; everything else gets Settings. Both
    // want the foreground and only one of them can have it.
    if crate::panels::needs_onboarding() {
        crate::logline("[onboarding] first run — opening setup");
        let _ = crate::panels::open_onboarding(app, None);
    } else if std::env::args().any(|a| a == "--minimized") {
        // The user's own instruction: `--minimized` is passed only by the login
        // item when "launch minimized" is on. Opening a window over their
        // desktop every morning would be overriding a setting with a preference
        // of ours.
        crate::logline("[startup] launched minimized — staying in the tray");
    } else {
        // THE WINDOW OPENS ON EVERY START, NOT JUST THE BUBBLE. An ordinary
        // launch used to put up a floating bubble and a tray icon and nothing
        // else, so the program was running with no visible way in: what is the
        // model, what has it cost, is it even listening. The bubble answers none
        // of that.
        //
        // After the splash, not under it — the plate is always-on-top and
        // opaque, so opening straight away put the first thing anybody sees
        // behind a rectangle for the second or so it lingers.
        let handle = app.clone();
        crate::splash::when_gone(app, move || {
            let _ = crate::panels::open_settings(&handle);
        });
    }

}

/// Pause-on-fullscreen: suppress dictation while a fullscreen app or game is
/// foreground. It does NOT change the persisted `paused` setting — someone who
/// alt-tabs out of a game should find the app exactly as they left it.
fn start_fullscreen_watch() {
    std::thread::spawn(|| loop {
        std::thread::sleep(std::time::Duration::from_secs(3));
        let on = crate::config::settings()
            .get("pauseOnFullscreen")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        crate::relay::set_fullscreen_paused(on && crate::inject::foreground_is_fullscreen());
    });
}

/// What a second launch does: open Settings on the FIRST instance rather than
/// starting a second recorder against the same microphone and the same hotkey.
pub fn second_instance(app: &AppHandle) {
    crate::logline("[boot] a second instance handed over");
    let _ = crate::panels::open_settings(app);
}

/// A monitor plugged in while Settings is open must appear in the picker, and
/// one unplugged must stop being offered — and the bubble parked on it has to
/// come back.
///
/// Electron had `screen.on('display-added' | 'display-removed' |
/// 'display-metrics-changed')`. Tauri exposes no such event, so the list is
/// polled and compared. Three seconds is slower than an event and completely
/// invisible: replugging a monitor is not something anybody does twice a minute,
/// and the alternative is a picker that lies until the window is reopened.
///
/// The Electron version waited 300 ms after its event before reading the layout,
/// because Windows fires those mid-rearrange and reading while it is still
/// settling parks the bubble using stale bounds. A poll has the same hazard —
/// it can land in the middle of a rearrange — so the change has to be seen
/// TWICE before it is acted on.
fn start_display_watch(app: &AppHandle) {
    let handle = app.clone();
    std::thread::spawn(move || {
        let mut known = fingerprint(&handle);
        let mut pending: Option<String> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let now = fingerprint(&handle);
            if now == known {
                pending = None;
                continue;
            }
            // Seen once: remember it and look again, in case the layout is still
            // moving.
            if pending.as_ref() != Some(&now) {
                pending = Some(now);
                continue;
            }
            known = now;
            pending = None;
            crate::logline("[displays] the monitor layout changed");
            crate::bubble::ensure_on_screen(&handle);
            if let Some(e) = handle.try_state::<std::sync::Arc<crate::events::Events>>() {
                e.emit_to(
                    crate::panels::SETTINGS,
                    "displays:changed",
                    crate::bubble::list_displays(&handle),
                );
            }
        }
    });

    fn fingerprint(app: &AppHandle) -> String {
        let mons = app.available_monitors().unwrap_or_default();
        mons.iter()
            .map(|m| {
                let p = m.position();
                let s = m.size();
                format!("{},{},{},{},{}", p.x, p.y, s.width, s.height, m.scale_factor())
            })
            .collect::<Vec<_>>()
            .join("|")
    }
}

/// The model panel's progress bar.
///
/// `localmodel.rs` knows nothing about Tauri on purpose — it reports through a
/// callback so it stays testable. This is the one place that turns those reports
/// into the `models:changed` the settings window listens for. Without it the
/// download bar sits at 0% for the whole of a 1.5 GB download, which reads as a
/// download that never started.
fn wire_model_progress(app: &AppHandle) {
    let handle = app.clone();
    crate::localmodel::on_change(move |rows| {
        if let Some(e) = handle.try_state::<std::sync::Arc<crate::events::Events>>() {
            e.emit_to(crate::panels::SETTINGS, "models:changed", rows);
        }
    });
    // Now that the panel can be told: load what the last walk found, look
    // through the computer, and ask the repository what is new — all off this
    // thread, so the panel's first paint is the right answer.
    crate::localmodel::boot();
}
