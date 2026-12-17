//! Every payload that crosses the bridge, in one file.
//!
//! This is `src/shared/types.ts`. Over there it is the one import both halves of
//! the app share, so main and the renderer cannot disagree about what a message
//! looks like. Here it does the same job across a language boundary, where
//! nothing checks it for us — the renderer is the Electron one, unchanged, and
//! it will not be recompiled against these structs.
//!
//! THE WIRE STRINGS ARE THE CONTRACT. The renderer reads `cfg.missingKey`,
//! `s.hotkeyToggleRecord`, `report.kind`. A field that goes out as `mic_id` is
//! not a renamed field, it is a MISSING one: `undefined` in a component that has
//! no branch for it, and no error anywhere. So every struct carries
//! `rename_all = "camelCase"` (or an explicit rename), and every string union is
//! an enum whose serialised form is the TypeScript literal, character for
//! character.
//!
//! SOME OF THOSE UNIONS ARE CONCATENATED INTO TRANSLATION KEYS (the settings
//! hints, `settings.output.hint.${mode}` and the like), which is why "character
//! for character" is not pedantry: a misspelt variant renders its own key.
//!
//! ABSENT IS NOT NULL. TypeScript's `x?: T` and `x: T | null` are different
//! wires: `JSON.stringify` drops an undefined key entirely, and the renderer
//! branches on `x === undefined` in some places and `x === null` in others. So
//! `x?: T` is `Option<T>` WITH `skip_serializing_if`, and `x: T | null` is
//! `Option<T>` WITHOUT it — the second one has to write `null` and be there.
//!
//! `UserSettings` also carries the DEFAULTS, which live in `src/main/config.ts`
//! (`DEFAULT_SETTINGS`) rather than in types.ts. They are here because the
//! `Default` impl is here, and because config.json is read and written by both
//! builds: a default that drifts is a preference that silently changes the first
//! time somebody opens this build.

// Nothing in this file RUNS. It is the shape of what crosses the bridge, and
// most of it is referenced only by the renderer on the other side of the wire,
// which the compiler cannot see. Without this the port's own warning output is
// fifty "never constructed" lines with a real one hiding among them.
#![allow(dead_code)]

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

// ─── How a number is written ─────────────────────────────────────────────────

/// `JSON.stringify` never writes `1.0`.
///
/// A JS number that happens to be whole prints as `1`, `0`, `1755000000000`.
/// serde_json's f64 prints `1.0`, `0.0`, `1755000000000.0`. Both parse back to
/// the same value, so nothing breaks loudly — but config.json, usage.json and
/// history.json are read and written by BOTH builds, and a file that changes
/// shape every time the other one touches it makes any diff between them
/// useless. This keeps the bytes the same.
///
/// Non-finite goes through as it is: serde_json writes `null` for NaN and
/// infinity, which is exactly what `JSON.stringify` does with them.
fn js_number<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    // 2^53, past which an f64 no longer holds every whole number and the i64
    // detour would print something that is not the value we were given.
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

/// The same, for a field that may not be there at all.
fn js_number_opt<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(n) => js_number(n, s),
        None => s.serialize_none(),
    }
}

// ─── Dictation ───────────────────────────────────────────────────────────────

/// Visual state of the floating bubble + engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VoiceBubbleState {
    Idle,
    Recording,
    Processing,
    Success,
    Error,
}

/// The dictation language. `sr-en` = auto-detect (let the model decide), and
/// the hyphen is part of the value; anything else is the ISO code of a
/// language some model hears (`src/shared/languages.json`), sent to the model
/// as a hint for higher precision.
///
/// It was an enum of four. It is a checked string now because the list is
/// data — a hundred languages, read from the same file as the window — and a
/// value that is not on it does not deserialize, exactly as a fifth variant
/// would not have.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct DictationLang(std::borrow::Cow<'static, str>);

impl DictationLang {
    pub const AUTO: DictationLang = DictationLang(std::borrow::Cow::Borrowed("sr-en"));
    pub const SR: DictationLang = DictationLang(std::borrow::Cow::Borrowed("sr"));
    pub const EN: DictationLang = DictationLang(std::borrow::Cow::Borrowed("en"));
    pub const ZH: DictationLang = DictationLang(std::borrow::Cow::Borrowed("zh"));

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for DictationLang {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if crate::langs::is_valid(&s) {
            Ok(DictationLang(std::borrow::Cow::Owned(s)))
        } else {
            Err(serde::de::Error::custom(format!("not a dictation language: {s:?}")))
        }
    }
}

/// What the provider says a call cost, when it reports it. Most report no cost
/// at all, and then both fields are absent.
///
/// The inline object on `TranscribeResult.usage`, and the argument
/// `recordUsage()` takes — the same shape on purpose, so a provider reply can be
/// handed straight to the counter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TranscribeUsage {
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "js_number_opt")]
    pub seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "js_number_opt")]
    pub cost: Option<f64>,
}

/// Result of a transcription round-trip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TranscribeResult {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<TranscribeUsage>,
}

/// Running spend and volume. Transcription is billed per minute of audio, so
/// without this the only way to know what dictation costs is to open the
/// provider's dashboard. Counting starts at `since` and is resettable.
///
/// Every field defaults to zero on the way in, because `usage-service.ts` reads
/// this file through `num(v, 0)`: a truncated or partial usage.json costs
/// somebody their counter, not their launch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageStats {
    /// Epoch ms. Zero means "never started"; the caller substitutes `Date.now()`
    /// exactly as `load()` does with `num(raw.since) || Date.now()`.
    pub since: i64,
    /// API calls made.
    pub segments: i64,
    /// Audio seconds sent.
    #[serde(serialize_with = "js_number")]
    pub seconds: f64,
    /// USD, summed from the provider's own figure. Never estimated from a price
    /// table — a wrong number shown confidently is worse than no number.
    #[serde(serialize_with = "js_number")]
    pub cost: f64,
    /// Characters of text produced.
    pub chars: i64,
}

/// Result of a text-injection attempt.
///
/// `inject.rs` has its own `InjectResult` for the injector's internals; this is
/// the shape that reaches the renderer. They hold the same three answers, and
/// `typed` is the one that matters most on this side.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InjectResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// How many characters actually reached the field. NOT the length of the
    /// text handed in — injection normalises and collapses whitespace first —
    /// and it is the only honest number to count backspaces from when a
    /// dictation is cancelled and has to be taken back out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<i64>,
}

/// State pushed engine→main→bubble.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VoiceState {
    pub state: VoiceBubbleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// ─── Which vendor a model means ──────────────────────────────────────────────
//
// `src/shared/models.ts`, re-exported by types.ts. The rule lives in one place
// because three have to agree and cannot import each other: the transcription
// client picks the endpoint and the key, the config layer decides whether this
// copy can record at all, and the settings window decides which key box to warn
// about.

