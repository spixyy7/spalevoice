//! Transcription — the ONE place the API key is read and used.
//!
//! This is `src/main/transcribe-openai.ts`, in Rust. The renderer hands the host
//! a base64-encoded 16-bit PCM WAV (one VAD-delimited utterance); the bridge
//! decodes it and this module POSTs the bytes to `{baseUrl}/audio/transcriptions`
//! and returns the text. The key never leaves this process, it is never logged,
//! and it is never interpolated into anything that goes back across the bridge.
//!
//! Three providers are supported:
//!   • OpenAI (default)  — multipart form-data upload of the WAV file.
//!   • OpenRouter        — JSON body with base64 `input_audio` (set
//!     OPENAI_BASE_URL=https://openrouter.ai/api/v1 and use your OpenRouter key;
//!     model slug is namespaced, e.g. openai/gpt-transcribe).
//!   • ElevenLabs Scribe — its own vendor, its own key, chosen by the MODEL.
//!
//! Language: 'sr-en' (auto) omits the `language` hint and lets the model detect,
//! which is the only mode that can come back in a language you did not name —
//! speak Mandarin with the hint set to 'en' and the model will hand you English
//! letters. 'en' / 'sr' / 'zh' pass an ISO-639-1 hint, which is more precise but
//! only for the language you actually spoke.
//!
//! Accuracy levers applied here:
//!   • temperature 0 (deterministic, no creative re-wording),
//!   • a BIASING prompt — the user's custom vocabulary plus the tail of what was
//!     already dictated this session. This is a style/vocabulary sample, NOT an
//!     instruction: transcription models treat `prompt` as "text that preceded
//!     this audio", so an instruction ("transcribe accurately in Serbian") makes
//!     output worse while a real word list makes it better.
//!   • a SCRIPT SAMPLE for Serbian, on the utterance that has no previous
//!     sentence to follow, so the answer is written in Latin and the English
//!     words inside it keep their own spelling (see `script_seed`).
//!   • a second look when auto-detect answers in a language nobody dictates
//!     here (`foreign_cyrillic`; the caller asks again as Serbian).
//!   • retries on transient failures, so a hiccup never silently eats a phrase.
//!
//! COST IS NEVER ESTIMATED. Only a figure the provider itself reported is passed
//! upward. OpenRouter returns `{seconds, cost}`; OpenAI direct returns neither,
//! and in that case the usage counters get nothing rather than a guess.
//!
//! The multipart body is assembled by hand rather than through a form-encoding
//! crate: three field names and one file part is less code than a dependency,
//! and the field names are the whole contract — get one wrong and the answer is
//! a 400 whose body nobody can read.

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use serde_json::Value;

// ─── What a call comes back as ───────────────────────────────────────────────

/// What the provider says this call cost, when it reports it. OpenRouter always
/// does; OpenAI direct does not. Both fields are `None` rather than zero when
/// the provider stayed silent — zero would read as "this was free", which is a
/// claim nobody made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Usage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

/// `TranscribeResult` from `src/shared/types.ts`, and it serialises to exactly
/// that shape — `{ text, error?, usage? }` — because the renderer reads it
/// unchanged.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TranscribeOutcome {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

impl TranscribeOutcome {
    /// `{ text: '', error }` — the shape the engine surfaces on the bubble
    /// instead of crashing.
    fn failed(error: impl Into<String>) -> Self {
        TranscribeOutcome { text: String::new(), error: Some(error.into()), usage: None }
    }
}

// ─── Noise ───────────────────────────────────────────────────────────────────

/// Stock phrases the model emits on silence / room noise (Whisper-family
/// training artifacts: the sign-off of a video, a subtitle credit). Dropped so
/// a stray "thanks for watching" never gets typed into your editor.
/// Deliberately does NOT include ordinary short words ("ok", "so", "the",
/// "bye") — those are real dictation, and eating them is worse than a rare
/// hallucination slipping through.
///
/// Compared after [`noise_key`], so every entry is lowercase with the Serbian
/// diacritics folded: "hvala sto pratite" answers for "Hvala što pratite."
const NOISE_HALLUCINATIONS: [&str; 25] = [
    "you",
    "thanks for watching",
    "thank you for watching",
    "thanks for listening",
    "please subscribe",
    "subscribe",
    "like and subscribe",
    "see you next time",
    "see you in the next video",
    "uh",
    "um",
    "mm",
    "mhm",
    "hmm",
    "huh",
    "hvala na gledanju",
    "hvala sto pratite",
    "hvala sto pratite kanal",
    "hvala sto ste gledali",
    "hvala vam sto ste gledali",
    "pretplatite se",
    "pretplatite se na kanal",
    "vidimo se u sledecem videu",
    "vidimo se u sljedecem videu",
    "nastavice se",
];

/// How a subtitle credit starts. The models learnt speech from subtitled video,
/// and on room tone they write the line that closed the file.
const CREDIT_PREFIXES: [&str; 7] =
    ["titlovi", "titl ", "titl:", "subtitles by", "captions by", "translated by", "prevod titla"];

/// Things people really do dictate on their own — and the models' favourite
/// thing to write over a cough. They used to sit in the list above, so saying
/// "Hvala." after a pause typed nothing at all, every time, which is a far more
/// common event than the hallucination it guarded against. Now they are only
/// noise when the recording is too long to have been two words
/// ([`is_noise_for`]).
const COURTESIES: [&str; 8] = [
    "thank you",
    "thank you very much",
    "thank you so much",
    "thanks",
    "hvala",
    "hvala vam",
    "hvala lepo",
    "hvala puno",
];

/// A courtesy takes about a second to say. With the recorder's lead-in and
/// trailing silence that is a clip of two to three seconds; one much longer
/// than this that came back as only "Thank you." was not somebody saying it.
const COURTESY_MAX_SECONDS: f64 = 4.0;

/// Lowercase, Serbian diacritics folded, trailing sentence punctuation gone.
///
/// The strip happens BEFORE the trim, because it is anchored to the end of the
/// string and a trailing space would otherwise stop it dead.
fn noise_key(text: &str) -> String {
    let folded: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'š' => 's',
            'ž' => 'z',
            'č' | 'ć' => 'c',
            other => other,
        })
        .collect();
    folded
        .trim()
        .trim_end_matches(|c| c == '!' || c == '?' || c == '.' || c == '…')
        .trim()
        .to_string()
}

/// "[Muzika]", "(smeh)", "*kašalj*", "♪♪" — the model describing a sound
/// instead of transcribing a word. Only when it is the WHOLE utterance: brackets
/// inside a sentence are something somebody dictated.
fn is_sound_annotation(t: &str) -> bool {
    let wrapped = |open: char, close: char| {
        t.len() > 1
            && t.starts_with(open)
            && t.ends_with(close)
            && !t[open.len_utf8()..t.len() - close.len_utf8()].contains(open)
    };
    wrapped('[', ']') || wrapped('(', ')') || wrapped('*', '*') || t.contains('♪')
}

/// Whether this transcript is room tone rather than something somebody said.
pub fn is_noise(text: &str) -> bool {
    let key = noise_key(text);
    let t = key.as_str();
    if t.is_empty() {
        return true;
    }
    if NOISE_HALLUCINATIONS.contains(&t) {
        return true;
    }
    // Punctuation-only output.
    if !t.chars().any(|c| c.is_alphabetic() || c.is_numeric()) {
        return true;
    }
    if is_sound_annotation(t) {
        return true;
    }
    // A subtitle credit is short. A sentence that merely begins with the word
    // ("Titlovi kasne dve sekunde, popravi to") is dictation and is long.
    if t.contains("amara.org")
        || (CREDIT_PREFIXES.iter().any(|p| t.starts_with(p)) && t.split_whitespace().count() <= 8)
    {
        return true;
    }
    false
}

/// [`is_noise`], with the one piece of evidence the text alone cannot give: how
/// long the recording was. See [`COURTESIES`].
pub fn is_noise_for(text: &str, audio_seconds: f64) -> bool {
    if is_noise(text) {
        return true;
    }
    audio_seconds > COURTESY_MAX_SECONDS && COURTESIES.contains(&noise_key(text).as_str())
}

/// How long a recorder WAV plays for: 16 kHz, mono, 16-bit, after a 44-byte
/// header. Only ever compared against a few seconds, so a header that is a
/// little longer than that changes nothing.
pub fn wav_seconds(wav: &[u8]) -> f64 {
    wav.len().saturating_sub(44) as f64 / 32_000.0
}

// ─── A language nobody asked for ─────────────────────────────────────────────

/// Whether this is Cyrillic that is not Serbian.
///
/// Auto-detect on a short Serbian utterance sometimes answers in Russian,
/// Bulgarian, Ukrainian or Macedonian. The transliteration below only knows the
/// thirty Serbian letters, so such an answer was typed half converted — Latin
/// with the odd "ы" or "я" left standing in it. Any Cyrillic letter outside the
/// Serbian alphabet is proof the model picked the wrong language, and the
/// caller asks again with Serbian named.
pub fn foreign_cyrillic(text: &str) -> bool {
    text.chars().any(|c| {
        ('\u{0400}'..='\u{04ff}').contains(&c)
            && c.is_alphabetic()
            && cyr_letter(c).is_none()
            && cyr_digraph(c).is_none()
    })
}

// ─── The language hint ───────────────────────────────────────────────────────

fn lang_hint(lang: &str) -> Option<&'static str> {
    match lang {
        "en" => Some("en"),
        "sr" => Some("sr"),
        "zh" => Some("zh"),
        // 'sr-en' → let the model auto-detect.
        _ => None,
    }
}

// ─── Model slugs ─────────────────────────────────────────────────────────────
// Settings stores a BARE model name; each provider needs its own spelling.
// OpenRouter namespaces by vendor, so a blanket `openai/` prefix would break the
// non-OpenAI models — hence an explicit map with the prefix only as a fallback.
const OPENROUTER_SLUGS: [(&str, &str); 8] = [
    ("gpt-transcribe", "openai/gpt-transcribe"),
    ("gpt-4o-transcribe", "openai/gpt-4o-transcribe"),
    ("gpt-4o-mini-transcribe", "openai/gpt-4o-mini-transcribe"),
    ("whisper-1", "openai/whisper-1"),
    ("whisper-large-v3", "openai/whisper-large-v3"),
    ("whisper-large-v3-turbo", "openai/whisper-large-v3-turbo"),
    ("chirp-3", "google/chirp-3"),
    ("voxtral-mini-transcribe", "mistralai/voxtral-mini-transcribe"),
];

fn resolve_model(bare: &str, is_openrouter: bool) -> String {
    let m = bare.trim();
    if is_openrouter {
        if m.contains('/') {
            return m.to_string(); // already namespaced
        }
        // The map, else assume OpenAI.
        return OPENROUTER_SLUGS
            .iter()
            .find(|(k, _)| *k == m)
            .map(|(_, v)| (*v).to_string())
            .unwrap_or_else(|| format!("openai/{m}"));
    }
    // OpenAI direct only understands its own bare names.
    match m.strip_prefix("openai/") {
        Some(rest) => rest.to_string(),
        None => m.to_string(),
    }
}

/// Model names that mean "send this to ElevenLabs". Written with either
/// separator because their docs use `scribe_v2` and a settings list reads
/// better as `scribe-v2`. Returns the id their API wants, or `None`.
///
/// This is `elevenModelId` from `src/shared/models.ts`, and it lives here only
/// because that shared module has no Rust half yet. It belongs there and must
/// move there when it does: three places have to agree on which vendor a model
/// name means — this client picks the endpoint and the key, the config layer
/// decides whether this copy can record at all, and the settings window decides
/// which key box to warn about. Three spellings of one rule is three chances for
/// them to disagree, and they did once already: somebody who had selected Scribe
/// and pasted an ElevenLabs key was told they had no key at all.
fn eleven_model_id(model: &str) -> Option<String> {
    let m = model.trim().to_lowercase().replace('-', "_");
    (m == "scribe_v2" || m == "scribe_v1").then_some(m)
}

