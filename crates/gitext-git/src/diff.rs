//! What a commit changed: which parent to compare with, and the list of changed files.
//!
//! Port of the parts of `GitCommands/Git/RevisionDiffProvider.cs` and
//! `GetAllChangedFilesOutputParser.GetDiffChangedFilesFromString` that concern real commits. The
//! changes of the work tree and of the index (GE's "artificial commits") come from
//! [`status`](crate::status()).
//!
//! # Command
//!
//! ```text
//! git --literal-pathspecs diff-tree -r -z --raw --numstat --find-renames --find-copies
//!     --ignore-submodules=none <base> <commit>
//! ```
//!
//! `diff-tree` is plumbing: it ignores the user's `diff.noprefix`, `diff.external`, colour and
//! similar settings. `--raw` gives status and modes, `--numstat` the line counts; `-z` keeps
//! paths unquoted whatever `core.quotepath` says.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use crate::cache::CommandCache;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::path;
use crate::runner::GitRunner;

/// The tree with no entries (SHA-1), which git knows without it being stored. A root commit is
/// compared with it.
pub const EMPTY_TREE: ObjectId = ObjectId::from_bytes([
    0x4b, 0x82, 0x5d, 0xc6, 0x42, 0xcb, 0x6e, 0xb9, 0xa0, 0x60, 0xe5, 0x4b, 0xf8, 0xd6, 0x92, 0x88,
    0xfb, 0xee, 0x49, 0x04,
]);

/// File mode of a submodule (gitlink).
pub(crate) const MODE_SUBMODULE: u32 = 0o160000;
pub(crate) const MODE_SYMLINK: u32 = 0o120000;

/// What a commit is compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffBase {
    /// The n-th parent, counted from 0; `Parent(0)` (the default) is the first parent. For a
    /// root commit `Parent(0)` means [`EMPTY_TREE`].
    Parent(usize),
    /// Any other commit (or tree), e.g. the older of two selected commits.
    Commit(ObjectId),
}

impl Default for DiffBase {
    fn default() -> Self {
        DiffBase::Parent(0)
    }
}

/// A comparison: the changes from `base` to `commit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffSpec {
    /// The newer side.
    pub commit: ObjectId,
    /// The older side.
    pub base: DiffBase,
}

impl DiffSpec {
    /// The changes of `commit` against its first parent.
    pub fn new(commit: ObjectId) -> Self {
        DiffSpec {
            commit,
            base: DiffBase::default(),
        }
    }

    /// The changes of `commit` against `base`.
    pub fn against(commit: ObjectId, base: DiffBase) -> Self {
        DiffSpec { commit, base }
    }

    /// The id of the older side. For [`DiffBase::Parent`] the parents are read with `git
    /// rev-list` (cached).
    ///
    /// Errors with [`GitError::Io`] (`InvalidInput`) if the commit has no such parent.
    pub fn resolve_base(&self, runner: &GitRunner, cache: &CommandCache) -> Result<ObjectId> {
        let n = match self.base {
            DiffBase::Commit(id) => return Ok(id),
            DiffBase::Parent(n) => n,
        };
        let out = runner.run_cached(
            cache,
            [
                "rev-list",
                "--parents",
                "--max-count=1",
                &self.commit.to_hex(),
                "--",
            ],
        )?;
        let line = out.stdout.split(|&b| b == b'\n').next().unwrap_or(&[]);
        let mut parents = line.split(|&b| b == b' ').skip(1);
        match parents.nth(n) {
            Some(hex) => ObjectId::from_hex(hex)
                .ok_or_else(|| GitError::Parse("unexpected rev-list output".into())),
            None if n == 0 => Ok(EMPTY_TREE),
            None => Err(GitError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("commit {} has no parent number {}", self.commit, n + 1),
            ))),
        }
    }
}

/// How a file changed (`git diff --raw` status letters).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeStatus {
    /// `A`
    Added,
    /// `M` (content and/or mode)
    Modified,
    /// `D`
    Deleted,
    /// `R<score>`: renamed, `score` is the similarity in percent.
    Renamed {
        /// Similarity in percent.
        score: u8,
    },
    /// `C<score>`: copied from a file that was also changed in the same commit.
    Copied {
        /// Similarity in percent.
        score: u8,
    },
    /// `T`: e.g. a file became a symlink or a submodule.
    TypeChange,
    /// `U`: merge conflict.
    Unmerged,
    /// `X` or anything unknown.
    Unknown,
}

impl ChangeStatus {
    /// From a status token such as `M` or `R087`.
    pub(crate) fn parse(token: &[u8]) -> Option<ChangeStatus> {
        let (&letter, rest) = token.split_first()?;
        let score = std::str::from_utf8(rest)
            .ok()
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(0);
        Some(match letter {
            b'A' => ChangeStatus::Added,
            b'M' => ChangeStatus::Modified,
            b'D' => ChangeStatus::Deleted,
            b'R' => ChangeStatus::Renamed { score },
            b'C' => ChangeStatus::Copied { score },
            b'T' => ChangeStatus::TypeChange,
            b'U' => ChangeStatus::Unmerged,
            _ => ChangeStatus::Unknown,
        })
    }
}

