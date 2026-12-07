//! Hotkey accelerators, and the half of the system Tauri does not do.
//!
//! This is `src/shared/hotkeys.ts` plus `src/main/mouse-hotkeys.ts`, carried
//! over unchanged in behaviour. The TypeScript stays where it is — Settings
//! parses and prints the same strings in the renderer — so the two must agree
//! about what "Control+Mouse3" means. They are mirrored on purpose, the way the
//! brand mark is mirrored between the renderer, the tray and the icon script,
//! and for the same reason: the other end cannot import this one.
//!
//! Keyboard accelerators go to tauri-plugin-global-shortcut, which is what
//! Electron's `globalShortcut` was. Mouse buttons cannot: no global shortcut
//! API on any platform speaks them, which is why this file exists.
//!
//! IT POLLS `GetAsyncKeyState`, AND THAT IS THE DESIGN — not an expedient.
//! `WH_MOUSE_LL` would put our callback in the input path of every mouse event
//! on the machine, and a callback that overruns `LowLevelHooksTimeout` is torn
//! out by Windows with the whole desktop's pointer stuttering first. No
//! dictation feature is worth that. Polling only READS state: the worst a bug
//! in here can do is miss a click.
//!
//! The price, stated out loud in Settings, is that the click is NOT swallowed —
//! the window underneath still receives it. Somebody binding Mouse4 in a
//! browser needs to know it will still navigate back.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

// ─── The vocabulary (mirrors src/shared/hotkeys.ts) ──────────────────────────

/// The mouse buttons an accelerator may name, in the numbering people already
/// use for their mice. Mouse1 — the left button — is deliberately absent: it is
/// how a person operates the computer, and no setting may take it away.
pub const MOUSE_BUTTONS: [&str; 4] = ["Mouse2", "Mouse3", "Mouse4", "Mouse5"];