// ─── The biasing prompt ──────────────────────────────────────────────────────
// Capped so a long session can't grow the request without bound (OpenAI ignores
// prompts past a few hundred tokens anyway, and a bloated prompt starts to drag
// the transcript toward it).
const MAX_PROMPT_CHARS: usize = 700;

/// `TranscribeOptions` — the things that bias a transcription.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Comma/newline-separated names, jargon, product names the model keeps
    /// mangling. Sent verbatim as vocabulary biasing.
    pub vocabulary: String,
    /// Tail of what was already transcribed this session — gives the model the
    /// conversational context a per-utterance API otherwise throws away.
    pub context: String,
    /// A sample of the script the answer should be written in, used only while
    /// there is no `context` yet. Empty for "none". See [`script_seed`].
    pub seed: &'static str,
}

// ─── The script sample ───────────────────────────────────────────────────────
//
// Serbian has two alphabets and the models pick Cyrillic. That is harmless for
// Serbian words — `cyr_to_lat` converts them exactly — and ruinous for the
// English ones inside a Serbian sentence, which is how people who write
// software actually talk: asked for Cyrillic, the model spells "commit" as
// "комит" and "GitHub" as "гитхаб", and no transliteration gets those back.
//
// From the second utterance of a session the model is shown the person's own
// previous sentence, already in Latin, and follows it. The FIRST utterance had
// nothing to follow — and with hold-to-talk every utterance is the first. So
// that one is shown a sentence in the script we want instead.
//
// This is a sample, not an instruction, which is the line the prompt has always
// held: the models read `prompt` as text that preceded the audio. The sentences
// are written to be ones nobody dictates, because on unintelligible audio a
// model can hand the prompt straight back — [`is_seed_echo`] drops exactly
// that, and a sentence somebody might really say could not be dropped safely.

/// Explicitly Serbian: every letter that carries a diacritic, and the digraph,
/// so the sample also says "with diacritics".
const SEED_SR: &str =
    "Đorđe i Željka su juče stigli iz Čačka. Šećer, žito i džem već čekaju u ćošku.";

/// Auto-detect for somebody whose interface is Serbian: the same, with an
/// English sentence in the middle, because that is the mixture they speak.
const SEED_SR_EN: &str = "Đorđe i Željka su juče stigli iz Čačka. Their flight from Chicago was two hours late. Šećer, žito i džem već čekaju u ćošku.";

/// The sample for this dictation language, or `""` when there should be none.
///
/// Auto-detect gets one only when the INTERFACE is Serbian. Auto is also what
/// an English or Chinese speaker runs, and a Serbian sentence in front of their
/// audio would pull the detection the wrong way; somebody who reads the app in
/// Serbian is not dictating Mandarin.
pub fn script_seed(dictation_lang: &str, ui_lang: &str) -> &'static str {
    match (dictation_lang, ui_lang) {
        ("sr", _) => SEED_SR,
        ("sr-en", "sr") => SEED_SR_EN,
        _ => "",
    }
}

/// Letters and digits only, lowercased, single-spaced — so punctuation and
/// capitals the model changed on the way back do not hide an echo.
fn echo_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}

/// Whether the model handed the script sample back instead of transcribing.
///
/// A piece of it counts, as long as the piece is at least four words: the
/// models return the tail of a prompt as readily as the whole of it, and four
/// words in a row out of these sentences is not something speech produces.
pub fn is_seed_echo(text: &str, seed: &str) -> bool {
    if seed.is_empty() {
        return false;
    }
    let said = echo_key(text);
    said.split(' ').count() >= 4 && echo_key(seed).contains(&said)
}

/// Vocabulary first (it must survive truncation), then as much context as fits.
///
/// NO INSTRUCTION IS EVER ADDED. What goes out is the user's word list and
/// their own previous sentence — or, before there is one, the script sample
/// above. The models read `prompt` as "text that preceded this audio", so a
/// sentence of instruction in here ("transcribe accurately in Serbian") is read
/// as speech and makes the output worse.
///
/// Lengths are counted in characters rather than in the JavaScript's UTF-16 code
/// units. For the Latin and Cyrillic this ever sees they are the same number,
/// and counting characters is what keeps a surrogate pair from being sliced in
/// half at the cap.
pub(crate) fn build_prompt(o: &Options) -> Option<String> {
    let vocab = collapse_newlines(&o.vocabulary).trim().to_string();
    // The person's own words whenever there are any.
    let ctx = match o.context.trim() {
        "" => o.seed.trim(),
        own => own,
    };
    let mut p = vocab;
    if !ctx.is_empty() {
        // `MAX_PROMPT_CHARS - p.length - 1` in the TypeScript, where a
        // vocabulary longer than the cap makes `room` negative and the whole
        // context is dropped. Saturating subtraction lands in the same place:
        // 0 is not greater than 40 either.
        let room = MAX_PROMPT_CHARS.saturating_sub(p.chars().count() + 1);
        if room > 40 {
            let tail = from_word_start(ctx, room);
            p = if p.is_empty() { tail } else { format!("{p} {tail}") };
        }
    }
    let p = last_chars(&p, MAX_PROMPT_CHARS).trim().to_string();
    (!p.is_empty()).then_some(p)
}

/// `s.slice(-n)` — the last `n` characters, or all of them.
fn last_chars(s: &str, n: usize) -> String {
    let total = s.chars().count();
    s.chars().skip(total.saturating_sub(n)).collect()
}

/// The last `n` characters, starting at a whole word.
///
/// A cut that lands inside a word hands the model half of one as the first
/// thing it reads — "rađujem da pošaljem" — and half a word is a spelling it is
/// then inclined to repeat. So the fragment goes, when there is a space to cut
/// at; text with no space in it is kept as it is.
pub(crate) fn from_word_start(s: &str, n: usize) -> String {
    let total = s.chars().count();
    if total <= n {
        return s.to_string();
    }
    let tail = last_chars(s, n);
    // Cut mid-word only if the character before the tail is not a space.
    let cut_inside_word =
        s.chars().nth(total - n - 1).is_some_and(|c| !c.is_whitespace())
            && tail.chars().next().is_some_and(|c| !c.is_whitespace());
    match tail.find(char::is_whitespace) {
        Some(at) if cut_inside_word => tail[at..].trim_start().to_string(),
        _ => tail,
    }
}

/// `replace(/\s*\n\s*/g, ', ')` — a vocabulary written one term per line becomes
/// one comma-separated line. Any run of whitespace containing a newline is the
/// separator; whitespace without one is left exactly as it was typed.
fn collapse_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = String::new();
    for c in s.chars() {
        if c.is_whitespace() {
            run.push(c);
            continue;
        }
        if !run.is_empty() {
            if run.contains('\n') {
                out.push_str(", ");
            } else {
                out.push_str(&run);
            }
            run.clear();
        }
        out.push(c);
    }
    if !run.is_empty() {
        if run.contains('\n') {
            out.push_str(", ");
        } else {
            out.push_str(&run);
        }
    }
    out
}

// ─── Cyrillic → Latin ────────────────────────────────────────────────────────
// The models return Serbian in Cyrillic; the user writes Latin, so we
// transliterate. English (no Cyrillic) is left untouched. Digraphs Lj/Nj/Dž use
// the all-caps form when the next letter is also uppercase (e.g. ЉУДИ → LJUDI).

fn cyr_letter(c: char) -> Option<&'static str> {
    Some(match c {
        'А' => "A", 'Б' => "B", 'В' => "V", 'Г' => "G", 'Д' => "D", 'Ђ' => "Đ",
        'Е' => "E", 'Ж' => "Ž", 'З' => "Z", 'И' => "I", 'Ј' => "J", 'К' => "K",
        'Л' => "L", 'М' => "M", 'Н' => "N", 'О' => "O", 'П' => "P", 'Р' => "R",
        'С' => "S", 'Т' => "T", 'Ћ' => "Ć", 'У' => "U", 'Ф' => "F", 'Х' => "H",
        'Ц' => "C", 'Ч' => "Č", 'Ш' => "Š",
        'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'ђ' => "đ",
        'е' => "e", 'ж' => "ž", 'з' => "z", 'и' => "i", 'ј' => "j", 'к' => "k",
        'л' => "l", 'м' => "m", 'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r",
        'с' => "s", 'т' => "t", 'ћ' => "ć", 'у' => "u", 'ф' => "f", 'х' => "h",
        'ц' => "c", 'ч' => "č", 'ш' => "š",
        _ => return None,
    })
}

/// `(mixed case, all caps)` — which one is used depends on the letter AFTER it.
fn cyr_digraph(c: char) -> Option<(&'static str, &'static str)> {
    Some(match c {
        'Љ' => ("Lj", "LJ"),
        'Њ' => ("Nj", "NJ"),
        'Џ' => ("Dž", "DŽ"),
        'љ' => ("lj", "lj"),
        'њ' => ("nj", "nj"),
        'џ' => ("dž", "dž"),
        _ => return None,
    })
}

/// Serbian Cyrillic in, Serbian Latin out. Text with no Cyrillic in it — which
/// is every English transcript — comes back byte for byte.
pub fn cyr_to_lat(s: &str) -> String {
    // U+0400–U+04FF, the same range the TypeScript's /[Ѐ-ӿ]/ covers.
    if !s.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)) {
        return s.to_string(); // no Cyrillic → leave as-is (English)
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &ch) in chars.iter().enumerate() {
        if let Some((mixed, caps)) = cyr_digraph(ch) {
            // `ch === ch.toUpperCase()` in the TypeScript. The lowercase
            // digraphs map to the same string either way, so this only ever
            // decides between Lj and LJ.
            let ch_upper = ch.to_uppercase().eq([ch]);
            let next_upper = chars.get(i + 1).is_some_and(|n| n.is_uppercase());
            out.push_str(if ch_upper && next_upper { caps } else { mixed });
            continue;
        }
        match cyr_letter(ch) {
            Some(lat) => out.push_str(lat),
            None => out.push(ch),
        }
    }
    out
}

// ─── Retry policy ────────────────────────────────────────────────────────────
// A dropped segment is a lost phrase the user has to re-dictate, so transient
// failures are worth one or two quick retries. Auth/validation errors are not
// retried — they will never succeed.
const RETRY_DELAYS_MS: [u64; 2] = [400, 1200];
const REQUEST_TIMEOUT_MS: u64 = 60_000;

fn is_retryable(status: u16) -> bool {
    status == 408 || status == 409 || status == 429 || status >= 500
}

/// Observed on ordinary dictation only. Reading this never makes an API call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiStatus {
    Unknown, KeyValid, CheckUnavailable, Working, InvalidKey, QuotaExceeded, RateLimited, AccessDenied,
    NetworkError, ServiceError, RequestError,
}

