//! Which languages the selected model hears, and which one a sentence is
//! actually sent in.
//!
//! The dictation language used to be one of four — auto, Serbian, English,
//! Chinese — whatever the model. That offered Serbian to Parakeet, which knows
//! only English, and refused German to Whisper, which knows a hundred
//! languages. Now every model answers for itself: the settings window lists
//! what it hears and nothing else, and the host holds a sentence to the same
//! list, so a language saved under one model can never reach another model
//! that does not know it.
//!
//! The lists live in `src/shared/languages.json`, compiled in here and imported
//! by the window, so there is one list and not two copies of it. The rules
//! that pick a list for a model are `supportFor` in `src/shared/languages.ts`,
//! written once more in TypeScript; the tests at the bottom hold this half to
//! the cases the window shows.
//!
//! `sr-en` is the value that means "auto-detect". It is spelled that way
//! because every config.json written so far says so.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

/// The stored value that means "let the model detect the language".
pub const AUTO: &str = "sr-en";

#[derive(Deserialize)]
struct Data {
    names: BTreeMap<String, String>,
    sets: BTreeMap<String, Vec<String>>,
}

fn data() -> &'static Data {
    static D: OnceLock<Data> = OnceLock::new();
    D.get_or_init(|| {
        serde_json::from_str(include_str!("../../src/shared/languages.json"))
            .expect("src/shared/languages.json is compiled in and must parse")
    })
}

/// A family of models that hear the same languages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Set {
    /// Whisper before Large v3: 99 languages.
    Whisper,
    /// Whisper Large v3 and Turbo: the same, and Cantonese.
    WhisperV3,
    /// OpenAI's hosted models: the languages OpenAI documents as supported.
    OpenAi,
    /// ElevenLabs Scribe.
    Scribe,
    /// Cohere Transcribe: fourteen languages, and it is always told which.
    Cohere,
    /// Parakeet v3: twenty-five European languages.
    ParakeetV3,
    /// Parakeet v2 and Whisper's `.en` models.
    English,
    /// The Serbian fine-tunes of Whisper.
    Serbian,
}

/// What a model can be asked for: a list, and whether it can also be left to
/// work the language out for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Support {
    pub set: Set,
    pub auto: bool,
}

const fn can_detect(set: Set) -> Support {
    Support { set, auto: true }
}

const fn must_be_told(set: Set) -> Support {
    Support { set, auto: false }
}

fn list(key: &str) -> impl Iterator<Item = &'static str> {
    data().sets.get(key).into_iter().flatten().map(String::as_str)
}

/// The languages of a set, in the order the JSON gives them. The first is the
/// one a model that cannot detect is run in when nothing else applies.
pub fn codes(set: Set) -> Vec<&'static str> {
    match set {
        Set::Whisper => list("whisper").collect(),
        Set::WhisperV3 => list("whisper").chain(list("whisper-v3-adds")).collect(),
        Set::OpenAi => list("openai").collect(),
        Set::Scribe => list("scribe").collect(),
        Set::Cohere => list("cohere").collect(),
        Set::ParakeetV3 => list("parakeet-v3").collect(),
        Set::English => list("english").collect(),
        Set::Serbian => list("serbian").collect(),
    }
}

/// A language some model in the catalogue hears.
pub fn is_known(code: &str) -> bool {
    data().names.contains_key(code)
}

/// What may be saved as the dictation language: auto, or a known language.
/// Anything else came from a hand-edited file or a renderer that was made to
/// ask for it, and is not written into anybody's config.
pub fn is_valid(lang: &str) -> bool {
    lang == AUTO || is_known(lang)
}

/// Whisper's `.en` models, by name: `medium.en`, `ggml-small.en-q5_1`,
/// `Systran/faster-whisper-base.en`.
fn english_only_name(n: &str) -> bool {
    n.match_indices(".en").any(|(i, _)| {
        n[i + 3..].chars().next().map_or(true, |c| !c.is_ascii_alphanumeric())
    })
}

/// A model known only by its name — on the person's own server, or behind an
/// OpenAI-compatible address. Most of those servers run Whisper, so a name
/// that says nothing else is Whisper.
fn by_name(name: &str) -> Support {
    let n = name.trim().to_ascii_lowercase();
    if n.contains("parakeet") {
        if n.contains("v3") { can_detect(Set::ParakeetV3) } else { must_be_told(Set::English) }
    } else if n.contains("cohere") {
        must_be_told(Set::Cohere)
    } else if n.contains("scribe") {
        can_detect(Set::Scribe)
    } else if n.starts_with("gpt-") || n.starts_with("openai/gpt-") {
        can_detect(Set::OpenAi)
    } else if n.contains("distil") || english_only_name(&n) {
        must_be_told(Set::English)
    } else if n.contains("large-v3") || n.contains("turbo") {
        can_detect(Set::WhisperV3)
    } else {
        can_detect(Set::Whisper)
    }
}

