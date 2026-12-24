//! The reflogs: which refs have one, and the entries of a ref.
//!
//! Port of `FormReflog` (`git reflog --no-abbrev --format="%H %gd: %gs" <ref>`). GE offers HEAD
//! and every local and remote branch; [`reflog_refs`] lists the refs that do have a reflog.
//! GE shows no date; [`ReflogEntry::time`] is extra.
//!
//! A selector (`main@{2}`) shifts with every new entry: act on [`ReflogEntry::id`].

use std::io;
use std::path::Path;

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::{CancelToken, GitRunner};
use crate::stash::git_version;

/// One entry of a reflog, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    /// The number in [`selector`](Self::selector). Numbers can be skipped: git counts entries it
    /// does not list, such as the deletion half of a branch rename.
    pub index: usize,
    /// `main@{2}`, with the short name git gives the ref.
    pub selector: String,
    /// What the ref was from then on.
    pub id: ObjectId,
    /// When, in seconds since the epoch.
    pub time: i64,
    /// What happened, e.g. `commit (amend): subject` (GE's "Action" column). Bytes that are not
    /// UTF-8 are replaced.
    pub subject: String,
}

impl ReflogEntry {
    /// The part of the subject before the first `": "`: `commit (amend)`, `reset`.
    pub fn action(&self) -> &str {
        self.subject
            .split_once(": ")
            .map_or(&self.subject, |(action, _)| action)
    }

    /// The rest of the subject, empty if there is none.
    pub fn message(&self) -> &str {
        self.subject.split_once(": ").map_or("", |(_, rest)| rest)
    }
}

/// `HEAD` first, then local branches, remote branches and the rest.
fn order(name: &str) -> (u8, &str) {
    let group = match name {
        "HEAD" => 0,
        _ if name.starts_with("refs/heads/") => 1,
        _ if name.starts_with("refs/remotes/") => 2,
        _ => 3,
    };
    (group, name)
}

/// The refs that have a reflog, by full name: `HEAD`, `refs/heads/main`, `refs/stash`, ...
pub fn reflog_refs(runner: &GitRunner) -> Result<Vec<String>> {
    let mut names = if git_version(runner)? >= (2, 45) {
        let out = runner.run_ok(["reflog", "list"])?;
        out.stdout_lossy().lines().map(str::to_owned).collect()
    } else {
        // Before `reflog list` there were only files: HEAD's in the git directory, those of
        // refs in the common one.
        let out = runner.run_ok(["rev-parse", "--git-dir", "--git-common-dir"])?;
        let mut lines = out.stdout.split(|&b| b == b'\n');
        let mut directory = || {
            let line = lines.next().unwrap_or_default();
            runner.cwd().join(path::from_bytes(line))
        };
        let (own, common) = (directory(), directory());
        let mut names = Vec::new();
        if own.join("logs/HEAD").is_file() {
            names.push("HEAD".to_owned());
        }
        logs_below(&common.join("logs/refs"), "refs", &mut names)?;
        names
    };
    names.sort_by(|a, b| order(a).cmp(&order(b)));
    names.dedup();
    Ok(names)
}

fn logs_below(directory: &Path, name: &str, found: &mut Vec<String>) -> Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let name = format!("{name}/{}", entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            logs_below(&entry.path(), &name, found)?;
        } else {
            found.push(name);
        }
    }
    Ok(())
}

/// The NUL separated fields of `git log --walk-reflogs` with `format`, `n` per entry.
fn walk(
    runner: &GitRunner,
    ref_name: &str,
    format: &str,
    date: bool,
    max_count: Option<usize>,
    token: &CancelToken,
) -> Result<Vec<u8>> {
    let mut args = vec![
        "-c".to_owned(),
        "log.showSignature=false".to_owned(),
        "log".to_owned(),
        "--walk-reflogs".to_owned(),
        "-z".to_owned(),
        "--encoding=UTF-8".to_owned(),
        format!("--format={format}"),
    ];
    if date {
        args.push("--date=unix".to_owned());
    }
    if let Some(n) = max_count {
        args.push(format!("--max-count={n}"));
    }
    args.push("--end-of-options".to_owned());
    args.push(ref_name.to_owned());
    args.push("--".to_owned());
    let mut out = runner.run_ok_with(args, token.clone())?.stdout;
    if out.last() == Some(&0) {
        out.pop();
    }
    Ok(out)
}

/// The text between the braces of the last `@{` of a selector.
fn braced(selector: &[u8]) -> Option<(&str, &str)> {
    let text = std::str::from_utf8(selector).ok()?;
    let (name, rest) = text.rsplit_once("@{")?;
    Some((name, rest.strip_suffix('}')?))
}

fn entries(dated: &[u8], numbered: &[u8]) -> Option<Vec<ReflogEntry>> {
    if dated.is_empty() {
        return Some(Vec::new());
    }
    let dated: Vec<&[u8]> = dated.split(|&b| b == 0).collect();
    let numbered: Vec<&[u8]> = numbered.split(|&b| b == 0).collect();
    let (dated, rest) = dated.as_chunks::<3>();
    let (numbered, more) = numbered.as_chunks::<2>();
    if !rest.is_empty() || !more.is_empty() || dated.len() != numbered.len() {
        return None;
    }
    dated
        .iter()
        .zip(numbered)
        .map(|([id, when, subject], [same, selector])| {
            let (name, index) = braced(selector)?;
            let index = index.parse().ok()?;
            (id == same).then_some(())?;
            Some(ReflogEntry {
                index,
                selector: format!("{name}@{{{index}}}"),
                id: ObjectId::from_hex(id)?,
                time: braced(when)?.1.parse().ok()?,
                subject: String::from_utf8_lossy(subject).into_owned(),
            })
        })
        .collect()
}

/// The reflog of `ref_name` (a full name from [`reflog_refs`], or `HEAD`), newest first; with
/// `max_count` only that many. Empty for a ref without a reflog, and for `HEAD` on an unborn
/// branch. A ref that does not exist is [`GitError::Failed`].
pub fn read_reflog(
    runner: &GitRunner,
    ref_name: &str,
    max_count: Option<usize>,
    token: CancelToken,
) -> Result<Vec<ReflogEntry>> {
    if ref_name.starts_with('-') || ref_name.contains('\0') {
        return Err(GitError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("'{ref_name}' is not a ref"),
        )));
    }
    if ref_name == "HEAD" {
        let head = runner.run(["rev-parse", "--verify", "--quiet", "HEAD"])?;
        if !head.success() {
            return Ok(Vec::new());
        }
    }
    // git prints either the number or the date of an entry, so it is asked twice. An entry
    // written in between shifts the two lists against each other.
    for _ in 0..3 {
        let dated = walk(
            runner,
            ref_name,
            "%H%x00%gd%x00%gs",
            true,
            max_count,
            &token,
        )?;
        let numbered = walk(runner, ref_name, "%H%x00%gd", false, max_count, &token)?;
        if let Some(found) = entries(&dated, &numbered) {
            return Ok(found);
        }
    }
    Err(GitError::Parse(format!("reflog of {ref_name}")))
}
