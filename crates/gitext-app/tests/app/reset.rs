//! Resetting a branch, and the autostash left behind.

use std::path::Path;
use std::process::Command;

use egui::{Key, Role};
use egui_kittest::Harness;
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn a_hard_reset_says_what_is_lost_and_cancel_is_the_safe_choice() {
    const HARD: &str = "Hard: reset working directory and index\n(discard ALL local changes, even \
                        uncommitted changes)";
    let dir = make_topic_repo("op-reset");
    run(&dir, &["rm", "-q", "gone.txt"]);
    run(&dir, &["commit", "-q", "-m", "Remove gone"]);
    std::fs::write(dir.join("a.txt"), "uncommitted\n").unwrap();
    std::fs::write(dir.join("gone.txt"), "untracked\n").unwrap();
    let before = commit_of(&dir, "HEAD");
    let base = commit_of(&dir, "main~2");
    let unchanged =
        || commit_of(&dir, "HEAD") == before && read_file_of(&dir, "a.txt") == "uncommitted\n";
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Base", "Reset current branch to here...");
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    click(&mut h, Role::RadioButton, HARD);
    click(&mut h, Role::Button, "OK");
    let text = label_with(&mut h, "discard ALL local changes, are you sure?");
    for part in [
        "Uncommitted changes that are lost:\n  a.txt",
        "Untracked files that are overwritten:\n  gone.txt",
        "Commits that no branch or tag keeps any more:",
        " Main change",
        " Remove gone",
    ] {
        assert!(text.contains(part), "{text}");
    }
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(unchanged(), "Cancel is the default");
    click(&mut h, Role::Button, "OK");
    wait_for_label(&mut h, Role::Button, "Reset hard");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(unchanged());
    // Escape on the dialog itself does nothing either.
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::RadioButton, HARD));
    assert!(unchanged());

    pick_on_row(&mut h, "Base", "Reset current branch to here...");
    click(&mut h, Role::RadioButton, HARD);
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset hard");
    let text = close_message(&mut h);
    assert!(text.contains(&format!("It was at {before}")), "{text}");
    wait_op(&mut h, "the reset", || commit_of(&dir, "HEAD") == base);
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");

    // The default mode is Soft: from the left panel, back to `topic`, nothing is lost.
    right_click(&mut h, tree_item("refs/heads/topic"));
    click(&mut h, Role::MenuItem, "Reset current branch to here...");
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    click(&mut h, Role::Button, "OK");
    close_message(&mut h);
    wait_op(&mut h, "the soft reset", || {
        commit_of(&dir, "HEAD") == commit_of(&dir, "topic")
    });
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_branch_is_only_moved_back_after_a_question() {
    let dir = make_topic_repo("op-reset-other");
    run(&dir, &["branch", "behind", "main~1"]);
    let topic = commit_of(&dir, "topic");
    let base = commit_of(&dir, "main~1");
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Base", "Reset another branch to here...");
    replace_text(&mut h, "Reset local branch:", "nonsense");
    click(&mut h, Role::Button, "OK");
    wait_for_label(
        &mut h,
        Role::Label,
        "The entered value 'nonsense' is not the name of an existing local branch.",
    );
    replace_text(&mut h, "Reset local branch:", "topic");
    for key in [Key::Escape, Key::Enter] {
        click(&mut h, Role::Button, "OK");
        wait_for_label(&mut h, Role::Button, "Reset anyway");
        h.run();
        h.key_press(key);
        h.run();
        assert!(!has(&h, Role::Button, "Reset anyway"));
        assert_eq!(commit_of(&dir, "topic"), topic);
    }
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    let text = close_message(&mut h);
    assert!(
        text.contains(&format!("git branch --force topic {topic}")),
        "{text}"
    );
    wait_op(&mut h, "the move", || commit_of(&dir, "topic") == base);
    assert_eq!(head_branch(&dir), "main");

    // Forwards needs no question; "Checkout branch after reset" goes on to the checkout.
    pick_on_row(&mut h, "Main change", "Reset another branch to here...");
    replace_text(&mut h, "Reset local branch:", "behind");
    click(&mut h, Role::CheckBox, "Checkout branch after reset");
    click(&mut h, Role::Button, "OK");
    close_message(&mut h);
    wait_idle(&mut h, "the checkout", || head_branch(&dir) == "behind");
    assert_eq!(commit_of(&dir, "behind"), main);
    let _ = std::fs::remove_dir_all(dir);
}

