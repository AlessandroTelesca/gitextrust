//! How dialogs, questions and their controls behave, whatever they are about.

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn a_question_stays_on_top_after_a_message_box() {
    let prefs = "autostash=yes\nclose_process_dialog=no\n";
    let (mut h, dir) = open_remote_fixture("fx-layers", prefs);
    // A first question makes the question window older than the process window.
    run(&dir, &["checkout", "-q", "-b", "fresh"]);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Button, "Yes");
    for _ in 0..2 {
        h.key_press(Key::Escape);
        for _ in 0..4 {
            h.step();
        }
    }
    assert!(!has(&h, Role::TextInput, "Branch to push"));
    run(&dir, &["checkout", "-q", "main"]);
    clash_with_uncommitted_change("fx-layers", &dir);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);

    pull_menu(&mut h, "Pull - merge");
    close_message(&mut h);
    wait_for_label(&mut h, Role::Button, "Yes");
    for _ in 0..6 {
        h.step();
    }
    assert!(h.state().process_log().is_some(), "kept open");
    let top = h.ctx.memory(|m| m.top_modal_layer()).map(|l| l.id);
    assert_eq!(top, Some(egui::Id::unique("choice_dialog")));
    clean_up("fx-layers", dir);
}

#[test]
fn enter_presses_ok_of_a_message_box_that_opens_over_a_dialog() {
    let (mut h, dir) = open_branch_fixture("dflt-ok");
    // A change that checking out an older commit would overwrite.
    std::fs::write(dir.join("lines.txt"), "local\n").unwrap();
    right_click(&mut h, (Role::ListItem, "Add license"));
    click(&mut h, Role::MenuItem, "Create new branch here...");
    replace_text(&mut h, "Branch name", "from-license");
    // Enter in the name box asks git, which refuses.
    h.key_press(Key::Enter);
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    h.run();
    assert!(
        h.get_by_role_and_label(Role::Button, "OK")
            .accesskit_node()
            .is_focused()
    );
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run();
    assert!(h.state().message_text().is_none(), "Enter pressed OK");
    // The dialog under it is left, and was not submitted again by that Enter.
    assert!(has(&h, Role::TextInput, "Branch name"));
    assert!(h.state().message_text().is_none());
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();
    assert!(!has(&h, Role::TextInput, "Branch name"));
    clean_up("dflt-ok", dir);
}

#[test]
fn enter_presses_the_default_button_of_a_question_and_escape_cancels_it() {
    let (mut h, dir) = open_branch_fixture("dflt-choice");
    delete_dialog(&mut h, "unmerged");
    for key in [Key::Enter, Key::Escape] {
        click(&mut h, Role::Button, "Delete");
        wait_for_label(&mut h, Role::Button, "Yes");
        h.run();
        // GE's default for deleting an unmerged branch is No.
        assert!(
            h.get_by_role_and_label(Role::Button, "No")
                .accesskit_node()
                .is_focused()
        );
        press(&mut h, Modifiers::NONE, key);
        h.run();
        assert!(!has(&h, Role::Button, "Yes"), "{key:?} closed it");
        assert!(branches(&dir).contains(&"unmerged".to_owned()));
    }
    clean_up("dflt-choice", dir);
}

#[test]
fn a_prefilled_combo_is_selected_when_its_dialog_opens() {
    let dir = make_topic_repo("op-combo-selected");
    let mut h = open_ops(&dir);
    for label in ["Merge branch", "Rebase on"] {
        if label == "Merge branch" {
            pick_on_row(&mut h, "Topic file", "Merge into current branch...");
        } else {
            press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
        }
        wait_for_label(&mut h, Role::TextInput, label);
        h.run();
        assert!(!value_of(&h, label).is_empty());
        h.get_by_role_and_label(Role::TextInput, label)
            .type_text("x");
        h.run();
        assert_eq!(value_of(&h, label), "x", "typing replaces it");
        h.key_press(Key::Escape);
        h.run();
        assert!(!has(&h, Role::TextInput, label));
    }
}

