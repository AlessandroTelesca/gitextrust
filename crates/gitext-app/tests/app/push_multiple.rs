//! The "Push multiple branches" page of the push dialog.

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

fn open_multiple(h: &mut Harness<'_, GitExtApp>) {
    press(h, Modifiers::COMMAND, Key::ArrowUp);
    click(h, Role::Button, "Push multiple branches");
    wait_for_label(h, Role::CheckBox, "Push main");
    h.run();
}

/// Press "Push" and wait until git has ended.
fn push_chosen(h: &mut Harness<'_, GitExtApp>) {
    click(h, Role::Button, "Push");
    wait_until(h, "git to end", |app| !app.is_remote_busy() && loaded(app));
    h.run();
}

#[test]
fn the_chosen_branches_of_several_are_pushed() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-push");
    let before = heads_of(&origin);
    open_multiple(&mut h);
    assert!(disabled(&h, Role::Button, "Push"), "nothing is chosen");
    // A row per local branch, and one for what only the remote has.
    for branch in ["main", "feature", "one", "two", "three", "other"] {
        assert!(
            has(&h, Role::CheckBox, &format!("Push {branch}")),
            "{branch}"
        );
    }
    assert_eq!(value_of(&h, "Remote branch of main"), "main");
    assert_eq!(value_of(&h, "Remote branch of one"), "");
    assert!(disabled(&h, Role::CheckBox, "Push topic"));
    assert!(disabled(&h, Role::CheckBox, "Force topic"));
    assert!(!disabled(&h, Role::CheckBox, "Delete topic"));
    assert!(disabled(&h, Role::CheckBox, "Delete one"), "not there");
    assert!(!disabled(&h, Role::CheckBox, "Delete main"));
    // The three exclude one another.
    check(&mut h, "Delete main");
    check(&mut h, "Force main");
    assert!(!is_checked(&h, Role::CheckBox, "Delete main"));
    check(&mut h, "Push main");
    assert!(!is_checked(&h, Role::CheckBox, "Force main"));
    check(&mut h, "Push main");
    assert!(disabled(&h, Role::Button, "Push"));

    check(&mut h, "Push one");
    check(&mut h, "Push three");
    push_chosen(&mut h);
    assert!(h.state().message_text().is_none());
    assert!(h.state().process_log().is_none(), "a success closes it");
    assert!(
        !has(&h, Role::Button, "Push multiple branches"),
        "and the dialog"
    );
    let mut expected = before.clone();
    let main = rev(&dir, "refs/heads/main");
    for name in ["one", "three"] {
        expected.push((name.to_owned(), main.clone()));
    }
    expected.sort();
    assert_eq!(heads_of(&origin), expected);

    // Read anew the next time.
    open_multiple(&mut h);
    assert!(!disabled(&h, Role::CheckBox, "Delete one"));
    assert!(!is_checked(&h, Role::CheckBox, "Push one"));
    clean_up("pm-push", dir);
}

#[test]
fn a_refused_branch_is_named_and_no_pull_is_offered() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-refused");
    Other::new("pm-refused").push("theirs.txt", "t\n", "Theirs");
    commit_file(&dir, "ours.txt", "o\n", "Ours");
    hook(
        &origin.join("hooks"),
        "update",
        "[ \"$1\" != refs/heads/two ] || { echo not two >&2; exit 1; }",
    );
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the history to load", loaded);
    let theirs = rev(&origin, "refs/heads/main");
    open_multiple(&mut h);
    for branch in ["main", "one", "two"] {
        check(&mut h, &format!("Push {branch}"));
    }
    push_chosen(&mut h);
    wait_for_label(&mut h, Role::Label, "Failed");
    let log = h.state().process_log().unwrap().to_owned();
    assert!(
        log.contains("main: REJECTED: the remote has commits that the local branch lacks"),
        "{log}"
    );
    assert!(
        log.contains("two: REJECTED: pre-receive hook declined")
            || log.contains("two: REJECTED: hook declined"),
        "{log}"
    );
    assert!(log.contains("one: created"), "{log}");
    assert_eq!(rev(&origin, "refs/heads/main"), theirs);
    assert_eq!(rev(&origin, "refs/heads/two"), "");
    assert_eq!(rev(&origin, "refs/heads/one"), rev(&dir, "refs/heads/one"));
    // The question is for a push of the checked out branch alone.
    h.run();
    assert!(!has_text(&h, "Push was rejected from"));
    click(&mut h, Role::Button, "OK");
    // The dialog is still there, read anew: nothing is chosen, "one" now exists.
    wait_for_label(&mut h, Role::CheckBox, "Push main");
    wait_until(&mut h, "the branches", |app| !app.is_remote_busy());
    h.run();
    assert!(!has_text(&h, "Push was rejected from"));
    assert!(!is_checked(&h, Role::CheckBox, "Push main"));
    assert!(!disabled(&h, Role::CheckBox, "Delete one"));
    assert!(disabled(&h, Role::Button, "Push"));
    clean_up("pm-refused", dir);
}

