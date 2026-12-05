//! Two small services that live in a file: the local transcript history, and
//! the running spend counter.
//!
//! This is `src/main/history-service.ts` and `src/main/usage-service.ts`. They
//! are one module here because they are the same shape — a JSON file in
//! `<userData>`, a cache in front of it, and a handful of calls the renderer
//! makes through the bridge — and because everything that is delicate about
//! them is delicate in both: the file is written by two builds, read back by
//! two builds, and hand-editable by anybody with Notepad.
//!
//! ─── The history ────────────────────────────────────────────────────────────
//!
//! Optional, privacy-local history of past transcripts, stored as plain JSON in
//! `<userData>/history.json`. Newest-first, capped. Nothing leaves the machine.
//! Population is gated by `UserSettings.saveHistory` (checked by the caller).
//!
//! ─── The usage counter ──────────────────────────────────────────────────────
//!
//! Transcription is billed per minute of audio. Without a local counter the
//! only way to know what dictation is costing is to open the provider's
//! dashboard — which is exactly the kind of thing nobody does until the bill
//! arrives.
//!
//! Every provider reply that carries a `usage` block is added up here and kept
//! in `<userData>/usage.json`. Cost is only ever the figure the PROVIDER
//! reported: we never estimate from a price table, because a wrong number shown
//! confidently is worse than no number. OpenRouter reports cost on every call;
//! OpenAI direct does not, so on that path the counter tracks volume and leaves
//! cost at zero.
//!
//! Writes are debounced — a dictation session fires one call per utterance and
//! this must never sit in that path.
//!
//! ─── What a broken file may cost ────────────────────────────────────────────
//!
//! Neither file may stop the app. A `history.json` that lost its last byte to a
//! power cut mid-write costs the history; it does not cost the launch. Every
//! read here answers "empty" rather than an error, and nothing on these paths
//! panics on anything it read off the disk.
//!
//! Nothing in this module is Windows-only: both files are plain JSON, and every
//! path comes from `core.rs`. There is no `#[cfg(windows)]` here because there
//! is nothing platform-specific to gate.

use serde::{Serialize, Serializer};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

// ─── JavaScript numbers, written the way JavaScript writes them ──────────────

/// `JSON.stringify(12)` is `12`, never `12.0`.
///
/// serde_json prints an integral `f64` with the decimal point, so saving one
/// file from this build would rewrite every timestamp and every counter in a
/// file the Electron build also writes. Nothing would break — both parsers read
/// either form — but the two builds are supposed to agree byte for byte on
/// what they leave on disk, and a diff nobody can explain is how a real
/// divergence gets waved through later.
fn js_num<S: Serializer>(v: &f64, s: S) -> Result<S::Ok, S::Error> {
    // Beyond 2^53 an f64 is no longer an exact integer, so it is left to the
    // float printer rather than truncated through i64. NaN and Infinity land
    // there too, and serde_json writes `null` for them — which is what
    // JSON.stringify does with them as well.
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9_007_199_254_740_992.0 {
        s.serialize_i64(*v as i64)
    } else {
        s.serialize_f64(*v)
    }
}

fn js_num_opt<S: Serializer>(v: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(n) => js_num(n, s),
        None => s.serialize_none(),
    }
}

/// `String.prototype.trim()`, which is NOT `str::trim()`.
///
/// Two characters separate them, and one of them turns up in real transcripts:
/// JavaScript trims U+FEFF (the byte-order mark) and Rust does not, and Rust
/// trims U+0085 (NEL) and JavaScript does not. A provider that prefixes a BOM
/// would leave the Electron build storing "hello" and this one storing an
/// invisible character plus "hello" — same audio, different text, and a `chars`
/// count that is one too high forever after.
fn js_trim(s: &str) -> String {
    s.trim_matches(|c: char| (c.is_whitespace() && c != '\u{0085}') || c == '\u{FEFF}').to_string()
}

/// `String.length` — UTF-16 code units, not characters. An emoji counts two.
///
/// The number is shown to the person as a character count and is summed into
/// `usage.json`, so it has to be the number the Electron build wrote, not the
/// one `chars().count()` would prefer.
fn utf16_len(s: &str) -> f64 {
    s.encode_utf16().count() as f64
}

