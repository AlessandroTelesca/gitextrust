//! What narrows the commit list: the revision filter and the branch filter of the grid.
//!
//! Port of `GitUI/UserControls/RevisionGrid/FilterInfo.cs` (`GetRevisionFilter`), the checks of
//! `FilterToolBar.ApplyCustomBranchFilter` and the path filter of
//! `RevisionGridControl.BuildPathFilter`. The arguments come in FilterInfo's order:
//!
//! ```text
//! [--since] [--until] [--no-merges | --merges]
//! [--author=] [--committer=] [--regexp-ignore-case] [-G | -S] [--grep=]
//! [--simplify-by-decoration] [--parents [--full-history [--simplify-merges]]] [--first-parent] [--reflog]
//! (--exclude=... --all | [--branches=...] --end-of-options <revisions>) -- [paths]
//! ```
//!
//! # What differs from GE
//!
//! * Typed text never becomes an option: GE passes a message starting with `--` and words of the
//!   branch filter verbatim to `git log`. What its presets need is in [`LogFilter::invert_message`],
//!   [`LogFilter::perl_regexp`] and [`LogFilter::exclude_refs`].
//! * A search text that is not a valid regular expression is searched literally instead of making
//!   git fail.
//! * The dates cover whole days (GE asks git for noon on both ends, a 12 hour clock format).
//! * The commit limit is [`LogOptions::max_count`](crate::LogOptions::max_count), by default none.
//! * No `--boundary` for message and diff filters together: it lists commits that do not match.
//! * Merges only ([`MergeCommits::Only`]) and `-S` ([`DiffSearch::Occurrences`]) are extra.
//!
//! A commit hash typed as author, committer or message is only a text to search for, as in GE.
//! As a word of the [branch filter](Branches::Matching) it is a revision to walk.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use crate::error::{GitError, Result};
use crate::history::{FileHistory, HistoryOptions};
use crate::object_id::ObjectId;
use crate::refs::RefsSnapshot;
use crate::runner::{CancelToken, GitRunner};

/// A day, or a moment of it, in the local time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilterDate {
    /// E.g. 2026.
    pub year: u16,
    /// 1 to 12.
    pub month: u8,
    /// 1 to 31.
    pub day: u8,
    /// Hour, minute and second. `None`: the start of the day for
    /// [`LogFilter::since`], its end for [`LogFilter::until`].
    pub time: Option<(u8, u8, u8)>,
}

impl FilterDate {
    /// The whole day.
    pub fn day(year: u16, month: u8, day: u8) -> Self {
        FilterDate {
            year,
            month,
            day,
            time: None,
        }
    }

    fn text(&self, whole_day: (u8, u8, u8)) -> String {
        let (hour, minute, second) = self.time.unwrap_or(whole_day);
        format!(
            "{:04}-{:02}-{:02} {hour:02}:{minute:02}:{second:02}",
            self.year, self.month, self.day
        )
    }
}

/// How [`LogFilter::diff_content`] is searched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffSearch {
    /// `-G`, GE's "Diff contains": the diff adds or removes a line matching the expression.
    #[default]
    ChangedLines,
    /// `-S`: the commit changes how often the text (not an expression) occurs.
    Occurrences,
}

/// Whether merge commits are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeCommits {
    /// Like any other commit.
    #[default]
    Show,
    /// `--no-merges`, GE's "Hide merge commits".
    Hide,
    /// `--merges`.
    Only,
}

/// Which branches are walked. [`LogOptions::revisions`](crate::LogOptions::revisions), if not
/// empty, wins over this.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Branches {
    /// All refs.
    #[default]
    All,
    /// GE's "Current branch only": HEAD. All refs on an unborn branch.
    Current,
    /// GE's "Filtered branches": words that are wildcard patterns of branch names (`--branches=`),
    /// or revisions (names, hashes, `a..b`, `^a`). Empty means all. See [`parse_branch_filter`].
    Matching(Vec<String>),
}

