//! Git Extensions' intra-line difference marking: pair the removed and added lines of a block,
//! then find the parts a pair has in common. GE shows those parts dimmed, so what stays in the
//! full line colour is what changed.
//!
//! A port of `Editor/Diff/LinesMatcher.cs` and `DiffHighlightService.AddDifferenceMarkers`
//! (`Editor/Diff/DiffHighlightService.cs`). All positions are in `char`s, not bytes.

use std::collections::HashMap;
use std::ops::Range;

/// Longest prefix of a line that is compared (`maxLength` in `AddDifferenceMarkers`).
const MAX_LINE_CHARS: usize = 2000;
/// Above this many line pairs in a block, lines are paired by position (`maxCombinations`).
const MAX_COMBINATIONS: usize = 100 * 100;

/// The identical `char` ranges of a removed and an added line, as `(removed, added)`.
pub(crate) fn identical_ranges(removed: &str, added: &str) -> (Vec<Range<u32>>, Vec<Range<u32>>) {
    let r: Vec<char> = removed.chars().take(MAX_LINE_CHARS).collect();
    let a: Vec<char> = added.chars().take(MAX_LINE_CHARS).collect();
    let mut out = Found::default();
    let (at_start, at_end) = compare(&r, &a, 0, 0, &mut out);
    out.push(0, 0, at_start);
    out.push(r.len() - at_end, a.len() - at_end, at_end);
    out.removed.sort_by_key(|range| range.start);
    out.added.sort_by_key(|range| range.start);
    (out.removed, out.added)
}

#[derive(Default)]
struct Found {
    removed: Vec<Range<u32>>,
    added: Vec<Range<u32>>,
}

impl Found {
    fn push(&mut self, removed: usize, added: usize, len: usize) {
        if len > 0 {
            self.removed.push(removed as u32..(removed + len) as u32);
            self.added.push(added as u32..(added + len) as u32);
        }
    }
}

/// Mark the common parts inside `r`/`a` and return how much is identical at their start and end
/// (left to the caller to join with its neighbours).
fn compare(r: &[char], a: &[char], off_r: usize, off_a: usize, out: &mut Found) -> (usize, usize) {
    if r == a {
        return (r.len(), 0);
    }
    let Some((len, start_r, start_a)) = common_word(r, a) else {
        let min = r.len().min(a.len());
        let at_start = r.iter().zip(a).take_while(|(x, y)| x == y).count();
        let at_end = r
            .iter()
            .rev()
            .zip(a.iter().rev())
            .take(min - at_start)
            .take_while(|(x, y)| x == y)
            .count();
        return (at_start, at_end);
    };

    let (right_r, right_a) = (start_r + len, start_a + len);
    let (right_identical, mut at_end) = compare(
        &r[right_r..],
        &a[right_a..],
        off_r + right_r,
        off_a + right_a,
        out,
    );
    let (mut at_start, left_identical) = compare(&r[..start_r], &a[..start_a], off_r, off_a, out);
    let len = len + right_identical + left_identical;
    let (start_r, start_a) = (start_r - left_identical, start_a - left_identical);

    if start_r == at_start && start_a == at_start {
        at_start += len;
    } else if start_r + len + at_end == r.len() && start_a + len + at_end == a.len() {
        at_end += len;
    } else {
        out.push(off_r + start_r, off_a + start_a, len);
    }
    (at_start, at_end)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `(start, end)` of every run of word characters.
fn words(text: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, &c) in text.iter().enumerate() {
        match (start, is_word_char(c)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                found.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        found.push((s, text.len()));
    }
    found
}

/// The camelCase and snake_case parts of a word (`LinesMatcher.GetSubwords`).
fn subwords(word: &[char]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let Some(first) = word.first() else {
        return found;
    };
    let mut start = 0;
    let mut previous_upper = first.is_uppercase();
    for (i, &c) in word.iter().enumerate() {
        let upper = c.is_uppercase();
        if previous_upper != upper {
            previous_upper = upper;
            if upper {
                if !(i == 1 && !first.is_alphanumeric()) {
                    found.push((start, i));
                }
                start = i;
            }
        }
        if i > 0 && !c.is_alphanumeric() {
            if start < i && word[i - 1].is_alphanumeric() {
                found.push((start, i));
            }
            start = i + 1;
            previous_upper = true;
        }
    }
    if start < word.len() && !(word.len() == 1 && !first.is_alphanumeric()) {
        found.push((start, word.len()));
    }
    found.retain(|(s, e)| s < e);
    found
}

/// The longest word (failing that: subword) both lines contain, as
/// `(length, start in r, start in a)`.
fn common_word(r: &[char], a: &[char]) -> Option<(usize, usize, usize)> {
    fn longest(
        r: &[char],
        words_r: &[(usize, usize)],
        a: &[char],
        words_a: &[(usize, usize)],
    ) -> Option<(usize, usize, usize)> {
        // The first occurrence of each word of `r`.
        let mut in_r = HashMap::new();
        for &(s, e) in words_r {
            in_r.entry(&r[s..e]).or_insert(s);
        }
        let mut best: Option<(usize, usize, usize)> = None;
        for &(s, e) in words_a {
            if let Some(&start_r) = in_r.get(&a[s..e])
                && best.is_none_or(|(len, ..)| e - s > len)
            {
                best = Some((e - s, start_r, s));
            }
        }
        best
    }

    let (words_r, words_a) = (words(r), words(a));
    longest(r, &words_r, a, &words_a).or_else(|| {
        let parts = |text: &[char], words: &[(usize, usize)]| -> Vec<(usize, usize)> {
            words
                .iter()
                .flat_map(|&(s, e)| {
                    subwords(&text[s..e])
                        .into_iter()
                        .map(move |(from, to)| (s + from, s + to))
                })
                .collect()
        };
        longest(r, &parts(r, &words_r), a, &parts(a, &words_a))
    })
}

struct LineData {
    /// Equal for lines that only differ in the surrounding whitespace.
    trimmed: u32,
    trimmed_len: usize,
    /// The distinct words, sorted.
    words: Vec<u32>,
    words_len: usize,
}

/// Numbers for strings, so that lines and words compare in one step.
#[derive(Default)]
struct Interner<'a> {
    ids: HashMap<&'a str, u32>,
}