/// A model kept on this computer, by its id without `local-`.
fn local(id: &str) -> Support {
    match id {
        "parakeet-v2" => must_be_told(Set::English),
        "cohere-transcribe" => must_be_told(Set::Cohere),
        "small-sr" | "large-v3-sr" => must_be_told(Set::Serbian),
        other => {
            let n = other.to_ascii_lowercase();
            if english_only_name(&n) {
                must_be_told(Set::English)
            } else if n.contains("large-v3") {
                can_detect(Set::WhisperV3)
            } else {
                can_detect(Set::Whisper)
            }
        }
    }
}

/// What the selected model hears. `server_model` is the name the person's own
/// server is asked for, and only matters while the model is `own-server`.
pub fn support_for(model: &str, server_model: &str) -> Support {
    let m = model.trim();
    if let Some(id) = m.strip_prefix("local-") {
        return local(id);
    }
    if crate::config::is_server_model(m) {
        let asked = server_model.trim();
        return by_name(if asked.is_empty() { "whisper" } else { asked });
    }
    let n = m.to_ascii_lowercase();
    if n.replace('_', "-").starts_with("scribe-") {
        return can_detect(Set::Scribe);
    }
    // OpenAI's own names, whisper-1 included: OpenAI's list, not Whisper's.
    if n.starts_with("gpt-") || n.starts_with("openai/") || n == "whisper-1" {
        return can_detect(Set::OpenAi);
    }
    by_name(&n)
}

/// The language this sentence is sent in: the one saved, when the model hears
/// it; otherwise auto-detect, or — for a model that cannot detect — its first
/// language. Never a language the model does not know.
pub fn effective(model: &str, server_model: &str, lang: &str) -> String {
    let s = support_for(model, server_model);
    let codes = codes(s.set);
    let fallback = || if s.auto { AUTO.to_string() } else { codes.first().copied().unwrap_or("en").to_string() };
    if lang == AUTO || !is_known(lang) {
        return fallback();
    }
    if codes.contains(&lang) { lang.to_string() } else { fallback() }
}

/// Whether the selected model hears this language at all.
pub fn supports(model: &str, server_model: &str, code: &str) -> bool {
    codes(support_for(model, server_model).set).contains(&code)
}

/// Whisper's own code for a language: the same, except Javanese.
pub fn whisper_code(code: &str) -> &str {
    if code == "jv" { "jw" } else { code }
}

