//! THE SINGLE DICTATION RELAY — the half of `src/main/index.ts` that decides
//! whether a dictation may begin, and routes it to the engine.
//!
//! Four entry points — a hotkey, the bubble, the tray, the Settings status card
//! — and exactly one gate between all of them and the microphone. Every path
//! goes through `begin_request`, and that is deliberate: the pause check, the
//! foreground capture and the engine's existence must all be true before a
//! single sample is recorded, and four copies of them is four places for one to
//! be missed.

use std::sync::{Arc, Mutex, OnceLock};

use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Hotkey,
    Bubble,
    Menu,
    Tray,
    /// The AI control key: recorded like any dictation, then handed to
    /// `agent.rs` instead of being typed.
    Agent,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Source::Hotkey => "hotkey",
            Source::Bubble => "bubble",
            Source::Menu => "menu",
            Source::Tray => "tray",
            Source::Agent => "agent",
        }
    }
}

#[derive(Default)]
struct State {
    dictation_lang: String,
    paused: bool,
    /// Written ONLY from the engine's `voice:statePush`. The host does not get
    /// to believe a recording is running because it asked for one — the engine
    /// owns the recorder, and a hotkey pressed while the microphone was still
    /// opening would otherwise leave this permanently out of step.
    recording: bool,
    /// Auto-suppressed while a fullscreen app or game is foreground.
    fullscreen_paused: bool,
    was_online: bool,
    tail: Tail,
    /// True from the moment cancel fires until the engine closes the session.
    cancelled: bool,
    /// The cancel accelerators, while they are held; empty when none is. See
    /// `arm_cancel`.
    cancel_armed: Vec<String>,
    /// AI control's keys to mute and to stop, while they are held: only while
    /// it listens or works. See `agent_keys`.
    agent_armed: Vec<String>,
    /// A shortcut field in Settings is listening. See `suspend_hotkeys`.
    hotkeys_suspended: bool,
    suspend_gen: u64,
    /// How many times every hotkey was let go and taken again.
    registered_gen: u64,
    /// The next recording to open is for the AI. Set by the press.
    agent_next: bool,
    /// The recording that opened last is for the AI. Taken from `agent_next`
    /// only when the engine says the microphone is live, never by a press: the
    /// sentences of the recording before may still be on their way then, and
    /// they have to go where THEY were meant to go.
    agent_now: bool,
}

// ─── What was just said ──────────────────────────────────────────────────────
//
// The transcription API takes one utterance at a time, which throws away
// everything said a second earlier. The tail of it is handed back as context
// (`transcribe::build_prompt`), so the model resolves case endings, spellings
// and continuations the way somebody listening to the whole sentence would.
//
// THREE THINGS WERE WRONG HERE, and each one cost accuracy on every sentence:
//
//   * Every utterance went in twice — once as the model wrote it and once more
//     when it was typed — so the model was shown "Zdravo svete. Zdravo svete."
//     and a prompt that repeats itself teaches a model to repeat itself.
//   * Nothing separated one utterance from the next, so the last word of one
//     ran into the first word of the following: "svete.Kako".
//   * It was emptied when recording STOPPED. The last utterance of a session
//     is transcribed after that, so it never saw its own context; and what it
//     then left behind was never cleared, so it became the context of the next
//     session, however many hours later that was.

/// How much of it is kept. Only the tail is ever sent.
const TAIL_MAX_CHARS: usize = 600;

/// How long what was said still counts as "just said" once a session is over.
///
/// A message dictated in three presses is one message: with hold-to-talk every
/// press is its own session, and clearing at each one meant the option "carry
/// context between phrases" did nothing at all in that mode. After a minute and
/// a half the person has moved on to something else, and their old sentence
/// would only bias the new one.
const TAIL_CARRY: std::time::Duration = std::time::Duration::from_secs(90);

#[derive(Default)]
struct Tail {
    text: String,
    /// When the last utterance landed. `None` while there is nothing kept.
    at: Option<std::time::Instant>,
}

impl Tail {
    fn append(&mut self, text: &str, now: std::time::Instant) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if !self.text.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(text);
        // Bounded: a long dictation must not grow this without limit.
        let len = self.text.chars().count();
        if len > TAIL_MAX_CHARS {
            self.text = crate::transcribe::from_word_start(&self.text, TAIL_MAX_CHARS);
        }
        self.at = Some(now);
    }

    /// A session is starting: keep what was said a moment ago, drop anything
    /// older.
    fn begin_session(&mut self, now: std::time::Instant) {
        let fresh = self.at.is_some_and(|at| now.saturating_duration_since(at) <= TAIL_CARRY);
        if !fresh {
            self.clear();
        }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.at = None;
    }
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(State {
            dictation_lang: "sr-en".into(),
            was_online: true,
            ..Default::default()
        })
    })
}

