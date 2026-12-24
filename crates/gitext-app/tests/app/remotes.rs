//! The remotes dialog and the remotes of the side panel.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// A value of the git configuration, empty if it is not set.
fn config_of(dir: &Path, key: &str) -> String {
    run(dir, &["config", "--default", "", "--get", key])
        .trim()
        .to_owned()
}

/// A bare repository holding `main` of `dir`, to add as a remote.
fn bare_copy(dir: &Path, name: &str) -> PathBuf {
    let bare = temp_dir(&format!("{name}-origin"));
    run(&bare, &["init", "-q", "--bare", "-b", "main"]);
    run(dir, &["push", "-q", bare.to_str().unwrap(), "main"]);
    bare
}

/// Click the button named `label` that can be clicked: a question repeats the names of the
/// buttons of the dialog under it.
fn click_enabled(h: &mut Harness<'_, GitExtApp>, label: &str) {
    let enabled = |h: &Harness<'_, GitExtApp>| {
        h.query_all_by_role_and_label(Role::Button, label)
            .filter(|n| !n.accesskit_node().is_disabled())
            .count()
    };
    wait_for(h, label, |h| enabled(h) == 1);
    h.query_all_by_role_and_label(Role::Button, label)
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.step();
    h.step();
}

/// Whether anything outside a text field shows `part`.
fn shows_text(h: &Harness<'_, GitExtApp>, part: &str) -> bool {
    h.query_all(egui_kittest::kittest::by()).any(|n| {
        let node = n.accesskit_node();
        // A text field's content is in its runs.
        !matches!(node.role(), Role::TextInput | Role::TextRun)
            && [node.label(), node.value()]
                .into_iter()
                .flatten()
                .any(|text| text.contains(part))
    })
}

#[test]
fn remotes_are_added_edited_deactivated_and_removed_in_the_dialog() {
    let dir = make_commit_repo("rm-dialog");
    let source = bare_copy(&dir, "rm-dialog");
    let source = source.to_str().unwrap();
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    let mut h = open_configured(&conf, &dir);
    open_remotes_dialog(&mut h);
    assert!(button_disabled(&h, "Save changes"), "no name yet");
    assert!(focused(&h, Role::TextInput, "Name"));
    // Nothing else starts while the dialog is up.
    write(&dir, "a.txt", "changed\n");
    press(&mut h, Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp);
    assert!(!h.state().is_stash_busy() && stashes(&dir).is_empty());
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // A new remote is fetched.
    replace_text(&mut h, "Name", "origin");
    replace_text(&mut h, "Url", source);
    key(&mut h, Key::Enter);
    wait_for(&mut h, "the fetch after adding", |_| {
        run(&dir, &["for-each-ref", "refs/remotes"]).contains("refs/remotes/origin/main")
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), source);

    replace_text(&mut h, "Name", "upstream");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the rename", |_| {
        config_of(&dir, "remote.upstream.url") == source
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), "");

    // A push URL of its own, and back to one URL.
    click(&mut h, Role::CheckBox, "Separate Push Url");
    replace_text(&mut h, "Push Url", "/nowhere/push.git");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the push URL", |_| {
        config_of(&dir, "remote.upstream.pushurl") == "/nowhere/push.git"
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.upstream.url"), source);
    click(&mut h, Role::CheckBox, "Separate Push Url");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "no push URL", |_| {
        config_of(&dir, "remote.upstream.pushurl").is_empty()
    });
    manage_settle(&mut h);

    click(&mut h, Role::Button, "Deactivate");
    wait_for(&mut h, "the remote inactive", |h| {
        config_of(&dir, "remote.upstream.url").is_empty() && has(h, Role::Button, "Activate")
    });
    manage_settle(&mut h);
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("upstream/main"));
    click(&mut h, Role::Button, "Activate");
    wait_for(&mut h, "the remote active", |_| {
        config_of(&dir, "remote.upstream.url") == source
    });
    manage_settle(&mut h);

    // Deleting is asked about; Escape keeps the remote.
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"upstream\"");
    escape(&mut h);
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.upstream.url"), source);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"upstream\"");
    click_enabled(&mut h, "Delete");
    wait_for(&mut h, "the remote gone", |_| {
        config_of(&dir, "remote.upstream.url").is_empty()
    });
    manage_settle(&mut h);
    assert_eq!(run(&dir, &["for-each-ref", "refs/remotes"]).trim(), "");
    escape(&mut h);
    wait_for(&mut h, "the dialog closed", |h| {
        !has(h, Role::Button, "Save changes")
    });
    clean_up("rm-dialog", dir);
}