fn has_text(h: &Harness<'_, GitExtApp>, part: &str) -> bool {
    h.query_all_by_label_contains(part).next().is_some()
}

#[test]
fn force_holds_the_remote_to_what_the_list_showed() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-lease");
    run(&dir, &["commit", "-q", "--amend", "-m", "Rewritten"]);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the history to load", loaded);
    open_multiple(&mut h);
    let other = Other::new("pm-lease");
    other.push("theirs.txt", "t\n", "Theirs");
    let theirs = rev(&origin, "refs/heads/main");
    // A fetch moves the tracking branch; the list still holds.
    run(&dir, &["fetch", "-q"]);
    check(&mut h, "Force main");
    push_chosen(&mut h);
    wait_for_label(&mut h, Role::Label, "Failed");
    let log = h.state().process_log().unwrap().to_owned();
    assert!(log.contains("--force-with-lease=refs/heads/main:"), "{log}");
    assert!(
        log.contains("main: REJECTED: the branch on the remote changed after the list was read"),
        "{log}"
    );
    assert_eq!(rev(&origin, "refs/heads/main"), theirs);
    // Read again, it goes through.
    click(&mut h, Role::Button, "OK");
    wait_for_label(&mut h, Role::CheckBox, "Force main");
    wait_until(&mut h, "the branches", |app| !app.is_remote_busy());
    h.run();
    check(&mut h, "Force main");
    push_chosen(&mut h);
    assert!(h.state().process_log().is_none());
    assert_eq!(
        rev(&origin, "refs/heads/main"),
        rev(&dir, "refs/heads/main")
    );
    clean_up("pm-lease", dir);
}

#[test]
fn deleting_asks_first_and_no_changes_nothing() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-delete");
    let before = heads_of(&origin);
    open_multiple(&mut h);
    check(&mut h, "Delete topic");
    check(&mut h, "Delete feature");
    check(&mut h, "Push one");
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Button, "No");
    h.run();
    let question = label_with(&mut h, "Delete these branches on origin?");
    assert!(
        question.contains("\ntopic") && question.contains("\nfeature"),
        "{question}"
    );
    assert!(!question.contains("\none"), "{question}");
    // "No" is the default.
    assert!(focused(&h, Role::Button, "No"));
    key(&mut h, Key::Enter);
    assert!(!has(&h, Role::Button, "No"));
    assert_eq!(heads_of(&origin), before);
    assert!(is_checked(&h, Role::CheckBox, "Delete topic"), "as it was");
    // Escape closes the question only.
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Button, "No");
    h.run();
    key(&mut h, Key::Escape);
    assert_eq!(heads_of(&origin), before);
    assert!(has(&h, Role::CheckBox, "Delete topic"));

    click(&mut h, Role::Button, "Push");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "git to end", |app| {
        !app.is_remote_busy() && loaded(app)
    });
    h.run();
    let names: Vec<String> = heads_of(&origin).into_iter().map(|b| b.0).collect();
    assert_eq!(names, ["main", "one"]);
    clean_up("pm-delete", dir);
}

/// Pick `remote` in the list of the dialog's remote box.
fn pick_remote(h: &mut Harness<'_, GitExtApp>, remote: &str) {
    click(h, Role::Button, "Remote list");
    h.step();
    click(h, Role::ListBoxOption, remote);
}

