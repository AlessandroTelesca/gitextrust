//! Conflicted files: list them, take one side, delete, mark as solved, save a version.
//!
//! Port of `GitModule.GetConflictsAsync`, `HandleConflictSelectSide`, `HandleConflictsSaveSide`
//! and the context menu of `FormResolveConflicts`. The merge tool is in
//! [`mergetool`](crate::run_merge_tool).
//!
//! Paths are relative to the work tree root and taken literally. Differences from GE:
//!
//! * Taking a side writes exactly the stage's blob and mode to the index
//!   (`update-index --cacheinfo`) instead of `git add`ing the checked out file.
//! * Nothing asks questions here: taking the side that deleted the file is refused, the dialog
//!   offers [`Resolution::Delete`] for it.
//! * A submodule conflict is resolved in the index only; its work tree is not touched.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::diff::{MODE_SUBMODULE, parse_mode};
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::GitRunner;
use crate::sequencer::{Operation, invalid, operation_state};
use crate::status::{Conflict, ConflictKind, Stage};
use crate::worktree::{in_the_way, stage_paths};

const MODE_SYMLINK: u32 = 0o120000;

/// A file with a merge conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictedFile {
    /// Relative to the work tree root.
    pub path: PathBuf,
    /// The kind and the three stages.
    pub conflict: Conflict,
}

impl ConflictedFile {
    /// Some side records a submodule here.
    pub fn is_submodule(&self) -> bool {
        let stages = [self.conflict.base, self.conflict.ours, self.conflict.theirs];
        stages.iter().any(|s| s.mode == crate::diff::MODE_SUBMODULE)
    }
}

/// One version of a conflicted file, by its stage in the index.
///
/// **In a rebase `Ours` and `Theirs` are swapped from the user's point of view**: `Ours` is the
/// commit rebased onto, `Theirs` the user's own commit. Show [`SideLabels::label`], not these
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Stage 1, the common ancestor.
    Base,
    /// Stage 2.
    Ours,
    /// Stage 3.
    Theirs,
}

impl Side {
    /// The stage of `file` this is.
    pub fn stage(self, file: &ConflictedFile) -> Stage {
        match self {
            Side::Base => file.conflict.base,
            Side::Ours => file.conflict.ours,
            Side::Theirs => file.conflict.theirs,
        }
    }
}

/// How [`resolve`] solves a conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// The file as that side has it. For a modify/delete conflict, the side that has the file
    /// keeps the modified version.
    Take(Side),
    /// No file: removed from the index and deleted from the work tree.
    Delete,
}

/// What the two sides of a conflict are, for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideLabels {
    /// Branch or commit of [`Side::Ours`].
    pub ours: String,
    /// Branch or commit of [`Side::Theirs`].
    pub theirs: String,
    /// A rebase: [`Side::Ours`] is "theirs" to the user (GE labels it that way).
    pub swapped: bool,
}

impl SideLabels {
    /// `ours (main)`, `theirs (topic)`, `base`: as GE names the sides.
    pub fn label(&self, side: Side) -> String {
        let (name, ours) = match side {
            Side::Base => return "base".into(),
            Side::Ours => (&self.ours, !self.swapped),
            Side::Theirs => (&self.theirs, self.swapped),
        };
        let word = if ours { "ours" } else { "theirs" };
        format!("{word} ({name})")
    }
}

fn kind_of(base: bool, ours: bool, theirs: bool) -> Option<ConflictKind> {
    Some(match (base, ours, theirs) {
        (true, false, false) => ConflictKind::BothDeleted,
        (false, true, false) => ConflictKind::AddedByUs,
        (true, true, false) => ConflictKind::DeletedByThem,
        (false, false, true) => ConflictKind::AddedByThem,
        (true, false, true) => ConflictKind::DeletedByUs,
        (false, true, true) => ConflictKind::BothAdded,
        (true, true, true) => ConflictKind::BothModified,
        (false, false, false) => return None,
    })
}