#[test]
fn unsaved_remote_edits_are_asked_about_and_passwords_stay_out_of_messages() {
    let dir = make_commit_repo("rm-secret");
    let secret = "https://ada:hunter2@127.0.0.1:1/x.git";
    run(&dir, &["remote", "add", "origin", "/nowhere/origin.git"]);
    run(&dir, &["remote", "add", "secret", secret]);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let mut h = open_configured(&conf, &dir);
    open_remotes_dialog(&mut h);
    assert_eq!(value_of(&h, "Url"), "/nowhere/origin.git");

    replace_text(&mut h, "Url", "/nowhere/other.git");
    click(&mut h, Role::ListItem, "secret");
    label_with(&mut h, "Discard them?");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(value_of(&h, "Url"), "/nowhere/other.git");
    escape(&mut h);
    label_with(&mut h, "Discard them?");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(value_of(&h, "Url"), "/nowhere/other.git");
    click(&mut h, Role::ListItem, "secret");
    click(&mut h, Role::Button, "Discard changes");
    manage_settle(&mut h);
    assert_eq!(
        value_of(&h, "Url"),
        secret,
        "the field shows what is configured"
    );
    assert!(!shows_text(&h, "hunter2"));
    assert_eq!(config_of(&dir, "remote.origin.url"), "/nowhere/origin.git");

    // A failed add and a failed fetch say nothing of the password.
    click(&mut h, Role::Button, "New remote");
    h.run();
    assert!(focused(&h, Role::TextInput, "Name"));
    replace_text(&mut h, "Name", "bad..name");
    replace_text(&mut h, "Url", secret);
    click(&mut h, Role::Button, "Save changes");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!shows_text(&h, "hunter2"));
    click(&mut h, Role::Button, "OK");
    manage_settle(&mut h);
    replace_text(&mut h, "Name", "third");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the fetch to fail", |h| {
        config_of(&dir, "remote.third.url") == secret
            && !h.state().is_manage_busy()
            && has(h, Role::Button, "OK")
    });
    let log = h.state().process_log().unwrap_or_default().to_owned();
    assert!(log.contains("127.0.0.1"), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
    // The process window's text is among what is looked through.
    assert!(shows_text(&h, "127.0.0.1"));
    assert!(!shows_text(&h, "hunter2"));
    clean_up("rm-secret", dir);
}

#[test]
fn the_default_pull_tab_sets_the_upstream_of_a_branch() {
    let (mut h, dir) = open_branch_fixture("rm-upstream");
    open_remotes_dialog(&mut h);
    click(
        &mut h,
        Role::Button,
        "Default pull behavior (fetch & merge)",
    );
    click(&mut h, Role::ListItem, "unmerged, , ");
    assert!(button_disabled(&h, "Save"));
    click(&mut h, Role::Button, "Remote repository list");
    click(&mut h, Role::ListBoxOption, "origin");
    click(&mut h, Role::Button, "Remote branches");
    click(&mut h, Role::ListBoxOption, "main");
    assert_eq!(
        config_of(&dir, "branch.unmerged.remote"),
        "",
        "not yet saved"
    );
    click(&mut h, Role::Button, "Save");
    wait_for(&mut h, "the upstream", |_| {
        config_of(&dir, "branch.unmerged.merge") == "refs/heads/main"
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "branch.unmerged.remote"), "origin");
    assert!(button_disabled(&h, "Save"));
    clean_up("rm-upstream", dir);
}

