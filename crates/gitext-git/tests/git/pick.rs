//! Cherry-pick and revert, their stops, continue, skip and abort.

use gitext_git::{
    CherryPickOptions, ContinueOptions, Operation, OperationResult, Outcome, RevertOptions, Side,
    cherry_pick, continue_operation, prepared_message, revert, side_labels, skip_operation,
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
fn conflict_skip_and_abort() {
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
    let result = gitext_git::abort_operation(&there, Operation::CherryPick, &context(), |_| {});
    expect(&result.unwrap(), Outcome::Finished);
}

#[test]
fn revert_one_and_several() {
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
fn am_is_only_detected() {
    let fx = diverged();
    let patch = fx.git(&["format-patch", "-1", "--stdout", "topic~1"]);
    let file = fx.path(".git/patch.mbox");
    std::fs::write(&file, patch + "\n").unwrap();
    fx.try_git(&["am", file.to_str().unwrap()]);
    let state = fx.state().unwrap();
    assert_eq!(state.operation, Operation::Am);
    assert_eq!(state.rebase.map(|p| (p.done, p.total)), Some((1, 1)));
    refused(continue_operation(
        &fx.runner,
        Operation::Am,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
}
