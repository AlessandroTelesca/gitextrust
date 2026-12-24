//! The repository tree on the left.

use egui::{Key, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn left_panel_lists_refs_and_selects_the_commit_of_a_clicked_branch() {
    let (mut h, dir) = open_fixture("tree");
    h.run();
    for full in [
        "refs/heads/main",
        "refs/heads/feature",
        "refs/tags/v0.1",
        "refs/tags/v1.0",
        "refs/remotes/origin/main",
    ] {
        h.get_by_role_and_label(Role::TreeItem, full);
    }
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/feature")
        .click();
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Feature work two"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether the left-panel leaf `full` is the selected tree item.
fn tree_item_selected(h: &Harness<'_, GitExtApp>, full: &str) -> bool {
    h.get_by_role_and_label(Role::TreeItem, full)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

#[test]
fn left_panel_tree_follows_the_grid_selection_only_for_ref_tips() {
    let (mut h, dir) = open_fixture("tree-sync");
    h.run();
    // Loading selects HEAD, which is the tip of main.
    assert!(tree_item_selected(&h, "refs/heads/main"));
    row(&h, "Feature work two").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/heads/feature"));
    assert!(!tree_item_selected(&h, "refs/heads/main"));
    row(&h, "Add readme").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/tags/v0.1"));
    // A commit that is no ref tip leaves the tree selection where it was.
    row(&h, "Initial commit").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/tags/v0.1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn left_panel_strip_collapses_and_toggles_sections_and_search_selects_a_match() {
    let (mut h, dir) = open_fixture("tree-strip");
    h.run();
    h.get_by_role_and_label(Role::Button, "Collapse all")
        .click();
    h.run();
    assert!(
        h.query_by_role_and_label(Role::TreeItem, "refs/heads/main")
            .is_none()
    );
    h.get_by_role_and_label(Role::TreeItem, "Tags");
    // Expand the Tags section again by its chevron (double click on the row toggles it too).
    h.get_by_role_and_label(Role::TreeItem, "Tags").click();
    h.get_by_role_and_label(Role::TreeItem, "Tags").click();
    h.run();
    // The tags toggle hides the section.
    h.get_by_role_and_label(Role::Button, "Tags").click();
    h.run();
    assert!(h.query_by_role_and_label(Role::TreeItem, "Tags").is_none());
    h.get_by_role_and_label(Role::Button, "Tags").click();
    h.run();
    h.get_by_role_and_label(Role::TreeItem, "Tags");
    // Searching expands the path of the match, selects it and goes to its commit.
    let search = h.get_by_role_and_label(Role::TextInput, "Search branches, remotes and tags");
    search.click();
    search.type_text("feat");
    h.run();
    h.get_by_role_and_label(Role::Button, "Search").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/heads/feature"));
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Feature work two"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_left_tree_keeps_the_keyboard_after_its_context_menu() {
    let (mut h, dir) = open_fixture("menu-focus-tree");

    right_click(&mut h, tree_item("refs/heads/feature"));
    press_settled(&mut h, Key::Escape);
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), "After the merge", "Escape");

    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    press_settled(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "New name"));
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), "After the merge", "a dialog");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn filter_for_selected_lists_the_history_of_one_ref() {
    let (mut h, dir) = open_fixture("left-filter");
    let subjects = |rev: &str| -> Vec<String> {
        let log = run(&dir, &["log", "--format=%s", rev]);
        log.lines().map(str::to_owned).collect()
    };
    for name in ["refs/heads/feature", "refs/tags/v1.0"] {
        pick_from_menu(&mut h, Role::TreeItem, name, "Filter for selected");
        h.step();
        wait_until(&mut h, "the filtered history", loaded);
        h.run();
        assert_eq!(listed(&h), subjects(name), "{name}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
