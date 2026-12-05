//! The floating voice bubble — `src/main/voice-button-window.ts`.
//!
//! WHERE IT SITS is this file's job: which screen, which corner, the saved
//! position, the drag's end, the size around its own centre. WHAT IT LOOKS
//! LIKE and how it answers the mouse is `bubblewin.rs`: a native layered
//! window drawn by hand, because a transparent WebView2 window could not be
//! made transparent reliably on Windows — the reasons, each one measured, are
//! at the top of that file.
//!
//! Positions here are LOGICAL pixels, the units the Electron build wrote into
//! `bubble-bounds.json`; the layered window converts at the edge.

use serde_json::Value;
use tauri::AppHandle;

use crate::bubblewin;

// ─── Size ────────────────────────────────────────────────────────────────────

fn metrics() -> (u32, f64, f64) {
    let cloud = crate::config::settings()
        .get("cloudSize")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.75, 1.5);
    let (w, h) = bubblewin::max_window_size(cloud);
    (bubblewin::metrics(cloud).h as u32, w, h)
}

// ─── Where it sits ───────────────────────────────────────────────────────────

fn bounds_path() -> std::path::PathBuf {
    crate::core::data_file("bubble-bounds.json")
}

fn load_pos() -> Option<(f64, f64)> {
    let raw = std::fs::read_to_string(bounds_path()).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    Some((v.get("x")?.as_f64()?, v.get("y")?.as_f64()?))
}

fn save_pos(x: f64, y: f64) {
    let (_, win_w, win_h) = metrics();
    let body = serde_json::json!({ "x": x, "y": y, "width": win_w, "height": win_h });
    let _ = std::fs::create_dir_all(crate::core::user_data_path());
    let _ = std::fs::write(bounds_path(), serde_json::to_vec_pretty(&body).unwrap_or_default());
}

/// A monitor, in the LOGICAL (DIP) space the Electron build wrote its
/// coordinates in.
///
/// Tauri reports monitors in physical pixels plus a scale factor; Electron
/// reported them already divided. They are converted here rather than at every
/// call site because `bubble-bounds.json` is shared with the Electron build —
/// both read each other's state, and a position saved in the wrong unit puts the
/// bubble off-screen on the first launch of whichever build did not write it.
#[derive(Clone, Copy, Debug)]
struct Screen {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// The work area — what is left after the taskbar.
    wa_x: f64,
    wa_y: f64,
    wa_w: f64,
    wa_h: f64,
}

fn to_screen(m: &tauri::Monitor) -> Screen {
    let s = m.scale_factor();
    let p = m.position();
    let z = m.size();
    let wa = m.work_area();
    Screen {
        x: p.x as f64 / s,
        y: p.y as f64 / s,
        w: z.width as f64 / s,
        h: z.height as f64 / s,
        wa_x: wa.position.x as f64 / s,
        wa_y: wa.position.y as f64 / s,
        wa_w: wa.size.width as f64 / s,
        wa_h: wa.size.height as f64 / s,
    }
}

/// Display ids are not stable: unplug a monitor, reboot, and Windows hands out
/// new ones. So the chosen screen is remembered twice — by name, which is exact
/// while the hardware is unchanged, and by GEOMETRY, which survives the
/// renumbering.
fn display_key(s: &Screen) -> String {
    format!("{},{},{},{}", s.x as i64, s.y as i64, s.w as i64, s.h as i64)
}

