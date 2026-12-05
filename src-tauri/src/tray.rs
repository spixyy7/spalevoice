//! The system tray — `src/main/tray.ts`.
//!
//! Tray icon + context menu. The icon is rasterised at runtime straight from the
//! brand mark's own outline, so there is no PNG asset to keep in sync and no
//! downscale blur: the size the shell asks for is filled at its own resolution,
//! with exact horizontal coverage and 16 vertical subsamples.
//!
//! A TRAY ICON IS A SILHOUETTE. It is monochrome — near-white on a dark shell,
//! near-ink on a light one, re-issued when the OS theme flips — and it carries
//! no tile, no gradient and no glow behind it. The amber signal colour means
//! live capture and nothing else, so it can never appear on a static frame like
//! this one.
//!
//! Left-click opens Settings. Right-click shows the menu:
//!   Start/Stop Listening · Show/Hide Floating Cloud · Pause/Resume ·
//!   Open Settings · Quit.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::AppHandle;

const TRAY_ID: &str = "spalevoice";

// ── What the menu calls back into ─────────────────────────────────────────────

type Action = Box<dyn Fn() + Send + Sync>;
type Ask<T> = Box<dyn Fn() -> T + Send + Sync>;

/// `TrayHandlers` from the TypeScript, one field for one field. The Electron
/// build passed a fresh object into `rebuildMenu` on every state change; here
/// the set is installed once and the menu asks it questions each time it is
/// built, which is the same thing with one fewer allocation per rebuild.
pub struct Handlers {
    pub toggle_dictation: Action,
    pub open_settings: Action,
    pub toggle_cloud: Action,
    pub toggle_pause: Action,
    /// Neither of these two is read while building the menu, and neither was in
    /// the TypeScript: the language submenu they were added for lives in
    /// Settings now. They stay because `TrayHandlers` is the contract the host
    /// fills in, and quietly dropping a field is how the next person to want a
    /// language item here concludes the tray never had access to one.
    pub get_lang: Ask<String>,
    pub set_lang: Box<dyn Fn(&str) + Send + Sync>,
    pub get_paused: Ask<bool>,
    pub get_cloud_visible: Ask<bool>,
    pub get_recording: Ask<bool>,
    pub quit: Action,
}

impl Handlers {
    /// The set `trayHandlers()` in `src/main/index.ts` returns, wired to this
    /// crate's own modules. `apply` installs these when nobody has installed
    /// anything else, so the tray works before the host has said a word — an
    /// un-wired tray is a tray whose every item is silently dead, which is the
    /// one failure a menu cannot report about itself.
    pub fn wired(app: &AppHandle) -> Handlers {
        let a = app.clone();
        let open_settings = move || {
            let _ = crate::panels::open_settings(&a);
        };

        let a = app.clone();
        let toggle_dictation = move || crate::relay::toggle(&a, crate::relay::Source::Tray);

        let a = app.clone();
        let toggle_cloud = move || toggle_cloud_visible(&a);

        let a = app.clone();
        let toggle_pause = move || {
            // `setPaused(!paused)`, through the one relay that owns the answer,
            // exactly as the `togglePause` bridge arm does it.
            let next = !crate::relay::paused();
            crate::relay::set_paused(&a, next);
            refresh(&a);
        };

        let a = app.clone();
        let set_lang = move |lang: &str| crate::relay::set_dictation_lang(&a, lang);

        let a = app.clone();
        let get_cloud_visible = move || cloud_visible(&a);

        let a = app.clone();
        let quit = move || a.exit(0);

        Handlers {
            toggle_dictation: Box::new(toggle_dictation),
            open_settings: Box::new(open_settings),
            toggle_cloud: Box::new(toggle_cloud),
            toggle_pause: Box::new(toggle_pause),
            get_lang: Box::new(crate::relay::dictation_lang),
            set_lang: Box::new(set_lang),
            get_paused: Box::new(crate::relay::paused),
            get_cloud_visible: Box::new(get_cloud_visible),
            get_recording: Box::new(crate::relay::recording),
            quit: Box::new(quit),
        }
    }
}

fn installed() -> &'static Mutex<Option<Arc<Handlers>>> {
    static H: OnceLock<Mutex<Option<Arc<Handlers>>>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(None))
}

/// Fill in the handlers before the tray is built — the equivalent of passing an
/// object to `createTray`. Calling it after the tray exists is fine: the menu
/// reads the current set every time it is rebuilt, so a `refresh` picks it up.
pub fn set_handlers(h: Handlers) {
    *installed().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(h));
}

fn handlers(app: &AppHandle) -> Arc<Handlers> {
    // Copied out and the lock dropped on the same statement: a handler may call
    // straight back in here through `refresh`, and holding this across
    // `(h.toggle_cloud)()` would deadlock the menu on itself.
    let existing = installed().lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(h) = existing {
        return h;
    }
    let fresh = Arc::new(Handlers::wired(app));
    *installed().lock().unwrap_or_else(|e| e.into_inner()) = Some(fresh.clone());
    fresh
}

// ── The defaults, as `index.ts` wires them ────────────────────────────────────

