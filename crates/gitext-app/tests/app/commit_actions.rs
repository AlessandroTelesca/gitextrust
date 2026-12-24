//! What the Commit dialog does beyond staging and committing: "Commit & push", the reset
//! buttons, "Create branch" and the menus of the message strip.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

type App = Harness<'static, GitExtApp>;

/// The branch fixture with `lines.txt` changed, its dialog open.
fn open_with_change(name: &str) -> (App, PathBuf, PathBuf) {
    let (mut h, dir) = open_branch_fixture(name);
    write(&dir, "lines.txt", "changed\n");
    press(&mut h, Modifiers::NONE, Key::F5);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["lines.txt"], &[]);
    let origin = temp_path(&format!("{name}-origin"));
    (h, dir, origin)
}

/// A repository with one commit and `a.txt` changed, its dialog open.
fn open_changed(name: &str, prefs: &str) -> (App, PathBuf, PathBuf) {
    let dir = make_commit_repo(name);
    write(&dir, "a.txt", "one\nTWO\nthree\n");
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("commit.txt"), prefs).unwrap();
    let mut h = open_configured(&conf, &dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    (h, dir, conf)
}

fn stage_all(h: &mut App, names: &[&str]) {
    press(h, Modifiers::COMMAND, Key::S);
    wait_files(h, &[], names);
}

/// The button of the dialog, once git is done.
fn press_button(h: &mut App, label: &str) {
    wait_for(h, label, |h| {
        in_window(h, Role::Button, label).is_some_and(|b| !b.accesskit_node().is_disabled())
    });
    h.run();
    in_window(h, Role::Button, label).unwrap().click();
    h.step();
    h.step();
}

fn wait_gone(h: &mut App) {
    wait_for(h, "the dialog to close", dialog_closed);
}

fn last_message(dir: &Path) -> String {
    run(dir, &["log", "-1", "--format=%B"])
}