fn events(app: &AppHandle) -> Option<std::sync::Arc<crate::events::Events>> {
    app.try_state::<std::sync::Arc<crate::events::Events>>()
        .map(|s| s.inner().clone())
}

/// Addressed to the engine alone. Broadcasting a dictation trigger would have
/// the settings window and the bubble each start their own recorder against the
/// same microphone.
fn to_engine(app: &AppHandle, channel: &str) {
    tell_engine(app, channel, serde_json::Value::Null);
}

fn tell_engine(app: &AppHandle, channel: &str, what: serde_json::Value) {
    if let Some(e) = events(app) {
        e.emit_to("engine", channel, what);
    }
}

/// Close the open microphone to what is said, or open it again.
pub fn mute(app: &AppHandle, on: bool) {
    tell_engine(app, "dictation:mute", serde_json::json!(on));
}

// ─── Language ────────────────────────────────────────────────────────────────
//
// Main is the source of truth and broadcasts to every window: the engine needs
// it to bias the transcription, the bubble shows it, and Settings sets it.

pub fn dictation_lang() -> String {
    state().lock().unwrap().dictation_lang.clone()
}

pub fn set_dictation_lang(app: &AppHandle, lang: &str) {
    state().lock().unwrap().dictation_lang = lang.to_string();
    crate::config::set_lang(lang);
    if let Some(e) = events(app) {
        e.emit("voice:dictationLang", serde_json::json!(lang));
    }
}

// ─── Pause ───────────────────────────────────────────────────────────────────

pub fn paused() -> bool {
    state().lock().unwrap().paused
}

pub fn set_paused(app: &AppHandle, p: bool) {
    state().lock().unwrap().paused = p;
    crate::logline(&format!("[dictation] {}", if p { "paused" } else { "resumed" }));
    broadcast_settings(app);
}

pub fn set_fullscreen_paused(p: bool) {
    let mut s = state().lock().unwrap();
    if s.fullscreen_paused != p {
        crate::logline(&format!(
            "[dictation] fullscreen {}",
            if p { "detected — suppressing" } else { "gone — resuming" }
        ));
        s.fullscreen_paused = p;
    }
}

pub fn recording() -> bool {
    state().lock().unwrap().recording
}

/// Only the engine may say this. Arming and disarming the cancel key hangs off
/// it, so a wrong answer here is a dictation with no way out.
pub fn set_recording(app: &AppHandle, on: bool) {
    let changed = {
        let mut s = state().lock().unwrap();
        let was = s.recording;
        s.recording = on;
        if !on {
            s.cancelled = false;
        }
        // NOT cleared on the way out: the last utterance of a session is still
        // being transcribed at that point and needs it. See `Tail`.
        if on && !was {
            s.tail.begin_session(std::time::Instant::now());
            s.agent_now = s.agent_next;
        }
        was != on
    };
    if !changed {
        return;
    }
    // A conversation with the AI is open for minutes, and the cancel key is
    // Escape for most people: it has to stay theirs. Stop has its own key.
    if on && !(for_agent() && crate::agent::talking()) {
        arm_cancel(app);
    } else if !on {
        disarm_cancel(app);
    }
    if for_agent() {
        crate::agent::listening(app, on);
    }
}

/// One utterance, as the model wrote it. Called once per utterance, from the
/// one place a transcript arrives (`dispatch::transcribe`).
pub fn append_session_tail(text: &str) {
    if for_agent() {
        return; // a request to the AI is not the sentence before the next one
    }
    state().lock().unwrap().tail.append(text, std::time::Instant::now());
}

pub fn session_tail() -> String {
    if for_agent() {
        return String::new();
    }
    state().lock().unwrap().tail.text.clone()
}


/// Is somebody dictating? A request to the AI is a recording too, and no
/// dictation.
pub fn dictating() -> bool {
    let s = state().lock().unwrap();
    s.recording && !s.agent_now
}

/// Is what the engine is delivering meant for the AI?
pub fn for_agent() -> bool {
    state().lock().unwrap().agent_now
}

/// Was the last press that opened the microphone, or tried to, the AI's key?
pub fn asked_for_agent() -> bool {
    state().lock().unwrap().agent_next
}

/// Run something when this scope ends, however it ends.
struct ScopeGuard<F: FnMut()>(F);
impl<F: FnMut()> Drop for ScopeGuard<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}
fn scopeguard<F: FnMut()>(f: F) -> ScopeGuard<F> {
    ScopeGuard(f)
}

