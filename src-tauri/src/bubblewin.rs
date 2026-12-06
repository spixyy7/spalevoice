use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use tauri::AppHandle;

// ─── What the pill knows ─────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Voice {
    Idle,
    Recording,
    Processing,
    Success,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Tap to start and stop; drag to move.
    Toggle,
    /// Press to talk, release to stop; repositioned from Settings.
    Hold,
}

/// A press in flight: where the cursor and the window were when it started,
/// in physical screen pixels, and whether it has moved far enough to be a drag.
#[derive(Clone, Copy, Debug)]
struct Drag {
    cursor: (i32, i32),
    window: (i32, i32),
    moved: bool,
}

/// Window-relative hit rectangle in physical pixels: x, y, w, h. Empty when the
/// thing is not on screen.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Hit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Hit {
    fn contains(&self, px: i32, py: i32) -> bool {
        self.w > 0.0
            && (px as f32) >= self.x
            && (px as f32) < self.x + self.w
            && (py as f32) >= self.y
            && (py as f32) < self.y + self.h
    }
}

/// Everything the drawing depends on, and everything the window thread needs
/// to answer a click. One mutex; nothing in here is held across a call out.
struct Model {
    app: Option<AppHandle>,
    /// The HWND as an integer, so it can live in a static. Zero: no window.
    hwnd: isize,
    dpi: f64,
    visible: bool,
    /// The window's top-left in LOGICAL pixels (the units the rest of the app
    /// — placement, the saved bounds, the Electron build — uses).
    x: f64,
    y: f64,
    cloud: f64,
    top: bool,
    auto_hide: bool,
    mode: Mode,
    voice: Voice,
    levels: [f64; BARS],
    hover: bool,
    pressed: bool,
    drag: Option<Drag>,
    /// A hold-to-talk press in flight.
    hold: bool,
    /// When the button went down, so the release can tell a tap from a hold.
    press_at: Instant,
    /// When the current voice state began — the animations run off it.
    since: Instant,
    /// The width the pill had when the state changed, for the growth tween.
    width_from: f64,
    hit_cancel: Hit,
    hit_stop: Hit,
    /// The rendered window size in physical px, so `size_logical` can answer
    /// without re-laying-out.
    size_px: (i32, i32),
}

static MODEL: OnceLock<Mutex<Model>> = OnceLock::new();

/// A press shorter than this that never moved is a tap — what a finger does to
/// a button — and not a hold.
const TAP_MS: u128 = 350;

/// What a release of the button means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpAction {
    Nothing,
    /// End the hold-to-talk session this press started.
    HoldStop,
    /// The pill was dragged: remember where it landed.
    DragEnd,
    Cancel,
    Stop,
    Toggle,
    /// A hold press that turned out to be a tap: the session it started stays
    /// open, and the next tap ends it.
    KeepRecording,
}

/// Everything a release is judged by.
pub struct Release {
    pub hold: bool,
    pub moved: bool,
    pub over_cancel: bool,
    pub over_stop: bool,
    pub mode: Mode,
    pub voice: Voice,
    pub tap: bool,
}

/// Hold-to-talk gets BOTH gestures. A long press is the microphone for as long
/// as it is held; a tap starts a session that the next tap ends — so a person
/// who chose "hold" can still say something long without keeping a finger on
/// the pill, and so the logo works the way it does in toggle mode: once to
/// start, once more to send what was said. The second tap lands on a pill that
/// is already recording, and the press that made it never armed the mic (see
/// `on_down`), so it arrives here as a plain press in hold mode.
pub fn up_action(r: &Release) -> UpAction {
    if r.hold {
        return if r.tap && !r.moved { UpAction::KeepRecording } else { UpAction::HoldStop };
    }
    if r.moved {
        return UpAction::DragEnd;
    }
    if r.over_cancel {
        return UpAction::Cancel;
    }
    if r.over_stop {
        return UpAction::Stop;
    }
    match r.mode {
        Mode::Toggle => UpAction::Toggle,
        Mode::Hold if r.voice == Voice::Recording => UpAction::Stop,
        Mode::Hold => UpAction::Nothing,
    }
}

fn model() -> &'static Mutex<Model> {
    MODEL.get_or_init(|| {
        Mutex::new(Model {
            app: None,
            hwnd: 0,
            dpi: 1.0,
            visible: false,
            x: 32.0,
            y: 32.0,
            cloud: 1.0,
            top: true,
            auto_hide: false,
            mode: Mode::Toggle,
            voice: Voice::Idle,
            levels: [0.0; BARS],
            hover: false,
            pressed: false,
            drag: None,
            hold: false,
            press_at: Instant::now(),
            since: Instant::now(),
            width_from: 0.0,
            hit_cancel: Hit::default(),
            hit_stop: Hit::default(),
            size_px: (0, 0),
        })
    })
}

/// Read the four settings the pill draws from.
fn read_settings(m: &mut Model) {
    let s = crate::config::settings();
    m.cloud = s.get("cloudSize").and_then(serde_json::Value::as_f64).unwrap_or(1.0).clamp(0.75, 1.5);
    m.auto_hide = s.get("cloudAutoHide").and_then(serde_json::Value::as_bool).unwrap_or(false);
    m.top = s.get("cloudAlwaysOnTop").and_then(serde_json::Value::as_bool).unwrap_or(true);
    m.mode = match s.get("recordingMode").and_then(serde_json::Value::as_str) {
        Some("hold") | Some("ptt") => Mode::Hold,
        _ => Mode::Toggle,
    };
}


/// Transparent gutter around the capsule, logical px. Clicks pass through it —
/// a layered window is hit-tested by alpha — so it costs nothing; it exists so
/// the capsule's antialiased edge never touches the bitmap's edge.
pub const PAD: f64 = 2.0;

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub h: f64,
    pub compact: bool,
    pub pad_idle: f64,
    pub pad: f64,
    pub gap: f64,
    pub logo: f64,
    pub letter: f64,
    pub bars_w: f64,
    pub bars_h: f64,
    pub bar_w: f64,
    pub bar_gap: f64,
    pub btn: f64,
    pub ctl_gap: f64,
    pub icon: f64,
}

/// A 40 px square anchor expands into a level and transport dock. All sizes
/// use one proportional grid, including accessibility sizes and display DPI.
pub fn metrics(cloud: f64) -> Metrics {
    let h = (40.0 * cloud.clamp(0.75, 1.5)).round();
    let k = h / 40.0;
    Metrics { h, compact: h < 36.0, pad_idle: 7.0 * k, pad: 7.0 * k,
        gap: 8.0 * k, logo: 24.0 * k, letter: 18.0 * k,
        bars_w: 64.0 * k, bars_h: 18.0 * k, bar_w: 3.0 * k,
        bar_gap: 2.0 * k, btn: 26.0 * k, ctl_gap: 6.0 * k, icon: 14.0 * k }
}

/// What the pill is showing, and therefore how wide it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    /// The mark alone.
    Rest,
    /// Mark, seam, meter — hold-to-talk has no transport.
    Listening,
    /// Mark, seam, meter, cancel, stop.
    ListeningWithControls,
}

pub fn pill_width(m: &Metrics, shape: Shape) -> f64 {
    let border = 2.0;
    match shape {
        Shape::Rest => border + 2.0 * m.pad_idle + m.logo,
        Shape::Listening => border + 2.0 * m.pad + m.logo + m.gap + m.bars_w,
        Shape::ListeningWithControls => {
            border + 2.0 * m.pad + m.logo + m.gap + m.bars_w + m.gap + m.btn + m.ctl_gap + m.btn
        }
    }
}

/// The widest the window ever is, for the placement maths that keeps a bubble
/// parked in a right-hand corner on the screen when it grows.
pub fn max_window_size(cloud: f64) -> (f64, f64) {
    let m = metrics(cloud);
    (pill_width(&m, Shape::ListeningWithControls) + 2.0 * PAD, m.h + 2.0 * PAD)
}

