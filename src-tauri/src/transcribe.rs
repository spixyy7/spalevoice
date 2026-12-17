//! Transcription — the ONE place the API key is read and used.
//!
//! This is `src/main/transcribe-openai.ts`, in Rust. The renderer hands the host
//! a base64-encoded 16-bit PCM WAV (one VAD-delimited utterance); the bridge
//! decodes it and this module POSTs the bytes to `{baseUrl}/audio/transcriptions`
//! and returns the text. The key never leaves this process, it is never logged,
//! and it is never interpolated into anything that goes back across the bridge.
//!
//! Three destinations are supported, and the selected MODEL picks between them:
//!   • OpenAI (default)  — multipart form-data upload of the WAV file, to
//!     api.openai.com or to whatever OPENAI_BASE_URL in .env names.
//!   • Your own server   — the same upload, to the address typed in Settings →
//!     Models (model `own-server`). Anything that implements OpenAI's
//!     `POST /v1/audio/transcriptions` will do; its key is optional.
//!   • ElevenLabs Scribe — its own vendor, its own key.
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
//! upward: a reply may carry `usage: {seconds, cost}`, and when it carries
//! neither the usage counters get nothing rather than a guess.
//!
//! The multipart body is assembled by hand rather than through a form-encoding
//! crate: three field names and one file part is less code than a dependency,
//! and the field names are the whole contract — get one wrong and the answer is
//! a 400 whose body nobody can read.

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use serde_json::Value;

// ─── What a call comes back as ───────────────────────────────────────────────

/// What the provider says this call cost, when it reports it. Both fields are
/// `None` rather than zero when the provider stayed silent — zero would read as
/// "this was free", which is a claim nobody made.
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

/// The ISO code the model is told, or `None` to let it detect. Only a language
/// in the catalogue is ever sent: the caller has already held it to what the
/// selected model hears (`langs::effective`), and anything else is detection.
fn lang_hint(lang: &str) -> Option<&str> {
    (lang != crate::langs::AUTO && crate::langs::is_known(lang)).then_some(lang)
}

// ─── Model names ─────────────────────────────────────────────────────────────

/// The name OpenAI is asked for. Settings stores the bare name; an older build
/// wrote some with a vendor prefix (`openai/gpt-transcribe`), and OpenAI only
/// understands its own bare names.
fn bare_model(name: &str) -> String {
    let m = name.trim();
    m.strip_prefix("openai/").unwrap_or(m).to_string()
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
/// How long the person's own server is given to accept the connection. A
/// machine on the same network answers in milliseconds; one that has not
/// answered in ten seconds is not going to.
const SERVER_CONNECT_TIMEOUT_MS: u64 = 10_000;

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
    let settings = settings_json();
    let selected = model_from_settings(settings.as_ref());
    if selected.starts_with("local-") { return ApiStatus::Unknown; }
    if crate::config::is_server_model(&selected) {
        let Some(server) = own_server(settings.as_ref()) else { return ApiStatus::Unknown; };
        let scope = server_scope(&server, server_key().as_deref());
        return observed_status(&lock(api_observations()), &scope);
    }
    let eleven = eleven_model_id(&selected);
    let Some(key) = (if eleven.is_some() { eleven_key() } else { api_key() }) else {
        return ApiStatus::Unknown;
    };
    let base = openai_base(&configured_base_url());
    let model = eleven.clone().unwrap_or_else(|| bare_model(&selected));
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
        _ => return format!("{provider} {}: {}", reply.status, redact(&safe_err(reply), &[key])),
    };
    format!("{provider}: {advice}")
}

/// `text` with every one of `secrets` taken out of it.
///
/// AN EMPTY SECRET IS SKIPPED, AND IT HAS TO BE. `str::replace("", x)` does not
/// leave the text alone: it puts `x` between every two characters, so a server
/// with no key would have had each of its error messages turned into
/// "[redacted]N[redacted]o[redacted]t…".
fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret, "[redacted]");
        }
    }
    out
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
/// Two models an earlier version listed that OpenAI has never offered — see
/// `RETIRED_MODELS` in config.rs, which this repeats for the same reason the
/// three constants above are repeated.
const RETIRED_MODELS: [&str; 2] = ["chirp-3", "whisper-large-v3"];
/// What the person's own server is asked for when they named no model. The
/// name every server of this kind accepts, because it is the one OpenAI's own
/// examples use.
const SERVER_DEFAULT_MODEL: &str = "whisper-1";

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

/// ElevenLabs is its own vendor with its own key. Kept in the same .env store
/// so there is still exactly one place a secret lives, and still never crossing
/// the bridge.
fn eleven_key() -> Option<String> {
    env_value("ELEVENLABS_API_KEY")
}

/// The key for the person's own server, when it asks for one. `None` is an
/// ordinary state here, not a missing key: the request simply goes out without
/// an `Authorization` header.
fn server_key() -> Option<String> {
    env_value("SPALEVOICE_SERVER_KEY")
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
    let model = if (generation < MODEL_GENERATION
        && (stored.is_empty() || SUPERSEDED_DEFAULTS.contains(&stored.as_str())))
        // Nothing answers to these names any more. The settings loader moves
        // such an install to the default and writes that down; this is the same
        // answer for a file it has not rewritten yet.
        || RETIRED_MODELS.contains(&stored.trim())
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

/// The base URL an OpenAI model's request goes under: `OPENAI_BASE_URL` from
/// .env as it was written, less any trailing slash. The key has no say in it —
/// whatever the key looks like, it is sent to this address and nowhere else.
fn openai_base(raw_base: &str) -> String {
    raw_base.trim_end_matches('/').to_string()
}

// ─── The person's own server ─────────────────────────────────────────────────

/// Where the person's own server is and what it is asked for, as Settings
/// holds them.
struct OwnServer {
    /// The request goes to `<base>/audio/transcriptions`.
    base: String,
    model: String,
}

/// `None` while there is no address — which is the one thing a server of one's
/// own cannot do without.
fn own_server(settings: Option<&Value>) -> Option<OwnServer> {
    let text = |key: &str| {
        settings.and_then(|s| s.get(key)).and_then(Value::as_str).unwrap_or("").trim().to_string()
    };
    let base = crate::config::server_base(&text("serverUrl"));
    if base.is_empty() {
        return None;
    }
    let model = text("serverModel");
    Some(OwnServer {
        base,
        model: if model.is_empty() { SERVER_DEFAULT_MODEL.to_string() } else { model },
    })
}

/// The status scope of the person's own server. The word in front of the
/// address keeps it apart from every OpenAI scope even when the two are
/// pointed at the same address with the same key and the same model name, so
/// what OpenAI said about its key is never shown as the server's state, nor the
/// other way round.
fn server_scope(server: &OwnServer, key: Option<&str>) -> String {
    api_scope(key.unwrap_or(""), &format!("server {}", server.base), &server.model)
}

/// A reply that is not a success: the status, and what the server said about
/// it. No advice is attached — the advice written for the vendors is about
/// billing and key pages, and a server of one's own has neither.
fn server_error_message(reply: &Reply, secrets: &[&str]) -> String {
    format!("Your server answered {}: {}", reply.status, redact(&server_detail(reply), secrets))
}

/// What the server said. `error.message` is OpenAI's shape; `detail` and
/// `message` are what the servers that imitate it tend to send instead.
fn server_detail(reply: &Reply) -> String {
    let body: Option<Value> = reply.body.as_deref().and_then(|b| serde_json::from_str(b).ok());
    let said = body.as_ref().and_then(|v| {
        v.get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
            .or_else(|| v.get("detail").and_then(Value::as_str))
            .or_else(|| v.get("message").and_then(Value::as_str))
    });
    match said {
        Some(text) if !text.trim().is_empty() => clip(text.trim(), 200),
        _ => safe_err(reply),
    }
}

/// No reply at all: the server is off, the address is wrong, or the network
/// between here and there is not there. The host is named, because "it did not
/// answer" is only useful next to WHAT did not answer.
fn server_unreachable_message(e: &ureq::Error, host: &str, secrets: &[&str]) -> String {
    use std::io::ErrorKind;
    let why = match e {
        ureq::Error::Timeout(_) => "timed out".to_string(),
        ureq::Error::HostNotFound => "host not found".to_string(),
        ureq::Error::BadUri(_) => "the address is not valid".to_string(),
        ureq::Error::Io(io) => match io.kind() {
            ErrorKind::ConnectionRefused => "connection refused".to_string(),
            ErrorKind::TimedOut => "timed out".to_string(),
            ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof => {
                "connection closed".to_string()
            }
            _ => io.to_string(),
        },
        other => other.to_string(),
    };
    format!("Your server at {host} did not answer: {}.", redact(&why, secrets))
}

// ─── The call ────────────────────────────────────────────────────────────────


/// Read-only account metadata. This fixed GET endpoint never runs a model or
/// uploads audio. Do not fall back to a completion/transcription to test a key.
fn key_check_url(base: &str) -> Option<&'static str> {
    match base.trim_end_matches('/') {
        "https://api.openai.com/v1" => Some("https://api.openai.com/v1/models"),
        _ => None, // Unknown compatible services have no verified free probe.
    }
}

