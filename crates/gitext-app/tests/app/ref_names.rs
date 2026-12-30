//! Refs that share a short name: what is picked is what git gets. A local branch beside a
//! remote-tracking branch `alice/topic` is what "Add remote and fetch" of a pull request leaves,
//! and `pair` is a branch and a tag.

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;
use std::path::{Path, PathBuf};

use crate::support::*;

/// `main` ("Main work"), and from "Base": the branch `alice/topic` ("Local work"), the remote
/// branch `alice/topic` ("Remote work"), the branch `pair` ("Branch work") and the tag `pair`
/// ("Tag work").
fn make_pair_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    let side = |branch: &str, file: &str, subject: &str| {
        run(&dir, &["checkout", "-q", "-b", branch, "main"]);
        commit_file(&dir, file, "x\n", subject);
        run(&dir, &["checkout", "-q", "main"]);
    };
    side("tag-work", "g.txt", "Tag work");
    run(&dir, &["tag", "pair", "tag-work"]);
    run(&dir, &["branch", "-q", "-D", "tag-work"]);
    side("remote-work", "r.txt", "Remote work");
    run(&dir, &["remote", "add", "alice", "../nowhere"]);
    run(
        &dir,
        &["update-ref", "refs/remotes/alice/topic", "remote-work"],
    );
    run(&dir, &["branch", "-q", "-D", "remote-work"]);
    side("alice/topic", "l.txt", "Local work");
    side("pair", "b.txt", "Branch work");
    commit_file(&dir, "m.txt", "m\n", "Main work");
    dir
}

const LOCAL: &str = "refs/heads/alice/topic";
const REMOTE: &str = "refs/remotes/alice/topic";
const BRANCH: &str = "refs/heads/pair";
const TAG: &str = "refs/tags/pair";

/// Merge from the dialog that is open, after its "Merge branch" reads `name`; the merge commit
/// takes in `merged`.
fn merge_and_expect(h: &mut Harness<'_, GitExtApp>, dir: &Path, name: &str, merged: &str) {
    wait_for_label(h, Role::TextInput, "Merge branch");
    h.run();
    assert_eq!(value_of(h, "Merge branch"), name);
    let wanted = commit_of(dir, merged);
    click(h, Role::Button, "Merge");
    wait_op(h, "the merge", || parents(dir) == 2);
    assert_eq!(commit_of(dir, "HEAD^2"), wanted, "{name}");
}

/// Take the merge back.
fn undo_merge(h: &mut Harness<'_, GitExtApp>, dir: &Path, main: &str) {
    run(dir, &["reset", "-q", "--hard", main]);
    press(h, Modifiers::NONE, Key::F5);
    wait_op(h, "the old history", || true);
}