/// A NUMERIC id for a monitor, because that is what the renderer expects.
///
/// Electron's `Display.id` is a number, and `SettingsApp.tsx:1114` does
/// `Number(v)` on the value the picker holds and then `displays.find(x => x.id
/// === next)`. Handing it the geometry string made `Number("0,0,2560,1440")`
/// NaN, so choosing a monitor saved null and the dropdown silently did nothing.
///
/// Derived from the geometry rather than counted, so it is STABLE across
/// launches for an unchanged layout — which is better than what it replaces:
/// Electron's ids are renumbered when a monitor is unplugged, and the whole
/// reason `cloudDisplayKey` exists is to survive that. Here the id IS the
/// geometry, so the two can never disagree.
fn display_id(s: &Screen) -> i64 {
    // FNV-1a over the geometry string, folded into the range a JavaScript
    // number represents exactly (2^53) so it round-trips through JSON and back
    // without losing a digit.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in display_key(s).as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    (h % 9_007_199_254_740_991) as i64
}

pub fn list_displays(app: &AppHandle) -> Value {
    let primary = app.primary_monitor().ok().flatten();
    let primary_key = primary.as_ref().map(|m| display_key(&to_screen(m)));
    let mons = app.available_monitors().unwrap_or_default();
    Value::Array(
        mons.iter()
            .map(|m| {
                let s = to_screen(m);
                let key = display_key(&s);
                serde_json::json!({
                    "id": display_id(&s),
                    "label": m.name().cloned().unwrap_or_default(),
                    "primary": Some(&key) == primary_key.as_ref(),
                    "internal": false,
                    "bounds": { "x": s.x, "y": s.y, "width": s.w, "height": s.h },
                    "scaleFactor": m.scale_factor(),
                })
            })
            .collect(),
    )
}

/// The monitor the bubble is supposed to live on right now.
///
/// Falls back to the primary rather than to nothing: a bubble parked on a
/// monitor that has been unplugged is a bubble the person cannot reach.
fn target_display(app: &AppHandle) -> Screen {
    let settings = crate::config::settings();
    let choice = settings.get("cloudDisplay").cloned().unwrap_or(Value::Null);
    let key = settings.get("cloudDisplayKey").and_then(Value::as_str).unwrap_or("").to_string();

    let primary = || {
        app.primary_monitor()
            .ok()
            .flatten()
            .map(|m| to_screen(&m))
            .unwrap_or(Screen { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, wa_x: 0.0, wa_y: 0.0, wa_w: 1920.0, wa_h: 1080.0 })
    };

    // 'cursor' and 'primary' are standing instructions; anything else is the
    // numeric id of a particular monitor.
    match choice.as_str() {
        Some("cursor") => {
            if let Ok(c) = app.cursor_position() {
                if let Ok(Some(m)) = app.monitor_from_point(c.x, c.y) {
                    return to_screen(&m);
                }
            }
            primary()
        }
        Some("primary") => primary(),
        _ => {
            let mons: Vec<Screen> = app
                .available_monitors()
                .unwrap_or_default()
                .iter()
                .map(to_screen)
                .collect();
            // By id while the layout is unchanged, then by GEOMETRY — which is
            // what survives a monitor being unplugged and the rest renumbered.
            choice
                .as_i64()
                .and_then(|want| mons.iter().find(|s| display_id(s) == want).copied())
                .or_else(|| {
                    if key.is_empty() {
                        None
                    } else {
                        mons.iter().find(|s| display_key(s) == key).copied()
                    }
                })
                .unwrap_or_else(primary)
        }
    }
}

fn default_pos_on(d: &Screen) -> (f64, f64) {
    let (_, _win_w, win_h) = metrics();
    (d.wa_x + 32.0, d.wa_y + d.wa_h - win_h - 120.0)
}

/// Is this rectangle actually reachable — does a real monitor cover its middle?
fn on_some_screen(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) -> bool {
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(to_screen)
        .any(|b| cx >= b.x && cx < b.x + b.w && cy >= b.y && cy < b.y + b.h)
}

