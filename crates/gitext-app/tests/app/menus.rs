//! The menu bar and how dropdowns look and behave.

use std::collections::BTreeSet;

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// The dropdowns are custom rows with icons and shortcuts: open one and a submenu.
#[test]
fn start_menu_opens_with_its_items_and_submenu() {
    let cfg = temp_dir("menu-cfg");
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Open...");
    h.get_by_role_and_label(Role::MenuItem, "Exit");
    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "(none)");
    h.get_by_role_and_label(Role::MenuItem, "Open...").click();
    h.run();
    assert!(h.state().message_text().is_none());
    let _ = std::fs::remove_dir_all(cfg);
}

/// Dropdowns are sized to their widest row: the separators must not widen them, yet reach their
/// right edge, and a submenu has room to open beside its row.
#[test]
fn start_menu_is_sized_to_its_items() {
    let cfg = temp_dir("menu-width-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    // Rows are justified, so a row is as wide as the inside of its dropdown.
    let create = h
        .get_by_role_and_label(Role::MenuItem, "Create new repository...")
        .rect();
    let exit = h.get_by_role_and_label(Role::MenuItem, "Exit").rect();
    assert!(exit.width() < 320.0, "popup is {} px wide", exit.width());

    // Both separators start at the caption column (28 px) and end 1 px short of the right edge.
    let lines: Vec<[egui::Pos2; 2]> = h
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::LineSegment { points, .. }
                if points[0].y == points[1].y
                    && points[0].y > create.top()
                    && points[0].y < exit.bottom()
                    && points[0].x == create.left() + 28.0 =>
            {
                Some(points)
            }
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "separators: {lines:?}");
    for line in lines {
        assert_eq!(line[1].x, exit.right() - 1.0);
    }

    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    let parent = h
        .get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .rect();
    let clear = h.get_by_role_and_label(Role::MenuItem, "Clear list").rect();
    assert!(
        clear.left() >= parent.right(),
        "the submenu covers the Start menu: {clear:?} vs {parent:?}"
    );
    let _ = std::fs::remove_dir_all(cfg);
}

/// Rows narrower than their dropdown still put the hover highlight, the shortcut and the submenu
/// arrow at the dropdown's right edge.
#[test]
fn menu_rows_paint_to_the_dropdown_edge() {
    let (mut h, dir) = open_fixture("menu-edge");
    h.get_by_label("Repository").click();
    h.run();
    h.run();
    // Rows are justified, so a row is as wide as the inside of its dropdown.
    let refresh = h.get_by_role_and_label(Role::MenuItem, "Refresh").rect();
    let maintenance = h
        .get_by_role_and_label(Role::MenuItem, "Git maintenance")
        .rect();
    // "File Explorer  Ctrl+Shift+O" makes the dropdown wider than the 180 px minimum.
    assert!(refresh.width() > 182.0, "popup is {} px", refresh.width());
    h.get_by_role_and_label(Role::MenuItem, "Refresh").hover();
    h.run();
    h.run();
    assert_eq!(highlight_right(&h, refresh), refresh.right() - 1.0);

    let shortcut = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) if t.galley.text() == "F5" => Some(t.pos.x + t.galley.size().x),
            _ => None,
        })
        .expect("the F5 shortcut is painted");
    let gap = refresh.right() - shortcut;
    assert!((gap - 10.0).abs() < 1.0, "shortcut ends {gap} px short");

    let arrow = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Path(path)
                if path
                    .points
                    .iter()
                    .all(|p| maintenance.y_range().contains(p.y)) =>
            {
                Some(clipped.shape.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("the submenu arrow is painted");
    let gap = maintenance.right() - arrow.center().x;
    assert!((gap - 13.0).abs() < 2.0, "arrow centre is {gap} px short");
    let _ = std::fs::remove_dir_all(dir);
}

/// Same in a submenu sized by a long recent path: a short row's highlight spans it.
#[test]
fn submenu_highlight_spans_a_wide_dropdown() {
    let cfg = temp_dir("menu-edge-cfg");
    std::fs::write(
        cfg.join("recent.txt"),
        "/tmp/a-rather-long-directory-name/another-long-one/Alpha-Repo\n",
    )
    .unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Clear list")
        .hover();
    h.run();
    h.run();
    let clear = h.get_by_role_and_label(Role::MenuItem, "Clear list").rect();
    assert!(clear.width() > 250.0, "popup is {} px", clear.width());
    assert_eq!(highlight_right(&h, clear), clear.right() - 1.0);
    let _ = std::fs::remove_dir_all(cfg);
}

/// Right edge of the selection fill painted in the menu row `row`.
fn highlight_right(h: &Harness<'_, GitExtApp>, row: egui::Rect) -> f32 {
    let fill = gitext_ui::theme::palette().menu_selected_bg;
    h.output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(r)
                if r.fill == fill
                    && r.rect.y_range() == row.y_range()
                    && r.rect.left() == row.left() + 2.0 =>
            {
                Some(r.rect.right())
            }
            _ => None,
        })
        .expect("the row is highlighted")
}

