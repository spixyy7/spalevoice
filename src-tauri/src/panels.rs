//! The ordinary windows — `windows.ts` and `onboarding-window.ts`.
//!
//! Three roles, one factory. They differ only in size, in whether they carry a
//! system frame, and in what they are open to say:
//!
//!   settings     the rack of switches. THE ONLY ONE WITH A SYSTEM FRAME, and
//!                the only one that is resizable.
//!   popup        the transcript, when outputMode is `popup`.
//!   onboarding   a few questions, asked once.
//!
//! THE THEME RIDES IN ON THE URL, on every one of them. The renderer paints
//! before it could ask for a setting over the bridge, and a window that flashes
//! the wrong ground on every open is a window that looks broken. The native
//! background colour is set to the matching chassis for the same reason.

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Must track `--sv-chassis` in `styles/global.css`.
const CHASSIS_DARK: &str = "#14161A";
const CHASSIS_LIGHT: &str = "#EDEDEA";

pub(crate) fn chassis(theme: &str) -> tauri::window::Color {
    // #RRGGBB → the tuple Tauri wants.
    let hex = if theme == "light" { CHASSIS_LIGHT } else { CHASSIS_DARK };
    let n = u32::from_str_radix(&hex[1..], 16).unwrap_or(0x14_16_1A);
    tauri::window::Color(
        ((n >> 16) & 0xff) as u8,
        ((n >> 8) & 0xff) as u8,
        (n & 0xff) as u8,
        255,
    )
}

/// A rectangle centred on the primary display's work area, clamped so it always
/// fits — a 660 px window on a 768 px laptop screen must not run off the bottom.
pub(crate) fn centred(app: &AppHandle, want_w: f64, want_h: f64, margin: f64) -> (f64, f64, f64, f64) {
    let Some(m) = app.primary_monitor().ok().flatten() else {
        return (want_w, want_h, 100.0, 100.0);
    };
    let s = m.scale_factor();
    let wa = m.work_area();
    let (wx, wy) = (wa.position.x as f64 / s, wa.position.y as f64 / s);
    let (ww, wh) = (wa.size.width as f64 / s, wa.size.height as f64 / s);
    let w = want_w.min(ww - margin);
    let h = want_h.min(wh - margin);
    (
        w,
        h,
        (wx + (ww - w) / 2.0).round(),
        (wy + (wh - h) / 2.0).round(),
    )
}

/// Everything every window here shares: the bridge, the drag shim, and the
/// navigation lock. A window without the last one carries the microphone and
/// the injector to whatever page it is talked into loading.
fn common<'a, R: tauri::Runtime, M: tauri::Manager<R>>(
    b: WebviewWindowBuilder<'a, R, M>,
) -> WebviewWindowBuilder<'a, R, M> {
    b.initialization_script(crate::bridge::INIT)
        .on_navigation(crate::bridge::navigation_allowed)
        .on_new_window(|url, _| {
            crate::logline(&format!("[security] window.open refused: {url}"));
            tauri::webview::NewWindowResponse::Deny
        })
}

