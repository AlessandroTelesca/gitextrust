//! The languages Git Extensions is translated into. The tables in `data/` are written by
//! `examples/generate`.

use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::format::fill;
use crate::table::{Keys, Table, header_count};

struct Info {
    code: &'static str,
    english_name: &'static str,
    name: &'static str,
    xlf: &'static str,
    right_to_left: bool,
    /// The packed table; empty for English.
    data: &'static [u8],
}

/// English first, then by English name.
static LANGUAGES: [Info; COUNT] = [
    Info {
        code: "en",
        english_name: "English",
        name: "English",
        xlf: "English",
        right_to_left: false,
        data: &[],
    },
    Info {
        code: "ar",
        english_name: "Arabic",
        name: "العربية",
        xlf: "ar",
        right_to_left: true,
        data: include_bytes!("../data/ar.bin"),
    },
    Info {
        code: "zh-Hans",
        english_name: "Chinese (Simplified)",
        name: "简体中文",
        xlf: "Simplified Chinese",
        right_to_left: false,
        data: include_bytes!("../data/zh-Hans.bin"),
    },
    Info {
        code: "zh-Hant",
        english_name: "Chinese (Traditional)",
        name: "繁體中文",
        xlf: "Traditional Chinese",
        right_to_left: false,
        data: include_bytes!("../data/zh-Hant.bin"),
    },
    Info {
        code: "hr",
        english_name: "Croatian",
        name: "Hrvatski",
        xlf: "hr",
        right_to_left: false,
        data: include_bytes!("../data/hr.bin"),
    },
    Info {
        code: "cs",
        english_name: "Czech",
        name: "Čeština",
        xlf: "Czech",
        right_to_left: false,
        data: include_bytes!("../data/cs.bin"),
    },
    Info {
        code: "nl",
        english_name: "Dutch",
        name: "Nederlands",
        xlf: "Dutch",
        right_to_left: false,
        data: include_bytes!("../data/nl.bin"),
    },
    Info {
        code: "fi",
        english_name: "Finnish",
        name: "Suomi",
        xlf: "fi",
        right_to_left: false,
        data: include_bytes!("../data/fi.bin"),
    },
    Info {
        code: "fr",
        english_name: "French",
        name: "Français",
        xlf: "French",
        right_to_left: false,
        data: include_bytes!("../data/fr.bin"),
    },
    Info {
        code: "de",
        english_name: "German",
        name: "Deutsch",
        xlf: "German",
        right_to_left: false,
        data: include_bytes!("../data/de.bin"),
    },
    Info {
        code: "he",
        english_name: "Hebrew",
        name: "עברית",
        xlf: "he",
        right_to_left: true,
        data: include_bytes!("../data/he.bin"),
    },
    Info {
        code: "hu",
        english_name: "Hungarian",
        name: "Magyar",
        xlf: "hu",
        right_to_left: false,
        data: include_bytes!("../data/hu.bin"),
    },
    Info {
        code: "id",
        english_name: "Indonesian",
        name: "Bahasa Indonesia",
        xlf: "Indonesian",
        right_to_left: false,
        data: include_bytes!("../data/id.bin"),
    },
    Info {
        code: "it",
        english_name: "Italian",
        name: "Italiano",
        xlf: "Italian",
        right_to_left: false,
        data: include_bytes!("../data/it.bin"),
    },
    Info {
        code: "ja",
        english_name: "Japanese",
        name: "日本語",
        xlf: "Japanese",
        right_to_left: false,
        data: include_bytes!("../data/ja.bin"),
    },
    Info {
        code: "ko",
        english_name: "Korean",
        name: "한국어",
        xlf: "Korean",
        right_to_left: false,
        data: include_bytes!("../data/ko.bin"),
    },
    Info {
        code: "lv",
        english_name: "Latvian",
        name: "Latviešu",
        xlf: "Latvian",
        right_to_left: false,
        data: include_bytes!("../data/lv.bin"),
    },
    Info {
        code: "no",
        english_name: "Norwegian",
        name: "Norsk",
        xlf: "no",
        right_to_left: false,
        data: include_bytes!("../data/no.bin"),
    },
    Info {
        code: "fa",
        english_name: "Persian",
        name: "فارسی",
        xlf: "fa",
        right_to_left: true,
        data: include_bytes!("../data/fa.bin"),
    },
    Info {
        code: "pl",
        english_name: "Polish",
        name: "Polski",
        xlf: "Polish",
        right_to_left: false,
        data: include_bytes!("../data/pl.bin"),
    },
    Info {
        code: "pt",
        english_name: "Portuguese",
        name: "Português",
        xlf: "Portuguese",
        right_to_left: false,
        data: include_bytes!("../data/pt.bin"),
    },
    Info {
        code: "pt-BR",
        english_name: "Portuguese (Brazil)",
        name: "Português (Brasil)",
        xlf: "Portuguese (Brazil)",
        right_to_left: false,
        data: include_bytes!("../data/pt-BR.bin"),
    },
    Info {
        code: "ro",
        english_name: "Romanian",
        name: "Română",
        xlf: "Romanian",
        right_to_left: false,
        data: include_bytes!("../data/ro.bin"),
    },
    Info {
        code: "ru",
        english_name: "Russian",
        name: "Русский",
        xlf: "Russian",
        right_to_left: false,
        data: include_bytes!("../data/ru.bin"),
    },
    Info {
        code: "sr",
        english_name: "Serbian",
        name: "Српски",
        xlf: "sr",
        right_to_left: false,
        data: include_bytes!("../data/sr.bin"),
    },
    Info {
        code: "es",
        english_name: "Spanish",
        name: "Español",
        xlf: "Spanish",
        right_to_left: false,
        data: include_bytes!("../data/es.bin"),
    },
    Info {
        code: "es-AR",
        english_name: "Spanish (Argentina)",
        name: "Español (Argentina)",
        xlf: "Spanish (Argentina)",
        right_to_left: false,
        data: include_bytes!("../data/es-AR.bin"),
    },
    Info {
        code: "sv",
        english_name: "Swedish",
        name: "Svenska",
        xlf: "sv",
        right_to_left: false,
        data: include_bytes!("../data/sv.bin"),
    },
    Info {
        code: "ta",
        english_name: "Tamil",
        name: "தமிழ்",
        xlf: "Tamil",
        right_to_left: false,
        data: include_bytes!("../data/ta.bin"),
    },
    Info {
        code: "th",
        english_name: "Thai",
        name: "ไทย",
        xlf: "th",
        right_to_left: false,
        data: include_bytes!("../data/th.bin"),
    },
    Info {
        code: "th-TH",
        english_name: "Thai (Thailand)",
        name: "ไทย (ประเทศไทย)",
        xlf: "th_TH",
        right_to_left: false,
        data: include_bytes!("../data/th-TH.bin"),
    },
    Info {
        code: "tr",
        english_name: "Turkish",
        name: "Türkçe",
        xlf: "Turkish",
        right_to_left: false,
        data: include_bytes!("../data/tr.bin"),
    },
    Info {
        code: "uk",
        english_name: "Ukrainian",
        name: "Українська",
        xlf: "uk",
        right_to_left: false,
        data: include_bytes!("../data/uk.bin"),
    },
    Info {
        code: "ur",
        english_name: "Urdu",
        name: "اردو",
        xlf: "ur",
        right_to_left: true,
        data: include_bytes!("../data/ur.bin"),
    },
    Info {
        code: "vi",
        english_name: "Vietnamese",
        name: "Tiếng Việt",
        xlf: "vi",
        right_to_left: false,
        data: include_bytes!("../data/vi.bin"),
    },
    Info {
        code: "vi-VN",
        english_name: "Vietnamese (Vietnam)",
        name: "Tiếng Việt (Việt Nam)",
        xlf: "vi_VN",
        right_to_left: false,
        data: include_bytes!("../data/vi-VN.bin"),
    },
];