pub fn rest_window_size(cloud: f64) -> (f64, f64) {
    let m = metrics(cloud);
    (pill_width(&m, Shape::Rest) + 2.0 * PAD, m.h + 2.0 * PAD)
}

/// How many moments of sound the voice line shows, the oldest on the left.
pub const BARS: usize = 13;

/// How tall one bar of the voice line is, as a share of the line's height.
///
/// Each bar is an actual recent mic sample, with no decorative envelope.
/// Square-root compression makes quiet speech visible without amplifying peaks.
/// Silence is zero: the dot a silent bar shrinks to is the drawing's business.
pub fn bar(level: f64) -> f64 {
    if level.is_finite() { level.clamp(0.0, 1.0).sqrt() } else { 0.0 }
}

/// A bar's width and the gap beside it, in whole device pixels, so every bar of
/// the line has the same crisp edges at 125% and 150% as at 100%. The bar is
/// rounded first and the gap takes what is left, never less than one pixel.
pub fn bar_grid(avail: f32, bar: f32, gap: f32) -> (f32, f32) {
    let n = BARS as f32;
    let bw = (bar + 0.25).floor().max(1.0);
    let room = ((avail - n * bw) / (n - 1.0)).floor();
    (bw, gap.round().min(room).max(1.0))
}

// ─── A pixel buffer with signed-distance drawing ─────────────────────────────

/// Premultiplied RGBA, f32 per channel, top-down rows.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; 4]>,
}

/// A straight colour, before premultiplication: r, g, b, a in 0..1.
#[derive(Clone, Copy, Debug)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

fn cov(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

fn sd_round_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let qx = (px - cx).abs() - (w / 2.0 - r);
    let qy = (py - cy).abs() - (h / 2.0 - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn sd_circle(px: f32, py: f32, cx: f32, cy: f32, r: f32) -> f32 {
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt() - r
}

fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, half: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (ax + t * dx, ay + t * dy);
    ((px - qx) * (px - qx) + (py - qy) * (py - qy)).sqrt() - half
}

impl Canvas {
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0.0; 4]; w * h] }
    }

    /// Blend a colour at `coverage` over one pixel — premultiplied src-over.
    #[inline]
    fn blend(&mut self, x: usize, y: usize, c: Rgba, coverage: f32) {
        if coverage <= 0.0 || x >= self.w || y >= self.h {
            return;
        }
        let a = c.3 * coverage;
        let p = &mut self.px[y * self.w + x];
        let inv = 1.0 - a;
        p[0] = c.0 * a + p[0] * inv;
        p[1] = c.1 * a + p[1] * inv;
        p[2] = c.2 * a + p[2] * inv;
        p[3] = a + p[3] * inv;
    }

    /// Run a distance function over a bounding box and paint its coverage.
    fn paint<F: Fn(f32, f32) -> f32>(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgba, sd: F) {
        let xa = (x0.floor() - 1.0).max(0.0) as usize;
        let ya = (y0.floor() - 1.0).max(0.0) as usize;
        let xb = ((x1.ceil() + 1.0).max(0.0) as usize).min(self.w);
        let yb = ((y1.ceil() + 1.0).max(0.0) as usize).min(self.h);
        for y in ya..yb {
            for x in xa..xb {
                let d = sd(x as f32 + 0.5, y as f32 + 0.5);
                let k = cov(d);
                if k > 0.0 {
                    self.blend(x, y, c, k);
                }
            }
        }
    }

    pub fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgba) {
        self.paint(x, y, x + w, y + h, c, |px, py| sd_round_rect(px, py, x, y, w, h, r));
    }

    /// A 1 px ring just inside the edge of a rounded rect — a CSS border.
    pub fn round_rect_border(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Rgba) {
        self.paint(x, y, x + w, y + h, c, |px, py| {
            let d = sd_round_rect(px, py, x, y, w, h, r);
            // Inside the outer edge (d <= 0) and within `width` of it. (This
            // used to read `(d + width).max(-d)`, which is positive everywhere:
            // the border was computed for every frame and never once drawn.)
            d.max(-d - width)
        });
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Rgba) {
        self.paint(cx - r, cy - r, cx + r, cy + r, c, |px, py| sd_circle(px, py, cx, cy, r));
    }

    pub fn line(&mut self, ax: f32, ay: f32, bx: f32, by: f32, width: f32, c: Rgba) {
        let half = width / 2.0;
        self.paint(ax.min(bx) - half, ay.min(by) - half, ax.max(bx) + half, ay.max(by) + half, c, |px, py| {
            sd_segment(px, py, ax, ay, bx, by, half)
        });
    }

    /// A ring (stroked circle), optionally only the arc from `a0` to `a1`
    /// radians. The arc's ends are hard; at 16 px that is invisible.
    pub fn ring(&mut self, cx: f32, cy: f32, r: f32, width: f32, arc: Option<(f32, f32)>, c: Rgba) {
        let half = width / 2.0;
        self.paint(cx - r - half, cy - r - half, cx + r + half, cy + r + half, c, |px, py| {
            let d = (sd_circle(px, py, cx, cy, r)).abs() - half;
            match arc {
                None => d,
                Some((a0, a1)) => {
                    let mut ang = (py - cy).atan2(px - cx);
                    let mut lo = a0 % std::f32::consts::TAU;
                    let mut hi = a1 % std::f32::consts::TAU;
                    if lo < 0.0 {
                        lo += std::f32::consts::TAU;
                    }
                    if hi < 0.0 {
                        hi += std::f32::consts::TAU;
                    }
                    if ang < 0.0 {
                        ang += std::f32::consts::TAU;
                    }
                    let inside = if lo <= hi { ang >= lo && ang <= hi } else { ang >= lo || ang <= hi };
                    if inside {
                        d
                    } else {
                        1.0
                    }
                }
            }
        });
    }

    /// Fill a closed polygon with 4x4 supersampled even-odd coverage, drawn at
    /// `scale` with its origin at (ox, oy). Used for the mark; everything else
    /// here is a distance field.
    pub fn polygon(&mut self, pts: &[(f32, f32)], ox: f32, oy: f32, scale: f32, c: Rgba) {
        if pts.len() < 3 {
            return;
        }
        let mask = polygon_mask(pts, ox, oy, scale, self.w, self.h);
        for (i, k) in mask.iter().enumerate() {
            if *k > 0.0 {
                self.blend(i % self.w, i / self.w, c, *k);
            }
        }
    }

    /// Premultiplied BGRA bytes, top-down — what a 32-bit DIB section holds.
    pub fn to_bgra(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.w * self.h * 4);
        for p in &self.px {
            let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.push(q(p[2]));
            out.push(q(p[1]));
            out.push(q(p[0]));
            out.push(q(p[3]));
        }
        out
    }
}

/// Coverage per pixel for a polygon, 16 samples per pixel, even-odd rule.
fn polygon_mask(pts: &[(f32, f32)], ox: f32, oy: f32, scale: f32, w: usize, h: usize) -> Vec<f32> {
    let poly: Vec<(f32, f32)> = pts.iter().map(|(x, y)| (ox + x * scale, oy + y * scale)).collect();
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in &poly {
        x0 = x0.min(*x);
        y0 = y0.min(*y);
        x1 = x1.max(*x);
        y1 = y1.max(*y);
    }
    let mut mask = vec![0.0f32; w * h];
    let xa = (x0.floor().max(0.0)) as usize;
    let ya = (y0.floor().max(0.0)) as usize;
    let xb = ((x1.ceil() + 1.0).max(0.0) as usize).min(w);
    let yb = ((y1.ceil() + 1.0).max(0.0) as usize).min(h);
    let n = poly.len();
    for y in ya..yb {
        for x in xa..xb {
            let mut hits = 0u32;
            for s in 0..4 {
                for t in 0..4 {
                    let sx = x as f32 + (s as f32 + 0.5) / 4.0;
                    let sy = y as f32 + (t as f32 + 0.5) / 4.0;
                    let mut inside = false;
                    let mut j = n - 1;
                    for i in 0..n {
                        let (xi, yi) = poly[i];
                        let (xj, yj) = poly[j];
                        if (yi > sy) != (yj > sy) {
                            let xc = xj + (sy - yj) * (xi - xj) / (yi - yj);
                            if sx < xc {
                                inside = !inside;
                            }
                        }
                        j = i;
                    }
                    if inside {
                        hits += 1;
                    }
                }
            }
            mask[y * w + x] = hits as f32 / 16.0;
        }
    }
    mask
}

