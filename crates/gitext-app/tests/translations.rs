//! The app in another language. The chosen language is the process's, so these tests are a
//! binary of their own and take turns.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use egui::{Key, Modifiers, Rect, Role, Shape, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;
use gitext_i18n::{Language, set_language, tr, tr_in};

#[path = "app/support.rs"]
#[allow(dead_code)]
mod support;

use support::*;

/// Held while a test has its language. English is back when it is dropped.
struct Turn(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Turn {
    fn drop(&mut self) {
        set_language(Language::ENGLISH);
    }
}

fn turn() -> Turn {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = Turn(TURN.lock().unwrap_or_else(PoisonError::into_inner));
    set_language(Language::ENGLISH);
    turn
}

/// A commit repository and a settings folder that chooses `code`.
fn fixture(name: &str, code: &str) -> (PathBuf, PathBuf) {
    let repo = make_commit_repo(name);
    let conf = repo.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("language.txt"), format!("language={code}\n")).unwrap();
    (repo, conf)
}

fn chosen(conf: &Path) -> String {
    std::fs::read_to_string(conf.join("language.txt")).unwrap()
}

/// The names of the menu bar, in the chosen language.
fn menu_bar(h: &Harness<'_, GitExtApp>, names: &[&str]) {
    for name in names {
        assert!(has(h, Role::Button, name), "no menu {name}");
    }
}

const ENGLISH_MENUS: [&str; 7] = [
    "Start",
    "Repository",
    "Navigate",
    "View",
    "Commands",
    "Tools",
    "Help",
];
/// Git Extensions' German for the same.
const GERMAN_MENUS: [&str; 7] = [
    "Start",
    "Repository",
    "Navigieren",
    "Ansicht",
    "Befehle",
    "Werkzeuge",
    "Hilfe",
];

fn press(h: &mut Harness<'_, GitExtApp>, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    h.step();
    h.step();
}

/// Step until the background reads that show a "Loading" are done.
fn settle(h: &mut Harness<'_, GitExtApp>) {
    for round in 0..200 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
        let loading = [tr("Loading…"), tr("Loading..."), tr("Reading…")];
        let busy = loading
            .iter()
            .any(|&text| h.query_all_by_label(text).next().is_some());
        if round > 10 && !busy {
            break;
        }
    }
}

#[test]
fn the_language_is_switched_in_open_windows_and_survives_a_restart() {
    let _turn = turn();
    let (repo, conf) = fixture("lang-switch", "en");
    let file = conf.join("language.txt");
    std::fs::write(&file, "# mine\nlanguage=en\nlater=1\n").unwrap();
    let mut h = open_configured(&conf, &repo);
    menu_bar(&h, &ENGLISH_MENUS);
    // A second window, open while the language changes.
    press(&mut h, Modifiers::COMMAND, Key::Space);
    wait_for_label(&mut h, Role::List, "Unstaged changes");
    assert!(has(&h, Role::Button, "Stage all"));
    // The settings lie over it.
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    wait_for_label(&mut h, Role::Button, "Appearance");
    click(&mut h, Role::Button, "Appearance");
    click(&mut h, Role::ComboBox, "Language");
    click(&mut h, Role::ListBoxOption, "Deutsch");
    click(&mut h, Role::Button, "Apply");
    settle(&mut h);
    assert!(has(&h, Role::Button, "Übernehmen"), "the settings stayed");
    assert!(has(&h, Role::Button, "Erscheinungsbild"));
    menu_bar(&h, &GERMAN_MENUS);
    click(&mut h, Role::Button, "Abbrechen");
    h.run();
    assert!(
        has(&h, Role::Button, "Alles stagen"),
        "the commit window stayed"
    );
    assert_eq!(chosen(&conf), "# mine\nlanguage=de\nlater=1\n");
    drop(h);

    set_language(Language::ENGLISH);
    let h = open_configured(&conf, &repo);
    menu_bar(&h, &GERMAN_MENUS);
    assert_eq!(chosen(&conf), "# mine\nlanguage=de\nlater=1\n");
}

#[test]
fn an_unknown_language_is_english() {
    let _turn = turn();
    for code in ["xx", "ar", "vi-VN", ""] {
        let (repo, conf) = fixture("lang-unknown", code);
        let h = open_configured(&conf, &repo);
        menu_bar(&h, &ENGLISH_MENUS);
        // Nothing is written back unasked.
        assert_eq!(chosen(&conf), format!("language={code}\n"));
    }
}