/// The filters of the commit list. `LogFilter::default()` filters nothing.
///
/// All filters apply together. Text is trimmed, and an empty text is no filter. Author,
/// committer, message and (for [`DiffSearch::ChangedLines`]) diff content are regular
/// expressions of git.
///
/// Filtered commits have gaps between them: [`Revision::graph_parents`](crate::Revision) joins
/// each to the nearest listed ancestors, for the graph. [`Revision::parents`](crate::Revision)
/// stay the real ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    /// `--since`: commits made then or later.
    pub since: Option<FilterDate>,
    /// `--until`: commits made then or earlier.
    pub until: Option<FilterDate>,
    /// `--author`, matched against `Name <email>`.
    pub author: String,
    /// `--committer`, likewise.
    pub committer: String,
    /// `--grep`, the commit message.
    pub message: String,
    /// The changes of the commit, see [`diff_search`](Self::diff_search). Slow.
    pub diff_content: String,
    /// `-G` or `-S`.
    pub diff_search: DiffSearch,
    /// Upper and lower case differ. Off by default: GE ignores case.
    pub match_case: bool,
    /// `--invert-grep`: the commits whose message does *not* match.
    pub invert_message: bool,
    /// `--perl-regexp` for author, committer and message. git must be built with PCRE.
    pub perl_regexp: bool,
    /// Only commits touching these paths (git pathspecs), relative to the work tree root.
    pub paths: Vec<PathBuf>,
    /// Take [`paths`](Self::paths) as names, not as pathspecs with `*` and `:(magic)`. Set it for
    /// a path picked from a file list.
    pub literal_paths: bool,
    /// With one path that is a file: follow its renames, as GE does by its file history setting
    /// (`FollowRenamesInFileHistory`).
    pub follow_renames: bool,
    /// Which branches are walked.
    pub branches: Branches,
    /// Patterns of refs not to walk with [`Branches::All`] (`--exclude=`).
    pub exclude_refs: Vec<String>,
    /// `--reflog`: also the commits only the reflogs know.
    pub reflog: bool,
    /// `--first-parent`: merged branches are not walked, and merges join only their first parent.
    pub first_parent: bool,
    /// Merge commits.
    pub merges: MergeCommits,
    /// `--simplify-by-decoration`: commits with refs, and what joins them.
    pub simplify_by_decoration: bool,
    /// `--full-history`, with [`paths`](Self::paths): no history simplification.
    pub full_history: bool,
    /// `--simplify-merges`, with [`full_history`](Self::full_history).
    pub simplify_merges: bool,
}

fn given(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|t| !t.is_empty())
}

impl LogFilter {
    /// Whether anything is filtered (`FilterInfo.HasFilter`): [`Branches::Current`], reflog and
    /// the history settings do not count.
    pub fn is_active(&self) -> bool {
        self.hides_commits()
            || self.simplifies()
            || self.first_parent
            || matches!(&self.branches, Branches::Matching(words) if !words.is_empty())
    }

    /// Whether commits can be left out without git rewriting the parents of the others.
    pub(crate) fn hides_commits(&self) -> bool {
        self.since.is_some()
            || self.until.is_some()
            || self.merges != MergeCommits::Show
            || [
                &self.author,
                &self.committer,
                &self.message,
                &self.diff_content,
            ]
            .into_iter()
            .any(|text| given(text).is_some())
    }

    /// Whether git simplifies the history and rewrites parents.
    pub(crate) fn simplifies(&self) -> bool {
        !self.paths.is_empty() || self.simplify_by_decoration
    }

    /// The options that hide commits, `--since` apart.
    pub(crate) fn push_commit_filters(&self, a: &mut Vec<OsString>) {
        if let Some(until) = self.until {
            a.push(format!("--until={}", until.text((23, 59, 59))).into());
        }
        match self.merges {
            MergeCommits::Show => {}
            MergeCommits::Hide => a.push("--no-merges".into()),
            MergeCommits::Only => a.push("--merges".into()),
        }
        let author = given(&self.author);
        let committer = given(&self.committer);
        let message = given(&self.message);
        let content = given(&self.diff_content);
        if let Some(text) = author {
            a.push(format!("--author={text}").into());
        }
        if let Some(text) = committer {
            a.push(format!("--committer={text}").into());
        }
        let text_searched = author.is_some() || committer.is_some() || message.is_some();
        if !self.match_case && (text_searched || content.is_some()) {
            a.push("--regexp-ignore-case".into());
        }
        if let Some(text) = content {
            let flag = match self.diff_search {
                DiffSearch::ChangedLines => "-G",
                DiffSearch::Occurrences => "-S",
            };
            a.push(format!("{flag}{text}").into());
        }
        if let Some(text) = message {
            a.push(format!("--grep={text}").into());
            if self.invert_message {
                a.push("--invert-grep".into());
            }
        }
        if text_searched {
            // Also overrides grep.patternType of the configuration.
            a.push(if self.perl_regexp {
                "--perl-regexp".into()
            } else {
                "--basic-regexp".into()
            });
        }
    }