// ─── The mark ────────────────────────────────────────────────────────────────

/// Build-time extraction keeps SpaleMark.tsx the sole authored outline.
/// Only the exact polygon data reaches the native binary.
const MARK_PATH: &str = include_str!(concat!(env!("OUT_DIR"), "/spale-mark.path"));

static MARK: OnceLock<(Vec<(f32, f32)>, f32, f32, f32, f32)> = OnceLock::new();

/// The outline as a polygon in its own 0..100 space, plus its bounding box.
fn mark() -> &'static (Vec<(f32, f32)>, f32, f32, f32, f32) {
    MARK.get_or_init(|| {
        let path = MARK_PATH;
        let mut pts: Vec<(f32, f32)> = Vec::new();
        let mut it = path.split_whitespace().peekable();
        while let Some(tok) = it.next() {
            match tok {
                "M" | "L" => {
                    let x = it.next().and_then(|v| v.parse::<f32>().ok());
                    let y = it.next().and_then(|v| v.parse::<f32>().ok());
                    if let (Some(x), Some(y)) = (x, y) {
                        pts.push((x, y));
                    }
                }
                _ => {}
            }
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for (x, y) in &pts {
            x0 = x0.min(*x);
            y0 = y0.min(*y);
            x1 = x1.max(*x);
            y1 = y1.max(*y);
        }
        if pts.is_empty() {
            (pts, 0.0, 0.0, 1.0, 1.0)
        } else {
            (pts, x0, y0, x1, y1)
        }
    })
}

// ─── The picture ─────────────────────────────────────────────────────────────
//
// THE PILL IS THE APP'S ICON, AFLOAT. Its body is the tile the settings window
// shows beside its name (`.sv-brand-tile`): the same grey, the same hairline
// and the same pale letter, in both themes, because it is the icon and the icon
// does not change with the theme. What it grows into while it listens is made
// of the interface's own parts and of nothing else:
//
//   • the level is the voice line (`.sv-vline`): bars about a centre line, a
//     dot where there was no sound, and amber — `--sv-signal`, which in this
//     product means live input and nothing but live input;
//   • stop is the outlined key that the home page's button turns into while it
//     listens ("the way out, so it steps back"), and cancel is a bare cross;
//   • a fault is `--sv-over-ink`.
//
// Nothing here is green. Green is a healthy engine on the settings page; it has
// never meant recording, and it does not mean "delivered" either.

const fn hex(rgb: u32) -> Rgba {
    Rgba(((rgb >> 16) & 0xFF) as f32 / 255.0, ((rgb >> 8) & 0xFF) as f32 / 255.0, (rgb & 0xFF) as f32 / 255.0, 1.0)
}

/// `.sv-brand-tile`, and the same tile under `--sv-hover`.
const TILE: Rgba = hex(0x2A2D33);
const TILE_HOVER: Rgba = hex(0x36393E);
const EDGE: Rgba = hex(0x3A3E46);
const EDGE_HOVER: Rgba = hex(0x4A4F58);
/// The tile's letter; `--sv-ink-dim` and `--sv-ink-faint` of the dark theme.
const INK: Rgba = hex(0xF2F3F5);
const INK_DIM: Rgba = hex(0xA2A6AE);
const INK_FAINT: Rgba = hex(0x8B9098);
/// `--sv-signal`: live input.
const SIGNAL: Rgba = hex(0xFFB02E);
/// `--sv-over-ink`: a fault.
const OVER: Rgba = hex(0xFF8A7E);

/// A frame: the pixels, and where the buttons landed.
pub struct Frame {
    pub canvas: Canvas,
    pub hit_cancel: Hit,
    pub hit_stop: Hit,
    /// Whether something is still moving, so the caller keeps a timer running.
    pub animating: bool,
}

/// What a frame needs to know. Separate from `Model` so drawing is a pure
/// function that tests can call.
#[derive(Clone, Debug)]
pub struct Scene {
    pub cloud: f64,
    pub dpi: f64,
    pub voice: Voice,
    pub mode: Mode,
    pub levels: [f64; BARS],
    pub hover: bool,
    pub pressed: bool,
    /// Seconds since the voice state changed.
    pub t: f64,
    /// The pill's width when the state changed, logical px, for the growth
    /// tween. Zero means "do not tween".
    pub width_from: f64,
}

fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

pub fn shape_for(scene: &Scene) -> Shape {
    if scene.voice != Voice::Recording {
        Shape::Rest
    } else if scene.mode == Mode::Toggle {
        Shape::ListeningWithControls
    } else {
        Shape::Listening
    }
}

/// Draw the pill. Every measurement is logical and scaled by `dpi` at the
/// last moment, so the same picture comes out at 100%, 125% and 150%.
pub fn draw(scene: &Scene) -> Frame {
    let m = metrics(scene.cloud);
    let s = scene.dpi as f32;
    let shape = shape_for(scene);
    let target_w = pill_width(&m, shape);
    let (width, growing) = if scene.width_from > 0.0 && (scene.width_from - target_w).abs() > 0.5 && scene.t < 0.2 {
        (scene.width_from + (target_w - scene.width_from) * ease_out(scene.t / 0.2), true)
    } else {
        (target_w, false)
    };
    let win_w = ((width + 2.0 * PAD) * scene.dpi).ceil() as usize;
    let win_h = ((m.h + 2.0 * PAD) * scene.dpi).ceil() as usize;
    let mut c = Canvas::new(win_w.max(1), win_h.max(1));

    // ── The capsule ─────────────────────────────────────────────────────────
    let px = |v: f64| (v * scene.dpi) as f32;
    let (mut x, mut y, w, h) = (px(PAD), px(PAD), px(width), px(m.h));
    if scene.pressed {
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let (nw, nh) = (w * 0.95, h * 0.95);
        x = cx - nw / 2.0;
        y = cy - nh / 2.0;
        let r = nh * CORNER;
        c.round_rect(x, y, nw, nh, r, if scene.hover { TILE_HOVER } else { TILE });
        c.round_rect_border(x, y, nw, nh, r, s, if scene.hover { EDGE_HOVER } else { EDGE });
        draw_contents(&mut c, &m, scene, shape, x, y, nw, nh, s, growing);
    } else {
        let r = h * CORNER;
        c.round_rect(x, y, w, h, r, if scene.hover { TILE_HOVER } else { TILE });
        c.round_rect_border(x, y, w, h, r, s, if scene.hover { EDGE_HOVER } else { EDGE });
        draw_contents(&mut c, &m, scene, shape, x, y, w, h, s, growing);
    }
    let (hit_cancel, hit_stop) = hits(&m, scene, shape, px(PAD), px(PAD), px(width), px(m.h), s);
    let animating = growing || scene.voice == Voice::Processing || (scene.t < 0.5 && matches!(scene.voice, Voice::Recording | Voice::Success | Voice::Error));
    Frame { canvas: c, hit_cancel, hit_stop, animating }
}

/// The tile's corner, as a share of its height: `border-radius: 22%`. The edge
/// is one hairline in every state — the pill says it is listening with the
/// voice line, not by changing its outline.
const CORNER: f32 = 0.22;

