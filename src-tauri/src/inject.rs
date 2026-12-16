//! System text injection — `src/main/text-injector.ts`, in Rust.
//!
//! Dictated text goes into whatever application holds OS keyboard focus, and it
//! goes in as a CLIPBOARD PASTE (Ctrl+V), not as synthetic per-character
//! typing. That was decided under Electron for a reason that has not changed:
//! synthetic key events mangle Serbian Latin diacritics (đ/š/č/ć/ž) in some
//! applications, while a paste delivers every Unicode character exactly. The
//! user's own clipboard is saved before and restored after.
//!
//! FOCUS IS THE HARD PART, not typing. Clicking the floating bubble can change
//! which window is foreground, so the last REAL typing window is tracked
//! continuously — ignoring SpaleVoice's own windows — and text is always
//! re-asserted into THAT one. Without it, dictation lands in the bubble.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub hwnd: isize,
    pub title: String,
    /// The window belongs to this process — a Settings panel, the splash, a
    /// licence page. Decided by process id, never by title.
    pub own: bool,
}

#[derive(Default)]
struct Tracked {
    /// The window a dictation session was started against.
    captured: Option<Target>,
    /// The last foreground window that was not ours, whether or not a session
    /// is running.
    last_external: Option<Target>,
    tracking: bool,
}

fn tracked() -> &'static Mutex<Tracked> {
    static T: OnceLock<Mutex<Tracked>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(Tracked::default()))
}

/// True if the window is one of ours rather than somewhere text should be
/// typed. Ours means OUR PROCESS, and nothing else: the Electron build had to
/// guess from the title because nut.js gave it no handle, and the guess bit —
/// a terminal whose tab was named after this project matched "spalevoice",
/// was written off as ours, and the text went to the last window before it
/// (Steam, brought to the front for the occasion). An untitled window is
/// skipped as well: nothing that takes typing runs without a caption, and the
/// old transparent bubble was exactly such a window.
fn should_ignore(t: &Target) -> bool {
    t.own || t.title.is_empty()
}

// ─── Windows ─────────────────────────────────────────────────────────────────

