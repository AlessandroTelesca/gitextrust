//! Merge, cherry-pick and revert, and the bar of an operation in progress.

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn merging_from_the_menu_and_hotkey_makes_the_merge_commit() {
    let dir = make_topic_repo("op-merge");
    let before = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Merge branches...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::TextInput, "Merge branch"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), before);

    press(&mut h, Modifiers::COMMAND, Key::M);
    replace_text(&mut h, "Merge branch", "topic");
    click(
        &mut h,
        Role::RadioButton,
        "Always create a new merge commit",
    );
    click(&mut h, Role::Button, "Merge");
    wait_op(&mut h, "the merge", || parents(&dir) == 2);
    assert_eq!(head_subject(&dir), "Merge branch 'topic'");
    assert_eq!(commit_of(&dir, "HEAD^1"), before);
    assert!(!has(&h, Role::TextInput, "Merge branch"), "dialog closed");
    assert!(h.state().process_log().is_none());
    row(&h, "Merge branch 'topic'");
    assert!(dialog_closed(&h), "no commit dialog");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_without_commit_is_finished_in_the_commit_dialog() {
    let dir = make_topic_repo("op-merge-nocommit");
    let before = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Merge into current branch...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    assert_eq!(value_of(&h, "Merge branch"), "topic");
    click(&mut h, Role::CheckBox, "Do not commit");
    click(&mut h, Role::Button, "Merge");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the files", |h| !files(h, STAGED).is_empty());
    assert_eq!(commit_of(&dir, "HEAD"), before);
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    // git's message, and nothing to amend while the merge is in progress.
    assert_eq!(message(&h), "Merge branch 'topic'");
    assert!(
        h.get_by_role_and_label(Role::CheckBox, "Amend commit")
            .accesskit_node()
            .is_disabled()
    );
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress."
    );
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    assert!(!git_keeps(&dir, "MERGE_HEAD"));
    wait_for(&mut h, "the bar to go", |h| !has(h, Role::Button, "Abort"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cherry_pick_with_conflicts_is_aborted_skipped_and_continued() {
    let dir = make_clash_repo("op-pick-conflict");
    let ours = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    let pick = |h: &mut Harness<'_, GitExtApp>, solve: &str| {
        pick_on_row(h, "Theirs", "Cherry pick this commit...");
        click(h, Role::Button, "Cherry pick");
        wait_for_label(h, Role::Label, "Merge conflicts");
        click(h, Role::Button, solve);
        h.run();
    };
    let close_window = |h: &mut Harness<'_, GitExtApp>| {
        click(h, Role::Button, "OK");
        h.run();
        assert_eq!(
            label_with(h, "in progress"),
            "Cherry pick is currently in progress with merge conflicts."
        );
    };

    pick(&mut h, "No");
    close_window(&mut h);
    // Abort asks; Escape and Enter leave everything as it is.
    for key in [Key::Escape, Key::Enter] {
        click(&mut h, Role::Button, "Abort");
        wait_for_label(&mut h, Role::Button, "Abort the cherry-pick");
        h.run();
        h.key_press(key);
        h.run();
        assert!(!has(&h, Role::Button, "Abort the cherry-pick"));
        assert!(git_keeps(&dir, "CHERRY_PICK_HEAD"));
    }
    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort the cherry-pick");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "CHERRY_PICK_HEAD"));
    assert_eq!(commit_of(&dir, "HEAD"), ours);
    assert_eq!(run(&dir, &["status", "--porcelain", "-uno"]), "");

    pick(&mut h, "No");
    close_window(&mut h);
    click(&mut h, Role::Button, "Skip");
    click(&mut h, Role::Button, "Skip commit");
    wait_op(&mut h, "the skip", || !git_keeps(&dir, "CHERRY_PICK_HEAD"));
    assert_eq!(commit_of(&dir, "HEAD"), ours);
    assert_eq!(run(&dir, &["status", "--porcelain", "-uno"]), "");

    pick(&mut h, "Yes");
    // A cherry-pick names the picked commit.
    let other = run(&dir, &["rev-parse", "--short", "other"]);
    click(&mut h, Role::Button, &format!("Choose theirs ({other})"));
    label_with(&mut h, "Do you want to continue the cherry-pick now?");
    click(&mut h, Role::Button, "Yes");
    wait_op(&mut h, "the continue", || {
        !git_keeps(&dir, "CHERRY_PICK_HEAD") && head_subject(&dir) == "Theirs"
    });
    assert_eq!(commit_of(&dir, "HEAD^"), ours);
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn staged_work_from_before_a_revert_is_not_thrown_away_by_abort() {
    let dir = make_commit_repo("op-staged-before");
    edit_a(&dir, "first", "First edit");
    edit_a(&dir, "second", "Second edit");
    std::fs::write(dir.join("s.txt"), "mine\n").unwrap();
    run(&dir, &["add", "s.txt"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "First edit", "Revert this commit...");
    click(&mut h, Role::CheckBox, "Automatically create a commit");
    click(&mut h, Role::Button, "Revert this commit");
    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    click(&mut h, Role::Button, "No");
    click(&mut h, Role::Button, "OK");
    h.run();
    let kept = || git_keeps(&dir, "REVERT_HEAD") && staged_names(&dir).contains(&"A\ts.txt".into());
    assert!(kept());

    click(&mut h, Role::Button, "Abort");
    let text = label_with(&mut h, "staged changes before this revert");
    assert!(text.contains("\n  s.txt"), "{text}");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(kept(), "Cancel is the default");
    assert!(!has(&h, Role::Button, "End and keep everything"));

    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort and discard…");
    let text = label_with(&mut h, "are lost for good");
    assert!(text.contains("\n  s.txt"), "{text}");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(kept(), "Cancel is the default here too");

    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "End and keep everything");
    wait_op(&mut h, "the end", || !git_keeps(&dir, "REVERT_HEAD"));
    assert!(staged_names(&dir).contains(&"A\ts.txt".into()));
    assert_eq!(read_file_of(&dir, "s.txt"), "mine\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_cherry_picked_and_reverted_from_the_grid() {
    let dir = make_topic_repo("op-pick");
    run(&dir, &["branch", "old", "main~1"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Cherry pick this commit...");
    click(
        &mut h,
        Role::CheckBox,
        "Add commit reference to commit message",
    );
    click(&mut h, Role::Button, "Cherry pick");
    wait_op(&mut h, "the pick", || head_subject(&dir) == "Topic file");
    assert!(run(&dir, &["log", "-1", "--format=%B"]).contains("cherry picked from commit"));
    assert_eq!(read_file_of(&dir, "t.txt"), "t\n");
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::Button, "Cherry pick")
    });

    pick_on_row(&mut h, "Main change", "Revert this commit...");
    wait_for_label(&mut h, Role::Button, "Revert this commit");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(head_subject(&dir), "Topic file");
    pick_on_row(&mut h, "Main change", "Revert this commit...");
    click(&mut h, Role::Button, "Revert this commit");
    wait_op(&mut h, "the revert", || {
        head_subject(&dir) == "Revert \"Main change\""
    });
    assert!(!dir.join("m.txt").exists());

    // Without a commit: the commit dialog has it, prefilled.
    pick_on_row(&mut h, "Topic change", "Cherry pick this commit...");
    click(&mut h, Role::CheckBox, "Automatically create a commit");
    click(&mut h, Role::Button, "Cherry pick");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the files", |h| files(h, STAGED) == ["a.txt"]);
    assert!(message(&h).starts_with("Topic change"), "{}", message(&h));
    assert_eq!(head_subject(&dir), "Revert \"Main change\"");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_commit_is_cherry_picked_against_the_chosen_parent() {
    let dir = make_topic_repo("op-pick-merge");
    run(&dir, &["branch", "old", "main~1"]);
    run(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "The merge", "topic"],
    );
    run(&dir, &["checkout", "-q", "old"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "The merge", "Cherry pick this commit...");
    wait_for_label(
        &mut h,
        Role::Label,
        "This commit is a merge, select parent:",
    );
    click(&mut h, Role::Button, "Cherry pick");
    wait_op(&mut h, "the pick", || head_subject(&dir) == "The merge");
    // Against the first parent: what `topic` brought.
    assert_eq!(
        run(&dir, &["diff", "--name-only", "HEAD^", "HEAD"]),
        "a.txt\nt.txt"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_bar_wraps_its_buttons_in_a_narrow_window_and_leaves_the_selected_row_in_view() {
    let dir = make_clash_repo("op-bar-narrow");
    for i in 0..12 {
        commit_file(&dir, "more.txt", &format!("{i}\n"), &format!("More {i}"));
    }
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(600.0, 640.0));
    h.run();
    let rect = |h: &Harness<'_, GitExtApp>, role, label: &str| {
        h.get_by_role_and_label(role, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    // The lowest row that is wholly in the grid, above the tabs.
    let tabs = h
        .get_by_label("File tree")
        .accesskit_node()
        .bounding_box()
        .unwrap()
        .y0;
    let subject = (0..12)
        .rev()
        .map(|i| format!("More {i}"))
        .take_while(|label| {
            h.query_by_role_and_label(Role::ListItem, label)
                .and_then(|node| node.accesskit_node().bounding_box())
                .is_some_and(|row| row.y1 <= tabs)
        })
        .last()
        .unwrap();
    click(&mut h, Role::ListItem, &subject);
    h.run();
    run_conflicting(&dir, &["merge", "other"]);
    h.state_mut().reload_windows();
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::Button, "Abort");
    // The button comes from the status: the rows are read again beside it.
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    let row = rect(&h, Role::ListItem, &subject);
    let tabs = h
        .get_by_label("File tree")
        .accesskit_node()
        .bounding_box()
        .unwrap()
        .y0;
    assert!(row.y1 <= tabs, "{row:?} {tabs}");
    let headline = rect(
        &h,
        Role::Label,
        "Merge is currently in progress with merge conflicts.",
    );
    let abort = rect(&h, Role::Button, "Abort");
    assert!(abort.y0 >= headline.y1, "{headline:?} {abort:?}");
    assert!(abort.x1 <= 600.0, "{abort:?}");
}

#[test]
fn a_merge_with_an_autostash_says_that_committing_applies_it() {
    let dir = make_clash_repo("op-autostash-merge");
    std::fs::write(dir.join("gone.txt"), "dirty\n").unwrap();
    run_conflicting(&dir, &["merge", "--autostash", "other"]);
    let mut h = open_ops(&dir);
    label_with(&mut h, "committing the merge applies them again");
    assert!(!has(&h, Role::Button, "Save to stash list"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_open_commit_dialog_takes_the_message_of_what_git_leaves_to_commit() {
    let dir = make_commit_repo("op-prefill");
    edit_a(&dir, "first", "First edit");
    let mut h = open_ops(&dir);
    open_commit_dialog_without_files(&mut h);
    h.run();
    assert_eq!(message(&h), "");
    let reread = |h: &mut Harness<'_, GitExtApp>, args: &[&str], file: &str| {
        run(&dir, args);
        // F5 in the dialog's window.
        h.state_mut().reload_windows();
        let file = file.to_owned();
        wait_for(h, "the files", move |h| files(h, STAGED) == [file.clone()]);
        h.run();
    };
    reread(&mut h, &["revert", "--no-commit", "HEAD"], "a.txt");
    assert!(
        message(&h).starts_with("Revert \"First edit\""),
        "{}",
        message(&h)
    );

    // What was typed stays when git has another message ready.
    type_message(&mut h, "mine");
    run(&dir, &["revert", "--abort"]);
    edit_a(&dir, "second", "Second edit");
    reread(&mut h, &["revert", "--no-commit", "HEAD"], "a.txt");
    assert_eq!(message(&h), "mine");
    let _ = std::fs::remove_dir_all(dir);
}

/// git lets all of these through, from a rebase or a merge started in a terminal too.
#[test]
fn nothing_else_is_checked_out_while_an_operation_is_in_progress() {
    let dir = make_rebase_repo("rb-no-checkout");
    run(&dir, &["branch", "-q", "other", "main~1"]);
    run(&dir, &["tag", "base", "main~1"]);
    let stop = "sequence.editor=sed -i '1i break'";
    run(&dir, &["-c", stop, "rebase", "-q", "-i", "main"]);
    let head = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    let refused = |h: &mut Harness<'_, GitExtApp>, operation: &str| {
        let text = close_message(h);
        assert!(
            text.starts_with(&format!("A {operation} is in progress")),
            "{text}"
        );
        assert!(text.contains("Continue or Abort in the bar"), "{text}");
        h.run();
        if has(h, Role::Button, "Close") {
            click(h, Role::Button, "Close");
        }
        h.run();
    };

    double_click(&mut h, (Role::TreeItem, "refs/heads/other"));
    refused(&mut h, "rebase");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "new");
    click(&mut h, Role::Button, "Create branch");
    refused(&mut h, "rebase");
    click(&mut h, Role::TreeItem, "Tags");
    let item = "Checkout tag revision...";
    pick_from_menu(&mut h, Role::TreeItem, "refs/tags/base", item);
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.run();
    click(&mut h, Role::Button, "Checkout");
    refused(&mut h, "rebase");
    assert_eq!(head_branch(&dir), "HEAD");
    assert_eq!(commit_of(&dir, "HEAD"), head);
    assert_eq!(branches(&dir), ["main", "other", "topic"]);

    // A merge without a conflict: git would drop it.
    run(&dir, &["rebase", "--abort"]);
    run(&dir, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    double_click(&mut h, (Role::TreeItem, "refs/heads/other"));
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.run();
    click(&mut h, Role::Button, "Checkout");
    refused(&mut h, "merge");
    assert_eq!(head_branch(&dir), "topic");
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    let _ = std::fs::remove_dir_all(dir);
}
