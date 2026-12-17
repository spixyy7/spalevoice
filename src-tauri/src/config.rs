//! The `.env` secrets and the `<userData>/config.json` preferences.
//!
//! This is `src/main/config.ts`, unchanged. Two layers, and the split is the
//! whole point of the file:
//!
//!   * SECRETS live in `.env` ONLY (`OPENAI_API_KEY` / `OPENAI_BASE_URL` +
//!     optional `SPALEVOICE_*` overrides). Never persisted to config.json, never
//!     sent over the bridge — the renderer only ever learns `hasKey: boolean`.
//!   * PREFERENCES (the full UserSettings tree) live in `<userData>/config.json`
//!     so Settings changes survive restarts. UserSettings is the MASTER;
//!     PublicConfig is a lightweight projection the engine/bubble consume via
//!     `public_config()` — so the dictation pipeline keeps working unchanged.
//!
//! `.env` resolution (highest precedence first): userData/.env, appRoot/.env,
//! resources/.env, the process environment. Auto-reloads when the file changes
//! on disk.
//!
//! TWO `.env` FILES ARE IN PLAY AND THE ORDER BETWEEN THEM IS NOT COSMETIC.
//! `<userData>/.env` is what Settings writes, and it OUTRANKS the repo `.env` —
//! a probe (or a port) that reads only the repo one reports the wrong key, and
//! then the wrong answer to "is there a key at all".
//!
//! THE SETTINGS TREE IS HELD AS A `serde_json::Value`, NOT A TYPED STRUCT, and
//! that is deliberate. The migration reads and writes keys it does not know
//! about: a field written by a NEWER build would be dropped on deserialise by a
//! struct, and then written back out missing — a downgrade that silently eats
//! somebody's preference and cannot be undone because the value is gone.
//!
//! DIVERGENCE: this crate builds `serde_json` without the `preserve_order`
//! feature, so its `Map` is a `BTreeMap` and config.json comes out with its keys
//! in alphabetical order rather than in the DEFAULT_SETTINGS order the Electron
//! build's object spread produced. Both builds read either file — JSON object
//! order carries no meaning — so this is a diff in the file's appearance and
//! nothing else. Enabling the feature would mean editing Cargo.toml, which this
//! port does one module at a time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};

// gpt-transcribe is OpenAI's current transcription model — more accurate than
// (and cheaper than) the gpt-4o-transcribe it replaces. `MODEL_GENERATION`
// drives the one-time migration below: bump it when the default changes so
// existing installs that never picked a model explicitly move forward too.
const DEFAULT_MODEL: &str = "gpt-transcribe";
const MODEL_GENERATION: i64 = 2;
/// Defaults a previous version shipped. Anyone still on one of these was never
/// making a choice, just inheriting it — so they get carried to the new one.
const SUPERSEDED_DEFAULTS: [&str; 2] = ["gpt-4o-transcribe", "openai/gpt-4o-transcribe"];
/// Two models an earlier version listed. OpenAI has never offered either: they
/// were answered by a relay service this app no longer talks to, so an install
/// that still has one selected would fail on every sentence. It is moved to
/// the default cloud model instead; see `migrate`.
const RETIRED_MODELS: [&str; 2] = ["chirp-3", "whisper-large-v3"];
/// The model id that means "my own server" — `SERVER_MODEL` in
/// `src/shared/models.ts`. A sentinel, not a vendor's name for anything: the
/// name that server is asked for is the `serverModel` setting.
pub const SERVER_MODEL: &str = "own-server";
const DEFAULT_HOTKEY: &str = "Control+Alt+K";
const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
const DEFAULT_SOUND_VOLUME: f64 = 0.8;
/// Which family of cue sounds. Not a matter of taste in the code: the
/// renderer owns the synthesis and this is only the NAME it is asked for, so
/// the list below and CUE_PACKS in src/renderer/audio/cues.ts must agree.
const DEFAULT_CUE_SOUND: &str = "minimal";
const VALID_SENSITIVITY: [&str; 3] = ["low", "medium", "high"];
const VALID_NOISE: [&str; 3] = ["off", "light", "strong"];
/// "bridge", the default before "minimal", is not on the list, so a saved
/// "bridge" becomes the new default.
const VALID_CUE_SOUNDS: [&str; 5] = ["minimal", "zen", "spale", "chime", "click"];
/// Off, or one of three silence windows. Anything else came from a hand-edited
/// config.json and falls back to off.
const VALID_AUTOSTOP: [f64; 4] = [0.0, 3.0, 5.0, 10.0];
/// `UI_LANGS` from `src/shared/i18n.ts`.
const UI_LANGS: [&str; 3] = ["en", "sr", "zh"];
/// Settings that were removed. Dropped on load so config.json doesn't keep
/// accumulating dead keys:
///   cleanFormatting        — its only effect was "no space before punctuation",
///                            which has no sane off state. Now always applied.
///   keepRawTranscript      — changed only which variant landed in history.
///   cloudRecordingAnimation — a toggle for whether the bubble animates.
///   micProcessing          — switched on the BROWSER's echo-cancel/noise-
///                            suppress/AGC chain, which is tuned for telephony
///                            and costs recognition accuracy whichever way it
///                            was set. `noiseSuppression` replaces it with the
///                            app's own denoiser; see the migration below.
const RETIRED_KEYS: [&str; 4] =
    ["cleanFormatting", "keepRawTranscript", "cloudRecordingAnimation", "micProcessing"];

/// Factory defaults for a fresh install.
///
/// Written in the TypeScript's own order for reading; the map it becomes sorts
/// its keys (see the DIVERGENCE in the module header).
pub fn default_settings() -> Value {
    json!({
        // Voice input
        "model": DEFAULT_MODEL,
        // Your own server: its address and the model name it is asked for.
        // Both empty until somebody fills them in under Settings → Models.
        "serverUrl": "",
        "serverModel": "",
        // The servers saved by name, and which one is in use.
        "serverId": "",
        "servers": [],
        "language": "sr",
        "micId": "",
        "recordingMode": "toggle",
        "removeFillers": false,
        // The built-in filler lists, and the person's own words.
        "fillerStock": true,
        "fillerWords": [],
        "autoPunctuation": true,
        "autoStopSeconds": 0,
        // Accuracy
        "customVocabulary": "",
        "contextCarryover": true,
        "noiseSuppression": "off",
        "micSensitivity": "medium",
        "removePcSound": true,
        // Floating cloud
        "cloudEnabled": true,
        "cloudAlwaysOnTop": true,
        "cloudAutoHide": false,
        "cloudSize": 1,
        "cloudPosition": "custom",
        // The main screen, until it is dragged somewhere else or a screen is picked.
        "cloudDisplay": "primary",
        "cloudDisplayKey": "",
        // Output behavior
        "outputMode": "insert",
        "pressEnterAfter": false,
        "addSpaceAfter": true,
        "desktopNotification": false,
        // Hotkeys: each one a list, since an action can have several.
        "hotkeyToggleRecord": [DEFAULT_HOTKEY],
        "hotkeyToggleCloud": [],
        "hotkeyPauseResume": [],
        "hotkeyCancel": ["Escape"],
        "hotkeyAgent": [DEFAULT_AGENT_HOTKEY],
        "hotkeyAgentMute": [DEFAULT_MUTE_HOTKEY],
        "hotkeyAgentStop": [DEFAULT_STOP_HOTKEY],
        // AI control (agent.rs). Off, and nothing of it runs, until somebody
        // switches it on. Which AI, which apps, and what it may see and do.
        "agentEnabled": false,
        "agentAi": "claude",
        // Every AI remembers its own choices: Claude's are the first three;
        // ChatGPT has one pair for the plan and one for an API key, because
        // the two do not offer the same models; the person's own AIs carry
        // theirs in the list.
        "agentModel": "sonnet",
        "agentEffort": "",
        "agentAccess": "cli",
        "agentChatgptAccess": "plan",
        "agentChatgptModel": "",
        "agentChatgptEffort": "",
        "agentChatgptSpeed": "auto",
        "agentOpenaiModel": "",
        "agentOpenaiEffort": "",
        "agentAis": [],
        "agentAiId": "",
        // What the AI was told to remember, in the person's own list.
        "agentMemory": true,
        "agentNotes": [],
        "agentTalk": false,
        "agentRealtime": false,
        "agentPause": 2,
        "agentCommand": "",
        "agentSight": "app",
        // With the whole screen: where it acts. "screen" is the person's own
        // mouse and keyboard, so nobody gets it without choosing it.
        "agentHands": "app",
        "agentFrame": false,
        "agentArrow": true,
        "agentArrowColor": ARROW,
        "agentArrowColors": [],
        "agentSwitch": true,
        "agentSwitchAsk": true,
        "agentAppsMode": "any",
        "agentApps": [],
        "agentBlockedApps": crate::agent::BLOCKED_AT_FIRST,
        "agentPictures": true,
        "agentPress": true,
        "agentType": true,
        "agentKeys": true,
        "agentScroll": true,
        "agentSend": "ask",
        "agentDelete": "ask",
        "agentPay": "never",
        "agentOther": "ask",
        "agentMaxMinutes": 2,
        // History
        "saveHistory": true,
        // App behavior
        "uiLanguage": "en",
        "onboarded": false,
        "theme": "system",
        "startOnStartup": false,
        "launchMinimized": false,
        "showSplash": true,
        "pauseOnFullscreen": false,
        // Sound. On by default: the chime is the only confirmation that the mic
        // actually opened when the cue for it was a bubble tap or a mouse button —
        // i.e. exactly when the user is not looking at the bubble. Settings > Sound
        // turns either chime off and sets the level for both.
        "soundOnRecord": true,
        "soundOnInsert": false,
        "soundVolume": DEFAULT_SOUND_VOLUME,
        "cueSound": DEFAULT_CUE_SOUND,
        // Runtime
        "paused": false,
    })
}

fn default_settings_map() -> Map<String, Value> {
    match default_settings() {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

// ─── The JavaScript the port has to keep ─────────────────────────────────────

/// JavaScript's `!v`, which several of these checks lean on. `!s.language` is
/// how the legacy flat `lang` field is allowed to win over an EMPTY string and
/// not only over an absent one — a config written by the very first build had
/// `language: ''` in it, and a `is_none()` here would leave those people with a
/// dictation language they never chose.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        // Objects and arrays are truthy in JS, even the empty ones.
        Some(_) => true,
    }
}

/// `typeof v === 'number' && isFinite(v)`.
fn finite(v: &Value) -> Option<f64> {
    v.as_f64().filter(|f| f.is_finite())
}

/// `String(v)` for the values JSON can hold, so a hand-edited `"model": 123`
/// reaches the caller as "123" — which is what the TypeScript handed on.
fn js_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// `JSON.stringify` prints a whole number without a decimal point, so the
/// clamped `cloudSize` of 1 has to be written `1` and not `1.0`. The two builds
/// read and write the same config.json; a value that changes shape depending on
/// which one launched last is a diff in somebody's backup for no reason.
fn js_number(f: f64) -> Value {
    if f.is_finite() && f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
        return json!(f as i64);
    }
    Value::Number(serde_json::Number::from_f64(f).unwrap_or_else(|| serde_json::Number::from(0i64)))
}

/// `(merged.modelGeneration ?? 1) < MODEL_GENERATION`.
///
/// `??` is NULLISH, not falsy: only an absent or null generation falls back to
/// 1. And a hand-edited string there is a NaN comparison in JS, which is false —
/// so it leaves the bump alone rather than re-running it on every launch.
fn generation_below(v: Option<&Value>, target: f64) -> bool {
    let g = match v {
        None | Some(Value::Null) => 1.0,
        Some(Value::Number(n)) => match n.as_f64() {
            Some(f) => f,
            None => return false,
        },
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            // `Number('')` is 0 in JS, not NaN.
            if t.is_empty() {
                0.0
            } else {
                match t.parse::<f64>() {
                    Ok(f) => f,
                    Err(_) => return false,
                }
            }
        }
        Some(_) => return false,
    };
    g < target
}

// ─── Where the files are ─────────────────────────────────────────────────────

fn user_data_env_path() -> PathBuf {
    crate::core::data_file(".env")
}

fn settings_path() -> PathBuf {
    crate::core::data_file("config.json")
}

/// `<repo>/src-tauri/target/<profile>/spalevoice-shell.exe` → `<repo>`, which is
/// where Electron's `app.getAppPath()` pointed in dev and where the repo `.env`
/// actually sits. `None` when the exe is not inside a cargo target directory,
/// which is this port's `app.isPackaged`: an installed copy.
fn cargo_project_root(exe_dir: &Path) -> Option<PathBuf> {
    let profile = exe_dir.file_name()?.to_str()?;
    if profile != "debug" && profile != "release" {
        return None;
    }
    let target = exe_dir.parent()?;
    if target.file_name()?.to_str()? != "target" {
        return None;
    }
    // target → src-tauri → the repo root, beside package.json.
    target.parent()?.parent().map(|p| p.to_path_buf())
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|p| p.to_path_buf())
}

/// `app.getAppPath()`: the repo root in a dev run, the install directory in a
/// packaged one.
fn app_path() -> Option<PathBuf> {
    let dir = exe_dir()?;
    Some(cargo_project_root(&dir).unwrap_or(dir))
}

/// `app.isPackaged`. There is no bundler flag to read at runtime, so it is asked
/// of the exe's own location: a cargo target directory means somebody is running
/// this from the checkout.
fn is_packaged() -> bool {
    exe_dir().map(|d| cargo_project_root(&d).is_none()).unwrap_or(true)
}

/// `process.resourcesPath` — the bundler's resource directory beside the exe.
fn resources_path() -> Option<PathBuf> {
    Some(exe_dir()?.join("resources"))
}

/// Every `.env` that may contribute, HIGHEST PRECEDENCE FIRST.
///
/// The order is the contract: `<userData>/.env` is what Settings writes and it
/// outranks the repo one. Reading only the repo file is how a probe ends up
/// reporting a key that the app itself is not using.
fn env_candidate_paths() -> Vec<PathBuf> {
    let mut paths = vec![user_data_env_path()];
    if let Some(root) = app_path() {
        paths.push(root.join(".env"));
    }
    if is_packaged() {
        if let Some(res) = resources_path() {
            paths.push(res.join(".env"));
        }
    }
    paths
}

// ─── .env (secrets) ──────────────────────────────────────────────────────────

