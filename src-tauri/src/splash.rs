//! The launch plate — `src/main/splash-window.ts`.
//!
//! A frameless, transparent, centred window shown for the second it takes the
//! hidden engine renderer to boot and take the microphone. It is the only moment
//! SpaleVoice — a tray utility you otherwise never see — gets to introduce
//! itself.
//!
//! THE PHASES ARE REAL, and `ready` and `dismiss` are two events on purpose.
//! `boot` → `engine` (the renderer loaded) → `ready` (the engine reported it has
//! the microphone) → `dismiss`. The engine usually reports ready at ~250 ms
//! while the plate is held until `MIN_VISIBLE_MS`, so a renderer told they were
//! one signal would fade out early and then sit invisible for half a second.
//!
//! Every timing here is a rule with a failure behind it:
//!   * MIN_VISIBLE_MS — a window that appears and vanishes reads as a glitch,
//!     not as a launch.
//!   * MAX_VISIBLE_MS — the backstop, not a budget. A COLD first launch was
//!     measured taking over five seconds to mount the engine, and a cap that
//!     fires during a healthy boot is WORSE than a splash that lingers: the
//!     plate vanishes and the app becomes usable a second later, which reads as
//!     a crash.
//!   * FADE_OUT_MS — time for the renderer's own exit animation to play before
//!     the window is destroyed.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "splash";

/// The artwork is drawn INSIDE these bounds — a transparent window clips any
/// shadow or glow that reaches past its edge into a grey square.
const WIDTH: f64 = 440.0;
const HEIGHT: f64 = 280.0;

const MIN_VISIBLE_MS: u64 = 900;
const MAX_VISIBLE_MS: u64 = 9000;
const FADE_OUT_MS: u64 = 260;

struct State {
    phase: &'static str,
    shown_at: f64,
    closing: bool,
    dismiss_armed: bool,
    /// Queued to run once the plate is off the screen.
    after: Vec<Box<dyn FnOnce() + Send>>,
    open: bool,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(State {
            phase: "boot",
            shown_at: 0.0,
            closing: false,
            dismiss_armed: false,
            after: Vec::new(),
            open: false,
        })
    })
}

/// Should a splash be shown at all for this launch?
///
/// An app that starts hidden at login must not flash a window in your face.
fn suppressed() -> bool {
    let s = crate::config::settings();
    if s.get("showSplash").and_then(serde_json::Value::as_bool) == Some(false) {
        return true;
    }
    if s.get("launchMinimized").and_then(serde_json::Value::as_bool) == Some(true) {
        return true;
    }
    // The flags Windows passes when it auto-starts us at sign-in.
    std::env::args().any(|a| a == "--hidden" || a == "--autostart")
}

/// The interface language, as one of the three codes the renderer knows.
/// Anything else — a hand-edited file, a language added later — is English,
/// which is what the renderer would fall back to anyway; it is narrowed here
/// because the value goes into a URL.
fn ui_lang() -> &'static str {
    lang_code(crate::config::settings().get("uiLanguage").and_then(serde_json::Value::as_str))
}

fn lang_code(stored: Option<&str>) -> &'static str {
    match stored {
        Some("sr") => "sr",
        Some("zh") => "zh",
        _ => "en",
    }
}

/// Create and show the splash. No-op if suppressed or already open.
pub fn open(app: &AppHandle) {
    if suppressed() {
        crate::logline("[splash] suppressed for this launch");
        return;
    }
    if app.get_webview_window(LABEL).is_some() {
        return;
    }
    {
        let mut s = state().lock().unwrap();
        s.closing = false;
        s.phase = "boot";
        s.dismiss_armed = false;
        s.open = true;
    }

    // Centre on the display the cursor is on, not always the primary one.
    let (x, y) = centred(app);
    let theme = crate::config::resolved_theme();
    // The language rides in on the URL for the same reason the theme does: the
    // plate paints before it could ask, and it is on screen for one second. It
    // used to greet everybody in English, in a program whose whole interface
    // they had set to Serbian.
    let lang = ui_lang();

    let built = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App(format!("index.html?role=splash&theme={theme}&lang={lang}").into()),
    )
    // The injector's foreground tracker skips this title.
    .title("SpaleVoice")
    .inner_size(WIDTH, HEIGHT)
    .position(x, y)
    .decorations(false)
    .transparent(true)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .shadow(false)
    // Never steal focus, same rule as the bubble.
    .focusable(false)
    .visible(false)
    .initialization_script(crate::bridge::INIT)
    .on_navigation(crate::bridge::navigation_allowed)
    .on_new_window(|url, _| {
        crate::logline(&format!("[security] window.open refused: {url}"));
        tauri::webview::NewWindowResponse::Deny
    })
    // SHOWN WHEN THE PLATE HAS PAINTED, not when the window exists.
    //
    // This is a transparent window, so an unpainted one is not a grey rectangle
    // — it is nothing at all, sitting over whatever is behind it and eating the
    // first part of its own entrance animation. Waiting costs nothing visually
    // and buys the whole fade-in. `MIN_VISIBLE_MS` is measured from here, so the
    // plate is still on screen just as long once it is up.
    .on_page_load(|win, payload| {
        if payload.event() == tauri::webview::PageLoadEvent::Finished {
            let _ = win.show();
            state().lock().unwrap().shown_at = crate::core::now_ms();
        }
    })
    .build();

    let Ok(w) = built else {
        crate::logline("[splash] could not be created — carrying on without it");
        state().lock().unwrap().open = false;
        return;
    };

    // Every window gets the permission handler, not just the engine — see mic.rs.
    crate::mic::allow_microphone(&w);
    // `focusable(false)` stops it TAKING focus, but a click still lands on the
    // window. A decorative plate must never eat a click aimed at the editor
    // underneath it.
    let _ = w.set_ignore_cursor_events(true);
    // The show happens in on_page_load above. A plate that never loads is
    // covered by the MAX_VISIBLE_MS backstop, which destroys it either way.
    // Replay the current phase: the engine can finish booting before the splash
    // has painted, in which case `ready` already fired and nobody heard it.
    let current = state().lock().unwrap().phase;
    set_phase(app, current);

    // Backstop: no matter what happens upstream, the plate is gone by MAX.
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(MAX_VISIBLE_MS));
        if handle.get_webview_window(LABEL).is_some() && !state().lock().unwrap().closing {
            crate::logline("[splash] never got a ready signal — dismissing on the timeout");
            close(&handle);
        }
    });
}

