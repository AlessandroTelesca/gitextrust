//! The toolbar's filter strip, the advanced filter, and what the list shows under them: each
//! compared with a `git log` with hand-written options.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;
use gitext_app::artificial::is_artificial;

use crate::support::*;

/// What `git log` of "all refs" takes here.
const ALL: [&str; 4] = ["--branches", "--tags", "--remotes", "HEAD"];

/// [`make_fixture`] and: a commit by somebody else on `main`, a branch `side` with a commit of
/// its own, and a commit that only the reflog still has.
fn make_filter_fixture(name: &str) -> PathBuf {
    let dir = make_fixture(name);
    let commit = |n: u32, file: &str, content: &str, message: &str, author: &str| {
        let date = format!("2020-01-{n:02} 12:00:00 +0000");
        std::fs::write(dir.join(file), content).unwrap();
        git(&dir, &date, &["add", file]);
        let author = format!("--author={author}");
        git(&dir, &date, &["commit", "-q", &author, "-m", message]);
    };
    let ada = "Ada Lovelace <ada@example.com>";
    run(&dir, &["checkout", "-q", "-b", "side", "v1.0"]);
    commit(9, "side.txt", "side\n", "Side work", ada);
    run(&dir, &["checkout", "-q", "main"]);
    let bob = "Bob Builder <bob@example.com>";
    commit(10, "bob.txt", "a needle\n", "Bob's change", bob);
    commit(11, "dropped.txt", "x\n", "Dropped work", ada);
    run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    dir
}

/// The subjects `git log` lists with `args`.
fn log(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut all = vec!["log", "--format=%s"];
    all.extend(args);
    run(dir, &all).lines().map(str::to_owned).collect()
}

/// [`log`] of all refs.
fn log_all(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut all = args.to_vec();
    all.extend(ALL);
    log(dir, &all)
}

/// The subjects of the commits in the grid, top to bottom, without the working directory rows.
fn listed(h: &Harness<'_, GitExtApp>) -> Vec<String> {
    let repo = h.state().repo().unwrap();
    let mut rows: Vec<_> = repo
        .revisions
        .iter()
        .filter(|r| !is_artificial(r.id))
        .map(|r| {
            let node = repo.graph.rev_idx(&r.id).expect("in the graph");
            (repo.graph.score(node), r.subject.clone())
        })
        .collect();
    rows.sort();
    rows.into_iter().map(|(_, subject)| subject).collect()
}

/// Wait until the list is read again.
fn reread(h: &mut Harness<'_, GitExtApp>) {
    h.step();
    wait_until(h, "the filtered history", loaded);
    h.run();
}

fn open(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = make_filter_fixture(name);
    let h = open_app(&dir);
    (h, dir)
}

fn button(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::Button, label);
    reread(h);
}

/// Type into a filter box of the toolbar and press Enter.
fn enter(h: &mut Harness<'_, GitExtApp>, name: &str, text: &str) {
    replace_text(h, name, text);
    if text.is_empty() {
        // Typing nothing would leave the selected text.
        h.key_press(Key::Backspace);
        h.step();
    }
    h.key_press(Key::Enter);
    h.step();
    reread(h);
}

/// Check or uncheck an entry of the "Filter type" drop-down.
fn filter_type(h: &mut Harness<'_, GitExtApp>, name: &str) {
    click(h, Role::Button, "Filter type");
    click(h, Role::CheckBox, name);
    reread(h);
}

fn chord(h: &mut Harness<'_, GitExtApp>, key: Key, shift: bool) {
    let modifiers = if shift {
        Modifiers::COMMAND | Modifiers::SHIFT
    } else {
        Modifiers::COMMAND
    };
    press(h, modifiers, key);
    reread(h);
}