#[cfg(windows)]
mod sys {
    use super::Target;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    };

    pub fn foreground() -> Option<Target> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let own = pid == std::process::id();
            let len = GetWindowTextLengthW(hwnd);
            let title = if len > 0 {
                let mut buf = vec![0u16; len as usize + 1];
                let n = GetWindowTextW(hwnd, &mut buf);
                String::from_utf16_lossy(&buf[..n as usize])
            } else {
                String::new()
            };
            Some(Target { hwnd: hwnd.0 as isize, title, own })
        }
    }

    /// Bring a window to the front and give it keyboard focus.
    ///
    /// `SetForegroundWindow` alone is refused by Windows when the calling
    /// process does not own the foreground — which is exactly our situation, a
    /// tray app reacting to a hotkey. Attaching to the foreground thread's
    /// input queue for the length of the call is the documented way through,
    /// and it is what nut.js's `focus()` did underneath.
    pub fn focus(hwnd_raw: isize) -> bool {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetActiveWindow, SetFocus};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE,
        };

        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            // Do not disturb the focused WebView child or its keyboard state
            // when the user is already typing in the captured window.
            if GetForegroundWindow() == hwnd {
                return true;
            }
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let target_thread = GetWindowThreadProcessId(hwnd, None);
            let this_thread = GetCurrentThreadId();
            let attached = target_thread != 0
                && target_thread != this_thread
                && AttachThreadInput(this_thread, target_thread, true).as_bool();
            let ok = SetForegroundWindow(hwnd).as_bool();
            let _ = SetActiveWindow(hwnd);

            // NOT SetFocus(hwnd) as a matter of course. Activating a window
            // already restores the child that last held the caret, and in a
            // Tauri or Electron window that child is the web view — the text
            // field is inside it, never on the frame. Forcing focus onto the
            // top level overrides that restore and parks the caret on the
            // frame: measured against SpaleStudio, GetFocus came back as
            // "Tauri Window", the same handle as the target, and the paste
            // went nowhere while still reporting success.
            //
            // Aiming at the frame is still better than aiming at nothing, so
            // it stays as the fallback for windows that restore no focus.
            if GetFocus().0.is_null() {
                let _ = SetFocus(Some(hwnd));
            }

            if attached {
                let _ = AttachThreadInput(this_thread, target_thread, false);
            }
            ok
        }
    }

    /// Observe focus without attaching input queues. AttachThreadInput resets
    /// keyboard state, so diagnostics must never use it just to read focus.
    pub fn focused_control(hwnd_raw: isize) -> Option<(isize, String)> {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
        };
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let thread = GetWindowThreadProcessId(hwnd, None);
            if thread == 0 {
                return None;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndFocus.0.is_null() {
                return None;
            }
            let mut buf = [0u16; 128];
            let n = GetClassNameW(info.hwndFocus, &mut buf);
            Some((info.hwndFocus.0 as isize, String::from_utf16_lossy(&buf[..n.max(0) as usize])))
        }
    }

    /// Is this window covering an entire display? Used by "pause when
    /// fullscreen". Conservative: any uncertainty answers false.
    pub fn is_fullscreen(hwnd_raw: isize) -> bool {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return false;
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return false;
            }
            // Full monitor bounds, not the work area: a MAXIMISED window stops
            // at the taskbar and must not read as fullscreen.
            let b = mi.rcMonitor;
            let tol = 2;
            r.left <= b.left + tol
                && r.top <= b.top + tol
                && r.right >= b.right - tol
                && r.bottom >= b.bottom - tol
        }
    }

    /// The modifier keys that are down right now, each as its own left or right
    /// virtual key.
    pub fn held_modifiers() -> Vec<u16> {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        super::MODIFIERS
            .iter()
            .map(|(vk, _)| *vk)
            .filter(|vk| unsafe { GetAsyncKeyState(*vk as i32) } < 0)
            .collect()
    }

    /// Send key events, `(virtual key, is a release)`, as ONE `SendInput`.
    ///
    /// One call, because Windows puts the events of a single call into the input
    /// stream back to back: nothing the person presses, and no key that repeats
    /// because it is held, can land between a modifier being let go and the key
    /// that must not see it.
    ///
    /// Ctrl+V DOWN and Ctrl+V UP are still two separate calls of this, because
    /// the dwell between them is 300 ms of real time — see the timing block in
    /// the parent module. Fused into one they would be microseconds apart, which
    /// is what loses the paste in applications that read the clipboard
    /// asynchronously after seeing the keystroke.
    pub fn send_keys(events: &[(u16, bool)]) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        };
        if events.is_empty() {
            return true;
        }
        let ev: Vec<INPUT> = events
            .iter()
            .map(|(vk, up)| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(*vk),
                        wScan: 0,
                        dwFlags: if *up { KEYEVENTF_KEYUP } else { Default::default() },
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            })
            .collect();
        unsafe { SendInput(ev.as_slice(), std::mem::size_of::<INPUT>() as i32) == ev.len() as u32 }
    }

    // ── The clipboard ────────────────────────────────────────────────────────
    //
    // Opened with retries because the clipboard is a single global lock and any
    // application may be holding it for a moment. Failing to read it means the
    // restore below puts back nothing, which silently EATS whatever the person
    // had copied — so a failed read aborts the paste rather than proceeding.

    fn with_clipboard<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
        use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
        for attempt in 0..10 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                let out = f();
                unsafe {
                    let _ = CloseClipboard();
                }
                return out;
            }
            std::thread::sleep(std::time::Duration::from_millis(10 * (attempt + 1)));
        }
        None
    }

    /// `None` means the clipboard could not be OPENED. `Some("")` means it
    /// opened and held no text — an image, copied files, or genuinely empty.
    ///
    /// The two were the same answer once, and that was the bug: a paste that
    /// could not tell them apart skipped the restore whenever the clipboard had
    /// held a picture, and left the dictated sentence sitting on it. Electron
    /// read `''` in that case and wrote `''` back, which is what this restores.
    pub fn clipboard_read_text() -> Option<String> {
        use windows::Win32::System::DataExchange::GetClipboardData;
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        const CF_UNICODETEXT: u32 = 13;
        with_clipboard(|| unsafe {
            let Ok(h) = GetClipboardData(CF_UNICODETEXT) else {
                // Opened, but there is no text on it.
                return Some(String::new());
            };
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0)) as *const u16;
            if ptr.is_null() {
                return Some(String::new());
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h.0));
            Some(text)
        })
    }

    pub fn clipboard_write_text(text: &str) -> bool {
        use windows::Win32::Foundation::{HANDLE, HGLOBAL};
        use windows::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
        use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        const CF_UNICODETEXT: u32 = 13;

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        with_clipboard(|| unsafe {
            EmptyClipboard().ok()?;
            let bytes = wide.len() * 2;
            let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes).ok()?;
            let dst = GlobalLock(mem) as *mut u16;
            if dst.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(mem);
            // Ownership of `mem` passes to the clipboard on success; it must not
            // be freed here.
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).ok()?;
            Some(())
        })
        .is_some()
    }

    // Silence the unused-import warning on the WPARAM/LPARAM pair some
    // windows-rs versions require for the module to resolve.
    #[allow(dead_code)]
    fn _unused(_: WPARAM, _: LPARAM) {}
}