/// Where the controls sit for a given box — shared by drawing and hit-testing
/// so the two can never disagree.
fn layout(m: &Metrics, shape: Shape, x: f32, y: f32, w: f32, h: f32, s: f32) -> (f32, Option<(f32, f32, f32)>, Option<(f32, f32)>) {
    // Returns: logo left; (seam x, bars x, bars right); (cancel x, stop x).
    let l = |v: f64| v as f32 * s;
    let at_rest = matches!(shape, Shape::Rest);
    let pad = if at_rest { l(m.pad_idle) } else { l(m.pad) };
    let _ = (y, h, w);
    let mut cx = x + s + pad; // 1 px border
    let logo_x = cx;
    cx += l(m.logo);
    if at_rest {
        return (logo_x, None, None);
    }
    cx += l(m.gap);
    let seam_x = cx;
    let bars_x = cx;
    cx += l(m.bars_w);
    let bars_r = cx;
    if shape == Shape::Listening {
        return (logo_x, Some((seam_x, bars_x, bars_r)), None);
    }
    cx += l(m.gap);
    let cancel_x = cx;
    cx += l(m.btn) + l(m.ctl_gap);
    let stop_x = cx;
    (logo_x, Some((seam_x, bars_x, bars_r)), Some((cancel_x, stop_x)))
}