#[test]
fn each_toolbar_filter_lists_what_git_log_lists() {
    let (mut h, dir) = open("filter-toolbar");
    let everything = log_all(&dir, &[]);
    assert_eq!(listed(&h), everything);

    // The message is what is searched at first, without regard to case.
    enter(&mut h, "Revision filter", "feature");
    assert_eq!(listed(&h), log_all(&dir, &["-i", "--grep=feature"]));
    assert!(listed(&h).len() < everything.len());

    filter_type(&mut h, "Author");
    filter_type(&mut h, "Commit message");
    enter(&mut h, "Revision filter", "bob");
    assert_eq!(listed(&h), ["Bob's change"]);
    assert_eq!(listed(&h), log_all(&dir, &["-i", "--author=bob"]));

    // Bob wrote it, but did not commit it. Checking another type searches at once.
    filter_type(&mut h, "Committer");
    filter_type(&mut h, "Author");
    assert_eq!(listed(&h), log_all(&dir, &["-i", "--committer=bob"]));
    assert!(listed(&h).is_empty());

    filter_type(&mut h, "Diff contains (SLOW)");
    filter_type(&mut h, "Committer");
    enter(&mut h, "Revision filter", "needle");
    assert_eq!(listed(&h), log_all(&dir, &["-i", "-G", "needle"]));
    assert_eq!(listed(&h), ["Bob's change"]);

    chord(&mut h, Key::I, true);
    assert_eq!(listed(&h), everything);
    assert_eq!(value_of(&h, "Revision filter"), "");

    let first_parent = "Show only first parent (Ctrl+Shift+S)";
    assert!(!is_checked(&h, Role::Button, first_parent));
    button(&mut h, first_parent);
    assert!(is_checked(&h, Role::Button, first_parent));
    assert_eq!(listed(&h), log_all(&dir, &["--first-parent"]));
    button(&mut h, first_parent);
    assert_eq!(listed(&h), everything);

    let reflog = "Show reflog (Ctrl+Shift+L)";
    button(&mut h, reflog);
    assert!(is_checked(&h, Role::Button, reflog));
    assert_eq!(listed(&h), log_all(&dir, &["--reflog"]));
    assert!(listed(&h).contains(&"Dropped work".to_owned()));
    chord(&mut h, Key::L, true);
    assert!(!is_checked(&h, Role::Button, reflog));
    assert_eq!(listed(&h), everything);

    click(&mut h, Role::Button, "Show all branches");
    click(&mut h, Role::MenuItem, "Current branch only");
    reread(&mut h);
    assert_eq!(listed(&h), log(&dir, &["HEAD"]));
    assert!(!listed(&h).contains(&"Side work".to_owned()));
    assert!(has(&h, Role::Button, "Show current branch only"));
    chord(&mut h, Key::A, true);
    assert_eq!(listed(&h), everything);

    enter(&mut h, "Branch filter", "side v0.1");
    assert_eq!(listed(&h), log(&dir, &["side", "v0.1"]));
    assert!(has(&h, Role::Button, "Show filtered branches"));
    chord(&mut h, Key::A, true);
    assert_eq!(listed(&h), everything);
    // The text stays for "Filtered branches".
    chord(&mut h, Key::T, true);
    assert_eq!(listed(&h), log(&dir, &["side", "v0.1"]));

    enter(&mut h, "Branch filter", "nosuch side");
    let text = h.state().message_text().expect("a message").to_owned();
    assert_eq!(
        text,
        "\"nosuch\" is not a Git revision and will be ignored."
    );
    click(&mut h, Role::Button, "OK");
    assert_eq!(listed(&h), log(&dir, &["side"]));
    assert_eq!(value_of(&h, "Branch filter"), "side");

    enter(&mut h, "Branch filter", "");
    assert_eq!(listed(&h), everything);
}