fn centred(app: &AppHandle) -> (f64, f64) {
    let mon = app
        .cursor_position()
        .ok()
        .and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(m) = mon else { return (100.0, 100.0) };
    let s = m.scale_factor();
    let wa = m.work_area();
    let (wx, wy) = (wa.position.x as f64 / s, wa.position.y as f64 / s);
    let (ww, wh) = (wa.size.width as f64 / s, wa.size.height as f64 / s);
    ((wx + (ww - WIDTH) / 2.0).round(), (wy + (wh - HEIGHT) / 2.0).round())
}

/// Report honest progress to the splash. Reaching `ready` schedules the dismiss.
pub fn set_phase(app: &AppHandle, next: &'static str) {
    state().lock().unwrap().phase = next;
    crate::logline(&format!("[splash] phase: {next}"));
    if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
        events.emit_to(LABEL, "splash:phase", serde_json::json!(next));
    }
    if next == "ready" {
        schedule_dismiss(app);
    }
}

/// Dismiss once the engine is up, but not before the window has been on screen
/// long enough to read as intentional.
fn schedule_dismiss(app: &AppHandle) {
    let wait = {
        let mut s = state().lock().unwrap();
        if s.closing || s.dismiss_armed || !s.open {
            return;
        }
        s.dismiss_armed = true;
        let elapsed = if s.shown_at > 0.0 {
            crate::core::now_ms() - s.shown_at
        } else {
            0.0
        };
        (MIN_VISIBLE_MS as f64 - elapsed).max(0.0) as u64
    };
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(wait));
        state().lock().unwrap().dismiss_armed = false;
        close(&handle);
    });
}

/// Let the renderer play its fade-out, then destroy the window. Idempotent.
pub fn close(app: &AppHandle) {
    {
        let mut s = state().lock().unwrap();
        if s.closing {
            return;
        }
        s.closing = true;
    }
    let Some(w) = app.get_webview_window(LABEL) else {
        drain(app);
        return;
    };
    // `dismiss`, NOT `ready` — see the module header.
    if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
        events.emit_to(LABEL, "splash:phase", serde_json::json!("dismiss"));
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(FADE_OUT_MS));
        let _ = w.destroy();
        state().lock().unwrap().open = false;
        // Only now is the screen actually clear.
        drain(&handle);
    });
}

/// Do this when the splash is gone — immediately, if it was never up.
///
/// The plate sits above everything and is opaque, so anything opened while it is
/// showing spends the first second of the program's life with a decorative
/// rectangle parked over its middle. That was harmless until the settings window
/// began opening on every launch.
pub fn when_gone(app: &AppHandle, run: impl FnOnce() + Send + 'static) {
    // Decided BEFORE the task is moved anywhere, so there is exactly one owner
    // on both paths.
    let queue = {
        let s = state().lock().unwrap();
        s.open && app.get_webview_window(LABEL).is_some()
    };
    if queue {
        state().lock().unwrap().after.push(Box::new(run));
    } else {
        // Never up, or already gone: the screen is clear, so this is now.
        run();
    }
}

/// The queued tasks, run in order, with the lock released first — one of them
/// opens the settings window, and building a window while holding this mutex
/// would deadlock the next `when_gone`.
fn drain(_app: &AppHandle) {
    let queued = std::mem::take(&mut state().lock().unwrap().after);
    for run in queued {
        run();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ceiling_is_far_above_the_floor_so_a_healthy_boot_is_never_cut_short() {
        // A cold first launch was measured over five seconds. A ceiling anywhere
        // near the floor would fire during a healthy boot, and the plate
        // vanishing mid-launch reads as a crash.
        assert!(MAX_VISIBLE_MS > MIN_VISIBLE_MS * 5);
        assert!(MAX_VISIBLE_MS >= 9000);
    }

    #[test]
    fn the_fade_is_shorter_than_the_floor_so_the_exit_animation_always_completes() {
        assert!(FADE_OUT_MS < MIN_VISIBLE_MS);
    }

    #[test]
    fn only_a_language_the_plate_can_speak_reaches_its_url() {
        assert_eq!(lang_code(Some("sr")), "sr");
        assert_eq!(lang_code(Some("zh")), "zh");
        assert_eq!(lang_code(Some("en")), "en");
        // Whatever else is in the file, the URL gets a plain two-letter code.
        assert_eq!(lang_code(Some("de")), "en");
        assert_eq!(lang_code(Some("sr&role=settings")), "en");
        assert_eq!(lang_code(None), "en");
    }
}
