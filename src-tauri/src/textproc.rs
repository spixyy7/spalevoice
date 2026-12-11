//! Transcript post-processing — `src/main/text-processing.ts`, in Rust.
//!
//! Optional, conservative cleanups applied to each transcribed utterance before
//! it is output. All are gated by UserSettings, so default behavior is
//! unchanged. The engine adds the inter-segment space itself, so we always trim
//! here.
//!
//! ── Why filler removal is not a regex over the sentence ─────────────────────
//! It used to be one, and it did two things wrong at once.
//!
//! It deleted real words. `u+m+` is the English hesitation "um" — and the
//! Serbian noun "um" (mind), so "zdrav um u zdravom telu" came out as "zdrav u
//! zdravom telu". `ovaj` is the hesitation "er" — and the Serbian demonstrative
//! "this", so "ovaj čovek je došao" lost its subject. `mhm` is not a hesitation
//! at all: it means yes.
//!
//! And it left the wreckage where the word had been. "Um, I think so." became
//! ", I think so." — a leading comma and a lowercase sentence. "I was, um,
//! thinking" became "I was,, thinking". A pure-filler utterance became a single
//! full stop, which was then typed into the person's document.
//!
//! So this works on tokens, not on the raw string, and every filler carries the
//! evidence it needs before it may be removed:
//!
//!   always     the token is not a word in any language we transcribe — "uh",
//!              "erm", "hmm", "eee". Removable wherever it appears.
//!   delimited  the token IS a real word and only counts as filler when the
//!              model set it off with a comma — "znači", "ovaj", "like".
//!   initial    only at the start of a sentence and followed by a comma — "pa",
//!              "well", "so".
//!
//! ── The rule that matters most ──────────────────────────────────────────────
//! A REAL COMMA IS REQUIRED. The edges of the utterance do not count as
//! evidence on their own, because the recorder cuts utterances at silences: a
//! one-word answer arrives as an utterance whose both edges are edges. Without
//! this rule, answering "koji?" with "Ovaj." produced nothing at all — the app
//! heard a word, agreed it was a word, and typed silence.
//!
//! After the removals the punctuation and capitalisation are repaired. Those
//! repairs are deliberately scoped to what filler removal disturbed: a
//! transcript that ends in a colon ("Sastojci:") is a transcript that ends in a
//! colon, and tidying one up when nothing was removed is not tidying, it is
//! editing somebody's words.
//!
//! ── What is NOT here, and deliberately ──────────────────────────────────────
//! The real Serbian Cyrillic → Latin transliteration (`cyrToLat`, with the
//! Lj/Nj/Dž digraphs and their all-caps forms) lives in
//! `src/main/transcribe-openai.ts`, next to the client whose models produce the
//! Cyrillic. It belongs to that module's port, not to this one. What this file
//! has instead is `normalise_key` — a one-way FOLD used for matching only, in
//! which ђ and đ both become "dj" and ч, ћ and c all become "c". It throws away
//! distinctions on purpose so that one rule matches every spelling of the same
//! sound; running it over text somebody is going to read would be a bug.
//!
//! No JavaScript regex engine is reachable from here (the crate has no regex
//! dependency and this port does not add one), so every pattern in the
//! TypeScript is hand-written below against the same inputs. Each one names the
//! regex it stands in for.

// ─── What the caller asks for ────────────────────────────────────────────────

/// `DictationLang` from `src/shared/types.ts`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    SrEn,
    En,
    Sr,
    Zh,
    /// Any other language a model hears — German, Russian, Japanese. Neither
    /// word list applies: "kao" and "like" are words there, or nothing at all,
    /// and only the hesitations every language shares are taken out.
    Other,
}

impl Lang {
    /// The wire strings the renderer already sends. Anything else that is not
    /// a language — a value from a hand-edited settings file — comes back
    /// `None`, which `rules_for` treats exactly the way TypeScript treats an
    /// absent `language`: as "could be either", the cautious reading.
    pub fn from_wire(s: &str) -> Option<Lang> {
        match s {
            "sr-en" => Some(Lang::SrEn),
            "en" => Some(Lang::En),
            "sr" => Some(Lang::Sr),
            "zh" => Some(Lang::Zh),
            other if crate::langs::is_known(other) => Some(Lang::Other),
            _ => None,
        }
    }

    /// The same strings back out, so nothing drifts on the way to the renderer.
    #[cfg(test)]
    pub fn wire(self) -> &'static str {
        match self {
            Lang::SrEn => "sr-en",
            Lang::En => "en",
            Lang::Sr => "sr",
            Lang::Zh => "zh",
            Lang::Other => "other",
        }
    }
}

/// `ProcessOpts`. The two toggles as the settings store them, plus which
/// language this utterance was transcribed as.
///
/// Filler removal depends on the language: "um" is a hesitation in English and
/// a noun in Serbian. `None` or `SrEn` is treated as "could be either", which
/// is the cautious reading — a token is only removed unconditionally if it is
/// filler in BOTH.
#[derive(Clone, Copy, Debug)]
pub struct ProcessOpts {
    pub remove_fillers: bool,
    pub auto_punctuation: bool,
    pub language: Option<Lang>,
}

// ─── The filler rules ────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Always,
    Delimited,
    Initial,
    /// English "like": `Delimited`, or the words either side of it show it is
    /// filler — see `like_is_filler`.
    Like,
}