#[test]
fn the_branch_filter_offers_the_refs_of_the_checked_kinds() {
    let (mut h, _dir) = open("filter-suggestions");
    replace_text(&mut h, "Branch filter", "A");
    // Local branches at first; typing opens the list.
    wait_for_label(&mut h, Role::ListBoxOption, "main");
    assert!(!has(&h, Role::ListBoxOption, "origin/main"));
    replace_text(&mut h, "Branch filter", "zz");
    wait_for_label(&mut h, Role::ListBoxOption, "<No results found>");

    press(&mut h, Modifiers::NONE, Key::Escape);
    click(&mut h, Role::Button, "Branch type");
    click(&mut h, Role::CheckBox, "Remote");
    replace_text(&mut h, "Branch filter", "ma");
    click(&mut h, Role::ListBoxOption, "origin/main");
    assert_eq!(value_of(&h, "Branch filter"), "origin/main");
    // Picking does not filter yet.
    assert!(!h.state().repo().unwrap().is_filtered());
    h.run();
    h.key_press(Key::Enter);
    h.step();
    reread(&mut h);
    assert!(h.state().repo().unwrap().is_filtered());
    assert_eq!(listed(&h).first().unwrap(), "Main continues");
}

#[test]
fn the_advanced_filter_combines_its_fields() {
    let (mut h, dir) = open("filter-dialog");
    let everything = listed(&h);
    let tick = |h: &mut Harness<'_, GitExtApp>, name: &str| click(h, Role::CheckBox, name);

    click(&mut h, Role::Button, "Advanced filter");
    h.run();
    // A field works only while its box is checked.
    let field = |h: &Harness<'_, GitExtApp>, name: &str| disabled(h, Role::TextInput, name);
    assert!(field(&h, "Author"));
    assert!(disabled(&h, Role::CheckBox, "Ignore case"));
    assert!(disabled(&h, Role::CheckBox, "Simplify merges"));
    tick(&mut h, "Author");
    assert!(!field(&h, "Author"));
    replace_text(&mut h, "Author", " ada ");
    tick(&mut h, "Since");
    replace_text(&mut h, "Since", "2020-01-03");
    tick(&mut h, "Until");
    replace_text(&mut h, "Until", "2020-13-01");
    assert!(disabled(&h, Role::Button, "OK"));
    replace_text(&mut h, "Until", "2020-01-08");
    tick(&mut h, "Path filter");
    replace_text(&mut h, "Path filter", "file4.txt file6.txt");
    click(&mut h, Role::Button, "OK");
    reread(&mut h);
    let paths = ["--", "file4.txt", "file6.txt"];
    let mut args = vec![
        "-i",
        "--author=ada",
        "--since=2020-01-03 00:00:00",
        "--until=2020-01-08 23:59:59",
        "--parents",
    ];
    args.extend(ALL);
    args.extend(paths);
    let expected = log(&dir, &args);
    assert_eq!(listed(&h), expected);
    // The merge joins the two files' lines; "Feature work two" changed neither.
    assert_eq!(
        expected,
        [
            "Merge branch 'feature'",
            "Main continues",
            "Feature work one"
        ]
    );

    // With a filter set, the button opens its menu.
    click(&mut h, Role::Button, "Advanced filter");
    click(&mut h, Role::MenuItem, "Reset path filter");
    reread(&mut h);
    args.truncate(args.len() - paths.len());
    args.retain(|a| *a != "--parents");
    assert_eq!(listed(&h), log(&dir, &args));
    click(&mut h, Role::Button, "Advanced filter options");
    click(&mut h, Role::MenuItem, "Reset revision filters");
    reread(&mut h);
    assert_eq!(listed(&h), everything);

    // The texts are still there, switched off.
    click(&mut h, Role::Button, "Advanced filter");
    h.run();
    assert_eq!(value_of(&h, "Author"), "ada");
    assert_eq!(value_of(&h, "Since"), "2020-01-03");
    assert!(!is_checked(&h, Role::CheckBox, "Author"));
    tick(&mut h, "Hide merge commits");
    tick(&mut h, "Message");
    replace_text(&mut h, "Message", "Feature");
    tick(&mut h, "Ignore case");
    tick(&mut h, "Limit");
    assert_eq!(value_of(&h, "Limit"), "100000");
    replace_text(&mut h, "Limit", "2");
    h.key_press(Key::Enter);
    h.step();
    reread(&mut h);
    let args = ["--no-merges", "--grep=Feature", "--max-count=2"];
    assert_eq!(listed(&h), log_all(&dir, &args));
    assert_eq!(listed(&h), ["Feature work two", "Feature work one"]);
    // The toolbar's box tells what is filtered by.
    assert_eq!(value_of(&h, "Revision filter"), "Feature");

    // Escape in the list empties that box.
    press_settled(&mut h, Key::Escape);
    reread(&mut h);
    let args = ["--no-merges", "--max-count=2"];
    assert_eq!(listed(&h), log_all(&dir, &args));
}