#[test]
fn a_menu_higher_than_the_window_leaves_the_menu_bar_free() {
    let dir = make_commit_repo("menu-high");
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    h.run();
    let bar = h
        .get_by_role_and_label(Role::Button, "Commands")
        .accesskit_node()
        .bounding_box()
        .unwrap();
    let top = h
        .query_all_by_role(Role::MenuItem)
        .filter_map(|n| n.accesskit_node().bounding_box())
        .map(|r| r.y0)
        .fold(f64::MAX, f64::min);
    assert!(top >= bar.y1, "{top} {bar:?}");
}

#[test]
fn a_menu_scrolls_to_the_entry_the_keys_highlight() {
    let dir = make_commit_repo("menu-keys");
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(923.0, 420.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    h.run();
    let focused = |h: &Harness<'_, GitExtApp>| {
        h.query_all_by_role(Role::MenuItem)
            .map(|n| n.accesskit_node())
            .find(|n| n.is_focused())
            .map(|n| (n.label().unwrap_or_default(), n.bounding_box().unwrap()))
    };
    let mut seen = Vec::new();
    for way in [Key::ArrowDown, Key::ArrowUp] {
        for _ in 0..30 {
            key(&mut h, way);
            if let Some((label, rect)) = focused(&h) {
                assert!(rect.y0 >= 23.0 && rect.y1 <= 420.0, "{label}: {rect:?}");
                seen.push(label);
            }
        }
    }
    seen.sort();
    seen.dedup();
    let enabled = h
        .query_all_by_role(Role::MenuItem)
        .filter(|n| !n.accesskit_node().is_disabled())
        .count();
    assert_eq!(seen.len(), enabled, "{seen:?}");
}

#[test]
fn the_other_menus_reach_stashes_and_tags() {
    let (dir, conf) = make_stash_repo("st-menus");
    run(&dir, &["stash", "push", "-q", "-m", "older"]);
    write(&dir, "a.txt", "newer\n");
    run(&dir, &["stash", "push", "-q", "-m", "newer"]);
    write(&dir, "a.txt", "now\n");
    write(&conf, "stash.txt", "show_count=yes\n");
    let mut h = open_configured(&conf, &dir);

    // "Create a stash..." opens on the working directory, "Manage stashes..." on the newest.
    stash_menu(&mut h, "Create a stash...");
    wait_for(&mut h, "the working directory", |h| {
        has(h, Role::Button, "Stash all changes")
            && !button_disabled(h, "Stash all changes")
            && button_disabled(h, "Apply Selected Stash")
    });
    close_stash_window(&mut h);
    stash_menu(&mut h, "Manage stashes...");
    let applies = |h: &Harness<'_, GitExtApp>| !button_disabled(h, "Apply Selected Stash");
    wait_for(&mut h, "the newest stash", applies);
    // Ctrl+P and Ctrl+N walk the list: one older, then back past the newest.
    let subject = stashes(&dir)[1].clone();
    let older = format!("@{{1}}: {subject}");
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_for(&mut h, "the older stash", |h| {
        h.query_all_by_value(&older).next().is_some()
    });
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    wait_for(&mut h, "the working directory", |h| !applies(h));
    close_stash_window(&mut h);

    double_click(&mut h, (Role::TreeItem, "Stashes"));
    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Manage stashes...");
    wait_for(&mut h, "the window", |h| {
        h.state().window_titles() == ["Stash"]
    });
    wait_for_label(&mut h, Role::Button, "Stash all changes");
    close_stash_window(&mut h);
    run(&dir, &["add", "a.txt"]);
    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Stash staged");
    wait_stashes(&mut h, &dir, 3);

    write(&dir, "a.txt", "from the grid\n");
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::ListItem, WORK_TREE_ROW);
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Stash");
    wait_stashes(&mut h, &dir, 4);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);

    // The grid menu offers to delete the tags of its commit.
    run(&dir, &["tag", "here"]);
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "refs/tags/here");
    settle(&mut h);
    right_click(&mut h, (Role::ListItem, "Base"));
    pick_from_submenu(&mut h, "Delete tag...", "here");
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    assert_eq!(value_of(&h, "Select tags"), "here");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the tag gone", |h| {
        !h.state().is_tag_busy() && tags(&dir).is_empty()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// Every label and value on screen: captions, and the tooltip that is up.