#[cfg(not(windows))]
mod sys {
    use super::Target;
    pub fn foreground() -> Option<Target> { None }
    pub fn focus(_hwnd: isize) -> bool { false }
    pub fn focused_control(_hwnd: isize) -> Option<(isize, String)> { None }
    pub fn is_fullscreen(_hwnd: isize) -> bool { false }
    pub fn held_modifiers() -> Vec<u16> { Vec::new() }
    pub fn send_keys(_events: &[(u16, bool)]) -> bool { false }
    pub fn clipboard_read_text() -> Option<String> { None }
    pub fn clipboard_write_text(_text: &str) -> bool { false }
}

// ─── KEYS THE PERSON IS HOLDING ──────────────────────────────────────────────
//
// The paste is a synthetic Ctrl+V, and Windows judges a synthetic key together
// with whatever is down at that instant. With Alt held it is Ctrl+Alt+V, with
// Shift it is Ctrl+Shift+V, with the Windows key Win+Ctrl+V: three different
// commands, none of them "paste". The first is also what desktop shortcuts are
// given as a hotkey, and that is how this was found: on one machine Ctrl+Alt+V
// ran a script that closes every WebView2 process, this app's windows among
// them, so a sentence that landed while Alt was down took SpaleVoice with it —
// the pill stopped answering and the settings window went blank.
//
// So the modifiers that are in the way are let go first, in the same input
// batch as the chord. They are NOT pressed again afterwards: only the logical
// state of a key can be read here, and pressing one the person has meanwhile
// released would leave it down for every program on the machine.

/// Left and right of every modifier, with the name the log uses.
const MODIFIERS: [(u16, &str); 8] = [
    (0xA4, "Alt"),
    (0xA5, "right Alt"),
    (0xA0, "Shift"),
    (0xA1, "right Shift"),
    (0x5B, "Win"),
    (0x5C, "right Win"),
    (0xA2, "Ctrl"),
    (0xA3, "right Ctrl"),
];
const VK_CONTROL: u16 = 0x11;
const VK_V: u16 = 0x56;

fn is_ctrl(vk: u16) -> bool {
    matches!(vk, 0xA2 | 0xA3)
}

/// What has to be let go before Ctrl+V: everything held except Ctrl, which is
/// half of the chord already. (AltGr arrives as right Alt plus a Ctrl of its
/// own; letting go of the Alt half is all it takes.)
fn in_the_way_of_paste(held: &[u16]) -> Vec<u16> {
    held.iter().copied().filter(|vk| !is_ctrl(*vk)).collect()
}

