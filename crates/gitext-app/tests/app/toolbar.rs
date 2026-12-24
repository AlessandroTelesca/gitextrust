//! The main toolbar and the filter strip.

use std::path::Path;

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn the_working_directory_button_lists_recent_repositories_and_opens_the_dialog() {
    let cfg = temp_dir("workdir-cfg");
    let other = make_fixture("workdir-other");
    std::fs::write(cfg.join("recent.txt"), format!("{}\n", other.display())).unwrap();
    let dir = make_fixture("workdir");
    let app = GitExtApp::with_options(options(Some(&cfg), Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    let name = |dir: &Path| dir.file_name().unwrap().to_str().unwrap().to_owned();
    let tree = |h: &Harness<'_, GitExtApp>| h.state().repo().unwrap().work_tree();

    click(&mut h, Role::Button, &name(&dir));
    click(&mut h, Role::MenuItem, "Open...");
    h.run();
    wait_for_label(&mut h, Role::Button, "Browse...");
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();

    click(&mut h, Role::Button, &name(&dir));
    click(&mut h, Role::MenuItem, &other.display().to_string());
    wait_until(&mut h, "the other repository", |app| {
        app.repo().is_some_and(|r| r.work_tree() == other)
    });
    assert_eq!(tree(&h), other);
    for dir in [cfg, other, dir] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn the_overflow_button_lists_the_hidden_items_and_covers_no_button() {
    let dir = make_fixture("overflow");
    run(&dir, &["checkout", "-q", "-b", "a-rather-long-branch-name"]);
    let mut narrowed = false;
    for width in (760..=1500).step_by(20) {
        let app = GitExtApp::with_options(options(None, Some(&dir)));
        let mut h = Harness::builder()
            .with_max_steps(MAX_STEPS)
            .with_size(Vec2::new(width as f32, 600.0))
            .build_eframe(|_cc| app);
        wait_until(&mut h, "the history to load", loaded);
        h.run();
        // The last button of each group of the filter toolbar.
        let ends = ["Branch type", "Show only first parent (Ctrl+Shift+S)"].map(|name| {
            h.query_by_role_and_label(Role::Button, name)
                .map(|n| n.rect())
        });
        let overflow = h.query_by_role_and_label(Role::Button, "More toolbar items");
        let Some(overflow) = overflow else {
            assert!(ends.iter().all(Option::is_some), "{width}: items are lost");
            continue;
        };
        let rect = overflow.rect();
        for end in ends.into_iter().flatten() {
            assert!(
                !rect.intersects(end.shrink(0.5)),
                "{width}: {rect} on {end}"
            );
        }
        assert!(rect.right() <= width as f32, "{width}: off the window");
        if ends[0].is_some() && ends[1].is_none() {
            narrowed = true;
            overflow.click();
            h.run();
            // The hidden group only: the other box is still in the toolbar.
            h.get_by_role_and_label(Role::TextInput, "Revision filter");
            h.get_by_role_and_label(Role::CheckBox, "Show only first parent");
            h.get_by_role_and_label(Role::TextInput, "Branch filter");
            assert!(
                h.query_by_role_and_label(Role::CheckBox, "Show reflog")
                    .is_none()
            );
        }
    }
    assert!(narrowed, "no width showed one group only");
    let _ = std::fs::remove_dir_all(dir);
}