/// Languages written in Cyrillic that are not Serbian. Their transcript is
/// left exactly as it came back: Serbian Cyrillic is converted to Latin
/// because that is how Serbian is typed here, and the same conversion run over
/// Russian or Ukrainian turns it into half-Latin nonsense.
pub fn keeps_cyrillic(lang: &str) -> bool {
    matches!(lang, "ru" | "uk" | "be" | "bg" | "mk" | "kk" | "ky" | "mn" | "tg" | "tt" | "ba")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_the_ones_the_vendors_publish() {
        assert_eq!(codes(Set::Whisper).len(), 99);
        assert_eq!(codes(Set::WhisperV3).len(), 100);
        assert_eq!(codes(Set::OpenAi).len(), 57);
        assert_eq!(codes(Set::Cohere).len(), 14);
        assert_eq!(codes(Set::ParakeetV3).len(), 25);
        assert_eq!(codes(Set::English), ["en"]);
        assert_eq!(codes(Set::Serbian), ["sr"]);
        assert!(codes(Set::Scribe).len() >= 90);
    }

    #[test]
    fn every_code_in_every_set_has_a_name_and_appears_once() {
        for set in [Set::WhisperV3, Set::OpenAi, Set::Scribe, Set::Cohere, Set::ParakeetV3] {
            let c = codes(set);
            for code in &c {
                assert!(is_known(code), "{code} in {set:?} has no name");
            }
            let mut sorted = c.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), c.len(), "{set:?} lists a language twice");
        }
    }

    #[test]
    fn auto_is_valid_and_so_is_every_named_language_but_nothing_else() {
        assert!(is_valid(AUTO));
        for ok in ["sr", "en", "zh", "de", "yue", "haw", "jv"] {
            assert!(is_valid(ok), "{ok}");
        }
        for bad in ["", "xx", "auto", "SR", "jw", "sr-Latn"] {
            assert!(!is_valid(bad), "{bad}");
        }
    }

    #[test]
    fn each_model_hears_what_it_was_trained_on() {
        assert_eq!(support_for("local-parakeet-v2", ""), must_be_told(Set::English));
        assert_eq!(support_for("local-cohere-transcribe", ""), must_be_told(Set::Cohere));
        assert_eq!(support_for("local-large-v3-sr", ""), must_be_told(Set::Serbian));
        assert_eq!(support_for("local-small-sr", ""), must_be_told(Set::Serbian));
        assert_eq!(support_for("local-large-v3-turbo", ""), can_detect(Set::WhisperV3));
        assert_eq!(support_for("local-small", ""), can_detect(Set::Whisper));
        // Found on the computer under their own names.
        assert_eq!(support_for("local-medium.en", ""), must_be_told(Set::English));
        assert_eq!(support_for("local-large-v3-turbo-q5_0", ""), can_detect(Set::WhisperV3));
        // In the cloud.
        assert_eq!(support_for("gpt-transcribe", ""), can_detect(Set::OpenAi));
        assert_eq!(support_for("gpt-4o-mini-transcribe", ""), can_detect(Set::OpenAi));
        assert_eq!(support_for("scribe-v2", ""), can_detect(Set::Scribe));
        assert_eq!(support_for("scribe_v1", ""), can_detect(Set::Scribe));
    }

    #[test]
    fn a_server_is_judged_by_the_model_it_is_asked_for() {
        let s = |m: &str| support_for("own-server", m);
        assert_eq!(s("whisper-large-v3-turbo"), can_detect(Set::WhisperV3));
        assert_eq!(s(""), can_detect(Set::Whisper));
        assert_eq!(s("whisper-1"), can_detect(Set::Whisper));
        assert_eq!(s("Systran/faster-whisper-medium.en"), must_be_told(Set::English));
        assert_eq!(s("distil-large-v3"), must_be_told(Set::English));
        assert_eq!(s("nvidia/parakeet-tdt-0.6b-v3"), can_detect(Set::ParakeetV3));
        assert_eq!(s("parakeet-tdt-0.6b-v2"), must_be_told(Set::English));
        assert_eq!(s("cohere-transcribe-03-2026"), must_be_told(Set::Cohere));
    }

    #[test]
    fn a_language_the_model_does_not_know_never_reaches_it() {
        // Kept when the model hears it.
        assert_eq!(effective("own-server", "whisper-large-v3-turbo", "sr"), "sr");
        assert_eq!(effective("gpt-transcribe", "", "de"), "de");
        // Dropped to auto when the model can detect.
        assert_eq!(effective("gpt-transcribe", "", "sn"), AUTO);
        assert_eq!(effective("local-small", "", "yue"), AUTO);
        // Dropped to the model's own language when it cannot.
        assert_eq!(effective("local-parakeet-v2", "", "sr"), "en");
        assert_eq!(effective("local-parakeet-v2", "", AUTO), "en");
        assert_eq!(effective("local-large-v3-sr", "", AUTO), "sr");
        assert_eq!(effective("local-large-v3-sr", "", "en"), "sr");
        assert_eq!(effective("local-cohere-transcribe", "", AUTO), "en");
        assert_eq!(effective("local-cohere-transcribe", "", "ja"), "ja");
        assert_eq!(effective("local-cohere-transcribe", "", "sr"), "en");
        // Garbage is auto.
        assert_eq!(effective("gpt-transcribe", "", "xx"), AUTO);
    }

    #[test]
    fn whisper_spells_javanese_its_own_way_and_nothing_else() {
        assert_eq!(whisper_code("jv"), "jw");
        assert_eq!(whisper_code("sr"), "sr");
    }

    #[test]
    fn only_cyrillic_that_is_not_serbian_is_left_alone() {
        assert!(keeps_cyrillic("ru"));
        assert!(keeps_cyrillic("uk"));
        assert!(!keeps_cyrillic("sr"));
        assert!(!keeps_cyrillic(AUTO));
        assert!(!keeps_cyrillic("en"));
    }

    #[test]
    fn the_window_and_the_host_read_the_same_file() {
        // `supportFor` in languages.ts imports this file; if it moved, the
        // window would be reading a different list from the host.
        let ts = include_str!("../../src/shared/languages.ts");
        assert!(ts.contains("from './languages.json'"));
    }
}