fn cloud_visible(_app: &AppHandle) -> bool {
    crate::bubble::is_visible()
}

/// `toggleCloudVisible` → `setCloudEnabled(!isCloudVisible())`.
fn toggle_cloud_visible(app: &AppHandle) {
    let enable = !cloud_visible(app);
    let _ = crate::bubble::toggle(app);
    crate::config::patch_settings(&json!({ "cloudEnabled": enable }));
    refresh(app);
    crate::relay::broadcast_settings(app);
}

/// One tray string, in the interface language. Named short because it appears
/// once per menu item and a longer call would bury the item it labels.
#[allow(non_snake_case)]
fn L(key: crate::trayi18n::Key) -> &'static str {
    crate::trayi18n::t(crate::trayi18n::lang(), key)
}

use crate::trayi18n::Key;

// ── The brand mark ────────────────────────────────────────────────────────────

/// The authored "S" outline, copied verbatim from the MARK constant in
/// `src/renderer/components/SpaleLogo.tsx` (100×100 viewBox, one closed contour
/// of cubics). The renderer owns the original; keep the two in step. The host
/// cannot import the TSX, and a second source of truth is cheaper than bundling
/// React geometry into the host — the same trade `hotkeys.rs` makes with
/// `src/shared/hotkeys.ts`.
const MARK: &str = "M 80.22 32.08 C 79.17 30.35, 76.68 24.35, 73.95 21.69 C 71.22 19.03, 67.38 17.47, 63.85 16.13 C 60.32 14.79, 56.57 13.98, 52.76 13.65 C 48.96 13.32, 44.98 13.21, 41.02 14.14 C 37.07 15.06, 32.22 15.88, 29.03 19.2 C 25.83 22.53, 21.63 29.55, 21.85 34.07 C 22.08 38.6, 27.19 43.61, 30.38 46.36 C 33.57 49.1, 37.61 49.34, 40.98 50.54 C 44.35 51.75, 47.63 52.22, 50.58 53.6 C 53.53 54.97, 56.38 57.01, 58.68 58.79 C 60.97 60.56, 63.43 62.9, 64.35 64.24 C 65.28 65.57, 64.62 65.79, 64.22 66.8 C 63.81 67.82, 63.37 69.2, 61.93 70.34 C 60.5 71.47, 58.01 72.76, 55.6 73.61 C 53.19 74.47, 50.27 75.11, 47.49 75.46 C 44.71 75.81, 41.75 75.93, 38.93 75.73 C 36.12 75.52, 33.28 75.09, 30.61 74.23 C 27.95 73.37, 24.22 71.19, 22.94 70.58 C 21.04 68, 17.17 70.84, 19.06 73.42 C 20.3 74.89, 23.52 79.98, 26.49 82.24 C 29.45 84.49, 33.28 85.87, 36.86 86.92 C 40.44 87.98, 44.22 88.48, 47.97 88.59 C 51.72 88.69, 55.54 88.53, 59.37 87.56 C 63.2 86.59, 67.61 85.64, 70.95 82.75 C 74.28 79.87, 78.86 74.92, 79.36 70.25 C 79.86 65.58, 76.65 58.21, 73.95 54.75 C 71.24 51.29, 66.63 50.75, 63.14 49.48 C 59.64 48.21, 56.17 48.13, 52.98 47.12 C 49.79 46.11, 46.58 44.99, 44.02 43.42 C 41.46 41.85, 38.89 39.34, 37.62 37.68 C 36.35 36.01, 36.25 34.45, 36.37 33.45 C 36.5 32.45, 37.05 32.44, 38.38 31.69 C 39.71 30.93, 42.04 29.57, 44.35 28.91 C 46.67 28.25, 49.53 27.85, 52.24 27.72 C 54.96 27.59, 57.91 27.74, 60.66 28.14 C 63.41 28.54, 66.22 29.17, 68.74 30.13 C 71.27 31.1, 74.61 33.29, 75.78 33.92 C 77.02 36.88, 81.45 35.03, 80.22 32.08 Z";

/// `--sv-ink` in each theme. The tray follows the OS shell rather than the app's
/// own theme setting, because it lives in the taskbar, not in our window.
const INK_DARK: [u8; 3] = [0xe9, 0xea, 0xec];
const INK_LIGHT: [u8; 3] = [0x17, 0x19, 0x1d];

/// Vertical subsamples per pixel row. Horizontal coverage is exact, so this
/// alone sets the edge quality — 16 is past the point of visible stepping even
/// on the near-horizontal parts of the terminals.
const SUB: usize = 16;

/// Steps per cubic. 24 is finer than a single pixel even at the largest tray
/// slot Windows asks for.
const STEPS: usize = 24;

#[derive(Clone, Copy)]
enum Tok {
    Cmd(char),
    Num(f64),
}

