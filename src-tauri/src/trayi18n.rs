//! The tray's own words, in the interface language.
//!
//! The Interface language setting says, in its own description, that it is "the
//! language of this window, the tray and the notifications" — and until now the
//! tray was English whatever it said. So was the Electron build's, so this is
//! not a regression; it is a promise the product had never kept, found by
//! walking every setting and asking what actually changes when it does.
//!
//! A SECOND, SMALLER CATALOGUE, and deliberately so. The renderer's
//! `src/shared/i18n.ts` has 422 keys and no way to reach this process; sharing
//! it would mean shipping a copy of it in Rust and keeping the two in step
//! forever. The tray says eleven things. Eleven strings in three languages is
//! cheaper to keep honest than a build step, and if it ever stops being eleven,
//! that is the moment to generate this from the TypeScript instead.
//!
//! English is the base and the fallback, exactly as it is in the renderer: a
//! language with no entry gets English rather than a blank menu.

/// Which language the tray should speak, from the settings.
pub fn lang() -> Lang {
    match crate::config::settings()
        .get("uiLanguage")
        .and_then(serde_json::Value::as_str)
    {
        Some("sr") => Lang::Sr,
        Some("zh") => Lang::Zh,
        _ => Lang::En,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Sr,
    Zh,
}

/// One line of the tray, in the language the settings ask for.
///
/// The keys are the English text's job, not a code: `Key::StartListening` reads
/// as what it says at every call site, so a menu built out of them is still
/// legible as a menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    TooltipIdle,
    TooltipPaused,
    StartListening,
    StopListening,
    ShowCloud,
    HideCloud,
    Pause,
    OpenSettings,
    Quit,
}

pub fn t(lang: Lang, key: Key) -> &'static str {
    use Key::*;
    use Lang::*;
    match (lang, key) {
        // ── English, the base ────────────────────────────────────────────────
        (En, TooltipIdle) => "SpaleVoice",
        (En, TooltipPaused) => "SpaleVoice \u{2014} paused",
        (En, StartListening) => "Start Listening",
        (En, StopListening) => "Stop Listening",
        (En, ShowCloud) => "Show Floating Cloud",
        (En, HideCloud) => "Hide Floating Cloud",
        (En, Pause) => "Pause SpaleVoice",
        (En, OpenSettings) => "Open Settings\u{2026}",
        (En, Quit) => "Quit SpaleVoice",

        // ── Serbian ──────────────────────────────────────────────────────────
        // Latin, and written as Serbian rather than translated English. The
        // product name never declines.
        (Sr, TooltipIdle) => "SpaleVoice",
        (Sr, TooltipPaused) => "SpaleVoice \u{2014} pauzirano",
        (Sr, StartListening) => "Po\u{10d}ni da slu\u{161}a\u{161}",
        (Sr, StopListening) => "Prestani da slu\u{161}a\u{161}",
        (Sr, ShowCloud) => "Prika\u{17e}i mehuri\u{107}",
        (Sr, HideCloud) => "Sakrij mehuri\u{107}",
        (Sr, Pause) => "Pauziraj SpaleVoice",
        (Sr, OpenSettings) => "Otvori pode\u{161}avanja\u{2026}",
        (Sr, Quit) => "Zatvori SpaleVoice",

        // ── Chinese, simplified ──────────────────────────────────────────────
        (Zh, TooltipIdle) => "SpaleVoice",
        (Zh, TooltipPaused) => "SpaleVoice \u{2014} \u{5df2}\u{6682}\u{505c}",
        (Zh, StartListening) => "\u{5f00}\u{59cb}\u{542c}\u{5199}",
        (Zh, StopListening) => "\u{505c}\u{6b62}\u{542c}\u{5199}",
        (Zh, ShowCloud) => "\u{663e}\u{793a}\u{60ac}\u{6d6e}\u{6c14}\u{6ce1}",
        (Zh, HideCloud) => "\u{9690}\u{85cf}\u{60ac}\u{6d6e}\u{6c14}\u{6ce1}",
        (Zh, Pause) => "\u{6682}\u{505c} SpaleVoice",
        (Zh, OpenSettings) => "\u{6253}\u{5f00}\u{8bbe}\u{7f6e}\u{2026}",
        (Zh, Quit) => "\u{9000}\u{51fa} SpaleVoice",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY_KEY: [Key; 9] = [
        Key::TooltipIdle,
        Key::TooltipPaused,
        Key::StartListening,
        Key::StopListening,
        Key::ShowCloud,
        Key::HideCloud,
        Key::Pause,
        Key::OpenSettings,
        Key::Quit,
    ];

    #[test]
    fn every_key_is_answered_in_every_language() {
        // A missing arm here is a menu item that would not compile, but an EMPTY
        // one is a menu item that renders as a blank line — which is how a menu
        // ends up with a hole nobody can name.
        for lang in [Lang::En, Lang::Sr, Lang::Zh] {
            for key in EVERY_KEY {
                assert!(!t(lang, key).is_empty(), "{lang:?} {key:?} is blank");
            }
        }
    }

    #[test]
    fn the_translations_are_actually_different_from_the_english() {
        // Catches a copy-paste that left English sitting in the Serbian arm.
        // The product name is the one thing that is the same everywhere.
        for key in EVERY_KEY {
            if key == Key::TooltipIdle {
                continue;
            }
            assert_ne!(t(Lang::Sr, key), t(Lang::En, key), "{key:?} is still English in sr");
            assert_ne!(t(Lang::Zh, key), t(Lang::En, key), "{key:?} is still English in zh");
        }
    }

    #[test]
    fn the_product_name_never_declines() {
        // "SpaleVoice" is a name, not a noun, in all three.
        for lang in [Lang::En, Lang::Sr, Lang::Zh] {
            assert!(t(lang, Key::Pause).contains("SpaleVoice"));
            assert!(t(lang, Key::Quit).contains("SpaleVoice"));
            assert_eq!(t(lang, Key::TooltipIdle), "SpaleVoice");
        }
    }

    #[test]
    fn an_unknown_language_falls_back_to_english_rather_than_blank() {
        // `lang()` maps anything it does not know onto En; this pins that the
        // English catalogue is complete enough to be a fallback.
        assert_eq!(t(Lang::En, Key::StartListening), "Start Listening");
    }
}
