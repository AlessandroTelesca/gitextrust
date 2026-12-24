//! Stashes.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// Wait for a message box, check that it says `part` and close it.
fn expect_message(h: &mut Harness<'_, GitExtApp>, part: &str) {
    wait_until(h, part, |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(text.contains(part), "{text}");
    click(h, Role::Button, "OK");
    settle(h);
}

#[test]
fn the_toolbar_and_the_hotkeys_stash_pop_and_apply() {
    let (dir, conf) = make_stash_repo("st-toolbar");
    let mut h = open_configured(&conf, &dir);
    stash_menu(&mut h, "Stash");
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert!(
        dir.join("new.txt").exists(),
        "untracked files stay unless asked for"
    );

    stash_menu(&mut h, "Stash apply latest");
    wait_for(&mut h, "the stash applied", |_| {
        text_of(&dir, "a.txt") == "changed\n"
    });
    wait_stashes(&mut h, &dir, 1);

    run(&dir, &["checkout", "-q", "--", "a.txt"]);
    stash_menu(&mut h, "Stash pop");
    wait_stashes(&mut h, &dir, 0);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    let alt = Modifiers::COMMAND | Modifiers::ALT;
    h.key_press_modifiers(alt, Key::ArrowUp);
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    h.key_press_modifiers(alt, Key::ArrowDown);
    wait_stashes(&mut h, &dir, 0);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // Only the index: what is not staged stays.
    run(&dir, &["add", "a.txt"]);
    write(&dir, "gone.txt", "kept\n");
    h.key_press_modifiers(alt | Modifiers::SHIFT, Key::ArrowUp);
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert_eq!(text_of(&dir, "gone.txt"), "kept\n");
    // None of these keys pushed or pulled.
    settle(&mut h);
    assert!(h.state().process_log().is_none() && h.state().message_text().is_none());

    stash_menu(&mut h, "Stash pop");
    wait_stashes(&mut h, &dir, 0);
    stash_menu(&mut h, "Stash pop");
    expect_message(&mut h, "There are no stashes.");
    run(&dir, &["checkout", "-q", "HEAD", "--", "."]);
    std::fs::remove_file(dir.join("new.txt")).unwrap();
    stash_menu(&mut h, "Stash");
    expect_message(&mut h, "No local changes");
    assert!(stashes(&dir).is_empty());

    // Escape leaves the menu without doing anything.
    write(&dir, "a.txt", "changed\n");
    click(&mut h, Role::Button, "Stash options");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(!has(&h, Role::MenuItem, "Stash pop"));
    assert!(stashes(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_stash_window_stashes_shows_applies_and_drops() {
    let (dir, conf) = make_stash_repo("st-window");
    let mut h = open_configured(&conf, &dir);
    command_menu(&mut h, "Manage stashes...");
    wait_for_label(&mut h, Role::Button, "Stash all changes");
    assert_eq!(h.state().window_titles(), ["Stash"]);
    stash_file(&mut h, "new.txt");
    wait_for(&mut h, "the new file's patch", |h| {
        diff_line(h, "+new").is_some()
    });
    click(&mut h, Role::CheckBox, "Include untracked files");
    stash_button(&mut h, "Stash all changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    let saved = std::fs::read_to_string(conf.join("stash.txt")).unwrap();
    assert!(saved.contains("include_untracked=yes"), "{saved}");

    // The stash, its tracked and its untracked file.
    wait_for_label(&mut h, Role::ComboBox, "Show:");
    let item = format!("@{{0}}: {}", stashes(&dir)[0]);
    click(&mut h, Role::ComboBox, "Show:");
    h.get_by_label(&item).click();
    settle(&mut h);
    stash_file(&mut h, "a.txt");
    wait_for(&mut h, "the tracked file's patch", |h| {
        diff_line(h, "+changed").is_some()
    });
    stash_file(&mut h, "new.txt");
    wait_for(&mut h, "the untracked file's patch", |h| {
        diff_line(h, "+new").is_some()
    });

    stash_button(&mut h, "Apply Selected Stash");
    wait_for(&mut h, "the stash applied", |_| {
        dir.join("new.txt").exists()
    });
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // Back on the working directory: show the stash again and drop it.
    wait_for(&mut h, "the working directory", |h| {
        has(h, Role::Button, "Drop Selected Stash") && button_disabled(h, "Drop Selected Stash")
    });
    click(&mut h, Role::ComboBox, "Show:");
    h.get_by_label(&item).click();
    settle(&mut h);
    stash_button(&mut h, "Drop Selected Stash");
    wait_for_label(&mut h, Role::Button, "No");
    click(&mut h, Role::Button, "No");
    settle(&mut h);
    assert_eq!(stashes(&dir).len(), 1, "No keeps the stash");
    stash_button(&mut h, "Drop Selected Stash");
    wait_for_label(&mut h, Role::Button, "No");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert_eq!(stashes(&dir).len(), 1, "Escape keeps the stash");
    assert_eq!(h.state().window_titles(), ["Stash"], "the window stays");
    stash_button(&mut h, "Drop Selected Stash");
    click(&mut h, Role::Button, "Yes");
    wait_stashes(&mut h, &dir, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn selected_and_staged_files_are_stashed_from_the_window() {
    let (dir, conf) = make_stash_repo("st-selected");
    write(&dir, "gone.txt", "changed too\n");
    write(&dir, "other.txt", "other\n");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    // An untracked file alone; the other one stays.
    stash_file(&mut h, "new.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "other.txt"), "other\n");
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    stash_file(&mut h, "a.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 2);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert_eq!(text_of(&dir, "gone.txt"), "changed too\n");

    run(&dir, &["add", "gone.txt"]);
    write(&dir, "a.txt", "not staged\n");
    h.state_mut().reload_windows();
    // Typed while the window is still reading, under load the text can get lost.
    wait_for(&mut h, "the staged file to be read", |h| {
        !button_disabled(h, "Stash staged changes")
    });
    h.run();
    replace_text_in_window_message(&mut h, "only the index");
    stash_button(&mut h, "Stash staged changes");
    wait_stashes(&mut h, &dir, 3);
    assert_eq!(text_of(&dir, "gone.txt"), "bye\n");
    assert_eq!(text_of(&dir, "a.txt"), "not staged\n");
    assert!(stashes(&dir)[0].ends_with("only the index"));
    let _ = std::fs::remove_dir_all(dir);
}

fn replace_text_in_window_message(h: &mut Harness<'_, GitExtApp>, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, "Message:");
    h.get_by_role_and_label(Role::MultilineTextInput, "Message:")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Message:")
        .type_text(text);
    h.run();
}

/// Show the stashes of the side panel and give the label of the newest.
fn show_stash_nodes(h: &mut Harness<'_, GitExtApp>, dir: &Path) -> String {
    let label = format!("@{{0}}: {}", stashes(dir)[0]);
    double_click(h, (Role::TreeItem, "Stashes"));
    wait_for_label(h, Role::TreeItem, &label);
    label
}

/// `a.txt` is changed in a stash and, differently, in the commit on top of it.
fn make_stash_clash(name: &str) -> (PathBuf, PathBuf) {
    let (dir, conf) = make_stash_repo(name);
    run(&dir, &["stash", "push", "-q"]);
    write(&dir, "a.txt", "committed\n");
    run(&dir, &["commit", "-q", "-am", "Conflicting"]);
    (dir, conf)
}

/// The question after a stash ran into conflicts in `a.txt`.
fn expect_stash_conflicts(h: &mut Harness<'_, GitExtApp>) {
    let text = label_with(h, "Solve the merge conflicts now?");
    assert!(text.contains("a.txt") && text.contains("kept"), "{text}");
}

#[test]
fn the_conflicts_of_a_pop_are_solved_in_the_dialog_and_the_stash_stays() {
    let (dir, conf) = make_stash_clash("st-conflict");
    let mut h = open_configured(&conf, &dir);
    stash_menu(&mut h, "Stash pop");
    expect_stash_conflicts(&mut h);
    assert_eq!(stashes(&dir).len(), 1);
    assert!(text_of(&dir, "a.txt").contains("<<<<<<<"));
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the conflicts dialog", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_some()
    });
    // Nothing of the stash starts while it is up.
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp);
    h.step();
    assert!(!h.state().is_stash_busy());
    h.get_by_label_contains("Choose theirs").click();
    wait_for(&mut h, "the question whether to commit", |h| {
        has(h, Role::Button, "No")
    });
    click(&mut h, Role::Button, "No");
    settle(&mut h);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    assert_eq!(stashes(&dir).len(), 1, "the stash is kept");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_conflicts_of_an_apply_in_the_stash_window_are_solved_there() {
    let (dir, conf) = make_stash_clash("st-window-conflict");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_button(&mut h, "Apply Selected Stash");
    expect_stash_conflicts(&mut h);
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the conflicts dialog", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_some()
    });
    assert_eq!(h.state().window_titles(), ["Stash"]);
    h.get_by_label_contains("Choose theirs").click();
    // As GE's Stash form: no question whether to commit, the dialog just goes.
    wait_for(&mut h, "the conflicts dialog gone", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_none()
    });
    settle(&mut h);
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    assert_eq!(stashes(&dir).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_typed_stash_message_is_there_again_after_closing_the_window() {
    let (dir, conf) = make_stash_repo("st-draft");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    replace_text_in_window_message(&mut h, "half typed");
    close_stash_window(&mut h);
    // With a stash the window would open on it, and show its message instead.
    run(&dir, &["stash", "push", "-q"]);
    click(&mut h, Role::Button, "Manage stashes");
    wait_for(&mut h, "the message", |h| {
        h.query_by_role_and_label(Role::MultilineTextInput, "Message:")
            .is_some_and(|n| n.accesskit_node().value().as_deref() == Some("half typed"))
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_side_panel_applies_pops_opens_and_drops_stashes() {
    let (dir, conf) = make_stash_repo("st-tree");
    run(&dir, &["stash", "push", "-q", "-m", "first"]);
    let mut h = open_configured(&conf, &dir);
    let label = show_stash_nodes(&mut h, &dir);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Apply stash");
    wait_for(&mut h, "the stash applied", |_| {
        text_of(&dir, "a.txt") == "changed\n"
    });
    wait_stashes(&mut h, &dir, 1);
    run(&dir, &["checkout", "-q", "--", "a.txt"]);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Pop stash");
    wait_stashes(&mut h, &dir, 0);
    wait_for(&mut h, "the node gone", |h| !has(h, Role::TreeItem, &label));

    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Stash");
    wait_stashes(&mut h, &dir, 1);
    let label = format!("@{{0}}: {}", stashes(&dir)[0]);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Open stash");
    wait_for(&mut h, "the window on the stash", |h| {
        h.state().window_titles() == ["Stash"]
            && has(h, Role::Button, "Drop Selected Stash")
            && !button_disabled(h, "Drop Selected Stash")
    });
    h.key_press(Key::Escape);
    wait_for(&mut h, "the window closed", |h| {
        h.state().window_titles().is_empty()
    });

    pick_from_menu(&mut h, Role::TreeItem, &label, "Drop stash...");
    click(&mut h, Role::CheckBox, "Don't show again");
    click(&mut h, Role::Button, "Yes");
    wait_stashes(&mut h, &dir, 0);
    let saved = std::fs::read_to_string(conf.join("stash.txt")).unwrap();
    assert!(saved.contains("drop_without_asking=yes"), "{saved}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_stash_list_that_changed_meanwhile_is_read_again_and_nothing_is_dropped() {
    let (dir, conf) = make_stash_repo("st-changed");
    run(&dir, &["stash", "push", "-q", "-m", "first"]);
    let mut h = open_configured(&conf, &dir);
    let label = show_stash_nodes(&mut h, &dir);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Drop stash...");
    wait_for_label(&mut h, Role::Button, "Yes");
    write(&dir, "a.txt", "behind your back\n");
    run(&dir, &["stash", "push", "-q", "-m", "second"]);
    click(&mut h, Role::Button, "Yes");
    expect_message(&mut h, "list changed");
    assert_eq!(stashes(&dir).len(), 2);
    let newest = format!("@{{0}}: {}", stashes(&dir)[0]);
    wait_for_label(&mut h, Role::TreeItem, &newest);

    // The same in the window, for a pop-like action there.
    pick_from_menu(&mut h, Role::TreeItem, &newest, "Open stash");
    wait_for(&mut h, "the window", |h| {
        has(h, Role::Button, "Apply Selected Stash") && !button_disabled(h, "Apply Selected Stash")
    });
    write(&dir, "a.txt", "once more\n");
    run(&dir, &["stash", "push", "-q", "-m", "third"]);
    click(&mut h, Role::Button, "Apply Selected Stash");
    wait_for_label(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the report", |h| {
        h.query_all_by_label_contains("list changed")
            .next()
            .is_some()
    });
    click(&mut h, Role::Button, "OK");
    assert_eq!(text_of(&dir, "a.txt"), BASE_A, "nothing was applied");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stash_selected_takes_a_deleted_and_a_renamed_file() {
    let (dir, conf) = make_stash_repo("st-del-ren");
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    run(&dir, &["mv", "noeol.txt", "moved.txt"]);
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_file(&mut h, "gone.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(dir.join("gone.txt").exists(), "the deletion is put away");
    assert!(dir.join("moved.txt").exists());
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    stash_file(&mut h, "moved.txt (noeol.txt)");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 2);
    let status = run(&dir, &["status", "--porcelain"]);
    assert!(
        dir.join("noeol.txt").exists() && !dir.join("moved.txt").exists(),
        "{status}"
    );
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    let _ = std::fs::remove_dir_all(dir);
}

/// The names of the selected files of the Stash window's list.
fn selected_stash_files(h: &Harness<'_, GitExtApp>) -> Vec<String> {
    h.get_by_role_and_label(Role::List, "Files")
        .query_all_by_role(Role::ListItem)
        .filter(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True))
        .filter_map(|n| n.accesskit_node().label())
        .collect()
}

#[test]
fn the_files_of_the_stash_window_are_selected_with_ctrl_shift_and_the_keys() {
    let (dir, conf) = make_stash_repo("st-select");
    write(&dir, "gone.txt", "edited\n");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_file(&mut h, "a.txt");
    assert_eq!(selected_stash_files(&h), ["a.txt"]);
    let item = |h: &Harness<'_, GitExtApp>, name: &str, modifiers| {
        h.get_by_role_and_label(Role::List, "Files")
            .get_by_role_and_label(Role::ListItem, name)
            .click_modifiers(modifiers);
    };
    item(&h, "new.txt", Modifiers::COMMAND);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "new.txt"]);
    item(&h, "a.txt", Modifiers::NONE);
    h.run();
    item(&h, "new.txt", Modifiers::SHIFT);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt", "new.txt"]);
    h.key_press(Key::Home);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt"]);
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt"]);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt", "new.txt"]);

    // Two of the three go into the stash.
    item(&h, "a.txt", Modifiers::NONE);
    h.run();
    item(&h, "new.txt", Modifiers::COMMAND);
    h.run();
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "gone.txt"), "edited\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stashing_does_not_end_an_unfinished_merge_or_rebase() {
    let dir = make_conflict_repo("st-merging");
    for file in ["a.txt", "b.txt"] {
        write(&dir, file, "resolved\n");
    }
    run(&dir, &["add", "a.txt", "b.txt"]);
    write(&dir, "noeol.txt", "a\nchanged");
    let mut h = open_ops(&dir);

    stash_menu(&mut h, "Stash");
    expect_message(
        &mut h,
        "A merge is in progress: stashing now would end it without its commit.",
    );
    assert!(dir.join(".git/MERGE_HEAD").exists());
    assert!(stashes(&dir).is_empty());

    // Selected files may be stashed: git keeps the merge.
    click(&mut h, Role::Button, "Manage stashes");
    stash_button(&mut h, "Stash all changes");
    label_with(&mut h, "A merge is in progress");
    click(&mut h, Role::Button, "OK");
    stash_file(&mut h, "noeol.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(dir.join(".git/MERGE_HEAD").exists());
    let _ = std::fs::remove_dir_all(dir);

    // A rebase stopped at a conflict, resolved.
    let dir = make_conflict_repo("st-rebasing");
    run(&dir, &["merge", "--abort"]);
    run(&dir, &["checkout", "-q", "other"]);
    let rebase = Command::new("git")
        .args(["rebase", "main"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!rebase.status.success(), "the rebase must conflict");
    for file in ["a.txt", "b.txt"] {
        write(&dir, file, "resolved\n");
    }
    run(&dir, &["add", "a.txt", "b.txt"]);
    let mut h = open_ops(&dir);
    stash_menu(&mut h, "Stash");
    expect_message(
        &mut h,
        "A rebase is in progress: stashing now would take the changes of its unfinished commit",
    );
    assert!(stashes(&dir).is_empty());
    assert_eq!(text_of(&dir, "a.txt"), "resolved\n");
    let _ = std::fs::remove_dir_all(dir);
}

// Whether `git stash list` is worth starting is told from the files.
#[test]
fn a_packed_stash_and_one_in_a_reftable_are_listed() {
    let (dir, conf) = make_stash_repo("st-packed");
    run(&dir, &["stash", "push", "-q"]);
    run(&dir, &["pack-refs", "--all"]);
    assert!(!dir.join(".git/refs/stash").exists());
    let mut h = open_configured(&conf, &dir);
    show_stash_nodes(&mut h, &dir);
    let _ = std::fs::remove_dir_all(dir);

    let dir = temp_dir("st-reftable");
    // git 2.45 and newer.
    let made = Command::new("git")
        .args(["init", "-q", "-b", "main", "--ref-format=reftable"])
        .current_dir(&dir)
        .output()
        .unwrap();
    if made.status.success() {
        run(&dir, &["config", "user.name", "Grace Hopper"]);
        run(&dir, &["config", "user.email", "grace@example.com"]);
        write(&dir, "a.txt", "one\n");
        run(&dir, &["add", "a.txt"]);
        run(&dir, &["commit", "-q", "-m", "Base"]);
        write(&dir, "a.txt", "two\n");
        run(&dir, &["stash", "push", "-q"]);
        let mut h = open_app(&dir);
        show_stash_nodes(&mut h, &dir);
    }
    let _ = std::fs::remove_dir_all(dir);
}