#[test]
fn a_filtered_list_keeps_the_graph_and_the_selection() {
    let (mut h, dir) = open("filter-selection");
    row(&h, "Feature work two").click();
    h.step();

    // Only the commits saying "add" or "feature work": the lines go past the hidden ones.
    enter(&mut h, "Revision filter", "Add|Initial");
    assert!(listed(&h).is_empty());
    enter(&mut h, "Revision filter", "Add\\|Initial");
    assert_eq!(listed(&h), ["Add license", "Add readme", "Initial commit"]);
    // The selection was hidden: it moved to the nearest listed ancestor.
    assert_eq!(selected_subject(&h), "Add license");

    enter(&mut h, "Revision filter", "work\\|Initial");
    let repo = h.state().repo().unwrap();
    let id = |subject: &str| {
        let found = repo.revisions.iter().find(|r| r.subject == subject);
        found.expect(subject).id
    };
    let children = repo.children_of(&id("Initial commit"));
    assert!(children.contains(&id("Feature work one")), "{children:?}");
    // Actions on the commit still see its real parent, which is not listed.
    let one = &repo.revisions[repo.index_of(&id("Feature work one")).unwrap()];
    assert_eq!(one.parents[0].to_hex(), commit_hex(&dir, "Add license"));
    assert_eq!(selected_subject(&h), "Initial commit");

    // Nothing matches: the working directory rows stay, and nothing else.
    enter(&mut h, "Revision filter", "no such text");
    assert!(listed(&h).is_empty());
    assert!(!has(&h, Role::Label, "No commits"));
    assert_eq!(h.state().repo().unwrap().graph.count(), 2);

    enter(&mut h, "Revision filter", "");
    assert_eq!(listed(&h), log_all(&dir, &[]));
    assert!(!h.state().repo().unwrap().is_filtered());

    // A commit that is still listed stays selected.
    row(&h, "Add readme").click();
    h.step();
    enter(&mut h, "Revision filter", "Add");
    assert_eq!(selected_subject(&h), "Add readme");

    // A branch whose commit is hidden cannot be gone to.
    click(&mut h, Role::TreeItem, "refs/heads/side");
    let text = h.state().message_text().expect("a message");
    assert!(text.ends_with("is not visible in the revision grid. Remove the revision filter."));
    click(&mut h, Role::Button, "OK");
    assert_eq!(selected_subject(&h), "Add readme");

    // F5 reads again with the filter.
    press(&mut h, Modifiers::NONE, Key::F5);
    reread(&mut h);
    assert_eq!(listed(&h), log_all(&dir, &["-i", "--grep=Add"]));
    assert_eq!(selected_subject(&h), "Add readme");
}

