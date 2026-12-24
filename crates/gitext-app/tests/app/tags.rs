//! Tags.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

fn origin_of(dir: &Path) -> PathBuf {
    PathBuf::from(run(dir, &["remote", "get-url", "origin"]).trim())
}

/// Right click `subject` in the grid and open "Create new tag here...".
fn create_tag_here(h: &mut Harness<'_, GitExtApp>, subject: &str) {
    settle(h);
    right_click(h, (Role::ListItem, subject));
    click(h, Role::MenuItem, "Create new tag here...");
    wait_for_label(h, Role::TextInput, "Tag name");
}

fn pick_tag_kind(h: &mut Harness<'_, GitExtApp>, kind: &str) {
    click(h, Role::ComboBox, "Type of tag");
    h.get_by_label(kind).click();
    settle(h);
}

fn submit_tag(h: &mut Harness<'_, GitExtApp>, done: impl Fn() -> bool) {
    wait_for(h, "an enabled button", |h| {
        !button_disabled(h, "Create tag")
    });
    click(h, Role::Button, "Create tag");
    wait_for(h, "the tag", |h| !h.state().is_tag_busy() && done());
    wait_for(h, "the dialog closed", |h| {
        !has(h, Role::TextInput, "Tag name")
    });
}

#[test]
fn tags_of_each_kind_are_created_checked_moved_and_pushed() {
    let (mut h, dir) = open_branch_fixture("tag-create");
    let license = commit_hex(&dir, "Add license");

    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "bad name");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("is not valid tag name")
            .next()
            .is_some()
            && button_disabled(h, "Create tag")
    });
    replace_text(&mut h, "Tag name", "v1.0");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("already exists")
            .next()
            .is_some()
    });
    // "Force" allows the name of a tag that is there.
    click(&mut h, Role::CheckBox, "Force");
    wait_for(&mut h, "an enabled button", |h| {
        !button_disabled(h, "Create tag")
    });
    click(&mut h, Role::CheckBox, "Force");
    replace_text(&mut h, "Tag name", "light");
    submit_tag(&mut h, || tags(&dir).contains(&"light".to_owned()));
    assert_eq!(run(&dir, &["cat-file", "-t", "light"]).trim(), "commit");
    assert_eq!(run(&dir, &["rev-parse", "light"]).trim(), license.trim());

    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "noted");
    pick_tag_kind(&mut h, "Annotated tag");
    h.get_by_role_and_label(Role::MultilineTextInput, "Message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Message")
        .type_text("A note on it");
    h.run();
    submit_tag(&mut h, || tags(&dir).contains(&"noted".to_owned()));
    let object = run(&dir, &["cat-file", "tag", "noted"]);
    assert!(object.contains("A note on it"), "{object}");

    // Signed, with an SSH key, the configured one and a named one.
    let key = dir.join(".git/test-key");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(made.success());
    let key = key.to_str().unwrap().to_owned();
    run(&dir, &["config", "gpg.format", "ssh"]);
    run(&dir, &["config", "user.signingkey", &key]);
    let signed = |tag: &str| run(&dir, &["cat-file", "tag", tag]).contains("BEGIN SSH SIGNATURE");
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "signed");
    pick_tag_kind(&mut h, "Sign with default GPG");
    submit_tag(&mut h, || tags(&dir).contains(&"signed".to_owned()));
    assert!(signed("signed"));
    run(&dir, &["config", "--unset", "user.signingkey"]);
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "signed-with");
    pick_tag_kind(&mut h, "Sign with specific GPG");
    replace_text(&mut h, "Specific Key Id", &key);
    submit_tag(&mut h, || tags(&dir).contains(&"signed-with".to_owned()));
    assert!(signed("signed-with"));

    // A revision the history does not name is left to git.
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "parent");
    replace_text(&mut h, "Create tag at this revision", "main~1");
    submit_tag(&mut h, || tags(&dir).contains(&"parent".to_owned()));
    assert_eq!(
        run(&dir, &["rev-parse", "parent"]),
        run(&dir, &["rev-parse", "main~1"])
    );

    // Move a tag and push it.
    let other = commit_hex(&dir, "Add lines");
    create_tag_here(&mut h, "Add lines");
    replace_text(&mut h, "Tag name", "light");
    click(&mut h, Role::CheckBox, "Force");
    click(&mut h, Role::CheckBox, "Push tag to 'origin'");
    let origin = origin_of(&dir);
    submit_tag(&mut h, || {
        run(&origin, &["tag", "--list", "light"]).trim() == "light"
    });
    assert_eq!(run(&origin, &["rev-parse", "light"]).trim(), other.trim());
    wait_for(&mut h, "the process window closed", |h| {
        h.state().process_log().is_none()
    });

    // Ctrl+T and the Commands menu open the same dialog; Escape does nothing.
    let before = tags(&dir);
    h.key_press_modifiers(Modifiers::COMMAND, Key::T);
    replace_text(&mut h, "Tag name", "never");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(!has(&h, Role::TextInput, "Tag name"));
    command_menu(&mut h, "Create tag...");
    wait_for_label(&mut h, Role::TextInput, "Tag name");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert_eq!(tags(&dir), before);
    clean_up("tag-create", dir);
}