/// Write pretty JSON beside its siblings, exactly as `writeFileSync` did.
///
/// Best effort, like the TypeScript: a save that fails is a warning in the log
/// and nothing more. Losing the last transcript is not a reason to fail the
/// call that produced it.
fn write_pretty<T: Serialize>(path: &Path, value: &T, tag: &str) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_vec_pretty(value) {
        Ok(bytes) => {
            if let Err(e) = std::fs::write(path, bytes) {
                crate::logline(&format!("{tag} {e}"));
            }
        }
        Err(e) => crate::logline(&format!("{tag} {e}")),
    }
}

// ═══ HISTORY ═════════════════════════════════════════════════════════════════

const MAX_ENTRIES: usize = 500;

/// One saved transcription, in the shape `history.json` already holds.
///
/// Every number is an `f64` because every one of them is a JavaScript `number`
/// in the file, and a hand-edited `1.5` has to survive the round trip as `1.5`.
/// `lang` and `chars` are optional for the same reason they are optional in
/// practice: the TypeScript never checks them on read (see `entry_from`), so a
/// file can hold an entry without them and this build must not lose it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub id: String,
    pub text: String,
    /// `DictationLang` — `sr-en`, `en`, `sr` or `zh` — but deliberately NOT
    /// validated. A file naming a language this build has never heard of keeps
    /// its entry; dropping the transcript would be a strange punishment for a
    /// tag nothing reads back except a filter chip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    /// Epoch ms.
    #[serde(serialize_with = "js_num")]
    pub ts: f64,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "js_num_opt")]
    pub chars: Option<f64>,
}

fn history_path() -> PathBuf {
    crate::core::data_file("history.json")
}

#[derive(Default)]
struct History {
    /// `None` is the TypeScript's `null` — never read. `Some(vec![])` is its
    /// empty array, which is TRUTHY in JavaScript: once cleared, the history
    /// stays cleared in memory and the file is not read again.
    cache: Option<Vec<HistoryEntry>>,
}

fn history() -> &'static Mutex<History> {
    static H: OnceLock<Mutex<History>> = OnceLock::new();
    H.get_or_init(Default::default)
}

fn loaded(h: &mut History) -> &mut Vec<HistoryEntry> {
    h.cache.get_or_insert_with(|| {
        // A file that cannot be read is an empty history, the same as a file
        // that cannot be parsed. Both are the TypeScript's one `catch`.
        parse_history(&std::fs::read_to_string(history_path()).unwrap_or_default())
    })
}

/// The file's entries, or none of them.
///
/// Three ways to end up with an empty list, and all three are ordinary: the
/// file is not there yet, the JSON is truncated, or the JSON is valid but is
/// not an array. None of them is an error worth showing anybody.
fn parse_history(raw: &str) -> Vec<HistoryEntry> {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Array(items)) => items.iter().filter_map(entry_from).collect(),
        // `Array.isArray(raw) ? … : []`
        Ok(_) => Vec::new(),
        Err(_) => Vec::new(),
    }
}

/// `isEntry()`, and it is exactly as strict as the TypeScript: `id`, `text` and
/// `ts` decide, and nothing else is looked at.
///
/// That is not an oversight to tidy up. An entry with no `lang` and no `chars`
/// is still somebody's transcript, and the filter that reads this file is the
/// same filter that decides what gets written back — anything it rejects is
/// deleted the next time a transcript is saved.
fn entry_from(v: &Value) -> Option<HistoryEntry> {
    let id = v.get("id")?.as_str()?.to_string();
    let text = v.get("text")?.as_str()?.to_string();
    let ts = v.get("ts").filter(|t| t.is_number()).and_then(Value::as_f64)?;
    Some(HistoryEntry {
        id,
        text,
        lang: v.get("lang").and_then(Value::as_str).map(str::to_string),
        ts,
        chars: v.get("chars").and_then(Value::as_f64),
    })
}

fn persist_history(entries: &[HistoryEntry]) {
    write_pretty(&history_path(), &entries, "[history] save failed:");
}