/// One entry of a commit's file list. Port of `GitItemStatus` (the parts a commit diff has).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// What happened.
    pub status: ChangeStatus,
    /// Path after the change (for a deletion: the deleted path).
    pub path: PathBuf,
    /// The source path of a rename or copy, otherwise `None`.
    pub old_path: Option<PathBuf>,
    /// Mode before (`0o100644`, `0o100755`, `0o120000`, `0o160000`), 0 if the file was added.
    pub old_mode: u32,
    /// Mode after, 0 if the file was deleted.
    pub new_mode: u32,
    /// Blob (or submodule commit) id before; `None` if the file was added.
    pub old_id: Option<ObjectId>,
    /// Blob (or submodule commit) id after; `None` if the file was deleted.
    pub new_id: Option<ObjectId>,
    /// Added lines, `None` for binary files.
    pub additions: Option<u32>,
    /// Removed lines, `None` for binary files.
    pub deletions: Option<u32>,
    /// git treats the content as binary.
    pub is_binary: bool,
    /// Either side is a submodule.
    pub is_submodule: bool,
}

/// The files changed between the two sides of `spec`, in git's (path) order. Cached.
pub fn changed_files(
    runner: &GitRunner,
    cache: &CommandCache,
    spec: &DiffSpec,
) -> Result<Vec<ChangedFile>> {
    let base = spec.resolve_base(runner, cache)?;
    let args: Vec<OsString> = [
        "--literal-pathspecs",
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--numstat",
        "--no-abbrev",
        "--find-renames",
        "--find-copies",
        "--ignore-submodules=none",
        &base.to_hex(),
        &spec.commit.to_hex(),
        "--",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    let out = runner.run_cached(cache, args)?;
    parse_changed_files(&out.stdout)
}

/// Parses the output of `git diff-tree -z --raw` with or without `--numstat` (also `git diff`).
pub fn parse_changed_files(output: &[u8]) -> Result<Vec<ChangedFile>> {
    let bad = || GitError::Parse("unexpected diff-tree output".into());
    let mut tokens = output.split(|&b| b == 0);
    let mut files: Vec<ChangedFile> = Vec::new();
    // Path -> index, built when the first numstat entry appears.
    let mut by_path: Option<HashMap<PathBuf, usize>> = None;
    while let Some(token) = tokens.next() {
        if token.is_empty() {
            continue;
        }
        if let Some(raw) = token.strip_prefix(b":") {
            // ":<old mode> <new mode> <old id> <new id> <status>", then one or two paths.
            let mut fields = raw.split(|&b| b == b' ');
            let mut field = || fields.next().ok_or_else(bad);
            let old_mode = parse_mode(field()?).ok_or_else(bad)?;
            let new_mode = parse_mode(field()?).ok_or_else(bad)?;
            let id = |hex: &[u8]| ObjectId::from_hex(hex).filter(|i| !i.is_zero());
            let old_id = id(field()?);
            let new_id = id(field()?);
            let status = ChangeStatus::parse(field()?).ok_or_else(bad)?;
            let mut name = || {
                let token = tokens.next().filter(|t| !t.is_empty()).ok_or_else(bad)?;
                Ok::<_, GitError>(path::from_bytes(token))
            };
            let first = name()?;
            let (old_path, path) = match status {
                ChangeStatus::Renamed { .. } | ChangeStatus::Copied { .. } => {
                    let second = name()?;
                    (Some(first), second)
                }
                _ => (None, first),
            };
            files.push(ChangedFile {
                status,
                path,
                old_path,
                old_mode,
                new_mode,
                old_id,
                new_id,
                additions: None,
                deletions: None,
                is_binary: false,
                is_submodule: old_mode == MODE_SUBMODULE || new_mode == MODE_SUBMODULE,
            });
        } else {
            // "<added>\t<deleted>\t<path>", or with an empty path followed by old and new path.
            let mut fields = token.splitn(3, |&b| b == b'\t');
            let mut field = || fields.next().ok_or_else(bad);
            let added = field()?;
            let deleted = field()?;
            let mut name = field()?;
            if name.is_empty() {
                let _old = tokens.next().ok_or_else(bad)?;
                name = tokens.next().ok_or_else(bad)?;
            }
            let index = by_path.get_or_insert_with(|| {
                files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (f.path.clone(), i))
                    .collect()
            });
            let Some(&i) = index.get(&path::from_bytes(name)) else {
                continue;
            };
            let count = |s: &[u8]| std::str::from_utf8(s).ok()?.parse::<u32>().ok();
            let file = &mut files[i];
            file.is_binary = added == b"-";
            file.additions = count(added);
            file.deletions = count(deleted);
        }
    }
    Ok(files)
}

