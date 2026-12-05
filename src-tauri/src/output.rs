//! Output behaviour — what happens to a transcript once it has been recognised.
//!
//! This is `src/main/output-service.ts`, and only that. It owns the per-session
//! buffer and the three "Output behavior" modes:
//!
//!   • `insert`    → each segment goes into the focused field as it arrives
//!     (streaming, words stay separated). At session end, optionally drop the
//!     trailing space / press Enter.
//!   • `clipboard` → buffer everything, write the whole transcript to the
//!     clipboard at session end (don't type).
//!   • `popup`     → buffer everything, show the transcript popup at session end
//!     with Copy / Insert / Dismiss.
//!
//! After the mode-specific step, optionally fire an OS notification with the
//! transcript. The confirmation sound only matters in the renderer, where sounds
//! live.
//!
//! A single per-SESSION buffer is kept here. It is reset on finalize, and also
//! reset when a fresh session's first segment arrives after an end, so a stale
//! buffer can never leak into the next dictation.
//!
//! IT DECIDES, IT DOES NOT DO. Nothing here touches the injector, the clipboard
//! or a window: `segment()` and `finish()` return what should happen and the
//! relay behind `voice:output-segment` / `voice:dictation-end` performs it. That
//! is the whole reason this is its own module. Its mistakes are the silent kind
//! — one backspace too many at the end of a session eats a character of the
//! person's own writing, in their document, with nothing on screen to say so —
//! and a decision that returns a value can be tested without a focused text
//! field, a clipboard, or a microphone. All of the tests at the bottom run on
//! any machine, in parallel with the rest of the suite.

use std::sync::{Mutex, OnceLock};

/// What the caller should do with the text. `Nothing` is not a failure: in
/// clipboard and popup modes a segment is buffered and genuinely nothing else
/// happens until the session ends.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Delivery {
    /// Type this into the focused field now — `inject_text()`. Insert mode only.
    Inject(String),
    /// Show the transcript popup with this text — `openPopupWindow(text)`.
    Popup(String),
    /// Write this to the system clipboard — `clipboard.writeText(text)`.
    Clipboard(String),
    #[default]
    Nothing,
}

/// The "Output behavior" settings this module reads. The TypeScript called
/// `getSettings()` from inside itself; here the host pushes them in with
/// [`set_settings`] whenever config.json changes, which is the same thing said
/// in the direction a Rust module can be tested in.
///
/// The defaults are config.ts's defaults, field for field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `addSpaceAfter`. Default true.
    pub add_space_after: bool,
    /// `pressEnterAfter`. Default false.
    pub press_enter_after: bool,
    /// `desktopNotification`. Default false.
    pub desktop_notification: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { add_space_after: true, press_enter_after: false, desktop_notification: false }
    }
}

/// Everything session finalisation asks the caller to do, in one value.
///
/// ORDER MATTERS AND IT IS THIS ONE: `delivery`, then `backspace`, then `enter`,
/// then `notification`. Backspace before Enter — the trailing space is removed
/// from the line that is about to be submitted, not from the empty line after
/// it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FinishAction {
    /// Clipboard or popup text in those modes. `Nothing` in insert mode, where
    /// the text was already typed segment by segment as it arrived.
    pub delivery: Delivery,
    /// Press Backspace once. Insert mode, when the person does not want the
    /// trailing space every injected segment carries.
    pub backspace: bool,
    /// Press Enter once. Insert mode, when "press Enter after" is on.
    pub enter: bool,
    /// The notification body, already trimmed and truncated. `None` when the
    /// setting is off, when the session had no content, or on a platform with no
    /// notifications. Title is [`NOTIFICATION_TITLE`] and it is silent — the
    /// renderer owns the sounds.
    pub notification: Option<String>,
}

/// What a discarded session leaves behind for the caller to clean up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discarded {
    /// Characters this session actually put into someone's document.
    pub typed: usize,
    /// The mode the session ran under.
    pub mode: String,
    /// Whether there was anything but whitespace in the buffer.
    pub had_content: bool,
}

