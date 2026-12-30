//! Creating repositories, the favourites and the recent list, and entries that are gone.

use std::path::{Path, PathBuf};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// The app without a repository, on the configuration in `conf`; its git reads no configuration
/// of the user's.
fn start_page(conf: &Path) -> Harness<'static, GitExtApp> {
    // Create new repository starts in the clone destination: a test that types too little must
    // not make a repository anywhere but in a temporary folder.
    let destination = temp_dir("repositories-destination");
    let prefs = format!("destination={}\n", destination.display());
    std::fs::write(conf.join("clone.txt"), prefs).unwrap();
    let mut options = options(Some(conf), None);
    options.git_env = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
    ]
    .map(|(key, value)| (key.to_owned(), value.into()))
    .to_vec();
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(egui::Vec2::new(923.0, 640.0))
        .with_step_dt(0.05)
        .build_eframe(|_cc| GitExtApp::with_options(options));
    h.run();
    h
}

fn read(file: PathBuf) -> String {
    std::fs::read_to_string(file).unwrap_or_default()
}

/// Two repositories in the recent list, and a configuration folder.
fn two_recent(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let a = make_fixture(&format!("{name}-a"));
    let b = make_fixture(&format!("{name}-b"));
    let conf = temp_dir(&format!("{name}-conf"));
    let text = format!("{}\n{}\n", a.display(), b.display());
    std::fs::write(conf.join("recent.txt"), text).unwrap();
    (conf, a, b)
}

/// How many rows of the start page read `path`.
fn rows(h: &Harness<'_, GitExtApp>, path: &Path) -> usize {
    let label = path.display().to_string();
    h.query_all_by_role_and_label(Role::Link, &label).count()
}

/// Pick `item` from the context menu of the first row of `path`, through `submenu` if given.
fn row_menu(h: &mut Harness<'_, GitExtApp>, path: &Path, submenu: Option<&str>, item: &str) {
    let label = path.display().to_string();
    wait_for_label(h, Role::Link, &label);
    let row = h.query_all_by_role_and_label(Role::Link, &label).next();
    row.unwrap().click_secondary();
    h.step();
    h.step();
    match submenu {
        Some(submenu) => pick_from_submenu(h, submenu, item),
        None => click(h, Role::MenuItem, item),
    }
    h.run();
}

fn group_shown(h: &Harness<'_, GitExtApp>, name: &str) -> bool {
    has(h, Role::Button, &format!("Group {name}"))
}

/// Name a category in the box that is up.
fn name_category(h: &mut Harness<'_, GitExtApp>, name: &str) {
    replace_text(h, "Category name", name);
    click(h, Role::Button, "OK");
    h.run();
}

#[test]
fn a_repository_is_created_from_the_start_page_opened_and_remembered() {
    let root = temp_dir("init-new");
    let conf = temp_dir("init-new-conf");
    let mut h = start_page(&conf);
    click(&mut h, Role::Link, "Create new repository...");
    h.run();
    let target = root.join("made here/project");
    replace_text(&mut h, "Directory:", &format!("{}/", target.display()));
    click(&mut h, Role::Button, "Create");
    let text = close_message(&mut h);
    assert!(text.contains("Git repository"), "{text}");
    wait_until(&mut h, "the history to load", loaded);
    assert!(target.join(".git/HEAD").is_file());
    let shown = h.state().repo().unwrap().root();
    assert_eq!(shown, target.canonicalize().unwrap());
    assert_eq!(h.state().recent().paths(), [shown]);
    assert!(!has(&h, Role::Button, "Create"));
}

#[test]
fn a_central_repository_is_created_from_the_start_menu_and_opened_bare() {
    let root = temp_dir("init-central");
    let conf = temp_dir("init-central-conf");
    let mut h = start_page(&conf);
    click(&mut h, Role::Button, "Start");
    click(&mut h, Role::MenuItem, "Create new repository...");
    h.run();
    let target = root.join("central.git");
    replace_text(&mut h, "Directory:", target.to_str().unwrap());
    let central = "Central repository, no working directory  (--bare --shared=all)";
    click(&mut h, Role::RadioButton, central);
    click(&mut h, Role::Button, "Create");
    close_message(&mut h);
    wait_until(&mut h, "the history to load", loaded);
    assert!(target.join("HEAD").is_file());
    assert!(!target.join(".git").exists());
    assert!(h.state().repo().unwrap().is_bare());
    assert_eq!(h.state().recent().paths().len(), 1);
}