/// Where the bubble should sit: a preset corner of the chosen screen, or the
/// spot it was last dragged to — but only if that spot is still ON that screen.
///
/// A saved position is not a promise. Monitors get unplugged and rearranged, and
/// restoring blindly is how the bubble ends up somewhere nobody can click it.
fn placed_pos(app: &AppHandle) -> (f64, f64) {
    let d = target_display(app);
    let (_, win_w, win_h) = metrics();
    let pos = crate::config::settings()
        .get("cloudPosition")
        .and_then(Value::as_str)
        .unwrap_or("custom")
        .to_string();

    if pos == "custom" {
        if let Some((x, y)) = load_pos() {
            let (cx, cy) = (x + win_w / 2.0, y + win_h / 2.0);
            let on_target = cx >= d.x && cx < d.x + d.w && cy >= d.y && cy < d.y + d.h;
            if on_target {
                return (x, y);
            }
        }
        return default_pos_on(&d);
    }

    let m = 28.0;
    // A wide pill has to be pushed further left to keep its right edge inside
    // the work area — the width is no longer the height.
    let (l, r) = (d.wa_x + m, d.wa_x + d.wa_w - win_w - m);
    let (t, b) = (d.wa_y + m, d.wa_y + d.wa_h - win_h - m);
    match pos.as_str() {
        "top-left" => (l, t),
        "top-right" => (r, t),
        "bottom-left" => (l, b),
        "bottom-right" => (r, b),
        _ => default_pos_on(&d),
    }
}

// ─── The window ──────────────────────────────────────────────────────────────

/// Bring the pill up: created on first use at the placed position, shown
/// without activation.
pub fn open(app: &AppHandle) -> tauri::Result<()> {
    if !bubblewin::exists() {
        let (x, y) = placed_pos(app);
        bubblewin::set_position(x, y);
        bubblewin::ensure(app);
    }
    bubblewin::settings_changed();
    bubblewin::show();
    Ok(())
}

pub fn close(_app: &AppHandle) {
    bubblewin::hide();
}

pub fn toggle(app: &AppHandle) -> tauri::Result<()> {
    if bubblewin::is_visible() {
        close(app);
        Ok(())
    } else {
        open(app)
    }
}

pub fn is_visible() -> bool {
    bubblewin::is_visible()
}

pub fn set_always_on_top(_app: &AppHandle, on: bool) {
    bubblewin::set_top(on);
}

/// cloudSize, cloudAutoHide, recordingMode or cloudAlwaysOnTop changed.
pub fn settings_changed(_app: &AppHandle) {
    bubblewin::settings_changed();
}

/// The engine's microphone level, straight to the meter.
pub fn mic_level(level: f64) {
    bubblewin::mic_level(level);
}

/// The engine's state: recording, processing, success, error, idle.
pub fn voice_state(state: &str) {
    bubblewin::voice_state(state);
}

/// The person let go after moving the pill. The new spot is saved, placement
/// becomes "custom" so it is not snapped back to a preset, and the screen it
/// landed on becomes the remembered screen — otherwise the next launch would
/// drag it straight back to the monitor it came from.
pub fn finish_drag(app: &AppHandle, x: f64, y: f64) {
    save_pos(x, y);
    let settings = crate::config::settings();
    if settings.get("cloudPosition").and_then(Value::as_str) != Some("custom") {
        crate::config::patch_settings(&serde_json::json!({ "cloudPosition": "custom" }));
    }
    // 'cursor' is a standing instruction, not a place, so dragging never
    // overwrites it.
    if settings.get("cloudDisplay").and_then(Value::as_str) == Some("cursor") {
        return;
    }
    let (w, hh) = bubblewin::size_logical();
    let scale = scale_at(app, x + w / 2.0, y + hh / 2.0);
    if let Ok(Some(m)) = app.monitor_from_point((x + w / 2.0) * scale, (y + hh / 2.0) * scale) {
        let landed = to_screen(&m);
        crate::config::patch_settings(&serde_json::json!({
            "cloudDisplay": display_id(&landed),
            "cloudDisplayKey": display_key(&landed),
        }));
    }
}