#[test]
fn the_menus_of_the_side_panel_manage_fetch_and_toggle_remotes() {
    let (mut h, dir) = open_branch_fixture("rm-tree");
    let origin = config_of(&dir, "remote.origin.url");
    let other = Other::new("rm-tree");
    other.push("news.txt", "n\n", "Remote news");

    pick_from_menu(&mut h, Role::TreeItem, "Remotes", "Manage...");
    wait_for_label(&mut h, Role::Button, "Save changes");
    escape(&mut h);
    manage_settle(&mut h);

    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch");
    wait_for(&mut h, "the fetch", |_| {
        run(&dir, &["log", "-1", "--format=%s", "origin/main"]).trim() == "Remote news"
    });
    manage_settle(&mut h);

    run(&dir, &["update-ref", "refs/remotes/origin/stale", "HEAD"]);
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch and prune");
    label_with(&mut h, "prune the branches of 'origin'");
    escape(&mut h);
    manage_settle(&mut h);
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/stale"));
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch and prune");
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the prune", |_| {
        !run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/stale")
    });
    manage_settle(&mut h);

    pick_from_menu(&mut h, Role::TreeItem, "origin", "Deactivate");
    wait_for(&mut h, "the folder of inactive remotes", |h| {
        has(h, Role::TreeItem, "Inactive")
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), "");
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/main"));
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Activate");
    wait_for(&mut h, "the remote active", |h| {
        config_of(&dir, "remote.origin.url") == origin && !has(h, Role::TreeItem, "Inactive")
    });
    manage_settle(&mut h);

    double_click(&mut h, (Role::TreeItem, "origin"));
    wait_for_label(&mut h, Role::Button, "Save changes");
    clean_up("rm-tree", dir);
}

#[test]
fn manage_remotes_in_the_push_dialog_comes_back_to_it() {
    let (mut h, dir) = open_branch_fixture("rm-from-push");
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, "Manage remotes");
    wait_for_label(&mut h, Role::Button, "Save changes");
    manage_settle(&mut h);
    assert_eq!(value_of(&h, "Name"), "origin");
    escape(&mut h);
    wait_for(&mut h, "the push dialog again", |h| {
        has(h, Role::Button, "Manage remotes") && !has(h, Role::Button, "Save changes")
    });
    clean_up("rm-from-push", dir);
}

#[test]
fn a_disabled_remote_is_deleted_with_all_that_belongs_to_it() {
    let (mut h, dir) = open_branch_fixture("rm-delete-off");
    open_remotes_dialog(&mut h);
    click(&mut h, Role::Button, "Deactivate");
    wait_for(&mut h, "the remote inactive", |h| {
        has(h, Role::Button, "Activate")
    });
    manage_settle(&mut h);
    // `git config --get` would take the name of the section for an option.
    let settings = || run(&dir, &["config", "--list", "--local"]);
    assert!(settings().contains("-remote.origin.url="));
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"origin\"");
    click_enabled(&mut h, "Delete");
    wait_for(&mut h, "the remote gone", |_| {
        !settings().contains("-remote.origin.url=")
    });
    manage_settle(&mut h);
    let config = settings();
    assert!(!config.contains("remote.origin."), "{config}");
    assert_eq!(config_of(&dir, "branch.main.remote"), "");
    assert_eq!(run(&dir, &["for-each-ref", "refs/remotes"]).trim(), "");
    assert!(h.state().message_text().is_none());
    clean_up("rm-delete-off", dir);
}