/// `${Date.now().toString(36)}-${Math.round(Math.random() * 1e9).toString(36)}`
fn new_id() -> String {
    let ms = crate::core::now_ms().max(0.0) as u64;
    let mut b = [0u8; 8];
    let r = match getrandom::fill(&mut b) {
        // `Math.round(Math.random() * 1e9)` is 0..=1e9 inclusive.
        Ok(()) => u64::from_le_bytes(b) % 1_000_000_001,
        // The OS refusing eight bytes must not cost an entry its id. A
        // process-local counter still keeps two transcripts saved inside the
        // same millisecond apart, which is the only thing the suffix is for.
        Err(_) => {
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % 1_000_000_001
        }
    };
    format!("{}-{}", base36(ms), base36(r))
}

/// `Number.prototype.toString(36)` — digits then lowercase letters.
fn base36(mut n: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_string();
    }
    let mut out = String::new();
    while n > 0 {
        out.insert(0, DIGITS[(n % 36) as usize] as char);
        n /= 36;
    }
    out
}

/// The entry a transcript becomes, with no file and no lock around it.
fn make_entry(text: &str, lang: &str) -> Option<HistoryEntry> {
    let clean = js_trim(text);
    // Whitespace is not a transcript. The caller still gets `None` rather than
    // an empty entry it would have to recognise later.
    if clean.is_empty() {
        return None;
    }
    let chars = utf16_len(&clean);
    Some(HistoryEntry {
        id: new_id(),
        text: clean,
        lang: Some(lang.to_string()),
        ts: crate::core::now_ms(),
        chars: Some(chars),
    })
}

/// Newest first, and the cap drops from the far end — so the entry lost to the
/// 501st transcript is the oldest one, never the one just spoken.
fn prepend_capped(list: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
    list.insert(0, entry);
    if list.len() > MAX_ENTRIES {
        list.truncate(MAX_ENTRIES);
    }
}

/// Newest-first list (a copy).
pub fn list_history() -> Vec<HistoryEntry> {
    let mut h = history().lock().unwrap();
    loaded(&mut h).clone()
}

/// Prepend a transcript. Returns the created entry, or `None` when there is
/// nothing left of the text once it is trimmed.
pub fn add_history(text: &str, lang: &str) -> Option<HistoryEntry> {
    let entry = make_entry(text, lang)?;
    let mut h = history().lock().unwrap();
    let list = loaded(&mut h);
    prepend_capped(list, entry.clone());
    persist_history(list.as_slice());
    Some(entry)
}

/// Forget one entry. Returns what is left, newest first.
pub fn delete_history(id: &str) -> Vec<HistoryEntry> {
    let mut h = history().lock().unwrap();
    let list = loaded(&mut h);
    list.retain(|e| e.id != id);
    persist_history(list.as_slice());
    list.clone()
}

/// Forget all of it. The file is rewritten as `[]` rather than deleted, exactly
/// as the TypeScript leaves it.
pub fn clear_history() -> Vec<HistoryEntry> {
    let mut h = history().lock().unwrap();
    h.cache = Some(Vec::new());
    persist_history(&[]);
    Vec::new()
}

// ═══ USAGE ═══════════════════════════════════════════════════════════════════

const WRITE_DEBOUNCE_MS: u64 = 2000;

/// Running spend and volume, as `usage.json` holds it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct UsageStats {
    /// Epoch ms — when this counting period started.
    #[serde(serialize_with = "js_num")]
    pub since: f64,
    /// API calls made.
    #[serde(serialize_with = "js_num")]
    pub segments: f64,
    /// Audio seconds sent.
    #[serde(serialize_with = "js_num")]
    pub seconds: f64,
    /// USD, summed from the provider's own figure and from nowhere else.
    #[serde(serialize_with = "js_num")]
    pub cost: f64,
    /// Characters of text produced.
    #[serde(serialize_with = "js_num")]
    pub chars: f64,
}

/// The `usage` block a provider reply may carry. Both fields are optional
/// because both are genuinely absent on the OpenAI-direct path.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, Serialize)]
#[serde(default)]
pub struct ProviderUsage {
    pub seconds: Option<f64>,
    pub cost: Option<f64>,
}

fn usage_path() -> PathBuf {
    crate::core::data_file("usage.json")
}

fn empty(since: f64) -> UsageStats {
    UsageStats { since, segments: 0.0, seconds: 0.0, cost: 0.0, chars: 0.0 }
}