// ─── The gate every entry point shares ───────────────────────────────────────

/// The gate and the setup every entry point shares. `false` means the request
/// was refused and the caller must do nothing further.
fn begin_request(app: &AppHandle, source: Source, talk: bool) -> bool {
    let started = std::time::Instant::now();
    let _guard = scopeguard(move || {
        let ms = started.elapsed().as_millis();
        if ms >= 60 {
            crate::logline(&format!("[dictation] the gate and setup took {ms} ms"));
        }
    });
    {
        let s = state().lock().unwrap();
        // What is already running can always be ended.
        if (s.paused || s.fullscreen_paused) && !s.recording {
            crate::logline(&format!(
                "[dictation] {} — ignoring {}",
                if s.paused { "paused" } else { "fullscreen" },
                source.name()
            ));
            return false;
        }
    }

    // A press during a recording ends it and says nothing about the next one.
    if !recording() {
        state().lock().unwrap().agent_next = source == Source::Agent;
    }
    crate::inject::capture_foreground_target();
    if source == Source::Agent {
        // It has a pill of its own at the top of the screen (agent.rs); the
        // floating one belongs to dictation and stays as it is.
        return recording() || crate::agent::prepare(app, talk);
    }
    if crate::config::settings()
        .get("cloudEnabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
    {
        let _ = crate::bubble::open(app);
    }
    true
}

/// A dictation takes the microphone over from a conversation with the AI: the
/// next words are to be typed, and must not become a request.
fn take_over(app: &AppHandle, source: Source) {
    if source != Source::Agent && recording() && for_agent() && crate::agent::talking() {
        cancel(app, "dictation");
        // The engine is told first, so by the time it opens the microphone
        // again that recording is over; the host must not wait to hear it.
        set_recording(app, false);
    }
}

pub fn toggle(app: &AppHandle, source: Source) {
    if wrong_recording(source) {
        return;
    }
    take_over(app, source);
    // AI control can stay open from one request to the next.
    let pause = if source == Source::Agent { crate::agent::pause_ms() } else { None };
    if !begin_request(app, source, pause.is_some()) {
        return;
    }
    crate::logline(&format!("[dictation] {} -> toggle", source.name()));
    arm_feedback(app);
    tell_engine(app, "dictation:toggle", pause.map_or(serde_json::Value::Null, |ms| serde_json::json!({ "pause": ms })));
}

/// The AI's key during an ordinary dictation does nothing: ending the dictation
/// would type what was meant to be a request, and turning the dictation into a
/// request would send the AI what was meant to be typed.
fn wrong_recording(source: Source) -> bool {
    let wrong = source == Source::Agent && recording() && !for_agent();
    if wrong {
        crate::logline("[agent] its key was pressed during a dictation and does nothing there");
    }
    wrong
}

/// Hold-to-talk: DOWN explicitly starts.
///
/// The bubble has always had it (pointer down/up on the pill); a mouse-button
/// hotkey can have it too, because the watcher behind those reports the release
/// — which is the one thing a keyboard global shortcut cannot tell us, and the
/// reason a keyboard hotkey stays a toggle whatever the recording mode says.
pub fn hold_start(app: &AppHandle, source: Source) {
    if wrong_recording(source) {
        return;
    }
    take_over(app, source);
    // Held down is one request: letting go ends it.
    if !begin_request(app, source, false) {
        return;
    }
    crate::logline(&format!("[dictation] {} -> holdStart", source.name()));
    arm_feedback(app);
    to_engine(app, "dictation:start");
}

/// INSTANT ANSWER, THEN THE TRUTH.
///
/// The microphone takes a moment to open — measured at ~200 ms warm and over a
/// second on the first press of a launch, all of it inside Windows' audio
/// stack, none of it in this process. A bubble that waits for the engine's
/// `recording` before it says anything reads as a dead button for exactly that
/// long, which is what "the first tap has a delay" was.
///
/// So an ACCEPTED request answers immediately with the arming state: the
/// spinner, NOT the meter, so "the press was heard" is never confused with
/// "the microphone is live" and nobody starts talking into a device that is
/// not open yet. The engine's own statePush follows and replaces it —
/// `recording` once the stream is up, `error` if the microphone refused.
/// `set_recording` is deliberately untouched: the host still does not get to
/// believe a recording is running because it asked for one.
fn arm_feedback(app: &AppHandle) {
    // A toggle that STOPS needs no arming state — the engine's own 'processing'
    // lands right after the flush. Arming over a running session would paint
    // the spinner over the meter for the rest of it.
    if recording() || asked_for_agent() {
        return;
    }
    broadcast_voice_state(app, serde_json::json!({ "state": "processing" }));
}

/// UNGATED ON PURPOSE: whatever the pause switch says now, letting
/// go of the button has to end a recording that is already running.
pub fn hold_stop(app: &AppHandle, source: Source) {
    crate::logline(&format!("[dictation] {} -> holdStop", source.name()));
    to_engine(app, "dictation:stop");
}

// ─── Cancel ──────────────────────────────────────────────────────────────────
//
// Somebody talks for twenty seconds and then decides they do not want any of it
// written down. Cancel has to mean that WHOLE dictation, not the last sentence —
// in insert mode each sentence is typed the moment it is recognised, so by the
// time the thought arrives most of it is already in the document.
//
// So three things happen at once: the recorder stops, anything still in flight
// is dropped on arrival, and exactly as many characters as were typed are
// backspaced out. The count comes from injection reporting what it ACTUALLY
// typed, never from the length of the transcript — normalisation makes those two
// differ, and being wrong here eats the person's own words.

pub fn cancel(app: &AppHandle, source: &str) {
    {
        let s = state().lock().unwrap();
        if !s.recording && !s.cancelled {
            crate::logline(&format!("[cancel] nothing to cancel ({source})"));
            return;
        }
    }
    state().lock().unwrap().cancelled = true;
    crate::logline(&format!("[cancel] {source}"));

    to_engine(app, "dictation:cancel");
    // Thrown away means thrown away: it must not come back as context.
    state().lock().unwrap().tail.clear();
    crate::agent::forget(app);

    let discarded = crate::output::discard();
    if discarded.typed == 0 {
        return;
    }

    // It refuses to backspace into a window that is not the one it wrote into.
    // A cancel that reaches the wrong document is worse than no cancel at all.
    if !crate::inject::foreground_is_inject_target() {
        crate::logline(&format!(
            "[cancel] {} chars stay put — the window we typed into is no longer in front",
            discarded.typed
        ));
        return;
    }
    crate::logline(&format!("[cancel] taking back {} characters", discarded.typed));
    crate::inject::press_key(crate::inject::ControlKey::Backspace, discarded.typed);
}

pub fn cancelled() -> bool {
    state().lock().unwrap().cancelled
}

// ─── Hotkeys ─────────────────────────────────────────────────────────────────
//
// A binding is either a keyboard accelerator, which the global-shortcut plugin
// serves, or a mouse button, which no such API has ever heard of and
// `hotkeys.rs` serves instead. THIS is the one place that decides which —
// everything downstream just says "register this string".

pub fn register_all_hotkeys(app: &AppHandle) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    let _ = app.global_shortcut().unregister_all();
    key_groups().lock().unwrap().clear();
    crate::hotkeys::unregister_all_mouse();
    // `unregister_all` took the cancel key with it. Forgetting that here would
    // leave a dictation that is already running with no way out, because arming
    // would believe it was still held.
    {
        let mut s = state().lock().unwrap();
        s.cancel_armed.clear();
        s.agent_armed.clear();
        s.registered_gen += 1;
    }
    if state().lock().unwrap().hotkeys_suspended {
        crate::logline("[hotkeys] held back while Settings listens for a new one");
        return;
    }

    let s = crate::config::settings();
    let mode = s.get("recordingMode").and_then(serde_json::Value::as_str).unwrap_or("");

    // Each action can have several bindings, and every one of them is
    // registered to do the same thing.
    let records = crate::hotkeys::accelerators(s.get("hotkeyToggleRecord")).into_iter().map(|a| (a, Source::Hotkey));
    let agent = if crate::agent::enabled_in(&s) { crate::hotkeys::accelerators(s.get("hotkeyAgent")) } else { Vec::new() };
    for (record, source) in records.chain(agent.into_iter().map(|a| (a, Source::Agent))) {
        // "Hold the hotkey while you speak" is what the recording mode has
        // always promised, and on a mouse button it can finally be kept. A
        // keyboard accelerator has no release event, so there it stays a
        // toggle and `up` is simply never asked for. Decided per binding: a
        // person with Ctrl+Alt+K and Mouse4 holds the button and taps the keys.
        // A 2×, 3×… press has nothing to hold, so it stays a toggle too.
        if mode == "hold"
            && crate::hotkeys::is_mouse_accelerator(&record)
            && crate::hotkeys::presses_of(&record) == 1
        {
            let a = app.clone();
            let b = app.clone();
            register(
                app,
                &record,
                std::sync::Arc::new(move || hold_start(&a, source)),
                Some(std::sync::Arc::new(move || hold_stop(&b, source))),
            );
        } else {
            let a = app.clone();
            register(
                app,
                &record,
                std::sync::Arc::new(move || toggle(&a, source)),
                None,
            );
        }
    }

    for accel in crate::hotkeys::accelerators(s.get("hotkeyToggleCloud")) {
        let a = app.clone();
        register(
            app,
            &accel,
            std::sync::Arc::new(move || {
                let _ = crate::bubble::toggle(&a);
            }),
            None,
        );
    }
    for accel in crate::hotkeys::accelerators(s.get("hotkeyPauseResume")) {
        let a = app.clone();
        register(
            app,
            &accel,
            std::sync::Arc::new(move || {
                let now = !paused();
                set_paused(&a, now);
            }),
            None,
        );
    }

    if recording() && !(for_agent() && crate::agent::talking()) {
        arm_cancel(app);
    }
    agent_keys(app);
}