#[test]
fn relative_dates_take_the_languages_plurals() {
    let _turn = turn();
    let day = 24 * 3600;
    let ago = |then: i64| gitext_app::fmt::relative_date(1000 * day, 1000 * day - then);
    assert_eq!(ago(1), "1 second ago");
    assert_eq!(ago(2 * day), "2 days ago");
    set_language(Language::from_code("de").unwrap());
    assert_eq!(ago(1), "vor 1 Sekunde");
    assert_eq!(ago(2), "vor 2 Sekunden");
    assert_eq!(ago(day), "vor 1 Tag");
    assert_eq!(ago(2 * day), "vor 2 Tagen");
    assert_eq!(ago(800 * day), "vor 2 Jahren");
}

/// The arguments of the git commands run in `repo` since `after`, oldest first.
fn commands(repo: &Path, after: u64) -> Vec<String> {
    gitext_git::command_log()
        .into_iter()
        .filter(|e| e.id > after && e.cwd.starts_with(repo))
        .map(|e| e.short_args().to_owned())
        .collect()
}

/// Commit and stash through the windows, with their texts as `tr` gives them; what git was asked
/// to do, and what the settings folder then holds.
fn work(code: &str) -> (Vec<String>, String, Vec<(String, String)>) {
    let (repo, conf) = fixture("lang-work", code);
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    let mut h = open_configured(&conf, &repo);
    let after = gitext_git::command_log().last().map_or(0, |e| e.id);
    press(&mut h, Modifiers::COMMAND, Key::Space);
    wait_for_label(&mut h, Role::Button, tr("Stage all"));
    settle(&mut h);
    click(&mut h, Role::Button, tr("Stage all"));
    settle(&mut h);
    let message = h.get_by_role(Role::MultilineTextInput);
    message.focus();
    h.step();
    h.get_by_role(Role::MultilineTextInput)
        .type_text("Add new.txt");
    h.step();
    press(&mut h, Modifiers::COMMAND, Key::Enter);
    wait_for(&mut h, "the commit", |_| {
        run(&repo, &["log", "-1", "--format=%s"]) == "Add new.txt"
    });
    settle(&mut h);
    let mut asked: Vec<String> = commands(&repo, after)
        .into_iter()
        .filter(|a| {
            a.starts_with("add") || a.starts_with("commit") || a.starts_with("update-index")
        })
        .collect();
    asked.dedup();
    let subject = run(&repo, &["log", "-1", "--format=%B"]);
    let mut settings = Vec::new();
    for entry in std::fs::read_dir(&conf).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        // These hold what differs from run to run.
        if entry.path().is_file() && !matches!(name.as_str(), "language.txt" | "recent.txt") {
            settings.push((name, std::fs::read_to_string(entry.path()).unwrap()));
        }
    }
    settings.sort();
    (asked, subject, settings)
}

#[test]
fn git_is_asked_and_settings_are_written_the_same_in_every_language() {
    let _turn = turn();
    let english = work("en");
    let german = work("de");
    assert_eq!(tr("Stage all"), "Alles stagen", "German was chosen");
    assert!(!english.0.is_empty());
    assert_eq!(english, german);
}

#[test]
fn a_build_server_is_stored_under_its_english_name() {
    let _turn = turn();
    let (repo, conf) = fixture("lang-build", "de");
    let mut h = open_configured(&conf, &repo);
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    let page = tr("Build server integration");
    assert_ne!(page, "Build server integration");
    for (role, label) in [
        (Role::Button, page),
        (Role::ComboBox, tr("Build server type")),
        (Role::ListBoxOption, "Jenkins"),
        (Role::Button, tr("OK")),
    ] {
        click(&mut h, role, label);
        h.run();
    }
    // One folder of a repository below "build-servers".
    let folder = std::fs::read_dir(conf.join("build-servers"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let stored = std::fs::read_to_string(folder.join("build-server.txt")).unwrap();
    assert!(stored.contains("BuildServer.Type=Jenkins\n"), "{stored}");
}

/// A text as painted.
struct Painted {
    text: String,
    rect: Rect,
    clip: Rect,
    elided: bool,
}

fn painted(shape: &Shape, clip: Rect, into: &mut Vec<Painted>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| painted(s, clip, into)),
        Shape::Text(text) if text.angle == 0.0 => {
            let words = text.galley.job.text.trim();
            if !words.is_empty() {
                into.push(Painted {
                    text: words.to_owned(),
                    rect: text.galley.rect.translate(text.pos.to_vec2()),
                    clip,
                    elided: text.galley.elided,
                });
            }
        }
        _ => {}
    }
}