#[test]
fn commit_and_push_commits_pushes_and_closes() {
    let (mut h, dir, origin) = open_with_change("ca-push");
    stage_all(&mut h, &["lines.txt"]);
    type_message(&mut h, "Pushed at once");
    press_button(&mut h, "Commit & push");
    wait_gone(&mut h);
    wait_remote(&mut h, "the push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert_eq!(head_subject(&dir), "Pushed at once");
    clean_up("ca-push", dir);
}

#[test]
fn a_failed_commit_does_not_push() {
    let (mut h, dir, origin) = open_with_change("ca-push-hook");
    let before = rev(&origin, "refs/heads/main");
    hook(&dir, ".git/hooks/pre-commit", "echo not today >&2; exit 1");
    stage_all(&mut h, &["lines.txt"]);
    type_message(&mut h, "Refused");
    press_button(&mut h, "Commit & push");
    wait_for_label(&mut h, Role::Label, "not today");
    click(&mut h, Role::Button, "OK");
    h.run();
    assert_eq!(rev(&origin, "refs/heads/main"), before);
    assert_eq!(head_subject(&dir), "Add lines");
    assert_eq!(message(&h), "Refused");
    clean_up("ca-push-hook", dir);
}

#[test]
fn a_failed_push_keeps_the_commit_and_says_so() {
    let (mut h, dir, origin) = open_with_change("ca-push-fail");
    let before = rev(&origin, "refs/heads/main");
    hook(&origin, "hooks/pre-receive", "exit 1");
    stage_all(&mut h, &["lines.txt"]);
    type_message(&mut h, "Stays here");
    press_button(&mut h, "Commit & push");
    // The process window stays with the failure, then the push dialog, then the note.
    wait_until(&mut h, "the push to fail", |app| {
        !app.is_remote_busy() && app.process_log().is_none() && head_subject(&dir) == "Stays here"
    });
    let note = "The commit was made, but it was not pushed.";
    for _ in 0..3 {
        if has(&h, Role::Label, note) {
            break;
        }
        escape(&mut h);
    }
    wait_for_label(&mut h, Role::Label, note);
    click(&mut h, Role::Button, "OK");
    h.run();
    assert!(!dialog_closed(&h));
    assert_eq!(rev(&origin, "refs/heads/main"), before);
    assert_eq!(head_subject(&dir), "Stays here");
    clean_up("ca-push-fail", dir);
}

#[test]
fn a_rejected_push_of_an_amended_commit_offers_force_with_lease() {
    let (mut h, dir, origin) = open_with_change("ca-amend");
    stage_all(&mut h, &["lines.txt"]);
    check(&mut h, "Amend commit");
    press_button(&mut h, "Commit & push");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::Label, "Push was rejected from \"origin\"");
    click(&mut h, Role::Button, "Force push with lease");
    wait_gone(&mut h);
    wait_remote(&mut h, "the forced push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert_eq!(head_subject(&dir), "Add lines");
    clean_up("ca-amend", dir);
}

#[test]
fn with_the_setting_an_amended_commit_is_force_pushed() {
    let (mut h, dir, origin) = open_with_change("ca-force");
    h.key_press(Key::Escape);
    h.run();
    let conf = dir.join(".git/test-conf");
    std::fs::write(conf.join("commit.txt"), "force_push_when_amend=yes\n").unwrap();
    open_commit_dialog(&mut h);
    stage_all(&mut h, &["lines.txt"]);
    check(&mut h, "Amend commit");
    press_button(&mut h, "Commit & force push");
    click(&mut h, Role::Button, "Yes");
    wait_gone(&mut h);
    wait_remote(&mut h, "the forced push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    clean_up("ca-force", dir);
}

/// Someone else's commit arrives with a fetch in the background: while the commit window is open,
/// or between the amend and the push.
#[test]
fn a_fetch_in_the_background_does_not_cost_the_remote_its_commits() {
    for late in [false, true] {
        let name = format!("ca-lease-{late}");
        let (mut h, dir, origin) = open_with_change(&name);
        h.key_press(Key::Escape);
        h.run();
        let conf = dir.join(".git/test-conf");
        std::fs::write(conf.join("commit.txt"), "force_push_when_amend=yes\n").unwrap();
        open_commit_dialog(&mut h);
        stage_all(&mut h, &["lines.txt"]);
        check(&mut h, "Amend commit");

        let theirs = run(
            &origin,
            &["commit-tree", "main^{tree}", "-p", "main", "-m", "Theirs"],
        );
        let theirs = theirs.trim();
        run(&origin, &["update-ref", "refs/heads/main", theirs]);
        if late {
            let hook = dir.join(".git/hooks/post-commit");
            std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
            std::fs::write(&hook, "#!/bin/sh\ngit fetch -q origin\n").unwrap();
            let run_it = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&hook, run_it).unwrap();
        } else {
            run(&dir, &["fetch", "-q", "origin"]);
        }
        press_button(&mut h, "Commit & force push");
        click(&mut h, Role::Button, "Yes");
        wait_for_label(&mut h, Role::Label, "Push was rejected from \"origin\"");
        assert_eq!(rev(&dir, "refs/remotes/origin/main"), theirs);
        assert_eq!(rev(&origin, "refs/heads/main"), theirs, "{late}");
        clean_up(&name, dir);
    }
}

#[test]
fn with_nothing_to_commit_the_button_only_pushes() {
    let (mut h, dir) = open_branch_fixture("ca-push-only");
    let origin = temp_path("ca-push-only-origin");
    commit_file(&dir, "more.txt", "m\n", "Not pushed yet");
    press(&mut h, Modifiers::NONE, Key::F5);
    open_commit_dialog_without_files(&mut h);
    press_button(&mut h, "Push");
    wait_remote(&mut h, "the push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert!(!dialog_closed(&h));
    clean_up("ca-push-only", dir);
}

/// Open the menu of the strip's `button`, which in a window of GE's size may be behind `»`.
fn strip(h: &mut App, button: &str) {
    wait_in_window(h, Role::Button, "Commit message");
    h.run();
    if in_window(h, Role::Button, button).is_some() {
        click_in_window(h, Role::Button, button);
    } else {
        click_in_window(h, Role::Button, "»");
        wait_for_label(h, Role::MenuItem, button);
        let item = h.get_by_role_and_label(Role::MenuItem, button);
        match button {
            "Create branch" => item.click(),
            _ => item.hover(),
        }
        h.step();
        h.step();
    }
    h.run();
}

#[test]
fn an_earlier_message_never_replaces_a_typed_one_unasked() {
    let (mut h, dir, _) = open_changed("ca-messages", "");
    strip(&mut h, "Commit message");
    click(&mut h, Role::MenuItem, "Base");
    h.run();
    assert_eq!(message(&h), "Base");

    type_message(&mut h, "my own words");
    strip(&mut h, "Commit message");
    click(&mut h, Role::MenuItem, "Base");
    wait_for_label(&mut h, Role::Label, "Replace the message you typed?");
    click(&mut h, Role::Button, "No");
    h.run();
    assert_eq!(message(&h), "my own words");
    strip(&mut h, "Commit message");
    click(&mut h, Role::MenuItem, "Base");
    click(&mut h, Role::Button, "Yes");
    h.run();
    assert_eq!(message(&h), "Base");
    clean_up("ca-messages", dir);
}

#[test]
fn options_reach_git_and_what_ge_remembers_is_saved() {
    let (mut h, dir, conf) = open_changed("ca-options", "");
    hook(&dir, ".git/hooks/pre-commit", "exit 1");
    strip(&mut h, "Options");
    for name in [
        "Close dialog after each commit",
        "Close dialog when all changes are committed",
        "Sign-off commit",
        "No verify",
    ] {
        check(&mut h, name);
    }
    replace_text(&mut h, "Author", "Ada Lovelace <ada@example.com>");
    escape(&mut h);
    h.run();
    stage_all(&mut h, &["a.txt"]);
    type_message(&mut h, "With options");
    press_button(&mut h, "Commit");
    wait_for(&mut h, "an empty editor", |h| {
        message(h).is_empty() && files(h, STAGED).is_empty()
    });
    assert!(!dialog_closed(&h));
    assert_eq!(
        last_message(&dir),
        "With options\n\nSigned-off-by: Grace Hopper <grace@example.com>"
    );
    let author = run(&dir, &["log", "-1", "--format=%an"]);
    assert_eq!(author, "Ada Lovelace");

    let saved = read(conf.join("commit.txt"));
    for line in [
        "close_after_commit=no",
        "close_after_last_commit=no",
        "last_message=With options",
    ] {
        assert!(saved.contains(line), "{saved}");
    }
    assert!(
        !saved.contains("sign") && !saved.contains("verify"),
        "{saved}"
    );
    // "No verify" is off again.
    strip(&mut h, "Options");
    assert!(!is_checked(&h, Role::CheckBox, "No verify"));
    assert!(is_checked(&h, Role::CheckBox, "Sign-off commit"));
    clean_up("ca-options", dir);
}

#[test]
fn a_template_is_made_in_the_settings_and_takes_the_branch_name() {
    let (mut h, dir, conf) = open_changed("ca-templates", "");
    run(&dir, &["checkout", "-q", "-b", "fix/ABC-7"]);
    click_in_window(&mut h, Role::Button, "Refresh (F5)");
    let title = format!("Commit to fix/ABC-7 ({})", dir.display());
    wait_until(&mut h, "the dialog to read again", |app| {
        app.window_titles().contains(&title)
    });
    strip(&mut h, "Commit templates");
    click(&mut h, Role::MenuItem, "Commit message settings");
    replace_text(&mut h, "Name:", "ticket");
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit template:")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit template:")
        .type_text(r"{{([A-Z]+-\d+)}}: ");
    h.run();
    check(&mut h, "Enable regex");
    click(&mut h, Role::Button, "OK");
    h.run();
    let saved = read(conf.join("commit.txt"));
    assert!(saved.contains("ticket"), "{saved}");
    assert!(saved.contains(r"{{([A-Z]+-\\d+)}}: "), "{saved}");

    strip(&mut h, "Commit templates");
    click(&mut h, Role::MenuItem, "ticket");
    h.run();
    assert_eq!(message(&h), "ABC-7: ");

    strip(&mut h, "Commit templates");
    pick_from_submenu(&mut h, "Conventional commit", "fix");
    h.run();
    assert_eq!(message(&h), "fix: ABC-7: ");
    strip(&mut h, "Commit templates");
    pick_from_submenu(&mut h, "Conventional commit", "[skip ci]");
    h.run();
    assert_eq!(message(&h), "fix: ABC-7: \n\n[skip ci]");
    clean_up("ca-templates", dir);
}

#[test]
fn a_message_that_fails_the_validation_is_asked_about() {
    let (mut h, dir, _) = open_changed("ca-validation", "max_first_line=5\n");
    stage_all(&mut h, &["a.txt"]);
    type_message(&mut h, "much too long");
    press_button(&mut h, "Commit");
    wait_for_label(&mut h, Role::Button, "No");
    click(&mut h, Role::Button, "No");
    h.run();
    assert_eq!(head_subject(&dir), "Base");
    press_button(&mut h, "Commit");
    click(&mut h, Role::Button, "Yes");
    wait_gone(&mut h);
    assert_eq!(head_subject(&dir), "much too long");
    clean_up("ca-validation", dir);
}

#[test]
fn a_branch_is_created_without_losing_the_message() {
    let (mut h, dir, _) = open_changed("ca-branch", "");
    type_message(&mut h, "keep me");
    strip(&mut h, "Create branch");
    replace_text(&mut h, "Branch name", "from-commit");
    // The summary is of the commit in the box, though this window has no history.
    let head = run(&dir, &["rev-parse", "HEAD"]);
    let head = format!("Commit hash:  {}", head.trim());
    wait_for_label(&mut h, Role::Label, &head);
    assert!(!has(&h, Role::Label, "No revision"));
    // Cancelled first: no branch.
    escape(&mut h);
    h.run();
    assert_eq!(branches(&dir), ["main"]);
    strip(&mut h, "Create branch");
    replace_text(&mut h, "Branch name", "from-commit");
    h.key_press(Key::Enter);
    wait_until(&mut h, "the branch", |_| head_branch(&dir) == "from-commit");
    let title = format!("Commit to from-commit ({})", dir.display());
    wait_until(&mut h, "the dialog to read again", |app| {
        app.window_titles().contains(&title)
    });
    assert_eq!(message(&h), "keep me");
    clean_up("ca-branch", dir);
}

/// Changed, staged and new files.
fn open_dirty(name: &str) -> (App, PathBuf) {
    let dir = make_commit_repo(name);
    write(&dir, "gone.txt", "staged\n");
    run(&dir, &["add", "gone.txt"]);
    write(&dir, "a.txt", "changed\n");
    write(&dir, "new.txt", "new\n");
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &["gone.txt"]);
    (h, dir)
}