fn key_check_status(reply: &Reply) -> ApiStatus {
    if !(200..300).contains(&reply.status) {
        // Restricted keys can lack metadata permissions and still transcribe.
        return match reply.status {
            401 | 402 | 429 | 500..=599 => status_from_reply(reply),
            _ => ApiStatus::CheckUnavailable,
        };
    }
    let body: Value = reply.body.as_deref().and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    if !body.get("data").is_some_and(Value::is_array) {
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
    // Only OpenAI has a free, read-only way to ask about a key. The person's
    // own server is never probed in the background: besides dictation, the
    // only thing it is ever sent is the check the person asks for
    // (`check_server`).
    if selected.starts_with("local-")
        || eleven_model_id(&selected).is_some()
        || crate::config::is_server_model(&selected)
    {
        return;
    }
    let Some(key) = api_key() else { return; };
    let base = openai_base(&configured_base_url());
    let Some(url) = key_check_url(&base) else { return; };
    let model = bare_model(&selected);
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
            Ok(response) => key_check_status(&reply_of(response)),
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
    // The destination is chosen by the model — ElevenLabs for Scribe, the
    // person's own server for `own-server`, OpenAI for everything else — and
    // each has its own key, so it has to be resolved before a key is even read.
    //
    // A `local-` model never reaches here at all: it is answered on the machine,
    // and the dictation handler branches away before this function is called.
    let settings = settings_json();
    let selected_model = model_from_settings(settings.as_ref());
    let hint = lang_hint(lang);
    let prompt = build_prompt(opts);
    // Russian stays Russian. Everything else that comes back in Cyrillic is
    // Serbian the model wrote in the alphabet nobody here types in.
    let keep_cyrillic = crate::langs::keeps_cyrillic(lang);

    if crate::config::is_server_model(&selected_model) {
        return transcribe_on_server(
            own_server(settings.as_ref()),
            server_key(),
            wav,
            // These servers run Whisper, which spells Javanese its own way.
            hint.map(crate::langs::whisper_code),
            prompt.as_deref(),
            keep_cyrillic,
        );
    }

    let eleven = eleven_model_id(&selected_model);
    let key = if eleven.is_some() { eleven_key() } else { api_key() };

    if let Some(refusal) = precheck(eleven.is_some(), key.as_deref(), wav) {
        return refusal;
    }
    let key = key.unwrap_or_default();

    let base_url = openai_base(&configured_base_url());
    let model = match &eleven {
        Some(id) => id.clone(),
        None => bare_model(&selected_model),
    };
    let provider_name = if eleven.is_some() { "ElevenLabs" } else { "OpenAI" };
    // The endpoint, the model and whether a prompt rode along — and nothing
    // else. The key is not a parameter of this line and must never become one.
    crate::logline(&format!(
        "[transcribe] provider={provider_name} base={} model={model}{}",
        if eleven.is_some() { ELEVEN_URL } else { base_url.as_str() },
        if prompt.is_some() { " +prompt" } else { "" }
    ));

    let url = format!("{base_url}/audio/transcriptions");
    let scope = api_scope(&key, if eleven.is_some() { ELEVEN_URL } else { &base_url }, &model);
    send_with_retries(
        &scope,
        || match &eleven {
            Some(id) => post_elevenlabs(&key, id, wav, hint, &opts.vocabulary),
            None => post_openai(&url, Some(&key), &model, wav, hint, prompt.as_deref(), None),
        },
        |reply| api_error_message(reply, provider_name, &key),
        |e| match e {
            // Our own timeout, or a network-level failure.
            ureq::Error::Timeout(_) => "transcription timed out".to_string(),
            other => {
                let m = other.to_string();
                if m.is_empty() { "transcription failed".to_string() } else { m }
            }
        },
        |_| true,
        keep_cyrillic,
    )
}

/// One utterance to the person's own server.
///
/// The request is OpenAI's, field for field, because that is the API these
/// servers implement. What differs is everything around it: the address comes
/// from Settings rather than from .env, the key is optional, the status is kept
/// apart from OpenAI's, and a failure is described as what it is — a server
/// that said no, or a server that said nothing.
fn transcribe_on_server(
    server: Option<OwnServer>,
    key: Option<String>,
    wav: &[u8],
    hint: Option<&str>,
    prompt: Option<&str>,
    keep_cyrillic: bool,
) -> TranscribeOutcome {
    let Some(server) = server else {
        return TranscribeOutcome::failed(
            "Your server has no address yet — enter it in Settings → Models.",
        );
    };
    if wav.is_empty() {
        return TranscribeOutcome::failed("empty audio");
    }
    let key = key.filter(|k| !k.is_empty());
    let shown = crate::config::without_userinfo(&server.base);
    let host = crate::config::server_host(&server.base);
    // Whatever was typed in front of an `@` in the address is a credential as
    // much as the key is, and neither may come back out in a message.
    let userinfo = crate::config::userinfo(&server.base);
    let password = userinfo.split_once(':').map_or("", |(_, p)| p);
    let secrets = [key.as_deref().unwrap_or(""), userinfo, password];

    // The address WITHOUT its credentials, the model, and whether a key and a
    // prompt rode along. Never the key, and never the `user:password@`.
    crate::logline(&format!(
        "[transcribe] provider=server base={shown} model={}{}{}",
        server.model,
        if key.is_some() { " +key" } else { "" },
        if prompt.is_some() { " +prompt" } else { "" }
    ));

    let url = format!("{}/audio/transcriptions", server.base);
    let scope = server_scope(&server, key.as_deref());
    let connect = Some(Duration::from_millis(SERVER_CONNECT_TIMEOUT_MS));
    let post = {
        let (key, model, wav) = (key.clone(), server.model.clone(), wav.to_vec());
        let (hint, prompt) = (hint.map(str::to_string), prompt.map(str::to_string));
        Arc::new(move || post_openai(&url, key.as_deref(), &model, &wav, hint.as_deref(), prompt.as_deref(), connect))
    };
    let patience = PATIENCE + Duration::from_secs_f64(wav_seconds(wav));
    send_with_retries(
        &scope,
        || first_reply(post.clone(), patience),
        |reply| server_error_message(reply, &secrets),
        |e| server_unreachable_message(e, &host, &secrets),
        server_worth_retrying,
        keep_cyrillic,
    )
}

/// How long a server of one's own may be silent, besides the length of what it
/// was sent, before it is asked again.
const PATIENCE: Duration = Duration::from_secs(4);

/// The first reply to the same request, sent again while none comes, three
/// times at most. A connection can die without either end hearing of it, and
/// what was said then waited the whole minute behind it, with everything that
/// was said after it. A server that is only slow answers the first request.
fn first_reply<T: Send + 'static>(
    send: Arc<impl Fn() -> Result<T, ureq::Error> + Send + Sync + 'static>,
    patience: Duration,
) -> Result<T, ureq::Error> {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut waiting = 0;
    for again in [false, true, true] {
        if again {
            crate::logline("[transcribe] no answer yet — asking once more");
        }
        let (send, tx) = (send.clone(), tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(send());
        });
        waiting += 1;
        match rx.recv_timeout(patience) {
            Ok(Err(_)) if waiting > 1 => waiting -= 1,
            Ok(reply) => return reply,
            Err(_) => {}
        }
    }
    loop {
        // Each of them ends by itself at the latest after the minute.
        let reply = rx.recv().unwrap_or(Err(ureq::Error::Timeout(ureq::Timeout::Global)));
        waiting -= 1;
        if reply.is_ok() || waiting == 0 {
            return reply;
        }
    }
}