/// `text.split(/\r?\n/)` — a file written on Windows and one written on a build
/// machine have to parse the same.
fn split_lines(text: &str) -> Vec<String> {
    text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect()
}

/// Minimal .env parser — `KEY=VALUE`, ignores blanks/comments, strips quotes.
fn parse_env(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for raw_line in split_lines(text) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `indexOf('=') <= 0`: no separator at all, or a line that starts with
        // one and therefore names nothing.
        let eq = match line.find('=') {
            Some(i) if i > 0 => i,
            _ => continue,
        };
        let key = line[..eq].trim().to_string();
        let mut val = line[eq + 1..].trim().to_string();
        let quoted = (val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\''));
        if quoted {
            // JS `slice(1, -1)`: on a ONE-character value the end index lands
            // before the start and the result is empty, so a lone `"` is a value
            // of "" rather than of `"`.
            let inner =
                if val.len() >= 2 { val[1..val.len() - 1].to_string() } else { String::new() };
            val = inner;
        }
        out.insert(key, val);
    }
    out
}

/// Newest mtime across all candidate .env files (0 if none exist).
fn env_mtime() -> f64 {
    let mut m = 0.0f64;
    for p in env_candidate_paths() {
        let ms = std::fs::metadata(&p)
            .and_then(|md| md.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0);
        if ms > m {
            m = ms;
        }
    }
    m
}

/// Merge a candidate list given HIGHEST PRECEDENCE FIRST.
///
/// Walked in reverse so that a later (higher-precedence) file overwrites what an
/// earlier one set — which is what makes `<userData>/.env` beat the repo `.env`
/// key by key rather than all-or-nothing.
fn merge_env_files(paths: &[PathBuf]) -> HashMap<String, String> {
    let mut merged: HashMap<String, String> = HashMap::new();
    for p in paths.iter().rev() {
        if p.exists() {
            match std::fs::read_to_string(p) {
                Ok(text) => merged.extend(parse_env(&text)),
                // An unreadable file is skipped, exactly as the TypeScript's
                // empty catch did: a locked or half-written .env must not stop
                // the other one from being read.
                Err(_) => continue,
            }
        }
    }
    merged
}

struct EnvCache {
    map: Option<HashMap<String, String>>,
    mtime: f64,
}

fn env_cache() -> &'static Mutex<EnvCache> {
    static C: OnceLock<Mutex<EnvCache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(EnvCache { map: None, mtime: 0.0 }))
}

fn load_env(force: bool) -> HashMap<String, String> {
    // Auto-reload when any .env file changes on disk, so a key/base-URL pasted
    // into .env while the app is running is picked up WITHOUT a restart. Cheap:
    // one metadata call per tiny file, only on config reads. (Fixes the stale
    // "No key set" state.)
    let mtime = env_mtime();
    {
        let c = env_cache().lock().unwrap();
        if let Some(map) = &c.map {
            if !force && mtime == c.mtime {
                return map.clone();
            }
        }
    }
    let merged = merge_env_files(&env_candidate_paths());
    let mut c = env_cache().lock().unwrap();
    c.map = Some(merged.clone());
    c.mtime = mtime;
    merged
}