/// One rule's pattern, matched against the normalised key of one word — or of N
/// words joined by a single space when `words` > 1. Every variant is anchored
/// at both ends, the way every regex in the TypeScript is.
#[derive(Clone, Copy)]
enum Test {
    /// `^word$`.
    Word(&'static str),
    /// A sequence of single-character runs with a minimum length each, which is
    /// every remaining pattern in the file: `^u+h+$` is `[('u', 1), ('h', 1)]`
    /// and `^u+m{2,}$` is `[('u', 1), ('m', 2)]`. The characters in a pattern
    /// are always distinct, so consuming each run greedily is exact — there is
    /// nothing for a backtracking engine to find that this misses.
    Runs(&'static [(char, u32)]),
    /// `^([aeouhm])\1{2,}$` — one letter held for three or more beats.
    HeldLetter,
}

impl Test {
    fn matches(self, key: &str) -> bool {
        match self {
            Test::Word(w) => key == w,
            Test::Runs(runs) => {
                let mut it = key.chars().peekable();
                for &(c, min) in runs {
                    let mut n = 0u32;
                    while it.peek() == Some(&c) {
                        it.next();
                        n += 1;
                    }
                    if n < min {
                        return false;
                    }
                }
                it.next().is_none()
            }
            Test::HeldLetter => {
                let mut cs = key.chars();
                let Some(first) = cs.next() else { return false };
                if !matches!(first, 'a' | 'e' | 'o' | 'u' | 'h' | 'm') {
                    return false;
                }
                key.chars().count() >= 3 && key.chars().all(|c| c == first)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct FillerRule {
    test: Test,
    words: usize,
    mode: Mode,
    /// Leave this rule out of the auto-detect ("could be either") set, because
    /// the token means something in the OTHER language.
    monolingual: bool,
}

const fn rule(test: Test, mode: Mode) -> FillerRule {
    FillerRule { test, words: 1, mode, monolingual: false }
}

const fn phrase(test: Test, mode: Mode, words: usize) -> FillerRule {
    FillerRule { test, words, mode, monolingual: false }
}

const fn monolingual(test: Test, mode: Mode) -> FillerRule {
    FillerRule { test, words: 1, mode, monolingual: true }
}

/// Hesitation SOUNDS. None of these is a word in English or in Serbian, so they
/// come out wherever they appear.
///
/// Notably absent: "ah", "eh", "oh" and "mhm". Those are not hesitations, they
/// are answers and reactions — "Oh, no." is not an improvement on "No.", and
/// "mhm" means yes.
const UNIVERSAL: &[FillerRule] = &[
    rule(Test::Runs(&[('u', 1), ('h', 1)]), Mode::Always), // uh, uhh, uhhh
    rule(Test::Runs(&[('u', 1), ('h', 1), ('m', 1)]), Mode::Always), // uhm
    rule(Test::Runs(&[('e', 1), ('r', 1), ('m', 1)]), Mode::Always), // erm
    rule(Test::Runs(&[('e', 1), ('h', 1), ('m', 1)]), Mode::Always), // ehm
    rule(Test::Runs(&[('h', 1), ('m', 1)]), Mode::Always), // hm, hmm, hmmm
    // A single letter held for three or more beats is somebody thinking out
    // loud: "eee", "aaa", "mmm", "ooo". `i` is deliberately not in the set:
    // "III" is a Roman numeral, and a chapter heading is not hesitation.
    rule(Test::HeldLetter, Mode::Always),
];

/// English. "um" is a hesitation here and nothing else, so it is unconditional;
/// in Serbian it is a noun and it is not.
const ENGLISH: &[FillerRule] = &[
    rule(Test::Runs(&[('u', 1), ('m', 1)]), Mode::Always),
    rule(Test::Runs(&[('e', 1), ('r', 1)]), Mode::Always),
    rule(Test::Word("like"), Mode::Like),
    rule(Test::Word("actually"), Mode::Delimited),
    rule(Test::Word("basically"), Mode::Delimited),
    rule(Test::Word("literally"), Mode::Delimited),
    phrase(Test::Word("you know"), Mode::Delimited, 2),
    phrase(Test::Word("i mean"), Mode::Delimited, 2),
    phrase(Test::Word("sort of"), Mode::Delimited, 2),
    phrase(Test::Word("kind of"), Mode::Delimited, 2),
    rule(Test::Word("well"), Mode::Initial),
    // "so" is salt in Serbian, and a shopping list that starts with it loses it.
    monolingual(Test::Word("so"), Mode::Initial),
];

/// Serbian. Every entry here is a real word — which is exactly why not one of
/// them is `Always`. They are filler only when the model itself marked them as
/// an aside by putting a comma against them.
///
/// Keys arrive with diacritics folded (see `normalise_key`), so `znaci` covers
/// both "znači" and a model that dropped the caron.
const SERBIAN: &[FillerRule] = &[
    // "um" the noun stays; "umm" held for two or more beats is hesitation.
    rule(Test::Runs(&[('u', 1), ('m', 2)]), Mode::Always),
    rule(Test::Word("um"), Mode::Delimited),
    rule(Test::Word("znaci"), Mode::Delimited), // znači
    rule(Test::Word("ovaj"), Mode::Delimited),
    rule(Test::Word("ovako"), Mode::Delimited),
    rule(Test::Word("onaj"), Mode::Delimited),
    rule(Test::Word("kao"), Mode::Delimited),
    rule(Test::Word("bukvalno"), Mode::Delimited),
    rule(Test::Word("jelte"), Mode::Delimited),
    rule(Test::Word("mislim"), Mode::Delimited),
    rule(Test::Word("pa"), Mode::Initial),
    rule(Test::Word("eto"), Mode::Initial),
];

// ─── Chinese ─────────────────────────────────────────────────────────────────
//
// WHY THIS IS NOT IN THE TABLE ABOVE. `tokenise` splits on WHITESPACE, and
// written Chinese has none: a whole sentence arrives as ONE token. A
// `Test::Word("那个")` rule sitting in a CHINESE list beside the other two
// could therefore never fire — it would have been dead code that read like a
// feature, and 'zh' would have gone on getting nothing while a test asserted it
// was covered. UNIVERSAL does not help either: every pattern in it is Latin
// letters, and a Chinese model does not transcribe hesitation as "uhm", it
// writes 呃.
//
// So Chinese is matched on the string itself, between punctuation — the only
// fence the language offers.
//
// THE VOCABULARY IS DELIBERATELY SHORT, and every omission is on purpose:
//
//   嗯   left out. On its own it is "yes" — the whole answer to a question.
//        Deleting it would turn agreement into an empty message.
//   然后 left out. "then". It is a real connective far more often than it is
//        stalling, and there is no way to tell from the text which one it is.
//   那么 left out, for the same reason: "in that case".
//   就是 left out; 就是说 kept, because the fuller form is the stalling one.
//
// What is left is either meaningless (呃, 唔) or is only ever removed when the
// speaker fenced it off with punctuation themselves.

/// Pure hesitation particles: no meaning in any position, so they go wherever
/// they appear, including repeated (呃呃呃).
const ZH_SOUNDS: &[char] = &['呃', '唔'];

/// Real phrases that become filler ONLY when the speaker set them off with
/// punctuation — the written equivalent of pausing either side of them.
/// "，那个，" is "um,"; "那个人" is "that person" and is left alone.
const ZH_FENCED: &[&str] = &["那个", "这个", "就是说", "怎么说呢", "反正"];

/// A Han character. The cheap CJK ranges — enough to tell "is this Chinese at
/// all", which is all the guard above needs.
fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// Is this one of the marks Chinese (or a Chinese keyboard) fences a clause
/// with? The ASCII forms are here too because models mix them freely.
fn is_zh_fence(c: char) -> bool {
    matches!(c, '，' | '。' | '！' | '？' | '；' | '：' | '、' | '…' | '·'
                | ',' | '.' | '!' | '?' | ';' | ':')
}

/// Remove Chinese fillers. Returns the text and whether anything went.
///
/// Never returns something with no content left in it: a message that was
/// nothing but "呃。" stays as it was, because handing back an empty string
/// would look to the user like the dictation failed.
fn strip_zh_fillers(text: &str) -> (String, bool) {
    // Split into clauses, keeping the marks, so a clause can be dropped whole
    // and its neighbours still read.
    let mut clauses: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if is_zh_fence(c) {
            clauses.push(std::mem::take(&mut cur));
            clauses.push(c.to_string());
        } else {
            cur.push(c);
        }
    }
    clauses.push(cur);

    let mut removed = false;
    let mut out: Vec<String> = Vec::with_capacity(clauses.len());
    for part in clauses {
        if part.chars().count() == 1 && is_zh_fence(part.chars().next().unwrap()) {
            out.push(part);
            continue;
        }
        let trimmed = part.trim();
        // A clause that is ONLY a fenced filler goes, mark and all — the mark
        // is dropped with it by the sweep below.
        if !trimmed.is_empty() && ZH_FENCED.contains(&trimmed) {
            removed = true;
            out.push(String::new());
            continue;
        }
        // The pure sounds go from inside a clause, wherever they sit.
        let cleaned: String = part.chars().filter(|c| !ZH_SOUNDS.contains(c)).collect();
        if cleaned != part {
            removed = true;
        }
        out.push(cleaned);
    }

    if !removed {
        return (text.to_string(), false);
    }

    // Sweep up the marks left stranded by a clause that went: a leading mark,
    // and any mark that now follows another with nothing between them.
    let mut result = String::new();
    for part in out {
        if part.chars().count() == 1 && is_zh_fence(part.chars().next().unwrap()) {
            let prev_is_mark = result
                .chars()
                .rev()
                .find(|c| !c.is_whitespace())
                .map(is_zh_fence)
                .unwrap_or(true); // nothing before it at all
            if prev_is_mark {
                continue;
            }
        }
        result.push_str(&part);
    }
    let result = js_trim(&result).to_string();

    // Everything was filler. Better to hand back what was said than nothing.
    if !result.chars().any(is_alnum) {
        return (text.to_string(), false);
    }
    (result, true)
}

fn rules_for(lang: Option<Lang>) -> Vec<FillerRule> {
    match lang {
        Some(Lang::En) => UNIVERSAL.iter().chain(ENGLISH.iter()).copied().collect(),
        Some(Lang::Sr) => UNIVERSAL.iter().chain(SERBIAN.iter()).copied().collect(),
        Some(Lang::Zh) | Some(Lang::Other) => UNIVERSAL.to_vec(),
        // `SrEn` / unset: both vocabularies are in play, so the Serbian reading
        // of a token wins wherever the two disagree. SERBIAN is listed first
        // and the matcher stops at the first rule that fires, which is what
        // demotes English "um" from Always to Serbian's Delimited. Rules marked
        // monolingual are left out entirely — they are words in the other
        // language.
        _ => UNIVERSAL
            .iter()
            .chain(SERBIAN.iter())
            .copied()
            .chain(ENGLISH.iter().filter(|r| !r.monolingual).copied())
            .collect(),
    }
}

// ─── Folding a word down to something a rule can match ───────────────────────

/// Serbian Cyrillic → Latin, for matching only. The transcription client
/// already transliterates what comes back from the cloud models, but a local
/// whisper.cpp model answers in whatever script it likes and its output reaches
/// us untouched.
///
/// This is the `CYRILLIC` and `DIACRITICS` tables in one lookup, in that order:
/// a Cyrillic letter is folded first, and only a Latin letter falls through to
/// the diacritic table. The two never overlap, so the order is not load-bearing
/// — it is written this way because that is the order the TypeScript reads them.
fn fold(c: char) -> Option<&'static str> {
    match c {
        // CYRILLIC
        'а' => Some("a"),
        'б' => Some("b"),
        'в' => Some("v"),
        'г' => Some("g"),
        'д' => Some("d"),
        'ђ' => Some("dj"),
        'е' => Some("e"),
        'ж' => Some("z"),
        'з' => Some("z"),
        'и' => Some("i"),
        'ј' => Some("j"),
        'к' => Some("k"),
        'л' => Some("l"),
        'љ' => Some("lj"),
        'м' => Some("m"),
        'н' => Some("n"),
        'њ' => Some("nj"),
        'о' => Some("o"),
        'п' => Some("p"),
        'р' => Some("r"),
        'с' => Some("s"),
        'т' => Some("t"),
        'ћ' => Some("c"),
        'у' => Some("u"),
        'ф' => Some("f"),
        'х' => Some("h"),
        'ц' => Some("c"),
        'ч' => Some("c"),
        'џ' => Some("dz"),
        'ш' => Some("s"),
        // DIACRITICS
        'č' => Some("c"),
        'ć' => Some("c"),
        'š' => Some("s"),
        'ž' => Some("z"),
        'đ' => Some("dj"),
        _ => None,
    }
}

/// Lowercase, fold the Serbian diacritics and transliterate Cyrillic, so one
/// rule matches every spelling of the same sound. Comparison only — the text we
/// output is never folded.
fn normalise_key(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut out = String::new();
    for ch in lower.chars() {
        match fold(ch) {
            Some(s) => out.push_str(s),
            None => out.push(ch),
        }
    }
    out
}

// ─── Character classes ───────────────────────────────────────────────────────

/// JavaScript's `\s`, exactly. `split(/\s+/)` decides where a token ends and
/// `trim()` decides whether an utterance is blank, and Rust's
/// `char::is_whitespace` is NOT the same set — it counts U+0085 and does not
/// count the BOM. A token boundary that moved is a word that changed, so the
/// set is written out rather than borrowed.
fn is_js_space(c: char) -> bool {
    matches!(c,
        '\u{9}'..='\u{d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}')
}

/// `/[\p{L}\p{N}]/u` — the test for "is there a word in here at all".
///
/// DIVERGENCE: Rust's standard library exposes no Unicode general category, so
/// this is `is_alphabetic() || is_numeric()`. `is_numeric()` is exactly `\p{N}`.
/// `is_alphabetic()` is the Alphabetic property, which is `\p{L}` plus the
/// Other_Alphabetic marks — Thai and Devanagari vowel signs and the like. The
/// only thing that turns on the difference is whether a string made of NOTHING
/// but such marks counts as having a word in it; for the four languages this
/// app transcribes (sr, en, zh, and the two mixed) the two classes are the same
/// set, and adding a Unicode table crate to close a gap no dictation reaches
/// would be a worse trade.
fn is_alnum(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric()
}

/// `/[.!?…]/` — what ends a sentence, for the purpose of knowing what the next
/// word opens.
fn is_terminator(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

/// `[.,!?;:…]` — the class `collapse_repeats` and `repair_punctuation` share.
fn is_common_punct(c: char) -> bool {
    matches!(c, '.' | ',' | '!' | '?' | ';' | ':' | '…')
}

/// Every mark "No punctuation" takes out wherever it stands: the sentence marks
/// and their CJK forms (because 'zh' is a language the app offers and the
/// toggle once did nothing for it), the Spanish opening marks, quotation marks
/// of every language the app hears („…“, «…», “…”, 「…」), brackets and the long
/// dashes. The hyphen, the en dash and the curly apostrophe are not here: they
/// are parts of words and numbers as often as they are punctuation, see
/// `is_word_mark`.
fn is_strip_punct(c: char) -> bool {
    is_common_punct(c)
        || matches!(
            c,
            '，' | '。' | '！' | '？' | '；' | '：' | '、'
                | '¿' | '¡'
                | '"' | '“' | '”' | '„' | '‟' | '«' | '»' | '‹' | '›'
                | '「' | '」' | '『' | '』' | '《' | '》' | '〈' | '〉' | '＂'
                | '(' | ')' | '[' | ']' | '{' | '}' | '（' | '）' | '【' | '】' | '〔' | '〕'
                | '—' | '―' | '⸺' | '⸻'
        )
}

/// Marks that belong to a word as often as to a sentence. A hyphen or an en
/// dash touching a letter or digit is part of "e-mail", "-5" or "1990–2000"
/// and stays; one standing alone between spaces is a dash and goes. A curly
/// apostrophe inside a word ("don’t") stays; one at a word's edge is a quote
/// mark ("‘Hi’") and goes. The straight apostrophe is never touched: it is in
/// "don't" far more often than it is a quote.
fn is_word_mark(c: char) -> bool {
    matches!(c, '-' | '‐' | '‑' | '–' | '‘' | '’' | '‚' | '‛')
}

/// Whether the character at `i` is punctuation "No punctuation" takes out.
fn strips_at(ch: &[char], i: usize) -> bool {
    let c = ch[i];
    if is_strip_punct(c) {
        return true;
    }
    if !is_word_mark(c) {
        return false;
    }
    let before = i.checked_sub(1).map(|k| ch[k]).is_some_and(is_alnum);
    let after = ch.get(i + 1).copied().is_some_and(is_alnum);
    if matches!(c, '‘' | '’' | '‚' | '‛') {
        !(before && after)
    } else {
        !(before || after)
    }
}

// ─── Tokens ──────────────────────────────────────────────────────────────────

/// One whitespace-delimited token, split into the word and the punctuation that
/// was stuck to either end of it. Keeping them apart is what lets a filler be
/// lifted out without taking a full stop with it.
#[derive(Clone, Debug)]
struct Tok {
    pre: String,
    word: String,
    post: String,
    key: String,
    /// True when the ORIGINAL token was all upper case — "III", "OK". Those are
    /// never re-capitalised and never read as held letters.
    shouty: bool,
    /// Set when the token in front of this one was removed from a sentence
    /// start, so this one has to be capitalised in its place.
    capitalise: bool,
}

/// The TypeScript walks `raw` by UTF-16 code unit; this walks it by `char`.
/// They agree on every character that matters here: Serbian Latin, Serbian
/// Cyrillic, English and CJK are all in the BMP, one code unit each. Above the
/// BMP the two still agree in the only way that is observable — JavaScript sees
/// two lone surrogates where this sees one astral character, and neither a
/// surrogate nor an emoji is `\p{L}` or `\p{N}`, so both walk past it.
fn tokenise(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    for raw in text.split(is_js_space) {
        if raw.is_empty() {
            continue;
        }
        let ch: Vec<char> = raw.chars().collect();
        let mut i = 0usize;
        while i < ch.len() && !is_alnum(ch[i]) {
            i += 1;
        }
        let mut j = ch.len();
        while j > i && !is_alnum(ch[j - 1]) {
            j -= 1;
        }
        let word: String = ch[i..j].iter().collect();
        let shouty =
            word.chars().count() > 1 && word == word.to_uppercase() && word != word.to_lowercase();
        out.push(Tok {
            pre: ch[..i].iter().collect(),
            post: ch[j..].iter().collect(),
            key: normalise_key(&word),
            word,
            shouty,
            capitalise: false,
        });
    }
    out
}

/// Drop the FIRST comma from a piece of punctuation — `s.replace(',', '')`,
/// which in JavaScript with a string argument is a single replacement, not a
/// global one. ",," loses one comma here and the other to the repair pass.
fn drop_comma(s: &str) -> String {
    match s.find(',') {
        Some(i) => {
            let mut out = String::with_capacity(s.len() - 1);
            out.push_str(&s[..i]);
            out.push_str(&s[i + 1..]);
            out
        }
        None => s.to_string(),
    }
}

/// A word's key without its apostrophes, so "I'm", "Im" and "I’m" agree.
fn bare_key(t: &Tok) -> String {
    t.key.chars().filter(|c| !matches!(c, '\'' | '’')).collect()
}

/// Whether an English "like" with no comma against it is filler, read from the
/// words either side. People say it while they think, without pausing, so a
/// model writes no comma, and a comma rule alone leaves nearly all of it.
///
/// So it GOES unless the words around it show it means something. It STAYS:
///   - as the verb: "I like", "you'd like", "they really like", "don't like";
///   - as a comparison: "looks like", "feel like", "something like", "just
///     like", and before what is being compared ("it was like a dream",
///     "people like him");
///   - in "like I said", "like what", "like this." / "like that." at the end;
///   - at the very end after "it": "what is it like?".
/// It goes before a number or an intensifier ("to like 15 seconds", "like
/// really"), before "you know" / "I mean", after a linking word ("and like",
/// "bro, like"), and wherever none of the above holds ("I want like to").
fn like_is_filler(prev: Option<&Tok>, like: &Tok, rest: &[Tok]) -> bool {
    const VERB_AFTER: &[&str] = &[
        "i", "you", "we", "they", "who", "people", "everyone", "everybody", "someone",
        "somebody", "anyone", "anybody", "nobody", "guys", "kids", "would", "id", "youd", "wed",
        "theyd", "hed", "shed", "could", "might", "will", "may", "should", "must", "do", "does",
        "did", "dont", "doesnt", "didnt", "cant", "wont", "not", "really", "also", "still",
        "always", "never", "totally",
    ];
    const COMPARISON_AFTER: &[&str] = &[
        "look", "looks", "looked", "looking", "sound", "sounds", "sounded", "feel", "feels",
        "felt", "feeling", "seem", "seems", "seemed", "smell", "smells", "taste", "tastes", "act",
        "acts", "acted", "something", "nothing", "anything", "everything", "more", "less",
        "much", "exactly", "just", "kind", "sort", "the", "a", "things", "stuff", "what",
        "alike", "unlike",
    ];
    const LINKING: &[&str] = &[
        "and", "but", "so", "or", "then", "when", "because", "cause", "cuz", "if", "where", "um",
        "uh", "yeah", "oh", "okay", "ok", "well", "bro", "man", "dude", "now",
    ];
    const COMPARED_TO: &[&str] = &[
        "a", "an", "the", "his", "her", "my", "your", "our", "their", "him", "me", "us", "them",
        "you", "it", "someone", "somebody", "something", "everyone", "how", "what",
    ];
    const INTENSIFIER: &[&str] = &[
        "really", "so", "very", "totally", "super", "literally", "actually", "kinda", "pretty",
        "almost", "about", "around", "one", "two", "three", "four", "five", "six", "seven",
        "eight", "nine", "ten", "twenty", "thirty", "fifty", "hundred", "thousand", "half",
    ];

    if !like.pre.is_empty() {
        return false;
    }
    let next = rest.first();
    let after = next.map(bare_key).unwrap_or_default();
    let second = rest.get(1).map(bare_key).unwrap_or_default();
    let ends = next.is_none() || like.post.chars().any(is_terminator);
    let next_ends = next.map_or(true, |n| n.post.chars().any(is_terminator)) && rest.len() >= 1;
    let numberish = INTENSIFIER.contains(&after.as_str())
        || after.chars().next().is_some_and(|c| c.is_ascii_digit());
    let you_know = next.is_some_and(|n| n.post.is_empty())
        && matches!(format!("{after} {second}").as_str(), "you know" | "i mean");

    // "like this." / "like that." / "like what": the way something is done.
    if !ends && (after == "what" || ((after == "this" || after == "that") && (rest.len() == 1 || next_ends))) {
        return false;
    }

    let start = prev.map_or(true, |p| p.post.chars().any(is_terminator));
    if start {
        // "Like I said", and a one-word "Like." that answers something.
        let said = matches!(second.as_str(), "said" | "say" | "mentioned" | "told");
        if ends || (matches!(after.as_str(), "i" | "you" | "we" | "he" | "she" | "they") && said) {
            return false;
        }
        return true;
    }
    let prev = prev.unwrap();
    // Some other mark against the word in front — a colon, a quote — is not
    // the speaker thinking out loud.
    let comma_before = prev.post == ",";
    if !prev.post.is_empty() && !comma_before {
        return false;
    }
    let before = bare_key(prev);
    if !comma_before && VERB_AFTER.contains(&before.as_str()) {
        return false;
    }
    if numberish || you_know {
        return true;
    }
    if !comma_before && before == "to" {
        return false;
    }
    if !comma_before && COMPARISON_AFTER.contains(&before.as_str()) {
        return false;
    }
    if ends {
        return before != "it";
    }
    if comma_before || LINKING.contains(&before.as_str()) {
        return true;
    }
    !COMPARED_TO.contains(&after.as_str())
}

/// Remove hesitation fillers from an already-tokenised utterance.
///
/// Walks left to right; at each position it tries the longest phrase first, so
/// "you know" is recognised before "you" would have to be.
fn strip_fillers(mut toks: Vec<Tok>, rules: &[FillerRule]) -> (Vec<Tok>, bool) {
    // Indices rather than a second vector of tokens: `prev` in the TypeScript
    // is a REFERENCE into the same objects the walker is still mutating, and an
    // index is the only way to say that in Rust without cloning and losing the
    // aliasing that the comma repairs depend on.
    let mut kept: Vec<usize> = Vec::new();
    let mut sentence_start = true;
    let mut removed = false;
    let mut i = 0usize;

    while i < toks.len() {
        let mut did_remove = false;

        for width in [3usize, 2, 1] {
            if i + width > toks.len() {
                continue;
            }
            // A phrase cannot straddle punctuation: "you, know" is not
            // "you know".
            let mut contiguous = true;
            for k in i..i + width - 1 {
                if !toks[k].post.is_empty() {
                    contiguous = false;
                    break;
                }
            }
            if !contiguous {
                continue;
            }

            let key = toks[i..i + width]
                .iter()
                .map(|t| t.key.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if key.is_empty() {
                continue;
            }
            let fi = i;
            let li = i + width - 1;
            let shouty_first = toks[fi].shouty;
            let Some(matched) = rules.iter().copied().find(|r| {
                r.words == width
                    && r.test.matches(&key)
                    && !(r.mode == Mode::Always && shouty_first)
            }) else {
                continue;
            };

            let prev = kept.last().copied();
            let is_last = i + width >= toks.len();
            // Evidence. A comma against the token is the model telling us the
            // speaker paused there; the utterance's own edges are NOT evidence,
            // because the recorder cuts on silence and a one-word answer is all
            // edges.
            let left_comma = toks[fi].pre.contains(',')
                || prev.map_or(false, |p| toks[p].post.contains(','));
            let right_comma = toks[li].post.contains(',');
            let bracketed = left_comma && right_comma;
            let opens_with_comma = sentence_start && right_comma;
            let closes_with_comma = left_comma && is_last;

            if matched.mode == Mode::Delimited
                && !(bracketed || opens_with_comma || closes_with_comma)
            {
                continue;
            }
            if matched.mode == Mode::Like
                && !(bracketed || opens_with_comma || closes_with_comma)
                && !like_is_filler(prev.map(|p| &toks[p]), &toks[fi], &toks[fi + 1..])
            {
                continue;
            }
            if matched.mode == Mode::Initial && !opens_with_comma {
                continue;
            }

            // Take out only the commas that were there FOR the filler.
            //
            // Bracketed, both go: they marked an interruption, and a comma left
            // behind ("I was, thinking") reads worse than the filler did. This
            // does cost the occasional comma that was also doing grammatical
            // work — "Marko, ovaj, dodaj mi to" loses the vocative comma — and
            // that is the accepted trade: a missing comma reads as informal, a
            // stray one reads as broken.
            //
            // One-sided, only that side goes. "Kupio sam hleb, uh mleko i jaja"
            // keeps its list comma, because that comma was separating hleb from
            // mleko and has nothing to do with the "uh" that landed next to it.
            if bracketed || closes_with_comma {
                if toks[fi].pre.contains(',') {
                    let fixed = drop_comma(&toks[fi].pre);
                    toks[fi].pre = fixed;
                } else if let Some(p) = prev {
                    let fixed = drop_comma(&toks[p].post);
                    toks[p].post = fixed;
                }
            }
            if bracketed || opens_with_comma {
                let fixed = drop_comma(&toks[li].post);
                toks[li].post = fixed;
            }

            // A full stop or question mark the filler was carrying belongs to
            // the sentence, so it moves back onto the word in front — unless
            // that word already ends one, which is how "It works. Um." used to
            // become "It works..".
            let trailing: String = toks[li].post.chars().filter(|c| *c != ',').collect();
            if !trailing.is_empty() {
                if let Some(p) = prev {
                    if !toks[p].post.chars().any(is_terminator) {
                        toks[p].post.push_str(&trailing);
                    }
                }
            }

            // Whatever comes next now opens the sentence.
            if sentence_start && i + width < toks.len() {
                toks[i + width].capitalise = true;
            }

            i += width;
            did_remove = true;
            removed = true;
            break;
        }

        if did_remove {
            continue;
        }

        let tok = &mut toks[i];
        // Only a plain lower-case word is re-capitalised. "iPhone" and "npm"
        // carry their own casing and inventing a capital for them is a
        // different word.
        if tok.capitalise
            && !tok.word.is_empty()
            && !tok.shouty
            && tok.word == tok.word.to_lowercase()
        {
            let mut cs = tok.word.chars();
            let head: String = match cs.next() {
                Some(first) => first.to_uppercase().collect(),
                None => String::new(),
            };
            let rest: String = cs.collect();
            tok.word = head + &rest;
        }
        sentence_start = tok.post.chars().any(is_terminator);
        kept.push(i);
        i += 1;
    }

    let mut keep = vec![false; toks.len()];
    for k in &kept {
        keep[*k] = true;
    }
    let out: Vec<Tok> = toks
        .into_iter()
        .zip(keep)
        .filter(|(_, k)| *k)
        .map(|(t, _)| t)
        .collect();
    (out, removed)
}

// ─── The stuck decoder ───────────────────────────────────────────────────────

/// `text.split(/(\s+)/)` — the separators are kept, so spacing survives the
/// round trip. Always an odd number of pieces, alternating word and separator,
/// with a possibly-empty word at each end.
fn split_keeping_separators(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if is_js_space(c) {
            let mut sep = String::new();
            sep.push(c);
            while let Some(&n) = chars.peek() {
                if is_js_space(n) {
                    sep.push(n);
                    chars.next();
                } else {
                    break;
                }
            }
            out.push(std::mem::take(&mut cur));
            out.push(sep);
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// True for the pieces `!part.trim()` is false-y for: whitespace, or empty.
fn is_blank(part: &str) -> bool {
    part.chars().all(is_js_space)
}

/// Collapse a stuck decoder. Transcription models occasionally loop on a token
/// ("je je je je je") when the audio ends on noise or a held vowel — never
/// something the speaker said, so any run of the same word is capped at two.
/// Two in a row ("vrlo vrlo dobro") is ordinary emphasis and is left alone.
///
/// Numbers are exempt. "064 555 5123" dictated digit by digit is a run of four
/// fives that the speaker absolutely did say, and capping it hands somebody a
/// phone number that does not work.
fn collapse_repeats(text: &str) -> String {
    let parts = split_keeping_separators(text);
    let mut out: Vec<String> = Vec::new();
    let mut run_key = String::new();
    let mut run_len = 0u32;

    for part in parts {
        if is_blank(&part) {
            out.push(part);
            continue;
        }
        let lower = part.to_lowercase();
        let key = lower.trim_end_matches(|c: char| is_common_punct(c)).to_string();
        // `/^\d+$/` without the `u` flag is ASCII digits and nothing else.
        if !key.is_empty() && key.chars().all(|c| c.is_ascii_digit()) {
            run_key.clear();
            run_len = 0;
            out.push(part);
            continue;
        }
        if !key.is_empty() && key == run_key {
            run_len += 1;
            if run_len >= 3 {
                // Drop this word and the whitespace that introduced it — but
                // keep the punctuation it was carrying, or "Ne, ne, ne." loses
                // its full stop.
                let tail: String = part.chars().skip(key.chars().count()).collect();
                if out.last().map_or(false, |l| is_blank(l)) {
                    out.pop();
                }
                if !tail.is_empty() {
                    for k in (0..out.len()).rev() {
                        if !is_blank(&out[k]) {
                            // `/[.,!?;:…]*$/` with no `g`: the earliest place
                            // that can match is the start of the trailing
                            // punctuation run, so this replaces exactly that
                            // run — an empty one when there is none.
                            let replaced = {
                                let base =
                                    out[k].trim_end_matches(|c: char| is_common_punct(c));
                                format!("{base}{tail}")
                            };
                            out[k] = replaced;
                            break;
                        }
                    }
                }
                continue;
            }
        } else {
            run_key = key.clone();
            run_len = 1;
        }
        out.push(part);
    }
    out.concat()
}

// ─── Punctuation ─────────────────────────────────────────────────────────────

/// Strip the punctuation the model produced, for people who want bare words —
/// without shredding the numbers inside the sentence. "U 10:30 imam sastanak"
/// is a time, and "3.14" is a number; a full stop between two digits is not the
/// end of anything. Which marks go is `strips_at`.
fn strip_punctuation(text: &str) -> String {
    let ch: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < ch.len() {
        if !strips_at(&ch, i) {
            out.push(ch[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < ch.len() && strips_at(&ch, i) {
            i += 1;
        }
        // `text[offset - 1]` at offset 0 is `undefined` in JavaScript, and so is
        // a read past the end; both fall through the `\d` test as "not a digit".
        let before = if start > 0 { Some(ch[start - 1]) } else { None };
        let after = ch.get(i).copied();
        let keep = i - start == 1
            && matches!(ch[start], '.' | ',' | ':')
            && before.map_or(false, |c| c.is_ascii_digit())
            && after.map_or(false, |c| c.is_ascii_digit());
        out.push(if keep { ch[start] } else { ' ' });
    }
    out
}

/// `/[^\S\n]+/g` → `' '`. Collapse runs of spaces and tabs but never newlines:
/// a model that returned two lines meant two lines.
fn collapse_inline_whitespace(s: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in s.chars() {
        if is_js_space(c) && c != '\n' {
            if !in_run {
                out.push(' ');
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out
}

/// `/\n{3,}/g` → `"\n\n"`.
fn collapse_blank_lines(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < ch.len() {
        if ch[i] == '\n' {
            let start = i;
            while i < ch.len() && ch[i] == '\n' {
                i += 1;
            }
            let n = i - start;
            if n >= 3 {
                out.push_str("\n\n");
            } else {
                for _ in 0..n {
                    out.push('\n');
                }
            }
            continue;
        }
        out.push(ch[i]);
        i += 1;
    }
    out
}

/// `/,(\s*,)+/g` → `','`. ",," and ", ," from two removals that met in the
/// middle. The `\s` here is JavaScript's, newlines included, so a comma at the
/// end of one line and a comma at the start of the next collapse together the
/// same way the TypeScript collapses them.
fn collapse_comma_runs(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < ch.len() {
        if ch[i] == ',' {
            // Each repetition is `\s*,`. A greedy whitespace run followed by a
            // required comma has nothing to backtrack into — if the character
            // after the run is not a comma, no shorter run helps — so one
            // forward pass is exact.
            let mut j = i + 1;
            let mut end = i;
            loop {
                let mut k = j;
                while k < ch.len() && is_js_space(ch[k]) {
                    k += 1;
                }
                if k < ch.len() && ch[k] == ',' {
                    end = k + 1;
                    j = k + 1;
                } else {
                    break;
                }
            }
            if end > i {
                out.push(',');
                i = end;
                continue;
            }
        }
        out.push(ch[i]);
        i += 1;
    }
    out
}

/// `/[^\S\n]+([.,!?;:…])/g` → `'$1'`. No space before punctuation. Always
/// applied — nobody wants " .".
fn drop_space_before_punctuation(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < ch.len() {
        if is_js_space(ch[i]) && ch[i] != '\n' {
            let start = i;
            while i < ch.len() && is_js_space(ch[i]) && ch[i] != '\n' {
                i += 1;
            }
            if i < ch.len() && is_common_punct(ch[i]) {
                continue; // the run goes, the punctuation stays
            }
            for k in start..i {
                out.push(ch[k]);
            }
            continue;
        }
        out.push(ch[i]);
        i += 1;
    }
    out
}

/// `/,+([.!?…])/g` → `'$1'`. A comma the sentence no longer needs, sitting
/// against its full stop.
fn drop_comma_before_terminator(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < ch.len() {
        if ch[i] == ',' {
            let start = i;
            while i < ch.len() && ch[i] == ',' {
                i += 1;
            }
            if i < ch.len() && is_terminator(ch[i]) {
                continue; // the commas go, the terminator stays
            }
            for k in start..i {
                out.push(ch[k]);
            }
            continue;
        }
        out.push(ch[i]);
        i += 1;
    }
    out
}

/// `/^[\s,;:.!?…]+/` → `''`. Nothing may open with punctuation. An utterance
/// that starts ", I think" is the signature of the old filler remover. The
/// hyphen is deliberately not in this class: "-5 degrees" is a temperature.
fn strip_leading_punctuation(s: &str) -> String {
    s.trim_start_matches(|c: char| {
        is_js_space(c) || matches!(c, ',' | ';' | ':' | '.' | '!' | '?' | '…')
    })
    .to_string()
}

/// `/[,;:]\s*$/` → `''`, and not global: ONE separator comes off, the one the
/// utterance ends on. "Kada završim posao,," keeps a comma, which is what the
/// TypeScript does and is not worth being cleverer than.
fn strip_trailing_separator(s: &str) -> String {
    let ch: Vec<char> = s.chars().collect();
    for p in 0..ch.len() {
        if matches!(ch[p], ',' | ';' | ':') && ch[p + 1..].iter().all(|c| is_js_space(*c)) {
            return ch[..p].iter().collect();
        }
    }
    s.to_string()
}

/// `String.prototype.trim()`, over JavaScript's whitespace set.
fn js_trim(s: &str) -> String {
    s.trim_matches(|c: char| is_js_space(c)).to_string()
}

/// Put the punctuation back in a state a person would have typed.
///
/// `edited` says whether anything was actually removed above. When nothing was,
/// the only repairs applied are the ones that are true of any transcript — a
/// transcript that legitimately ends in a colon keeps it.
fn repair_punctuation(text: &str, edited: bool) -> String {
    let mut t = collapse_inline_whitespace(text);
    t = collapse_blank_lines(&t);
    t = collapse_comma_runs(&t);
    t = drop_space_before_punctuation(&t);
    if edited {
        t = drop_comma_before_terminator(&t);
        t = strip_leading_punctuation(&t);
        t = strip_trailing_separator(&t);
    }
    js_trim(&t)
}

/// Take out every ellipsis — "...", a longer run of dots, or "…" / "……" —
/// the mark a model writes where the speaker paused. Two dots are left alone
/// and so is one, so "3.5" and "v1.2" never change.
///
/// Where the sentence carries on ("I was... going") the mark simply goes.
/// Where it ended there — the end of the utterance, or a capital letter next —
/// it becomes the full stop it stood for ("Wait... So" → "Wait. So"), "。"
/// after Chinese. Directly before another terminator ("really...?") that
/// terminator is enough.
fn drop_ellipses(text: &str) -> (String, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut removed = false;
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        let mut dots = 0;
        let mut has_glyph = false;
        while j < chars.len() && matches!(chars[j], '.' | '…') {
            if chars[j] == '…' { has_glyph = true; } else { dots += 1; }
            j += 1;
        }
        if j == i {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if !has_glyph && dots < 3 {
            out.extend(&chars[i..j]);
            i = j;
            continue;
        }
        removed = true;
        let next = chars[j..].iter().find(|c| !is_js_space(**c));
        let ends_sentence = match next {
            None => true,
            Some(c) if matches!(c, '!' | '?' | '！' | '？' | '。') => false,
            Some(c) => c.is_uppercase(),
        };
        if ends_sentence {
            let prev = out.chars().rev().find(|c| !is_js_space(*c));
            out.push(if prev.is_some_and(is_han) { '。' } else { '.' });
        } else if next.is_some_and(|c| !c.is_whitespace())
            && chars.get(j).is_some_and(|c| !is_js_space(*c))
            && out.chars().last().is_some_and(|c| !is_js_space(c))
            && !chars[j].is_ascii_punctuation()
            && !is_han(chars[j])
        {
            // "word...word" with no space either side: keep them two words.
            out.push(' ');
        }
        i = j;
    }
    (out, removed)
}

// ─── The whole of it ─────────────────────────────────────────────────────────

/// Apply the enabled cleanups to one utterance. Returns trimmed text (may be
/// empty if it was pure filler — the caller must not output an empty string,
/// and an empty string is exactly what "they said nothing" should look like).
///
/// The TypeScript opens with `text || ''`, which absorbs a caller that passes
/// `undefined`. Rust's type does that at the call site instead: there is no
/// `undefined` to absorb, and an absent transcript reaches here as `""`, which
/// takes the same path.
pub fn process_transcript(text: &str, o: ProcessOpts) -> String {
    process_transcript_with(text, o, true, &[])
}

/// The person's own filler words, ready to match: each a run of word keys.
/// Split on commas and new lines; a phrase is up to four words.
fn custom_phrases(words: &[String]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = words
        .iter()
        .flat_map(|w| w.split([',', '\n']))
        .map(|p| tokenise(p).into_iter().map(|t| t.key).filter(|k| !k.is_empty()).collect::<Vec<_>>())
        .filter(|p| !p.is_empty() && p.len() <= 4)
        .collect();
    // Longest first, so "you know" is found before a listed "you" would be.
    out.sort_by(|a, b| b.len().cmp(&a.len()));
    out.dedup();
    out
}

/// Take out every one of the person's own filler words, wherever it stands.
/// They chose these words, so no comma has to prove anything: what is on the
/// list goes.
fn strip_custom(toks: Vec<Tok>, phrases: &[Vec<String>]) -> (Vec<Tok>, bool) {
    let mut kept: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut removed = false;
    let mut capitalise_next = false;
    let mut i = 0;
    while i < toks.len() {
        let hit = phrases.iter().find(|p| {
            i + p.len() <= toks.len()
                && p.iter().enumerate().all(|(k, key)| toks[i + k].key == *key)
                // A phrase cannot straddle punctuation.
                && (i..i + p.len() - 1).all(|k| toks[k].post.is_empty())
        });
        if let Some(p) = hit {
            let first = &toks[i];
            let last = &toks[i + p.len() - 1];
            let at_start = kept.last().map_or(true, |t| t.post.chars().any(is_terminator));
            if let Some(prev) = kept.last_mut() {
                if prev.post.ends_with(',') && last.post.contains(',') {
                    // ", um," — both commas were there for it.
                    prev.post.pop();
                } else if !prev.post.chars().any(is_terminator) {
                    // A full stop it carried belongs to the sentence.
                    prev.post.push_str(&last.post.replace(',', ""));
                }
            }
            if at_start && first.word.chars().next().is_some_and(char::is_uppercase) {
                capitalise_next = true;
            }
            i += p.len();
            removed = true;
            continue;
        }
        let mut t = toks[i].clone();
        if capitalise_next && t.word == t.word.to_lowercase() {
            let mut cs = t.word.chars();
            if let Some(f) = cs.next() {
                t.word = f.to_uppercase().collect::<String>() + cs.as_str();
            }
        }
        capitalise_next = false;
        kept.push(t);
        i += 1;
    }
    (kept, removed)
}

/// `process_transcript`, with the person's choices about filler words: whether
/// the built-in lists apply, and their own words, which always go.
pub fn process_transcript_with(text: &str, o: ProcessOpts, stock: bool, custom: &[String]) -> String {
    let mut t = collapse_repeats(text);
    let mut edited = false;

    // Chinese first, on the raw string: the token pass below cannot reach it,
    // and doing it here means the two never argue over the same characters.
    // 'zh' explicitly, and the auto-detect set too — somebody dictating Chinese
    // with the language left unset gets the same treatment.
    if o.remove_fillers
        && stock
        && matches!(o.language, Some(Lang::Zh) | None)
        && t.chars().any(is_han)
    {
        let (cleaned, removed) = strip_zh_fillers(&t);
        if removed {
            edited = true;
            t = cleaned;
        }
    }

    let phrases = if o.remove_fillers { custom_phrases(custom) } else { Vec::new() };
    if !phrases.is_empty() && !js_trim(&t).is_empty() {
        let (kept, removed) = strip_custom(tokenise(&t), &phrases);
        if removed {
            edited = true;
            t = kept
                .iter()
                .map(|tok| format!("{}{}{}", tok.pre, tok.word, tok.post))
                .collect::<Vec<_>>()
                .join(" ");
        }
    }

    if o.remove_fillers && stock && !js_trim(&t).is_empty() {
        let (kept, removed) = strip_fillers(tokenise(&t), &rules_for(o.language));
        if removed {
            edited = true;
            t = kept
                .iter()
                .map(|tok| format!("{}{}{}", tok.pre, tok.word, tok.post))
                .collect::<Vec<_>>()
                .join(" ");
            // Lifting the fillers out of "je, ovaj, je, ovaj, je" leaves behind
            // the very stutter the collapser exists to cap, and it has already
            // run.
            t = collapse_repeats(&t);
        }
    }

    // The trailing-off "..." is the written form of a hesitation, so it goes
    // with the rest of them.
    if o.remove_fillers && stock {
        let (cleaned, removed) = drop_ellipses(&t);
        if removed {
            edited = true;
            t = cleaned;
        }
    }

    // "Keep punctuation" OFF → strip punctuation for users who want raw words.
    // Deliberately after filler removal, which needs the commas to read.
    if !o.auto_punctuation {
        t = strip_punctuation(&t);
        edited = true;
    }

    t = repair_punctuation(&t, edited);

    // Never hand back something with no words in it. A lone full stop typed
    // into somebody's document is worse than silence, and silence is what
    // happened.
    if !t.chars().any(is_alnum) {
        return String::new();
    }
    t
}

// ─── The person's own words ──────────────────────────────────────────────────
//
// The word list in Settings is shown to the models that take a prompt, and it
// helps — but a model that heard "SpaleVoice" may still write "Spale Voice",
// "spale voice" or "spalevoice", and the local models that take no prompt at
// all (Parakeet, Cohere) never saw the list. So after every transcription the
// list is applied once more, as spelling: a run of words that is a listed term
// once case, Serbian diacritics, spaces and hyphens are set aside is written
// the way the person wrote the term.
//
// It is deliberately timid, because a wrong "correction" is worse than none:
//
//   • nothing is ever matched by sound or by similarity — only by the same
//     letters, so "Kubernetesa" (an inflected form) is left alone;
//   • a lone word that differs from a term ONLY by case is changed only when
//     the term's case is the point of it: "GitHub", "iOS", "SQL", "AI4", or a
//     capitalised name of four letters or more ("marko" → "Marko"). A term
//     written all in lowercase never lowercases a sentence's first word, and a
//     two-letter acronym never turns "it" into "IT";
//   • words are joined into a term only when the term is six letters or more —
//     "a na" is never the name "Ana".

/// A listed term, ready to be matched.
struct Term {
    text: String,
    key: String,
    words: usize,
}

/// Lowercase, Serbian diacritics folded, and only letters and digits kept:
/// "Spale-Voice", "spale voice" and "SPALEVOICE" all become "spalevoice".
fn squash(s: &str) -> String {
    normalise_key(s).chars().filter(|c| c.is_alphanumeric()).collect()
}

fn vocabulary_terms(vocabulary: &str) -> Vec<Term> {
    vocabulary
        .split(|c| c == ',' || c == '\n' || c == ';')
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.chars().count() <= 60)
        .take(200)
        .filter_map(|t| {
            let key = squash(t);
            (key.chars().count() >= 3).then(|| Term {
                text: t.to_string(),
                key,
                words: t.split_whitespace().count(),
            })
        })
        .collect()
}

/// Is a one-word, case-only difference worth acting on for this term?
fn case_is_the_point(term: &str, original: &str) -> bool {
    let mut chars = term.chars();
    let Some(first) = chars.next() else { return false };
    let rest: Vec<char> = chars.collect();
    let letters = term.chars().filter(|c| c.is_alphabetic()).count();
    if term.chars().any(|c| c.is_ascii_digit()) && term.chars().any(char::is_uppercase) {
        return true; // "AI4", "GPT5"
    }
    if term.chars().all(|c| !c.is_lowercase()) && letters >= 3 {
        return true; // "SQL", "AWS" — never "IT"
    }
    if rest.iter().any(|c| c.is_uppercase()) {
        return true; // "GitHub", "iOS", "SpaleVoice"
    }
    // A capitalised name: only lifts a lowercase word, never the reverse.
    first.is_uppercase()
        && letters >= 4
        && original.chars().next().is_some_and(char::is_lowercase)
}

pub fn apply_vocabulary(text: &str, vocabulary: &str) -> String {
    let terms = vocabulary_terms(vocabulary);
    if terms.is_empty() || text.is_empty() {
        return text.to_string();
    }

    // Word spans as byte ranges: runs of letters and digits.
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() {
            start.get_or_insert(i);
        } else if let Some(s) = start.take() {
            spans.push((s, i));
        }
    }
    if let Some(s) = start {
        spans.push((s, text.len()));
    }

    // Two words may be read as one term only across a space or a hyphen.
    let joinable = |a: usize, b: usize| {
        let gap = &text[spans[a].1..spans[b].0];
        !gap.is_empty() && gap.chars().count() <= 2 && gap.chars().all(|c| c == ' ' || c == '-')
    };

    const LONGEST: usize = 4;
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < spans.len() {
        let mut matched = None;
        'len: for len in (1..=LONGEST.min(spans.len() - i)).rev() {
            if (i..i + len - 1).any(|k| !joinable(k, k + 1)) {
                continue;
            }
            let key: String = (i..i + len).map(|k| squash(&text[spans[k].0..spans[k].1])).collect();
            for term in &terms {
                if term.key != key {
                    continue;
                }
                let original = &text[spans[i].0..spans[i + len - 1].1];
                if original == term.text {
                    matched = Some((len, None));
                    break 'len;
                }
                let joins = len > term.words;
                let case_only = original.to_lowercase() == term.text.to_lowercase();
                let ok = if joins {
                    term.key.chars().count() >= 6
                } else if len == 1 && case_only {
                    case_is_the_point(&term.text, original)
                } else {
                    term.key.chars().count() >= 4
                };
                if ok {
                    matched = Some((len, Some(term.text.as_str())));
                    break 'len;
                }
            }
        }
        match matched {
            Some((len, replacement)) => {
                if let Some(r) = replacement {
                    out.push_str(&text[copied..spans[i].0]);
                    out.push_str(r);
                    copied = spans[i + len - 1].1;
                }
                i += len;
            }
            None => i += 1,
        }
    }
    out.push_str(&text[copied..]);
    out
}

// ─── Tests ───────────────────────────────────────────────────────────────────
//
// These are `scripts/test-text-processing.mjs`, case for case. They are here
// because filler removal is the one piece of the pipeline that edits a person's
// words after the model got them right. Every case below was a real defect in
// the regex this replaced, or a real word that regex ate — which makes them the
// specification, not a smoke test: where this port and one of them disagree,
// the port is wrong.

#[cfg(test)]
mod tests {
    use super::*;

    fn on(language: &str) -> ProcessOpts {
        ProcessOpts {
            remove_fillers: true,
            auto_punctuation: true,
            language: Lang::from_wire(language),
        }
    }

    fn off(language: &str) -> ProcessOpts {
        ProcessOpts {
            remove_fillers: false,
            auto_punctuation: true,
            language: Lang::from_wire(language),
        }
    }

    fn bare(language: &str) -> ProcessOpts {
        ProcessOpts {
            remove_fillers: false,
            auto_punctuation: false,
            language: Lang::from_wire(language),
        }
    }

    fn p(text: &str, o: ProcessOpts) -> String {
        process_transcript(text, o)
    }

    // ── Real words the old regex destroyed ──────────────────────────────────

    #[test]
    fn serbian_um_is_a_noun_not_a_hesitation() {
        assert_eq!(p("Zdrav um u zdravom telu.", on("sr")), "Zdrav um u zdravom telu.");
    }

    #[test]
    fn serbian_ovaj_keeps_its_sentence() {
        assert_eq!(p("Ovaj čovek je došao juče.", on("sr")), "Ovaj čovek je došao juče.");
    }

    #[test]
    fn mhm_means_yes_and_survives() {
        assert_eq!(p("Mhm, slažem se.", on("sr")), "Mhm, slažem se.");
    }

    #[test]
    fn an_ellipsis_goes_with_the_fillers() {
        assert_eq!(p("I was... going home.", on("en")), "I was going home.");
        assert_eq!(p("I was thinking...", on("en")), "I was thinking.");
        assert_eq!(p("Wait... So then we left.", on("en")), "Wait. So then we left.");
        assert_eq!(p("Ja sam… mislio da…", on("sr")), "Ja sam mislio da.");
        assert_eq!(p("Really...?", on("en")), "Really?");
        assert_eq!(p("...and then we left.", on("en")), "and then we left.");
        assert_eq!(p("so...yes", on("en")), "so yes");
        assert_eq!(p("Hmm... OK.", on("en")), "OK.");
        assert_eq!(p("我想……然后走了", on("zh")), "我想然后走了");
    }

    #[test]
    fn like_said_without_a_pause_still_goes() {
        assert_eq!(p("And like we went home.", on("en")), "And we went home.");
        assert_eq!(p("It was like so big.", on("en")), "It was so big.");
        assert_eq!(p("It takes like five minutes.", on("en")), "It takes five minutes.");
        assert_eq!(p("I was like really tired.", on("en")), "I was really tired.");
        assert_eq!(p("But when like you know like.", on("en")), "But when you know.");
        assert_eq!(p("It's like so good.", on("en")), "It's so good.");
        assert_eq!(p("I want like to show me like recommended comments.", on("en")), "I want to show me recommended comments.");
        assert_eq!(p("Make it to like 15 seconds.", on("en")), "Make it to 15 seconds.");
        assert_eq!(p("Bro, like this voice is bad.", on("en")), "Bro, this voice is bad.");
        assert_eq!(p("Better idea, like make me a video.", on("en")), "Better idea, make me a video.");
        assert_eq!(p("I can see like those two.", on("en")), "I can see those two.");
        assert_eq!(p("Like we went home.", on("en")), "We went home.");
        // Auto-detect reads it the same way.
        assert_eq!(p("And like we went home.", on("sr-en")), "And we went home.");
    }

    #[test]
    fn like_that_means_something_stays() {
        for kept in [
            "I like it.",
            "He likes something.",
            "They really like dogs.",
            "I would like a coffee.",
            "It looks like rain.",
            "Something like that.",
            "It was like a dream.",
            "Like I said, it works.",
            "Do whatever you like.",
            "What does it look like?",
            "People like him.",
            "Just like you.",
            "I feel like it works.",
            "Like what?",
            "Do it like this.",
            "Would you like some tea?",
            "What is it like?",
            "I don't like it.",
        ] {
            assert_eq!(p(kept, on("en")), kept);
        }
        assert_eq!(p("And like we went home.", off("en")), "And like we went home.");
    }

    fn own(text: &str, stock: bool, words: &[&str]) -> String {
        let w: Vec<String> = words.iter().map(|s| s.to_string()).collect();
        process_transcript_with(text, on("en"), stock, &w)
    }

    #[test]
    fn the_persons_own_filler_words_go_wherever_they_stand() {
        assert_eq!(own("We basically went home.", true, &["basically"]), "We went home.");
        assert_eq!(own("So we went, right, and stayed.", true, &["right"]), "So we went and stayed.");
        assert_eq!(own("Okay so we left.", true, &["okay so"]), "We left.");
        assert_eq!(own("It works, ono, fine.", true, &["ono"]), "It works fine.");
        assert_eq!(own("It works right", true, &["right"]), "It works");
        // A comma-separated list in one entry, and case does not matter.
        assert_eq!(own("Basically, Literally done.", true, &["basically, literally"]), "Done.");
        // A word that only contains a listed one is left alone.
        assert_eq!(own("Brighten it.", true, &["right"]), "Brighten it.");
    }

    #[test]
    fn the_built_in_list_can_be_switched_off() {
        assert_eq!(own("Uh, we went home.", false, &[]), "Uh, we went home.");
        assert_eq!(own("Uh, we basically went home.", false, &["basically"]), "Uh, we went home.");
        assert_eq!(own("Uh, we went home.", true, &[]), "We went home.");
    }

    #[test]
    fn dots_that_are_not_an_ellipsis_stay() {
        assert_eq!(p("Version 1.2 costs 3.5 dollars.", on("en")), "Version 1.2 costs 3.5 dollars.");
        assert_eq!(p("Wait.. what", on("en")), "Wait.. what");
    }

    #[test]
    fn an_ellipsis_stays_when_fillers_are_kept() {
        assert_eq!(p("I was... going home.", off("en")), "I was... going home.");
    }

    #[test]
    fn english_like_as_a_verb_is_left_alone() {
        assert_eq!(p("I like it a lot.", on("en")), "I like it a lot.");
    }

    #[test]
    fn actually_carrying_meaning_is_left_alone() {
        assert_eq!(p("It actually works now.", on("en")), "It actually works now.");
    }

    #[test]
    fn pa_mid_sentence_is_not_touched() {
        assert_eq!(p("Radio je pa je stao.", on("sr")), "Radio je pa je stao.");
    }

    #[test]
    fn auto_detect_keeps_the_serbian_reading_of_an_ambiguous_token() {
        // 'sr-en' must not let the English rule for "um" fire on a Serbian noun.
        assert_eq!(p("Njegov um je oštar.", on("sr-en")), "Njegov um je oštar.");
    }

    // ── Fillers that must go ────────────────────────────────────────────────

    #[test]
    fn unconditional_hesitation_sounds_are_removed_anywhere() {
        assert_eq!(p("I was uh going there.", on("en")), "I was going there.");
        assert_eq!(p("To je eee bilo tako.", on("sr")), "To je bilo tako.");
        assert_eq!(p("Hmm, ne znam.", on("sr")), "Ne znam.");
    }

    #[test]
    fn english_um_is_unconditional() {
        assert_eq!(p("I um think so.", on("en")), "I think so.");
    }

    #[test]
    fn serbian_umm_held_for_two_beats_is_hesitation() {
        assert_eq!(p("To je umm bilo dobro.", on("sr")), "To je bilo dobro.");
    }

    #[test]
    fn comma_delimited_discourse_fillers_go() {
        assert_eq!(p("It was, like, huge.", on("en")), "It was huge.");
        assert_eq!(
            p("It was big, you know, and heavy.", on("en")),
            "It was big and heavy."
        );
        assert_eq!(
            p("Znači, ovaj, treba to da uradimo.", on("sr")),
            "Treba to da uradimo."
        );
    }

    #[test]
    fn utterance_initial_pa_goes() {
        assert_eq!(p("Pa, mislim da jeste.", on("sr")), "Mislim da jeste.");
    }

    #[test]
    fn cyrillic_spelling_matches_the_same_rule() {
        // The key is folded to "znaci"; the text that survives is still Cyrillic,
        // because nothing but the key is ever folded.
        assert_eq!(p("Значи, треба то.", on("sr")), "Треба то.");
    }

    #[test]
    fn diacritic_less_spelling_matches_too() {
        assert_eq!(p("Znaci, ovaj, dobro je.", on("sr")), "Dobro je.");
    }

    // ── The wreckage the old regex left behind ──────────────────────────────

    #[test]
    fn no_leading_comma_after_a_sentence_initial_filler() {
        let out = p("Um, I think so.", on("en"));
        assert_eq!(out, "I think so.");
        assert!(!out.starts_with(','), "must not start with punctuation");
    }

    #[test]
    fn no_double_comma_where_a_filler_was_lifted_out() {
        let out = p("I was, um, thinking.", on("en"));
        assert_eq!(out, "I was thinking.");
        assert!(!out.contains(",,"), "must not contain a double comma");
        assert!(!out.contains(", ,"), "must not contain a double comma");
    }

    #[test]
    fn the_sentence_is_recapitalised_in_the_fillers_place() {
        assert_eq!(p("Uh, molim te sačekaj.", on("sr")), "Molim te sačekaj.");
    }

    #[test]
    fn a_full_stop_the_filler_was_carrying_moves_back_onto_the_sentence() {
        assert_eq!(p("I think so, um.", on("en")), "I think so.");
    }

    #[test]
    fn a_pure_filler_utterance_comes_back_empty_not_as_punctuation() {
        assert_eq!(p("Um.", on("en")), "");
        assert_eq!(p("Uh, um, uh.", on("en")), "");
        assert_eq!(p("Eee...", on("sr")), "");
    }

    #[test]
    fn output_never_consists_only_of_punctuation() {
        for input in ["...", " , ", "Hmm.", "Uh!", "…"] {
            let out = p(input, on("sr-en"));
            assert!(
                out.is_empty() || out.chars().any(is_alnum),
                "\"{input}\" -> \"{out}\""
            );
        }
    }

    // ── Everything the toggle is off for ────────────────────────────────────

    #[test]
    fn with_the_toggle_off_nothing_is_removed() {
        assert_eq!(
            p("Um, I think, like, so.", off("en")),
            "Um, I think, like, so."
        );
    }

    #[test]
    fn a_stuck_decoder_is_still_collapsed_with_the_toggle_off() {
        assert_eq!(p("je je je je je dobro", off("sr")), "je je dobro");
    }

    #[test]
    fn punctuation_stripping_still_works_and_leaves_no_orphans() {
        assert_eq!(p("Da, naravno, hvala.", bare("sr")), "Da naravno hvala");
    }

    #[test]
    fn empty_and_whitespace_input_are_safe() {
        assert_eq!(p("", on("sr")), "");
        assert_eq!(p("   ", on("sr")), "");
        // The TypeScript's third case passes `undefined`, which `text || ''`
        // turns into the empty string before anything else runs.
        assert_eq!(p("", on("sr")), "");
    }

    // ── Shape invariants ────────────────────────────────────────────────────

    #[test]
    fn no_leading_or_trailing_whitespace_ever() {
        let out = p("  uh   pa,  dobro je  ", on("sr"));
        assert_eq!(out, out.trim());
        assert!(!out.contains("  "), "no double spaces: {out:?}");
        assert_eq!(out, "Dobro je");
    }

    #[test]
    fn a_long_clean_sentence_is_returned_untouched() {
        let clean = "Danas sam završio sve što sam planirao, i sutra nastavljam dalje.";
        assert_eq!(p(clean, on("sr")), clean);
        assert_eq!(p(clean, on("sr-en")), clean);
    }

    #[test]
    fn english_clean_sentence_is_returned_untouched() {
        let clean = "The build finished, the tests passed, and the app starts normally.";
        assert_eq!(p(clean, on("en")), clean);
    }

    // ── A one-word answer is a whole utterance ──────────────────────────────
    // The recorder cuts on silence, so "Ovaj." arrives with an edge on both
    // sides. Reading those edges as "the speaker paused around it" made every
    // one of these come back empty: the app heard a word, agreed it was a word,
    // and typed nothing. A real comma is the only evidence that counts.

    #[test]
    fn a_one_word_utterance_that_happens_to_be_in_the_filler_list_survives() {
        for (word, lang) in [
            ("Ovaj.", "sr"),
            ("Ovaj?", "sr"),
            ("Onaj.", "sr"),
            ("Mislim.", "sr"),
            ("Kao.", "sr"),
            ("Pa.", "sr"),
            ("Eto.", "sr"),
            ("Znači.", "sr"),
            ("Like.", "en"),
            ("Actually.", "en"),
            ("Basically.", "en"),
            ("Literally!", "en"),
            ("Well.", "en"),
            ("So?", "en"),
        ] {
            assert_eq!(p(word, on(lang)), word, "{word} ({lang})");
        }
    }

    #[test]
    fn but_a_one_word_utterance_that_is_only_a_hesitation_sound_still_goes() {
        assert_eq!(p("Um.", on("en")), "");
        assert_eq!(p("Hmm.", on("sr")), "");
        assert_eq!(p("Eee.", on("sr")), "");
    }

    #[test]
    fn the_same_construct_behaves_the_same_wherever_the_speaker_breathed() {
        assert_eq!(p("Ovaj, idemo dalje.", on("sr")), "Idemo dalje.");
        assert_eq!(
            p("To je to. Ovaj, idemo dalje.", on("sr")),
            "To je to. Idemo dalje."
        );
        assert_eq!(p("Pa, idemo dalje.", on("sr")), "Idemo dalje.");
        assert_eq!(
            p("To je to. Pa, idemo dalje.", on("sr")),
            "To je to. Idemo dalje."
        );
    }

    // ── Punctuation the removal must not disturb ────────────────────────────

    #[test]
    fn a_filler_after_a_finished_sentence_does_not_double_its_full_stop() {
        assert_eq!(p("It works. Um.", on("en")), "It works.");
        assert_eq!(p("Done! Uh.", on("en")), "Done!");
        assert_eq!(p("Ready? Um.", on("en")), "Ready?");
        assert_eq!(p("Dobro je. Hmm.", on("sr")), "Dobro je.");
        assert_eq!(p("It works. Um. Really.", on("en")), "It works. Really.");
    }

    #[test]
    fn a_comma_doing_grammatical_work_is_not_eaten_by_the_filler_beside_it() {
        assert_eq!(
            p("Kupio sam hleb, uh mleko i jaja.", on("sr")),
            "Kupio sam hleb, mleko i jaja."
        );
        assert_eq!(
            p("I bought bread, uh milk and eggs.", on("en")),
            "I bought bread, milk and eggs."
        );
    }

    #[test]
    fn a_trailing_colon_or_semicolon_is_never_stripped_from_a_clean_transcript() {
        assert_eq!(p("Sastojci:", on("sr")), "Sastojci:");
        assert_eq!(p("Sastojci:", off("sr")), "Sastojci:");
        assert_eq!(p("const x = 5;", off("en")), "const x = 5;");
        assert_eq!(p("Kada završim posao,", on("sr")), "Kada završim posao,");
    }

    #[test]
    fn a_leading_minus_sign_is_not_punctuation_to_be_tidied_away() {
        assert_eq!(p("-5 degrees outside.", on("en")), "-5 degrees outside.");
        assert_eq!(p("-5 stepeni napolju.", on("sr")), "-5 stepeni napolju.");
    }

    #[test]
    fn newlines_survive() {
        assert_eq!(p("Line one.\nLine two.", on("en")), "Line one.\nLine two.");
    }

    // ── Words that only look like fillers ───────────────────────────────────

    #[test]
    fn serbian_so_is_salt_even_in_auto_detect() {
        assert_eq!(p("So, biber, ulje.", on("sr-en")), "So, biber, ulje.");
        assert_eq!(p("So.", on("sr-en")), "So.");
        assert_eq!(p("So.", on("sr")), "So.");
    }

    #[test]
    fn a_roman_numeral_is_not_a_held_letter() {
        assert_eq!(p("Chapter III is long.", on("en")), "Chapter III is long.");
        assert_eq!(p("Poglavlje III je dugo.", on("sr")), "Poglavlje III je dugo.");
    }

    #[test]
    fn interjections_that_carry_meaning_are_left_alone() {
        assert_eq!(p("Oh, no.", on("en")), "Oh, no.");
        assert_eq!(p("Ah, I see.", on("en")), "Ah, I see.");
        assert_eq!(p("Nice, huh?", on("en")), "Nice, huh?");
        assert_eq!(p("Eh, šta da radim.", on("sr")), "Eh, šta da radim.");
        assert_eq!(p("U stvari, to je tačno.", on("sr")), "U stvari, to je tačno.");
    }

    #[test]
    fn dictated_digits_are_never_collapsed_as_a_stuck_decoder() {
        assert_eq!(p("0 6 4 5 5 5 5 1 2 3", off("sr")), "0 6 4 5 5 5 5 1 2 3");
        assert_eq!(p("5 5 5", on("en")), "5 5 5");
    }

    #[test]
    fn collapsing_a_repeat_keeps_the_punctuation_it_was_carrying() {
        assert_eq!(p("Ne, ne, ne.", off("sr")), "Ne, ne.");
        assert_eq!(p("Hvala, hvala, hvala!", off("sr")), "Hvala, hvala!");
    }

    #[test]
    fn recapitalising_never_rewrites_a_word_that_carries_its_own_casing() {
        assert_eq!(p("Uh, iPhone is expensive.", on("en")), "iPhone is expensive.");
        assert_eq!(p("Ovaj, iPhone je skup.", on("sr")), "iPhone je skup.");
        assert_eq!(p("Uh, NASA said so.", on("en")), "NASA said so.");
    }

    #[test]
    fn a_word_with_no_casing_of_its_own_does_get_the_sentence_capital() {
        // The deliberate trade. An all-lowercase word is indistinguishable from
        // any other all-lowercase word, so "npm" takes the capital that "molim"
        // needs. Prose is what this app is used for, and a lowercase sentence
        // start is the defect people actually see; someone dictating shell
        // commands wants this toggle off anyway.
        assert_eq!(p("Uh, molim te sačekaj.", on("sr")), "Molim te sačekaj.");
        assert_eq!(p("Um, npm install works.", on("en")), "Npm install works.");
    }

    #[test]
    fn lifting_fillers_out_of_a_stutter_does_not_leave_a_new_stutter_behind() {
        assert_eq!(p("je, ovaj, je, ovaj, je.", on("sr")), "je je.");
    }

    // ── Stripping punctuation must not shred numbers ────────────────────────

    #[test]
    fn numbers_times_and_versions_survive_the_punctuation_strip() {
        assert_eq!(p("To je 3.14 tačno.", bare("sr")), "To je 3.14 tačno");
        assert_eq!(p("U 10:30 imam sastanak.", bare("sr")), "U 10:30 imam sastanak");
        assert_eq!(p("Verzija 1.2.3 radi.", bare("sr")), "Verzija 1.2.3 radi");
    }

    #[test]
    fn the_punctuation_strip_reaches_chinese_punctuation_too() {
        assert_eq!(p("我觉得可以，真的。", bare("zh")), "我觉得可以 真的");
        assert_eq!(p("「好」、对吧？", bare("zh")), "好 对吧");
    }

    #[test]
    fn no_punctuation_takes_out_every_mark_not_only_commas_and_full_stops() {
        assert_eq!(p("Really? Yes! Wait; no: maybe...", bare("en")), "Really Yes Wait no maybe");
        assert_eq!(p("He said \"hello\" (twice) — then left.", bare("en")), "He said hello twice then left");
        assert_eq!(p("Rekao je „dobro“ i otišao.", bare("sr")), "Rekao je dobro i otišao");
        assert_eq!(p("«Bonjour», dit-il.", bare("fr")), "Bonjour dit-il");
        assert_eq!(p("¿Qué tal? ¡Bien!", bare("es")), "Qué tal Bien");
        assert_eq!(p("She said ‘fine’ - and went [home].", bare("en")), "She said fine and went home");
        assert_eq!(p("“Quoted.”", bare("en")), "Quoted");
    }

    #[test]
    fn no_punctuation_keeps_the_marks_that_are_part_of_a_word_or_number() {
        assert_eq!(p("Don't send the e-mail.", bare("en")), "Don't send the e-mail");
        assert_eq!(p("I don’t know.", bare("en")), "I don’t know");
        assert_eq!(p("It was -5 degrees.", bare("en")), "It was -5 degrees");
        assert_eq!(p("From 1990–2000, mostly.", bare("en")), "From 1990–2000 mostly");
        assert_eq!(p("Well-known, isn't it?", bare("en")), "Well-known isn't it");
    }

    #[test]
    fn keeping_punctuation_leaves_every_mark_alone() {
        assert_eq!(p("He said \"hello\" (twice) — then left?", off("en")), "He said \"hello\" (twice) — then left?");
    }

    // ── What the port itself could get wrong ────────────────────────────────
    // Below the line the TypeScript suite draws: the places where Rust's own
    // idea of a character, a case mapping or a "first match" would quietly
    // disagree with JavaScript's if nobody checked.

    #[test]
    fn a_shouted_held_letter_is_not_read_as_hesitation() {
        // The `always` rules are skipped when the token was all upper case, so
        // an acronym typed in caps keeps its place in the sentence.
        assert_eq!(p("AAA batteries are cheap.", on("en")), "AAA batteries are cheap.");
        assert_eq!(p("Uh, AAA is the one.", on("en")), "AAA is the one.");
    }

    #[test]
    fn drop_comma_removes_only_the_first_comma_it_finds() {
        // `s.replace(',', '')` with a string argument replaces once in
        // JavaScript, and the repair pass is what deals with the leftover.
        assert_eq!(drop_comma(",,"), ",");
        assert_eq!(drop_comma("a,b,c"), "ab,c");
        assert_eq!(drop_comma("."), ".");
    }

    #[test]
    fn the_key_fold_throws_away_exactly_the_distinctions_the_rules_ignore() {
        // ђ and đ meet, ч and ć and c meet, ж and з meet — one rule then matches
        // every spelling of the same sound.
        assert_eq!(normalise_key("Značaj"), "znacaj");
        assert_eq!(normalise_key("ЗНАЧАЈ"), "znacaj");
        assert_eq!(normalise_key("Ђorđe"), "djordje");
        assert_eq!(normalise_key("џеп"), "dzep");
        assert_eq!(normalise_key("Њива"), "njiva");
        assert_eq!(normalise_key("žuž"), "zuz");
    }

    #[test]
    fn the_run_matcher_is_anchored_at_both_ends() {
        let uhm = Test::Runs(&[('u', 1), ('h', 1), ('m', 1)]);
        assert!(uhm.matches("uhm"));
        assert!(uhm.matches("uuhhmm"));
        assert!(!uhm.matches("uh"), "the m run is required");
        assert!(!uhm.matches("uhms"), "nothing may follow");
        assert!(!uhm.matches("suhm"), "nothing may precede");
        let umm = Test::Runs(&[('u', 1), ('m', 2)]);
        assert!(umm.matches("umm"));
        assert!(!umm.matches("um"), "one beat is the noun, two is hesitation");
    }

    #[test]
    fn the_held_letter_class_excludes_i_and_needs_three_beats() {
        assert!(Test::HeldLetter.matches("eee"));
        assert!(Test::HeldLetter.matches("mmmm"));
        assert!(!Test::HeldLetter.matches("iii"), "III is a Roman numeral");
        assert!(!Test::HeldLetter.matches("ee"), "two beats is not held");
        assert!(!Test::HeldLetter.matches("eea"));
        assert!(!Test::HeldLetter.matches(""));
    }

    #[test]
    fn a_token_boundary_falls_where_javascript_puts_it() {
        // A non-breaking space is `\s` in JavaScript and separates two tokens,
        // so the filler between them is still a filler.
        assert_eq!(p("I was\u{a0}uh\u{a0}going there.", on("en")), "I was going there.");
        // …and the collapsed run comes back as one ordinary space, because
        // `/[^\S\n]+/g` replaces the whole run with ' '.
        assert_eq!(p("dva\u{a0}\u{a0}reda", off("sr")), "dva reda");
    }

    #[test]
    fn only_the_trailing_separator_at_the_very_end_is_stripped() {
        // `/[,;:]\s*$/` is not global and matches at the earliest position from
        // which the rest of the string is whitespace.
        assert_eq!(strip_trailing_separator("a, b,"), "a, b");
        assert_eq!(strip_trailing_separator("a, b,  "), "a, b");
        assert_eq!(strip_trailing_separator("a, b,,"), "a, b,");
        assert_eq!(strip_trailing_separator("a, b."), "a, b.");
    }

    #[test]
    fn a_full_stop_between_two_digits_is_not_the_end_of_anything() {
        // The guard is one character wide and only for `.`, `,` and `:` — a run
        // of two goes, digits or not.
        assert_eq!(strip_punctuation("3.14"), "3.14");
        // A whole run is one match and collapses to ONE space, not one per
        // character — the guard only ever looks at a run of exactly one.
        assert_eq!(strip_punctuation("3..14"), "3 14");
        assert_eq!(strip_punctuation("3;14"), "3 14");
        assert_eq!(strip_punctuation(".5"), " 5", "nothing in front is not a digit");
        assert_eq!(strip_punctuation("5."), "5 ", "nothing behind is not a digit");
    }

    #[test]
    fn a_run_of_the_same_word_is_capped_at_two_and_keeps_its_last_punctuation() {
        assert_eq!(collapse_repeats("je je je je je"), "je je");
        assert_eq!(collapse_repeats("Ne, ne, ne, ne."), "Ne, ne.");
        assert_eq!(collapse_repeats("vrlo vrlo dobro"), "vrlo vrlo dobro");
        // Case and trailing punctuation are ignored when deciding it is a run.
        assert_eq!(collapse_repeats("Ne ne NE"), "Ne ne");
    }

    #[test]
    fn newlines_are_never_collapsed_into_spaces() {
        // `/[^\S\n]+/g` collapses the spaces on either side of the newline and
        // leaves the newline itself standing — a model that returned two lines
        // meant two lines.
        assert_eq!(repair_punctuation("a  \n  b", false), "a \n b");
        assert_eq!(repair_punctuation("a\n\n\n\nb", false), "a\n\nb");
        assert_eq!(repair_punctuation("a\n\nb", false), "a\n\nb");
    }

    #[test]
    fn the_repairs_that_only_run_after_an_edit_stay_off_when_nothing_was_removed() {
        // Same input, both ways: the trailing colon is a transcript that ends in
        // a colon until filler removal has actually touched something.
        assert_eq!(repair_punctuation("Sastojci:", false), "Sastojci:");
        assert_eq!(repair_punctuation("Sastojci:", true), "Sastojci");
        assert_eq!(repair_punctuation(", I think", false), ", I think");
        assert_eq!(repair_punctuation(", I think", true), "I think");
    }

    #[test]
    fn an_unknown_language_string_reads_as_could_be_either() {
        // An older settings file, or a value nobody added to the union: both
        // land on the cautious set, where the Serbian reading wins.
        assert_eq!(Lang::from_wire("xx"), None);
        assert_eq!(p("Njegov um je oštar.", on("xx")), "Njegov um je oštar.");
        assert_eq!(p("So.", on("xx")), "So.");
    }

    #[test]
    fn another_language_loses_only_the_hesitations_every_language_shares() {
        assert_eq!(Lang::from_wire("de"), Some(Lang::Other));
        // "So" is German too, and "like" means nothing to a German sentence.
        assert_eq!(p("So ist es.", on("de")), "So ist es.");
        assert_eq!(p("Ähm, uh, das ist gut.", on("de")), "Ähm das ist gut.");
    }

    #[test]
    fn the_wire_names_survive_the_round_trip() {
        for s in ["sr-en", "en", "sr", "zh"] {
            assert_eq!(Lang::from_wire(s).map(Lang::wire), Some(s));
        }
    }

    #[test]
    fn chinese_takes_no_latin_vocabulary() {
        // The TOKEN rules for 'zh' stay UNIVERSAL only, so neither the English
        // nor the Serbian vocabulary's real words are at risk in a language
        // neither belongs to. Chinese's own fillers are handled by
        // strip_zh_fillers, which the token machinery cannot reach.
        let rules = rules_for(Some(Lang::Zh));
        assert_eq!(rules.len(), UNIVERSAL.len());
        assert!(rules.iter().all(|r| r.mode == Mode::Always));
    }

    #[test]
    fn chinese_hesitation_sounds_go_wherever_they_are() {
        assert_eq!(p("我呃想说这个事情。", on("zh")), "我想说这个事情。");
        assert_eq!(p("呃呃呃我不知道。", on("zh")), "我不知道。");
    }

    #[test]
    fn a_fenced_chinese_filler_goes_with_its_comma() {
        assert_eq!(p("我，那个，想问一下。", on("zh")), "我，想问一下。");
        assert_eq!(p("这件事，反正，就这样吧。", on("zh")), "这件事，就这样吧。");
    }

    /// The whole reason the list is short. 那个 is "that one" far more often
    /// than it is "um", and only the speaker's own punctuation tells them apart.
    #[test]
    fn an_unfenced_chinese_word_is_left_alone() {
        assert_eq!(p("那个人很好。", on("zh")), "那个人很好。");
        assert_eq!(p("这个方法更快。", on("zh")), "这个方法更快。");
        assert_eq!(p("然后我们就走了。", on("zh")), "然后我们就走了。");
    }

    /// On its own it is "yes" — the entire answer to a question.
    #[test]
    fn chinese_agreement_is_never_removed() {
        assert_eq!(p("嗯。", on("zh")), "嗯。");
        assert_eq!(p("嗯，我同意。", on("zh")), "嗯，我同意。");
    }

    /// Handing back an empty string reads as a failed dictation, so a message
    /// that was nothing but hesitation is returned as it came.
    #[test]
    fn a_chinese_message_that_is_only_hesitation_survives() {
        assert_eq!(p("呃。", on("zh")), "呃。");
        assert_eq!(p("那个。", on("zh")), "那个。");
    }

    /// Latin text must not go anywhere near the Chinese pass.
    #[test]
    fn the_chinese_pass_does_not_touch_a_latin_transcript() {
        assert_eq!(p("Ovo je, ovaj, test.", on("sr")), "Ovo je test.");
        assert_eq!(p("This is, like, a test.", on("en")), "This is a test.");
    }

    #[test]
    fn the_auto_detect_set_puts_serbian_in_front_and_drops_the_monolingual_rules() {
        let rules = rules_for(None);
        // Nothing marked monolingual survives — "so" is salt.
        assert!(!rules.iter().any(|r| r.monolingual));
        // The first rule that fires on "um" is Serbian's delimited one, not
        // English's unconditional one.
        let first = rules
            .iter()
            .find(|r| r.words == 1 && r.test.matches("um"))
            .expect("some rule matches um");
        assert_eq!(first.mode, Mode::Delimited);
        // And in the English-only set it is the other way round.
        let en = rules_for(Some(Lang::En));
        let first_en = en
            .iter()
            .find(|r| r.words == 1 && r.test.matches("um"))
            .expect("some rule matches um");
        assert_eq!(first_en.mode, Mode::Always);
    }

    #[test]
    fn a_phrase_may_not_straddle_the_punctuation_inside_it() {
        // "you, know" is not "you know", so nothing is lifted out of it.
        assert_eq!(p("It was big, you, know, and heavy.", on("en")), "It was big, you, know, and heavy.");
    }

    // ── The person's own words ──

    const WORDS: &str = "SpaleVoice, GitHub\nKubernetes; SQL, IT, kubectl, Đoković, Visual Studio Code, Ana";

    #[test]
    fn split_and_joined_spellings_of_a_term_become_the_term() {
        assert_eq!(apply_vocabulary("Open spale voice now.", WORDS), "Open SpaleVoice now.");
        assert_eq!(apply_vocabulary("Spale-Voice is up", WORDS), "SpaleVoice is up");
        assert_eq!(apply_vocabulary("push it to git hub", WORDS), "push it to GitHub");
        assert_eq!(apply_vocabulary("spalevoice", WORDS), "SpaleVoice");
    }

    #[test]
    fn case_is_fixed_only_where_the_case_is_the_point() {
        assert_eq!(apply_vocabulary("run the sql query on github", WORDS), "run the SQL query on GitHub");
        assert_eq!(apply_vocabulary("deploy to kubernetes", WORDS), "deploy to Kubernetes");
        // A two-letter acronym never captures the pronoun.
        assert_eq!(apply_vocabulary("it works", WORDS), "it works");
        // A lowercase term never lowercases the start of a sentence.
        assert_eq!(apply_vocabulary("Kubectl get pods", WORDS), "Kubectl get pods");
    }

    #[test]
    fn serbian_diacritics_are_restored_from_the_list() {
        assert_eq!(apply_vocabulary("Gledao sam Djokovic juče", WORDS), "Gledao sam Đoković juče");
        assert_eq!(apply_vocabulary("Gledao sam Đokovic juče", WORDS), "Gledao sam Đoković juče");
    }

    #[test]
    fn a_phrase_term_is_written_as_listed_and_short_names_are_never_built_from_pieces() {
        assert_eq!(apply_vocabulary("open visual studio code", WORDS), "open Visual Studio Code");
        assert_eq!(apply_vocabulary("ide a na more", WORDS), "ide a na more");
    }

    #[test]
    fn an_inflected_form_and_punctuation_around_a_term_are_left_alone() {
        assert_eq!(apply_vocabulary("u Kubernetesu radi", WORDS), "u Kubernetesu radi");
        assert_eq!(apply_vocabulary("(github), and done.", WORDS), "(GitHub), and done.");
        assert_eq!(apply_vocabulary("spale, voice", WORDS), "spale, voice");
    }

    #[test]
    fn no_list_or_no_text_changes_nothing() {
        assert_eq!(apply_vocabulary("spale voice", ""), "spale voice");
        assert_eq!(apply_vocabulary("", WORDS), "");
        assert_eq!(apply_vocabulary("Već je tu.", WORDS), "Već je tu.");
    }
}
