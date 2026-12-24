//! The revision grid: scrolling, the split above the tabs, its context menu.

use std::path::Path;
use std::time::Instant;

use egui::{Key, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

/// Run with `GITEXTRUST_BIG_REPO=/path/to/big/repo cargo test -- --ignored big_repo`: jump around
/// a large history and report how long a frame takes.
#[test]
#[ignore = "needs GITEXTRUST_BIG_REPO"]
fn big_repo_scrolls_to_both_ends() {
    let Some(path) = std::env::var_os("GITEXTRUST_BIG_REPO") else {
        return;
    };
    let mut h = harness(GitExtApp::with_options(options(
        None,
        Some(Path::new(&path)),
    )));
    wait_until(&mut h, "the history to load", loaded);
    let count = h.state().repo().unwrap().commit_count();
    h.key_press(Key::End);
    for _ in 0..40 {
        h.step();
    }
    let last = h
        .state()
        .repo()
        .unwrap()
        .selected_revision()
        .unwrap()
        .subject
        .clone();
    assert!(
        h.query_all_by_role_and_label(Role::ListItem, &last)
            .next()
            .is_some(),
        "the last row is visible"
    );
    h.key_press(Key::Home);
    for _ in 0..5 {
        h.step();
    }
    let start = Instant::now();
    for _ in 0..50 {
        h.key_press(Key::PageDown);
        h.step();
    }
    eprintln!(
        "{count} commits, {:?} per frame (debug build, with accessibility tree)",
        start.elapsed() / 50
    );
}

/// The grid/tabs split is proportional (GE's `RightSplitContainer` has no fixed panel): the top of
/// the tab strip keeps its share of the right column when the window grows.
#[test]
fn grid_tabs_split_scales_with_the_window() {
    let (mut h, dir) = open_fixture("split");
    // GE's default window size, which the numbers below are for.
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    h.run();
    let tab_top =
        |h: &Harness<'_, GitExtApp>| h.get_by_role_and_label(Role::Tab, "Commit").rect().top();
    // Right column: below menu (27) + toolbar (25) + 6 margin; 509 px high at 923x573.
    let top_default = 58.0;
    let share_default = (tab_top(&h) - top_default) / 509.0;
    assert!(
        (share_default - 217.0 / 509.0).abs() < 0.01,
        "default share {share_default}"
    );
    h.set_size(Vec2::new(1920.0, 1080.0));
    h.run();
    h.run();
    let column = 1080.0 - 27.0 - 25.0 - 12.0;
    let share_big = (tab_top(&h) - top_default) / column;
    assert!(
        (share_big - share_default).abs() < 0.01,
        "share after growing: {share_big} vs {share_default}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_grid_menu_copies_the_parts_of_a_commit_and_the_file_menus_copy_paths() {
    let (mut h, dir) = open_history_fixture("copy-menu");
    let hex = commit_hex(&dir, "Append delta");
    for (item, value) in [
        ("Commit hash", hex.as_str()),
        ("Short hash", &hex[..8]),
        ("Message", "Append delta"),
        ("Author", "Ada Lovelace <ada@example.com>"),
    ] {
        right_click(&mut h, (Role::ListItem, "Append delta"));
        assert_eq!(copy_from_submenu(&mut h, "Copy to clipboard", item), value);
        h.run();
    }
    // Branch names are offered on the commit that has them.
    right_click(&mut h, (Role::ListItem, "Add other"));
    assert_eq!(
        copy_from_submenu(&mut h, "Copy to clipboard", "main"),
        "main"
    );
    h.run();

    row(&h, "Append delta").click();
    h.step();
    let full = h.state().repo().unwrap().work_tree().join(JOURNAL);
    for tab in ["Diff", "File tree"] {
        click(&mut h, Role::Tab, tab);
        let (role, label) = if tab == "Diff" {
            (Role::ListItem, JOURNAL)
        } else {
            click(&mut h, Role::TreeItem, "docs");
            h.key_press(Key::ArrowRight);
            h.run();
            (Role::TreeItem, JOURNAL)
        };
        right_click(&mut h, (role, label));
        let copied = copy_from_submenu(&mut h, "Copy path(s)", "Copy full path");
        assert_eq!(copied, full.display().to_string(), "{tab}");
        h.run();
        right_click(&mut h, (role, label));
        let copied = copy_from_submenu(&mut h, "Copy path(s)", "Copy relative path");
        assert_eq!(copied, JOURNAL, "{tab}");
        h.run();
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_grid_keeps_the_keyboard_after_its_context_menu() {
    let (mut h, dir) = open_fixture("menu-focus-grid");
    row(&h, "Main continues").click();
    h.run();
    let after = |h: &Harness<'_, GitExtApp>, was: &str| {
        let now = selected_subject(h);
        assert_ne!(now, was, "Down did not move the selection");
        now
    };

    // An entry of a submenu.
    right_click(&mut h, (Role::ListItem, "Main continues"));
    copy_from_submenu(&mut h, "Copy to clipboard", "Short hash");
    press_settled(&mut h, Key::ArrowDown);
    let below = after(&h, "Main continues");

    // Escape.
    right_click(&mut h, (Role::ListItem, &below));
    press_settled(&mut h, Key::Escape);
    press_settled(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), "Main continues");

    // A dialog of the menu has the keyboard while it is open, and then the grid again.
    right_click(&mut h, (Role::ListItem, "Main continues"));
    click(&mut h, Role::MenuItem, "Create new branch here...");
    press_settled(&mut h, Key::ArrowDown);
    assert!(has(&h, Role::TextInput, "Branch name"));
    assert_eq!(selected_subject(&h), "Main continues");
    press_settled(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Branch name"));
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), below);
    let _ = std::fs::remove_dir_all(dir);
}
