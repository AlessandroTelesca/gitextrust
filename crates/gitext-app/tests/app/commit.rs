//! The Commit dialog.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// git's stdout as it is.
fn run_raw(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git must be installed");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `git diff --cached` without the `index` lines (object ids).
fn cached(dir: &Path) -> String {
    run_raw(dir, &["diff", "--cached"])
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("index "))
        .collect()
}

/// Wait for the line in the diff and for the frame in which the diff is current, then click it.
fn click_line(h: &mut Harness<'_, GitExtApp>, line: &str, modifiers: Modifiers) {
    wait_for(h, line, |h| diff_line(h, line).is_some());
    h.run();
    diff_line(h, line).unwrap().click_modifiers(modifiers);
    h.step();
    h.step();
}

fn right_click_line(h: &mut Harness<'_, GitExtApp>, line: &str, item: &str) {
    wait_for(h, line, |h| diff_line(h, line).is_some());
    h.run();
    diff_line(h, line).unwrap().click_secondary();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

#[test]
fn commit_dialog_opens_from_toolbar_menu_and_hotkey_and_lists_the_files() {
    let dir = make_commit_repo("commit-open");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nc").unwrap();
    run(&dir, &["add", "noeol.txt"]);
    let mut h = open_app(&dir);

    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &["noeol.txt"]);
    let work_tree = h.state().repo().unwrap().root();
    let title = format!("Commit to main ({})", work_tree.display());
    assert_eq!(h.state().window_titles(), std::slice::from_ref(&title));
    h.get_by_label("Grace Hopper <grace@example.com>");
    h.get_by_label("Staged 1/4");
    // The first unstaged file is selected and its patch shown.
    wait_for(&mut h, "its patch", |h| diff_line(h, "+TWO").is_some());

    // Opening again does not make a second dialog.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    h.run();
    assert_eq!(h.state().window_titles().len(), 1);
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &["noeol.txt"]);
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Commit...");
    // The title names the branch once git was read.
    wait_for(&mut h, "the dialog", |h| {
        h.state().window_titles() == std::slice::from_ref(&title)
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn double_click_enter_and_the_buttons_stage_and_unstage_whole_files() {
    let dir = make_commit_repo("commit-files");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);

    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["gone.txt", "new.txt"], &["a.txt"]);
    assert_eq!(staged_names(&dir), ["M\ta.txt"]);
    double_click_file(&mut h, STAGED, "a.txt");
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);
    assert_eq!(staged_names(&dir), [""; 0]);

    // A deleted file, staged whole.
    double_click_file(&mut h, UNSTAGED, "gone.txt");
    wait_files(&mut h, &["a.txt", "new.txt"], &["gone.txt"]);
    assert_eq!(staged_names(&dir), ["D\tgone.txt"]);

    // Ctrl-click selects both, Enter stages them; with nothing left, on to the message.
    click_file(&mut h, UNSTAGED, "a.txt");
    file(&h, UNSTAGED, "new.txt").click_modifiers(Modifiers::COMMAND);
    h.step();
    h.step();
    h.key_press(Key::Enter);
    wait_files(&mut h, &[], &["a.txt", "gone.txt", "new.txt"]);
    assert_eq!(
        staged_names(&dir),
        ["M\ta.txt", "D\tgone.txt", "A\tnew.txt"]
    );
    h.run();
    assert!(message_box(&h).accesskit_node().is_focused());

    dialog_button(&h, "Unstage all").click();
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);
    assert_eq!(staged_names(&dir), [""; 0]);
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["a.txt", "gone.txt", "new.txt"]);

    // Shift-arrow extends, U unstages.
    click_file(&mut h, STAGED, "a.txt");
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    h.step();
    h.key_press(Key::U);
    wait_files(&mut h, &["a.txt", "gone.txt"], &["new.txt"]);
    assert_eq!(staged_names(&dir), ["A\tnew.txt"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn single_lines_are_staged_and_unstaged_from_the_diff() {
    let dir = make_commit_repo("commit-lines");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    const HEADER: &str = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n";

    right_click_line(&mut h, "+four", "Stage selected line(s)");
    wait_files(&mut h, &["a.txt"], &["a.txt"]);
    let four = "@@ -1,3 +1,4 @@\n one\n two\n three\n+four\n";
    assert_eq!(cached(&dir), format!("{HEADER}{four}"));

    // The diff was read again; S stages the line clicked in it.
    wait_for(&mut h, "the new patch", |h| diff_line(h, " four").is_some());
    click_line(&mut h, "+TWO", Modifiers::NONE);
    h.key_press(Key::S);
    let both = "@@ -1,3 +1,5 @@\n one\n two\n+TWO\n three\n+four\n";
    wait_for(&mut h, "the second line in the index", |_| {
        cached(&dir) == format!("{HEADER}{both}")
    });

    // Unstage one line.
    click_file(&mut h, STAGED, "a.txt");
    click_line(&mut h, "+four", Modifiers::NONE);
    h.key_press(Key::U);
    let two = "@@ -1,3 +1,4 @@\n one\n two\n+TWO\n three\n";
    wait_for(&mut h, "the line out of the index", |_| {
        cached(&dir) == format!("{HEADER}{two}")
    });
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\nTWO\nthree\nfour\n"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lines_of_a_new_file_and_without_a_final_newline_are_staged() {
    let dir = make_commit_repo("commit-new-noeol");
    std::fs::write(dir.join("new.txt"), "1\n2\n3\n4\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nb\nc").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["new.txt", "noeol.txt"], &[]);

    click_line(&mut h, "+2", Modifiers::NONE);
    click_line(&mut h, "+3", Modifiers::SHIFT);
    h.key_press(Key::S);
    wait_files(&mut h, &["new.txt", "noeol.txt"], &["new.txt"]);
    assert_eq!(
        cached(&dir),
        "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n\
         +++ b/new.txt\n@@ -0,0 +1,2 @@\n+2\n+3\n"
    );
    run(&dir, &["reset", "-q"]);

    // The appended line brings the line break of the one before with it.
    click_file(&mut h, UNSTAGED, "noeol.txt");
    click_line(&mut h, "+c", Modifiers::NONE);
    h.key_press(Key::S);
    wait_for(&mut h, "the line in the index", |_| {
        !cached(&dir).is_empty()
    });
    assert_eq!(
        cached(&dir),
        "diff --git a/noeol.txt b/noeol.txt\n--- a/noeol.txt\n+++ b/noeol.txt\n\
         @@ -1,2 +1,3 @@\n a\n-b\n\\ No newline at end of file\n+b\n+c\n\
         \\ No newline at end of file\n"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reset_selected_lines_asks_and_then_changes_the_file() {
    let dir = make_commit_repo("commit-reset-lines");
    let text = "one\nTWO\nthree\nfour\n";
    std::fs::write(dir.join("a.txt"), text).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    let read = || std::fs::read_to_string(dir.join("a.txt")).unwrap();
    const QUESTION: &str = "Are you sure you want to reset the changes to the selected lines?";

    click_line(&mut h, "+four", Modifiers::NONE);
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(!has(&h, Role::Label, QUESTION));
    assert_eq!(read(), text);

    right_click_line(&mut h, "+four", "Reset selected line(s)");
    wait_for_label(&mut h, Role::Label, QUESTION);
    assert_eq!(read(), text);
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the line to go", |_| read() == "one\nTWO\nthree\n");
    wait_for(&mut h, "the new patch", |h| {
        diff_line(h, "+TWO").is_some() && diff_line(h, "+four").is_none()
    });
    assert_eq!(cached(&dir), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reset_file_changes_asks_and_keeps_new_files_unless_told_to_delete_them() {
    let dir = make_commit_repo("commit-reset-files");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    const DELETE: &str = "Also delete new files and/or directories";
    let ask = |h: &mut Harness<'_, GitExtApp>| {
        click_file(h, UNSTAGED, "a.txt");
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.step();
        file(h, UNSTAGED, "new.txt").click_secondary();
        h.step();
        h.step();
        click(h, Role::MenuItem, "Reset file changes...");
        wait_for_label(h, Role::CheckBox, DELETE);
    };

    ask(&mut h);
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "changed\n"
    );

    ask(&mut h);
    click(&mut h, Role::Button, "Reset");
    wait_files(&mut h, &["new.txt"], &[]);
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert!(dir.join("new.txt").exists());

    click_file(&mut h, UNSTAGED, "new.txt");
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::CheckBox, DELETE);
    click(&mut h, Role::CheckBox, DELETE);
    click(&mut h, Role::Button, "Reset");
    wait_for(&mut h, "the file to go", |_| !dir.join("new.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commit_and_amend_through_the_dialog() {
    let dir = make_commit_repo("commit-amend");
    let base = run(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["new.txt"], &["a.txt"]);

    type_message(&mut h, "Change two");
    dialog_button(&h, "Commit").click();
    // The dialog closes and the grid shows the commit, which is selected.
    wait_for(&mut h, "the new commit", |h| {
        dialog_closed(h) && has(h, Role::ListItem, "Change two")
    });
    wait_until(&mut h, "the history", loaded);
    h.run();
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Change two");
    assert_eq!(run(&dir, &["rev-parse", "HEAD^"]), base);
    assert_eq!(
        run(&dir, &["diff", "--name-status", "HEAD^", "HEAD"]),
        "M\ta.txt"
    );
    assert_eq!(run(&dir, &["status", "--porcelain"]), "?? new.txt");
    let repo = h.state().repo().unwrap();
    assert_eq!(repo.selected_revision().unwrap().subject, "Change two");

    // Amend: the empty box gets the last message, and is empty again when unticked.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["new.txt"], &[]);
    assert_eq!(message(&h), "");
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "Change two");
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "");
    click(&mut h, Role::CheckBox, "Amend commit");
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["new.txt"]);
    type_message(&mut h, "Change two, and a file");
    dialog_button(&h, "Commit").click();
    wait_for_label(&mut h, Role::Label, "Amend commit");
    click(&mut h, Role::Button, "No");
    assert_eq!(run(&dir, &["log", "-1", "--format=%s"]), "Change two");
    dialog_button(&h, "Commit").click();
    h.step();
    h.step();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", |h| {
        dialog_closed(h) && has(h, Role::ListItem, "Change two, and a file")
    });
    assert_eq!(
        run(&dir, &["log", "--format=%s"]),
        "Change two, and a file\nBase"
    );
    assert_eq!(run(&dir, &["rev-parse", "HEAD^"]), base);
    assert_eq!(
        run(&dir, &["diff", "--name-status", "HEAD^", "HEAD"]),
        "M\ta.txt\nA\tnew.txt"
    );
    assert!(!has(&h, Role::ListItem, "Change two"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failing_hook_shows_its_output_and_commits_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let dir = make_commit_repo("commit-hook");
    let base = run(&dir, &["rev-parse", "HEAD"]);
    let hook = dir.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'no tabs allowed' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);

    type_message(&mut h, "Refused");
    dialog_button(&h, "Commit").click();
    wait_for_label(&mut h, Role::Label, "no tabs allowed");
    h.get_by_label("Commit failed");
    click(&mut h, Role::Button, "OK");
    h.run();
    assert_eq!(run(&dir, &["rev-parse", "HEAD"]), base);
    assert_eq!(staged_names(&dir), ["M\ta.txt"]);
    // The dialog stays, with the message.
    assert_eq!(h.state().window_titles().len(), 1);
    assert_eq!(message(&h), "Refused");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_enter_commits_and_asks_about_what_is_missing() {
    let dir = make_commit_repo("commit-ctrl-enter");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    let commit = |h: &mut Harness<'_, GitExtApp>| {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        h.step();
        h.step();
    };

    // Nothing staged: GE asks. Then there is no message yet.
    commit(&mut h);
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(staged_names(&dir), [""; 0]);
    commit(&mut h);
    click(&mut h, Role::Button, "Stage and commit all unstaged files");
    wait_for_label(&mut h, Role::Label, "Please enter commit message");
    click(&mut h, Role::Button, "OK");
    wait_files(&mut h, &[], &["a.txt", "new.txt"]);
    assert_eq!(run(&dir, &["log", "--format=%s"]), "Base");

    type_message(&mut h, "Subject");
    h.key_press(Key::Enter);
    h.run();
    message_box(&h).type_text("Body");
    h.run();
    assert_eq!(message(&h), "Subject\nBody");
    commit(&mut h);
    wait_for(&mut h, "the commit", dialog_closed);
    // GE keeps the second line empty.
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Subject\n\nBody");
    assert_eq!(run(&dir, &["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_typed_message_is_kept_for_the_next_time() {
    let dir = make_commit_repo("commit-draft");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    type_message(&mut h, "Half done");
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));
    let file = dir.join(".git/COMMITMESSAGE");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "Half done");
    open_commit_dialog(&mut h);
    wait_for(&mut h, "the draft", |h| message(h) == "Half done");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the dialog says instead of applying lines of a patch that is out of date.
const STALE: &str = "The file changed; the diff was refreshed. Select the lines again.";

const RESET_LINES: &str = "Are you sure you want to reset the changes to the selected lines?";

#[test]
fn a_changed_symlink_is_a_whole_file_in_the_dialog() {
    use std::os::unix::fs::symlink;

    let dir = make_commit_repo("commit-symlink");
    symlink("target-a", dir.join("l")).unwrap();
    run(&dir, &["add", "l"]);
    run(&dir, &["commit", "-q", "-m", "Link"]);
    std::fs::remove_file(dir.join("l")).unwrap();
    symlink("target-b", dir.join("l")).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["l"], &[]);

    click_line(&mut h, "+target-b", Modifiers::NONE);
    h.key_press(Key::R);
    h.run();
    assert!(!has(&h, Role::Label, RESET_LINES));
    h.key_press(Key::S);
    h.run();
    diff_line(&h, "+target-b").unwrap().click_secondary();
    h.run();
    assert!(!has(&h, Role::MenuItem, "Reset selected line(s)"));
    assert!(!has(&h, Role::MenuItem, "Stage selected line(s)"));
    assert_eq!(staged_names(&dir), [""; 0]);
    assert_eq!(
        std::fs::read_link(dir.join("l")).unwrap(),
        Path::new("target-b")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lines_of_a_file_that_changed_since_its_diff_was_read_are_not_applied() {
    let dir = make_commit_repo("commit-stale");
    // Two equal blocks: a patch of one of them also fits the other.
    let block = |line: &str| format!("a\nb\nc\n{line}\nd\ne\nf\n");
    let twins = |one: &str, two: &str| format!("{}-\n{}", block(one), block(two));
    let write = |text: &str| std::fs::write(dir.join("t.txt"), text).unwrap();
    let read = || std::fs::read_to_string(dir.join("t.txt")).unwrap();
    write(&twins("v", "v"));
    run(&dir, &["add", "t.txt"]);
    run(&dir, &["commit", "-q", "-m", "Twins"]);
    write(&twins("NEW", "NEW"));
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["t.txt"], &[]);
    let select = |h: &mut Harness<'_, GitExtApp>, new: &str| {
        click_line(h, "-v", Modifiers::NONE);
        click_line(h, new, Modifiers::SHIFT);
    };
    let dismiss = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, STALE);
        click(h, Role::Button, "OK");
        h.run();
    };

    // Reset: the file changes while the question is open.
    select(&mut h, "+NEW");
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::Label, RESET_LINES);
    let external = twins("EXTERNAL", "NEW");
    write(&external);
    click(&mut h, Role::Button, "Yes");
    dismiss(&mut h);
    assert_eq!(read(), external);

    // The new patch is shown; stage from one that is out of date again.
    select(&mut h, "+EXTERNAL");
    write(&twins("AGAIN", "NEW"));
    h.key_press(Key::S);
    dismiss(&mut h);
    assert_eq!(cached(&dir), "");

    // Unstage: the index changes.
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["t.txt"]);
    click_file(&mut h, STAGED, "t.txt");
    select(&mut h, "+AGAIN");
    write(&twins("LAST", "NEW"));
    run(&dir, &["add", "t.txt"]);
    let index = cached(&dir);
    h.key_press(Key::U);
    dismiss(&mut h);
    assert_eq!(cached(&dir), index);
    wait_for(&mut h, "the new patch", |h| diff_line(h, "+LAST").is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn conflicted_files_show_the_banner_and_are_not_resolved_without_asking() {
    const BANNER: &str = "There are unresolved merge conflicts";
    const QUESTION: &str = "1 file(s) still contain conflict markers. Stage anyway (marks them \
                            resolved)?\n\na.txt";
    let dir = make_conflict_repo("commit-conflict");
    let unmerged = || run(&dir, &["ls-files", "-u"]);
    let before = unmerged();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "b.txt"], &["a.txt"]);

    // The banner opens the conflicts dialog over the commit dialog.
    click(&mut h, Role::Button, BANNER);
    wait_for_label(&mut h, Role::Label, "Unresolved merge conflicts");
    // The commit dialog under it lists the file too; this is the conflicts dialog's line.
    wait_for(&mut h, "the sides", |h| {
        h.query_by_label("ours (main): a.txt").is_some()
    });
    // Escape closes the conflicts dialog and leaves the commit dialog.
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::Label, "Unresolved merge conflicts"));
    h.get_by_role_and_label(Role::List, UNSTAGED);

    // Resetting from the staged list says what else is lost.
    click_file(&mut h, STAGED, "a.txt");
    h.key_press(Key::R);
    wait_for_label(
        &mut h,
        Role::Label,
        "Are you sure you want to reset your changes?\n\nThis will delete any uncommitted \
         work.\n\nIn a merge conflict: a.txt\nResetting discards the conflict and any work on \
         resolving it.",
    );
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(unmerged(), before);

    // Stage all, Ctrl+S and a double click all ask; `b.txt` is resolved and needs no question.
    std::fs::write(dir.join("b.txt"), "both\n").unwrap();
    let refuse = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, QUESTION);
        click(h, Role::Button, "Cancel");
        h.run();
        assert_eq!(unmerged(), before);
    };
    dialog_button(&h, "Stage all").click();
    refuse(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    refuse(&mut h);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    refuse(&mut h);

    double_click_file(&mut h, UNSTAGED, "b.txt");
    wait_files(&mut h, &["a.txt"], &["a.txt", "b.txt"]);
    assert!(!has(&h, Role::Label, QUESTION));

    assert!(!unmerged().contains("b.txt"));
    assert!(has(&h, Role::Button, BANNER));

    dialog_button(&h, "Stage all").click();
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "Stage anyway");
    wait_files(&mut h, &[], &["a.txt", "b.txt"]);
    assert_eq!(unmerged(), "");
    assert!(!has(&h, Role::Button, BANNER));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unstaging_a_conflicted_file_asks_before_the_conflict_is_dropped() {
    const QUESTION: &str = "1 file(s) are in a merge conflict; unstaging drops the conflict state \
                            (git will no longer see the conflict). Unstage anyway?\n\na.txt";
    let dir = make_conflict_repo("commit-unstage-conflict");
    std::fs::write(dir.join("c.txt"), "new\n").unwrap();
    run(&dir, &["add", "c.txt"]);
    let unmerged = || run(&dir, &["ls-files", "-u"]);
    let before = unmerged();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "b.txt"], &["a.txt", "c.txt"]);
    let refuse = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, QUESTION);
        click(h, Role::Button, "Cancel");
        h.run();
        assert_eq!(unmerged(), before);
        assert_eq!(files(h, STAGED), ["a.txt", "c.txt"]);
    };

    dialog_button(&h, "Unstage all").click();
    refuse(&mut h);
    click_file(&mut h, STAGED, "a.txt");
    h.key_press(Key::U);
    refuse(&mut h);
    double_click_file(&mut h, STAGED, "a.txt");
    refuse(&mut h);
    click_file(&mut h, STAGED, "a.txt");
    dialog_button(&h, "Unstage").click();
    refuse(&mut h);

    // A file without a conflict is unstaged as before.
    double_click_file(&mut h, STAGED, "c.txt");
    wait_files(&mut h, &["a.txt", "b.txt", "c.txt"], &["a.txt"]);
    assert!(!has(&h, Role::Label, QUESTION));

    dialog_button(&h, "Unstage all").click();
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "Unstage anyway");
    wait_files(&mut h, &["a.txt", "b.txt", "c.txt"], &[]);
    let left = unmerged();
    assert!(!left.contains("a.txt") && left.contains("b.txt"), "{left}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_answer_given_while_git_runs_does_not_commit_later() {
    use std::os::unix::fs::PermissionsExt;

    const STAGE_AND_COMMIT: &str = "Stage and commit all unstaged files";
    let dir = make_commit_repo("commit-busy-prompt");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    // `git status` asks this hook, which keeps the read running while `hold` exists.
    let hold = dir.join(".git/hold");
    let hook = dir.join(".git/fsmonitor");
    let script = format!(
        "#!/bin/sh\nn=0\nwhile [ -e '{}' ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); \
         done\nexit 1\n",
        hold.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(&dir, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    type_message(&mut h, "Not yet");

    let disabled = |h: &Harness<'_, GitExtApp>| {
        h.get_by_role_and_label(Role::Button, STAGE_AND_COMMIT)
            .accesskit_node()
            .is_disabled()
    };
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    wait_for_label(&mut h, Role::Button, STAGE_AND_COMMIT);
    assert!(!disabled(&h));
    std::fs::write(&hold, "").unwrap();
    // F5 in the dialog's window.
    h.state_mut().reload_windows();
    h.step();
    assert!(disabled(&h), "the answer would be dropped");
    click(&mut h, Role::Button, STAGE_AND_COMMIT);
    std::fs::remove_file(&hold).unwrap();
    wait_for(&mut h, "the read to end", |h| !disabled(h));
    click(&mut h, Role::Button, "Cancel");
    h.run();

    // Staging a file later only stages it.
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &[], &["a.txt"]);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    assert!(!dialog_closed(&h));
    assert_eq!(run(&dir, &["log", "--format=%s"]), "Base");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hash_lines_are_only_dropped_from_a_message_that_began_as_the_template() {
    let dir = make_commit_repo("commit-hash-lines");
    std::fs::write(dir.join(".git/template"), "# Explain why\n").unwrap();
    run(&dir, &["config", "commit.template", ".git/template"]);
    std::fs::write(dir.join(".git/COMMITMESSAGE"), "Fix\n\n#123 fix").unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let body = || run(&dir, &["log", "-1", "--format=%B"]);
    let mut h = open_app(&dir);

    // A draft of the last time.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);
    assert_eq!(message(&h), "Fix\n\n#123 fix");
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    assert_eq!(body(), "Fix\n\n#123 fix");
    wait_until(&mut h, "the history", loaded);
    h.run();

    // The message of the commit to amend, which takes the place of the template.
    open_commit_dialog_without_files(&mut h);
    wait_for(&mut h, "the template", |h| message(h) == "# Explain why\n");
    message_box(&h).click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.key_press(Key::Backspace);
    h.run();
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "Fix\n\n#123 fix");
    dialog_button(&h, "Commit").click();
    h.step();
    h.step();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", dialog_closed);
    assert_eq!(body(), "Fix\n\n#123 fix");
    wait_until(&mut h, "the history", loaded);
    h.run();

    // What is written over the template has its comments removed.
    std::fs::write(dir.join("a.txt"), "again\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);
    wait_for(&mut h, "the template", |h| message(h) == "# Explain why\n");
    type_message(&mut h, "Subject");
    h.key_press(Key::Enter);
    h.run();
    message_box(&h).type_text("# a comment");
    h.run();
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    assert_eq!(body(), "Subject");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn removed_lines_and_lines_of_a_deleted_file_are_staged_and_unstaged_by_menu() {
    let dir = make_commit_repo("commit-removed-lines");
    std::fs::write(dir.join("gone.txt"), "bye\nnow\n").unwrap();
    run(&dir, &["commit", "-q", "-a", "-m", "Two lines"]);
    std::fs::write(dir.join("a.txt"), "one\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt"], &[]);
    assert!(!has(
        &h,
        Role::Button,
        "There are unresolved merge conflicts"
    ));

    click_line(&mut h, "-two", Modifiers::NONE);
    h.key_press(Key::S);
    wait_files(&mut h, &["gone.txt"], &["a.txt"]);
    assert_eq!(run_raw(&dir, &["show", ":a.txt"]), "one\nthree\n");

    // Some lines of a deleted file: it stays, with the others.
    click_line(&mut h, "-bye", Modifiers::NONE);
    h.key_press(Key::S);
    wait_files(&mut h, &["gone.txt"], &["a.txt", "gone.txt"]);
    assert_eq!(run_raw(&dir, &["show", ":gone.txt"]), "now\n");

    click_file(&mut h, STAGED, "a.txt");
    right_click_line(&mut h, "-two", "Unstage selected line(s)");
    wait_files(&mut h, &["a.txt", "gone.txt"], &["gone.txt"]);
    assert_eq!(staged_names(&dir), ["M\tgone.txt"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Through accesskit: an embedded window may lie over the toolbar.
fn click_below(h: &mut Harness<'_, GitExtApp>, label: &str) {
    wait_for_label(h, Role::Button, label);
    h.get_by_role_and_label(Role::Button, label)
        .click_accesskit();
    h.step();
    h.step();
}

#[test]
fn the_commit_dialog_reads_again_after_a_stash_of_the_stash_window() {
    let (dir, conf) = make_stash_repo("commit-after-stash");
    let mut h = open_configured(&conf, &dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .type_text("typed by hand");
    h.run();
    click_file(&mut h, UNSTAGED, "new.txt");
    h.run();

    click_below(&mut h, "Manage stashes");
    stash_button(&mut h, "Stash all changes");
    wait_stashes(&mut h, &dir, 1);
    let tracked_gone = |h: &Harness<'_, GitExtApp>| !files(h, UNSTAGED).contains(&"a.txt".into());
    wait_for(&mut h, "the commit dialog to read again", tracked_gone);

    h.get_by_role_and_label(Role::Button, "Stash options")
        .click_accesskit();
    h.step();
    h.step();
    h.get_by_role_and_label(Role::MenuItem, "Stash pop")
        .click_accesskit();
    wait_stashes(&mut h, &dir, 0);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    let message = h.get_by_role_and_label(Role::MultilineTextInput, "Commit message");
    assert_eq!(
        message.accesskit_node().value().as_deref(),
        Some("typed by hand")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_commit_dialog_reads_again_when_it_gets_the_focus_back() {
    let dir = make_commit_repo("commit-focus");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    wait_for(&mut h, "the patch", |h| diff_line(h, "+TWO").is_some());
    click_line(&mut h, "+TWO", Modifiers::NONE);

    std::fs::write(dir.join("later.txt"), "later\n").unwrap();
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    wait_files(&mut h, &["a.txt", "later.txt"], &[]);
    h.run();
    // The same patch is still there, its selected line too.
    let line = diff_line(&h, "+TWO").unwrap();
    assert_eq!(
        line.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_small_commit_window_does_not_write_the_committer_over_the_branches() {
    let dir = make_commit_repo("commit-status");
    let name = "Augusta Ada King, Countess of Lovelace";
    run(&dir, &["config", "user.name", name]);
    run(
        &dir,
        &["config", "user.email", "augusta.ada.king@example.com"],
    );
    run(
        &dir,
        &["checkout", "-q", "-b", "feature/a-branch-with-a-long-name"],
    );
    let mut h = open_app(&dir);
    h.set_size(egui::vec2(480.0, 320.0));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    wait_for(&mut h, "the committer", |h| {
        h.query_by_label_contains("Countess").is_some()
    });
    h.run();
    let committer = h.get_by_label_contains("Countess").rect();
    // The status bar, not the browse window behind it, which names the branch too.
    let arrow = h.get_by_label("→").rect();
    let on_the_bar = |part: &str| {
        let found = h.query_all_by_label_contains(part).map(|n| n.rect());
        let mut found = found.filter(|r| (r.center().y - arrow.center().y).abs() < 4.0);
        found.next().expect(part)
    };
    let right = [
        on_the_bar("a-branch-with"),
        arrow,
        on_the_bar("(remote not"),
        on_the_bar("Staged 0/"),
    ];
    for other in right {
        assert!(committer.right() <= other.left(), "{committer:?} {other:?}");
    }
    assert!(committer.left() >= 0.0 && committer.width() >= 40.0);
    let col = on_the_bar("Col 1");
    assert!(col.right() <= 480.0, "{col:?}");
    let _ = std::fs::remove_dir_all(dir);
}
