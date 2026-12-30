//! Fetch and pull against local bare repositories.

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::support::*;

#[test]
fn fetching_from_the_pull_button_shows_the_new_commits_and_counts() {
    let (mut h, dir) = open_branch_fixture("rm-fetch");
    let other = Other::new("rm-fetch");
    other.push("news.txt", "n\n", "Remote news");
    wait_for_label(&mut h, Role::Label, "refs/heads/main (0↑↓)");

    click(&mut h, Role::Button, "Pull options");
    wait_for_label(&mut h, Role::MenuItem, "Fetch and prune all");
    // With one remote there is nothing "all" would add.
    assert!(!has(&h, Role::MenuItem, "Fetch all"));
    click(&mut h, Role::MenuItem, "Fetch");
    wait_for_label(&mut h, Role::ListItem, "Remote news");
    wait_for_label(&mut h, Role::Label, "refs/heads/main (1↓)");
    wait_for_label(&mut h, Role::Label, "refs/remotes/origin/main (1↑)");
    // The push button counts too.
    wait_for_label(&mut h, Role::Button, "1↓");
    wait_remote(&mut h, "the fetch", || true);
    assert!(h.state().process_log().is_none(), "closes on success");

    // "Keep dialog open" holds the window until the box is cleared.
    other.push("more.txt", "m\n", "More news");
    // Slow enough to reach the box while git runs.
    let slow = "sleep 1; git-upload-pack";
    run(&dir, &["config", "remote.origin.uploadpack", slow]);
    pull_menu(&mut h, "Fetch");
    wait_for_label(&mut h, Role::CheckBox, "Keep dialog open");
    click(&mut h, Role::CheckBox, "Keep dialog open");
    wait_remote(&mut h, "the second fetch", || true);
    assert!(h.state().process_log().is_some(), "kept open");
    run(&dir, &["config", "--unset", "remote.origin.uploadpack"]);
    click(&mut h, Role::Button, "OK");
    pull_menu(&mut h, "Fetch");
    wait_remote(&mut h, "the third fetch", || true);
    assert!(
        h.state()
            .process_log()
            .unwrap()
            .starts_with("git fetch origin\n")
    );
    click(&mut h, Role::CheckBox, "Keep dialog open");
    assert!(h.state().process_log().is_none());

    // The chosen default action is the button's own from then on.
    click(&mut h, Role::Button, "Pull options");
    let submenu = "Set default Pull button action";
    wait_for_label(&mut h, Role::MenuItem, submenu);
    h.get_by_role_and_label(Role::MenuItem, submenu).hover();
    h.step();
    h.step();
    // The same names as the entries above it: the submenu's come last.
    h.query_all_by_role_and_label(Role::MenuItem, "Fetch and prune all")
        .last()
        .unwrap()
        .click();
    h.step();
    h.step();
    wait_for_label(&mut h, Role::Button, "Fetch and prune all (F8)");
    run(&other.0, &["push", "-q", "origin", "--delete", "topic"]);
    assert!(has_ref(&dir, "refs/remotes/origin/topic"));
    click(&mut h, Role::Button, "Fetch and prune all (F8)");
    wait_for_label(&mut h, Role::Label, "Prune remote branches from [ All ]");
    click(&mut h, Role::Button, "Yes");
    wait_remote(&mut h, "the prune", || {
        !has_ref(&dir, "refs/remotes/origin/topic")
    });
    assert!(!has(&h, Role::TreeItem, "refs/remotes/origin/topic"));
    clean_up("rm-fetch", dir);
}

