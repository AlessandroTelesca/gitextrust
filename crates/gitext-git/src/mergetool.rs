//! The external merge and diff tools: what is configured, which git knows, and running them on a
//! file.
//!
//! Port of `GitModule.RunMergeTool` and the tool handling of `FormResolveConflicts`. The tool is
//! run by `git mergetool`, which reads `mergetool.<tool>.cmd/.path/.trustExitCode` and
//! `mergetool.keepBackup/.keepTemporaries`; GE's own substitution of `$BASE`, `$LOCAL`,
//! `$REMOTE`, `$MERGED` is not ported.

use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::conflicts::{ConflictedFile, below_directories, list_conflicts};
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult};
use crate::runner::{CancelToken, GitRunner};
use crate::sequencer::{invalid, run_shown};

/// The merge tool settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergeToolConfig {
    /// `merge.tool`.
    pub tool: Option<String>,
    /// `merge.guitool`, which wins in a GUI.
    pub gui_tool: Option<String>,
    /// `mergetool.keepBackup` (git's default is `true`): the conflicted file stays as
    /// `<file>.orig`.
    pub keep_backup: bool,
}

impl MergeToolConfig {
    /// The tool [`run_merge_tool`] starts if none is given.
    pub fn effective(&self) -> Option<&str> {
        self.gui_tool.as_deref().or(self.tool.as_deref())
    }
}

/// A tool `git mergetool` knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTool {
    /// The name for `merge.tool` and [`run_merge_tool`].
    pub name: String,
    /// git found its program. Always `true` for [`user_defined`](Self::user_defined) tools.
    pub available: bool,
    /// Defined by `mergetool.<name>.cmd`.
    pub user_defined: bool,
}

/// What a run of the merge tool did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeToolResult {
    /// git's exit code and output.
    pub result: RemoteResult,
    /// The file has no conflict any more (`git mergetool` then added it).
    pub resolved: bool,
    /// git wrote its backup over an existing `<file>.orig`; the old one is here.
    pub preserved_backup: Option<PathBuf>,
}

fn config(runner: &GitRunner, args: &[&str]) -> Result<Option<String>> {
    let out = runner.run(args)?;
    match out.code {
        Some(0) => {
            let value = out.stdout_lossy().trim().to_owned();
            Ok((!value.is_empty()).then_some(value))
        }
        // Not set.
        Some(1) => Ok(None),
        code => Err(GitError::Failed {
            args: args.join(" "),
            code,
            stderr: out.stderr_lossy(),
        }),
    }
}

/// Reads the merge tool settings.
pub fn merge_tool_config(runner: &GitRunner) -> Result<MergeToolConfig> {
    let get = |key| config(runner, &["config", "--get", key]);
    let keep = config(
        runner,
        &["config", "--type=bool", "--get", "mergetool.keepBackup"],
    )?;
    Ok(MergeToolConfig {
        tool: get("merge.tool")?,
        gui_tool: get("merge.guitool")?,
        keep_backup: keep.as_deref() != Some("false"),
    })
}

/// Whether git has a diff tool for `git difftool --gui` to start: `diff.guitool` or `diff.tool`,
/// or the merge tool, which git falls back to.
pub fn diff_tool_configured(runner: &GitRunner) -> Result<bool> {
    let args = ["config", "--get-regexp", r"^(diff|merge)\.(gui)?tool$"];
    let out = runner.run(args)?;
    match out.code {
        Some(0) => Ok(out
            .stdout_lossy()
            .lines()
            .any(|l| l.split_once(' ').is_some_and(|(_, v)| !v.trim().is_empty()))),
        // None of them is set.
        Some(1) => Ok(false),
        code => Err(GitError::Failed {
            args: args.join(" "),
            code,
            stderr: out.stderr_lossy(),
        }),
    }
}