/// `num()`: a number, finite and not negative, or zero.
///
/// Anything else in the file is somebody's edit or a bug, and a counter that
/// has gone negative is worse than a counter that has gone missing — it makes
/// every total after it wrong without ever looking wrong.
fn num(n: f64) -> f64 {
    if n.is_finite() && n >= 0.0 {
        n
    } else {
        0.0
    }
}

/// The same rule, for a field that may not be a number at all. `typeof v ===
/// 'number'` is what `as_f64()` answers here: a string `"12"` is not a number.
fn num_field(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).map(num).unwrap_or(0.0)
}

/// The counters in a file, or a fresh period.
///
/// DIVERGENCE: a `usage.json` holding exactly `null` parses fine and then
/// throws in the TypeScript — `raw.since` on `null` is a TypeError, outside the
/// try, on the path every transcription takes. Dictation would fail with a
/// message about reading a property. Here it starts a fresh period like any
/// other unreadable file, because a counter is not worth a broken app.
fn stats_from(raw: &str) -> UsageStats {
    let v: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
    let since = num_field(v.get("since"));
    UsageStats {
        // `num(raw.since) || Date.now()`: a `since` of zero is not a since.
        since: if since == 0.0 { crate::core::now_ms() } else { since },
        segments: num_field(v.get("segments")),
        seconds: num_field(v.get("seconds")),
        cost: num_field(v.get("cost")),
        chars: num_field(v.get("chars")),
    }
}

#[derive(Default)]
struct Usage {
    cache: Option<UsageStats>,
    /// The pending write's token. `None` is `writeTimer === null`; a token that
    /// no longer matches is what `clearTimeout()` leaves behind.
    pending: Option<u64>,
    next_token: u64,
}

fn usage() -> &'static Mutex<Usage> {
    static U: OnceLock<Mutex<Usage>> = OnceLock::new();
    U.get_or_init(Default::default)
}

fn loaded_usage(u: &mut Usage) -> &mut UsageStats {
    u.cache.get_or_insert_with(|| {
        stats_from(&std::fs::read_to_string(usage_path()).unwrap_or_default())
    })
}

/// The write itself. Holds the lock across it on purpose: the file is a hundred
/// bytes, and two threads writing their own snapshot of the same counters is
/// how a total goes backwards.
fn flush(u: &mut Usage) {
    u.pending = None;
    let Some(stats) = u.cache else { return };
    write_pretty(&usage_path(), &stats, "[usage] failed to save:");
}

/// One timer at a time. A second utterance inside the window rides the write
/// already scheduled rather than pushing it further out — the counters must
/// reach the disk while somebody is still dictating, not two seconds after they
/// finally stop.
fn schedule_flush(u: &mut Usage) {
    if u.pending.is_some() {
        return;
    }
    u.next_token += 1;
    let token = u.next_token;
    u.pending = Some(token);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(WRITE_DEBOUNCE_MS));
        let mut state = usage().lock().unwrap();
        // `clearTimeout()`: a reset happened while this slept, and the fresh
        // period it wrote must not be overwritten by the one this was holding.
        if state.pending != Some(token) {
            return;
        }
        flush(&mut state);
    });
}

/// The accumulate path, with no file and no timer around it.
fn accumulate(s: &mut UsageStats, reported: Option<ProviderUsage>, chars: f64) {
    s.segments += 1.0;
    s.seconds += num(reported.and_then(|r| r.seconds).unwrap_or(0.0));
    // Never anything but what came back from the provider. A price table here
    // would turn a wrong assumption about which model ran into a confident
    // dollar figure on somebody's settings screen.
    s.cost += num(reported.and_then(|r| r.cost).unwrap_or(0.0));
    s.chars += num(chars);
}

/// Record one transcription call.
///
/// Safe to call with a partial or missing usage block — a provider that reports
/// nothing still increments the segment count. That is the local-Whisper path:
/// no provider, so seconds and cost stay at zero, which is not an estimate but
/// the truth about a model that ran on this machine.
pub fn record_usage(reported: Option<ProviderUsage>, chars: f64) {
    let mut u = usage().lock().unwrap();
    accumulate(loaded_usage(&mut u), reported, chars);
    schedule_flush(&mut u);
}