/// While a shortcut field in Settings is listening, every hotkey is let go.
///
/// Otherwise the field cannot hear the very keys it is asked to learn: the OS
/// hands a registered combination to us and never to the window, and a mouse
/// button bound already does its job as well — pressing a bound Mouse 5 three
/// times to teach "3× Mouse 5" would start and stop dictations. Taken back
/// when the field stops listening, when a hotkey is saved, and in any case
/// after 30 seconds, so a window that closed mid-capture cannot leave the app
/// deaf.
pub fn suspend_hotkeys(app: &AppHandle, on: bool) {
    if !on {
        if end_suspension() {
            register_all_hotkeys(app);
        }
        return;
    }
    let generation = {
        let mut s = state().lock().unwrap();
        s.hotkeys_suspended = true;
        s.suspend_gen += 1;
        s.suspend_gen
    };
    register_all_hotkeys(app);
    let a = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(30));
        let stale = {
            let s = state().lock().unwrap();
            s.hotkeys_suspended && s.suspend_gen == generation
        };
        if stale {
            crate::logline("[hotkeys] Settings never said it was done listening — taking them back");
            suspend_hotkeys(&a, false);
        }
    });
}

/// Ends a suspension without registering anything; answers whether there was
/// one. For callers that are about to register the hotkeys themselves.
pub fn end_suspension() -> bool {
    std::mem::take(&mut state().lock().unwrap().hotkeys_suspended)
}