/// Where the audio for this model goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelProvider {
    /// Never leaves the machine. No key, no request, no cost.
    #[serde(rename = "local")]
    Local,
    /// A separate vendor with a separate key, selected by the MODEL rather
    /// than the base URL.
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    /// The person's own server, at the address they entered. It speaks OpenAI's
    /// transcription API; a key is optional.
    #[serde(rename = "server")]
    Server,
    /// OpenAI, or anything OpenAI-compatible at `OPENAI_BASE_URL`.
    #[serde(rename = "openai")]
    OpenAi,
}

/// What a copy is still missing before the selected model could run.
///
/// The TypeScript type is `'openai' | 'elevenlabs' | 'server' | null`, so it is
/// always `Option<MissingKey>` on a payload — and `None` writes `null`, never
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MissingKey {
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "elevenlabs")]
    ElevenLabs,
    /// Not a key: the person's own server has no address yet.
    #[serde(rename = "server")]
    Server,
}

/// Public, secret-free config snapshot the renderer is allowed to see. The raw
/// API key NEVER crosses the bridge — only `hasKey`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicConfig {
    pub has_key: bool,
    /// ElevenLabs is a separate vendor with a separate key — a Scribe model is
    /// unusable without it even when the OpenAI key is set.
    pub has_eleven_key: bool,
    /// The person's own server has an address. The address itself is a setting.
    pub has_server: bool,
    /// A key is saved for that server. Optional.
    pub has_server_key: bool,
    /// What the SELECTED model still needs, or null when it can run.
    ///
    /// The engine has to ask this rather than work it out from `hasKey`, which
    /// is what it used to do: it refused to open the microphone without an
    /// OpenAI key, so Scribe was unreachable for anyone who had pasted an
    /// ElevenLabs key instead, and a model running entirely on the person's own
    /// computer was gated behind paying a vendor. Main knows the model and both
    /// keys; nobody else has to guess.
    ///
    /// Null is a value here, not an absence: the renderer tests
    /// `missingKey === 'openai'`, and a key that is not on the object at all
    /// would read the same as one that is null only by accident.
    pub missing_key: Option<MissingKey>,
    pub model: String,
    pub hotkey: String,
    pub lang: DictationLang,
    pub mic_id: String,
}

/// The window-role query param: `?role=engine|bubble|settings|popup|splash|…`
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowRole {
    Engine,
    Bubble,
    Settings,
    Popup,
    Splash,
    Onboarding,
}

impl WindowRole {
    /// The value the URL carries and the shim in `bridge.rs` matches on.
    ///
    /// Every role is listed there EXPLICITLY, and one that is missing falls
    /// through to `engine` — a second microphone recorder in a window that was
    /// meant to be showing settings. This is the same list, and the test below
    /// checks the two still agree.
    pub fn as_str(self) -> &'static str {
        match self {
            WindowRole::Engine => "engine",
            WindowRole::Bubble => "bubble",
            WindowRole::Settings => "settings",
            WindowRole::Popup => "popup",
            WindowRole::Splash => "splash",
            WindowRole::Onboarding => "onboarding",
        }
    }
}

/// What the launch splash is waiting on. Reported honestly — it never shows
/// progress the app hasn't actually made.
///   * `boot` — main is up, the engine renderer created but not loaded
///   * `engine` — the engine renderer has mounted and owns the microphone
///   * `ready` — everything is wired
///   * `dismiss` — the window is being torn down; play the exit now
///
/// `ready` and `dismiss` are separate because they are hundreds of milliseconds
/// apart: the engine typically reports ready at ~250 ms but the splash is held
/// to MIN_VISIBLE_MS. Collapsing them makes the plate fade out early and then
/// sit there invisible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplashPhase {
    Boot,
    Engine,
    Ready,
    Dismiss,
}

// ─── User settings (premium utility) ─────────────────────────────────────────
//
// The full, secret-free preference tree persisted to <userData>/config.json.
// UserSettings is the MASTER; PublicConfig above is a lightweight projection of
// it (+ hasKey) that the engine/bubble windows consume.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    System,
    Light,
    Dark,
}

/// `toggle` = click once / click again · `hold` = hold to talk.
///
/// There is deliberately no `ptt`: true global push-to-talk needs a native
/// key-up hook Electron's `globalShortcut` cannot provide, and the old `ptt`
/// option silently behaved like `hold`. A control that lies about what it does
/// is worse than one that isn't there. A config.json still carrying `ptt` is
/// folded onto `hold` when it is read — see `UserSettings`' deserializer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordingMode {
    Toggle,
    Hold,
}

/// VAD trigger sensitivity. Low = only clear speech opens a segment (noisy
/// room); High = a quiet voice or a distant mic still registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MicSensitivity {
    Low,
    Medium,
    High,
}

/// How hard the app cleans the room out of the audio before the model hears it.
/// This is SpaleVoice's own spectral denoiser, not the browser's — the browser
/// chain is tuned to make a phone call intelligible and measurably costs
/// recognition accuracy, which is why it is no longer offered.
///   * `off` — raw. Correct in a quiet room, and the best a model can be given.
///   * `light` — gentle subtraction. Removes steady hum, fans and hiss; a clean
///     recording comes out of it essentially unchanged.
///   * `strong` — for a genuinely noisy room. Takes more of the noise and, with
///     it, a little of the quietest speech.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseSuppression {
    Off,
    Light,
    Strong,
}

/// What happens with the transcript: type it in / copy it / show a popup first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputMode {
    Insert,
    Clipboard,
    Popup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CloudPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Custom,
}

/// Which monitor the bubble lives on.
///
/// * `Primary` — the main screen, whichever one Windows currently calls main.
/// * `Cursor` — wherever the mouse is at the moment it is placed.
/// * `Id(n)` — one specific display's id. Ids are not stable across reboots, so
///   `cloudDisplayKey` fingerprints the same monitor by geometry and is used
///   when the id no longer resolves.
///
/// A union of two literals and a number, so it is written by hand rather than
/// derived: `"primary"` and `"cursor"` are strings on the wire and an id is a
/// bare number, with no tag around either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudDisplay {
    Primary,
    Cursor,
    Id(i64),
}

impl Serialize for CloudDisplay {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            CloudDisplay::Primary => s.serialize_str("primary"),
            CloudDisplay::Cursor => s.serialize_str("cursor"),
            // A whole number, the way `screen.getAllDisplays()` reports it.
            CloudDisplay::Id(n) => s.serialize_i64(*n),
        }
    }
}

impl<'de> Deserialize<'de> for CloudDisplay {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(de)?;
        match &v {
            Value::String(s) if s == "primary" => Ok(CloudDisplay::Primary),
            Value::String(s) if s == "cursor" => Ok(CloudDisplay::Cursor),
            Value::Number(n) => n
                .as_i64()
                .map(CloudDisplay::Id)
                .ok_or_else(|| serde::de::Error::custom("a display id is a whole number")),
            // Anything else — a stringified id from an older build, a null, a
            // monitor written down before a reinstall — is refused here and
            // resolves to the main screen in `UserSettings`, rather than to
            // nowhere. That is what `migrate()` does with it.
            _ => Err(serde::de::Error::custom(
                "cloudDisplay is 'primary', 'cursor' or a display id",
            )),
        }
    }
}