#[test]
fn the_last_of_quick_changes_wins_and_the_hotkeys_reach_the_boxes() {
    let (mut h, dir) = open("filter-quick");
    // Three logs, none of them waited for.
    for _ in 0..3 {
        h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::L);
        h.step();
    }
    reread(&mut h);
    assert_eq!(listed(&h), log_all(&dir, &["--reflog"]));

    // Ctrl+E: the revision filter box, then the branch filter box.
    press(&mut h, Modifiers::COMMAND, Key::E);
    h.run();
    let focused = |h: &Harness<'_, GitExtApp>, name: &str| {
        let node = h.get_by_role_and_label(Role::TextInput, name);
        node.accesskit_node().is_focused()
    };
    assert!(focused(&h, "Revision filter"));
    press(&mut h, Modifiers::COMMAND, Key::E);
    h.run();
    assert!(focused(&h, "Branch filter"));

    chord(&mut h, Key::U, true);
    assert_eq!(listed(&h), log(&dir, &["--reflog", "HEAD"]));
    chord(&mut h, Key::I, false);
    assert!(is_checked(&h, Role::CheckBox, "Show reflog"));
    assert!(disabled(&h, Role::CheckBox, "Show current branch only"));
}

#[test]
fn what_is_remembered_and_what_starts_afresh() {
    let dir = make_filter_fixture("filter-remember");
    let other = make_fixture("filter-other");
    let conf = temp_dir("filter-remember-conf");
    let first_parent = "Show only first parent (Ctrl+Shift+S)";
    let reflog = "Show reflog (Ctrl+Shift+L)";
    let mut h = open_configured(&conf, &dir);
    button(&mut h, first_parent);
    button(&mut h, reflog);
    enter(&mut h, "Revision filter", "work");
    drop(h);

    // HEAD is not the top commit now: it is what gets selected all the same.
    run(&dir, &["checkout", "-q", "feature"]);
    let mut h = open_configured(&conf, &dir);
    assert_eq!(selected_subject(&h), "Feature work two");
    assert!(is_checked(&h, Role::Button, first_parent));
    assert!(!is_checked(&h, Role::Button, reflog));
    assert_eq!(value_of(&h, "Revision filter"), "");
    assert_eq!(listed(&h), log_all(&dir, &["--first-parent"]));
    // What was searched for is in the box's list, above GE's presets.
    click(&mut h, Role::Button, "Revision filter history");
    click(&mut h, Role::ListBoxOption, "work");
    assert_eq!(value_of(&h, "Revision filter"), "work");

    // Another repository starts without filters, but with the current branch and the reflog
    // as they were.
    button(&mut h, reflog);
    enter(&mut h, "Revision filter", "work");
    h.state_mut().request_open(&other);
    h.step();
    reread(&mut h);
    assert!(!is_checked(&h, Role::Button, first_parent));
    assert!(is_checked(&h, Role::Button, reflog));
    assert_eq!(value_of(&h, "Revision filter"), "");
    assert_eq!(listed(&h), log_all(&other, &["--reflog"]));
}

