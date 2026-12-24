//! The View and Navigate menus and the layout buttons.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

type App = Harness<'static, GitExtApp>;

/// The app on `dir` with its settings in a folder inside `.git`, which starts empty.
fn open_in(dir: &Path) -> (App, PathBuf) {
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    (open_configured(&conf, dir), conf)
}

fn view(h: &mut App, role: Role, item: &str) {
    click(h, Role::Button, "View");
    click(h, role, item);
    h.run();
}

fn navigate(h: &mut App, item: &str) {
    click(h, Role::Button, "Navigate");
    click(h, Role::MenuItem, item);
    h.run();
}

fn saved(conf: &Path, file: &str) -> String {
    std::fs::read_to_string(conf.join(file)).unwrap_or_default()
}

fn reread(h: &mut App) {
    h.step();
    wait_until(h, "the history", loaded);
    h.run();
}

/// What `git log` of all refs lists, in the order `flags` ask for.
fn log(dir: &Path, flags: &[&str]) -> Vec<String> {
    let mut args = vec!["log", "--format=%s", "--branches", "--tags", "--remotes"];
    args.extend(flags);
    run(dir, &args).lines().map(str::to_owned).collect()
}

fn select(h: &mut App, subject: &str) {
    row(h, subject).click();
    h.step();
    h.step();
    assert_eq!(selected_subject(h), subject);
}

fn expect(h: &mut App, subject: &str) {
    let what = format!("{subject} selected");
    wait_until(h, &what, |app| {
        app.repo()
            .and_then(|r| r.selected_revision())
            .is_some_and(|r| r.subject == subject)
    });
    h.run();
}