/// Right and middle click do a job in every program on the machine, so they
/// bind only with a modifier held. Mouse4/Mouse5 are the spare side buttons —
/// the whole point of the feature — and bind bare.
const NEEDS_MODIFIER: [&str; 2] = ["Mouse2", "Mouse3"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Modifier {
    Control,
    Alt,
    Shift,
    Super,
}

/// Settings only ever writes the four canonical names, but config.json is a text
/// file somebody can edit, so the aliases Electron accepted are understood too
/// rather than silently turning a binding into "not a hotkey".
fn modifier_from(part: &str) -> Option<Modifier> {
    match part.to_ascii_lowercase().as_str() {
        "control" | "ctrl" | "commandorcontrol" | "cmdorctrl" => Some(Modifier::Control),
        "alt" | "option" | "altgr" => Some(Modifier::Alt),
        "shift" => Some(Modifier::Shift),
        "super" | "meta" | "cmd" | "command" => Some(Modifier::Super),
        _ => None,
    }
}

pub struct Parsed {
    /// Canonical, de-duplicated, in the order Settings writes them.
    pub mods: Vec<Modifier>,
    /// The tail — a key name for the global-shortcut plugin, or a mouse button.
    pub key: String,
    /// How many quick presses it takes: 1 for an ordinary binding. Written as
    /// a leading `3x+…` (`Double+…` is 2, the way 1.15.23 wrote it). Each
    /// press has to come within `PRESS_WINDOW` of the one before.
    pub presses: u32,
}

/// How close together presses have to be to count as one 2×, 3×… press.
/// Windows' own double-click time is 500 ms; a little less keeps a slow row
/// of single presses from reading as one.
pub const PRESS_WINDOW: Duration = Duration::from_millis(400);

/// A leading segment that says how many presses: `2x`, `3x`… and the words
/// earlier builds wrote. Anything else is not one.
fn presses_from(part: &str) -> Option<u32> {
    let p = part.to_ascii_lowercase();
    match p.as_str() {
        "double" => return Some(2),
        "triple" => return Some(3),
        _ => {}
    }
    let n: u32 = p.strip_suffix('x')?.parse().ok()?;
    (n >= 1).then_some(n)
}

pub fn parse_accelerator(accel: &str) -> Option<Parsed> {
    let mut parts: Vec<&str> = accel
        .split('+')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    let presses = match parts.first().and_then(|p| presses_from(p)) {
        Some(n) => {
            parts.remove(0);
            n
        }
        None => 1,
    };
    let (key, lead) = parts.split_last()?;
    let mut mods = Vec::new();
    for p in lead {
        // An unknown lead segment is not an accelerator at all.
        let m = modifier_from(p)?;
        if !mods.contains(&m) {
            mods.push(m);
        }
    }
    Some(Parsed { mods, key: (*key).to_string(), presses })
}

/// How many quick presses a binding takes; 1 for an ordinary one.
pub fn presses_of(accel: &str) -> u32 {
    parse_accelerator(accel).map_or(1, |p| p.presses)
}

/// The keys or button underneath, the same however many presses it takes:
/// "3x+Control+Alt+K" and "alt+ctrl+k" both come out "Control+Alt+K".
pub fn base_of(accel: &str) -> String {
    let Some(p) = parse_accelerator(accel) else { return accel.to_string() };
    let mut parts: Vec<&str> = [Modifier::Control, Modifier::Alt, Modifier::Shift, Modifier::Super]
        .iter()
        .filter(|m| p.mods.contains(m))
        .map(|m| match m {
            Modifier::Control => "Control",
            Modifier::Alt => "Alt",
            Modifier::Shift => "Shift",
            Modifier::Super => "Super",
        })
        .collect();
    let key = if p.key.chars().count() == 1 { p.key.to_ascii_uppercase() } else { p.key.clone() };
    parts.push(&key);
    parts.join("+")
}

/// The same keys under the same finger, however many presses: one press and
/// three presses of one button are two different bindings, and may belong to
/// two different actions.
pub fn same_base(a: &str, b: &str) -> bool {
    base_of(a) == base_of(b)
}

/// The same binding: the same keys, pressed the same number of times. No
/// binding may do two jobs; the same keys pressed a different number of
/// times may.
pub fn same_binding(a: &str, b: &str) -> bool {
    same_base(a, b) && presses_of(a) == presses_of(b)
}

fn is_mouse_key(key: &str) -> bool {
    MOUSE_BUTTONS.contains(&key)
}

/// Every binding of one action, read from its setting.
///
/// An action can have several shortcuts, any of which does the job, so each
/// setting is a list. A config.json written before that holds one string, and
/// that string is a list of one ("" is a list of none). Blanks go and a
/// binding named twice counts once, so registering the list never claims the
/// same accelerator twice. Anything that is neither text nor a list of text
/// reads as no bindings; `None` is for the caller, which knows the default.
pub fn accelerator_list(v: Option<&serde_json::Value>) -> Option<Vec<String>> {
    use serde_json::Value;
    let raw: Vec<&str> = match v? {
        Value::String(s) => vec![s.as_str()],
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        _ => return None,
    };
    let mut out: Vec<String> = Vec::new();
    for a in raw {
        let a = a.trim();
        if !a.is_empty() && !out.iter().any(|o| o == a) {
            out.push(a.to_string());
        }
    }
    Some(out)
}

/// The same, for a caller that has no default to offer: no bindings.
pub fn accelerators(v: Option<&serde_json::Value>) -> Vec<String> {
    accelerator_list(v).unwrap_or_default()
}

/// Whether this binding goes to the poller instead of the global-shortcut plugin.
pub fn is_mouse_accelerator(accel: &str) -> bool {
    parse_accelerator(accel).is_some_and(|p| is_mouse_key(&p.key))
}

/// `None` when the binding is usable, otherwise the reason — the same sentence
/// Settings shows and the log records.
pub fn mouse_accelerator_problem(accel: &str) -> Option<String> {
    let Some(p) = parse_accelerator(accel) else {
        return Some("That is not a mouse button.".into());
    };
    if !is_mouse_key(&p.key) {
        return Some("That is not a mouse button.".into());
    }
    if NEEDS_MODIFIER.contains(&p.key.as_str()) && p.mods.is_empty() {
        return Some(format!(
            "{} needs a modifier (Ctrl, Alt, Shift or \u{2318}) \u{2014} on its own it would fire every time you used the mouse.",
            mouse_label(&p.key)
        ));
    }
    None
}

pub fn mouse_label(key: &str) -> &'static str {
    match key {
        "Mouse2" => "Right click",
        "Mouse3" => "Middle click",
        "Mouse4" => "Mouse 4",
        "Mouse5" => "Mouse 5",
        _ => "Mouse",
    }
}