/// The records of `ls-files -u -z`: `mode id stage TAB path`, the stages of a path together.
fn parse_unmerged(output: &[u8]) -> Vec<ConflictedFile> {
    let mut files: Vec<(PathBuf, [Stage; 3])> = Vec::new();
    for record in output.split(|&b| b == 0) {
        let Some(tab) = record.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let mut fields = record[..tab].split(|&b| b == b' ');
        let mode = fields.next().and_then(parse_mode);
        let id = fields.next().and_then(ObjectId::from_hex);
        let number = match fields.next() {
            Some(b"1") => 0,
            Some(b"2") => 1,
            Some(b"3") => 2,
            _ => continue,
        };
        let (Some(mode), Some(id)) = (mode, id) else {
            continue;
        };
        let name = path::from_bytes(&record[tab + 1..]);
        if files.last().is_none_or(|(last, _)| *last != name) {
            files.push((name, [Stage::default(); 3]));
        }
        if let Some((_, stages)) = files.last_mut() {
            stages[number] = Stage { mode, id: Some(id) };
        }
    }
    files
        .into_iter()
        .filter_map(|(path, [base, ours, theirs])| {
            let kind = kind_of(base.id.is_some(), ours.id.is_some(), theirs.id.is_some())?;
            let conflict = Conflict {
                kind,
                base,
                ours,
                theirs,
            };
            Some(ConflictedFile { path, conflict })
        })
        .collect()
}

/// The unmerged files of the index, sorted by path. Empty if there is no conflict.
pub fn list_conflicts(runner: &GitRunner) -> Result<Vec<ConflictedFile>> {
    let out = runner.run_ok(["ls-files", "--unmerged", "-z", "--full-name"])?;
    Ok(parse_unmerged(&out.stdout))
}

fn conflict_of(runner: &GitRunner, path: &Path) -> Result<ConflictedFile> {
    list_conflicts(runner)?
        .into_iter()
        .find(|f| f.path == path)
        .ok_or_else(|| invalid(format!("'{}' has no conflict", path.display())))
}

/// The first branch or tag pointing at `id`, else its short form.
fn name_of(runner: &GitRunner, id: &ObjectId) -> Result<String> {
    let points = format!("--points-at={id}");
    let out = runner.run_ok([
        "for-each-ref",
        &points,
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ])?;
    let text = out.stdout_lossy();
    let name = text
        .lines()
        .filter(|r| !r.ends_with("/HEAD"))
        .find_map(|r| {
            ["refs/heads/", "refs/remotes/", "refs/tags/"]
                .iter()
                .find_map(|prefix| r.strip_prefix(prefix))
        });
    Ok(match name {
        Some(name) => name.to_owned(),
        None => short(runner, id)?,
    })
}

fn short(runner: &GitRunner, id: &ObjectId) -> Result<String> {
    let out = runner.run_ok(["rev-parse", "--short", &id.to_hex()])?;
    Ok(out.stdout_lossy().trim().to_owned())
}

fn current_branch(runner: &GitRunner) -> Result<String> {
    let out = runner.run(["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    Ok(if out.success() {
        out.stdout_lossy().trim().to_owned()
    } else {
        "HEAD".into()
    })
}

/// Names for the two sides of the conflicts there are now.
pub fn side_labels(runner: &GitRunner) -> Result<SideLabels> {
    let mut labels = SideLabels {
        ours: current_branch(runner)?,
        // A stash pop, `checkout --merge` or the autostash of a finished operation.
        theirs: "incoming".into(),
        swapped: false,
    };
    let Some(state) = operation_state(runner)? else {
        return Ok(labels);
    };
    match state.operation {
        Operation::Merge => {
            if let Some(id) = &state.current {
                labels.theirs = name_of(runner, id)?;
            }
        }
        Operation::Rebase | Operation::Am => {
            labels.swapped = state.operation == Operation::Rebase;
            let progress = state.rebase.unwrap_or_default();
            if let Some(onto) = &progress.onto {
                labels.ours = name_of(runner, onto)?;
            }
            labels.theirs = match (progress.head_name, &state.current) {
                (Some(branch), _) => branch,
                (None, Some(id)) => short(runner, id)?,
                (None, None) => labels.theirs,
            };
        }
        Operation::CherryPick => {
            if let Some(id) = &state.current {
                labels.theirs = short(runner, id)?;
            }
        }
        Operation::Revert => {
            if let Some(id) = &state.current {
                labels.theirs = format!("revert of {}", short(runner, id)?);
            }
        }
    }
    Ok(labels)
}