/// Language of this app's own interface — separate from the dictation language,
/// which is about the audio. `src/shared/i18n.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiLang {
    En,
    Sr,
    Zh,
}

// ── The defaults ─────────────────────────────────────────────────────────────

/// OpenAI's current transcription model — more accurate than (and cheaper than)
/// the `gpt-4o-transcribe` it replaces. `config.ts` owns the one-time migration
/// that carries an install still sitting on a superseded default forward to it.
pub const DEFAULT_MODEL: &str = "gpt-transcribe";
pub const DEFAULT_HOTKEY: &str = "Control+Alt+K";

/// One saved transcription, kept in `<userData>/history.json` when
/// `saveHistory`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub text: String,
    /// An entry written before this field existed has no language on it.
    /// Auto-detect is the honest answer for one nobody recorded.
    #[serde(default = "history_lang")]
    pub lang: DictationLang,
    /// Epoch ms.
    pub ts: i64,
    #[serde(default)]
    pub chars: i64,
    // `id`, `text` and `ts` stay REQUIRED, which is `isEntry()` in
    // history-service.ts: a row without them is not an entry and is dropped
    // rather than repaired, exactly as the filter there drops it.
}

fn history_lang() -> DictationLang {
    DictationLang::AUTO
}

// ─── Local models ────────────────────────────────────────────────────────────

/// What this computer actually is, asked before offering to run a model on it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemCheck {
    pub platform: String,
    pub arch: String,
    pub cpu_name: String,
    pub cpu_cores: i64,
    #[serde(serialize_with = "js_number")]
    pub total_ram_gb: f64,
    #[serde(serialize_with = "js_number")]
    pub free_ram_gb: f64,
    /// Undefined when the filesystem would not say. Absent rather than zero:
    /// the panel treats "it would not say" as no obstacle and offers the
    /// download, where a zero would refuse every model on the list.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "js_number_opt"
    )]
    pub free_disk_gb: Option<f64>,
    pub models_dir: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadState {
    /// Whole percent, and never 100 until the file is actually in place —
    /// `local-model.ts` floors it and caps it at 99.
    pub percent: i64,
    pub received_bytes: i64,
    pub total_bytes: i64,
}

/// A model in the catalogue, with everything the panel needs to decide what to
/// offer: whether it is here, whether it is whole, and whether this machine
/// could run it if it were.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalModelInfo {
    pub id: String,
    pub name: String,
    pub bytes: i64,
    #[serde(serialize_with = "js_number")]
    pub min_ram_gb: f64,
    pub note: String,
    pub installed: bool,
    /// Set when the copy we found is not ours — already on the computer from a
    /// whisper checkout, the Python package, or a folder of weights. Shown, and
    /// never offered for deletion: it is not ours to remove.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foreign_path: Option<String>,
    /// Present but the wrong size — offered as a repair, not a download.
    pub damaged: bool,
    pub enough_ram: bool,
    pub enough_disk: bool,
    /// Null when nothing is downloading. Written, not omitted: the panel reads
    /// `row.state` to decide between a button and a progress bar.
    pub state: Option<ModelDownloadState>,
}

// ─── Displays ────────────────────────────────────────────────────────────────

/// Electron's `Rectangle`, in the screen coordinates the bubble is placed in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

/// One monitor, as the settings window needs to describe it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub id: i64,
    /// The monitor's own name where Windows supplies one. Internal panels often
    /// report an empty string, so the UI must never rely on this alone.
    pub label: String,
    pub primary: bool,
    pub internal: bool,
    pub bounds: Bounds,
    #[serde(serialize_with = "js_number")]
    pub scale_factor: f64,
}

// ─── The settings tree ───────────────────────────────────────────────────────