/// Pretty an accelerator for display (Control → Ctrl, Mouse4 → Mouse 4).
pub fn pretty_accelerator(accel: &str) -> String {
    if accel.is_empty() {
        return "\u{2014}".into();
    }
    let Some(p) = parse_accelerator(accel) else {
        return accel.to_string();
    };
    let times = if p.presses > 1 { format!("{}\u{d7} ", p.presses) } else { String::new() };
    let mut out: Vec<String> = p
        .mods
        .iter()
        .map(|m| {
            match m {
                Modifier::Control => "Ctrl",
                Modifier::Alt => "Alt",
                Modifier::Shift => "Shift",
                Modifier::Super => "\u{2318}/Win",
            }
            .to_string()
        })
        .collect();
    out.push(if is_mouse_key(&p.key) {
        mouse_label(&p.key).to_string()
    } else {
        p.key.clone()
    });
    format!("{times}{}", out.join(" + "))
}

// ─── The poller (mirrors src/main/mouse-hotkeys.ts) ──────────────────────────

/// Virtual-key codes. The mouse buttons are the only ones a binding names; the
/// rest are the modifiers a binding can require.
fn vk_for_button(key: &str) -> Option<i32> {
    match key {
        "Mouse2" => Some(0x02), // VK_RBUTTON
        "Mouse3" => Some(0x04), // VK_MBUTTON
        "Mouse4" => Some(0x05), // VK_XBUTTON1
        "Mouse5" => Some(0x06), // VK_XBUTTON2
        _ => None,
    }
}

const VK_SHIFT: i32 = 0x10;
const VK_CONTROL: i32 = 0x11;
const VK_ALT: i32 = 0x12; // VK_MENU
const VK_LWIN: i32 = 0x5b;
const VK_RWIN: i32 = 0x5c;

/// ~30 Hz. Fast enough that nobody feels the gap between the click and the
/// bubble waking up, slow enough that an idle tray app is not holding the CPU
/// awake. Windows' default timer granularity (~15.6 ms) rounds this up anyway,
/// so asking for less would buy nothing.
const POLL: Duration = Duration::from_millis(32);

/// High bit of `GetAsyncKeyState`'s answer = the button is down right now. The
/// low bit means "was pressed since you last asked", which we never use: it is
/// consumed by whoever reads it first, and this process is not the only one
/// asking.
#[cfg(windows)]
fn is_down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

#[cfg(not(windows))]
fn is_down(_vk: i32) -> bool {
    false
}

type Handler = Arc<dyn Fn() + Send + Sync>;

struct Binding {
    accel: String,
    vk: i32,
    mods: Vec<Modifier>,
    down: Handler,
    up: Option<Handler>,
    /// The button is physically down. Tracked per binding rather than per
    /// button, so two bindings on the same button with different modifiers each
    /// keep their own edge.
    held: bool,
    /// This binding's `down` fired for the press currently in progress — the
    /// only thing that may release an `up`. Without it, holding Ctrl+Mouse4,
    /// letting go of Ctrl and then releasing the button would stop a dictation
    /// that a bare Mouse4 binding, not this one, had started.
    firing: bool,
    /// How many quick presses it takes. Above 1 it never has an `up`.
    presses: u32,
    /// The keys underneath, which is what presses are counted against.
    base: String,
}