/// The settings keys that are held all the time, in the order they register.
/// The cancel key is not among them: see `arm_cancel`.
/// `hotkeyAgent` is held only while AI control is on.
pub const HELD_HOTKEYS: [&str; 4] = ["hotkeyToggleRecord", "hotkeyToggleCloud", "hotkeyPauseResume", "hotkeyAgent"];

type Handler = std::sync::Arc<dyn Fn() + Send + Sync>;

/// How long a binding is held.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Always,
    /// While somebody dictates: the cancel key.
    Dictation,
    /// While AI control listens or works: its keys to mute and to stop.
    Agent,
}

/// Everything bound to one keyboard accelerator.
///
/// The OS hands a key combination to one taker, once. One press and three
/// presses of the same combination are two bindings — they may even belong to
/// two actions — so the combination is registered once and every binding on
/// it hangs off that one registration and fires when `PressRun` says its
/// count is complete. The plugin registers with
/// MOD_NOREPEAT, so holding the keys down is one press, never several.
struct KeyGroup {
    /// Each binding's press count, what it does, and how long it is held. One
    /// that comes and goes must leave the rest of the group behind when it goes.
    bindings: Vec<(u32, Handler, Held)>,
    run: crate::hotkeys::PressRun,
}

impl KeyGroup {
    /// Takes these bindings off; answers whether anything is left.
    fn let_go(&mut self, held: Held) -> bool {
        self.bindings.retain(|(_, _, h)| *h != held);
        self.run.reset();
        !self.bindings.is_empty()
    }

    /// A press: what fires now, and whether a shorter count is waiting to see
    /// if the presses stop.
    fn press(&mut self) -> (Vec<Handler>, bool) {
        let counts: Vec<u32> = self.bindings.iter().map(|(n, _, _)| *n).collect();
        let complete = self.run.press(std::time::Instant::now(), &counts);
        let fire = self
            .bindings
            .iter()
            .filter(|(n, _, _)| Some(*n) == complete)
            .map(|(_, f, _)| f.clone())
            .collect();
        (fire, self.run.waiting())
    }

    fn settle(&mut self) -> Vec<Handler> {
        let Some(n) = self.run.settle(std::time::Instant::now()) else { return Vec::new() };
        self.bindings.iter().filter(|(c, _, _)| *c == n).map(|(_, f, _)| f.clone()).collect()
    }
}

