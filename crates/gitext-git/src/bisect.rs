//! Bisect: start, mark, skip, reset, and where it stands.
//!
//! Port of `FormBisect`, `Commands.StartBisect/ContinueBisect/StopBisect` and
//! `GitModule.InTheMiddleOfBisect`. GE shows the state in git's own output only;
//! [`bisect_state`] reads it from git's files, so it is right for a bisect started elsewhere.
//!
//! The commands run like the operations ([`merge`](crate::merge), ...): they block, report
//! [`ProgressEvent`]s on the calling thread, can be cancelled, and a git that fails is not an
//! `Err`. git checks commits out: it refuses where local changes would be overwritten.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::error::Result;
use crate::object_id::ObjectId;
use crate::path;
use crate::progress::ProgressEvent;
use crate::remote::{RemoteContext, RemoteResult, git_paths};
use crate::runner::GitRunner;
use crate::sequencer::{commit_id, head_id, invalid, no_editor, run_shown};

/// What [`bisect_mark`] says about a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectMark {
    /// It does not have the bug.
    Good,
    /// It has it.
    Bad,
    /// It cannot be tested.
    Skip,
}

/// A bisect in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BisectState {
    /// The branch (or commit) [`bisect_reset`] goes back to.
    pub start: String,
    /// The commit checked out, the one to test.
    pub current: Option<ObjectId>,
    /// The oldest commit known to be bad.
    pub bad: Option<ObjectId>,
    /// Commits known to be good.
    pub good: Vec<ObjectId>,
    /// Skipped commits.
    pub skipped: Vec<ObjectId>,
    /// git's word for bad: `bad`, or what `bisect start --term-new` chose.
    pub bad_term: String,
    /// git's word for good.
    pub good_term: String,
    /// "revisions left to test after this", once a bad and a good commit are known and the
    /// result is not yet.
    pub revisions_left: Option<u32>,
    /// "roughly N steps".
    pub steps_left: Option<u32>,
    /// The first bad commit: the bisect is done, reset it.
    pub first_bad: Option<ObjectId>,
    /// Only skipped commits were left: any of these may be the first bad one.
    pub candidates: Vec<ObjectId>,
}

/// What became of a bisect command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BisectResult {
    /// Exit code and output; git says what it checked out. (It exits with 2 when only skipped
    /// commits are left, see [`BisectState::candidates`].)
    pub result: RemoteResult,
    /// The state now.
    pub state: Option<BisectState>,
}

struct Files {
    start: PathBuf,
    log: PathBuf,
    terms: PathBuf,
    names: PathBuf,
}

fn files(runner: &GitRunner) -> Result<Files> {
    let names = ["BISECT_START", "BISECT_LOG", "BISECT_TERMS", "BISECT_NAMES"];
    let mut paths = git_paths(runner, &names)?.into_iter();
    let mut next = || paths.next().unwrap_or_default();
    Ok(Files {
        start: next(),
        log: next(),
        terms: next(),
        names: next(),
    })
}

/// The words of `BISECT_NAMES`, which git writes quoted for the shell: `'a b' 'it'\''s'`.
fn dequote(text: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quoted = false;
    let mut bytes = text.iter().copied();
    while let Some(b) = bytes.next() {
        match b {
            b'\'' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            b'\\' if !quoted => {
                if let Some(next) = bytes.next() {
                    word.get_or_insert_default().push(next);
                }
            }
            b' ' | b'\n' | b'\t' if !quoted => words.extend(word.take()),
            _ => word.get_or_insert_default().push(b),
        }
    }
    words.extend(word);
    words
}

/// The id in `# <what> commit: [<id>] <subject>`.
fn logged_id(line: &str) -> Option<ObjectId> {
    let id = line.split_once(" commit: [")?.1.split_once(']')?.0;
    id.parse().ok()
}

/// What the end of the log says: the first bad commit, or the ones it may be.
fn verdict(log: &str, bad_term: &str) -> (Option<ObjectId>, Vec<ObjectId>) {
    let found = format!("# first {bad_term} commit: [");
    let possible = format!("# possible first {bad_term} commit: [");
    let mut lines = log.lines().rev().filter(|line| !line.is_empty()).peekable();
    if let Some(line) = lines.peek()
        && line.starts_with(&found)
    {
        return (logged_id(line), Vec::new());
    }
    let mut candidates: Vec<ObjectId> = lines
        .take_while(|line| line.starts_with(&possible))
        .filter_map(logged_id)
        .collect();
    candidates.reverse();
    (None, candidates)
}