/// Build a window with the shared policy applied, then grant it the microphone.
///
/// EVERY window gets the permission handler, not just the engine. Electron set
/// `setPermissionRequestHandler` on the DEFAULT SESSION, which covered all of
/// them at once; WebView2 has no session, only per-webview handlers. Found by
/// running it: Settings calls `getUserMedia` to put real device names in the
/// microphone picker (SettingsApp.tsx:600), and without a handler of its own it
/// got WebView2's "http://tauri.localhost wants to use your microphones"
/// prompt — over a settings page, on every launch, for a permission the app had
/// already been given.
///
pub(crate) fn build_window<R: tauri::Runtime, M: tauri::Manager<R>>(
    b: WebviewWindowBuilder<'_, R, M>,
) -> tauri::Result<tauri::WebviewWindow<R>> {
    let w = common(b)
        // HIDDEN UNTIL THE PAGE HAS LOADED — `show: false` plus
        // `once('ready-to-show')`, which is what every one of these windows did
        // under Electron.
        //
        // Built visible, the empty chassis appears the instant the window
        // exists and sits there, a dark rectangle with nothing in it, until
        // React has mounted and its first bridge call has come back. It reads
        // as a hung window.
        .visible(false)
        .on_page_load(|win, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = win.show();
                let _ = win.set_focus();
            }
        })
        .build()?;
    crate::mic::allow_microphone(&w);

    // THE SAFETY NET, and it is not optional. A page that never finishes
    // loading — a renderer that threw at module scope, a dev server that died
    // mid-request — would otherwise leave a window that exists, holds focus in
    // the taskbar, and cannot be seen. A window nobody can find is worse than a
    // window that is briefly empty, so after four seconds it is shown anyway.
    let late = w.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(4));
        if !late.is_visible().unwrap_or(true) {
            crate::logline(&format!(
                "[window] {} never finished loading — showing it anyway",
                late.label()
            ));
            let _ = late.show();
        }
    });
    Ok(w)
}

pub(crate) fn raise(w: &WebviewWindow) {
    if w.is_minimized().unwrap_or(false) {
        let _ = w.unminimize();
    }
    let _ = w.show();
    let _ = w.set_focus();
}

// ─── Settings ────────────────────────────────────────────────────────────────

pub const SETTINGS: &str = "settings";

/// The size the settings window opens at, and the smallest it can be dragged
/// to. `settings.css` folds the rail to icons under 680 px of width, so the
/// opening size has to be above that and the minimum may be below it.
const SETTINGS_SIZE: (f64, f64) = (780.0, 640.0);
const SETTINGS_MIN: (f64, f64) = (520.0, 480.0);

/// Open, or raise, the settings window.
///
/// The ONLY window in the app that keeps its system frame. Everything else here
/// draws its own header — but Settings is a real, resizable, resident window
/// that people leave open, and taking its frame away would take the Windows
/// snap layouts with it.
pub fn open_settings(app: &AppHandle) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(SETTINGS) {
        raise(&w);
        return Ok(());
    }
    let theme = crate::config::resolved_theme();
    build_window(
        WebviewWindowBuilder::new(
            app,
            SETTINGS,
            WebviewUrl::App(format!("index.html?role=settings&theme={theme}").into()),
        )
        .title("SpaleVoice \u{2014} Settings")
        // Wide enough for the rail with its words AND a page beside it. Below
        // 680 the rail folds to icons (settings.css), so the minimum is what a
        // page needs on its own: a label, and a control next to it.
        .inner_size(SETTINGS_SIZE.0, SETTINGS_SIZE.1)
        .min_inner_size(SETTINGS_MIN.0, SETTINGS_MIN.1)
        .background_color(chassis(&theme)),
    )?;
    Ok(())
}

/// Every window this app owns closes when asked to. Kept as a test over the sources rather than a promise in a comment:
/// a close handler that refuses is one line, and it is exactly the line that
/// came back once already.
#[cfg(test)]
mod no_window_refuses_to_close {
    #[test]
    fn nothing_prevents_a_close() {
        let needle = ["prevent", "_close("].concat();
        for (name, src) in [
            ("panels.rs", include_str!("panels.rs")),
            ("boot.rs", include_str!("boot.rs")),
            ("main.rs", include_str!("main.rs")),
            ("splash.rs", include_str!("splash.rs")),
            ("relay.rs", include_str!("relay.rs")),
        ] {
            assert!(!src.contains(&needle), "{name} refuses to close a window");
        }
    }
}

// ─── The transcript popup ────────────────────────────────────────────────────

pub const POPUP: &str = "popup";