/// Whether asking the person's own server again could get a different answer.
///
/// A vendor's failure is usually the network between here and there, and a
/// second try a moment later often gets through. One's own server fails for
/// plainer reasons: nothing is listening at that address, or the machine is
/// off, or it is still busy with the request it was just sent. None of those
/// is different a second later. A request that gets no answer at all is sent
/// again by [`first_reply`].
fn server_worth_retrying(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::BadUri(_) => false,
        ureq::Error::Io(io) => io.kind() != std::io::ErrorKind::ConnectionRefused,
        _ => true,
    }
}

// ─── Checking the person's own server ────────────────────────────────────────
//
// A server of one's own is sent a model name and is free to do anything with
// it. Some answer a name they do not know with the model they started with, so
// a misspelt name, or the name of a model the server never had, still comes
// back as a transcript. Dictation cannot see that: its short `json` reply is
// the text and nothing else.
//
// The check asks what dictation never does. It sends one second of silence
// asking for the long reply (`verbose_json`), in which servers of this kind
// name the model that ran, and when the reply does not name one it reads the
// server's list of models, if the server keeps one. It runs only when the
// person asks for it (the Check button, saving a server, putting one in use).
// What it finds is shown, not recorded: "Last dictation succeeded" stays a
// statement about dictation.

/// What a check found. Serialises to `ServerCheck` in `src/shared/types.ts`.
/// It holds no key, no `user:password@` and no transcript.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCheck {
    pub verdict: CheckVerdict,
    /// The model name the server was sent.
    pub asked: String,
    /// The model the server says ran, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered: Option<String>,
    /// The server's own list of models, when it keeps one at `/models` and
    /// the reply did not already name the model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listed: Option<Vec<String>>,
    /// How long the test clip took, there and back.
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    /// The model that ran is the one asked for.
    Match,
    /// Another model ran: the server has none by the name it was sent, or
    /// knows that one by another name.
    Other,
    /// The reply did not name the model, and the name is on the server's list.
    Listed,
    /// The reply did not name the model, and the name is not on the list.
    Unlisted,
    /// The server answered and said nothing about its models.
    Silent,
    /// No transcript: the server refused, or did not answer.
    Failed,
}

impl ServerCheck {
    fn failed(asked: &str, ms: u64, error: impl Into<String>) -> Self {
        ServerCheck {
            verdict: CheckVerdict::Failed,
            asked: asked.to_string(),
            answered: None,
            listed: None,
            ms,
            error: Some(error.into()),
        }
    }
}

/// A model name as it is compared: the part after any `org/`, without case,
/// `_` read as `-`. "nvidia/parakeet-tdt-0.6b-v2" and "Parakeet_TDT-0.6b-v2"
/// are one model; "whisper-large-v3" and "whisper-large-v3-turbo" are two,
/// and so are "parakeet" and "parakeet-tdt-0.6b-v2": a name that only starts
/// the same way is a guess, and the check is there to stop guessing.
fn model_key(name: &str) -> String {
    let n = name.trim();
    n.rsplit('/').next().unwrap_or(n).trim().to_lowercase().replace('_', "-")
}

fn same_model(a: &str, b: &str) -> bool {
    let (a, b) = (model_key(a), model_key(b));
    !a.is_empty() && a == b
}

/// A name that asks the server to use whichever model it is set to, rather
/// than naming one: a server with its own switch is sent `default`, and then
/// any model that answers is the one that was asked for.
fn servers_choice(name: &str) -> bool {
    matches!(model_key(name).as_str(), "default" | "auto")
}

fn check_verdict(asked: &str, answered: Option<&str>, listed: Option<&[String]>) -> CheckVerdict {
    match (answered, listed) {
        (Some(a), _) if same_model(asked, a) || servers_choice(asked) => CheckVerdict::Match,
        (Some(_), _) => CheckVerdict::Other,
        (None, Some(list)) if list.iter().any(|m| same_model(asked, m)) => CheckVerdict::Listed,
        (None, Some(_)) => CheckVerdict::Unlisted,
        (None, None) => CheckVerdict::Silent,
    }
}

/// `ms` of silence in the recorder's own format: 16 kHz, 16-bit, mono. Silence,
/// because what is being asked is which model answers, not what it hears; a
/// server may give back an empty transcript or a stock phrase, and either is
/// an answer.
fn silent_wav(ms: u32) -> Vec<u8> {
    wav_of(&vec![0; (16 * ms * 2) as usize])
}

/// What was recorded, with something said in front of it. A model hears a lone
/// word better when it knows what it is an answer to.
pub fn said_after(clip: &[u8], wav: &[u8]) -> Vec<u8> {
    let mut samples = clip.get(44..).unwrap_or_default().to_vec();
    samples.resize(samples.len() + 9_600, 0); // 0.3 s
    samples.extend_from_slice(wav.get(44..).unwrap_or_default());
    wav_of(&samples)
}

/// A WAV file around samples in the recorder's format.
fn wav_of(samples: &[u8]) -> Vec<u8> {
    const RATE: u32 = 16_000;
    let data_len = samples.len() as u32;
    let mut w = Vec::with_capacity(44 + samples.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes()); // the size of this chunk
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // one channel
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes()); // bytes a second
    w.extend_from_slice(&2u16.to_le_bytes()); // bytes a frame
    w.extend_from_slice(&16u16.to_le_bytes()); // bits a sample
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    w.extend_from_slice(samples);
    w
}

/// Whether a 2xx body is a transcript at all: JSON with a `text` string.
fn is_transcript(body: Option<&str>) -> bool {
    body.and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|v| v.get("text").and_then(Value::as_str).is_some())
}

/// The model a transcription reply names, when it names one.
fn reply_model(body: Option<&str>) -> Option<String> {
    let v: Value = serde_json::from_str(body?).ok()?;
    let m = v.get("model")?.as_str()?.trim();
    (!m.is_empty()).then(|| m.to_string())
}

