//! Bisect, the reflog window, archive, format patch, apply patch and view patch file.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// Commands, then `item`.
fn command(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Commands");
    click(h, Role::MenuItem, item);
}

/// Select the row `first` and, with Ctrl, the row `second`.
fn select_two(h: &mut Harness<'_, GitExtApp>, first: &str, second: &str) {
    row(h, first).click();
    h.run();
    row(h, second).click_modifiers(Modifiers::COMMAND);
    h.run();
}

fn entry_disabled(h: &Harness<'_, GitExtApp>, item: &str) -> bool {
    h.get_by_role_and_label(Role::MenuItem, item)
        .accesskit_node()
        .is_disabled()
}

fn head(dir: &Path) -> String {
    commit_of(dir, "HEAD")
}

/// A folder for what a test writes, outside the repository.
fn out_dir(name: &str) -> PathBuf {
    temp_dir(&format!("{name}-out"))
}

/// The files of a tar archive.
fn tar_list(file: &Path) -> Vec<String> {
    let out = Command::new("tar").arg("-tf").arg(file).output().unwrap();
    assert!(out.status.success(), "{}", file.display());
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

/// `bug.txt` turns bad in "Step 4" of "Base", "Step 1" to "Step 7".
fn make_bug_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    for step in 1..=7 {
        let bug = if step < 4 { "fine" } else { "bug" };
        let text = format!("{bug} {step}\n");
        commit_file(&dir, "bug.txt", &text, &format!("Step {step}"));
    }
    dir
}

