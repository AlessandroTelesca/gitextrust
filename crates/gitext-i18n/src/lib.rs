//! Git Extensions' translations, looked up by the English text.
//!
//! ```
//! use gitext_i18n::{Language, set_language, tr, tr_in, trf};
//!
//! assert_eq!(tr("Push"), "Push"); // English unless a language is chosen
//! set_language(Language::from_code("de").unwrap());
//! assert_eq!(tr("Cancel"), "Abbrechen");
//! assert_eq!(tr("Cancel..."), "Abbrechen...");
//! let title = tr_in("FormPush", "Push"); // the wording of one window, where it has its own
//! let ago = trf("{0} {1:day|days} ago", &[&2, &2]);
//! assert_eq!(ago, "vor 2 Tagen");
//! # set_language(Language::ENGLISH);
//! ```
//!
//! Write the English text as it is shown: without mnemonic markers. A lookup ignores markers
//! (`&Push` finds what `Push` finds), but a text without a translation comes back as written;
//! [`strip_mnemonic`] is for texts copied from the C# code.
//!
//! A lookup allocates nothing and returns `&'static str` for a `&'static str`. A language is
//! unpacked when it is first chosen and then stays; English has no table.
//!
//! The texts are GPL-3.0, by the translators of Git Extensions.

use std::fmt::Display;

mod canon;
mod format;
mod language;
#[doc(hidden)]
pub mod pack;
mod table;

pub use canon::strip_mnemonic;
pub use language::{Completeness, Language, language, set_language};

/// The translation of `english` in the chosen language, or `english` itself.
///
/// Found regardless of mnemonics, and with or without a trailing `...`/`…` or `:`. Texts that
/// differ in anything else, case included, are different texts. Where Git Extensions translates
/// a text in several ways, this is the most common one; see [`tr_in`].
pub fn tr(english: &str) -> &str {
    language().tr(english)
}

/// The translation `context` gives `english`, else that of [`tr`]. A context is the C# class of
/// a window or of a group of texts, e.g. `FormPush` or `TranslatedStrings`: the `original` of a
/// `<file>` in the .xlf files.
pub fn tr_in<'a>(context: &str, english: &'a str) -> &'a str {
    language().tr_in(context, english)
}

/// [`tr`] and then [`fill`]: `trf("Delete branch {0}?", &[&name])`.
pub fn trf(english: &str, args: &[&dyn Display]) -> String {
    language().trf(english, args)
}

/// Puts `args` into the .NET placeholders of `template`, a translated text: `{0}`, `{0:N0}` (the
/// format is ignored, format the argument yourself) and `{1:second|seconds}` (chosen by the
/// integer argument, with the plural rules of the chosen language).
///
/// Never fails: a placeholder without an argument stays as written, an argument without a
/// placeholder is left out, and a repeated placeholder is filled each time.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    format::fill(language().code(), template, args)
}