/// Shows what `commit` did to `path` (before a rename: `old_path`) in the configured diff tool:
/// `git difftool` against the first parent, as GE calls it. Blocks until the tool is closed:
/// call it off the UI thread.
///
/// [`InvalidInput`](ErrorKind::InvalidInput) if no diff tool is configured, so that git does not
/// pick one of its own.
pub fn run_diff_tool(
    runner: &GitRunner,
    commit: ObjectId,
    path: &Path,
    old_path: Option<&Path>,
) -> Result<()> {
    if !diff_tool_configured(runner)? {
        return Err(invalid("no diff tool is configured (diff.tool)"));
    }
    let parent = format!("{commit}^");
    let out = runner.run(["rev-parse", "--verify", "--quiet", &parent])?;
    let parent = if out.success() {
        out.stdout_lossy().trim().to_owned()
    } else {
        // The first commit added what it has.
        commit.format().empty_tree().to_hex()
    };
    let commit = commit.to_hex();
    let mut args: Vec<&OsStr> = [
        "difftool",
        "--gui",
        "--find-renames",
        "--find-copies",
        "--no-prompt",
        &parent,
        &commit,
        "--",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(path.as_os_str());
    args.extend(old_path.map(Path::as_os_str));
    // The tool is the user's program: it gets the user's locale.
    let out = runner
        .clone()
        .with_user_locale()
        .with_env("GIT_LITERAL_PATHSPECS", "1")
        .run_detached(&args)?;
    if out.success() {
        return Ok(());
    }
    Err(GitError::Failed {
        args: "difftool".into(),
        code: out.code,
        stderr: out.stderr_lossy(),
    })
}

/// The lists of `git mergetool --tool-help`: tools are indented twice.
fn parse_tool_help(text: &str) -> Vec<MergeTool> {
    let mut tools: Vec<MergeTool> = Vec::new();
    let mut available = true;
    let mut user_defined = false;
    for line in text.lines() {
        if line.contains("not currently available") {
            available = false;
        } else if line.trim() == "user-defined:" {
            user_defined = true;
        } else if line.trim().is_empty() {
            user_defined = false;
        } else if let Some(entry) = line.strip_prefix("\t\t") {
            let Some(name) = entry.split_ascii_whitespace().next() else {
                continue;
            };
            let name = if user_defined {
                name.strip_suffix(".cmd").unwrap_or(name)
            } else {
                name
            };
            tools.push(MergeTool {
                name: name.to_owned(),
                available,
                user_defined,
            });
        }
    }
    tools
}

/// Every tool git knows (`git mergetool --tool-help`), available ones first. It looks for each
/// program, which takes a moment: call it off the UI thread.
pub fn list_merge_tools(runner: &GitRunner, cancel: CancelToken) -> Result<Vec<MergeTool>> {
    let out = runner.run_ok_with(["mergetool", "--tool-help"], cancel)?;
    Ok(parse_tool_help(&out.stdout_lossy()))
}

/// What `git mergetool` would get wrong about `file`.
fn check_file(runner: &GitRunner, file: &ConflictedFile) -> Result<()> {
    let name = file.path.as_os_str().as_bytes();
    let shown = file.path.display();
    let regular = |mode: u32| mode & 0o170000 == 0o100000;
    let conflict = &file.conflict;
    if !(regular(conflict.ours.mode) && regular(conflict.theirs.mode)) {
        return Err(invalid(format!(
            "'{shown}' was deleted by one side, or is a link or submodule: choose a side instead"
        )));
    }
    if name
        .iter()
        .any(|&b| b < 0x20 || matches!(b, 0x7f | b'"' | b'\\'))
        || name.starts_with(b"-")
    {
        return Err(invalid(format!(
            "git mergetool cannot handle the file name '{shown}'"
        )));
    }
    if !below_directories(runner.cwd(), &file.path) {
        return Err(invalid(format!(
            "a directory of '{shown}' is missing or is a link"
        )));
    }
    // git's script expands the name as a shell pattern.
    if name.iter().any(|&b| matches!(b, b'*' | b'?' | b'[')) {
        let mut pattern = OsString::from(":(glob)");
        pattern.push(&file.path);
        let args: [&OsStr; 6] = [
            "ls-files".as_ref(),
            "-z".as_ref(),
            "--cached".as_ref(),
            "--others".as_ref(),
            "--".as_ref(),
            &pattern,
        ];
        let out = runner
            .clone()
            .with_env("GIT_LITERAL_PATHSPECS", "0")
            .run_ok(args)?;
        if out
            .stdout
            .split(|&b| b == 0)
            .any(|other| !other.is_empty() && other != name)
        {
            return Err(invalid(format!(
                "git mergetool would take '{shown}' as a pattern matching other files"
            )));
        }
    }
    Ok(())
}

/// An existing `<file>.orig` that git's backup would overwrite, kept under another name.
struct Kept {
    original: PathBuf,
    copy: PathBuf,
}

impl Kept {
    fn of(root: &Path, path: &Path) -> Result<Option<Kept>> {
        let mut name = root.join(path).into_os_string();
        name.push(".orig");
        let original = PathBuf::from(name.clone());
        match original.symlink_metadata() {
            // git would move its backup into a directory of that name.
            Ok(m) if !m.is_dir() => {}
            _ => return Ok(None),
        }
        for n in 1..10_000 {
            let mut copy = name.clone();
            copy.push(format!(".{n}"));
            let copy = PathBuf::from(copy);
            // A second name for the same file: replacing the first leaves this one.
            match std::fs::hard_link(&original, &copy) {
                Ok(()) => return Ok(Some(Kept { original, copy })),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(_) if copy.symlink_metadata().is_err() => {
                    std::fs::copy(&original, &copy)?;
                    return Ok(Some(Kept { original, copy }));
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(invalid("too many .orig files"))
    }

    /// Removes the second name again if git left the file alone; else returns it.
    fn settle(self) -> Option<PathBuf> {
        let id = |p: &Path| p.symlink_metadata().map(|m| (m.dev(), m.ino()));
        let same = match (id(&self.original), id(&self.copy)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if same && std::fs::remove_file(&self.copy).is_ok() {
            None
        } else {
            Some(self.copy)
        }
    }
}

/// Runs the merge tool on one conflicted file, without any question, and blocks until it is
/// closed: call it off the UI thread. `tool` `None` takes the configured one (`--gui` if
/// `merge.guitool` is set).
///
/// Output arrives like that of [`pull`](crate::pull). Cancelling kills git and the tool and
/// returns [`GitError::Cancelled`]; git's temporary files (`*_BACKUP_*`, `*_LOCAL_*`, ...)
/// may then stay in the work tree. If the tool fails, or does not change the file and
/// `trustExitCode` is off, git puts the conflicted file back and [`MergeToolResult::resolved`]
/// is `false`. Tools that need a terminal (vimdiff) fail.
///
/// [`InvalidInput`](ErrorKind::InvalidInput) if there is no tool, the file has no conflict, or
/// `git mergetool` cannot handle it (below).
///
/// Limits of `git mergetool` (a shell script), refused here: names with a line break, `"`, `\` or
/// other control characters, names at the root that start with `-`, and names with `*`, `?` or
/// `[` that would also match another file (it would merge that one). Resolve those with
/// [`resolve`](crate::resolve). Conflicts about deleted files, symbolic links and submodules are
/// questions on a terminal, so [`resolve`](crate::resolve) is for them too.
pub fn run_merge_tool(
    runner: &GitRunner,
    path: &Path,
    tool: Option<&str>,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<MergeToolResult> {
    let settings = merge_tool_config(runner)?;
    if tool.is_none() && settings.effective().is_none() {
        return Err(invalid("no merge tool is configured (merge.tool)"));
    }
    let file = list_conflicts(runner)?
        .into_iter()
        .find(|f| f.path == path)
        .ok_or_else(|| invalid(format!("'{}' has no conflict", path.display())))?;
    check_file(runner, &file)?;

    let mut args: Vec<OsString> = ["mergetool", "--no-prompt"].map(OsString::from).to_vec();
    match tool {
        Some(tool) => args.push(format!("--tool={tool}").into()),
        None if settings.gui_tool.is_some() => args.push("--gui".into()),
        None => {}
    }
    args.push("--".into());
    args.push(path.into());
    let kept = if settings.keep_backup {
        Kept::of(runner.cwd(), path)?
    } else {
        None
    };
    // git add in the script, and its diff, take the name literally.
    let literal = runner.clone().with_env("GIT_LITERAL_PATHSPECS", "1");
    let result = run_shown(&literal, &args, context, &mut on_event);
    let preserved_backup = kept.and_then(Kept::settle);
    let result = result?;
    let resolved = !list_conflicts(runner)?.iter().any(|f| f.path == path);
    Ok(MergeToolResult {
        result,
        resolved,
        preserved_backup,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_help() {
        let text = "'git mergetool --tool=<tool>' may be set to one of the following:\n\
            \t\tmeld       Use Meld (requires a graphical session)\n\
            \tuser-defined:\n\
            \t\tmine.cmd mine \"$MERGED\"\n\
            \n\
            The following tools are valid, but not currently available:\n\
            \t\tkdiff3     Use KDiff3 (requires a graphical session)\n\
            \n\
            Some of the tools listed above only work in a windowed\n";
        let tool = |name: &str, available, user_defined| MergeTool {
            name: name.into(),
            available,
            user_defined,
        };
        assert_eq!(
            parse_tool_help(text),
            [
                tool("meld", true, false),
                tool("mine", true, true),
                tool("kdiff3", false, false),
            ]
        );
    }
}
