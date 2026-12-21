//! Blame: who last changed each line of a file.
//!
//! Port of `GitModule.Blame` / `ParseGitBlame` and `GitExtensions.Extensibility.Git.GitBlame`.
//!
//! # Command
//!
//! ```text
//! git -c core.quotepath=false blame --porcelain --encoding=UTF-8 --no-textconv [-w] [-M] [-C]
//!     [<commit>] -- <path>
//! ```

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::cache::CommandCache;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{CancelToken, GitRunner};

/// The settings of the blame view. The default is Git Extensions' default: ignore whitespace,
/// no move or copy detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlameOptions {
    /// `-w` (`IgnoreWhitespaceOnBlame`).
    pub ignore_whitespace: bool,
    /// `-M`: detect lines moved within the file (`DetectCopyInFileOnBlame`).
    pub detect_moves_in_file: bool,
    /// `-C`: detect lines moved or copied from other files (`DetectCopyInAllOnBlame`).
    pub detect_copies_across_files: bool,
}

impl Default for BlameOptions {
    fn default() -> Self {
        BlameOptions {
            ignore_whitespace: true,
            detect_moves_in_file: false,
            detect_copies_across_files: false,
        }
    }
}

/// A commit that lines are attributed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameCommit {
    /// Commit id; all zeros for lines that are not committed yet.
    pub id: ObjectId,
    /// Author name (mailmap applied).
    pub author: String,
    /// Author email, without `<>`.
    pub author_mail: String,
    /// Author date, seconds since the Unix epoch.
    pub author_time: i64,
    /// Author time zone, minutes east of UTC.
    pub author_tz_minutes: i32,
    /// Committer name.
    pub committer: String,
    /// Committer email, without `<>`.
    pub committer_mail: String,
    /// Commit date, seconds since the Unix epoch.
    pub committer_time: i64,
    /// Committer time zone, minutes east of UTC.
    pub committer_tz_minutes: i32,
    /// Subject line.
    pub summary: String,
    /// git stopped here (a root commit, or the end of the requested range).
    pub boundary: bool,
}

impl BlameCommit {
    /// The lines are changes of the work tree that are not committed.
    pub fn is_uncommitted(&self) -> bool {
        self.id.is_zero()
    }
}

/// Where lines come from: which name the file had in their commit. Shared by many lines. One
/// commit has several origins if `-C` found lines from several files in it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlameOrigin {
    /// Path of the file in the line's commit (differs from the blamed path after a rename).
    pub path: PathBuf,
    /// The commit before this one and the path the file had there, to "blame the previous
    /// revision". `None` if the file was added in this commit.
    pub previous: Option<(ObjectId, PathBuf)>,
}

/// One line of the blamed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// The commit that last changed the line; a key of [`Blame::commits`].
    pub commit: ObjectId,
    /// Line number in that commit's version of the file (from 1).
    pub orig_lineno: u32,
    /// Line number in the blamed version (from 1).
    pub final_lineno: u32,
    /// Content without `\n`; a `\r` is kept. Decoded as UTF-8, lossily.
    pub text: String,
    /// File name in [`commit`](Self::commit).
    pub origin: Arc<BlameOrigin>,
}

/// The blame of one file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Blame {
    /// All lines in file order.
    pub lines: Vec<BlameLine>,
    /// Every commit that appears in [`lines`](Self::lines).
    pub commits: HashMap<ObjectId, BlameCommit>,
}

impl Blame {
    /// The commit of a line.
    pub fn commit_of(&self, line: &BlameLine) -> Option<&BlameCommit> {
        self.commits.get(&line.commit)
    }
}

/// Blames `file` as of `commit`, or the work tree copy (with uncommitted lines) if `commit` is
/// `None`. Only the blame of a commit is cached.
pub fn blame(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: Option<&ObjectId>,
    file: &Path,
    options: &BlameOptions,
) -> Result<Blame> {
    blame_with(runner, cache, commit, file, options, CancelToken::new())
}

