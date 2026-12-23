//! Whether HEAD is still where an operation left it, as far as its reflog tells. For `continue`
//! and `skip`: git goes on wherever HEAD is by then, and changes whatever is checked out there.

use crate::error::Result;
use crate::runner::GitRunner;
use crate::sequencer::head_id;

/// An entry of HEAD's reflog.
struct Entry {
    /// What HEAD was from then on.
    id: String,
    /// Seconds since the epoch.
    time: i64,
    subject: String,
}

/// Far more than are written between two stops of an operation.
const ENTRIES: &str = "2000";

/// Newest first; empty where HEAD has no reflog, or one that does not end where HEAD is.
fn entries(runner: &GitRunner) -> Result<Vec<Entry>> {
    let out = runner.run([
        "log",
        "--walk-reflogs",
        "--no-show-signature",
        "--date=unix",
        "--format=%H%x00%gd%x00%gs",
        "-n",
        ENTRIES,
        "HEAD",
        "--",
    ])?;
    let entries: Vec<Entry> = out
        .stdout_lossy()
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\0');
            let (id, selector, subject) = (fields.next()?, fields.next()?, fields.next()?);
            let time = selector.split_once('{')?.1.trim_end_matches('}');
            Some(Entry {
                id: id.to_owned(),
                time: time.parse().ok()?,
                subject: subject.to_owned(),
            })
        })
        .collect();
    let head = head_id(runner)?.map(|id| id.to_hex().to_string());
    let current = entries.first().map(|e| &e.id) == head.as_ref();
    Ok(if current { entries } else { Vec::new() })
}

/// What a `git checkout` or `switch` went from and to.
fn checked_out(subject: &str) -> Option<(&str, &str)> {
    let moved = subject.strip_prefix("checkout: moving from ")?;
    moved.split_once(" to ")
}

/// An entry of a rebase: `rebase (pick): subject`, or with another command in front where one
/// ran it (`pull --rebase (pick): subject`).
fn by_rebase(subject: &str) -> bool {
    const STEPS: [&str; 11] = [
        "start", "pick", "continue", "reword", "edit", "squash", "fixup", "reset", "label",
        "merge", "finish",
    ];
    if subject.starts_with("checkout: ") || subject.starts_with("commit") {
        return false;
    }
    subject.starts_with("rebase")
        || subject.ends_with(": fast-forward")
        || STEPS
            .iter()
            .any(|step| subject.contains(&format!(" ({step}): ")))
}

/// Where the rebase in progress is.
pub(crate) struct Place {
    /// Its commit: what git wrote last, moved on by commits and resets made since, but not by
    /// checkouts.
    pub(crate) line: String,
    /// HEAD was checked out away from there and not back.
    pub(crate) away: bool,
    /// Nothing but the rebase wrote HEAD since its last step.
    pub(crate) untouched: bool,
    /// What HEAD was since the rebase wrote it last, newest first.
    pub(crate) since: Vec<String>,
}

fn is_branch(runner: &GitRunner, name: &str) -> Result<bool> {
    let full = format!("refs/heads/{name}");
    Ok(runner
        .run(["show-ref", "--verify", "--quiet", &full])?
        .success())
}

/// `None` where the reflog cannot tell. `onto` is the new base of the rebase: one of a detached
/// HEAD that was there already writes no entry for going there, and what is found is of an
/// earlier rebase.
pub(crate) fn rebase_place(runner: &GitRunner, onto: &str) -> Result<Option<Place>> {
    let entries = entries(runner)?;
    let started = entries
        .iter()
        .find(|e| by_rebase(&e.subject) && e.subject.contains(": checkout "));
    let Some(at) = entries.iter().position(|e| by_rebase(&e.subject)) else {
        return Ok(None);
    };
    if started.is_none_or(|e| e.id != onto) {
        return Ok(None);
    }
    let mut line = entries[at].id.clone();
    let mut away = false;
    for entry in entries[..at].iter().rev() {
        if let Some((_, to)) = checked_out(&entry.subject) {
            // A rebase has no branch checked out, even one at the same commit.
            away = entry.id != line || is_branch(runner, to)?;
        } else if !away {
            line.clone_from(&entry.id);
        }
    }
    Ok(Some(Place {
        line,
        away,
        untouched: at == 0,
        since: entries[..=at].iter().map(|e| e.id.clone()).collect(),
    }))
}

/// The branch (or commit) that was checked out when the cherry-pick or revert last did
/// something, if another one was checked out since and `now` is not it again. It started at
/// the time `started`, with HEAD at `first`.
pub(crate) fn switched_from(
    runner: &GitRunner,
    started: i64,
    first: &str,
    now: &str,
) -> Result<Option<String>> {
    let own = |subject: &str| {
        ["cherry-pick:", "revert:", "commit (cherry-pick)"]
            .iter()
            .any(|prefix| subject.starts_with(prefix))
    };
    let from = entries(runner)?
        .iter()
        // Of two entries of the second it started in, the one from before has HEAD at `first`.
        .take_while(|e| {
            !own(&e.subject) && (e.time > started || (e.time == started && e.id != first))
        })
        .filter_map(|e| checked_out(&e.subject).map(|(from, _)| from.to_owned()))
        .last();
    Ok(from.filter(|from| from != now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_of_a_rebase_are_known() {
        for subject in [
            "rebase (start): checkout main",
            "rebase: fast-forward",
            "rebase -i (pick): s1",
            "pull -q --rebase=interactive o main (pick): s1",
        ] {
            assert!(by_rebase(subject), "{subject}");
        }
        for subject in [
            "commit: fix (pick): it",
            "commit (merge): Merge branch 'x'",
            "checkout: moving from a to b",
            "reset: moving to HEAD",
            "merge side: Fast-forward",
        ] {
            assert!(!by_rebase(subject), "{subject}");
        }
    }
}
