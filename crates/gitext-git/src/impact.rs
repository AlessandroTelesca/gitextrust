//! The history as the plugin "Impact Graph" reads it (GE's `ImpactLoader`): day, author and
//! changed lines of every commit of all refs that is no merge.

use std::io::{BufRead, BufReader};

use crate::error::{GitError, Result};
use crate::runner::{CancelToken, GitRunner};

/// One commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImpactCommit {
    /// The author date, `YYYY-MM-DD`, in the author's time zone.
    pub day: String,
    /// The author's name after `.mailmap`.
    pub author: String,
    /// Lines added and deleted; binary files count none, copies and renames what changed.
    pub added: u64,
    pub deleted: u64,
}

/// How many commits [`read_impact`] will tell of.
pub fn impact_commit_count(runner: &GitRunner, cancel: &CancelToken) -> Result<usize> {
    let args = ["rev-list", "--count", "--all", "--no-merges"];
    let out = runner.run_ok_with(args, cancel.clone())?.stdout_lossy();
    Ok(out.trim().parse().unwrap_or(0))
}

/// `commit` is told of each commit, newest first, while git still reads the history: with the
/// copy detection of GE this takes long in a large repository.
pub fn read_impact(
    runner: &GitRunner,
    cancel: &CancelToken,
    commit: &mut dyn FnMut(ImpactCommit),
) -> Result<()> {
    let args = [
        "log",
        "--format=tformat:%x01%ad%x01%aN",
        "--numstat",
        "--date=short",
        "--find-copies",
        "--all",
        "--no-merges",
        "--no-show-signature",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--",
    ];
    let mut stream = runner.stream_with(args, cancel.clone())?;
    let mut reader = BufReader::with_capacity(1 << 16, &mut stream);
    let mut line = Vec::new();
    let mut current: Option<ImpactCommit> = None;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let text = line.strip_suffix(b"\n").unwrap_or(&line);
        if let Some(header) = text.strip_prefix(b"\x01") {
            if let Some(done) = current.take() {
                commit(done);
            }
            let mut fields = header.splitn(2, |&b| b == 1);
            let day = String::from_utf8_lossy(fields.next().unwrap_or_default()).into_owned();
            let author = String::from_utf8_lossy(fields.next().unwrap_or_default()).into_owned();
            current = Some(ImpactCommit {
                day,
                author,
                added: 0,
                deleted: 0,
            });
        } else if let Some(current) = &mut current {
            // `<added>\t<deleted>\t<path>`, `-` for binary files.
            let mut fields = text.split(|&b| b == b'\t');
            let mut number = || {
                let field = fields.next().and_then(|f| std::str::from_utf8(f).ok());
                field.and_then(|f| f.parse::<u64>().ok()).unwrap_or(0)
            };
            current.added += number();
            current.deleted += number();
        }
    }
    drop(reader);
    stream.finish()?;
    if let Some(done) = current {
        commit(done);
    }
    Ok(())
}
