//! The Dashboard, the recent repositories and the Open dialog.

use std::path::PathBuf;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn start_page_is_shown_without_a_repository() {
    let cfg = temp_dir("start-cfg");
    let mut app = GitExtApp::with_options(options(Some(&cfg), None));
    assert!(app.repo().is_none());
    let mut h = {
        app.request_open(PathBuf::from("/nonexistent-gitextrust-path"));
        harness(GitExtApp::with_options(options(Some(&cfg), None)))
    };
    h.run();
    h.get_by_label("Open repository...");
    h.get_by_label("Recent repositories");
    h.get_by_label("No recent repositories");
    assert!(h.state().repo().is_none());
    assert_eq!(h.state().title(), "GitExtRust");
    let _ = std::fs::remove_dir_all(cfg);
}

#[test]
fn recent_repositories_persist_through_the_config_dir() {
    let repo = make_fixture("recent-repo");
    let cfg = temp_dir("recent-cfg");
    {
        let mut h = harness(GitExtApp::with_options(options(Some(&cfg), Some(&repo))));
        wait_until(&mut h, "the history to load", loaded);
        let work_tree = h.state().repo().unwrap().info.work_tree.clone();
        assert_eq!(h.state().recent().paths(), std::slice::from_ref(&work_tree));
        let text = std::fs::read_to_string(cfg.join("recent.txt")).unwrap();
        assert_eq!(text.trim(), work_tree.to_string_lossy());
    }
    // A new app (new process, in effect) shows the entry on its start page.
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    let label = h.state().recent().paths()[0].display().to_string();
    h.get_by_label(&label);
    // Clicking it opens the repository.
    h.get_by_label(&label).click();
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    row(&h, "Initial commit");
    let _ = std::fs::remove_dir_all(repo);
    let _ = std::fs::remove_dir_all(cfg);
}

#[test]
fn ctrl_o_opens_the_open_dialog_and_cancel_closes_it() {
    let mut h = harness(GitExtApp::with_options(options(None, None)));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    h.get_by_label("Open repository");
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.query_by_label("Cancel").is_none());
}

/// The Dashboard search box filters the recent list by case-insensitive substring.
#[test]
fn dashboard_search_filters_the_recent_list() {
    let cfg = temp_dir("dash-search-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n/tmp/beta-repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("/tmp/Alpha-Repo");
    h.get_by_label("/tmp/beta-repo");
    // GE's cue banner: painted while the box is empty and unfocused.
    let banner = |h: &Harness<'_, GitExtApp>| {
        h.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(t) if t.galley.text() == "Search repositories...")
        })
    };
    assert!(banner(&h));
    h.get_by_label("Search repositories").click();
    h.run();
    assert!(!banner(&h));
    h.get_by_label("Search repositories").type_text("ALPHA");
    h.run();
    h.run();
    h.get_by_label("/tmp/Alpha-Repo");
    assert!(h.query_by_label("/tmp/beta-repo").is_none());
    let _ = std::fs::remove_dir_all(cfg);
}

/// The drop-down of the "Directory:" combo is as wide as the field, whatever its items, and
/// highlights the selected and the hovered item across the whole row.
#[test]
fn open_dialog_combo_popup_spans_the_field() {
    let cfg = temp_dir("combo-cfg");
    let long = format!(
        "/tmp/{}/Alpha-Repo",
        "a-very-long-directory-name/".repeat(4)
    );
    std::fs::write(cfg.join("recent.txt"), format!("/tmp/b\n{long}\n")).unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    let field = h
        .get_by_role_and_label(Role::TextInput, "Directory:")
        .rect();
    h.get_by_label("Recent folders").click();
    h.run();
    h.run();

    let p = gitext_ui::theme::palette();
    let frame = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(r) if r.fill == p.window_bg && r.stroke.color == p.text => {
                Some(r.rect)
            }
            _ => None,
        })
        .expect("the popup frame is painted");
    assert!(
        (frame.width() - field.width()).abs() <= 2.0,
        "popup {frame:?} vs field {field:?}"
    );
    assert!((frame.left() - field.left()).abs() <= 2.0);

    // The dialog starts in the home folder, which is therefore the selected item.
    let home = format!("{}/", std::env::var("HOME").unwrap().trim_end_matches('/'));
    let selected = h.get_by_role_and_label(Role::ListBoxOption, &home).rect();
    let other = h
        .get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .rect();
    for item in [selected, other] {
        assert!(
            (item.width() - (field.width() - 2.0)).abs() <= 1.0,
            "item {item:?} vs field {field:?}"
        );
    }
    let fills = |h: &Harness<'_, GitExtApp>| -> Vec<egui::Rect> {
        h.output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(r) if r.fill == p.accent => Some(r.rect),
                _ => None,
            })
            .collect()
    };
    assert_eq!(fills(&h), [selected]);
    h.get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .hover();
    h.run();
    h.run();
    assert_eq!(fills(&h), [selected, other]);
    h.get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .click();
    h.run();
    h.run();
    assert!(h.query_by_role(Role::ListBoxOption).is_none());
    let text = h
        .get_by_role_and_label(Role::TextInput, "Directory:")
        .accesskit_node()
        .value();
    assert_eq!(text.as_deref(), Some("/tmp/b"));
    let _ = std::fs::remove_dir_all(cfg);
}

/// The Dashboard search box has GE's native search chrome (a light rim and an underline that
/// turns blue and 2 px high with the focus), not a border; the empty-list label lines up with the
/// icons of the list.
#[test]
fn dashboard_search_is_underlined_not_bordered() {
    let cfg = temp_dir("dash-underline-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    let search = h.get_by_label("Search repositories").rect();
    let entry = h.get_by_label("/tmp/Alpha-Repo").rect();
    assert_eq!(search.size(), egui::vec2(439.0, 23.0));

    // Stroke colours of the rectangles around the box, and its filled underline.
    let chrome = |h: &Harness<'_, GitExtApp>| {
        let mut strokes = Vec::new();
        let mut underlines = Vec::new();
        for clipped in &h.output().shapes {
            let egui::Shape::Rect(r) = &clipped.shape else {
                continue;
            };
            if !search.expand(1.0).contains_rect(r.rect) {
                continue;
            }
            if r.stroke.width > 0.0 {
                strokes.push(r.stroke.color);
            }
            if r.rect.height() <= 2.0 && (r.rect.width() - search.width()).abs() < 0.5 {
                assert!((r.rect.bottom() - search.bottom()).abs() < 0.5);
                underlines.push((r.fill, r.rect.height()));
            }
        }
        (strokes, underlines)
    };
    let rims = [
        egui::Color32::from_rgb(0xEC, 0xEC, 0xEC),
        egui::Color32::WHITE,
    ];
    let (strokes, underlines) = chrome(&h);
    assert_eq!(strokes, rims);
    let grey = egui::Color32::from_rgb(0x83, 0x83, 0x83);
    assert_eq!(underlines, [(grey, 1.0)]);

    h.get_by_label("Search repositories").click();
    h.run();
    let (strokes, underlines) = chrome(&h);
    assert_eq!(strokes, rims);
    let blue = egui::Color32::from_rgb(0x00, 0x67, 0xC0);
    assert_eq!(underlines, [(blue, 2.0)]);

    h.get_by_label("Search repositories").type_text("zzz");
    h.run();
    h.run();
    let label = h.get_by_label("No matching repositories").rect();
    // The icon of a list row is 8 px inside it.
    assert!((label.left() - (entry.left() + 8.0)).abs() < 0.5);
    let _ = std::fs::remove_dir_all(cfg);
}