#[test]
fn a_bisect_runs_to_the_first_bad_commit() {
    const RANGE: &str = "Mark selected revisions as start bisect range?";
    let dir = make_bug_repo("tool-bisect");
    let tip = head(&dir);
    let first_bad = commit_of(&dir, "main~3");
    let mut h = open_ops(&dir);
    select_two(&mut h, "Step 7", "Base");

    command(&mut h, "Bisect...");
    click(&mut h, Role::Button, "Start bisect");
    wait_for_label(&mut h, Role::Label, RANGE);
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!git_keeps(&dir, "BISECT_START"), "cancelled: nothing");
    assert!(has(&h, Role::Button, "Start bisect"), "the dialog stays");

    click(&mut h, Role::Button, "Start bisect");
    wait_for_label(&mut h, Role::Label, RANGE);
    click(&mut h, Role::Button, "Yes");
    wait_op(&mut h, "the start", || head(&dir) != tip);
    assert!(git_keeps(&dir, "BISECT_START"));
    label_with(&mut h, "revisions left to test");

    for _ in 0..4 {
        if label_containing(&h, "first bad commit").is_some() {
            break;
        }
        let before = head(&dir);
        let log = read_file_of(&dir, ".git/BISECT_LOG");
        let mark = if read_file_of(&dir, "bug.txt").starts_with("bug") {
            "Mark current revision bad"
        } else {
            "Mark current revision good"
        };
        if !has(&h, Role::Button, mark) {
            click(&mut h, Role::Button, "Bisect...");
        }
        wait_for(&mut h, "the buttons", |h| {
            h.query_by_role_and_label(Role::Button, mark)
                .is_some_and(|b| !b.accesskit_node().is_disabled())
        });
        click(&mut h, Role::Button, mark);
        wait_op(&mut h, "the mark", || {
            read_file_of(&dir, ".git/BISECT_LOG") != log
        });
        wait_for(&mut h, "the state", |h| {
            head(&dir) != before || label_containing(h, "first bad commit").is_some()
        });
    }
    let found = label_with(&mut h, "first bad commit");
    assert!(found.contains(&first_bad[..10]), "{found}");

    click(&mut h, Role::Button, "Go to commit");
    wait_for(&mut h, "the commit", |h| selected_subject(h) == "Step 4");

    // The grid's menu has the marks while the bisect runs, and only then.
    right_click(&mut h, (Role::ListItem, "Step 2"));
    wait_for_label(&mut h, Role::MenuItem, "Mark revision as bad");
    for item in ["Mark revision as good", "Skip revision", "Stop bisect"] {
        assert!(has(&h, Role::MenuItem, item), "{item}");
    }
    h.run();
    h.key_press(Key::Escape);
    h.run();

    click(&mut h, Role::Button, "Stop bisect");
    wait_op(&mut h, "the reset", || !git_keeps(&dir, "BISECT_START"));
    assert_eq!(head(&dir), tip);
    wait_for(&mut h, "the bar to go", |h| {
        !has(h, Role::Button, "Stop bisect")
    });
    right_click(&mut h, (Role::ListItem, "Step 2"));
    wait_for_label(&mut h, Role::MenuItem, "Archive this commit...");
    assert!(!has(&h, Role::MenuItem, "Mark revision as bad"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_grid_menu_marks_the_clicked_revision() {
    let dir = make_bug_repo("tool-bisect-menu");
    let marked = commit_of(&dir, "main~1");
    run(&dir, &["bisect", "start"]);
    let mut h = open_ops(&dir);
    label_with(&mut h, "Mark a bad and a good revision");
    pick_on_row(&mut h, "Step 6", "Mark revision as bad");
    wait_op(&mut h, "the mark", || {
        read_file_of(&dir, ".git/BISECT_LOG").contains(&marked)
    });
    pick_on_row(&mut h, "Step 1", "Mark revision as good");
    wait_op(&mut h, "a commit to test", || head(&dir) != marked);
    label_with(&mut h, "left to test");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_reflog_resets_the_branch_and_goes_to_commits() {
    const HARD: &str = "Hard: reset working directory and index\n(discard ALL local changes, even \
                        uncommitted changes)";
    const DIRTY: &str = "Warning: you've got changes in your working directory";
    let dir = make_commit_repo("tool-reflog");
    commit_file(&dir, "s.txt", "s\n", "Second");
    commit_file(&dir, "t.txt", "t\n", "Third");
    std::fs::write(dir.join("a.txt"), "uncommitted\n").unwrap();
    let tip = head(&dir);
    let second = commit_of(&dir, "HEAD~1");
    let mut h = open_ops(&dir);

    command(&mut h, "Show reflog...");
    wait_for_label(&mut h, Role::ListItem, "HEAD@{0} commit: Third");
    label_with(&mut h, DIRTY);
    let entry = (Role::ListItem, "HEAD@{1} commit: Second");
    right_click(&mut h, entry);
    click(
        &mut h,
        Role::MenuItem,
        "Reset current branch to this commit...",
    );
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(head(&dir), tip, "cancelled: nothing");
    assert_eq!(read_file_of(&dir, "a.txt"), "uncommitted\n");
    assert!(has(&h, entry.0, entry.1), "the reflog stays");

    right_click(&mut h, entry);
    click(
        &mut h,
        Role::MenuItem,
        "Reset current branch to this commit...",
    );
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    click(&mut h, Role::RadioButton, HARD);
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset hard");
    wait_op(&mut h, "the reset", || head(&dir) == second);
    // The reset says where the branch was.
    click(&mut h, Role::Button, "OK");
    // What happened meanwhile is in the list at once.
    let reset = format!("HEAD@{{0}} reset: moving to {second}");
    wait_for_label(&mut h, Role::ListItem, &reset);
    h.run();

    double_click(&mut h, (Role::ListItem, "HEAD@{3} commit (initial): Base"));
    wait_for(&mut h, "the commit", |h| selected_subject(h) == "Base");
    assert!(!has(&h, Role::ListItem, &reset), "closed");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_branch_is_created_from_the_reflog() {
    let dir = make_commit_repo("tool-reflog-branch");
    commit_file(&dir, "s.txt", "s\n", "Second");
    let base = commit_of(&dir, "HEAD~1");
    let mut h = open_ops(&dir);
    command(&mut h, "Show reflog...");
    right_click(&mut h, (Role::ListItem, "HEAD@{1} commit (initial): Base"));
    click(&mut h, Role::MenuItem, "Create a branch on this commit...");
    replace_text(&mut h, "Branch name", "from-reflog");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the branch", |_| {
        dir.join(".git/refs/heads/from-reflog").exists()
    });
    assert_eq!(commit_of(&dir, "from-reflog"), base);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_archive_holds_the_chosen_revision_and_replaces_only_with_a_yes() {
    let dir = make_commit_repo("tool-archive");
    commit_file(&dir, "s.txt", "s\n", "Second");
    commit_file(&dir, "t.txt", "t\n", "Third");
    let out = out_dir("tool-archive");
    let all = out.join("all.tar");
    let changed = out.join("changed.tar");
    let mut h = open_ops(&dir);

    pick_on_row(&mut h, "Second", "Archive this commit...");
    wait_for_label(&mut h, Role::Label, "This revision will be archived:");
    click(&mut h, Role::RadioButton, "tar");
    click(&mut h, Role::Button, "Save as...");
    replace_text(&mut h, "File:", all.to_str().unwrap());
    // Never anywhere else: the box starts beside the repository.
    assert_eq!(value_of(&h, "File:"), all.to_str().unwrap());
    click(&mut h, Role::Button, "Save");
    wait_op(&mut h, "the archive", || all.exists());
    assert_eq!(tar_list(&all), ["a.txt", "gone.txt", "noeol.txt", "s.txt"]);
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::Button, "Save as...")
    });

    // Two selected revisions: only what changed since the other one.
    select_two(&mut h, "Base", "Third");
    command(&mut h, "Archive revision...");
    click(&mut h, Role::RadioButton, "tar");
    std::fs::write(&changed, "kept").unwrap();
    click(&mut h, Role::Button, "Save as...");
    replace_text(&mut h, "File:", changed.to_str().unwrap());
    assert_eq!(value_of(&h, "File:"), changed.to_str().unwrap());
    click(&mut h, Role::Button, "Save");
    let question = format!("{} already exists. Replace it?", changed.display());
    wait_for_label(&mut h, Role::Label, &question);
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::Label, &question));
    assert_eq!(std::fs::read(&changed).unwrap(), b"kept");
    click(&mut h, Role::Button, "Save");
    wait_for_label(&mut h, Role::Label, &question);
    click(&mut h, Role::Button, "Replace");
    wait_op(&mut h, "the archive", || {
        std::fs::read(&changed).unwrap() != b"kept"
    });
    assert_eq!(tar_list(&changed), ["s.txt", "t.txt"]);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(out);
}