/// Open, or reuse, the small frameless transcript popup showing `text`.
///
/// A reused window keeps whatever theme it was born with — the chassis colour is
/// native and set at creation. If the person has since switched, the window is
/// thrown away and a fresh one built rather than showing a transcript in the
/// wrong ground.
pub fn open_popup(app: &AppHandle, text: &str) -> tauri::Result<()> {
    let theme = crate::config::resolved_theme();
    if let Some(w) = app.get_webview_window(POPUP) {
        let born = w.title().unwrap_or_default();
        if born.ends_with(&theme) {
            push_popup_text(app, text);
            raise(&w);
            return Ok(());
        }
        let _ = w.destroy();
    }
    let (width, height, x, y) = centred(app, 420.0, 240.0, 0.0);
    let w = build_window(
        WebviewWindowBuilder::new(
            app,
            POPUP,
            WebviewUrl::App(format!("index.html?role=popup&theme={theme}").into()),
        )
        // The theme is carried in the title so a reuse can tell what this window
        // was born with; it is never shown, the window is frameless.
        .title(format!("SpaleVoice \u{2014} Transcript \u{2014} {theme}"))
        .inner_size(width, height)
        .position(x, y)
        .decorations(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .background_color(chassis(&theme))
        .visible(false),
    )?;

    // The transcript is pushed once the page can receive it. The window shows
    // itself on page load (build_window); this only has to make sure the text is
    // waiting when the renderer asks, so it is sent on a short delay AND left in
    // the slot `popupText` reads.
    let handle = app.clone();
    let body = text.to_string();
    std::thread::spawn(move || {
        // Pushed more than once, at widening gaps. The window shows itself when
        // the PAGE has loaded, but React mounts and subscribes a beat after
        // that — and this is the one window whose whole content arrives by
        // event, so a push that lands in the gap shows an empty popup with no
        // second chance. Setting the same transcript twice costs nothing.
        for wait in [120u64, 300, 700] {
            std::thread::sleep(std::time::Duration::from_millis(wait));
            push_popup_text(&handle, &body);
        }
    });
    let _ = w;
    Ok(())
}

fn push_popup_text(app: &AppHandle, text: &str) {
    if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
        events.emit_to(POPUP, "popup:text", serde_json::json!(text));
    }
}

pub fn close_popup(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(POPUP) {
        let _ = w.destroy();
    }
}

// ─── AI control ──────────────────────────────────────────────────────────────

pub const AGENT: &str = "agent";

/// Room for the pill at its widest, the bubble under it, and their shadow. The
/// pill is drawn inside and centred, so it can change size without the window
/// moving, which would show as a jump.
const AGENT_SIZE: (f64, f64) = (620.0, 250.0);

/// Opening and closing come from several threads (the helper's lines, the key,
/// a setting). Two openings at once made two windows with one name, and the one
/// nobody could reach any more stayed on the screen.
static AGENT_WINDOW: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A point on the screen the pill should open on.
static AGENT_AT: std::sync::Mutex<Option<(f64, f64)>> = std::sync::Mutex::new(None);

/// What of the pill's window is there, as the page said it last.
static AGENT_SHAPE: std::sync::Mutex<Vec<[f64; 4]>> = std::sync::Mutex::new(Vec::new());

pub fn place_agent(at: Option<(f64, f64)>) {
    *AGENT_AT.lock().unwrap() = at;
}