/// The scale factor of whichever monitor holds a LOGICAL point — needed to
/// turn it back into the physical coordinates Windows wants.
fn scale_at(app: &AppHandle, x: f64, y: f64) -> f64 {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .find(|m| {
            let s = to_screen(m);
            x >= s.x && x < s.x + s.w && y >= s.y && y < s.y + s.h
        })
        .map(|m| m.scale_factor())
        .unwrap_or(1.0)
}

/// Move the bubble back to the default spot on its chosen screen.
pub fn reset_position(app: &AppHandle) {
    crate::config::patch_settings(&serde_json::json!({ "cloudPosition": "custom" }));
    let d = target_display(app);
    let (x, y) = default_pos_on(&d);
    bubblewin::set_position(x, y);
    save_pos(x, y);
}

/// Put the bubble where the current settings say it belongs. Called when the
/// screen or the corner is changed in Settings — the point of picking a screen
/// is that the bubble moves to it NOW, not on the next launch.
pub fn apply_placement(app: &AppHandle) {
    let (x, y) = placed_pos(app);
    bubblewin::set_position(x, y);
    save_pos(x, y);
}

/// Resize around the pill's own CENTRE — the one job `apply_placement`
/// cannot do. A size change must not move the thing the person is looking at:
/// anchoring the window's top-left reads as the bubble jumping down and to the
/// right on every step of the slider.
pub fn apply_size(app: &AppHandle) {
    let (ox, oy) = bubblewin::position();
    let (ow, oh) = bubblewin::size_logical();
    bubblewin::settings_changed();
    let cloud = crate::config::settings()
        .get("cloudSize")
        .and_then(Value::as_f64)
        .unwrap_or(1.0)
        .clamp(0.75, 1.5);
    // The size it will be drawn at.
    let (nw, nh) = bubblewin::rest_window_size(cloud);
    let (nx, ny) = (ox + (ow - nw) / 2.0, oy + (oh - nh) / 2.0);
    bubblewin::set_position(nx, ny);
    save_pos(nx, ny);
    let _ = app;
}

/// Bring the bubble back if the monitor it was on has gone away or moved.
///
/// Windows leaves windows at coordinates that no longer exist when a display is
/// unplugged, and a 40 px window at those coordinates is simply gone as far as
/// the person is concerned.
pub fn ensure_on_screen(app: &AppHandle) {
    let (x, y) = bubblewin::position();
    let (_, w, h) = metrics();
    if on_some_screen(app, x, y, w, h) {
        return;
    }
    apply_placement(app);
}

// ─── The context menu ────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuChoice {
    Toggle,
    OpenSettings,
    HideBubble,
    Quit,
    None,
}