/// `new Notification({ title: 'SpaleVoice', ... })`.
pub const NOTIFICATION_TITLE: &str = "SpaleVoice";

/// Electron's `Notification.isSupported()`.
///
/// True on Windows, where the app runs and toasts always exist. The stub keeps
/// the module — and its tests — building on a machine that is not the target,
/// and answers the way `isSupported()` would there: no notification at all,
/// rather than a `FinishAction` asking for one nothing can show.
#[cfg(windows)]
pub fn notifications_supported() -> bool {
    true
}

#[cfg(not(windows))]
pub fn notifications_supported() -> bool {
    false
}

// ─── The session ─────────────────────────────────────────────────────────────

struct State {
    settings: Settings,
    buf: String,
    mode: String,
    /// True before any session begins.
    ended_since_last_segment: bool,
    /// Characters this session has actually put into someone's document.
    /// Counted from what injection reports it typed, never from the length of
    /// the text we handed it — the two differ, and a cancel that backspaces the
    /// wrong number eats a word of the person's own writing.
    typed: usize,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(State {
            settings: Settings::default(),
            buf: String::new(),
            mode: MODE_INSERT.to_string(),
            ended_since_last_segment: true,
            typed: 0,
        })
    })
}

pub const MODE_INSERT: &str = "insert";
pub const MODE_CLIPBOARD: &str = "clipboard";
pub const MODE_POPUP: &str = "popup";

/// Hand this module the current "Output behavior" settings. Call it at startup
/// and on every settings change; until then the config.ts defaults apply.
pub fn set_settings(s: Settings) {
    state().lock().unwrap_or_else(|e| e.into_inner()).settings = s;
}

/// What this module currently believes the settings are.
pub fn settings() -> Settings {
    state().lock().unwrap_or_else(|e| e.into_inner()).settings.clone()
}

/// Append one recognised segment to the session buffer, and say what should
/// happen to it.
///
/// In insert mode that is [`Delivery::Inject`] — the segment is typed
/// immediately, streaming, and the caller feeds the result back through
/// [`record_injected`] so a cancel knows how much to take out. In clipboard and
/// popup modes it only buffers and returns [`Delivery::Nothing`]; nothing is
/// typed until the session ends.
///
/// `mode` is `settings.outputMode` as it stands right now, and it is read ONLY
/// when a new session begins — the first segment after a finalize. Changing the
/// output mode halfway through a dictation does not move the words already typed
/// into someone's document into a popup.
pub fn segment(text: &str, mode: &str) -> Delivery {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());

    // A new session started (first segment after a finalize): start fresh.
    if st.ended_since_last_segment {
        st.buf.clear();
        st.typed = 0;
        st.mode = mode.to_string();
        st.ended_since_last_segment = false;
    }

    st.buf.push_str(text);

    if st.mode == MODE_INSERT {
        // Unchanged legacy path: type this segment right now.
        return Delivery::Inject(text.to_string());
    }
    // clipboard / popup: buffer only, do not type.
    Delivery::Nothing
}

/// Record what an injection actually put into the document, in characters.
///
/// Call it only when the injection succeeded, with the count injection itself
/// reported. NOT with the length of the text handed to it: injection normalises
/// what it types, so the two differ, and a cancel that backspaces the longer of
/// the two eats a word of the person's own writing.
pub fn record_injected(typed: usize) {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    st.typed += typed;
}

/// Throw the session away instead of finalizing it: none of the mode-specific
/// output runs, no notification, no history. Reports how many characters were
/// already typed into the document, so the caller can take them back out — zero
/// in clipboard and popup modes, where nothing was ever written.
pub fn discard() -> Discarded {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    let out = Discarded {
        typed: st.typed,
        mode: st.mode.clone(),
        had_content: !js_is_blank(&st.buf),
    };
    st.buf.clear();
    st.typed = 0;
    st.ended_since_last_segment = true;
    out
}