#[test]
fn a_commits_merge_entry_merges_the_ref_of_that_commit() {
    let dir = make_pair_repo("names-grid-merge");
    let main = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    for (subject, name, full) in [
        ("Remote work", "remotes/alice/topic", REMOTE),
        ("Local work", "alice/topic", LOCAL),
        ("Branch work", "heads/pair", BRANCH),
        ("Tag work", "tags/pair", TAG),
    ] {
        pick_on_row(&mut h, subject, "Merge into current branch...");
        merge_and_expect(&mut h, &dir, name, full);
        undo_merge(&mut h, &dir, &main);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_side_panels_merge_entry_merges_the_clicked_ref() {
    let dir = make_pair_repo("names-tree-merge");
    let main = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    for (name, full) in [
        ("remotes/alice/topic", REMOTE),
        ("alice/topic", LOCAL),
        ("heads/pair", BRANCH),
        ("tags/pair", TAG),
    ] {
        right_click(&mut h, tree_item(full));
        click(&mut h, Role::MenuItem, "Merge into current branch...");
        merge_and_expect(&mut h, &dir, name, full);
        // git's message names the ref.
        let subject = head_subject(&dir);
        assert!(subject.contains(name), "{subject}");
        undo_merge(&mut h, &dir, &main);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_merge_dialogs_list_tells_the_two_apart() {
    let dir = make_pair_repo("names-merge-list");
    // The upstream is a remote branch that a local one hides by its name.
    run(&dir, &["config", "branch.main.remote", "alice"]);
    run(&dir, &["config", "branch.main.merge", "refs/heads/topic"]);
    run(
        &dir,
        &[
            "config",
            "remote.alice.fetch",
            "+refs/heads/*:refs/remotes/alice/*",
        ],
    );
    let mut h = open_ops(&dir);
    press(&mut h, Modifiers::COMMAND, Key::M);
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    h.run();
    assert_eq!(value_of(&h, "Merge branch"), "remotes/alice/topic");
    click(&mut h, Role::Button, "Branch list");
    for name in ["alice/topic", "remotes/alice/topic", "heads/pair"] {
        h.get_by_role_and_label(Role::ListBoxOption, name);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rebasing_takes_the_picked_ref_and_the_checked_out_branch() {
    let dir = make_pair_repo("names-rebase");
    let mut h = open_ops(&dir);
    // The side panel's entry fills the dialog with the remote branch.
    right_click(&mut h, tree_item(REMOTE));
    click(
        &mut h,
        Role::MenuItem,
        "Rebase current branch on this remote branch...",
    );
    wait_for_label(&mut h, Role::TextInput, "Rebase on");
    h.run();
    assert_eq!(value_of(&h, "Rebase on"), "remotes/alice/topic");
    click(&mut h, Role::Button, "Rebase on list");
    for name in ["alice/topic", "remotes/alice/topic", "heads/pair"] {
        h.get_by_role_and_label(Role::ListBoxOption, name);
    }
    h.key_press(Key::Escape);
    h.run();
    h.key_press(Key::Escape);
    h.run();

    // Checked out beside a tag or a remote branch of its name, a branch is still just the name
    // that "To" holds, which git rebases without detaching HEAD.
    for branch in ["alice/topic", "pair"] {
        run(&dir, &["checkout", "-q", branch, "--"]);
        press(&mut h, Modifiers::NONE, Key::F5);
        wait_op(&mut h, "the checkout", || true);
        press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
        wait_for_label(&mut h, Role::TextInput, "Rebase on");
        h.run();
        click(&mut h, Role::CheckBox, "Specific range");
        assert_eq!(value_of(&h, "To"), branch);
        h.key_press(Key::Escape);
        h.run();
    }

    // Rebase `pair`, which is not checked out, onto "Main work": the branch moves, not the tag.
    run(&dir, &["checkout", "-q", "main"]);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_op(&mut h, "main", || true);
    let tag = commit_of(&dir, TAG);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    wait_for_label(&mut h, Role::TextInput, "Rebase on");
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::CheckBox, "Specific range");
    replace_text(&mut h, "From (exc.)", "main");
    replace_text(&mut h, "To", "pair");
    click(&mut h, Role::Button, "Rebase");
    wait_op(&mut h, "the rebase", || {
        run(&dir, &["log", "-2", "--format=%s", BRANCH]) == "Branch work\nMain work"
    });
    assert_eq!(run(&dir, &["symbolic-ref", "HEAD"]), BRANCH);
    assert_eq!(commit_of(&dir, TAG), tag);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn filtering_and_checking_out_take_the_clicked_ref() {
    let dir = make_pair_repo("names-filter");
    let mut h = open_ops(&dir);
    right_click(&mut h, tree_item(REMOTE));
    click(&mut h, Role::MenuItem, "Filter for selected");
    wait_for(&mut h, "the filtered history", |h| {
        has(h, Role::ListItem, "Remote work") && !has(h, Role::ListItem, "Main work")
    });
    assert!(!has(&h, Role::ListItem, "Local work"));
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::I);
    wait_for(&mut h, "the whole history", |h| {
        has(h, Role::ListItem, "Main work")
    });
    right_click(&mut h, tree_item(TAG));
    click(&mut h, Role::MenuItem, "Filter for selected");
    wait_for(&mut h, "the tag's history", |h| {
        has(h, Role::ListItem, "Tag work")
    });
    assert!(!has(&h, Role::ListItem, "Branch work"));

    // A checkout takes the branch by its name, and stays attached to it.
    double_click(&mut h, tree_item(BRANCH));
    wait_idle(&mut h, "the checkout", || {
        run(&dir, &["symbolic-ref", "-q", "HEAD"]) == BRANCH
    });
    let _ = std::fs::remove_dir_all(dir);
}