#[test]
fn tags_are_shown_pushed_and_deleted_from_the_side_panel_and_menus() {
    let (mut h, dir) = open_branch_fixture("tag-tree");
    let origin = origin_of(&dir);
    let tag = "refs/tags/v1.0";

    // The message of an annotated tag is below its commit's.
    click(&mut h, Role::TreeItem, tag);
    wait_for(&mut h, "the tag's message", |h| {
        h.query_all_by_label("v1.0: Release 1.0").next().is_some()
    });
    pick_from_menu(&mut h, Role::TreeItem, tag, "Show tag details...");
    wait_for(&mut h, "the details", |h| {
        h.query_all_by_label_contains("Commit:").next().is_some()
    });
    assert!(
        h.query_all_by_label_contains("Release 1.0")
            .next()
            .is_some()
    );
    h.run();
    // The other "Close" is the cross in the caption.
    assert!(
        h.query_all_by_role_and_label(Role::Button, "Close")
            .any(|n| n.accesskit_node().is_focused())
    );
    h.key_press(Key::Escape);
    settle(&mut h);
    pick_from_menu(&mut h, Role::TreeItem, tag, "Checkout tag revision...");
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.key_press(Key::Escape);
    settle(&mut h);
    pick_from_menu(&mut h, Role::TreeItem, tag, "Create branch...");
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    h.key_press(Key::Escape);
    settle(&mut h);

    for (item, button) in [
        ("Merge into current branch...", "Merge"),
        ("Reset current branch to here...", "OK"),
    ] {
        pick_from_menu(&mut h, Role::TreeItem, tag, item);
        wait_for_label(&mut h, Role::Button, button);
        h.key_press(Key::Escape);
        settle(&mut h);
        assert!(!has(&h, Role::Button, button), "{item}");
    }

    pick_from_menu(&mut h, Role::TreeItem, tag, "Push tag...");
    wait_for_label(&mut h, Role::ComboBox, "Remote");
    h.run();
    assert!(focused(&h, Role::ComboBox, "Remote"));
    key(&mut h, Key::Enter);
    wait_for(&mut h, "the pushed tag", |h| {
        !h.state().is_tag_busy() && run(&origin, &["tag", "--list"]).contains("v1.0")
    });
    wait_for(&mut h, "the process window closed", |h| {
        h.state().process_log().is_none()
    });

    // Escape leaves it alone.
    click(&mut h, Role::TreeItem, tag);
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    assert_eq!(value_of(&h, "Select tags"), "v1.0");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(tags(&dir).contains(&"v1.0".to_owned()));

    pick_from_menu(&mut h, Role::TreeItem, tag, "Delete tag...");
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    click(
        &mut h,
        Role::CheckBox,
        "Delete tag also from the following remote:",
    );
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the tag gone on both sides", |h| {
        !h.state().is_tag_busy()
            && !tags(&dir).contains(&"v1.0".to_owned())
            && run(&origin, &["tag", "--list"]).trim().is_empty()
    });
    wait_for(&mut h, "the node gone", |h| !has(h, Role::TreeItem, tag));

    // Several at once, from the Commands menu; an unknown name is refused.
    run(&dir, &["tag", "one"]);
    run(&dir, &["tag", "two"]);
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "refs/tags/two");
    command_menu(&mut h, "Delete tag...");
    replace_text(&mut h, "Select tags", "one nope");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("is not a tag")
            .next()
            .is_some()
    });
    replace_text(&mut h, "Select tags", "one two");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "both gone", |h| {
        !h.state().is_tag_busy() && tags(&dir) == ["v0.1"]
    });
    clean_up("tag-tree", dir);
}