/// Finalize the current dictation session: work out the mode-specific output and
/// the optional desktop notification, then reset the buffer for the next
/// session.
///
/// The mode applied is the one THIS SESSION RAN UNDER, not the one settings hold
/// now. `mode` is the current setting and is used only when no session is in
/// flight — where the buffer is empty and the answer is "do nothing" whichever
/// mode it is.
///
/// The buffer is reset whatever the answer, exactly as the TypeScript's `finally`
/// did: a session that produced nothing still has to be out of the way before
/// the next one starts.
pub fn finish(mode: &str) -> FinishAction {
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    let s = st.settings.clone();
    let session_mode =
        if st.ended_since_last_segment { mode.to_string() } else { st.mode.clone() };
    let buf = std::mem::take(&mut st.buf);
    let had_content = !js_is_blank(&buf);

    let mut action = FinishAction::default();

    if session_mode == MODE_INSERT {
        if had_content {
            // Each injected segment carries a single trailing space (legacy). If
            // the user does NOT want a trailing space, remove the last one with
            // Backspace.
            action.backspace = !s.add_space_after;
            action.enter = s.press_enter_after;
        }
    } else if session_mode == MODE_CLIPBOARD {
        if had_content {
            action.delivery = Delivery::Clipboard(trailing_space_applied(&buf, s.add_space_after));
        }
    } else if session_mode == MODE_POPUP {
        if had_content {
            action.delivery = Delivery::Popup(trailing_space_applied(&buf, s.add_space_after));
        }
    } else if had_content {
        // Not in the TypeScript, and it changes nothing the person sees: the
        // if/else chain there simply fell through, so a mode string nobody
        // recognises — a hand-edited config.json, a setting from a newer build —
        // silently drops a whole dictation. A transcript that vanishes with
        // nothing in the log is the one failure that cannot be debugged.
        crate::logline(&format!(
            "[output] unknown output mode {session_mode:?} — {} characters buffered and delivered nowhere",
            buf.chars().count()
        ));
    }

    if had_content && s.desktop_notification {
        action.notification = transcript_notification(&buf);
    }

    // Reset for the next session no matter what happened above.
    st.typed = 0;
    st.ended_since_last_segment = true;

    action
}

/// The trailing space every injected segment carries, kept or removed. Insert
/// mode takes it back with a Backspace because the words are already in
/// somebody's document; clipboard and popup have the text in hand and trim it.
fn trailing_space_applied(buf: &str, add_space_after: bool) -> String {
    if add_space_after {
        buf.to_string()
    } else {
        js_trim_end(buf).to_string()
    }
}

/// The notification body, or `None` where notifications do not exist.
///
/// Built from the RAW buffer, so the trailing space setting does not change what
/// is shown — it is trimmed for display either way.
fn transcript_notification(transcript: &str) -> Option<String> {
    if !notifications_supported() {
        return None;
    }
    Some(truncate(js_trim(transcript), 140))
}

/// `text.slice(0, max - 1).trimEnd() + '…'`, so the result is never longer than
/// `max`.
///
/// DIVERGENCE: JavaScript counts UTF-16 code units and this counts characters,
/// so a transcript containing an astral character (an emoji, which Whisper does
/// occasionally produce) is cut at a slightly different place. Every ordinary
/// transcript — Serbian Latin diacritics included, all of which are BMP — cuts
/// identically. Counting characters is also what keeps this from splitting a
/// surrogate pair in half, which is what the UTF-16 version can do.
fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", js_trim_end(&head))
}

