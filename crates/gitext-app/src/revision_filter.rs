//! What the user narrows the commit list to: the port of GE's `FilterInfo`
//! (`GitUI/UserControls/RevisionGrid/FilterInfo.cs`), and the [`LogFilter`] it stands for.
//!
//! As there, every filter has a switch of its own: what was typed stays when the switch is off,
//! for the dialog to show again.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;

use gitext_git::{Branches, FilterDate, LogFilter, LogOptions, MergeCommits};

/// A text filter and its switch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextFilter {
    pub on: bool,
    pub text: String,
}

impl TextFilter {
    /// A filter that is on if `text` says anything.
    pub fn of(text: &str) -> Self {
        let text = text.trim();
        TextFilter {
            on: !text.is_empty(),
            text: text.to_owned(),
        }
    }

    /// What is filtered by: nothing while the switch is off.
    pub fn get(&self) -> &str {
        if self.on { self.text.trim() } else { "" }
    }

    fn is_set(&self) -> bool {
        !self.get().is_empty()
    }
}

/// A day and its switch. The day is there once one was chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DateFilter {
    pub on: bool,
    pub date: Option<FilterDate>,
}

impl DateFilter {
    fn get(self) -> Option<FilterDate> {
        self.date.filter(|_| self.on)
    }
}

/// Which branches are walked (the "Show branches" button).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BranchMode {
    #[default]
    All,
    Current,
    /// The branch filter. With an empty one all branches are shown.
    Filtered,
}

impl BranchMode {
    /// GE's tooltip of the button.
    pub fn tooltip(self) -> &'static str {
        match self {
            BranchMode::All => tr("Show all branches"),
            BranchMode::Current => tr("Show current branch only"),
            BranchMode::Filtered => tr("Show filtered branches"),
        }
    }
}

/// Which parts of a commit the toolbar's filter box searches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickTypes {
    pub message: bool,
    pub committer: bool,
    pub author: bool,
    pub diff_content: bool,
}

impl Default for QuickTypes {
    fn default() -> Self {
        QuickTypes {
            message: true,
            committer: false,
            author: false,
            diff_content: false,
        }
    }
}

/// The filters of the revision grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevisionFilters {
    pub since: DateFilter,
    pub until: DateFilter,
    pub author: TextFilter,
    pub committer: TextFilter,
    pub message: TextFilter,
    pub diff_content: TextFilter,
    pub ignore_case: bool,
    /// The most commits listed (GE's "Limit"); 0 is no limit.
    pub limit_on: bool,
    pub limit: usize,
    pub path: TextFilter,
    pub branches: TextFilter,
    pub current_branch_only: bool,
    pub reflog: bool,
    pub first_parent: bool,
    pub hide_merge_commits: bool,
    pub simplify_by_decoration: bool,
    /// Shared with the File history window, as in GE.
    pub full_history: bool,
    pub simplify_merges: bool,
}

impl Default for RevisionFilters {
    fn default() -> Self {
        RevisionFilters {
            since: DateFilter::default(),
            until: DateFilter::default(),
            author: TextFilter::default(),
            committer: TextFilter::default(),
            message: TextFilter::default(),
            diff_content: TextFilter::default(),
            ignore_case: true,
            limit_on: false,
            limit: 0,
            path: TextFilter::default(),
            branches: TextFilter::default(),
            current_branch_only: false,
            reflog: false,
            first_parent: false,
            hide_merge_commits: false,
            simplify_by_decoration: false,
            full_history: false,
            simplify_merges: false,
        }
    }
}

impl RevisionFilters {
    /// GE's `HasFilter`: "Current branch only", the reflog and the limit do not count.
    pub fn has_filter(&self) -> bool {
        self.since.get().is_some()
            || self.until.get().is_some()
            || [
                &self.author,
                &self.committer,
                &self.message,
                &self.diff_content,
                &self.path,
                &self.branches,
            ]
            .into_iter()
            .any(TextFilter::is_set)
            || self.first_parent
            || self.hide_merge_commits
            || self.simplify_by_decoration
    }