/// AI control's pill, at the top middle of the screen the app is on.
///
/// IT NEVER TAKES THE KEYBOARD. It opens while the person may be typing in
/// another app, and an Enter meant for that app must not answer a question
/// here. `focusable(false)` is what keeps it so: buttons answer to the mouse
/// and the window is never the active one.
pub fn open_agent(app: &AppHandle) -> tauri::Result<()> {
    let _one = AGENT_WINDOW.lock().unwrap();
    let at = *AGENT_AT.lock().unwrap();
    let screen = at
        .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    // Physical throughout: logical positions mean another screen's scale when
    // the screens differ.
    let spot = screen.map(|m| {
        let (s, wa) = (m.scale_factor(), m.work_area());
        let size = tauri::PhysicalSize::new((AGENT_SIZE.0 * s).round() as u32, (AGENT_SIZE.1 * s).round() as u32);
        let x = wa.position.x + (wa.size.width as i32 - size.width as i32) / 2;
        (tauri::PhysicalPosition::new(x, wa.position.y), size)
    });
    if let Some(w) = app.get_webview_window(AGENT) {
        // Still open from the request before, perhaps on another screen.
        if let Some((pos, size)) = spot.filter(|(p, _)| w.outer_position().is_ok_and(|now| now != *p)) {
            let _ = w.set_position(pos);
            let _ = w.set_size(size);
            cut(&w, &AGENT_SHAPE.lock().unwrap());
        }
        return Ok(());
    }
    let theme = crate::config::resolved_theme();
    let w = common(
        WebviewWindowBuilder::new(
            app,
            AGENT,
            WebviewUrl::App(format!("index.html?role=agent&theme={theme}").into()),
        )
        .title("SpaleVoice \u{2014} AI control")
        .inner_size(AGENT_SIZE.0, AGENT_SIZE.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .focusable(false),
    )
    .visible(false)
    .on_page_load(|win, payload| {
        if payload.event() == tauri::webview::PageLoadEvent::Finished {
            let _ = win.show();
        }
    })
    .build()?;
    if let Some((pos, size)) = spot {
        let _ = w.set_position(pos);
        let _ = w.set_size(size);
    }
    no_title_bar(&w);
    cut(&w, &[]);
    Ok(())
}

/// Keep only these rectangles of the pill's window, with room for the shadow.
/// The rest of it is not there at all, to the eye or to the mouse: see-through
/// alone would still swallow clicks meant for the browser tabs behind it.
pub fn cut_agent(app: &AppHandle, rects: &[[f64; 4]]) {
    if let Some(w) = app.get_webview_window(AGENT) {
        *AGENT_SHAPE.lock().unwrap() = rects.to_vec();
        cut(&w, rects);
    }
}

#[cfg(windows)]
fn cut(w: &WebviewWindow, rects: &[[f64; 4]]) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_OR};
    const SHADOW: f64 = 14.0;
    let Ok(hwnd) = w.hwnd() else { return };
    let s = w.scale_factor().unwrap_or(1.0);
    unsafe {
        let all = CreateRectRgn(0, 0, 0, 0);
        for [x, y, width, height] in rects {
            let px = |v: f64| (v * s).round() as i32;
            let one = CreateRectRgn(
                px(x - SHADOW), px(y - SHADOW), px(x + width + SHADOW), px(y + height + SHADOW),
            );
            CombineRgn(Some(all), Some(all), Some(one), RGN_OR);
            let _ = DeleteObject(one.into());
        }
        // Windows owns the region from here.
        SetWindowRgn(HWND(hwnd.0 as *mut _), Some(all), true);
    }
}

#[cfg(not(windows))]
fn cut(_: &WebviewWindow, _: &[[f64; 4]]) {}