/// The TypeScript's `MARK.match(/[A-Za-z]|-?\d*\.?\d+/g)`, written out. Commas
/// and spaces are separators and nothing else; only M / L / C / Z occur in the
/// path, and only in absolute form.
fn tokens(d: &str) -> Vec<Tok> {
    let c: Vec<char> = d.chars().collect();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < c.len() {
        if c[i].is_ascii_alphabetic() {
            out.push(Tok::Cmd(c[i]));
            i += 1;
            continue;
        }
        if c[i] == '-' || c[i] == '.' || c[i].is_ascii_digit() {
            let start = i;
            if c[i] == '-' {
                i += 1;
            }
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            if i < c.len() && c[i] == '.' {
                i += 1;
                while i < c.len() && c[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let s: String = c[start..i].iter().collect();
            out.push(Tok::Num(s.parse().unwrap_or(0.0)));
            continue;
        }
        i += 1;
    }
    out
}

fn num(tok: &[Tok], i: &mut usize) -> f64 {
    let v = match tok.get(*i) {
        Some(Tok::Num(v)) => *v,
        _ => 0.0,
    };
    *i += 1;
    v
}

/// Flatten MARK into one closed polygon of points in the 0..100 viewBox.
fn mark_polygon(steps: usize) -> Vec<(f64, f64)> {
    let tok = tokens(MARK);
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut i = 0usize;
    let mut cmd = 'M';
    let mut cx = 0.0f64;
    let mut cy = 0.0f64;

    while i < tok.len() {
        if let Tok::Cmd(c) = tok[i] {
            cmd = c;
            i += 1;
            if cmd == 'Z' {
                continue; // the contour is closed implicitly
            }
        }
        if cmd == 'C' {
            let x1 = num(&tok, &mut i);
            let y1 = num(&tok, &mut i);
            let x2 = num(&tok, &mut i);
            let y2 = num(&tok, &mut i);
            let x = num(&tok, &mut i);
            let y = num(&tok, &mut i);
            for s in 1..=steps {
                let u = s as f64 / steps as f64;
                let m = 1.0 - u;
                let a = m * m * m;
                let b = 3.0 * m * m * u;
                let c = 3.0 * m * u * u;
                let d = u * u * u;
                pts.push((
                    a * cx + b * x1 + c * x2 + d * x,
                    a * cy + b * y1 + c * y2 + d * y,
                ));
            }
            cx = x;
            cy = y;
        } else {
            // M and L both just land on a point
            cx = num(&tok, &mut i);
            cy = num(&tok, &mut i);
            pts.push((cx, cy));
            if cmd == 'M' {
                cmd = 'L';
            }
        }
    }
    pts
}

/// Flattened once; every icon size reuses it.
fn polygon() -> &'static Vec<(f64, f64)> {
    static P: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    P.get_or_init(|| mark_polygon(STEPS))
}

/// The mark as an RGBA bitmap of `size`×`size`: transparent ground, one flat ink
/// colour, anti-aliased.
///
/// STRAIGHT ALPHA, NOT PREMULTIPLIED, and that is the one byte-level difference
/// from `markBitmap` in the TypeScript. Electron handed the buffer to Skia,
/// which reads it as premultiplied BGRA — leaving it straight there rang a
/// bright halo around every edge of the mark. `tauri::image::Image` states the
/// opposite contract: plain RGBA, row-major, top to bottom, which `tray-icon`
/// passes to `CreateIconIndirect` as the icon's own straight-alpha bitmap.
/// Premultiplying here would draw the mirror-image fault — a dark rim on every
/// anti-aliased edge, worst exactly where the coverage is lowest. Same pixels on
/// screen, different buffer, because the sink is different.
fn mark_rgba(size: u32, ink: [u8; 3]) -> Vec<u8> {
    let size = size as usize;
    let mut out = vec![0u8; size * size * 4];
    if size == 0 {
        return out;
    }
    let p = polygon();
    let count = p.len();
    if count < 2 {
        return out;
    }

    // Fit the mark's own bounding box into the icon, aspect preserved, so a 16px
    // tray slot is actually filled instead of inheriting the viewBox's slack.
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &(x, y) in p.iter() {
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
    }
    let span = (max_x - min_x).max(max_y - min_y);
    if !span.is_finite() || span <= 0.0 {
        return out;
    }

    let pad = ((size as f64) * 0.06).round().max(1.0);
    let boxs = size as f64 - 2.0 * pad;
    let k = boxs / span;
    let ox = pad + (boxs - (max_x - min_x) * k) / 2.0 - min_x * k;
    let oy = pad + (boxs - (max_y - min_y) * k) / 2.0 - min_y * k;

    let mut xs_of = Vec::with_capacity(count);
    let mut ys_of = Vec::with_capacity(count);
    for &(x, y) in p.iter() {
        xs_of.push(x * k + ox);
        ys_of.push(y * k + oy);
    }

    // Scanline fill: SUB sample rows per pixel row, each contributing its exact
    // horizontal overlap. Cheap, and sharper than rendering big and shrinking.
    let mut cov = vec![0f32; size * size];
    let weight = 1.0 / SUB as f64;
    let mut xs: Vec<f64> = Vec::new();
    for sy in 0..size * SUB {
        let y = (sy as f64 + 0.5) / SUB as f64;
        xs.clear();
        // `b` trails `a` by one all the way round the closed contour — the
        // TypeScript's `for (let a = 0, b = count - 1; a < count; b = a++)`,
        // which advances b even on the crossings it skips.
        let mut b = count - 1;
        for a in 0..count {
            let ya = ys_of[a];
            let yb = ys_of[b];
            if (ya <= y) == (yb <= y) {
                b = a;
                continue;
            }
            xs.push(xs_of[a] + ((y - ya) / (yb - ya)) * (xs_of[b] - xs_of[a]));
            b = a;
        }
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|m, o| m.partial_cmp(o).unwrap_or(std::cmp::Ordering::Equal));
        let row = (sy / SUB) * size;
        let mut i = 0usize;
        while i + 1 < xs.len() {
            let x0 = xs[i].max(0.0);
            let x1 = xs[i + 1].min(size as f64);
            i += 2;
            if x1 <= x0 {
                continue;
            }
            let mut px = x0.floor() as usize;
            while px < size && (px as f64) < x1 {
                let l = x0.max(px as f64);
                let r = x1.min(px as f64 + 1.0);
                if r > l {
                    // Accumulated in f64 and stored as f32, which is what a
                    // Float32Array does: sixteen subsample slivers must not be
                    // rounded to f32 sixteen separate times.
                    let c = &mut cov[row + px];
                    *c = (*c as f64 + (r - l) * weight) as f32;
                }
                px += 1;
            }
        }
    }

    for (i, &c) in cov.iter().enumerate() {
        // Written out rather than `min(1.0)`: Rust's `min` prefers the non-NaN
        // operand, so a NaN row would come back as a solid pixel instead of an
        // empty one.
        let c = c as f64;
        let a = if c > 1.0 { 1.0 } else { c };
        if a <= 0.0 {
            continue;
        }
        let o = i * 4;
        out[o] = ink[0];
        out[o + 1] = ink[1];
        out[o + 2] = ink[2];
        out[o + 3] = (255.0 * a).round() as u8;
    }
    out
}