impl<'a> Interner<'a> {
    fn id(&mut self, text: &'a str) -> u32 {
        let next = self.ids.len() as u32;
        *self.ids.entry(text).or_insert(next)
    }

    fn line(&mut self, text: &'a str) -> LineData {
        let trimmed = first_chars(text.trim(), MAX_LINE_CHARS);
        let mut words: Vec<(u32, usize)> = trimmed
            .split(|c| !is_word_char(c))
            .filter(|word| !word.is_empty())
            .map(|word| (self.id(word), word.chars().count()))
            .collect();
        words.sort_unstable();
        words.dedup();
        LineData {
            trimmed: self.id(trimmed),
            trimmed_len: trimmed.chars().count(),
            words_len: words.iter().map(|w| w.1).sum(),
            words: words.into_iter().map(|w| w.0).collect(),
        }
    }
}

fn first_chars(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(end, _)| &text[..end])
}

/// Which removed line goes with which added line, as index pairs into the two slices.
pub(crate) fn line_pairs(removed: &[&str], added: &[&str]) -> Vec<(usize, usize)> {
    let combinations = removed.len().saturating_mul(added.len());
    if combinations == 0 {
        return Vec::new();
    }
    if combinations == 1 || combinations > MAX_COMBINATIONS {
        return (0..removed.len().min(added.len()))
            .map(|i| (i, i))
            .collect();
    }
    let mut interner = Interner::default();
    let old: Vec<LineData> = removed.iter().map(|&l| interner.line(l)).collect();
    let new: Vec<LineData> = added.iter().map(|&l| interner.line(l)).collect();
    let mut lengths = vec![0; interner.ids.len()];
    for (word, &id) in &interner.ids {
        lengths[id as usize] = word.chars().count();
    }
    // Scored once: the pairing below looks at the same pairs again and again.
    let scores = old
        .iter()
        .flat_map(|r| new.iter().map(|a| score(r, a, &lengths)))
        .collect();
    let block = Block { old, new, scores };
    let mut pairs = Vec::new();
    block.pair_up(0..removed.len(), 0..added.len(), &mut pairs);
    pairs
}

/// The share of the two lines' words that they have in common.
fn score(r: &LineData, a: &LineData, lengths: &[usize]) -> f32 {
    if r.words.is_empty() || a.words.is_empty() {
        return -1.0;
    }
    let (mut i, mut j, mut common) = (0, 0, 0);
    while let (Some(&x), Some(&y)) = (r.words.get(i), a.words.get(j)) {
        if x == y {
            common += lengths[x as usize];
        }
        i += usize::from(x <= y);
        j += usize::from(y <= x);
    }
    common as f32 / r.words_len.max(a.words_len) as f32
}

/// A block of removed lines followed by added ones.
struct Block {
    old: Vec<LineData>,
    new: Vec<LineData>,
    /// [`score`] of every old line against every new one, row by row.
    scores: Vec<f32>,
}

