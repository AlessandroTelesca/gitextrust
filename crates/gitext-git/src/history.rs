//! The history of one file, following renames.
//!
//! Port of the file history of Git Extensions (`FormFileHistory`, the path filter of
//! `RevisionGridControl`), with its default "follow renames". Unlike the C#, which first collects
//! all names with `--follow` and then logs those paths again, this is one `git log --follow`.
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

use std::ffi::OsString;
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
}

impl Default for HistoryOptions {
    fn default() -> Self {
        HistoryOptions {
            start: None,
            follow_renames: true,
            exact_renames_only: false,
            max_count: None,
            all_bodies: false,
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
    fn finish(self) -> Option<FileRevision> {
        let (status, old_path, path) = self.change?;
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
    token.len() > 80 && token[..80].iter().all(u8::is_ascii_hexdigit)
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
}

impl HistoryParser {
    fn new(all_bodies: bool) -> Self {
        HistoryParser {
            parser: Parser::new(all_bodies),
            pending: None,
            status: None,
            source: None,
            combined: false,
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
            let done = self.pending.take().and_then(Pending::finish);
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
        self.pending.take().and_then(Pending::finish)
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
        Ok(FileHistory {
            stream: runner.stream_with(options.git_args(file), token)?,
            splitter: RecordSplitter::new(),
            parser: HistoryParser::new(options.all_bodies),
            done: false,
        })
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
            "{}{}{parents}\n100\n200\nAda\nada@x\nBob\nbob@x\n{subject}\n",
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