/// The counters as they stand (a copy).
pub fn get_usage() -> UsageStats {
    let mut u = usage().lock().unwrap();
    *loaded_usage(&mut u)
}

/// Zero the counters and start a fresh period from now.
///
/// Written immediately rather than debounced: somebody who has just pressed
/// Reset is looking at the number, and a pending write from the old period
/// would put it back.
pub fn reset_usage() -> UsageStats {
    let mut u = usage().lock().unwrap();
    let fresh = empty(crate::core::now_ms());
    u.cache = Some(fresh);
    u.pending = None;
    flush(&mut u);
    fresh
}

/// Don't lose the last few utterances of a session on quit.
///
/// DIVERGENCE: the TypeScript hangs this on Electron's `before-quit` from
/// inside the module. A module cannot register that for itself here — it has no
/// `AppHandle` — so the host calls this from its exit path instead. Same
/// guarantee, one line of wiring away: without that call, a quit inside two
/// seconds of the last utterance loses it.
pub fn flush_pending_usage() {
    let mut u = usage().lock().unwrap();
    if u.pending.is_some() {
        flush(&mut u);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests deliberately stop at the water's edge: every one of them
    // exercises the pure half — parsing, trimming, capping, counting,
    // formatting — and NONE of them calls `add_history`, `delete_history`,
    // `clear_history` or `record_usage`. Those write to
    // `%APPDATA%\spalevoice`, which on this machine is a real person's real
    // dictation history. A test run must not be able to delete it.

    // ─── history ─────────────────────────────────────────────────────────────

    #[test]
    fn a_truncated_history_file_costs_the_history_not_the_launch() {
        // The last byte lost to a power cut mid-write.
        let cut = r#"[{"id":"a","text":"hello","lang":"en","ts":1724841234567,"chars":5}"#;
        assert!(parse_history(cut).is_empty());
        // And every other shape a half-written or hand-edited file takes.
        assert!(parse_history("").is_empty());
        assert!(parse_history("[").is_empty());
        assert!(parse_history("not json at all").is_empty());
    }

    #[test]
    fn a_file_that_is_not_an_array_loads_as_an_empty_history() {
        assert!(parse_history("null").is_empty());
        assert!(parse_history(r#"{"id":"a","text":"b","ts":1}"#).is_empty());
        assert!(parse_history("42").is_empty());
    }

    #[test]
    fn only_id_text_and_ts_decide_whether_an_entry_survives() {
        let raw = r#"[
            {"id":"full","text":"a","lang":"en","ts":3,"chars":1},
            {"id":"bare","text":"b","ts":2},
            {"id":"no-text","ts":1},
            {"id":"ts-as-string","text":"c","ts":"1"},
            {"text":"no-id","ts":1},
            "not an object",
            null
        ]"#;
        let list = parse_history(raw);
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["full", "bare"]);
        // The one with no lang and no chars keeps them missing rather than
        // being invented — it is written back exactly as it was found.
        assert_eq!(list[1].lang, None);
        assert_eq!(list[1].chars, None);
        assert_eq!(serde_json::to_string(&list[1]).unwrap(), r#"{"id":"bare","text":"b","ts":2}"#);
    }

    #[test]
    fn the_newest_entry_is_first_and_the_cap_drops_the_oldest() {
        let entry = |id: &str, ts: f64| HistoryEntry {
            id: id.to_string(),
            text: format!("t{id}"),
            lang: Some("en".into()),
            ts,
            chars: Some(2.0),
        };
        let mut list: Vec<HistoryEntry> = Vec::new();
        for i in 0..MAX_ENTRIES {
            prepend_capped(&mut list, entry(&format!("e{i}"), i as f64));
        }
        // A full history, newest first, and nothing dropped yet.
        assert_eq!(list.len(), MAX_ENTRIES);
        assert_eq!(list[0].id, "e499");
        assert_eq!(list[MAX_ENTRIES - 1].id, "e0");

        prepend_capped(&mut list, entry("newest", 9_999.0));
        assert_eq!(list.len(), MAX_ENTRIES);
        assert_eq!(list[0].id, "newest");
        // The one that went is the oldest, not the one just spoken.
        assert!(!list.iter().any(|e| e.id == "e0"));
        assert!(list.iter().any(|e| e.id == "e499"));
    }

    #[test]
    fn whitespace_is_not_a_transcript() {
        assert!(make_entry("", "en").is_none());
        assert!(make_entry("   \r\n\t ", "en").is_none());
        // A lone byte-order mark is whitespace to JavaScript, so it is here too.
        assert!(make_entry("\u{FEFF}", "en").is_none());
        assert_eq!(make_entry("  hello  ", "en").unwrap().text, "hello");
    }

    #[test]
    fn the_trim_is_the_javascript_one_rather_than_the_rust_one() {
        assert_eq!(js_trim("  hi  "), "hi");
        assert_eq!(js_trim("\r\n hi \t"), "hi");
        assert_eq!(js_trim("\u{00A0}hi\u{00A0}"), "hi", "NBSP: both languages trim it");
        assert_eq!(js_trim("\u{FEFF}hi\u{FEFF}"), "hi", "BOM: JavaScript trims it, str::trim does not");
        assert_eq!(js_trim("\u{0085}hi"), "\u{0085}hi", "NEL: str::trim eats it, JavaScript does not");
        assert_eq!(js_trim("a b"), "a b", "only the ends");
    }

    #[test]
    fn chars_counts_utf16_units_the_way_string_length_does() {
        assert_eq!(make_entry("hello", "en").unwrap().chars, Some(5.0));
        assert_eq!(make_entry("\u{010D}\u{0107}\u{017E}", "sr").unwrap().chars, Some(3.0));
        assert_eq!(make_entry("na\u{00EF}ve", "en").unwrap().chars, Some(5.0));
        // One character, two code units — the number the Electron build wrote.
        assert_eq!(make_entry("\u{1F44B}", "en").unwrap().chars, Some(2.0));
        assert_eq!(utf16_len("\u{1F44B}"), 2.0);
    }

    #[test]
    fn an_id_is_two_base36_fields_and_two_made_together_still_differ() {
        let id = new_id();
        let (left, right) = id.split_once('-').expect("timestamp-random");
        assert!(!left.is_empty() && !right.is_empty(), "{id}");
        assert!(
            id.chars().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || c == '-'),
            "{id}"
        );
        // Several transcripts can land in the same millisecond; the suffix is
        // the only thing keeping their ids apart.
        let many: std::collections::HashSet<String> = (0..200).map(|_| new_id()).collect();
        assert_eq!(many.len(), 200);
    }

    #[test]
    fn base36_matches_number_to_string_36() {
        assert_eq!(base36(0), "0");
        assert_eq!(base36(35), "z");
        assert_eq!(base36(36), "10");
        assert_eq!(base36(1295), "zz");
        assert_eq!(base36(1296), "100");
        // A present-day Date.now() is eight digits, and stays eight until 2059.
        assert_eq!(base36(1_787_000_000_000).len(), 8);
    }

    #[test]
    fn an_entry_is_written_with_the_same_keys_in_the_same_order_as_json_stringify() {
        let e = HistoryEntry {
            id: "m0k9x8z1-6ku2".into(),
            text: "hello".into(),
            lang: Some("en".into()),
            ts: 1_724_841_234_567.0,
            chars: Some(5.0),
        };
        let j = serde_json::to_string_pretty(&e).unwrap();
        let at = |k: &str| j.find(k).unwrap_or_else(|| panic!("{k} missing from {j}"));
        assert!(at("\"id\"") < at("\"text\""));
        assert!(at("\"text\"") < at("\"lang\""));
        assert!(at("\"lang\"") < at("\"ts\""));
        assert!(at("\"ts\"") < at("\"chars\""));
        // A timestamp is a whole number, and JSON.stringify writes it as one.
        assert!(j.contains("1724841234567"), "{j}");
        assert!(!j.contains("1724841234567.0"), "{j}");
        assert!(!j.contains("5.0"), "{j}");
    }

    // ─── usage ───────────────────────────────────────────────────────────────

    #[test]
    fn a_broken_usage_file_starts_a_fresh_period_rather_than_throwing() {
        let now = crate::core::now_ms();
        for raw in ["", "{", "not json", "null", "[]", "\"nope\""] {
            let s = stats_from(raw);
            assert!(s.since > 0.0, "{raw}");
            assert!((now - s.since).abs() < 5_000.0, "{raw}: a period starting now");
            assert_eq!((s.segments, s.seconds, s.cost, s.chars), (0.0, 0.0, 0.0, 0.0), "{raw}");
        }
    }

    #[test]
    fn a_since_of_zero_is_not_a_since() {
        // `num(raw.since) || Date.now()` — zero is falsy, so the period starts
        // now rather than in 1970 and the readout stops claiming 56 years.
        let s = stats_from(r#"{"since":0,"segments":3,"chars":40}"#);
        assert!(s.since > 1_600_000_000_000.0);
        assert_eq!(s.segments, 3.0);
        assert_eq!(s.chars, 40.0);
    }

    #[test]
    fn a_counter_that_is_not_a_positive_number_reads_as_zero() {
        let s = stats_from(
            r#"{"since":1724841234567,"segments":-5,"seconds":"12","cost":true,"chars":null}"#,
        );
        assert_eq!(s.since, 1_724_841_234_567.0);
        assert_eq!(s.segments, 0.0, "a negative count is not a count");
        assert_eq!(s.seconds, 0.0, "a string is not a number");
        assert_eq!(s.cost, 0.0);
        assert_eq!(s.chars, 0.0);
        // A field that is simply absent reads the same way.
        assert_eq!(stats_from("{}").segments, 0.0);
    }

    #[test]
    fn a_provider_that_reports_nothing_still_counts_the_segment_and_the_characters() {
        let mut s = empty(1_724_841_234_567.0);
        accumulate(&mut s, None, 42.0);
        assert_eq!(s.segments, 1.0);
        assert_eq!(s.chars, 42.0);
        // The local-Whisper path: no provider, so no seconds and no cost. The
        // readout stops saying "nothing transcribed yet" to somebody who has
        // dictated all afternoon.
        assert_eq!(s.seconds, 0.0);
        assert_eq!(s.cost, 0.0);
    }

    #[test]
    fn cost_is_only_ever_the_providers_own_reported_figure() {
        let mut s = empty(0.0);
        accumulate(&mut s, Some(ProviderUsage { seconds: Some(12.0), cost: Some(0.0021) }), 100.0);
        assert_eq!(s.cost, 0.0021);
        assert_eq!(s.seconds, 12.0);
        // A reply that carries seconds but no cost adds seconds and NOTHING to
        // the total — no price table, no per-minute guess.
        accumulate(&mut s, Some(ProviderUsage { seconds: Some(30.0), cost: None }), 50.0);
        assert_eq!(s.seconds, 42.0);
        assert_eq!(s.cost, 0.0021, "never estimated from a rate");
        assert_eq!(s.segments, 2.0);
        assert_eq!(s.chars, 150.0);
        // And a figure that arrived negative or infinite is dropped rather than
        // subtracted from what has been spent.
        accumulate(&mut s, Some(ProviderUsage { seconds: Some(-1.0), cost: Some(f64::NAN) }), -9.0);
        assert_eq!(s.seconds, 42.0);
        assert_eq!(s.cost, 0.0021);
        assert_eq!(s.chars, 150.0);
        assert_eq!(s.segments, 3.0, "the call still happened");
    }

    #[test]
    fn a_reset_zeroes_everything_and_dates_the_new_period() {
        let s = empty(1_724_841_234_567.0);
        assert_eq!(s.since, 1_724_841_234_567.0);
        assert_eq!((s.segments, s.seconds, s.cost, s.chars), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn usage_is_written_with_whole_numbers_as_whole_numbers() {
        let s = UsageStats {
            since: 1_724_841_234_567.0,
            segments: 3.0,
            seconds: 12.0,
            cost: 0.0,
            chars: 100.0,
        };
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            r#"{"since":1724841234567,"segments":3,"seconds":12,"cost":0,"chars":100}"#
        );
        // A real cost keeps every digit the provider sent.
        let spent = UsageStats { cost: 0.0021, seconds: 3.5, ..s };
        let j = serde_json::to_string(&spent).unwrap();
        assert!(j.contains(r#""cost":0.0021"#), "{j}");
        assert!(j.contains(r#""seconds":3.5"#), "{j}");
    }
}