/// An octal file mode such as `100644`.
pub(crate) fn parse_mode(text: &[u8]) -> Option<u32> {
    u32::from_str_radix(std::str::from_utf8(text).ok()?, 8).ok()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const Z: &str = "0000000000000000000000000000000000000000";
    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn parse(s: &str) -> Vec<ChangedFile> {
        parse_changed_files(s.as_bytes()).unwrap()
    }

    /// `_rawinfo` of `GetAllChangedFilesOutputParserTest` (abbreviated ids).
    const RAWINFO: &str = ":100644 100644 96b438fc ffe29e27 ";

    /// Ports `Rename_with_spaces`.
    #[test]
    fn rename_and_copy_with_spaces() {
        let files = parse(&format!(
            "{RAWINFO}R100\0CONTRIBUTING.md\0 CONTRIBUTI NG.md\0{RAWINFO}C70\0apa.md\0 apa.md\0\
             {RAWINFO}A\0 co decov.yml\0{RAWINFO}D\0CODE_OF_CONDUCT.md\0"
        ));
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].status, ChangeStatus::Renamed { score: 100 });
        assert_eq!(files[0].path, Path::new(" CONTRIBUTI NG.md"));
        assert_eq!(
            files[0].old_path.as_deref(),
            Some(Path::new("CONTRIBUTING.md"))
        );
        assert_eq!(files[1].status, ChangeStatus::Copied { score: 70 });
        assert_eq!(files[1].path, Path::new(" apa.md"));
        assert_eq!(files[1].old_path.as_deref(), Some(Path::new("apa.md")));
        assert_eq!(files[2].status, ChangeStatus::Added);
        assert_eq!(files[2].path, Path::new(" co decov.yml"));
        assert_eq!(files[3].status, ChangeStatus::Deleted);
        assert_eq!(files[3].old_path, None);
    }

    /// Ports `Check_that_spaces_are_not_trimmed_in_file_names` and
    /// `Include_unmerged_in_conflict_if_revision_is_index`.
    #[test]
    fn spaces_are_not_trimmed_and_unmerged_is_kept() {
        let files = parse(&format!(
            "{RAWINFO}M\0 no trim space0 \0{RAWINFO}U\0 no trim space1 \0{RAWINFO}A\0 no trim space2 \0"
        ));
        let names: Vec<_> = files.iter().map(|f| f.path.to_str().unwrap()).collect();
        assert_eq!(
            names,
            [" no trim space0 ", " no trim space1 ", " no trim space2 "]
        );
        assert_eq!(files[1].status, ChangeStatus::Unmerged);
    }

    #[test]
    fn modes_ids_numstat_binary_submodule_and_unicode() {
        let out = format!(
            ":000000 100644 {Z} {A} A\0new é.txt\0\
             :100644 000000 {A} {Z} D\0gone\0\
             :100644 100755 {A} {A} M\0mode\0\
             :100644 100644 {A} {B} M\0bin\0\
             :160000 160000 {A} {B} M\0sub\0\
             :100644 100644 {A} {B} R087\0old name\0new name\0\
             :100644 120000 {A} {B} T\0link\0\
             3\t0\tnew é.txt\0\
             0\t4\tgone\0\
             0\t0\tmode\0\
             -\t-\tbin\0\
             1\t1\tsub\0\
             2\t1\t\0old name\0new name\0\
             1\t9\tlink\0"
        );
        let f = parse(&out);
        assert_eq!(f.len(), 7);
        assert_eq!(f[0].path, Path::new("new é.txt"));
        assert_eq!((f[0].old_id, f[0].old_mode), (None, 0));
        assert_eq!(f[0].new_mode, 0o100644);
        assert_eq!((f[0].additions, f[0].deletions), (Some(3), Some(0)));
        assert_eq!((f[1].new_id, f[1].deletions), (None, Some(4)));
        assert_eq!((f[2].old_mode, f[2].new_mode), (0o100644, 0o100755));
        assert!(f[3].is_binary);
        assert_eq!((f[3].additions, f[3].deletions), (None, None));
        assert!(f[4].is_submodule && !f[3].is_submodule);
        assert_eq!(f[5].status, ChangeStatus::Renamed { score: 87 });
        assert_eq!((f[5].additions, f[5].deletions), (Some(2), Some(1)));
        assert_eq!(f[6].status, ChangeStatus::TypeChange);
    }

    #[test]
    fn empty_and_malformed_output() {
        assert!(parse("").is_empty());
        assert!(parse_changed_files(b":100644 100644\0x\0").is_err());
        assert!(parse_changed_files(b":100644 100644 a b M\0").is_err());
        assert!(parse_changed_files(b"garbage\0").is_err());
    }

    #[test]
    fn empty_tree_id() {
        assert_eq!(
            EMPTY_TREE.to_hex(),
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
        );
    }
}
