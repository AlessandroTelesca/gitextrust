//! Pushing branches and tags, and deleting remote branches.

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn pushing_a_new_branch_asks_and_sets_the_upstream() {
    let (mut h, dir) = open_branch_fixture("rm-push-new");
    run(&dir, &["checkout", "-q", "-b", "fresh"]);
    commit_file(&dir, "fresh.txt", "f\n", "Fresh work");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);

    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    wait_for_label(&mut h, Role::TextInput, "Branch to push");
    assert_eq!(value_of(&h, "Branch to push"), "fresh");
    assert_eq!(value_of(&h, "to"), "fresh");
    click(&mut h, Role::Button, "Push");
    wait_for_label(
        &mut h,
        Role::Label,
        "The branch you are about to push seems to be a new branch for the remote.\n\
         Are you sure you want to push this branch?",
    );
    click(&mut h, Role::Button, "Yes");
    wait_for_label(
        &mut h,
        Role::Label,
        "The branch fresh does not have a tracking reference. Do you want to add a tracking \
         reference to fresh?",
    );
    click(&mut h, Role::Button, "Yes");
    let origin = temp_path("rm-push-new-origin");
    wait_remote(&mut h, "the push", || {
        rev(&origin, "refs/heads/fresh") == rev(&dir, "refs/heads/fresh")
    });
    assert!(h.state().process_log().is_none());
    assert!(!has(&h, Role::TextInput, "Branch to push"));
    assert_eq!(run(&dir, &["config", "branch.fresh.remote"]), "origin");
    assert_eq!(
        run(&dir, &["config", "branch.fresh.merge"]),
        "refs/heads/fresh"
    );
    wait_for_label(&mut h, Role::Label, "refs/heads/fresh (0↑↓)");

    // A commit counts up, pushing it counts down again.
    commit_file(&dir, "fresh.txt", "ff\n", "More fresh work");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::Label, "refs/heads/fresh (1↑)");
    click(&mut h, Role::Button, "1↑");
    wait_for_label(&mut h, Role::TextInput, "Branch to push");
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, "refs/heads/fresh (0↑↓)");
    wait_remote(&mut h, "the second push", || true);
    clean_up("rm-push-new", dir);
}

#[test]
fn a_rejected_push_offers_to_pull_or_force_with_lease() {
    let (mut h, dir) = open_branch_fixture("rm-rejected");
    let origin = temp_path("rm-rejected-origin");
    let other = Other::new("rm-rejected");
    other.push("theirs.txt", "t\n", "Theirs one");
    commit_file(&dir, "mine.txt", "m\n", "Mine one");
    let title = "Push was rejected from \"origin\"";

    // Merge the remote changes, then push again without being asked.
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_for_label(&mut h, Role::Label, title);
    click(&mut h, Role::Button, "Pull with merge");
    wait_remote(&mut h, "the pull and push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert!(dir.join("theirs.txt").exists());
    assert!(h.state().process_log().is_none());

    // Overwrite them. The lease holds only for what has been fetched.
    other.push("theirs2.txt", "t\n", "Theirs two");
    commit_file(&dir, "mine2.txt", "m\n", "Mine two");
    run(&dir, &["fetch", "-q"]);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_for_label(&mut h, Role::Label, title);
    assert!(has(
        &h,
        Role::Button,
        "Pull with the default pull action (merge)"
    ));
    click(&mut h, Role::Button, "Force push with lease");
    wait_remote(&mut h, "the forced push", || {
        rev(&origin, "refs/heads/main") == rev(&dir, "refs/heads/main")
    });
    assert!(h.state().process_log().is_none());
    assert!(!has(&h, Role::Label, title));
    clean_up("rm-rejected", dir);
}

#[test]
fn tags_are_pushed_one_at_a_time_or_all() {
    let (mut h, dir) = open_branch_fixture("rm-tags");
    let origin = temp_path("rm-tags-origin");
    assert!(rev(&origin, "refs/tags/v1.0").is_empty());
    let open = |h: &mut Harness<'_, GitExtApp>| {
        press(h, Modifiers::COMMAND, Key::ArrowUp);
        click(h, Role::Button, "Push tags");
        wait_for_label(h, Role::TextInput, "Tag to push");
    };
    open(&mut h);
    click(&mut h, Role::Button, "Push");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("select a tag"));
    click(&mut h, Role::Button, "OK");
    replace_text(&mut h, "Tag to push", "v1.0");
    click(&mut h, Role::Button, "Push");
    wait_remote(&mut h, "the tag", || {
        !rev(&origin, "refs/tags/v1.0").is_empty()
    });
    assert!(rev(&origin, "refs/tags/v0.1").is_empty());

    open(&mut h);
    replace_text(&mut h, "Tag to push", "[ All ]");
    click(&mut h, Role::Button, "Push");
    wait_remote(&mut h, "all tags", || {
        !rev(&origin, "refs/tags/v0.1").is_empty()
    });
    assert!(h.state().process_log().is_none());
    clean_up("rm-tags", dir);
}