#[test]
fn the_list_follows_the_remote_and_tells_what_it_cannot_read() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-remotes");
    let backup = temp_dir("pm-remotes-backup");
    run(&backup, &["init", "-q", "--bare"]);
    run(
        &dir,
        &["push", "-q", backup.to_str().unwrap(), "main:only-there"],
    );
    run(&dir, &["remote", "add", "backup", backup.to_str().unwrap()]);
    run(
        &dir,
        &[
            "remote",
            "add",
            "locked",
            "http://me:s3cret-word@127.0.0.1:1/x.git",
        ],
    );
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the history to load", loaded);
    open_multiple(&mut h);
    assert!(!has(&h, Role::CheckBox, "Delete only-there"));

    pick_remote(&mut h, "backup");
    wait_for_label(&mut h, Role::CheckBox, "Delete only-there");
    assert!(!has(&h, Role::CheckBox, "Delete topic"));
    assert_eq!(value_of(&h, "Remote branch of main"), "", "tracks another");

    // A URL is read once the box is left; no branch tracks it.
    click(&mut h, Role::RadioButton, "Url");
    replace_text(&mut h, "Url", backup.to_str().unwrap());
    assert!(!has(&h, Role::CheckBox, "Delete only-there"), "still typed");
    key(&mut h, Key::Tab);
    wait_for_label(&mut h, Role::CheckBox, "Delete only-there");
    assert_eq!(value_of(&h, "Remote branch of main"), "");
    click(&mut h, Role::RadioButton, "Remote");

    pick_remote(&mut h, "locked");
    let error = label_with(&mut h, "Cannot read the branches of locked:\n");
    assert!(!error.contains("s3cret-word"), "{error}");
    assert!(!has(&h, Role::CheckBox, "Push main"));
    assert!(disabled(&h, Role::Button, "Push"));
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    click(&mut h, Role::Button, "Read again");
    label_with(&mut h, "Cannot read the branches of locked:");

    // A remote that does not answer: nothing waits for it.
    run(
        &dir,
        &[
            "config",
            "remote.origin.uploadpack",
            "sleep 20; git-upload-pack",
        ],
    );
    pick_remote(&mut h, "origin");
    wait_for_label(&mut h, Role::Button, "Cancel");
    assert!(h.state().is_remote_busy());
    click(&mut h, Role::Button, "Cancel");
    wait_until(&mut h, "git to go", |app| !app.is_remote_busy());
    wait_for_label(&mut h, Role::Button, "Read again");
    click(&mut h, Role::Button, "Read again");
    wait_until(&mut h, "git to start", |app| app.is_remote_busy());
    // Another page gives it up, so does another remote, and the answer for one is not shown
    // for another.
    click(&mut h, Role::Button, "Push branches");
    wait_until(&mut h, "git to go", |app| !app.is_remote_busy());
    click(&mut h, Role::Button, "Push multiple branches");
    wait_until(&mut h, "git to start", |app| app.is_remote_busy());
    pick_remote(&mut h, "backup");
    wait_for_label(&mut h, Role::CheckBox, "Delete only-there");
    pick_remote(&mut h, "origin");
    wait_until(&mut h, "git to start", |app| app.is_remote_busy());
    key(&mut h, Key::Escape);
    wait_until(&mut h, "git to go", |app| !app.is_remote_busy());
    assert!(!has(&h, Role::Button, "Push multiple branches"));
    drop(origin);
    let _ = std::fs::remove_dir_all(backup);
    clean_up("pm-remotes", dir);
}