/// The full, secret-free preference tree persisted to `<userData>/config.json`.
///
/// FIELD ORDER IS THE ORDER `DEFAULT_SETTINGS` IS WRITTEN IN, not the order of
/// the TypeScript interface — the two differ, and it is the first one that
/// reaches disk. `migrate()` builds `{ ...DEFAULT_SETTINGS, ...persisted }`, so
/// `JSON.stringify` emits the defaults' insertion order, with `modelGeneration`
/// last because the migration adds it after the spread. Serde writes fields in
/// declaration order, so declaring them this way keeps config.json looking the
/// same whichever build last saved it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserSettings {
    // ── Voice input ──
    pub model: String,
    /// The person's own server: its address, and the model name it is asked
    /// for. Used only while the model is `own-server`.
    pub server_url: String,
    pub server_model: String,
    /// Which of `servers` the two above were copied from; empty for none.
    pub server_id: String,
    /// Every server the person saved, each under the name they gave it. The
    /// one in use is also in `serverUrl` / `serverModel`, which is what the
    /// transcription client reads. Keys are not here: they are in .env.
    pub servers: Vec<SavedServer>,
    pub language: DictationLang,
    pub mic_id: String,
    pub recording_mode: RecordingMode,
    pub remove_fillers: bool,
    /// Whether the built-in filler lists apply when `remove_fillers` is on.
    pub filler_stock: bool,
    /// The person's own filler words, removed wherever they stand.
    pub filler_words: Vec<String>,
    /// Keep the punctuation the model produced. Off strips it, for people who
    /// want bare words. (The model punctuates either way — this only decides
    /// whether we throw that away.)
    pub auto_punctuation: bool,
    /// Stop listening automatically after this many seconds of silence. 0 =
    /// never. In toggle mode you will eventually walk away with the mic still
    /// open.
    pub auto_stop_seconds: i64,

    // ── Accuracy ──
    /// Names, jargon and product words the model keeps mangling. Sent to the
    /// model as vocabulary biasing (a word list, not an instruction).
    pub custom_vocabulary: String,
    /// Feed the tail of the current session's transcript back as context, so the
    /// model sees continuity across VAD-split utterances.
    pub context_carryover: bool,
    /// How hard to clean the room out of the audio before it is uploaded. Off by
    /// default — a quiet room needs nothing, and nothing is what a model likes
    /// best. Replaced `micProcessing`, which only switched the BROWSER's
    /// call-tuned chain on and hurt accuracy whichever way it was set.
    pub noise_suppression: NoiseSuppression,
    /// How much energy it takes to open a segment. Raise it in a noisy room,
    /// lower it for a quiet voice or a far-away mic.
    pub mic_sensitivity: MicSensitivity,
    /// Take what this computer plays out of the microphone, where the browser
    /// engine can.
    pub remove_pc_sound: bool,

    // ── Floating cloud ──
    pub cloud_enabled: bool,
    pub cloud_always_on_top: bool,
    pub cloud_auto_hide: bool,
    /// UI scale, 0.75 … 1.5 (1 = current size).
    #[serde(serialize_with = "js_number")]
    pub cloud_size: f64,
    pub cloud_position: CloudPosition,
    /// Which monitor it lives on. Dragging the bubble to another screen writes
    /// this, so the pointer stays the authority and the setting only remembers.
    pub cloud_display: CloudDisplay,
    /// Geometry fingerprint — `"x,y,w,h"` — of the chosen monitor, so the same
    /// physical screen is found again after a reboot renumbers the displays.
    pub cloud_display_key: String,

    // ── Output behavior ──
    pub output_mode: OutputMode,
    pub press_enter_after: bool,
    pub add_space_after: bool,
    pub desktop_notification: bool,

    // ── Hotkeys ──
    // Each a list: an action can have several shortcuts, any of which does it.
    pub hotkey_toggle_record: Vec<String>,
    pub hotkey_toggle_cloud: Vec<String>,
    pub hotkey_pause_resume: Vec<String>,
    /// Throw away the dictation in progress. Unlike the other three this one is
    /// held ONLY while recording — it defaults to Escape, and a global Escape
    /// the rest of the time would eat every dialog the person tries to close.
    pub hotkey_cancel: Vec<String>,

    // ── History ──
    pub save_history: bool,

    // ── App behavior ──
    /// Language of this app's own interface — separate from the dictation
    /// language, which is about the audio.
    pub ui_language: UiLang,
    /// Whether the first-run screens have been completed. Not derived from "has
    /// a key": someone can skip the key and still not want to be walked through
    /// setup again every launch.
    pub onboarded: bool,
    pub theme: ThemePref,
    pub start_on_startup: bool,
    pub launch_minimized: bool,
    /// Show the launch splash. Suppressed anyway when launching minimized — an
    /// app that starts hidden in the tray has no business flashing a window.
    pub show_splash: bool,
    pub pause_on_fullscreen: bool,

    // ── Sound ──
    /// The chime when dictation opens, and its quieter twin when it closes.
    pub sound_on_record: bool,
    /// The chime when the text lands in the field.
    pub sound_on_insert: bool,
    /// How loud all of them are, 0.05–1. Independent of the two switches: this
    /// is the level, they are the on/off, and a slider that can reach silence
    /// would give the app two different ways to be quiet and no way to tell
    /// which one is in force.
    #[serde(serialize_with = "js_number")]
    pub sound_volume: f64,
    /// Which family of cue sounds. A plain String rather than an enum: the
    /// host never interprets it — it only carries it to the renderer, which
    /// owns the synthesis — and config.rs has already clamped it to a name
    /// the renderer knows.
    pub cue_sound: String,

    // ── Runtime (persisted) ──
    pub paused: bool,
    /// Internal: which generation of the default model this install has been
    /// carried to. Lets a new default reach users who never picked one.
    ///
    /// Absent on a fresh install — `DEFAULT_SETTINGS` does not carry it, and the
    /// first `migrate()` is what writes it. `loadSettings()` compares the key on
    /// disk with the one it computed and saves only when they differ, so a
    /// `modelGeneration: null` here would make every launch rewrite the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_generation: Option<i64>,

    /// Whatever else was in config.json.
    ///
    /// `{ ...DEFAULT_SETTINGS, ...persisted }` keeps every key it does not know
    /// about, and writes them all back. Two of them are load-bearing: the
    /// original flat prefs (`lang`, `hotkey`) that `migrate()` still reads, and
    /// `micProcessing`, which is how it decides whether somebody had asked for
    /// noise suppression before this setting existed. Dropping unknown keys on
    /// the way in would delete the answer before the question is asked.
    ///
    /// Not part of the TypeScript interface, and never sent to the renderer as a
    /// group — it flattens back out into the same object it came from.
    ///
    /// DIVERGENCE: they come back out at the END of the object and in sorted
    /// order, rather than in the positions they held. A flattened field
    /// serialises last and `serde_json::Map` is a BTreeMap. The content is
    /// identical; what moves is the order of keys nobody reads.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One server the person saved under Settings → Models.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedServer {
    pub id: String,
    /// What the person called it. Empty shows the address's host instead.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub model: String,
}

/// `DEFAULT_SETTINGS` from `src/main/config.ts`, value for value.
///
/// These are what a fresh install gets and what every unset key falls back to,
/// so a wrong one here is not a wrong default — it is a preference that changes
/// under somebody who never touched it.
impl Default for UserSettings {
    fn default() -> Self {
        UserSettings {
            // Voice input
            model: DEFAULT_MODEL.to_string(),
            server_url: String::new(),
            server_model: String::new(),
            server_id: String::new(),
            servers: Vec::new(),
            language: DictationLang::SR,
            mic_id: String::new(),
            recording_mode: RecordingMode::Toggle,
            remove_fillers: false,
            filler_stock: true,
            filler_words: Vec::new(),
            auto_punctuation: true,
            auto_stop_seconds: 0,
            // Accuracy
            custom_vocabulary: String::new(),
            context_carryover: true,
            noise_suppression: NoiseSuppression::Off,
            mic_sensitivity: MicSensitivity::Medium,
            remove_pc_sound: true,
            // Floating cloud
            cloud_enabled: true,
            cloud_always_on_top: true,
            cloud_auto_hide: false,
            cloud_size: 1.0,
            cloud_position: CloudPosition::Custom,
            // The main screen, until it is dragged somewhere else or a screen is
            // picked.
            cloud_display: CloudDisplay::Primary,
            cloud_display_key: String::new(),
            // Output behavior
            output_mode: OutputMode::Insert,
            press_enter_after: false,
            add_space_after: true,
            desktop_notification: false,
            // Hotkeys
            hotkey_toggle_record: vec![DEFAULT_HOTKEY.to_string()],
            hotkey_toggle_cloud: Vec::new(),
            hotkey_pause_resume: Vec::new(),
            hotkey_cancel: vec!["Escape".to_string()],
            // History
            save_history: true,
            // App behavior
            ui_language: UiLang::En,
            onboarded: false,
            theme: ThemePref::System,
            start_on_startup: false,
            launch_minimized: false,
            show_splash: true,
            pause_on_fullscreen: false,
            // Sound. On by default: the chime is the only confirmation that the
            // mic actually opened when the cue for it was a bubble tap or a mouse
            // button — i.e. exactly when the user is not looking at the bubble.
            // Settings > Sound turns either chime off and sets the level for both.
            sound_on_record: true,
            sound_on_insert: false,
            sound_volume: 0.8,
            cue_sound: "minimal".to_string(),
            // Runtime
            paused: false,
            model_generation: None,
            extra: Map::new(),
        }
    }
}