fn hits(m: &Metrics, _scene: &Scene, shape: Shape, x: f32, y: f32, w: f32, h: f32, s: f32) -> (Hit, Hit) {
    let (_, _, ctl) = layout(m, shape, x, y, w, h, s);
    match ctl {
        Some((cx, sx)) => {
            let b = m.btn as f32 * s;
            let ty = y + (h - b) / 2.0;
            (Hit { x: cx, y: ty, w: b, h: b }, Hit { x: sx, y: ty, w: b, h: b })
        }
        None => (Hit::default(), Hit::default()),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_contents(c: &mut Canvas, m: &Metrics, scene: &Scene, shape: Shape, x: f32, y: f32, w: f32, h: f32, s: f32, growing: bool) {
    let l = |v: f64| v as f32 * s;
    let (logo_x, meter, ctl) = layout(m, shape, x, y, w, h, s);
    let mid = y + h / 2.0;

    // ── The anchor: the mark, or what is standing in for it ─────────────────
    let logo = l(m.logo);
    let (ax, ay) = (logo_x + logo / 2.0, mid);
    match scene.voice {
        Voice::Processing => {
            // `.sv-proc`: three quarters of a ring, one turn in 720 ms.
            let r = l(if m.compact { 6.0 } else { 7.0 });
            let a0 = (scene.t / 0.72 * std::f64::consts::TAU) as f32;
            c.ring(ax, ay, r, 2.0 * s, Some((a0, a0 + 1.5 * std::f32::consts::PI)), INK);
        }
        Voice::Success => {
            let k = pop(scene.t);
            let z = l(if m.compact { 14.0 } else { 16.0 }) * k;
            // lucide check: (20,6) (9,17) (4,12) in a 24 box.
            let p = |u: f32, v: f32| (ax - z / 2.0 + u / 24.0 * z, ay - z / 2.0 + v / 24.0 * z);
            let (a, b, d) = (p(4.0, 12.0), p(9.0, 17.0), p(20.0, 6.0));
            let wdt = 2.5 / 24.0 * z;
            c.line(a.0, a.1, b.0, b.1, wdt, INK);
            c.line(b.0, b.1, d.0, d.1, wdt, INK);
        }
        Voice::Error => {
            let k = pop(scene.t);
            let z = l(if m.compact { 13.0 } else { 15.0 }) * k;
            let p = |u: f32, v: f32| (ax - z / 2.0 + u / 24.0 * z, ay - z / 2.0 + v / 24.0 * z);
            // lucide triangle-alert, simplified: the triangle and the mark.
            let (t1, t2, t3) = (p(12.0, 3.0), p(22.0, 20.0), p(2.0, 20.0));
            let wdt = 2.25 / 24.0 * z;
            c.line(t1.0, t1.1, t2.0, t2.1, wdt, OVER);
            c.line(t2.0, t2.1, t3.0, t3.1, wdt, OVER);
            c.line(t3.0, t3.1, t1.0, t1.1, wdt, OVER);
            let (e1, e2, e3) = (p(12.0, 9.0), p(12.0, 13.0), p(12.0, 17.0));
            c.line(e1.0, e1.1, e2.0, e2.1, wdt, OVER);
            c.circle(e3.0, e3.1, wdt * 0.6, OVER);
        }
        _ => {
            let letter = l(m.letter);
            let (pts, x0, y0, x1, y1) = mark();
            let scale = letter / (y1 - y0).max(1.0);
            let mw = (x1 - x0) * scale;
            let ox = ax - mw / 2.0 - x0 * scale;
            let oy = ay - letter / 2.0 - y0 * scale;
            c.polygon(pts, ox, oy, scale, INK);
        }
    }

    // ── The voice line: what was heard, the newest moment on the right ──────
    // A bar is as tall as its moment was loud, about the centre line, and a
    // moment of silence is a dot. It only ever exists while the pill listens,
    // so it is always the signal colour.
    if let Some((_seam_x, bars_x, _)) = meter {
        let (bw, gap) = bar_grid(l(m.bars_w), l(m.bar_w), l(m.bar_gap));
        let n = BARS as f32;
        let start = (bars_x + (l(m.bars_w) - n * bw - (n - 1.0) * gap) / 2.0).round();
        for (i, level) in scene.levels.iter().enumerate() {
            let bh = (l(m.bars_h) * bar(*level) as f32).max(bw);
            c.round_rect(start + i as f32 * (bw + gap), mid - bh / 2.0, bw, bh, bw / 2.0, SIGNAL);
        }
        let _ = growing;
    }

    // ── The transport ───────────────────────────────────────────────────────
    if let Some((cancel_x, stop_x)) = ctl {
        let b = l(m.btn);
        let ty = mid - b / 2.0;
        let stroke = 1.6 / 14.0 * l(m.icon);
        // Cancel: a bare cross, the quieter of the two.
        let (cx, cy) = (cancel_x + b / 2.0, ty + b / 2.0);
        let r = l(m.icon) * 0.27;
        c.line(cx - r, cy - r, cx + r, cy + r, stroke, INK_DIM);
        c.line(cx + r, cy - r, cx - r, cy + r, stroke, INK_DIM);
        // Stop: `.sv-talk.stop`, an outline around the square.
        let (sx, sy) = (stop_x + b / 2.0, ty + b / 2.0);
        c.round_rect_border(stop_x, ty, b, b, b * 0.22, s, INK_FAINT);
        let q = l(if m.compact { 7.0 } else { 8.0 });
        c.round_rect(sx - q / 2.0, sy - q / 2.0, q, q, q * 0.18, INK);
    }
}

/// The 280 ms spring the tick and the fault glyph land on: .72 → 1.
fn pop(t: f64) -> f32 {
    if t >= 0.28 {
        return 1.0;
    }
    let u = (t / 0.28) as f32;
    // Overshoot a little, then settle.
    let e = 1.0 - (1.0 - u).powi(3);
    0.72 + 0.28 * e + 0.06 * (u * std::f32::consts::PI).sin()
}

// ─── The window ──────────────────────────────────────────────────────────────

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, KillTimer,
        LoadCursorW, PostMessageW, RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
        UpdateLayeredWindow, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MSG, SWP_NOACTIVATE, SWP_NOMOVE,
        SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WINDOW_EX_STYLE, WM_APP, WM_DPICHANGED,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const WM_REFRESH: u32 = WM_APP + 1;
    const WM_PLACE: u32 = WM_APP + 2;
    const WM_SHOWME: u32 = WM_APP + 3;
    const WM_HIDEME: u32 = WM_APP + 4;
    const WM_ZORDER: u32 = WM_APP + 5;
    const TIMER_ANIM: usize = 1;

    fn hwnd() -> Option<HWND> {
        let h = model().lock().unwrap().hwnd;
        if h == 0 {
            None
        } else {
            Some(HWND(h as *mut core::ffi::c_void))
        }
    }

    fn post(msg: u32) {
        if let Some(h) = hwnd() {
            unsafe {
                let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Make sure the window exists (on its own thread) and remember the app.
    pub fn ensure(app: &AppHandle) {
        {
            let mut m = model().lock().unwrap();
            m.app = Some(app.clone());
            if m.hwnd != 0 {
                return;
            }
            read_settings(&mut m);
        }
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("bubble".into())
            .spawn(move || unsafe { run(tx) })
            .expect("bubble thread");
        // Wait for the HWND so the first show never races the creation.
        let _ = rx.recv_timeout(std::time::Duration::from_secs(5));
    }

    unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_REFRESH | WM_PLACE | WM_TIMER => {
                repaint(h);
                LRESULT(0)
            }
            WM_SHOWME => {
                repaint(h);
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                LRESULT(0)
            }
            WM_HIDEME => {
                let _ = ShowWindow(h, SW_HIDE);
                LRESULT(0)
            }
            WM_ZORDER => {
                let top = model().lock().unwrap().top;
                let _ = SetWindowPos(
                    h,
                    Some(if top { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let dpi = (wp.0 & 0xffff) as f64 / 96.0;
                model().lock().unwrap().dpi = dpi;
                repaint(h);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let (mode, over_button) = {
                    let m = model().lock().unwrap();
                    let (x, y) = cursor_in_window(h);
                    (m.mode, m.hit_cancel.contains(x, y) || m.hit_stop.contains(x, y))
                };
                let id = if over_button || mode == Mode::Toggle { IDC_HAND } else { IDC_ARROW };
                if let Ok(c) = LoadCursorW(None, id) {
                    SetCursor(Some(c));
                }
                LRESULT(1)
            }
            WM_MOUSEMOVE => {
                on_mouse_move(h, lp);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                {
                    let mut m = model().lock().unwrap();
                    m.hover = false;
                }
                repaint(h);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                on_down(h, lp);
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                on_up(h, lp);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                on_context(h);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }

    fn cursor_in_window(h: HWND) -> (i32, i32) {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            (p.x - r.left, p.y - r.top)
        }
    }

    fn lparam_xy(lp: LPARAM) -> (i32, i32) {
        ((lp.0 & 0xffff) as i16 as i32, ((lp.0 >> 16) & 0xffff) as i16 as i32)
    }

    unsafe fn on_mouse_move(h: HWND, lp: LPARAM) {
        let (x, y) = lparam_xy(lp);
        let mut move_to: Option<(i32, i32)> = None;
        let mut changed = false;
        {
            let mut m = model().lock().unwrap();
            if !m.hover {
                m.hover = true;
                changed = true;
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            let mode = m.mode;
            if let Some(d) = m.drag.as_mut() {
                if mode == Mode::Toggle {
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let (dx, dy) = (p.x - d.cursor.0, p.y - d.cursor.1);
                    if !d.moved && ((dx * dx + dy * dy) as f64).sqrt() > 4.0 {
                        d.moved = true;
                    }
                    if d.moved {
                        move_to = Some((d.window.0 + dx, d.window.1 + dy));
                    }
                }
            }
            let _ = (x, y);
        }
        if let Some((nx, ny)) = move_to {
            let _ = SetWindowPos(h, None, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            let dpi = model().lock().unwrap().dpi;
            let mut m = model().lock().unwrap();
            m.x = nx as f64 / dpi;
            m.y = ny as f64 / dpi;
        } else if changed {
            repaint(h);
        }
    }

    unsafe fn on_down(h: HWND, lp: LPARAM) {
        let _ = lp;
        let app;
        let start_hold;
        {
            let mut m = model().lock().unwrap();
            app = m.app.clone();
            m.pressed = true;
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            m.drag = Some(Drag { cursor: (p.x, p.y), window: (r.left, r.top), moved: false });
            m.press_at = Instant::now();
            // Hold-to-talk: the press IS the microphone. Not on a pill that is
            // already recording — that is the second tap of tap-to-start,
            // tap-to-send, and the release ends it.
            start_hold = m.mode == Mode::Hold && m.voice != Voice::Recording;
            if start_hold {
                m.hold = true;
            }
        }
        SetCapture(h);
        repaint(h);
        if start_hold {
            if let Some(app) = app {
                crate::relay::hold_start(&app, crate::relay::Source::Bubble);
            }
        }
    }

    unsafe fn on_up(h: HWND, lp: LPARAM) {
        let (x, y) = lparam_xy(lp);
        let _ = ReleaseCapture();
        let app;
        let action;
        let (fx, fy);
        {
            let mut m = model().lock().unwrap();
            app = m.app.clone();
            m.pressed = false;
            let drag = m.drag.take();
            let hold = std::mem::replace(&mut m.hold, false);
            action = up_action(&Release {
                hold,
                moved: drag.map(|d| d.moved).unwrap_or(false),
                over_cancel: m.hit_cancel.contains(x, y),
                over_stop: m.hit_stop.contains(x, y),
                mode: m.mode,
                voice: m.voice,
                tap: m.press_at.elapsed().as_millis() < TAP_MS,
            });
            fx = m.x;
            fy = m.y;
        }
        repaint(h);
        let Some(app) = app else { return };
        match action {
            UpAction::HoldStop | UpAction::Stop => {
                crate::relay::hold_stop(&app, crate::relay::Source::Bubble)
            }
            UpAction::DragEnd => crate::bubble::finish_drag(&app, fx, fy),
            UpAction::Cancel => crate::relay::cancel(&app, "bubble"),
            UpAction::Toggle => crate::relay::toggle(&app, crate::relay::Source::Bubble),
            UpAction::KeepRecording | UpAction::Nothing => {}
        }
    }

    unsafe fn on_context(h: HWND) {
        let app = model().lock().unwrap().app.clone();
        let Some(app) = app else { return };
        match crate::bubble::context_menu_at(h) {
            crate::bubble::MenuChoice::Toggle => crate::relay::toggle(&app, crate::relay::Source::Menu),
            crate::bubble::MenuChoice::OpenSettings => {
                let _ = crate::panels::open_settings(&app);
            }
            crate::bubble::MenuChoice::HideBubble => crate::bubble::close(&app),
            crate::bubble::MenuChoice::Quit => app.exit(0),
            crate::bubble::MenuChoice::None => {}
        }
    }

    /// Draw the model and hand the bitmap to Windows — position, size and
    /// pixels in one call, so a size change can never show a partial frame.
    unsafe fn repaint(h: HWND) {
        let (scene, x, y, dpi, dim) = {
            let m = model().lock().unwrap();
            let t = m.since.elapsed().as_secs_f64();
            (
                Scene {
                    cloud: m.cloud,
                    dpi: m.dpi,
                    voice: m.voice,
                    mode: m.mode,
                    levels: m.levels,
                    hover: m.hover,
                    pressed: m.pressed,
                    t,
                    width_from: m.width_from,
                },
                m.x,
                m.y,
                m.dpi,
                m.auto_hide && m.voice == Voice::Idle && !m.hover,
            )
        };
        let frame = draw(&scene);
        let (w, hh) = (frame.canvas.w as i32, frame.canvas.h as i32);
        let bytes = frame.canvas.to_bgra();

        let hdc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -hh, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(hdc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc);
            return;
        };
        if !bits.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), bits as *mut u8, bytes.len());
        }
        let old = SelectObject(hdc, HGDIOBJ(dib.0));
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            // cloudAutoHide: the whole pill recedes to .32 and comes back under
            // the cursor — one number here, no repaint.
            SourceConstantAlpha: if dim { 82 } else { 255 },
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dst = POINT { x: (x * dpi).round() as i32, y: (y * dpi).round() as i32 };
        let size = SIZE { cx: w, cy: hh };
        let src = POINT { x: 0, y: 0 };
        let _ = UpdateLayeredWindow(h, None, Some(&dst), Some(&size), Some(hdc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(hdc);

        {
            let mut m = model().lock().unwrap();
            m.hit_cancel = frame.hit_cancel;
            m.hit_stop = frame.hit_stop;
            m.size_px = (w, hh);
        }
        if frame.animating {
            SetTimer(Some(h), TIMER_ANIM, 16, None);
        } else {
            let _ = KillTimer(Some(h), TIMER_ANIM);
        }
    }

    unsafe fn run(ready: std::sync::mpsc::Sender<()>) {
        let instance = GetModuleHandleW(None).map(|m| m.into()).unwrap_or_default();
        let class = w!("SpaleVoiceBubble");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class,
            ..Default::default()
        };
        // Registering twice is an error we do not care about: the class outlives
        // the window, and the second window reuses it.
        let _ = RegisterClassW(&wc);

        let (x, y, top, cloud) = {
            let m = model().lock().unwrap();
            (m.x, m.y, m.top, m.cloud)
        };
        let (w, h) = rest_window_size(cloud);
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        if top {
            ex |= WS_EX_TOPMOST;
        }
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(ex.0),
            class,
            // The title is not decoration: inject.rs skips any foreground window
            // whose title contains "spalevoice", which is what stops dictation
            // being typed into the bubble itself.
            w!("SpaleVoice"),
            WS_POPUP,
            x as i32,
            y as i32,
            w as i32,
            h as i32,
            None,
            None,
            Some(instance),
            None,
        ) else {
            crate::logline("[bubble] could not create the layered window");
            let _ = ready.send(());
            return;
        };
        let dpi = GetDpiForWindow(hwnd) as f64 / 96.0;
        {
            let mut m = model().lock().unwrap();
            m.hwnd = hwnd.0 as isize;
            m.dpi = if dpi > 0.0 { dpi } else { 1.0 };
        }
        repaint(hwnd);
        crate::logline(&format!("[bubble] layered window up at {x},{y} (dpi {dpi:.2})"));
        let _ = ready.send(());

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let mut m = model().lock().unwrap();
        m.hwnd = 0;
        let _ = PCWSTR::null();
    }

    // ── What the rest of the app calls ────────────────────────────────────────

    pub fn show() {
        model().lock().unwrap().visible = true;
        post(WM_SHOWME);
    }

    pub fn hide() {
        model().lock().unwrap().visible = false;
        post(WM_HIDEME);
    }

    pub fn is_visible() -> bool {
        let m = model().lock().unwrap();
        m.hwnd != 0 && m.visible
    }

    pub fn exists() -> bool {
        model().lock().unwrap().hwnd != 0
    }

    pub fn set_position(x: f64, y: f64) {
        {
            let mut m = model().lock().unwrap();
            m.x = x;
            m.y = y;
        }
        post(WM_PLACE);
    }

    pub fn position() -> (f64, f64) {
        let m = model().lock().unwrap();
        (m.x, m.y)
    }

    /// The window's current size in logical px.
    pub fn size_logical() -> (f64, f64) {
        let m = model().lock().unwrap();
        if m.size_px.0 == 0 {
            rest_window_size(m.cloud)
        } else {
            (m.size_px.0 as f64 / m.dpi, m.size_px.1 as f64 / m.dpi)
        }
    }

    pub fn set_top(on: bool) {
        model().lock().unwrap().top = on;
        post(WM_ZORDER);
    }

    pub fn settings_changed() {
        {
            let mut m = model().lock().unwrap();
            read_settings(&mut m);
        }
        post(WM_ZORDER);
        post(WM_REFRESH);
    }

    pub fn mic_level(level: f64) {
        {
            let mut m = model().lock().unwrap();
            if m.voice != Voice::Recording {
                return;
            }
            m.levels.rotate_left(1);
            m.levels[BARS - 1] = level.clamp(0.0, 1.0);
        }
        post(WM_REFRESH);
    }

    pub fn voice_state(state: &str) {
        {
            let mut m = model().lock().unwrap();
            let next = match state {
                "recording" => Voice::Recording,
                "processing" => Voice::Processing,
                "success" => Voice::Success,
                "error" => Voice::Error,
                _ => Voice::Idle,
            };
            if next != m.voice {
                // The width the tween starts from is the width on screen now.
                let met = metrics(m.cloud);
                let shape_now = shape_for(&Scene {
                    cloud: m.cloud,
                    dpi: m.dpi,
                    voice: m.voice,
                    mode: m.mode,
                    levels: m.levels,
                    hover: m.hover,
                    pressed: m.pressed,
                    t: 1.0,
                    width_from: 0.0,
                });
                m.width_from = pill_width(&met, shape_now);
                m.voice = next;
                m.since = Instant::now();
                if next != Voice::Recording {
                    m.levels = [0.0; BARS];
                }
            }
        }
        post(WM_REFRESH);
    }

}

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn ensure(_app: &AppHandle) {}
    pub fn show() {}
    pub fn hide() {}
    pub fn is_visible() -> bool {
        false
    }
    pub fn exists() -> bool {
        false
    }
    pub fn set_position(_x: f64, _y: f64) {}
    pub fn position() -> (f64, f64) {
        (0.0, 0.0)
    }
    pub fn size_logical() -> (f64, f64) {
        (0.0, 0.0)
    }
    pub fn set_top(_on: bool) {}
    pub fn settings_changed() {}
    pub fn mic_level(_level: f64) {}
    pub fn voice_state(_state: &str) {}
}

#[cfg(not(windows))]
pub use win::*;

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_mark_preserves_every_point_bound_and_mask() {
        // Test-only source reproduces the exact pre-V1 input. No raw TSX ships.
        const SOURCE: &str = include_str!("../../src/renderer/components/SpaleMark.tsx");
        let s = SOURCE.find("const MARK = '").unwrap() + "const MARK = '".len();
        let e = SOURCE[s..].find('\'').unwrap();
        let path = &SOURCE[s..s + e];
        assert_eq!(MARK_PATH, path);
        let mut legacy: Vec<(f32, f32)> = Vec::new();
        let mut it = path.split_whitespace();
        while let Some(command) = it.next() {
            if command == "M" || command == "L" {
                legacy.push((it.next().unwrap().parse().unwrap(), it.next().unwrap().parse().unwrap()));
            }
        }
        let (points, x0, y0, x1, y1) = mark();
        assert_eq!(points, &legacy);
        let bounds = legacy.iter().fold((f32::MAX, f32::MAX, f32::MIN, f32::MIN), |(a, b, c, d), (x, y)| (a.min(*x), b.min(*y), c.max(*x), d.max(*y)));
        assert_eq!((*x0, *y0, *x1, *y1), bounds);
        for scale in [0.15, 0.23, 0.36, 0.48, 0.64, 1.0] {
            for (ox, oy) in [(0.0, 0.0), (1.125, 2.375), (13.5, 7.25)] {
                let expected = polygon_mask(&legacy, ox, oy, scale, 128, 128);
                let actual = polygon_mask(points, ox, oy, scale, 128, 128);
                assert_eq!(actual.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
            }
        }
    }


    fn scene(voice: Voice, mode: Mode) -> Scene {
        Scene { cloud: 1.0, dpi: 1.0, voice, mode, levels: [0.0; BARS], hover: false, pressed: false, t: 5.0, width_from: 0.0 }
    }

    #[test]
    fn dock_controls_fit_at_every_scale() {
        for cloud in [0.75, 1.0, 1.25, 1.5] {
            let m = metrics(cloud);
            assert!(pill_width(&m, Shape::Rest) < pill_width(&m, Shape::Listening));
            let w = pill_width(&m, Shape::ListeningWithControls) as f32;
            let (_, _, controls) = layout(&m, Shape::ListeningWithControls, 0.0, 0.0, w, m.h as f32, 1.0);
            let (cancel, stop) = controls.unwrap();
            assert!(stop > cancel + m.btn as f32);
            assert!(stop + m.btn as f32 <= w - m.pad as f32);
            assert!(m.btn < m.h - 2.0);
        }
    }

    #[test]
    fn level_meter_is_monotonic_and_rejects_nonfinite_samples() {
        let mut previous = 0.0;
        for level in [0.0, 0.01, 0.1, 0.5, 1.0, 2.0] {
            let height = bar(level);
            assert!((0.0..=1.0).contains(&height) && height >= previous);
            previous = height;
        }
        assert_eq!(bar(0.0), 0.0, "silence is flat");
        assert_eq!(bar(f64::NAN), 0.0);
        assert_eq!(bar(-1.0), 0.0);
    }

    fn release(mode: Mode, voice: Voice) -> Release {
        Release {
            hold: false,
            moved: false,
            over_cancel: false,
            over_stop: false,
            mode,
            voice,
            tap: true,
        }
    }

    #[test]
    fn in_toggle_mode_a_tap_anywhere_toggles_and_the_buttons_win() {
        assert_eq!(up_action(&release(Mode::Toggle, Voice::Idle)), UpAction::Toggle);
        assert_eq!(up_action(&release(Mode::Toggle, Voice::Recording)), UpAction::Toggle);
        let cancel = Release { over_cancel: true, ..release(Mode::Toggle, Voice::Recording) };
        assert_eq!(up_action(&cancel), UpAction::Cancel);
        let stop = Release { over_stop: true, ..release(Mode::Toggle, Voice::Recording) };
        assert_eq!(up_action(&stop), UpAction::Stop);
    }

    /// Hold mode: a tap starts a session and leaves it running; the next tap,
    /// on a pill that is recording, sends it. A real hold ends on release.
    #[test]
    fn in_hold_mode_a_tap_starts_a_session_that_the_next_tap_sends() {
        let first = Release { hold: true, ..release(Mode::Hold, Voice::Recording) };
        assert_eq!(up_action(&first), UpAction::KeepRecording, "a tap does not end what it started");
        let second = release(Mode::Hold, Voice::Recording);
        assert_eq!(up_action(&second), UpAction::Stop, "the next tap sends it");
        let held = Release { hold: true, tap: false, ..release(Mode::Hold, Voice::Recording) };
        assert_eq!(up_action(&held), UpAction::HoldStop, "a long press ends on release");
        let idle = release(Mode::Hold, Voice::Idle);
        assert_eq!(up_action(&idle), UpAction::Nothing, "a press that armed nothing means nothing");
    }

    #[test]
    fn a_drag_is_a_drag() {
        let dragged = Release { moved: true, ..release(Mode::Toggle, Voice::Idle) };
        assert_eq!(up_action(&dragged), UpAction::DragEnd);
        let dragged_while_holding = Release { hold: true, moved: true, ..release(Mode::Hold, Voice::Recording) };
        assert_eq!(up_action(&dragged_while_holding), UpAction::HoldStop, "the mic stops when the finger wandered");
    }

    #[test]
    fn the_mark_is_read_from_the_component() {
        let (pts, x0, y0, x1, y1) = mark();
        assert!(pts.len() > 50, "the outline has many points: {}", pts.len());
        assert!(*x0 >= 0.0 && *y0 >= 0.0 && *x1 <= 100.0 && *y1 <= 100.0);
    }

    /// The four corner pixels of the bitmap are outside the capsule and must
    /// be fully transparent — this is the whole reason the window is layered.
    #[test]
    fn the_corners_are_transparent_and_the_panel_is_opaque() {
        let f = draw(&scene(Voice::Idle, Mode::Toggle));
        let c = &f.canvas;
        for (x, y) in [(0, 0), (c.w - 1, 0), (0, c.h - 1), (c.w - 1, c.h - 1)] {
            assert_eq!(c.px[y * c.w + x][3], 0.0, "corner ({x},{y}) is not transparent");
        }
        // Inside the panel and away from the mark.
        let p = c.px[(c.h / 2) * c.w + 6];
        assert!(p[3] > 0.99, "inside the capsule must be opaque: {p:?}");
        assert!(p[0] < 0.2, "the panel has a dark background");
        assert_eq!((c.w, c.h), (44, 44));
        // The hairline: the outermost pixel of the tile is the edge colour,
        // lighter than the body. It was never drawn before.
        let edge = c.px[(c.h / 2) * c.w + 2];
        assert!(edge[0] > p[0] + 0.04, "the tile has its hairline edge: {edge:?} against {p:?}");
    }

    #[test]
    fn recording_dock_carries_distinct_transport_buttons() {
        let mut s = scene(Voice::Recording, Mode::Toggle);
        s.levels = [0.8; BARS];
        let f = draw(&s);
        assert_eq!((f.canvas.w, f.canvas.h), (182, 44));
        assert!(f.hit_cancel.w > 0.0 && f.hit_stop.w > 0.0);
        assert!(f.hit_stop.x > f.hit_cancel.x);
        let at = |x: f32, y: f32| f.canvas.px[y as usize * f.canvas.w + x as usize];
        let (sx, sy) = (f.hit_stop.x + f.hit_stop.w / 2.0, f.hit_stop.y + f.hit_stop.h / 2.0);
        // Stop is an outline: a pale square, the tile around it, a hairline edge.
        let glyph = at(sx, sy);
        assert!(glyph[0] > 0.9 && glyph[1] > 0.9 && glyph[2] > 0.9, "the stop square is ink: {glyph:?}");
        let inside = at(sx, f.hit_stop.y + 4.0);
        assert!(inside[0] < 0.25, "the key is not filled: {inside:?}");
        let edge = at(sx, f.hit_stop.y + 0.5);
        assert!(edge[0] > 0.4 && edge[0] < 0.7, "the key has a hairline edge: {edge:?}");
        // Cancel is a bare cross: ink in the middle, the tile in its corner.
        let (kx, ky) = (f.hit_cancel.x + f.hit_cancel.w / 2.0, f.hit_cancel.y + f.hit_cancel.h / 2.0);
        assert!(at(kx, ky)[0] > 0.5, "the cross goes through the middle of its key");
        assert!(at(f.hit_cancel.x + 1.0, f.hit_cancel.y + 1.0)[0] < 0.25, "the cancel key has no plate");
    }

    /// Where the voice line's bars are, for a scene drawn at 100%.
    fn line_columns(s: &Scene) -> (f32, f32, f32, f32) {
        let m = metrics(s.cloud);
        let shape = shape_for(s);
        let w = pill_width(&m, shape) as f32;
        let (_, meter, _) = layout(&m, shape, PAD as f32, PAD as f32, w, m.h as f32, 1.0);
        let (_, bars_x, _) = meter.unwrap();
        let (bw, gap) = bar_grid(m.bars_w as f32, m.bar_w as f32, m.bar_gap as f32);
        let n = BARS as f32;
        let start = (bars_x + (m.bars_w as f32 - n * bw - (n - 1.0) * gap) / 2.0).round();
        (start, bw, gap, PAD as f32 + m.h as f32 / 2.0)
    }

    #[test]
    fn the_voice_line_is_amber_and_stands_about_its_centre() {
        let mut s = scene(Voice::Recording, Mode::Toggle);
        s.levels = [1.0; BARS];
        let f = draw(&s);
        let (start, bw, gap, mid) = line_columns(&s);
        let m = metrics(1.0);
        let at = |x: f32, y: f32| f.canvas.px[y as usize * f.canvas.w + x as usize];
        for i in [0, BARS / 2, BARS - 1] {
            let x = start + i as f32 * (bw + gap) + bw / 2.0;
            let p = at(x, mid);
            assert!(p[0] > 0.95 && (p[1] - 0.69).abs() < 0.05 && p[2] < 0.25, "bar {i} is the signal colour: {p:?}");
            // As far above the centre line as below it.
            let reach = m.bars_h as f32 / 2.0 - 2.0;
            assert!(at(x, mid - reach)[2] < 0.25 && at(x, mid + reach)[2] < 0.25, "bar {i} is centred");
        }
        // Between two bars there is tile, not bar.
        let between = at(start + bw + gap / 2.0, mid);
        assert!(between[0] < 0.25, "the bars are separate: {between:?}");
    }

    #[test]
    fn a_silent_moment_is_a_dot_not_a_bar() {
        let s = scene(Voice::Recording, Mode::Toggle);
        let f = draw(&s);
        let (start, bw, _, mid) = line_columns(&s);
        let at = |x: f32, y: f32| f.canvas.px[y as usize * f.canvas.w + x as usize];
        let x = start + bw / 2.0;
        assert!(at(x, mid)[0] > 0.9, "the dot is there");
        assert!(at(x, mid - bw - 1.0)[0] < 0.25 && at(x, mid + bw + 1.0)[0] < 0.25, "and it is only a dot");
    }

    #[test]
    fn the_bars_are_whole_pixels_and_fit_at_every_scale() {
        for cloud in [0.75, 1.0, 1.25, 1.5] {
            for dpi in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 3.0] {
                let m = metrics(cloud);
                let avail = m.bars_w as f32 * dpi;
                let (bw, gap) = bar_grid(avail, m.bar_w as f32 * dpi, m.bar_gap as f32 * dpi);
                assert!(bw >= 1.0 && gap >= 1.0 && bw.fract() == 0.0 && gap.fract() == 0.0);
                let total = BARS as f32 * bw + (BARS as f32 - 1.0) * gap;
                assert!(total <= avail, "{total} px of bars in {avail} px at cloud {cloud}, dpi {dpi}");
            }
        }
    }

    /// The body is the settings window's brand tile, and no state of the pill
    /// is green: that colour means a healthy engine, on another page.
    #[test]
    fn the_pill_is_the_brand_tile_and_nothing_on_it_is_green() {
        let idle = draw(&scene(Voice::Idle, Mode::Toggle));
        let p = idle.canvas.px[(idle.canvas.h / 2) * idle.canvas.w + 6];
        let tile = [0x2A as f32 / 255.0, 0x2D as f32 / 255.0, 0x33 as f32 / 255.0];
        for i in 0..3 {
            assert!((p[i] - tile[i]).abs() < 0.01, "the body is #2A2D33: {p:?}");
        }
        for voice in [Voice::Idle, Voice::Recording, Voice::Processing, Voice::Success, Voice::Error] {
            for mode in [Mode::Toggle, Mode::Hold] {
                let mut s = scene(voice, mode);
                s.levels = [0.6; BARS];
                let f = draw(&s);
                for p in &f.canvas.px {
                    // Straight colour of a covered pixel (the buffer is premultiplied).
                    if p[3] < 0.5 {
                        continue;
                    }
                    let (r, g, b) = (p[0] / p[3], p[1] / p[3], p[2] / p[3]);
                    assert!(!(g > r + 0.06 && g > b + 0.06), "a green pixel in {voice:?}/{mode:?}: {p:?}");
                }
            }
        }
    }

    /// Writes every state of the pill to one picture, for looking at:
    ///   cargo test --locked pill_gallery -- --ignored
    /// The file is `target/pill-gallery.bmp`, or wherever SPALEVOICE_PILL_GALLERY points.
    #[test]
    #[ignore]
    fn pill_gallery() {
        let speech = [0.02, 0.10, 0.34, 0.62, 0.90, 0.55, 0.30, 0.48, 0.80, 0.42, 0.18, 0.06, 0.0];
        let mut scenes: Vec<Scene> = Vec::new();
        for dpi in [1.0, 1.5] {
            let at = |voice, mode, t: f64| Scene { dpi, t, ..scene(voice, mode) };
            scenes.push(at(Voice::Idle, Mode::Toggle, 5.0));
            scenes.push(Scene { hover: true, ..at(Voice::Idle, Mode::Toggle, 5.0) });
            scenes.push(Scene { levels: speech, ..at(Voice::Recording, Mode::Toggle, 5.0) });
            scenes.push(at(Voice::Recording, Mode::Toggle, 5.0));
            scenes.push(Scene { levels: speech, ..at(Voice::Recording, Mode::Hold, 5.0) });
            scenes.push(at(Voice::Processing, Mode::Toggle, 0.2));
            scenes.push(at(Voice::Success, Mode::Toggle, 5.0));
            scenes.push(at(Voice::Error, Mode::Toggle, 5.0));
        }
        let frames: Vec<Frame> = scenes.iter().map(draw).collect();
        // Two columns, a dark desktop and a light one; everything three times its size.
        let (zoom, cell_w, cell_h, margin) = (3usize, 300usize, 76usize, 12usize);
        let (w, h) = (2 * cell_w * zoom, frames.len() * cell_h * zoom);
        let mut rgb = vec![0u8; w * h * 3];
        for (row, f) in frames.iter().enumerate() {
            for (col, back) in [[0x10u8, 0x12, 0x16], [0xF2, 0xF2, 0xEE]].iter().enumerate() {
                for y in 0..cell_h * zoom {
                    for x in 0..cell_w * zoom {
                        let (sx, sy) = ((x / zoom) as isize - margin as isize, (y / zoom) as isize - margin as isize);
                        let mut out = [back[0] as f32 / 255.0, back[1] as f32 / 255.0, back[2] as f32 / 255.0];
                        if sx >= 0 && sy >= 0 && (sx as usize) < f.canvas.w && (sy as usize) < f.canvas.h {
                            let p = f.canvas.px[sy as usize * f.canvas.w + sx as usize];
                            for i in 0..3 {
                                out[i] = p[i] + out[i] * (1.0 - p[3]);
                            }
                        }
                        let o = ((row * cell_h * zoom + y) * w + col * cell_w * zoom + x) * 3;
                        for i in 0..3 {
                            rgb[o + i] = (out[i].clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                    }
                }
            }
        }
        // A 24-bit BMP: rows bottom-up, BGR, each padded to four bytes.
        let stride = (w * 3 + 3) / 4 * 4;
        let mut bmp = Vec::with_capacity(54 + stride * h);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&((54 + stride * h) as u32).to_le_bytes());
        bmp.extend_from_slice(&[0, 0, 0, 0]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(h as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&24u16.to_le_bytes());
        bmp.extend_from_slice(&[0u8; 24]);
        for y in (0..h).rev() {
            for x in 0..w {
                let o = (y * w + x) * 3;
                bmp.extend_from_slice(&[rgb[o + 2], rgb[o + 1], rgb[o]]);
            }
            bmp.extend(std::iter::repeat(0u8).take(stride - w * 3));
        }
        let path = std::env::var("SPALEVOICE_PILL_GALLERY").unwrap_or_else(|_| "target/pill-gallery.bmp".into());
        std::fs::write(&path, bmp).expect("the gallery could be written");
        println!("pill gallery: {path}");
    }

    #[test]
    fn hold_to_talk_has_a_meter_but_no_transport() {
        let f = draw(&scene(Voice::Recording, Mode::Hold));
        assert_eq!(f.canvas.w, 116);
        assert_eq!(f.hit_cancel.w, 0.0);
        assert_eq!(f.hit_stop.w, 0.0);
    }

    #[test]
    fn the_growth_tween_lands_exactly_on_the_target() {
        let mut s = scene(Voice::Recording, Mode::Toggle);
        s.width_from = 40.0;
        s.t = 0.1;
        let mid = draw(&s);
        assert!(mid.canvas.w > 44 && mid.canvas.w < 182, "mid-tween: {}", mid.canvas.w);
        assert!(mid.animating);
        s.t = 0.3;
        let done = draw(&s);
        assert_eq!(done.canvas.w, 182);
    }

    #[test]
    fn the_picture_scales_with_dpi() {
        let mut s = scene(Voice::Idle, Mode::Toggle);
        s.dpi = 1.5;
        let f = draw(&s);
        assert_eq!((f.canvas.w, f.canvas.h), (66, 66));
    }

    #[test]
    fn premultiplied_bytes_come_out_bgra() {
        let mut c = Canvas::new(1, 1);
        c.blend(0, 0, Rgba(1.0, 0.0, 0.0, 1.0), 1.0);
        assert_eq!(c.to_bgra(), vec![0, 0, 255, 255]);
    }
}
