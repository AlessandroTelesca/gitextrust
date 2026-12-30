//! Unpacking the embedded tables and looking texts up in them. Whatever does not fit the format
//! gives an empty table, so that the program stays English.

use std::cmp::Ordering;

use crate::canon::{Canon, Decoration, split_decoration};
use crate::pack::{KEYS_MAGIC, TABLE_MAGIC, hash};

/// No table is near this; a damaged size field must not reserve memory.
const MAX_UNPACKED: usize = 16 << 20;

/// What all languages share. The texts live as long as the program.
#[derive(Debug, Default)]
pub(crate) struct Keys {
    keys: Vec<&'static str>,
    contexts: Vec<&'static str>,
    hash: u32,
}

/// One unpacked language.
#[derive(Debug, Default)]
pub(crate) struct Table {
    /// (canonical English, translation), sorted by the English text.
    entries: Vec<(&'static str, &'static str)>,
    /// (context, canonical English, translation) where it differs, sorted.
    overrides: Vec<(u16, &'static str, &'static str)>,
    contexts: Vec<&'static str>,
}

/// The number after the magic of a packed blob, without unpacking it.
pub(crate) fn header_count(data: &[u8]) -> u32 {
    let mut reader = Reader(data);
    let magic = reader.take(4);
    if magic == Some(KEYS_MAGIC) || magic == Some(TABLE_MAGIC) {
        reader.u32().unwrap_or(0)
    } else {
        0
    }
}

impl Keys {
    pub(crate) fn unpack(data: &[u8]) -> Option<Self> {
        let mut reader = Reader(data);
        if reader.take(4)? != KEYS_MAGIC {
            return None;
        }
        let _total = reader.u32()?;
        let raw = inflate(&mut reader)?;
        let hash = hash(&raw);
        let mut raw = Reader(raw.leak());
        let mut list = || -> Option<Vec<&'static str>> {
            let count = raw.u32()?;
            (0..count).map(|_| raw.text()).collect()
        };
        Some(Self {
            keys: list()?,
            contexts: list()?,
            hash,
        })
    }
}

impl Table {
    /// Unpacks a language; `code` decides how a colon is written.
    pub(crate) fn unpack(keys: &Keys, data: &[u8], code: &str) -> Option<Self> {
        let mut reader = Reader(data);
        if reader.take(4)? != TABLE_MAGIC {
            return None;
        }
        let _translated = reader.u32()?;
        if reader.u32()? != keys.hash {
            return None;
        }
        let mut raw = Reader(inflate(&mut reader)?.leak());

        let mut entries = Vec::new();
        for &key in &keys.keys {
            let text = raw.text()?;
            if !text.is_empty() {
                entries.push((key, text));
            }
        }
        let mut overrides = Vec::new();
        for _ in 0..raw.u32()? {
            let context = raw.u16()?;
            let key = *keys.keys.get(usize::from(raw.u16()?))?;
            keys.contexts.get(usize::from(context))?;
            overrides.push((context, key, raw.text()?));
        }
        // The search needs them in order, whatever the file says.
        entries.sort_unstable_by_key(|&(key, _)| key);
        overrides.sort_unstable_by_key(|&(context, key, _)| (context, key));

        let mut table = Self {
            entries,
            overrides,
            contexts: keys.contexts.clone(),
        };
        table.add_variants(code);
        Some(table)
    }