/// Paste-down, as `(virtual key, is a release)`: let go, then Ctrl, then V.
///
/// Control first in both directions, not reversed on release, which is what
/// `nut.keyboard.pressKey(LeftControl, V)` and `releaseKey(LeftControl, V)`
/// sent for the whole life of the Electron build. Releasing Ctrl before V
/// generates no character — key-up never does — so it is safe.
fn paste_down_keys(held: &[u16]) -> Vec<(u16, bool)> {
    let mut keys: Vec<(u16, bool)> = in_the_way_of_paste(held).into_iter().map(|vk| (vk, true)).collect();
    keys.push((VK_CONTROL, false));
    keys.push((VK_V, false));
    keys
}

fn paste_up_keys() -> [(u16, bool); 2] {
    [(VK_CONTROL, true), (VK_V, true)]
}

/// Enter or Backspace on its own. Here Ctrl is in the way too: Ctrl+Enter sends
/// a message in half the chat programs there are, and Ctrl+Backspace eats a
/// whole word.
fn tap_keys(held: &[u16], vk: u16) -> Vec<(u16, bool)> {
    let mut keys: Vec<(u16, bool)> = held.iter().map(|m| (*m, true)).collect();
    keys.push((vk, false));
    keys.push((vk, true));
    keys
}

/// The held keys by name, for the log: "Alt", "Alt + Shift".
fn key_names(keys: &[u16]) -> String {
    keys.iter()
        .map(|vk| MODIFIERS.iter().find(|(m, _)| m == vk).map(|(_, name)| *name).unwrap_or("a key"))
        .collect::<Vec<_>>()
        .join(" + ")
}

// ─── THE TIMINGS, AND WHY THEY ARE CONSTANTS RATHER THAN ZERO ────────────────
//
// The Electron injector reads as if it pastes immediately. It does not. Its
// waits are inside nut.js, in `node_modules`, and they are the difference
// between a paste that lands and one that silently does not:
//
//   keyboard.class.js:23   autoDelayMs: 300
//   keyboard.class.js:81   pressKey()   -> await sleep(autoDelayMs) BEFORE the
//                                          native press
//   keyboard.class.js:105  releaseKey() -> await sleep(autoDelayMs) BEFORE the
//                                          native release
//
// SpaleVoice never overrides that config, so the shipped behaviour is:
//
//   t=0    clipboard written
//   t=20   CLIPBOARD_SETTLE_MS
//   t=320  Ctrl+V goes DOWN        (300 ms after the clipboard was set)
//   t=620  Ctrl+V comes UP         (a 300 ms dwell)
//   t=710  the clipboard is restored
//
// Sending the four key events back to back — which is what a naive port does,
// in microseconds — drops pastes in Office, in Java/Swing, and through RDP and
// Citrix clipboard redirection, because those read the clipboard asynchronously
// after seeing the keystroke. The bug is intermittent and looks like "dictation
// sometimes does nothing", which is the worst kind to be handed.
const KEY_AUTO_DELAY_MS: u64 = 300;
const CLIPBOARD_SETTLE_MS: u64 = 20;
const POST_PASTE_MS: u64 = 90;
/// After re-asserting focus, before looking at what is in front. `injectText`'s
/// `options.preDelayMs` default.
const PRE_DELAY_MS: u64 = 90;
/// The same, on the Enter/Backspace path.
const PRESS_KEY_PRE_DELAY_MS: u64 = 60;
/// A short gap between repeats, because a field that debounces its own input
/// drops keys that arrive with none.
const REPEAT_GAP_MS: u64 = 2;

#[derive(Debug)]
pub struct InjectResult {
    pub ok: bool,
    pub typed: Option<usize>,
    pub error: Option<String>,
}

impl InjectResult {
    fn err(msg: &str) -> Self {
        InjectResult { ok: false, typed: None, error: Some(msg.to_string()) }
    }
}