/// [`blame`] that `token` can stop from another thread: git is killed and the result is
/// [`GitError::Cancelled`].
pub fn blame_with(
    runner: &GitRunner,
    cache: &CommandCache,
    commit: Option<&ObjectId>,
    file: &Path,
    options: &BlameOptions,
    token: CancelToken,
) -> Result<Blame> {
    let mut args: Vec<OsString> = [
        "-c",
        "core.quotepath=false",
        "blame",
        "--porcelain",
        "--encoding=UTF-8",
        "--no-textconv",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    if options.ignore_whitespace {
        args.push("-w".into());
    }
    if options.detect_moves_in_file {
        args.push("-M".into());
    }
    if options.detect_copies_across_files {
        args.push("-C".into());
    }
    if let Some(id) = commit {
        args.push(id.to_hex().into());
    }
    args.push("--".into());
    args.push(file.into());
    if commit.is_some() {
        parse_blame(&runner.run_cached_with(cache, args, token)?.stdout)
    } else {
        parse_blame(&runner.run_ok_with(args, token)?.stdout)
    }
}

/// The `<id> <orig line> <final line> [<lines in group>]` line that starts every entry.
fn parse_entry_header(line: &[u8]) -> Option<(ObjectId, u32, u32)> {
    let mut fields = line.split(|&b| b == b' ');
    let id = ObjectId::from_hex(fields.next()?)?;
    let number = |f: Option<&[u8]>| std::str::from_utf8(f?).ok()?.parse::<u32>().ok();
    let orig = number(fields.next())?;
    let fin = number(fields.next())?;
    Some((id, orig, fin))
}

/// `+hhmm` to minutes.
fn parse_tz(text: &str) -> i32 {
    let value: i32 = text.trim().parse().unwrap_or(0);
    value / 100 * 60 + value % 100
}

/// Parses `git blame --porcelain` output.
pub fn parse_blame(output: &[u8]) -> Result<Blame> {
    let bad = || GitError::Parse("unexpected blame output".into());
    let mut blame = Blame::default();
    // The latest file name of each commit: groups that do not repeat it use it.
    let mut origins: HashMap<ObjectId, Arc<BlameOrigin>> = HashMap::new();
    let mut entry: Option<(ObjectId, u32, u32)> = None;
    let mut previous = None;
    let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
    let mail = |v: &[u8]| {
        let v = v.strip_prefix(b"<").unwrap_or(v);
        text(v.strip_suffix(b">").unwrap_or(v))
    };
    let number = |v: &[u8]| {
        std::str::from_utf8(v)
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0)
    };

    for line in output.split_inclusive(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let Some((id, orig_lineno, final_lineno)) = entry else {
            // Between entries only a new header may appear.
            if !line.is_empty() {
                let header = parse_entry_header(line).ok_or_else(bad)?;
                blame
                    .commits
                    .entry(header.0)
                    .or_insert_with(|| BlameCommit {
                        id: header.0,
                        author: String::new(),
                        author_mail: String::new(),
                        author_time: 0,
                        author_tz_minutes: 0,
                        committer: String::new(),
                        committer_mail: String::new(),
                        committer_time: 0,
                        committer_tz_minutes: 0,
                        summary: String::new(),
                        boundary: false,
                    });
                entry = Some(header);
                previous = None;
            }
            continue;
        };
        if let Some(content) = line.strip_prefix(b"\t") {
            let origin = origins.get(&id).ok_or_else(bad)?;
            blame.lines.push(BlameLine {
                commit: id,
                orig_lineno,
                final_lineno,
                text: text(content),
                origin: Arc::clone(origin),
            });
            entry = None;
            continue;
        }
        let space = line.iter().position(|&b| b == b' ');
        let (key, value) = match space {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &line[line.len()..]),
        };
        let commit = blame.commits.get_mut(&id).ok_or_else(bad)?;
        match key {
            b"author" => commit.author = text(value),
            b"author-mail" => commit.author_mail = mail(value),
            b"author-time" => commit.author_time = number(value),
            b"author-tz" => commit.author_tz_minutes = parse_tz(&text(value)),
            b"committer" => commit.committer = text(value),
            b"committer-mail" => commit.committer_mail = mail(value),
            b"committer-time" => commit.committer_time = number(value),
            b"committer-tz" => commit.committer_tz_minutes = parse_tz(&text(value)),
            b"summary" => commit.summary = text(value),
            b"boundary" => commit.boundary = true,
            // "previous <id> <path>", before "filename".
            b"previous" => {
                let (hex, name) = value.split_at_checked(40).ok_or_else(bad)?;
                let id = ObjectId::from_hex(hex).ok_or_else(bad)?;
                let name = name.strip_prefix(b" ").ok_or_else(bad)?;
                previous = Some((id, path::from_bytes(&path::unquoted(name))));
            }
            b"filename" => {
                let origin = BlameOrigin {
                    path: path::from_bytes(&path::unquoted(value)),
                    previous: previous.take(),
                };
                if origins.get(&id).is_none_or(|o| **o != origin) {
                    origins.insert(id, Arc::new(origin));
                }
            }
            _ => {}
        }
    }
    if entry.is_some() {
        return Err(bad());
    }
    Ok(blame)
}

#[cfg(test)]
mod tests {
    use super::*;

    const README: &[u8] = include_bytes!("../testdata/README.blame");

    fn id(s: &str) -> ObjectId {
        s.parse().unwrap()
    }

