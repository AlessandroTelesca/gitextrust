//! `continue` and `skip` go on only where HEAD is still the operation's: git itself does not look,
//! and changes whatever is checked out by then.

use std::os::unix::fs::PermissionsExt;

use gitext_git::{
    CherryPickOptions, ContinueOptions, MergeOptions, Operation, Outcome, RebaseOptions,
    RevertOptions, StagedWork, TodoCommand, TodoItem, TodoList, abort_operation, cherry_pick,
    continue_operation, merge, rebase, rebase_todo, revert, skip_operation, unfinished,
};

use super::git_cmd;
use super::ops::{Fx, context, expect, refused, runner};

fn hook(fx: &Fx, name: &str, body: &str) {
    let path = fx.path(&format!(".git/hooks/{name}"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, PermissionsExt::from_mode(0o755)).unwrap();
}

/// The `nth` run of the hook from now on kills git and all it started, as a cancel does.
fn kill_at(fx: &Fx, name: &str, nth: usize) {
    hook(
        fx,
        name,
        "f=.git/countdown; [ -e $f ] || exit 0; n=$(($(cat $f) - 1)); \
         if [ $n -le 0 ]; then rm $f; kill -TERM 0; sleep 5; else echo $n >$f; fi",
    );
    fx.write(".git/countdown", &nth.to_string());
}

/// `main` adds `m` to `base`; `other` adds `other: my work`; `topic`, checked out, adds `one`,
/// `two` and `three`.
fn branches() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.change("o", "o\n", "other: my work");
    fx.git(&["checkout", "-q", "-b", "topic", "main"]);
    for name in ["one", "two", "three"] {
        fx.change(name, &format!("{name}\n"), name);
    }
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    fx
}

fn onto_main() -> RebaseOptions {
    RebaseOptions {
        onto: "main".into(),
        interactive: true,
        ..RebaseOptions::default()
    }
}

fn start(fx: &Fx, edit: impl FnOnce(&mut TodoList)) {
    let mut list = rebase_todo(&fx.runner, &onto_main()).unwrap();
    edit(&mut list);
    rebase(&fx.runner, &onto_main(), Some(&list), &context(), |_| {}).unwrap();
    assert!(fx.state().is_some(), "not stopped");
}

fn break_after_first(list: &mut TodoList) {
    list.items.insert(1, TodoItem::new(TodoCommand::Break));
}

fn go(fx: &Fx, operation: Operation) -> gitext_git::Result<gitext_git::OperationResult> {
    let options = ContinueOptions::default();
    continue_operation(&fx.runner, operation, &options, &context(), |_| {})
}

fn skip(fx: &Fx, operation: Operation) -> gitext_git::Result<gitext_git::OperationResult> {
    skip_operation(
        &fx.runner,
        operation,
        StagedWork::Protect,
        &context(),
        |_| {},
    )
}

/// Every ref, and what is checked out and staged.
fn refs(fx: &Fx) -> String {
    format!("{}\n{:?}", fx.git(&["for-each-ref"]), fx.snapshot())
}

/// Continue and skip are refused with `why` in their text, and nothing changes.
#[track_caller]
fn both_refused(fx: &Fx, operation: Operation, why: &str) -> String {
    let before = refs(fx);
    let text = refused(go(fx, operation));
    assert!(text.contains(why), "{text}");
    let skipped = refused(skip(fx, operation));
    assert!(skipped.contains(why), "{skipped}");
    assert_eq!(refs(fx), before);
    text
}

/// What follows `before` in `text`, up to the next backquote.
#[track_caller]
fn command_in(text: &str, before: &str) -> String {
    let at = text.find(before).unwrap_or_else(|| panic!("{text}"));
    text[at + before.len()..]
        .split('`')
        .next()
        .unwrap()
        .to_owned()
}

/// `topic` was rebased onto `main`, `other` is as it was.
#[track_caller]
fn rebased(fx: &Fx, subjects: &[&str]) {
    assert!(fx.state().is_none(), "{:?}", fx.state());
    assert_eq!(fx.branch(), "topic");
    assert_eq!(fx.subjects("main..topic"), subjects);
    assert_eq!(fx.subjects("main..other"), ["other: my work"]);
}