/// An artificial row picked along with a commit is nothing to compare with.
#[test]
fn an_artificial_row_is_no_base_of_an_archive() {
    const SINCE: &str = "Take the files that have changed from the revision above to this one and \
                         archive only those";
    let dir = make_commit_repo("tool-archive-artificial");
    commit_file(&dir, "s.txt", "s\n", "Second");
    let out = out_dir("tool-archive-artificial");
    let file = out.join("second.tar");
    let mut h = open_ops(&dir);
    select_two(&mut h, WORK_TREE_ROW, "Second");
    pick_on_row(&mut h, "Second", "Archive this commit...");
    wait_for_label(&mut h, Role::Label, "This revision will be archived:");
    assert_eq!(
        h.get_by_role_and_label(Role::CheckBox, SINCE)
            .accesskit_node()
            .toggled(),
        Some(egui::accesskit::Toggled::False)
    );
    click(&mut h, Role::RadioButton, "tar");
    click(&mut h, Role::Button, "Save as...");
    replace_text(&mut h, "File:", file.to_str().unwrap());
    assert_eq!(value_of(&h, "File:"), file.to_str().unwrap());
    click(&mut h, Role::Button, "Save");
    wait_op(&mut h, "the archive", || file.exists());
    assert_eq!(tar_list(&file), ["a.txt", "gone.txt", "noeol.txt", "s.txt"]);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn formatted_patches_apply_in_another_repository() {
    let dir = make_commit_repo("tool-format");
    let other = temp_path("tool-format-clone");
    let _ = std::fs::remove_dir_all(&other);
    run(&dir, &["clone", "-q", ".", other.to_str().unwrap()]);
    for (key, value) in [
        ("user.name", "Ada Lovelace"),
        ("user.email", "ada@example.com"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        run(&other, &["config", key, value]);
    }
    commit_file(&dir, "s.txt", "s\n", "Add s");
    commit_file(&dir, "a.txt", "new\ntwo\nthree\n", "Change a");
    let out = out_dir("tool-format");
    let first = out.join("0001-Add-s.patch");
    let second = out.join("0002-Change-a.patch");
    let mut h = open_ops(&dir);
    select_two(&mut h, "Change a", "Add s");
    command(&mut h, "Format patch...");
    wait_for_label(&mut h, Role::Label, "Current branch: main");
    click(&mut h, Role::Button, "Create patch(es)");
    wait_for_label(&mut h, Role::Label, "You need to enter an output path.");
    click(&mut h, Role::Button, "OK");
    replace_text(&mut h, "Patch:", out.to_str().unwrap());
    click(&mut h, Role::Button, "Create patch(es)");
    wait_until(&mut h, "the patches", |_| second.exists());
    wait_for_label(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::Button, "Create patch(es)")
    });
    assert!(first.exists());

    // Files of the same name are only replaced with a yes.
    std::fs::write(&first, "mine").unwrap();
    command(&mut h, "Format patch...");
    click(&mut h, Role::Button, "Create patch(es)");
    wait_for_label(&mut h, Role::Button, "Replace");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(std::fs::read(&first).unwrap(), b"mine");
    click(&mut h, Role::Button, "Create patch(es)");
    click(&mut h, Role::Button, "Replace");
    wait_until(&mut h, "the patch", |_| {
        std::fs::read(&first).unwrap() != b"mine"
    });
    drop(h);

    let mut h = open_ops(&other);
    command(&mut h, "Apply patch...");
    click(&mut h, Role::Button, "Apply patch");
    wait_for_label(&mut h, Role::Label, "Please select a patch to apply");
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::RadioButton, "Patch directory");
    replace_text(&mut h, "Folder:", out.to_str().unwrap());
    click(&mut h, Role::Button, "Apply patch");
    wait_op(&mut h, "the patches", || head_subject(&other) == "Change a");
    assert_eq!(
        run(&other, &["log", "-1", "--format=%s", "HEAD~1"]),
        "Add s"
    );
    assert_eq!(read_file_of(&other, "s.txt"), "s\n");
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::Button, "Apply patch")
    });
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(other);
    let _ = std::fs::remove_dir_all(out);
}