/// What does not fit in one place.
struct Place {
    found: Vec<String>,
    /// Where the leftmost text starts, if that is left of the window: a dialog, centred, that is
    /// wider than the window.
    left: f32,
}

/// The texts on screen that are cut off at a side or lie over one another.
fn misfits(h: &Harness<'_, GitExtApp>) -> Place {
    let mut texts = Vec::new();
    for clipped in &h.output().shapes {
        painted(&clipped.shape, clipped.clip_rect, &mut texts);
    }
    // What is scrolled out of sight does not count.
    // The command log's lines are never translated, and how many there are varies.
    texts.retain(|t| !t.text.contains(" ms "));
    texts.retain(|t| {
        let seen = t.rect.intersect(t.clip);
        seen.width() > 0.0 && seen.height() > t.rect.height() / 2.0
    });
    let left = texts.iter().fold(0.0, |left, t| t.rect.left().min(left));
    let mut found = Vec::new();
    for t in &texts {
        if t.rect.right() > t.clip.right() + 1.0 || t.rect.left() < t.clip.left() - 1.0 {
            found.push(format!("cut: {:?}", t.text));
        }
        if t.elided {
            found.push(format!("elided: {:?}", t.text));
        }
    }
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            let both = a.rect.intersect(b.rect);
            if a.clip == b.clip && both.width() > 1.5 && both.height() > 4.0 && a.rect != b.rect {
                found.push(format!("over one another: {:?} and {:?}", a.text, b.text));
            }
        }
    }
    Place { found, left }
}

/// The menus of the bar: GE's class for the name's translation, and the name.
const BAR: [(&str, &str); 10] = [
    ("FormBrowse", "Start"),
    ("FormBrowse", "Dashboard"),
    ("FormBrowse", "Repository"),
    ("FormBrowse", "Navigate"),
    ("FormBrowse", "View"),
    ("FormBrowse", "Commands"),
    ("FormBrowse", "GitHub"),
    ("FormBrowse", "Plugins"),
    ("FormBrowse", "Tools"),
    ("FormBrowse", "Help"),
];

/// Entries the walk leaves alone: they start programs, ask servers or end the app.
const NOT_OPENED: [&str; 12] = [
    "Exit",
    "Git bash",
    "Git GUI",
    "GitK",
    "File Explorer",
    "Check for updates",
    "Fork/Clone repository...",
    "View pull requests...",
    "Create pull requests...",
    "Add upstream remote",
    "Compress git database",
    "Update all submodules",
];

/// What does not fit, by place. A place is named the same in every language.
type Misfits = std::collections::BTreeMap<String, Place>;

#[test]
fn german_fits_the_menus_dialogs_and_settings_pages() {
    let _turn = turn();
    const SIZES: [Vec2; 2] = [WINDOW, Vec2::new(480.0, 320.0)];
    // One language at a time, both sizes side by side.
    let [english, german] = ["en", "de"].map(|code| {
        std::thread::scope(|scope| {
            SIZES
                .map(|size| {
                    scope.spawn(move || {
                        let name = format!("lang-fit-{}", size.x);
                        let (repo, conf) = fixture(&name, code);
                        walk(&conf, &repo, size)
                    })
                })
                .map(|walk| walk.join().unwrap())
        })
    });
    for ((size, english), german) in SIZES.into_iter().zip(english).zip(german) {
        assert!(german.len() > 60, "only {} places", german.len());
        assert!(english.keys().eq(german.keys()), "not the same places");
        let mut worse = Vec::new();
        for (place, german) in &german {
            let english = &english[place];
            // What does not fit in English either is not the translation's. In a window that
            // GE's dialogs do not fit, a dialog scrolls, and more of a longer text is outside.
            let counted = |place: &Place| {
                place
                    .found
                    .iter()
                    .filter(|f| size == WINDOW || !f.starts_with("cut"))
                    .count()
            };
            if counted(german) > counted(english) || german.left < english.left - 1.0 {
                worse.push(format!(
                    "{place}: from {} {:?}\n    in English: from {} {:?}",
                    german.left, german.found, english.left, english.found
                ));
            }
        }
        assert!(worse.is_empty(), "at {size:?}\n{}", worse.join("\n"));
    }
}

