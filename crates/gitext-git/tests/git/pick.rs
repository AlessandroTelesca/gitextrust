//! Cherry-pick and revert, their stops, continue, skip and abort.

use std::path::Path;
use std::time::{Duration, Instant};

use gitext_git::{
    CherryPickOptions, CommitOptions, ContinueOptions, GitError, Operation, OperationResult,
    Outcome, RemoteContext, RevertOptions, Side, StagedWork, abort_operation, cherry_pick, commit,
    continue_operation, prepared_message, quit_operation, revert, side_labels, skip_operation,
};

use super::ops::{Fx, context, diverged, expect, refused, runner, state_of};

fn picks(commits: &[&str]) -> CherryPickOptions {
    CherryPickOptions {
        commits: commits.iter().map(|&c| c.to_owned()).collect(),
        ..CherryPickOptions::default()
    }
}

fn staging(commits: &[&str]) -> CherryPickOptions {
    CherryPickOptions {
        commit: false,
        ..picks(commits)
    }
}

fn reverts(commits: &[&str]) -> RevertOptions {
    RevertOptions {
        commits: commits.iter().map(|&c| c.to_owned()).collect(),
        ..RevertOptions::default()
    }
}

fn pick(fx: &Fx, options: &CherryPickOptions) -> OperationResult {
    cherry_pick(&fx.runner, options, &context(), |_| {}).unwrap()
}

fn undo(fx: &Fx, options: &RevertOptions) -> OperationResult {
    revert(&fx.runner, options, &context(), |_| {}).unwrap()
}

/// `topic` adds `a` and `b`; `main` is checked out, one commit on.
fn series() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("a", "a\n", "add a");
    fx.change("b", "b\n", "add b");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx
}

#[test]
fn single_and_several_commits() {
    let fx = series();
    let options = CherryPickOptions {
        add_reference: true,
        ..picks(&["topic~1"])
    };
    let result = pick(&fx, &options);
    expect(&result, Outcome::Finished);
    assert!(result.head_changed && result.state.is_none());
    let message = fx.message("HEAD");
    assert!(
        message.contains(&format!(
            "(cherry picked from commit {})",
            fx.rev("topic~1")
        )),
        "{message}"
    );

    let fx = series();
    // Applied in the order given.
    expect(&pick(&fx, &picks(&["topic", "topic~1"])), Outcome::Finished);
    assert_eq!(fx.subjects("HEAD~2..HEAD"), ["add a", "add b"]);
}

#[test]
fn no_commit_only_stages() {
    let fx = series();
    let before = fx.head();
    let result = pick(&fx, &staging(&["topic~1"]));
    expect(&result, Outcome::Finished);
    assert!(result.state.is_none(), "{:?}", result.state);
    assert_eq!((fx.head(), fx.staged()), (before.clone(), "a".into()));
    // Several, on top of what is staged.
    expect(&pick(&fx, &staging(&["topic"])), Outcome::Finished);
    assert_eq!((fx.head(), fx.staged()), (before.clone(), "a\nb".into()));

    let fx = series();
    expect(
        &pick(&fx, &staging(&["topic~1", "topic"])),
        Outcome::Finished,
    );
    assert_eq!(fx.staged(), "a\nb");
}