/// JavaScript's WhiteSpace ∪ LineTerminator ∪ U+FEFF — what `trim()` removes.
///
/// Not `char::is_whitespace` on its own: that is the Unicode White_Space
/// property, which is the same set except that it includes U+0085 (NEL), which
/// JavaScript keeps, and excludes U+FEFF, which JavaScript strips. Both would
/// only ever show up at the edge of a transcript, which is precisely where this
/// is looking.
fn is_js_space(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

/// `String.prototype.trimEnd()`.
fn js_trim_end(s: &str) -> &str {
    s.trim_end_matches(is_js_space)
}

/// `String.prototype.trim()`.
fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// `!buf.trim()` — the "did this session produce anything" test. A buffer of
/// nothing but spaces is not content, and treating it as content is what would
/// send a Backspace into a document this session never wrote a word into.
fn js_is_blank(s: &str) -> bool {
    js_trim(s).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::MutexGuard;

    /// The session buffer is one global, the way the TypeScript module's was, so
    /// tests take turns with it. Poisoning is recovered from rather than
    /// propagated: one failing assertion should fail one test, not every test
    /// that runs after it.
    static TURN: Mutex<()> = Mutex::new(());

    fn fresh(s: Settings) -> MutexGuard<'static, ()> {
        let g = TURN.lock().unwrap_or_else(|e| e.into_inner());
        reset(s);
        g
    }

    /// Start another session WITHOUT taking the turn again.
    ///
    /// `TURN` is a plain `std::sync::Mutex`, which is NOT reentrant: a test that
    /// called `fresh()` a second time while its first guard was still alive
    /// deadlocked against itself, on its own thread, forever. Three tests here
    /// examine the same behaviour across the three output modes and each opened
    /// three sessions, so the suite hung on the first of them and every test
    /// after it never ran.
    fn reset(s: Settings) {
        discard();
        set_settings(s);
    }

    fn defaults() -> Settings {
        Settings::default()
    }

    #[test]
    fn the_config_defaults_are_the_ones_config_ts_ships() {
        let s = Settings::default();
        assert!(s.add_space_after, "addSpaceAfter: true");
        assert!(!s.press_enter_after, "pressEnterAfter: false");
        assert!(!s.desktop_notification, "desktopNotification: false");
    }

    #[test]
    fn insert_mode_types_every_segment_as_it_arrives_and_finalises_with_keys_not_text() {
        let _t = fresh(defaults());
        assert_eq!(segment("hello ", MODE_INSERT), Delivery::Inject("hello ".into()));
        assert_eq!(segment("world ", MODE_INSERT), Delivery::Inject("world ".into()));
        let a = finish(MODE_INSERT);
        // The words are already in the document; finalising must not put them
        // there a second time.
        assert_eq!(a.delivery, Delivery::Nothing);
        assert!(!a.backspace, "addSpaceAfter is on, so the space stays");
        assert!(!a.enter);
    }

    #[test]
    fn clipboard_and_popup_buffer_the_whole_transcript_and_type_nothing_until_the_end() {
        let _t = fresh(defaults());
        assert_eq!(segment("one ", MODE_CLIPBOARD), Delivery::Nothing);
        assert_eq!(segment("two ", MODE_CLIPBOARD), Delivery::Nothing);
        assert_eq!(finish(MODE_CLIPBOARD).delivery, Delivery::Clipboard("one two ".into()));

        reset(defaults());
        assert_eq!(segment("one ", MODE_POPUP), Delivery::Nothing);
        assert_eq!(segment("two ", MODE_POPUP), Delivery::Nothing);
        assert_eq!(finish(MODE_POPUP).delivery, Delivery::Popup("one two ".into()));
    }

    #[test]
    fn a_trailing_space_the_person_did_not_ask_for_is_backspaced_in_insert_and_trimmed_elsewhere() {
        let no_space = Settings { add_space_after: false, ..defaults() };

        let _t = fresh(no_space.clone());
        segment("typed ", MODE_INSERT);
        let a = finish(MODE_INSERT);
        assert!(a.backspace, "one Backspace takes back the segment's trailing space");
        assert_eq!(a.delivery, Delivery::Nothing);

        // Nothing has been typed in the other two modes, so there is nothing to
        // backspace: the text is still in hand and gets trimmed instead.
        reset(no_space.clone());
        segment("copied ", MODE_CLIPBOARD);
        let a = finish(MODE_CLIPBOARD);
        assert!(!a.backspace, "a Backspace here would eat the person's own writing");
        assert_eq!(a.delivery, Delivery::Clipboard("copied".into()));

        reset(no_space);
        segment("shown ", MODE_POPUP);
        let a = finish(MODE_POPUP);
        assert!(!a.backspace);
        assert_eq!(a.delivery, Delivery::Popup("shown".into()));
    }

    #[test]
    fn the_backspace_comes_before_the_enter_when_both_are_asked_for() {
        let _t = fresh(Settings {
            add_space_after: false,
            press_enter_after: true,
            desktop_notification: false,
        });
        segment("send this ", MODE_INSERT);
        let a = finish(MODE_INSERT);
        // Both, and the field order of FinishAction is the order they are sent:
        // trim the line, then submit it.
        assert!(a.backspace);
        assert!(a.enter);
    }

    #[test]
    fn a_session_of_nothing_but_whitespace_finalises_without_touching_the_document() {
        let _t = fresh(Settings {
            add_space_after: false,
            press_enter_after: true,
            desktop_notification: true,
        });
        segment("   ", MODE_INSERT);
        let a = finish(MODE_INSERT);
        // No content means no Backspace into text this session never wrote, no
        // Enter submitting somebody else's line, and no notification of nothing.
        assert!(!a.backspace);
        assert!(!a.enter);
        assert_eq!(a.delivery, Delivery::Nothing);
        assert_eq!(a.notification, None);
    }

    #[test]
    fn an_empty_session_writes_nothing_to_the_clipboard_and_leaves_what_was_there() {
        let _t = fresh(defaults());
        let a = finish(MODE_CLIPBOARD);
        assert_eq!(a.delivery, Delivery::Nothing, "an empty transcript must not clear the clipboard");
    }

    #[test]
    fn a_stale_buffer_can_never_leak_into_the_next_dictation() {
        let _t = fresh(defaults());
        segment("first session ", MODE_CLIPBOARD);
        assert_eq!(finish(MODE_CLIPBOARD).delivery, Delivery::Clipboard("first session ".into()));

        segment("second session ", MODE_CLIPBOARD);
        assert_eq!(
            finish(MODE_CLIPBOARD).delivery,
            Delivery::Clipboard("second session ".into()),
            "the first session's words must not be pasted again"
        );
    }

    #[test]
    fn a_discarded_session_leaves_nothing_behind_for_the_next_one() {
        let _t = fresh(defaults());
        segment("abandoned ", MODE_CLIPBOARD);
        let d = discard();
        assert!(d.had_content);
        segment("fresh ", MODE_CLIPBOARD);
        assert_eq!(finish(MODE_CLIPBOARD).delivery, Delivery::Clipboard("fresh ".into()));
    }

    #[test]
    fn the_mode_is_the_one_the_session_started_under_not_the_one_settings_hold_at_the_end() {
        let _t = fresh(defaults());
        segment("already typed ", MODE_INSERT);
        // The person opens Settings mid-dictation and switches to popup.
        assert_eq!(
            segment("and this too ", MODE_POPUP),
            Delivery::Inject("and this too ".into()),
            "a mid-session mode change does not stop the streaming"
        );
        let a = finish(MODE_POPUP);
        assert_eq!(
            a.delivery,
            Delivery::Nothing,
            "words already in the document do not also open a popup"
        );
    }

    #[test]
    fn a_cancel_takes_back_what_injection_said_it_typed_not_the_length_of_the_text() {
        let _t = fresh(defaults());
        segment("naïve  text ", MODE_INSERT); // 12 characters handed over
        record_injected(11); // injection normalised it and typed 11
        let d = discard();
        assert_eq!(d.typed, 11, "backspacing 12 would eat a character of their own writing");
        assert_eq!(d.mode, MODE_INSERT);
        assert!(d.had_content);
    }

    #[test]
    fn a_cancel_in_clipboard_or_popup_mode_takes_nothing_back_because_nothing_was_written() {
        let _t = fresh(defaults());
        segment("buffered only ", MODE_CLIPBOARD);
        let d = discard();
        assert_eq!(d.typed, 0);
        assert_eq!(d.mode, MODE_CLIPBOARD);
        assert!(d.had_content, "there was a transcript, it just never reached a document");
    }

    #[test]
    fn finishing_clears_the_typed_count_so_a_later_cancel_backspaces_nothing() {
        let _t = fresh(defaults());
        segment("done ", MODE_INSERT);
        record_injected(5);
        finish(MODE_INSERT);
        let d = discard();
        assert_eq!(d.typed, 0, "a cancel after a finish must not chew through finished text");
        assert!(!d.had_content);
    }

    #[test]
    fn the_notification_shows_the_transcript_whatever_the_trailing_space_setting_says() {
        let _t = fresh(Settings { desktop_notification: true, ..defaults() });
        segment("with a space ", MODE_INSERT);
        let with = finish(MODE_INSERT).notification;

        reset(Settings {
            add_space_after: false,
            press_enter_after: false,
            desktop_notification: true,
        });
        segment("with a space ", MODE_INSERT);
        let without = finish(MODE_INSERT).notification;

        assert_eq!(with, without, "the body is built from the raw buffer and trimmed either way");
        assert_eq!(with.is_some(), notifications_supported());
        if let Some(body) = with {
            assert_eq!(body, "with a space");
        }
    }

    #[test]
    fn no_notification_is_asked_for_when_the_setting_is_off() {
        let _t = fresh(defaults());
        segment("quiet ", MODE_POPUP);
        assert_eq!(finish(MODE_POPUP).notification, None);
    }

    #[test]
    fn a_long_transcript_is_cut_to_one_hundred_and_forty_and_says_it_was_cut() {
        let long = "word ".repeat(60); // 300 characters
        let cut = truncate(&long, 140);
        assert_eq!(cut.chars().count(), 140, "139 characters plus the ellipsis");
        assert!(cut.ends_with('…'));
        // The trailing space before the ellipsis is trimmed, so it does not read
        // as "word …".
        assert!(cut.ends_with("word…"), "{cut}");
    }

    #[test]
    fn a_transcript_that_fits_is_left_exactly_as_it_is() {
        assert_eq!(truncate("short enough", 140), "short enough");
        // Exactly at the limit is still untouched — the cut is at `> max`.
        let exact = "x".repeat(140);
        assert_eq!(truncate(&exact, 140), exact);
        assert_eq!(truncate(&"x".repeat(141), 140).chars().count(), 140);
    }

    #[test]
    fn trimming_removes_what_javascript_removes_and_keeps_what_it_keeps() {
        // A non-breaking space and a zero-width no-break space are whitespace to
        // JavaScript's trim, so a transcript ending in one is still trimmed.
        assert_eq!(js_trim_end("text\u{a0}\u{feff} "), "text");
        // U+0085 is not, and a buffer holding only it is not blank.
        assert_eq!(js_trim_end("text\u{85}"), "text\u{85}");
        assert!(!js_is_blank("\u{85}"));
        assert!(js_is_blank(" \t\n\u{a0}\u{feff}"));
        assert!(!js_is_blank(" a "));
    }

    #[test]
    fn an_unrecognised_output_mode_buffers_the_transcript_and_delivers_it_nowhere() {
        let _t = fresh(Settings { desktop_notification: true, ..defaults() });
        // A hand-edited config.json, or a setting written by a newer build.
        assert_eq!(segment("into the void ", "teleport"), Delivery::Nothing);
        let a = finish("teleport");
        assert_eq!(a.delivery, Delivery::Nothing);
        assert!(!a.backspace);
        assert!(!a.enter);
        // The notification still fires, because it sits outside the mode chain —
        // odd, and it is what the TypeScript does.
        assert_eq!(a.notification.is_some(), notifications_supported());
    }

    #[test]
    fn finishing_a_session_that_never_started_asks_for_nothing_at_all() {
        let _t = fresh(Settings {
            add_space_after: false,
            press_enter_after: true,
            desktop_notification: true,
        });
        let a = finish(MODE_INSERT);
        assert_eq!(a, FinishAction::default());
    }
}
