//! The history of one file, following renames.
//!
//! Port of the file history of Git Extensions (`FormFileHistory`, the path filter of
//! `RevisionGridControl`), with its default "follow renames". The C# first collects all names
//! with `--follow` and then logs those paths again. Here the commits come from the one
//! `git log --follow`, as soon as git finds them, and [`HistoryGraph`] is what the second log
//! adds: once all names are known, how the commits hang together.
//!
//! # Command
//!
//! ```text
//! git --literal-pathspecs -c log.showSignature=false log -z --encoding=UTF-8
//!     --pretty=format:<LOG_FORMAT>%x00 --name-status --diff-merges=cc
//!     [--follow --find-renames --find-copies] [--max-count=n] <start> -- <path>
//! ```
//!
//! `--diff-merges=cc` lists a merge only if the file differs from all its parents (conflict
//! resolutions, changes combined from both sides).
//!
//! `--follow` neither simplifies the history nor rewrites parents, and it changes to the former
//! name at one point of the log, so it passes over what other branches did under that name later.
//! Once it has ended, [`HistoryGraph`] asks git about all the names, as Git Extensions does,
//! with its "Show full history" and "Simplify merges" ([`HistoryOptions::full_history`],
//! [`HistoryOptions::simplify_merges`], both off by default):
//!
//! ```text
//! git --literal-pathspecs rev-list --parents [--full-history [--simplify-merges]]
//!     <start> -- <every name>
//! ```
//!
//! That is which commits the history has (a change whose result a merge dropped is not one), in
//! what order, and how they are joined. The commits it has that `--follow` passed over are read
//! with `git log --no-walk`, see [`HistoryGraph::read_unlisted`].

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::diff::ChangeStatus;
use crate::error::{GitError, Result};
use crate::log::{LOG_FORMAT, Parser, RecordSplitter, Revision};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{CancelToken, GitRunner, GitStream};

/// What to read. `HistoryOptions::default()` follows renames from HEAD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryOptions {
    /// The commit to start at; `None` is HEAD. The path is the file's name there.
    pub start: Option<ObjectId>,
    /// Continue under the old name across renames (`--follow`,
    /// `FollowRenamesInFileHistory`). Only works for a single file, not a directory.
    pub follow_renames: bool,
    /// Follow only renames without content changes (`FollowRenamesInFileHistoryExactOnly`).
    pub exact_renames_only: bool,
    /// Stop after this many commits.
    pub max_count: Option<usize>,
    /// Keep the full message of old commits too, see [`LogOptions::all_bodies`].
    ///
    /// [`LogOptions::all_bodies`]: crate::LogOptions::all_bodies
    pub all_bodies: bool,
    /// GE's "Show full history" (`--full-history`, `FullHistoryInFileHistory`): also what
    /// merges simplified away. With [`follow_renames`](Self::follow_renames) the additional
    /// commits come from [`HistoryGraph::read_with`] and [`HistoryGraph::read_unlisted`].
    pub full_history: bool,
    /// GE's "Simplify merges" (`--simplify-merges`), only with
    /// [`full_history`](Self::full_history): leave out the merges that add nothing.
    pub simplify_merges: bool,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        HistoryOptions {
            start: None,
            follow_renames: true,
            exact_renames_only: false,
            max_count: None,
            all_bodies: false,
            full_history: false,
            simplify_merges: false,
        }
    }
}

impl HistoryOptions {
    fn git_args(&self, file: &Path) -> Vec<OsString> {
        let mut a: Vec<OsString> = [
            "--literal-pathspecs",
            "-c",
            "log.showSignature=false",
            "log",
            "-z",
            "--encoding=UTF-8",
            "--name-status",
            "--diff-merges=cc",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        a.push(format!("--pretty=format:{LOG_FORMAT}%x00").into());
        if self.follow_renames {
            a.push("--follow".into());
            if self.exact_renames_only {
                a.push("--find-renames=100%".into());
                a.push("--find-copies=100%".into());
            } else {
                a.push("--find-renames".into());
                a.push("--find-copies".into());
            }
        }
        if !self.follow_renames {
            // --follow has no history simplification to turn off.
            a.extend(self.simplification().iter().map(OsString::from));
        }
        if let Some(n) = self.max_count {
            a.push(format!("--max-count={n}").into());
        }
        a.push(
            self.start
                .map_or_else(|| "HEAD".to_owned(), |id| id.to_hex())
                .into(),
        );
        a.push("--".into());
        a.push(file.into());
        a
    }

    fn simplification(&self) -> &'static [&'static str] {
        match (self.full_history, self.simplify_merges) {
            (false, _) => &[],
            (true, false) => &["--full-history"],
            (true, true) => &["--full-history", "--simplify-merges"],
        }
    }
}