impl ApiStatus {
    fn prevents_retry(self) -> bool {
        matches!(self, Self::InvalidKey | Self::QuotaExceeded | Self::AccessDenied)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ApiObservation {
    scope: String,
    status: ApiStatus,
}

// Only a one-way fingerprint and an enum are persisted, never a key, URL,
// transcript or provider error body. A new key/endpoint/model starts unknown;
// an in-flight response cannot mark a different configuration as working.
fn api_scope(key: &str, endpoint: &str, model: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in [key, endpoint, model] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn api_observations() -> &'static Mutex<Vec<ApiObservation>> {
    static OBSERVED: OnceLock<Mutex<Vec<ApiObservation>>> = OnceLock::new();
    OBSERVED.get_or_init(|| {
        let saved = std::fs::read_to_string(crate::core::data_file("api-status.json"))
            .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Mutex::new(saved)
    })
}

fn record_api_status(scope: &str, status: ApiStatus) {
    let mut observed = lock(api_observations());
    if !update_observations(&mut observed, scope, status) { return; }
    if let Ok(json) = serde_json::to_string(&*observed) {
        let _ = std::fs::write(crate::core::data_file("api-status.json"), json);
    }
}

fn update_observations(observed: &mut Vec<ApiObservation>, scope: &str, status: ApiStatus) -> bool {
    if observed.iter().any(|v| v.scope == scope && v.status == status) { return false; }
    observed.retain(|v| v.scope != scope);
    observed.push(ApiObservation { scope: scope.into(), status });
    if observed.len() > 16 { observed.remove(0); }
    true
}

fn observed_status(observed: &[ApiObservation], scope: &str) -> ApiStatus {
    observed.iter().find(|v| v.scope == scope).map(|v| v.status).unwrap_or(ApiStatus::Unknown)
}

pub fn api_status() -> ApiStatus {
    let selected = model_from_settings(settings_json().as_ref());
    if selected.starts_with("local-") { return ApiStatus::Unknown; }
    let eleven = eleven_model_id(&selected);
    let Some(key) = (if eleven.is_some() { eleven_key() } else { api_key() }) else {
        return ApiStatus::Unknown;
    };
    let (base, router) = resolve_endpoint(eleven.is_some(), &key, &configured_base_url());
    let model = eleven.clone().unwrap_or_else(|| resolve_model(&selected, router));
    let scope = api_scope(&key, if eleven.is_some() { ELEVEN_URL } else { &base }, &model);
    observed_status(&lock(api_observations()), &scope)
}

fn status_from_reply(reply: &Reply) -> ApiStatus {
    let body: Value = reply.body.as_deref().and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let error = body.get("error").or_else(|| body.get("detail")).unwrap_or(&body);
    let code = error.get("code").and_then(Value::as_str).unwrap_or("");
    let kind = error.get("type").or_else(|| error.get("status"))
        .and_then(Value::as_str).unwrap_or("");
    let is_quota = |s: &str| matches!(s,
        "insufficient_quota" | "credit_balance_exhausted" | "quota_exceeded" |
        "organization_spend_limit_exceeded" | "project_spend_limit_exceeded" |
        "organization_usage_limit_exceeded" | "billing_hard_limit_reached" |
        "billing_not_active");
    if is_quota(code) || is_quota(kind) || reply.status == 402 {
        return ApiStatus::QuotaExceeded;
    }
    match reply.status {
        401 => ApiStatus::InvalidKey,
        403 => ApiStatus::AccessDenied,
        429 => ApiStatus::RateLimited,
        500..=599 => ApiStatus::ServiceError,
        _ => ApiStatus::RequestError,
    }
}

fn retry_reply(reply: &Reply) -> bool {
    is_retryable(reply.status) && !status_from_reply(reply).prevents_retry()
}

fn api_error_message(reply: &Reply, provider: &str, key: &str) -> String {
    let advice = match status_from_reply(reply) {
        ApiStatus::InvalidKey => "API key is invalid, expired or revoked. Replace it in Settings.",
        ApiStatus::QuotaExceeded => "No API credit or usage limit reached. Check the provider's billing and limits.",
        ApiStatus::RateLimited => "Too many requests. Wait briefly and try again.",
        ApiStatus::AccessDenied => "Access denied. Check the key's permissions and model access.",
        ApiStatus::ServiceError => "Service temporarily unavailable. Try again later.",
        _ => return format!("{provider} {}: {}", reply.status, safe_err(reply).replace(key, "[redacted]")),
    };
    format!("{provider}: {advice}")
}

// ─── Where the key and the endpoint come from ────────────────────────────────
//
// This is the reading half of `src/main/config.ts`, and it is here rather than
// in a `config.rs` because transcription is the only thing in this build that
// needs it yet — a transcription client that cannot find the key is not a port
// of anything. It moves to `config.rs` verbatim when that module lands, and the
// three constants below move with it.
//
// SECRETS LIVE IN `.env` ONLY. They are never written to config.json and never
// cross the bridge; the renderer only ever learns `hasKey: boolean`.
//
// Two `.env` files are in play and the order between them is load-bearing:
// `<userData>/.env` is where Settings writes, and it OUTRANKS the repo one, so
// reading only the repo copy gives a stale answer — an app that says "No key
// set" about a key that is right there.

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// gpt-transcribe is OpenAI's current transcription model — more accurate than
/// (and cheaper than) the gpt-4o-transcribe it replaces.
const DEFAULT_MODEL: &str = "gpt-transcribe";
const MODEL_GENERATION: i64 = 2;
/// Defaults a previous version shipped. Anyone still on one of these was never
/// making a choice, just inheriting it — so they get carried to the new one.
const SUPERSEDED_DEFAULTS: [&str; 2] = ["gpt-4o-transcribe", "openai/gpt-4o-transcribe"];

/// A poisoned lock means some earlier caller panicked while holding it, which
/// is not a reason to panic the dictation path too. The data behind it is a
/// cache; the worst a recovered guard can hold is a stale one.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Highest precedence first.
///
/// DIVERGENCE: Electron's candidate list is `userData/.env`, `app.getAppPath()`
/// and `process.resourcesPath`. Tauri has no equivalent of the last two, so they
/// are reconstructed from the executable's own location: the folder the exe sits
/// in (an installed copy), its `resources` subfolder (what the bundler fills),
/// and — for a dev run out of `target\debug` — the nearest ancestor holding a
/// `package.json`, which is the repo root `app.getAppPath()` would have returned.
fn env_candidate_paths() -> Vec<std::path::PathBuf> {
    let mut paths = vec![crate::core::data_file(".env")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            paths.push(dir.join(".env"));
            paths.push(dir.join("resources").join(".env"));
            for anc in dir.ancestors().take(6) {
                if anc.join("package.json").is_file() {
                    paths.push(anc.join(".env"));
                    break;
                }
            }
        }
    }
    paths
}

/// Minimal .env parser — `KEY=VALUE`, ignores blanks/comments, strips quotes.
fn parse_env(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        if eq == 0 {
            continue;
        }
        let key = line[..eq].trim().to_string();
        let mut val = line[eq + 1..].trim();
        let quoted = (val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\''));
        // `val.length >= 2` is implicit in JavaScript's slice(1, -1); a lone
        // quote would otherwise panic on the byte range here.
        if quoted && val.chars().count() >= 2 {
            val = &val[1..val.len() - 1];
        }
        out.push((key, val.to_string()));
    }
    out
}

#[derive(Default)]
struct EnvCache {
    /// Newest mtime across every candidate file, in nanoseconds. Zero when none
    /// of them exist.
    stamp: u128,
    loaded: bool,
    vars: Vec<(String, String)>,
}

fn env_cache() -> &'static Mutex<EnvCache> {
    static C: OnceLock<Mutex<EnvCache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(EnvCache::default()))
}

fn env_stamp(paths: &[std::path::PathBuf]) -> u128 {
    let mut newest = 0u128;
    for p in paths {
        if let Ok(t) = std::fs::metadata(p).and_then(|m| m.modified()) {
            if let Ok(d) = t.duration_since(std::time::UNIX_EPOCH) {
                newest = newest.max(d.as_nanos());
            }
        }
    }
    newest
}