    /// Lets `Push`, `Push...` and `Push:` be found wherever one of them is translated.
    fn add_variants(&mut self, code: &str) {
        let colon = match code {
            "zh-Hans" | "zh-Hant" => "：",
            "fr" => "\u{a0}:",
            _ => ":",
        };
        // All new texts go into one string, which then lives as long as the others.
        let mut arena = String::new();
        let mut added = Vec::new();
        // A text without decoration is the best source of the others.
        for wanted in [Decoration::Plain, Decoration::Ellipsis, Decoration::Colon] {
            let entries = self.entries.iter().map(|&(key, text)| (None, key, text));
            let overrides = self
                .overrides
                .iter()
                .map(|&(context, key, text)| (Some(context), key, text));
            for (context, key, text) in entries.chain(overrides) {
                let (core, decoration) = split_decoration(key);
                let (translated, _) = split_decoration(text);
                if decoration != wanted || core.is_empty() || translated.is_empty() {
                    continue;
                }
                for (suffix, translated_suffix) in [("", ""), ("...", "..."), (":", colon)] {
                    let start = arena.len();
                    arena.push_str(core);
                    arena.push_str(suffix);
                    let middle = arena.len();
                    arena.push_str(translated);
                    arena.push_str(translated_suffix);
                    added.push((context, start, middle, arena.len()));
                }
            }
        }

        let arena: &'static str = arena.leak();
        let mut entries = std::collections::BTreeMap::new();
        let mut overrides = std::collections::BTreeMap::new();
        entries.extend(self.entries.iter().copied());
        overrides.extend(
            self.overrides
                .iter()
                .map(|&(context, key, text)| ((context, key), text)),
        );
        let exact: std::collections::BTreeSet<&str> = entries.keys().copied().collect();
        for (context, start, middle, end) in added {
            let (key, text) = (&arena[start..middle], &arena[middle..end]);
            match context {
                None => {
                    entries.entry(key).or_insert(text);
                }
                // A context must not hide a translation the English files have for exactly
                // this text.
                Some(context) if !exact.contains(key) => {
                    overrides.entry((context, key)).or_insert(text);
                }
                Some(_) => {}
            }
        }
        self.entries = entries.into_iter().collect();
        self.overrides = overrides
            .into_iter()
            .map(|((context, key), text)| (context, key, text))
            .collect();
    }

    /// The most common translation of `english`. Allocates nothing.
    pub(crate) fn get(&self, english: &str) -> Option<&'static str> {
        let query = Query::new(english);
        let at = self
            .entries
            .binary_search_by(|&(key, _)| query.compare(key))
            .ok()?;
        Some(self.entries[at].1)
    }

    /// The translation `context` has of its own, if it differs from the common one.
    pub(crate) fn get_in(&self, context: &str, english: &str) -> Option<&'static str> {
        let context = self.contexts.binary_search(&context).ok()? as u16;
        let query = Query::new(english);
        let at = self
            .overrides
            .binary_search_by(|&(c, key, _)| c.cmp(&context).then_with(|| query.compare(key)))
            .ok()?;
        Some(self.overrides[at].2)
    }

    /// (canonical English, translation), with the variants by ellipsis and colon.
    pub(crate) fn entries(&self) -> &[(&'static str, &'static str)] {
        &self.entries
    }
}

/// A looked-up text, compared in its canonical form.
struct Query<'a> {
    text: &'a str,
    /// Nothing in it needs the canonical form, which is the usual case.
    plain: bool,
}

impl<'a> Query<'a> {
    fn new(text: &'a str) -> Self {
        let plain = !text.contains(['&', '\r', '…']) && !text.starts_with('_');
        Self { text, plain }
    }

    /// How `key` sorts relative to this text.
    fn compare(&self, key: &str) -> Ordering {
        if self.plain {
            key.cmp(self.text)
        } else {
            key.bytes().cmp(Canon::english(self.text).bytes())
        }
    }
}