/// Paste `text` into the tracked external window.
///
/// Injection is a CLIPBOARD PASTE, not synthetic per-character typing: nut.js's
/// synthetic key events mangle Serbian Latin diacritics (đ/š/č/ć/ž) in some
/// applications, while a paste preserves every Unicode character exactly. The
/// person's own clipboard is saved and put back.
pub fn inject_text(text: &str) -> InjectResult {
    let clean = clean_for_injection(text);
    if clean.is_empty() {
        return InjectResult::err("empty");
    }

    let mut target = target();
    if target.is_none() {
        capture_foreground_target();
        target = self::target();
    }
    let Some(target) = target else {
        return InjectResult::err("no text field focused — click into one first");
    };

    // Windows refuses a focus change now and then — right after a click on
    // the pill most of all — and lets the same request through a moment later.
    // Giving up on the first refusal threw away a sentence that was already
    // transcribed, so it is asked three times.
    for attempt in 0..3 {
        if attempt > 0 {
            crate::logline("[inject] focus refused — asking again");
            std::thread::sleep(Duration::from_millis(150));
        }
        sys::focus(target.hwnd);
        std::thread::sleep(Duration::from_millis(PRE_DELAY_MS));
        if sys::foreground().is_some_and(|f| f.hwnd == target.hwnd) {
            break;
        }
    }

    // Focus may not have taken. `SetForegroundWindow` is refused for plenty of
    // ordinary reasons — a modal elsewhere, a foreground lock timeout — and
    // "not one of ours" is far too weak a test: it lets the paste go into
    // WHATEVER happens to be in front, which is somebody else's document. The
    // handle we aimed at is the only correct answer, and it is the same test
    // `foreground_is_inject_target` already uses before a cancel.
    match sys::foreground() {
        Some(front) if front.hwnd == target.hwnd => {}
        _ => {
            // The words are not lost: they go on the clipboard, and the person
            // is told to paste them.
            return InjectResult::err(if sys::clipboard_write_text(&clean) {
                "could not reach your text field — the text is on the clipboard, press Ctrl+V"
            } else {
                "could not focus your text field — click into it and try again"
            });
        }
    }

    // Where the caret actually is, recorded before anything is pasted. A window
    // can be in front while the keyboard focus sits on the frame rather than on
    // a text control, and that reads as "typed, nothing appeared".
    crate::logline(&format!(
        "[inject] \"{}\" hwnd {:#x} — keyboard focus on {}",
        target.title,
        target.hwnd,
        sys::focused_control(target.hwnd)
            .map(|(h, class)| format!("{class} ({h:#x})"))
            .unwrap_or_else(|| "NOTHING".into())
    ));

    // Read BEFORE writing. A failed read means the restore would put back
    // nothing and quietly destroy whatever the person had copied.
    let previous = sys::clipboard_read_text();
    if !sys::clipboard_write_text(&clean) {
        return InjectResult::err("could not reach the clipboard — try again");
    }
    std::thread::sleep(Duration::from_millis(CLIPBOARD_SETTLE_MS));

    std::thread::sleep(Duration::from_millis(KEY_AUTO_DELAY_MS));
    // Read at the last moment: what matters is what is down when V goes down.
    let held = sys::held_modifiers();
    let let_go = in_the_way_of_paste(&held);
    if !let_go.is_empty() {
        crate::logline(&format!(
            "[inject] {} was held down; let go of it so the paste stays Ctrl+V",
            key_names(&let_go)
        ));
    }
    let paste_down = sys::send_keys(&paste_down_keys(&held));
    std::thread::sleep(Duration::from_millis(KEY_AUTO_DELAY_MS));
    // Always release, including after a partial key-down delivery.
    let paste_up = sys::send_keys(&paste_up_keys());

    std::thread::sleep(Duration::from_millis(POST_PASTE_MS));
    // Best effort: a clipboard we cannot reopen is not worth failing a paste
    // that has already landed. Restoring an empty string would be worse than
    // leaving the dictated text there, so a failed READ above means no restore.
    if let Some(prev) = previous {
        sys::clipboard_write_text(&prev);
    }

    if !paste_down || !paste_up {
        return InjectResult::err(
            "Windows blocked the paste - check whether the target app is running as administrator",
        );
    }

    // UTF-16 units, not chars: Electron counted `clean.length`, and a Backspace
    // in a Windows edit control removes one UTF-16 unit. An emoji is two of
    // them, so counting chars would leave half of it behind on a cancel.
    InjectResult { ok: true, typed: Some(clean.encode_utf16().count()), error: None }
}