/// One model a server lists. `label` and `default` are not OpenAI's: a server
/// that sends them (chen-stt does) gets its own names shown and its default
/// marked; any other server is shown its ids.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ServerModel {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// The models in an OpenAI-shaped `GET /models` reply, `{ data: [{ id }] }`.
/// Anything else, an empty list included, is a server that keeps no list.
fn model_entries(body: Option<&str>) -> Option<Vec<ServerModel>> {
    let v: Value = serde_json::from_str(body?).ok()?;
    let models: Vec<ServerModel> = v
        .get("data")?
        .as_array()?
        .iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?.trim();
            (!id.is_empty()).then(|| ServerModel {
                id: id.to_string(),
                label: m.get("label").and_then(Value::as_str).map(str::trim)
                    .filter(|l| !l.is_empty()).map(str::to_string),
                default: m.get("default").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    (!models.is_empty()).then_some(models)
}

fn listed_models(body: Option<&str>) -> Option<Vec<String>> {
    model_entries(body).map(|m| m.into_iter().map(|x| x.id).collect())
}

/// The saved server `id` names, with its own key; the server in use, with
/// the key in use, when `id` is empty or is that server's. `None` when there
/// is no such server or it has no address.
///
/// `slot_key` reads a saved server's own key by id. It is passed in so the
/// choice can be tested without a `.env`.
fn server_to_check(
    settings: Option<&Value>,
    id: &str,
    active_key: Option<String>,
    slot_key: impl Fn(&str) -> Option<String>,
) -> Option<(OwnServer, Option<String>)> {
    let text = |v: Option<&Value>, key: &str| {
        v.and_then(|s| s.get(key)).and_then(Value::as_str).unwrap_or("").trim().to_string()
    };
    let active = text(settings, "serverId");
    if id.is_empty() || id == active {
        return own_server(settings).map(|s| (s, active_key));
    }
    let entry = settings
        .and_then(|s| s.get("servers"))
        .and_then(Value::as_array)?
        .iter()
        .find(|x| x.get("id").and_then(Value::as_str) == Some(id))?;
    let base = crate::config::server_base(&text(Some(entry), "url"));
    if base.is_empty() {
        return None;
    }
    let model = text(Some(entry), "model");
    let model = if model.is_empty() { SERVER_DEFAULT_MODEL.to_string() } else { model };
    Some((OwnServer { base, model }, slot_key(id)))
}

/// A saved server's own key, as `config.rs` keeps it next to the key in use.
fn server_slot_key(id: &str) -> Option<String> {
    crate::config::valid_server_id(id)
        .then(|| env_value(&format!("SPALEVOICE_SERVER_KEY_{}", id.to_ascii_uppercase())))
        .flatten()
}

/// The server's list of models, when it keeps one. Its own short timeouts: a
/// server that has no list should not hold the answer up.
fn fetch_models(base: &str, key: Option<&str>) -> Option<Vec<ServerModel>> {
    let mut request = agent().get(format!("{base}/models"));
    if let Some(auth) = bearer(key) {
        request = request.header("Authorization", auth.as_str());
    }
    let request = request
        .config()
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_global(Some(Duration::from_secs(8)))
        .build();
    let reply = reply_of(request.call().ok()?);
    if !(200..300).contains(&reply.status) {
        return None;
    }
    model_entries(reply.body.as_deref())
}

/// What a saved server (the one in use when `id` is empty) lists at
/// `/models`, for the settings page to choose from: `{ models: [...] }`, or
/// `{ models: null }` for a server that keeps no list or did not answer. A
/// read, nothing more: no audio goes out.
pub fn server_models(id: &str) -> Value {
    let settings = settings_json();
    let models = server_to_check(settings.as_ref(), id, server_key(), server_slot_key)
        .and_then(|(server, key)| fetch_models(&server.base, key.as_deref().filter(|k| !k.trim().is_empty())));
    serde_json::json!({ "models": models })
}

/// Check the saved server `id` (the one in use when `id` is empty): does it
/// answer, and which model does it answer with.
pub fn check_server(id: &str) -> ServerCheck {
    let settings = settings_json();
    let Some((server, key)) = server_to_check(settings.as_ref(), id, server_key(), server_slot_key)
    else {
        return ServerCheck::failed(
            "",
            0,
            "Your server has no address yet — enter it in Settings → Models.",
        );
    };
    let key = key.filter(|k| !k.trim().is_empty());
    let shown = crate::config::without_userinfo(&server.base);
    let host = crate::config::server_host(&server.base);
    let userinfo = crate::config::userinfo(&server.base);
    let password = userinfo.split_once(':').map_or("", |(_, p)| p);
    let secrets = [key.as_deref().unwrap_or(""), userinfo, password];

    let url = format!("{}/audio/transcriptions", server.base);
    let wav = silent_wav(1000);
    let connect = Some(Duration::from_millis(SERVER_CONNECT_TIMEOUT_MS));
    let fields = |format: &str| {
        let mut f = openai_fields(&server.model, None, None);
        for (name, value) in f.iter_mut() {
            if *name == "response_format" {
                *value = format.to_string();
            }
        }
        f
    };
    let started = std::time::Instant::now();
    let mut sent = post_form(&url, key.as_deref(), &fields("verbose_json"), &wav, connect);
    // A server that only knows the short reply refuses the long one. Asked
    // again for the short one it can still show that it answers, even if it
    // cannot say with what.
    if matches!(&sent, Ok(r) if matches!(r.status, 400 | 415 | 422)) {
        sent = post_form(&url, key.as_deref(), &fields("json"), &wav, connect);
    }
    let ms = started.elapsed().as_millis() as u64;

    let outcome = match sent {
        Err(e) => ServerCheck::failed(&server.model, ms, server_unreachable_message(&e, &host, &secrets)),
        Ok(r) if !(200..300).contains(&r.status) => {
            ServerCheck::failed(&server.model, ms, server_error_message(&r, &secrets))
        }
        Ok(r) if !is_transcript(r.body.as_deref()) => ServerCheck::failed(
            &server.model,
            ms,
            "Your server answered, but not with a transcript.",
        ),
        Ok(r) => {
            let answered = reply_model(r.body.as_deref());
            let listed = if answered.is_none() {
                fetch_models(&server.base, key.as_deref()).map(|m| m.into_iter().map(|x| x.id).collect::<Vec<_>>())
            } else {
                None
            };
            ServerCheck {
                verdict: check_verdict(&server.model, answered.as_deref(), listed.as_deref()),
                asked: server.model.clone(),
                answered,
                listed,
                ms,
                error: None,
            }
        }
    };
    // The address without its credentials, the names and the verdict. Never
    // the key, and never what the server said in a refusal.
    crate::logline(&format!(
        "[server-check] base={shown} model={}{}: {:?}{} in {} ms",
        server.model,
        if key.is_some() { " +key" } else { "" },
        outcome.verdict,
        outcome.answered.as_deref().map(|a| format!(" ({a})")).unwrap_or_default(),
        outcome.ms
    ));
    outcome
}

/// Send, try again where trying again can help, and write down what came back.
///
/// `refused` words a reply that is not a success; `unreachable` words the
/// absence of any reply; `worth_retrying` decides whether an absence is tried
/// again at all. They are passed in because the vendors and the person's own
/// server fail in different words — the loop itself is the same for all three.
fn send_with_retries(
    scope: &str,
    send: impl Fn() -> Result<Reply, ureq::Error>,
    refused: impl Fn(&Reply) -> String,
    unreachable: impl Fn(&ureq::Error) -> String,
    worth_retrying: impl Fn(&ureq::Error) -> bool,
    keep_cyrillic: bool,
) -> TranscribeOutcome {
    let mut attempt = 0usize;
    loop {
        match send() {
            Ok(reply) if !(200..300).contains(&reply.status) => {
                if retry_reply(&reply) && attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                record_api_status(scope, status_from_reply(&reply));
                return TranscribeOutcome::failed(refused(&reply));
            }
            Ok(reply) => {
                // A malformed success body is not evidence of a working API.
                let valid = reply.body.as_deref().and_then(|b| serde_json::from_str::<Value>(b).ok())
                    .is_some_and(|v| v.get("text").and_then(Value::as_str).is_some());
                record_api_status(scope, if valid { ApiStatus::Working } else { ApiStatus::ServiceError });
                return if valid { read_reply_as(reply.body.as_deref(), keep_cyrillic) }
                    else { TranscribeOutcome::failed("The transcription service returned an invalid response.") };
            }
            Err(e) => {
                if worth_retrying(&e) && attempt < RETRY_DELAYS_MS.len() {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAYS_MS[attempt]));
                    attempt += 1;
                    continue;
                }
                record_api_status(scope, ApiStatus::NetworkError);
                return TranscribeOutcome::failed(unreachable(&e));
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
#[cfg(test)]
fn read_reply(body: Option<&str>) -> TranscribeOutcome {
    read_reply_as(body, false)
}

/// [`read_reply`], told whether the language asked for is written in Cyrillic
/// (Russian, Ukrainian…), in which case the transcript is not converted to
/// Serbian Latin. The noise check reads the converted text either way: its
/// list is written in Latin.
fn read_reply_as(body: Option<&str>, keep_cyrillic: bool) -> TranscribeOutcome {
    let data: Option<Value> = body.and_then(|b| serde_json::from_str(b).ok());

    // ONLY figures the provider actually reported — never an estimate. Present
    // if EITHER number came back, because a provider may report one without
    // the other, and half a truth still beats a guess.
    let usage_obj = data.as_ref().and_then(|d| d.get("usage"));
    let seconds = usage_obj.and_then(|u| u.get("seconds")).and_then(Value::as_f64);
    let cost = usage_obj.and_then(|u| u.get("cost")).and_then(Value::as_f64);
    let usage = (seconds.is_some() || cost.is_some()).then_some(Usage { seconds, cost });

    // DIVERGENCE: `(data?.text || '').toString()` would stringify a numeric or
    // boolean `text`; here anything that is not a JSON string is treated as
    // absent. No provider sends one, and a number is not a transcript.
    let text_raw = data.as_ref().and_then(|d| d.get("text")).and_then(Value::as_str).unwrap_or("");
    let latin = cyr_to_lat(text_raw.trim());
    let text = if keep_cyrillic { text_raw.trim().to_string() } else { latin.clone() };

    // A body that was not JSON at all ends up here as empty text and NO error:
    // the request succeeded, so there is nothing to tell the user to fix, and a
    // silent segment is what a 200 with nothing in it actually means.
    //
    // The usage still rides along even when the transcript turns out to be room
    // tone. It was billed either way, and dropping it would make the spend
    // readout quietly understate what the month cost.
    if text.is_empty() || is_noise(&latin) {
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

/// OpenAI, and anything that speaks the same API — multipart form-data upload.
///
/// `key` is `None` for a server that asks for none, and then no `Authorization`
/// header goes out at all: `Bearer` with nothing after it is a malformed header,
/// and a server is entitled to answer that with a 400.
///
/// `connect_timeout` bounds only the wait for the connection to open. OpenAI
/// is always there, so its requests pass `None`; a server of one's own may be
/// switched off, and without a bound Windows waits some twenty seconds before
/// saying so.
fn post_openai(
    url: &str,
    key: Option<&str>,
    model: &str,
    wav: &[u8],
    hint: Option<&str>,
    prompt: Option<&str>,
    connect_timeout: Option<Duration>,
) -> Result<Reply, ureq::Error> {
    post_form(url, key, &openai_fields(model, hint, prompt), wav, connect_timeout)
}

/// [`post_openai`] with the fields already written, so the server check can
/// ask for a different reply format through the very same upload.
fn post_form(
    url: &str,
    key: Option<&str>,
    fields: &[(&'static str, String)],
    wav: &[u8],
    connect_timeout: Option<Duration>,
) -> Result<Reply, ureq::Error> {
    let boundary = boundary();
    let body = multipart_body(fields, wav, &boundary);
    let ct = format!("multipart/form-data; boundary={boundary}");
    let mut request = agent().post(url).content_type(ct.as_str());
    if let Some(auth) = bearer(key) {
        request = request.header("Authorization", auth.as_str());
    }
    if connect_timeout.is_some() {
        request = request.config().timeout_connect(connect_timeout).build();
    }
    Ok(reply_of(request.send(body)?))
}

/// The `Authorization` value for a key, or `None` when there is no key to send.
fn bearer(key: Option<&str>) -> Option<String> {
    key.map(str::trim).filter(|k| !k.is_empty()).map(|k| format!("Bearer {k}"))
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

// ─── ElevenLabs Scribe ───────────────────────────────────────────────────────
// A separate vendor, so it is selected by the MODEL rather than by the base
// URL and carries its own key. The request shape is OpenAI's multipart upload
// with different field names — `model_id` instead of `model`, `language_code`
// instead of `language`, and the key in `xi-api-key` rather than a bearer token.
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
    fn a_request_that_gets_no_answer_is_sent_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let patience = Duration::from_millis(60);
        let server = |silent: usize, slow: u64| {
            let asked = Arc::new(AtomicUsize::new(0));
            let count = asked.clone();
            let send = Arc::new(move || {
                let n = count.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(if n < silent { 2_000 } else { slow }));
                if n < silent { Err(ureq::Error::Timeout(ureq::Timeout::Global)) } else { Ok(n) }
            });
            (send, asked)
        };
        let (send, asked) = server(0, 1);
        assert_eq!((first_reply(send, patience).unwrap(), asked.load(Ordering::SeqCst)), (0, 1), "asked once when it answers");
        let start = std::time::Instant::now();
        let (send, _) = server(1, 1);
        assert_eq!(first_reply(send, patience).unwrap(), 1);
        assert!(start.elapsed() < Duration::from_secs(1), "the silent one is not waited for");
        let (send, _) = server(0, 150);
        assert_eq!(first_reply(send, patience).unwrap(), 0, "a slow one answers the first");
        let (send, asked) = server(9, 1);
        assert!(first_reply(send, patience).is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 3);
        let refused: Arc<dyn Fn() -> Result<(), ureq::Error> + Send + Sync> = Arc::new(|| Err(ureq::Error::HostNotFound));
        let start = std::time::Instant::now();
        assert!(first_reply(Arc::new(move || refused()), Duration::from_secs(9)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1), "an error is an answer");
    }


    #[test]
    fn key_check_only_uses_the_documented_read_only_metadata_endpoint() {
        assert_eq!(key_check_url("https://api.openai.com/v1/"), Some("https://api.openai.com/v1/models"));
        // Anything else that speaks the same API has no free probe we have
        // verified, and the person's own server is never probed at all.
        for unknown in [
            "https://custom.example/v1",
            "http://api.openai.com/v1",
            "https://api.openai.com.evil/v1",
            "http://192.168.1.20:8000/v1",
        ] {
            assert_eq!(key_check_url(unknown), None);
        }
    }

    #[test]
    fn key_check_catches_revoked_keys_and_exhausted_credit_without_audio() {
        let rejected = api_failure(401, serde_json::json!({"error":{"message":"Incorrect API key provided."}}));
        assert_eq!(key_check_status(&rejected), ApiStatus::InvalidKey);
        let depleted = api_failure(429, serde_json::json!({"error":{"code":"insufficient_quota"}}));
        assert_eq!(key_check_status(&depleted), ApiStatus::QuotaExceeded);
        let valid = api_failure(200, serde_json::json!({"data":[{"id":"gpt-transcribe"}]}));
        assert_eq!(key_check_status(&valid), ApiStatus::KeyValid);
        // A 200 that is not the list of models proves nothing about the key.
        let other = api_failure(200, serde_json::json!({"data":{"ok":true}}));
        assert_eq!(key_check_status(&other), ApiStatus::CheckUnavailable);
    }

    #[test]
    fn metadata_permissions_do_not_decide_transcription_permission() {
        let restricted = api_failure(403, serde_json::json!({"error":{"message":"Missing api.model.read"}}));
        assert_eq!(key_check_status(&restricted), ApiStatus::CheckUnavailable);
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
        let unpaid = api_failure(402, serde_json::json!({"error": {"message": "Insufficient credits"}}));
        let eleven = api_failure(401, serde_json::json!({"detail": {"status": "quota_exceeded", "message": "Credits exhausted"}}));
        for reply in [unpaid, eleven] {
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
        // Every language some model hears is passed on as it is.
        assert_eq!(lang_hint("de"), Some("de"));
        assert_eq!(lang_hint("yue"), Some("yue"));
        // 'sr-en' is the one mode that may come back in a language nobody named.
        assert_eq!(lang_hint("sr-en"), None);
        // Anything else is not a language, and asking for it would be a 400.
        assert_eq!(lang_hint("xx"), None);
        assert_eq!(lang_hint(""), None);
    }

    // ── model names ──────────────────────────────────────────────────────────

    #[test]
    fn openai_is_asked_for_the_bare_name_however_the_setting_was_written() {
        assert_eq!(bare_model("gpt-transcribe"), "gpt-transcribe");
        assert_eq!(bare_model(" gpt-transcribe "), "gpt-transcribe");
        // An older build stored some names with the vendor in front.
        assert_eq!(bare_model("openai/gpt-transcribe"), "gpt-transcribe");
        // Any other name is passed on as it is: OPENAI_BASE_URL may point at a
        // service with names of its own.
        assert_eq!(bare_model("some-vendor/some-model"), "some-vendor/some-model");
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

    #[test]
    fn a_server_with_no_address_is_refused_before_a_request_is_built() {
        let out = transcribe_on_server(None, Some("sk-server".into()), b"RIFF", None, None, false);
        let said = out.error.unwrap_or_default();
        assert!(said.contains("address") && said.contains("Settings"), "{said}");
        assert!(out.text.is_empty());
        // An address, and nothing recorded: the same refusal every route gives.
        let server = OwnServer { base: "http://192.168.1.20:8000/v1".into(), model: "whisper-1".into() };
        let out = transcribe_on_server(Some(server), None, &[], None, None, false);
        assert_eq!(out.error.as_deref(), Some("empty audio"));
    }

    // ── the person's own server ──────────────────────────────────────────────

    #[test]
    fn a_server_is_an_address_and_the_model_name_defaults_to_whisper_1() {
        let v = serde_json::json!({ "serverUrl": "192.168.1.20:8000" });
        let server = own_server(Some(&v)).expect("an address is all it takes");
        assert_eq!(server.base, "http://192.168.1.20:8000/v1");
        assert_eq!(server.model, "whisper-1");
        let v = serde_json::json!({ "serverUrl": " http://192.168.1.20:8000/v1/ ", "serverModel": " large-v3 " });
        let server = own_server(Some(&v)).expect("an address is all it takes");
        assert_eq!(server.base, "http://192.168.1.20:8000/v1");
        assert_eq!(server.model, "large-v3");
    }

    #[test]
    fn no_address_is_no_server() {
        for v in [
            serde_json::json!({}),
            serde_json::json!({ "serverUrl": "" }),
            serde_json::json!({ "serverUrl": "   " }),
            serde_json::json!({ "serverUrl": 8000 }),
            serde_json::json!({ "serverUrl": "/v1", "serverModel": "whisper-1" }),
        ] {
            assert!(own_server(Some(&v)).is_none(), "{v}");
        }
        assert!(own_server(None).is_none());
    }

    #[test]
    fn the_own_server_id_is_a_model_like_any_other_to_the_settings_reader() {
        // It is neither bumped nor retired: it is somebody's explicit choice.
        let v = serde_json::json!({ "model": "own-server" });
        assert_eq!(model_from_settings(Some(&v)), "own-server");
        assert!(crate::config::is_server_model(&model_from_settings(Some(&v))));
        assert!(eleven_model_id("own-server").is_none());
    }

    #[test]
    fn a_request_without_a_key_carries_no_authorization_at_all() {
        assert_eq!(bearer(None), None);
        assert_eq!(bearer(Some("")), None);
        assert_eq!(bearer(Some("   ")), None);
        assert_eq!(bearer(Some("sk-test")).as_deref(), Some("Bearer sk-test"));
    }

    #[test]
    fn the_servers_status_is_kept_apart_from_openais_even_at_the_same_address() {
        let server = OwnServer { base: "https://api.example/v1".into(), model: "whisper-1".into() };
        let openai = api_scope("sk-same", "https://api.example/v1", "whisper-1");
        let own = server_scope(&server, Some("sk-same"));
        assert_ne!(own, openai);

        let mut observed = Vec::new();
        update_observations(&mut observed, &openai, ApiStatus::InvalidKey);
        assert_eq!(observed_status(&observed, &own), ApiStatus::Unknown, "OpenAI's verdict is not the server's");
        update_observations(&mut observed, &own, ApiStatus::NetworkError);
        assert_eq!(observed_status(&observed, &openai), ApiStatus::InvalidKey, "nor the other way round");

        // A different address, model name or key is a different server as far
        // as what is known about it goes — and so is having no key.
        let moved = OwnServer { base: "https://other.example/v1".into(), model: "whisper-1".into() };
        let renamed = OwnServer { base: "https://api.example/v1".into(), model: "large-v3".into() };
        for other in [
            server_scope(&moved, Some("sk-same")),
            server_scope(&renamed, Some("sk-same")),
            server_scope(&server, Some("sk-other")),
            server_scope(&server, None),
        ] {
            assert_ne!(other, own);
            assert_eq!(observed_status(&observed, &other), ApiStatus::Unknown);
        }
        // What is kept is a fingerprint: neither the key nor the address.
        assert!(!own.contains("sk-same") && !own.contains("api.example"));
    }

    #[test]
    fn a_server_that_does_not_answer_is_named_and_the_reason_is_plain() {
        use std::io::{Error as IoError, ErrorKind};
        let host = "192.168.1.20:8000";
        let refused = ureq::Error::Io(IoError::from(ErrorKind::ConnectionRefused));
        assert_eq!(
            server_unreachable_message(&refused, host, &[]),
            "Your server at 192.168.1.20:8000 did not answer: connection refused."
        );
        let slow = ureq::Error::Timeout(ureq::Timeout::Connect);
        assert_eq!(
            server_unreachable_message(&slow, host, &[]),
            "Your server at 192.168.1.20:8000 did not answer: timed out."
        );
        assert_eq!(
            server_unreachable_message(&ureq::Error::HostNotFound, "stt.example.com", &[]),
            "Your server at stt.example.com did not answer: host not found."
        );
        let dropped = ureq::Error::Io(IoError::from(ErrorKind::ConnectionReset));
        assert!(server_unreachable_message(&dropped, host, &[]).ends_with("connection closed."));
    }

    #[test]
    fn a_server_that_is_off_is_not_asked_again_and_a_dropped_connection_is() {
        use std::io::{Error as IoError, ErrorKind};
        assert!(!server_worth_retrying(&ureq::Error::Io(IoError::from(ErrorKind::ConnectionRefused))));
        assert!(!server_worth_retrying(&ureq::Error::Timeout(ureq::Timeout::Connect)));
        // Slow is not gone: the first request may still be running there.
        assert!(!server_worth_retrying(&ureq::Error::Timeout(ureq::Timeout::Global)));
        assert!(!server_worth_retrying(&ureq::Error::HostNotFound));
        assert!(server_worth_retrying(&ureq::Error::Io(IoError::from(ErrorKind::ConnectionReset))));
    }

    #[test]
    fn a_server_that_answers_with_an_error_is_quoted_with_its_status() {
        // OpenAI's shape, which most of these servers copy.
        let r = api_failure(400, serde_json::json!({ "error": { "message": "Model 'large' is not loaded." } }));
        assert_eq!(server_error_message(&r, &[]), "Your server answered 400: Model 'large' is not loaded.");
        // The two shapes the ones that do not copy it tend to send.
        let r = api_failure(404, serde_json::json!({ "detail": "Not Found" }));
        assert_eq!(server_error_message(&r, &[]), "Your server answered 404: Not Found");
        let r = api_failure(500, serde_json::json!({ "error": "out of memory" }));
        assert_eq!(server_error_message(&r, &[]), "Your server answered 500: out of memory");
        // No body worth quoting: the status text.
        let r = Reply { status: 502, reason: "Bad Gateway", body: Some("<html>upstream</html>".into()) };
        assert_eq!(server_error_message(&r, &[]), "Your server answered 502: Bad Gateway");
        // And never a paragraph.
        let long = "x".repeat(900);
        let r = api_failure(500, serde_json::json!({ "detail": long }));
        assert!(server_error_message(&r, &[]).chars().count() < 240);
    }

    #[test]
    fn nothing_typed_as_a_credential_comes_back_out_in_a_message() {
        // A server may quote the request back; the key and whatever stood in
        // front of the `@` in the address are both taken out.
        let r = api_failure(401, serde_json::json!({ "error": { "message": "token sk-server-1 (user:secret) rejected" } }));
        let said = server_error_message(&r, &["sk-server-1", "user:secret", "secret"]);
        assert!(!said.contains("sk-server-1") && !said.contains("secret"), "{said}");
        assert!(said.starts_with("Your server answered 401: "));

        let bad = ureq::Error::BadUri("http://user:secret@stt.example.com/v1/audio/transcriptions".into());
        let said = server_unreachable_message(&bad, "stt.example.com", &["", "user:secret", "secret"]);
        assert!(!said.contains("secret"), "{said}");
    }

    #[test]
    fn a_missing_key_leaves_a_message_as_it_was() {
        // `str::replace("", …)` would put the marker between every two letters.
        assert_eq!(redact("Not Found", &[""]), "Not Found");
        assert_eq!(redact("Not Found", &[]), "Not Found");
        assert_eq!(redact("key sk-abc refused", &["", "sk-abc"]), "key [redacted] refused");
        let r = api_failure(404, serde_json::json!({ "detail": "Not Found" }));
        assert_eq!(server_error_message(&r, &["", "", ""]), "Your server answered 404: Not Found");
    }

    /// One request sent to a listener on this machine: what arrived, and what
    /// came back. `None` when the test cannot be run here — a proxy named in
    /// the environment would carry the request somewhere else.
    fn one_request(key: Option<&str>, status_line: &str, body: &'static str) -> Option<(String, Reply)> {
        use std::io::{Read, Write};
        if ["ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"]
            .iter()
            .any(|name| std::env::var_os(name).is_some())
        {
            return None;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
        let addr = listener.local_addr().ok()?;
        let answer = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().ok()?;
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
            let mut got: Vec<u8> = Vec::new();
            let mut buf = [0u8; 4096];
            // The upload ends with the closing multipart delimiter.
            while !got.ends_with(b"--\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.flush();
            Some(String::from_utf8_lossy(&got).to_string())
        });
        let url = format!("http://{addr}/v1/audio/transcriptions");
        let reply = post_openai(
            &url,
            key,
            "whisper-1",
            b"RIFFDATA",
            Some("sr"),
            Some("Spale"),
            Some(Duration::from_secs(5)),
        )
        .ok()?;
        Some((server.join().ok()??, reply))
    }

    #[test]
    fn the_server_is_sent_openais_request_and_no_authorization_without_a_key() {
        let Some((sent, reply)) = one_request(None, "200 OK", r#"{"text":"zdravo"}"#) else { return };
        let (head, body) = sent.split_once("\r\n\r\n").unwrap_or((sent.as_str(), ""));
        assert!(head.starts_with("POST /v1/audio/transcriptions HTTP/1.1\r\n"), "{head}");
        assert!(!head.to_lowercase().contains("authorization"), "no key, no header: {head}");
        assert!(head.to_lowercase().contains("content-type: multipart/form-data; boundary="));
        for field in [
            "name=\"model\"\r\n\r\nwhisper-1\r\n",
            "name=\"response_format\"\r\n\r\njson\r\n",
            "name=\"temperature\"\r\n\r\n0\r\n",
            "name=\"language\"\r\n\r\nsr\r\n",
            "name=\"prompt\"\r\n\r\nSpale\r\n",
            "name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFDATA\r\n",
        ] {
            assert!(body.contains(field), "{field:?} is missing from the upload");
        }
        assert_eq!(reply.status, 200);
        assert_eq!(read_reply(reply.body.as_deref()).text, "zdravo");
    }

    #[test]
    fn a_saved_key_goes_to_the_server_as_a_bearer_token() {
        let Some((sent, _)) = one_request(Some("sk-server-1"), "200 OK", r#"{"text":"zdravo"}"#) else { return };
        let head = sent.split_once("\r\n\r\n").map_or(sent.as_str(), |(head, _)| head).to_lowercase();
        assert!(head.lines().any(|line| line == "authorization: bearer sk-server-1"), "{head}");
    }

    #[test]
    fn an_error_status_from_the_server_comes_back_as_a_reply_with_its_body() {
        // Not as a failure to connect: the status decides what is reported, and
        // the body is the message.
        let Some((_, reply)) = one_request(None, "404 Not Found", r#"{"detail":"Not Found"}"#) else { return };
        assert_eq!(reply.status, 404);
        assert_eq!(server_error_message(&reply, &[]), "Your server answered 404: Not Found");
    }

    // ── the endpoint ─────────────────────────────────────────────────────────

    #[test]
    fn an_openai_model_goes_to_whatever_base_url_was_configured() {
        assert_eq!(openai_base("https://api.openai.com/v1/"), "https://api.openai.com/v1", "trailing slashes are stripped");
        assert_eq!(openai_base(DEFAULT_BASE_URL), DEFAULT_BASE_URL);
        // OPENAI_BASE_URL in .env is used exactly as written. Nothing about it
        // is rewritten, and the key is not consulted: there is one address and
        // every OpenAI model's request goes to it.
        assert_eq!(openai_base("http://192.168.1.20:8000/v1"), "http://192.168.1.20:8000/v1");
        assert_eq!(openai_base("https://Proxy.Example/api/v1//"), "https://Proxy.Example/api/v1");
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

        // A reply with no usage block. Nothing is estimated from the audio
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
    fn russian_asked_for_comes_back_in_russian() {
        let out = read_reply_as(Some(r#"{"text":"  Привет, как дела?  "}"#), true);
        assert_eq!(out.text, "Привет, как дела?");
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
            format!("OpenAI rejected the API key (401: {detail}) — paste a fresh key in Settings.");
        assert!(message.contains("OpenAI"));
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
    fn a_model_nothing_answers_to_any_more_never_reaches_a_request() {
        // Whatever the generation says: the file may not have been rewritten
        // yet, and the request would fail either way.
        for gone in RETIRED_MODELS {
            let v = serde_json::json!({ "model": gone, "modelGeneration": MODEL_GENERATION });
            assert_eq!(model_from_settings(Some(&v)), DEFAULT_MODEL, "{gone}");
        }
        // The models kept on this computer with similar names are not those.
        let v = serde_json::json!({ "model": "local-large-v3", "modelGeneration": MODEL_GENERATION });
        assert_eq!(model_from_settings(Some(&v)), "local-large-v3");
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

    // ── checking the person's own server ────────────────────────────────────

    #[test]
    fn a_model_is_the_same_model_whoever_publishes_it_and_however_it_is_cased() {
        assert!(same_model("parakeet-tdt-0.6b-v2", "nvidia/parakeet-tdt-0.6b-v2"));
        assert!(same_model("Parakeet_TDT-0.6b-v2", "parakeet-tdt-0.6b-v2"));
        assert!(same_model(" whisper-large-v3-turbo ", "WHISPER-LARGE-V3-TURBO"));
        // Starting the same way is not being the same model.
        assert!(!same_model("whisper-large-v3", "whisper-large-v3-turbo"));
        assert!(!same_model("parakeet", "parakeet-tdt-0.6b-v2"));
        assert!(!same_model("whisper-large-v3-trubo", "whisper-large-v3-turbo"));
        // Nothing is not a model, not even the same nothing.
        assert!(!same_model("", ""));
        assert!(!same_model("org/", "other/"));
    }

    #[test]
    fn the_verdict_trusts_what_ran_first_then_the_list_then_says_it_cannot_tell() {
        let list = vec!["Systran/faster-whisper-large-v3".to_string(), "parakeet-tdt-0.6b-v2".to_string()];
        assert_eq!(check_verdict("whisper-large-v3-turbo", Some("whisper-large-v3-turbo"), None), CheckVerdict::Match);
        // A typo, answered by the model the server starts with.
        assert_eq!(check_verdict("whisper-large-v3-trubo", Some("whisper-large-v3-turbo"), None), CheckVerdict::Other);
        // What ran outranks the list: the list says what the server has, not
        // what it used.
        assert_eq!(check_verdict("parakeet-tdt-0.6b-v2", Some("whisper-large-v3-turbo"), Some(&list)), CheckVerdict::Other);
        assert_eq!(check_verdict("faster-whisper-large-v3", None, Some(&list)), CheckVerdict::Listed);
        assert_eq!(check_verdict("whisper-1", None, Some(&list)), CheckVerdict::Unlisted);
        assert_eq!(check_verdict("whisper-1", None, None), CheckVerdict::Silent);
        // `default` leaves the choice to the server, so whatever it chose is
        // what was asked for; with no name in the reply there is still
        // nothing to confirm.
        assert_eq!(check_verdict("default", Some("whisper-large-v3-sr-cmb"), None), CheckVerdict::Match);
        assert_eq!(check_verdict("Auto", Some("parakeet-tdt-0.6b-v2"), None), CheckVerdict::Match);
        assert_eq!(check_verdict("default", None, None), CheckVerdict::Silent);
    }

    #[test]
    fn the_test_clip_is_one_second_in_the_recorders_format() {
        let wav = silent_wav(1000);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize, wav.len() - 8);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(wav_seconds(&wav), 1.0);
        assert!(wav[44..].iter().all(|&b| b == 0));
    }

    #[test]
    fn the_model_is_read_from_the_long_reply_and_the_list_from_models() {
        let long = r#"{"text":"","language":"en","duration":1.0,"model":"whisper-large-v3-turbo","segments":[]}"#;
        assert_eq!(reply_model(Some(long)).as_deref(), Some("whisper-large-v3-turbo"));
        assert!(is_transcript(Some(long)));
        // The short reply carries only the text, which is why dictation cannot see the model.
        assert_eq!(reply_model(Some(r#"{"text":""}"#)), None);
        assert_eq!(reply_model(Some(r#"{"text":"x","model":"  "}"#)), None);
        assert_eq!(reply_model(Some("not json")), None);
        assert!(!is_transcript(Some(r#"{"detail":"Not Found"}"#)));
        assert!(!is_transcript(None));

        let models = r#"{"object":"list","data":[{"id":"Systran/faster-whisper-large-v3"},{"id":" "},{"object":"model"}]}"#;
        assert_eq!(listed_models(Some(models)), Some(vec!["Systran/faster-whisper-large-v3".to_string()]));
        assert_eq!(listed_models(Some(r#"{"data":[]}"#)), None);
        // chen-stt's extras: its own names for the models, and which is its default.
        let chen = r#"{"object":"list","data":[
            {"id":"parakeet-tdt-0.6b-v2","object":"model","label":"Parakeet TDT 0.6B v2","default":false},
            {"id":"whisper-large-v3-turbo","object":"model","label":"Whisper large-v3 turbo","default":true},
            {"id":"default","object":"model","label":" "}]}"#;
        assert_eq!(model_entries(Some(chen)), Some(vec![
            ServerModel { id: "parakeet-tdt-0.6b-v2".into(), label: Some("Parakeet TDT 0.6B v2".into()), default: false },
            ServerModel { id: "whisper-large-v3-turbo".into(), label: Some("Whisper large-v3 turbo".into()), default: true },
            ServerModel { id: "default".into(), label: None, default: false },
        ]));
        assert_eq!(
            serde_json::to_value(&model_entries(Some(chen)).unwrap()[1]).unwrap(),
            serde_json::json!({ "id": "whisper-large-v3-turbo", "label": "Whisper large-v3 turbo", "default": true })
        );
        assert_eq!(
            serde_json::to_value(&model_entries(Some(chen)).unwrap()[2]).unwrap(),
            serde_json::json!({ "id": "default" })
        );
        assert_eq!(listed_models(Some(r#"{"detail":"Not Found"}"#)), None);
        assert_eq!(listed_models(None), None);
    }

    #[test]
    fn the_server_in_use_is_checked_with_the_key_in_use_and_a_saved_one_with_its_own() {
        let settings = serde_json::json!({
            "serverId": "s1",
            "serverUrl": "http://192.168.188.2:8178/v1",
            "serverModel": "parakeet-tdt-0.6b-v2",
            "servers": [
                { "id": "s1", "name": "Chen", "url": "http://192.168.188.2:8178/v1", "model": "parakeet-tdt-0.6b-v2" },
                { "id": "ab12", "name": "Lab", "url": "10.0.0.2:8000", "model": "" },
                { "id": "zz9", "name": "Empty", "url": "  ", "model": "m" }
            ]
        });
        let slot = |id: &str| Some(format!("slot-{id}"));
        let active = || Some("in-use".to_string());

        for id in ["", "s1"] {
            let (server, key) = server_to_check(Some(&settings), id, active(), slot).expect("the server in use");
            assert_eq!(server.base, "http://192.168.188.2:8178/v1");
            assert_eq!(server.model, "parakeet-tdt-0.6b-v2");
            assert_eq!(key.as_deref(), Some("in-use"));
        }
        let (server, key) = server_to_check(Some(&settings), "ab12", active(), slot).expect("a saved server");
        assert_eq!(server.base, "http://10.0.0.2:8000/v1");
        assert_eq!(server.model, "whisper-1", "no model name is the default name");
        assert_eq!(key.as_deref(), Some("slot-ab12"));

        // A server with no address, and an id nobody saved, are not checked
        // as some other server.
        assert!(server_to_check(Some(&settings), "zz9", active(), slot).is_none());
        assert!(server_to_check(Some(&settings), "nope", active(), slot).is_none());
        assert!(server_to_check(None, "", active(), slot).is_none());
    }

    #[test]
    fn a_check_serialises_to_the_server_check_the_settings_page_reads() {
        let ok = ServerCheck {
            verdict: CheckVerdict::Match,
            asked: "whisper-large-v3-turbo".into(),
            answered: Some("whisper-large-v3-turbo".into()),
            listed: None,
            ms: 930,
            error: None,
        };
        assert_eq!(
            serde_json::to_value(&ok).expect("serialises"),
            serde_json::json!({ "verdict": "match", "asked": "whisper-large-v3-turbo", "answered": "whisper-large-v3-turbo", "ms": 930 })
        );
        let failed = ServerCheck::failed("m", 12, "Your server at 10.0.0.2 did not answer: connection refused.");
        assert_eq!(
            serde_json::to_value(&failed).expect("serialises"),
            serde_json::json!({ "verdict": "failed", "asked": "m", "ms": 12, "error": "Your server at 10.0.0.2 did not answer: connection refused." })
        );
    }
}
