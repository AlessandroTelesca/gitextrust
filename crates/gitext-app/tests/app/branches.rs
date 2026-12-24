//! Creating, checking out, renaming and deleting branches.

use std::time::Duration;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn a_branch_is_created_at_a_commit_from_the_grid_menu_and_checked_out() {
    let (mut h, dir) = open_branch_fixture("br-create");
    right_click(&mut h, (Role::ListItem, "Add license"));
    assert_eq!(selected_subject(&h), "Add license");
    click(&mut h, Role::MenuItem, "Create new branch here...");
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    // GE proposes the name of the commit's branch or tag.
    assert_eq!(value_of(&h, "Branch name"), "v1.0");
    replace_text(&mut h, "Branch name", "from-license");
    click(&mut h, Role::Button, "Create branch");
    wait_idle(&mut h, "the new branch", || {
        head_branch(&dir) == "from-license"
    });
    assert!(!has(&h, Role::TextInput, "Branch name"), "dialog closed");
    assert_eq!(
        run(&dir, &["rev-parse", "from-license"]),
        run(&dir, &["rev-parse", "v1.0^{commit}"])
    );
    ref_label(&h, "from-license");
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/from-license");
    h.get_by_role_and_label(Role::Button, "from-license");
    assert_eq!(selected_subject(&h), "Add license");
    clean_up("br-create", dir);
}

#[test]
fn local_branches_are_checked_out_by_double_click_and_from_the_toolbar_and_grid() {
    let (mut h, dir) = open_branch_fixture("br-switch");
    // A clean work tree needs no dialog.
    double_click(&mut h, tree_item("refs/heads/feature"));
    wait_idle(&mut h, "feature", || head_branch(&dir) == "feature");
    assert!(!has(&h, Role::RadioButton, "Local branch"));
    assert_eq!(selected_subject(&h), "Feature work two");

    click(&mut h, Role::Button, "feature");
    click(&mut h, Role::MenuItem, "main");
    wait_idle(&mut h, "main", || head_branch(&dir) == "main");

    // The "Checkout branch" submenu of the commit.
    right_click(&mut h, (Role::ListItem, "Other work"));
    pick_from_submenu(&mut h, "Checkout branch...", "other");
    wait_idle(&mut h, "other", || head_branch(&dir) == "other");

    // Ctrl+. opens the dialog; Enter is its default button, although the grid had the keyboard.
    row(&h, "Other work").click();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Period);
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    h.get_by_role_and_label(Role::Button, "Checkout").click();
    h.run();
    h.get_by_label("An existing branch must be selected.");
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::ListBoxOption, "main");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "main again", || head_branch(&dir) == "main");
    clean_up("br-switch", dir);
}

#[test]
fn checking_out_a_remote_branch_creates_a_tracking_branch() {
    let (mut h, dir) = open_branch_fixture("br-remote");
    double_click(&mut h, tree_item("refs/remotes/origin/topic"));
    wait_for_label(&mut h, Role::Label, "'topic'");
    h.get_by_role_and_label(Role::RadioButton, "Create local branch with same name:");
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "topic", || head_branch(&dir) == "topic");
    assert_eq!(
        run(&dir, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
        "origin/topic"
    );
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/topic");

    // Resetting a branch with commits of its own asks first.
    std::fs::write(dir.join("local.txt"), "x\n").unwrap();
    run(&dir, &["add", "local.txt"]);
    run(&dir, &["commit", "-q", "-m", "Local only"]);
    let local = run(&dir, &["rev-parse", "topic"]);
    run(&dir, &["checkout", "-q", "main"]);
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    right_click(&mut h, tree_item("refs/remotes/origin/topic"));
    click(&mut h, Role::MenuItem, "Checkout remote branch...");
    wait_for_label(&mut h, Role::Label, "'topic'");
    h.get_by_role_and_label(Role::RadioButton, "Reset local branch with the name:");
    click(&mut h, Role::Button, "Checkout");
    wait_for_label(&mut h, Role::Label, "Reset branch");
    click(&mut h, Role::Button, "No");
    assert_eq!(run(&dir, &["rev-parse", "topic"]), local);
    assert_eq!(head_branch(&dir), "main");
    click(&mut h, Role::Button, "Checkout");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the reset", || head_branch(&dir) == "topic");
    assert_eq!(
        run(&dir, &["rev-parse", "topic"]),
        run(&dir, &["rev-parse", "origin/topic"])
    );
    clean_up("br-remote", dir);
}