/// WE ASK THE SHELL. `SM_CXSMICON` is the small-icon metric the notification
/// area itself draws at — 16 at 100%, 20 at 125%, 24 at 150%, 32 at 200% — so
/// rendering at exactly that number means Windows never rescales the mark, which
/// is the whole reason it is rasterised here instead of shipped as a PNG.
///
/// Electron never had to ask: `nativeImage` carried a 16px base plus 1.5×/2×/3×
/// representations and Chromium picked one. A Tauri tray icon is a single
/// bitmap, so the size has to be decided rather than offered.
///
/// Off Windows there is nothing to ask — GTK and StatusNotifier panels take one
/// image and size it themselves, and a 16px source looks soft in a 22–24px
/// panel — so those get a flat 32×32 and do their own scaling.
#[cfg(windows)]
fn icon_size() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    let n = unsafe { GetSystemMetrics(SM_CXSMICON) };
    if n <= 0 {
        return 32;
    }
    // Clamped because this number is scaled by the shell's DPI and a bad display
    // profile can report something absurd; the buffer is width² × 4 bytes.
    (n as u32).clamp(16, 64)
}

#[cfg(not(windows))]
fn icon_size() -> u32 {
    32
}

#[cfg(windows)]
const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

/// Which ink, according to the shell.
///
/// DIVERGENCE: Electron read `nativeTheme.shouldUseDarkColors`, which on Windows
/// is `AppsUseLightTheme` — the APP theme. The taskbar is painted from
/// `SystemUsesLightTheme`, and Personalize → Custom lets those two disagree.
/// Somebody on dark apps with a light taskbar got a near-white mark on a
/// near-white strip, which is an icon that is simply not there. This reads the
/// shell key that actually decides the taskbar's colour, and falls back to the
/// app key when it is missing — which is every Windows old enough not to have
/// split the two.
#[cfg(windows)]
fn shell_prefers_dark() -> bool {
    // Both values are named for the LIGHT case: 0 is dark, 1 is light, which is
    // the opposite of how they read.
    match personalize_dword("SystemUsesLightTheme") {
        Some(v) => v == 0,
        None => personalize_dword("AppsUseLightTheme") == Some(0),
    }
}

#[cfg(windows)]
fn personalize_dword(name: &str) -> Option<u32> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(PERSONALIZE),
            Some(0),
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return None;
        }
        let mut value: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            key,
            &HSTRING::from(name),
            None,
            None,
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(key);
        if ok {
            Some(value)
        } else {
            None
        }
    }
}

/// A shell with no theme key to read. `config.rs` answers dark to the same
/// question, and the two must not disagree about what this machine looks like.
#[cfg(not(windows))]
fn shell_prefers_dark() -> bool {
    true
}

/// The app's own tile, embedded at compile time.
///
/// THE TRAY SHOWS THE SAME ICON AS THE TASKBAR. It used to draw a monochrome
/// silhouette of the mark instead — a thin outline that read as a different,
/// lighter letter than the heavy white S people already know from the taskbar
/// and the Start menu, so the same program appeared twice on the shell wearing
/// two faces. One face, and it is this one.
///
/// `icons/icon.ico` carries 16, 24, 32, 48, 64, 128 and 256, each drawn at its
/// own size by the icon generator — so asking for the size the shell wants gets
/// a picture made for it rather than a big one squeezed down. That is the same
/// reason the old rasteriser existed; this just gets it from a file that was
/// already correct.
const TILE: &[u8] = include_bytes!("../icons/icon.ico");

