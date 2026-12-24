//! A bare repository: its history is there, what needs a working directory is greyed and does
//! nothing.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// A bare clone of the fixture.
fn bare_fixture(name: &str) -> PathBuf {
    let source = make_fixture(name);
    let bare = temp_path(&format!("{name}-git"));
    let _ = std::fs::remove_dir_all(&bare);
    run(
        &source,
        &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
    );
    bare
}

fn open_loaded(dir: &Path) -> Harness<'static, GitExtApp> {
    let mut h = open_app(dir);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    h
}

fn menu_disabled(h: &Harness<'_, GitExtApp>, item: &str) -> bool {
    h.get_by_role_and_label(Role::MenuItem, item)
        .accesskit_node()
        .is_disabled()
}

fn nothing_opened(h: &Harness<'_, GitExtApp>) -> bool {
    h.state().window_titles().is_empty() && h.state().message_text().is_none()
}

#[test]
fn the_history_shows_and_what_needs_a_work_tree_is_greyed() {
    let dir = bare_fixture("bare-history");
    let mut h = open_loaded(&dir);
    assert!(h.state().repo().unwrap().is_bare());
    for subject in SUBJECTS {
        row(&h, subject);
    }
    for row_name in ["Working directory", "Commit index"] {
        assert!(!has(&h, Role::ListItem, row_name), "{row_name}");
    }
    assert!(button_disabled(&h, "Commit"));

    click(&mut h, Role::Button, "Commands");
    for item in [
        "Commit...",
        "Checkout branch...",
        "Merge branches...",
        "Rebase...",
        "Solve merge conflicts...",
        "Manage stashes...",
        "Undo last commit...",
        "Reset changes...",
        "Clean working directory...",
        "Cherry pick...",
    ] {
        assert!(menu_disabled(&h, item), "{item}");
    }
    for item in [
        "Pull/Fetch...",
        "Push...",
        "Create branch...",
        "Delete branch...",
        "Rename branch...",
    ] {
        assert!(!menu_disabled(&h, item), "{item}");
    }
    h.key_press(Key::Escape);
    h.run();

    right_click(&mut h, (Role::ListItem, "Add license"));
    for item in [
        "Reset current branch to here...",
        "Checkout this commit...",
        "Revert this commit...",
        "Cherry pick this commit...",
    ] {
        assert!(menu_disabled(&h, item), "{item}");
    }
    assert!(!menu_disabled(&h, "Create new branch here..."));
    h.key_press(Key::Escape);
    h.run();
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hotkeys_and_double_clicks_do_nothing_that_needs_a_work_tree() {
    let dir = bare_fixture("bare-keys");
    let mut h = open_loaded(&dir);
    row(&h, "Add license").click();
    h.run();
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    for (modifiers, key) in [
        (Modifiers::COMMAND, Key::Space),
        (Modifiers::COMMAND, Key::Period),
        (Modifiers::COMMAND, Key::M),
        (Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp),
        (shift, Key::E),
        (shift, Key::P),
    ] {
        h.key_press_modifiers(modifiers, key);
        h.run();
        assert!(nothing_opened(&h), "{key:?}");
    }
    double_click(&mut h, tree_item("refs/heads/feature"));
    h.run();
    assert!(nothing_opened(&h));
    assert_eq!(run(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/main");

    // A branch can be made, but not checked out.
    row(&h, "Add license").click();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    let checkout = h.get_by_role_and_label(Role::CheckBox, "Checkout after create");
    assert!(checkout.accesskit_node().is_disabled());
    replace_text(&mut h, "Branch name", "from-license");
    click(&mut h, Role::Button, "Create branch");
    wait_for(&mut h, "the new branch", |h| {
        has(h, Role::TreeItem, "refs/heads/from-license")
    });
    assert_eq!(
        run(&dir, &["rev-parse", "from-license"]),
        run(&dir, &["rev-parse", "v1.0^{commit}"])
    );
    assert_eq!(run(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/main");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_linked_work_tree_of_a_bare_repository_is_an_ordinary_one() {
    let dir = bare_fixture("bare-linked");
    let tree = temp_path("bare-linked-tree");
    let _ = std::fs::remove_dir_all(&tree);
    run(
        &dir,
        &["worktree", "add", "-q", tree.to_str().unwrap(), "main"],
    );
    let h = open_loaded(&tree);
    assert!(!h.state().repo().unwrap().is_bare());
    row(&h, "Working directory");
    assert!(!button_disabled(&h, "Commit (0)"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_empty_bare_repository_opens_and_has_nothing_to_branch_from() {
    let dir = temp_dir("bare-empty");
    run(&dir, &["init", "-q", "--bare", "-b", "main"]);
    let mut h = open_loaded(&dir);
    assert!(h.state().repo().unwrap().is_bare());
    assert!(h.state().message_text().is_none());
    assert!(!has(&h, Role::ListItem, "Working directory"));
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    wait_for_label(&mut h, Role::Button, "Create branch");
    assert!(button_disabled(&h, "Create branch"));
}

#[test]
fn the_pull_dialog_only_fetches() {
    let dir = bare_fixture("bare-pull");
    run(&dir, &["remote", "add", "up", "/nowhere"]);
    let mut h = open_loaded(&dir);
    h.key_press_modifiers(Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(&mut h, Role::Button, "Stash changes");
    for button in ["Stash changes", "Solve conflicts"] {
        assert!(button_disabled(&h, button), "{button}");
    }
    let autostash = h.get_by_role_and_label(Role::CheckBox, "Auto stash");
    assert!(autostash.accesskit_node().is_disabled());
    let _ = std::fs::remove_dir_all(dir);
}
