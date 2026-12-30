//! The language of the program's texts: Git Extensions' translations ([`gitext_i18n`]), chosen in
//! the settings, and the system fonts its script needs.
//!
//! The language is process-wide, so a switch reaches every window at its next frame. Texts are
//! looked up when they are drawn; what is kept in a window's state is kept in English, or looked
//! up again, where that is practical.

use egui::{Context, ViewportId};
use gitext_i18n::{Language, set_language};
use gitext_ui::fonts;

use crate::config::{Line, Prefs};

/// The languages the settings offer, English first. The right-to-left ones are left out, as egui
/// draws their words in reverse order, and so is `vi-VN`, which is nearly a part of `vi`.
pub fn offered() -> impl Iterator<Item = Language> + Clone {
    Language::all().filter(|l| !l.is_right_to_left() && l.code() != "vi-VN")
}

/// The language chosen in the settings (`language.txt`: `language=<code>`). A code that is not
/// offered means English.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LanguageChoice(pub Language);

impl Prefs for LanguageChoice {
    const FILE: &'static str = "language.txt";

    fn parse(text: &str) -> Self {
        let mut choice = Language::ENGLISH;
        for line in text.lines() {
            if let Some((key, code)) = line.split_once('=')
                && key.trim() == "language"
            {
                let code = code.trim();
                choice = offered()
                    .find(|l| l.code().eq_ignore_ascii_case(code))
                    .unwrap_or_default();
            }
        }
        Self(choice)
    }

    fn lines(&self) -> Vec<Line> {
        vec![("language", vec![self.0.code().to_owned()])]
    }
}

/// Whether the bundled fonts lack the script of `language`.
fn needs_system_fonts(language: Language) -> bool {
    matches!(
        language.code(),
        "ja" | "ko" | "zh-Hans" | "zh-Hant" | "th" | "th-TH" | "ta"
    )
}

/// Characters a font of `language` has to have.
pub(crate) fn sample(language: Language) -> String {
    format!("{}{}", language.name(), language.tr("Cancel"))
}

/// Take the texts and the fonts of `chosen`, and draw every window again. Without an installed
/// font for its script the texts stay English, and the settings say why.
pub(crate) fn apply(ctx: &Context, chosen: Language) {
    let needed = needs_system_fonts(chosen);
    // A language the bundled fonts have, but not in bold, is told as well.
    let told = needed || fonts::needs_bold(chosen.code());
    let system = fonts::set_locale(ctx, told.then(|| chosen.code()));
    let readable = !needed || system.covers(&sample(chosen));
    set_language(if readable { chosen } else { Language::ENGLISH });
    // Open windows are only drawn again when asked.
    let windows: Vec<ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    for id in windows {
        ctx.request_repaint_of(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_to_left_languages_are_not_offered_and_english_is_first() {
        let codes: Vec<&str> = offered().map(Language::code).collect();
        assert_eq!(codes.first(), Some(&"en"));
        for hidden in ["ar", "fa", "he", "ur", "vi-VN"] {
            assert!(!codes.contains(&hidden), "{hidden}");
        }
        for shown in ["de", "ja", "zh-Hant", "vi"] {
            assert!(codes.contains(&shown), "{shown}");
        }
    }

    #[test]
    fn an_unknown_or_hidden_code_means_english() {
        let parsed = |text| LanguageChoice::parse(text).0;
        assert_eq!(parsed("language=de\n").code(), "de");
        assert_eq!(parsed("language = PT-br\nother=1\n").code(), "pt-BR");
        for text in ["", "language=xx", "language=he", "language=", "theme=dark"] {
            assert_eq!(parsed(text), Language::ENGLISH, "{text:?}");
        }
    }
}