fn brand_icon() -> Image<'static> {
    let size = icon_size();
    if let Some((rgba, w, h)) = ico_entry(TILE, size) {
        return Image::new_owned(rgba, w, h);
    }
    // The tile could not be decoded — ship SOMETHING rather than a tray with no
    // icon, which on Windows is an invisible entry nobody can right-click.
    crate::logline("[tray] the icon tile could not be read — falling back to the drawn mark");
    let ink = if shell_prefers_dark() { INK_DARK } else { INK_LIGHT };
    Image::new_owned(mark_rgba(size, ink), size, size)
}

/// Pull the entry closest to `want` out of an ICO, as straight RGBA.
///
/// Written by hand rather than pulled from a crate: an ICO is a directory and a
/// pile of DIBs, the whole format is forty lines, and the alternative is a
/// dependency that also decodes fifteen formats this app will never open.
fn ico_entry(ico: &[u8], want: u32) -> Option<(Vec<u8>, u32, u32)> {
    if ico.len() < 6 || u16::from_le_bytes([ico[2], ico[3]]) != 1 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;

    // The closest size at or above what was asked for, so the shell scales DOWN
    // if it has to rather than up — an upscaled 16 px tile is a smear.
    let mut best: Option<(u32, usize, usize)> = None;
    for i in 0..count {
        let e = 6 + i * 16;
        if e + 16 > ico.len() {
            return None;
        }
        let w = if ico[e] == 0 { 256 } else { ico[e] as u32 };
        let size = u32::from_le_bytes([ico[e + 8], ico[e + 9], ico[e + 10], ico[e + 11]]) as usize;
        let off = u32::from_le_bytes([ico[e + 12], ico[e + 13], ico[e + 14], ico[e + 15]]) as usize;
        if off + size > ico.len() {
            continue;
        }
        // A 256 px entry is a PNG rather than a DIB, and nothing in a
        // notification area ever wants 256 px — so it is skipped rather than
        // decoded, which keeps a PNG decoder out of this binary entirely.
        if ico[off..].starts_with(&[0x89, b'P', b'N', b'G']) {
            continue;
        }
        let score = w.abs_diff(want) + if w < want { 1000 } else { 0 };
        if best.map(|(b, _, _)| score < b).unwrap_or(true) {
            best = Some((score, off, size));
        }
    }
    let (_, off, size) = best?;
    decode_dib(&ico[off..off + size])
}

/// A 32-bpp bottom-up BGRA DIB, which is what every entry under 256 px is here.
///
/// The height in the header is DOUBLED — it counts the colour bitmap and the AND
/// mask together, even when the mask is empty. Reading it at face value gets you
/// half a picture stretched over the whole icon, which is the classic way to get
/// this wrong.
fn decode_dib(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if bytes.len() < 40 {
        return None;
    }
    let header = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
    let w = i32::from_le_bytes(bytes[4..8].try_into().ok()?) as u32;
    let h2 = i32::from_le_bytes(bytes[8..12].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[14..16].try_into().ok()?);
    if bpp != 32 || w == 0 || h2 <= 0 {
        return None;
    }
    let h = (h2 / 2) as u32;
    let pixels = &bytes.get(header..)?;
    let need = (w * h * 4) as usize;
    if pixels.len() < need {
        return None;
    }

    let mut rgba = vec![0u8; need];
    for y in 0..h {
        // Bottom-up: the first row in the file is the last row on screen.
        let src = ((h - 1 - y) * w * 4) as usize;
        let dst = (y * w * 4) as usize;
        for x in 0..(w as usize) {
            let s = src + x * 4;
            let d = dst + x * 4;
            // BGRA on disk, RGBA in the image.
            rgba[d] = pixels[s + 2];
            rgba[d + 1] = pixels[s + 1];
            rgba[d + 2] = pixels[s];
            rgba[d + 3] = pixels[s + 3];
        }
    }
    Some((rgba, w, h))
}

/// The shell can flip from light to dark under us; a white mark on a white
/// taskbar is invisible, so the icon is re-issued rather than baked in once.
fn repaint_icon(app: &AppHandle) {
    if let Some(t) = app.tray_by_id(TRAY_ID) {
        let _ = t.set_icon(Some(brand_icon()));
    }
}

