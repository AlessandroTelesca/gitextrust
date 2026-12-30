//! Sparse working copy: whether it is on, its rules, and turning it on and off.
//!
//! Port of `FormSparseWorkingCopy` and `FormSparseWorkingCopyViewModel`: `core.sparsecheckout`
//! and `info/sparse-checkout` with patterns as in `.gitignore`.
//!
//! **Where this differs from GE, for safety:** GE refreshes with `git read-tree -m -u HEAD`,
//! which silently throws away what is staged. Here `git sparse-checkout reapply` (git 2.27) does
//! it, which keeps staged and changed files; with an older git the refresh fails and says so. It
//! runs
//! with `core.sparseCheckoutCone=false`, so the rules mean what GE's editor shows. And when
//! sparse checkout is turned off, the files come back *before* the setting is removed: git
//! restores nothing once it is off.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use crate::discover::require_work_tree;
use crate::error::Result;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{invalid, run_shown};
use crate::textfile::{SaveOutcome, TextFile, read_text_file, save_text_file};

const SETTING: &str = "core.sparsecheckout";

/// The sparse checkout of a work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseCheckout {
    /// `core.sparsecheckout` is true.
    pub enabled: bool,
    /// `info/sparse-checkout`, to edit with [`TextFile::text`].
    pub rules: TextFile,
}

/// What [`save_sparse_checkout`] is to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SparseChange {
    /// "Enable sparse checkout".
    pub enabled: bool,
    /// The new contents of the rules file; `None` leaves it as it is.
    pub rules: Option<Vec<u8>>,
    /// When turning it off with rules that leave files out ([`SparseWarning::RulesLeftOut`]):
    /// put `/*` in place of them, so that all files come back. GE asks this; with `false` the
    /// files that are left out now stay missing and git no longer knows why.
    pub restore_all: bool,
    /// "Refresh working copy": check files out and remove them as the rules say.
    pub refresh: bool,
}

/// Why the user is to be asked before a [`SparseChange`] is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SparseWarning {
    /// Turned off while the rules leave something out: offer [`SparseChange::restore_all`].
    RulesLeftOut {
        /// There is no active rule at all.
        empty: bool,
    },
    /// Turned on with no active rule: the refresh removes every unchanged file.
    RemovesEverything,
}

/// The only active rules are `/*`.
fn takes_all(rules: &[u8]) -> bool {
    let mut lines = active_rules(rules).peekable();
    lines.peek().is_some() && lines.all(|line| line == b"/*")
}

/// The setting and the rules.
pub fn sparse_checkout(runner: &GitRunner) -> Result<SparseCheckout> {
    let out = runner.run(["config", "--type=bool", "--get", SETTING])?;
    let path = git_paths(runner, &["info/sparse-checkout"])?
        .pop()
        .unwrap_or_default();
    Ok(SparseCheckout {
        enabled: out.stdout_lossy().trim() == "true",
        rules: read_text_file(path)?,
    })
}

/// The files marked skip-worktree (`git update-index --skip-worktree`) that are there.
///
/// git takes the mark off these as soon as sparse checkout is on, and putting it back does not
/// hold: ask before turning it on.
pub fn skip_worktree_present(runner: &GitRunner) -> Result<Vec<PathBuf>> {
    let out = runner.run_ok(["ls-files", "-v", "-z"])?;
    Ok(out
        .stdout
        .split(|&b| b == 0)
        // `s`: assumed unchanged as well.
        .filter_map(|entry| {
            entry
                .strip_prefix(b"S ")
                .or_else(|| entry.strip_prefix(b"s "))
        })
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .filter(|path| runner.cwd().join(path).symlink_metadata().is_ok())
        .collect())
}

/// The lines that are patterns: not empty and not a comment, trimmed.
fn active_rules(rules: &[u8]) -> impl Iterator<Item = &[u8]> {
    rules
        .split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
}