#[test]
fn pulling_merges_or_rebases_and_stops_at_fast_forward_only() {
    let (mut h, dir) = open_branch_fixture("rm-pull");
    let other = Other::new("rm-pull");
    other.push("theirs.txt", "t\n", "Theirs one");
    commit_file(&dir, "mine.txt", "m\n", "Mine one");
    let before = rev(&dir, "refs/heads/main");

    // `pull.ff=only` turns the dialog's merge into fast-forward only.
    run(&dir, &["config", "pull.ff", "only"]);
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(
        &mut h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes",
    );
    click(&mut h, Role::Button, "Pull");
    wait_for_label(&mut h, Role::Label, "Failed");
    wait_remote(&mut h, "the refusal", || true);
    let log = h.state().process_log().unwrap();
    assert!(log.starts_with("git pull --ff-only origin\n"), "{log}");
    assert!(log.contains("fast-forward"), "{log}");
    assert_eq!(rev(&dir, "refs/heads/main"), before);
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    run(&dir, &["config", "--unset", "pull.ff"]);

    // F8 runs the default action: merge.
    press(&mut h, Modifiers::NONE, Key::F8);
    wait_remote(&mut h, "the merge", || {
        run(&dir, &["rev-list", "--parents", "-n1", "HEAD"])
            .split(' ')
            .count()
            == 3
    });
    assert!(h.state().process_log().is_none());
    assert!(dir.join("theirs.txt").exists());

    // Rebasing that merge commit is asked about.
    other.push("theirs2.txt", "t\n", "Theirs two");
    let merged = rev(&dir, "refs/heads/main");
    pull_menu(&mut h, "Pull - rebase");
    wait_for_label(&mut h, Role::Label, "Rebase merge commit?");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(rev(&dir, "refs/heads/main"), merged);

    run(&dir, &["reset", "-q", "--hard", "origin/main"]);
    commit_file(&dir, "mine2.txt", "m\n", "Mine two");
    pull_menu(&mut h, "Pull - rebase");
    wait_remote(&mut h, "the rebase", || {
        dir.join("theirs2.txt").exists()
            && run(&dir, &["log", "--format=%s", "-n2"]) == "Mine two\nTheirs two"
    });
    assert!(h.state().process_log().is_none());
    wait_for_label(&mut h, Role::Label, "refs/heads/main (1↑)");

    // A detached head has nothing to merge into.
    run(&dir, &["checkout", "-q", "--detach"]);
    pull_menu(&mut h, "Pull - merge");
    wait_for_label(&mut h, Role::Label, "Not on a branch");
    click(&mut h, Role::Button, "Checkout branch");
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    assert!(!has(&h, Role::Label, "Not on a branch"));
    clean_up("rm-pull", dir);
}

#[test]
fn a_conflicting_pull_offers_the_conflicts_dialog() {
    let (mut h, dir) = open_branch_fixture("rm-conflict");
    let other = Other::new("rm-conflict");
    other.push("clash.txt", "theirs\n", "Theirs");
    commit_file(&dir, "clash.txt", "mine\n", "Mine");
    pull_menu(&mut h, "Pull - merge");
    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    assert!(h.state().process_log().unwrap().contains("CONFLICT"));
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::ListItem, "clash.txt");
    assert!(h.state().process_log().is_none());
    clean_up("rm-conflict", dir);
}

#[test]
fn counts_beside_branches_follow_commits_and_fetches() {
    let (mut h, dir) = open_branch_fixture("rm-counts");
    let other = Other::new("rm-counts");
    wait_for_label(&mut h, Role::Label, "refs/heads/main (0↑↓)");
    wait_for_label(&mut h, Role::Label, "refs/remotes/origin/main (0↓↑)");
    // Without an upstream there is nothing to count.
    assert!(!has(&h, Role::Label, "refs/heads/unmerged (0↑↓)"));

    commit_file(&dir, "mine.txt", "m\n", "Mine");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::Label, "refs/heads/main (1↑)");
    wait_for_label(&mut h, Role::Label, "refs/remotes/origin/main (1↓)");

    other.push("theirs.txt", "t\n", "Theirs");
    press(
        &mut h,
        Modifiers::COMMAND | Modifiers::SHIFT,
        Key::ArrowDown,
    );
    wait_for_label(&mut h, Role::Label, "refs/heads/main (1↑ 1↓)");
    wait_for_label(&mut h, Role::Label, "refs/remotes/origin/main (1↓ 1↑)");
    wait_for_label(&mut h, Role::Button, "1↑ 1↓");

    // An upstream that is gone.
    run(&dir, &["update-ref", "-d", "refs/remotes/origin/feature"]);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::Label, "refs/heads/feature (✖)");
    clean_up("rm-counts", dir);
}