#[test]
fn a_plain_diff_is_applied_to_the_work_tree() {
    let dir = make_commit_repo("tool-diff");
    let out = out_dir("tool-diff");
    let patch = out.join("change.diff");
    std::fs::write(dir.join("a.txt"), "new\ntwo\nthree\n").unwrap();
    let mut diff = run(&dir, &["diff"]);
    diff.push('\n');
    std::fs::write(&patch, diff).unwrap();
    run(&dir, &["checkout", "-q", "a.txt"]);
    let before = head(&dir);
    let mut h = open_ops(&dir);
    command(&mut h, "Apply patch...");
    replace_text(&mut h, "File:", patch.to_str().unwrap());
    click(&mut h, Role::Button, "Apply patch");
    wait_op(&mut h, "the diff", || {
        read_file_of(&dir, "a.txt") == "new\ntwo\nthree\n"
    });
    assert_eq!(head(&dir), before);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(out);
}

/// A `main` and the mail patch of "Theirs", which clashes with it.
fn clash_patch(name: &str) -> (PathBuf, PathBuf) {
    let dir = make_clash_repo(name);
    let out = out_dir(name);
    let folder = out.to_str().unwrap();
    run(&dir, &["format-patch", "-q", "-1", "other", "-o", folder]);
    (dir, out.join("0001-Theirs.patch"))
}

