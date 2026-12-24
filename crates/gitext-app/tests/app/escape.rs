//! Escape in a dialog with a list open closes the list only; the next one closes the dialog.
//! (The settings dialog's is in `settings.rs`.)

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

/// A row of an open folder browser.
const UP: &str = "folder ..";

/// Click `opener` (the `nth` button of that name), see the list by `shown`, press Escape: the
/// list is gone and the dialog, known by its button `dialog`, is still there.
fn closes_first(
    h: &mut Harness<'_, GitExtApp>,
    (opener, nth): (&str, usize),
    shown: (Role, &str),
    dialog: &str,
) {
    wait_for_label(h, Role::Button, opener);
    h.run();
    let button = h.query_all_by_role_and_label(Role::Button, opener).nth(nth);
    button.unwrap().click();
    h.run();
    assert!(has(h, shown.0, shown.1), "{opener}: the list is not open");
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(h, shown.0, shown.1), "{opener}: the list stays");
    assert!(
        has(h, Role::Button, dialog),
        "{opener}: the dialog went too"
    );
}

fn then_the_dialog(h: &mut Harness<'_, GitExtApp>, dialog: &str) {
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(h, Role::Button, dialog), "the dialog stays");
}

/// The start page with histories to list.
fn start_page(name: &str) -> (Harness<'static, GitExtApp>, String) {
    let conf = temp_dir(name);
    let folder = temp_dir(&format!("{name}-folder"));
    std::fs::create_dir(folder.join("below")).unwrap();
    let folder = folder.display().to_string();
    let clone = format!("source={folder}/below\ndestination={folder}\n");
    std::fs::write(conf.join("clone.txt"), clone).unwrap();
    std::fs::write(conf.join("recent.txt"), format!("{folder}\n")).unwrap();
    let app = GitExtApp::with_options(options(Some(&conf), None));
    let mut h = builder().with_step_dt(0.05).build_eframe(|_cc| app);
    h.run();
    (h, folder)
}

#[test]
fn escape_in_the_lists_of_the_clone_dialog() {
    let (mut h, folder) = start_page("escape-clone");
    click(&mut h, Role::Link, "Clone repository...");
    let source = format!("{folder}/below");
    // The destinations are the folders the recent repositories lie in.
    let parent = std::path::Path::new(&folder).parent().unwrap();
    let parent = parent.display().to_string();
    let history: [(&str, &str); 2] = [
        ("Repository history", &source),
        ("Destination history", &parent),
    ];
    for (arrow, item) in history {
        closes_first(&mut h, (arrow, 0), (Role::ListBoxOption, item), "Clone");
    }
    closes_first(
        &mut h,
        ("Branches", 0),
        (Role::ListBoxOption, "(none: don't checkout after clone)"),
        "Clone",
    );
    for nth in [0, 1] {
        closes_first(&mut h, ("Browse", nth), (Role::Button, UP), "Clone");
    }
    then_the_dialog(&mut h, "Clone");
}

#[test]
fn escape_in_the_lists_of_the_open_dialog() {
    let (mut h, folder) = start_page("escape-open");
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    closes_first(
        &mut h,
        ("Recent folders", 0),
        (Role::ListBoxOption, &folder),
        "Cancel",
    );
    closes_first(&mut h, ("Browse...", 0), (Role::Button, UP), "Cancel");
    then_the_dialog(&mut h, "Cancel");
}

#[test]
fn escape_in_the_lists_of_the_create_repository_dialog() {
    let (mut h, folder) = start_page("escape-init");
    click(&mut h, Role::Link, "Create new repository...");
    closes_first(
        &mut h,
        ("Directory history", 0),
        (Role::ListBoxOption, &folder),
        "Create",
    );
    closes_first(&mut h, ("Browse", 0), (Role::Button, UP), "Create");
    then_the_dialog(&mut h, "Create");
}

#[test]
fn escape_in_the_folder_list_of_the_remotes_dialog() {
    let (mut h, _) = open_branch_fixture("escape-remotes");
    open_remotes_dialog(&mut h);
    closes_first(&mut h, ("Browse", 0), (Role::Button, UP), "Save changes");
    then_the_dialog(&mut h, "Save changes");
}

#[test]
fn escape_in_the_folder_list_of_the_new_worktree_dialog() {
    let (mut h, _) = open_fixture("escape-worktree");
    click(&mut h, Role::Button, "Worktrees");
    click(&mut h, Role::Button, "Create...");
    let dialog = "Create the new worktree";
    wait_for_label(&mut h, Role::Button, dialog);
    closes_first(&mut h, ("Browse", 0), (Role::Button, UP), dialog);
    then_the_dialog(&mut h, dialog);
}