#[derive(Default)]
struct State {
    bindings: Vec<Binding>,
    /// Presses in a row, one count per button-and-modifiers, shared by every
    /// binding on it: 2× and 3× of the same button count the same presses.
    runs: std::collections::HashMap<String, PressRun>,
    polling: bool,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default()))
}

/// Exact match, the way a global shortcut treats accelerators: "Mouse4" does not
/// fire while Ctrl is held, so a person can bind Mouse4 and Ctrl+Mouse4 to two
/// different things and get what they asked for.
fn mods_match(want: &[Modifier]) -> bool {
    let held = [
        (Modifier::Control, is_down(VK_CONTROL)),
        (Modifier::Alt, is_down(VK_ALT)),
        (Modifier::Shift, is_down(VK_SHIFT)),
        (Modifier::Super, is_down(VK_LWIN) || is_down(VK_RWIN)),
    ];
    held.iter().all(|(m, down)| *down == want.contains(m))
}

/// Whether mouse buttons can be bound on this machine at all. Everywhere but
/// Windows this answers false and the keyboard hotkeys carry on unaffected.
pub fn mouse_hotkeys_available() -> bool {
    cfg!(windows)
}

/// Claim a mouse binding. Answers false — and says why in the log — for a
/// binding this machine cannot serve, the same way registering a keyboard
/// accelerator the OS has already given away refuses.
pub fn register_mouse(
    accel: &str,
    down: Handler,
    up: Option<Handler>,
) -> bool {
    if !is_mouse_accelerator(accel) {
        return false;
    }
    if let Some(problem) = mouse_accelerator_problem(accel) {
        crate::logline(&format!("[mouse-hotkeys] {accel} refused \u{2014} {problem}"));
        return false;
    }
    if !mouse_hotkeys_available() {
        crate::logline(&format!(
            "[mouse-hotkeys] {accel} refused \u{2014} mouse buttons need Windows"
        ));
        return false;
    }
    let Some(parsed) = parse_accelerator(accel) else { return false };
    let Some(vk) = vk_for_button(&parsed.key) else { return false };

    unregister_mouse(accel);

    let mut s = state().lock().unwrap();
    s.bindings.push(Binding {
        accel: accel.to_string(),
        vk,
        mods: parsed.mods,
        down,
        // A 2×, 3×… press has no release to report: what it does happens on
        // the last press, and the first ones may belong to something else.
        up: if parsed.presses > 1 { None } else { up },
        // Seeded from the live state, so a binding claimed while its button
        // happens to be down waits for the next press instead of firing on the
        // release.
        held: is_down(vk),
        firing: false,
        presses: parsed.presses,
        base: base_of(accel),
    });
    let start = !s.polling;
    if start {
        s.polling = true;
    }
    drop(s);
    if start {
        start_polling();
    }
    crate::logline(&format!(
        "[mouse-hotkeys] registered {}",
        pretty_accelerator(accel)
    ));
    true
}

pub fn is_mouse_registered(accel: &str) -> bool {
    state().lock().unwrap().bindings.iter().any(|b| b.accel == accel)
}

pub fn unregister_mouse(accel: &str) {
    let mut s = state().lock().unwrap();
    if let Some(i) = s.bindings.iter().position(|b| b.accel == accel) {
        s.bindings.remove(i);
    }
    if s.bindings.is_empty() {
        s.polling = false;
    }
}

pub fn unregister_all_mouse() {
    let mut s = state().lock().unwrap();
    s.bindings.clear();
    s.runs.clear();
    s.polling = false;
}

/// Quick presses of one key or button in a row, and which 2×, 3×… binding
/// they add up to. The keyboard registrations in relay.rs count with it too.
///
/// A row that reaches the LONGEST count bound on those keys fires at once and
/// starts over, so a key with nothing but 1× bound fires on every press, as it
/// always has, and a lone 2× is as quick as a double-click. A shorter count
/// that a longer one could still grow out of — 1× included — waits until the
/// presses stop: otherwise 3× could never be pressed without setting off 1×
/// and 2× on the way. A row of presses does one thing.
#[derive(Default)]
pub struct PressRun {
    run: u32,
    last: Option<std::time::Instant>,
    waiting: bool,
}