#[test]
fn a_dirty_tree_is_kept_on_refusal_and_can_be_stashed_and_popped() {
    let (mut h, dir) = open_branch_fixture("br-dirty");
    let changed = LINES.replace("12", "twelve");
    std::fs::write(dir.join("lines.txt"), &changed).unwrap();
    double_click(&mut h, tree_item("refs/heads/other"));
    wait_for_label(&mut h, Role::RadioButton, "Don't change");
    click(&mut h, Role::Button, "Checkout");
    wait_until(&mut h, "git's refusal", |app| app.message_text().is_some());
    let message = h.state().message_text().unwrap().to_owned();
    assert!(message.contains("would be overwritten"), "{message}");
    assert_eq!(head_branch(&dir), "main");
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        changed
    );
    assert_eq!(run(&dir, &["stash", "list"]), "");
    // The dialog comes back when the message is closed.
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::RadioButton, "Stash");
    click(&mut h, Role::Button, "Checkout");
    wait_for_label(
        &mut h,
        Role::Label,
        "Apply stashed items to working directory again?",
    );
    assert_eq!(head_branch(&dir), "other");
    assert_ne!(run(&dir, &["stash", "list"]), "");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the stash", || {
        run(&dir, &["stash", "list"]).is_empty()
    });
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        changed.replacen('1', "one", 1)
    );
    assert!(h.state().message_text().is_none());
    clean_up("br-dirty", dir);
}

#[test]
fn deleting_asks_only_about_unmerged_branches() {
    let (mut h, dir) = open_branch_fixture("br-delete");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Delete branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "feature");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "feature to go", || {
        !branches(&dir).contains(&"feature".to_owned())
    });
    assert!(!has(&h, Role::Label, "Delete Confirmation"));
    assert!(!has(&h, Role::TreeItem, "refs/heads/feature"));

    right_click(&mut h, tree_item("refs/heads/unmerged"));
    click(&mut h, Role::MenuItem, "Delete branch...");
    click(&mut h, Role::Button, "Delete");
    wait_for_label(&mut h, Role::Label, "Delete Confirmation");
    click(&mut h, Role::Button, "No");
    assert!(branches(&dir).contains(&"unmerged".to_owned()));
    click(&mut h, Role::Button, "Delete");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "unmerged to go", || {
        !branches(&dir).contains(&"unmerged".to_owned())
    });
    assert!(!has(&h, Role::TextInput, "Select branches"));

    // The current branch is refused; this dialog lists no remote ones.
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Delete branch...");
    replace_text(&mut h, "Select branches", "main");
    click(&mut h, Role::Button, "Delete");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("currently on"));
    click(&mut h, Role::Button, "OK");
    // The drop-down of the box ticks branches in and out.
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::CheckBox, "other");
    assert_eq!(value_of(&h, "Select branches"), "main other");
    click(&mut h, Role::CheckBox, "main");
    assert_eq!(value_of(&h, "Select branches"), "other");
    click(&mut h, Role::Button, "Close");
    // A remote branch has a dialog of its own.
    right_click(&mut h, tree_item("refs/remotes/origin/topic"));
    click(&mut h, Role::MenuItem, "Delete remote branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "origin/topic");
    click(&mut h, Role::Button, "Close");
    clean_up("br-delete", dir);
}

#[test]
fn renaming_from_the_tree_keeps_the_upstream() {
    let (mut h, dir) = open_branch_fixture("br-rename");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "feature");
    replace_text(&mut h, "New name", "main");
    wait_for_label(&mut h, Role::Label, "A branch named 'main' already exists");
    assert!(button_disabled(&h, "Rename"));
    replace_text(&mut h, "New name", "renamed");
    click(&mut h, Role::Button, "Rename");
    wait_idle(&mut h, "the rename", || {
        branches(&dir).contains(&"renamed".to_owned())
    });
    assert!(!branches(&dir).contains(&"feature".to_owned()));
    assert_eq!(
        run(&dir, &["config", "branch.renamed.merge"]),
        "refs/heads/feature"
    );
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/renamed");

    // F2 on the selected tree item opens the same dialog, Delete the delete dialog.
    click(&mut h, Role::TreeItem, "refs/heads/renamed");
    h.key_press(Key::F2);
    wait_for_label(&mut h, Role::TextInput, "New name");
    click(&mut h, Role::Button, "Close");
    click(&mut h, Role::TreeItem, "refs/heads/renamed");
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "renamed");
    clean_up("br-rename", dir);
}