    pub(crate) fn push_since(&self, a: &mut Vec<OsString>) {
        if let Some(since) = self.since {
            a.push(format!("--since={}", since.text((0, 0, 0))).into());
        }
    }

    /// History simplification: with `--parents`, as GE, so that the merges that join the
    /// simplified history are listed.
    pub(crate) fn push_simplification(&self, a: &mut Vec<OsString>) {
        if !self.simplifies() {
            return;
        }
        if self.simplify_by_decoration {
            a.push("--simplify-by-decoration".into());
        }
        a.push("--parents".into());
        if self.full_history {
            a.push("--full-history".into());
            if self.simplify_merges {
                a.push("--simplify-merges".into());
            }
        }
    }

    /// The filter as git is to get it: see the fields of [`LogFilter`] for what is adjusted.
    /// Runs git to check what was typed.
    pub(crate) fn prepared(
        &self,
        runner: &GitRunner,
        refs: &RefsSnapshot,
        token: &CancelToken,
    ) -> Result<LogFilter> {
        let mut filter = self.clone();
        let typed = [
            &self.author,
            &self.committer,
            &self.message,
            &self.diff_content,
        ];
        if typed.into_iter().any(|t| t.contains('\0')) {
            return Err(GitError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a search text cannot contain a NUL byte",
            )));
        }
        let syntax = if self.perl_regexp {
            Syntax::Perl
        } else {
            Syntax::Basic
        };
        for text in [
            &mut filter.author,
            &mut filter.committer,
            &mut filter.message,
        ] {
            make_valid(runner, text, syntax)?;
        }
        if self.diff_search == DiffSearch::ChangedLines {
            make_valid(runner, &mut filter.diff_content, Syntax::Extended)?;
        }
        match &mut filter.branches {
            Branches::Current if refs.head.id.is_none() => filter.branches = Branches::All,
            Branches::Matching(words) => {
                let mut usable = Vec::new();
                for word in words.drain(..) {
                    if usable_word(runner, &word)? {
                        usable.push(word);
                    }
                }
                *words = usable;
            }
            _ => {}
        }
        filter.paths.retain(|p| !p.as_os_str().is_empty());
        if filter.follow_renames {
            filter.follow(runner, token)?;
        }
        Ok(filter)
    }

    /// Replaces the one path by all names the file has had. git cannot do this in one command
    /// (`--follow` skips commits of the graph), so GE asks for the names first.
    fn follow(&mut self, runner: &GitRunner, token: &CancelToken) -> Result<()> {
        let [path] = &self.paths[..] else {
            return Ok(());
        };
        if path.as_os_str().as_encoded_bytes().ends_with(b"/") || runner.cwd().join(path).is_dir() {
            return Ok(());
        }
        let options = HistoryOptions::default();
        let history = FileHistory::open_with(runner, path, &options, token.clone())?;
        let mut names = vec![path.clone()];
        for entry in history {
            match entry {
                Ok(entry) => names.extend(entry.old_path.into_iter().chain([entry.path])),
                // An unborn branch, or a pathspec `--follow` does not take.
                Err(GitError::Failed { .. }) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        names.sort();
        names.dedup();
        if names.len() > 1 {
            self.paths = names;
            self.literal_paths = true;
        }
        Ok(())
    }
}

/// A wildcard pattern of branch names, as opposed to a revision.
pub(crate) fn is_wildcard(word: &str) -> bool {
    word.contains(['?', '*', '[']) && !word.contains("..")
}

/// A word of the branch filter git takes: no option, and if it names a revision, one that
/// exists. Ranges are left to git.
fn usable_word(runner: &GitRunner, word: &str) -> Result<bool> {
    if word.is_empty() || word.starts_with('-') || word.contains('\0') {
        return Ok(false);
    }
    if is_wildcard(word) || word.contains("..") {
        return Ok(true);
    }
    let revision = word.strip_prefix('^').unwrap_or(word);
    let object = format!("{revision}^{{commit}}");
    let out = runner.run([
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &object,
    ])?;
    Ok(out.success())
}

/// What was typed into the branch filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchFilter {
    /// For [`Branches::Matching`].
    pub words: Vec<String>,
    /// Words that name nothing (or start with `-`): GE warns "Ignoring reference".
    pub ignored: Vec<String>,
}