fn checked(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

/// "Manage remotes", and back again after `change` in the remotes dialog.
fn manage_remotes_and_back(
    h: &mut Harness<'_, GitExtApp>,
    change: impl FnOnce(&mut Harness<'_, GitExtApp>),
) {
    click(h, Role::Button, "Manage remotes");
    wait_for_label(h, Role::Button, "Save changes");
    manage_settle(h);
    change(h);
    escape(h);
    wait_for(h, "the dialog again", |h| {
        has(h, Role::Button, "Manage remotes") && !has(h, Role::Button, "Save changes")
    });
    settle(h);
}

/// Delete the remote the dialog shows.
fn delete_shown_remote(h: &mut Harness<'_, GitExtApp>, name: &str) {
    assert_eq!(value_of(h, "Name"), name);
    click(h, Role::Button, "Delete");
    click_enabled(h, "Delete");
    wait_for(h, "the other remote", |h| value_of(h, "Name") == "origin");
    manage_settle(h);
}

#[test]
fn the_pull_dialog_comes_back_from_manage_remotes_as_it_was_left() {
    let (mut h, dir) = open_branch_fixture("rm-keep-pull");
    run(&dir, &["remote", "add", "second", "/nowhere/second.git"]);
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    replace_text(&mut h, "Remote", "second");
    replace_text(&mut h, "Remote branch", "typed-branch");
    click(
        &mut h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes",
    );
    click(&mut h, Role::RadioButton, "Fetch no tag");
    click(&mut h, Role::CheckBox, "Prune remote branches");

    manage_remotes_and_back(&mut h, |_| {});
    assert_eq!(value_of(&h, "Remote"), "second");
    assert_eq!(value_of(&h, "Remote branch"), "typed-branch");
    assert!(checked(
        &h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes"
    ));
    assert!(checked(&h, Role::RadioButton, "Fetch no tag"));
    assert!(checked(&h, Role::CheckBox, "Prune remote branches"));

    // The chosen remote is gone: the default one, the rest as it was.
    manage_remotes_and_back(&mut h, |h| delete_shown_remote(h, "second"));
    assert_eq!(value_of(&h, "Remote"), "origin");
    assert_eq!(value_of(&h, "Remote branch"), "");
    assert!(checked(&h, Role::RadioButton, "Fetch no tag"));
    assert!(checked(&h, Role::CheckBox, "Prune remote branches"));

    // Closed and opened again, it starts anew.
    escape(&mut h);
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    assert!(!checked(&h, Role::CheckBox, "Prune remote branches"));
    clean_up("rm-keep-pull", dir);
}

#[test]
fn the_push_dialog_comes_back_from_manage_remotes_as_it_was_left() {
    let (mut h, dir) = open_branch_fixture("rm-keep-push");
    run(&dir, &["remote", "add", "second", "/nowhere/second.git"]);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    replace_text(&mut h, "Remote", "second");
    replace_text(&mut h, "to", "elsewhere");
    click(&mut h, Role::Link, "Show options");
    click(&mut h, Role::CheckBox, "Force with lease");

    manage_remotes_and_back(&mut h, |_| {});
    assert_eq!(value_of(&h, "Remote"), "second");
    assert_eq!(value_of(&h, "to"), "elsewhere");
    assert!(checked(&h, Role::CheckBox, "Force with lease"));

    manage_remotes_and_back(&mut h, |h| delete_shown_remote(h, "second"));
    assert_eq!(value_of(&h, "Remote"), "origin");
    assert_eq!(value_of(&h, "to"), "main");
    assert!(checked(&h, Role::CheckBox, "Force with lease"));
    clean_up("rm-keep-push", dir);
}

/// Make `git stash` wait, at the moment it writes `refs/stash`, until [`release_stash`].
fn hold_stash(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let hook = dir.join(".git/hooks/reference-transaction");
    // It gives up after 30 seconds, so that a failing test leaves nothing behind.
    let script = "#!/bin/sh\ngrep -q refs/stash || exit 0\ni=0\n\
                  while [ ! -e .git/go ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\n";
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn release_stash(dir: &Path) {
    std::fs::write(dir.join(".git/go"), "").unwrap();
}

/// Ask for the remotes dialog through whatever lies over the menu bar.
fn force_remotes_dialog(h: &mut Harness<'_, GitExtApp>) {
    h.get_by_role_and_label(Role::Button, "Repository")
        .click_accesskit();
    h.step();
    h.step();
    wait_for_label(h, Role::MenuItem, "Remote repositories...");
    h.get_by_role_and_label(Role::MenuItem, "Remote repositories...")
        .click_accesskit();
    for _ in 0..5 {
        h.step();
    }
}

#[test]
fn the_remotes_dialog_is_refused_while_a_stash_command_runs() {
    let (dir, conf) = make_stash_repo("rm-while-stash");
    run(&dir, &["config", "core.hooksPath", ".git/hooks"]);
    hold_stash(&dir);
    let mut h = open_configured(&conf, &dir);
    // The toolbar's stash, then the Stash window's.
    for window in [false, true] {
        let _ = std::fs::remove_file(dir.join(".git/go"));
        // Not the same twice: two equal stashes made within a second are one commit.
        write(&dir, "a.txt", &format!("changed, window: {window}\n"));
        if window {
            click(&mut h, Role::Button, "Manage stashes");
            stash_button(&mut h, "Stash all changes");
        } else {
            stash_menu(&mut h, "Stash");
        }
        wait_for(&mut h, "the command", |h| h.state().is_stash_busy());
        force_remotes_dialog(&mut h);
        assert!(!has(&h, Role::Button, "Save changes"), "window: {window}");
        assert!(h.state().is_stash_busy() && !h.state().is_manage_busy());
        if window {
            // "Manage remotes" of a pull dialog is refused the same way: the dialog stays.
            // (`press` would wait for the spinner to stop.)
            h.key_press_modifiers(Modifiers::COMMAND, Key::ArrowDown);
            wait_for_label(&mut h, Role::Button, "Manage remotes");
            h.get_by_role_and_label(Role::Button, "Manage remotes")
                .click_accesskit();
            for _ in 0..5 {
                h.step();
            }
            wait_for(&mut h, "the pull dialog back", |h| {
                has(h, Role::Button, "Manage remotes") && !h.state().is_remote_busy()
            });
            assert!(!has(&h, Role::Button, "Save changes"));
            h.key_press(Key::Escape);
            for _ in 0..3 {
                h.step();
            }
            assert!(!has(&h, Role::Button, "Manage remotes"));
        }

        release_stash(&dir);
        wait_stashes(&mut h, &dir, if window { 2 } else { 1 });
        settle(&mut h);
        // The same clicks open it once nothing runs.
        force_remotes_dialog(&mut h);
        wait_for_label(&mut h, Role::Button, "Save changes");
        manage_settle(&mut h);
        escape(&mut h);
        wait_for(&mut h, "the dialog closed", |h| {
            !has(h, Role::Button, "Save changes")
        });
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn remotes_without_fetched_branches_are_in_the_side_panel() {
    let (mut h, dir) = open_branch_fixture("rm-empty");
    let url = config_of(&dir, "remote.origin.url");
    for name in ["zz", "backup"] {
        run(&dir, &["remote", "add", name, &url]);
    }
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "zz");
    let top = |h: &Harness<'_, GitExtApp>, name: &str| {
        h.get_by_role_and_label(Role::TreeItem, name).rect().top()
    };
    assert!(top(&h, "backup") < top(&h, "origin"));
    assert!(top(&h, "origin") < top(&h, "zz"));

    // With its menu: fetching brings its branches, under the one row.
    pick_from_menu(&mut h, Role::TreeItem, "backup", "Fetch");
    wait_for(&mut h, "the fetch", |_| {
        run(&dir, &["for-each-ref", "refs/remotes"]).contains("backup/main")
    });
    manage_settle(&mut h);
    assert_eq!(
        h.query_all_by_role_and_label(Role::TreeItem, "backup")
            .count(),
        1
    );
    clean_up("rm-empty", dir);
}