const SOFT: &str = "Soft: leave working directory and index untouched";

const MIXED: &str = "Mixed: leave working directory untouched, reset index";

const KEEP: &str = "Keep: update working directory to the commit \n(abort if there are local \
                    changes), reset index";

const MERGE_MODE: &str = "Merge: update working directory to the commit and keep local changes \n\
                          (abort if there are conflicts), reset index";

/// "Reset current branch to here..." on the row `subject`, with `mode`, and OK.
fn reset_to(h: &mut Harness<'_, GitExtApp>, subject: &str, mode: &str) {
    pick_on_row(h, subject, "Reset current branch to here...");
    click(h, Role::RadioButton, mode);
    click(h, Role::Button, "OK");
}

/// Close the reset dialog that is left after its question was dismissed.
fn close_reset(h: &mut Harness<'_, GitExtApp>) {
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(h, Role::RadioButton, SOFT));
}

#[test]
fn a_reset_that_drops_staged_content_asks_and_a_plain_one_does_not() {
    let dir = make_commit_repo("op-reset-staged");
    let index = |file: &str| run(&dir, &["show", &format!(":{file}")]);
    let staged = || staged_names(&dir).join(" ");
    let mut h = open_ops(&dir);

    // Staged, the file unchanged since: a mixed reset loses nothing and asks nothing.
    std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    reset_to(&mut h, "Base", MIXED);
    wait_op(&mut h, "the reset", || staged().is_empty());
    assert!(!has(&h, Role::Button, "Reset anyway"));
    assert!(!has(&h, Role::RadioButton, MIXED), "one click");
    assert_eq!(read_file_of(&dir, "a.txt"), "staged\n");

    // Changed again after staging, and a staged file deleted again.
    run(&dir, &["add", "a.txt"]);
    std::fs::write(dir.join("a.txt"), "later\n").unwrap();
    std::fs::write(dir.join("n.txt"), "only staged\n").unwrap();
    run(&dir, &["add", "n.txt"]);
    std::fs::remove_file(dir.join("n.txt")).unwrap();
    let before = staged();
    let kept = || staged() == before && index("a.txt") == "staged";

    // Soft touches nothing.
    reset_to(&mut h, "Base", SOFT);
    wait_op(&mut h, "the soft reset", || true);
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::RadioButton, SOFT)
    });
    assert!(kept());

    for mode in [MIXED, KEEP] {
        reset_to(&mut h, "Base", mode);
        let text = label_with(&mut h, "Staged changes that are lost");
        assert!(text.contains("\n  a.txt\n  n.txt"), "{text}");
        dismiss(&mut h, "Reset anyway", Key::Enter);
        click(&mut h, Role::Button, "OK");
        dismiss(&mut h, "Reset anyway", Key::Escape);
        close_reset(&mut h);
        assert!(kept(), "{mode}");
    }

    // What changes while the question is up is asked about again.
    reset_to(&mut h, "Base", MIXED);
    wait_for_label(&mut h, Role::Button, "Reset anyway");
    std::fs::write(dir.join("gone.txt"), "staged too\n").unwrap();
    run(&dir, &["add", "gone.txt"]);
    std::fs::write(dir.join("gone.txt"), "and changed\n").unwrap();
    click(&mut h, Role::Button, "Reset anyway");
    let text = label_with(&mut h, "The repository changed meanwhile");
    assert!(text.contains("\n  gone.txt"), "{text}");
    assert_eq!(index("gone.txt"), "staged too");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the mixed reset", || staged().is_empty());
    assert_eq!(read_file_of(&dir, "a.txt"), "later\n");

    // Merge mode throws away whatever is staged, the file with it.
    run(&dir, &["add", "a.txt"]);
    reset_to(&mut h, "Base", MERGE_MODE);
    let text = label_with(&mut h, "Staged changes that are thrown away");
    assert!(text.contains("\n  a.txt"), "{text}");
    dismiss(&mut h, "Reset anyway", Key::Enter);
    assert_eq!(index("a.txt"), "later");
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the merge reset", || staged().is_empty());
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_keep_reset_does_not_overwrite_an_ignored_file_without_a_question() {
    let dir = make_commit_repo("op-reset-ignored");
    commit_file(&dir, "local.cfg", "committed\n", "Add the file");
    run(&dir, &["rm", "-q", "local.cfg"]);
    commit_file(&dir, ".gitignore", "local.cfg\n", "Ignore it");
    std::fs::write(dir.join("local.cfg"), "precious\n").unwrap();
    let head = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    for mode in [KEEP, MERGE_MODE] {
        reset_to(&mut h, "Add the file", mode);
        let text = label_with(&mut h, "Ignored files that are overwritten");
        assert!(text.contains("\n  local.cfg"), "{text}");
        dismiss(&mut h, "Reset anyway", Key::Enter);
        close_reset(&mut h);
        assert_eq!(commit_of(&dir, "HEAD"), head);
        assert_eq!(read_file_of(&dir, "local.cfg"), "precious\n");
    }
    // Mixed leaves every file alone.
    reset_to(&mut h, "Add the file", MIXED);
    close_message(&mut h);
    wait_op(&mut h, "the reset", || commit_of(&dir, "HEAD") != head);
    assert_eq!(read_file_of(&dir, "local.cfg"), "precious\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_reset_during_an_operation_asks_first() {
    const RED: &str = "A merge is in progress: resetting can end it and drop what was resolved.";
    let dir = make_clash_repo("op-reset-merge");
    run_conflicting(&dir, &["merge", "other"]);
    std::fs::write(dir.join("a.txt"), "resolved\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let mut h = open_ops(&dir);

    // git refuses a soft reset during a merge: nothing to ask.
    reset_to(&mut h, "Ours", SOFT);
    let text = close_message(&mut h);
    assert!(text.contains("in the middle of a merge"), "{text}");
    wait_for_label(&mut h, Role::Label, RED);
    close_reset(&mut h);
    assert!(git_keeps(&dir, "MERGE_HEAD"));

    reset_to(&mut h, "Ours", MIXED);
    let text = label_with(&mut h, "the merge is forgotten");
    assert!(text.contains("has one parent only"), "{text}");
    assert!(text.contains("\"Abort\""), "{text}");
    for key in [Key::Enter, Key::Escape] {
        dismiss(&mut h, "Reset anyway", key);
        assert!(git_keeps(&dir, "MERGE_HEAD"));
        assert_eq!(staged_names(&dir), ["M\ta.txt"]);
        if key == Key::Enter {
            click(&mut h, Role::Button, "OK");
        }
    }
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the reset", || !git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(read_file_of(&dir, "a.txt"), "resolved\n");
    assert!(staged_names(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Set the change of `a.txt` aside as an autostash nothing will apply.
fn leave_autostash(dir: &Path) {
    std::fs::write(dir.join("a.txt"), "set aside\n").unwrap();
    let id = run(dir, &["stash", "create"]);
    run(dir, &["update-ref", "MERGE_AUTOSTASH", &id]);
    run(dir, &["checkout", "-q", "a.txt"]);
}

#[test]
fn a_waiting_autostash_is_shown_and_saved_to_the_stash_list() {
    let dir = make_commit_repo("op-autostash");
    let linked = temp_path("op-autostash-linked");
    let _ = std::fs::remove_dir_all(&linked);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    for tree in [&dir, &linked] {
        leave_autostash(tree);
        let before = run(tree, &["stash", "list"]).lines().count();
        let pending = || run_status(tree, &["rev-parse", "-q", "--verify", "MERGE_AUTOSTASH"]);
        // As after a restart: the app knows nothing of it but what it reads.
        let mut h = open_configured(&dir.join(".git/test-conf"), tree);
        wait_for_label(&mut h, Role::Button, "Save to stash list");
        label_with(
            &mut h,
            "Committing the merge (the next commit) applies them",
        );
        assert!(pending());
        click(&mut h, Role::Button, "Save to stash list");
        let text = close_message(&mut h);
        assert!(text.contains("in the stash list now"), "{text}");
        wait_for(&mut h, "the bar to go", |h| {
            !has(h, Role::Button, "Save to stash list")
        });
        assert!(!pending());
        assert_eq!(run(tree, &["stash", "list"]).lines().count(), before + 1);
    }
    let _ = std::fs::remove_dir_all(linked);
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether git succeeds.
fn run_status(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}