#[test]
fn an_aborted_rebase_says_where_the_uncommitted_changes_are() {
    let (mut h, dir) = open_remote_fixture("fx-rebase", "autostash=yes\n");
    Other::new("fx-rebase").push("theirs.txt", "t\n", "Theirs");
    commit_file(&dir, "mine.txt", "m\n", "Mine");
    let dirty = LINES.replacen('1', "dirty", 1);
    std::fs::write(dir.join("lines.txt"), &dirty).unwrap();

    abort_pull_in_hook(&mut h, &dir, "post-checkout", "Pull - rebase");
    let text = pull_left(&mut h, &dir, "post-checkout");
    assert!(text.contains("A rebase is not finished"), "{text}");
    assert!(text.contains("saved in its autostash"), "{text}");
    assert!(text.contains("\"git rebase --abort\""), "{text}");
    assert_eq!(read(dir.join("lines.txt")), LINES);

    run(&dir, &["rebase", "--abort"]);
    assert_eq!(read(dir.join("lines.txt")), dirty);
    assert_eq!(head_branch(&dir), "main");
    clean_up("fx-rebase", dir);
}

#[test]
fn a_stopped_or_refused_merge_says_how_to_get_the_uncommitted_changes_back() {
    let dirty = LINES.replacen('1', "dirty", 1);
    // Whether the pull is a real merge, and the hook it stops in.
    for (name, local_commit, stop) in [
        ("fx-merge", true, "post-merge"),
        ("fx-merge-ff", false, "post-merge"),
        ("fx-merge-refused", true, "pre-merge-commit"),
    ] {
        let (mut h, dir) = open_remote_fixture(name, "autostash=yes\n");
        Other::new(name).push("theirs.txt", "t\n", "Theirs");
        if local_commit {
            commit_file(&dir, "mine.txt", "m\n", "Mine");
        }
        std::fs::write(dir.join("lines.txt"), &dirty).unwrap();

        if stop == "pre-merge-commit" {
            // The hook refuses: a failure, not an Abort.
            hook(&dir.join(".git/hooks"), stop, "exit 1");
            pull_menu(&mut h, "Pull - merge");
        } else {
            abort_pull_in_hook(&mut h, &dir, stop, "Pull - merge");
        }
        let text = pull_left(&mut h, &dir, stop);
        assert!(text.contains("MERGE_AUTOSTASH"), "{name}: {text}");
        assert_eq!(read(dir.join("lines.txt")), LINES, "{name}");

        // The way out that the message names works.
        if local_commit {
            assert!(text.contains("\"git merge --abort\""), "{name}: {text}");
            run(&dir, &["merge", "--abort"]);
        } else {
            assert!(text.contains("\"git reset --merge\""), "{name}: {text}");
            assert!(text.contains("\"git stash pop\""), "{name}: {text}");
            run(&dir, &["reset", "--merge"]);
            run(&dir, &["stash", "pop"]);
        }
        assert_eq!(read(dir.join("lines.txt")), dirty, "{name}");
        assert_eq!(run(&dir, &["stash", "list"]), "", "{name}");
        clean_up(name, dir);
    }
}

#[test]
fn a_conflict_of_a_configured_autostash_is_reported() {
    for (name, key, item) in [
        ("fx-conf-merge", "merge.autostash", "Pull - merge"),
        ("fx-conf-rebase", "rebase.autostash", "Pull - rebase"),
    ] {
        // "Auto stash" is not ticked.
        let (mut h, dir) = open_remote_fixture(name, "autostash=no\n");
        clash_with_uncommitted_change(name, &dir);
        commit_file(&dir, "mine.txt", "m\n", "Mine");
        run(&dir, &["config", key, "true"]);

        pull_menu(&mut h, item);
        let text = close_message(&mut h);
        assert!(text.contains("stash list"), "{name}: {text}");
        wait_for_label(&mut h, Role::Label, "Merge conflicts");
        assert!(run(&dir, &["status", "--porcelain"]).starts_with("UU"));
        clean_up(name, dir);
    }
}

