//! Linked worktrees.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// A repository with a second branch `side`, and where its work trees are proposed.
fn open_worktree_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
    let dir = make_commit_repo(name);
    run(&dir, &["branch", "side"]);
    let dir = dir.canonicalize().unwrap();
    let side = gitext_git::suggested_worktree_path(&dir, "side");
    let _ = std::fs::remove_dir_all(&side);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let h = open_configured(&conf, &dir);
    (h, dir, side)
}

fn worktrees_of(dir: &Path) -> String {
    run(dir, &["worktree", "list", "--porcelain"])
}

fn shown_work_tree(h: &Harness<'_, GitExtApp>) -> PathBuf {
    h.state().repo().unwrap().info.work_tree.clone()
}

/// Open the toolbar's list of worktrees and wait until `read` says that it is the list of now.
/// Until git has answered, it shows "Reading…" or the list read before, and the entries move
/// when the answer comes, also under a click that is on its way.
fn open_worktree_list(
    h: &mut Harness<'_, GitExtApp>,
    read: impl Fn(&Harness<'_, GitExtApp>) -> bool,
) {
    click(h, Role::Button, "Worktree list");
    wait_for(h, "the list of worktrees", |h| {
        !has(h, Role::MenuItem, "Reading…") && read(h)
    });
    h.run();
}

/// Whether the toolbar's list has an entry for the worktree at `path`.
fn lists_worktree(h: &Harness<'_, GitExtApp>, path: &Path) -> bool {
    let start = format!("{} (", path.file_name().unwrap().to_string_lossy());
    h.query_all_by_role(Role::MenuItem).any(|n| {
        n.accesskit_node()
            .label()
            .is_some_and(|l| l.starts_with(&start))
    })
}

fn open_worktrees_dialog(h: &mut Harness<'_, GitExtApp>) {
    click(h, Role::Button, "Worktrees");
    wait_for_label(h, Role::Button, "Delete selected");
    manage_settle(h);
}

/// The row of the worktree at `path` in "Existing worktrees".
fn worktree_row(h: &mut Harness<'_, GitExtApp>, path: &Path) {
    let start = format!("{}, ", path.display());
    wait_for(h, &start, |h| {
        h.query_all_by_role(Role::ListItem).any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(&start))
        })
    });
    h.query_all_by_role(Role::ListItem)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(&start))
        })
        .unwrap()
        .click();
    h.step();
    h.step();
}