#[test]
fn what_is_there_already_is_said_before_anything_happens() {
    let repo = make_fixture("init-there");
    let conf = temp_dir("init-there-conf");
    let mut h = start_page(&conf);
    click(&mut h, Role::Link, "Create new repository...");
    h.run();
    // Emptied by hand: typing nothing leaves what is selected.
    click(&mut h, Role::TextInput, "Directory:");
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.key_press(Key::Backspace);
    h.run();
    assert_eq!(value_of(&h, "Directory:"), "");
    click(&mut h, Role::Button, "Create");
    h.run();
    assert!(has(&h, Role::Label, "Please choose a directory."));
    for (typed, said) in [
        ("relative/path", "Choose a directory by its full path."),
        (
            repo.join("file1.txt").to_str().unwrap(),
            "Cannot initialize a new repository on a file.\nPlease choose a directory.",
        ),
        (
            repo.to_str().unwrap(),
            "This folder already is a git repository.",
        ),
    ] {
        replace_text(&mut h, "Directory:", typed);
        click(&mut h, Role::Button, "Create");
        h.run();
        assert!(has(&h, Role::Label, said), "{typed}: {said}");
        assert!(h.state().message_text().is_none());
    }

    let inner = repo.join("sub/new");
    replace_text(&mut h, "Directory:", inner.to_str().unwrap());
    click(&mut h, Role::Button, "Create");
    wait_for_label(&mut h, Role::Button, "Yes");
    let question = h.query_all_by_role(Role::Label).any(|n| {
        let label = n.accesskit_node().value().or(n.accesskit_node().label());
        label.is_some_and(|l| l.contains("lies in the repository"))
    });
    assert!(question);
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(!repo.join("sub").exists());
    click(&mut h, Role::Button, "Create");
    click(&mut h, Role::Button, "Yes");
    close_message(&mut h);
    wait_until(&mut h, "the history to load", loaded);
    assert!(inner.join(".git/HEAD").is_file());
}

#[test]
fn favourites_are_added_grouped_renamed_and_removed() {
    let (conf, a, b) = two_recent("fav");
    let file = || read(conf.join("favourites.txt"));
    let mut h = start_page(&conf);
    assert!(group_shown(&h, "Recent repositories"));

    row_menu(&mut h, &b, Some("Categories"), "Add new...");
    name_category(&mut h, "Work");
    assert_eq!(file(), format!("Work\t{}\n", b.display()));
    assert!(group_shown(&h, "Work"));
    assert_eq!((rows(&h, &a), rows(&h, &b)), (1, 2));

    // A second one into the category that is there.
    row_menu(&mut h, &a, Some("Categories"), "Work");
    assert_eq!(
        file(),
        format!("Work\t{}\nWork\t{}\n", b.display(), a.display())
    );

    // A name that is taken, and no name.
    row_menu(&mut h, &a, Some("Categories"), "Add new...");
    for (name, said) in [
        ("Work", "Category name already exists"),
        ("  ", "Category name is required"),
    ] {
        replace_text(&mut h, "Category name", name);
        click(&mut h, Role::Button, "OK");
        h.run();
        assert!(has(&h, Role::Label, said), "{said}");
    }
    name_category(&mut h, "Play");
    assert_eq!(
        file(),
        format!("Work\t{}\nPlay\t{}\n", b.display(), a.display())
    );

    click(&mut h, Role::Button, "Actions of Work");
    click(&mut h, Role::MenuItem, "Rename category");
    h.run();
    name_category(&mut h, "Job");
    assert!(group_shown(&h, "Job") && !group_shown(&h, "Work"));

    click(&mut h, Role::Button, "Actions of Job");
    click(&mut h, Role::MenuItem, "Delete category");
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(group_shown(&h, "Job"));
    click(&mut h, Role::Button, "Actions of Job");
    click(&mut h, Role::MenuItem, "Delete category");
    click(&mut h, Role::Button, "Yes");
    h.run();
    assert_eq!(file(), format!("Play\t{}\n", a.display()));

    // "Remove project from the list" takes it out of the group it was picked in.
    row_menu(&mut h, &a, None, "Remove project from the list");
    assert_eq!(rows(&h, &a), 1, "still a favourite or gone from recent");
}

#[test]
fn a_group_closes_and_opens_and_the_search_filters_every_group() {
    let (conf, a, b) = two_recent("fav-groups");
    let text = format!("Work\t{}\n", b.display());
    std::fs::write(conf.join("favourites.txt"), text).unwrap();
    let mut h = start_page(&conf);
    assert_eq!((rows(&h, &a), rows(&h, &b)), (1, 2));
    click(&mut h, Role::Button, "Group Recent repositories");
    h.run();
    assert_eq!((rows(&h, &a), rows(&h, &b)), (0, 1));
    click(&mut h, Role::Button, "Group Recent repositories");
    h.run();
    assert_eq!(rows(&h, &a), 1);

    let name = a.file_name().unwrap().to_str().unwrap();
    replace_text(&mut h, "Search repositories", name);
    assert_eq!((rows(&h, &a), rows(&h, &b)), (1, 0));
    assert!(!group_shown(&h, "Work"));
}

