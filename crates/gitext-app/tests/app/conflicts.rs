//! The "Resolve merge conflicts" dialog and merge tools.

use egui::{Key, Role, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::support::*;

#[test]
fn a_failed_first_read_closes_the_conflicts_dialog() {
    let dir = make_clash_repo("op-conflict-broken");
    let mut h = open_ops(&dir);
    std::fs::write(dir.join(".git/index"), "no index").unwrap();
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Solve merge conflicts...");
    wait_for_label(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "OK");
    wait_until(&mut h, "no dialog", |app| !app.is_operation_busy());
    h.run();
    assert!(!has(&h, Role::Label, "Reading the conflicts…"));
    assert!(!has(&h, Role::Label, "Resolve merge conflicts"));
}

#[test]
fn the_conflicts_dialog_fits_a_narrow_window_with_level_buttons() {
    let dir = make_clash_repo("op-conflict-narrow");
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(708.0, 573.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Solve merge conflicts...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    let rect = |label: &str| {
        h.get_by_role_and_label(Role::Button, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    // The other "Close" is the cross in the caption.
    let close = h
        .get_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap())
        .max_by(|a, b| a.y0.total_cmp(&b.y0))
        .unwrap();
    assert!(close.x1 <= 708.0, "{close:?}");
    for label in ["Mark as solved", "Rescan merge conflicts", "Abort merge"] {
        let other = rect(label);
        assert!(
            (other.y0 - close.y0).abs() < 0.5,
            "{label}: {other:?} {close:?}"
        );
        assert!(
            (other.y1 - close.y1).abs() < 0.5,
            "{label}: {other:?} {close:?}"
        );
    }
}

#[test]
fn a_conflicted_merge_is_solved_in_the_conflicts_dialog_and_committed() {
    const EDITED: &str = "'a.txt' was changed since git wrote the conflict. Your changes to it \
                          are lost if you go on.";
    let dir = make_clash_repo("op-conflict");
    let mut h = open_ops(&dir);
    right_click(&mut h, tree_item("refs/heads/other"));
    click(&mut h, Role::MenuItem, "Merge into current branch...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    click(&mut h, Role::Button, "Merge");
    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    h.get_by_label("ours (main): a.txt");
    h.get_by_label("theirs (other): a.txt");
    h.get_by_label("base: a.txt");

    // Saving a version does not touch the conflict.
    click(&mut h, Role::Button, "Save version as...");
    wait_for_label(&mut h, Role::TextInput, "File, relative to the work tree");
    click(&mut h, Role::Button, "Save");
    wait_op(&mut h, "the copy", || dir.join("a.txt.ours").exists());
    assert_eq!(read_file_of(&dir, "a.txt.ours"), "ours\ntwo\nthree\n");

    // A partly resolved file is only overwritten, or marked as solved, with a yes.
    std::fs::write(
        dir.join("a.txt"),
        "half done\n<<<<<<< HEAD\nours\n=======\n",
    )
    .unwrap();
    click(&mut h, Role::Button, "Choose ours (main)");
    wait_for_label(&mut h, Role::Label, EDITED);
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(!has(&h, Role::Label, EDITED), "Cancel is the default");
    assert!(read_file_of(&dir, "a.txt").starts_with("half done"));
    click(&mut h, Role::Button, "Mark as solved");
    wait_for_label(
        &mut h,
        Role::Label,
        "'a.txt' still contains conflict markers. Mark it as solved anyway?",
    );
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(run(&dir, &["ls-files", "-u"]).contains("a.txt"));

    // Escape closes the dialog and changes nothing; the bar leads back.
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::ListItem, "a.txt"));
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress with merge conflicts."
    );
    assert!(!has(&h, Role::Button, "Continue"));
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");

    click(&mut h, Role::Button, "Choose theirs (other)");
    wait_for_label(&mut h, Role::Label, EDITED);
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the message", |h| {
        message(h) == "Merge branch 'other'"
    });
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    assert!(!dir.join(".git/gitextrust-check").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_tool_solves_the_conflict_and_the_bar_continues_the_merge() {
    let dir = make_clash_repo("op-mergetool");
    for (key, value) in [
        ("merge.tool", "fake"),
        ("mergetool.fake.cmd", "printf 'merged\\n' > \"$MERGED\""),
        ("mergetool.fake.trustExitCode", "true"),
        ("mergetool.keepBackup", "false"),
    ] {
        run(&dir, &["config", key, value]);
    }
    // Started elsewhere.
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    click(&mut h, Role::Button, "Open in fake");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    assert_eq!(read_file_of(&dir, "a.txt"), "merged\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress."
    );
    click(&mut h, Role::Button, "Continue");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the message", |h| {
        message(h) == "Merge branch 'other'"
    });
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_deleted_on_one_side_is_deleted_or_kept_without_a_needless_question() {
    let dir = make_commit_repo("op-modify-delete");
    run(&dir, &["checkout", "-q", "-b", "other"]);
    commit_file(&dir, "gone.txt", "changed\n", "Theirs keeps");
    commit_file(&dir, "a.txt", "theirs\ntwo\nthree\n", "Theirs edits");
    run(&dir, &["checkout", "-q", "main"]);
    run(&dir, &["rm", "-q", "gone.txt"]);
    run(&dir, &["rm", "-q", "a.txt"]);
    run(&dir, &["commit", "-q", "-m", "Ours deletes"]);
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    h.get_by_label("ours (main): deleted");
    // The file is the one git left there: it is deleted, or kept, without a question.
    click(&mut h, Role::Button, "Delete file");
    wait_for(&mut h, "one file left", |h| {
        !has(h, Role::ListItem, "a.txt")
    });
    h.run();
    assert!(!dir.join("a.txt").exists());
    click(&mut h, Role::Button, "Keep modified, theirs (other)");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    assert_eq!(read_file_of(&dir, "gone.txt"), "changed\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    let _ = std::fs::remove_dir_all(dir);
}