/// A commit of a file's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRevision {
    /// The commit. `refs` and `is_head` are not set.
    pub revision: Revision,
    /// The name of the file in this commit (for a deletion: the deleted name).
    pub path: PathBuf,
    /// The previous name, if this commit renamed or copied the file.
    pub old_path: Option<PathBuf>,
    /// What this commit did to the file. For a merge: relative to its first parent, and never
    /// `Renamed` or `Copied`.
    pub status: ChangeStatus,
}

/// The commit whose file line has not been read yet.
struct Pending {
    revision: Revision,
    change: Option<(ChangeStatus, Option<PathBuf>, PathBuf)>,
}

impl Pending {
    /// `None` for a commit without a file line, unless `unchanged` names the file of those.
    fn finish(self, unchanged: Option<&Path>) -> Option<FileRevision> {
        let merge_without = || {
            let file = unchanged?.to_owned();
            (self.revision.parents.len() > 1).then_some((ChangeStatus::Modified, None, file))
        };
        let (status, old_path, path) = self.change.clone().or_else(merge_without)?;
        Some(FileRevision {
            revision: self.revision,
            path,
            old_path,
            status,
        })
    }
}

/// A status token, e.g. `M`, `R087` or `MM` (merge), after the newline that precedes it.
fn is_status(token: &[u8]) -> bool {
    token.first().is_some_and(|b| b"ACDMRTUX".contains(b))
        && token.len() < 32
        && token
            .iter()
            .all(|&b| b.is_ascii_digit() || b"ACDMRTUX".contains(&b))
}

/// A log record starts with the commit and tree ids.
fn is_commit_record(token: &[u8]) -> bool {
    let id = |from: usize, len: usize| {
        token.get(from + len) == Some(&b' ')
            && token[from..from + len].iter().all(u8::is_ascii_hexdigit)
    };
    [40, 64].iter().any(|&len| id(0, len) && id(len + 1, len))
}

/// Turns the NUL-separated tokens of the log output into [`FileRevision`]s.
struct HistoryParser {
    parser: Parser,
    pending: Option<Pending>,
    /// Status read, waiting for its path or paths.
    status: Option<ChangeStatus>,
    /// Source path of a rename or copy, waiting for the destination.
    source: Option<PathBuf>,
    /// The status is one letter per parent of a merge.
    combined: bool,
    /// List merges without a file line too, under this name.
    unchanged: Option<PathBuf>,
}

impl HistoryParser {
    fn new(all_bodies: bool) -> Self {
        HistoryParser {
            parser: Parser::new(all_bodies),
            pending: None,
            status: None,
            source: None,
            combined: false,
            unchanged: None,
        }
    }

    /// Feeds one token; returns the previous commit when a new one starts.
    fn push(&mut self, token: &[u8]) -> Option<FileRevision> {
        if let Some(status) = self.status {
            let name = path::from_bytes(token);
            let two_paths = !self.combined
                && matches!(
                    status,
                    ChangeStatus::Renamed { .. } | ChangeStatus::Copied { .. }
                );
            if two_paths && self.source.is_none() {
                self.source = Some(name);
                return None;
            }
            self.status = None;
            let source = self.source.take();
            if let Some(pending) = &mut self.pending {
                pending.change.get_or_insert((status, source, name));
            }
            return None;
        }
        if is_commit_record(token) {
            let done = self.end();
            self.pending = self.parser.parse(token).map(|revision| Pending {
                revision,
                change: None,
            });
            return done;
        }
        let token = token.strip_prefix(b"\n").unwrap_or(token);
        if is_status(token) {
            // "MM": combined status of a merge, only the resulting path follows.
            self.combined = token.len() > 1 && token[1].is_ascii_alphabetic();
            self.status = if self.combined {
                Some(match token[0] {
                    b'A' => ChangeStatus::Added,
                    b'D' => ChangeStatus::Deleted,
                    _ => ChangeStatus::Modified,
                })
            } else {
                ChangeStatus::parse(token)
            };
        }
        None
    }