fn go_back(fx: &Fx, text: &str) {
    let id = command_in(text, "git checkout --detach ");
    fx.git(&["checkout", "-q", "--detach", &id]);
}

#[test]
fn a_cut_step_is_not_committed_onto_a_branch_checked_out_since() {
    for squash in [false, true] {
        let fx = branches();
        // git runs the hook for the pick of `one` as well.
        kill_at(&fx, "prepare-commit-msg", 2);
        start(&fx, |l| {
            l.items[1].command = if squash {
                TodoCommand::Squash
            } else {
                TodoCommand::Reword
            };
        });
        assert!(fx.state().unwrap().interrupted);
        fx.git(&["checkout", "-q", "other"]);
        let text = both_refused(&fx, Operation::Rebase, "'other'");
        go_back(&fx, &text);
        expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
        if squash {
            rebased(&fx, &["three", "one"]);
            assert_eq!(fx.message("topic~1"), "one\n\ntwo");
        } else {
            rebased(&fx, &["three", "two", "one"]);
        }
    }
}

#[test]
fn a_rebase_stopped_on_purpose_is_not_gone_on_with_elsewhere() {
    for edit in [false, true] {
        for detached in [false, true] {
            let fx = branches();
            start(&fx, |l| {
                if edit {
                    l.items[0].command = TodoCommand::Edit;
                } else {
                    break_after_first(l);
                }
            });
            if detached {
                fx.git(&["checkout", "-q", "--detach", "other"]);
            } else {
                fx.git(&["checkout", "-q", "other"]);
            }
            let why = if detached { "elsewhere" } else { "'other'" };
            let text = both_refused(&fx, Operation::Rebase, why);
            go_back(&fx, &text);
            expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
            rebased(&fx, &["three", "two", "one"]);
        }
    }
}

/// HEAD moved by the user's commits, amends and resets is still the rebase's.
#[test]
fn commits_made_at_a_stop_are_kept() {
    for edit in [false, true] {
        let mut fx = branches();
        start(&fx, |l| {
            if edit {
                l.items[0].command = TodoCommand::Edit;
            } else {
                break_after_first(l);
            }
        });
        fx.change("mine", "mine\n", "mine");
        fx.git(&["commit", "-q", "--amend", "-m", "mine, amended"]);
        fx.change("dropped", "d\n", "dropped");
        fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
        // There and back again.
        let here = fx.head();
        fx.git(&["checkout", "-q", "other"]);
        fx.git(&["checkout", "-q", "--detach", &here]);
        expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
        rebased(&fx, &["three", "two", "mine, amended", "one"]);
    }
}

/// After the user's commit on top of a stop, a checkout back to where git left HEAD drops it.
#[test]
fn a_commit_left_behind_is_told() {
    let mut fx = branches();
    start(&fx, break_after_first);
    let stop = fx.head();
    fx.change("mine", "mine\n", "mine");
    let mine = fx.head();
    fx.git(&["checkout", "-q", "--detach", &stop]);
    let text = both_refused(&fx, Operation::Rebase, "elsewhere");
    assert!(text.contains(&mine), "{text}");
}

#[test]
fn without_a_reflog_a_branch_is_still_left_alone() {
    let fx = branches();
    fx.git(&["config", "core.logAllRefUpdates", "false"]);
    std::fs::remove_dir_all(fx.path(".git/logs")).unwrap();
    start(&fx, break_after_first);
    fx.git(&["checkout", "-q", "other"]);
    both_refused(&fx, Operation::Rebase, "'other'");
}

