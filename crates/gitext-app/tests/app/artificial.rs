//! The working directory and commit index rows.

use std::path::PathBuf;

use egui::{Key, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

const INDEX_ROW: &str = "Commit index";

/// The label of the toolbar's Commit button.
fn commit_text(h: &Harness<'_, GitExtApp>) -> String {
    commit_button(h)
        .accesskit_node()
        .label()
        .unwrap_or_default()
}

/// Wait until the button reads `Commit (count)` and the counts of both rows are `counts`.
fn wait_counts(h: &mut Harness<'_, GitExtApp>, count: usize, counts: &[&str]) {
    let button = format!("Commit ({count})");
    wait_for(h, &format!("{button} and {counts:?}"), |h| {
        commit_text(h) == button
            && counts.iter().all(|c| has(h, Role::Label, c))
            && h.query_all_by_role(Role::Label)
                .filter(|n| {
                    // The text of a label is its value.
                    n.accesskit_node().value().is_some_and(|l| {
                        l.starts_with("Working directory: ") || l.starts_with("Commit index: ")
                    })
                })
                .count()
                == counts.len()
    });
}

/// Press a key and let the selection settle.
fn tap(h: &mut Harness<'_, GitExtApp>, key: Key) {
    h.key_press(key);
    h.step();
    h.step();
}

/// One unstaged change (`a.txt`) and two staged ones (`gone.txt`, `noeol.txt`).
fn make_dirty_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    std::fs::write(dir.join("gone.txt"), "bye\nstaged\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nstaged").unwrap();
    run(&dir, &["add", "gone.txt", "noeol.txt"]);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    dir
}