    fn end(&mut self) -> Option<FileRevision> {
        let unchanged = self.unchanged.as_deref();
        self.pending.take().and_then(|p| p.finish(unchanged))
    }
}

/// The history of a file, newest first, parsed while git is still writing. Ends like
/// [`LogReader`](crate::LogReader): a final `Err` if git failed or was cancelled. Dropping it
/// kills git.
pub struct FileHistory {
    stream: GitStream,
    splitter: RecordSplitter,
    parser: HistoryParser,
    done: bool,
}

impl FileHistory {
    /// Starts `git log` for `file`, a path relative to the work tree root.
    pub fn open(runner: &GitRunner, file: &Path, options: &HistoryOptions) -> Result<FileHistory> {
        Self::open_with(runner, file, options, CancelToken::new())
    }

    /// [`open`](Self::open) with a [`CancelToken`] created beforehand.
    pub fn open_with(
        runner: &GitRunner,
        file: &Path,
        options: &HistoryOptions,
        token: CancelToken,
    ) -> Result<FileHistory> {
        let stream = runner.stream_with(options.git_args(file), token)?;
        Ok(Self::over(stream, HistoryParser::new(options.all_bodies)))
    }

    fn over(stream: GitStream, parser: HistoryParser) -> FileHistory {
        FileHistory {
            stream,
            splitter: RecordSplitter::new(),
            parser,
            done: false,
        }
    }

    /// Token that stops this reader from any thread.
    pub fn cancel_token(&self) -> CancelToken {
        self.stream.cancel_token()
    }
}

impl Iterator for FileHistory {
    type Item = Result<FileRevision>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        loop {
            match self.splitter.next_record(&mut self.stream) {
                Err(e) => {
                    self.done = true;
                    return Some(Err(GitError::Io(e)));
                }
                Ok(None) => {
                    self.done = true;
                    return match self.stream.finish() {
                        Ok(()) => self.parser.end().map(Ok),
                        Err(e) => Some(Err(e)),
                    };
                }
                Ok(Some(range)) => {
                    if let Some(entry) = self.parser.push(self.splitter.record(range)) {
                        return Some(Ok(entry));
                    }
                }
            }
        }
    }
}

/// `git rev-list` for the commits that touch any of `names`, from `start` (HEAD if `None`).
fn rev_list_args(flags: &[&str], start: &str, names: &[PathBuf]) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["--literal-pathspecs", "rev-list"]
        .iter()
        .chain(flags)
        .chain(&[start, "--"])
        .map(OsString::from)
        .collect();
    args.extend(names.iter().map(OsString::from));
    args
}

/// The lines of `git rev-list`: a commit and, with `--parents`, its parents.
fn rev_list(
    runner: &GitRunner,
    args: Vec<OsString>,
    token: CancelToken,
    mut line: impl FnMut(ObjectId, Vec<ObjectId>),
) -> Result<()> {
    let mut stream = runner.stream_with(args, token)?;
    let mut output = String::new();
    stream.read_to_string(&mut output).map_err(GitError::Io)?;
    stream.finish()?;
    for text in output.lines() {
        let mut ids = text.split(' ').filter_map(|id| id.parse().ok());
        if let Some(id) = ids.next() {
            line(id, ids.collect());
        }
    }
    Ok(())
}

/// How the commits of a history hang together: the commits git's history simplification has of
/// it (see [`HistoryOptions::full_history`]), newest first, each with its parents rewritten to
/// commits it has.
#[derive(Debug, Default)]
pub struct HistoryGraph {
    order: Vec<ObjectId>,
    parents: HashMap<ObjectId, Vec<ObjectId>>,
}

impl HistoryGraph {
    /// Read the graph of the commits that touch any of `names`: the current name and, with
    /// renames, every former one. `start` is that of [`HistoryOptions::start`].
    pub fn read(
        runner: &GitRunner,
        names: &[PathBuf],
        start: Option<ObjectId>,
        token: CancelToken,
    ) -> Result<HistoryGraph> {
        let options = HistoryOptions {
            start,
            ..HistoryOptions::default()
        };
        Self::read_with(runner, names, &options, token)
    }