impl PressRun {
    /// A press. `counts` are the press counts bound to these keys; the answer
    /// is the count whose bindings fire now, if any.
    pub fn press(&mut self, now: std::time::Instant, counts: &[u32]) -> Option<u32> {
        let in_row = self.last.is_some_and(|t| now.duration_since(t) <= PRESS_WINDOW);
        self.run = if in_row { self.run + 1 } else { 1 };
        self.last = Some(now);
        self.waiting = false;
        let longest = counts.iter().copied().max().unwrap_or(0);
        if longest == 0 {
            self.reset();
            return None;
        }
        if self.run >= longest {
            let n = self.run;
            self.reset();
            return counts.contains(&n).then_some(n);
        }
        self.waiting = counts.contains(&self.run);
        None
    }

    /// The presses stopped: the count a waiting row adds up to, once
    /// `PRESS_WINDOW` has passed since the last of them.
    pub fn settle(&mut self, now: std::time::Instant) -> Option<u32> {
        let quiet = self.last.is_some_and(|t| now.duration_since(t) > PRESS_WINDOW);
        if !self.waiting || !quiet {
            return None;
        }
        let n = self.run;
        self.reset();
        Some(n)
    }

    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Something else came in between; the row is over.
    pub fn reset(&mut self) {
        *self = PressRun::default();
    }
}