/// The bisect in progress (`InTheMiddleOfBisect`), or `None`. One git command if there is none.
pub fn bisect_state(runner: &GitRunner) -> Result<Option<BisectState>> {
    let files = files(runner)?;
    let Ok(start) = std::fs::read(&files.start) else {
        return Ok(None);
    };
    let terms = std::fs::read_to_string(&files.terms).unwrap_or_default();
    let mut terms = terms.lines();
    let bad_term = terms.next().unwrap_or("bad").to_owned();
    let good_term = terms.next().unwrap_or("good").to_owned();
    let mut state = BisectState {
        start: String::from_utf8_lossy(&start).trim().to_owned(),
        current: head_id(runner)?,
        bad: None,
        good: Vec::new(),
        skipped: Vec::new(),
        revisions_left: None,
        steps_left: None,
        first_bad: None,
        candidates: Vec::new(),
        bad_term,
        good_term,
    };
    let out = runner.run_ok([
        "for-each-ref",
        "--format=%(refname) %(objectname)",
        "refs/bisect/",
    ])?;
    let good = format!("{}-", state.good_term);
    for line in out.stdout_lossy().lines() {
        let Some((name, id)) = line.split_once(' ') else {
            continue;
        };
        let (Some(name), Ok(id)) = (name.strip_prefix("refs/bisect/"), id.parse()) else {
            continue;
        };
        if name == state.bad_term {
            state.bad = Some(id);
        } else if name.starts_with(&good) {
            state.good.push(id);
        } else if name.starts_with("skip-") {
            state.skipped.push(id);
        }
    }
    let log = std::fs::read(&files.log).unwrap_or_default();
    (state.first_bad, state.candidates) = verdict(&String::from_utf8_lossy(&log), &state.bad_term);
    let Some(bad) = state.bad else {
        return Ok(Some(state));
    };
    if state.good.is_empty() || state.first_bad.is_some() || !state.candidates.is_empty() {
        return Ok(Some(state));
    }
    let mut args: Vec<OsString> = vec!["rev-list".into(), "--bisect-vars".into()];
    args.push(bad.to_hex().into());
    args.push("--not".into());
    args.extend(state.good.iter().map(|id| id.to_hex().into()));
    args.push("--".into());
    // `bisect start -- <paths>`.
    let names = std::fs::read(&files.names).unwrap_or_default();
    args.extend(
        dequote(&names)
            .iter()
            .map(|name| path::from_bytes(name).into_os_string()),
    );
    let out = runner.run_ok(&args)?;
    let text = out.stdout_lossy();
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
    };
    state.revisions_left = value("bisect_nr");
    state.steps_left = value("bisect_steps");
    Ok(Some(state))
}

fn command(
    runner: &GitRunner,
    args: &[String],
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<RemoteResult> {
    run_shown(&no_editor(runner), args, context, on_event)
}

fn finish(runner: &GitRunner, result: RemoteResult) -> Result<BisectResult> {
    Ok(BisectResult {
        state: bisect_state(runner)?,
        result,
    })
}

/// Starts a bisect. With revisions, they are marked right away, the good one first, as GE does
/// with two selected commits; git then checks out the first commit to test.
pub fn bisect_start(
    runner: &GitRunner,
    good: Option<&str>,
    bad: Option<&str>,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<BisectResult> {
    if files(runner)?.start.exists() {
        return Err(invalid("a bisect is in progress already"));
    }
    let id = |rev: Option<&str>| rev.map(|rev| commit_id(runner, rev)).transpose();
    let (good, bad) = (id(good)?, id(bad)?);
    let args = ["bisect".to_owned(), "start".to_owned()];
    let mut result = command(runner, &args, context, &mut on_event)?;
    for (word, id) in [("good", good), ("bad", bad)] {
        let Some(id) = id else {
            continue;
        };
        if !result.success() {
            break;
        }
        let args = ["bisect".to_owned(), word.to_owned(), id.to_hex()];
        let step = command(runner, &args, context, &mut on_event)?;
        result.exit = step.exit;
        result.output_log.push_str(&step.output_log);
    }
    finish(runner, result)
}

/// Marks `revisions`, or the checked out commit if there are none (`bisect good|bad|skip`).
pub fn bisect_mark(
    runner: &GitRunner,
    mark: BisectMark,
    revisions: &[&str],
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<BisectResult> {
    let state = bisect_state(runner)?.ok_or_else(|| invalid("no bisect is in progress"))?;
    let word = match mark {
        BisectMark::Good => state.good_term,
        BisectMark::Bad => state.bad_term,
        BisectMark::Skip => "skip".to_owned(),
    };
    let mut args = vec!["bisect".to_owned(), word];
    for revision in revisions {
        args.push(commit_id(runner, revision)?.to_hex());
    }
    let result = command(runner, &args, context, &mut on_event)?;
    finish(runner, result)
}

/// Ends the bisect and checks out where it started (`bisect reset`). Commits made while
/// bisecting are on no branch afterwards.
pub fn bisect_reset(
    runner: &GitRunner,
    context: &RemoteContext,
    mut on_event: impl FnMut(ProgressEvent),
) -> Result<BisectResult> {
    if !files(runner)?.start.exists() {
        return Err(invalid("no bisect is in progress"));
    }
    let args = ["bisect".to_owned(), "reset".to_owned()];
    let result = command(runner, &args, context, &mut on_event)?;
    finish(runner, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoted_names() {
        assert_eq!(dequote(b"\n"), Vec::<Vec<u8>>::new());
        assert_eq!(
            dequote(br" 'a b' 'it'\''s' ''"),
            [b"a b".to_vec(), b"it's".to_vec(), Vec::new()]
        );
    }

    #[test]
    fn the_end_of_the_log_has_the_verdict() {
        let id = "c85de2b78bec74a6fbc484f9aea1a80e41b4b0b8";
        let found = format!("git bisect bad\n# first bad commit: [{id}] c11\n");
        assert_eq!(verdict(&found, "bad").0, id.parse().ok());
        let later = format!("{found}git bisect good\n");
        assert_eq!(verdict(&later, "bad"), (None, Vec::new()));
        let some =
            format!("# only skipped commits left to test\n# possible first new commit: [{id}] a\n");
        assert_eq!(verdict(&some, "new").1, [id.parse().unwrap()]);
    }
}