/// Apply `patch` in the dialog, which then shows the conflict.
fn stop_at_conflict(h: &mut Harness<'_, GitExtApp>, patch: &Path) {
    command(h, "Apply patch...");
    replace_text(h, "File:", patch.to_str().unwrap());
    click(h, Role::Button, "Apply patch");
    // git failed, so its window stays.
    wait_for_label(h, Role::Button, "OK");
    click(h, Role::Button, "OK");
    wait_for_label(h, Role::Label, "There are unresolved merge conflicts");
    wait_for_label(h, Role::ListItem, "Next [PATCH] Theirs");
    h.run();
}

#[test]
fn an_am_conflict_is_solved_in_the_conflicts_dialog_and_continued() {
    let (dir, patch) = clash_patch("tool-am-continue");
    let before = head(&dir);
    let mut h = open_ops(&dir);
    stop_at_conflict(&mut h, &patch);
    assert!(git_keeps(&dir, "rebase-apply"));
    assert!(button_disabled(&h, "Conflicts resolved"));
    click(&mut h, Role::Button, "Solve conflicts");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    let theirs = h
        .get_all_by_role(Role::Button)
        .filter_map(|n| n.accesskit_node().label())
        .find(|label| label.starts_with("Choose theirs"))
        .expect("a button for their side");
    click(&mut h, Role::Button, &theirs);
    label_with(&mut h, "Do you want to go on applying the patches?");
    click(&mut h, Role::Button, "Yes");
    wait_op(&mut h, "the commit", || head(&dir) != before);
    assert_eq!(head_subject(&dir), "Theirs");
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    assert!(!git_keeps(&dir, "rebase-apply"));
    wait_for(&mut h, "nothing in progress", |h| {
        has(h, Role::Button, "Apply patch") && !has(h, Role::ListItem, "Next [PATCH] Theirs")
    });
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(patch.parent().unwrap());
}

#[test]
fn a_patch_of_an_am_is_skipped_only_with_a_yes() {
    let (dir, patch) = clash_patch("tool-am-skip");
    let before = head(&dir);
    let mut h = open_ops(&dir);
    stop_at_conflict(&mut h, &patch);
    std::fs::write(dir.join("added.txt"), "added\n").unwrap();
    run(&dir, &["add", "added.txt"]);
    click(&mut h, Role::Button, "Skip patch");
    let text = label_with(&mut h, "The patch is left out.");
    assert!(text.contains("git add"), "{text}");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(git_keeps(&dir, "rebase-apply"), "cancelled: nothing");
    assert!(dir.join("added.txt").exists());

    click(&mut h, Role::Button, "Skip patch");
    click(&mut h, Role::Button, "Skip the patch");
    wait_op(&mut h, "the skip", || !git_keeps(&dir, "rebase-apply"));
    assert_eq!(head(&dir), before);
    assert_eq!(read_file_of(&dir, "a.txt"), "ours\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(patch.parent().unwrap());
}

#[test]
fn an_am_is_aborted_from_the_bar_only_with_a_yes() {
    let (dir, patch) = clash_patch("tool-am-abort");
    let before = head(&dir);
    let mut h = open_ops(&dir);
    stop_at_conflict(&mut h, &patch);
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::Button, "Skip patch"), "the dialog is closed");
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Patch is currently in progress with merge conflicts (step 1 of 1)."
    );
    assert!(!has(&h, Role::Button, "End and keep..."));
    assert!(!has(&h, Role::Button, "Continue"));
    click(&mut h, Role::Button, "Abort");
    label_with(&mut h, "are deleted");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(git_keeps(&dir, "rebase-apply"), "cancelled: nothing");

    // The bar leads to the dialog as well.
    click(&mut h, Role::Button, "Apply patch...");
    wait_for_label(&mut h, Role::ListItem, "Next [PATCH] Theirs");
    h.run();
    h.key_press(Key::Escape);
    h.run();

    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort the patch");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "rebase-apply"));
    assert_eq!(head(&dir), before);
    assert_eq!(read_file_of(&dir, "a.txt"), "ours\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(patch.parent().unwrap());
}

