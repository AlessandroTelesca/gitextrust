//! The format of the embedded tables, and building them from the units of the .xlf files. Used by
//! `examples/generate`; the program itself only unpacks ([`crate::table`]).
//!
//! `data/keys.bin` holds what all languages share: the canonical English texts and the names of
//! the contexts. `data/<code>.bin` holds one language, in the order of those keys.
//!
//! ```text
//! keys.bin  "GXK1", u32 translatable texts, u32 size, deflate {
//!               u32 n, n keys (sorted), u32 m, m contexts (sorted) }
//! de.bin    "GXT1", u32 translated texts, u32 hash of the keys, u32 size, deflate {
//!               n translations ("" for none), u32 k, k times (u16 context, u16 key, text) }
//! ```
//!
//! Numbers are little-endian, texts end with a NUL, `size` is that of the unpacked data.

use std::collections::{BTreeMap, BTreeSet};

use crate::canon::{english_key, strip_mnemonic};
use crate::format::arguments;

pub(crate) const KEYS_MAGIC: &[u8; 4] = b"GXK1";
pub(crate) const TABLE_MAGIC: &[u8; 4] = b"GXT1";

/// One `<trans-unit>`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    /// The `original` of its `<file>`: the C# class, e.g. `FormPush`.
    pub context: String,
    pub source: String,
    /// `None` if there is no `<target>`.
    pub target: Option<String>,
}

/// The tables of all languages.
pub struct Packed {
    pub keys: Vec<u8>,
    /// Per language code, in the order given.
    pub tables: Vec<(String, Vec<u8>, Stats)>,
    /// Distinct English texts of the English files.
    pub total: u32,
}

/// What came out of one language.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Distinct texts of the English files that the language translates.
    pub translated: u32,
    /// Texts that are translated differently in some context.
    pub overrides: u32,
    /// The English texts of the units left out because the placeholders of their translation
    /// do not fit.
    pub broken: Vec<String>,
}