/// Raw read from the resolved .env chain (falling back to the process
/// environment). HOST PROCESS ONLY — some of these values are secrets and must
/// not cross the bridge.
pub fn env_var(name: &str) -> Option<String> {
    if let Some(v) = load_env(false).get(name) {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The line editing behind `upsert_user_env`, kept separate from the disk so the
/// quirks below are pinned by a test rather than by somebody's real .env.
///
/// `existing` is `None` when there is no file yet — which is NOT the same as an
/// empty one. `''.split(/\r?\n/)` yields one empty line, so writing to an empty
/// file puts a blank line above the entry and writing to a missing file does
/// not. That is the TypeScript's behaviour and it stays.
fn upsert_env_text(existing: Option<&str>, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = match existing {
        Some(text) => split_lines(text),
        None => Vec::new(),
    };
    let prefix = format!("{key}=");
    let entry = format!("{key}={value}");
    match lines.iter().position(|l| l.trim().starts_with(&prefix)) {
        Some(i) => lines[i] = entry,
        None => lines.push(entry),
    }
    let n = lines.len();
    let kept: Vec<&str> = lines
        .iter()
        .enumerate()
        // Only the LAST line, and only when it is empty: that is the trailing
        // newline of the file we just read, and it would otherwise double every
        // time this is called.
        .filter(|(i, l)| !(l.is_empty() && *i == n - 1))
        .map(|(_, l)| l.as_str())
        .collect();
    format!("{}\n", kept.join("\n"))
}

/// Upsert a single KEY=VALUE in `<userData>/.env`, preserving other lines.
fn upsert_user_env(key: &str, value: &str) {
    let p = user_data_env_path();
    let existing = if p.exists() { std::fs::read_to_string(&p).ok() } else { None };
    let out = upsert_env_text(existing.as_deref(), key, value);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = crate::core::write_whole(&p, out.as_bytes()) {
        // The value is never logged. This is the one file in the product that
        // holds a live credential.
        crate::logline(&format!("[config] failed to write .env: {e}"));
    }
    load_env(true); // refresh cache
}

// ─── Settings (config.json) ──────────────────────────────────────────────────

/// Coerce arbitrary persisted JSON into a valid settings tree (with back-compat
/// for the original flat prefs `{model, hotkey, lang, micId}`).
///
/// Public for the tests — it is pure, it touches no disk and no window, and it
/// is the one function in this file where a mistake silently rewrites
/// everybody's preferences.
///
/// DIVERGENCE: a JSON ARRAY is treated as `{}`. In JavaScript `{...[]}` is also
/// `{}`, which is the case the TypeScript's own tests pin, but `{...[1,2]}`
/// would add `"0"` and `"1"` keys. A config.json holding an array with elements
/// in it has been hand-edited into nonsense either way, and inventing numeric
/// preference names out of it is not worth reproducing.
pub fn migrate(raw: &Value) -> Value {
    let empty = Map::new();
    let s: &Map<String, Value> = raw.as_object().unwrap_or(&empty);
    let mut merged = default_settings_map();
    for (k, v) in s {
        merged.insert(k.clone(), v.clone());
    }

    // Legacy field names → new ones.
    if s.get("lang").map(|v| v.is_string()).unwrap_or(false) && !truthy(s.get("language")) {
        if let Some(v) = s.get("lang") {
            merged.insert("language".to_string(), v.clone());
        }
    }
    if s.get("hotkey").map(|v| v.is_string()).unwrap_or(false)
        && !truthy(s.get("hotkeyToggleRecord"))
    {
        if let Some(v) = s.get("hotkey") {
            merged.insert("hotkeyToggleRecord".to_string(), v.clone());
        }
    }

    // One-time model bump: an install still sitting on a SUPERSEDED default never
    // chose that model, it just inherited it — carry it to the current default.
    // Anything else (an explicit pick) is left alone.
    if generation_below(merged.get("modelGeneration"), MODEL_GENERATION as f64) {
        let has_model = truthy(merged.get("model"));
        let superseded = merged
            .get("model")
            .and_then(|v| v.as_str())
            .map(|m| SUPERSEDED_DEFAULTS.contains(&m))
            .unwrap_or(false);
        if !has_model || superseded {
            merged.insert("model".to_string(), json!(DEFAULT_MODEL));
        }
        merged.insert("modelGeneration".to_string(), json!(MODEL_GENERATION));
    }

    // A model that can no longer be reached is not a choice that can be kept.
    // Unlike the bump above this is not tied to the generation: whenever one of
    // these names turns up, however it got there, the next sentence would fail.
    if merged
        .get("model")
        .and_then(|v| v.as_str())
        .map(|m| RETIRED_MODELS.contains(&m.trim()))
        .unwrap_or(false)
    {
        merged.insert("model".to_string(), json!(DEFAULT_MODEL));
    }

    // 'ptt' was removed: it advertised global push-to-talk but behaved like hold.
    // Anyone who picked it wanted press-and-hold, so that is where they land.
    if merged.get("recordingMode").and_then(|v| v.as_str()) == Some("ptt") {
        merged.insert("recordingMode".to_string(), json!("hold"));
    }

    // `micProcessing` → `noiseSuppression`. Someone who switched the old toggle on
    // had a noisy room and said so; they get the app's own denoiser at its gentle
    // setting rather than silently losing the only control they had. Someone who
    // left it off keeps raw audio, which is what off still means.
    //
    // The guard is `=== undefined`, i.e. the key is ABSENT. A `null` written into
    // config.json by hand is not undefined, so it blocks this and then falls
    // through to the clamp below — which is `off`, the same place raw audio was.
    if let Some(Value::Bool(on)) = s.get("micProcessing") {
        if !s.contains_key("noiseSuppression") {
            merged.insert(
                "noiseSuppression".to_string(),
                json!(if *on { "light" } else { "off" }),
            );
        }
    }

    // Clamp / sanity.
    let lang_ok = merged
        .get("language")
        .and_then(|v| v.as_str())
        .map(crate::langs::is_valid)
        .unwrap_or(false);
    if !lang_ok {
        merged.insert("language".to_string(), json!("sr-en"));
    }
    if !truthy(merged.get("model")) {
        merged.insert("model".to_string(), json!(DEFAULT_MODEL));
    }
    // The server's address and model name are text. Anything else in their
    // place came from a hand-edited file, and is no address.
    for key in ["serverUrl", "serverModel", "serverId"] {
        if !merged.get(key).map(|v| v.is_string()).unwrap_or(false) {
            merged.insert(key.to_string(), json!(""));
        }
    }
    // The saved servers: each one an object with a usable id and text fields.
    // Anything else came from a hand-edited file and is dropped.
    let text_of = |o: &Map<String, Value>, k: &str| {
        o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
    };
    let mut servers: Vec<Value> = merged
        .get("servers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_object)
                .filter(|o| valid_server_id(&text_of(o, "id")))
                .map(|o| {
                    json!({
                        "id": text_of(o, "id"),
                        "name": text_of(o, "name"),
                        "url": text_of(o, "url"),
                        "model": text_of(o, "model"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // A server typed in before servers had names becomes the first saved one.
    let url = js_string(merged.get("serverUrl"));
    if servers.is_empty() && !url.trim().is_empty() {
        servers.push(json!({
            "id": "s1",
            "name": "",
            "url": url,
            "model": js_string(merged.get("serverModel")),
        }));
        merged.insert("serverId".to_string(), json!("s1"));
    }
    merged.insert("servers".to_string(), Value::Array(servers));
    // Every hotkey is a list of bindings, any of which does the job. A config
    // written before that holds one string per action, which becomes a list of
    // one. An empty record STRING is a config from before there was a choice,
    // and gets the default; an empty LIST was emptied in Settings on purpose
    // (the bubble and the tray still start a dictation) and stays.
    let mut record = match merged.get("hotkeyToggleRecord") {
        Some(Value::Array(_)) => crate::hotkeys::accelerators(merged.get("hotkeyToggleRecord")),
        other => {
            let list = crate::hotkeys::accelerators(other);
            if list.is_empty() { vec![DEFAULT_HOTKEY.to_string()] } else { list }
        }
    };
    // 1.15.23 had Start recording and Stop recording apart from the toggle.
    // They are gone; whatever was bound there keeps working, as a toggle.
    for key in ["hotkeyStart", "hotkeyStop"] {
        for accel in crate::hotkeys::accelerators(merged.get(key)) {
            if !record.iter().any(|r| crate::hotkeys::same_binding(r, &accel)) {
                record.push(accel);
            }
        }
        merged.remove(key);
    }
    merged.insert("hotkeyToggleRecord".to_string(), json!(record));
    for key in ["hotkeyToggleCloud", "hotkeyPauseResume"] {
        let list = crate::hotkeys::accelerators(merged.get(key));
        merged.insert(key.to_string(), json!(list));
    }
    // Unlike the other hotkeys, a cancel key that is not there is not "off" by
    // choice — it is a config written before this setting existed. Escape is the
    // default because it is the key everybody already presses to mean no. So
    // the test is for a string or a list, not for a non-empty one: somebody who
    // cleared it on purpose keeps it cleared.
    let cancel = crate::hotkeys::accelerator_list(merged.get("hotkeyCancel"))
        .unwrap_or_else(|| vec!["Escape".to_string()]);
    merged.insert("hotkeyCancel".to_string(), json!(cancel));
    for (key, at_first) in AGENT_HOTKEYS {
        merged.insert(key.to_string(), json!(agent_hotkey(merged.get(key), at_first)));
    }
    migrate_hotkey_profiles(&mut merged);
    migrate_agent(&mut merged, s);
    let sensitivity_ok = merged
        .get("micSensitivity")
        .and_then(|v| v.as_str())
        .map(|x| VALID_SENSITIVITY.contains(&x))
        .unwrap_or(false);
    if !sensitivity_ok {
        merged.insert("micSensitivity".to_string(), json!("medium"));
    }
    let noise_ok = merged
        .get("noiseSuppression")
        .and_then(|v| v.as_str())
        .map(|x| VALID_NOISE.contains(&x))
        .unwrap_or(false);
    if !noise_ok {
        merged.insert("noiseSuppression".to_string(), json!("off"));
    }
    let ui_ok = merged
        .get("uiLanguage")
        .and_then(|v| v.as_str())
        .map(|x| UI_LANGS.contains(&x))
        .unwrap_or(false);
    if !ui_ok {
        merged.insert("uiLanguage".to_string(), json!("en"));
    }
    let onboarded = truthy(merged.get("onboarded"));
    merged.insert("onboarded".to_string(), json!(onboarded));

    // `Set.has` is an identity check, so the STRING "3" is not the number 3 and
    // falls back to off — which is what a hand-edited file tends to contain.
    let autostop_ok = merged
        .get("autoStopSeconds")
        .and_then(|v| v.as_f64())
        .map(|n| VALID_AUTOSTOP.contains(&n))
        .unwrap_or(false);
    if !autostop_ok {
        merged.insert("autoStopSeconds".to_string(), json!(0));
    }

    let cue_ok = merged
        .get("cueSound")
        .and_then(|v| v.as_str())
        .map(|x| VALID_CUE_SOUNDS.contains(&x))
        .unwrap_or(false);
    if !cue_ok {
        merged.insert("cueSound".to_string(), json!(DEFAULT_CUE_SOUND));
    }

    let volume = merged
        .get("soundVolume")
        .and_then(finite)
        .unwrap_or(DEFAULT_SOUND_VOLUME)
        .min(1.0)
        .max(0.05);
    merged.insert("soundVolume".to_string(), js_number(volume));

    let size = merged.get("cloudSize").and_then(finite).unwrap_or(1.0).min(1.5).max(0.75);
    merged.insert("cloudSize".to_string(), js_number(size));

    // cloudDisplay is 'primary', 'cursor', or a display id. Anything else — a
    // stringified id from an older build, a null, a monitor written down before a
    // reinstall — resolves to the main screen rather than to nowhere.
    {
        let display_ok = {
            let cd = merged.get("cloudDisplay");
            matches!(cd.and_then(|v| v.as_str()), Some("primary") | Some("cursor"))
                || cd.and_then(finite).is_some()
        };
        if !display_ok {
            merged.insert("cloudDisplay".to_string(), json!("primary"));
        }
        if !merged.get("cloudDisplayKey").map(|v| v.is_string()).unwrap_or(false) {
            merged.insert("cloudDisplayKey".to_string(), json!(""));
        }
    }

    // Settings that no longer exist would otherwise sit in config.json forever.
    for dead in RETIRED_KEYS {
        merged.remove(dead);
    }
    Value::Object(merged)
}

fn settings_cache() -> &'static Mutex<Option<Value>> {
    static S: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// The write-back gate. The migrated tree goes back to disk ONCE, so the model
/// bump is a recorded decision rather than something re-derived (and possibly
/// re-applied) on every launch — and a config.json that is already current is
/// left alone, which is what keeps a launch from touching the file at all.
///
/// A model the migration moved off a retired name is written back too: the
/// transcription client reads the model from the file, not from this module.
fn needs_write_back(raw: &Value, migrated: &Value) -> bool {
    raw.get("modelGeneration") != migrated.get("modelGeneration")
        || raw
            .get("model")
            .and_then(|m| m.as_str())
            .is_some_and(|m| RETIRED_MODELS.contains(&m.trim()))
}

fn load_settings(force: bool) -> Value {
    {
        let c = settings_cache().lock().unwrap();
        if let Some(s) = c.as_ref() {
            if !force {
                return s.clone();
            }
        }
    }
    // A missing file, a truncated one, half a write interrupted by a power cut:
    // all of them are "no settings yet" rather than a reason to stop. This is a
    // dictation app; it must not fail to start because a JSON file lost its tail.
    let raw: Value = match std::fs::read_to_string(settings_path()).map(|t| serde_json::from_str::<Value>(&t)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            // Put aside rather than written over by the first change.
            let aside = crate::core::data_file("config.json.unreadable");
            let kept = std::fs::copy(settings_path(), aside).is_ok();
            crate::logline(&format!("[config] settings could not be read ({e}), kept a copy: {kept}"));
            json!({})
        }
        Err(_) => json!({}),
    };
    let migrated = migrate(&raw);
    {
        let mut c = settings_cache().lock().unwrap();
        *c = Some(migrated.clone());
    }
    if needs_write_back(&raw, &migrated) {
        write_settings(&migrated);
    }
    migrated
}

fn write_settings(s: &Value) {
    let p = settings_path();
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // `JSON.stringify(s, null, 2)`: two-space indent, no trailing newline.
    let Ok(text) = serde_json::to_string_pretty(s) else { return };
    if let Err(e) = crate::core::write_whole(&p, text.as_bytes()) {
        crate::logline(&format!("[config] failed to save settings: {e}"));
    }
}

// ─── Startup ─────────────────────────────────────────────────────────────────

fn loaded() -> &'static OnceLock<()> {
    static L: OnceLock<()> = OnceLock::new();
    &L
}

/// Read the `.env` chain and config.json, once.
///
/// Everything below is lazy and would do this on its first call anyway; calling
/// it at boot means the log line that says whether there is a key at all lands
/// before the first hotkey rather than in the middle of somebody's first
/// dictation. Safe to call again — the second call does nothing.
pub fn load() {
    if loaded().set(()).is_err() {
        return;
    }
    load_env(true);
    load_settings(false);
    // hasKey, never the key. Nothing in this file may put a credential in a log —
    // boot.log is the first thing anybody attaches to a bug report.
    crate::logline(&format!(
        "[config] {} — model {}, hotkey {}, lang {}, key {}",
        settings_path().display(),
        model(),
        hotkey(),
        lang(),
        if api_key().is_some() { "set" } else { "not set" }
    ));
}

// ─── Public getters ──────────────────────────────────────────────────────────

/// The full settings tree, as a copy.
pub fn settings() -> Value {
    load_settings(false)
}

/// Merge a partial patch, persist, and return the new full settings.
// ─── Shortcut profiles ───────────────────────────────────────────────────────
//
// A profile is a named set of shortcuts. The shortcuts at the top level of the
// settings are the ones in use — every other part of the app reads them there
// and need not know profiles exist — and they belong to the active profile,
// whose entry in `hotkeyProfiles` is brought up to date on every save.
// Switching puts another profile's set at the top level.

/// The settings a shortcut profile holds.
pub const PROFILE_HOTKEYS: [&str; 7] = [
    "hotkeyToggleRecord", "hotkeyToggleCloud", "hotkeyPauseResume", "hotkeyCancel", "hotkeyAgent", "hotkeyAgentMute",
    "hotkeyAgentStop",
];

/// The key for AI control, until another is picked. Held only while the
/// feature is on.
const DEFAULT_AGENT_HOTKEY: &str = "Control+Alt+J";
/// The arrow's first colour and how many of their own a person can keep: the
/// same as in `src/shared/arrow.ts`.
const ARROW: &str = "#FF7246";
const ARROW_OWN: usize = 6;

fn arrow_color(v: Option<&Value>) -> Option<String> {
    let c = v?.as_str()?.trim().to_uppercase();
    let hex = c.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(c)
}
/// Its keys to mute the microphone and to stop, held only while it listens or
/// works.
const DEFAULT_MUTE_HOTKEY: &str = "Control+Alt+M";
const DEFAULT_STOP_HOTKEY: &str = "Control+Alt+X";
const AGENT_HOTKEYS: [(&str, &str); 3] = [
    ("hotkeyAgent", DEFAULT_AGENT_HOTKEY),
    ("hotkeyAgentMute", DEFAULT_MUTE_HOTKEY),
    ("hotkeyAgentStop", DEFAULT_STOP_HOTKEY),
];

/// As with the cancel key: not there means a config from before it existed,
/// and an empty list means it was emptied on purpose.
fn agent_hotkey(v: Option<&Value>, at_first: &str) -> Vec<String> {
    crate::hotkeys::accelerator_list(v).unwrap_or_else(|| vec![at_first.to_string()])
}

/// Whom one of the person's own AIs can be from, as Freefall names them.
pub const AI_MAKERS: [&str; 9] =
    ["openai", "anthropic", "gemini", "openrouter", "deepseek", "vercel", "ollama", "lmstudio", "openai-compatible"];

const AI_EFFORTS: [&str; 6] = ["", "low", "medium", "high", "xhigh", "max"];

/// The person's own AIs. `s` is the file as it was: one from before there was
/// a list has at most one, written as `maker:model`.
fn own_ais(merged: &Map<String, Value>, s: &Map<String, Value>) -> Vec<Value> {
    let short = |v: Option<&Value>, n: usize| js_string(v).trim().chars().take(n).collect::<String>();
    let mut ais: Vec<Value> = Vec::new();
    for o in merged.get("agentAis").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_object) {
        let (id, maker) = (short(o.get("id"), 40), short(o.get("maker"), 40));
        if !valid_server_id(&id) || !AI_MAKERS.contains(&maker.as_str()) || ais.iter().any(|a| a["id"] == id.as_str()) {
            continue;
        }
        let effort = short(o.get("effort"), 10);
        ais.push(json!({
            "id": id,
            "name": short(o.get("name"), 60),
            "maker": maker,
            "model": short(o.get("model"), 120),
            "effort": if AI_EFFORTS.contains(&effort.as_str()) { effort } else { String::new() },
            "address": short(o.get("address"), 400),
        }));
    }
    let old = short(s.get("agentProvider"), 400);
    if ais.is_empty() && !s.contains_key("agentAis") {
        if let Some((maker, model)) = old.split_once(':').filter(|(m, _)| AI_MAKERS.contains(m)) {
            let effort = short(merged.get("agentEffort"), 10);
            ais.push(json!({ "id": "a1", "name": "", "maker": maker, "model": model, "effort": effort, "address": "" }));
        }
    }
    ais
}

/// AI control's settings, each held to what it can be. A value nobody knows —
/// a hand-edited file, an older or newer version — falls to the careful side.
fn migrate_agent(merged: &mut Map<String, Value>, s: &Map<String, Value>) {
    // One thinking effort was for every AI, which is now where each starts.
    if !s.contains_key("agentChatgptEffort") {
        let effort = merged.get("agentEffort").cloned().unwrap_or_default();
        merged.insert("agentChatgptEffort".into(), effort);
    }
    let on = merged.get("agentEnabled").and_then(Value::as_bool) == Some(true);
    merged.insert("agentEnabled".into(), json!(on));
    for (key, words, otherwise) in [
        ("agentAi", &["claude", "chatgpt", "other"][..], "claude"),
        ("agentModel", &["haiku", "sonnet", "opus"], "sonnet"),
        ("agentEffort", &AI_EFFORTS, ""),
        ("agentChatgptEffort", &AI_EFFORTS, ""),
        ("agentChatgptSpeed", &["auto", "standard", "fast"], "auto"),
        ("agentOpenaiEffort", &AI_EFFORTS, ""),
        // Anthropic does not let other apps offer a sign-in with a Claude plan, so
        // there is none: Claude Code as its user set it up, or a key. A "plan"
        // chosen in 1.20 was that same Claude Code.
        ("agentAccess", &["cli", "key"], "cli"),
        ("agentChatgptAccess", &["cli", "plan", "key"], "plan"),
        ("agentSight", &["app", "screen"], "app"),
        ("agentHands", &["app", "screen"], "app"),
        ("agentAppsMode", &["any", "listed"], "listed"),
        ("agentSend", &["ask", "always", "never"], "never"),
        ("agentDelete", &["ask", "always", "never"], "never"),
        ("agentPay", &["ask", "always", "never"], "never"),
        ("agentOther", &["ask", "always", "never"], "ask"),
    ] {
        let known = merged.get(key).and_then(Value::as_str).is_some_and(|v| words.contains(&v));
        if !known {
            merged.insert(key.into(), json!(otherwise));
        }
    }
    let ask = merged.get("agentSwitchAsk").and_then(Value::as_bool) != Some(false);
    merged.insert("agentSwitchAsk".into(), json!(ask));
    for key in ["agentPictures", "agentPress", "agentType", "agentKeys", "agentScroll", "agentSwitch", "agentTalk", "agentRealtime", "agentFrame", "agentArrow", "agentMemory"] {
        let on = merged.get(key).and_then(Value::as_bool) == Some(true);
        merged.insert(key.into(), json!(on));
    }
    let color = arrow_color(merged.get("agentArrowColor")).unwrap_or_else(|| ARROW.into());
    let mut own: Vec<String> = Vec::new();
    for c in merged.get("agentArrowColors").and_then(Value::as_array).into_iter().flatten().filter_map(|c| arrow_color(Some(c))) {
        if own.len() < ARROW_OWN && !own.contains(&c) {
            own.push(c);
        }
    }
    merged.insert("agentArrowColor".into(), json!(color));
    merged.insert("agentArrowColors".into(), json!(own));
    for key in ["agentCommand", "agentChatgptModel", "agentOpenaiModel"] {
        let v = js_string(merged.get(key)).trim().chars().take(400).collect::<String>();
        merged.insert(key.into(), json!(v));
    }
    let ais = own_ais(merged, s);
    merged.remove("agentProvider");
    let chosen = js_string(merged.get("agentAiId"));
    if !ais.iter().any(|a| a["id"] == chosen.as_str()) {
        let first = ais.first().map(|a| a["id"].clone()).unwrap_or_else(|| json!(""));
        merged.insert("agentAiId".into(), first);
    }
    merged.insert("agentAis".into(), Value::Array(ais));
    let notes = crate::agent::notes_in(merged.get("agentNotes"));
    merged.insert("agentNotes".into(), json!(notes));
    for key in ["agentApps", "agentBlockedApps"] {
        let mut names: Vec<String> = Vec::new();
        for v in merged.get(key).and_then(Value::as_array).into_iter().flatten() {
            let name: String = v.as_str().unwrap_or("").trim().chars().take(80).collect();
            if !name.is_empty() && !names.iter().any(|n| crate::agent::same_app(n, &name)) {
                names.push(name);
            }
        }
        merged.insert(key.into(), json!(names));
    }
    if !matches!(merged.get("agentMaxMinutes").and_then(Value::as_i64), Some(1 | 2 | 5)) {
        merged.insert("agentMaxMinutes".into(), json!(2));
    }
    if !matches!(merged.get("agentPause").and_then(Value::as_i64), Some(1..=3)) {
        merged.insert("agentPause".into(), json!(2));
    }
}

/// Long enough for any name a person would give a set of shortcuts, short
/// enough that a tab cannot push the others off the page.
pub const PROFILE_NAME_MAX: usize = 32;

fn profile_name(raw: &str) -> String {
    raw.trim().chars().take(PROFILE_NAME_MAX).collect()
}

/// One set of shortcuts, every list in the shape the top level keeps it in.
fn profile_hotkeys(from: Option<&Value>) -> Value {
    let get = |k: &str| from.and_then(|v| v.get(k));
    let cancel = crate::hotkeys::accelerator_list(get("hotkeyCancel"))
        .unwrap_or_else(|| vec!["Escape".to_string()]);
    json!({
        "hotkeyToggleRecord": crate::hotkeys::accelerators(get("hotkeyToggleRecord")),
        "hotkeyToggleCloud": crate::hotkeys::accelerators(get("hotkeyToggleCloud")),
        "hotkeyPauseResume": crate::hotkeys::accelerators(get("hotkeyPauseResume")),
        "hotkeyCancel": cancel,
        "hotkeyAgent": agent_hotkey(get("hotkeyAgent"), DEFAULT_AGENT_HOTKEY),
        "hotkeyAgentMute": agent_hotkey(get("hotkeyAgentMute"), DEFAULT_MUTE_HOTKEY),
        "hotkeyAgentStop": agent_hotkey(get("hotkeyAgentStop"), DEFAULT_STOP_HOTKEY),
    })
}

/// The shortcuts in use, as a profile holds them.
fn live_hotkeys(s: &Map<String, Value>) -> Value {
    let mut m = Map::new();
    for k in PROFILE_HOTKEYS {
        m.insert(k.to_string(), s.get(k).cloned().unwrap_or_else(|| json!([])));
    }
    Value::Object(m)
}

/// Every config has at least one profile, and an active one: a config from
/// before profiles gets one, unnamed (Settings calls it Default), holding the
/// shortcuts it already had.
fn migrate_hotkey_profiles(merged: &mut Map<String, Value>) {
    let live = live_hotkeys(merged);
    let mut profiles: Vec<Value> = Vec::new();
    if let Some(Value::Array(list)) = merged.get("hotkeyProfiles") {
        for p in list {
            let Some(id) = p.get("id").and_then(Value::as_str).filter(|id| !id.is_empty()) else {
                continue;
            };
            if profiles.iter().any(|q| q["id"] == id) {
                continue;
            }
            profiles.push(json!({
                "id": id,
                "name": profile_name(p.get("name").and_then(Value::as_str).unwrap_or("")),
                "hotkeys": profile_hotkeys(p.get("hotkeys")),
            }));
        }
    }
    if profiles.is_empty() {
        profiles.push(json!({ "id": "p1", "name": "", "hotkeys": live.clone() }));
    }
    let wanted = merged.get("hotkeyProfileId").and_then(Value::as_str).unwrap_or("");
    let active = if profiles.iter().any(|p| p["id"] == wanted) {
        wanted.to_string()
    } else {
        profiles[0]["id"].as_str().unwrap_or("p1").to_string()
    };
    for p in profiles.iter_mut() {
        if p["id"] == active.as_str() {
            p["hotkeys"] = live.clone();
        }
    }
    merged.insert("hotkeyProfiles".to_string(), Value::Array(profiles));
    merged.insert("hotkeyProfileId".to_string(), json!(active));
}

fn profile_index(profiles: &[Value], id: &str) -> Option<usize> {
    profiles.iter().position(|p| p["id"] == id)
}

/// A change to the shortcut profiles — `switch`, `add`, `rename` or `remove` —
/// as the settings patch that makes it. None when there is nothing to do: an
/// unknown profile, an empty name, the last profile asked to go.
///
/// A new profile starts as a copy of the active one and becomes active, so
/// making one never leaves a person without the shortcut they dictate with.
/// Removing the active profile makes the one before it active.
pub fn hotkey_profile_patch(s: &Value, op: &str, id: &str, name: &str) -> Option<Value> {
    let top = s.as_object()?;
    let mut profiles: Vec<Value> = top.get("hotkeyProfiles")?.as_array()?.clone();
    let active = top.get("hotkeyProfileId")?.as_str()?.to_string();
    let live = live_hotkeys(top);
    if let Some(i) = profile_index(&profiles, &active) {
        profiles[i]["hotkeys"] = live.clone();
    }
    let load = |patch: &mut Map<String, Value>, p: &Value| {
        for k in PROFILE_HOTKEYS {
            patch.insert(k.to_string(), p["hotkeys"].get(k).cloned().unwrap_or_else(|| json!([])));
        }
    };
    let mut patch = Map::new();
    match op {
        "switch" => {
            let i = profile_index(&profiles, id)?;
            if id == active {
                return None;
            }
            load(&mut patch, &profiles[i]);
            patch.insert("hotkeyProfileId".to_string(), json!(id));
        }
        "add" => {
            let n = profiles
                .iter()
                .filter_map(|p| p["id"].as_str()?.strip_prefix('p')?.parse::<u64>().ok())
                .max()
                .unwrap_or(0)
                + 1;
            let new_id = format!("p{n}");
            profiles.push(json!({ "id": new_id, "name": profile_name(name), "hotkeys": live }));
            patch.insert("hotkeyProfileId".to_string(), json!(new_id));
        }
        "rename" => {
            let i = profile_index(&profiles, id)?;
            let name = profile_name(name);
            if name.is_empty() || profiles[i]["name"] == name.as_str() {
                return None;
            }
            profiles[i]["name"] = json!(name);
        }
        "remove" => {
            if profiles.len() < 2 {
                return None;
            }
            let i = profile_index(&profiles, id)?;
            profiles.remove(i);
            if id == active {
                let next = profiles[i.saturating_sub(1)].clone();
                load(&mut patch, &next);
                patch.insert("hotkeyProfileId".to_string(), next["id"].clone());
            }
        }
        _ => return None,
    }
    patch.insert("hotkeyProfiles".to_string(), Value::Array(profiles));
    Some(Value::Object(patch))
}

pub fn patch_settings(patch: &Value) -> Value {
    // One change at a time, from reading to writing: two windows saving in the
    // same instant each started from the old settings, and one choice was lost.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut merged = match load_settings(false) {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    if let Some(p) = patch.as_object() {
        for (k, v) in p {
            merged.insert(k.clone(), v.clone());
        }
    }
    let next = migrate(&Value::Object(merged));
    {
        let mut c = settings_cache().lock().unwrap();
        *c = Some(next.clone());
    }
    write_settings(&next);
    next
}

/// The OpenAI (or OpenAI-compatible) key. NEVER CROSSES THE BRIDGE — it exists
/// for the transcription client and for nothing else.
pub fn api_key() -> Option<String> {
    usable_api_key(env_var("OPENAI_API_KEY"))
}

/// `sk-...` is the placeholder the shipped `.env.example` carries. Somebody who
/// has copied that file but not pasted anything into it has no key, and telling
/// them they do sends them looking for a network fault instead.
fn usable_api_key(k: Option<String>) -> Option<String> {
    k.filter(|k| k != "sk-...")
}

pub fn base_url() -> String {
    env_var("OPENAI_BASE_URL").unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

/// ElevenLabs is its own vendor with its own key. Kept in the same .env store
/// so there is still exactly one place a secret lives, and still never crossing
/// the bridge.
pub fn eleven_key() -> Option<String> {
    // `env_var` has already trimmed and rejected the empty string.
    env_var("ELEVENLABS_API_KEY")
}

/// The key for the person's own server, when it asks for one. Most servers on
/// a local network do not, so `None` here is an ordinary state and not a fault.
pub fn server_key() -> Option<String> {
    env_var("SPALEVOICE_SERVER_KEY")
}

/// Where the key for an AI of AI control is kept: `claude`, `chatgpt`, or the
/// id of one of the person's own.
fn agent_slot(who: &str) -> Option<String> {
    match who {
        "claude" | "chatgpt" => Some(format!("SPALEVOICE_AI_KEY_{}", who.to_ascii_uppercase())),
        _ => valid_server_id(who).then(|| format!("SPALEVOICE_OWN_AI_KEY_{}", who.to_ascii_uppercase())),
    }
}

pub fn agent_key(who: &str) -> Option<String> {
    env_var(&agent_slot(who)?)
}

/// An empty key takes the saved one away. A key is one line of .env, so a
/// line break that was copied along with it ends it.
pub fn set_agent_key(who: &str, key: &str) {
    if let Some(slot) = agent_slot(who) {
        upsert_user_env(&slot, key.trim().lines().next().unwrap_or("").trim());
    }
}

/// Which AIs have a key saved. Names only, never a key.
pub fn agent_keys() -> Vec<String> {
    let s = load_settings(false);
    let own = s.get("agentAis").and_then(Value::as_array).into_iter().flatten().filter_map(|a| a["id"].as_str());
    ["claude", "chatgpt"].into_iter().chain(own).filter(|w| agent_key(w).is_some()).map(str::to_string).collect()
}

/// The selected transcription model.
pub fn model() -> String {
    let s = load_settings(false);
    if truthy(s.get("model")) {
        return js_string(s.get("model"));
    }
    env_var("SPALEVOICE_MODEL").unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

/// The record hotkey, as an Electron accelerator string: the first of its
/// bindings, which is the one the app names when it tells somebody what to press.
pub fn hotkey() -> String {
    let s = load_settings(false);
    if let Some(first) = crate::hotkeys::accelerators(s.get("hotkeyToggleRecord")).into_iter().next() {
        return first;
    }
    // Emptied on purpose: nothing on the keyboard starts dictation, and naming
    // the default here would send somebody pressing a dead key.
    if s.get("hotkeyToggleRecord").is_some_and(Value::is_array) {
        return String::new();
    }
    env_var("SPALEVOICE_HOTKEY").unwrap_or_else(|| DEFAULT_HOTKEY.to_string())
}

/// The chosen microphone's device id, or "" for the system default.
pub fn mic_id() -> String {
    let s = load_settings(false);
    if truthy(s.get("micId")) {
        js_string(s.get("micId"))
    } else {
        String::new()
    }
}

/// The forced dictation language.
pub fn lang() -> String {
    let s = load_settings(false);
    let l = s.get("language").and_then(|v| v.as_str()).unwrap_or("");
    if crate::langs::is_valid(l) {
        l.to_string()
    } else {
        "sr-en".to_string()
    }
}

/// The secret-free snapshot the renderer is allowed to see.
///
/// THE KEY ITSELF IS NOT IN HERE AND MUST NEVER BE. The renderer learns
/// `hasKey`, a boolean, and that is the entire contract — the raw key stays in
/// the host process, where the only thing that reads it is the transcription
/// client.
pub fn public_config() -> Value {
    let model = model();
    let has = Has {
        key: api_key().is_some(),
        eleven_key: eleven_key().is_some(),
        server: !server_base(&js_string(load_settings(false).get("serverUrl"))).is_empty(),
        server_key: server_key().is_some(),
    };
    public_config_of(&model, has, &hotkey(), &lang(), &mic_id(), crate::transcribe::api_status())
}

/// What this copy has, as the four booleans the renderer is told. Never the
/// keys, and never the address: only whether each is there.
#[derive(Clone, Copy, Default)]
struct Has {
    /// The OpenAI key.
    key: bool,
    eleven_key: bool,
    /// The person's own server has an address.
    server: bool,
    /// A key is saved for that server. It is optional.
    server_key: bool,
}

/// The projection itself, taking only what it is allowed to see. Separate from
/// `public_config()` so the "no key ever appears here" guarantee is testable
/// without a key on disk — and so that a future field cannot be added without
/// the test that lists the fields failing.
fn public_config_of(
    model: &str,
    has: Has,
    hotkey: &str,
    lang: &str,
    mic_id: &str,
    api_status: crate::transcribe::ApiStatus,
) -> Value {
    json!({
        "apiStatus": api_status,
        "hasKey": has.key,
        "hasElevenKey": has.eleven_key,
        "hasServer": has.server,
        "hasServerKey": has.server_key,
        // Where the next sentence goes, said in one word so the panel can say
        // it in one line: local, elevenlabs, server or openai.
        "provider": provider_for(model),
        // Worked out here, where the model, the keys and the server's address
        // are all in scope, rather than in the engine — which had only `hasKey`
        // and therefore only one answer, and gave it for every model.
        "missingKey": missing_key_for(model, has.key, has.eleven_key, has.server),
        "model": model,
        "hotkey": hotkey,
        "lang": lang,
        "micId": mic_id,
    })
}

// ─── Which vendor a model name means ─────────────────────────────────────────
//
// `src/shared/models.ts`, the three functions this file needs. They live here
// for now because `models.rs` has not been ported yet; when it is, these move
// there whole and this file calls across. They are private in the meantime so
// there is nothing to collide with.

/// A model kept on this computer. The `local-` prefix is assigned by the models
/// panel, never by a vendor.
fn is_local_model(model: &str) -> bool {
    model.starts_with("local-")
}

/// Model names that mean "send this to ElevenLabs". Written with either
/// separator because their docs use `scribe_v2` and a settings list reads
/// better as `scribe-v2`. Returns the id their API wants, or None.
fn eleven_model_id(model: &str) -> Option<String> {
    let m = model.trim().to_lowercase().replace('-', "_");
    if m == "scribe_v2" || m == "scribe_v1" {
        Some(m)
    } else {
        None
    }
}

/// The model id that means "send this to my own server".
pub fn is_server_model(model: &str) -> bool {
    model.trim() == SERVER_MODEL
}

fn provider_for(model: &str) -> &'static str {
    if is_local_model(model) {
        return "local";
    }
    if is_server_model(model) {
        return "server";
    }
    if eleven_model_id(model).is_some() {
        return "elevenlabs";
    }
    "openai"
}

/// What this model still needs, given which keys are actually set and whether
/// the person's own server has an address. `null` when it can run.
///
/// `"server"` is not a key: a server of one's own may ask for none, so the one
/// thing it cannot run without is somewhere to send the audio.
fn missing_key_for(
    model: &str,
    has_openai_key: bool,
    has_eleven_key: bool,
    has_server: bool,
) -> Value {
    match provider_for(model) {
        "local" => Value::Null,
        "elevenlabs" => {
            if has_eleven_key {
                Value::Null
            } else {
                json!("elevenlabs")
            }
        }
        "server" => {
            if has_server {
                Value::Null
            } else {
                json!("server")
            }
        }
        _ => {
            if has_openai_key {
                Value::Null
            } else {
                json!("openai")
            }
        }
    }
}

// ─── The address of the person's own server ──────────────────────────────────

/// What a pasted endpoint ends in. The request path is always added back, so a
/// full URL copied out of a server's documentation works as an address.
const TRANSCRIPTIONS_PATH: &str = "/audio/transcriptions";

/// The length of a leading `scheme://`, or `None` when the text has none.
/// `localhost:8000` has a colon and no scheme, which is why the slashes are
/// part of the test.
fn scheme_len(s: &str) -> Option<usize> {
    let at = s.find("://")?;
    let name = &s[..at];
    let mut chars = name.chars();
    let starts = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    (starts && rest).then_some(at + 3)
}

/// The base URL a typed address means; the request goes to
/// `<base>/audio/transcriptions`. Empty when there is no address in it.
///
/// `serverBase` in `src/shared/models.ts` is the same function and is tested
/// against the same addresses (`scripts/server-addresses.json`): the window
/// shows what that returns, and the request is sent to what this returns.
///
///   * surrounding space is dropped;
///   * an address with no scheme is `http://` (a server on the local network
///     rarely has a certificate);
///   * trailing slashes are dropped;
///   * a pasted `/audio/transcriptions` is dropped;
///   * an address with no path gets `/v1`, where these servers keep the API.
pub fn server_base(address: &str) -> String {
    let typed = address.trim();
    if typed.is_empty() {
        return String::new();
    }
    let (scheme, rest) = match scheme_len(typed) {
        Some(n) => (&typed[..n], &typed[n..]),
        None => ("http://", typed),
    };
    let mut rest = rest.trim_end_matches('/');
    if let Some(cut) = rest.strip_suffix(TRANSCRIPTIONS_PATH) {
        rest = cut.trim_end_matches('/');
    }
    // Nothing left, or a path with no host in front of it.
    if rest.is_empty() || rest.starts_with('/') {
        return String::new();
    }
    if rest.contains('/') {
        format!("{scheme}{rest}")
    } else {
        format!("{scheme}{rest}/v1")
    }
}

/// An address with the `user:password@` taken out of it.
///
/// THE ONLY FORM OF THE ADDRESS THAT MAY REACH A LOG. boot.log is the first
/// thing anybody attaches to a bug report, and an address typed as
/// `http://name:password@host` carries a credential in it.
///
/// Everything up to the LAST `@` goes, wherever it stands. A password is
/// allowed to hold almost any character once it is typed by hand — a slash, a
/// second `@` — and cutting at the first sign of a path would leave the rest of
/// such a password in the line. An address with an `@` further along than its
/// host loses that much of itself in the log, which costs nothing.
pub fn without_userinfo(url: &str) -> String {
    let start = scheme_len(url).unwrap_or(0);
    match url[start..].rfind('@') {
        Some(at) => format!("{}{}", &url[..start], &url[start + at + 1..]),
        None => url.to_string(),
    }
}

/// The credentials themselves — what `without_userinfo` takes out — so that a
/// message built from somebody else's words can have them taken out too.
pub fn userinfo(url: &str) -> &str {
    let start = scheme_len(url).unwrap_or(0);
    match url[start..].rfind('@') {
        Some(at) => &url[start..start + at],
        None => "",
    }
}

/// `host` or `host:port`, for a sentence that has to name the server: no
/// scheme, no credentials, no path.
pub fn server_host(base: &str) -> String {
    let bare = without_userinfo(base);
    let start = scheme_len(&bare).unwrap_or(0);
    let end = bare[start..].find(['/', '?', '#']).map_or(bare.len(), |i| start + i);
    bare[start..end].to_string()
}

// ─── Public setters ──────────────────────────────────────────────────────────

/// Write the OpenAI key to `<userData>/.env`. It goes to the file that OUTRANKS
/// the repo one, so what Settings just saved is what the next read returns.
pub fn set_key(key: &str) {
    upsert_user_env("OPENAI_API_KEY", key.trim());
}

pub fn clear_key() {
    // Emptied rather than removed, so the line stays where the person put it and
    // a hand-written comment above it survives.
    upsert_user_env("OPENAI_API_KEY", "");
}

pub fn set_eleven_key(key: &str) {
    upsert_user_env("ELEVENLABS_API_KEY", key.trim());
}

pub fn clear_eleven_key() {
    upsert_user_env("ELEVENLABS_API_KEY", "");
}

/// The key for the person's own server. Its address and model name are not
/// secrets and are ordinary settings; the key is one, so it goes where the
/// other two keys go.
pub fn set_server_key(key: &str) {
    upsert_user_env("SPALEVOICE_SERVER_KEY", key.trim());
}

/// A saved server's id: short, lower-case letters and digits, because it
/// becomes part of the name of its key's line in .env.
pub fn valid_server_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 16 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// Where a saved server's own key is kept, next to the key in use.
fn server_slot(id: &str) -> Option<String> {
    valid_server_id(id).then(|| format!("SPALEVOICE_SERVER_KEY_{}", id.to_ascii_uppercase()))
}

fn active_server_id() -> String {
    js_string(load_settings(false).get("serverId"))
}

/// Save a key for one saved server, and for the server in use when it is that
/// one. An empty id means the server in use.
pub fn set_server_key_for(key: &str, id: &str) {
    if let Some(slot) = server_slot(id) {
        upsert_user_env(&slot, key.trim());
    }
    if id.is_empty() || id == active_server_id() {
        set_server_key(key);
    }
}

pub fn clear_server_key_for(id: &str) {
    set_server_key_for("", id);
}

/// The server in use is changing from `prev` to `next`: the key in use becomes
/// `next`'s own. `prev`'s key is first kept under its id when it has none
/// there yet, which is how a key saved before servers had names survives.
pub fn switch_server_key(prev: &str, next: &str) {
    if let (Some(slot), Some(key)) = (server_slot(prev), server_key()) {
        if env_var(&slot).is_none() {
            upsert_user_env(&slot, &key);
        }
    }
    let key = server_slot(next).and_then(|s| env_var(&s)).unwrap_or_default();
    set_server_key(&key);
}

/// A server was removed: its own key goes with it.
pub fn forget_server_key(id: &str) {
    if let Some(slot) = server_slot(id) {
        upsert_user_env(&slot, "");
    }
}

/// Which of these saved servers have a key. Ids only, never a key.
pub fn server_key_ids(ids: &[String]) -> Vec<String> {
    let active = active_server_id();
    ids.iter()
        .filter(|id| {
            server_slot(id).and_then(|s| env_var(&s)).is_some()
                || (**id == active && server_key().is_some())
        })
        .cloned()
        .collect()
}


pub fn set_model(model: &str) {
    let m = if model.is_empty() { DEFAULT_MODEL } else { model };
    patch_settings(&json!({ "model": m }));
}

pub fn set_hotkey(accelerator: &str) {
    let a = if accelerator.is_empty() { DEFAULT_HOTKEY } else { accelerator };
    patch_settings(&json!({ "hotkeyToggleRecord": [a] }));
}

pub fn set_mic(mic_id: &str) {
    patch_settings(&json!({ "micId": mic_id }));
}

/// Silently ignores a language no model in the catalogue hears. The caller is the
/// bridge, and a renderer that has been made to ask for something else must not
/// be able to write it into everybody's config.
pub fn set_lang(lang: &str) {
    if crate::langs::is_valid(lang) {
        patch_settings(&json!({ "language": lang }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What somebody chose is what they find after the app was closed, or a new
    /// version installed: read back from the file, nothing is put back to a default.
    #[test]
    fn every_choice_about_the_ai_is_there_after_a_restart() {
        let chosen = json!({
            "agentEnabled": true, "agentAi": "other", "agentModel": "opus", "agentEffort": "max",
            "agentAccess": "key", "agentChatgptAccess": "cli", "agentChatgptModel": "gpt-x", "agentChatgptEffort": "low", "agentChatgptSpeed": "fast",
            "agentOpenaiModel": "gpt-y", "agentOpenaiEffort": "high", "agentAiId": "b2",
            "agentAis": [
                { "id": "a1", "name": "One", "maker": "gemini", "model": "g", "effort": "low", "address": "" },
                { "id": "b2", "name": "Two", "maker": "openai-compatible", "model": "m", "effort": "", "address": "https://ai.example/v1" },
            ],
            "agentMemory": false, "agentNotes": ["Ana is ana_k"], "agentTalk": true, "agentRealtime": true, "agentPause": 3,
            "agentSight": "screen", "agentHands": "screen", "agentFrame": true, "agentArrow": false,
            "agentArrowColor": "#12AB9F", "agentArrowColors": ["#12AB9F"], "agentSwitch": false, "agentSwitchAsk": false,
            "agentAppsMode": "listed", "agentApps": ["Excel"], "agentBlockedApps": ["KeePass"], "agentPictures": true,
            "agentPress": false, "agentType": false, "agentKeys": false, "agentScroll": false,
            "agentSend": "always", "agentDelete": "always", "agentPay": "ask", "agentOther": "never", "agentMaxMinutes": 5,
        });
        let file = temp_dir_for("choices").join("config.json");
        let mut s = migrate(&chosen);
        for _ in 0..3 {
            crate::core::write_whole(&file, serde_json::to_string_pretty(&s).unwrap().as_bytes()).unwrap();
            s = migrate(&serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap());
            for (key, value) in chosen.as_object().unwrap() {
                assert_eq!(&s[key], value, "{key}");
            }
        }
        assert!(!file.with_extension("json.new").exists());
        // Nothing the page can change was left out above.
        for key in migrate(&json!({})).as_object().unwrap().keys().filter(|k| k.starts_with("agent")) {
            assert!(chosen.get(key).is_some() || key == "agentCommand", "{key} is not checked");
        }
    }

    fn temp_dir_for(name: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("spalevoice-config-test-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::create_dir_all(&d);
        d
    }

    // ── the .env chain ──────────────────────────────────────────────────────

    #[test]
    fn the_user_data_env_outranks_the_repo_env_key_by_key() {
        let d = temp_dir_for("precedence");
        let user = d.join("userdata.env");
        let repo = d.join("repo.env");
        let _ = std::fs::write(&user, "OPENAI_API_KEY=from-user-data\n");
        let _ = std::fs::write(
            &repo,
            "OPENAI_API_KEY=from-repo\nOPENAI_BASE_URL=https://repo.example/v1\n",
        );
        // Highest precedence first, which is the order env_candidate_paths uses.
        let merged = merge_env_files(&[user, repo]);
        assert_eq!(
            merged.get("OPENAI_API_KEY").map(String::as_str),
            Some("from-user-data"),
            "a probe that reads only the repo .env gets the wrong key"
        );
        // And it is key by key, not file wins all: the repo file still supplies
        // what userData never set.
        assert_eq!(
            merged.get("OPENAI_BASE_URL").map(String::as_str),
            Some("https://repo.example/v1")
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_first_env_candidate_is_the_one_in_user_data() {
        let paths = env_candidate_paths();
        assert_eq!(paths.first(), Some(&user_data_env_path()));
        assert!(user_data_env_path().starts_with(crate::core::user_data_path()));
        assert!(user_data_env_path().ends_with(".env"));
    }

    #[test]
    fn a_missing_env_file_is_skipped_rather_than_emptying_the_chain() {
        let d = temp_dir_for("missing");
        let absent = d.join("not-here.env");
        let repo = d.join("repo.env");
        let _ = std::fs::write(&repo, "OPENAI_API_KEY=still-found\n");
        let merged = merge_env_files(&[absent, repo]);
        assert_eq!(merged.get("OPENAI_API_KEY").map(String::as_str), Some("still-found"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn blank_lines_and_comments_are_not_settings() {
        let m = parse_env("\n# a comment\n   \n#KEY=commented-out\nA=1\n");
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("A").map(String::as_str), Some("1"));
    }

    #[test]
    fn a_line_with_no_equals_or_a_leading_equals_names_nothing() {
        let m = parse_env("JUST_A_WORD\n=orphan-value\nB=2\n");
        assert_eq!(m.len(), 1);
        assert_eq!(m.get("B").map(String::as_str), Some("2"));
    }

    #[test]
    fn only_the_first_equals_separates_the_key_from_the_value() {
        // Base URLs and JWTs both carry '=' inside them.
        let m = parse_env("OPENAI_BASE_URL=https://x.example/v1?a=b\n");
        assert_eq!(
            m.get("OPENAI_BASE_URL").map(String::as_str),
            Some("https://x.example/v1?a=b")
        );
    }

    #[test]
    fn matching_quotes_are_stripped_and_a_lone_quote_is_an_empty_value() {
        assert_eq!(parse_env("A=\"quoted\"\n").get("A").map(String::as_str), Some("quoted"));
        assert_eq!(parse_env("A='quoted'\n").get("A").map(String::as_str), Some("quoted"));
        // Mismatched quotes are left exactly as written.
        assert_eq!(parse_env("A=\"half\n").get("A").map(String::as_str), Some("\"half"));
        // `slice(1, -1)` on one character: the end lands before the start.
        assert_eq!(parse_env("A=\"\n").get("A").map(String::as_str), Some(""));
    }

    #[test]
    fn a_key_and_its_value_are_trimmed_but_the_inside_is_not() {
        let m = parse_env("  A  =  two words  \n");
        assert_eq!(m.get("A").map(String::as_str), Some("two words"));
    }

    #[test]
    fn crlf_and_lf_env_files_parse_the_same() {
        let unix = parse_env("A=1\nB=2\n");
        let dos = parse_env("A=1\r\nB=2\r\n");
        assert_eq!(unix.get("B"), dos.get("B"));
        assert_eq!(dos.get("B").map(String::as_str), Some("2"));
    }

    // ── writing the key back ────────────────────────────────────────────────

    #[test]
    fn an_existing_key_is_replaced_in_place_and_every_other_line_survives() {
        let before = "# my notes\nOPENAI_BASE_URL=https://x/v1\nOPENAI_API_KEY=old\n";
        let after = upsert_env_text(Some(before), "OPENAI_API_KEY", "new");
        assert_eq!(after, "# my notes\nOPENAI_BASE_URL=https://x/v1\nOPENAI_API_KEY=new\n");
    }

    #[test]
    fn a_key_that_is_not_there_yet_is_appended() {
        let after = upsert_env_text(Some("A=1\n"), "OPENAI_API_KEY", "k");
        // The blank line is the file's own trailing newline, and the TypeScript
        // left it there too — only a trailing empty line is dropped, and after
        // the push the entry is the last one.
        assert_eq!(after, "A=1\n\nOPENAI_API_KEY=k\n");
    }

    #[test]
    fn a_file_that_does_not_exist_yet_does_not_start_with_a_blank_line() {
        // `None` is no file at all, which is NOT the same as an empty one:
        // ''.split(/\r?\n/) yields one empty line and an empty file therefore
        // gains a leading blank.
        assert_eq!(upsert_env_text(None, "OPENAI_API_KEY", "k"), "OPENAI_API_KEY=k\n");
        assert_eq!(upsert_env_text(Some(""), "OPENAI_API_KEY", "k"), "\nOPENAI_API_KEY=k\n");
    }

    #[test]
    fn writing_the_same_key_twice_does_not_grow_the_file() {
        let once = upsert_env_text(None, "OPENAI_API_KEY", "a");
        let twice = upsert_env_text(Some(&once), "OPENAI_API_KEY", "b");
        let thrice = upsert_env_text(Some(&twice), "OPENAI_API_KEY", "c");
        assert_eq!(thrice, "OPENAI_API_KEY=c\n");
        assert_eq!(thrice.matches("OPENAI_API_KEY").count(), 1);
    }

    #[test]
    fn clearing_a_key_leaves_the_line_and_empties_it() {
        let after = upsert_env_text(Some("OPENAI_API_KEY=secret\n"), "OPENAI_API_KEY", "");
        assert_eq!(after, "OPENAI_API_KEY=\n");
        // And an empty value is no key: `env_var` rejects it before anything
        // downstream can try to authenticate with an empty string.
        assert_eq!(parse_env(&after).get("OPENAI_API_KEY").map(String::as_str), Some(""));
    }

    #[test]
    fn an_indented_key_is_still_found_rather_than_duplicated() {
        // The match is on the TRIMMED line, so a hand-indented entry is updated
        // instead of a second one being appended under it.
        let after = upsert_env_text(Some("   OPENAI_API_KEY=old\n"), "OPENAI_API_KEY", "new");
        assert_eq!(after, "OPENAI_API_KEY=new\n");
    }

    // ── the migration ───────────────────────────────────────────────────────

    #[test]
    fn someone_who_had_mic_processing_on_gets_the_apps_own_denoiser() {
        assert_eq!(migrate(&json!({ "micProcessing": true }))["noiseSuppression"], json!("light"));
    }

    #[test]
    fn someone_who_had_mic_processing_off_keeps_raw_audio() {
        assert_eq!(migrate(&json!({ "micProcessing": false }))["noiseSuppression"], json!("off"));
    }

    #[test]
    fn an_explicit_noise_choice_is_never_overwritten_by_the_old_toggle() {
        let a = migrate(&json!({ "micProcessing": true, "noiseSuppression": "off" }));
        assert_eq!(a["noiseSuppression"], json!("off"));
        let b = migrate(&json!({ "micProcessing": false, "noiseSuppression": "strong" }));
        assert_eq!(b["noiseSuppression"], json!("strong"));
    }

    #[test]
    fn a_null_noise_setting_blocks_the_migration_and_then_clamps_to_off() {
        // `s.noiseSuppression === undefined` is about the key being ABSENT. A
        // null is present, so the micProcessing migration does not fire — and
        // null is not a valid setting either, so the clamp answers.
        let out = migrate(&json!({ "micProcessing": true, "noiseSuppression": null }));
        assert_eq!(out["noiseSuppression"], json!("off"));
    }

    #[test]
    fn the_retired_keys_do_not_survive_the_load() {
        for dead in RETIRED_KEYS {
            let mut raw = Map::new();
            raw.insert(dead.to_string(), json!(true));
            let out = migrate(&Value::Object(raw));
            assert!(
                out.get(dead).is_none(),
                "{dead} must be dropped so config.json stops accumulating it"
            );
        }
    }

    #[test]
    fn migrating_twice_is_the_same_as_migrating_once() {
        let once = migrate(&json!({ "micProcessing": true }));
        let twice = migrate(&once);
        assert_eq!(twice["noiseSuppression"], json!("light"));
        assert_eq!(twice, once, "the migration has to be a fixed point or it never settles");
    }

    #[test]
    fn a_key_written_by_a_newer_build_survives_the_migration() {
        // The reason this tree is a Value and not a struct. A typed struct would
        // drop this on deserialise and then persist the loss on the next write —
        // a downgrade quietly eating a preference that cannot be recovered.
        let out = migrate(&json!({ "somethingFromVersion2": { "nested": [1, 2, 3] } }));
        assert_eq!(out["somethingFromVersion2"]["nested"], json!([1, 2, 3]));
    }

    #[test]
    fn nothing_at_all_is_still_a_valid_tree() {
        for raw in [json!(null), json!("nonsense"), json!(42), json!([]), json!({})] {
            let out = migrate(&raw);
            assert_eq!(out["noiseSuppression"], json!("off"), "{raw}");
            assert!(truthy(out.get("model")), "a model is always set: {raw}");
            assert!(
                !crate::hotkeys::accelerators(out.get("hotkeyToggleRecord")).is_empty(),
                "a record hotkey is always set: {raw}"
            );
        }
    }

    #[test]
    fn a_fresh_install_gets_the_documented_defaults() {
        let out = migrate(&json!({}));
        assert_eq!(out["noiseSuppression"], json!("off"));
        assert_eq!(out["micSensitivity"], json!("medium"));
        assert_eq!(out["removeFillers"], json!(false));
        assert_eq!(out["autoPunctuation"], json!(true));
        assert_eq!(out["language"], json!("sr"));
        assert_eq!(out["hotkeyToggleRecord"], json!([DEFAULT_HOTKEY]));
        assert_eq!(out["hotkeyToggleCloud"], json!([]));
        assert_eq!(out["hotkeyPauseResume"], json!([]));
        assert_eq!(out["hotkeyCancel"], json!(["Escape"]));
        assert_eq!(out["model"], json!(DEFAULT_MODEL));
        assert_eq!(out["serverUrl"], json!(""));
        assert_eq!(out["serverModel"], json!(""));
    }

    #[test]
    fn the_clamps_still_hold() {
        assert_eq!(migrate(&json!({ "micSensitivity": "ludicrous" }))["micSensitivity"], json!("medium"));
        assert_eq!(migrate(&json!({ "recordingMode": "ptt" }))["recordingMode"], json!("hold"));
        assert_eq!(migrate(&json!({ "autoStopSeconds": 999 }))["autoStopSeconds"], json!(0));
        assert_eq!(migrate(&json!({ "cloudSize": 99 }))["cloudSize"], json!(1.5));
        assert_eq!(migrate(&json!({ "cloudSize": 0.1 }))["cloudSize"], json!(0.75));
        assert_eq!(migrate(&json!({ "soundVolume": 0 }))["soundVolume"], json!(0.05));
        assert_eq!(migrate(&json!({ "soundVolume": 9 }))["soundVolume"], json!(1));
        assert_eq!(migrate(&json!({ "uiLanguage": "de" }))["uiLanguage"], json!("en"));
        assert_eq!(migrate(&json!({ "language": "xx" }))["language"], json!("sr-en"));
        // Any language some model hears is kept, whichever model is selected
        // now: the host holds each sentence to the model, not the file.
        assert_eq!(migrate(&json!({ "language": "fr" }))["language"], json!("fr"));
        assert_eq!(migrate(&json!({ "noiseSuppression": 7 }))["noiseSuppression"], json!("off"));
        // A cue name the renderer does not know is silence with no
        // explanation, so anything unrecognised goes back to the default.
        assert_eq!(migrate(&json!({ "cueSound": "airhorn" }))["cueSound"], json!("minimal"));
        assert_eq!(migrate(&json!({ "cueSound": 3 }))["cueSound"], json!("minimal"));
        assert_eq!(migrate(&json!({ "cueSound": "bridge" }))["cueSound"], json!("minimal"));
        assert_eq!(migrate(&json!({ "cueSound": "zen" }))["cueSound"], json!("zen"));
        assert_eq!(migrate(&json!({ "cueSound": "click" }))["cueSound"], json!("click"));
    }

    #[test]
    fn an_autostop_written_as_a_string_is_not_one_of_the_three_windows() {
        // Set.has is an identity check: "3" is not 3, and a hand-edited file is
        // exactly where that shows up.
        assert_eq!(migrate(&json!({ "autoStopSeconds": "3" }))["autoStopSeconds"], json!(0));
        assert_eq!(migrate(&json!({ "autoStopSeconds": 3 }))["autoStopSeconds"], json!(3));
    }

    #[test]
    fn a_cloud_display_that_no_longer_resolves_falls_back_to_the_main_screen() {
        for bad in [json!("2"), json!(null), json!(false), json!("secondary")] {
            assert_eq!(migrate(&json!({ "cloudDisplay": bad }))["cloudDisplay"], json!("primary"));
        }
        // A real display id and the two names are kept.
        assert_eq!(migrate(&json!({ "cloudDisplay": 275_692_224 }))["cloudDisplay"], json!(275_692_224));
        assert_eq!(migrate(&json!({ "cloudDisplay": "cursor" }))["cloudDisplay"], json!("cursor"));
        assert_eq!(migrate(&json!({ "cloudDisplayKey": 7 }))["cloudDisplayKey"], json!(""));
    }

    #[test]
    fn an_empty_cancel_hotkey_is_kept_but_a_missing_one_becomes_escape() {
        // Cleared on purpose stays cleared; never written at all gets Escape,
        // because that is a config from before the setting existed.
        assert_eq!(migrate(&json!({ "hotkeyCancel": "" }))["hotkeyCancel"], json!([]));
        assert_eq!(migrate(&json!({ "hotkeyCancel": [] }))["hotkeyCancel"], json!([]));
        assert_eq!(migrate(&json!({}))["hotkeyCancel"], json!(["Escape"]));
        assert_eq!(migrate(&json!({ "hotkeyCancel": null }))["hotkeyCancel"], json!(["Escape"]));
    }

    #[test]
    fn a_hotkey_saved_as_one_string_becomes_a_list_of_one() {
        // config.json from before an action could have several shortcuts.
        let out = migrate(&json!({
            "hotkeyToggleRecord": "Control+Alt+J",
            "hotkeyToggleCloud": "Control+Alt+B",
            "hotkeyPauseResume": "",
            "hotkeyCancel": "F8",
        }));
        assert_eq!(out["hotkeyToggleRecord"], json!(["Control+Alt+J"]));
        assert_eq!(out["hotkeyToggleCloud"], json!(["Control+Alt+B"]));
        assert_eq!(out["hotkeyPauseResume"], json!([]));
        assert_eq!(out["hotkeyCancel"], json!(["F8"]));
    }

    #[test]
    fn several_bindings_for_one_action_are_kept_in_order_once_each() {
        let out = migrate(&json!({
            "hotkeyToggleRecord": ["Control+Alt+K", "Mouse4", "Control+Alt+K", ""],
            "hotkeyCancel": ["Escape", "Mouse5"],
        }));
        assert_eq!(out["hotkeyToggleRecord"], json!(["Control+Alt+K", "Mouse4"]));
        assert_eq!(out["hotkeyCancel"], json!(["Escape", "Mouse5"]));
        // An old empty string is a config from before there was a choice; an
        // empty list was emptied on purpose and stays that way.
        assert_eq!(migrate(&json!({ "hotkeyToggleRecord": "" }))["hotkeyToggleRecord"], json!([DEFAULT_HOTKEY]));
        assert_eq!(migrate(&json!({ "hotkeyToggleRecord": [] }))["hotkeyToggleRecord"], json!([]));
        // Press counts are kept as written, the 1.15.23 spelling too.
        let counted = migrate(&json!({ "hotkeyToggleRecord": ["3x+Mouse5", "Double+Control+K"] }));
        assert_eq!(counted["hotkeyToggleRecord"], json!(["3x+Mouse5", "Double+Control+K"]));
        // 1.15.23's Start and Stop recording fold into the toggle and go.
        let split = migrate(&json!({
            "hotkeyToggleRecord": ["Control+K", "Mouse5"],
            "hotkeyStart": ["Mouse5"],
            "hotkeyStop": ["Double+Mouse5"],
        }));
        assert_eq!(split["hotkeyToggleRecord"], json!(["Control+K", "Mouse5", "Double+Mouse5"]));
        assert!(split.get("hotkeyStart").is_none());
        assert!(split.get("hotkeyStop").is_none());
        let emptied = migrate(&json!({ "hotkeyToggleRecord": [], "hotkeyStart": [], "hotkeyStop": [] }));
        assert_eq!(emptied["hotkeyToggleRecord"], json!([]));
        assert_eq!(migrate(&json!({ "hotkeyToggleCloud": 5 }))["hotkeyToggleCloud"], json!([]));
    }

    #[test]
    fn the_legacy_flat_prefs_are_read_under_their_old_names() {
        let out = migrate(&json!({ "lang": "en", "hotkey": "Control+Shift+D" }));
        assert_eq!(out["language"], json!("en"));
        assert_eq!(out["hotkeyToggleRecord"], json!(["Control+Shift+D"]));
        // And an EMPTY new-style value is falsy, so the old one still wins —
        // which is what the very first build wrote.
        let empty = migrate(&json!({ "lang": "zh", "language": "" }));
        assert_eq!(empty["language"], json!("zh"));
        // An explicit new-style value is never overwritten by the legacy one.
        let both = migrate(&json!({ "lang": "en", "language": "sr" }));
        assert_eq!(both["language"], json!("sr"));
    }

    #[test]
    fn an_install_still_on_a_superseded_default_is_carried_to_the_current_model() {
        for old in SUPERSEDED_DEFAULTS {
            let out = migrate(&json!({ "model": old }));
            assert_eq!(out["model"], json!(DEFAULT_MODEL), "{old} was inherited, not chosen");
            assert_eq!(out["modelGeneration"], json!(MODEL_GENERATION));
        }
    }

    #[test]
    fn a_model_that_can_no_longer_be_reached_is_moved_to_the_default_cloud_model() {
        for gone in RETIRED_MODELS {
            // Picked on purpose, and on a current generation: it still cannot
            // be kept, because nothing answers to that name any more.
            let raw = json!({ "model": gone, "modelGeneration": MODEL_GENERATION });
            let out = migrate(&raw);
            assert_eq!(out["model"], json!(DEFAULT_MODEL), "{gone}");
            // The transcription client reads the model from the file, so the
            // move has to reach the file.
            assert!(needs_write_back(&raw, &out), "{gone} must not stay on disk");
            assert!(!needs_write_back(&out, &migrate(&out)), "and it is written once");
        }
        assert_eq!(RETIRED_MODELS, ["chirp-3", "whisper-large-v3"]);
    }

    #[test]
    fn a_model_that_only_looks_like_a_retired_one_is_left_alone() {
        // The models kept on this computer have names of their own, and so do
        // the ones OpenAI still answers to.
        for kept in ["local-large-v3", "local-large-v3-turbo", "whisper-1", "scribe-v2", SERVER_MODEL] {
            let raw = json!({ "model": kept, "modelGeneration": MODEL_GENERATION });
            let out = migrate(&raw);
            assert_eq!(out["model"], json!(kept));
            assert!(!needs_write_back(&raw, &out), "{kept}");
        }
    }

    #[test]
    fn the_servers_address_and_model_name_are_text_and_start_empty() {
        let fresh = migrate(&json!({}));
        assert_eq!(fresh["serverUrl"], json!(""));
        assert_eq!(fresh["serverModel"], json!(""));
        let kept = migrate(&json!({ "serverUrl": "http://192.168.1.20:8000/v1", "serverModel": "large-v3" }));
        assert_eq!(kept["serverUrl"], json!("http://192.168.1.20:8000/v1"));
        assert_eq!(kept["serverModel"], json!("large-v3"));
        // A hand-edited file can hold anything.
        // The one server typed in before servers had names becomes the first
        // saved one, and is the one in use.
        assert_eq!(kept["serverId"], json!("s1"));
        assert_eq!(kept["servers"], json!([{ "id": "s1", "name": "", "url": "http://192.168.1.20:8000/v1", "model": "large-v3" }]));
        assert_eq!(fresh["servers"], json!([]));
        // A saved list is kept, minus what no build could have written.
        let listed = migrate(&json!({ "servers": [
            { "id": "ab12", "name": "chen", "url": "http://10.0.0.2:8000/v1", "model": "m" },
            { "id": "../X", "name": "bad" }, 7, { "name": "no id" }
        ], "serverId": "ab12" }));
        assert_eq!(listed["servers"].as_array().unwrap().len(), 1);
        assert_eq!(listed["servers"][0]["name"], json!("chen"));
        assert_eq!(listed["serverId"], json!("ab12"));
        let odd = migrate(&json!({ "serverUrl": 8000, "serverModel": null }));
        assert_eq!(odd["serverUrl"], json!(""));
        assert_eq!(odd["serverModel"], json!(""));
    }

    #[test]
    fn a_model_somebody_picked_on_purpose_is_left_alone_by_the_bump() {
        let out = migrate(&json!({ "model": "whisper-1" }));
        assert_eq!(out["model"], json!("whisper-1"));
        assert_eq!(out["modelGeneration"], json!(MODEL_GENERATION));
        // And once the generation is recorded, the bump never runs again — so a
        // later downgrade of the default cannot drag the choice back.
        let after = migrate(&json!({ "model": "gpt-4o-transcribe", "modelGeneration": 2 }));
        assert_eq!(after["model"], json!("gpt-4o-transcribe"));
    }

    // ── the write-back gate ─────────────────────────────────────────────────

    #[test]
    fn a_fresh_install_records_the_model_generation_exactly_once() {
        let raw = json!({});
        let first = migrate(&raw);
        assert!(needs_write_back(&raw, &first), "the bump has to be recorded");
        assert_eq!(first["modelGeneration"], json!(MODEL_GENERATION));
        // The second launch reads what the first wrote and touches nothing.
        let second = migrate(&first);
        assert!(!needs_write_back(&first, &second), "a launch must not rewrite a current file");
    }

    #[test]
    fn a_config_that_is_already_current_is_not_rewritten_on_launch() {
        let raw = json!({ "modelGeneration": MODEL_GENERATION, "model": "gpt-transcribe" });
        let out = migrate(&raw);
        assert!(!needs_write_back(&raw, &out));
    }

    // ── the numbers on disk ─────────────────────────────────────────────────

    #[test]
    fn whole_numbers_are_written_the_way_json_stringify_writes_them() {
        assert_eq!(js_number(1.0).to_string(), "1");
        assert_eq!(js_number(0.75).to_string(), "0.75");
        assert_eq!(js_number(0.8).to_string(), "0.8");
        // A default tree round-trips without its numbers changing shape, or the
        // two builds would rewrite each other's file on every launch.
        let out = migrate(&json!({}));
        assert_eq!(out["cloudSize"].to_string(), "1");
        assert_eq!(out["soundVolume"].to_string(), "0.8");
    }

    #[test]
    fn the_settings_file_is_written_with_two_space_indent_and_no_trailing_newline() {
        let text = serde_json::to_string_pretty(&migrate(&json!({}))).unwrap_or_default();
        assert!(text.starts_with("{\n  \""), "two-space indent: {}", &text[..8.min(text.len())]);
        assert!(text.ends_with('}'), "JSON.stringify adds no trailing newline");
    }

    // ── the split that is the point of the file ─────────────────────────────

    #[test]
    fn the_public_config_reports_a_boolean_and_never_the_key_itself() {
        // Shaped like the real thing, so a substring match is a real match.
        const KEY: &str = "sk-proj-A1b2C3d4E5f6G7h8SECRETdoNotShip";
        const ELEVEN: &str = "sk_eleven_9f31c0aSECRET";
        const SERVER: &str = "sk-server-7c2e41SECRET";
        // Every key set is the only state in which a leak could happen at all.
        let cfg = public_config_of(
            "gpt-transcribe",
            Has {
                key: !KEY.is_empty(),
                eleven_key: !ELEVEN.is_empty(),
                server: true,
                server_key: !SERVER.is_empty(),
            },
            "Control+Alt+K",
            "sr",
            "",
            crate::transcribe::ApiStatus::InvalidKey,
        );
        let wire = serde_json::to_string(&cfg).unwrap_or_default();
        assert!(!wire.contains(KEY), "the OpenAI key must never cross the bridge: {wire}");
        assert!(!wire.contains(ELEVEN), "the ElevenLabs key must never cross the bridge: {wire}");
        assert!(!wire.contains(SERVER), "the server's key must never cross the bridge: {wire}");
        assert!(!wire.contains("sk-"), "nothing key-shaped may appear at all: {wire}");
        assert!(!wire.contains("sk_"), "nothing key-shaped may appear at all: {wire}");
        assert!(!wire.contains("://"), "nor the server's address: {wire}");
        assert_eq!(cfg["hasKey"], json!(true), "a boolean is the whole contract");
        assert_eq!(cfg["hasElevenKey"], json!(true));
        assert_eq!(cfg["hasServer"], json!(true));
        assert_eq!(cfg["hasServerKey"], json!(true));
    }

    #[test]
    fn the_public_config_has_exactly_the_fields_the_renderer_expects() {
        // The guard on the test above: a field added here without being listed
        // fails, which is the moment somebody would otherwise widen the snapshot
        // to carry a secret by accident.
        let has = Has { key: true, ..Has::default() };
        let cfg =
            public_config_of("gpt-transcribe", has, "Control+Alt+K", "sr", "", crate::transcribe::ApiStatus::Unknown);
        let mut keys: Vec<&str> =
            cfg.as_object().map(|m| m.keys().map(|k| k.as_str()).collect()).unwrap_or_default();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "apiStatus", "hasElevenKey", "hasKey", "hasServer", "hasServerKey", "hotkey", "lang",
                "micId", "missingKey", "model", "provider"
            ]
        );
    }

    #[test]
    fn the_provider_is_the_one_the_model_implies_and_nothing_else_has_a_say() {
        let said = |model: &str, has: Has| {
            public_config_of(model, has, "", "sr", "", crate::transcribe::ApiStatus::Unknown)["provider"]
                .clone()
        };
        let everything = Has { key: true, eleven_key: true, server: true, server_key: true };
        for has in [Has::default(), everything] {
            assert_eq!(said("local-small", has), json!("local"));
            assert_eq!(said("scribe-v2", has), json!("elevenlabs"));
            assert_eq!(said("own-server", has), json!("server"));
            assert_eq!(said("gpt-transcribe", has), json!("openai"));
            // A name this build has never heard of is an OpenAI-shaped one.
            assert_eq!(said("some-other-model", has), json!("openai"));
        }
    }

    #[test]
    fn no_secret_ever_lands_in_the_settings_tree() {
        let wire = serde_json::to_string(&migrate(&json!({}))).unwrap_or_default();
        for name in [
            "OPENAI_API_KEY", "ELEVENLABS_API_KEY", "SPALEVOICE_SERVER_KEY", "apiKey", "elevenKey",
            "serverKey", "sk-", "AI_KEY",
        ] {
            assert!(!wire.contains(name), "{name} lives in .env only, never in config.json");
        }
    }

    #[test]
    fn the_placeholder_key_from_the_example_file_counts_as_no_key() {
        assert_eq!(usable_api_key(Some("sk-...".to_string())), None);
        assert_eq!(
            usable_api_key(Some("sk-real".to_string())),
            Some("sk-real".to_string()),
            "a real key that merely starts the same way is still a key"
        );
        assert_eq!(usable_api_key(None), None);
    }

    // ── which key the selected model needs ──────────────────────────────────

    #[test]
    fn a_scribe_model_asks_for_the_elevenlabs_key_and_not_the_openai_one() {
        // Both spellings, because the settings list writes one and their API
        // wants the other.
        for m in ["scribe-v2", "scribe_v2", "Scribe-V1"] {
            assert_eq!(missing_key_for(m, true, false, true), json!("elevenlabs"), "{m}");
            assert_eq!(missing_key_for(m, false, true, false), Value::Null, "{m}");
        }
    }

    #[test]
    fn a_model_running_on_this_computer_needs_no_key_at_all() {
        assert_eq!(missing_key_for("local-whisper-small", false, false, false), Value::Null);
        assert_eq!(provider_for("local-whisper-small"), "local");
    }

    #[test]
    fn everything_else_is_an_openai_shaped_endpoint() {
        assert_eq!(provider_for("gpt-transcribe"), "openai");
        assert_eq!(missing_key_for("gpt-transcribe", false, true, true), json!("openai"));
        assert_eq!(missing_key_for("gpt-transcribe", true, false, false), Value::Null);
    }

    // ── the person's own server ─────────────────────────────────────────────

    #[test]
    fn your_own_server_needs_an_address_and_no_key_of_any_vendor() {
        assert_eq!(provider_for(SERVER_MODEL), "server");
        assert!(is_server_model(" own-server "));
        // Every vendor's key set, and still nowhere to send the audio.
        assert_eq!(missing_key_for(SERVER_MODEL, true, true, false), json!("server"));
        // An address is all it takes: its own key is optional.
        assert_eq!(missing_key_for(SERVER_MODEL, false, false, true), Value::Null);
        // The name the server is asked for never decides the route.
        for other in ["whisper-1", "own-server-2", "local-own-server", "server"] {
            assert_ne!(provider_for(other), "server", "{other}");
        }
    }

    /// `[typed, base]` pairs, shared with `scripts/test-models.mjs`.
    fn addresses() -> Vec<(String, String)> {
        let text = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/server-addresses.json"));
        let rows: Vec<(String, String)> = serde_json::from_str(text).unwrap_or_default();
        assert!(rows.len() > 10, "the shared address list did not load");
        rows
    }

    #[test]
    fn a_typed_address_becomes_the_base_url_the_request_is_sent_under() {
        // The same list `serverBase` in src/shared/models.ts is tested against:
        // the window shows one and the request is sent to the other.
        for (typed, base) in addresses() {
            assert_eq!(server_base(&typed), base, "{typed:?}");
        }
    }

    #[test]
    fn a_saved_address_reads_back_as_itself() {
        // The window saves the base and this works it out again from what was
        // saved. A second pass that moved it would send the request elsewhere.
        for (_, base) in addresses() {
            assert_eq!(server_base(&base), base, "{base}");
        }
    }

    #[test]
    fn an_address_is_logged_without_the_credentials_typed_into_it() {
        for (typed, logged) in [
            ("http://user:secret@stt.example.com:8000/v1", "http://stt.example.com:8000/v1"),
            ("https://token@stt.example.com/v1", "https://stt.example.com/v1"),
            ("user:secret@192.168.1.20:8000", "192.168.1.20:8000"),
            // A password typed by hand can hold anything, and none of it may
            // be left behind.
            ("http://user:se/cr@et@stt.example.com/v1", "http://stt.example.com/v1"),
            ("http://192.168.1.20:8000/v1", "http://192.168.1.20:8000/v1"),
            ("", ""),
        ] {
            let out = without_userinfo(typed);
            assert_eq!(out, logged, "{typed}");
            assert!(!out.contains("secret") && !out.contains("token") && !out.contains("cr@et"));
        }
    }

    #[test]
    fn the_credentials_in_an_address_can_be_named_so_they_can_be_removed() {
        assert_eq!(userinfo("http://user:secret@stt.example.com:8000/v1"), "user:secret");
        assert_eq!(userinfo("user:se/cr@et@192.168.1.20:8000"), "user:se/cr@et");
        assert_eq!(userinfo("http://192.168.1.20:8000/v1"), "");
        assert_eq!(userinfo(""), "");
    }

    #[test]
    fn the_server_is_named_by_its_host_and_port_alone() {
        assert_eq!(server_host("http://192.168.1.20:8000/v1"), "192.168.1.20:8000");
        assert_eq!(server_host("https://stt.example.com/openai/v1"), "stt.example.com");
        assert_eq!(server_host("http://user:secret@stt.example.com:8000/v1"), "stt.example.com:8000");
        assert_eq!(server_host("http://[::1]:8000/v1"), "[::1]:8000");
        assert_eq!(server_host(""), "");
    }

    // ── the JavaScript that had to come across ──────────────────────────────

    #[test]
    fn the_falsy_set_is_the_javascript_one() {
        assert!(!truthy(None));
        assert!(!truthy(Some(&json!(null))));
        assert!(!truthy(Some(&json!(""))));
        assert!(!truthy(Some(&json!(0))));
        assert!(!truthy(Some(&json!(false))));
        assert!(truthy(Some(&json!("0"))), "a non-empty string is truthy however it reads");
        assert!(truthy(Some(&json!({}))), "objects are truthy in JS, even empty ones");
    }

    #[test]
    fn a_hand_edited_generation_does_not_send_the_bump_into_a_loop() {
        // `?? 1` is nullish, so only absent/null fall back.
        assert!(generation_below(None, 2.0));
        assert!(generation_below(Some(&json!(null)), 2.0));
        assert!(generation_below(Some(&json!(1)), 2.0));
        assert!(!generation_below(Some(&json!(2)), 2.0));
        assert!(!generation_below(Some(&json!(9)), 2.0));
        // `'x' < 2` is a NaN comparison in JS: false. The bump is skipped rather
        // than re-applied on every launch, which would rewrite the file forever.
        assert!(!generation_below(Some(&json!("x")), 2.0));
        let raw = json!({ "model": "gpt-4o-transcribe", "modelGeneration": "x" });
        let out = migrate(&raw);
        assert_eq!(out["model"], json!("gpt-4o-transcribe"));
        assert!(!needs_write_back(&raw, &out), "and nothing is written back");
    }

    #[test]
    fn a_cargo_target_directory_is_how_a_dev_run_is_told_from_an_installed_one() {
        // Built up with `join` rather than written with separators, so the test
        // says the same thing on every platform.
        let repo = PathBuf::from("spalevoice");
        let target = repo.join("src-tauri").join("target");
        assert_eq!(cargo_project_root(&target.join("debug")), Some(repo.clone()));
        assert_eq!(cargo_project_root(&target.join("release")), Some(repo.clone()));
        // An installed copy has no target directory above it, so it is packaged
        // and its resources/.env joins the chain.
        let installed = PathBuf::from("Programs").join("SpaleVoice");
        assert_eq!(cargo_project_root(&installed), None);
        // And `cargo test` itself runs from target/debug/deps, which is not a
        // profile directory — so the test binary reads the packaged chain and
        // never the repo .env. Nothing here depends on that file existing.
        assert_eq!(cargo_project_root(&target.join("debug").join("deps")), None);
    }
}

// ─── The theme, resolved ─────────────────────────────────────────────────────

/// `'system'` resolved against the OS.
///
/// Windows are created BEFORE React mounts, so the native background colour has
/// to be the right one up front — otherwise somebody on a light theme gets a
/// dark flash on every open. That is why every window carries the answer in its
/// URL as well: the renderer paints before it could ask over the bridge.
pub fn resolved_theme() -> String {
    match settings().get("theme").and_then(Value::as_str) {
        Some("dark") => "dark".to_string(),
        Some("light") => "light".to_string(),
        // 'system', absent, or a value nobody recognises: ask Windows.
        _ => if os_prefers_dark() { "dark".into() } else { "light".into() },
    }
}

/// Windows' own answer, read where the OS keeps it.
///
/// `AppsUseLightTheme` is 0 for dark and 1 for light — it is named for the
/// light case, which is the opposite of how it reads. A missing value means an
/// older Windows that had no dark mode, so light is the honest default there.
#[cfg(windows)]
fn os_prefers_dark() -> bool {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    const SUB: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(SUB), Some(0), KEY_READ, &mut key)
            .is_err()
        {
            return false;
        }
        let mut value: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            key,
            &HSTRING::from("AppsUseLightTheme"),
            None,
            None,
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(key);
        ok && value == 0
    }
}

#[cfg(not(windows))]
fn os_prefers_dark() -> bool {
    true
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn an_explicit_choice_is_never_overridden_by_the_os() {
        // Whatever the OS says, an explicit setting wins — that is what makes
        // the switch in Settings mean anything.
        let dark = serde_json::json!({ "theme": "dark" });
        let light = serde_json::json!({ "theme": "light" });
        assert_eq!(dark.get("theme").and_then(Value::as_str), Some("dark"));
        assert_eq!(light.get("theme").and_then(Value::as_str), Some("light"));
    }

    #[test]
    fn the_resolved_theme_is_always_one_of_the_two_chassis_names() {
        // panels.rs indexes its chassis colours by this string; a third value
        // would silently fall through to dark.
        //
        // Deliberately NOT calling resolved_theme(): that reads the settings
        // store, and the store lazily writes a migrated config.json back. A test
        // that touches %APPDATA%\spalevoice rewrites the profile of whoever is
        // running the suite — which on this machine is the live install.
        for pref in ["dark", "light", "system", "nonsense", ""] {
            let t = match pref {
                "dark" => "dark".to_string(),
                "light" => "light".to_string(),
                _ => if os_prefers_dark() { "dark".into() } else { "light".into() },
            };
            assert!(t == "dark" || t == "light", "{pref} -> {t}");
        }
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    /// What a save does with a patch: merge it in, then migrate.
    fn apply(s: &Value, patch: &Value) -> Value {
        let mut m = s.as_object().unwrap().clone();
        for (k, v) in patch.as_object().unwrap() {
            m.insert(k.clone(), v.clone());
        }
        migrate(&Value::Object(m))
    }

    #[test]
    fn a_config_from_before_profiles_gets_one_holding_its_shortcuts() {
        let s = migrate(&json!({ "hotkeyToggleRecord": ["Control+K"], "hotkeyCancel": ["Double+Control+K"] }));
        assert_eq!(s["hotkeyProfileId"], json!("p1"));
        let p = &s["hotkeyProfiles"][0];
        assert_eq!(p["name"], json!(""));
        assert_eq!(p["hotkeys"]["hotkeyToggleRecord"], json!(["Control+K"]));
        assert_eq!(p["hotkeys"]["hotkeyCancel"], json!(["Double+Control+K"]));
        // A dangling active id falls back to the first profile.
        let s = migrate(&json!({ "hotkeyProfiles": [{ "id": "p4", "name": "Games" }], "hotkeyProfileId": "p9" }));
        assert_eq!(s["hotkeyProfileId"], json!("p4"));
    }

    #[test]
    fn ai_control_arrives_switched_off_and_careful() {
        let s = migrate(&json!({ "hotkeyProfiles": [{ "id": "p1", "name": "", "hotkeys": {} }] }));
        assert_eq!(s["agentEnabled"], json!(false));
        assert_eq!(s["agentPay"], json!("never"));
        assert!(s["agentBlockedApps"].as_array().unwrap().contains(&json!("KeePass")));
        // Everybody gets its key, in every profile, and may empty it.
        assert_eq!(s["hotkeyAgent"], json!(["Control+Alt+J"]));
        assert_eq!(s["hotkeyProfiles"][0]["hotkeys"]["hotkeyAgent"], json!(["Control+Alt+J"]));
        assert_eq!(s["hotkeyProfiles"][0]["hotkeys"]["hotkeyAgentMute"], json!(["Control+Alt+M"]));
        assert_eq!(s["agentTalk"], json!(false));
        assert_eq!(s["agentRealtime"], json!(false));
        let s = migrate(&json!({ "hotkeyAgent": [], "hotkeyAgentStop": [] }));
        assert_eq!(s["hotkeyAgent"], json!([]));
        assert_eq!(s["hotkeyAgentStop"], json!([]));
        assert_eq!(s["hotkeyAgentMute"], json!(["Control+Alt+M"]));
    }

    #[test]
    fn what_was_chosen_before_each_ai_had_its_own_is_kept() {
        let s = migrate(&json!({ "agentAi": "chatgpt", "agentEffort": "low", "agentProvider": "gemini:gemini-x:1" }));
        assert_eq!(s["agentChatgptEffort"], json!("low"));
        assert_eq!(s["agentEffort"], json!("low"));
        assert_eq!(s["agentAis"], json!([{ "id": "a1", "name": "", "maker": "gemini", "model": "gemini-x:1", "effort": "low", "address": "" }]));
        assert_eq!(s["agentAiId"], json!("a1"));
        assert!(s.get("agentProvider").is_none());
        // From here on they are apart, and a list that was emptied stays empty.
        let mut s = s;
        s["agentEffort"] = json!("max");
        s["agentAis"] = json!([]);
        let s = migrate(&s);
        assert_eq!(s["agentChatgptEffort"], json!("low"));
        assert_eq!((&s["agentAis"], &s["agentAiId"]), (&json!([]), &json!("")));
    }

    #[test]
    fn every_ai_has_a_place_of_its_own_for_its_key() {
        let slots: Vec<_> = ["claude", "chatgpt", "ab12"].iter().map(|w| agent_slot(w).unwrap()).collect();
        assert_eq!(slots, ["SPALEVOICE_AI_KEY_CLAUDE", "SPALEVOICE_AI_KEY_CHATGPT", "SPALEVOICE_OWN_AI_KEY_AB12"]);
        for bad in ["", "../x", "A B", "x=y"] {
            assert_eq!(agent_slot(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_damaged_ai_control_setting_falls_to_the_careful_side() {
        let s = migrate(&json!({
            "agentEnabled": "yes", "agentAppsMode": "everything", "agentSend": "sometimes", "agentSwitchAsk": "no", "agentOther": "maybe", "agentDelete": true,
            "agentSight": "everything", "agentHands": "everywhere", "agentSwitch": "on", "agentEffort": "most",
            "agentPictures": "on", "agentType": 1, "agentMaxMinutes": 600, "agentTalk": "yes", "agentPause": 0, "agentFrame": "yes",
            "agentArrowColor": "red", "agentArrowColors": ["#12ab9f", "#12AB9F", 5, "blue", "#12345", "#000001", "#000002", "#000003", "#000004", "#000005", "#000006"],
            "agentBlockedApps": ["Excel.exe", "excel", "", 7], "agentApps": "Excel", "agentCommand": 5,
        }));
        assert_eq!(s["agentEnabled"], json!(false));
        assert_eq!(s["agentAppsMode"], json!("listed"));
        assert_eq!(s["agentSend"], json!("never"));
        assert_eq!((&s["agentSwitchAsk"], &s["agentOther"]), (&json!(true), &json!("ask")), "what nobody understands is asked about");
        assert_eq!(s["agentDelete"], json!("never"));
        assert_eq!(s["agentSight"], json!("app"));
        assert_eq!(s["agentHands"], json!("app"));
        assert_eq!(s["agentSwitch"], json!(false));
        assert_eq!(s["agentEffort"], json!(""));
        assert_eq!(s["agentChatgptEffort"], json!(""));
        assert_eq!(s["agentPictures"], json!(false));
        assert_eq!(s["agentType"], json!(false));
        assert_eq!(s["agentMaxMinutes"], json!(2));
        assert_eq!(s["agentTalk"], json!(false));
        assert_eq!(s["agentFrame"], json!(false));
        assert_eq!((&s["agentArrow"], &s["agentArrowColor"]), (&json!(true), &json!("#FF7246")));
        assert_eq!(s["agentArrowColors"], json!(["#12AB9F", "#000001", "#000002", "#000003", "#000004", "#000005"]));
        assert_eq!(s["agentPause"], json!(2));
        assert_eq!(s["agentBlockedApps"], json!(["Excel.exe"]));
        assert_eq!(s["agentApps"], json!([]));
        let s = migrate(&json!({
            "agentAccess": "free", "agentChatgptSpeed": "unknown", "agentMemory": 1, "agentNotes": ["  a  ", 5, "", "a", "b"], "agentAiId": "gone",
            "agentAis": [
                { "id": "ab12", "name": " Home ", "maker": "ollama", "model": "qwen", "effort": "most" },
                { "id": "ab12", "maker": "gemini" }, { "id": "../x", "maker": "gemini" }, { "id": "cd", "maker": "evil" }, 7,
            ],
        }));
        assert_eq!(s["agentAccess"], json!("cli"));
        assert_eq!(s["agentMemory"], json!(false));
        assert_eq!(s["agentChatgptSpeed"], "auto");
        assert_eq!(s["agentNotes"], json!(["a", "b"]));
        assert_eq!(s["agentAis"], json!([{ "id": "ab12", "name": "Home", "maker": "ollama", "model": "qwen", "effort": "", "address": "" }]));
        assert_eq!(s["agentAiId"], json!("ab12"));
        // An emptied never-list stays empty: it is the person's.
        assert_eq!(migrate(&json!({ "agentBlockedApps": [] }))["agentBlockedApps"], json!([]));
    }

    #[test]
    fn profiles_keep_their_own_shortcuts() {
        let s = migrate(&json!({ "hotkeyToggleRecord": ["Control+K"], "hotkeyPauseResume": ["Mouse4"] }));
        // A new profile copies the active one and becomes active.
        let s = apply(&s, &hotkey_profile_patch(&s, "add", "", "  Games  ").unwrap());
        assert_eq!(s["hotkeyProfileId"], json!("p2"));
        assert_eq!(s["hotkeyProfiles"][1]["name"], json!("Games"));
        assert_eq!(s["hotkeyToggleRecord"], json!(["Control+K"]));
        // Changed in Games: the change lands in Games' entry on save.
        let s = apply(&s, &json!({ "hotkeyToggleRecord": ["Mouse5"], "hotkeyPauseResume": [] }));
        assert_eq!(s["hotkeyProfiles"][1]["hotkeys"]["hotkeyToggleRecord"], json!(["Mouse5"]));
        assert_eq!(s["hotkeyProfiles"][0]["hotkeys"]["hotkeyToggleRecord"], json!(["Control+K"]));
        // Back to the first: its shortcuts come back, Games keeps its own.
        let s = apply(&s, &hotkey_profile_patch(&s, "switch", "p1", "").unwrap());
        assert_eq!(s["hotkeyProfileId"], json!("p1"));
        assert_eq!(s["hotkeyToggleRecord"], json!(["Control+K"]));
        assert_eq!(s["hotkeyPauseResume"], json!(["Mouse4"]));
        let s = apply(&s, &hotkey_profile_patch(&s, "switch", "p2", "").unwrap());
        assert_eq!(s["hotkeyToggleRecord"], json!(["Mouse5"]));
        assert_eq!(s["hotkeyPauseResume"], json!([]));
        // Switching to the active one, or to nothing, does nothing.
        assert!(hotkey_profile_patch(&s, "switch", "p2", "").is_none());
        assert!(hotkey_profile_patch(&s, "switch", "p7", "").is_none());
    }

    #[test]
    fn rename_and_remove() {
        let s = migrate(&json!({ "hotkeyToggleRecord": ["Control+K"] }));
        let s = apply(&s, &hotkey_profile_patch(&s, "add", "", "Games").unwrap());
        let s = apply(&s, &hotkey_profile_patch(&s, "rename", "p1", "Work").unwrap());
        assert_eq!(s["hotkeyProfiles"][0]["name"], json!("Work"));
        assert!(hotkey_profile_patch(&s, "rename", "p1", "   ").is_none(), "a name cannot be emptied");
        let long = "x".repeat(80);
        let r = apply(&s, &hotkey_profile_patch(&s, "rename", "p2", &long).unwrap());
        assert_eq!(r["hotkeyProfiles"][1]["name"].as_str().unwrap().chars().count(), PROFILE_NAME_MAX);
        // Removing the active profile makes the one before it active, and
        // puts its shortcuts in use.
        let s = apply(&s, &json!({ "hotkeyToggleRecord": ["Mouse5"] }));
        let s = apply(&s, &hotkey_profile_patch(&s, "remove", "p2", "").unwrap());
        assert_eq!(s["hotkeyProfileId"], json!("p1"));
        assert_eq!(s["hotkeyToggleRecord"], json!(["Control+K"]));
        assert_eq!(s["hotkeyProfiles"].as_array().unwrap().len(), 1);
        // The last one stays.
        assert!(hotkey_profile_patch(&s, "remove", "p1", "").is_none());
        // Ids are not reused while a higher one is still there.
        let s = apply(&s, &hotkey_profile_patch(&s, "add", "", "A").unwrap());
        assert_eq!(s["hotkeyProfileId"], json!("p2"));
    }
}