/// Splits the text of the branch filter box at white space and drops what git would refuse.
/// Port of `FilterToolBar.ApplyCustomBranchFilter`.
pub fn parse_branch_filter(runner: &GitRunner, text: &str) -> Result<BranchFilter> {
    let mut filter = BranchFilter::default();
    for word in text.split_whitespace() {
        if usable_word(runner, word)? {
            filter.words.push(word.to_owned());
        } else {
            filter.ignored.push(word.to_owned());
        }
    }
    Ok(filter)
}

#[derive(Clone, Copy)]
enum Syntax {
    Basic,
    Extended,
    Perl,
}

/// The commits of `start` (HEAD if `None`) whose change to one of the files `names` adds or
/// removes a line that matches `text`: the File history's "Diff contains". The meaning is that of
/// [`LogFilter::diff_content`] (`-G`, upper and lower case alike). Reads every such change.
pub fn commits_with_change(
    runner: &GitRunner,
    names: &[PathBuf],
    start: Option<ObjectId>,
    text: &str,
    token: CancelToken,
) -> Result<HashSet<ObjectId>> {
    let mut pattern = text.to_owned();
    make_valid(runner, &mut pattern, Syntax::Extended)?;
    let runner = if pattern.is_ascii() {
        runner.clone()
    } else {
        // git folds the case of other than ASCII letters only in the user's locale.
        runner.clone().with_user_locale()
    };
    let mut args: Vec<OsString> = [
        "--literal-pathspecs",
        "-c",
        "log.showSignature=false",
        "log",
        "--format=%H",
        "--full-history",
        "--regexp-ignore-case",
    ]
    .map(OsString::from)
    .to_vec();
    args.push(format!("-G{pattern}").into());
    args.push(start.map_or_else(|| "HEAD".into(), |id| id.to_hex().into()));
    args.push("--".into());
    args.extend(names.iter().map(OsString::from));
    let out = runner.run_ok_with(args, token)?;
    Ok(out
        .stdout_lossy()
        .lines()
        .filter_map(|line| ObjectId::from_hex(line.trim().as_bytes()))
        .collect())
}

/// Escapes a text that does not compile, so that git searches for it literally.
fn make_valid(runner: &GitRunner, text: &mut String, syntax: Syntax) -> Result<()> {
    let Some(pattern) = given(text) else {
        return Ok(());
    };
    // Neither command reads the history: they only compile the expression.
    let valid = match syntax {
        Syntax::Basic | Syntax::Perl => {
            let kind = match syntax {
                Syntax::Perl => "--perl-regexp",
                _ => "--basic-regexp",
            };
            let author = format!("--author={pattern}");
            let args = ["rev-list", "--no-walk", "--stdin", kind, &author];
            runner.run_with_input(args, b"")?.success()
        }
        // `git config` compiles its value pattern as -G does; a leading `!` negates it there.
        Syntax::Extended => {
            let pattern = match pattern.strip_prefix('!') {
                Some(rest) => format!("\\!{rest}"),
                None => pattern.to_owned(),
            };
            let args = [
                "-c",
                "gitextrust.probe=",
                "config",
                "--get",
                "--",
                "gitextrust.probe",
                &pattern,
            ];
            runner.run(args)?.code != Some(6)
        }
    };
    if !valid {
        *text = escape(pattern, syntax);
    }
    Ok(())
}

/// `text` as a regular expression that matches just it.
fn escape(text: &str, syntax: Syntax) -> String {
    let mut escaped = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        let special = match syntax {
            // In a basic expression `\(`, `\{`, `\+` and so on are the operators.
            Syntax::Basic => ".[\\*^$".contains(c),
            Syntax::Extended => ".[\\*^$+?(){}|".contains(c),
            Syntax::Perl => c.is_ascii_punctuation(),
        };
        if special {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_patterns() {
        assert_eq!(escape("a[1].*(x)", Syntax::Basic), r"a\[1]\.\*(x)");
        assert_eq!(escape("f(a|b)+", Syntax::Extended), r"f\(a\|b\)\+");
        assert_eq!(escape("a-b c", Syntax::Perl), r"a\-b c");
    }

    #[test]
    fn whole_days() {
        let mut a = Vec::new();
        let day = Some(FilterDate::day(2026, 1, 2));
        let filter = LogFilter {
            since: day,
            until: day,
            ..LogFilter::default()
        };
        filter.push_since(&mut a);
        filter.push_commit_filters(&mut a);
        assert_eq!(
            a,
            ["--since=2026-01-02 00:00:00", "--until=2026-01-02 23:59:59"]
        );
    }
}