fn walk(conf: &Path, repo: &Path, size: Vec2) -> Misfits {
    let open = || {
        let mut h = open_configured(conf, repo);
        h.set_size(size);
        settle(&mut h);
        h
    };
    let mut places = Misfits::new();
    let mut look = |h: &Harness<'_, GitExtApp>, place: String| {
        places.insert(place, misfits(h));
    };
    let mut h = open();
    look(&h, "browse window".to_owned());
    for (class, menu) in BAR {
        let title = tr_in(class, menu);
        if !has(&h, Role::Button, title) {
            // A narrow window puts the last menus elsewhere.
            continue;
        }
        click(&mut h, Role::Button, title);
        settle(&mut h);
        look(&h, menu.to_owned());
        let entries: Vec<String> = h
            .query_all_by_role(Role::MenuItem)
            .filter(|n| !n.accesskit_node().is_disabled())
            .filter_map(|n| n.accesskit_node().label())
            .collect();
        press(&mut h, Modifiers::NONE, Key::Escape);
        for (at, entry) in entries.into_iter().enumerate() {
            if NOT_OPENED.iter().any(|&not| tr(not) == entry) {
                continue;
            }
            let mut h = open();
            click(&mut h, Role::Button, title);
            let node = h.query_all_by_role_and_label(Role::MenuItem, &entry).next();
            let Some(node) = node else {
                continue;
            };
            node.click_accesskit();
            settle(&mut h);
            look(&h, format!("{menu} entry {at:02}"));
        }
    }
    // The pages of the settings.
    let mut h = open();
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    settle(&mut h);
    for page in [
        "General",
        "Appearance",
        "Confirmations",
        "Detailed",
        "Build server integration",
        "Config",
    ] {
        let node = h.query_all_by_role_and_label(Role::Button, tr(page)).next();
        if let Some(node) = node {
            node.click();
            settle(&mut h);
            look(&h, format!("settings {page}"));
        }
    }
    places
}

/// The texts painted, as [`misfits`] takes them.
fn texts(h: &Harness<'_, GitExtApp>) -> Vec<Painted> {
    let mut texts = Vec::new();
    for clipped in &h.output().shapes {
        painted(&clipped.shape, clipped.clip_rect, &mut texts);
    }
    texts
}

/// Where `text` is painted, the last time: a dialog lies over what painted it first.
fn place_of(h: &Harness<'_, GitExtApp>, text: &str) -> Rect {
    let texts = texts(h);
    let found = texts.iter().rev().find(|t| t.text == text);
    found.unwrap_or_else(|| panic!("no {text:?}")).rect
}

/// The app on `dir` in German.
fn in_german(dir: &Path, size: Vec2) -> Harness<'static, GitExtApp> {
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("language.txt"), "language=de\n").unwrap();
    let mut h = open_configured(&conf, dir);
    h.set_size(size);
    wait_until(&mut h, "the history", loaded);
    settle(&mut h);
    h
}

fn menu(h: &mut Harness<'_, GitExtApp>, menu: &str, entry: &str) {
    click(h, Role::Button, tr_in("FormBrowse", menu));
    click(h, Role::MenuItem, tr(entry));
    settle(h);
}

fn settings_page(h: &mut Harness<'_, GitExtApp>, name: &str) {
    press(h, Modifiers::COMMAND, Key::Comma);
    settle(h);
    let node = h.get_by_role_and_label(Role::Button, tr(name));
    node.click_accesskit();
    settle(h);
    settle(h);
}

