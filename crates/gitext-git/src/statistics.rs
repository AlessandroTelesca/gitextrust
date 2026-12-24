//! What the plugin "Statistics" counts (GE's `FormGitStatistics`): commits per author, and the
//! files of the commit HEAD points at, with their contents.

use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::runner::{CancelToken, GitRunner};
use crate::tree::{TreeEntry, parse_tree};

/// The commits of all refs without the merges, by author name (`.mailmap` applies), the author
/// with the most first: GE's `GetCommitsByContributor`.
pub fn commits_by_author(runner: &GitRunner, cancel: &CancelToken) -> Result<Vec<(String, u64)>> {
    let args = ["shortlog", "--all", "-s", "-n", "--no-merges"];
    let out = runner.run_ok_with(args, cancel.clone())?.stdout_lossy();
    Ok(out
        .lines()
        .filter_map(|line| {
            let (count, name) = line.split_once('\t')?;
            Some((name.to_owned(), count.trim().parse().ok()?))
        })
        .collect())
}

/// Every file, symbolic link and submodule of the commit HEAD points at; `name` is the whole
/// path. Empty without a commit.
pub fn committed_files(runner: &GitRunner, cancel: &CancelToken) -> Result<Vec<TreeEntry>> {
    let head = runner.run(["rev-parse", "--verify", "-q", "HEAD^{commit}"])?;
    if !head.success() {
        return Ok(Vec::new());
    }
    let args = ["ls-tree", "-r", "-z", "--full-tree", "HEAD"];
    Ok(parse_tree(
        &runner.run_ok_with(args, cancel.clone())?.stdout,
    ))
}

/// The contents of the blobs `ids`, in their order; `None` for one that is not there (a partial
/// clone). One `cat-file --batch` for all of them, so ask for a batch of a sensible size.
pub fn read_blobs(runner: &GitRunner, ids: &[ObjectId]) -> Result<Vec<Option<Vec<u8>>>> {
    let mut input = Vec::new();
    for id in ids {
        input.extend_from_slice(id.to_hex().as_bytes());
        input.push(b'\n');
    }
    let out = runner.run_ok_with_input(["cat-file", "--batch"], &input)?;
    let mut rest = out.stdout.as_slice();
    let mut blobs = Vec::with_capacity(ids.len());
    let cut = || GitError::Parse("cat-file --batch: output cut off".into());
    for _ in ids {
        // `<id> <type> <size>\n<contents>\n` or `<id> missing\n`
        let end = rest.iter().position(|&b| b == b'\n').ok_or_else(cut)?;
        let header = &rest[..end];
        rest = &rest[end + 1..];
        if header.ends_with(b" missing") {
            blobs.push(None);
            continue;
        }
        let size = header
            .rsplit(|&b| b == b' ')
            .next()
            .and_then(|s| std::str::from_utf8(s).ok()?.parse::<usize>().ok())
            .ok_or_else(cut)?;
        let data = rest.get(..size).ok_or_else(cut)?;
        blobs.push(Some(data.to_vec()));
        rest = rest.get(size + 1..).ok_or_else(cut)?;
    }
    Ok(blobs)
}