#[test]
fn a_merge_commit_needs_its_parent() {
    let fx = series();
    fx.git(&["checkout", "-q", "-b", "merged", "main"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge topic", "topic"]);
    fx.git(&["checkout", "-q", "main"]);
    let result = pick(&fx, &picks(&["merged"]));
    expect(&result, Outcome::Failed);
    assert!(result.state.is_none() && !result.head_changed);

    let options = CherryPickOptions {
        mainline: Some(1),
        ..picks(&["merged"])
    };
    expect(&pick(&fx, &options), Outcome::Finished);
    assert!(fx.exists("a") && fx.exists("b"));
    assert_eq!(fx.subjects("HEAD~1..HEAD"), ["merge topic"]);

    let staged = CherryPickOptions {
        commit: false,
        ..options
    };
    fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
    expect(&pick(&fx, &staged), Outcome::Finished);
    assert_eq!(fx.staged(), "a\nb");
    refused(cherry_pick(&fx.runner, &picks(&[]), &context(), |_| {}));
    refused(cherry_pick(
        &fx.runner,
        &picks(&["--abort"]),
        &context(),
        |_| {},
    ));
}

#[test]
fn conflict_continue() {
    let mut fx = diverged();
    let start = fx.head();
    let result = pick(&fx, &picks(&["topic~1", "topic"]));
    expect(&result, Outcome::Conflicts);
    let state = state_of(&result);
    assert_eq!(state.operation, Operation::CherryPick);
    assert_eq!(state.current.unwrap().to_string(), fx.rev("topic~1"));
    assert_eq!(state.subject.as_deref(), Some("topic f"));
    assert_eq!((state.remaining, state.no_commit), (1, false));
    let labels = side_labels(&fx.runner).unwrap();
    assert!(!labels.swapped);
    assert_eq!(labels.label(Side::Ours), "ours (main)");
    assert!(labels.label(Side::Theirs).starts_with("theirs ("));

    expect(
        &fx.resume(Operation::CherryPick, &ContinueOptions::default()),
        Outcome::Conflicts,
    );
    fx.solve("f", "both\n");
    let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects(&format!("{start}..")), ["topic g", "topic f"]);
    assert_eq!(fx.message("HEAD~1"), "topic f");

    // With another message; the author stays.
    fx.git(&["reset", "-q", "--hard", &start]);
    pick(&fx, &picks(&["topic~1", "topic"]));
    fx.solve("f", "both\n");
    let message = ContinueOptions {
        message: Some("picked f\n\n# kept".into()),
        ..ContinueOptions::default()
    };
    expect(
        &fx.resume(Operation::CherryPick, &message),
        Outcome::Finished,
    );
    assert_eq!(fx.message("HEAD~1"), "picked f\n\n# kept");
    assert_eq!(
        fx.git(&["log", "-1", "--format=%an %at", "HEAD~1"]),
        fx.git(&["log", "-1", "--format=%an %at", "topic~1"])
    );

    // Committed by hand in between: the sequence is still open.
    fx.git(&["reset", "-q", "--hard", &start]);
    pick(&fx, &picks(&["topic~1", "topic"]));
    fx.solve("f", "by hand\n");
    fx.commit("mine");
    let state = fx.state().unwrap();
    assert_eq!((state.current, state.remaining), (None, 1));
    expect(
        &fx.resume(Operation::CherryPick, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects(&format!("{start}..")), ["topic g", "mine"]);
}

#[test]
pub(super) fn conflict_skip_and_abort() {
    let fx = diverged();
    expect(
        &pick(&fx, &picks(&["topic~1", "topic"])),
        Outcome::Conflicts,
    );
    let result = fx.skip(Operation::CherryPick);
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("HEAD~1..HEAD"), ["topic g"]);
    assert_eq!(fx.read("f"), "main\n");

    let fx = diverged();
    fx.write("untracked", "u\n");
    fx.write("g2", "staged\n");
    let before = fx.snapshot();
    for commits in [&["topic~1"][..], &["topic", "topic~1"][..]] {
        expect(&pick(&fx, &picks(commits)), Outcome::Conflicts);
        let result = fx.abort(Operation::CherryPick);
        expect(&result, Outcome::Finished);
        assert_eq!(fx.snapshot(), before, "{commits:?}");
    }
}

#[test]
fn empty_after_resolution() {
    for allow_empty in [false, true] {
        let fx = diverged();
        let start = fx.head();
        expect(
            &pick(&fx, &picks(&["topic~1", "topic"])),
            Outcome::Conflicts,
        );
        fx.git(&["checkout", "-q", "HEAD", "--", "f"]);
        assert!(fx.state().unwrap().empty);
        let result = fx.resume(
            Operation::CherryPick,
            &ContinueOptions {
                allow_empty,
                ..ContinueOptions::default()
            },
        );
        if allow_empty {
            expect(&result, Outcome::Finished);
            assert_eq!(fx.subjects(&format!("{start}..")), ["topic g", "topic f"]);
        } else {
            // git does not drop it on its own.
            expect(&result, Outcome::Empty);
            expect(&fx.skip(Operation::CherryPick), Outcome::Finished);
            assert_eq!(fx.subjects(&format!("{start}..")), ["topic g"]);
        }
    }
}

#[test]
fn an_empty_commit_is_recorded_only_on_request() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "topic"]);
    fx.commit("nothing");
    fx.git(&["checkout", "-q", "main"]);
    let result = pick(&fx, &picks(&["topic"]));
    expect(&result, Outcome::Empty);
    let options = ContinueOptions {
        allow_empty: true,
        message: Some("still nothing".into()),
    };
    expect(
        &fx.resume(Operation::CherryPick, &options),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("HEAD~2..HEAD"), ["still nothing", "main work"]);
}

#[test]
fn a_conflict_without_commit_can_be_continued_or_aborted() {
    for commits in [&["topic~1"][..], &["topic~1", "topic"][..]] {
        let fx = diverged();
        let start = fx.head();
        let before = fx.snapshot();
        let result = pick(&fx, &staging(commits));
        expect(&result, Outcome::Conflicts);
        let state = state_of(&result);
        assert_eq!(state.operation, Operation::CherryPick);
        assert!(state.no_commit && !state.empty);
        assert_eq!(state.subject.as_deref(), Some("topic f"));
        assert_eq!(state.remaining, commits.len() - 1);
        expect(&fx.abort(Operation::CherryPick), Outcome::Finished);
        assert_eq!(fx.snapshot(), before, "{commits:?}");

        pick(&fx, &staging(commits));
        expect(
            &fx.resume(Operation::CherryPick, &ContinueOptions::default()),
            Outcome::Conflicts,
        );
        fx.solve("f", "both\n");
        let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        assert_eq!(fx.head(), start, "nothing is committed");
        let staged = if commits.len() == 1 { "f" } else { "f\ng" };
        assert_eq!(fx.staged(), staged);
        assert!(prepared_message(&fx.runner).unwrap().is_some());
    }
}

#[test]
fn skip_without_commit() {
    let fx = diverged();
    expect(
        &pick(&fx, &staging(&["topic~1", "topic"])),
        Outcome::Conflicts,
    );
    expect(&fx.skip(Operation::CherryPick), Outcome::Finished);
    assert_eq!(fx.staged(), "g");
    assert_eq!(fx.read("f"), "main\n");
    refused(skip_operation(
        &fx.runner,
        Operation::CherryPick,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
}

#[test]
fn a_linked_work_tree_has_its_own_pick() {
    let fx = diverged();
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "linked",
        linked.to_str().unwrap(),
    ]);
    let there = runner(&linked);
    let result = cherry_pick(&there, &picks(&["topic~1", "topic"]), &context(), |_| {}).unwrap();
    expect(&result, Outcome::Conflicts);
    assert!(fx.state().is_none());
    assert_eq!(state_of(&result).operation, Operation::CherryPick);
    assert_eq!(side_labels(&there).unwrap().ours, "linked");
    let staged = StagedWork::Protect;
    let result = abort_operation(&there, Operation::CherryPick, staged, &context(), |_| {});
    expect(&result.unwrap(), Outcome::Finished);
}