#[test]
fn the_view_menu_hides_rows_and_labels_and_remembers_it() {
    let dir = make_fixture("view-hide");
    let (mut h, conf) = open_in(&dir);
    reread(&mut h);
    let row_count = |h: &App| h.state().repo().unwrap().revisions.len();
    let with_artificial = row_count(&h);
    assert_eq!(with_artificial, SUBJECTS.len() + 2);

    view(&mut h, Role::CheckBox, "Show artificial commits");
    reread(&mut h);
    assert_eq!(row_count(&h), SUBJECTS.len());
    assert!(saved(&conf, "grid.txt").contains("show_artificial_commits=no"));
    view(&mut h, Role::CheckBox, "Show artificial commits");
    reread(&mut h);
    assert_eq!(row_count(&h), with_artificial);

    assert!(has(&h, Role::Label, "origin/main"));
    view(&mut h, Role::CheckBox, "Show remote branches");
    assert!(!has(&h, Role::Label, "origin/main"));
    assert!(has(&h, Role::Label, "v0.1"));
    assert!(saved(&conf, "grid.txt").contains("show_remote_branches=no"));
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::R);
    assert!(has(&h, Role::Label, "origin/main"));

    view(&mut h, Role::CheckBox, "Show tags");
    assert!(!has(&h, Role::Label, "v0.1"));
    assert!(saved(&conf, "grid.txt").contains("show_tags=no"));
    press(&mut h, Modifiers::COMMAND | Modifiers::ALT, Key::T);
    assert!(has(&h, Role::Label, "v0.1"));

    // What only changes how the rows are painted is saved.
    for (item, key) in [
        ("Draw non relatives gray", "draw_non_relatives_gray"),
        ("Show author date", "show_author_date"),
        ("Show relative date", "relative_date"),
        ("Show revision graph column", "show_graph_column"),
        ("Show author name column", "show_author_column"),
        ("Show date column", "show_date_column"),
        ("Show SHA-1 column", "show_id_column"),
    ] {
        view(&mut h, Role::CheckBox, item);
        let text = saved(&conf, "grid.txt");
        assert!(text.contains(&format!("{key}=no")), "{key}: {text}");
    }
    // The next window starts as this one was left.
    view(&mut h, Role::CheckBox, "Show tags");
    drop(h);
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    assert!(!has(&h, Role::Label, "v0.1"));
    assert!(has(&h, Role::Label, "origin/main"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn stashes_are_rows_until_the_view_menu_hides_them() {
    let dir = make_commit_repo("view-stash");
    write(&dir, "a.txt", "changed\n");
    run(&dir, &["stash", "push", "-q", "-m", "kept aside"]);
    let (mut h, conf) = open_in(&dir);
    reread(&mut h);
    let stashed = "On main: kept aside";
    assert!(listed(&h).iter().any(|s| s == stashed), "{:?}", listed(&h));
    view(&mut h, Role::CheckBox, "Show stashes");
    reread(&mut h);
    assert!(!listed(&h).iter().any(|s| s == stashed));
    assert!(saved(&conf, "grid.txt").contains("show_stashes=no"));
    view(&mut h, Role::CheckBox, "Show stashes");
    reread(&mut h);
    assert!(listed(&h).iter().any(|s| s == stashed));
    let _ = std::fs::remove_dir_all(dir);
}

/// Two branches committed to in turn, one commit with an author date later than all others.
fn make_order_fixture(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    let date = |n: u32| format!("2020-01-{n:02} 12:00:00 +0000");
    let commit = |n: u32, msg: &str| {
        std::fs::write(dir.join(format!("{msg}.txt")), msg).unwrap();
        git(&dir, &date(n), &["add", "-A"]);
        git(&dir, &date(n), &["commit", "-q", "-m", msg]);
    };
    git(&dir, &date(1), &["init", "-q", "-b", "main"]);
    commit(1, "base");
    git(&dir, &date(1), &["branch", "side"]);
    commit(2, "main one");
    git(&dir, &date(3), &["checkout", "-q", "side"]);
    commit(3, "side one");
    git(&dir, &date(4), &["checkout", "-q", "main"]);
    commit(4, "main two");
    git(&dir, &date(5), &["checkout", "-q", "side"]);
    commit(5, "side two");
    // Written long after it was committed to, as far as git knows.
    let later = "--date=2020-02-01 12:00:00 +0000";
    git(
        &dir,
        &date(5),
        &["commit", "-q", "--amend", "--no-edit", later],
    );
    git(&dir, &date(6), &["checkout", "-q", "main"]);
    git(
        &dir,
        &date(6),
        &["merge", "-q", "--no-ff", "-m", "merge", "side"],
    );
    dir
}

#[test]
fn the_sort_orders_of_the_view_menu_are_gits() {
    let dir = make_order_fixture("view-sort");
    let (mut h, conf) = open_in(&dir);
    reread(&mut h);
    let plain = log(&dir, &[]);
    let topo = log(&dir, &["--topo-order"]);
    let authored = log(&dir, &["--author-date-order"]);
    assert_ne!(plain, topo);
    assert_eq!(listed(&h), plain);

    let topo_item = "Arrange commits by topo order (ancestor order)";
    view(&mut h, Role::CheckBox, topo_item);
    reread(&mut h);
    assert_eq!(listed(&h), topo);
    assert!(saved(&conf, "grid.txt").contains("sort=topology"));

    let author_item = "Sort commits by author date";
    view(&mut h, Role::CheckBox, author_item);
    reread(&mut h);
    assert_eq!(listed(&h), authored);
    // Again, and git's own order is back.
    view(&mut h, Role::CheckBox, author_item);
    reread(&mut h);
    assert_eq!(listed(&h), plain);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn highlight_selected_branch_greys_the_rest_until_refresh() {
    let dir = make_fixture("view-highlight");
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    let relative = |h: &App, subject: &str| {
        let repo = h.state().repo().unwrap();
        let rev = repo.revisions.iter().find(|r| r.subject == subject);
        let node = repo.graph.rev_idx(&rev.unwrap().id).unwrap();
        repo.graph.is_relative(node)
    };
    select(&mut h, "Feature work two");
    assert!(relative(&h, "Main continues"));
    view(
        &mut h,
        Role::MenuItem,
        "Highlight selected branch (until refresh)",
    );
    assert!(!relative(&h, "Main continues"));
    assert!(relative(&h, "Feature work one"));
    assert!(relative(&h, "Initial commit"));
    press(&mut h, Modifiers::NONE, Key::F5);
    reread(&mut h);
    assert!(relative(&h, "Main continues"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_commit_info_goes_below_left_or_right_of_the_graph() {
    let dir = make_fixture("view-layout");
    let (mut h, conf) = open_in(&dir);
    reread(&mut h);
    select(&mut h, "Add license");
    let id = commit_hex(&dir, "Add license");
    // Where the commit details and the grid's row are.
    let places = |h: &mut App| {
        wait_for_label(h, Role::Label, &id);
        h.run();
        let info = h.get_by_role_and_label(Role::Label, &id).rect();
        (info, row(h, "Add license").rect())
    };
    let choose = |h: &mut App, item: &str| {
        click(h, Role::Button, "Commit info position");
        click(h, Role::MenuItem, item);
        h.run();
    };
    let (info, line) = places(&mut h);
    assert!(info.top() > line.bottom(), "below: {info:?} {line:?}");
    assert!(has(&h, Role::Tab, "Commit"));

    choose(&mut h, "Commit info left of graph");
    let (info, line) = places(&mut h);
    assert!(info.left() < line.left(), "left: {info:?} {line:?}");
    assert!(info.left() > 100.0, "right of the left panel: {info:?}");
    // The page it was on is gone; the next one stands in.
    assert!(!has(&h, Role::Tab, "Commit"));
    assert!(has(&h, Role::Tab, "Diff"));
    assert!(saved(&conf, "layout.txt").contains("commit_info=left"));

    choose(&mut h, "Commit info right of graph");
    let (info, line) = places(&mut h);
    assert!(info.left() >= line.right(), "right: {info:?} {line:?}");
    assert!(saved(&conf, "layout.txt").contains("commit_info=right"));

    // Remembered by the next window.
    drop(h);
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    select(&mut h, "Add license");
    let (info, line) = places(&mut h);
    assert!(info.left() >= line.right(), "kept: {info:?} {line:?}");
    // The button goes on to the next position.
    click(&mut h, Role::Button, "Commit info right of graph");
    h.run();
    assert!(has(&h, Role::Tab, "Commit"));
    assert!(saved(&conf, "layout.txt").contains("commit_info=below"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_split_view_and_the_left_panel_can_be_hidden() {
    let dir = make_fixture("view-split");
    let (mut h, conf) = open_in(&dir);
    reread(&mut h);
    assert!(has(&h, Role::Tab, "Diff"));
    click(&mut h, Role::Button, "Toggle split view layout");
    h.run();
    assert!(!has(&h, Role::Tab, "Diff"));
    assert!(saved(&conf, "layout.txt").contains("split_view=no"));
    assert!(has(&h, Role::TreeItem, "Tags"));
    click(&mut h, Role::Button, "Toggle left panel");
    h.run();
    assert!(!has(&h, Role::TreeItem, "Tags"));
    drop(h);
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    assert!(!has(&h, Role::Tab, "Diff"));
    assert!(!has(&h, Role::TreeItem, "Tags"));
    click(&mut h, Role::Button, "Toggle split view layout");
    h.run();
    assert!(has(&h, Role::Tab, "Diff"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_navigate_menu_and_its_keys_move_the_selection() {
    let dir = make_fixture("view-navigate");
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    select(&mut h, "Merge branch 'feature'");

    press(&mut h, Modifiers::COMMAND, Key::ArrowLeft);
    expect(&mut h, "Main continues");
    press(&mut h, Modifiers::ALT, Key::ArrowLeft);
    expect(&mut h, "Merge branch 'feature'");
    press(&mut h, Modifiers::COMMAND, Key::ArrowRight);
    expect(&mut h, "Feature work two");
    press(&mut h, Modifiers::COMMAND, Key::P);
    expect(&mut h, "Feature work one");
    press(&mut h, Modifiers::COMMAND, Key::N);
    expect(&mut h, "Feature work two");
    navigate(&mut h, "Navigate backward");
    expect(&mut h, "Feature work one");
    navigate(&mut h, "Navigate forward");
    expect(&mut h, "Feature work two");
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::C);
    expect(&mut h, "After the merge");

    // Of a single commit: with HEAD.
    select(&mut h, "Feature work one");
    navigate(&mut h, "Go to common ancestor (merge base)");
    expect(&mut h, "Feature work one");
    // Of two: what they share.
    select(&mut h, "Feature work two");
    row(&h, "Main continues").click_modifiers(Modifiers::COMMAND);
    h.step();
    h.step();
    navigate(&mut h, "Go to common ancestor (merge base)");
    expect(&mut h, "Add license");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn go_to_commit_takes_a_hash_tag_or_branch() {
    let dir = make_fixture("view-goto");
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    let go = |h: &mut App, text: &str| {
        press(h, Modifiers::COMMAND | Modifiers::SHIFT, Key::G);
        wait_for_label(h, Role::TextInput, "Commit expression:");
        h.run();
        h.get_by_role_and_label(Role::TextInput, "Commit expression:")
            .type_text(text);
        h.step();
        h.key_press(Key::Enter);
        h.run();
    };
    go(&mut h, "v1.0");
    expect(&mut h, "Add license");
    go(&mut h, "feature");
    expect(&mut h, "Feature work two");
    let id = commit_hex(&dir, "Add readme");
    go(&mut h, &id[..10]);
    expect(&mut h, "Add readme");
    go(&mut h, "no-such-thing");
    wait_for_label(&mut h, Role::Label, "Cannot find git revision");
    click(&mut h, Role::Button, "OK");
    h.run();
    assert_eq!(selected_subject(&h), "Add readme");
    // Escape closes the dialog and changes nothing.
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::G);
    wait_for_label(&mut h, Role::TextInput, "Commit expression:");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Commit expression:"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn typing_in_the_grid_searches_it() {
    let dir = make_fixture("view-search");
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    select(&mut h, "After the merge");
    h.event(egui::Event::Text("feat".to_owned()));
    h.step();
    h.step();
    expect(&mut h, "Merge branch 'feature'");
    wait_for_label(&mut h, Role::Label, "Searching for: feat");
    press(&mut h, Modifiers::ALT, Key::ArrowDown);
    expect(&mut h, "Feature work two");
    press(&mut h, Modifiers::ALT, Key::ArrowDown);
    expect(&mut h, "Feature work one");
    press(&mut h, Modifiers::ALT, Key::ArrowUp);
    expect(&mut h, "Feature work two");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!has(&h, Role::Label, "Searching for: feat"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn going_somewhere_drops_the_picked_rows() {
    let dir = make_fixture("view-picked");
    let (mut h, _) = open_in(&dir);
    reread(&mut h);
    let picked = |h: &App| {
        h.query_all_by_role(Role::ListItem)
            .filter(|n| {
                n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
                    && n.accesskit_node()
                        .label()
                        .is_some_and(|l| SUBJECTS.contains(&l.as_str()))
            })
            .count()
    };
    for way in ["left panel", "navigate"] {
        select(&mut h, "Add license");
        row(&h, "Main continues").click_modifiers(Modifiers::COMMAND);
        h.step();
        h.step();
        assert_eq!(picked(&h), 2, "{way}");
        match way {
            "left panel" => click(&mut h, Role::TreeItem, "refs/heads/feature"),
            _ => press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::C),
        }
        h.run();
        assert_eq!(picked(&h), 1, "{way}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