/// `nativeTheme.on('updated', repaintIcon)`, without a nativeTheme.
///
/// The key is watched rather than polled: `RegNotifyChangeKeyValue` blocks this
/// one thread until Windows itself says the value moved, so an idle tray app is
/// genuinely idle. The repaint is bounced to the main thread —
/// `Shell_NotifyIcon` belongs to the thread that owns the tray's hidden window,
/// and calling it from here is how an icon ends up half-updated or gone.
#[cfg(windows)]
fn watch_shell_theme(app: &AppHandle) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        use windows::core::HSTRING;
        use windows::Win32::System::Registry::{
            RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_NOTIFY_CHANGE_LAST_SET,
        };
        unsafe {
            let mut key = HKEY::default();
            // KEY_READ already carries KEY_NOTIFY; asking for it a second time
            // would only add a right the process does not need.
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(PERSONALIZE),
                Some(0),
                KEY_READ,
                &mut key,
            )
            .is_err()
            {
                crate::logline("[tray] no theme key to watch — the icon stays as drawn");
                return;
            }
            loop {
                // Re-armed on every pass: one notification is all a registration
                // buys, and forgetting that leaves the icon correct exactly once.
                if RegNotifyChangeKeyValue(key, false, REG_NOTIFY_CHANGE_LAST_SET, None, false)
                    .is_err()
                {
                    break;
                }
                let a = app.clone();
                if app.run_on_main_thread(move || repaint_icon(&a)).is_err() {
                    break; // the app is on its way out
                }
            }
            let _ = RegCloseKey(key);
        }
    });
}

#[cfg(not(windows))]
fn watch_shell_theme(_app: &AppHandle) {}

// ── The menu ──────────────────────────────────────────────────────────────────

const ID_DICTATION: &str = "trayDictation";
const ID_CLOUD: &str = "trayCloud";
const ID_PAUSE: &str = "trayPause";
const ID_SETTINGS: &str = "traySettings";
const ID_QUIT: &str = "trayQuit";

fn tooltip(paused: bool) -> &'static str {
    if paused {
        L(Key::TooltipPaused)
    } else {
        // The catalogue's own answer, not a literal. It is "SpaleVoice" in all
        // three languages — a name does not translate — but reading it from the
        // catalogue is what keeps Key::TooltipIdle alive and keeps this the one
        // place the tray's words come from.
        L(Key::TooltipIdle)
    }
}

