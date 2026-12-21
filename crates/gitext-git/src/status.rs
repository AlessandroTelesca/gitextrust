//! Working-tree status for the commit dialog.
//!
//! Port of `GitCommands/Git/GetAllChangedFilesOutputParser.cs`
//! (`GetAllChangedFilesFromString_v2`) and `Commands.GetAllChangedFiles`. The C# makes one
//! `GitItemStatus` per side; here one [`StatusEntry`] holds both sides of a path, and
//! [`WorkTreeStatus::staged_files`] / [`WorkTreeStatus::unstaged_files`] give the two lists of
//! `FormCommit`.
//!
//! # Command
//!
//! ```text
//! git -c diff.ignoresubmodules=none status --porcelain=v2 -z --branch --ahead-behind
//!     --untracked-files=all [--ignored]
//! ```
//!
//! `--untracked-files` (all) is what GE's commit dialog uses (`UntrackedFilesMode.Default`).

use std::path::{Path, PathBuf};

use crate::diff::{ChangeStatus, parse_mode};
use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::GitRunner;

/// What to list besides the changes of tracked files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusOptions {
    /// Untracked files, every file of an untracked directory (the default).
    pub untracked: bool,
    /// Ignored files too.
    pub ignored: bool,
}

impl Default for StatusOptions {
    fn default() -> Self {
        StatusOptions {
            untracked: true,
            ignored: false,
        }
    }
}

/// The `# branch.*` headers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchStatus {
    /// The commit checked out; `None` on an unborn branch.
    pub oid: Option<ObjectId>,
    /// Short branch name; `None` if HEAD is detached.
    pub head: Option<String>,
    /// Upstream branch, e.g. `origin/main`.
    pub upstream: Option<String>,
    /// Commits ahead of and behind the upstream; `None` without an upstream (or if it is gone).
    pub ahead_behind: Option<(u32, u32)>,
}

/// The kind of a merge conflict (the `XY` of an unmerged entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictKind {
    /// `DD`
    BothDeleted,
    /// `AU`
    AddedByUs,
    /// `UD`
    DeletedByThem,
    /// `UA`
    AddedByThem,
    /// `DU`
    DeletedByUs,
    /// `AA`
    BothAdded,
    /// `UU`
    BothModified,
}

/// One index stage of a conflicted file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stage {
    /// File mode, 0 if the side does not have the file.
    pub mode: u32,
    /// Blob id, `None` if the side does not have the file.
    pub id: Option<ObjectId>,
}

/// A merge conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conflict {
    /// How the two sides conflict.
    pub kind: ConflictKind,
    /// Stage 1, the common ancestor.
    pub base: Stage,
    /// Stage 2, "ours".
    pub ours: Stage,
    /// Stage 3, "theirs".
    pub theirs: Stage,
}

/// What is different inside a submodule (`S<c><m><u>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubmoduleState {
    /// Another commit is checked out than the index records.
    pub commit_changed: bool,
    /// It has changes of tracked files.
    pub modified: bool,
    /// It has untracked files.
    pub untracked: bool,
}

impl SubmoduleState {
    /// The submodule's own work tree has changes (`GitItemStatus.IsDirty`).
    pub fn is_dirty(&self) -> bool {
        self.modified || self.untracked
    }
}

/// One path of the status output.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusEntry {
    /// Path relative to the work tree root. An untracked nested repository ends in `/`.
    pub path: PathBuf,
    /// Source of a rename or copy.
    pub orig_path: Option<PathBuf>,
    /// Change from HEAD to the index, `None` if there is none.
    pub staged: Option<ChangeStatus>,
    /// Change from the index to the work tree, `None` if there is none. `Added` for untracked
    /// and ignored files (and for `git add --intent-to-add`), as in GE.
    pub unstaged: Option<ChangeStatus>,
    /// Not in the index and not ignored.
    pub untracked: bool,
    /// Ignored (only with [`StatusOptions::ignored`]).
    pub ignored: bool,
    /// Set for unmerged paths.
    pub conflict: Option<Conflict>,
    /// Set for submodules.
    pub submodule: Option<SubmoduleState>,
    /// Mode in HEAD, 0 if absent (also for untracked and unmerged entries).
    pub head_mode: u32,
    /// Mode in the index.
    pub index_mode: u32,
    /// Mode in the work tree.
    pub worktree_mode: u32,
    /// Blob or submodule commit in HEAD.
    pub head_id: Option<ObjectId>,
    /// Blob or submodule commit in the index.
    pub index_id: Option<ObjectId>,
}