/// One key, if it is there and if it can be read.
///
/// A value this build cannot make sense of leaves the default in place instead
/// of failing the whole file. That is the important half: config.json is a
/// plain text file people do edit, and refusing to parse it would throw away
/// every OTHER preference on the way to reporting one bad line.
///
/// DIVERGENCE: the unreadable value itself does not survive. TypeScript's spread
/// keeps it on the object and writes it back, so a hand-typed
/// `"cloudSize": "big"` can sit in config.json for ever while the app quietly
/// runs at 1. Here the key is rewritten with the value actually in force.
/// Nothing ever reads the junk — both builds clamp past it — and a file that
/// agrees with the app is worth more than one that preserves a typo.
fn take<T: serde::de::DeserializeOwned>(raw: &mut Map<String, Value>, key: &str, slot: &mut T) {
    let Some(v) = raw.remove(key) else { return };
    if let Ok(x) = serde_json::from_value::<T>(v) {
        *slot = x;
    }
}

impl<'de> Deserialize<'de> for UserSettings {
    /// `{ ...DEFAULT_SETTINGS, ...persisted }`, one key at a time.
    ///
    /// Hand-written rather than derived because that spread is not what a derive
    /// does. It never fails: a missing key takes the default, an unreadable one
    /// takes the default, and anything this build has never heard of is kept
    /// verbatim so it survives being written back out.
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        let mut raw = match Value::deserialize(de)? {
            Value::Object(m) => m,
            // `(raw && typeof raw === 'object') ? raw : {}` — a config.json that
            // is not an object at all is no preferences at all.
            _ => Map::new(),
        };
        let mut s = UserSettings::default();

        take(&mut raw, "model", &mut s.model);
        take(&mut raw, "serverUrl", &mut s.server_url);
        take(&mut raw, "serverModel", &mut s.server_model);
        take(&mut raw, "serverId", &mut s.server_id);
        take(&mut raw, "servers", &mut s.servers);
        // Not `take`: a language no model hears is auto-detect, not the
        // default. `migrate()`'s `langs::is_valid` clamp lands on 'sr-en', and it
        // has to happen here — by the time the value is typed, the string that
        // failed is gone and nothing downstream can tell it apart from a key
        // that was never there.
        if let Some(v) = raw.remove("language") {
            s.language = serde_json::from_value::<DictationLang>(v).unwrap_or(DictationLang::AUTO);
        }
        take(&mut raw, "micId", &mut s.mic_id);
        // 'ptt' was removed: it advertised global push-to-talk but behaved like
        // hold. Anyone who picked it wanted press-and-hold, so that is where they
        // land — and the fold is here for the same reason as the language above.
        if let Some(v) = raw.remove("recordingMode") {
            s.recording_mode = match v.as_str() {
                Some("hold") | Some("ptt") => RecordingMode::Hold,
                _ => RecordingMode::Toggle,
            };
        }
        take(&mut raw, "removeFillers", &mut s.remove_fillers);
        take(&mut raw, "fillerStock", &mut s.filler_stock);
        take(&mut raw, "fillerWords", &mut s.filler_words);
        take(&mut raw, "autoPunctuation", &mut s.auto_punctuation);
        take(&mut raw, "autoStopSeconds", &mut s.auto_stop_seconds);

        take(&mut raw, "customVocabulary", &mut s.custom_vocabulary);
        take(&mut raw, "contextCarryover", &mut s.context_carryover);
        take(&mut raw, "noiseSuppression", &mut s.noise_suppression);
        take(&mut raw, "micSensitivity", &mut s.mic_sensitivity);
        take(&mut raw, "removePcSound", &mut s.remove_pc_sound);

        take(&mut raw, "cloudEnabled", &mut s.cloud_enabled);
        take(&mut raw, "cloudAlwaysOnTop", &mut s.cloud_always_on_top);
        take(&mut raw, "cloudAutoHide", &mut s.cloud_auto_hide);
        take(&mut raw, "cloudSize", &mut s.cloud_size);
        take(&mut raw, "cloudPosition", &mut s.cloud_position);
        take(&mut raw, "cloudDisplay", &mut s.cloud_display);
        take(&mut raw, "cloudDisplayKey", &mut s.cloud_display_key);

        take(&mut raw, "outputMode", &mut s.output_mode);
        take(&mut raw, "pressEnterAfter", &mut s.press_enter_after);
        take(&mut raw, "addSpaceAfter", &mut s.add_space_after);
        take(&mut raw, "desktopNotification", &mut s.desktop_notification);

        // Not `take`: a hotkey saved before an action could have several is one
        // string, and that string is a list of one, not a value to throw away.
        for (key, slot) in [
            ("hotkeyToggleRecord", &mut s.hotkey_toggle_record),
            ("hotkeyToggleCloud", &mut s.hotkey_toggle_cloud),
            ("hotkeyPauseResume", &mut s.hotkey_pause_resume),
            ("hotkeyCancel", &mut s.hotkey_cancel),
        ] {
            if let Some(list) = crate::hotkeys::accelerator_list(raw.remove(key).as_ref()) {
                *slot = list;
            }
        }

        take(&mut raw, "saveHistory", &mut s.save_history);

        take(&mut raw, "uiLanguage", &mut s.ui_language);
        take(&mut raw, "onboarded", &mut s.onboarded);
        take(&mut raw, "theme", &mut s.theme);
        take(&mut raw, "startOnStartup", &mut s.start_on_startup);
        take(&mut raw, "launchMinimized", &mut s.launch_minimized);
        take(&mut raw, "showSplash", &mut s.show_splash);
        take(&mut raw, "pauseOnFullscreen", &mut s.pause_on_fullscreen);

        take(&mut raw, "soundOnRecord", &mut s.sound_on_record);
        take(&mut raw, "soundOnInsert", &mut s.sound_on_insert);
        take(&mut raw, "soundVolume", &mut s.sound_volume);
        take(&mut raw, "cueSound", &mut s.cue_sound);

        take(&mut raw, "paused", &mut s.paused);
        take(&mut raw, "modelGeneration", &mut s.model_generation);

        // What is left is what this build does not know about. It is not
        // discarded: see the field's note — `micProcessing` and the legacy flat
        // prefs are read out of here by the migration, and everything else is
        // somebody's key that we have no business deleting.
        //
        // The RANGES are not checked here and must not be. Clamping soundVolume
        // to 0.05–1, cloudSize to 0.75–1.5 and autoStopSeconds to {0,3,5,10} is
        // `migrate()`'s job, and it is a decision about policy rather than about
        // shape. This file only refuses what typing would destroy on the way in.
        s.extra = raw;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(v: &impl Serialize) -> String {
        serde_json::to_string(v).expect("a payload must always serialise")
    }

    fn settings_from(s: &str) -> UserSettings {
        serde_json::from_str::<UserSettings>(s).expect("settings must never fail to parse")
    }