fn key_groups() -> &'static Mutex<std::collections::HashMap<String, Arc<Mutex<KeyGroup>>>> {
    static G: OnceLock<Mutex<std::collections::HashMap<String, Arc<Mutex<KeyGroup>>>>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Best-effort: an empty, invalid or already-taken accelerator is skipped
/// without throwing. Settings reports a clash separately, through
/// `hotkey_registered`.
fn register(app: &AppHandle, accel: &str, down: Handler, up: Option<Handler>) -> bool {
    register_as(app, accel, down, up, Held::Always)
}

fn register_as(app: &AppHandle, accel: &str, down: Handler, up: Option<Handler>, held: Held) -> bool {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    if accel.is_empty() {
        return false;
    }
    if crate::hotkeys::is_mouse_accelerator(accel) {
        return crate::hotkeys::register_mouse(accel, down, up);
    }
    let Some(parsed) = to_plugin_accelerator(accel) else {
        crate::logline(&format!("[hotkeys] {accel} is not an accelerator this build understands"));
        return false;
    };
    let presses = crate::hotkeys::presses_of(accel);
    let mut groups = key_groups().lock().unwrap();
    if let Some(group) = groups.get(&parsed) {
        group.lock().unwrap().bindings.push((presses, down, held));
        return true;
    }
    let group = Arc::new(Mutex::new(KeyGroup {
        bindings: vec![(presses, down, held)],
        run: crate::hotkeys::PressRun::default(),
    }));
    let fired = group.clone();
    match app.global_shortcut().on_shortcut(parsed.as_str(), move |_, _, event| {
        // The plugin reports both edges; a keyboard accelerator is a toggle, so
        // only the press is acted on. Acting on both would fire every binding
        // twice.
        if event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed {
            return;
        }
        // Collected under the lock, fired after it: a handler that registers
        // the hotkeys again would otherwise wait on itself.
        let (fire, waiting) = fired.lock().unwrap().press();
        for f in fire {
            f();
        }
        // A shorter count is waiting for the presses to stop. Nothing else
        // will look at this group until the next press, so a short-lived
        // thread does; if another press comes first, it finds nothing to do.
        if waiting {
            let later = fired.clone();
            std::thread::spawn(move || {
                std::thread::sleep(crate::hotkeys::PRESS_WINDOW + std::time::Duration::from_millis(20));
                let fire = later.lock().unwrap().settle();
                for f in fire {
                    f();
                }
            });
        }
    }) {
        Ok(()) => {
            groups.insert(parsed, group);
            true
        }
        Err(e) => {
            crate::logline(&format!("[hotkeys] {accel} refused — {e}"));
            false
        }
    }
}

/// Electron's accelerator vocabulary, in the plugin's spelling.
///
/// They agree about `Control`, `Alt`, `Shift` and about key names, and disagree
/// about exactly one thing that matters here: Electron's `CommandOrControl`,
/// which Settings still writes for anything migrated from an older config.
pub fn to_plugin_accelerator(accel: &str) -> Option<String> {
    let parsed = crate::hotkeys::parse_accelerator(accel)?;
    let mut parts: Vec<String> = parsed
        .mods
        .iter()
        .map(|m| {
            match m {
                crate::hotkeys::Modifier::Control => "Control",
                crate::hotkeys::Modifier::Alt => "Alt",
                crate::hotkeys::Modifier::Shift => "Shift",
                crate::hotkeys::Modifier::Super => "Super",
            }
            .to_string()
        })
        .collect();
    parts.push(parsed.key);
    Some(parts.join("+"))
}

/// Did a binding actually take? Asked of whichever of the two registries owns
/// it, so Settings can report a clash the same way for both kinds.
pub fn hotkey_registered(app: &AppHandle, accel: &str) -> bool {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    if accel.is_empty() {
        return false;
    }
    if crate::hotkeys::is_mouse_accelerator(accel) {
        return crate::hotkeys::is_mouse_registered(accel);
    }
    to_plugin_accelerator(accel)
        .and_then(|a| app.global_shortcut().is_registered(a.as_str()).then_some(()))
        .is_some()
}

// The cancel key is the one hotkey that is NOT held all the time. It defaults to
// Escape, and a permanently registered global Escape would swallow the key that
// closes every dialog, menu and dropdown on the machine. So it is claimed when
// recording starts and given straight back when it stops — a window of seconds,
// while the person is talking and has no use for Escape anyway.

fn arm_cancel(app: &AppHandle) {
    if !state().lock().unwrap().cancel_armed.is_empty() {
        return;
    }
    let s = crate::config::settings();
    let fire: Handler = {
        let a = app.clone();
        std::sync::Arc::new(move || cancel(&a, "hotkey"))
    };
    let armed = arm(app, &s, "hotkeyCancel", fire, Held::Dictation);
    state().lock().unwrap().cancel_armed = armed;
}