#[test]
pub(super) fn revert_one_and_several() {
    let fx = series();
    fx.git(&["checkout", "-q", "topic"]);
    let result = undo(&fx, &reverts(&["topic"]));
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("HEAD~1..HEAD"), ["Revert \"add b\""]);
    assert!(!fx.exists("b"));

    let fx = series();
    fx.git(&["checkout", "-q", "topic"]);
    expect(
        &undo(&fx, &reverts(&["topic", "topic~1"])),
        Outcome::Finished,
    );
    assert_eq!(
        fx.subjects("HEAD~2..HEAD"),
        ["Revert \"add a\"", "Revert \"add b\""]
    );
    assert!(!fx.exists("a") && !fx.exists("b"));
}

#[test]
fn revert_without_commit_keeps_the_prepared_message() {
    let fx = series();
    fx.git(&["checkout", "-q", "topic"]);
    let before = fx.head();
    let stage = |commit: &str| RevertOptions {
        commit: false,
        ..reverts(&[commit])
    };
    // git stays "reverting" until the commit.
    let result = undo(&fx, &stage("topic"));
    expect(&result, Outcome::Stopped);
    assert_eq!(state_of(&result).operation, Operation::Revert);
    expect(&undo(&fx, &stage("topic~1")), Outcome::Stopped);
    assert_eq!(fx.head(), before);
    assert_eq!(fx.staged(), "a\nb");
    let message = prepared_message(&fx.runner).unwrap().unwrap();
    let second = message.find("Revert \"add a\"").unwrap();
    assert!(
        message.find("Revert \"add b\"").unwrap() < second,
        "{message}"
    );

    let result = fx.resume(Operation::Revert, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert!(result.head_changed && fx.staged().is_empty());

    // Or given up.
    fx.git(&["reset", "-q", "--hard", &before]);
    undo(&fx, &stage("topic"));
    expect(&fx.abort(Operation::Revert), Outcome::Finished);
    assert!(fx.exists("b") && fx.staged().is_empty());
}

#[test]
fn revert_of_a_merge() {
    let fx = series();
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge topic", "topic"]);
    expect(&undo(&fx, &reverts(&["HEAD"])), Outcome::Failed);
    assert!(fx.state().is_none());
    let options = RevertOptions {
        mainline: Some(1),
        ..reverts(&["HEAD"])
    };
    expect(&undo(&fx, &options), Outcome::Finished);
    assert!(!fx.exists("a") && !fx.exists("b") && fx.exists("m"));
}

/// Three commits to the same line of `f`; reverting an older one conflicts.
fn stacked() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "0\n", "zero");
    fx.change("f", "1\n", "one");
    fx.change("g", "g\n", "other");
    fx.change("f", "2\n", "two");
    fx
}