#[test]
fn a_remote_branch_is_deleted_from_the_tree_after_confirming() {
    let (mut h, dir) = open_branch_fixture("rm-delete");
    let origin = temp_path("rm-delete-origin");
    let confirm = "Delete branch(es) from remote repository";
    let topic = "refs/remotes/origin/topic";

    right_click(&mut h, tree_item(topic));
    click(&mut h, Role::MenuItem, "Delete remote branch...");
    wait_for_label(&mut h, Role::CheckBox, confirm);
    assert!(button_disabled(&h, "Delete"));
    click(&mut h, Role::CheckBox, confirm);
    click(&mut h, Role::Button, "Delete");
    // Topic is not merged into HEAD.
    wait_for_label(&mut h, Role::Label, "Delete remote branches");
    click(&mut h, Role::Button, "No");
    assert!(!rev(&origin, "refs/heads/topic").is_empty());
    click(&mut h, Role::Button, "Delete");
    click(&mut h, Role::Button, "Yes");
    wait_remote(&mut h, "topic to go", || {
        rev(&origin, "refs/heads/topic").is_empty()
    });
    assert!(!has(&h, Role::TreeItem, topic));
    assert!(!has(&h, Role::TextInput, "Select branches"));

    // With the local branch that tracks it, which has its own dialog.
    right_click(&mut h, tree_item("refs/remotes/origin/feature"));
    click(&mut h, Role::MenuItem, "Delete remote branch...");
    click(&mut h, Role::CheckBox, confirm);
    click(
        &mut h,
        Role::CheckBox,
        "Delete local tracking branch (if available)",
    );
    // Feature is merged into HEAD: no question.
    click(&mut h, Role::Button, "Delete");
    wait_for_label(&mut h, Role::Label, "Delete branch");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "feature");
    assert!(rev(&origin, "refs/heads/feature").is_empty());
    clean_up("rm-delete", dir);
}

#[test]
fn a_rejected_push_is_not_repeated_after_a_pull_with_conflicts() {
    let prefs = "autostash=yes\non_rejected=merge\n";
    let (mut h, dir) = open_remote_fixture("fx-no-push", prefs);
    let origin = temp_path("fx-no-push-origin");
    clash_with_uncommitted_change("fx-no-push", &dir);
    commit_file(&dir, "mine.txt", "m\n", "Mine");
    let theirs = rev(&origin, "refs/heads/main");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_until(&mut h, "the warning", |app| app.message_text().is_some());
    assert!(!h.state().is_remote_busy(), "nothing runs behind it");
    let text = close_message(&mut h);
    assert!(text.contains("stash list"), "{text}");
    assert!(text.contains("The push was not repeated."), "{text}");

    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    assert!(!h.state().is_remote_busy());
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::Label, "Unresolved merge conflicts");
    assert!(h.state().process_log().is_none());
    assert_eq!(rev(&origin, "refs/heads/main"), theirs);
    clean_up("fx-no-push", dir);
}

#[test]
fn aborting_a_push_that_the_server_has_accepted_says_so() {
    const TEXT: &str = "Aborted. The remote may already have received the push; fetch to check.";
    let (mut h, dir) = open_branch_fixture("fx-abort-push");
    let origin = temp_path("fx-abort-push-origin");
    let marker = dir.join(".git/received");
    let script = format!("touch '{}'\nsleep 60", marker.display());
    hook(&origin.join("hooks"), "post-receive", &script);
    commit_file(&dir, "f.txt", "f\n", "Sent");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_until(&mut h, "the hook", |_| marker.exists());
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    wait_for_label(&mut h, Role::Label, TEXT);
    assert!(
        h.state()
            .process_log()
            .unwrap()
            .ends_with(&format!("\n{TEXT}\n"))
    );
    assert_eq!(
        rev(&origin, "refs/heads/main"),
        rev(&dir, "refs/heads/main")
    );
    clean_up("fx-abort-push", dir);
}