    #[test]
    fn the_defaults_are_the_ones_config_ts_ships() {
        let d = UserSettings::default();
        assert_eq!(d.model, "gpt-transcribe");
        // 'sr', NOT the 'sr-en' an invalid value falls back to. They are
        // different values and both are in config.ts.
        assert_eq!(d.language, DictationLang::SR);
        assert_eq!(d.recording_mode, RecordingMode::Toggle);
        assert!(!d.remove_fillers);
        assert!(d.auto_punctuation);
        assert_eq!(d.auto_stop_seconds, 0);
        assert!(d.context_carryover);
        assert_eq!(d.noise_suppression, NoiseSuppression::Off);
        assert_eq!(d.mic_sensitivity, MicSensitivity::Medium);
        assert!(d.cloud_enabled);
        assert!(d.cloud_always_on_top);
        assert!(!d.cloud_auto_hide);
        assert_eq!(d.cloud_size, 1.0);
        assert_eq!(d.cloud_position, CloudPosition::Custom);
        assert_eq!(d.cloud_display, CloudDisplay::Primary);
        assert_eq!(d.output_mode, OutputMode::Insert);
        assert!(!d.press_enter_after);
        assert!(d.add_space_after);
        assert!(!d.desktop_notification);
        assert_eq!(d.hotkey_toggle_record, vec!["Control+Alt+K"]);
        assert!(d.hotkey_toggle_cloud.is_empty());
        assert!(d.hotkey_pause_resume.is_empty());
        assert_eq!(d.hotkey_cancel, vec!["Escape"]);
        assert!(d.save_history);
        assert_eq!(d.ui_language, UiLang::En);
        assert!(!d.onboarded);
        assert_eq!(d.theme, ThemePref::System);
        assert!(!d.start_on_startup);
        assert!(!d.launch_minimized);
        assert!(d.show_splash);
        assert!(!d.pause_on_fullscreen);
        // The chime is on and the insert chime is off — the two are separate
        // switches and only one of them ships enabled.
        assert!(d.sound_on_record);
        assert!(!d.sound_on_insert);
        assert_eq!(d.sound_volume, 0.8);
        assert!(!d.paused);
        assert_eq!(d.model_generation, None);
    }

    #[test]
    fn the_settings_keys_are_the_names_the_renderer_reads() {
        let out = json(&UserSettings::default());
        for key in [
            "\"model\"",
            "\"language\"",
            "\"micId\"",
            "\"recordingMode\"",
            "\"autoStopSeconds\"",
            "\"customVocabulary\"",
            "\"contextCarryover\"",
            "\"noiseSuppression\"",
            "\"micSensitivity\"",
            "\"removePcSound\"",
            "\"cloudAlwaysOnTop\"",
            "\"cloudDisplayKey\"",
            "\"outputMode\"",
            "\"pressEnterAfter\"",
            "\"hotkeyToggleRecord\"",
            "\"hotkeyCancel\"",
            "\"uiLanguage\"",
            "\"pauseOnFullscreen\"",
            "\"soundVolume\"",
            "\"paused\"",
        ] {
            assert!(out.contains(key), "{key} is missing from {out}");
        }
        // The failure this guards against does not look like a failure: a
        // snake_case key is simply undefined in the settings window, and every
        // control bound to it silently shows its own fallback.
        for wrong in ["mic_id", "hotkey_toggle_record", "sound_volume", "ui_language"] {
            assert!(!out.contains(wrong), "{wrong} would reach the renderer as undefined");
        }
    }

    #[test]
    fn the_default_tree_survives_a_round_trip_through_json_unchanged() {
        let d = UserSettings::default();
        let back = settings_from(&json(&d));
        // Empty, and that is the assertion: a field this file writes but does
        // not read lands in `extra` instead of in its slot, and would be written
        // back twice.
        assert!(back.extra.is_empty(), "unread keys: {:?}", back.extra);
        assert_eq!(back, d);
    }

