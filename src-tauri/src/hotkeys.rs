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
}

pub fn parse_accelerator(accel: &str) -> Option<Parsed> {
    let parts: Vec<&str> = accel
        .split('+')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    let (key, lead) = parts.split_last()?;
    let mut mods = Vec::new();
    for p in lead {
        // An unknown lead segment is not an accelerator at all.
        let m = modifier_from(p)?;
        if !mods.contains(&m) {
            mods.push(m);
        }
    }
    Some(Parsed { mods, key: (*key).to_string() })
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
    out.join(" + ")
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
}

#[derive(Default)]
struct State {
    bindings: Vec<Binding>,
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
        up,
        // Seeded from the live state, so a binding claimed while its button
        // happens to be down waits for the next press instead of firing on the
        // release.
        held: is_down(vk),
        firing: false,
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
    s.polling = false;
}

/// One thread for every mouse binding there will ever be. It exits when the last
/// binding goes away and is started again by the next `register_mouse`.
fn start_polling() {
    std::thread::spawn(move || loop {
        {
            let mut s = state().lock().unwrap();
            if !s.polling {
                return;
            }
            // Collected while the lock is held, fired after it is released: a
            // handler that registers or drops a binding would otherwise
            // deadlock on this same mutex.
            let mut fire: Vec<Handler> = Vec::new();
            for b in s.bindings.iter_mut() {
                let pressed = is_down(b.vk);
                if pressed == b.held {
                    continue;
                }
                b.held = pressed;
                if pressed {
                    if !mods_match(&b.mods) {
                        continue;
                    }
                    b.firing = true;
                    fire.push(b.down.clone());
                } else if b.firing {
                    b.firing = false;
                    if let Some(up) = &b.up {
                        fire.push(up.clone());
                    }
                }
            }
            drop(s);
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
    fn pretty_matches_what_settings_prints() {
        assert_eq!(pretty_accelerator("Control+Mouse3"), "Ctrl + Middle click");
        assert_eq!(pretty_accelerator("Mouse4"), "Mouse 4");
        assert_eq!(pretty_accelerator(""), "\u{2014}");
    }
}