impl StatusEntry {
    /// The source (for a rename or copy) and the path: what to pass to
    /// [`unstage_paths`](crate::unstage_paths) to unstage a rename completely.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.orig_path
            .as_deref()
            .into_iter()
            .chain(std::iter::once(self.path.as_path()))
    }
}

/// The result of [`status`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkTreeStatus {
    /// Branch and upstream.
    pub branch: BranchStatus,
    /// All reported paths, in git's order.
    pub entries: Vec<StatusEntry>,
}

impl WorkTreeStatus {
    /// Work tree against index, untracked files included ("Unstaged changes").
    pub fn unstaged_files(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.unstaged.is_some())
    }

    /// Index against HEAD (on an unborn branch: against nothing) ("Staged changes").
    pub fn staged_files(&self) -> impl Iterator<Item = &StatusEntry> {
        self.entries.iter().filter(|e| e.staged.is_some())
    }

    /// The entry of `path`.
    pub fn entry(&self, path: &Path) -> Option<&StatusEntry> {
        self.entries.iter().find(|e| e.path == path)
    }

    /// Any path is in a merge conflict (committing is not possible).
    pub fn has_conflicts(&self) -> bool {
        self.entries.iter().any(|e| e.conflict.is_some())
    }
}

/// Reads the status of the work tree. Never cached.
pub fn status(runner: &GitRunner, options: &StatusOptions) -> Result<WorkTreeStatus> {
    let mut args = vec![
        "-c",
        "diff.ignoresubmodules=none",
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--ahead-behind",
    ];
    args.push(if options.untracked {
        "--untracked-files=all"
    } else {
        "--untracked-files=no"
    });
    if options.ignored {
        args.push("--ignored");
    }
    Ok(parse_status(&runner.run_ok(args)?.stdout))
}

/// Parses `git status --porcelain=v2 -z`. Like the C#, records that are not understood (e.g.
/// warnings mixed into the output) are skipped.
pub fn parse_status(output: &[u8]) -> WorkTreeStatus {
    let mut result = WorkTreeStatus::default();
    let mut records = output.split(|&b| b == 0);
    while let Some(record) = records.next() {
        if let Some(header) = record.strip_prefix(b"# ") {
            parse_header(header, &mut result.branch);
            continue;
        }
        let entry = match record {
            [b'?', b' ', name @ ..] if !name.is_empty() => Some(StatusEntry {
                path: path::from_bytes(name),
                unstaged: Some(ChangeStatus::Added),
                untracked: true,
                ..StatusEntry::default()
            }),
            [b'!', b' ', name @ ..] if !name.is_empty() => Some(StatusEntry {
                path: path::from_bytes(name),
                unstaged: Some(ChangeStatus::Added),
                ignored: true,
                ..StatusEntry::default()
            }),
            [b'1', b' ', rest @ ..] => parse_ordinary(rest),
            [b'2', b' ', rest @ ..] => {
                // The source path is a record of its own.
                let orig = records.next();
                parse_renamed(rest, orig)
            }
            [b'u', b' ', rest @ ..] => parse_unmerged(rest),
            _ => None,
        };
        result.entries.extend(entry);
    }
    result
}

fn parse_header(header: &[u8], branch: &mut BranchStatus) {
    let text = String::from_utf8_lossy(header);
    let Some((key, value)) = text.split_once(' ') else {
        return;
    };
    match key {
        "branch.oid" => branch.oid = value.parse().ok(),
        "branch.head" => branch.head = (value != "(detached)").then(|| value.to_owned()),
        "branch.upstream" => branch.upstream = Some(value.to_owned()),
        "branch.ab" => {
            branch.ahead_behind = value.split_once(' ').and_then(|(a, b)| {
                let number = |s: &str, sign| s.strip_prefix(sign)?.parse().ok();
                Some((number(a, '+')?, number(b, '-')?))
            });
        }
        _ => {}
    }
}

