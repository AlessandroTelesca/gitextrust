//! "Reset changes", "Clean working directory" and "Undo last commit" of the Commands menu, and
//! the pull dialog's "Stash changes" and "Solve conflicts".

use std::path::Path;

use egui::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

type App = Harness<'static, GitExtApp>;

/// Polled while the application writes: a `status` that takes the index's lock makes a
/// `git reset` fail.
fn status_of(dir: &Path) -> String {
    let args = ["--no-optional-locks", "status", "--porcelain", "--ignored"];
    run(dir, &args)
}

/// Click `button` of a question and wait until it is gone.
fn answer(h: &mut App, button: &str) {
    wait_for_label(h, Role::Button, button);
    h.run();
    click(h, Role::Button, button);
    h.run();
}

#[test]
fn reset_changes_asks_and_only_then_resets() {
    let dir = make_commit_repo("dc-reset");
    write(&dir, "a.txt", "changed\n");
    write(&dir, "new.txt", "new\n");
    let mut h = open_app(&dir);
    let before = status_of(&dir);

    command_menu(&mut h, "Reset changes...");
    answer(&mut h, "Cancel");
    assert_eq!(status_of(&dir), before);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    command_menu(&mut h, "Reset changes...");
    answer(&mut h, "Reset");
    wait_until(&mut h, "the reset", |_| {
        text_of(&dir, "a.txt") == "one\ntwo\nthree\n"
    });
    // Not ticked: the new file stays.
    assert_eq!(text_of(&dir, "new.txt"), "new\n");
    clean_up("dc-reset", dir);
}

/// An untracked file and directory, and an ignored file.
fn littered(name: &str) -> std::path::PathBuf {
    let dir = make_commit_repo(name);
    write(&dir, ".git/info/exclude", "*.log\n");
    write(&dir, "junk.txt", "junk\n");
    std::fs::create_dir(dir.join("folder")).unwrap();
    write(&dir, "folder/inside", "i\n");
    write(&dir, "keep.log", "ignored\n");
    dir
}

fn log_of(h: &Harness<'_, GitExtApp>) -> String {
    h.query_by_role_and_label(Role::MultilineTextInput, "Log")
        .and_then(|n| n.accesskit_node().value())
        .unwrap_or_default()
}

fn wait_for_log(h: &mut App, part: &str) {
    wait_for(h, part, |h| log_of(h).contains(part));
}

#[test]
fn clean_lists_asks_and_removes_the_untracked_files_only() {
    let dir = littered("dc-clean");
    let mut h = open_app(&dir);
    let before = status_of(&dir);
    command_menu(&mut h, "Clean working directory...");
    wait_for_label(&mut h, Role::Button, "Preview");
    // The choice that deletes least.
    assert!(is_checked(
        &h,
        Role::RadioButton,
        "Remove only non-ignored untracked files"
    ));
    click(&mut h, Role::Button, "Preview");
    wait_for_log(&mut h, "Would remove junk.txt");
    let log = log_of(&h);
    assert!(log.contains("Would remove folder/inside"), "{log}");
    assert!(!log.contains("keep.log"), "{log}");
    assert_eq!(status_of(&dir), before);

    // "No" deletes nothing.
    click(&mut h, Role::Button, "Cleanup");
    wait_for_label(&mut h, Role::Button, "Yes");
    answer(&mut h, "No");
    assert_eq!(status_of(&dir), before);

    click(&mut h, Role::Button, "Cleanup");
    answer(&mut h, "Yes");
    wait_for_log(&mut h, "Done.");
    assert!(!dir.join("junk.txt").exists());
    assert!(!dir.join("folder").exists());
    assert_eq!(text_of(&dir, "keep.log"), "ignored\n");
    assert_eq!(text_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    escape(&mut h);
    h.run();
    assert!(!has(&h, Role::Button, "Cleanup"));
    clean_up("dc-clean", dir);
}

fn second_commit(name: &str) -> std::path::PathBuf {
    let dir = make_commit_repo(name);
    commit_file(&dir, "second.txt", "s\n", "Second");
    dir
}

#[test]
fn undo_last_commit_asks_and_keeps_the_changes_staged() {
    let dir = second_commit("dc-undo");
    let mut h = open_app(&dir);
    command_menu(&mut h, "Undo last commit...");
    answer(&mut h, "No");
    assert_eq!(head_subject(&dir), "Second");

    command_menu(&mut h, "Undo last commit...");
    answer(&mut h, "Yes");
    wait_until(&mut h, "the undo", |_| head_subject(&dir) == "Base");
    assert_eq!(staged_names(&dir), ["A\tsecond.txt"]);
    wait_until(&mut h, "the history", loaded);

    // What is left is the first commit.
    command_menu(&mut h, "Undo last commit...");
    let refusal = "The last commit is the first one of the branch. There is no commit to go back \
                   to.";
    assert_eq!(close_message(&mut h), refusal);
    assert_eq!(head_subject(&dir), "Base");
    clean_up("dc-undo", dir);
}

#[test]
fn undo_warns_about_a_merge_and_can_stop_asking() {
    let dir = second_commit("dc-undo-merge");
    run(&dir, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    commit_file(&dir, "side.txt", "s\n", "Side");
    run(&dir, &["checkout", "-q", "main"]);
    run(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "Merge side", "side"],
    );
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("commit.txt"), "undo_without_asking=yes\n").unwrap();
    let mut h = open_configured(&conf, &dir);

    // A merge is asked about even so.
    command_menu(&mut h, "Undo last commit...");
    wait_for_label(&mut h, Role::Button, "Yes");
    assert!(label_containing(&h, "This is a merge commit.").is_some());
    answer(&mut h, "Yes");
    wait_until(&mut h, "the undo", |_| head_subject(&dir) == "Second");
    wait_until(&mut h, "the history", loaded);

    run(&dir, &["commit", "-q", "-m", "Third"]);
    command_menu(&mut h, "Undo last commit...");
    wait_until(&mut h, "the undo", |_| head_subject(&dir) == "Second");
    clean_up("dc-undo-merge", dir);
}

#[test]
fn the_pull_dialog_opens_the_stash_window() {
    let (mut h, dir) = open_branch_fixture("dc-pull-stash");
    write(&dir, "lines.txt", "changed\n");
    pull_menu(&mut h, "Open pull dialog...");
    wait_for_label(&mut h, Role::Button, "Stash changes");
    click(&mut h, Role::Button, "Stash changes");
    wait_until(&mut h, "the stash window", |app| {
        app.window_titles().iter().any(|t| t == "Stash")
    });
    // The pull dialog is still there.
    assert!(has(&h, Role::Button, "Stash changes"));
    clean_up("dc-pull-stash", dir);
}

#[test]
fn the_pull_dialog_opens_the_conflicts_dialog() {
    let (mut h, dir) = open_branch_fixture("dc-pull-solve");
    commit_file(&dir, "lines.txt", "mine\n", "Mine");
    run_conflicting(&dir, &["merge", "other"]);
    pull_menu(&mut h, "Open pull dialog...");
    wait_for_label(&mut h, Role::Button, "Solve conflicts");
    click(&mut h, Role::Button, "Solve conflicts");
    wait_for_label(&mut h, Role::Label, "Resolve merge conflicts");
    escape(&mut h);
    h.run();
    // Back in the pull dialog.
    assert!(has(&h, Role::Button, "Solve conflicts"));
    clean_up("dc-pull-solve", dir);
}
