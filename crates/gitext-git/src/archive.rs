//! Archive a revision, all of it, some paths, or the files changed since another revision.
//!
//! Port of `FormArchive`. As GE it offers zip and tar (no tar.gz).
//!
//! The archive is written beside the chosen file and renamed over it when git succeeded: a
//! failed or cancelled run leaves the file that was there, or none.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::atomic_write::Staged;
use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, Secrets, run};
use crate::runner::GitRunner;
use crate::sequencer::{commit_id, invalid};

/// The paths given to git may take this much of its command line.
const MAX_PATH_BYTES: usize = 1 << 20;

/// `--format`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArchiveFormat {
    /// `zip`.
    #[default]
    Zip,
    /// `tar`.
    Tar,
}

impl ArchiveFormat {
    /// The format's name, which is its file extension.
    pub fn extension(self) -> &'static str {
        match self {
            ArchiveFormat::Zip => "zip",
            ArchiveFormat::Tar => "tar",
        }
    }
}

/// What of the revision is archived.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ArchiveFilter {
    /// Everything.
    #[default]
    All,
    /// "Specific file path": git pathspecs, relative to the work tree root; not empty.
    Paths(Vec<PathBuf>),
    /// "Only files changed since" this revision; deleted ones are left out.
    ChangedSince(String),
}

/// What [`archive`] writes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchiveOptions {
    /// A revision naming the commit.
    pub revision: String,
    /// Zip or tar.
    pub format: ArchiveFormat,
    /// All of it or a part.
    pub filter: ArchiveFilter,
    /// The file to write (absolute, or relative to the runner's directory). **An existing one
    /// is replaced**: the save dialog asks.
    pub output: PathBuf,
}

/// The files changed between `base` and `revision` that `revision` has, sorted: what
/// [`ArchiveFilter::ChangedSince`] archives.
pub fn files_changed_since(runner: &GitRunner, base: &str, revision: &str) -> Result<Vec<PathBuf>> {
    let base = commit_id(runner, base)?.to_hex();
    let revision = commit_id(runner, revision)?.to_hex();
    let out = runner.run_ok([
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        "--diff-filter=d",
        "--ignore-submodules=none",
        &base,
        &revision,
        "--",
    ])?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
        .map(path::from_bytes)
        .collect())
}

/// Writes the archive (`git archive`). Blocks; cancel through `context`. A git that fails is
/// not an `Err`: nothing was written then.
pub fn archive(
    runner: &GitRunner,
    options: &ArchiveOptions,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let revision = commit_id(runner, &options.revision)?;
    let mut runner = runner.clone();
    let paths = match &options.filter {
        ArchiveFilter::All => Vec::new(),
        ArchiveFilter::Paths(paths) => {
            // Without paths git would archive everything.
            let paths: Vec<PathBuf> = paths
                .iter()
                .filter(|p| !p.as_os_str().is_empty())
                .cloned()
                .collect();
            if paths.is_empty() {
                return Err(invalid("enter at least one path to archive"));
            }
            paths
        }
        ArchiveFilter::ChangedSince(base) => {
            let paths = files_changed_since(&runner, base, &options.revision)?;
            if paths.is_empty() {
                return Err(invalid("no file was changed since that revision"));
            }
            // These are names, whatever characters they have.
            runner = runner.with_env("GIT_LITERAL_PATHSPECS", "1");
            paths
        }
    };
    let length: usize = paths.iter().map(|p| p.as_os_str().len() + 1).sum();
    if length > MAX_PATH_BYTES {
        return Err(invalid(format!(
            "too many files to name to git ({}): archive the whole revision",
            paths.len()
        )));
    }
    if options.output.as_os_str().is_empty() {
        return Err(invalid("no file to write"));
    }
    let staged = Staged::new(&runner.cwd().join(&options.output))?;
    let mut output = OsString::from("--output=");
    output.push(staged.path());
    let mut args: Vec<OsString> = vec![
        "archive".into(),
        format!("--format={}", options.format.extension()).into(),
        output,
        revision.to_hex().into(),
        "--".into(),
    ];
    args.extend(paths.into_iter().map(PathBuf::into_os_string));
    let (result, _) = run(&runner, &args, context, &Secrets::default(), on_event)?;
    if result.success() {
        if !staged.path().exists() {
            return Err(io::Error::other("git wrote no archive").into());
        }
        staged.publish()?;
    }
    Ok(result)
}

/// The file name `FormArchive` proposes: `<repository>_<commit>`, with `_<path>` for a single
/// path, and the extension.
pub fn suggested_archive_name(
    work_tree: &Path,
    revision: ObjectId,
    filter: &ArchiveFilter,
    format: ArchiveFormat,
) -> OsString {
    let mut name = work_tree
        .file_name()
        .unwrap_or(OsStr::new("archive"))
        .as_bytes()
        .to_vec();
    name.push(b'_');
    name.extend_from_slice(revision.to_hex().as_bytes());
    if let ArchiveFilter::Paths(paths) = filter
        && let [only] = paths.as_slice()
    {
        let only = only.as_os_str().as_bytes().trim_ascii();
        if !only.is_empty() {
            name.push(b'_');
            // A `/` cannot be in a file name.
            name.extend(only.iter().map(|&b| match b {
                b'.' | b'/' => b'_',
                b => b,
            }));
        }
    }
    name.push(b'.');
    name.extend_from_slice(format.extension().as_bytes());
    OsString::from_vec(name)
}