/// The merged .env, reloaded whenever any candidate file changes on disk.
///
/// The reload is what makes a key pasted into Settings work WITHOUT a restart:
/// Settings writes `<userData>/.env` and the very next utterance picks it up.
/// It costs one `metadata()` per tiny file per lookup, which is nothing beside a
/// network round trip, and it is the fix for the stale "No key set" state.
fn env_value(name: &str) -> Option<String> {
    let paths = env_candidate_paths();
    let stamp = env_stamp(&paths);
    let mut cache = lock(env_cache());
    if !cache.loaded || cache.stamp != stamp {
        // Lowest precedence first so later files overwrite earlier ones.
        let mut merged: Vec<(String, String)> = Vec::new();
        for p in paths.iter().rev() {
            let Ok(text) = std::fs::read_to_string(p) else { continue };
            for (k, v) in parse_env(&text) {
                let existing = merged.iter().position(|(mk, _)| *mk == k);
                match existing {
                    Some(i) => merged[i].1 = v,
                    None => merged.push((k, v)),
                }
            }
        }
        cache.vars = merged;
        cache.stamp = stamp;
        cache.loaded = true;
    }
    // A key that is present but blank is not an answer — fall through to the
    // process environment exactly as the TypeScript does.
    if let Some((_, v)) = cache.vars.iter().find(|(k, _)| k.as_str() == name) {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    drop(cache);
    std::env::var(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// `sk-...` is the placeholder the shipped `.env.example` carries. Treating it
/// as a key would send a request that can only ever come back 401.
fn usable_key(k: String) -> Option<String> {
    (k != "sk-...").then_some(k)
}

fn api_key() -> Option<String> {
    env_value("OPENAI_API_KEY").and_then(usable_key)
}

/// ElevenLabs is not reachable through OpenRouter — it is its own vendor with
/// its own key. Kept in the same .env store so there is still exactly one place
/// a secret lives, and still never crossing the bridge.
fn eleven_key() -> Option<String> {
    env_value("ELEVENLABS_API_KEY")
}

fn configured_base_url() -> String {
    env_value("OPENAI_BASE_URL").unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

fn settings_json() -> Option<Value> {
    let raw = std::fs::read_to_string(crate::core::data_file("config.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

/// The model the settings tree names, after the one-time generation bump.
///
/// An install still sitting on a SUPERSEDED default never chose that model, it
/// just inherited it — so it is carried to the current default. Anything else
/// (an explicit pick) is left alone.
///
/// The bump is only READ here. `config.ts` also writes the migrated tree back
/// once, so the decision is recorded rather than re-derived on every launch;
/// that write belongs to the settings loader and would be a second writer of
/// config.json if it happened here.
fn model_from_settings(settings: Option<&Value>) -> String {
    let stored = settings
        .and_then(|s| s.get("model"))
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let generation =
        settings.and_then(|s| s.get("modelGeneration")).and_then(|g| g.as_i64()).unwrap_or(1);
    let model = if generation < MODEL_GENERATION
        && (stored.is_empty() || SUPERSEDED_DEFAULTS.contains(&stored.as_str()))
    {
        DEFAULT_MODEL.to_string()
    } else {
        stored
    };
    if !model.is_empty() {
        return model;
    }
    env_value("SPALEVOICE_MODEL").unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

// ─── The endpoint ────────────────────────────────────────────────────────────

/// Which base URL this call goes to, and whether that is OpenRouter.
///
/// A `sk-or-` key is unambiguously an OpenRouter key, so the OpenRouter endpoint
/// is FORCED even when OPENAI_BASE_URL wasn't picked up from .env (dev / path
/// quirks) — otherwise we would POST an OpenRouter key to api.openai.com and get
/// a 401. The key prefix is the source of truth.
fn resolve_endpoint(eleven: bool, key: &str, raw_base: &str) -> (String, bool) {
    fn looks_openrouter(s: &str) -> bool {
        s.to_lowercase().contains("openrouter.ai")
    }
    let raw = raw_base.trim_end_matches('/');
    let base = if !eleven && key.starts_with("sk-or-") && !looks_openrouter(raw) {
        "https://openrouter.ai/api/v1".to_string()
    } else {
        raw.to_string()
    };
    // OpenRouter exposes the SAME path (/audio/transcriptions) but expects a
    // JSON body with base64 `input_audio`, not OpenAI's multipart upload.
    let is_openrouter = !eleven && looks_openrouter(base.as_str());
    (base, is_openrouter)
}

// ─── The call ────────────────────────────────────────────────────────────────


/// Read-only account metadata. These fixed GET endpoints never run a model or
/// upload audio. Do not fall back to a completion/transcription to test a key.
fn key_check_url(base: &str) -> Option<&'static str> {
    match base.trim_end_matches('/') {
        "https://openrouter.ai/api/v1" => Some("https://openrouter.ai/api/v1/key"),
        "https://api.openai.com/v1" => Some("https://api.openai.com/v1/models"),
        _ => None, // Unknown compatible services have no verified free probe.
    }
}

fn key_check_status(reply: &Reply, router: bool) -> ApiStatus {
    if !(200..300).contains(&reply.status) {
        // Restricted keys can lack metadata permissions and still transcribe.
        return match reply.status {
            401 | 402 | 429 | 500..=599 => status_from_reply(reply),
            _ => ApiStatus::CheckUnavailable,
        };
    }
    let body: Value = reply.body.as_deref().and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let Some(data) = body.get("data") else { return ApiStatus::CheckUnavailable; };
    if router {
        if !data.is_object() { return ApiStatus::CheckUnavailable; }
        if data.get("is_management_key").and_then(Value::as_bool) == Some(true)
            || data.get("is_provisioning_key").and_then(Value::as_bool) == Some(true) {
            return ApiStatus::AccessDenied;
        }
        if data.get("limit_remaining").and_then(Value::as_f64).is_some_and(|n| n <= 0.0) {
            return ApiStatus::QuotaExceeded;
        }
    } else if !data.is_array() {
        return ApiStatus::CheckUnavailable;
    }
    // Authentication is confirmed. This is NOT proof of account credit or of
    // transcription/model permission; the normal request remains authoritative.
    ApiStatus::KeyValid
}

fn merge_key_check(previous: ApiStatus, checked: ApiStatus) -> ApiStatus {
    use ApiStatus::*;
    match checked {
        InvalidKey | QuotaExceeded | AccessDenied => checked,
        KeyValid => match previous {
            QuotaExceeded | AccessDenied | RequestError | Working => previous,
            _ => KeyValid,
        },
        _ if matches!(previous, InvalidKey | QuotaExceeded | AccessDenied | RequestError) => previous,
        CheckUnavailable if previous != Unknown => previous,
        _ => checked,
    }
}

/// One metadata read per minute per configuration, including concurrent callers.
/// Runs outside the UI thread; the last known status remains visible meanwhile.
pub fn refresh_api_status(app: tauri::AppHandle) {
    use std::collections::HashMap;
    use std::time::Instant;
    static CHECKS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    let selected = model_from_settings(settings_json().as_ref());
    if selected.starts_with("local-") || eleven_model_id(&selected).is_some() { return; }
    let Some(key) = api_key() else { return; };
    let (base, router) = resolve_endpoint(false, &key, &configured_base_url());
    let Some(url) = key_check_url(&base) else { return; };
    let model = resolve_model(&selected, router);
    let scope = api_scope(&key, &base, &model);
    {
        let mut checks = lock(CHECKS.get_or_init(|| Mutex::new(HashMap::new())));
        if checks.get(&scope).is_some_and(|last| last.elapsed() < Duration::from_secs(60)) { return; }
        checks.retain(|_, at| at.elapsed() < Duration::from_secs(60));
        checks.insert(scope.clone(), Instant::now());
    }
    std::thread::spawn(move || {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .max_redirects(0)
            .build();
        let client = ureq::Agent::new_with_config(config);
        let checked = match client.get(url).header("Authorization", format!("Bearer {key}")) .call() {
            Ok(response) => key_check_status(&reply_of(response), router),
            Err(_) => ApiStatus::NetworkError,
        };
        let previous = observed_status(&lock(api_observations()), &scope);
        let merged = merge_key_check(previous, checked);
        record_api_status(&scope, merged);
        // No response body, key, account identity or usage data in the log.
        crate::logline(&format!("[api-status] free metadata check: {merged:?}"));
        crate::relay::broadcast_config(&app);
    });
}

/// The renderer sends the WAV as base64 (`voice:transcribe` takes `wavBase64`);
/// the bridge decodes it with this and hands the bytes to [`transcribe`].
///
/// Deliberately as forgiving as Node's `Buffer.from(s, 'base64')`, which is what
/// used to do this job: it ignores anything outside the alphabet, accepts the
/// URL-safe spelling, and drops a trailing character that cannot be part of a
/// group rather than rejecting the whole buffer. A stricter decoder would turn
/// one stray byte in a megabyte of audio into a lost phrase.
pub fn decode_wav_base64(wav_base64: &str) -> Result<Vec<u8>, &'static str> {
    let mut cleaned: String = wav_base64
        .chars()
        .filter_map(|c| match c {
            '-' => Some('+'),
            '_' => Some('/'),
            'A'..='Z' | 'a'..='z' | '0'..='9' | '+' | '/' => Some(c),
            _ => None,
        })
        .collect();
    // A group of one leftover character carries no whole byte. Node discards it.
    if cleaned.len() % 4 == 1 {
        cleaned.pop();
    }
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(cleaned.as_bytes())
        .map_err(|_| "bad audio payload")
}

fn encode_wav_base64(wav: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(wav)
}

/// Transcribe one WAV utterance.
///
/// Returns text on success and `{text:'', error}` on failure — never an `Err`,
/// because the engine surfaces the message on the bubble and carries on rather
/// than tearing the session down.
///
/// The vocabulary comes from the settings tree, as it does under Electron. The
/// session tail does NOT: it belongs to the dictation loop that appends to it
/// after every segment (`index.ts` passes it as
/// `contextCarryover ? sessionTail : ''`), so that loop hands it in through
/// [`transcribe_with`].
pub fn transcribe(wav: &[u8], lang: &str) -> TranscribeOutcome {
    let vocabulary = settings_json()
        .and_then(|s| s.get("customVocabulary").and_then(|v| v.as_str()).map(str::to_string))
        .unwrap_or_default();
    transcribe_with(wav, lang, &Options { vocabulary, ..Options::default() })
}

/// [`transcribe`], with the biasing sample supplied by the caller.
pub fn transcribe_with(wav: &[u8], lang: &str, opts: &Options) -> TranscribeOutcome {
    // ElevenLabs is chosen by the model, not by the base URL, and needs its own
    // key — so the provider has to be resolved before the key is even read.
    //
    // A `local-` model never reaches here at all: it is answered on the machine,
    // and the dictation handler branches away before this function is called.
    let settings = settings_json();
    let selected_model = model_from_settings(settings.as_ref());
    let eleven = eleven_model_id(&selected_model);
    let key = if eleven.is_some() { eleven_key() } else { api_key() };

    if let Some(refusal) = precheck(eleven.is_some(), key.as_deref(), wav) {
        return refusal;
    }
    let key = key.unwrap_or_default();

    let (base_url, is_openrouter) =
        resolve_endpoint(eleven.is_some(), &key, &configured_base_url());
    let model = match &eleven {
        Some(id) => id.clone(),
        None => resolve_model(&selected_model, is_openrouter),
    };
    let hint = lang_hint(lang);
    let prompt = build_prompt(opts);
    let provider_name = if eleven.is_some() {
        "ElevenLabs"
    } else if is_openrouter {
        "OpenRouter"
    } else {
        "OpenAI"
    };
    // The endpoint, the model and whether a prompt rode along — and nothing
    // else. The key is not a parameter of this line and must never become one.
    crate::logline(&format!(
        "[transcribe] provider={provider_name} base={} model={model}{}",
        if eleven.is_some() { ELEVEN_URL } else { base_url.as_str() },
        if prompt.is_some() { " +prompt" } else { "" }
    ));

    // Built once, because OpenRouter wants the audio back in base64 and there is
    // no reason to re-encode it on every retry.
    //
    // The TypeScript forwarded the renderer's own base64 string, which it still
    // had; this function takes bytes, so the string is rebuilt from them. Same
    // audio, canonical padding — the renderer's encoder produces the canonical
    // form too, so the two builds put identical bytes on the wire.
    let wav_base64 = if is_openrouter { encode_wav_base64(wav) } else { String::new() };
    let url = format!("{base_url}/audio/transcriptions");

    let scope = api_scope(&key, if eleven.is_some() { ELEVEN_URL } else { &base_url }, &model);
    let mut attempt = 0usize;
    loop {
        let sent = if let Some(id) = &eleven {
            post_elevenlabs(&key, id, wav, hint, &opts.vocabulary)
        } else if is_openrouter {
            post_openrouter(&url, &key, &model, &wav_base64, hint, prompt.as_deref())
        } else {
            post_openai(&url, &key, &model, wav, hint, prompt.as_deref())
        };

        match sent {
            Ok(reply) if !(200..300).contains(&reply.status) => {
                let status = status_from_reply(&reply);
                let last_error = api_error_message(&reply, provider_name, &key);
                if retry_reply(&reply) && attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                record_api_status(&scope, status);
                return TranscribeOutcome::failed(last_error);
            }
            Ok(reply) => {
                // A malformed success body is not evidence of a working API.
                let valid = reply.body.as_deref().and_then(|b| serde_json::from_str::<Value>(b).ok())
                    .is_some_and(|v| v.get("text").and_then(Value::as_str).is_some());
                record_api_status(&scope, if valid { ApiStatus::Working } else { ApiStatus::ServiceError });
                return if valid { read_reply(reply.body.as_deref()) }
                    else { TranscribeOutcome::failed("The transcription service returned an invalid response.") };
            }
            Err(e) => {
                // Our own timeout, or a network-level failure.
                let last_error = match e {
                    ureq::Error::Timeout(_) => "transcription timed out".to_string(),
                    other => {
                        let m = other.to_string();
                        if m.is_empty() { "transcription failed".to_string() } else { m }
                    }
                };
                if attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                record_api_status(&scope, ApiStatus::NetworkError);
                return TranscribeOutcome::failed(last_error);
            }
        }
    }
}

/// The two refusals that happen before a single byte goes near the network.
fn precheck(eleven: bool, key: Option<&str>, wav: &[u8]) -> Option<TranscribeOutcome> {
    if key.map_or(true, |k| k.is_empty()) {
        return Some(TranscribeOutcome::failed(if eleven {
            "No ElevenLabs key — Scribe is a separate vendor. Paste an ElevenLabs key in \
             Settings, or pick another model."
        } else {
            "No API key — open Settings and paste your key (it is stored in .env)."
        }));
    }
    if wav.is_empty() {
        return Some(TranscribeOutcome::failed("empty audio"));
    }
    None
}

/// A 2xx body, turned into an outcome.
///
/// `None` is a body that could not be read at all, which lands in the same place
/// an unparseable one does: the TypeScript's `res.json().catch(() => null)`.
fn read_reply(body: Option<&str>) -> TranscribeOutcome {
    let data: Option<Value> = body.and_then(|b| serde_json::from_str(b).ok());

    // ONLY figures the provider actually reported — never an estimate. Present
    // if EITHER number came back, because OpenRouter has been known to report
    // one without the other, and half a truth still beats a guess.
    let usage_obj = data.as_ref().and_then(|d| d.get("usage"));
    let seconds = usage_obj.and_then(|u| u.get("seconds")).and_then(Value::as_f64);
    let cost = usage_obj.and_then(|u| u.get("cost")).and_then(Value::as_f64);
    let usage = (seconds.is_some() || cost.is_some()).then_some(Usage { seconds, cost });

    // DIVERGENCE: `(data?.text || '').toString()` would stringify a numeric or
    // boolean `text`; here anything that is not a JSON string is treated as
    // absent. No provider sends one, and a number is not a transcript.
    let text_raw = data.as_ref().and_then(|d| d.get("text")).and_then(Value::as_str).unwrap_or("");
    let text = cyr_to_lat(text_raw.trim());

    // A body that was not JSON at all ends up here as empty text and NO error:
    // the request succeeded, so there is nothing to tell the user to fix, and a
    // silent segment is what a 200 with nothing in it actually means.
    //
    // The usage still rides along even when the transcript turns out to be room
    // tone. It was billed either way, and dropping it would make the spend
    // readout quietly understate what the month cost.
    if text.is_empty() || is_noise(&text) {
        return TranscribeOutcome { text: String::new(), error: None, usage };
    }
    TranscribeOutcome { text, error: None, usage }
}

// ─── The requests ────────────────────────────────────────────────────────────

struct Reply {
    status: u16,
    /// `res.statusText`.
    reason: &'static str,
    /// `None` when the body could not be read — which is the only way
    /// `res.text()` throws.
    body: Option<String>,
}

/// One agent, so connections are pooled the way `fetch`'s keep-alive pooled them.
fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        let config = ureq::Agent::config_builder()
            // The AbortController the Electron build armed around every request.
            // End-to-end, so a server that accepts the upload and then dribbles
            // the response cannot hold a dictation session open forever.
            .timeout_global(Some(Duration::from_millis(REQUEST_TIMEOUT_MS)))
            // `fetch` does not throw on 4xx/5xx and neither may this: the status
            // decides whether to retry and the body IS the error message. Turned
            // into an `Err` they would both be gone.
            .http_status_as_error(false)
            .build();
        ureq::Agent::new_with_config(config)
    })
}

fn reply_of(mut resp: ureq::http::Response<ureq::Body>) -> Reply {
    let status = resp.status();
    Reply {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or(""),
        body: resp.body_mut().read_to_string().ok(),
    }
}

/// OpenAI (and OpenAI-compatible endpoints) — multipart form-data upload.
fn post_openai(
    url: &str,
    key: &str,
    model: &str,
    wav: &[u8],
    hint: Option<&str>,
    prompt: Option<&str>,
) -> Result<Reply, ureq::Error> {
    let boundary = boundary();
    let body = multipart_body(&openai_fields(model, hint, prompt), wav, &boundary);
    let auth = format!("Bearer {key}");
    let ct = format!("multipart/form-data; boundary={boundary}");
    let resp = agent()
        .post(url)
        .header("Authorization", auth.as_str())
        .content_type(ct.as_str())
        .send(body)?;
    Ok(reply_of(resp))
}

fn openai_fields(
    model: &str,
    hint: Option<&str>,
    prompt: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("model", model.to_string()),
        // The transcribe models support json | text response formats (NOT
        // verbose_json).
        ("response_format", "json".to_string()),
        ("temperature", "0".to_string()),
    ];
    if let Some(h) = hint {
        fields.push(("language", h.to_string()));
    }
    if let Some(p) = prompt {
        fields.push(("prompt", p.to_string()));
    }
    fields
}

/// OpenRouter STT — JSON + base64 (no multipart).
fn post_openrouter(
    url: &str,
    key: &str,
    model: &str,
    wav_base64: &str,
    hint: Option<&str>,
    prompt: Option<&str>,
) -> Result<Reply, ureq::Error> {
    let body = openrouter_body(model, wav_base64, hint, prompt);
    let json = serde_json::to_string(&body).unwrap_or_else(|_| "{}".to_string());
    let auth = format!("Bearer {key}");
    let resp = agent()
        .post(url)
        .header("Authorization", auth.as_str())
        .content_type("application/json")
        // Optional attribution headers (rankings only; harmless if ignored).
        .header("HTTP-Referer", "https://github.com/spixyy7/spalevoice")
        .header("X-Title", "SpaleVoice")
        .send(json)?;
    Ok(reply_of(resp))
}

fn openrouter_body(
    model: &str,
    wav_base64: &str,
    hint: Option<&str>,
    prompt: Option<&str>,
) -> Value {
    let mut body = serde_json::json!({
        "model": model,
        "input_audio": { "data": wav_base64, "format": "wav" },
        "temperature": 0,
        "response_format": "json"
    });
    if let Some(map) = body.as_object_mut() {
        if let Some(h) = hint {
            map.insert("language".to_string(), Value::String(h.to_string()));
        }
        if let Some(p) = prompt {
            // `prompt` is not part of OpenRouter's own STT schema, so it goes
            // through the provider passthrough. Unrecognized provider keys are
            // dropped silently, so listing several vendors is safe — only the
            // matched one is forwarded.
            map.insert(
                "provider".to_string(),
                serde_json::json!({
                    "options": {
                        "openai": { "prompt": p },
                        "azure": { "prompt": p },
                        "groq": { "prompt": p }
                    }
                }),
            );
        }
    }
    body
}

// ─── ElevenLabs Scribe ───────────────────────────────────────────────────────
// A third vendor, not reachable through OpenRouter, so it is selected by the
// MODEL rather than by the base URL and carries its own key. The request shape
// is OpenAI's multipart upload with different field names — `model_id` instead
// of `model`, `language_code` instead of `language`, and the key in `xi-api-key`
// rather than a bearer token.
const ELEVEN_URL: &str = "https://api.elevenlabs.io/v1/speech-to-text";

fn post_elevenlabs(
    key: &str,
    model_id: &str,
    wav: &[u8],
    hint: Option<&str>,
    vocabulary: &str,
) -> Result<Reply, ureq::Error> {
    let boundary = boundary();
    let body = multipart_body(&eleven_fields(model_id, hint, vocabulary), wav, &boundary);
    let ct = format!("multipart/form-data; boundary={boundary}");
    let resp =
        agent().post(ELEVEN_URL).header("xi-api-key", key).content_type(ct.as_str()).send(body)?;
    Ok(reply_of(resp))
}

fn eleven_fields(
    model_id: &str,
    hint: Option<&str>,
    vocabulary: &str,
) -> Vec<(&'static str, String)> {
    let mut fields = vec![
        ("model_id", model_id.to_string()),
        // OFF, explicitly. Left on, Scribe writes things like "(laughter)" and
        // "(footsteps)" into the transcript — which this app then types into
        // whatever the user is writing.
        ("tag_audio_events", "false".to_string()),
        ("diarize", "false".to_string()),
    ];
    if let Some(h) = hint {
        fields.push(("language_code", h.to_string()));
    }
    let terms = eleven_keyterms(vocabulary);
    if !terms.is_empty() {
        fields.push(("keyterms", serde_json::to_string(&terms).unwrap_or_else(|_| "[]".into())));
    }
    fields
}

/// Their biasing parameter is a word LIST, not a text sample, so only the user's
/// own vocabulary maps onto it — the rolling session tail does not.
///
/// Deliberately capped: keyterms carry a 20% surcharge, and past 100 of them
/// ElevenLabs bills a 20-second minimum per request, which on utterance-sized
/// audio would cost more than the transcription.
fn eleven_keyterms(vocabulary: &str) -> Vec<String> {
    vocabulary
        .split([',', '\n'])
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().count() <= 50)
        .take(60)
        .map(str::to_string)
        .collect()
}

// ─── multipart/form-data, by hand ────────────────────────────────────────────

/// Random, because the boundary must not occur anywhere inside the binary it
/// wraps and a WAV is arbitrary bytes. 16 random bytes make that a coincidence
/// nobody will ever hit; a fixed string would be a bug that shows up once a year
/// as an unreadable 400.
fn boundary() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        // Only reachable where the OS cannot produce randomness at all. Refusing
        // to transcribe over that would be a worse answer than a boundary seeded
        // from the clock, which is still unique per request.
        b[..8].copy_from_slice(&crate::core::now_ms().to_bits().to_le_bytes());
    }
    let mut s = String::from("----spalevoice");
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// The parts, in the order the TypeScript appends them, then the file.
///
/// THE FIELD NAMES ARE THE CONTRACT. `file`, with the filename `speech.wav` and
/// the content type `audio/wav`, is what both OpenAI and ElevenLabs read; a
/// misspelled part comes back as a 400 whose body says nothing a user could act
/// on.
fn multipart_body(fields: &[(&'static str, String)], file: &[u8], boundary: &str) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(file.len() + 512);
    for (name, value) in fields {
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        out.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        // A bare \n inside a value (the session tail can carry one) would end
        // the part early and truncate the body from there on.
        out.extend_from_slice(normalize_linefeeds(value).as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    out.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n",
    );
    out.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    out.extend_from_slice(file);
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    out
}

/// Every line ending inside a field value becomes CRLF, which is what the
/// `FormData` encoder did underneath.
fn normalize_linefeeds(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            other => out.push(other),
        }
    }
    out
}

// ─── Reading an error out of a response ──────────────────────────────────────

/// `j?.error?.message`, else the JSON re-serialised, else the status text.
///
/// THE TEXT FALLBACK IS UNREACHABLE, AND THIS REPRODUCES THAT RATHER THAN
/// IMPROVING ON IT. The TypeScript reads `await res.json()` and, in the catch,
/// `await res.text()` — but `json()` has already consumed the stream, so on a
/// body that is not JSON the second read throws "Body is unusable" and the
/// second catch returns `res.statusText`. A plain-text 502 from a proxy is
/// therefore reported as "Bad Gateway", which is what the shipped app says, and
/// quietly widening it here would make the two builds disagree about the same
/// failure.
fn safe_err(r: &Reply) -> String {
    if let Some(body) = &r.body {
        if let Ok(v) = serde_json::from_str::<Value>(body) {
            if let Some(m) = v.get("error").and_then(|e| e.get("message")).and_then(Value::as_str) {
                if !m.is_empty() {
                    return m.to_string();
                }
            }
            // DIVERGENCE: `JSON.stringify` keeps the key order the body arrived
            // in; serde_json without `preserve_order` sorts them. Same content,
            // possibly a different order, in a 200-character diagnostic.
            return clip(&serde_json::to_string(&v).unwrap_or_default(), 200);
        }
    }
    r.reason.to_string()
}

/// `.slice(0, n)`, counted in characters so a multi-byte one is never cut in
/// half.
fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn key_check_only_uses_documented_read_only_metadata_endpoints() {
        assert_eq!(key_check_url("https://openrouter.ai/api/v1"), Some("https://openrouter.ai/api/v1/key"));
        assert_eq!(key_check_url("https://api.openai.com/v1/"), Some("https://api.openai.com/v1/models"));
        for unknown in ["https://custom.example/v1", "http://api.openai.com/v1", "https://openrouter.ai.evil/api/v1"] {
            assert_eq!(key_check_url(unknown), None);
        }
    }

    #[test]
    fn key_check_catches_revoked_keys_and_exhausted_key_limits_without_audio() {
        let rejected = api_failure(401, serde_json::json!({"error":{"message":"User not found."}}));
        assert_eq!(key_check_status(&rejected, true), ApiStatus::InvalidKey);
        let depleted = api_failure(200, serde_json::json!({"data":{"limit_remaining":0}}));
        assert_eq!(key_check_status(&depleted, true), ApiStatus::QuotaExceeded);
        let valid = api_failure(200, serde_json::json!({"data":{"limit_remaining":null}}));
        assert_eq!(key_check_status(&valid, true), ApiStatus::KeyValid);
        let management = api_failure(200, serde_json::json!({"data":{"is_management_key":true}}));
        assert_eq!(key_check_status(&management, true), ApiStatus::AccessDenied);
    }

    #[test]
    fn metadata_permissions_do_not_decide_transcription_permission() {
        let restricted = api_failure(403, serde_json::json!({"error":{"message":"Missing api.model.read"}}));
        assert_eq!(key_check_status(&restricted, false), ApiStatus::CheckUnavailable);
        assert_eq!(merge_key_check(ApiStatus::Working, ApiStatus::CheckUnavailable), ApiStatus::Working);
    }

    #[test]
    fn valid_metadata_does_not_erase_transcription_billing_or_model_errors() {
        for previous in [ApiStatus::QuotaExceeded, ApiStatus::AccessDenied, ApiStatus::RequestError] {
            assert_eq!(merge_key_check(previous, ApiStatus::KeyValid), previous);
            assert_eq!(merge_key_check(previous, ApiStatus::NetworkError), previous);
        }
        assert_eq!(merge_key_check(ApiStatus::InvalidKey, ApiStatus::KeyValid), ApiStatus::KeyValid);
        assert_eq!(merge_key_check(ApiStatus::Working, ApiStatus::InvalidKey), ApiStatus::InvalidKey);
    }

    fn api_failure(status: u16, body: Value) -> Reply {
        Reply { status, reason: "API error", body: Some(body.to_string()) }
    }

    #[test]
    fn api_quota_errors_do_not_retry_even_when_http_status_is_429() {
        for code in ["insufficient_quota", "credit_balance_exhausted",
            "organization_spend_limit_exceeded", "project_spend_limit_exceeded",
            "organization_usage_limit_exceeded", "billing_hard_limit_reached"] {
            let reply = api_failure(429, serde_json::json!({"error": {"code": code}}));
            assert_eq!(status_from_reply(&reply), ApiStatus::QuotaExceeded, "{code}");
            assert!(!retry_reply(&reply), "never re-upload audio on {code}");
        }
        let reply = api_failure(429, serde_json::json!({"error": {"code": null, "type": "insufficient_quota"}}));
        assert_eq!(status_from_reply(&reply), ApiStatus::QuotaExceeded);
        assert!(!retry_reply(&reply));
    }

    #[test]
    fn api_temporary_limits_and_server_failures_are_not_billing_failures() {
        for (status, code, expected) in [
            (429, "rate_limit_exceeded", ApiStatus::RateLimited),
            (429, "slow_down", ApiStatus::RateLimited),
            (503, "server_is_overloaded", ApiStatus::ServiceError),
        ] {
            let reply = api_failure(status, serde_json::json!({"error": {"code": code}}));
            assert_eq!(status_from_reply(&reply), expected);
            assert!(retry_reply(&reply));
        }
    }

    #[test]
    fn api_auth_permission_and_model_errors_are_distinct_and_secret_free() {
        for (status, expected) in [(401, ApiStatus::InvalidKey), (403, ApiStatus::AccessDenied), (404, ApiStatus::RequestError)] {
            let reply = api_failure(status, serde_json::json!({"error": {"message": "rejected sk-test-secret"}}));
            assert_eq!(status_from_reply(&reply), expected);
            assert!(!retry_reply(&reply));
            assert!(!api_error_message(&reply, "OpenAI", "sk-test-secret").contains("sk-test-secret"));
        }
    }

    #[test]
    fn api_other_providers_report_quota_without_claiming_invalid_key() {
        let router = api_failure(402, serde_json::json!({"error": {"message": "Insufficient credits"}}));
        let eleven = api_failure(401, serde_json::json!({"detail": {"status": "quota_exceeded", "message": "Credits exhausted"}}));
        for reply in [router, eleven] {
            assert_eq!(status_from_reply(&reply), ApiStatus::QuotaExceeded);
            assert!(!retry_reply(&reply));
        }
    }

    #[test]
    fn api_changed_key_endpoint_or_model_does_not_inherit_old_status() {
        let old = api_scope("sk-old", "https://api.example/v1", "gpt-transcribe");
        let mut observed = Vec::new();
        update_observations(&mut observed, &old, ApiStatus::QuotaExceeded);
        for scope in [api_scope("sk-new", "https://api.example/v1", "gpt-transcribe"),
            api_scope("sk-old", "https://other.example/v1", "gpt-transcribe"),
            api_scope("sk-old", "https://api.example/v1", "other-model")] {
            assert_eq!(observed_status(&observed, &scope), ApiStatus::Unknown);
            update_observations(&mut observed, &scope, ApiStatus::Working);
            // Completion for a previous configuration stays attached to it.
            update_observations(&mut observed, &old, ApiStatus::InvalidKey);
            assert_eq!(observed_status(&observed, &scope), ApiStatus::Working);
        }
    }

    #[test]
    fn api_observations_survive_restart_and_recover_after_success_without_secrets() {
        let scope = api_scope("sk-test-secret", "https://api.example/v1", "gpt-transcribe");
        let mut observed = Vec::new();
        update_observations(&mut observed, &scope, ApiStatus::QuotaExceeded);
        let saved = serde_json::to_string(&observed).unwrap();
        assert!(!saved.contains("sk-test-secret"));
        assert!(!saved.contains("api.example"));
        let mut loaded: Vec<ApiObservation> = serde_json::from_str(&saved).unwrap();
        assert_eq!(observed_status(&loaded, &scope), ApiStatus::QuotaExceeded);
        assert!(update_observations(&mut loaded, &scope, ApiStatus::Working));
        assert_eq!(observed_status(&loaded, &scope), ApiStatus::Working);
        assert!(!update_observations(&mut loaded, &scope, ApiStatus::Working));
        assert_eq!(loaded.len(), 1);
    }


    // ── noise ────────────────────────────────────────────────────────────────

    #[test]
    fn the_stock_silence_phrases_are_dropped() {
        for phrase in [
            "thanks for watching",
            "Hvala na gledanju",
            "Hvala što pratite.",
            "Subscribe",
            "you",
            "Titlovi: Ana",
            "Subtitles by the Amara.org community",
        ] {
            assert!(is_noise(phrase), "{phrase}");
        }
    }

    #[test]
    fn a_courtesy_is_dictation_unless_the_recording_is_too_long_to_be_one() {
        // "Hvala." after a pause is its own utterance, and it used to be typed
        // as nothing at all.
        for phrase in ["Hvala.", "Hvala vam", "Thank you.", "thanks"] {
            assert!(!is_noise(phrase), "{phrase}");
            assert!(!is_noise_for(phrase, 2.1), "{phrase} in a short clip");
            // Nine seconds of audio that came back as two words was not speech.
            assert!(is_noise_for(phrase, 9.0), "{phrase} in a long clip");
        }
        // A real sentence is never noise, however long the clip.
        assert!(!is_noise_for("Hvala vam na brzom odgovoru", 9.0));
    }

    #[test]
    fn a_sound_described_instead_of_transcribed_is_noise_only_when_it_is_everything() {
        for phrase in ["[Muzika]", "(smeh)", "*kašalj*", "[BLANK_AUDIO]", "♪♪"] {
            assert!(is_noise(phrase), "{phrase}");
        }
        // Brackets inside a sentence were dictated.
        assert!(!is_noise("(a) prvo i (b) drugo"));
        assert!(!is_noise("Pozovi f(x) pa vrati rezultat"));
        // And a sentence that only begins like a credit is a sentence.
        assert!(!is_noise("Titlovi kasne dve sekunde u odnosu na sliku, popravi to molim te"));
    }

    #[test]
    fn the_clip_length_is_read_off_the_recorders_own_format() {
        // 16 kHz, mono, 16-bit: 32 000 bytes a second after the header.
        assert_eq!(wav_seconds(&vec![0u8; 44 + 64_000]), 2.0);
        assert_eq!(wav_seconds(&[]), 0.0);
    }

    // ── a language nobody asked for ──────────────────────────────────────────

    #[test]
    fn cyrillic_outside_the_serbian_alphabet_is_another_language() {
        assert!(foreign_cyrillic("Привет, как ты?"));       // ы
        assert!(foreign_cyrillic("Благодаря ви"));          // я
        assert!(foreign_cyrillic("Дякую, це добре"));       // я, ю, і
        assert!(!foreign_cyrillic("Шта радиш, Ђорђе? Љубав и џем."));
        assert!(!foreign_cyrillic("Push the commit to main."));
        assert!(!foreign_cyrillic("Šta radiš 123"));
    }

    // ── the script sample ────────────────────────────────────────────────────

    #[test]
    fn serbian_is_shown_a_latin_sample_and_auto_only_behind_a_serbian_interface() {
        assert!(!script_seed("sr", "en").is_empty());
        assert!(!script_seed("sr-en", "sr").is_empty());
        // Auto is also what an English or a Chinese speaker runs.
        assert_eq!(script_seed("sr-en", "en"), "");
        assert_eq!(script_seed("sr-en", "zh"), "");
        assert_eq!(script_seed("en", "sr"), "");
        assert_eq!(script_seed("zh", "sr"), "");
        // The whole point of the sample: Latin, with every diacritic.
        for seed in [script_seed("sr", "en"), script_seed("sr-en", "sr")] {
            assert!(!seed.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)));
            for letter in ['č', 'ć', 'š', 'ž', 'đ'] {
                assert!(seed.to_lowercase().contains(letter), "{letter} is missing");
            }
        }
    }

    #[test]
    fn the_sample_stands_in_only_until_the_person_has_said_something() {
        let seed = script_seed("sr", "sr");
        let first = build_prompt(&Options { seed, ..Options::default() }).expect("prompt");
        assert_eq!(first, seed);
        // Their own previous sentence replaces it entirely.
        let later = build_prompt(&Options {
            context: "Pošalji mi commit kad završiš.".into(),
            seed,
            ..Options::default()
        })
        .expect("prompt");
        assert_eq!(later, "Pošalji mi commit kad završiš.");
        // The word list still goes first.
        let with_words = build_prompt(&Options {
            vocabulary: "SpaleVoice".into(),
            seed,
            ..Options::default()
        })
        .expect("prompt");
        assert_eq!(with_words, format!("SpaleVoice {seed}"));
    }

    #[test]
    fn the_sample_handed_back_as_a_transcript_is_dropped() {
        let seed = script_seed("sr-en", "sr");
        assert!(is_seed_echo(seed, seed));
        assert!(is_seed_echo("Šećer, žito i džem već čekaju u ćošku.", seed));
        assert!(is_seed_echo("their flight from chicago was two hours late", seed));
        // Fewer than four words in a row could be anybody's sentence.
        assert!(!is_seed_echo("Đorđe i Željka", seed));
        assert!(!is_seed_echo("Juče su stigli Đorđe i Željka iz Čačka, javi im se.", seed));
        assert!(!is_seed_echo("anything at all", ""));
    }

    #[test]
    fn a_cut_context_starts_at_a_whole_word() {
        assert_eq!(from_word_start("zaboravio sam da pošaljem", 14), "da pošaljem");
        // A cut that already lands on a space keeps everything after it.
        assert_eq!(from_word_start("jedan dva tri", 7), "dva tri");
        // Nothing to cut at: kept whole rather than emptied.
        assert_eq!(from_word_start("abcdefghij", 4), "ghij");
        assert_eq!(from_word_start("kratko", 40), "kratko");
    }

    #[test]
    fn ordinary_short_words_are_dictation_and_survive() {
        // Eating these is worse than letting a rare hallucination through.
        for word in ["ok", "so", "the", "bye", "no", "da"] {
            assert!(!is_noise(word), "{word}");
        }
    }

    #[test]
    fn trailing_punctuation_is_stripped_before_the_list_is_consulted() {
        assert!(is_noise("Please subscribe."));
        assert!(is_noise("Thanks for watching!!!"));
        // Surrounding space must not save the phrase either.
        assert!(is_noise("  Thanks for watching.  "));
    }

    #[test]
    fn punctuation_only_output_is_noise_and_letters_are_not() {
        assert!(is_noise("..."));
        assert!(is_noise("…"));
        assert!(is_noise("-- --"));
        assert!(is_noise(""));
        assert!(!is_noise("Đorđe"));
        assert!(!is_noise("42"));
    }

    // ── transliteration ──────────────────────────────────────────────────────

    #[test]
    fn english_is_returned_untouched_because_it_holds_no_cyrillic() {
        let s = "Push the commit to main, then ping me.";
        assert_eq!(cyr_to_lat(s), s);
    }

    #[test]
    fn serbian_cyrillic_becomes_serbian_latin() {
        assert_eq!(cyr_to_lat("Ђорђе"), "Đorđe");
        assert_eq!(cyr_to_lat("Шта радиш"), "Šta radiš");
        assert_eq!(cyr_to_lat("Чачак"), "Čačak");
    }

    #[test]
    fn a_digraph_goes_all_caps_only_when_the_next_letter_is_too() {
        assert_eq!(cyr_to_lat("ЉУДИ"), "LJUDI");
        assert_eq!(cyr_to_lat("Љубав"), "Ljubav");
        assert_eq!(cyr_to_lat("њега"), "njega");
        assert_eq!(cyr_to_lat("Џеп"), "Džep");
        // A digraph at the very end has no next letter, so it stays mixed case.
        assert_eq!(cyr_to_lat("АЉ"), "ALj");
    }

    // ── the language hint ────────────────────────────────────────────────────

    #[test]
    fn only_auto_omits_the_language_hint() {
        assert_eq!(lang_hint("en"), Some("en"));
        assert_eq!(lang_hint("sr"), Some("sr"));
        assert_eq!(lang_hint("zh"), Some("zh"));
        // 'sr-en' is the one mode that may come back in a language nobody named.
        assert_eq!(lang_hint("sr-en"), None);
        assert_eq!(lang_hint("de"), None);
    }

    // ── model slugs ──────────────────────────────────────────────────────────

    #[test]
    fn openrouter_gets_the_vendor_namespace_and_openai_gets_the_bare_name() {
        assert_eq!(resolve_model("gpt-transcribe", true), "openai/gpt-transcribe");
        assert_eq!(resolve_model("gpt-transcribe", false), "gpt-transcribe");
        assert_eq!(resolve_model("openai/gpt-transcribe", false), "gpt-transcribe");
    }

    #[test]
    fn a_non_openai_model_keeps_its_own_vendor_rather_than_an_openai_prefix() {
        // A blanket `openai/` prefix is exactly what the map exists to prevent.
        assert_eq!(resolve_model("chirp-3", true), "google/chirp-3");
        assert_eq!(
            resolve_model("voxtral-mini-transcribe", true),
            "mistralai/voxtral-mini-transcribe"
        );
    }

    #[test]
    fn an_unmapped_model_is_assumed_to_be_openais_and_a_namespaced_one_is_left_alone() {
        assert_eq!(resolve_model("gpt-5-transcribe", true), "openai/gpt-5-transcribe");
        assert_eq!(resolve_model("deepgram/nova-3", true), "deepgram/nova-3");
    }

    #[test]
    fn scribe_is_recognised_with_either_separator_and_nothing_else_is() {
        assert_eq!(eleven_model_id("scribe-v2").as_deref(), Some("scribe_v2"));
        assert_eq!(eleven_model_id("scribe_v1").as_deref(), Some("scribe_v1"));
        assert_eq!(eleven_model_id(" Scribe-V2 ").as_deref(), Some("scribe_v2"));
        assert_eq!(eleven_model_id("gpt-transcribe"), None);
        assert_eq!(eleven_model_id("scribe-v3"), None);
    }

    // ── the biasing prompt ───────────────────────────────────────────────────

    #[test]
    fn the_prompt_is_the_users_own_words_and_nothing_this_module_wrote() {
        // It is a vocabulary sample, not an instruction. Anything added here is
        // read by the model as speech that preceded the audio, and telling it to
        // "transcribe accurately in Serbian" measurably worsens the output.
        let p = build_prompt(&Options {
            vocabulary: "Spale, SpaleVoice, Kruševac".into(),
            ..Options::default()
        })
        .expect("a vocabulary makes a prompt");
        assert_eq!(p, "Spale, SpaleVoice, Kruševac");
    }

    #[test]
    fn an_empty_vocabulary_and_context_produce_no_prompt_at_all() {
        assert_eq!(build_prompt(&Options::default()), None);
        assert_eq!(
            build_prompt(&Options {
                vocabulary: "   ".into(),
                context: "  ".into(),
                ..Options::default()
            }),
            None
        );
    }

    #[test]
    fn a_vocabulary_of_nothing_but_blank_lines_collapses_to_a_bare_comma() {
        // An accident of the newline collapse — the separator is written before
        // there is anything to separate — and it is carried over rather than
        // patched. A comma is not an instruction, so it costs nothing, and
        // "fixing" it here would make the two builds send different prompts for
        // the same settings.
        let p = build_prompt(&Options { vocabulary: "  \n  ".into(), ..Options::default() });
        assert_eq!(p.as_deref(), Some(","));
    }

    #[test]
    fn newline_separated_vocabulary_becomes_one_comma_separated_line() {
        let p = build_prompt(&Options {
            vocabulary: "Spale\nSpaleVoice\n  Kruševac".into(),
            ..Options::default()
        })
        .expect("prompt");
        assert_eq!(p, "Spale, SpaleVoice, Kruševac");
        // Spaces that are not line breaks are left exactly as typed.
        let p = build_prompt(&Options { vocabulary: "one  two".into(), ..Options::default() })
            .expect("prompt");
        assert_eq!(p, "one  two");
    }

    #[test]
    fn the_vocabulary_survives_truncation_and_the_context_is_what_gets_cut() {
        let vocab = "v".repeat(600);
        let ctx = "c".repeat(5_000);
        let p = build_prompt(&Options { vocabulary: vocab.clone(), context: ctx, seed: "" })
            .expect("prompt");
        assert!(p.starts_with(&vocab), "the word list must not be the part that is dropped");
        assert!(p.chars().count() <= MAX_PROMPT_CHARS);
        // 700 - 600 - 1 = 99 characters of room, minus the joining space.
        assert_eq!(p.chars().count(), 600 + 1 + 99);
    }

    #[test]
    fn a_context_that_would_get_fewer_than_forty_characters_is_dropped_whole() {
        // A scrap of the previous sentence is worse than none: it biases toward
        // a fragment. 700 - 665 - 1 = 34, which is not more than 40.
        let vocab = "v".repeat(665);
        let p = build_prompt(&Options {
            vocabulary: vocab.clone(),
            context: "c".repeat(500),
            seed: "",
        })
        .expect("prompt");
        assert_eq!(p, vocab);
    }

    #[test]
    fn a_vocabulary_longer_than_the_cap_leaves_no_room_and_is_trimmed_from_the_front() {
        let vocab = "v".repeat(900);
        let p = build_prompt(&Options { vocabulary: vocab, context: "ctx".into(), seed: "" })
            .expect("prompt");
        assert_eq!(p.chars().count(), MAX_PROMPT_CHARS);
        assert!(!p.contains("ctx"), "no room means no context");
    }

    #[test]
    fn context_alone_is_a_prompt_and_only_its_tail_is_kept() {
        let ctx: String = (0..1_000).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let p =
            build_prompt(&Options { vocabulary: String::new(), context: ctx.clone(), seed: "" })
                .expect("prompt");
        assert_eq!(p.chars().count(), 699); // room = 700 - 0 - 1
        assert!(ctx.ends_with(&p), "the TAIL is what preceded this audio, not the head");
    }

    // ── retries ──────────────────────────────────────────────────────────────

    #[test]
    fn the_backoff_is_four_hundred_then_twelve_hundred_and_then_it_gives_up() {
        assert_eq!(RETRY_DELAYS_MS, [400, 1200]);
        // Three attempts in total: the first plus one per delay.
        assert_eq!(RETRY_DELAYS_MS.len() + 1, 3);
        assert_eq!(REQUEST_TIMEOUT_MS, 60_000);
    }

    #[test]
    fn only_transient_statuses_are_retried() {
        for s in [408, 409, 429, 500, 502, 503, 504] {
            assert!(is_retryable(s), "{s}");
        }
        // Auth and validation will never succeed on a second try, and retrying
        // a 401 only spends two more seconds before saying the same thing.
        for s in [400, 401, 403, 404, 413, 422] {
            assert!(!is_retryable(s), "{s}");
        }
    }

    // ── the refusals that never touch the network ────────────────────────────

    #[test]
    fn a_missing_key_names_the_vendor_whose_key_is_missing() {
        let openai = precheck(false, None, b"wav").expect("refused");
        assert!(openai.error.as_deref().is_some_and(|e| e.contains(".env")));
        let eleven = precheck(true, None, b"wav").expect("refused");
        // Somebody who picked Scribe and pasted an OpenAI key must be told which
        // key is wrong, not that they have no key at all.
        assert!(eleven.error.as_deref().is_some_and(|e| e.contains("ElevenLabs")));
        assert!(eleven.error.as_deref().is_some_and(|e| e.contains("separate vendor")));
    }

    #[test]
    fn an_empty_recording_is_refused_before_a_request_is_built() {
        let out = precheck(false, Some("sk-test"), &[]).expect("refused");
        assert_eq!(out.error.as_deref(), Some("empty audio"));
        assert!(precheck(false, Some("sk-test"), b"RIFF").is_none());
    }

    #[test]
    fn the_env_placeholder_key_is_not_a_key() {
        // `sk-...` is what .env.example ships; sending it can only ever 401,
        // and "rejected the API key" is a much worse thing to read than
        // "open Settings and paste your key".
        assert_eq!(usable_key("sk-...".to_string()), None);
        assert_eq!(usable_key("sk-proj-real".to_string()).as_deref(), Some("sk-proj-real"));
    }

    // ── the endpoint ─────────────────────────────────────────────────────────

    #[test]
    fn an_openrouter_key_forces_the_openrouter_endpoint() {
        // Otherwise a base URL that did not reach us from .env sends an
        // OpenRouter key to api.openai.com, which is a 401 nobody can explain.
        let (base, or) = resolve_endpoint(false, "sk-or-v1-abc", "https://api.openai.com/v1");
        assert_eq!(base, "https://openrouter.ai/api/v1");
        assert!(or);
    }

    #[test]
    fn an_openai_key_is_left_on_whatever_base_url_was_configured() {
        let (base, or) = resolve_endpoint(false, "sk-proj-abc", "https://api.openai.com/v1/");
        assert_eq!(base, "https://api.openai.com/v1", "trailing slashes are stripped");
        assert!(!or);
    }

    #[test]
    fn a_base_url_that_already_names_openrouter_is_respected_in_any_casing() {
        let (base, or) = resolve_endpoint(false, "sk-abc", "https://OpenRouter.AI/api/v1");
        assert_eq!(base, "https://OpenRouter.AI/api/v1");
        assert!(or);
    }

    #[test]
    fn scribe_never_goes_through_openrouter_whatever_the_key_or_base_url_says() {
        // ElevenLabs is its own vendor with its own key; the base URL has no say.
        let (_, or) = resolve_endpoint(true, "sk-or-v1-abc", "https://openrouter.ai/api/v1");
        assert!(!or);
    }

    // ── the request bodies ───────────────────────────────────────────────────

    #[test]
    fn the_openai_field_names_are_the_ones_the_api_reads() {
        let fields = openai_fields("gpt-transcribe", Some("sr"), Some("Spale"));
        let names: Vec<&str> = fields.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["model", "response_format", "temperature", "language", "prompt"]);
        assert_eq!(fields[1].1, "json", "the transcribe models reject verbose_json");
        assert_eq!(fields[2].1, "0", "temperature 0: no creative re-wording");
    }

    #[test]
    fn the_optional_openai_fields_are_absent_rather_than_empty() {
        let fields = openai_fields("gpt-transcribe", None, None);
        let names: Vec<&str> = fields.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["model", "response_format", "temperature"]);
    }

    #[test]
    fn the_multipart_file_part_is_named_file_and_typed_audio_wav() {
        let body = multipart_body(&openai_fields("m", None, None), b"RIFFDATA", "BOUND");
        let text = String::from_utf8_lossy(&body).to_string();
        assert!(text.contains("--BOUND\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nm"));
        assert!(text.contains(
            "Content-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        ));
        assert!(text.contains("RIFFDATA"));
        assert!(text.ends_with("--BOUND--\r\n"), "the closing delimiter carries the trailing --");
    }

    #[test]
    fn a_newline_in_a_field_value_cannot_end_the_part_early() {
        let fields = vec![("prompt", "one\ntwo\r\nthree\rfour".to_string())];
        let body = multipart_body(&fields, b"X", "B");
        let text = String::from_utf8_lossy(&body).to_string();
        assert!(text.contains("one\r\ntwo\r\nthree\r\nfour\r\n--B\r\n"));
    }

    #[test]
    fn every_boundary_is_unique_and_legal() {
        let (a, b) = (boundary(), boundary());
        assert_ne!(a, b, "a fixed boundary is a 400 waiting for the right byte pattern");
        assert!(a.len() <= 70, "RFC 2046 caps a boundary at 70 characters");
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    }

    #[test]
    fn openrouter_sends_json_with_base64_audio_rather_than_a_file_upload() {
        let body = openrouter_body("openai/gpt-transcribe", "QUJD", Some("sr"), None);
        assert_eq!(body["model"], "openai/gpt-transcribe");
        assert_eq!(body["input_audio"]["data"], "QUJD");
        assert_eq!(body["input_audio"]["format"], "wav");
        assert_eq!(body["temperature"], 0);
        assert_eq!(body["response_format"], "json");
        assert_eq!(body["language"], "sr");
        assert!(body.get("provider").is_none(), "no prompt, no passthrough");
    }

    #[test]
    fn the_openrouter_prompt_rides_the_provider_passthrough_for_every_vendor_listed() {
        // Unrecognized provider keys are dropped silently, so naming three is
        // safe — only the vendor that actually serves the request sees it.
        let body = openrouter_body("openai/whisper-1", "QUJD", None, Some("Spale"));
        for vendor in ["openai", "azure", "groq"] {
            assert_eq!(body["provider"]["options"][vendor]["prompt"], "Spale", "{vendor}");
        }
        assert!(body.get("language").is_none(), "auto-detect sends no hint");
    }

    #[test]
    fn elevenlabs_turns_audio_tagging_and_diarization_off() {
        let fields = eleven_fields("scribe_v2", Some("sr"), "");
        let get = |k: &str| -> Option<String> {
            fields.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone())
        };
        assert_eq!(get("model_id").as_deref(), Some("scribe_v2"));
        // Left on, Scribe types "(laughter)" into the user's document.
        assert_eq!(get("tag_audio_events").as_deref(), Some("false"));
        assert_eq!(get("diarize").as_deref(), Some("false"));
        // Their spelling, not OpenAI's.
        assert_eq!(get("language_code").as_deref(), Some("sr"));
        assert_eq!(get("language"), None);
        assert_eq!(get("keyterms"), None, "an empty vocabulary sends no key terms");
    }

    #[test]
    fn elevenlabs_key_terms_are_capped_at_sixty_terms_of_fifty_characters() {
        // Past 100 keyterms ElevenLabs bills a 20-second minimum per request,
        // which on utterance-sized audio costs more than the transcription.
        let vocab: String =
            (0..200).map(|i| format!("term{i}")).collect::<Vec<_>>().join(",");
        assert_eq!(eleven_keyterms(&vocab).len(), 60);
        let long = "x".repeat(51);
        let terms = eleven_keyterms(&format!("Spale,{long},Kruševac"));
        assert_eq!(terms, vec!["Spale".to_string(), "Kruševac".to_string()]);
    }

    #[test]
    fn elevenlabs_takes_the_word_list_raw_rather_than_the_comma_joined_prompt() {
        // Their parameter is a LIST, so the newlines are separators here rather
        // than something to collapse into one line.
        assert_eq!(eleven_keyterms("Spale\nSpaleVoice"), vec!["Spale", "SpaleVoice"]);
    }

    // ── reading the answer ───────────────────────────────────────────────────

    #[test]
    fn a_reported_cost_is_carried_and_an_unreported_one_is_never_invented() {
        let with = read_reply(Some(r#"{"text":"zdravo","usage":{"seconds":2.5,"cost":0.004}}"#));
        assert_eq!(with.text, "zdravo");
        assert_eq!(with.usage, Some(Usage { seconds: Some(2.5), cost: Some(0.004) }));

        // OpenAI direct reports neither. Nothing is estimated from the audio
        // length or a price list — the counters simply get no figure.
        let without = read_reply(Some(r#"{"text":"zdravo"}"#));
        assert_eq!(without.usage, None);
    }

    #[test]
    fn half_a_reported_usage_is_still_the_providers_own_figure() {
        let out = read_reply(Some(r#"{"text":"hi","usage":{"seconds":3}}"#));
        assert_eq!(out.usage, Some(Usage { seconds: Some(3.0), cost: None }));
        let out = read_reply(Some(r#"{"text":"hi","usage":{"cost":0.001}}"#));
        assert_eq!(out.usage, Some(Usage { seconds: None, cost: Some(0.001) }));
        // A usage object with nothing numeric in it is not a report.
        let out = read_reply(Some(r#"{"text":"hi","usage":{"cost":"free"}}"#));
        assert_eq!(out.usage, None);
    }

    #[test]
    fn the_usage_survives_a_segment_that_turned_out_to_be_room_tone() {
        // It was billed either way. Dropping it would make the spend readout
        // understate the month.
        let out = read_reply(Some(r#"{"text":"Thanks for watching!","usage":{"cost":0.002}}"#));
        assert_eq!(out.text, "");
        assert_eq!(out.error, None);
        assert_eq!(out.usage, Some(Usage { seconds: None, cost: Some(0.002) }));
    }

    #[test]
    fn a_transcript_is_transliterated_and_trimmed_on_the_way_out() {
        let out = read_reply(Some(r#"{"text":"  Здраво, Ђорђе  "}"#));
        assert_eq!(out.text, "Zdravo, Đorđe");
    }

    #[test]
    fn a_two_hundred_that_is_not_json_is_an_empty_segment_and_not_an_error() {
        // The request succeeded, so there is nothing for the user to fix; an
        // error on the bubble here would be a lie about a silent utterance.
        for body in [Some("<html>maintenance</html>"), Some(""), None] {
            let out = read_reply(body);
            assert_eq!(out.text, "");
            assert_eq!(out.error, None);
            assert_eq!(out.usage, None);
        }
    }

    // ── error detail ─────────────────────────────────────────────────────────

    #[test]
    fn the_providers_own_message_is_what_gets_reported() {
        let r = Reply {
            status: 400,
            reason: "Bad Request",
            body: Some(r#"{"error":{"message":"Unrecognized model"}}"#.into()),
        };
        assert_eq!(safe_err(&r), "Unrecognized model");
    }

    #[test]
    fn a_json_error_without_a_message_falls_back_to_the_body_clipped_to_two_hundred() {
        let r = Reply { status: 500, reason: "Internal Server Error", body: Some(
            format!(r#"{{"detail":"{}"}}"#, "x".repeat(400)),
        ) };
        let d = safe_err(&r);
        assert_eq!(d.chars().count(), 200);
        assert!(d.starts_with(r#"{"detail":"xxx"#));
    }

    #[test]
    fn a_body_that_is_not_json_is_reported_as_the_status_text() {
        // Reproduces the shipped behaviour exactly: `res.json()` consumed the
        // stream, so the `res.text()` fallback throws and the status text is
        // what the user sees.
        let r =
            Reply { status: 502, reason: "Bad Gateway", body: Some("<html>nginx</html>".into()) };
        assert_eq!(safe_err(&r), "Bad Gateway");
        let r = Reply { status: 503, reason: "Service Unavailable", body: None };
        assert_eq!(safe_err(&r), "Service Unavailable");
    }

    #[test]
    fn a_rejected_key_is_reported_without_the_key_being_in_the_sentence() {
        // The message is built from the provider name, the status and the
        // provider's own body — the key this process holds is not a parameter of
        // any of them, so it cannot leak into something the renderer displays.
        let detail = safe_err(&Reply {
            status: 401,
            reason: "Unauthorized",
            body: Some(r#"{"error":{"message":"Incorrect API key provided"}}"#.into()),
        });
        let message =
            format!("OpenRouter rejected the API key (401: {detail}) — paste a fresh key in Settings.");
        assert!(message.contains("OpenRouter"));
        assert!(message.contains("paste a fresh key in Settings"));
        assert!(!message.contains("sk-"));
    }

    // ── the base64 the renderer sends ────────────────────────────────────────

    #[test]
    fn base64_decoding_is_as_forgiving_as_the_node_buffer_it_replaces() {
        assert_eq!(decode_wav_base64("QUJD").as_deref(), Ok(&b"ABC"[..]));
        // Padding, whitespace and newlines are all ignored, exactly as
        // Buffer.from(s, 'base64') ignores them.
        assert_eq!(decode_wav_base64("QUJ\nD==").as_deref(), Ok(&b"ABC"[..]));
        // The URL-safe spelling decodes too.
        assert_eq!(decode_wav_base64("-_8=").as_deref(), Ok(&[0xfb, 0xff][..]));
        // A single leftover character carries no whole byte and is discarded
        // rather than failing the whole utterance.
        assert_eq!(decode_wav_base64("QUJDQ").as_deref(), Ok(&b"ABC"[..]));
        assert_eq!(decode_wav_base64(""), Ok(Vec::new()));
    }

    #[test]
    fn the_bytes_survive_the_round_trip_openrouter_needs() {
        let wav: Vec<u8> = (0..=255u8).collect();
        assert_eq!(decode_wav_base64(&encode_wav_base64(&wav)), Ok(wav));
    }

    // ── config ───────────────────────────────────────────────────────────────

    #[test]
    fn env_parsing_ignores_comments_and_blanks_and_strips_one_layer_of_quotes() {
        let vars = parse_env(
            "# a comment\n\nOPENAI_API_KEY=\"sk-live\"\nOPENAI_BASE_URL='https://x/v1'\n\
             SPALEVOICE_MODEL=whisper-1\n=novalue\nBAD\n",
        );
        assert_eq!(vars.len(), 3);
        assert_eq!(vars[0], ("OPENAI_API_KEY".to_string(), "sk-live".to_string()));
        assert_eq!(vars[1], ("OPENAI_BASE_URL".to_string(), "https://x/v1".to_string()));
        assert_eq!(vars[2], ("SPALEVOICE_MODEL".to_string(), "whisper-1".to_string()));
    }

    #[test]
    fn a_value_containing_an_equals_sign_keeps_everything_after_the_first_one() {
        let vars = parse_env("OPENAI_BASE_URL=https://x/v1?a=b\n");
        assert_eq!(vars[0].1, "https://x/v1?a=b");
    }

    #[test]
    fn an_install_still_on_a_superseded_default_is_carried_to_the_current_one() {
        // It never chose that model, it inherited it.
        let v = serde_json::json!({ "model": "gpt-4o-transcribe" });
        assert_eq!(model_from_settings(Some(&v)), DEFAULT_MODEL);
        let v = serde_json::json!({ "model": "openai/gpt-4o-transcribe" });
        assert_eq!(model_from_settings(Some(&v)), DEFAULT_MODEL);
    }

    #[test]
    fn an_explicit_pick_is_never_moved_by_the_generation_bump() {
        let v = serde_json::json!({ "model": "scribe-v2" });
        assert_eq!(model_from_settings(Some(&v)), "scribe-v2");
        // And an install that has already been bumped keeps whatever it holds,
        // superseded or not — the decision was recorded once.
        let v = serde_json::json!({ "model": "gpt-4o-transcribe", "modelGeneration": 2 });
        assert_eq!(model_from_settings(Some(&v)), "gpt-4o-transcribe");
    }

    #[test]
    fn a_fresh_profile_with_no_settings_file_still_names_a_model() {
        assert_eq!(model_from_settings(None), DEFAULT_MODEL);
        assert_eq!(model_from_settings(Some(&serde_json::json!({}))), DEFAULT_MODEL);
    }

    // ── the shape the renderer reads ─────────────────────────────────────────

    #[test]
    fn the_outcome_serialises_to_the_transcribe_result_the_renderer_expects() {
        let ok = TranscribeOutcome {
            text: "zdravo".into(),
            error: None,
            usage: Some(Usage { seconds: Some(2.0), cost: None }),
        };
        assert_eq!(
            serde_json::to_value(&ok).expect("serialises"),
            serde_json::json!({ "text": "zdravo", "usage": { "seconds": 2.0 } })
        );
        // Absent fields stay absent rather than becoming null: the renderer
        // tests `if (r.error)`, and a null would read the same but a zero cost
        // would not.
        let failed = TranscribeOutcome::failed("empty audio");
        assert_eq!(
            serde_json::to_value(&failed).expect("serialises"),
            serde_json::json!({ "text": "", "error": "empty audio" })
        );
    }
}