#[test]
fn a_push_url_that_differs_does_not_loop_pulling_and_pushing() {
    let (mut h, dir) = open_remote_fixture("fx-pushurl", "on_rejected=merge\n");
    let origin = temp_path("fx-pushurl-origin");
    // Where git pushes has a commit that where it pulls from does not.
    let elsewhere = temp_path("fx-pushurl-elsewhere");
    let _ = std::fs::remove_dir_all(&elsewhere);
    let (from, to) = (origin.to_str().unwrap(), elsewhere.to_str().unwrap());
    run(&std::env::temp_dir(), &["clone", "-q", "--bare", from, to]);
    let other = temp_path("fx-pushurl-work");
    let _ = std::fs::remove_dir_all(&other);
    let work = other.to_str().unwrap();
    run(
        &std::env::temp_dir(),
        &["clone", "-q", "-b", "main", to, work],
    );
    commit_file(&other, "only-there.txt", "o\n", "Only there");
    run(&other, &["push", "-q", "origin", "main"]);
    run(&dir, &["config", "remote.origin.pushurl", to]);
    hook(
        &dir.join(".git/hooks"),
        "pre-push",
        "echo push >> .git/pushes",
    );
    commit_file(&dir, "f.txt", "f\n", "Mine");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    let title = "Push was rejected from \"origin\"";
    wait_for_label(&mut h, Role::Label, title);
    // Pushed, pulled and pushed once more, then asked.
    assert_eq!(read(dir.join(".git/pushes")), "push\npush\n");
    // The same holds for a pull that was chosen in the question.
    click(&mut h, Role::Button, "Pull with merge");
    wait_until(&mut h, "the next push", |_| {
        read(dir.join(".git/pushes")).lines().count() == 3
    });
    wait_for_label(&mut h, Role::Label, title);
    assert_eq!(read(dir.join(".git/pushes")).lines().count(), 3);
    click(&mut h, Role::Button, "Cancel");
    let _ = std::fs::remove_dir_all(&elsewhere);
    let _ = std::fs::remove_dir_all(&other);
    clean_up("fx-pushurl", dir);
}

#[test]
fn force_pushing_tags_asks_first() {
    let (mut h, dir) = open_branch_fixture("fx-tags");
    let origin = temp_path("fx-tags-origin");
    let question = "Force push replaces tags that already exist on the remote. Do you want to \
                    force push?";
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, "Push tags");
    replace_text(&mut h, "Tag to push", "v1.0");
    click(&mut h, Role::CheckBox, "Force push");
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, question);
    click(&mut h, Role::Button, "No");
    assert!(!h.state().is_remote_busy());
    assert!(rev(&origin, "refs/tags/v1.0").is_empty());
    // The dialog is still there.
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, question);
    click(&mut h, Role::Button, "Yes");
    wait_remote(&mut h, "the tag", || {
        !rev(&origin, "refs/tags/v1.0").is_empty()
    });
    clean_up("fx-tags", dir);
}

#[test]
fn a_push_without_a_remote_says_where_to_add_one() {
    let dir = make_commit_repo("push-no-remote");
    let mut h = open_app(&dir);
    wait_until(&mut h, "the history", loaded);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    click(&mut h, Role::Button, "Push");
    let text = close_message(&mut h);
    assert!(text.contains("\"Manage remotes\""), "{text}");
    assert!(!text.contains("not implemented"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_push_dialog_keeps_its_top_edge_between_its_pages() {
    let (mut h, dir, origin) = open_multiple_fixture("push-steady");
    let bottom = |h: &Harness<'_, GitExtApp>| {
        h.get_by_role_and_label(Role::Button, "Push")
            .accesskit_node()
            .bounding_box()
            .unwrap()
            .y1
    };
    for height in [573.0, 900.0] {
        h.set_size(Vec2::new(923.0, height as f32));
        h.run();
        press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
        wait_for_label(&mut h, Role::Button, "Push multiple branches");
        h.run();
        let top = caption_top(&h);
        for _ in 0..2 {
            click(&mut h, Role::Button, "Push multiple branches");
            wait_for_label(&mut h, Role::CheckBox, "Push one");
            h.run();
            assert!(
                (caption_top(&h) - top).abs() < 1.0,
                "{height}: {top} {}",
                caption_top(&h)
            );
            assert!(bottom(&h) < height - 4.0, "{height}: {}", bottom(&h));
            click(&mut h, Role::Button, "Push branches");
            h.run();
            assert!(
                (caption_top(&h) - top).abs() < 1.0,
                "{height}: {top} {}",
                caption_top(&h)
            );
        }
        key(&mut h, Key::Escape);
    }
    let _ = std::fs::remove_dir_all(origin);
    clean_up("push-steady", dir);
}
