//! Undo the last commit.

use super::ops::{Fx, diverged};

use gitext_git::{Operation, Undo, UndoRefusal, check_undo_last_commit, undo_last_commit};

fn check(fx: &Fx) -> Undo {
    check_undo_last_commit(&fx.runner).unwrap()
}

fn undo(fx: &Fx, commit: &str) -> Undo {
    undo_last_commit(&fx.runner, commit.parse().unwrap()).unwrap()
}

fn refusal(fx: &Fx) -> UndoRefusal {
    let before = fx.git(&["for-each-ref"]);
    let refusal = check(fx).unwrap_err();
    // Doing it is refused the same way and changes nothing.
    let head = "1".repeat(40);
    assert_eq!(undo(fx, &head).unwrap_err(), refusal);
    assert_eq!(fx.git(&["for-each-ref"]), before);
    refusal
}

#[test]
fn a_commit_is_taken_back_and_its_changes_stay_staged() {
    let mut fx = Fx::new();
    let first = fx.change("f", "1\n", "one");
    let second = fx.change("f", "2\n", "two\n\nbody");
    fx.write("f", "3\n");
    let found = check(&fx).unwrap();
    assert_eq!(found.commit.to_string(), second);
    assert_eq!(found.parent.to_string(), first);
    assert_eq!(found.subject, "two");
    assert_eq!(found.branch.as_deref(), Some("main"));
    assert!(!found.merge);
    assert_eq!(undo(&fx, &second), Ok(found));
    assert_eq!(fx.head(), first);
    assert_eq!(fx.read("f"), "3\n");
    assert_eq!(fx.git(&["show", ":f"]), "2");
    assert_eq!(fx.rev("ORIG_HEAD"), second);
    assert_eq!(refusal(&fx), UndoRefusal::FirstCommit);
}

#[test]
fn a_head_that_moved_is_left_alone() {
    let mut fx = Fx::new();
    fx.commit("one");
    let two = fx.commit("two");
    let three = fx.commit("three");
    assert_eq!(undo(&fx, &two), Err(UndoRefusal::HeadMoved));
    assert_eq!(fx.head(), three);
}

#[test]
fn no_commit_and_the_first_commit() {
    let mut fx = Fx::new();
    assert_eq!(refusal(&fx), UndoRefusal::NoCommit);
    fx.commit("one");
    assert_eq!(refusal(&fx), UndoRefusal::FirstCommit);
    fx.commit("two");
    fx.git(&["checkout", "-q", "--orphan", "other"]);
    assert_eq!(refusal(&fx), UndoRefusal::NoCommit);
}

#[test]
fn a_shallow_clone_lacks_the_parent() {
    let mut fx = Fx::new();
    fx.commit("one");
    fx.commit("two");
    let head = fx.head();
    std::fs::write(fx.path(".git/shallow"), format!("{head}\n")).unwrap();
    assert_eq!(refusal(&fx), UndoRefusal::ParentMissing);
}

#[test]
fn a_merge_goes_back_to_the_first_parent() {
    let fx = diverged();
    let main = fx.head();
    fx.git(&["merge", "-q", "-s", "ours", "-m", "merge", "topic"]);
    let merge = fx.head();
    let found = check(&fx).unwrap();
    assert!(found.merge);
    assert_eq!(found.parent.to_string(), main);
    undo(&fx, &merge).unwrap();
    assert_eq!(fx.head(), main);
    assert!(fx.state().is_none());
}

#[test]
fn a_detached_head() {
    let mut fx = Fx::new();
    let one = fx.commit("one");
    let two = fx.commit("two");
    fx.git(&["checkout", "-q", "--detach"]);
    assert_eq!(check(&fx).unwrap().branch, None);
    undo(&fx, &two).unwrap();
    assert_eq!(fx.head(), one);
    assert_eq!(fx.rev("main"), two);
}

#[test]
fn nothing_is_undone_while_something_is_in_progress() {
    for (command, operation) in [
        ("merge", Operation::Merge),
        ("cherry-pick", Operation::CherryPick),
        ("rebase", Operation::Rebase),
        ("revert", Operation::Revert),
    ] {
        let fx = diverged();
        match command {
            // Stops for the conflict.
            "merge" | "rebase" => fx.try_git(&[command, "topic"]),
            "cherry-pick" => fx.try_git(&[command, "topic~1"]),
            _ => fx.try_git(&["revert", "--no-commit", "HEAD"]),
        }
        assert_eq!(
            refusal(&fx),
            UndoRefusal::InProgress(operation),
            "{command}"
        );
    }
    // Stopped to edit a commit, without conflicts.
    let mut fx = Fx::new();
    fx.change("f", "1\n", "one");
    fx.change("f", "2\n", "two");
    fx.git(&[
        "-c",
        "sequence.editor=sed -i s/^pick/edit/",
        "rebase",
        "-q",
        "-i",
        "HEAD~1",
    ]);
    assert_eq!(refusal(&fx), UndoRefusal::InProgress(Operation::Rebase));
}

#[test]
fn unmerged_files_without_an_operation() {
    let mut fx = Fx::new();
    fx.change("f", "1\n", "one");
    fx.change("f", "2\n", "two");
    fx.write("f", "stashed\n");
    fx.git(&["stash", "-q"]);
    fx.change("f", "3\n", "three");
    fx.try_git(&["stash", "pop"]);
    assert_eq!(refusal(&fx), UndoRefusal::Conflicts);
}