    /// [`read`](Self::read) with the history settings of `options`: its start,
    /// [`full_history`](HistoryOptions::full_history) and
    /// [`simplify_merges`](HistoryOptions::simplify_merges).
    pub fn read_with(
        runner: &GitRunner,
        names: &[PathBuf],
        options: &HistoryOptions,
        token: CancelToken,
    ) -> Result<HistoryGraph> {
        let start = options
            .start
            .map_or_else(|| "HEAD".to_owned(), |id| id.to_hex());
        let mut graph = HistoryGraph::default();
        let mut flags = vec!["--parents"];
        flags.extend(options.simplification());
        let args = rev_list_args(&flags, &start, names);
        rev_list(runner, args, token, |id, parents| {
            graph.order.push(id);
            graph.parents.insert(id, parents);
        })?;
        Ok(graph)
    }

    /// Whether the history has the commit.
    pub fn contains(&self, id: &ObjectId) -> bool {
        self.parents.contains_key(id)
    }

    /// The commits of the history that `listed` lacks, newest first: those `--follow` passed
    /// over. Merges that changed none of `names` against all their parents are listed under
    /// `file`, as they join the lines of others. `all_bodies` is that of [`HistoryOptions`].
    pub fn read_unlisted(
        &self,
        runner: &GitRunner,
        names: &[PathBuf],
        file: &Path,
        listed: impl Fn(&ObjectId) -> bool,
        all_bodies: bool,
        token: CancelToken,
    ) -> Result<Vec<FileRevision>> {
        let unlisted: Vec<&ObjectId> = self.order.iter().filter(|id| !listed(id)).collect();
        let mut found = Vec::new();
        // A command line holds only so much.
        for ids in unlisted.chunks(1000) {
            let mut args: Vec<OsString> = [
                "--literal-pathspecs",
                "-c",
                "log.showSignature=false",
                "log",
                "-z",
                "--encoding=UTF-8",
                "--name-status",
                "--diff-merges=cc",
                "--find-renames",
                "--find-copies",
                "--no-walk=unsorted",
                // Every commit asked for, also a merge that the path would drop, with all its
                // parents.
                "--sparse",
                "--full-history",
            ]
            .iter()
            .map(OsString::from)
            .collect();
            args.push(format!("--pretty=format:{LOG_FORMAT}%x00").into());
            args.extend(ids.iter().map(|id| OsString::from(id.to_hex())));
            args.push("--".into());
            args.extend(names.iter().map(OsString::from));
            let mut parser = HistoryParser::new(all_bodies);
            parser.unchanged = Some(file.to_owned());
            let stream = runner.stream_with(args, token.clone())?;
            for entry in FileHistory::over(stream, parser) {
                found.push(entry?);
            }
        }
        Ok(found)
    }

    /// The commits of the history that `have` accepts, in git's order, but every commit before
    /// its parents (git's order is by date, which a wrong clock upsets). A graph is drawn that
    /// way.
    pub fn rows(&self, have: impl Fn(&ObjectId) -> bool) -> Vec<ObjectId> {
        let rows: Vec<ObjectId> = self.order.iter().copied().filter(have).collect();
        let at: HashMap<ObjectId, usize> = rows.iter().copied().zip(0..).collect();
        let parents: Vec<Vec<usize>> = rows
            .iter()
            .map(|&id| {
                let among = self.parents_among(id, |p| at.contains_key(p));
                among.iter().map(|p| at[p]).collect()
            })
            .collect();
        let mut children = vec![0_usize; rows.len()];
        for &parent in parents.iter().flatten() {
            children[parent] += 1;
        }
        let mut ready: BinaryHeap<Reverse<usize>> = (0..rows.len())
            .filter(|&i| children[i] == 0)
            .map(Reverse)
            .collect();
        let mut sorted = Vec::with_capacity(rows.len());
        while let Some(Reverse(i)) = ready.pop() {
            sorted.push(rows[i]);
            for &parent in &parents[i] {
                children[parent] -= 1;
                if children[parent] == 0 {
                    ready.push(Reverse(parent));
                }
            }
        }
        sorted
    }

