//! Diffs of the work tree and the index, and staging, unstaging and discarding whole files.
//!
//! Port of `Commands.GetCurrentChanges`, `GitModule.StageFiles`, `UnstageFiles`,
//! `BatchUnstageFiles` and `ResetChanges` (`GitCommands/Git/`).
//!
//! Nothing here is cached: all of it reads or writes the index and the work tree. Every
//! function expects a runner rooted at the work tree root ([`RepoInfo::runner`]) and paths
//! relative to it, taken literally (no globs, no pathspec magic).
//!
//! [`RepoInfo::runner`]: crate::RepoInfo::runner

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use crate::diff::{ChangeStatus, MODE_SUBMODULE};
use crate::error::{GitError, Result};
use crate::patch::{FileDiff, IgnoreWhitespace, PatchOptions, split_patch};
use crate::runner::{GitRunner, os_bytes};
use crate::status::{StatusEntry, StatusOptions, status};

/// The arguments of `git diff`, as `Commands.GetCurrentChanges`, plus the settings that keep the
/// output applicable whatever the user's configuration says.
fn diff_args(options: &PatchOptions) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--literal-pathspecs",
        "-c",
        "core.quotepath=false",
        "-c",
        "core.safecrlf=false",
        "-c",
        "diff.noprefix=false",
        "-c",
        "diff.mnemonicprefix=false",
        "-c",
        "diff.ignoresubmodules=none",
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "--find-copies",
        "--submodule=short",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(format!("--unified={}", options.context_lines).into());
    match options.ignore_whitespace {
        IgnoreWhitespace::None => {}
        IgnoreWhitespace::AtEol => args.push("--ignore-space-at-eol".into()),
        IgnoreWhitespace::Changes => args.push("--ignore-space-change".into()),
        IgnoreWhitespace::All => args.push("--ignore-all-space".into()),
    }
    args
}

/// The entries of `output` that belong to `path`.
fn file_entries(output: &[u8], path: &Path) -> FileDiff {
    let mut diff = FileDiff::default();
    for (file, range) in split_patch(output) {
        if file.path() == Some(path) {
            diff.raw.extend_from_slice(&output[range]);
            diff.files.push(file);
        }
    }
    diff
}

/// The changes of the work tree against the index for one file of the status.
///
/// An untracked file is shown as a new file (`git diff --no-index /dev/null <path>`). An
/// untracked nested repository (a path ending in `/`) gives an empty diff. A conflicted file
/// gives a combined diff without hunks. Read the status again after writing: a stale
/// `untracked` entry shows the whole file although parts of it are staged.
pub fn unstaged_diff(
    runner: &GitRunner,
    entry: &StatusEntry,
    options: &PatchOptions,
) -> Result<FileDiff> {
    let mut args = diff_args(options);
    if entry.untracked || entry.ignored {
        if os_bytes(entry.path.as_os_str()).ends_with(b"/") {
            return Ok(FileDiff::default());
        }
        args.push("--no-index".into());
        args.push("--".into());
        args.push("/dev/null".into());
        args.push((&entry.path).into());
        // --no-index exits with 1 when the sides differ, and also when it cannot read a file.
        let out = runner.run(&args)?;
        if !matches!(out.code, Some(0 | 1)) || (out.stdout.is_empty() && !out.stderr.is_empty()) {
            return Err(GitError::Failed {
                args: format!("diff --no-index /dev/null {}", entry.path.display()),
                code: out.code,
                stderr: out.stderr_lossy(),
            });
        }
        return Ok(file_entries(&out.stdout, &entry.path));
    }
    args.push("--".into());
    args.push((&entry.path).into());
    let diff = file_entries(&runner.run_ok(args)?.stdout, &entry.path);
    Ok(mark_submodule(diff, entry))
}

/// git leaves out the mode of a submodule that is only dirty: take it from the status, so that
/// [`FilePatch::is_submodule`](crate::FilePatch::is_submodule) holds.
fn mark_submodule(mut diff: FileDiff, entry: &StatusEntry) -> FileDiff {
    if entry.submodule.is_some() {
        for file in &mut diff.files {
            if file.old_mode.is_none() && file.new_mode.is_none() {
                file.old_mode = Some(MODE_SUBMODULE);
                file.new_mode = Some(MODE_SUBMODULE);
            }
        }
    }
    diff
}

/// The changes of the index against HEAD for one file of the status (on an unborn branch: the
/// whole file). For a staged rename or copy the source is passed to git too.
pub fn staged_diff(
    runner: &GitRunner,
    entry: &StatusEntry,
    options: &PatchOptions,
) -> Result<FileDiff> {
    let mut args = diff_args(options);
    args.push("--cached".into());
    args.push("--".into());
    let renamed = matches!(
        entry.staged,
        Some(ChangeStatus::Renamed { .. } | ChangeStatus::Copied { .. })
    );
    if let Some(orig) = entry.orig_path.as_ref().filter(|_| renamed) {
        args.push(orig.into());
    }
    args.push((&entry.path).into());
    Ok(file_entries(&runner.run_ok(args)?.stdout, &entry.path))
}

/// NUL-terminated paths for `--stdin -z` and `--pathspec-file-nul`, without the trailing `/` of
/// a nested repository.
fn nul_list<P: AsRef<Path>>(paths: &[P]) -> Vec<u8> {
    let mut list = Vec::new();
    for path in paths {
        let bytes = os_bytes(path.as_ref().as_os_str());
        list.extend_from_slice(bytes.strip_suffix(b"/").unwrap_or(bytes));
        list.push(0);
    }
    list
}