const COUNT: usize = 36;

static KEYS_DATA: &[u8] = include_bytes!("../data/keys.bin");
static KEYS: OnceLock<Keys> = OnceLock::new();
static TABLES: [OnceLock<Table>; COUNT] = [const { OnceLock::new() }; COUNT];
/// The index of the chosen language.
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// How much of Git Extensions' English texts a language translates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Completeness {
    pub translated: u32,
    pub total: u32,
}

impl Completeness {
    /// Rounded down, so that 100 means everything.
    pub fn percent(self) -> u32 {
        (u64::from(self.translated) * 100)
            .checked_div(u64::from(self.total))
            .unwrap_or(0) as u32
    }
}

/// One of the languages; English is the default.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Language(usize);

impl std::fmt::Debug for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Language({})", self.code())
    }
}

impl Language {
    pub const ENGLISH: Self = Self(0);

    /// English first, then by English name.
    pub fn all() -> impl ExactSizeIterator<Item = Self> + Clone {
        (0..COUNT).map(Self)
    }

    /// The language with this [`code`](Self::code), ignoring case.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::all().find(|language| language.code().eq_ignore_ascii_case(code))
    }

    fn info(self) -> &'static Info {
        &LANGUAGES[self.0]
    }

    /// The code to keep in the settings, e.g. `de` or `pt-BR`.
    pub fn code(self) -> &'static str {
        self.info().code
    }

    /// The language's name in the language itself.
    pub fn name(self) -> &'static str {
        self.info().name
    }

    pub fn english_name(self) -> &'static str {
        self.info().english_name
    }

    /// The name of its .xlf file in Git Extensions, which is what its `Translation` setting
    /// holds.
    pub fn xlf_name(self) -> &'static str {
        self.info().xlf
    }

    pub fn is_right_to_left(self) -> bool {
        self.info().right_to_left
    }

    /// Unpacks nothing.
    pub fn completeness(self) -> Completeness {
        let total = header_count(KEYS_DATA);
        let translated = match self {
            Self::ENGLISH => total,
            _ => header_count(self.info().data),
        };
        Completeness { translated, total }
    }

    /// The table of the language, unpacked at the first use. English has none.
    fn table(self) -> Option<&'static Table> {
        (self != Self::ENGLISH).then(|| {
            TABLES[self.0].get_or_init(|| {
                let keys = KEYS.get_or_init(|| Keys::unpack(KEYS_DATA).unwrap_or_default());
                Table::unpack(keys, self.info().data, self.code()).unwrap_or_default()
            })
        })
    }

    /// The translation of `english`, or `english` itself. See [`crate::tr`].
    pub fn tr(self, english: &str) -> &str {
        self.table()
            .and_then(|table| table.get(english))
            .unwrap_or(english)
    }

    /// Like [`tr`](Self::tr), with the translation of `context` where it has its own. See
    /// [`crate::tr_in`].
    pub fn tr_in<'a>(self, context: &str, english: &'a str) -> &'a str {
        self.table()
            .and_then(|table| {
                table
                    .get_in(context, english)
                    .or_else(|| table.get(english))
            })
            .unwrap_or(english)
    }

    /// The translation of `english` with `args` in its placeholders. See [`crate::fill`].
    pub fn trf(self, english: &str, args: &[&dyn Display]) -> String {
        match self.table().and_then(|table| table.get(english)) {
            Some(translated) => fill(self.code(), translated, args),
            // The English text takes the English plural.
            None => fill("en", english, args),
        }
    }

    /// (English, translation) of everything the language translates, without mnemonics, with
    /// the variants by ellipsis and colon; sorted by the English text. For tools and tests.
    pub fn entries(self) -> &'static [(&'static str, &'static str)] {
        self.table().map_or(&[], Table::entries)
    }
}