/// A window without decorations still has the style of one with a title bar,
/// and when a window is cut to a shape, Windows draws that bar itself, the old
/// way: it came up as a light strip behind the pill. The style comes back with
/// every change (showing the window is one), so it is taken out of each change
/// on its way, and the messages that draw a frame are answered with nothing.
#[cfg(windows)]
fn no_title_bar(w: &WebviewWindow) {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::*;
    // Not in any header: the theme's own "draw the caption" and "draw the frame".
    const WM_NCUAHDRAWCAPTION: u32 = 0xAE;
    const WM_NCUAHDRAWFRAME: u32 = 0xAF;
    const FRAME: u32 = WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;

    unsafe extern "system" fn quiet(h: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, _: usize) -> LRESULT {
        match msg {
            WM_NCPAINT | WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => LRESULT(0),
            WM_NCACTIVATE => LRESULT(1),
            WM_STYLECHANGING if w.0 as i32 == GWL_STYLE.0 => {
                let out = unsafe { DefSubclassProc(h, msg, w, l) };
                // SAFETY: this message carries one, and it is there to be changed.
                let style = unsafe { &mut (*(l.0 as *mut STYLESTRUCT)).styleNew };
                *style = *style & !FRAME | WS_POPUP.0;
                out
            }
            _ => unsafe { DefSubclassProc(h, msg, w, l) },
        }
    }

    let window = w.clone();
    // Only the thread a window belongs to may do this.
    let _ = w.run_on_main_thread(move || {
        let Ok(hwnd) = window.hwnd() else { return };
        let hwnd = HWND(hwnd.0 as *mut _);
        unsafe {
            let _ = SetWindowSubclass(hwnd, Some(quiet), 1, 0);
            SetWindowLongPtrW(hwnd, GWL_STYLE, GetWindowLongPtrW(hwnd, GWL_STYLE));
            let _ = SetWindowPos(
                hwnd, None, 0, 0, 0, 0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    });
}

#[cfg(not(windows))]
fn no_title_bar(_: &WebviewWindow) {}

pub fn close_agent(app: &AppHandle) {
    let _one = AGENT_WINDOW.lock().unwrap();
    if let Some(w) = app.get_webview_window(AGENT) {
        // Out of sight first: its parts are taken down one after the other.
        cut(&w, &[]);
        let _ = w.hide();
        let _ = w.destroy();
    }
}

// ─── Onboarding ──────────────────────────────────────────────────────────────

pub const ONBOARDING: &str = "onboarding";

/// Has this install been through setup?
///
/// Deliberately a stored flag rather than "is there a key", so skipping the key
/// does not mean being asked again on every launch.
pub fn needs_onboarding() -> bool {
    crate::config::settings()
        .get("onboarded")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
}

/// A few questions, asked once, in the order they depend on each other.
///
/// A real window rather than a page inside Settings: Settings is a rack of
/// switches for someone who already knows what the app is, and dropping a new
/// person into it is how a good tool reads as complicated.
pub fn open_onboarding(app: &AppHandle, step: Option<&str>) -> tauri::Result<()> {
    if let Some(w) = app.get_webview_window(ONBOARDING) {
        if let Some(step) = step {
            if let Some(events) = app.try_state::<std::sync::Arc<crate::events::Events>>() {
                events.emit_to(ONBOARDING, "onboarding:goto", serde_json::json!(step));
            }
        }
        raise(&w);
        return Ok(());
    }
    let theme = crate::config::resolved_theme();
    let (width, height, x, y) = centred(app, 760.0, 640.0, 80.0);
    let step_q = step
        .map(|s| format!("&step={}", urlencode(s)))
        .unwrap_or_default();
    build_window(
        WebviewWindowBuilder::new(
            app,
            ONBOARDING,
            WebviewUrl::App(format!("index.html?role=onboarding&theme={theme}{step_q}").into()),
        )
        .title("SpaleVoice")
        .inner_size(width, height)
        .position(x, y)
        // No system frame. The blue Windows bar with its own X belongs to a
        // dialog from another decade; this window draws its own, in the app's
        // colours, and the header doubles as the drag handle.
        .decorations(false)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .background_color(chassis(&theme)),
    )?;
    Ok(())
}

/// `encodeURIComponent`, for the one place a step name reaches a URL.
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*'
            | b'\'' | b'(' | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn the_chassis_matches_the_stylesheet_tokens() {
        // If these drift from --sv-chassis, every window opens with a flash of
        // the wrong ground before React paints.
        assert_eq!(chassis("dark"), tauri::window::Color(0x14, 0x16, 0x1A, 255));
        assert_eq!(chassis("light"), tauri::window::Color(0xED, 0xED, 0xEA, 255));
        // Anything that is not "light" is dark, including a missing setting.
        assert_eq!(chassis("system"), chassis("dark"));
    }

    #[test]
    fn a_step_name_with_punctuation_survives_the_query_string() {
        assert_eq!(urlencode("account"), "account");
        assert_eq!(urlencode("a b"), "a%20b");
        assert_eq!(urlencode("a&b=c"), "a%26b%3Dc");
    }
}