#[test]
fn german_names_of_the_settings_tree_stay_inside_it() {
    let _turn = turn();
    let dir = make_commit_repo("lang-tree");
    let mut h = in_german(&dir, WINDOW);
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    settle(&mut h);
    for name in [
        "Create local tracking branches",
        "Periodic background fetch",
        "Impact Graph",
    ] {
        let row = h.get_by_role_and_label(Role::Button, tr(name)).rect();
        let text = place_of(&h, tr(name));
        assert!(
            text.right() <= row.right() + 0.5,
            "{name}: {text:?} {row:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_german_page_of_obsolete_branches_is_no_wider_than_the_window() {
    let _turn = turn();
    let dir = make_commit_repo("lang-obsolete");
    let mut h = in_german(&dir, Vec2::new(860.0, 640.0));
    let cut = |h: &Harness<'_, GitExtApp>| -> Vec<String> {
        let found = misfits(h).found;
        found.into_iter().filter(|f| f.starts_with("cut")).collect()
    };
    let before = cut(&h);
    settings_page(&mut h, "Delete obsolete branches");
    let new: Vec<String> = cut(&h)
        .into_iter()
        .filter(|f| !before.contains(f))
        .collect();
    assert!(new.is_empty(), "{new:?}");
    // The caption of the dialog names the plugin in German.
    let title = format!(
        "{} - Plugin: {}",
        tr("Settings"),
        tr("Delete obsolete branches")
    );
    place_of(&h, &title);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_caption_and_the_groups_of_the_german_pull_dialog_are_as_wide_as_it() {
    let _turn = turn();
    let dir = make_commit_repo("lang-pull");
    let mut h = in_german(&dir, Vec2::new(1000.0, 720.0));
    click(&mut h, Role::Button, tr("Pull options"));
    click(&mut h, Role::MenuItem, tr("Open pull dialog..."));
    settle(&mut h);
    settle(&mut h);
    let p = gitext_ui::theme::palette();
    let shapes = support::painted(&h);
    let caption = shapes
        .iter()
        .find_map(|shape| match shape {
            Shape::Rect(r) if r.fill == p.dialog_caption_bg => Some(r.rect),
            _ => None,
        })
        .expect("the caption");
    let widest = texts(&h)
        .iter()
        .filter(|t| caption.left() <= t.rect.left() && t.rect.top() > caption.bottom())
        .filter(|t| t.rect.left() < caption.right() && t.rect.top() < caption.top() + 450.0)
        .fold(0.0, |right: f32, t| right.max(t.rect.right()));
    assert!(caption.right() >= widest, "{caption:?} {widest}");
    let groups: Vec<Rect> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Rect(r)
                if r.stroke.color == p.control_border
                    && r.rect.width() > 400.0
                    && caption.x_range().contains(r.rect.left())
                    && r.rect.top() > caption.bottom() =>
            {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    assert!(groups.len() >= 4, "{groups:?}");
    for group in &groups {
        assert!(
            (group.right() - groups[0].right()).abs() < 1.0,
            "{groups:?}"
        );
        assert!(group.right() <= caption.right(), "{group:?} {caption:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_german_merge_in_progress_is_said_in_one_sentence() {
    let _turn = turn();
    let dir = make_conflict_repo("lang-merge");
    let h = in_german(&dir, WINDOW);
    let sentence = tr("{0} is currently in progress with merge conflicts.");
    assert!(sentence.contains("Merge-Konflikten"), "{sentence}");
    let whole = sentence.replace("{0}", tr("Merge"));
    place_of(&h, &whole);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn german_captions_questions_and_tabs_are_translated() {
    let _turn = turn();
    let dir = make_commit_repo("lang-captions");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let mut h = in_german(&dir, WINDOW);
    // GE's FormBrowse has its own word for the tab.
    let painted: Vec<String> = texts(&h).into_iter().map(|t| t.text).collect();
    assert!(painted.iter().any(|t| t == "Diff"), "{painted:?}");

    menu(&mut h, "Commands", "Reset changes...");
    let question = "Sind Sie sicher, dass Sie Ihre Änderungen zurücksetzen möchten?";
    wait_for(&mut h, "the question", |h| {
        h.query_all_by_label_contains(question).next().is_some()
    });
    press(&mut h, Modifiers::NONE, Key::Escape);

    menu(&mut h, "Commands", "Archive revision...");
    wait_for(&mut h, "the commit", |h| {
        texts(h).iter().any(|t| t.text.starts_with("Autor:"))
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_german_headers_of_the_push_page_stay_in_their_columns() {
    let _turn = turn();
    let (h, dir) = open_remote_fixture("lang-push", "");
    drop(h);
    let mut h = in_german(&dir, WINDOW);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, tr("Push multiple branches"));
    let force = tr("Force");
    wait_for(&mut h, "the grid", |h| {
        texts(h).iter().any(|t| t.text == force)
    });
    settle(&mut h);
    let force = place_of(&h, force);
    let next = texts(&h)
        .into_iter()
        .filter(|t| (t.rect.center().y - force.center().y).abs() < 12.0)
        .filter(|t| t.rect.left() > force.left())
        .map(|t| t.rect.left())
        .fold(f32::INFINITY, f32::min);
    assert!(force.right() + 2.0 <= next, "{force:?} {next}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_browse_button_of_the_german_patch_window_keeps_its_margin() {
    let _turn = turn();
    let dir = make_commit_repo("lang-view-patch");
    let mut h = in_german(&dir, WINDOW);
    menu(&mut h, "Commands", "View patch file...");
    wait_for(&mut h, "the window", |h| {
        !h.state().window_titles().is_empty()
    });
    settle(&mut h);
    // The label is the noun, not GE's verb.
    let label = place_of(&h, "Patch");
    let button = place_of(&h, tr("Browse"));
    let frame = h
        .query_all_by_role(Role::Window)
        .map(|node| node.rect())
        .find(|rect| rect.contains(button.center()))
        .expect("the window");
    // As far from the right edge as the label is from the left one.
    let (left, right) = (label.left() - frame.left(), frame.right() - button.right());
    assert!(right >= left, "{left} {right}: {button:?} {frame:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_german_stash_buttons_stand_in_rows_with_centred_words() {
    let _turn = turn();
    let dir = make_commit_repo("lang-stash");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let mut h = in_german(&dir, WINDOW);
    click(&mut h, Role::Button, tr("Manage stashes"));
    wait_for_label(&mut h, Role::Button, tr("Stash all changes"));
    settle(&mut h);
    let button = |h: &Harness<'_, GitExtApp>, name: &str| {
        h.get_by_role_and_label(Role::Button, tr(name)).rect()
    };
    for (left, right) in [
        ("Stash all changes", "Stash selected changes"),
        ("Drop Selected Stash", "Apply Selected Stash"),
    ] {
        let (a, b) = (button(&h, left), button(&h, right));
        assert_eq!((a.top(), a.height()), (b.top(), b.height()), "{left}");
    }
    for name in ["Drop Selected Stash", "Stash selected changes"] {
        let middle = button(&h, name).center().x;
        let lines: Vec<f32> = h
            .output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(t) if t.galley.job.text == tr(name) => Some(t),
                _ => None,
            })
            .flat_map(|t| {
                t.galley
                    .rows
                    .iter()
                    .map(|row| t.pos.x + row.pos.x + row.size.x / 2.0)
            })
            .collect();
        assert!(!lines.is_empty(), "{name}");
        for line in lines {
            assert!((line - middle).abs() < 3.0, "{name}: {line} {middle}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_fields_of_the_german_clone_dialog_line_up() {
    let _turn = turn();
    let dir = make_commit_repo("lang-clone");
    let mut h = in_german(&dir, WINDOW);
    menu(&mut h, "Start", "Clone repository...");
    wait_for(&mut h, "the dialog", |h| {
        h.query_all_by_label(tr("Subdirectory to create:"))
            .next()
            .is_some()
    });
    settle(&mut h);
    let lefts: Vec<f32> = [
        "Repository to clone:",
        "Destination:",
        "Subdirectory to create:",
        "Branch:",
    ]
    .iter()
    .map(|&caption| {
        h.query_all_by_label(tr(caption))
            .filter(|node| {
                let role = node.accesskit_node().role();
                matches!(role, Role::TextInput | Role::ComboBox)
            })
            .map(|node| node.rect().left())
            .next()
            .unwrap_or_else(|| panic!("no field {caption}"))
    })
    .collect();
    for left in &lefts {
        assert!((left - lefts[0]).abs() < 1.5, "{lefts:?}");
    }
    // The longer German "Browse" does not push the rows below it further out.
    let buttons: Vec<f32> = h
        .query_all_by_role_and_label(Role::Button, tr("Browse"))
        .map(|node| node.rect().right())
        .collect();
    assert_eq!(buttons.len(), 2, "{buttons:?}");
    assert!((buttons[0] - buttons[1]).abs() < 0.5, "{buttons:?}");
    let rights: Vec<f32> = [
        "Repository to clone:",
        "Destination:",
        "Subdirectory to create:",
    ]
    .iter()
    .map(|&caption| {
        h.query_all_by_label(tr(caption))
            .find(|node| node.accesskit_node().role() == Role::TextInput)
            .unwrap_or_else(|| panic!("no field {caption}"))
            .rect()
            .right()
    })
    .collect();
    for right in &rights {
        assert!((right - rights[0]).abs() < 0.5, "{rights:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_groups_of_the_german_general_settings_are_equally_wide() {
    let _turn = turn();
    let dir = make_commit_repo("lang-general");
    let mut h = in_german(&dir, WINDOW);
    settings_page(&mut h, "General");
    let p = gitext_ui::theme::palette();
    let groups: Vec<Rect> = support::painted(&h)
        .iter()
        .filter_map(|shape| match shape {
            Shape::Rect(r) if r.stroke.color == p.control_border && r.rect.width() > 400.0 => {
                Some(r.rect)
            }
            _ => None,
        })
        .collect();
    assert_eq!(groups.len(), 3, "{groups:?}");
    for group in &groups {
        assert!(
            (group.right() - groups[0].right()).abs() < 0.5,
            "{groups:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}