fn inflate(reader: &mut Reader<'_>) -> Option<Vec<u8>> {
    let size = reader.u32()? as usize;
    if size > MAX_UNPACKED {
        return None;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(reader.0, size).ok()?;
    (raw.len() == size).then_some(raw)
}

/// Reads the little-endian numbers and NUL-ended texts of a blob.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(len)?;
        self.0 = tail;
        Some(head)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn text(&mut self) -> Option<&'a str> {
        let end = self.0.iter().position(|&b| b == 0)?;
        let text = self.take(end + 1)?;
        std::str::from_utf8(&text[..end]).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{Unit, pack};

    fn units(list: &[(&str, &str, &str)]) -> Vec<Unit> {
        list.iter()
            .map(|&(context, source, target)| Unit {
                context: context.to_owned(),
                source: source.to_owned(),
                target: (!target.is_empty()).then(|| target.to_owned()),
            })
            .collect()
    }

    fn table(code: &str, list: &[(&str, &str, &str)]) -> Table {
        let units = units(list);
        let packed = pack(&units, &[(code.to_owned(), units.clone())]);
        let keys = Keys::unpack(&packed.keys).expect("keys");
        Table::unpack(&keys, &packed.tables[0].1, code).expect("table")
    }

    #[test]
    fn the_most_common_translation_wins_and_contexts_keep_theirs() {
        let table = table(
            "de",
            &[
                ("A", "Push", "Schieben"),
                ("B", "&Push", "Pushen"),
                ("C", "Push", "Pushen"),
                ("A", "Pull", "Ziehen"),
                ("B", "Pull", "Holen"),
                ("A", "Untranslated", ""),
            ],
        );
        assert_eq!(table.get("Push"), Some("Pushen"));
        assert_eq!(table.get_in("A", "Push"), Some("Schieben"));
        assert_eq!(table.get_in("B", "Push"), None);
        assert_eq!(table.get_in("Nowhere", "Push"), None);
        // A tie goes to the first in file order.
        assert_eq!(table.get("Pull"), Some("Ziehen"));
        assert_eq!(table.get_in("B", "Pull"), Some("Holen"));
        assert_eq!(table.get("Untranslated"), None);
        assert_eq!(table.get("Nothing"), None);
    }

    #[test]
    fn mnemonics_ellipsis_and_colon() {
        let list = [
            ("A", "&Push...", "&Pushen..."),
            ("A", "Author:", "Autor:"),
            ("A", "Commit && push", "Committen && pushen"),
            ("A", "&Merge", "合并(&M)"),
            ("B", "Tag", "Marke"),
            ("B", "Tag...", "Etikett..."),
            ("B", "Tag:", ""),
        ];
        let german = table("de", &list);
        for query in ["Push", "&Push", "Push...", "Push…", "Pu&sh..."] {
            let expected = if query.ends_with(['.', '…']) {
                "Pushen..."
            } else {
                "Pushen"
            };
            assert_eq!(german.get(query), Some(expected), "{query}");
        }
        assert_eq!(german.get("Push:"), Some("Pushen:"));
        assert_eq!(german.get("Author"), Some("Autor"));
        assert_eq!(german.get("Author..."), Some("Autor..."));
        assert_eq!(german.get("Commit & push"), Some("Committen & pushen"));
        assert_eq!(german.get("Commit && push"), Some("Committen & pushen"));
        assert_eq!(german.get("Merge"), Some("合并"));
        // An exact translation is never replaced by a derived one.
        assert_eq!(german.get("Tag..."), Some("Etikett..."));
        assert_eq!(german.get("Tag:"), Some("Marke:"));
        assert_eq!(table("zh-Hans", &list).get("Merge:"), Some("合并："));
        assert_eq!(table("fr", &list).get("Merge:"), Some("合并\u{a0}:"));
    }

    #[test]
    fn a_context_has_the_variants_too_but_hides_no_exact_translation() {
        let table = table(
            "de",
            &[
                ("A", "Stage", "Vormerken"),
                ("B", "Stage", "Vormerken"),
                ("C", "Stage", "Bühne"),
                ("A", "Stage...", "Vormerken..."),
                ("A", "Reset", "Zurücksetzen"),
                ("B", "Reset", "Zurücksetzen"),
                ("C", "Reset", "Reset"),
            ],
        );
        assert_eq!(table.get_in("C", "Stage"), Some("Bühne"));
        assert_eq!(table.get_in("C", "Stage..."), None);
        assert_eq!(table.get_in("C", "Stage:"), Some("Bühne:"));
        assert_eq!(table.get_in("C", "Reset..."), Some("Reset..."));
    }

    #[test]
    fn line_breaks_and_whitespace() {
        let table = table("de", &[("A", "One\r\ntwo ", "Eins\r\nzwei ")]);
        assert_eq!(table.get("One\ntwo "), Some("Eins\nzwei "));
        assert_eq!(table.get("One\r\ntwo "), Some("Eins\nzwei "));
        assert_eq!(table.get("One\ntwo"), None);
    }

    #[test]
    fn damaged_data_gives_no_table() {
        let units = units(&[("A", "Push", "Pushen"), ("B", "Push", "Schieben")]);
        let packed = pack(&units, &[("de".to_owned(), units.clone())]);
        let keys = Keys::unpack(&packed.keys).expect("keys");
        let table = &packed.tables[0].1;
        for len in 0..packed.keys.len() {
            let _ = Keys::unpack(&packed.keys[..len]);
        }
        for len in 0..table.len() {
            assert!(Table::unpack(&keys, &table[..len], "de").is_none(), "{len}");
        }
        for at in 0..table.len() {
            let mut broken = table.clone();
            broken[at] ^= 0x55;
            let _ = Table::unpack(&keys, &broken, "de");
        }
        assert!(Keys::unpack(b"nonsense").is_none());
        assert!(Table::unpack(&Keys::default(), table, "de").is_none());
        assert_eq!(header_count(b"GX"), 0);
    }
}