    /// The parents of `id` among the commits `shown` accepts, in order: a parent that is not
    /// shown gives way to its own. Empty for the first commit of those shown.
    pub fn parents_among(&self, id: ObjectId, shown: impl Fn(&ObjectId) -> bool) -> Vec<ObjectId> {
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        // The next to look at is on top, the first parent first.
        let mut left: Vec<ObjectId> = self.parents.get(&id).cloned().unwrap_or_default();
        left.reverse();
        while let Some(parent) = left.pop() {
            if !seen.insert(parent) {
                continue;
            }
            if shown(&parent) {
                found.push(parent);
            } else if let Some(further) = self.parents.get(&parent) {
                left.extend(further.iter().rev());
            }
        }
        found
    }
}

/// Every commit `rev` leads to that touches one of `names`, simplified away or not.
pub fn history_of(
    runner: &GitRunner,
    names: &[PathBuf],
    rev: &str,
    token: CancelToken,
) -> Result<HashSet<ObjectId>> {
    let mut found = HashSet::new();
    let args = rev_list_args(&["--full-history"], rev, names);
    rev_list(runner, args, token, |id, _| {
        found.insert(id);
    })?;
    Ok(found)
}

/// The whole history of `file`, newest first. Empty if no commit reachable from the start has
/// touched the path.
pub fn file_history(
    runner: &GitRunner,
    file: &Path,
    options: &HistoryOptions,
) -> Result<Vec<FileRevision>> {
    FileHistory::open(runner, file, options)?.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(n: u8, parents: &str, subject: &str) -> String {
        format!(
            "{} {} {parents}\n100\n200\nAda\nada@x\nBob\nbob@x\n{subject}\n",
            n.to_string().repeat(40),
            "f".repeat(40),
        )
    }

    fn parse(tokens: &[&str]) -> Vec<FileRevision> {
        let mut parser = HistoryParser::new(true);
        let mut all: Vec<_> = tokens
            .iter()
            .filter_map(|t| parser.push(t.as_bytes()))
            .collect();
        all.extend(parser.end());
        all
    }

    #[test]
    fn follows_a_rename() {
        // The token layout of `git log -z --pretty=format:...%x00 --name-status --follow`.
        let p = "9".repeat(40);
        let history = parse(&[
            &record(1, &p, "edit"),
            "\nM",
            "new é name",
            "",
            &record(2, &p, "rename"),
            "\nR084",
            "old name",
            "new é name",
            "",
            &record(3, "", "add"),
            "\nA",
            "old name",
        ]);
        let got: Vec<_> = history
            .iter()
            .map(|h| {
                (
                    h.revision.subject.as_str(),
                    h.status,
                    h.path.to_str().unwrap(),
                    h.old_path.as_deref().and_then(Path::to_str),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("edit", ChangeStatus::Modified, "new é name", None),
                (
                    "rename",
                    ChangeStatus::Renamed { score: 84 },
                    "new é name",
                    Some("old name")
                ),
                ("add", ChangeStatus::Added, "old name", None),
            ]
        );
    }

    #[test]
    fn merges_with_and_without_a_change() {
        let p = format!("{} {}", "8".repeat(40), "9".repeat(40));
        let history = parse(&[
            &record(1, &p, "conflict resolved"),
            "",
            "MR",
            "g",
            "",
            &record(2, &p, "merge without a change"),
            "",
            "",
            &record(3, "", "M"),
            "\nD",
            // A file name that looks like a status.
            "M",
        ]);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].status, ChangeStatus::Modified);
        assert_eq!(history[0].path, Path::new("g"));
        assert_eq!(history[0].revision.parents.len(), 2);
        assert_eq!(history[1].status, ChangeStatus::Deleted);
        assert_eq!(history[1].path, Path::new("M"));
    }

    #[test]
    fn arguments() {
        let args = HistoryOptions::default().git_args(Path::new("a b"));
        for wanted in ["--follow", "--name-status", "-z", "HEAD"] {
            assert!(args.iter().any(|a| a == wanted), "{wanted}");
        }
        assert_eq!(args.last().unwrap(), "a b");
        let plain = HistoryOptions {
            follow_renames: false,
            max_count: Some(3),
            ..HistoryOptions::default()
        };
        let args = plain.git_args(Path::new("d"));
        assert!(!args.iter().any(|a| a == "--follow"));
        assert!(args.iter().any(|a| a == "--max-count=3"));
    }
}