#[test]
fn a_patch_file_is_shown_with_its_files() {
    let (dir, patch) = clash_patch("tool-view-patch");
    let mut h = open_ops(&dir);
    command(&mut h, "View patch file...");
    wait_for(&mut h, "the window", |h| {
        h.state().window_titles() == ["View patch file"]
    });
    replace_text(&mut h, "Patch", patch.to_str().unwrap());
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    wait_for(&mut h, "the diff", |h| diff_line(h, "+theirs").is_some());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(patch.parent().unwrap());
}

#[test]
fn a_bare_repository_has_archive_and_patches_but_no_work_tree_tools() {
    let source = make_commit_repo("tool-bare");
    let bare = temp_path("tool-bare-git");
    let _ = std::fs::remove_dir_all(&bare);
    run(
        &source,
        &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
    );
    let mut h = open_app(&bare);
    click(&mut h, Role::Button, "Commands");
    for item in ["Bisect...", "Show reflog...", "Apply patch..."] {
        assert!(entry_disabled(&h, item), "{item}");
    }
    for item in [
        "Archive revision...",
        "Format patch...",
        "View patch file...",
    ] {
        assert!(!entry_disabled(&h, item), "{item}");
    }
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(bare);
}

#[test]
fn shift_picks_a_range_and_the_apply_dialog_adds_files() {
    let dir = make_commit_repo("tool-range");
    commit_file(&dir, "s.txt", "s\n", "Second");
    commit_file(&dir, "t.txt", "t\n", "Third");
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_ops(&dir);
    row(&h, "Third").click();
    h.run();
    row(&h, "Base").click_modifiers(Modifiers::SHIFT);
    h.run();
    command(&mut h, "Format patch...");
    let picked = "3 revisions selected (Ctrl or Shift click selects more)";
    wait_for_label(&mut h, Role::Label, picked);
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::Label, picked), "closed");

    command(&mut h, "Apply patch...");
    click(&mut h, Role::Button, "Add files");
    click(&mut h, Role::Button, "Show files");
    // The listing stays, also where windows close on success.
    wait_until(&mut h, "the listing", |app| {
        app.process_log()
            .is_some_and(|log| log.contains("add 'new.txt'"))
            && !app.is_operation_busy()
    });
    h.run();
    assert!(staged_names(&dir).is_empty(), "only listed");
    click(&mut h, Role::Button, "OK");
    let add = h
        .get_all_by_role_and_label(Role::Button, "Add files")
        .last()
        .expect("the button of the small dialog");
    add.click();
    wait_op(&mut h, "git add", || staged_names(&dir) == ["A\tnew.txt"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_long_repository_path_does_not_push_apply_patch_out_of_a_small_window() {
    let dir = make_commit_repo(&format!("apply-long{}", "-and-longer".repeat(14)));
    let mut h = open_app(&dir);
    command(&mut h, "Apply patch...");
    h.set_size(egui::vec2(480.0, 320.0));
    h.run();
    let title = h.get_by_label_contains("Apply patch (").rect();
    assert!(title.left() >= 0.0 && title.right() <= 480.0, "{title:?}");
    let close = h.get_all_by_role_and_label(Role::Button, "Close").next();
    let close = close.expect("the caption's button").rect();
    assert!(close.right() <= 480.0, "{close:?}");
    let _ = std::fs::remove_dir_all(dir);
}