    /// GE's `ResetAllFilters`: "Current branch only", the reflog, the limit and the history
    /// settings stay.
    pub fn reset_all(&mut self) {
        self.since.on = false;
        self.until.on = false;
        self.author.on = false;
        self.committer.on = false;
        self.message.on = false;
        self.diff_content.on = false;
        self.path.on = false;
        self.branches.on = false;
        self.first_parent = false;
        self.hide_merge_commits = false;
        self.simplify_by_decoration = false;
    }

    pub fn branch_mode(&self) -> BranchMode {
        if self.current_branch_only {
            BranchMode::Current
        } else if self.branches.on {
            BranchMode::Filtered
        } else {
            BranchMode::All
        }
    }

    pub fn set_branch_mode(&mut self, mode: BranchMode) {
        self.branches.on = mode == BranchMode::Filtered;
        self.current_branch_only = mode == BranchMode::Current;
    }

    /// GE's `SetBranchFilter`: these branches, or all of them if `filter` names none.
    pub fn set_branch_filter(&mut self, filter: &str) {
        self.current_branch_only = false;
        self.branches = TextFilter::of(filter);
    }

    /// GE's `FilterInfo.Apply`: what the toolbar's filter box holds, for the checked types. The
    /// other three are switched off.
    pub fn apply_quick(&mut self, text: &str, types: QuickTypes) {
        for (field, checked) in [
            (&mut self.message, types.message),
            (&mut self.committer, types.committer),
            (&mut self.author, types.author),
            (&mut self.diff_content, types.diff_content),
        ] {
            if checked {
                *field = TextFilter::of(text);
            } else {
                field.on = false;
            }
        }
    }

    /// What `git log` is asked for. Filters nothing, exactly, if nothing is set.
    pub fn log_options(&self) -> LogOptions {
        LogOptions {
            max_count: (self.limit_on && self.limit > 0).then_some(self.limit),
            filter: self.log_filter(),
            ..LogOptions::default()
        }
    }

    fn log_filter(&self) -> LogFilter {
        let mut filter = LogFilter {
            since: self.since.get(),
            until: self.until.get(),
            author: self.author.get().to_owned(),
            committer: self.committer.get().to_owned(),
            message: self.message.get().to_owned(),
            diff_content: self.diff_content.get().to_owned(),
            paths: split_words(self.path.get())
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            reflog: self.reflog,
            first_parent: self.first_parent,
            merges: if self.hide_merge_commits {
                MergeCommits::Hide
            } else {
                MergeCommits::Show
            },
            simplify_by_decoration: self.simplify_by_decoration,
            ..LogFilter::default()
        };
        if let Some(options) = message_options(&filter.message) {
            options.apply(&mut filter);
        }
        let searched = [
            &filter.author,
            &filter.committer,
            &filter.message,
            &filter.diff_content,
        ];
        filter.match_case = !self.ignore_case && searched.iter().any(|t| !t.is_empty());
        filter.follow_renames = !filter.paths.is_empty();
        // These change nothing without history simplification.
        if !filter.paths.is_empty() || filter.simplify_by_decoration {
            filter.full_history = self.full_history;
            filter.simplify_merges = self.full_history && self.simplify_merges;
        }
        filter.branches = match self.branch_mode() {
            BranchMode::All => Branches::All,
            BranchMode::Current => Branches::Current,
            BranchMode::Filtered => {
                let words: Vec<String> = self
                    .branches
                    .get()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                if words.is_empty() {
                    Branches::All
                } else {
                    Branches::Matching(words)
                }
            }
        };
        filter
    }

