//! Remove untracked files: `git clean`, previewed, and then exactly what was previewed.
//!
//! Port of `FormCleanupRepository`, `Commands.Clean` and `Commands.CleanSubmodules`.
//! [`clean_preview`] asks `git clean --dry-run` what GE's choices remove and lists every file
//! and directory of that; [`clean`] deletes those and nothing else. git's own `clean` would
//! also delete what appeared in an untracked directory in the meantime.
//!
//! # What differs from GE
//!
//! * Exclude patterns protect files in every mode. With "only ignored" git's `--exclude` adds to
//!   the ignore rules, so GE *removes* what was to be excluded.
//! * Exclude patterns also count in submodules (GE leaves them out there).
//! * Nested repositories are never removed (as GE, which passes no second `-f`); they are
//!   [listed](CleanPlan::skipped_repositories).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::error::{GitError, Result};
use crate::path;
use crate::runner::GitRunner;

/// Which untracked files (`GitCommands.CleanMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CleanMode {
    /// Those no ignore rule matches.
    #[default]
    NonIgnored,
    /// Only the ignored ones (`-X`).
    OnlyIgnored,
    /// All of them (`-x`).
    All,
}

/// The choices of the cleanup dialog. GE's starts with [`CleanMode::All`] and `directories`; the
/// default here removes less.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanOptions {
    /// Which files.
    pub mode: CleanMode,
    /// `-d`: untracked directories too.
    pub directories: bool,
    /// Only below these paths (pathspecs relative to the work tree root); empty is everywhere.
    pub include: Vec<PathBuf>,
    /// Ignore patterns of files to keep.
    pub exclude: Vec<String>,
    /// Also in the checked out submodules, recursively.
    pub submodules: bool,
}

/// A file (or symbolic link) or a directory to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanItem {
    /// Relative to the work tree root.
    pub path: PathBuf,
    /// A directory: removed once it is empty.
    pub directory: bool,
}

/// What [`clean`] will remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanPlan {
    root: PathBuf,
    /// The submodules looked into.
    submodules: Vec<PathBuf>,
    items: Vec<CleanItem>,
    skipped: Vec<PathBuf>,
    /// What the files looked like when they were listed.
    seen: HashMap<PathBuf, FileStamp>,
}