#[test]
fn revert_conflict_continue_skip_abort() {
    let fx = stacked();
    let start = fx.head();
    let result = undo(&fx, &reverts(&["HEAD~2", "HEAD~1"]));
    expect(&result, Outcome::Conflicts);
    let state = state_of(&result);
    assert_eq!(state.operation, Operation::Revert);
    assert_eq!(state.subject.as_deref(), Some("one"));
    assert_eq!(state.remaining, 1);
    let labels = side_labels(&fx.runner).unwrap();
    assert!(labels.label(Side::Theirs).starts_with("theirs (revert of "));
    // The wrong operation is refused.
    refused(continue_operation(
        &fx.runner,
        Operation::CherryPick,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
    fx.solve("f", "solved\n");
    let message = ContinueOptions {
        message: Some("undo one".into()),
        ..ContinueOptions::default()
    };
    expect(&fx.resume(Operation::Revert, &message), Outcome::Finished);
    assert_eq!(
        fx.subjects(&format!("{start}..")),
        ["Revert \"other\"", "undo one"]
    );

    fx.git(&["reset", "-q", "--hard", &start]);
    undo(&fx, &reverts(&["HEAD~2", "HEAD~1"]));
    expect(&fx.skip(Operation::Revert), Outcome::Finished);
    assert_eq!(fx.subjects(&format!("{start}..")), ["Revert \"other\""]);
    assert_eq!(fx.read("f"), "2\n");

    fx.git(&["reset", "-q", "--hard", &start]);
    fx.write("untracked", "u\n");
    let before = fx.snapshot();
    undo(&fx, &reverts(&["HEAD~2", "HEAD~1"]));
    expect(&fx.abort(Operation::Revert), Outcome::Finished);
    assert_eq!(fx.snapshot(), before);

    // Without commit.
    let options = RevertOptions {
        commit: false,
        ..reverts(&["HEAD~2"])
    };
    let result = undo(&fx, &options);
    expect(&result, Outcome::Conflicts);
    assert!(state_of(&result).no_commit);
    expect(&fx.abort(Operation::Revert), Outcome::Finished);
    assert_eq!(fx.snapshot(), before);
}

#[test]
fn a_stopped_am_takes_no_message() {
    let fx = diverged();
    let patch = fx.git(&["format-patch", "-1", "--stdout", "topic~1"]);
    let file = fx.path(".git/patch.mbox");
    std::fs::write(&file, patch + "\n").unwrap();
    fx.try_git(&["am", file.to_str().unwrap()]);
    let state = fx.state().unwrap();
    assert_eq!(state.operation, Operation::Am);
    assert_eq!(state.rebase.map(|p| (p.done, p.total)), Some((1, 1)));
    assert_eq!(state.subject.as_deref(), Some("topic f"));
    let options = ContinueOptions {
        message: Some("mine".into()),
        ..ContinueOptions::default()
    };
    refused(continue_operation(
        &fx.runner,
        Operation::Am,
        &options,
        &context(),
        |_| {},
    ));
}

/// `diverged`, on `main` with a tracked file `other`, changed and staged together with a new
/// file, as after an earlier `--no-commit` pick.
fn with_staged_work() -> Fx {
    let mut fx = diverged();
    fx.change("other", "committed\n", "other");
    fx.write("other", "staged work\n");
    fx.write("newfile", "staged work\n");
    fx.git(&["add", "other", "newfile"]);
    fx
}

#[track_caller]
fn kept(fx: &Fx) {
    assert_eq!(fx.read("other"), "staged work\n");
    assert_eq!(fx.read("newfile"), "staged work\n");
    let staged = fx.staged();
    assert!(
        staged.contains("newfile") && staged.contains("other"),
        "{staged}"
    );
}

fn abort_with(
    fx: &Fx,
    operation: Operation,
    staged: StagedWork,
) -> gitext_git::Result<OperationResult> {
    abort_operation(&fx.runner, operation, staged, &context(), |_| {})
}

fn quit(fx: &Fx, operation: Operation) -> OperationResult {
    quit_operation(&fx.runner, operation, &context(), |_| {}).unwrap()
}

/// Neither abort nor skip touches the staged work; quitting ends the operation and keeps it.
#[track_caller]
fn is_protected(fx: &Fx, operation: Operation) {
    assert!(fx.state().unwrap().staged_before);
    refused(abort_with(fx, operation, StagedWork::Protect));
    refused(skip_operation(
        &fx.runner,
        operation,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
    kept(fx);
    let result = quit(fx, operation);
    assert!(result.state.is_none(), "{}", result.result.output_log);
    kept(fx);
}

#[test]
fn staged_work_survives_a_pick_without_commit() {
    // `topic~1` conflicts; a pick that succeeds leaves nothing that could be aborted.
    let fx = with_staged_work();
    expect(&pick(&fx, &staging(&["topic~1"])), Outcome::Conflicts);
    is_protected(&fx, Operation::CherryPick);
    assert_eq!(fx.conflicted(), ["f"]);
}

#[test]
fn staged_work_survives_a_revert_without_commit() {
    let fx = with_staged_work();
    let options = RevertOptions {
        commit: false,
        ..reverts(&["main~1"])
    };
    expect(&undo(&fx, &options), Outcome::Stopped);
    is_protected(&fx, Operation::Revert);
    assert_eq!(fx.read("f"), "base\n");
}

#[test]
fn staged_work_survives_a_refused_series() {
    // git refuses to commit over staged changes, but leaves the sequence to be aborted.
    let fx = with_staged_work();
    expect(&pick(&fx, &picks(&["topic~1", "topic"])), Outcome::Failed);
    is_protected(&fx, Operation::CherryPick);
}

#[test]
fn staged_work_survives_accumulated_picks_and_a_conflict() {
    let fx = with_staged_work();
    expect(&pick(&fx, &staging(&["topic"])), Outcome::Finished);
    let result = pick(&fx, &staging(&["topic~1", "topic"]));
    expect(&result, Outcome::Conflicts);
    assert!(state_of(&result).staged_before);
    fx.solve("f", "solved\n");
    // The rest runs as a sequence of its own, which is still the same operation.
    let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    kept(&fx);
}

#[test]
fn staged_work_is_remembered_across_stops() {
    let fx = with_staged_work();
    let result = pick(&fx, &staging(&["topic~1", "topic"]));
    expect(&result, Outcome::Conflicts);
    fx.solve("f", "solved\n");
    // Stop again: the next step finds a file in the way.
    fx.write("g", "in the way\n");
    let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
    expect(&result, Outcome::Failed);
    assert!(state_of(&result).staged_before && state_of(&result).not_applied);
    refused(abort_with(&fx, Operation::CherryPick, StagedWork::Protect));
    kept(&fx);
}

#[test]
fn discarding_staged_work_needs_consent() {
    let fx = with_staged_work();
    expect(&pick(&fx, &staging(&["topic~1"])), Outcome::Conflicts);
    let result = abort_with(&fx, Operation::CherryPick, StagedWork::Discard).unwrap();
    expect(&result, Outcome::Finished);
    assert_eq!(fx.read("other"), "committed\n");
}

#[test]
fn a_clean_start_needs_no_consent_and_old_marks_do_not_stick() {
    let fx = diverged();
    expect(&pick(&fx, &staging(&["topic~1"])), Outcome::Conflicts);
    // What is staged now was staged after the pick started.
    fx.write("later", "later\n");
    fx.git(&["add", "later"]);
    assert!(!fx.state().unwrap().staged_before);

    let fx = with_staged_work();
    expect(&pick(&fx, &staging(&["topic~1"])), Outcome::Conflicts);
    assert!(fx.state().unwrap().staged_before);
    // Finished in a terminal; another pick starts there, on the same HEAD, from a clean index.
    fx.git(&["cherry-pick", "--quit"]);
    fx.git(&["reset", "-q", "--hard"]);
    fx.try_git(&["cherry-pick", "--no-commit", "topic~1^!"]);
    fx.solve("f", "staged again\n");
    assert!(!fx.state().unwrap().staged_before);

    let fx = with_staged_work();
    let options = RevertOptions {
        commit: false,
        ..reverts(&["main~1"])
    };
    expect(&undo(&fx, &options), Outcome::Stopped);
    fx.git(&["commit", "-q", "-m", "all of it"]);
    // Nothing waits any more; a new revert there is its own.
    fx.git(&["revert", "--no-commit", "HEAD"]);
    assert!(!fx.state().unwrap().staged_before);
}

/// `topic` adds `f` (a change), `g` (a change) and `h` to what `main` has.
fn three() -> Fx {
    let mut fx = Fx::new();
    fx.change("g", "base\n", "g base");
    fx.change("f", "base\n", "f base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("f", "c1\n", "c1");
    fx.change("g", "c2\n", "c2");
    fx.change("h", "c3\n", "c3");
    fx.git(&["checkout", "-q", "main"]);
    fx
}

fn contents(fx: &Fx) -> (String, String, String) {
    (fx.read("f"), fx.read("g"), fx.read("h"))
}

fn all_three() -> (String, String, String) {
    ("c1\n".into(), "c2\n".into(), "c3\n".into())
}

#[test]
fn a_refused_step_is_not_dropped() {
    for commit in [false, true] {
        let fx = three();
        fx.write("g", "unstaged\n");
        let options = CherryPickOptions {
            commit,
            ..picks(&["topic~2", "topic~1", "topic"])
        };
        let result = pick(&fx, &options);
        expect(&result, Outcome::Failed);
        let state = state_of(&result);
        assert!(state.not_applied, "{commit}");
        assert_eq!(state.subject.as_deref(), Some("c2"));
        assert_eq!(state.remaining, 1);
        // Still in the way: nothing happens to the list.
        let again = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&again, Outcome::Failed);
        assert!(state_of(&again).not_applied);
        assert_eq!(state_of(&again).subject.as_deref(), Some("c2"));
        assert_eq!(fx.read("g"), "unstaged\n");
        fx.git(&["checkout", "-q", "--", "g"]);
        let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        assert_eq!(contents(&fx), all_three(), "{commit}");
    }
}

#[test]
fn the_last_step_and_reverts_are_not_dropped_either() {
    for commit in [false, true] {
        let fx = three();
        fx.write("h", "untracked\n");
        let options = CherryPickOptions {
            commit,
            ..picks(&["topic~1", "topic"])
        };
        let result = pick(&fx, &options);
        expect(&result, Outcome::Failed);
        assert_eq!(state_of(&result).remaining, 0);
        std::fs::remove_file(fx.path("h")).unwrap();
        let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        assert_eq!(fx.read("h"), "c3\n", "{commit}");

        let fx = three();
        fx.git(&["merge", "-q", "topic"]);
        fx.write("f", "unstaged\n");
        let options = RevertOptions {
            commit,
            ..reverts(&["HEAD", "HEAD~1", "HEAD~2"])
        };
        let result = undo(&fx, &options);
        expect(&result, Outcome::Failed);
        assert!(state_of(&result).not_applied);
        assert_eq!(state_of(&result).subject.as_deref(), Some("c1"));
        fx.git(&["checkout", "-q", "--", "f"]);
        let result = fx.resume(Operation::Revert, &ContinueOptions::default());
        // A `--no-commit` revert waits for the commit.
        expect(
            &result,
            if commit {
                Outcome::Finished
            } else {
                Outcome::Stopped
            },
        );
        assert_eq!(
            (fx.read("f"), fx.read("g")),
            ("base\n".into(), "base\n".into())
        );
        assert!(!fx.exists("h"));
    }
}

#[test]
fn a_step_refused_while_continuing_is_not_dropped() {
    for commit in [false, true] {
        let mut fx = three();
        fx.change("f", "main\n", "main f");
        let options = CherryPickOptions {
            commit,
            ..picks(&["topic~2", "topic~1", "topic"])
        };
        expect(&pick(&fx, &options), Outcome::Conflicts);
        fx.solve("f", "c1\n");
        fx.write("h", "untracked\n");
        let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&result, Outcome::Failed);
        assert!(state_of(&result).not_applied, "{commit}");
        assert_eq!(state_of(&result).subject.as_deref(), Some("c3"));
        std::fs::remove_file(fx.path("h")).unwrap();
        let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        assert_eq!(contents(&fx), all_three(), "{commit}");
    }
}

#[test]
fn a_conflict_rerere_solves_stops_ready_to_continue() {
    let fx = diverged();
    fx.git(&["config", "rerere.enabled", "true"]);
    fx.git(&["config", "rerere.autoupdate", "true"]);
    // Teach rerere the resolution.
    expect(&pick(&fx, &picks(&["topic~1"])), Outcome::Conflicts);
    fx.solve("f", "solved\n");
    fx.git(&["commit", "-q", "--no-edit"]);
    fx.git(&["reset", "-q", "--hard", "HEAD^"]);
    let result = pick(&fx, &picks(&["topic~1"]));
    expect(&result, Outcome::Stopped);
    let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.read("f"), "solved\n");
}

/// A hook that runs `body`.
fn hook(fx: &Fx, name: &str, body: &str) {
    let path = fx.path(&format!(".git/hooks/{name}"));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

fn unhook(fx: &Fx, name: &str) {
    std::fs::remove_file(fx.path(&format!(".git/hooks/{name}"))).unwrap();
}

/// Commits the index as the app's commit dialog does.
fn app_commit(fx: &Fx) {
    let options = CommitOptions {
        message: prepared_message(&fx.runner).unwrap().unwrap(),
        ..CommitOptions::default()
    };
    commit(&fx.runner, &options).unwrap();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    /// `continue_operation` makes the commit.
    Continue,
    /// `git commit` as from a terminal, then continue.
    ByHand,
    /// The app's `commit()`, then continue.
    ByApp,
}

#[test]
fn a_refused_step_that_then_conflicts_runs_once() {
    for how in [How::Continue, How::ByHand, How::ByApp] {
        for commit_each in [true, false] {
            for operation in [Operation::CherryPick, Operation::Revert] {
                let case = format!("{how:?} {commit_each} {operation:?}");
                let matrix = Matrix::new(operation, commit_each, Some(0));
                matrix.block(0);
                let result = matrix.start();
                expect(&result, Outcome::Failed);
                assert!(state_of(&result).not_applied, "{case}");
                matrix.unblock(0);
                let fx = &matrix.fx;
                let result = fx.resume(operation, &ContinueOptions::default());
                expect(&result, Outcome::Conflicts);
                assert!(!state_of(&result).not_applied, "{case}");
                fx.solve(&matrix.file(0), "solved\n");
                match how {
                    How::Continue => {}
                    How::ByHand => {
                        fx.git(&["commit", "-q", "--no-edit"]);
                    }
                    How::ByApp => app_commit(fx),
                }
                if let Some(state) = fx.state() {
                    assert!(!state.not_applied, "{case}");
                }
                let result = fx.resume(operation, &ContinueOptions::default());
                assert!(
                    matches!(result.outcome, Outcome::Finished | Outcome::Stopped),
                    "{case}: {}",
                    result.result.output_log
                );
                assert_eq!(fx.read(&matrix.file(0)), "solved\n", "{case}");
                assert_eq!(fx.read(&matrix.file(1)), matrix.applied(1), "{case}");
                assert_eq!(fx.read(&matrix.file(2)), matrix.applied(2), "{case}");
            }
        }
    }
}

#[test]
fn a_step_refused_for_staged_changes_runs_after_they_are_committed() {
    for operation in [Operation::CherryPick, Operation::Revert] {
        let mut matrix = Matrix::new(operation, true, None);
        matrix.fx.write("staged", "s\n");
        matrix.fx.git(&["add", "staged"]);
        expect(&matrix.start(), Outcome::Failed);
        assert!(matrix.fx.state().unwrap().not_applied);
        matrix.fx.commit("mine");
        assert!(matrix.fx.state().unwrap().not_applied);
        let result = matrix.fx.resume(operation, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        for step in 0..3 {
            assert_eq!(matrix.fx.read(&matrix.file(step)), matrix.applied(step));
        }

        // The same, staged after the step was refused for something else.
        let mut matrix = Matrix::new(operation, true, None);
        matrix.block(0);
        expect(&matrix.start(), Outcome::Failed);
        matrix.unblock(0);
        matrix.fx.write("staged", "s\n");
        matrix.fx.git(&["add", "staged"]);
        let result = matrix.fx.resume(operation, &ContinueOptions::default());
        expect(&result, Outcome::Failed);
        assert!(state_of(&result).not_applied);
        matrix.fx.commit("mine");
        let result = matrix.fx.resume(operation, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        for step in 0..3 {
            assert_eq!(matrix.fx.read(&matrix.file(step)), matrix.applied(step));
        }
    }
}

#[test]
fn a_signing_failure_at_a_step_that_was_refused_before_does_not_run_it_twice() {
    let matrix = Matrix::new(Operation::Revert, true, None);
    let fx = &matrix.fx;
    let start = fx.head();
    matrix.block(0);
    expect(&matrix.start(), Outcome::Failed);
    matrix.unblock(0);
    fx.git(&["config", "commit.gpgsign", "true"]);
    fx.git(&["config", "gpg.program", "false"]);
    let result = fx.resume(Operation::Revert, &ContinueOptions::default());
    expect(&result, Outcome::Failed);
    assert!(!state_of(&result).not_applied);
    fx.git(&["config", "commit.gpgsign", "false"]);
    app_commit(fx);
    let result = fx.resume(Operation::Revert, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects(&format!("{start}..")).len(), 3);
}

#[test]
fn a_revert_that_was_applied_is_not_taken_for_refused() {
    // Signing fails: the revert is staged, without `REVERT_HEAD`.
    let matrix = Matrix::new(Operation::Revert, true, None);
    let fx = &matrix.fx;
    let start = fx.head();
    // git remembers for the whole sequence that it signs, so the program is mended later.
    let gpg = fx.path(".git/fake-gpg");
    let signs = fx.path(".git/signs");
    std::fs::write(
        &gpg,
        format!(
            "#!/bin/sh\ncat >/dev/null; [ -e '{}' ] || exit 1\n\
             printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nx\\n-----END PGP SIGNATURE-----\\n'\n\
             echo '[GNUPG:] SIG_CREATED ' >&2\n",
            signs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gpg, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fx.git(&["config", "commit.gpgsign", "true"]);
    fx.git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    let result = matrix.start();
    expect(&result, Outcome::Failed);
    assert!(!state_of(&result).not_applied);
    std::fs::write(signs, "").unwrap();
    fx.git(&["commit", "-q", "--no-edit"]);
    let result = fx.resume(Operation::Revert, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects(&format!("{start}..")).len(), 3);
}

/// Runs `action` and cancels it once `flag` exists.
fn cancelled(flag: &Path, action: impl FnOnce(&RemoteContext) -> bool + Send) {
    let context = context();
    let cancel = context.cancel.clone();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| action(&context));
        let start = Instant::now();
        while !flag.exists() && !running.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(20), "no hook");
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        assert!(running.join().unwrap(), "not cancelled");
    });
}

#[test]
fn a_step_cancelled_after_its_commit_is_not_run_again() {
    for operation in [Operation::CherryPick, Operation::Revert] {
        for killed in [true, false] {
            // At the first step of a new operation, and after a continued conflict.
            for conflict in [None, Some(0)] {
                let case = format!("{operation:?} killed: {killed} {conflict:?}");
                let matrix = Matrix::new(operation, true, conflict);
                let fx = &matrix.fx;
                let start = fx.head();
                if conflict.is_some() {
                    expect(&matrix.start(), Outcome::Conflicts);
                    fx.solve(&matrix.file(0), "solved\n");
                    fx.git(&["commit", "-q", "--no-edit"]);
                }
                let flag = fx.path(".git/hooked");
                let body = if killed {
                    "kill -9 $PPID".to_owned()
                } else {
                    format!(": >'{}'; sleep 20", flag.display())
                };
                hook(fx, "post-commit", &body);
                let resume = |context: &RemoteContext| {
                    if conflict.is_some() {
                        let options = ContinueOptions::default();
                        continue_operation(&fx.runner, operation, &options, context, |_| {})
                    } else {
                        matrix.run(context)
                    }
                };
                if killed {
                    resume(&context()).unwrap();
                } else {
                    cancelled(&flag, |context| {
                        matches!(resume(context), Err(GitError::Cancelled))
                    });
                }
                unhook(fx, "post-commit");
                let state = fx.state().expect("the sequence goes on");
                assert!(!state.not_applied && !state.empty, "{case}: {state:?}");
                let options = ContinueOptions {
                    allow_empty: true,
                    ..ContinueOptions::default()
                };
                let result = fx.resume(operation, &options);
                expect(&result, Outcome::Finished);
                assert_eq!(fx.subjects(&format!("{start}..")).len(), 3, "{case}");
                for step in 1..3 {
                    assert_eq!(fx.read(&matrix.file(step)), matrix.applied(step), "{case}");
                }
            }
        }
    }
}

/// Three commits, `c1` to `c3`, to be picked or reverted. Step `i` of the sequence changes
/// [`file(i)`](Self::file); it can be made to conflict there, and to be refused because of an
/// untracked file.
struct Matrix {
    fx: Fx,
    operation: Operation,
    commit: bool,
    /// The commits in the order of the sequence.
    commits: Vec<String>,
}

impl Matrix {
    fn new(operation: Operation, commit: bool, conflict: Option<usize>) -> Matrix {
        let mut fx = Fx::new();
        for k in 1..=3 {
            fx.write(&format!("f{k}"), "base\n");
            fx.write(&format!("d{k}"), "deleted\n");
        }
        fx.git(&["add", "."]);
        fx.commit("base");
        fx.git(&["checkout", "-q", "-b", "topic"]);
        let mut commits = Vec::new();
        for k in 1..=3 {
            fx.write(&format!("f{k}"), &format!("c{k}\n"));
            fx.write(&format!("n{k}"), "new\n");
            fx.git(&["rm", "-q", &format!("d{k}")]);
            fx.git(&["add", "."]);
            commits.push(fx.commit(&format!("c{k}")));
        }
        let mut matrix = Matrix {
            fx,
            operation,
            commit,
            commits,
        };
        if operation == Operation::Revert {
            matrix.commits.reverse();
        } else {
            matrix.fx.git(&["checkout", "-q", "main"]);
            matrix.fx.change("m", "m\n", "main work");
        }
        if let Some(step) = conflict {
            let file = matrix.file(step);
            matrix.fx.change(&file, "later\n", "later");
        }
        matrix
    }

    /// The number of the commit of step `i`.
    fn number(&self, step: usize) -> usize {
        match self.operation {
            Operation::Revert => 3 - step,
            _ => step + 1,
        }
    }

    fn file(&self, step: usize) -> String {
        format!("f{}", self.number(step))
    }

    /// What [`file`](Self::file) of an applied step holds.
    fn applied(&self, step: usize) -> String {
        match self.operation {
            Operation::Revert => "base\n".into(),
            _ => format!("c{}\n", self.number(step)),
        }
    }

    /// The untracked file that keeps step `i` from starting.
    fn obstacle(&self, step: usize) -> String {
        match self.operation {
            Operation::Revert => format!("d{}", self.number(step)),
            _ => format!("n{}", self.number(step)),
        }
    }

    fn block(&self, step: usize) {
        self.fx.write(&self.obstacle(step), "in the way\n");
    }

    fn unblock(&self, step: usize) {
        std::fs::remove_file(self.fx.path(&self.obstacle(step))).unwrap();
    }

    fn run(&self, context: &RemoteContext) -> gitext_git::Result<OperationResult> {
        let commits: Vec<&str> = self.commits.iter().map(String::as_str).collect();
        if self.operation == Operation::Revert {
            let options = RevertOptions {
                commit: self.commit,
                ..reverts(&commits)
            };
            revert(&self.fx.runner, &options, context, |_| {})
        } else {
            let options = CherryPickOptions {
                commit: self.commit,
                ..picks(&commits)
            };
            cherry_pick(&self.fx.runner, &options, context, |_| {})
        }
    }

    fn start(&self) -> OperationResult {
        self.run(&context()).unwrap()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Go(How),
    Skip,
    Abort,
}

/// What a sequence leaves behind. With `--no-commit` there are no messages to compare, only how
/// many commits were made by hand.
#[derive(Debug, PartialEq, Eq)]
struct Left {
    commits: Vec<String>,
    /// The index.
    tree: String,
    /// Work tree against index.
    changes: String,
    untracked: String,
}

impl Matrix {
    fn left(&self, start: &str) -> Left {
        let mut commits = self.fx.subjects(&format!("{start}.."));
        if !self.commit {
            commits.iter_mut().for_each(String::clear);
        }
        Left {
            commits,
            tree: self.fx.git(&["write-tree"]),
            changes: self.fx.git(&["diff"]),
            untracked: self.fx.git(&["ls-files", "--others"]),
        }
    }

    /// What plain git leaves after `steps`, each on its own, with the conflicting ones solved;
    /// `hand` is a step after which everything is committed.
    fn by_git(&self, steps: &[usize], hand: Option<usize>) -> Left {
        let start = self.fx.head();
        for &step in steps {
            let mut args = vec![self.operation.name()];
            if self.operation == Operation::Revert {
                args.push("--no-edit");
            }
            if !self.commit {
                args.push("--no-commit");
            }
            args.push(&self.commits[step]);
            self.fx.try_git(&args);
            if !self.fx.conflicted().is_empty() {
                self.fx.solve(&self.file(step), "solved\n");
                if self.commit {
                    self.fx.git(&["commit", "-q", "--no-edit"]);
                }
            }
            if !self.commit && hand == Some(step) {
                self.fx.git(&["commit", "-q", "--no-edit"]);
            }
        }
        self.left(&start)
    }
}

/// Every way through a sequence of three: a step that goes through, conflicts or is refused (or
/// both, one after the other), and then each thing a user can do. The history, index and work
/// tree are what plain git gives for the steps that were meant to run.
#[test]
fn every_way_through_a_sequence() {
    let go = [How::Continue, How::ByHand, How::ByApp].map(Action::Go);
    let mut failed = Vec::new();
    for operation in [Operation::CherryPick, Operation::Revert] {
        for commit in [true, false] {
            // The stop: (step, conflicts, is refused).
            let mut stops = vec![None];
            for step in [0, 1] {
                for (conflict, refused) in [(true, false), (false, true), (true, true)] {
                    stops.push(Some((step, conflict, refused)));
                }
            }
            for stop in stops {
                let actions: Vec<Action> = match stop {
                    None => vec![go[0]],
                    Some((_, true, _)) => go
                        .into_iter()
                        .chain([Action::Skip, Action::Abort])
                        .collect(),
                    // Nothing to commit by hand.
                    Some(_) => vec![go[0], Action::Skip, Action::Abort],
                };
                for action in actions {
                    let case = format!("{operation:?} commit: {commit} {stop:?} {action:?}");
                    let ran = std::panic::catch_unwind(|| {
                        way_through(operation, commit, stop, action, &case)
                    });
                    if ran.is_err() {
                        failed.push(case);
                    }
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

fn way_through(
    operation: Operation,
    commit: bool,
    stop: Option<(usize, bool, bool)>,
    action: Action,
    case: &str,
) {
    let conflict = stop.and_then(|(step, conflicts, _)| conflicts.then_some(step));
    let block = stop.and_then(|(step, _, refused)| refused.then_some(step));
    let matrix = Matrix::new(operation, commit, conflict);
    let fx = &matrix.fx;
    let (start, before) = (fx.head(), fx.snapshot());
    if let Some(step) = block {
        matrix.block(step);
    }
    let mut blocked = block;
    let mut result = matrix.start();
    for round in 0.. {
        assert!(round < 5, "{case}: no end\n{}", result.result.output_log);
        let Some(state) = &result.state else { break };
        if state.not_applied {
            assert!(blocked.is_some(), "{case}: {}", result.result.output_log);
            // Given up while it is refused; else the file is moved away first.
            if conflict.is_none() && action == Action::Skip {
                result = fx.skip(operation);
                continue;
            }
            if conflict.is_none() && action == Action::Abort {
                result = fx.abort(operation);
                continue;
            }
            matrix.unblock(blocked.take().unwrap());
        } else if state.conflicts {
            match action {
                Action::Skip => {
                    result = fx.skip(operation);
                    continue;
                }
                Action::Abort => {
                    result = fx.abort(operation);
                    continue;
                }
                Action::Go(how) => {
                    fx.solve(&matrix.file(conflict.unwrap()), "solved\n");
                    match how {
                        How::Continue => {}
                        How::ByHand => {
                            fx.git(&["commit", "-q", "--no-edit"]);
                        }
                        How::ByApp => app_commit(fx),
                    }
                    if fx.state().is_none() {
                        break;
                    }
                }
            }
        } else {
            // A `--no-commit` revert waits for the commit.
            assert!(!commit, "{case}: {state:?}\n{}", result.result.output_log);
            break;
        }
        result = fx.resume(operation, &ContinueOptions::default());
    }
    if let Some(step) = blocked {
        matrix.unblock(step);
    }

    let all = [0, 1, 2];
    let expected = match (action, stop) {
        (Action::Abort, _) => {
            assert_eq!(fx.snapshot(), before, "{case}");
            return;
        }
        (Action::Skip, Some((step, ..))) => {
            // Skipping with `--no-commit` also throws away what the earlier steps staged.
            let steps: Vec<usize> = all
                .into_iter()
                .filter(|&s| if commit { s != step } else { s > step })
                .collect();
            Matrix::new(operation, commit, conflict).by_git(&steps, None)
        }
        (action, _) => {
            let by_hand = matches!(action, Action::Go(How::ByHand | How::ByApp));
            let hand = conflict.filter(|_| by_hand);
            Matrix::new(operation, commit, conflict).by_git(&all, hand)
        }
    };
    assert_eq!(matrix.left(&start), expected, "{case}");
}