fn texts(h: &Harness<'_, GitExtApp>, seen: &mut BTreeSet<String>) {
    for n in h.query_all_by(|_| true) {
        let n = n.accesskit_node();
        seen.extend(n.label());
        seen.extend(n.value());
    }
}

/// The middle of every node of one of `roles`, in whole points.
fn places(h: &Harness<'_, GitExtApp>, roles: &[Role]) -> Vec<(i32, i32)> {
    let mut places: Vec<(i32, i32)> = roles
        .iter()
        .flat_map(|&role| h.query_all_by_role(role))
        .map(|n| {
            let center = n.rect().center();
            (center.x as i32, center.y as i32)
        })
        .collect();
    places.sort_unstable();
    places.dedup();
    places
}

/// Rest the pointer at `place` long enough for a tooltip or a submenu.
fn rest(h: &mut Harness<'_, GitExtApp>, place: (i32, i32), seen: &mut BTreeSet<String>) {
    let pos = egui::pos2(place.0 as f32, place.1 as f32);
    h.event(egui::Event::PointerMoved(pos));
    for _ in 0..16 {
        h.step();
    }
    texts(h, seen);
}

const ENTRIES: [Role; 3] = [Role::MenuItem, Role::CheckBox, Role::RadioButton];

/// Open the menu of the button `opener` and rest on every entry and every submenu's entry.
fn walk_menu(h: &mut Harness<'_, GitExtApp>, opener: &str, seen: &mut BTreeSet<String>) {
    let before = places(h, &ENTRIES);
    click(h, Role::Button, opener);
    for _ in 0..4 {
        h.step();
    }
    texts(h, seen);
    let mut top = places(h, &ENTRIES);
    top.retain(|p| !before.contains(p));
    assert!(!top.is_empty(), "{opener} opens nothing");
    for &entry in &top {
        rest(h, entry, seen);
        let mut below = places(h, &ENTRIES);
        below.retain(|p| !before.contains(p) && !top.contains(p));
        for place in below {
            rest(h, place, seen);
        }
    }
    h.key_press(Key::Escape);
    h.event(egui::Event::PointerGone);
    for _ in 0..4 {
        h.step();
    }
}

#[test]
fn no_menu_or_toolbar_entry_says_it_is_not_implemented() {
    let mut seen = BTreeSet::new();
    let menus = [
        "Start",
        "Dashboard",
        "Repository",
        "Navigate",
        "View",
        "Commands",
        "GitHub",
        "Plugins",
        "Tools",
        "Help",
    ];
    let dropdowns = [
        "Commit info position",
        "Submodule list",
        "Worktree list",
        "Pull options",
        "Stash options",
        "Terminals",
    ];
    let dir = make_fixture("menu-walk");
    // Without a repository, and with one in a window that has room for the whole toolbar.
    for path in [None, Some(dir.as_path())] {
        let mut h = harness(GitExtApp::with_options(options(None, path)));
        h.set_size(Vec2::new(2400.0, 1000.0));
        if path.is_some() {
            wait_until(&mut h, "the history to load", loaded);
        }
        h.run();
        for button in places(&h, &[Role::Button]) {
            rest(&mut h, button, &mut seen);
        }
        h.event(egui::Event::PointerGone);
        h.step();
        for menu in menus {
            walk_menu(&mut h, menu, &mut seen);
        }
        if path.is_some() {
            for dropdown in dropdowns {
                walk_menu(&mut h, dropdown, &mut seen);
            }
        }
    }
    // The walk got into the menus, their submenus and the tooltips.
    for reached in [
        "Go to commit...",
        "Check for updates",
        "Git maintenance",
        "Compress git database",
        "Git Extensions' online manual",
        "Commit info position",
    ] {
        assert!(seen.iter().any(|t| t == reached), "{reached}: {seen:?}");
    }
    let unfinished: Vec<&String> = seen
        .iter()
        .filter(|t| {
            let t = t.to_lowercase();
            t.contains("not implemented") || t.contains("not available yet")
        })
        .collect();
    assert!(unfinished.is_empty(), "{unfinished:?}");
    let _ = std::fs::remove_dir_all(dir);
}