/// What `stat` says of a file or link: it changes when the content does. A directory is only
/// told apart from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    directory: bool,
    mode: u32,
    size: u64,
    inode: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl FileStamp {
    /// `None`: there is nothing at `path`.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let m = path.symlink_metadata().ok()?;
        if m.is_dir() {
            return Some(Self {
                directory: true,
                mode: 0,
                size: 0,
                inode: 0,
                modified: (0, 0),
                changed: (0, 0),
            });
        }
        Some(Self {
            directory: false,
            mode: m.mode(),
            size: m.len(),
            inode: m.ino(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

impl CleanPlan {
    /// Everything that will be removed, by path. A directory comes before what is in it.
    pub fn items(&self) -> &[CleanItem] {
        &self.items
    }

    /// Untracked repositories inside the work tree, which stay.
    pub fn skipped_repositories(&self) -> &[PathBuf] {
        &self.skipped
    }

    /// Nothing to remove.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Drops the items `keep` says no to, and the directories they are in.
    pub fn retain(&mut self, keep: impl Fn(&CleanItem) -> bool) {
        let kept: Vec<PathBuf> = self
            .items
            .iter()
            .filter(|i| !keep(i))
            .map(|i| i.path.clone())
            .collect();
        self.items
            .retain(|i| !kept.iter().any(|k| k == &i.path || k.starts_with(&i.path)));
    }
}

/// What [`clean`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanReport {
    /// Removed.
    pub removed: Vec<PathBuf>,
    /// Listed, still there and left alone: tracked by now, a directory that is not empty, inside
    /// a repository made since, no longer a file (or directory), or a file written since it was
    /// listed.
    pub kept: Vec<PathBuf>,
    /// Could not be removed, with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// The NUL separated output of a command.
fn listed(runner: &GitRunner, args: &[OsString]) -> Result<Vec<Vec<u8>>> {
    let out = runner.run_ok(args)?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

fn dry_run_args(options: &CleanOptions) -> Vec<OsString> {
    let mut args: Vec<OsString> = ["-c", "core.quotePath=false", "clean", "--dry-run"]
        .map(OsString::from)
        .to_vec();
    if options.directories {
        args.push("-d".into());
    }
    match options.mode {
        CleanMode::NonIgnored => {}
        CleanMode::OnlyIgnored => args.push("-X".into()),
        CleanMode::All => args.push("-x".into()),
    }
    if options.mode != CleanMode::OnlyIgnored {
        args.extend(exclude_args(options));
    }
    args.push("--".into());
    args.extend(
        options
            .include
            .iter()
            .filter(|p| !p.as_os_str().is_empty())
            .map(OsString::from),
    );
    args
}

fn exclude_args(options: &CleanOptions) -> impl Iterator<Item = OsString> {
    options.exclude.iter().filter_map(|pattern| {
        let mut pattern = pattern.as_str();
        // git knows no `./`: such a pattern would protect nothing.
        while let Some(rest) = pattern.strip_prefix("./") {
            pattern = rest;
        }
        (!pattern.is_empty()).then(|| format!("--exclude={pattern}").into())
    })
}

/// What the exclude patterns match, for [`CleanMode::OnlyIgnored`]: files, and whole
/// directories.
fn protected(runner: &GitRunner, options: &CleanOptions) -> Result<Vec<PathBuf>> {
    let patterns: Vec<OsString> = exclude_args(options).collect();
    if options.mode != CleanMode::OnlyIgnored || patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    // Without --directory the files, with it also matching directories that are empty.
    for directory in [false, true] {
        let mut args: Vec<OsString> = ["ls-files", "-z", "--others", "--ignored"]
            .map(OsString::from)
            .to_vec();
        if directory {
            args.push("--directory".into());
        }
        args.extend(patterns.iter().cloned());
        found.extend(
            listed(runner, &args)?
                .iter()
                .map(|p| path::from_bytes(p.strip_suffix(b"/").unwrap_or(p))),
        );
    }
    Ok(found)
}

struct Found {
    /// Path to whether it is a directory.
    items: BTreeMap<PathBuf, bool>,
    skipped: Vec<PathBuf>,
}

impl Found {
    /// Adds `directory` (relative to `root`) and all that is in it.
    fn add_directory(&mut self, root: &Path, directory: PathBuf) -> Result<()> {
        let mut todo = vec![directory];
        while let Some(directory) = todo.pop() {
            let full = root.join(&directory);
            if full.join(".git").symlink_metadata().is_ok() {
                self.skipped.push(directory);
                continue;
            }
            for entry in std::fs::read_dir(full)? {
                let entry = entry?;
                let path = directory.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    todo.push(path);
                } else {
                    self.items.insert(path, false);
                }
            }
            self.items.insert(directory, true);
        }
        Ok(())
    }
}

/// The items of one repository, `prefix` being where it is in the work tree.
fn preview_one(
    runner: &GitRunner,
    options: &CleanOptions,
    root: &Path,
    prefix: &Path,
    plan: &mut CleanPlan,
) -> Result<()> {
    let runner = runner.in_dir(root.join(prefix));
    let out = runner.run_ok(dry_run_args(options))?;
    let mut found = Found {
        items: BTreeMap::new(),
        skipped: Vec::new(),
    };
    // A name with a line break is quoted, so lines are safe.
    for line in out.stdout.split(|&b| b == b'\n') {
        let (name, repository) = if let Some(name) = line.strip_prefix(b"Would remove ") {
            (name, false)
        } else if let Some(name) = line.strip_prefix(b"Would skip repository ") {
            (name, true)
        } else {
            continue;
        };
        let mut name = path::unquoted(name);
        let directory = name.ends_with(b"/");
        if directory {
            name.pop();
        }
        let name = prefix.join(PathBuf::from(OsString::from_vec(name)));
        if repository {
            found.skipped.push(name);
        } else if directory {
            found.add_directory(root, name)?;
        } else {
            found.items.insert(name, false);
        }
    }
    for keep in protected(&runner, options)? {
        let keep = prefix.join(keep);
        // It, what is in it and the directories on the way to it.
        found
            .items
            .retain(|item, _| !item.starts_with(&keep) && !keep.starts_with(item));
    }
    plan.items.extend(
        found
            .items
            .into_iter()
            .map(|(path, directory)| CleanItem { path, directory }),
    );
    plan.skipped.extend(found.skipped);
    Ok(())
}

/// The checked out submodules, recursively, relative to the work tree root.
fn submodules(runner: &GitRunner) -> Result<Vec<PathBuf>> {
    let args = [
        "submodule",
        "foreach",
        "--quiet",
        "--recursive",
        "printf '%s\\0' \"$displaypath\"",
    ]
    .map(OsString::from);
    Ok(listed(runner, &args)?
        .iter()
        .map(|p| path::from_bytes(p))
        .collect())
}

/// What cleaning would remove. `runner` must be rooted at the work tree. Changes nothing.
pub fn clean_preview(runner: &GitRunner, options: &CleanOptions) -> Result<CleanPlan> {
    let root = runner.cwd().to_owned();
    let mut plan = CleanPlan {
        submodules: if options.submodules {
            submodules(runner)?
        } else {
            Vec::new()
        },
        root: root.clone(),
        ..CleanPlan::default()
    };
    preview_one(runner, options, &root, Path::new(""), &mut plan)?;
    for submodule in plan.submodules.clone() {
        preview_one(runner, options, &root, &submodule, &mut plan)?;
    }
    plan.items.sort_by(|a, b| a.path.cmp(&b.path));
    plan.skipped.sort();
    plan.seen = plan
        .items
        .iter()
        .filter(|i| !i.directory)
        .filter_map(|i| Some((i.path.clone(), FileStamp::of(&root.join(&i.path))?)))
        .collect();
    Ok(plan)
}

/// The paths the indexes of the work tree and its submodules hold.
fn tracked(runner: &GitRunner, plan: &CleanPlan) -> Result<HashSet<PathBuf>> {
    let args = ["ls-files", "-z", "--cached"].map(OsString::from);
    let mut tracked = HashSet::new();
    let top = PathBuf::new();
    for prefix in std::iter::once(&top).chain(&plan.submodules) {
        let directory = plan.root.join(prefix);
        if !directory.is_dir() {
            continue;
        }
        for name in listed(&runner.in_dir(directory), &args)? {
            tracked.insert(prefix.join(OsStr::from_bytes(&name)));
        }
    }
    Ok(tracked)
}

/// Whether the directories `item` is in are still directories of the repository it was listed
/// in: no link leads elsewhere, and no new repository owns it.
fn reachable(plan: &CleanPlan, item: &Path, known: &mut HashMap<PathBuf, bool>) -> bool {
    let inside = item
        .components()
        .all(|c| matches!(c, Component::Normal(n) if n != ".git"));
    if !inside {
        return false;
    }
    item.ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .all(|directory| {
            *known.entry(directory.to_owned()).or_insert_with(|| {
                let full = plan.root.join(directory);
                full.symlink_metadata().is_ok_and(|m| m.is_dir())
                    && (plan.submodules.iter().any(|s| s == directory)
                        || full.join(".git").symlink_metadata().is_err())
            })
        })
}

/// Removes what [`clean_preview`] listed: files first, then directories that are empty. What
/// was added since stays. **The files are gone for good**: ask before. `runner` must be rooted
/// where the preview's was.
pub fn clean(runner: &GitRunner, plan: &CleanPlan) -> Result<CleanReport> {
    if runner.cwd() != plan.root {
        return Err(GitError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the preview was made for another work tree",
        )));
    }
    let tracked = tracked(runner, plan)?;
    let mut known = HashMap::new();
    let mut report = CleanReport::default();
    let files = plan.items.iter().filter(|i| !i.directory);
    // Backwards: a directory sorts before what is in it.
    let directories = plan.items.iter().rev().filter(|i| i.directory);
    for item in files.chain(directories) {
        let full = plan.root.join(&item.path);
        let metadata = match full.symlink_metadata() {
            Ok(metadata) => metadata,
            // Gone already, or one of its directories is.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(e) => {
                report.failed.push((item.path.clone(), e.to_string()));
                continue;
            }
        };
        if metadata.is_dir() != item.directory
            || tracked.contains(&item.path)
            || !reachable(plan, &item.path, &mut known)
            || (item.directory && full.join(".git").symlink_metadata().is_ok())
            || (!item.directory && plan.seen.get(&item.path) != FileStamp::of(&full).as_ref())
        {
            report.kept.push(item.path.clone());
            continue;
        }
        let removed = if item.directory {
            std::fs::remove_dir(&full)
        } else {
            std::fs::remove_file(&full)
        };
        match removed {
            Ok(()) => report.removed.push(item.path.clone()),
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
                report.kept.push(item.path.clone());
            }
            Err(e) => report.failed.push((item.path.clone(), e.to_string())),
        }
    }
    Ok(report)
}