/// Runs a writing command that reads `paths` from stdin. Does nothing without paths: for git an
/// empty pathspec means everything.
fn with_paths<P: AsRef<Path>>(runner: &GitRunner, args: &[&str], paths: &[P]) -> Result<()> {
    if !paths.is_empty() {
        runner
            .clone()
            .with_read_only(false)
            .run_ok_with_input(args, &nul_list(paths))?;
    }
    Ok(())
}

/// Stages whole files as they are in the work tree: new and modified ones are added, missing
/// ones removed, conflicted ones marked resolved (`StageFiles`, `update-index`).
pub fn stage_paths<P: AsRef<Path>>(runner: &GitRunner, paths: &[P]) -> Result<()> {
    with_paths(
        runner,
        &[
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ],
        paths,
    )
}

/// Makes the index of these files equal to HEAD again (`git reset`); on an unborn branch they
/// are removed from the index. The work tree is not touched. To unstage a rename pass both
/// paths ([`StatusEntry::paths`]).
pub fn unstage_paths<P: AsRef<Path>>(runner: &GitRunner, paths: &[P]) -> Result<()> {
    let head = runner.run(["rev-parse", "--quiet", "--verify", "HEAD"])?;
    let args: &[&str] = if head.success() {
        &[
            "--literal-pathspecs",
            "reset",
            "--quiet",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]
    } else {
        &[
            "--literal-pathspecs",
            "rm",
            "--cached",
            "-r",
            "--quiet",
            "--force",
            "--ignore-unmatch",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]
    };
    with_paths(runner, args, paths)
}

/// What [`reset_paths_worktree`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResetReport {
    /// Restored from the index.
    pub restored: Vec<PathBuf>,
    /// Deleted new files.
    pub deleted: Vec<PathBuf>,
    /// Left alone: new files without `delete_untracked`, conflicts, submodules, nested
    /// repositories, and files whose restoring would remove something else (a directory with
    /// files where the file was, or a file where one of its directories was).
    pub skipped: Vec<PathBuf>,
}

/// `git checkout` removes whatever stands where the file belongs, untracked files included.
pub(crate) fn in_the_way(root: &Path, path: &Path) -> bool {
    let is_dir = |p: &Path| root.join(p).symlink_metadata().map(|m| m.is_dir());
    let parents = path
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty());
    let file_as_parent = parents.into_iter().any(|p| matches!(is_dir(p), Ok(false)));
    file_as_parent || (matches!(is_dir(path), Ok(true)) && holds_files(&root.join(path)))
}

/// Anything but (empty) directories below `dir`; also `true` if it cannot be read.
fn holds_files(dir: &Path) -> bool {
    let Ok(mut entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries.any(|e| {
        e.is_ok_and(|e| !e.file_type().is_ok_and(|t| t.is_dir()) || holds_files(&e.path()))
    })
}

/// Discards the unstaged changes of these files: tracked ones are restored from the index
/// (`git checkout -- <paths>`), staged changes stay. New files (untracked, or added with
/// `--intent-to-add`) are **deleted** only if `delete_untracked` is set. Directories are never
/// deleted. Paths without unstaged changes are ignored.
pub fn reset_paths_worktree<P: AsRef<Path>>(
    runner: &GitRunner,
    paths: &[P],
    delete_untracked: bool,
) -> Result<ResetReport> {
    let mut report = ResetReport::default();
    if paths.is_empty() {
        return Ok(report);
    }
    let current = status(runner, &StatusOptions::default())?;
    let mut intent_to_add = Vec::new();
    for path in paths {
        let path = path.as_ref();
        let Some(entry) = current.entry(path).filter(|e| e.unstaged.is_some()) else {
            continue;
        };
        let new = entry.untracked
            || matches!(
                entry.unstaged,
                Some(
                    ChangeStatus::Added
                        | ChangeStatus::Renamed { .. }
                        | ChangeStatus::Copied { .. }
                )
            );
        if entry.conflict.is_some() || entry.submodule.is_some() || entry.ignored {
            report.skipped.push(path.to_owned());
        } else if !new {
            report.restored.push(path.to_owned());
        } else {
            let inside = path.components().all(|c| matches!(c, Component::Normal(_)));
            let file = runner.cwd().join(path);
            let directory = os_bytes(path.as_os_str()).ends_with(b"/") || file.is_dir();
            if !delete_untracked || !inside || (directory && !file.is_symlink()) {
                report.skipped.push(path.to_owned());
                continue;
            }
            if !entry.untracked {
                intent_to_add.push(path);
            }
            // An intent-to-add rename: the source comes back.
            if let (Some(orig), Some(ChangeStatus::Renamed { .. })) =
                (&entry.orig_path, entry.unstaged)
            {
                report.restored.push(orig.clone());
            }
            std::fs::remove_file(file)?;
            report.deleted.push(path.to_owned());
        }
    }
    with_paths(
        runner,
        &[
            "--literal-pathspecs",
            "rm",
            "--cached",
            "--quiet",
            "--force",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &intent_to_add,
    )?;
    // Checked after the deletions, which may have cleared the way.
    let (blocked, restored): (Vec<_>, Vec<_>) = std::mem::take(&mut report.restored)
        .into_iter()
        .partition(|path| in_the_way(runner.cwd(), path));
    report.restored = restored;
    report.skipped.extend(blocked);
    with_paths(
        runner,
        &[
            "--literal-pathspecs",
            "checkout",
            "--quiet",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ],
        &report.restored,
    )?;
    Ok(report)
}