#[test]
fn an_invalid_name_is_explained_and_normalised_when_the_box_is_left() {
    let (mut h, dir) = open_branch_fixture("br-name");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "bad name");
    wait_for_label(&mut h, Role::Label, "“bad name” is not valid branch name.");
    assert!(button_disabled(&h, "Create branch"));
    // Leaving the box repairs the name.
    click(&mut h, Role::CheckBox, "Checkout after create");
    assert_eq!(value_of(&h, "Branch name"), "bad_name");
    wait_for(&mut h, "the check", |h| {
        !button_disabled(h, "Create branch")
    });
    assert!(!has(
        &h,
        Role::Label,
        "“bad name” is not valid branch name."
    ));
    replace_text(&mut h, "Branch name", "feature");
    wait_for_label(
        &mut h,
        Role::Label,
        "A branch named 'feature' already exists",
    );
    assert!(button_disabled(&h, "Create branch"));
    // Enter normalises and creates; "Checkout after create" was switched off above.
    replace_text(&mut h, "Branch name", "two words");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "the branch", || {
        branches(&dir).contains(&"two_words".to_owned())
    });
    assert_eq!(head_branch(&dir), "main");
    clean_up("br-name", dir);
}

#[test]
fn a_commit_is_checked_out_detached_from_the_grid_menu() {
    let (mut h, dir) = open_branch_fixture("br-detach");
    let id = run(&dir, &["rev-parse", "v1.0^{commit}"]);
    right_click(&mut h, (Role::ListItem, "Add license"));
    click(&mut h, Role::MenuItem, "Checkout this commit...");
    wait_for_label(&mut h, Role::TextInput, "Checkout this revision");
    assert_eq!(value_of(&h, "Checkout this revision"), id[..10]);
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "the detached head", || head_branch(&dir) == "HEAD");
    assert_eq!(run(&dir, &["rev-parse", "HEAD"]), id);
    h.get_by_role_and_label(Role::Button, "(no branch)");
    assert_eq!(selected_subject(&h), "Add license");
    clean_up("br-detach", dir);
}

#[test]
fn a_right_clicked_ref_label_narrows_the_menu_to_that_branch() {
    let (mut h, dir) = open_branch_fixture("br-label");
    // `feature` is nestled with `origin/feature`; only the clicked one is offered.
    right_click(&mut h, (Role::Label, "feature"));
    assert!(!has(&h, Role::MenuItem, "Checkout this commit..."));
    h.get_by_role_and_label(Role::MenuItem, "Other actions");
    pick_from_submenu(&mut h, "Rename branch...", "feature");
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "feature");
    assert!(!has(&h, Role::MenuItem, "origin/feature"));
    click(&mut h, Role::Button, "Close");

    // F2 and Delete in the grid act on the only branch of the selected commit.
    row(&h, "Unmerged work").click();
    h.run();
    h.key_press(Key::F2);
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "unmerged");
    click(&mut h, Role::Button, "Close");
    row(&h, "Unmerged work").click();
    h.run();
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "unmerged");
    clean_up("br-label", dir);
}

#[test]
fn an_orphan_branch_does_not_drop_uncommitted_changes() {
    let (mut h, dir) = open_branch_fixture("br-orphan");
    std::fs::write(dir.join("lines.txt"), "changed\n").unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "empty");
    click(&mut h, Role::CheckBox, "Create orphan");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("lines.txt"));
    assert_eq!(head_branch(&dir), "main");
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        "changed\n"
    );
    run(&dir, &["checkout", "-q", "--", "lines.txt"]);
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the orphan", |app| !app.is_branch_busy());
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::TextInput, "Branch name")
    });
    assert_eq!(run(&dir, &["symbolic-ref", "--short", "HEAD"]), "empty");
    assert!(!dir.join("lines.txt").exists());
    clean_up("br-orphan", dir);
}

#[test]
fn a_partly_refused_delete_can_be_tried_again() {
    let (mut h, dir) = open_branch_fixture("br-partial");
    let worktree = temp_path("br-partial-worktree");
    let _ = std::fs::remove_dir_all(&worktree);
    let worktree_path = worktree.to_str().unwrap();
    run(&dir, &["branch", "extra"]);
    run(&dir, &["worktree", "add", "-q", worktree_path, "feature"]);
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);

    delete_dialog(&mut h, "extra feature");
    click(&mut h, Role::Button, "Delete");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("feature"));
    assert!(!branches(&dir).contains(&"extra".to_owned()));
    click(&mut h, Role::Button, "OK");
    // What is gone is gone from the box too.
    assert_eq!(value_of(&h, "Select branches"), "feature");

    run(&dir, &["worktree", "remove", worktree_path]);
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "feature to go", || {
        !branches(&dir).contains(&"feature".to_owned())
    });
    assert!(h.state().message_text().is_none());
    assert!(!has(&h, Role::TextInput, "Select branches"));
    clean_up("br-partial", dir);
}