#[test]
fn a_click_beside_a_dialog_leaves_it_and_what_was_typed() {
    let dir = make_topic_repo("op-click-beside");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Create new tag here...");
    replace_text(&mut h, "Tag name", "typed");
    let aside = egui::pos2(5.0, 300.0);
    h.drag_at(aside);
    h.step();
    h.drop_at(aside);
    h.run();
    assert_eq!(value_of(&h, "Tag name"), "typed");
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Tag name"));
}

/// The right edge of that button.
fn caption_right(h: &Harness<'_, GitExtApp>) -> f64 {
    h.query_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap().x1)
        .max_by(f64::total_cmp)
        .unwrap()
}

#[test]
fn a_dialog_that_grows_keeps_its_top_edge() {
    let dir = make_topic_repo("op-steady");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Merge into current branch...");
    wait_for_label(&mut h, Role::CheckBox, "Show advanced options");
    h.run();
    let top = caption_top(&h);
    click(&mut h, Role::CheckBox, "Show advanced options");
    h.run();
    assert!(
        (caption_top(&h) - top).abs() < 1.0,
        "{top} {}",
        caption_top(&h)
    );
    key(&mut h, Key::Escape);

    open_remotes_dialog(&mut h);
    h.run();
    let (top, right) = (caption_top(&h), caption_right(&h));
    click(
        &mut h,
        Role::Button,
        "Default pull behavior (fetch & merge)",
    );
    h.run();
    assert_eq!(caption_right(&h), right, "the width");
    assert!(
        (caption_top(&h) - top).abs() < 1.0,
        "{top} {}",
        caption_top(&h)
    );
}

/// The text a combo box without a text field shows.
fn shown_in(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::ComboBox, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

#[test]
fn a_combo_box_without_a_text_field_is_used_with_the_keys() {
    let dir = make_topic_repo("op-drop-down");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Create new tag here...");
    wait_for_label(&mut h, Role::ComboBox, "Type of tag");
    h.run();
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");
    h.get_by_role_and_label(Role::ComboBox, "Type of tag")
        .focus();
    h.run();
    key(&mut h, Key::ArrowDown);
    assert_eq!(shown_in(&h, "Type of tag"), "Annotated tag");
    key(&mut h, Key::ArrowUp);
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");

    // Enter opens the list; Escape leaves the choice and the dialog, Enter takes it.
    key(&mut h, Key::Enter);
    assert!(has(&h, Role::ListBoxOption, "Annotated tag"));
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::ListBoxOption, "Annotated tag"));
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");
    key(&mut h, Key::Enter);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    assert!(!has(&h, Role::ListBoxOption, "Annotated tag"));
    assert_eq!(shown_in(&h, "Type of tag"), "Annotated tag");
}

#[test]
fn a_tooltip_does_not_stay_over_a_dialog_that_opens() {
    let dir = make_commit_repo("dlg-tooltip");
    let mut h = open_ops(&dir);
    h.get_by_role_and_label(Role::Button, "Pull options")
        .hover();
    h.run();
    // Its own name, and the tooltip.
    let shown = |h: &Harness<'_, GitExtApp>| {
        painted(h)
            .iter()
            .any(|s| matches!(s, egui::Shape::Text(t) if t.galley.job.text == "Pull options"))
    };
    wait_for(&mut h, "the tooltip", shown);
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    h.run();
    assert!(!shown(&h));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_tree_of_the_settings_scrolls_in_a_small_window() {
    let dir = make_commit_repo("dlg-tree");
    let mut h = open_ops(&dir);
    h.set_size(egui::vec2(640.0, 340.0));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    h.run();
    let last =
        |h: &Harness<'_, GitExtApp>| h.get_by_role_and_label(Role::Button, "Statistics").rect();
    let first = h.get_by_role_and_label(Role::Button, "General").rect();
    assert!(last(&h).bottom() > 340.0, "{:?}", last(&h));
    h.event(egui::Event::PointerMoved(first.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -2000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    for _ in 0..60 {
        h.step();
    }
    assert!(last(&h).bottom() <= 340.0, "{:?}", last(&h));
    // And it can be picked there.
    click(&mut h, Role::Button, "Statistics");
    wait_for_label(&mut h, Role::Label, "Settings - Plugin: Statistics");
    let _ = std::fs::remove_dir_all(dir);
}