    /// The tooltip of the advanced filter button (`FilterInfo.GetSummary`).
    pub fn summary(&self) -> String {
        let mut lines = Vec::new();
        for (name, date) in [(tr("Since"), self.since), (tr("Until"), self.until)] {
            if let Some(date) = date.get() {
                lines.push(format!("{name}: {}", date_text(date)));
            }
        }
        for (name, field) in [
            (tr("Path filter"), &self.path),
            (tr("Author"), &self.author),
            (tr("Committer"), &self.committer),
        ] {
            if field.is_set() {
                lines.push(format!("{name}: {}", field.get()));
            }
        }
        if self.simplify_by_decoration {
            lines.push(tr("Simplify by decoration").to_owned());
        }
        for (name, field) in [
            (tr("Message"), &self.message),
            (tr("Diff contains"), &self.diff_content),
        ] {
            if field.is_set() {
                lines.push(format!("{name}: {}", field.get()));
            }
        }
        if self.first_parent {
            lines.push(tr("Show only first parent").to_owned());
        }
        if self.reflog {
            lines.push(tr("Show reflog").to_owned());
        }
        if self.current_branch_only {
            lines.push(tr("Show current branch only").to_owned());
        } else if self.branches.is_set() {
            lines.push(trf("Branches: {0}", &[&self.branches.get()]));
        }
        lines.join("\n")
    }
}

/// `YYYY-MM-DD`.
pub fn date_text(date: FilterDate) -> String {
    format!("{:04}-{:02}-{:02}", date.year, date.month, date.day)
}

/// A day typed as `YYYY-MM-DD`.
pub fn parse_date(text: &str) -> Option<FilterDate> {
    let mut parts = text.trim().split('-');
    let mut next = |digits: std::ops::RangeInclusive<usize>| {
        let part = parts.next()?;
        (digits.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u16>().ok())?
    };
    let (year, month, day) = (next(4..=4)?, next(1..=2)?, next(1..=2)?);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (parts.next().is_none() && year >= 1970 && (1..=days).contains(&day))
        .then(|| FilterDate::day(year, month as u8, day as u8))
}

/// The words of a path filter: split at white space, except between `"` or `'`, which are
/// dropped. A quote without a second one is a letter like any other.
fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars();
    let mut some = false;
    while let Some(c) = chars.next() {
        if (c == '"' || c == '\'') && chars.as_str().contains(c) {
            some = true;
            word.extend(chars.by_ref().take_while(|&next| next != c));
        } else if c.is_whitespace() {
            if some || !word.is_empty() {
                words.push(std::mem::take(&mut word));
                some = false;
            }
        } else {
            word.push(c);
        }
    }
    if some || !word.is_empty() {
        words.push(word);
    }
    words.retain(|w| !w.is_empty());
    words
}

/// What GE's preset entries of the filter box ask for.
#[derive(Debug, Default, PartialEq)]
struct MessageOptions {
    invert: bool,
    perl: bool,
    message: String,
    author: Option<String>,
    committer: Option<String>,
    exclude: Vec<String>,
}

impl MessageOptions {
    fn apply(self, filter: &mut LogFilter) {
        filter.invert_message = self.invert;
        filter.perl_regexp = self.perl;
        filter.message = self.message;
        if let Some(author) = self.author {
            filter.author = author;
        }
        if let Some(committer) = self.committer {
            filter.committer = committer;
        }
        filter.exclude_refs = self.exclude;
    }
}