#[test]
fn an_abort_does_not_reset_a_branch_the_rebase_never_was_on() {
    let fx = branches();
    fx.git(&["checkout", "-q", "--detach", "topic"]);
    let detached = fx.head();
    start(&fx, break_after_first);
    fx.git(&["checkout", "-q", "other"]);
    let before = refs(&fx);
    let text = refused(abort_operation(
        &fx.runner,
        Operation::Rebase,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
    assert!(text.contains("'other'"), "{text}");
    assert_eq!(refs(&fx), before);
    fx.git(&["checkout", "-q", "--detach"]);
    expect(&fx.abort(Operation::Rebase), Outcome::Finished);
    assert_eq!(fx.head(), detached);
    assert_eq!(fx.subjects("main..other"), ["other: my work"]);
}

/// `two` is to be squashed into `one` and was cut off; then the user commits one of its files.
fn squash_with_a_commit_of_the_user(reflog: bool) -> Fx {
    let fx = branches();
    fx.git(&["checkout", "-q", "topic~1"]);
    fx.write("two_more", "two\n");
    fx.git(&["add", "two_more"]);
    fx.git(&["commit", "-q", "--amend", "--no-edit"]);
    let two = fx.head();
    fx.git(&["checkout", "-q", "topic"]);
    fx.git(&["rebase", "-q", "--onto", &two, "HEAD~1"]);
    if !reflog {
        fx.git(&["config", "core.logAllRefUpdates", "false"]);
        std::fs::remove_dir_all(fx.path(".git/logs")).unwrap();
    }
    kill_at(&fx, "prepare-commit-msg", 2);
    start(&fx, |l| l.items[1].command = TodoCommand::Squash);
    assert!(fx.state().unwrap().interrupted);
    fx.git(&["reset", "-q", "--", "two_more"]);
    fx.git(&["commit", "-q", "-m", "MY OWN COMMIT"]);
    fx.git(&["add", "two_more"]);
    fx
}

#[test]
fn a_commit_of_the_user_is_not_taken_for_the_one_to_squash_into() {
    let fx = squash_with_a_commit_of_the_user(true);
    let text = both_refused(&fx, Operation::Rebase, "MY OWN COMMIT");
    let id = command_in(&text, "git reset --soft ");
    fx.git(&["reset", "-q", "--soft", &id]);
    expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
    rebased(&fx, &["three", "one"]);
    assert_eq!(fx.message("topic~1"), "one\n\ntwo");
    assert_eq!(fx.read("two"), "two\n");
    assert_eq!(fx.read("two_more"), "two\n");
}

#[test]
fn a_commit_of_the_user_is_told_without_a_reflog() {
    let fx = squash_with_a_commit_of_the_user(false);
    both_refused(&fx, Operation::Rebase, "MY OWN COMMIT");
}

/// All of the step committed by hand: the commit is left as it is.
#[test]
fn a_squash_committed_by_hand_keeps_the_users_message() {
    let fx = branches();
    kill_at(&fx, "prepare-commit-msg", 2);
    start(&fx, |l| l.items[1].command = TodoCommand::Squash);
    fx.git(&["commit", "-q", "-m", "MY OWN COMMIT"]);
    let mine = fx.head();
    match go(&fx, Operation::Rebase) {
        Ok(_) => assert!(fx.git(&["log", "--format=%H", "topic"]).contains(&mine)),
        Err(_) => assert_eq!(fx.head(), mine),
    }
}

/// What a `fixup` melds into may be a commit of the user's own, made at a stop before it.
#[test]
fn a_cut_off_fixup_of_a_commit_made_at_a_stop_goes_on() {
    for checked_out_again in [false, true] {
        let mut fx = branches();
        start(&fx, |l| {
            break_after_first(l);
            l.items[2].command = TodoCommand::Fixup;
        });
        fx.change("mine", "mine\n", "mine");
        kill_at(&fx, "prepare-commit-msg", 1);
        assert!(go(&fx, Operation::Rebase).is_ok());
        assert!(fx.state().unwrap().interrupted);
        if checked_out_again {
            let here = fx.head();
            fx.git(&["checkout", "-q", "other"]);
            fx.git(&["checkout", "-q", "--detach", &here]);
        }
        expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
        rebased(&fx, &["three", "mine", "one"]);
        assert_eq!(fx.read("two"), "two\n");
    }
}

#[test]
fn a_message_for_a_commit_that_more_go_into_is_refused() {
    let fx = branches();
    kill_at(&fx, "prepare-commit-msg", 2);
    start(&fx, |l| {
        l.items[1].command = TodoCommand::Squash;
        l.items[2].command = TodoCommand::Squash;
    });
    let before = refs(&fx);
    let options = ContinueOptions {
        message: Some("mine".into()),
        ..ContinueOptions::default()
    };
    let text = refused(continue_operation(
        &fx.runner,
        Operation::Rebase,
        &options,
        &context(),
        |_| {},
    ));
    assert!(text.contains("would be lost"), "{text}");
    assert_eq!(refs(&fx), before);
    expect(&go(&fx, Operation::Rebase).unwrap(), Outcome::Finished);
    rebased(&fx, &["one"]);
}

/// A series of picks or reverts, stopped at a conflict that is solved and committed by hand.
fn stopped_series(revert_them: bool) -> (Fx, Operation) {
    let mut fx = branches();
    fx.git(&["checkout", "-q", "-b", "picks", "main"]);
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        ids.push(fx.change(name, &format!("{name}\n"), name));
    }
    let operation = if revert_them {
        fx.change("b", "changed\n", "change b");
        let options = RevertOptions {
            commits: ids.iter().rev().cloned().collect(),
            ..RevertOptions::default()
        };
        let result = revert(&fx.runner, &options, &context(), |_| {}).unwrap();
        expect(&result, Outcome::Conflicts);
        fx.git(&["rm", "-q", "b"]);
        Operation::Revert
    } else {
        fx.git(&["checkout", "-q", "main"]);
        fx.change("b", "theirs\n", "their b");
        let options = CherryPickOptions {
            commits: ids.clone(),
            ..CherryPickOptions::default()
        };
        let result = cherry_pick(&fx.runner, &options, &context(), |_| {}).unwrap();
        expect(&result, Outcome::Conflicts);
        fx.solve("b", "solved\n");
        Operation::CherryPick
    };
    fx.git(&["commit", "-q", "--no-edit"]);
    (fx, operation)
}

#[test]
fn a_series_is_not_gone_on_with_on_a_branch_checked_out_since() {
    for revert_them in [false, true] {
        let (fx, operation) = stopped_series(revert_them);
        let branch = fx.branch();
        fx.git(&["checkout", "-q", "-f", "other"]);
        assert!(fx.state().is_some(), "revert={revert_them}");
        let text = both_refused(&fx, operation, "'other'");
        assert!(text.contains(&format!("git checkout {branch}")), "{text}");
        fx.git(&["checkout", "-q", &branch]);
        expect(&go(&fx, operation).unwrap(), Outcome::Finished);
        assert_eq!(fx.subjects("main..other"), ["other: my work"]);
    }
}

/// In a reftable, `CHERRY_PICK_HEAD` and `MERGE_AUTOSTASH` are no files.
#[test]
fn a_reftable_keeps_its_refs_without_files() {
    let mut fx = Fx::new();
    let made = git_cmd(&fx.root)
        .args(["init", "-q", "-b", "main", "--ref-format=reftable", "r"])
        .output()
        .unwrap();
    // git before 2.45 has no reftable.
    if !made.status.success() {
        return;
    }
    fx.root = fx.path("r");
    fx.runner = runner(&fx.root);
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    let first = fx.change("g", "g\n", "first");
    let second = fx.change("h", "h\n", "second");
    fx.change("f", "other\n", "other f");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main f");

    // A pick cancelled after its commit is not made again.
    kill_at(&fx, "post-commit", 1);
    let options = CherryPickOptions {
        commits: vec![first, second],
        ..CherryPickOptions::default()
    };
    let _ = cherry_pick(&fx.runner, &options, &context(), |_| {});
    assert!(!fx.exists(".git/countdown"));
    if fx.state().is_some() {
        let options = ContinueOptions {
            allow_empty: true,
            ..ContinueOptions::default()
        };
        let result = continue_operation(
            &fx.runner,
            Operation::CherryPick,
            &options,
            &context(),
            |_| {},
        )
        .unwrap();
        expect(&result, Outcome::Finished);
    }
    assert_eq!(fx.subjects("HEAD~3..HEAD"), ["second", "first", "main f"]);

    // The autostash of a merge is told.
    fx.git(&["reset", "-q", "--hard", "HEAD~2"]);
    fx.write("untouched", "staged\n");
    fx.git(&["add", "untouched"]);
    let options = MergeOptions {
        branch: "other".into(),
        autostash: true,
        ..MergeOptions::default()
    };
    let result = merge(&fx.runner, &options, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Conflicts);
    assert!(result.state.unwrap().autostash);
    assert!(unfinished(&fx.runner).unwrap().autostash);
}