/// Chooses the language of [`crate::tr`], for all threads. Unpacks its table now, so that the
/// first frame after it does not.
pub fn set_language(language: Language) {
    let _ = language.table();
    CURRENT.store(language.0, Ordering::Release);
}

/// The language chosen with [`set_language`], English at first.
pub fn language() -> Language {
    Language(CURRENT.load(Ordering::Acquire))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_table_unpacks() {
        let total = Language::ENGLISH.completeness().total;
        assert!((2000..4000).contains(&total), "{total}");
        for language in Language::all().skip(1) {
            let code = language.code();
            let entries = language.entries();
            assert!(entries.len() > 3000, "{code}: {}", entries.len());
            let completeness = language.completeness();
            assert_eq!(completeness.total, total);
            assert!(completeness.percent() >= 90, "{code}: {completeness:?}");
            assert!(entries.is_sorted_by(|a, b| a.0 < b.0), "{code}");
            // Few texts keep a marker: only a literal ampersand before a space.
            for (english, translated) in entries {
                assert!(!translated.is_empty(), "{code}: {english}");
                assert_eq!(crate::canon::english_key(english), *english, "{code}");
                assert!(!translated.contains(['\r', '\0']), "{code}: {translated}");
            }
            assert_ne!(language.tr("Cancel"), "Cancel", "{code}");
        }
    }

    #[test]
    fn codes_and_names_are_distinct() {
        for language in Language::all() {
            assert_eq!(Language::from_code(language.code()), Some(language));
            let same = |other: &Language| {
                other.name() == language.name()
                    || other.english_name() == language.english_name()
                    || other.xlf_name() == language.xlf_name()
            };
            assert_eq!(Language::all().filter(same).count(), 1, "{language:?}");
        }
        assert_eq!(
            Language::from_code("PT-br").map(Language::code),
            Some("pt-BR")
        );
        assert_eq!(Language::from_code("xx"), None);
        assert!(
            Language::from_code("he")
                .expect("Hebrew")
                .is_right_to_left()
        );
    }

    #[test]
    fn english_is_the_text_itself() {
        let english = Language::ENGLISH;
        let text = "Push...";
        assert!(std::ptr::eq(english.tr(text), text));
        assert!(std::ptr::eq(english.tr_in("FormPush", text), text));
        assert_eq!(english.trf("{0} {1:day|days}", &[&1, &1]), "1 day");
        assert!(english.entries().is_empty());
        assert_eq!(english.completeness().percent(), 100);
    }

    #[test]
    fn german() {
        let german = Language::from_code("de").expect("German");
        let cancel: &'static str = german.tr("Cancel");
        assert_eq!(cancel, "Abbrechen");
        assert_eq!(german.tr("&Cancel"), "Abbrechen");
        assert_eq!(german.tr("No such text at all"), "No such text at all");
        assert_eq!(german.tr_in("NoSuchForm", "Cancel"), "Abbrechen");
        assert_eq!(german.trf("{0} {1:day|days} ago", &[&1, &1]), "vor 1 Tag");
        assert_eq!(german.trf("{0} {1:day|days} ago", &[&3, &3]), "vor 3 Tagen");
        assert_eq!(german.trf("No {0} here", &[&1]), "No 1 here");
    }

    #[test]
    fn wrong_translations_of_git_extensions_are_left_out() {
        let german = Language::from_code("de").unwrap();
        assert_eq!(german.tr("Autosquash"), "Autosquash");
        assert_eq!(german.tr_in("FormViewPatch", "Patch"), "Patch");
        for code in ["zh-Hans", "zh-Hant"] {
            let chinese = Language::from_code(code).unwrap();
            let row = chinese.tr_in("TranslatedStrings", "Working directory");
            assert!(!row.contains("<-->"), "{code}: {row}");
        }
    }
}