#[test]
fn a_clean_repository_still_has_both_artificial_rows_and_selects_head() {
    let dir = make_commit_repo("artificial-clean");
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        0,
        &["Working directory: no changes", "Commit index: no changes"],
    );
    // Above HEAD, the working directory first.
    let top = |subject: &str| row(&h, subject).rect().top();
    assert!(top(WORK_TREE_ROW) < top(INDEX_ROW));
    assert!(top(INDEX_ROW) < top("Base"));
    assert_eq!(selected_subject(&h), "Base");
    assert_eq!(h.state().repo().unwrap().commit_count(), 1);

    // They are rows like any other for the keyboard.
    tap(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), INDEX_ROW);
    tap(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);
    tap(&mut h, Key::End);
    assert_eq!(selected_subject(&h), "Base");
    // HEAD's child is the index, which its Commit tab names.
    h.get_by_role_and_label(Role::Label, INDEX_ROW);
    tap(&mut h, Key::Home);
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);

    // The selection stays on the row across a reload.
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_empty_repository_lists_its_changes_too() {
    let dir = temp_dir("artificial-unborn");
    run(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        1,
        &["Working directory: New 1", "Commit index: no changes"],
    );
    row(&h, INDEX_ROW);
    assert_eq!(h.state().repo().unwrap().commit_count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_artificial_rows_count_and_show_their_changes() {
    let dir = make_dirty_repo("artificial-dirty");
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        3,
        &["Working directory: Changed 1", "Commit index: Changed 2"],
    );
    // The tooltip names the files.
    let counts = h.get_by_role_and_label(Role::Label, "Commit index: Changed 2");
    let pointer = counts.rect().center();
    counts.hover();
    let tooltip = "2 changed files\n- gone.txt\n- noeol.txt";
    wait_for_label(&mut h, Role::Label, tooltip);
    // It opens at the pointer, not at the row's left edge over the graph.
    h.step();
    let left = h.get_by_role_and_label(Role::Label, tooltip).rect().left();
    assert!(
        left >= pointer.x - 1.0 && left <= pointer.x + 40.0,
        "tooltip at {left}, pointer at {}",
        pointer.x
    );

    // Unstaged changes: the work tree against the index.
    row(&h, WORK_TREE_ROW).click();
    h.run();
    // The Commit tab says who would commit; there is no hash yet.
    h.get_by_label("Grace Hopper <grace@example.com>");
    assert!(!has(&h, Role::Label, "Commit hash:"));
    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    assert!(has(&h, Role::ListItem, "a.txt"));
    assert!(!has(&h, Role::ListItem, "gone.txt"));
    assert!(!has(&h, Role::ListItem, "noeol.txt"));

    // Staged changes: the index against HEAD.
    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+staged");
    assert!(has(&h, Role::ListItem, "gone.txt"));
    assert!(has(&h, Role::ListItem, "noeol.txt"));
    assert!(!has(&h, Role::ListItem, "a.txt"));

    // An edit to a file that was changed already shows after F5.
    row(&h, WORK_TREE_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    std::fs::write(dir.join("a.txt"), "one\nTOO\nthree\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_for_label(&mut h, Role::ListItem, "+TOO");

    // The file tree lists the index's files; the working directory's are read from disk.
    std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_counts(
        &mut h,
        4,
        &[
            "Working directory: Changed 1",
            "Working directory: New 1",
            "Commit index: Changed 2",
        ],
    );
    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::TreeItem, "a.txt");
    wait_for_label(&mut h, Role::ListItem, "TOO");
    assert!(!has(&h, Role::TreeItem, "untracked.txt"));
    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "two");
    assert!(!has(&h, Role::ListItem, "TOO"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_counts_follow_the_commit_dialog_f5_and_the_window_focus() {
    let dir = make_commit_repo("artificial-refresh");
    let mut h = open_app(&dir);
    let clean = ["Working directory: no changes", "Commit index: no changes"];
    wait_counts(&mut h, 0, &clean);

    // A change from outside: F5.
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_counts(
        &mut h,
        1,
        &["Working directory: Changed 1", "Commit index: no changes"],
    );

    // Or by coming back to the window.
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    h.step();
    wait_counts(
        &mut h,
        2,
        &[
            "Working directory: Changed 1",
            "Working directory: Deleted 1",
            "Commit index: no changes",
        ],
    );

    // Staging in the commit dialog updates the rows behind it, and so does committing.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt"], &[]);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["gone.txt"], &["a.txt"]);
    wait_counts(
        &mut h,
        2,
        &["Working directory: Deleted 1", "Commit index: Changed 1"],
    );
    type_message(&mut h, "Second");
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_counts(
        &mut h,
        1,
        &["Working directory: Deleted 1", "Commit index: no changes"],
    );
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert!(row(&h, INDEX_ROW).rect().top() < row(&h, "Second").rect().top());
    assert_eq!(selected_subject(&h), "Second");
    let _ = std::fs::remove_dir_all(dir);
}

fn dialog_closed_app(app: &GitExtApp) -> bool {
    app.window_titles().is_empty()
}

/// Click the grid row of `subject` and wait until it is the selected one.
fn select_row(h: &mut Harness<'_, GitExtApp>, subject: &str) {
    row(h, subject).click();
    wait_until(h, "the row to be selected", |app| {
        app.repo()
            .and_then(|r| r.selected_revision())
            .is_some_and(|r| r.subject == subject)
    });
}

#[test]
fn a_file_of_an_artificial_row_blames_the_checked_out_commit() {
    let dir = make_dirty_repo("artificial-blame");
    std::fs::write(dir.join("fresh.txt"), "fresh\n").unwrap();
    run(&dir, &["add", "fresh.txt"]);
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        4,
        &[
            "Working directory: Changed 1",
            "Commit index: Changed 2",
            "Commit index: New 1",
        ],
    );
    let blame = |h: &mut Harness<'_, GitExtApp>, file: &str, committed: &str, pending: &str| {
        pick_from_menu(h, Role::ListItem, file, "Blame");
        assert_eq!(h.state().window_titles(), [format!("Blame ({file})")]);
        wait_in_window(h, Role::ListItem, committed);
        // What is not committed yet is not part of the blame, as in GE.
        assert!(in_window(h, Role::ListItem, pending).is_none());
        h.key_press(Key::Escape);
        wait_until(h, "the blame window to close", dialog_closed_app);
    };

    select_row(&mut h, WORK_TREE_ROW);
    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    blame(&mut h, "a.txt", "two", "TWO");

    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+fresh");
    blame(&mut h, "gone.txt", "bye", "staged");
    // A staged new file is in no commit.
    h.get_by_role_and_label(Role::ListItem, "fresh.txt")
        .click_secondary();
    h.step();
    h.step();
    assert!(
        h.get_by_role_and_label(Role::MenuItem, "Blame")
            .accesskit_node()
            .is_disabled()
    );
    h.key_press(Key::Escape);
    wait_for(&mut h, "the menu to close", |h| {
        !has(h, Role::MenuItem, "Blame")
    });

    // The file tree of both rows too.
    select_row(&mut h, WORK_TREE_ROW);
    click(&mut h, Role::Tab, "File tree");
    wait_for_label(&mut h, Role::TreeItem, "a.txt");
    pick_from_menu(&mut h, Role::TreeItem, "a.txt", "Blame");
    assert_eq!(h.state().window_titles(), ["Blame (a.txt)"]);
    wait_in_window(&mut h, Role::ListItem, "two");
    h.key_press(Key::Escape);
    wait_until(&mut h, "the blame window to close", dialog_closed_app);
    select_row(&mut h, INDEX_ROW);
    click(&mut h, Role::TreeItem, "gone.txt");
    h.key_press(Key::B);
    h.step();
    h.step();
    assert_eq!(h.state().window_titles(), ["Blame (gone.txt)"]);
    wait_in_window(&mut h, Role::ListItem, "bye");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_menu_of_an_artificial_row_commits_and_resets() {
    let dir = make_dirty_repo("artificial-menu");
    std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
    let mut h = open_app(&dir);
    let all = [
        "Working directory: Changed 1",
        "Working directory: New 1",
        "Commit index: Changed 2",
    ];
    wait_counts(&mut h, 4, &all);

    row(&h, INDEX_ROW).click_secondary();
    h.step();
    h.step();
    assert_eq!(selected_subject(&h), INDEX_ROW);
    let disabled = |h: &Harness<'_, GitExtApp>, item: &str| {
        h.get_by_role_and_label(Role::MenuItem, item)
            .accesskit_node()
            .is_disabled()
    };
    assert!(!disabled(&h, "Stash"));
    assert!(!has(&h, Role::MenuItem, "Create new branch here..."));
    click(&mut h, Role::MenuItem, "Commit...");
    wait_files(
        &mut h,
        &["a.txt", "untracked.txt"],
        &["gone.txt", "noeol.txt"],
    );
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    // Reset of the working directory: asks, keeps the new file and the index.
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Reset changes...");
    wait_for_label(&mut h, Role::Button, "Reset");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Reset changes...");
    click(&mut h, Role::Button, "Reset");
    wait_counts(
        &mut h,
        3,
        &["Working directory: New 1", "Commit index: Changed 2"],
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert!(dir.join("untracked.txt").exists());

    // Of the index: everything back to HEAD, new files too when asked.
    pick_from_menu(&mut h, Role::ListItem, INDEX_ROW, "Reset changes...");
    click(
        &mut h,
        Role::CheckBox,
        "Also delete new files and/or directories",
    );
    click(&mut h, Role::Button, "Reset");
    wait_counts(
        &mut h,
        0,
        &["Working directory: no changes", "Commit index: no changes"],
    );
    assert!(!dir.join("untracked.txt").exists());
    assert_eq!(run(&dir, &["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn artificial_rows_can_be_switched_off() {
    let dir = make_dirty_repo("artificial-off");
    let conf = temp_dir("artificial-off-cfg");
    std::fs::write(conf.join("grid.txt"), "show_artificial_commits=no\n").unwrap();
    let mut h = open_configured(&conf, &dir);
    // The button still counts.
    wait_for(&mut h, "the status", |h| commit_text(h) == "Commit (3)");
    assert!(!has(&h, Role::ListItem, WORK_TREE_ROW));
    assert!(!has(&h, Role::ListItem, INDEX_ROW));
    tap(&mut h, Key::Home);
    assert_eq!(selected_subject(&h), "Base");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(conf);
}