/// Polled while the application writes: a `status` that takes the index's lock makes a
/// `git reset` fail.
fn status_of(dir: &Path) -> String {
    run(dir, &["--no-optional-locks", "status", "--porcelain"])
}

#[test]
fn reset_unstaged_changes_keeps_what_is_staged() {
    let (mut h, dir) = open_dirty("ca-reset-unstaged");
    type_message(&mut h, "draft");
    let before = status_of(&dir);
    press_button(&mut h, "Reset unstaged changes");
    wait_for_label(&mut h, Role::Button, "Cancel");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(status_of(&dir), before);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    press_button(&mut h, "Reset unstaged changes");
    click(&mut h, Role::Button, "Reset");
    wait_files(&mut h, &["new.txt"], &["gone.txt"]);
    assert_eq!(text_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    assert_eq!(text_of(&dir, "gone.txt"), "staged\n");
    assert_eq!(text_of(&dir, "new.txt"), "new\n");
    assert_eq!(message(&h), "draft");
    clean_up("ca-reset-unstaged", dir);
}

#[test]
fn a_file_written_while_the_question_is_open_is_asked_about_again() {
    let (mut h, dir) = open_dirty("ca-reset-stale");
    press_button(&mut h, "Reset all changes");
    wait_for_label(&mut h, Role::Button, "Reset");
    write(&dir, "a.txt", "written meanwhile\n");
    click(&mut h, Role::Button, "Reset");
    let note = "The files changed while this was open, and nothing was reset. This is what \
                would be lost now.";
    wait_for_label(&mut h, Role::Label, note);
    assert_eq!(text_of(&dir, "a.txt"), "written meanwhile\n");
    assert_eq!(text_of(&dir, "gone.txt"), "staged\n");

    check(&mut h, "Also delete new files and/or directories");
    click(&mut h, Role::Button, "Reset");
    wait_until(&mut h, "the reset", |_| status_of(&dir).is_empty());
    assert!(!dir.join("new.txt").exists());
    clean_up("ca-reset-stale", dir);
}

#[test]
fn an_amend_can_reset_the_author() {
    let (mut h, dir, _) = open_with_change("ca-reset-author");
    let author = || run(&dir, &["log", "-1", "--format=%an %ad", "--date=short"]);
    assert_eq!(author(), "Ada Lovelace 2020-05-01");
    assert!(in_window(&h, Role::CheckBox, "Reset author").is_none());
    stage_all(&mut h, &["lines.txt"]);
    check(&mut h, "Amend commit");
    check(&mut h, "Reset author");
    press_button(&mut h, "Commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the commit", |_| {
        author().starts_with("Grace Hopper")
    });
    assert!(!author().ends_with("2020-05-01"), "the date of now");
    clean_up("ca-reset-author", dir);
}

#[test]
fn reset_soft_takes_the_last_commit_back_after_asking() {
    let (mut h, dir, origin) = open_with_change("ca-reset-soft");
    h.key_press(Key::Escape);
    h.run();
    let conf = dir.join(".git/test-conf");
    std::fs::write(conf.join("commit.txt"), "force_push_when_amend=yes\n").unwrap();
    open_commit_dialog(&mut h);
    assert!(in_window(&h, Role::Button, "Reset soft").is_none());
    check(&mut h, "Amend commit");
    press_button(&mut h, "Reset soft");
    click(&mut h, Role::Button, "No");
    h.run();
    assert_eq!(head_subject(&dir), "Add lines");

    press_button(&mut h, "Reset soft");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the reset", |_| {
        head_subject(&dir) == "After the merge"
    });
    // The index and the files are as they were.
    wait_files(&mut h, &["lines.txt"], &["lines.txt"]);
    assert_eq!(text_of(&dir, "lines.txt"), "changed\n");
    let amend = in_window(&h, Role::CheckBox, "Amend commit").unwrap();
    assert!(amend.accesskit_node().is_disabled());
    assert!(in_window(&h, Role::Button, "Reset soft").is_none());
    // The message was kept, and the branch is as far from its remote as after an amend.
    press_button(&mut h, "Commit & force push");
    wait_gone(&mut h);
    wait_remote(&mut h, "the forced push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert_eq!(head_subject(&dir), "Add lines");
    clean_up("ca-reset-soft", dir);
}

#[test]
fn f5_reads_the_commit_window_on_top_again() {
    let (mut h, dir, _) = open_with_change("ca-f5");
    write(&dir, "new.txt", "new\n");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_files(&mut h, &["lines.txt", "new.txt"], &[]);
    clean_up("ca-f5", dir);
}

#[test]
fn amend_leaves_every_button_of_the_column_in_the_window() {
    let (mut h, dir, _) = open_with_change("ca-amend-fits");
    h.set_size(egui::vec2(1000.0, 720.0));
    check(&mut h, "Amend commit");
    h.run();
    let window = h.get_by_role(Role::Window).rect();
    assert!(
        window.height() < 690.0,
        "not the default height: {window:?}"
    );
    let button = in_window(&h, Role::Button, "Reset unstaged changes").unwrap();
    // Above the status bar.
    assert!(
        button.rect().bottom() <= window.bottom() - 22.0,
        "{:?} {window:?}",
        button.rect()
    );
    clean_up("ca-amend-fits", dir);
}