#[test]
fn favourites_open_from_the_start_menu_and_the_folder_button() {
    let (conf, a, b) = two_recent("fav-menu");
    std::fs::write(
        conf.join("favourites.txt"),
        format!("Work\t{}\n", b.display()),
    )
    .unwrap();
    let mut h = start_page(&conf);
    click(&mut h, Role::Button, "Start");
    pick_from_submenu(&mut h, "Favorite repositories", "Work");
    pick_from_submenu(&mut h, "Work", &b.display().to_string());
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    assert_eq!(h.state().repo().unwrap().root(), b);

    let folder = b.file_name().unwrap().to_str().unwrap();
    click(&mut h, Role::Button, folder);
    wait_for_label(&mut h, Role::MenuItem, "Favorite repositories");
    assert!(has(&h, Role::MenuItem, &a.display().to_string()));
}

#[test]
fn an_entry_that_is_gone_is_asked_about() {
    let a = make_fixture("gone-a");
    let conf = temp_dir("gone-conf");
    let (one, two) = (a.join("no-such-one"), a.join("no-such-two"));
    let recent = format!("{}\n{}\n{}\n", one.display(), two.display(), a.display());
    std::fs::write(conf.join("recent.txt"), &recent).unwrap();
    let favourites = format!("Work\t{}\n", one.display());
    std::fs::write(conf.join("favourites.txt"), &favourites).unwrap();
    let mut h = start_page(&conf);
    let label = two.display().to_string();

    click(&mut h, Role::Link, &label);
    wait_for_label(&mut h, Role::Button, "Cancel");
    assert!(has(&h, Role::Button, "Remove all 2 invalid repositories"));
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(read(conf.join("recent.txt")), recent);
    assert!(h.state().repo().is_none() && h.state().message_text().is_none());

    click(&mut h, Role::Link, &label);
    click(
        &mut h,
        Role::Button,
        "Remove the selected invalid repository",
    );
    h.run();
    assert_eq!(rows(&h, &two), 0);
    assert_eq!(rows(&h, &one), 2);

    row_menu(&mut h, &a, None, "Remove missing projects from the list");
    assert_eq!(rows(&h, &one), 0);
    assert_eq!(read(conf.join("recent.txt")), format!("{}\n", a.display()));
    assert_eq!(read(conf.join("favourites.txt")), "");
}

#[test]
fn every_entry_that_is_gone_can_be_removed_at_once() {
    let conf = temp_dir("gone-all-conf");
    let root = temp_dir("gone-all");
    let (one, two) = (root.join("one"), root.join("two"));
    let recent = format!("{}\n{}\n", one.display(), two.display());
    std::fs::write(conf.join("recent.txt"), recent).unwrap();
    let mut h = start_page(&conf);
    click(&mut h, Role::Link, &one.display().to_string());
    click(&mut h, Role::Button, "Remove all 2 invalid repositories");
    h.run();
    assert_eq!(read(conf.join("recent.txt")), "");
    assert!(has(&h, Role::Label, "No recent repositories"));
}

#[test]
fn the_recent_repositories_are_cleared_after_a_question() {
    let (conf, a, _) = two_recent("clear-recent");
    let mut h = start_page(&conf);
    for (answer, left) in [("No", 1), ("Yes", 0)] {
        click(&mut h, Role::Button, "Actions of Recent repositories");
        click(&mut h, Role::MenuItem, "Clear all recent repositories");
        click(&mut h, Role::Button, answer);
        h.run();
        assert_eq!(rows(&h, &a), left, "{answer}");
    }
    assert_eq!(read(conf.join("recent.txt")), "");
}

#[test]
fn two_instances_keep_each_others_entries_and_refresh_shows_them() {
    let a = make_fixture("two-a");
    let b = make_fixture("two-b");
    let c = make_fixture("two-c");
    let conf = temp_dir("two-conf");
    // Both start before either has opened anything.
    let mut first = start_page(&conf);
    let mut second = start_page(&conf);
    let open = |h: &mut Harness<'_, GitExtApp>, dir: &Path| {
        h.state_mut().request_open(dir);
        wait_until(h, "the history to load", |app| {
            loaded(app) && app.repo().is_some_and(|r| r.root() == dir)
        });
    };
    open(&mut first, &a);
    open(&mut second, &b);
    open(&mut first, &c);
    let text = format!("{}\n{}\n{}\n", c.display(), b.display(), a.display());
    assert_eq!(read(conf.join("recent.txt")), text);

    // The second instance has not seen `c` yet.
    assert_eq!(second.state().recent().paths(), [b.clone(), a.clone()]);
    click(&mut second, Role::Button, "Dashboard");
    click(&mut second, Role::MenuItem, "Refresh");
    second.run();
    assert_eq!(second.state().recent().paths(), [c, b, a]);
}