/// GE hands a message filter starting with `--` to `git log` as options. Here only those of its
/// presets are understood, and anything else is a text to search for, as is every other text.
fn message_options(message: &str) -> Option<MessageOptions> {
    if !message.starts_with("--") {
        return None;
    }
    let mut options = MessageOptions::default();
    for word in split_words(message) {
        let (name, value) = word.split_once('=').unwrap_or((&word, ""));
        match (name, value) {
            ("--invert-grep", "") => options.invert = true,
            ("--perl-regexp", "") => options.perl = true,
            ("--grep", text) if !text.is_empty() => text.clone_into(&mut options.message),
            ("--author", text) if !text.is_empty() => options.author = Some(text.to_owned()),
            ("--committer", text) if !text.is_empty() => options.committer = Some(text.to_owned()),
            ("--exclude", text) if !text.is_empty() => options.exclude.push(text.to_owned()),
            _ => return None,
        }
    }
    Some(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_set_filters_nothing_exactly() {
        let filters = RevisionFilters {
            full_history: true,
            simplify_merges: true,
            ignore_case: false,
            ..RevisionFilters::default()
        };
        assert_eq!(filters.log_options().filter, LogFilter::default());
        assert_eq!(filters.log_options().max_count, None);
        assert!(!filters.has_filter());
        assert_eq!(filters.summary(), "");
    }

    #[test]
    fn a_text_stays_when_its_switch_goes_off() {
        let mut filters = RevisionFilters::default();
        let types = QuickTypes {
            author: true,
            ..QuickTypes::default()
        };
        filters.apply_quick(" ada ", types);
        assert_eq!(filters.author.get(), "ada");
        assert_eq!(filters.message.get(), "ada");
        filters.apply_quick("", types);
        assert!(!filters.has_filter());
        filters.apply_quick("bob", types);
        filters.reset_all();
        assert_eq!(
            (filters.author.on, filters.author.text.as_str()),
            (false, "bob")
        );
        assert!(!filters.has_filter());
    }

    #[test]
    fn the_branch_modes_and_what_reset_leaves() {
        let mut filters = RevisionFilters::default();
        filters.set_branch_filter("main topic*");
        assert_eq!(filters.branch_mode(), BranchMode::Filtered);
        assert_eq!(
            filters.log_options().filter.branches,
            Branches::Matching(vec!["main".into(), "topic*".into()])
        );
        filters.set_branch_mode(BranchMode::Current);
        assert!(!filters.has_filter());
        assert_eq!(filters.log_options().filter.branches, Branches::Current);
        filters.reflog = true;
        filters.first_parent = true;
        filters.reset_all();
        assert_eq!(filters.branch_mode(), BranchMode::Current);
        assert!(filters.reflog && !filters.first_parent);
        filters.set_branch_filter(" ");
        assert_eq!(filters.branch_mode(), BranchMode::All);
    }

    #[test]
    fn paths_are_split_as_a_shell_would() {
        assert_eq!(split_words("a.rs  src/b"), ["a.rs", "src/b"]);
        assert_eq!(split_words("\"my file\" 'x y'"), ["my file", "x y"]);
        assert_eq!(split_words("it's"), ["it's"]);
        assert_eq!(split_words("--grep=\"a b\""), ["--grep=a b"]);
    }

    #[test]
    fn only_the_preset_options_are_options() {
        let filter = |text: &str| {
            let filters = RevisionFilters {
                message: TextFilter::of(text),
                ..RevisionFilters::default()
            };
            filters.log_options().filter
        };
        let inverted = filter("--invert-grep --grep=\"WIP \"");
        assert!(inverted.invert_message);
        assert_eq!(inverted.message, "WIP ");
        let author = filter("--perl-regexp --author=\"^(?!.*bot)\"");
        assert!(author.perl_regexp);
        assert_eq!(
            (author.author.as_str(), author.message.as_str()),
            ("^(?!.*bot)", "")
        );
        let excluded = filter("--exclude=refs/remotes/old");
        assert_eq!(excluded.exclude_refs, ["refs/remotes/old"]);
        for typed in [
            "--output=/tmp/x",
            "--grep=a --all",
            "-- x",
            "x --invert-grep",
        ] {
            let filter = filter(typed);
            assert_eq!(filter.message, typed);
            assert!(!filter.invert_message && filter.exclude_refs.is_empty());
        }
    }

    #[test]
    fn dates() {
        assert_eq!(
            parse_date(" 2024-2-29 "),
            Some(FilterDate::day(2024, 2, 29))
        );
        for wrong in [
            "2023-02-29",
            "2024-13-01",
            "2024-00-10",
            "24-01-01",
            "2024-1-1-1",
            "",
        ] {
            assert_eq!(parse_date(wrong), None, "{wrong}");
        }
    }
}
