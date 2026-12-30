//! Rebase and its todo list.

use std::process::Command;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn a_rebase_from_a_terminal_shows_the_bar_and_is_aborted_and_continued() {
    let dir = make_clash_repo("op-rebase");
    run(&dir, &["checkout", "-q", "other"]);
    let theirs = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    assert!(!has(&h, Role::Button, "Abort"));

    // Started while the window is open: coming back to it shows the bar.
    let come_back = |h: &mut Harness<'_, GitExtApp>| {
        h.input_mut().focused = false;
        h.step();
        h.input_mut().focused = true;
        h.step();
        wait_for_label(h, Role::Button, "Abort");
        h.run();
    };
    run_conflicting(&dir, &["rebase", "main"]);
    come_back(&mut h);
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Rebase is currently in progress with merge conflicts (step 1 of 1)."
    );
    assert!(!has(&h, Role::Button, "End and keep..."));
    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort the rebase");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(commit_of(&dir, "HEAD"), theirs);
    assert_eq!(head_branch(&dir), "other");

    run_conflicting(&dir, &["rebase", "main"]);
    come_back(&mut h);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    // In a rebase "ours" is the branch rebased onto, for git; the labels say whose it is.
    h.get_by_label("theirs (main): a.txt");
    h.get_by_label("ours (other): a.txt");
    click(&mut h, Role::Button, "Choose ours (other)");
    label_with(&mut h, "Do you want to continue the rebase now?");
    click(&mut h, Role::Button, "No");
    h.run();
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the end of the rebase", || {
        !git_keeps(&dir, "rebase-merge")
    });
    assert_eq!(head_branch(&dir), "other");
    assert_eq!(head_subject(&dir), "Theirs");
    assert_eq!(commit_of(&dir, "HEAD^"), commit_of(&dir, "main"));
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    wait_for(&mut h, "the bar to go", |h| !has(h, Role::Button, "Abort"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebase_stopped_to_edit_a_commit_is_amended_and_continued() {
    let dir = make_commit_repo("op-edit");
    commit_file(&dir, "one.txt", "1\n", "First");
    commit_file(&dir, "two.txt", "2\n", "Second");
    let rebase = Command::new("git")
        .args(["rebase", "-q", "-i", "HEAD~2"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_SEQUENCE_EDITOR", "sed -i 1s/^pick/edit/")
        .output()
        .unwrap();
    assert!(rebase.status.success());
    let mut h = open_ops(&dir);
    label_with(&mut h, "Stopped to edit the commit.");
    open_commit_dialog_without_files(&mut h);
    wait_for(&mut h, "Amend to be offered", |h| {
        h.query_by_role_and_label(Role::CheckBox, "Amend commit")
            .is_some_and(|n| !n.accesskit_node().is_disabled())
    });
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "First");
    type_message(&mut h, "First, amended");
    dialog_button(&h, "Commit").click();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", dialog_closed);
    wait_op(&mut h, "the new message", || {
        head_subject(&dir) == "First, amended"
    });
    assert!(git_keeps(&dir, "rebase-merge"));
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the end of the rebase", || {
        !git_keeps(&dir, "rebase-merge")
    });
    assert_eq!(
        run(&dir, &["log", "--format=%s"]),
        "Second\nFirst, amended\nBase"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebase_stopped_at_a_conflict_offers_no_amend() {
    let dir = make_clash_repo("op-edit-conflict");
    run(&dir, &["checkout", "-q", "other"]);
    run_conflicting(&dir, &["rebase", "main"]);
    let mut h = open_ops(&dir);
    open_commit_dialog(&mut h);
    let amend = h.get_by_role_and_label(Role::CheckBox, "Amend commit");
    assert!(amend.accesskit_node().is_disabled());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_todo_rows_keep_their_height_and_tab_goes_to_the_message() {
    let dir = make_rebase_repo("rb-todo-tab");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    let row = |h: &Harness<'_, GitExtApp>, label| {
        h.get_by_role_and_label(Role::ListItem, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    let (one, two) = (row(&h, "pick One"), row(&h, "pick Two"));
    assert!((two.y0 - one.y0 - 22.0).abs() < 0.5, "{one:?} {two:?}");
    assert!(one.y1 <= two.y0 + 0.5, "{one:?} {two:?}");

    key(&mut h, Key::R);
    wait_for_label(&mut h, Role::MultilineTextInput, "Message:");
    h.run();
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::MultilineTextInput, "Message:"));
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::Button, "Cancel"));
}

fn todo_message(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

fn type_todo_message(h: &mut Harness<'_, GitExtApp>, label: &str, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, label);
    h.run();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .type_text(text);
    h.run();
}

#[test]
fn a_branch_is_rebased_from_the_commands_menu_the_hotkey_and_the_grid_submenu() {
    let dir = make_rebase_repo("rb-plain");
    let old = commit_of(&dir, "HEAD");
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    wait_for_label(&mut h, Role::TextInput, "Rebase on");
    h.run();
    assert_eq!(value_of(&h, "Rebase on"), old, "the selected commit");
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Rebase on"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);

    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Rebase...");
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::Button, "Rebase");
    let report = rebase_report(&mut h);
    assert!(report.starts_with("topic was rebased."), "{report}");
    assert!(report.contains(&old), "{report}");
    assert_eq!(commit_of(&dir, "HEAD~3"), main);
    let expected = ["One", "Two", "Three"].map(rewritten);
    assert_eq!(series_of(&dir), expected);
    assert_eq!(head_branch(&dir), "topic");

    // "Selected commit" of the grid: a question, then the rebase without the dialog's button.
    run(&dir, &["reset", "-q", "--hard", &old]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    label_with(&mut h, "Are you sure you want to rebase?");
    click(&mut h, Role::Button, "No");
    h.run();
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert!(!has(&h, Role::TextInput, "Rebase on"), "nothing stays open");
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::CheckBox, "Don't ask again");
    click(&mut h, Role::Button, "Yes");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), expected);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_reordered_reworded_and_dropped_in_the_todo_list() {
    let dir = make_rebase_repo("rb-reorder");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    // Cancel changes nothing and leaves nothing behind.
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(!has(&h, Role::ListItem, "pick One"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);

    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Three");
    press(&mut h, Modifiers::ALT, Key::ArrowUp);
    h.run();
    click(&mut h, Role::Button, "Move Up");
    h.run();
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::R);
    assert_eq!(todo_message(&h, "Message:"), "One");
    type_todo_message(&mut h, "Message:", "One, reworded\n\nWith a body.");
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::D);
    h.get_by_role_and_label(Role::ListItem, "drop Two");
    // Escape asks before the changes are thrown away.
    key(&mut h, Key::Escape);
    label_with(&mut h, "Discard what you changed");
    click(&mut h, Role::Button, "Keep editing");
    h.run();
    click(&mut h, Role::Button, "Rebase (drop 1 commit)");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    assert_eq!(
        series_of(&dir),
        [rewritten("Three"), rewritten("One, reworded")]
    );
    assert_eq!(
        run(&dir, &["log", "-1", "--format=%B"]),
        "One, reworded\n\nWith a body."
    );
    assert_eq!(read_file_of(&dir, "one.txt"), "1\n");
    assert_eq!(read_file_of(&dir, "three.txt"), "3\n");
    assert!(!dir.join("two.txt").exists());
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_squashed_with_a_message_and_fixed_up() {
    let dir = make_rebase_repo("rb-squash");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::S);
    let label = "Message:";
    wait_for_label(
        &mut h,
        Role::MultilineTextInput,
        "Message of the 2 commits squashed into one:",
    );
    let both = "Message of the 2 commits squashed into one:";
    assert_eq!(todo_message(&h, both), "One\n\nTwo");
    assert!(!has(&h, Role::MultilineTextInput, label));
    type_todo_message(&mut h, both, "One and two");
    // The action can be chosen in the row's combo box too.
    click(&mut h, Role::ComboBox, "Action of Three");
    click(&mut h, Role::ListBoxOption, "fixup");
    h.run();
    h.get_by_role_and_label(Role::ListItem, "fixup Three");
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), [rewritten("One and two")]);
    for (file, text) in [("one.txt", "1\n"), ("two.txt", "2\n"), ("three.txt", "3\n")] {
        assert_eq!(read_file_of(&dir, file), text);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_squash_left_alone_keeps_both_messages() {
    let dir = make_rebase_repo("rb-squash-default");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::S);
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two"].map(rewritten));
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Two\n\nThree");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_edit_stops_for_an_amend_and_continues() {
    let dir = make_rebase_repo("rb-edit");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::E);
    click(&mut h, Role::Button, "Rebase");
    wait_op(&mut h, "the stop", || git_keeps(&dir, "rebase-merge"));
    label_with(&mut h, "Stopped to edit the commit.");
    assert_eq!(head_subject(&dir), "Two");
    std::fs::write(dir.join("two.txt"), "amended\n").unwrap();
    run(
        &dir,
        &["commit", "-q", "-a", "--amend", "-m", "Two, amended"],
    );
    click(&mut h, Role::Button, "Continue");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    let subjects: Vec<String> = series_of(&dir)
        .iter()
        .map(|l| l.split('|').next().unwrap().to_owned())
        .collect();
    assert_eq!(subjects, ["One", "Two, amended", "Three"]);
    assert_eq!(read_file_of(&dir, "two.txt"), "amended\n");
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lists_git_cannot_run_are_refused_before_anything_starts() {
    let dir = make_rebase_repo("rb-invalid");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    // The hint below the list says so at once, for a squash too.
    for command in [Key::S, Key::F] {
        key(&mut h, command);
        label_with(&mut h, "There is no commit above to meld this one into.");
        assert!(label_containing(&h, "Melded into").is_none());
        assert!(!has(&h, Role::MultilineTextInput, "Message:"));
    }
    click(&mut h, Role::Button, "Rebase");
    label_with(&mut h, "'fixup' cannot be the first");
    press(&mut h, Modifiers::COMMAND, Key::A);
    h.run();
    // The list has the keyboard again after a click on a row.
    click(&mut h, Role::ListItem, "fixup One");
    h.run();
    press(&mut h, Modifiers::COMMAND, Key::A);
    h.run();
    key(&mut h, Key::Delete);
    click(&mut h, Role::Button, "Rebase (drop 3 commits)");
    label_with(&mut h, "Every commit is dropped");
    key(&mut h, Key::P);
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::R);
    type_todo_message(&mut h, "Message:", " ");
    click(&mut h, Role::Button, "Rebase");
    label_with(&mut h, "The message of \"One\" is empty.");
    click(&mut h, Role::Button, "Cancel");
    click(&mut h, Role::Button, "Discard");
    h.run();
    assert!(!has(&h, Role::Button, "Move Up"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_dirty_tree_is_refused_without_autostash_and_kept_with_it() {
    let dir = make_rebase_repo("rb-autostash");
    let old = commit_of(&dir, "HEAD");
    std::fs::write(dir.join("a.txt"), "dirty\n").unwrap();
    let mut h = open_ops(&dir);
    // Before the todo list is read: git would read it and refuse only the start.
    rebase_on_row(&mut h, "Main moves", "Selected commit interactively...");
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "you have uncommitted changes");
    assert!(!has(&h, Role::Button, "Move Up"));
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);
    click(&mut h, Role::CheckBox, "Auto stash");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_eq!(read_file_of(&dir, "a.txt"), "dirty\n");
    assert_eq!(run(&dir, &["stash", "list"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_conflicted_rebase_is_solved_and_continued() {
    let dir = make_clash_repo("rb-conflict");
    run(&dir, &["checkout", "-q", "other"]);
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Ours", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "There are unresolved merge conflicts.");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    click(&mut h, Role::Button, "Choose ours (other)");
    label_with(&mut h, "Do you want to continue the rebase now?");
    click(&mut h, Role::Button, "Yes");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    assert_eq!(head_subject(&dir), "Theirs");
    assert_eq!(commit_of(&dir, "HEAD^"), commit_of(&dir, "main"));
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    assert_eq!(head_branch(&dir), "other");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_is_kept_with_preserve_merges_and_its_lines_cannot_be_broken() {
    let dir = make_rebase_repo("rb-merges");
    run(&dir, &["checkout", "-q", "-b", "side", "topic~1"]);
    commit_file(&dir, "s.txt", "s\n", "Side");
    run(&dir, &["checkout", "-q", "topic"]);
    run(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "Merge side", "side"],
    );
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    rebase_on_row(
        &mut h,
        "Main moves",
        "Selected commit with advanced options...",
    );
    wait_for_label(&mut h, Role::CheckBox, "Preserve Merges");
    h.run();
    click(&mut h, Role::CheckBox, "Preserve Merges");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Side");
    h.run();
    label_with(&mut h, "keep the branch structure");
    let labels: Vec<String> = h
        .query_all(egui_kittest::kittest::by().role(Role::ListItem))
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    assert!(
        labels.iter().any(|l| l == "merge Merge side (Merge-side)"),
        "{labels:?}"
    );
    // The first commit of the side branch cannot leave it.
    click(&mut h, Role::ListItem, "pick Side");
    h.run();
    press(&mut h, Modifiers::ALT, Key::ArrowUp);
    h.run();
    assert!(!has(&h, Role::Button, "Discard"));
    click(&mut h, Role::Button, "Cancel");
    h.run();
    // Nothing moved, so there was nothing to ask about; back to the dialog.
    wait_for_label(&mut h, Role::CheckBox, "Preserve Merges");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Side");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_ne!(commit_of(&dir, "HEAD"), old);
    assert_eq!(parents(&dir), 2);
    assert_eq!(head_subject(&dir), "Merge side");
    assert_eq!(
        run(&dir, &["merge-base", "HEAD", "main"]),
        commit_of(&dir, "main")
    );
    assert_eq!(read_file_of(&dir, "s.txt"), "s\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rebasing_commits_that_are_on_a_remote_is_asked_about() {
    let dir = make_rebase_repo("rb-pushed");
    let old = commit_of(&dir, "HEAD");
    run(&dir, &["update-ref", "refs/remotes/origin/topic", "HEAD~1"]);
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    label_with(&mut h, "2 commits this rebases are on a remote already.");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(commit_of(&dir, "HEAD"), old);

    // In the todo list only what is rewritten counts: onto the commit they are on already,
    // untouched commits stay.
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "topic~3");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::R);
    type_todo_message(&mut h, "Message:", "Three, local");
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(head_subject(&dir), "Three, local");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "topic~3");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::D);
    click(&mut h, Role::Button, "Rebase (drop 1 commit)");
    label_with(&mut h, "on a remote already");
    click(&mut h, Role::Button, "Rebase anyway");
    rebase_report(&mut h);
    assert_eq!(run(&dir, &["rev-list", "--count", "main~1..HEAD"]), "2");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_todo_row_is_moved_by_dragging() {
    let dir = make_rebase_repo("rb-drag");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    let from = h
        .get_by_role_and_label(Role::ListItem, "pick Three")
        .rect()
        .center();
    let one = h.get_by_role_and_label(Role::ListItem, "pick One").rect();
    let to = egui::pos2(from.x, one.top() + 2.0);
    let button = |h: &mut Harness<'_, GitExtApp>, pos, pressed| {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    };
    h.hover_at(from);
    h.step();
    button(&mut h, from, true);
    for step in 1..=4u8 {
        h.hover_at(from + (to - from) * (f32::from(step) / 4.0));
        h.step();
    }
    button(&mut h, to, false);
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["Three", "One", "Two"].map(rewritten));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_specific_range_of_another_branch_is_moved_and_an_empty_list_only_moves_the_branch() {
    let dir = make_rebase_repo("rb-range");
    let topic = commit_of(&dir, "topic");
    run(&dir, &["checkout", "-q", "main"]);
    run(&dir, &["branch", "-q", "behind", "main~1"]);
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::CheckBox, "Specific range");
    replace_text(&mut h, "From (exc.)", "topic~2");
    replace_text(&mut h, "To", "topic");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Two");
    h.run();
    assert!(!has(&h, Role::ListItem, "pick One"), "below the range");
    // Reading the list has not switched branches; nor does leaving.
    assert_eq!(head_branch(&dir), "main");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(commit_of(&dir, "topic"), topic);
    assert_eq!(head_branch(&dir), "main");
    assert_no_rebase_state(&dir);
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Two");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(head_branch(&dir), "topic");
    assert_eq!(series_of(&dir), ["Two", "Three"].map(rewritten));

    // Nothing to replay: git's list is "noop", and the branch moves to the new base.
    run(&dir, &["checkout", "-q", "behind"]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "noop ");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(commit_of(&dir, "behind"), main);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_left_panel_rebases_onto_a_branch_and_a_tag_and_names_the_branch_up_to_date() {
    let dir = make_rebase_repo("rb-panel");
    run(&dir, &["tag", "onto-here", "main"]);
    let old = commit_of(&dir, "topic");
    let mut h = open_ops(&dir);
    for (node, item) in [
        ("refs/heads/main", "Rebase current branch on this branch..."),
        (
            "refs/tags/onto-here",
            "Rebase current branch on this tag revision...",
        ),
    ] {
        run(&dir, &["reset", "-q", "--hard", &old]);
        key(&mut h, Key::F5);
        wait_until(&mut h, "the history", loaded);
        h.run();
        if node.starts_with("refs/tags/") {
            click(&mut h, Role::TreeItem, "Tags");
        }
        pick_from_menu(&mut h, Role::TreeItem, node, item);
        wait_for_label(&mut h, Role::Button, "Rebase");
        h.run();
        click(&mut h, Role::Button, "Rebase");
        rebase_report(&mut h);
        assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    }

    pick_from_menu(
        &mut h,
        Role::TreeItem,
        "refs/heads/main",
        "Rebase current branch on this branch...",
    );
    wait_for_label(&mut h, Role::Button, "Rebase");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    let text = close_message(&mut h);
    assert_eq!(
        text,
        "Current branch topic is up to date.\nNothing to rebase."
    );

    // It is told by the commits, not by git's words.
    drop(h);
    let mut h = open_with(gitext_app::AppOptions {
        git_env: german_git(),
        ..options(Some(&dir.join(".git/test-conf")), Some(&dir))
    });
    pick_from_menu(
        &mut h,
        Role::TreeItem,
        "refs/heads/main",
        "Rebase current branch on this branch...",
    );
    wait_for_label(&mut h, Role::Button, "Rebase");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    assert_eq!(close_message(&mut h), text);
    let _ = std::fs::remove_dir_all(dir);
}
