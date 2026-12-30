//! The File history window and its graph.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn file_history_window_follows_the_rename_and_shows_each_revision() {
    let (mut h, dir) = open_history_fixture("history");
    row(&h, "Append delta").click();
    h.step();
    click(&mut h, Role::Tab, "Diff");
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");

    let work_tree = h.state().repo().unwrap().root();
    let title = format!("File History - {JOURNAL} - {}", work_tree.display());
    assert_eq!(h.state().window_titles(), std::slice::from_ref(&title));

    // The commits that touched the file, newest first, across the rename.
    let subjects = ["Append delta", "Rename notes", "Change bravo", "Add notes"];
    wait_in_window(&mut h, Role::Row, "Add notes");
    let rows = subjects.map(|s| in_window(&h, Role::Row, s).expect(s).rect().top());
    assert!(rows.is_sorted(), "{rows:?}");
    assert!(in_window(&h, Role::Row, "Add other").is_none());

    // It opens on the Diff page of the commit it was opened from.
    wait_in_window(&mut h, Role::ListItem, "+delta");

    // A row before the rename: its patch, and the old name in the title.
    click_in_window(&mut h, Role::Row, "Change bravo");
    wait_in_window(&mut h, Role::ListItem, "+BRAVO");
    assert!(in_window(&h, Role::ListItem, "-bravo").is_some());
    assert!(h.state().window_titles()[0].contains("(notes.txt)"));

    // The file as it was then.
    click_in_window(&mut h, Role::Tab, "View");
    wait_in_window(&mut h, Role::ListItem, "BRAVO");
    assert!(in_window(&h, Role::ListItem, "delta").is_none());

    // Its blame then: two commits, neither under another name.
    click_in_window(&mut h, Role::Tab, "Blame");
    wait_in_window(&mut h, Role::Label, &blame_label(1, false));
    assert!(in_window(&h, Role::Label, &blame_label(0, false)).is_some());
    // "Blame previous revision" moves the list to the older commit.
    in_window(&h, Role::ListItem, "BRAVO")
        .unwrap()
        .click_secondary();
    h.step();
    h.step();
    click(&mut h, Role::MenuItem, "Blame previous revision");
    wait_in_window(&mut h, Role::ListItem, "bravo");
    let selected = |h: &Harness<'_, GitExtApp>, subject: &str| {
        in_window(h, Role::Row, subject)
            .unwrap()
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    assert!(selected(&h, "Add notes"));

    click_in_window(&mut h, Role::Tab, "Commit");
    wait_in_window(&mut h, Role::Label, &commit_hex(&dir, "Add notes"));

    // The keyboard moves in the list.
    click_in_window(&mut h, Role::Row, "Change bravo");
    h.key_press(Key::ArrowUp);
    h.step();
    h.step();
    assert!(selected(&h, "Rename notes"));
    click_in_window(&mut h, Role::Tab, "Diff");
    wait_in_window(&mut h, Role::ListItem, "rename from notes.txt");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_history_gives_the_list_the_share_git_extensions_does() {
    let (mut h, dir) = open_history_fixture("history-split");
    click(&mut h, Role::Tab, "Diff");
    pick_from_menu(&mut h, Role::ListItem, "other.txt", "File history");
    wait_in_window(&mut h, Role::Row, "Add other");
    h.run();
    // The list pane (its 1 px border above the first row), the 6 px splitter and the pages'
    // tabs: `101*,6,314*`. Below the pages are the content margin (6) and egui's window frame (8).
    let window = h.get_by_role(Role::Window).rect();
    // The filter toolbar is the top of the list.
    let toolbar = in_window(&h, Role::Button, "Filter type").unwrap();
    let list_top = toolbar.rect().top() - 1.0;
    let tabs_top = in_window(&h, Role::Tab, "Commit").unwrap().rect().top();
    let height = window.bottom() - 14.0 - list_top;
    let share = (tabs_top - list_top - 6.0) / (height - 6.0);
    assert!(
        (share - 101.0 / 415.0).abs() < 0.01,
        "the list takes {share} of {height}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn history_opened_from_an_old_commit_selects_its_nearest_ancestor() {
    let dir = temp_dir("history-ancestor");
    let date = |n: usize| NOTES_DATES[n].0;
    let run = |n: usize, args: &[&str]| {
        git(&dir, date(n), args);
    };
    let commit = |n: usize, file: &str, content: &str, msg: &str| {
        std::fs::write(dir.join(file), content).unwrap();
        run(n, &["add", file]);
        run(n, &["commit", "-q", "-m", msg]);
    };
    run(0, &["init", "-q", "-b", "main"]);
    commit(0, "README.md", "one\n", "Add readme");
    // Merged later: newer than "Add readme", but "Browse here" does not lead to it.
    run(1, &["checkout", "-q", "-b", "side"]);
    commit(1, "README.md", "one\nside\n", "Side edit");
    // Never merged: not on HEAD.
    run(1, &["checkout", "-q", "-b", "topic", "main"]);
    commit(1, "README.md", "one\ntopic\n", "Topic edit");
    commit(2, "topic.txt", "topic\n", "Topic other");
    run(2, &["checkout", "-q", "main"]);
    commit(2, "other.txt", "other\n", "Browse here");
    run(3, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
    commit(3, "README.md", "one\nside\nlater\n", "Later edit");

    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(Vec2::new(1900.0, 900.0))
        .build_eframe(|_cc| app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    click(&mut h, Role::Tab, "File tree");

    let selected = |h: &Harness<'_, GitExtApp>, subject: &str| {
        in_window(h, Role::Row, subject).is_some_and(|row| {
            row.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
        })
    };
    let open_history = |h: &mut Harness<'_, GitExtApp>, from: &str| {
        row(h, from).click();
        h.step();
        click(h, Role::TreeItem, "README.md");
        h.key_press(Key::H);
        h.step();
        h.step();
    };

    // "Browse here" did not touch the file: the newest of its ancestors that did is selected,
    // not the newest commit of the history.
    open_history(&mut h, "Browse here");
    wait_in_window(&mut h, Role::Row, "Add readme");
    assert!(selected(&h, "Add readme"));
    assert!(!selected(&h, "Later edit"));
    assert!(!selected(&h, "Side edit"));
    wait_in_window(&mut h, Role::ListItem, "+one");
    in_window(&h, Role::Row, "Add readme").unwrap().click();
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());

    // A commit that is not on HEAD: the history starts there.
    open_history(&mut h, "Topic other");
    wait_in_window(&mut h, Role::Row, "Add readme");
    assert!(selected(&h, "Topic edit"));
    for subject in ["Later edit", "Side edit"] {
        assert!(in_window(&h, Role::Row, subject).is_none(), "{subject}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Replace what the filter box of the File history window holds and press Enter.
fn filter_history(h: &mut Harness<'_, GitExtApp>, text: &str) {
    click_in_window(h, Role::TextInput, "Filter:");
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.key_press(Key::Backspace);
    h.step();
    in_window(h, Role::TextInput, "Filter:")
        .unwrap()
        .type_text(text);
    h.step();
    h.key_press(Key::Enter);
    h.run();
}

/// The subjects the File history window lists, of those of the fixture.
fn history_rows(h: &Harness<'_, GitExtApp>) -> Vec<&'static str> {
    ["Append delta", "Rename notes", "Change bravo", "Add notes"]
        .into_iter()
        .filter(|s| in_window(h, Role::Row, s).is_some())
        .collect()
}

#[test]
fn the_file_history_filter_keeps_the_matching_commits() {
    let (mut h, dir) = open_history_fixture("history-filter");
    click(&mut h, Role::Tab, "Diff");
    row(&h, "Append delta").click();
    h.step();
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");
    wait_in_window(&mut h, Role::Row, "Add notes");

    // By message, the only field checked at first.
    filter_history(&mut h, "bravo");
    assert_eq!(history_rows(&h), ["Change bravo"]);
    // The selection follows to a row that is left.
    wait_in_window(&mut h, Role::ListItem, "+BRAVO");
    filter_history(&mut h, "Ada");
    assert_eq!(history_rows(&h), [""; 0]);
    // By id, whatever the fields say.
    let id = commit_hex(&dir, "Rename notes");
    filter_history(&mut h, &id[..10]);
    assert_eq!(history_rows(&h), ["Rename notes"]);

    // By author; like git, every checked field has to match.
    click_in_window(&mut h, Role::Button, "Filter type");
    click(&mut h, Role::CheckBox, "Author");
    filter_history(&mut h, "Ada");
    assert_eq!(history_rows(&h), [""; 0]);
    click_in_window(&mut h, Role::Button, "Filter type");
    click(&mut h, Role::CheckBox, "Commit message");
    filter_history(&mut h, "Ada");
    assert_eq!(history_rows(&h).len(), 4);
    filter_history(&mut h, "");
    assert_eq!(history_rows(&h).len(), 4);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_history_row_has_a_menu_to_copy_and_to_show_the_commit() {
    let (mut h, dir) = open_history_fixture("history-menu");
    click(&mut h, Role::Tab, "Diff");
    row(&h, "Append delta").click();
    h.step();
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");
    wait_in_window(&mut h, Role::Row, "Change bravo");

    let open_menu = |h: &mut Harness<'_, GitExtApp>| {
        in_window(h, Role::Row, "Change bravo")
            .unwrap()
            .click_secondary();
        h.step();
        h.step();
    };
    open_menu(&mut h);
    let difftool = h.get_by_role_and_label(Role::MenuItem, "Open with difftool");
    assert!(difftool.accesskit_node().is_disabled());
    // It says why.
    difftool.hover();
    let why = "You should configure a diff tool to show file diff in external program.";
    wait_for(&mut h, "the reason", |h| h.query_by_label(why).is_some());
    click(&mut h, Role::MenuItem, "Blame");
    wait_in_window(&mut h, Role::Label, &blame_label(1, false));

    open_menu(&mut h);
    let hash = copy_from_submenu(&mut h, "Copy to clipboard", "Commit hash");
    assert_eq!(hash, commit_hex(&dir, "Change bravo"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The app on the repository built by `script`, which gets `git` with a date of its own per
/// call and writes `f` with one of its twenty lines replaced.
fn open_graph_fixture(
    name: &str,
    script: impl FnOnce(&Path, &mut dyn FnMut(&[&str]), &dyn Fn(&str, &[(usize, &str)])),
) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = temp_dir(name);
    let mut minute = 0;
    let mut run = |args: &[&str]| {
        minute += 1;
        git(&dir, &format!("2020-03-01 12:{minute:02}:00 +0000"), args);
    };
    let write = |file: &str, replaced: &[(usize, &str)]| {
        let mut lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
        for &(at, new) in replaced {
            lines[at - 1] = new.to_owned();
        }
        std::fs::write(dir.join(file), lines.join("\n") + "\n").unwrap();
    };
    run(&["init", "-q", "-b", "main"]);
    script(&dir, &mut run, &write);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(Vec2::new(1900.0, 900.0))
        .build_eframe(|_cc| app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    (h, dir)
}

/// Open the history of `file` as of the commit `from` and wait for its graph.
fn open_graph(h: &mut Harness<'_, GitExtApp>, from: &str, file: &str) {
    click(h, Role::Tab, "File tree");
    row(h, from).click();
    h.step();
    click(h, Role::TreeItem, file);
    h.key_press(Key::H);
    h.step();
    wait_for(h, "the graph", |h| h.state().history_lanes().is_some());
    h.run();
}

/// Subject, lane and number of lanes of the rows of the history's graph.
fn graph_rows(h: &Harness<'_, GitExtApp>) -> Vec<(String, i32, i32)> {
    h.state().history_lanes().unwrap()
}

fn expect_rows(h: &Harness<'_, GitExtApp>, expected: &[(&str, i32, i32)]) {
    let got = graph_rows(h);
    let got: Vec<(&str, i32, i32)> = got.iter().map(|(s, l, n)| (s.as_str(), *l, *n)).collect();
    assert_eq!(got, expected);
}

fn selected_in_history(h: &Harness<'_, GitExtApp>, subject: &str) -> bool {
    in_window(h, Role::Row, subject)
        .is_some_and(|row| row.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True))
}

#[test]
fn the_file_history_draws_the_graph_of_a_merge_and_keeps_it_true_under_the_filter() {
    let (mut h, dir) = open_graph_fixture("history-graph", |_, run, write| {
        write("f", &[]);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "base"]);
        run(&["checkout", "-q", "-b", "side"]);
        write("f", &[(2, "side")]);
        run(&["commit", "-q", "-am", "side"]);
        run(&["checkout", "-q", "main"]);
        write("f", &[(19, "main")]);
        run(&["commit", "-q", "-am", "main"]);
        run(&["merge", "-q", "--no-ff", "-m", "both", "side"]);
        write("f", &[(2, "side"), (19, "main"), (10, "later")]);
        run(&["commit", "-q", "-am", "later"]);
    });
    open_graph(&mut h, "later", "f");
    // Every commit touches the file: this is the graph of the main window.
    let merged = [
        ("later", 0, 1),
        ("both", 0, 1),
        ("main", 0, 2),
        ("side", 1, 2),
        ("base", 0, 1),
    ];
    expect_rows(&h, &merged);
    assert!(selected_in_history(&h, "later"));

    // Through the rows the filter hides, to the next one shown.
    filter_history(&mut h, "later|base");
    expect_rows(&h, &[("later", 0, 1), ("base", 0, 1)]);
    filter_history(&mut h, "side|base|later");
    // "later" still reaches "base" both by its own line and by "side".
    expect_rows(&h, &[("later", 0, 1), ("side", 1, 2), ("base", 0, 1)]);
    filter_history(&mut h, "");
    expect_rows(&h, &merged);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_dropped_change_leaves_the_history_and_its_ancestor_is_selected() {
    let (mut h, dir) = open_graph_fixture("history-dropped", |_, run, write| {
        write("f", &[]);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "base"]);
        run(&["checkout", "-q", "-b", "side"]);
        write("f", &[(2, "dropped")]);
        run(&["commit", "-q", "-am", "dropped"]);
        run(&["checkout", "-q", "main"]);
        write("f", &[(19, "kept")]);
        run(&["commit", "-q", "-am", "kept"]);
        run(&["merge", "-q", "-s", "ours", "-m", "ours", "side"]);
    });
    // Opened from the change that is not part of the history in the end.
    open_graph(&mut h, "dropped", "f");
    expect_rows(&h, &[("kept", 0, 1), ("base", 0, 1)]);
    assert!(in_window(&h, Role::Row, "dropped").is_none());
    assert!(selected_in_history(&h, "base"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_under_the_former_name_that_follow_passed_over_is_listed() {
    let (mut h, dir) = open_graph_fixture("history-passed", |_, run, write| {
        write("old", &[]);
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "add"]);
        run(&["checkout", "-q", "-b", "side"]);
        run(&["mv", "old", "new"]);
        run(&["commit", "-q", "-m", "rename"]);
        write("new", &[(2, "side")]);
        run(&["commit", "-q", "-am", "side"]);
        run(&["checkout", "-q", "main"]);
        write("old", &[(19, "main")]);
        run(&["commit", "-q", "-am", "main"]);
        run(&["merge", "-q", "--no-ff", "-m", "both", "side"]);
    });
    open_graph(&mut h, "both", "new");
    let subjects: Vec<String> = graph_rows(&h).into_iter().map(|r| r.0).collect();
    assert_eq!(subjects, ["both", "main", "side", "rename", "add"]);
    // It shows the file under the name it had there.
    in_window(&h, Role::Row, "main").unwrap().click();
    h.run();
    wait_in_window(&mut h, Role::ListItem, "+main");
    let title = h.state().window_titles().remove(0);
    assert!(title.starts_with("File History - new (old) - "), "{title}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A shallow clone, a file that HEAD has no more, and a folder.
#[test]
fn the_file_history_graph_copes_with_the_ends_of_a_history() {
    let source = temp_dir("history-ends-source");
    let date = "2020-03-01 12:00:00 +0000";
    let run = |args: &[&str]| git(&source, date, args);
    run(&["init", "-q", "-b", "main"]);
    std::fs::create_dir(source.join("d")).unwrap();
    for (n, subject) in ["one", "two", "three"].into_iter().enumerate() {
        std::fs::write(source.join("d/f"), format!("{n}\n")).unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", subject]);
    }
    run(&["rm", "-q", "d/f"]);
    std::fs::create_dir_all(source.join("d")).unwrap();
    std::fs::write(source.join("d/g"), "g\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-q", "-m", "gone"]);

    let dir = temp_dir("history-ends");
    let url = format!("file://{}", source.display());
    git(&dir, date, &["clone", "-q", "--depth", "3", &url, "."]);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(Vec2::new(1900.0, 900.0))
        .build_eframe(|_cc| app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    // HEAD deleted "f": the history has the deletion, and ends where the clone does.
    click(&mut h, Role::Tab, "Diff");
    pick_from_menu(&mut h, Role::ListItem, "d/f", "File history");
    wait_for(&mut h, "the graph", |h| h.state().history_lanes().is_some());
    h.run();
    let all = [("gone", 0, 1), ("three", 0, 1), ("two", 0, 1)];
    expect_rows(&h, &all);
    in_window(&h, Role::Row, "three").unwrap().click();
    h.run();
    h.key_press(Key::Escape);
    h.run();

    // The folder, whose files changed in all of them.
    click(&mut h, Role::Tab, "File tree");
    wait_for_label(&mut h, Role::TreeItem, "d");
    h.run();
    pick_from_menu(&mut h, Role::TreeItem, "d", "File history");
    wait_for(&mut h, "the graph", |h| h.state().history_lanes().is_some());
    h.run();
    expect_rows(&h, &all);
    let _ = std::fs::remove_dir_all(source);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn diff_contains_keeps_the_commits_that_changed_a_matching_line() {
    let (mut h, dir) = open_history_fixture("history-diff-contains");
    click(&mut h, Role::Tab, "Diff");
    row(&h, "Append delta").click();
    h.step();
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");
    wait_in_window(&mut h, Role::Row, "Add notes");
    click_in_window(&mut h, Role::Button, "Filter type");
    click(&mut h, Role::CheckBox, "Diff contains (SLOW)");
    click(&mut h, Role::CheckBox, "Commit message");

    // git reads the changes in the background; `git log -G` says which commits it lists.
    let search = |h: &mut Harness<'_, GitExtApp>, text: &str, expected: &[&str]| {
        filter_history(h, text);
        let what = format!("{text:?} listing {expected:?}");
        wait_for(h, &what, |h| history_rows(h) == expected);
    };
    // Also across the rename, and whatever the case.
    search(&mut h, "bravo", &["Change bravo", "Add notes"]);
    search(&mut h, "delta", &["Append delta"]);
    search(&mut h, "Ada Lovelace", &[]);
    // Not an expression git takes: searched for as it is written.
    search(&mut h, "(", &[]);
    search(
        &mut h,
        "",
        &["Append delta", "Rename notes", "Change bravo", "Add notes"],
    );
    search(&mut h, "^delta$", &["Append delta"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn open_with_difftool_shows_what_the_commit_did_to_the_file() {
    let (mut h, dir) = open_history_fixture("history-difftool");
    // A diff tool that keeps what it was shown; the right side appears last, and whole.
    let shown = dir.join(".git/shown");
    let cmd = format!(
        "cat \"$LOCAL\" > '{0}-left'; cat \"$REMOTE\" > '{0}-tmp'; mv '{0}-tmp' '{0}-right'",
        shown.display()
    );
    let config = |key: &str, value: &str| {
        git(&dir, NOTES_DATES[3].0, &["config", key, value]);
    };
    config("diff.tool", "record");
    config("difftool.record.cmd", &cmd);
    click(&mut h, Role::Tab, "Diff");
    row(&h, "Append delta").click();
    h.step();
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");
    wait_in_window(&mut h, Role::Row, "Add notes");

    let sides = |h: &mut Harness<'_, GitExtApp>| {
        let [left, right] = ["left", "right"].map(|side| dir.join(format!(".git/shown-{side}")));
        wait_for(h, "the diff tool", |_| right.exists());
        let read = [&left, &right].map(|p| std::fs::read_to_string(p).unwrap());
        for p in [left, right] {
            std::fs::remove_file(p).unwrap();
        }
        read
    };
    let pick = |h: &mut Harness<'_, GitExtApp>, subject: &str| {
        in_window(h, Role::Row, subject).unwrap().click_secondary();
        h.step();
        h.step();
        click(h, Role::MenuItem, "Open with difftool");
    };
    let first = "alpha\nbravo\ncharlie\necho\nfoxtrot\n";
    let changed = "alpha\nBRAVO\ncharlie\necho\nfoxtrot\n";
    pick(&mut h, "Change bravo");
    assert_eq!(sides(&mut h), [first, changed]);
    // The rename: the old name on the left, not a new file.
    pick(&mut h, "Rename notes");
    assert_eq!(sides(&mut h), [changed, changed]);
    // F3, on the first commit of all: it added the file.
    click_in_window(&mut h, Role::Row, "Add notes");
    h.key_press(Key::F3);
    h.step();
    assert_eq!(sides(&mut h), ["", first]);
    let _ = std::fs::remove_dir_all(dir);
}