impl Block {
    /// Pair the best matching two lines, then do the same above and below them.
    fn pair_up(&self, old: Range<usize>, new: Range<usize>, pairs: &mut Vec<(usize, usize)>) {
        let (r, a) = self.best_pair(old.clone(), new.clone());
        if r > old.start && a > new.start {
            self.pair_up(old.start..r, new.start..a, pairs);
        }
        pairs.push((r, a));
        if r + 1 < old.end && a + 1 < new.end {
            self.pair_up(r + 1..old.end, a + 1..new.end, pairs);
        }
    }

    fn best_pair(&self, old: Range<usize>, new: Range<usize>) -> (usize, usize) {
        // First the longest lines that only differ in indentation.
        let mut same: Option<(usize, usize, usize)> = None;
        for r in old.clone() {
            let line = &self.old[r];
            if same.is_none_or(|(len, ..)| line.trimmed_len > len)
                && let Some(a) = new.clone().find(|&a| self.new[a].trimmed == line.trimmed)
            {
                same = Some((line.trimmed_len, r, a));
            }
        }
        if let Some((_, r, a)) = same {
            return (r, a);
        }

        // Then the pair whose common words make up the largest share of them.
        let (mut best, mut best_score) = ((old.start, new.start), -1.0_f32);
        for (r, a) in combinations(old.len(), new.len()) {
            let (r, a) = (old.start + r, new.start + a);
            let score = self.scores[r * self.new.len() + a];
            if best_score < score {
                best = (r, a);
                best_score = score;
                if score == 1.0 {
                    break;
                }
            }
        }
        if best_score <= 0.1 {
            (old.start, new.start)
        } else {
            best
        }
    }
}

/// All index pairs, along the anti-diagonals: (0,0), (1,0), (0,1), (2,0), (1,1), ...
fn combinations(first: usize, second: usize) -> impl Iterator<Item = (usize, usize)> {
    let upper = (0..first).flat_map(move |d| (0..(d + 1).min(second)).map(move |s| (d - s, s)));
    let lower = (1..second)
        .flat_map(move |d| (d..(first + d).min(second)).map(move |s| (first - 1 + d - s, s)));
    upper.chain(lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(text: &str, ranges: &[Range<u32>]) -> Vec<String> {
        ranges
            .iter()
            .map(|r| {
                text.chars()
                    .skip(r.start as usize)
                    .take((r.end - r.start) as usize)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_changed_word_is_all_that_is_left_over() {
        let (old, new) = ("let width = 10;", "let height = 10;");
        let (r, a) = identical_ranges(old, new);
        assert_eq!(parts(old, &r), ["let ", " = 10;"]);
        assert_eq!(parts(new, &a), ["let ", " = 10;"]);
    }

    #[test]
    fn common_subwords_of_a_renamed_identifier_are_identical() {
        let (old, new) = ("readFile()", "writeFile()");
        let (r, a) = identical_ranges(old, new);
        assert_eq!(parts(old, &r), ["File()"]);
        assert_eq!(parts(new, &a), ["File()"]);
    }

    #[test]
    fn equal_lines_are_identical_as_a_whole_and_unrelated_ones_not_at_all() {
        assert_eq!(
            identical_ranges("same", "same").0.as_slice(),
            std::slice::from_ref(&(0..4))
        );
        assert_eq!(identical_ranges("abc", "xyz"), (vec![], vec![]));
        assert_eq!(identical_ranges("", "new"), (vec![], vec![]));
    }

    #[test]
    fn lines_are_paired_by_their_words_not_by_position() {
        let removed = ["fn alpha(count: u32) {", "    let beta = gamma;"];
        let added = [
            "// a new comment",
            "fn alpha(count: u64) {",
            "        let beta = gamma;",
        ];
        assert_eq!(line_pairs(&removed, &added), [(0, 1), (1, 2)]);
        assert_eq!(line_pairs(&["a"], &["b"]), [(0, 0)]);
        assert!(line_pairs(&[], &["b"]).is_empty());
    }

    #[test]
    fn combinations_cover_every_pair_once() {
        for (first, second) in [(1, 1), (3, 5), (5, 3), (4, 4)] {
            let all: Vec<_> = combinations(first, second).collect();
            assert_eq!(all.len(), first * second, "{first}x{second}");
            let distinct: std::collections::HashSet<_> = all.iter().collect();
            assert_eq!(distinct.len(), all.len());
            assert!(all.iter().all(|&(f, s)| f < first && s < second));
        }
    }
}