#[test]
fn worktrees_are_created_for_existing_and_new_branches() {
    let (mut h, dir, side) = open_worktree_fixture("wt-create");
    open_worktrees_dialog(&mut h);
    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    assert_eq!(
        value_of(&h, "New worktree directory:"),
        side.display().to_string()
    );
    // Escape changes nothing.
    escape(&mut h);
    manage_settle(&mut h);
    assert!(!side.exists());

    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    h.run();
    assert!(focused(&h, Role::TextInput, "Checkout an existing branch:"));
    key(&mut h, Key::Enter);
    label_with(&mut h, "Do you want to switch to it?");
    assert!(worktrees_of(&dir).contains("branch refs/heads/side"));
    assert!(side.join("a.txt").exists());
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);
    assert_eq!(shown_work_tree(&h), dir);

    // `side` is taken now.
    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    label_with(&mut h, "'side' is already checked out in");
    assert!(button_disabled(&h, "Create the new worktree"));

    let fresh = gitext_git::suggested_worktree_path(&dir, "fresh");
    let _ = std::fs::remove_dir_all(&fresh);
    click(&mut h, Role::RadioButton, "Create a new branch:");
    replace_text(&mut h, "Create a new branch:", "side");
    label_with(&mut h, "A branch named 'side' already exists.");
    replace_text(&mut h, "Create a new branch:", "fresh");
    assert_eq!(
        value_of(&h, "New worktree directory:"),
        fresh.display().to_string()
    );
    click(&mut h, Role::Button, "Create the new worktree");
    label_with(&mut h, "Do you want to switch to it?");
    assert!(worktrees_of(&dir).contains("branch refs/heads/fresh"));
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the new worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == fresh) && loaded(h.state())
    });
    for path in [side, fresh, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn a_dirty_worktree_is_asked_about_twice_and_the_main_one_cannot_be_removed() {
    let (mut h, dir, side) = open_worktree_fixture("wt-delete");
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    let clean = gitext_git::suggested_worktree_path(&dir, "clean");
    let _ = std::fs::remove_dir_all(&clean);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            clean.to_str().unwrap(),
            "-b",
            "clean",
        ],
    );
    write(&side, "a.txt", "changed in the worktree\n");
    write(&side, "untracked-note.txt", "note\n");
    open_worktrees_dialog(&mut h);

    worktree_row(&mut h, &dir);
    assert!(button_disabled(&h, "Delete selected"), "main and open");
    assert!(button_disabled(&h, "Open selected"));

    worktree_row(&mut h, &clean);
    click(&mut h, Role::Button, "Delete selected");
    label_with(&mut h, "ignored files included");
    escape(&mut h);
    manage_settle(&mut h);
    assert!(clean.exists());
    click(&mut h, Role::Button, "Delete selected");
    label_with(&mut h, "ignored files included");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the clean worktree gone", |_| !clean.exists());
    manage_settle(&mut h);
    assert!(
        run(&dir, &["branch", "--list", "clean"]).contains("clean"),
        "the branch stays"
    );

    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "Delete it anyway?");
    assert!(
        text.contains("a.txt") && text.contains("untracked-note.txt"),
        "{text}"
    );
    // Cancel is what Enter does.
    h.run();
    h.key_press(Key::Enter);
    h.step();
    manage_settle(&mut h);
    assert_eq!(text_of(&side, "a.txt"), "changed in the worktree\n");
    assert!(side.join("untracked-note.txt").exists());

    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "Delete it anyway?");
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the dirty worktree gone", |_| !side.exists());
    manage_settle(&mut h);
    assert!(!worktrees_of(&dir).contains("refs/heads/side"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_toolbar_list_prunes_and_switches_worktrees() {
    let (mut h, dir, side) = open_worktree_fixture("wt-toolbar");
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    let gone = gitext_git::suggested_worktree_path(&dir, "gone");
    let _ = std::fs::remove_dir_all(&gone);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            gone.to_str().unwrap(),
            "-b",
            "gone",
        ],
    );
    std::fs::remove_dir_all(&gone).unwrap();

    open_worktree_list(&mut h, |h| lists_worktree(h, &gone));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    label_with(&mut h, &gone.display().to_string());
    click(&mut h, Role::Button, "Prune");
    wait_for(&mut h, "the pruning", |_| {
        !worktrees_of(&dir).contains("refs/heads/gone")
    });
    manage_settle(&mut h);
    assert!(worktrees_of(&dir).contains("refs/heads/side"));

    let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
    let entry = format!("{} (side)", name(&side));
    open_worktree_list(&mut h, |h| !lists_worktree(h, &gone));
    click(&mut h, Role::MenuItem, &entry);
    wait_for(&mut h, "the other worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == side) && loaded(h.state())
    });
    settle(&mut h);

    // From there, neither the open one nor the main one can be removed.
    open_worktrees_dialog(&mut h);
    worktree_row(&mut h, &side);
    assert!(button_disabled(&h, "Delete selected"));
    worktree_row(&mut h, &dir);
    assert!(button_disabled(&h, "Delete selected"));
    click(&mut h, Role::Button, "Open selected");
    label_with(&mut h, "Do you want to switch to the worktree?");
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the main worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == dir) && loaded(h.state())
    });
    for path in [side, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// Run git where it is expected to stop: a conflict, a failing `rebase --exec`.
fn git_stops(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git must be installed");
    assert!(!out.status.success(), "git {args:?} went through");
}

/// A worktree fixture with `side` checked out in the proposed folder.
fn open_side_worktree(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
    let (h, dir, side) = open_worktree_fixture(name);
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    (h, dir, side)
}

/// "Delete selected" for the worktree at `path`; the text of the first question.
fn ask_to_delete(h: &mut Harness<'_, GitExtApp>, path: &Path) -> String {
    worktree_row(h, path);
    click(h, Role::Button, "Delete selected");
    label_with(h, "Are you sure you want to delete the worktree")
}

/// No question is left and no command runs.
fn answered(h: &mut Harness<'_, GitExtApp>) {
    manage_settle(h);
    assert!(!has(h, Role::Button, "Delete") && !has(h, Role::Button, "Delete anyway"));
}

#[test]
fn a_locked_worktree_is_asked_about_and_kept_until_forced() {
    let (mut h, dir, side) = open_side_worktree("wt-locked");
    let lock = [
        "worktree",
        "lock",
        "--reason",
        "on a stick",
        side.to_str().unwrap(),
    ];
    run(&dir, &lock);
    open_worktrees_dialog(&mut h);
    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "is locked: on a stick.");
    escape(&mut h);
    answered(&mut h);
    assert!(side.join("a.txt").exists());
    assert!(worktrees_of(&dir).contains("locked on a stick"));

    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "is locked: on a stick.");
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the locked worktree gone", |_| !side.exists());
    answered(&mut h);
    assert!(!worktrees_of(&dir).contains("refs/heads/side"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_worktree_that_holds_another_one_is_not_removed() {
    let (mut h, dir, side) = open_side_worktree("wt-nested");
    let inner = side.join("inner");
    let add = [
        "worktree",
        "add",
        "-q",
        inner.to_str().unwrap(),
        "-b",
        "inner",
    ];
    run(&dir, &add);
    open_worktrees_dialog(&mut h);
    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(text.contains("holds the worktree"), "{text}");
    assert!(text.contains(&inner.display().to_string()), "{text}");
    click(&mut h, Role::Button, "OK");
    answered(&mut h);
    assert!(inner.join("a.txt").exists());
    for path in [side, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn deleting_warns_of_a_detached_head_nothing_holds_and_of_an_operation() {
    let (mut h, dir, side) = open_side_worktree("wt-warn");
    let merging = gitext_git::suggested_worktree_path(&dir, "merging");
    let _ = std::fs::remove_dir_all(&merging);
    run(&dir, &["branch", "other"]);
    let add = [
        "worktree",
        "add",
        "-q",
        merging.to_str().unwrap(),
        "-b",
        "merging",
    ];
    run(&dir, &add);
    run(&side, &["checkout", "-q", "other"]);
    commit_file(&side, "new.txt", "new\n", "Other work");
    run(
        &merging,
        &["merge", "-q", "--no-ff", "--no-commit", "other"],
    );
    // Detached at a commit `side` still holds: nothing to warn of.
    run(&side, &["checkout", "-q", "--detach", "side"]);
    open_worktrees_dialog(&mut h);
    let text = ask_to_delete(&mut h, &side);
    assert!(
        !text.contains("detached") && !text.contains("in progress"),
        "{text}"
    );
    escape(&mut h);
    answered(&mut h);

    commit_file(&side, "kept.txt", "kept\n", "Only here");
    let head = commit_of(&side, "HEAD");
    let text = ask_to_delete(&mut h, &side);
    assert!(
        text.contains(&format!("detached at {}", &head[..10])),
        "{text}"
    );
    escape(&mut h);
    answered(&mut h);
    let text = ask_to_delete(&mut h, &merging);
    assert!(text.contains("A merge is in progress there"), "{text}");
    escape(&mut h);
    answered(&mut h);
    assert!(side.exists() && merging.exists());
    for path in [side, merging, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn what_appears_after_a_question_about_a_worktree_is_asked_about_again() {
    let (mut h, dir, side) = open_side_worktree("wt-again");
    open_worktrees_dialog(&mut h);

    // A commit on a detached HEAD while the first question is up.
    run(&side, &["checkout", "-q", "--detach"]);
    let text = ask_to_delete(&mut h, &side);
    assert!(!text.contains("detached"), "{text}");
    commit_file(&side, "late.txt", "late\n", "Late");
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(text.contains("detached at"), "{text}");
    escape(&mut h);
    answered(&mut h);
    assert!(side.join("late.txt").exists());

    // A file while the list of files is up.
    write(&side, "first.txt", "1\n");
    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "Delete it anyway?");
    assert!(
        text.contains("first.txt") && !text.contains("second.txt"),
        "{text}"
    );
    write(&side, "second.txt", "2\n");
    click(&mut h, Role::Button, "Delete anyway");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(
        text.contains("first.txt") && text.contains("second.txt"),
        "{text}"
    );
    assert!(side.join("second.txt").exists() && side.join("first.txt").exists());
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the worktree gone", |_| !side.exists());
    answered(&mut h);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pruning_names_the_commits_and_operations_that_would_be_lost() {
    let (mut h, dir, side) = open_side_worktree("wt-prune");
    let rebasing = gitext_git::suggested_worktree_path(&dir, "rebasing");
    let _ = std::fs::remove_dir_all(&rebasing);
    let add = [
        "worktree",
        "add",
        "-q",
        rebasing.to_str().unwrap(),
        "-b",
        "rebasing",
    ];
    run(&dir, &add);
    commit_file(&rebasing, "r.txt", "r\n", "Rebased");
    write(&rebasing, "a.txt", "set aside\n");
    git_stops(
        &rebasing,
        &[
            "-c",
            "rebase.autostash=true",
            "rebase",
            "-q",
            "--no-ff",
            "--exec",
            "false",
            "HEAD~1",
        ],
    );
    let autostash = std::fs::read_to_string(
        dir.join(".git/worktrees")
            .join(rebasing.file_name().unwrap())
            .join("rebase-merge/autostash"),
    )
    .unwrap();
    run(&side, &["checkout", "-q", "--detach"]);
    commit_file(&side, "s.txt", "s\n", "Only here");
    let head = commit_of(&side, "HEAD");
    std::fs::remove_dir_all(&side).unwrap();
    std::fs::remove_dir_all(&rebasing).unwrap();

    open_worktree_list(&mut h, |h| lists_worktree(h, &rebasing));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    let text = label_with(&mut h, "Forget the worktrees whose folder is gone?");
    for part in [
        format!("Its HEAD is at commit {}, which no branch", &head[..10]),
        "A rebase is in progress there.".to_owned(),
        format!("autostash set aside are in commit {}", &autostash[..10]),
        "create a branch at it first".to_owned(),
    ] {
        assert!(text.contains(&part), "{part}: {text}");
    }
    escape(&mut h);
    manage_settle(&mut h);
    assert!(worktrees_of(&dir).contains(&head));

    // Another folder that goes while the question is up is asked about too.
    let late = gitext_git::suggested_worktree_path(&dir, "late");
    let _ = std::fs::remove_dir_all(&late);
    let add = [
        "worktree",
        "add",
        "-q",
        late.to_str().unwrap(),
        "-b",
        "late",
    ];
    run(&dir, &add);
    open_worktree_list(&mut h, |h| lists_worktree(h, &late));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    label_with(&mut h, "Forget the worktrees whose folder is gone?");
    std::fs::remove_dir_all(&late).unwrap();
    click(&mut h, Role::Button, "Prune");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(text.contains(&late.display().to_string()), "{text}");
    assert!(worktrees_of(&dir).contains("refs/heads/late"));
    click(&mut h, Role::Button, "Prune");
    wait_for(&mut h, "the pruning", |_| {
        !worktrees_of(&dir).contains("refs/heads/late")
    });
    manage_settle(&mut h);
    assert!(!worktrees_of(&dir).contains(&head));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_toolbar_list_says_why_it_cannot_be_read() {
    let (mut h, dir, _) = open_worktree_fixture("wt-list-error");
    run(&dir, &["config", "core.repositoryformatversion", "99"]);
    click(&mut h, Role::Button, "Worktree list");
    wait_for(&mut h, "the reason", |h| {
        h.query_all_by_role(Role::MenuItem).any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("repo version"))
        })
    });
    assert!(has(&h, Role::MenuItem, "Manage worktrees..."));
    let _ = std::fs::remove_dir_all(dir);
}