/// Hold an action's keys for a while, and answer which were taken.
fn arm(app: &AppHandle, s: &serde_json::Value, key: &str, fire: Handler, held: Held) -> Vec<String> {
    let taken: Vec<String> = HELD_HOTKEYS
        .iter()
        .filter(|k| **k != "hotkeyAgent" || crate::agent::enabled_in(s))
        .flat_map(|k| crate::hotkeys::accelerators(s.get(*k)))
        .collect();
    let mut armed = Vec::new();
    for accel in crate::hotkeys::accelerators(s.get(key)) {
        // Never steal a binding that is already doing another job here. The
        // same keys pressed another number of times are fine: the cancel key
        // joins their registration, and leaves it alone when it goes — Ctrl+K
        // can start and stop while 2× Ctrl+K throws the dictation away.
        if taken.iter().any(|t| crate::hotkeys::same_binding(t, &accel)) {
            crate::logline(&format!(
                "[hotkeys] \"{accel}\" ({key}) is already bound to something else — not arming"
            ));
            continue;
        }
        if register_as(app, &accel, fire.clone(), None, held) {
            armed.push(accel);
        }
    }
    armed
}

fn disarm_cancel(app: &AppHandle) {
    let armed = std::mem::take(&mut state().lock().unwrap().cancel_armed);
    disarm(app, armed, Held::Dictation);
}

/// AI control's keys to mute and to stop are held while it listens or works,
/// and belong to every other program the rest of the time. Called at every
/// change of what the pill shows.
///
/// On a thread of its own, and so are the two actions: a hotkey's handler runs
/// while the plugin holds its list, and changing the list from there waits for
/// itself.
pub fn agent_keys(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        // One at a time: the changes come from several threads.
        static TURN: Mutex<()> = Mutex::new(());
        let _turn = TURN.lock().unwrap();
        loop {
            let on = crate::agent::active();
            let (held, off, gen) = {
                let s = state().lock().unwrap();
                (!s.agent_armed.is_empty(), s.hotkeys_suspended, s.registered_gen)
            };
            if on == held || off {
                return;
            }
            if !on {
                let armed = std::mem::take(&mut state().lock().unwrap().agent_armed);
                disarm(&app, armed, Held::Agent);
                return;
            }
            let s = crate::config::settings();
            let on_press = |act: fn(&AppHandle)| -> Handler {
                let a = app.clone();
                std::sync::Arc::new(move || {
                    let a = a.clone();
                    std::thread::spawn(move || act(&a));
                })
            };
            let mut armed = arm(&app, &s, "hotkeyAgentMute", on_press(crate::agent::mute), Held::Agent);
            armed.extend(arm(&app, &s, "hotkeyAgentStop", on_press(crate::agent::stop), Held::Agent));
            let mut s = state().lock().unwrap();
            if s.registered_gen == gen {
                s.agent_armed = armed;
                return;
            }
            // Every hotkey was let go in the meantime, these too: once more.
        }
    });
}

fn disarm(app: &AppHandle, armed: Vec<String>, held: Held) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    for accel in armed {
        if crate::hotkeys::is_mouse_accelerator(&accel) {
            crate::hotkeys::unregister_mouse(&accel);
        } else if let Some(a) = to_plugin_accelerator(&accel) {
            // Only the OS registration goes when nothing else hangs off it.
            let gone = {
                let mut groups = key_groups().lock().unwrap();
                let left = groups.get(&a).is_some_and(|g| g.lock().unwrap().let_go(held));
                if !left {
                    groups.remove(&a);
                }
                !left
            };
            if gone {
                let _ = app.global_shortcut().unregister(a.as_str());
            }
        }
    }
}

// ─── Fan-out ─────────────────────────────────────────────────────────────────

pub fn broadcast_config(app: &AppHandle) {
    if let Some(e) = events(app) {
        e.emit("config:changed", crate::config::public_config());
    }
}

pub fn broadcast_settings(app: &AppHandle) {
    if let Some(e) = events(app) {
        e.emit("settings:changed", crate::config::settings());
    }
}

pub fn broadcast_mic_level(app: &AppHandle, level: f64) {
    if for_agent() {
        crate::agent::level(app, level);
        return;
    }
    crate::bubble::mic_level(level);
    // The card on Home draws the same line, from the same readings. It gets
    // them only while its window exists.
    if let Some(e) = events(app) {
        e.emit_to(crate::panels::SETTINGS, "voice:micLevel", serde_json::json!(level));
    }
}