/// The bubble's right-click menu, drawn by hand, owned by the layered window.
///
/// `tauri::menu::Menu::popup` cannot be used: muda calls `SetForegroundWindow`
/// before `TrackPopupMenu`, which activates the window and defeats the whole
/// point of it. So the menu is built with the Win32 API directly.
///
/// THE FOREGROUND DANCE, AND WHY IT IS SAFE HERE. `TrackPopupMenu` genuinely
/// needs its owner to be foreground, or the menu will not dismiss when the
/// person clicks away — that is documented behaviour and it is why muda does
/// what it does. So the foreground window IS taken, and then given straight
/// back. That is safe in this app specifically: the injector's tracker ignores
/// any window titled "SpaleVoice", so `last_external` still holds the real
/// target throughout, and `inject_text` re-asserts focus on it before pasting.
#[cfg(windows)]
pub fn context_menu_at(hwnd: windows::Win32::Foundation::HWND) -> MenuChoice {
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetForegroundWindow,
        SetForegroundWindow, TrackPopupMenuEx, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN,
        TPM_RETURNCMD, TPM_RIGHTBUTTON,
    };

    const ID_TOGGLE: u32 = 1;
    const ID_SETTINGS: u32 = 2;
    const ID_HIDE: u32 = 3;
    const ID_QUIT: u32 = 4;

    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return MenuChoice::None };
        let _ = AppendMenuW(menu, MF_STRING, ID_TOGGLE as usize, w!("Start / Stop dictation"));
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS as usize, w!("Open SpaleVoice settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, ID_HIDE as usize, w!("Hide bubble"));
        let _ = AppendMenuW(menu, MF_STRING, ID_QUIT as usize, w!("Quit SpaleVoice"));

        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);

        let previous: HWND = GetForegroundWindow();
        let _ = SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenuEx(
            menu,
            (TPM_RETURNCMD | TPM_LEFTALIGN | TPM_RIGHTBUTTON).0,
            p.x,
            p.y,
            hwnd,
            None,
        );
        if !previous.0.is_null() {
            let _ = SetForegroundWindow(previous);
        }
        let _ = DestroyMenu(menu);

        match chosen.0 as u32 {
            ID_TOGGLE => MenuChoice::Toggle,
            ID_SETTINGS => MenuChoice::OpenSettings,
            ID_HIDE => MenuChoice::HideBubble,
            ID_QUIT => MenuChoice::Quit,
            _ => MenuChoice::None,
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_display_id_is_a_number_javascript_can_carry_without_losing_a_digit() {
        // SettingsApp does Number(v) on it and then compares with ===. A value
        // past 2^53 comes back rounded and never matches, and a non-numeric one
        // becomes NaN — which is how choosing a monitor silently did nothing.
        let a = screen(0.0, 0.0, 2560.0, 1440.0);
        let id = display_id(&a);
        assert!(id > 0);
        assert!(id < 9_007_199_254_740_992, "must fit a JS safe integer: {id}");
        // Round-trips through JSON as an integer.
        let v = serde_json::json!({ "id": id });
        assert_eq!(v["id"].as_i64(), Some(id));
    }

    #[test]
    fn the_same_layout_gets_the_same_id_and_a_different_one_does_not() {
        let a = screen(0.0, 0.0, 2560.0, 1440.0);
        let same = screen(0.0, 0.0, 2560.0, 1440.0);
        let moved = screen(2560.0, 0.0, 2560.0, 1440.0);
        let smaller = screen(0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(display_id(&a), display_id(&same), "stable across launches");
        assert_ne!(display_id(&a), display_id(&moved));
        assert_ne!(display_id(&a), display_id(&smaller));
    }

    use super::*;

    fn screen(x: f64, y: f64, w: f64, h: f64) -> Screen {
        Screen { x, y, w, h, wa_x: x, wa_y: y, wa_w: w, wa_h: h - 48.0 }
    }

    #[test]
    fn the_display_key_is_geometry_so_it_survives_a_replug() {
        // The whole reason the Electron build kept a second key: ids are
        // renumbered when a monitor is unplugged, geometry is not.
        let a = screen(0.0, 0.0, 1920.0, 1080.0);
        let b = screen(0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(display_key(&a), display_key(&b));
        assert_ne!(display_key(&a), display_key(&screen(1920.0, 0.0, 1920.0, 1080.0)));
    }

    #[test]
    fn the_default_spot_sits_inside_the_work_area_not_under_the_taskbar() {
        let d = screen(0.0, 0.0, 1920.0, 1080.0);
        let (x, y) = default_pos_on(&d);
        assert!(x >= d.wa_x);
        // 120 px of clearance above the bottom of the work area, per the
        // Electron original.
        assert!(y > d.wa_y);
        assert!(y < d.wa_y + d.wa_h);
    }

    #[test]
    fn a_monitor_offset_from_the_origin_keeps_the_bubble_on_itself() {
        // The second-monitor case: a naive implementation puts the bubble at
        // x=32 in the GLOBAL space, which is the primary screen.
        let d = screen(1920.0, 0.0, 2560.0, 1440.0);
        let (x, _) = default_pos_on(&d);
        assert!(x >= 1920.0, "landed on the wrong monitor: {x}");
    }
}