/// One thread for every mouse binding there will ever be. It exits when the last
/// binding goes away and is started again by the next `register_mouse`.
fn start_polling() {
    std::thread::spawn(move || loop {
        {
            let mut guard = state().lock().unwrap();
            if !guard.polling {
                return;
            }
            // Collected while the lock is held, fired after it is released: a
            // handler that registers or drops a binding would otherwise
            // deadlock on this same mutex.
            let mut fire: Vec<Handler> = Vec::new();
            let now = std::time::Instant::now();
            let s = &mut *guard;
            // Which keys were pressed in this tick, each once however many
            // bindings share them, and which saw a press with other modifiers.
            let mut pressed_bases: Vec<String> = Vec::new();
            let mut broken: Vec<String> = Vec::new();
            for b in s.bindings.iter_mut() {
                let pressed = is_down(b.vk);
                if pressed == b.held {
                    continue;
                }
                b.held = pressed;
                if pressed {
                    if !mods_match(&b.mods) {
                        // A press with other modifiers in between ends any
                        // row of presses on these keys.
                        broken.push(b.base.clone());
                        continue;
                    }
                    if !pressed_bases.contains(&b.base) {
                        pressed_bases.push(b.base.clone());
                    }
                    // Held to talk: that needs the press itself, so it is not
                    // counted, and fires on every press as it always has.
                    if b.up.is_some() {
                        b.firing = true;
                        fire.push(b.down.clone());
                    }
                } else if b.firing {
                    b.firing = false;
                    if let Some(up) = &b.up {
                        fire.push(up.clone());
                    }
                }
            }
            for base in &broken {
                if let Some(run) = s.runs.get_mut(base) {
                    run.reset();
                }
            }
            let bindings = &s.bindings;
            let on = |base: &str, n: u32| -> Vec<Handler> {
                bindings
                    .iter()
                    .filter(|b| b.base == base && b.up.is_none() && b.presses == n)
                    .map(|b| b.down.clone())
                    .collect()
            };
            for base in &pressed_bases {
                let counts: Vec<u32> = bindings
                    .iter()
                    .filter(|b| &b.base == base && b.up.is_none())
                    .map(|b| b.presses)
                    .collect();
                if let Some(n) = s.runs.entry(base.clone()).or_default().press(now, &counts) {
                    fire.extend(on(base, n));
                }
            }
            for (base, run) in s.runs.iter_mut() {
                if let Some(n) = run.settle(now) {
                    fire.extend(on(base, n));
                }
            }
            drop(guard);
            for f in fire {
                f();
            }
        }
        std::thread::sleep(POLL);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_side_button_is_bindable_but_a_bare_middle_click_is_not() {
        assert!(mouse_accelerator_problem("Mouse4").is_none());
        assert!(mouse_accelerator_problem("Mouse5").is_none());
        assert!(mouse_accelerator_problem("Mouse3").is_some());
        assert!(mouse_accelerator_problem("Mouse2").is_some());
        assert!(mouse_accelerator_problem("Control+Mouse3").is_none());
    }

    #[test]
    fn keyboard_accelerators_are_left_to_the_global_shortcut_plugin() {
        assert!(!is_mouse_accelerator("Control+Shift+Space"));
        assert!(!is_mouse_accelerator("F9"));
        assert!(is_mouse_accelerator("Mouse4"));
        assert!(is_mouse_accelerator("Control+Mouse4"));
    }

    #[test]
    fn the_aliases_a_hand_edited_config_may_carry_are_understood() {
        for accel in ["CommandOrControl+Mouse4", "ctrl+Mouse4", "CmdOrCtrl+Mouse4"] {
            let p = parse_accelerator(accel).expect(accel);
            assert_eq!(p.mods, vec![Modifier::Control], "{accel}");
            assert_eq!(p.key, "Mouse4");
        }
        // An unknown lead segment is not an accelerator at all.
        assert!(parse_accelerator("Wiggle+Mouse4").is_none());
    }

    #[test]
    fn a_modifier_named_twice_is_recorded_once() {
        let p = parse_accelerator("Control+Ctrl+Mouse4").unwrap();
        assert_eq!(p.mods, vec![Modifier::Control]);
    }

    #[test]
    fn a_binding_written_as_one_string_is_a_list_of_one() {
        use serde_json::json;
        let list = |v: serde_json::Value| accelerator_list(Some(&v));
        assert_eq!(list(json!("Control+Alt+K")), Some(vec!["Control+Alt+K".to_string()]));
        assert_eq!(list(json!("")), Some(vec![]));
        assert_eq!(
            list(json!(["Control+Alt+K", " Mouse4 ", "", "Control+Alt+K", 7])),
            Some(vec!["Control+Alt+K".to_string(), "Mouse4".to_string()])
        );
        assert_eq!(list(json!(null)), None);
        assert_eq!(accelerator_list(None), None);
        assert!(accelerators(Some(&json!({ "a": 1 }))).is_empty());
    }

    #[test]
    fn a_press_count_leads_the_keys_and_double_is_two() {
        let p = parse_accelerator("3x+Control+Alt+K").unwrap();
        assert_eq!(p.presses, 3);
        assert_eq!(p.mods, vec![Modifier::Control, Modifier::Alt]);
        assert_eq!(p.key, "K");
        // What 1.15.23 wrote still reads.
        assert_eq!(presses_of("Double+Mouse5"), 2);
        assert_eq!(presses_of("12X+Mouse5"), 12);
        assert_eq!(presses_of("Mouse5"), 1);
        // Still a mouse binding, and still held to the same rules.
        assert!(is_mouse_accelerator("4x+Mouse5"));
        assert!(mouse_accelerator_problem("2x+Mouse3").is_some());
        assert!(mouse_accelerator_problem("2x+Control+Mouse3").is_none());
        // A count alone names no keys at all, and 0x is no count.
        assert!(parse_accelerator("3x").is_none());
        assert!(parse_accelerator("0x+Mouse5").is_none());
    }

    #[test]
    fn every_count_of_one_button_shares_the_keys_underneath() {
        assert!(same_base("Mouse5", "3x+Mouse5"));
        assert!(same_base("Double+alt+ctrl+k", "Control+Alt+K"));
        assert!(!same_base("Mouse5", "Mouse4"));
        assert_eq!(base_of("5x+Shift+Control+x"), "Control+Shift+X");
        assert!(same_binding("Double+Control+K", "2x+ctrl+k"));
        assert!(!same_binding("Control+K", "Double+Control+K"));
    }

    fn at(n: u64) -> std::time::Instant {
        static T0: OnceLock<std::time::Instant> = OnceLock::new();
        *T0.get_or_init(std::time::Instant::now) + Duration::from_millis(n)
    }

    #[test]
    fn the_longest_count_fires_on_its_last_press() {
        // Only 2x bound: as quick as a double-click, and a third press starts over.
        let mut r = PressRun::default();
        assert_eq!(r.press(at(0), &[2]), None);
        assert_eq!(r.press(at(250), &[2]), Some(2));
        assert_eq!(r.press(at(400), &[2]), None);
        assert_eq!(r.press(at(700), &[2]), Some(2));
        // Too slow: each press opens a new row.
        assert_eq!(r.press(at(2000), &[2]), None);
        assert_eq!(r.press(at(2401), &[2]), None);
        assert_eq!(r.press(at(2600), &[2]), Some(2));
        // Five presses for 5x.
        let mut r = PressRun::default();
        for i in 0..4 {
            assert_eq!(r.press(at(5000 + i * 200), &[5]), None);
        }
        assert_eq!(r.press(at(5800), &[5]), Some(5));
    }

    #[test]
    fn a_shorter_count_waits_until_the_presses_stop() {
        // 2x and 3x on one button: two presses are 2x only once no third comes.
        let mut r = PressRun::default();
        assert_eq!(r.press(at(0), &[1, 2, 3]), None);
        assert_eq!(r.press(at(200), &[1, 2, 3]), None);
        assert!(r.waiting());
        assert_eq!(r.settle(at(500)), None, "still inside the window");
        assert_eq!(r.settle(at(601)), Some(2));
        // Three presses are 3x, at once, and never 2x on the way.
        let mut r = PressRun::default();
        assert_eq!(r.press(at(1000), &[2, 3]), None);
        assert_eq!(r.press(at(1200), &[2, 3]), None);
        assert_eq!(r.press(at(1400), &[2, 3]), Some(3));
        assert_eq!(r.settle(at(3000)), None);
        // A count nothing is bound to fires nothing.
        let mut r = PressRun::default();
        r.press(at(4000), &[3]);
        r.press(at(4200), &[3]);
        assert!(!r.waiting());
        assert_eq!(r.settle(at(5000)), None);
    }

    #[test]
    fn one_press_is_instant_unless_more_are_bound_on_the_same_keys() {
        // Only 1× bound: every press fires at once, however quick.
        let mut r = PressRun::default();
        assert_eq!(r.press(at(0), &[1]), Some(1));
        assert_eq!(r.press(at(100), &[1]), Some(1));
        assert_eq!(r.press(at(200), &[1, 1]), Some(1));
        // 1× and 2×: one press waits to see whether a second comes...
        let mut r = PressRun::default();
        assert_eq!(r.press(at(1000), &[1, 2]), None);
        assert!(r.waiting());
        assert_eq!(r.settle(at(1401)), Some(1));
        // ...and two presses are 2× alone, 1× never firing on the way.
        assert_eq!(r.press(at(2000), &[1, 2]), None);
        assert_eq!(r.press(at(2300), &[1, 2]), Some(2));
        assert_eq!(r.settle(at(3000)), None);
        // Nothing counted on these keys: nothing to do.
        let mut r = PressRun::default();
        assert_eq!(r.press(at(4000), &[]), None);
        assert!(!r.waiting());
    }

    #[test]
    fn pretty_matches_what_settings_prints() {
        assert_eq!(pretty_accelerator("Double+Mouse5"), "2\u{d7} Mouse 5");
        assert_eq!(pretty_accelerator("3x+Control+Alt+K"), "3\u{d7} Ctrl + Alt + K");
        assert_eq!(pretty_accelerator("Control+Mouse3"), "Ctrl + Middle click");
        assert_eq!(pretty_accelerator("Mouse4"), "Mouse 4");
        assert_eq!(pretty_accelerator(""), "\u{2014}");
    }
}