    /// Every key set to something that is NOT its default, so a field that is
    /// read into the wrong slot — or not read at all — changes the JSON on the
    /// way back out. Comparing the two as parsed values ignores key order and
    /// catches all of it.
    const A_FULLY_SET_CONFIG: &str = r#"{
      "model": "local-small",
      "serverUrl": "http://192.168.1.20:8000/v1",
      "serverModel": "large-v3",
      "serverId": "k3x9",
      "servers": [{ "id": "k3x9", "name": "chen", "url": "http://192.168.1.20:8000/v1", "model": "large-v3" }],
      "language": "zh",
      "micId": "mic-1",
      "recordingMode": "hold",
      "removeFillers": true,
      "fillerStock": false,
      "fillerWords": ["basically", "okay so"],
      "autoPunctuation": false,
      "autoStopSeconds": 5,
      "customVocabulary": "Spale, SpaleHub",
      "contextCarryover": false,
      "noiseSuppression": "strong",
      "micSensitivity": "high",
      "removePcSound": false,
      "cloudEnabled": false,
      "cloudAlwaysOnTop": false,
      "cloudAutoHide": true,
      "cloudSize": 1.25,
      "cloudPosition": "top-right",
      "cloudDisplay": 7,
      "cloudDisplayKey": "0,0,1920,1080",
      "outputMode": "popup",
      "pressEnterAfter": true,
      "addSpaceAfter": false,
      "desktopNotification": true,
      "hotkeyToggleRecord": ["Control+Alt+J", "3x+Mouse4"],
      "hotkeyToggleCloud": ["Control+Alt+B"],
      "hotkeyPauseResume": ["Control+Alt+P"],
      "hotkeyCancel": ["F8", "Mouse5"],
      "saveHistory": false,
      "uiLanguage": "sr",
      "onboarded": true,
      "theme": "dark",
      "startOnStartup": true,
      "launchMinimized": true,
      "showSplash": false,
      "pauseOnFullscreen": true,
      "soundOnRecord": false,
      "soundOnInsert": true,
      "soundVolume": 0.5,
      "cueSound": "chime",
      "paused": true,
      "modelGeneration": 2
    }"#;

    #[test]
    fn a_settings_file_comes_back_out_exactly_as_it_went_in() {
        let s = settings_from(A_FULLY_SET_CONFIG);
        assert!(s.extra.is_empty(), "a key nobody read: {:?}", s.extra);

        let written: Value =
            serde_json::from_str(&json(&s)).expect("what we wrote must be JSON");
        let original: Value =
            serde_json::from_str(A_FULLY_SET_CONFIG).expect("the fixture must be JSON");
        assert_eq!(written, original, "a setting was dropped, renamed or crossed");

        // Spot-checks on the ones with a shape of their own.
        assert_eq!(s.cloud_display, CloudDisplay::Id(7));
        assert_eq!(s.language, DictationLang::ZH);
        assert_eq!(s.cloud_position, CloudPosition::TopRight);
        assert_eq!(s.model_generation, Some(2));
    }

    #[test]
    fn a_fresh_install_writes_no_model_generation_and_a_migrated_one_writes_a_whole_number() {
        let d = UserSettings::default();
        // loadSettings() rewrites the file whenever the key on disk differs from
        // the one it computed. A `"modelGeneration": null` written here would be
        // that difference, on every single launch.
        assert!(!json(&d).contains("modelGeneration"));

        let mut migrated = d;
        migrated.model_generation = Some(2);
        assert!(json(&migrated).contains("\"modelGeneration\":2"));
    }

    #[test]
    fn whole_numbers_are_written_the_way_json_stringify_writes_them() {
        // `1.0` and `0.0` parse back to the same value, but config.json and
        // usage.json are shared with the Electron build and a file that reshapes
        // itself on every save makes comparing the two useless.
        let out = json(&UserSettings::default());
        assert!(out.contains("\"cloudSize\":1"), "{out}");
        assert!(!out.contains("\"cloudSize\":1.0"));
        // A genuinely fractional one still goes out fractional.
        assert!(out.contains("\"soundVolume\":0.8"), "{out}");

        let usage = json(&UsageStats { since: 1_755_000_000_000, ..UsageStats::default() });
        assert!(usage.contains("\"since\":1755000000000"), "{usage}");
        assert!(usage.contains("\"seconds\":0"), "{usage}");
        assert!(usage.contains("\"cost\":0"), "{usage}");
        assert!(!usage.contains(".0"), "no counter is written as a decimal: {usage}");
    }

    #[test]
    fn the_key_order_is_the_order_electron_wrote_it() {
        let mut s = UserSettings::default();
        s.model_generation = Some(2);
        let out = json(&s);
        let at = |k: &str| out.find(k).unwrap_or_else(|| panic!("{k} missing from {out}"));
        // DEFAULT_SETTINGS' insertion order, which is what JSON.stringify emits.
        assert!(at("\"model\"") < at("\"language\""));
        assert!(at("\"language\"") < at("\"micId\""));
        assert!(at("\"cloudSize\"") < at("\"cloudPosition\""));
        assert!(at("\"hotkeyCancel\"") < at("\"saveHistory\""));
        assert!(at("\"saveHistory\"") < at("\"uiLanguage\""));
        assert!(at("\"onboarded\"") < at("\"theme\""));
        // The migration appends this one after the spread, so it lands last.
        assert!(at("\"modelGeneration\"") > at("\"paused\""));
    }

    #[test]
    fn a_setting_this_build_cannot_read_keeps_its_default_instead_of_losing_the_file() {
        // Hand-edited config.json. TypeScript takes the whole file and clamps the
        // damage later; refusing to parse would reset every other preference.
        let s = settings_from(
            r#"{"cloudSize":"big","saveHistory":3,"model":7,"theme":"purple","soundVolume":null}"#,
        );
        assert_eq!(s.cloud_size, 1.0);
        assert!(s.save_history);
        assert_eq!(s.model, "gpt-transcribe");
        assert_eq!(s.theme, ThemePref::System);
        assert_eq!(s.sound_volume, 0.8);
    }

    #[test]
    fn a_language_no_model_hears_is_auto_detect_not_the_default() {
        // The clamp in migrate(): `langs::is_valid` misses, so it lands on 'sr-en'.
        assert_eq!(settings_from(r#"{"language":"xx"}"#).language, DictationLang::AUTO);
        // Every language some model hears is kept.
        assert_eq!(settings_from(r#"{"language":"de"}"#).language.as_str(), "de");
        // A key that was never there is a different question, and gets the
        // default instead.
        assert_eq!(settings_from("{}").language, DictationLang::SR);
        assert_eq!(settings_from(r#"{"language":"zh"}"#).language, DictationLang::ZH);
    }

    #[test]
    fn ptt_lands_on_hold_because_hold_is_what_it_always_did() {
        assert_eq!(settings_from(r#"{"recordingMode":"ptt"}"#).recording_mode, RecordingMode::Hold);
        assert_eq!(settings_from(r#"{"recordingMode":"hold"}"#).recording_mode, RecordingMode::Hold);
        // And it never writes 'ptt' back out — the option does not exist.
        let out = json(&settings_from(r#"{"recordingMode":"ptt"}"#));
        assert!(out.contains("\"recordingMode\":\"hold\""));
        assert!(!out.contains("ptt"));
    }

    #[test]
    fn a_key_this_build_never_heard_of_survives_being_read_and_written_back() {
        // micProcessing is how migrate() decides whether somebody had asked for
        // noise suppression before the setting existed; lang and hotkey are the
        // original flat prefs. Dropping them here deletes the answer before the
        // question is asked.
        let s = settings_from(r#"{"micProcessing":true,"lang":"en","hotkey":"Control+Alt+J"}"#);
        assert_eq!(s.extra.get("micProcessing"), Some(&Value::Bool(true)));
        assert_eq!(s.extra.get("lang").and_then(|v| v.as_str()), Some("en"));
        let out = json(&s);
        assert!(out.contains("\"micProcessing\":true"), "{out}");
        assert!(out.contains("\"hotkey\":\"Control+Alt+J\""), "{out}");
    }

    #[test]
    fn a_config_that_is_not_an_object_reads_as_no_preferences_at_all() {
        assert_eq!(settings_from("null"), UserSettings::default());
        assert_eq!(settings_from("42"), UserSettings::default());
    }

    #[test]
    fn cloud_display_is_two_words_or_a_bare_number() {
        let id = settings_from(r#"{"cloudDisplay":2779098405}"#);
        assert_eq!(id.cloud_display, CloudDisplay::Id(2_779_098_405));
        assert!(json(&id).contains("\"cloudDisplay\":2779098405"));

        assert_eq!(settings_from(r#"{"cloudDisplay":"cursor"}"#).cloud_display, CloudDisplay::Cursor);
        // A stringified id from an older build, or a null: the main screen,
        // rather than a monitor that does not exist.
        assert_eq!(settings_from(r#"{"cloudDisplay":"12345"}"#).cloud_display, CloudDisplay::Primary);
        assert_eq!(settings_from(r#"{"cloudDisplay":null}"#).cloud_display, CloudDisplay::Primary);
    }

    #[test]
    fn absent_and_null_are_different_values_on_the_wire() {
        // `x?: T` — the key goes away entirely.
        let quiet = VoiceState { state: VoiceBubbleState::Idle, error: None };
        assert_eq!(json(&quiet), r#"{"state":"idle"}"#);

        // `x: T | null` — the key is written, holding null. The renderer tests
        // `missingKey === 'openai'`, and a model that needs nothing has to say so.
        let cfg = PublicConfig {
            has_key: true,
            has_eleven_key: false,
            has_server: false,
            has_server_key: false,
            missing_key: None,
            model: "local-small".into(),
            hotkey: DEFAULT_HOTKEY.into(),
            lang: DictationLang::AUTO,
            mic_id: String::new(),
        };
        assert!(json(&cfg).contains("\"missingKey\":null"));
        assert!(json(&cfg).contains("\"lang\":\"sr-en\""));

        // Same rule one level down: nothing is downloading, and the panel reads
        // the null to know that.
        let row = LocalModelInfo {
            id: "local-small".into(),
            name: "Small".into(),
            bytes: 487_601_967,
            min_ram_gb: 8.0,
            note: String::new(),
            installed: false,
            foreign_path: None,
            damaged: false,
            enough_ram: true,
            enough_disk: true,
            state: None,
        };
        let out = json(&row);
        assert!(out.contains("\"state\":null"), "{out}");
        assert!(!out.contains("foreignPath"), "an absent path is absent: {out}");
        assert!(out.contains("\"minRamGb\":8"), "{out}");
    }

    #[test]
    fn the_splash_phases_stay_four_because_ready_is_not_dismiss() {
        // They are hundreds of milliseconds apart. Collapsing them fades the
        // plate out early and leaves the window sitting there invisible.
        assert_eq!(json(&SplashPhase::Boot), "\"boot\"");
        assert_eq!(json(&SplashPhase::Engine), "\"engine\"");
        assert_eq!(json(&SplashPhase::Ready), "\"ready\"");
        assert_eq!(json(&SplashPhase::Dismiss), "\"dismiss\"");
    }

    #[test]
    fn every_window_role_is_one_the_bridge_shim_dispatches_on() {
        // A role nobody matches must never fall through to 'engine' — that is
        // a second microphone recorder in a window meant to show settings.
        //
        // The shim used to list every role itself, and this test looked for
        // each name inside it. It no longer does: it hands the URL's role on
        // unchanged and `main.tsx` matches each one EXPLICITLY, mounting
        // nothing for one it does not know. The test went on looking in the
        // shim — by then the build-time PROTECTED bytes, in which a role name
        // only survives by accident, as part of some channel string — found
        // "bubble" nowhere once the bubble became a native window, and had been
        // failing since, on a rule that was still being kept, just somewhere
        // else. So it now reads the two SOURCES the rule lives in.
        let shim = include_str!("../../src/native/bridge-init.js");
        assert!(shim.contains("get('role')"), "the shim no longer reads the role off the URL");
        assert!(
            shim.contains("r ?? 'engine'"),
            "only a BARE url may default to the engine; an unknown role must reach main.tsx as itself"
        );
        let mounts = include_str!("../../src/renderer/main.tsx");
        for role in [
            WindowRole::Engine,
            WindowRole::Bubble,
            WindowRole::Settings,
            WindowRole::Popup,
            WindowRole::Splash,
            WindowRole::Onboarding,
        ] {
            assert_eq!(json(&role), format!("\"{}\"", role.as_str()));
            assert!(
                mounts.contains(&format!("case '{}':", role.as_str())),
                "{} is a role main.tsx has no case for — that window mounts nothing",
                role.as_str()
            );
        }
        // And the fallback itself: an unmatched role renders nothing.
        assert!(mounts.contains("default: return null;"));
    }

    #[test]
    fn a_transcription_with_no_usage_block_reports_none_rather_than_zero() {
        // OpenAI direct reports no usage at all. Zero would be a claim that the
        // call was free, and the counter would add it up as one.
        let plain = TranscribeResult { text: "zdravo".into(), error: None, usage: None };
        assert_eq!(json(&plain), r#"{"text":"zdravo"}"#);

        let billed = TranscribeResult {
            text: "zdravo".into(),
            error: None,
            usage: Some(TranscribeUsage { seconds: Some(3.0), cost: Some(0.0012) }),
        };
        let out = json(&billed);
        assert!(out.contains("\"seconds\":3"), "{out}");
        assert!(out.contains("\"cost\":0.0012"), "{out}");
    }

    #[test]
    fn an_injection_reports_what_actually_landed_not_what_it_was_given() {
        // `typed` is the only honest number to count backspaces from when a
        // dictation is cancelled: injection collapses whitespace first.
        let r = InjectResult { ok: true, error: None, typed: Some(11) };
        assert_eq!(json(&r), r#"{"ok":true,"typed":11}"#);
        let failed = InjectResult { ok: false, error: Some("no target".into()), typed: None };
        assert_eq!(json(&failed), r#"{"ok":false,"error":"no target"}"#);
    }

    #[test]
    fn a_history_row_from_before_the_language_field_is_still_readable() {
        let e: HistoryEntry = serde_json::from_str(r#"{"id":"a","text":"hi","ts":1755000000000}"#)
            .expect("an entry with an id, text and a ts is an entry");
        assert_eq!(e.lang, DictationLang::AUTO);
        assert_eq!(e.chars, 0);
        // And one that isEntry() would have thrown out is thrown out here too,
        // rather than being repaired into a row nobody wrote.
        assert!(serde_json::from_str::<HistoryEntry>(r#"{"text":"hi","ts":1}"#).is_err());
    }

    #[test]
    fn a_machine_that_would_not_say_how_much_disk_it_has_says_nothing_rather_than_zero() {
        // The panel treats "it would not say" as no obstacle; a zero would refuse
        // every model on the list.
        let sys = SystemCheck {
            platform: "win32".into(),
            arch: "x64".into(),
            cpu_name: "AMD Ryzen 7".into(),
            cpu_cores: 16,
            total_ram_gb: 31.9,
            free_ram_gb: 12.0,
            free_disk_gb: None,
            models_dir: "C:\\Users\\x\\AppData\\Roaming\\spalevoice\\models".into(),
        };
        let out = json(&sys);
        assert!(!out.contains("freeDiskGb"), "{out}");
        assert!(out.contains("\"totalRamGb\":31.9"), "{out}");
        assert!(out.contains("\"freeRamGb\":12"), "{out}");
        assert!(out.contains("\"cpuName\""), "{out}");
    }

    #[test]
    fn the_settings_unions_serialise_to_the_literals_the_settings_window_compares_against() {
        assert_eq!(json(&CloudPosition::TopLeft), "\"top-left\"");
        assert_eq!(json(&CloudPosition::BottomRight), "\"bottom-right\"");
        assert_eq!(json(&NoiseSuppression::Off), "\"off\"");
        assert_eq!(json(&MicSensitivity::Medium), "\"medium\"");
        assert_eq!(json(&OutputMode::Clipboard), "\"clipboard\"");
        assert_eq!(json(&ThemePref::System), "\"system\"");
        assert_eq!(json(&UiLang::Zh), "\"zh\"");
        assert_eq!(json(&DictationLang::AUTO), "\"sr-en\"");
        assert_eq!(json(&MissingKey::ElevenLabs), "\"elevenlabs\"");
        assert_eq!(json(&MissingKey::OpenAi), "\"openai\"");
        assert_eq!(json(&MissingKey::Server), "\"server\"");
        assert_eq!(json(&ModelProvider::Local), "\"local\"");
        assert_eq!(json(&ModelProvider::Server), "\"server\"");
        assert_eq!(json(&VoiceBubbleState::Processing), "\"processing\"");
    }
}