/// Builds the tables from the English units (they only say what there is to translate) and the
/// units of each language, in file order. The same input gives the same bytes.
pub fn pack(english: &[Unit], languages: &[(String, Vec<Unit>)]) -> Packed {
    let english_keys: BTreeSet<String> = english
        .iter()
        .map(|unit| english_key(&unit.source))
        .filter(|key| !key.is_empty())
        .collect();
    let translations: Vec<Language> = languages.iter().map(|(_, units)| choose(units)).collect();

    let keys: Vec<&str> = translations
        .iter()
        .flat_map(|l| l.defaults.keys())
        .map(String::as_str)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(usize::from(u16::MAX))
        .collect();
    let contexts: Vec<&str> = translations
        .iter()
        .flat_map(|l| l.overrides.keys())
        .map(|(context, _)| context.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(usize::from(u16::MAX))
        .collect();

    let mut raw = Vec::new();
    for list in [&keys, &contexts] {
        raw.extend((list.len() as u32).to_le_bytes());
        for text in list {
            push_text(&mut raw, text);
        }
    }
    let hash = hash(&raw);
    let total = english_keys.len() as u32;
    let keys_bin = seal(KEYS_MAGIC, &[total], &raw);

    let tables = languages
        .iter()
        .zip(&translations)
        .map(|((code, _), language)| {
            let mut raw = Vec::new();
            for &key in &keys {
                push_text(
                    &mut raw,
                    language.defaults.get(key).map_or("", String::as_str),
                );
            }
            let overrides: Vec<(u16, u16, &str)> = language
                .overrides
                .iter()
                .filter_map(|((context, key), text)| {
                    let context = contexts.binary_search(&context.as_str()).ok()?;
                    let key = keys.binary_search(&key.as_str()).ok()?;
                    Some((context as u16, key as u16, text.as_str()))
                })
                .collect();
            raw.extend((overrides.len() as u32).to_le_bytes());
            for &(context, key, text) in &overrides {
                raw.extend(context.to_le_bytes());
                raw.extend(key.to_le_bytes());
                push_text(&mut raw, text);
            }
            let stats = Stats {
                translated: english_keys
                    .iter()
                    .filter(|key| language.defaults.contains_key(*key))
                    .count() as u32,
                overrides: overrides.len() as u32,
                broken: language.broken.clone(),
            };
            let table = seal(TABLE_MAGIC, &[stats.translated, hash], &raw);
            (code.clone(), table, stats)
        })
        .collect();

    Packed {
        keys: keys_bin,
        tables,
        total,
    }
}

/// One language: the translation of each key, and those that differ in a context.
#[derive(Default)]
struct Language {
    defaults: BTreeMap<String, String>,
    overrides: BTreeMap<(String, String), String>,
    broken: Vec<String>,
}

/// Picks the most common translation of each text, over all units and within each context. Of
/// equally common ones the first in file order wins.
fn choose(units: &[Unit]) -> Language {
    // Text -> (count, position of its first unit).
    type Votes = BTreeMap<String, (u32, usize)>;
    fn winner(votes: &Votes) -> Option<&String> {
        votes
            .iter()
            .max_by_key(|(_, (count, first))| (*count, usize::MAX - first))
            .map(|(text, _)| text)
    }

    let mut all: BTreeMap<String, Votes> = BTreeMap::new();
    let mut by_context: BTreeMap<(String, String), Votes> = BTreeMap::new();
    let mut language = Language::default();
    for (position, unit) in units.iter().enumerate() {
        let key = english_key(&unit.source);
        let Some(target) = unit.target.as_deref() else {
            continue;
        };
        if key.is_empty() || target.trim().is_empty() {
            continue;
        }
        let Some(text) = translation(&unit.source, target) else {
            language.broken.push(unit.source.clone());
            continue;
        };
        for votes in [
            all.entry(key.clone()).or_default(),
            by_context
                .entry((unit.context.clone(), key.clone()))
                .or_default(),
        ] {
            votes.entry(text.clone()).or_insert((0, position)).0 += 1;
        }
    }
    language.defaults = all
        .iter()
        .filter_map(|(key, votes)| Some((key.clone(), winner(votes)?.clone())))
        .collect();
    for ((context, key), votes) in &by_context {
        if let Some(text) = winner(votes)
            && language.defaults.get(key) != Some(text)
        {
            language
                .overrides
                .insert((context.clone(), key.clone()), text.clone());
        }
    }
    language
}

/// The translation as it is shown, or `None` if it cannot be used.
fn translation(source: &str, target: &str) -> Option<String> {
    let mut text = strip_mnemonic(target).replace('\0', "");
    strip_trailing_letter(&mut text, target);
    if source.trim() == source {
        text = text.trim_matches([' ', '\n', '\t']).to_owned();
    }
    // A broken brace, or an argument the English text does not have, would show as it is.
    if let Some(expected) = arguments(source) {
        let found = arguments(&text)?;
        if found.iter().any(|index| !expected.contains(index)) {
            return None;
        }
    }
    (!text.is_empty()).then_some(text)
}

/// Some Chinese texts end in the bare mnemonic letter (`变基… &R`). With the `&` gone, remove
/// the letter too.
fn strip_trailing_letter(text: &mut String, target: &str) {
    let marked = matches!(
        target.trim_end().as_bytes(),
        [.., b' ', b'&', letter] if letter.is_ascii_uppercase()
    );
    let is_cjk = |c: char| ('\u{3040}'..='\u{9fff}').contains(&c);
    if marked
        && let [.., before, b' ', _] = text.as_bytes()
        && !before.is_ascii()
        && text.chars().any(is_cjk)
    {
        text.truncate(text.len() - 2);
    }
}

fn push_text(out: &mut Vec<u8>, text: &str) {
    out.extend(text.bytes().filter(|&b| b != 0));
    out.push(0);
}

/// FNV-1a, to tell whether a table belongs to the keys.
pub(crate) fn hash(data: &[u8]) -> u32 {
    data.iter().fold(0x811c_9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

fn seal(magic: &[u8; 4], header: &[u32], raw: &[u8]) -> Vec<u8> {
    let mut out = magic.to_vec();
    for number in header {
        out.extend(number.to_le_bytes());
    }
    out.extend((raw.len() as u32).to_le_bytes());
    out.extend(miniz_oxide::deflate::compress_to_vec(raw, 10));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_are_cleaned() {
        assert_eq!(translation("&Push", "&Pushen"), Some("Pushen".to_owned()));
        assert_eq!(translation("&Push", "推送(&P)"), Some("推送".to_owned()));
        assert_eq!(
            translation("Rebase... &R", "变基… &R"),
            Some("变基…".to_owned())
        );
        assert_eq!(translation("Key", "按 Y"), Some("按 Y".to_owned()));
        assert_eq!(translation("Tag", " Tag \n"), Some("Tag".to_owned()));
        assert_eq!(
            translation("Reason: ", "Grund: "),
            Some("Grund: ".to_owned())
        );
        assert_eq!(translation("{0} days", "{1} Tage"), None);
        assert_eq!(
            translation("{0} {1:day|days}", "{0} {1: dienas] pirms"),
            None
        );
        assert_eq!(
            translation("{0} {1:day|days}", "{0}日前"),
            Some("{0}日前".to_owned())
        );
        assert_eq!(translation("&Push", "(&P)"), None);
    }

    #[test]
    fn packing_is_deterministic() {
        let unit = |context: &str, source: &str, target: &str| Unit {
            context: context.to_owned(),
            source: source.to_owned(),
            target: Some(target.to_owned()),
        };
        let english = [unit("A", "Push", "")];
        let languages = [(
            "de".to_owned(),
            vec![unit("A", "Push", "Pushen"), unit("B", "Push", "Schieben")],
        )];
        let a = pack(&english, &languages);
        let b = pack(&english, &languages);
        assert_eq!(a.keys, b.keys);
        assert_eq!(a.tables[0].1, b.tables[0].1);
        assert_eq!(
            a.tables[0].2,
            Stats {
                translated: 1,
                overrides: 1,
                broken: Vec::new()
            }
        );
    }
}