/// The first `N` space-separated fields and the rest (the path, which may contain spaces).
fn fields<const N: usize>(record: &[u8]) -> Option<([&[u8]; N], &[u8])> {
    let mut parts = record.splitn(N + 1, |&b| b == b' ');
    let mut out: [&[u8]; N] = [&[]; N];
    for field in &mut out {
        *field = parts.next()?;
    }
    let rest = parts.next().filter(|r| !r.is_empty())?;
    Some((out, rest))
}

fn side(letter: u8) -> Option<ChangeStatus> {
    (letter != b'.')
        .then(|| ChangeStatus::parse(&[letter]))
        .flatten()
}

fn submodule_state(field: &[u8]) -> Option<SubmoduleState> {
    match field {
        [b'S', c, m, u] => Some(SubmoduleState {
            commit_changed: *c == b'C',
            modified: *m == b'M',
            untracked: *u == b'U',
        }),
        _ => None,
    }
}

fn mode(field: &[u8]) -> u32 {
    parse_mode(field).unwrap_or(0)
}

fn id(field: &[u8]) -> Option<ObjectId> {
    ObjectId::from_hex(field).filter(|i| !i.is_zero())
}

/// `XY sub mH mI mW hH hI path`
fn parse_ordinary(record: &[u8]) -> Option<StatusEntry> {
    let ([xy, sub, mh, mi, mw, hh, hi], name) = fields(record)?;
    let &[x, y] = xy else {
        return None;
    };
    Some(StatusEntry {
        path: path::from_bytes(name),
        staged: side(x),
        unstaged: side(y),
        submodule: submodule_state(sub),
        head_mode: mode(mh),
        index_mode: mode(mi),
        worktree_mode: mode(mw),
        head_id: id(hh),
        index_id: id(hi),
        ..StatusEntry::default()
    })
}

/// `XY sub mH mI mW hH hI <X><score> path`, followed by the source path.
fn parse_renamed(record: &[u8], orig: Option<&[u8]>) -> Option<StatusEntry> {
    let ([xy, sub, mh, mi, mw, hh, hi, score], name) = fields(record)?;
    let &[x, y] = xy else {
        return None;
    };
    let orig = orig.filter(|o| !o.is_empty())?;
    // The score belongs to whichever side is the rename or copy.
    let scored = |letter: u8| {
        if score.first() == Some(&letter) {
            ChangeStatus::parse(score)
        } else {
            side(letter)
        }
    };
    Some(StatusEntry {
        path: path::from_bytes(name),
        orig_path: Some(path::from_bytes(orig)),
        staged: scored(x),
        unstaged: scored(y),
        submodule: submodule_state(sub),
        head_mode: mode(mh),
        index_mode: mode(mi),
        worktree_mode: mode(mw),
        head_id: id(hh),
        index_id: id(hi),
        ..StatusEntry::default()
    })
}

/// `XY sub m1 m2 m3 mW h1 h2 h3 path`
fn parse_unmerged(record: &[u8]) -> Option<StatusEntry> {
    let ([xy, sub, m1, m2, m3, mw, h1, h2, h3], name) = fields(record)?;
    let kind = match xy {
        b"DD" => ConflictKind::BothDeleted,
        b"AU" => ConflictKind::AddedByUs,
        b"UD" => ConflictKind::DeletedByThem,
        b"UA" => ConflictKind::AddedByThem,
        b"DU" => ConflictKind::DeletedByUs,
        b"AA" => ConflictKind::BothAdded,
        b"UU" => ConflictKind::BothModified,
        _ => return None,
    };
    let stage = |m, h| Stage {
        mode: mode(m),
        id: id(h),
    };
    Some(StatusEntry {
        path: path::from_bytes(name),
        // GE: "Skip unmerged where both are modified: Only worktree interesting."
        staged: (kind != ConflictKind::BothModified)
            .then(|| side(xy[0]))
            .flatten(),
        unstaged: side(xy[1]),
        submodule: submodule_state(sub),
        worktree_mode: mode(mw),
        conflict: Some(Conflict {
            kind,
            base: stage(m1, h1),
            ours: stage(m2, h2),
            theirs: stage(m3, h3),
        }),
        ..StatusEntry::default()
    })
}

#[cfg(test)]
mod tests;