fn build_menu(app: &AppHandle, h: &Handlers) -> tauri::Result<Menu<tauri::Wry>> {
    let paused = (h.get_paused)();
    let recording = (h.get_recording)();
    let cloud_visible = (h.get_cloud_visible)();
    let menu = Menu::new(app)?;

    menu.append(&MenuItem::with_id(
        app,
        ID_DICTATION,
        if recording { L(Key::StopListening) } else { L(Key::StartListening) },
        !paused,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        ID_CLOUD,
        if cloud_visible { L(Key::HideCloud) } else { L(Key::ShowCloud) },
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&CheckMenuItem::with_id(
        app,
        ID_PAUSE,
        L(Key::Pause),
        true,
        paused,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        ID_SETTINGS,
        L(Key::OpenSettings),
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(app, ID_QUIT, L(Key::Quit), true, None::<&str>)?)?;
    Ok(menu)
}

// ── Tray lifecycle ────────────────────────────────────────────────────────────

pub fn exists(app: &AppHandle) -> bool {
    app.tray_by_id(TRAY_ID).is_some()
}

/// `createTray`. A no-op when it already exists; never fatal — a desktop with no
/// tray host simply goes without, exactly as the Electron build does.
fn create(app: &AppHandle) -> bool {
    if exists(app) {
        return true;
    }
    let h = handlers(app);
    let menu = match build_menu(app, &h) {
        Ok(m) => m,
        Err(e) => {
            crate::logline(&format!("[tray] menu: {e}"));
            return false;
        }
    };
    let builder = TrayIconBuilder::with_id(TRAY_ID)
        .icon(brand_icon())
        .menu(&menu)
        // Left-click opens Settings; the menu is for the right button, as on
        // every other Windows tray icon.
        .show_menu_on_left_click(false)
        .tooltip(tooltip((h.get_paused)()))
        .on_menu_event(|app, event| {
            let h = handlers(app);
            match event.id().as_ref() {
                ID_DICTATION => (h.toggle_dictation)(),
                ID_CLOUD => (h.toggle_cloud)(),
                ID_PAUSE => (h.toggle_pause)(),
                ID_SETTINGS => (h.open_settings)(),
                ID_QUIT => (h.quit)(),
                other => crate::logline(&format!("[tray] nothing behind \"{other}\"")),
            }
        })
        .on_tray_icon_event(|tray, event| {
            // Both, because the Electron build bound both. Windows delivers a
            // DoubleClick of its own on top of the click that already opened
            // Settings, and a second press that does nothing reads as the window
            // having failed to open.
            let open = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
            );
            if open {
                let app = tray.app_handle();
                (handlers(app).open_settings)();
            }
        });

    match builder.build(app) {
        Ok(_) => {
            watch_shell_theme(app);
            crate::logline("[tray] up");
            true
        }
        Err(e) => {
            crate::logline(&format!("[tray] unavailable, continuing without it: {e}"));
            false
        }
    }
}

pub fn destroy(app: &AppHandle) {
    if let Some(t) = app.tray_by_id(TRAY_ID) {
        let _ = t.set_visible(false);
    }
    let _ = app.remove_tray_by_id(TRAY_ID);
}

/// SpaleVoice's Electron build created the tray unconditionally — it is a tray
/// utility, and there was never a switch for it. `showTray` is therefore read
/// with a default of TRUE: an absent key must not be the thing that takes the
/// icon away, because with no window open the tray is the only way back into the
/// program. Only somebody who has explicitly turned it off gets no tray.
fn wanted() -> bool {
    crate::config::settings()
        .get("showTray")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// Create the tray if it is wanted and missing, remove it if it is present and
/// no longer wanted, otherwise bring the one that exists up to date. Called at
/// start and after every settings save, which is what makes the toggle take
/// effect immediately.
pub fn apply(app: &AppHandle) {
    if !wanted() {
        destroy(app);
        return;
    }
    if !create(app) {
        return;
    }
    // The icon is re-asked here as well as the menu: the shell's small-icon
    // metric moves with the display's DPI, and a settings save is the cheapest
    // moment to notice that it has.
    repaint_icon(app);
    refresh(app);
}

/// `rebuildMenu`. Tooltip and menu only — the mark is a silhouette and does not
/// change with the app's state, only with the shell's theme.
pub fn refresh(app: &AppHandle) {
    let Some(t) = app.tray_by_id(TRAY_ID) else { return };
    let h = handlers(app);
    let paused = (h.get_paused)();
    let _ = t.set_tooltip(Some(tooltip(paused)));
    match build_menu(app, &h) {
        Ok(m) => {
            let _ = t.set_menu(Some(m));
        }
        Err(e) => crate::logline(&format!("[tray] menu: {e}")),
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_embedded_tile_decodes_at_every_size_the_shell_asks_for() {
        // The tray shows the same picture as the taskbar, and it comes out of
        // icons/icon.ico. If this ever stops decoding the tray falls back to the
        // drawn mark and the program wears two faces again.
        for want in [16u32, 20, 24, 32, 40, 48, 64] {
            let (rgba, w, h) = ico_entry(TILE, want)
                .unwrap_or_else(|| panic!("no entry decoded for {want}px"));
            assert_eq!(w, h, "the tile is square");
            assert_eq!(rgba.len(), (w * h * 4) as usize, "RGBA, four bytes a pixel");
            // A picture, not a blank rectangle: the S has to be in there.
            let opaque = rgba.chunks_exact(4).filter(|p| p[3] > 8).count();
            assert!(opaque > (w * h / 4) as usize, "{want}px came out mostly empty");
        }
    }

    #[test]
    fn the_size_chosen_is_at_least_the_one_asked_for_where_the_file_has_one() {
        // Scaling a 16px tile up to 20 is a smear; scaling 24 down is not.
        let (_, w, _) = ico_entry(TILE, 20).unwrap();
        assert!(w >= 20, "picked {w}px for a 20px request");
        let (_, w, _) = ico_entry(TILE, 16).unwrap();
        assert_eq!(w, 16, "an exact size must win outright");
    }

    #[test]
    fn a_truncated_or_foreign_file_is_refused_rather_than_panicking() {
        assert!(ico_entry(&[], 16).is_none());
        assert!(ico_entry(b"not an ico at all", 16).is_none());
        // A valid header claiming more entries than the file holds.
        assert!(ico_entry(&[0, 0, 1, 0, 9, 0], 16).is_none());
        assert!(decode_dib(&[0u8; 8]).is_none());
    }

    use super::*;

    /// Every pixel carrying any ink at all, and the total coverage in
    /// pixel-equivalents.
    fn inked(rgba: &[u8]) -> (usize, f64) {
        let mut n = 0usize;
        let mut sum = 0.0;
        for px in rgba.chunks_exact(4) {
            if px[3] > 0 {
                n += 1;
                sum += px[3] as f64 / 255.0;
            }
        }
        (n, sum)
    }

    #[test]
    fn the_path_flattens_into_one_closed_contour() {
        // One M plus thirty-eight cubics at 24 steps each — 913 points, which is
        // what `markPolygon(24)` returns when the TypeScript is run against the
        // same MARK. If the constant is ever re-copied from the TSX and a
        // command is lost in the paste, this is the line that notices, before
        // anybody looks at a taskbar.
        let p = mark_polygon(STEPS);
        assert_eq!(p.len(), 1 + 38 * STEPS, "point count");
        // The contour closes: the last cubic lands back on the M it started at,
        // which is what lets the scanline fill treat it as one closed loop.
        let (fx, fy) = p[0];
        let (lx, ly) = p[p.len() - 1];
        assert_eq!((fx, fy), (80.22, 32.08));
        assert_eq!((lx, ly), (80.22, 32.08));
        // The bounding box the fit is computed from, to four places, measured
        // the same way. It is the mark's own extent, not the viewBox's, and
        // getting it wrong is how the icon ends up small and off-centre in a
        // slot that looks fine at a glance.
        let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
        let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for &(x, y) in &p {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        assert_eq!(
            [
                (min_x * 1e4).round(),
                (min_y * 1e4).round(),
                (max_x * 1e4).round(),
                (max_y * 1e4).round()
            ],
            [185_589.0, 134_114.0, 804_332.0, 886_158.0]
        );
    }

    #[test]
    fn the_mark_covers_a_plausible_fraction_of_the_tile() {
        // The two reference numbers per row are what the ELECTRON rasteriser
        // produces at that size — `markBitmap` run under node against the same
        // MARK, counted the same way. They are here because "the icon looks
        // right" is not something a test can see, and a scanline fill that is
        // merely plausible would sail past a range check. They match to the
        // last bit, which is the claim this port is actually making.
        let reference: [(u32, usize, f64); 5] = [
            (16, 109, 73.823_529_411_764_72),
            (20, 174, 122.050_980_392_156_92),
            (24, 246, 182.301_960_784_313_74),
            (32, 374, 295.282_352_941_176_67),
            (64, 1337, 1181.086_274_509_803_8),
        ];
        for (size, touched_by_electron, covered_by_electron) in reference {
            let rgba = mark_rgba(size, INK_DARK);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            let tile = (size * size) as f64;
            let (touched, covered) = inked(&rgba);
            // An "S" is mostly counter. A fill that comes out near-empty means
            // the crossing pairs broke; near-solid means the winding did. Both
            // look like "the icon is wrong" and neither says why, so the range
            // is asserted rather than eyeballed.
            let frac = covered / tile;
            assert!((0.15..0.55).contains(&frac), "{size}px: covered {frac:.3} of the tile");
            assert_eq!(touched, touched_by_electron, "{size}px: inked pixel count");
            assert!(
                (covered - covered_by_electron).abs() < 1e-9,
                "{size}px: covered {covered} where Electron covered {covered_by_electron}"
            );
            // Some pixels are only partly covered, which is the whole point of
            // the sixteen subsample rows: a hard-edged fill would have touched
            // exactly as many pixels as it covered.
            assert!(touched as f64 > covered + 1.0, "{size}px: no anti-aliased edge at all");
        }
    }

    #[test]
    fn the_mark_keeps_inside_its_padding() {
        // pad = round(32 × 0.06) = 2, so the outer two rows and columns are the
        // breathing room the shell needs and have to stay empty. An icon that
        // touches its own edge reads as clipped next to every other tray icon.
        let size = 32usize;
        let rgba = mark_rgba(size as u32, INK_LIGHT);
        let alpha = |x: usize, y: usize| rgba[(y * size + x) * 4 + 3];
        for i in 0..size {
            for edge in [0usize, 1, size - 2, size - 1] {
                assert_eq!(alpha(i, edge), 0, "row {edge}, column {i}");
                assert_eq!(alpha(edge, i), 0, "column {edge}, row {i}");
            }
        }
    }

    #[test]
    fn the_two_theme_inks_differ_and_both_reach_the_buffer() {
        assert_ne!(INK_DARK, INK_LIGHT);
        let dark = mark_rgba(32, INK_DARK);
        let light = mark_rgba(32, INK_LIGHT);
        // Same silhouette, different ink: the alpha plane is identical and the
        // colour plane is not. A mark whose SHAPE moved with the theme would
        // mean the rasteriser is reading the theme, which it must not.
        let mut compared = 0;
        for (d, l) in dark.chunks_exact(4).zip(light.chunks_exact(4)) {
            assert_eq!(d[3], l[3], "alpha must not depend on the ink");
            if d[3] > 0 {
                assert_eq!([d[0], d[1], d[2]], INK_DARK);
                assert_eq!([l[0], l[1], l[2]], INK_LIGHT);
                compared += 1;
            }
        }
        assert!(compared > 100, "only {compared} inked pixels to compare");
    }

    #[test]
    fn a_zero_size_request_cannot_panic() {
        // The shell metric is clamped, but this function is also reached from a
        // test and from any future caller that trusts a number it was handed.
        // Dividing the icon into no pixels may not take the process with it.
        assert!(mark_rgba(0, INK_DARK).is_empty());
        // One, two and three pixels put `pad` at 1, which leaves the fitted box
        // zero or negative wide. Those have to come back the right length, not
        // inside out, and above all not out of bounds.
        for size in [1u32, 2, 3] {
            let rgba = mark_rgba(size, INK_LIGHT);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
        }
    }

    #[test]
    fn the_tooltip_says_whether_it_is_paused() {
        assert_eq!(tooltip(false), "SpaleVoice");
        assert_eq!(tooltip(true), "SpaleVoice \u{2014} paused");
    }

    #[test]
    fn the_shell_metric_is_a_size_an_icon_can_be_built_at() {
        let n = icon_size();
        assert!((16..=64).contains(&n), "{n} is not a tray icon size");
        assert_eq!(mark_rgba(n, INK_DARK).len(), (n * n * 4) as usize);
    }
}

#[cfg(test)]
mod icon_dump {
    /// Not an assertion — a way to LOOK at what the tray is handed.
    ///
    /// `cargo test --release icon_dump -- --ignored --nocapture` writes the
    /// decoded tile as raw RGBA beside the temp folder, so the picture the
    /// notification area gets can be checked by eye rather than by adjective.
    #[test]
    #[ignore]
    fn dump_the_decoded_tile() {
        for size in [16u32, 24, 32] {
            let (rgba, w, h) = super::ico_entry(super::TILE, size).expect("decodes");
            let path = std::env::temp_dir().join(format!("spalevoice-tray-{w}x{h}.rgba"));
            std::fs::write(&path, &rgba).expect("writable");
            println!("wrote {} ({w}x{h}, {} bytes)", path.display(), rgba.len());
        }
    }
}