/// Press a single control key (Enter / Backspace) into the tracked external
/// window. Used to finalise a dictation session — trailing-space removal, or
/// submit — when the output settings ask for it.
///
/// Best effort: silently does nothing when there is no target, so it can never
/// break the insert path.
pub fn press_key(key: ControlKey, count: usize) {
    if count == 0 {
        return;
    }
    let mut target = target();
    if target.is_none() {
        capture_foreground_target();
        target = self::target();
    }
    let Some(target) = target else { return };

    sys::focus(target.hwnd);
    std::thread::sleep(Duration::from_millis(PRESS_KEY_PRE_DELAY_MS));

    // Never send keys anywhere but the window we aimed at — a stray Backspace in
    // the wrong document is the failure this whole module is careful about.
    match sys::foreground() {
        Some(front) if front.hwnd == target.hwnd => {}
        _ => return,
    }

    const VK_RETURN: u16 = 0x0D;
    const VK_BACK: u16 = 0x08;
    let vk = match key {
        ControlKey::Enter => VK_RETURN,
        ControlKey::Backspace => VK_BACK,
    };
    // Tapped rather than held: a cancelled dictation can be two hundred
    // characters, and a short gap still separates the presses.
    for i in 0..count {
        sys::send_keys(&tap_keys(&sys::held_modifiers(), vk));
        if count > 1 && i + 1 < count {
            std::thread::sleep(Duration::from_millis(REPEAT_GAP_MS));
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum ControlKey {
    Enter,
    Backspace,
}

/// Bring this window to the front, restored when it was minimised.
pub fn focus_window(hwnd: isize) -> bool {
    sys::focus(hwnd)
}

/// Is the foreground window covering an entire display (a fullscreen app or
/// game)? Used by the optional "pause when fullscreen" setting. Conservative and
/// fully defensive — false on any uncertainty, and our own windows are never
/// "fullscreen" for this purpose.
pub fn foreground_is_fullscreen() -> bool {
    let Some(front) = sys::foreground() else { return false };
    if should_ignore(&front) {
        return false;
    }
    sys::is_fullscreen(front.hwnd)
}

// ─── The tracker ─────────────────────────────────────────────────────────────

/// Poll the foreground every 600 ms and remember the last usable typing window.
/// Started once, at boot, and never stopped: the answer has to be already known
/// when a hotkey arrives, because asking at that moment means asking after the
/// bubble has taken focus.
pub fn start_foreground_tracking() {
    {
        let mut t = tracked().lock().unwrap();
        if t.tracking {
            return;
        }
        t.tracking = true;
    }
    std::thread::spawn(|| loop {
        if let Some(front) = sys::foreground() {
            if !should_ignore(&front) {
                tracked().lock().unwrap().last_external = Some(front);
            }
        }
        std::thread::sleep(Duration::from_millis(600));
    });
}

/// Remember the window to dictate into. Called when a session STARTS. Prefers
/// the current foreground if it is external, otherwise the last tracked one.
pub fn capture_foreground_target() {
    let front = sys::foreground();
    let mut t = tracked().lock().unwrap();
    match front {
        Some(f) if !should_ignore(&f) => {
            t.last_external = Some(f.clone());
            t.captured = Some(f);
        }
        _ => t.captured = t.last_external.clone(),
    }
}

fn target() -> Option<Target> {
    let t = tracked().lock().unwrap();
    t.captured.clone().or_else(|| t.last_external.clone())
}

/// The window a session was started against, for finding the program it is.
pub fn target_hwnd() -> Option<isize> {
    target().map(|t| t.hwnd)
}

/// Is the window in front still the one we have been typing into?
///
/// Asked before a cancel takes text back out, because backspaces sent into the
/// wrong document destroy writing that was never ours to touch. Conservative by
/// construction: every uncertainty — no target, our own window in front, a
/// title we cannot read — answers no, and the text simply stays.
pub fn foreground_is_inject_target() -> bool {
    let Some(target) = target() else { return false };
    let Some(front) = sys::foreground() else { return false };
    if should_ignore(&front) {
        return false;
    }
    // Compared by HWND, which is stronger than the title comparison the Electron
    // build had to use: nut.js exposed no handle, so an editor adding its
    // modified marker between the paste and the cancel read as a different
    // window and the cancel declined. The handle does not drift.
    front.hwnd == target.hwnd
}

/// Prepare `text` the way the Electron injector did:
///
///  * newlines become spaces — otherwise the paste carries a line break that a
///    browser search box treats as Enter, SUBMITTING and navigating away;
///  * a single trailing space is KEPT (not trimmed) so consecutive utterance
///    segments stay separated — "na primer", not "naprimer".
pub fn clean_for_injection(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    // NFC FIRST, exactly as the Electron injector did (`text.normalize('NFC')`).
    // A model can return "č" as c + U+030C, which pastes as two code points and
    // then reads back as one — so a cancel counted one number and backspaced
    // another, and the difference came out of the person's own writing.
    let text: String = text.nfc().collect();
    let text = text.as_str();
    let mut out = String::with_capacity(text.len());
    let mut last_was_break = false;
    for ch in text.chars() {
        if ch == '\r' || ch == '\n' {
            if !last_was_break {
                out.push(' ');
            }
            last_was_break = true;
        } else {
            out.push(ch);
            last_was_break = false;
        }
    }
    // Collapse a run of trailing spaces/tabs to exactly one.
    let trimmed = out.trim_end_matches([' ', '\t']);
    if trimmed.len() != out.len() {
        format!("{trimmed} ")
    } else {
        out
    }
}


/// Put text on the clipboard — the transcript popup's Copy button, and the
/// `clipboard` output mode.
///
/// Nothing is saved or restored here: this IS the person asking for their
/// clipboard to be replaced, unlike the paste path where replacing it is a
/// means to an end and putting it back is a promise.
pub fn clipboard_write(text: &str) -> bool {
    sys::clipboard_write_text(text)
}

/// Read the clipboard. Only used by the paste path, which must put back what it
/// found.
pub fn clipboard_read() -> Option<String> {
    sys::clipboard_read_text()
}


/// The title of the window injection is currently aimed at, for the log.
pub fn target_title() -> Option<String> {
    target().map(|t| t.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALT: u16 = 0xA4;
    const ALTGR: u16 = 0xA5;
    const SHIFT: u16 = 0xA0;
    const WIN: u16 = 0x5B;
    const CTRL: u16 = 0xA2;
    const RCTRL: u16 = 0xA3;

    #[test]
    fn with_nothing_held_the_paste_is_ctrl_then_v() {
        assert_eq!(paste_down_keys(&[]), vec![(VK_CONTROL, false), (VK_V, false)]);
        assert_eq!(paste_up_keys(), [(VK_CONTROL, true), (VK_V, true)]);
    }

    /// The freeze: Ctrl+V sent while Alt was down is Ctrl+Alt+V, the hotkey of a
    /// desktop shortcut on the machine it was found on.
    #[test]
    fn a_held_alt_is_let_go_before_ctrl_goes_down() {
        assert_eq!(paste_down_keys(&[ALT]), vec![(ALT, true), (VK_CONTROL, false), (VK_V, false)]);
    }

    #[test]
    fn shift_and_win_are_in_the_way_of_a_paste_as_much_as_alt() {
        let keys = paste_down_keys(&[SHIFT, WIN]);
        assert_eq!(keys, vec![(SHIFT, true), (WIN, true), (VK_CONTROL, false), (VK_V, false)]);
    }

    #[test]
    fn a_held_ctrl_is_left_alone_because_it_is_half_of_the_chord() {
        assert_eq!(paste_down_keys(&[CTRL]), vec![(VK_CONTROL, false), (VK_V, false)]);
        assert!(in_the_way_of_paste(&[CTRL, RCTRL]).is_empty());
    }

    /// AltGr reaches Windows as right Alt together with a Ctrl of its own.
    #[test]
    fn altgr_loses_its_alt_half_only() {
        assert_eq!(in_the_way_of_paste(&[ALTGR, CTRL]), vec![ALTGR]);
    }

    #[test]
    fn nothing_that_was_let_go_is_pressed_again() {
        let down = paste_down_keys(&[ALT, SHIFT]);
        let pressed: Vec<u16> = down.iter().chain(paste_up_keys().iter()).filter(|(_, up)| !up).map(|(vk, _)| *vk).collect();
        assert_eq!(pressed, vec![VK_CONTROL, VK_V]);
    }

    /// Ctrl+Enter sends the message and Ctrl+Backspace deletes a word, so for a
    /// single key Ctrl goes too.
    #[test]
    fn a_tap_lets_go_of_every_modifier_ctrl_included() {
        assert_eq!(tap_keys(&[], 0x0D), vec![(0x0D, false), (0x0D, true)]);
        assert_eq!(tap_keys(&[CTRL, SHIFT], 0x08), vec![(CTRL, true), (SHIFT, true), (0x08, false), (0x08, true)]);
    }

    #[test]
    fn the_log_names_the_keys_that_were_held() {
        assert_eq!(key_names(&[ALT]), "Alt");
        assert_eq!(key_names(&[ALT, SHIFT]), "Alt + Shift");
        assert_eq!(key_names(&[ALTGR, WIN]), "right Alt + Win");
    }

    #[test]
    fn newlines_become_spaces_so_a_paste_never_submits_a_form() {
        assert_eq!(clean_for_injection("prvi\ndrugi"), "prvi drugi");
        assert_eq!(clean_for_injection("prvi\r\ndrugi"), "prvi drugi");
    }

    #[test]
    fn one_trailing_space_survives_so_segments_do_not_run_together() {
        assert_eq!(clean_for_injection("na primer   "), "na primer ");
        assert_eq!(clean_for_injection("na primer "), "na primer ");
        assert_eq!(clean_for_injection("na primer"), "na primer");
    }

    #[test]
    fn a_decomposed_diacritic_is_composed_before_it_is_pasted() {
        // A model can return "č" as c + U+030C. Electron normalised to NFC
        // first; without it the paste puts two code points in and the count a
        // cancel backspaces disagrees with what is on screen — and the
        // difference comes out of the person's own writing.
        let decomposed = "c\u{030c}as";     // č a s, decomposed
        let composed = "\u{010d}as";        // čas, composed
        assert_eq!(clean_for_injection(decomposed), composed);
        // Serbian Latin, all five, already composed: unchanged.
        assert_eq!(clean_for_injection("čćžšđ"), "čćžšđ");
    }

    #[test]
    fn what_a_cancel_takes_back_is_counted_in_the_units_backspace_removes() {
        // A Backspace removes one UTF-16 unit. Counting chars would leave half
        // an emoji behind, and counting bytes would eat the words either side.
        let text = clean_for_injection("ab\u{1F600}");
        assert_eq!(text.chars().count(), 3);
        assert_eq!(text.encode_utf16().count(), 4, "the emoji is a surrogate pair");
        // Serbian diacritics are ONE utf-16 unit each once composed, so a
        // sentence of them counts as its visible length.
        assert_eq!(clean_for_injection("čćžšđ").encode_utf16().count(), 5);
    }

    fn win(title: &str, own: bool) -> Target {
        Target { hwnd: 1, title: title.into(), own }
    }

    #[test]
    fn our_own_windows_are_never_typed_into() {
        assert!(should_ignore(&win("", false)));
        assert!(should_ignore(&win("SpaleVoice \u{2014} Settings", true)));
        assert!(!should_ignore(&win("Untitled - Notepad", false)));
    }

    /// The regression: a terminal tab named after this project is somebody
    /// else's window and text belongs in it. Judged by process, not by name.
    #[test]
    fn a_foreign_window_named_after_us_is_still_a_target() {
        assert!(!should_ignore(&win("? Spalevoice rust+tauri migration", false)));
        assert!(!should_ignore(&win("spalevoice.md - Notepad", false)));
    }
}