/// Only paths below the work tree are touched.
fn inside(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn index_entry(runner: &GitRunner, path: &Path, stage: Stage, id: ObjectId) -> Result<()> {
    let mut entry = format!("{:o},{id},", stage.mode).into_bytes();
    entry.extend_from_slice(path.as_os_str().as_bytes());
    let args: [OsString; 4] = [
        "update-index".into(),
        "--add".into(),
        "--cacheinfo".into(),
        OsString::from_vec(entry),
    ];
    runner.run_ok(args)?;
    Ok(())
}

fn take(runner: &GitRunner, file: &ConflictedFile, side: Side) -> Result<()> {
    let path = &file.path;
    let stage = side.stage(file);
    let Some(id) = stage.id else {
        let who = match side {
            Side::Base => "the common ancestor has",
            Side::Ours => "ours deleted",
            Side::Theirs => "theirs deleted",
        };
        return Err(invalid(format!(
            "{who} '{}', there is no file to take",
            path.display()
        )));
    };
    if stage.mode == MODE_SUBMODULE {
        return index_entry(runner, path, stage, id);
    }
    if in_the_way(runner.cwd(), path) {
        return Err(invalid(format!(
            "something else is where '{}' belongs, move it away first",
            path.display()
        )));
    }
    // Not `checkout-index -f`: it deletes the file before it runs the filters, which may fail.
    let contents = contents(runner, path, stage.mode, id)?;
    let destination = runner.cwd().join(path);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if destination.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        remove_empty_directories(&destination)?;
    }
    if stage.mode == MODE_SYMLINK && links_supported(runner)? {
        let target = OsStr::from_bytes(&contents);
        replace(&destination, |temporary| symlink(target, temporary))?;
    } else {
        let mode = if stage.mode == 0o100755 { 0o777 } else { 0o666 };
        replace(&destination, |temporary| {
            create(temporary, mode)?.write_all(&contents)
        })?;
    }
    index_entry(runner, path, stage, id)?;
    // So that the file does not count as modified; fails harmlessly on other conflicts.
    runner.run(["update-index", "-q", "--unmerged", "--refresh"])?;
    Ok(())
}

/// What the work tree file of a stage holds: the blob through the filters and line ending
/// conversion of `path`, or for a symbolic link its target.
fn contents(runner: &GitRunner, path: &Path, mode: u32, id: ObjectId) -> Result<Vec<u8>> {
    let args: Vec<OsString> = if mode == MODE_SYMLINK {
        vec![
            "cat-file".into(),
            "blob".into(),
            id.to_hex().to_string().into(),
        ]
    } else {
        let mut at = OsString::from("--path=");
        at.push(path);
        vec![
            "cat-file".into(),
            "--filters".into(),
            at,
            id.to_hex().to_string().into(),
        ]
    };
    Ok(runner.run_ok(args)?.stdout)
}

fn links_supported(runner: &GitRunner) -> Result<bool> {
    let out = runner.run(["config", "--bool", "--get", "core.symlinks"])?;
    Ok(out.stdout_lossy().trim() != "false")
}

/// Removes a tree of empty directories; fails on the first file.
fn remove_empty_directories(directory: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        remove_empty_directories(&entry?.path())?;
    }
    std::fs::remove_dir(directory)
}

fn create(path: &Path, mode: u32) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
}