    fn header(commit: &str, name: &str, extra: &str, file: &str) -> String {
        format!(
            "author {name}\nauthor-mail <{name}@x>\nauthor-time 100\nauthor-tz -0130\n\
             committer C\ncommitter-mail <c@x>\ncommitter-time 200\ncommitter-tz +0200\n\
             summary s of {commit}\n{extra}filename {file}\n"
        )
    }

    /// Ports `GitModuleTests.ParseGitBlame`.
    #[test]
    fn readme_blame() {
        let blame = parse_blame(README).unwrap();
        assert_eq!(blame.lines.len(), 80);
        let first = &blame.lines[0];
        assert_eq!(first.commit, id("957ff3ce9193fec3bd2578378e71676841804935"));
        assert_eq!(first.text, "# Git Extensions");
        assert_eq!((first.orig_lineno, first.final_lineno), (1, 1));
        assert_eq!(blame.lines[1].commit, first.commit);
        assert_eq!(blame.lines[6].commit, first.commit);
        let last = blame.lines.last().unwrap();
        assert_eq!(last.commit, id("e3268019c66da7534414e9562ececdee5d455b1b"));
        assert_eq!(last.text, "");
        let commit = blame.commit_of(first).unwrap();
        assert_eq!(commit.author, "Henk Westhuis");
        assert_eq!(commit.author_mail, "henk_westhuis@hotmail.com");
        assert_eq!(commit.author_tz_minutes, 120);
        assert_eq!(first.origin.path, Path::new("README.TXT"));
        assert_eq!(
            first.origin.previous,
            Some((
                id("0a2eef9c205040a0067514643c56297c7eeaedce"),
                PathBuf::from("README.TXT")
            ))
        );
        for (n, line) in blame.lines.iter().enumerate() {
            assert_eq!(line.final_lineno, n as u32 + 1);
            assert!(!blame.commit_of(line).unwrap().summary.is_empty());
        }
    }

    #[test]
    fn boundary_uncommitted_rename_crlf_and_quoted_names() {
        let a = "a".repeat(40);
        let z = "0".repeat(40);
        let out = format!(
            "{a} 1 1 1\n{}\tone\r\n{z} 2 2 1\n{}\ttwo\n{a} 2 3\n\tthree",
            header(&a, "Ann", "boundary\n", "\"old\\tname\""),
            header(
                &z,
                "Not Committed Yet",
                &format!("previous {a} old name\n"),
                "new name"
            ),
        );
        let blame = parse_blame(out.as_bytes()).unwrap();
        assert_eq!(blame.lines.len(), 3);
        let boundary = blame.commit_of(&blame.lines[0]).unwrap();
        assert!(boundary.boundary && !boundary.is_uncommitted());
        assert_eq!(boundary.author_tz_minutes, -90);
        assert_eq!(blame.lines[0].text, "one\r");
        assert_eq!(blame.lines[0].origin.path, Path::new("old\tname"));
        assert_eq!(blame.lines[0].origin.previous, None);
        let local = blame.commit_of(&blame.lines[1]).unwrap();
        assert!(local.is_uncommitted() && !local.boundary);
        assert_eq!(blame.lines[1].origin.path, Path::new("new name"));
        assert_eq!(
            blame.lines[1].origin.previous,
            Some((id(&a), PathBuf::from("old name")))
        );
        // A later group of a known commit has no details.
        assert_eq!(blame.lines[2].commit, id(&a));
        assert!(Arc::ptr_eq(&blame.lines[2].origin, &blame.lines[0].origin));
        assert_eq!(
            (blame.lines[2].orig_lineno, blame.lines[2].final_lineno),
            (2, 3)
        );
    }

    /// With `-C` one commit can have lines from several files; git then repeats `filename`.
    #[test]
    fn one_commit_with_two_file_names() {
        let a = "a".repeat(40);
        let out = format!(
            "{a} 1 1 1\n{}\t1\n{a} 1 2 1\nfilename other\n\t2\n",
            header(&a, "Ann", "", "first")
        );
        let blame = parse_blame(out.as_bytes()).unwrap();
        assert_eq!(blame.commits.len(), 1);
        assert_eq!(blame.lines[0].origin.path, Path::new("first"));
        assert_eq!(blame.lines[1].origin.path, Path::new("other"));
    }

    #[test]
    fn empty_and_malformed() {
        assert_eq!(parse_blame(b"").unwrap(), Blame::default());
        assert!(parse_blame(b"nonsense\n").is_err());
        let a = "a".repeat(40);
        assert!(parse_blame(format!("{a} 1 1 1\n").as_bytes()).is_err());
        assert!(parse_blame(format!("{a} 1 1 1\n\tx\n").as_bytes()).is_err());
        assert!(parse_blame(format!("{a} 1 1 1\nprevious x\n").as_bytes()).is_err());
    }
}