pub fn broadcast_voice_state(app: &AppHandle, state_value: serde_json::Value) {
    if let Some(e) = events(app) {
        e.emit("voice:stateUpdate", state_value);
    }
}

/// The engine reports the network coming and going, because it is the window
/// that would notice — it is the one making the calls.
pub fn set_online(app: &AppHandle, online: bool) {
    let changed = {
        let mut s = state().lock().unwrap();
        let was = s.was_online;
        s.was_online = online;
        was != online
    };
    if changed {
        crate::logline(&format!("[net] {}", if online { "back online" } else { "offline" }));
        broadcast_settings(app);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cancel_key_leaves_the_rest_of_its_keys_behind() {
        let noop: Handler = std::sync::Arc::new(|| {});
        // Ctrl+K toggles; while dictating, 2× Ctrl+K cancels.
        let mut g = KeyGroup {
            bindings: vec![(1, noop.clone(), Held::Always), (2, noop.clone(), Held::Dictation)],
            run: crate::hotkeys::PressRun::default(),
        };
        assert!(g.let_go(Held::Dictation), "the toggle is still there");
        assert_eq!(g.bindings.len(), 1);
        assert_eq!(g.bindings[0].0, 1);
        // The cancel key alone: nothing left, the registration goes.
        let mut g = KeyGroup { bindings: vec![(1, noop, Held::Dictation)], run: crate::hotkeys::PressRun::default() };
        assert!(!g.let_go(Held::Dictation));
    }

    #[test]
    fn the_electron_alias_for_control_is_translated_for_the_plugin() {
        // Settings still writes CommandOrControl for anything migrated from an
        // older config, and the plugin has never heard of it.
        assert_eq!(
            to_plugin_accelerator("CommandOrControl+Shift+Space").as_deref(),
            Some("Control+Shift+Space")
        );
        assert_eq!(to_plugin_accelerator("Alt+F9").as_deref(), Some("Alt+F9"));
        assert_eq!(to_plugin_accelerator("F9").as_deref(), Some("F9"));
    }

    #[test]
    fn the_session_tail_is_bounded_so_a_long_dictation_cannot_grow_it_forever() {
        // Only the tail is ever used as context for the next segment.
        for _ in 0..50 {
            append_session_tail(&"x".repeat(100));
        }
        assert!(session_tail().chars().count() <= 600);
    }

    #[test]
    fn utterances_are_kept_once_each_with_a_space_between_them() {
        let now = std::time::Instant::now();
        let mut tail = Tail::default();
        tail.append("Zdravo svete.", now);
        // The typed form carries a trailing space; it must not double anything.
        tail.append(" Kako si? ", now);
        tail.append("   ", now);
        assert_eq!(tail.text, "Zdravo svete. Kako si?");
    }

    #[test]
    fn a_long_tail_is_cut_at_a_word_and_never_in_the_middle_of_one() {
        let now = std::time::Instant::now();
        let mut tail = Tail::default();
        for _ in 0..80 {
            tail.append("prepoznavanje govora", now);
        }
        assert!(tail.text.chars().count() <= TAIL_MAX_CHARS);
        let first = tail.text.split(' ').next().unwrap();
        assert!(first == "prepoznavanje" || first == "govora", "starts with a fragment: {first}");
    }

    #[test]
    fn what_was_just_said_survives_into_the_next_press_and_old_words_do_not() {
        let said = std::time::Instant::now();
        let mut tail = Tail::default();
        tail.append("Pošalji mi izveštaj do petka.", said);

        // Hold-to-talk, second press of the same message.
        tail.begin_session(said + std::time::Duration::from_secs(20));
        assert_eq!(tail.text, "Pošalji mi izveštaj do petka.");

        // An hour later it is a different conversation.
        tail.begin_session(said + std::time::Duration::from_secs(3600));
        assert_eq!(tail.text, "");
        assert!(tail.at.is_none());
    }

    #[test]
    fn a_cancelled_dictation_leaves_nothing_behind_as_context() {
        let now = std::time::Instant::now();
        let mut tail = Tail::default();
        tail.append("ovo nisam hteo da kažem", now);
        tail.clear();
        tail.begin_session(now);
        assert_eq!(tail.text, "");
    }

    #[test]
    fn a_mouse_binding_is_recognised_before_the_global_shortcut_plugin_sees_it() {
        // The one decision this module owns: which registrar serves a binding.
        assert!(crate::hotkeys::is_mouse_accelerator("Mouse4"));
        assert!(!crate::hotkeys::is_mouse_accelerator("Control+Shift+Space"));
    }
}