/// Puts what `make` creates in place of `destination` in one step; on failure what is there
/// stays.
fn replace(destination: &Path, make: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<()> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let directory = destination
        .parent()
        .ok_or_else(|| invalid("no directory to write to"))?;
    let temporary = directory.join(format!(
        ".gitextrust-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let made = make(&temporary).and_then(|()| std::fs::rename(&temporary, destination));
    if let Err(e) = made {
        let _ = std::fs::remove_file(&temporary);
        return Err(GitError::Io(e));
    }
    Ok(())
}

/// Every directory above `path` is a real one, not a link leading somewhere else.
pub(crate) fn below_directories(root: &Path, path: &Path) -> bool {
    path.ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .all(|p| root.join(p).symlink_metadata().is_ok_and(|m| m.is_dir()))
}

/// Solves the conflict of one file and marks it as solved.
///
/// **This overwrites (or deletes) the file in the work tree**, including a partial manual
/// resolution; ask first where that matters. To keep the file as it is now use
/// [`mark_resolved`].
///
/// [`InvalidInput`](std::io::ErrorKind::InvalidInput) if the file has no conflict, if the side
/// does not have the file, or if a directory with files is where it belongs.
pub fn resolve(runner: &GitRunner, path: &Path, resolution: Resolution) -> Result<()> {
    if !inside(path) {
        return Err(invalid(format!("'{}' is not a file", path.display())));
    }
    let writer = runner
        .clone()
        .with_read_only(false)
        .with_env("GIT_LITERAL_PATHSPECS", "1");
    let file = conflict_of(&writer, path)?;
    match resolution {
        Resolution::Take(side) => take(&writer, &file, side),
        Resolution::Delete => {
            let args: [OsString; 6] = [
                "rm".into(),
                "--cached".into(),
                "--force".into(),
                "--quiet".into(),
                "--".into(),
                path.into(),
            ];
            writer.run_ok(args)?;
            let stages = [file.conflict.ours, file.conflict.theirs];
            // Through a link in place of a directory another file would be hit.
            if stages.iter().any(|s| s.mode == MODE_SUBMODULE)
                || !below_directories(writer.cwd(), path)
            {
                return Ok(());
            }
            let full = writer.cwd().join(path);
            match full.symlink_metadata() {
                // A directory there is not the conflicted file.
                Ok(m) if !m.is_dir() => Ok(std::fs::remove_file(full)?),
                _ => Ok(()),
            }
        }
    }
}

/// Marks files as solved as they are in the work tree (`git add`; a missing file is solved as
/// deleted). Conflict markers are not looked for.
pub fn mark_resolved<P: AsRef<Path>>(runner: &GitRunner, paths: &[P]) -> Result<()> {
    stage_paths(runner, paths)
}

/// Writes one version of a conflicted file to `destination` (absolute, or relative to the work
/// tree), with the work tree's filters and line endings, replacing what is there only once it is
/// completely written. A symbolic link is written as a file with its target.
///
/// [`InvalidInput`](std::io::ErrorKind::InvalidInput) if the side does not have the file, or for
/// a submodule.
pub fn write_conflict_stage(
    runner: &GitRunner,
    path: &Path,
    side: Side,
    destination: &Path,
) -> Result<()> {
    let file = conflict_of(runner, path)?;
    let stage = side.stage(&file);
    let Some(id) = stage.id else {
        return Err(invalid(format!(
            "that side has no file '{}'",
            path.display()
        )));
    };
    if stage.mode == MODE_SUBMODULE {
        return Err(invalid("a submodule has no contents to save"));
    }
    let contents = contents(runner, path, stage.mode, id)?;

    let destination = runner.cwd().join(destination);
    let mode = if stage.mode == 0o100755 { 0o777 } else { 0o666 };
    replace(&destination, |temporary| {
        let mut out = create(temporary, mode)?;
        out.write_all(&contents)?;
        // The permissions of a file that is replaced stay.
        match destination.symlink_metadata() {
            Ok(old) if old.is_file() => {
                out.set_permissions(std::fs::Permissions::from_mode(old.permissions().mode()))
            }
            _ => Ok(()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_give_the_kind() {
        let id = |c: char| c.to_string().repeat(40);
        let out = format!(
            "100644 {a} 1\tboth\0100644 {a} 2\tboth\0100755 {b} 3\tboth\0\
             100644 {a} 1\tgone\0100644 {a} 3\tnew\nline\0",
            a = id('a'),
            b = id('b'),
        );
        let files = parse_unmerged(out.as_bytes());
        let kinds: Vec<_> = files.iter().map(|f| f.conflict.kind).collect();
        assert_eq!(
            kinds,
            [
                ConflictKind::BothModified,
                ConflictKind::BothDeleted,
                ConflictKind::AddedByThem
            ]
        );
        assert_eq!(files[0].conflict.theirs.mode, 0o100755);
        assert_eq!(files[2].path, Path::new("new\nline"));
    }

    #[test]
    fn labels_swap_in_a_rebase() {
        let mut labels = SideLabels {
            ours: "main".into(),
            theirs: "topic".into(),
            swapped: false,
        };
        assert_eq!(labels.label(Side::Ours), "ours (main)");
        assert_eq!(labels.label(Side::Theirs), "theirs (topic)");
        labels.swapped = true;
        assert_eq!(labels.label(Side::Ours), "theirs (main)");
        assert_eq!(labels.label(Side::Theirs), "ours (topic)");
    }
}