#[test]
fn the_list_takes_the_keyboard_and_fits_a_small_window() {
    let (mut h, dir, origin) = open_multiple_fixture("pm-keys");
    for i in 0..30 {
        run(&dir, &["branch", "-q", &format!("work/{i:02}"), "main"]);
    }
    let long = format!("z{}", "very-long-name-".repeat(8));
    run(&dir, &["branch", "-q", &long, "main"]);
    h.set_size(Vec2::new(923.0, 573.0));
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the history to load", loaded);
    open_multiple(&mut h);
    let bounds = |h: &Harness<'_, GitExtApp>, role, label: &str| {
        h.get_by_role_and_label(role, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    for label in ["Push", "Pull"] {
        let b = bounds(&h, Role::Button, label);
        assert!(b.y0 >= 0.0 && b.y1 <= 573.0, "{label}: {b:?}");
    }
    let delete = bounds(&h, Role::CheckBox, "Delete main");
    assert!(delete.x1 <= 923.0, "{delete:?}");
    // A long name is cut, so the row is as wide as the others.
    assert_eq!(
        bounds(&h, Role::CheckBox, &format!("Delete {long}")).x0,
        delete.x0
    );

    // Space checks a box, the arrows move between boxes.
    h.get_by_role_and_label(Role::CheckBox, "Push feature")
        .focus();
    h.run();
    key(&mut h, Key::Space);
    assert!(is_checked(&h, Role::CheckBox, "Push feature"));
    key(&mut h, Key::ArrowDown);
    assert!(focused(&h, Role::CheckBox, "Push main"));
    key(&mut h, Key::ArrowRight);
    assert!(focused(&h, Role::CheckBox, "Force main"));
    key(&mut h, Key::ArrowUp);
    assert!(focused(&h, Role::CheckBox, "Force feature"));
    key(&mut h, Key::ArrowLeft);
    assert!(focused(&h, Role::CheckBox, "Push feature"));
    // Tab goes along the row.
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::CheckBox, "Force feature"));
    // Far down, the list scrolls along.
    for _ in 0..25 {
        key(&mut h, Key::ArrowDown);
    }
    let at = h
        .query_all(egui_kittest::kittest::by().role(Role::CheckBox))
        .find(|n| n.accesskit_node().is_focused())
        .unwrap()
        .accesskit_node()
        .bounding_box()
        .unwrap();
    let push = bounds(&h, Role::Button, "Push");
    assert!(at.y1 < push.y0, "in view: {at:?} {push:?}");

    // The menu of the "Push" column, from the keyboard too.
    let pick = |h: &mut Harness<'_, GitExtApp>, item: &str| {
        click(h, Role::Button, "Select branches to push");
        click(h, Role::MenuItem, item);
        h.run();
    };
    pick(&mut h, "Select all");
    for branch in ["feature", "main", "one", "work/00", long.as_str()] {
        assert!(
            is_checked(&h, Role::CheckBox, &format!("Push {branch}")),
            "{branch}"
        );
    }
    assert!(!is_checked(&h, Role::CheckBox, "Force feature"));
    assert!(!is_checked(&h, Role::CheckBox, "Push topic"));
    pick(&mut h, "Select tracked");
    assert!(is_checked(&h, Role::CheckBox, "Push main"));
    assert!(is_checked(&h, Role::CheckBox, "Push feature"));
    assert!(!is_checked(&h, Role::CheckBox, "Push one"));
    pick(&mut h, "Unselect all");
    assert!(!is_checked(&h, Role::CheckBox, "Push main"));
    assert!(disabled(&h, Role::Button, "Push"));

    // Back up the list; "work/…" comes after "unmerged".
    h.get_by_role_and_label(Role::CheckBox, &format!("Push {long}"))
        .focus();
    h.run();
    for _ in 0..40 {
        key(&mut h, Key::ArrowUp);
    }
    assert!(focused(&h, Role::CheckBox, "Push feature"));
    // A name git does not take: nothing is pushed, and the choice is kept to be corrected.
    let before = heads_of(&origin);
    replace_text(&mut h, "Remote branch of one", "a b");
    check(&mut h, "Push one");
    push_chosen(&mut h);
    wait_for_label(&mut h, Role::Label, "Failed");
    let log = h.state().process_log().unwrap().to_owned();
    assert!(log.contains("'a b' is not a valid branch name"), "{log}");
    click(&mut h, Role::Button, "OK");
    assert!(is_checked(&h, Role::CheckBox, "Push one"));
    assert_eq!(value_of(&h, "Remote branch of one"), "a b");
    check(&mut h, "Push one");
    assert_eq!(heads_of(&origin), before);
    // Two rows for one branch are refused.
    replace_text(&mut h, "Remote branch of one", "main");
    check(&mut h, "Push one");
    check(&mut h, "Push main");
    let before = heads_of(&origin);
    click(&mut h, Role::Button, "Push");
    label_with(&mut h, "Two rows push to the remote branch \"main\".");
    assert_eq!(heads_of(&origin), before);
    clean_up("pm-keys", dir);
}

#[test]
fn an_unreachable_remote_is_named_above_what_git_says() {
    let (mut h, dir, origin) = open_multiple_fixture("unreachable");
    run(&dir, &["remote", "add", "gone", "/nowhere/gone.git"]);
    press(&mut h, Modifiers::COMMAND, Key::F5);
    wait_until(&mut h, "the history", loaded);
    open_multiple(&mut h);
    pick_remote(&mut h, "gone");
    let error = label_with(&mut h, "Cannot read the branches of gone:");
    let lines: Vec<&str> = error.lines().collect();
    assert_eq!(lines[0], "Cannot read the branches of gone:", "{error}");
    assert!(lines[1].starts_with("fatal: "), "{error}");
    let _ = std::fs::remove_dir_all(origin);
    clean_up("unreachable", dir);
}