/// What to ask before `change` is saved over `current`.
pub fn sparse_warning(current: &SparseCheckout, change: &SparseChange) -> Option<SparseWarning> {
    let rules = change
        .rules
        .as_deref()
        .unwrap_or_else(|| current.rules.bytes());
    let empty = active_rules(rules).next().is_none();
    if change.enabled {
        (empty && change.refresh).then_some(SparseWarning::RemovesEverything)
    } else {
        (current.enabled && !takes_all(rules)).then_some(SparseWarning::RulesLeftOut { empty })
    }
}

/// `/*` and the old rules as comments (GE's adjustment when it is turned off).
fn take_all(rules: &[u8]) -> Vec<u8> {
    let mut new = b"/*\n".to_vec();
    for line in rules.split_inclusive(|&b| b == b'\n') {
        let text = line.trim_ascii();
        if !text.is_empty() && !text.starts_with(b"#") {
            new.push(b'#');
        }
        new.extend_from_slice(line);
    }
    new
}

/// Sets `core.sparsecheckout` where it takes effect: in the settings of the linked work tree if
/// it is set there.
fn set_enabled(runner: &GitRunner, value: &str) -> Result<()> {
    // `--show-scope` came with git 2.26; before, there is nothing but `--local` to find.
    let out = runner.run(["config", "--show-scope", "--get", SETTING])?;
    let scope = match out.stdout_lossy().split_once('\t') {
        Some(("worktree", _)) => "--worktree",
        _ => "--local",
    };
    let writer = runner.clone().with_read_only(false);
    writer.run_ok(["config", scope, SETTING, value])?;
    Ok(())
}

fn reapply(
    runner: &GitRunner,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    let args = [
        "-c",
        "core.sparseCheckoutCone=false",
        "sparse-checkout",
        "reapply",
    ];
    run_shown(runner, &args, context, on_event)
}

/// Saves the rules and the setting and refreshes the work tree, in the order that keeps files
/// safe. `current` is what was read before editing; refused if the rules file changed since.
///
/// **Ask first** where [`sparse_warning`] says so. Turning it off refreshes only if the rules
/// then take all files. The result is that of the refresh (a success without one). Changed and untracked files are never removed; git says in the output which it
/// left. If turning off fails, sparse checkout stays on.
pub fn save_sparse_checkout(
    runner: &GitRunner,
    current: &SparseCheckout,
    change: &SparseChange,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    require_work_tree(runner)?;
    let done = RemoteResult {
        exit: Some(0),
        output_log: String::new(),
    };
    if read_text_file(&current.rules.path)?.contents != current.rules.contents {
        return Err(invalid("the rules file was changed by someone else"));
    }
    let adjust = !change.enabled && change.restore_all && sparse_warning(current, change).is_some();
    let rules = if adjust {
        let old = change.rules.as_deref();
        Some(take_all(old.unwrap_or_else(|| current.rules.bytes())))
    } else {
        change.rules.clone()
    };
    // git can only take files back while it is on. Rules that leave files out are not applied
    // on the way out.
    let restore = !change.enabled
        && current.enabled
        && change.refresh
        && takes_all(rules.as_deref().unwrap_or_else(|| current.rules.bytes()));
    let enable = change.enabled || restore;
    if enable != current.enabled {
        set_enabled(runner, if enable { "true" } else { "false" })?;
    }
    if let Some(rules) = &rules {
        let saved = save_text_file(&current.rules, rules);
        if !matches!(saved, Ok(SaveOutcome::Saved(_))) {
            // The setting goes with the rules.
            if enable != current.enabled {
                set_enabled(runner, if current.enabled { "true" } else { "false" })?;
            }
            saved?;
            return Err(invalid("the rules file was changed by someone else"));
        }
    }
    // Off and staying off, or turned off with files left out: nothing for git to do.
    let result = if change.refresh && (change.enabled || restore) {
        reapply(runner, context, &mut on_event)?
    } else {
        done
    };
    if !change.enabled && enable && result.success() {
        set_enabled(runner, "false")?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_all_keeps_the_old_rules_as_comments() {
        assert_eq!(
            take_all(b"# c\r\n/a\r\n\r\n !b\n/c"),
            b"/*\n# c\r\n#/a\r\n\r\n# !b\n#/c"
        );
        assert_eq!(take_all(b""), b"/*\n");
    }
}