#[test]
fn only_spaces_separate_the_names_of_branches_to_delete() {
    let (mut h, dir) = open_branch_fixture("br-nbsp");
    let odd = "a\u{a0}b";
    for name in ["a", "b", odd] {
        run(&dir, &["branch", name]);
    }
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    right_click(&mut h, tree_item(&format!("refs/heads/{odd}")));
    click(&mut h, Role::MenuItem, "Delete branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), odd);
    // Ticking another branch in and out keeps the name whole.
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::CheckBox, "a");
    assert_eq!(value_of(&h, "Select branches"), format!("{odd} a"));
    click(&mut h, Role::CheckBox, "a");
    assert_eq!(value_of(&h, "Select branches"), odd);
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "the branch to go", || {
        !branches(&dir).contains(&odd.to_owned())
    });
    let left = branches(&dir);
    for name in ["a", "b"] {
        assert!(left.contains(&name.to_owned()), "{left:?}");
    }
    clean_up("br-nbsp", dir);
}

#[test]
fn dialogs_read_the_branches_when_they_open() {
    let (mut h, dir) = open_branch_fixture("br-fresh");
    // Made behind the window's back.
    run(&dir, &["branch", "outside"]);
    delete_dialog(&mut h, "outside");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "outside to go", || {
        !branches(&dir).contains(&"outside".to_owned())
    });
    assert!(h.state().message_text().is_none());

    // F5 and the hotkey in one frame: the window has no refs when the dialog is asked for.
    let press = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    h.input_mut().events.extend([
        press(Key::F5, Modifiers::NONE),
        press(Key::Period, Modifiers::COMMAND),
    ]);
    h.step();
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::ListBoxOption, "feature");
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "feature", || head_branch(&dir) == "feature");
    clean_up("br-fresh", dir);
}

#[test]
fn names_that_collide_as_directories_are_explained() {
    let (mut h, dir) = open_branch_fixture("br-collide");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    replace_text(&mut h, "New name", "main/x");
    wait_for_label(
        &mut h,
        Role::Label,
        "A branch named 'main' exists; cannot create 'main/x'",
    );
    assert!(button_disabled(&h, "Rename"));
    // The branch being renamed is not in its own way. Give the live check time to say so.
    replace_text(&mut h, "New name", "feature/x");
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(25));
        h.step();
    }
    assert!(!button_disabled(&h, "Rename"));
    click(&mut h, Role::Button, "Rename");
    wait_idle(&mut h, "the rename", || {
        branches(&dir).contains(&"feature/x".to_owned())
    });
    clean_up("br-collide", dir);
}

#[test]
fn a_dialog_does_not_grow_while_its_command_runs() {
    use std::os::unix::fs::PermissionsExt;
    let (mut h, dir) = open_branch_fixture("br-slow");
    // Long enough for many frames, then a failure, which keeps the dialog.
    let hook = dir.join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nsleep 0.5\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "slow");
    let caption =
        |h: &Harness<'_, GitExtApp>| h.get_by_role_and_label(Role::Button, "Close").rect().top();
    let before = caption(&h);
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the failure", |app| app.message_text().is_some());
    click(&mut h, Role::Button, "OK");
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert_eq!(caption(&h), before);
    clean_up("br-slow", dir);
}

/// Type into whatever has the keyboard.
fn type_keys(h: &mut Harness<'_, GitExtApp>, text: &str) {
    h.event(egui::Event::Text(text.to_owned()));
    h.run();
}

#[test]
fn branch_dialogs_open_with_the_keyboard_in_their_first_box() {
    let (mut h, dir) = open_branch_fixture("br-focus");
    press(&mut h, Modifiers::COMMAND, Key::Period);
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    h.run();
    type_keys(&mut h, "other");
    assert_eq!(value_of(&h, "Select branch"), "other");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "the checkout", || head_branch(&dir) == "other");

    press(&mut h, Modifiers::COMMAND, Key::B);
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    h.run();
    // The proposed name is selected too.
    type_keys(&mut h, "fresh");
    assert_eq!(value_of(&h, "Branch name"), "fresh");
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();

    // Rename: the name is selected, so typing replaces it.
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    h.run();
    type_keys(&mut h, "renamed");
    assert_eq!(value_of(&h, "New name"), "renamed");
    clean_up("br-focus", dir);
}