#[test]
fn the_pull_dialog_refuses_a_refspec_as_remote_branch() {
    let (mut h, dir) = open_branch_fixture("fx-refspec");
    run(&dir, &["branch", "victim", "v1.0"]);
    let victim = rev(&dir, "refs/heads/victim");
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    replace_text(&mut h, "Remote branch", "main:victim");
    click(&mut h, Role::Button, "Pull");
    let text = close_message(&mut h);
    assert!(text.contains("\":\" is not allowed"), "{text}");
    assert_eq!(rev(&dir, "refs/heads/victim"), victim);
    assert!(h.state().process_log().is_none());
    clean_up("fx-refspec", dir);
}

#[test]
fn head_and_full_refs_are_refused_as_the_remote_branch() {
    let (mut h, dir, origin) = open_multiple_fixture("remote-branch-names");
    let before = heads_of(&origin);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    wait_for_label(&mut h, Role::Button, "Push multiple branches");
    for (typed, why) in [
        ("HEAD", "cannot be the name of the remote branch"),
        ("refs/heads/x", "is a full ref name"),
        ("refs/tags/x", "is a full ref name"),
    ] {
        replace_text(&mut h, "to", typed);
        click(&mut h, Role::Button, "Push");
        let text = close_message(&mut h);
        assert!(text.contains(why), "{typed}: {text}");
    }
    click(&mut h, Role::Button, "Push multiple branches");
    wait_for_label(&mut h, Role::CheckBox, "Push one");
    h.run();
    for typed in ["HEAD", "refs/heads/x"] {
        replace_text(&mut h, "Remote branch of one", typed);
        check(&mut h, "Push one");
        click(&mut h, Role::Button, "Push");
        let text = close_message(&mut h);
        assert!(text.contains(typed), "{typed}: {text}");
        check(&mut h, "Push one");
    }
    assert!(h.state().process_log().is_none());
    assert_eq!(heads_of(&origin), before);
    let _ = std::fs::remove_dir_all(origin);
    clean_up("remote-branch-names", dir);
}

#[test]
fn a_pull_of_a_removed_branch_offers_to_prune_in_any_language() {
    let (h, dir) = open_branch_fixture("fx-gone");
    drop(h);
    let origin = temp_path("fx-gone-origin");
    run(&origin, &["update-ref", "-d", "refs/heads/main"]);
    let mut h = open_with(gitext_app::AppOptions {
        git_env: german_git(),
        ..options(Some(&dir.join(".git/test-conf")), Some(&dir))
    });
    pull_menu(&mut h, "Pull - merge");
    wait_for(&mut h, "the question", |h| {
        h.query_all_by_label_contains("stale remote-tracking")
            .next()
            .is_some()
    });
    click(&mut h, Role::Button, "No");
    clean_up("fx-gone", dir);
}

#[test]
fn fetching_can_prune_the_branches_and_tags_that_are_gone() {
    let (mut h, dir) = open_branch_fixture("fx-prune");
    let origin = temp_path("fx-prune-origin");
    run(&dir, &["push", "-q", "origin", "v1.0"]);
    // Gone on the remote, still known here.
    run(&origin, &["update-ref", "-d", "refs/heads/topic"]);
    let has_ref = |name: &str| !run(&dir, &["for-each-ref", name]).is_empty();
    assert!(has_ref("refs/remotes/origin/topic"));
    assert!(has_ref("refs/tags/v0.1"));
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    click(
        &mut h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes",
    );
    let ticked = |h: &egui_kittest::Harness<'_, gitext_app::GitExtApp>, role, label| {
        h.get_by_role_and_label(role, label)
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    check(&mut h, "Prune remote branches and tags");
    // As GE: it comes with pruning and all tags.
    assert!(ticked(&h, Role::CheckBox, "Prune remote branches"));
    assert!(ticked(&h, Role::RadioButton, "Fetch all tags"));
    check(&mut h, "Prune remote branches");
    assert!(!ticked(
        &h,
        Role::CheckBox,
        "Prune remote branches and tags"
    ));
    check(&mut h, "Prune remote branches and tags");
    click(&mut h, Role::Button, "Fetch");
    wait_remote(&mut h, "the fetch", || true);
    assert!(!has_ref("refs/remotes/origin/topic"));
    assert!(!has_ref("refs/tags/v0.1"), "gone on the remote");
    assert!(has_ref("refs/tags/v1.0"));
    clean_up("fx-prune", dir);
}