#[test]
fn file_history_shows_the_full_history_and_simplifies_merges() {
    let dir = temp_dir("filter-full-history");
    let date = |n: u32| format!("2020-01-{n:02} 12:00:00 +0000");
    let write = |file: &str, content: &str| std::fs::write(dir.join(file), content).unwrap();
    let commit = |n: u32, message: &str| {
        git(&dir, &date(n), &["add", "-A"]);
        git(&dir, &date(n), &["commit", "-q", "-m", message]);
    };
    git(&dir, &date(1), &["init", "-q", "-b", "main"]);
    write("a.txt", "one\n");
    commit(1, "Start");
    git(&dir, &date(2), &["checkout", "-q", "-b", "side"]);
    write("a.txt", "two\n");
    commit(2, "Side change");
    git(&dir, &date(3), &["checkout", "-q", "main"]);
    write("b.txt", "other\n");
    commit(3, "Other work");
    // The merge keeps main's file: the plain history does without the side's change.
    let merge = ["merge", "-q", "-s", "ours", "-m", "Drop the side", "side"];
    git(&dir, &date(4), &merge);

    let conf = temp_dir("filter-full-history-conf");
    let mut h = open_configured(&conf, &dir);
    row(&h, "Drop the side").click();
    h.step();
    click(&mut h, Role::Tab, "File tree");
    pick_from_menu(&mut h, Role::TreeItem, "a.txt", "File history");
    wait_in_window(&mut h, Role::Row, "Start");
    h.run();
    let subjects = ["Drop the side", "Other work", "Side change", "Start"];
    let shown = |h: &Harness<'_, GitExtApp>| subjects.map(|s| in_window(h, Role::Row, s).is_some());
    let expected = |args: &[&str]| {
        let mut all = args.to_vec();
        all.extend(["HEAD", "--", "a.txt"]);
        let found = log(&dir, &all);
        subjects.map(|s| found.iter().any(|f| f == s))
    };
    assert_eq!(shown(&h), expected(&[]));
    assert!(!shown(&h)[2]);

    let change = |h: &mut Harness<'_, GitExtApp>, name: &str, args: &[&str]| {
        click_in_window(h, Role::Button, "Show Full History");
        click(h, Role::CheckBox, name);
        press(h, Modifiers::NONE, Key::Escape);
        let want = expected(args);
        wait_for(h, name, |h| shown(h) == want);
    };
    change(
        &mut h,
        "Show full history",
        &["--full-history", "--parents"],
    );
    assert!(shown(&h)[2]);
    let simplified = ["--full-history", "--simplify-merges"];
    change(&mut h, "Simplify merges", &simplified);

    // Both are the advanced filter's too, and are remembered.
    let text = std::fs::read_to_string(conf.join("filter.txt")).unwrap();
    assert!(text.contains("full_history=yes") && text.contains("simplify_merges=yes"));
}

#[test]
fn the_filters_work_in_a_sha256_repository() {
    let _format = Sha256::on();
    each_toolbar_filter_lists_what_git_log_lists();
    a_filtered_list_keeps_the_graph_and_the_selection();
    the_advanced_filter_combines_its_fields();
    file_history_shows_the_full_history_and_simplifies_merges();

    // A full hash, of 64 digits, names a commit in the branch filter.
    let (mut h, dir) = open("filter-sha256");
    let id = run(&dir, &["rev-parse", "v0.1"]);
    assert_eq!(id.len(), 64);
    enter(&mut h, "Branch filter", &id);
    assert!(h.state().message_text().is_none());
    assert_eq!(listed(&h), ["Add readme", "Initial commit"]);
}

#[test]
fn the_filters_work_in_a_bare_repository() {
    let source = make_filter_fixture("filter-bare");
    let dir = temp_path("filter-bare-git");
    let _ = std::fs::remove_dir_all(&dir);
    let to = dir.to_str().unwrap();
    run(&source, &["clone", "-q", "--bare", ".", to]);
    let mut h = open_app(&dir);
    wait_until(&mut h, "the history", loaded);
    h.run();
    let everything = log_all(&dir, &[]);
    assert_eq!(listed(&h), everything);

    enter(&mut h, "Revision filter", "feature");
    assert_eq!(listed(&h), log_all(&dir, &["-i", "--grep=feature"]));
    assert!(listed(&h).len() < everything.len());
    enter(&mut h, "Revision filter", "no such text");
    assert!(listed(&h).is_empty());
    // No working directory rows to stay.
    assert_eq!(h.state().repo().unwrap().graph.count(), 0);
    enter(&mut h, "Revision filter", "");
    assert_eq!(listed(&h), everything);

    let side = run(&dir, &["rev-parse", "side"]);
    enter(&mut h, "Branch filter", &side);
    assert_eq!(listed(&h), log(&dir, &[&side]));
    chord(&mut h, Key::U, true);
    assert_eq!(listed(&h), log(&dir, &["HEAD"]));
    chord(&mut h, Key::A, true);
    chord(&mut h, Key::S, true);
    assert_eq!(listed(&h), log_all(&dir, &["--first-parent"]));
}
