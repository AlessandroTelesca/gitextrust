//! The Diff and File tree tabs.

use std::path::PathBuf;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

/// Three commits over a small tree: the middle one renames a file, changes a binary one and adds
/// one, and the two around it touch `src/main.rs`.
fn open_tree_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = temp_dir(name);
    let date = "2020-02-01 12:00:00 +0000";
    let write = |file: &str, content: &[u8]| {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    let commit = |msg: &str| {
        git(&dir, date, &["add", "-A"]);
        git(&dir, date, &["commit", "-q", "-m", msg]);
    };
    let guide: String = (1..=20).map(|n| format!("guide line {n}\n")).collect();
    git(&dir, date, &["init", "-q", "-b", "main"]);
    write("README.md", b"read me\n");
    write("src/main.rs", b"fn main() {\n    one();\n}\n");
    write("src/util/helpers.rs", b"fn helper() {}\n");
    write("docs/guide.md", guide.as_bytes());
    write("logo.bin", b"\0\x01\x02");
    commit("Start");
    write("src/main.rs", b"fn main() {\n    two();\n}\n");
    git(&dir, date, &["mv", "docs/guide.md", "docs/manual.md"]);
    write("logo.bin", b"\0\x03\x04\x05");
    write("notes.txt", b"remember\n");
    commit("Change things");
    write("src/main.rs", b"fn main() {\n    three();\n}\n");
    commit("Touch main again");

    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    (h, dir)
}

const RENAMED: &str = "docs/manual.md (docs/guide.md)";

#[test]
fn diff_tab_lists_the_files_of_the_commit_and_shows_their_patches() {
    let (mut h, dir) = open_tree_fixture("diff-tab");
    // The Commit tab is the default; the others are enabled.
    assert!(!has(&h, Role::ListItem, "src/main.rs"));
    click(&mut h, Role::Tab, "Diff");

    // HEAD: its one file is listed and its patch shown without a click.
    wait_for_label(&mut h, Role::ListItem, "+    three();");
    assert!(has(&h, Role::ListItem, "src/main.rs"));
    assert!(has(&h, Role::ListItem, "-    two();"));
    assert!(has(&h, Role::ListItem, " fn main() {"));
    assert!(!has(&h, Role::ListItem, "notes.txt"));

    // The middle commit: all of its files; the one that was selected stays selected.
    row(&h, "Change things").click();
    wait_for_label(&mut h, Role::ListItem, "+    two();");
    for file in [RENAMED, "src/main.rs", "logo.bin", "notes.txt"] {
        assert!(has(&h, Role::ListItem, file), "{file} is not listed");
    }
    assert!(has(&h, Role::ListItem, "-    one();"));
    assert!(!has(&h, Role::ListItem, "+    three();"));
    // Sorted like GE: folders first, then the files of the root by name.
    let top = |file: &str| h.get_by_role_and_label(Role::ListItem, file).rect().top();
    assert!(top(RENAMED) < top("src/main.rs"));
    assert!(top("src/main.rs") < top("logo.bin"));
    assert!(top("logo.bin") < top("notes.txt"));

    // Another file, another patch.
    click(&mut h, Role::ListItem, "notes.txt");
    wait_for_label(&mut h, Role::ListItem, "+remember");
    assert!(!has(&h, Role::ListItem, "+    two();"));

    // A binary file shows the message instead of a patch.
    click(&mut h, Role::ListItem, "logo.bin");
    wait_for_label(&mut h, Role::Label, "Binary file: logo.bin");
    assert!(!has(&h, Role::ListItem, "+remember"));

    // Arrow keys move within the list.
    h.key_press(Key::ArrowDown);
    wait_for_label(&mut h, Role::ListItem, "+remember");

    // A pure rename has no hunks: the header lines say what happened.
    click(&mut h, Role::ListItem, RENAMED);
    wait_for_label(&mut h, Role::ListItem, "rename from docs/guide.md");
    assert!(has(&h, Role::ListItem, "rename to docs/manual.md"));

    // The filter narrows the list; the viewer follows.
    h.get_by_label("Filter files").click();
    h.step();
    h.get_by_label("Filter files").type_text("NOTES");
    wait_for_label(&mut h, Role::ListItem, "+remember");
    assert!(has(&h, Role::ListItem, "notes.txt"));
    assert!(!has(&h, Role::ListItem, "src/main.rs"));

    // It is a regular expression.
    let filter_by = |h: &mut Harness<'_, GitExtApp>, text: &str| {
        h.get_by_label("Filter files").click();
        h.step();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.key_press(Key::Backspace);
        h.step();
        h.get_by_label("Filter files").type_text(text);
        h.step();
        h.step();
    };
    let listed = |h: &Harness<'_, GitExtApp>| {
        [RENAMED, "src/main.rs", "logo.bin", "notes.txt"].map(|f| has(h, Role::ListItem, f))
    };
    filter_by(&mut h, r"\.rs$");
    assert_eq!(listed(&h), [false, true, false, false]);
    filter_by(&mut h, "^(docs|LOGO)");
    assert_eq!(listed(&h), [true, false, true, false]);
    // A pattern that is not one (yet) is searched as text, here found nowhere.
    filter_by(&mut h, "main(");
    assert_eq!(listed(&h), [false; 4]);

    // The root commit is compared with the empty tree: everything in it is added.
    h.get_by_label("Filter files").click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.key_press(Key::Backspace);
    h.step();
    row(&h, "Start").click();
    wait_for_label(&mut h, Role::ListItem, "+guide line 1");
    for file in [
        "docs/guide.md",
        "src/util/helpers.rs",
        "src/main.rs",
        "logo.bin",
        "README.md",
    ] {
        assert!(has(&h, Role::ListItem, file), "{file} is not listed");
    }
    assert!(!has(&h, Role::ListItem, "notes.txt"));
    assert!(!has(&h, Role::ListItem, RENAMED));
    click(&mut h, Role::ListItem, "src/main.rs");
    wait_for_label(&mut h, Role::ListItem, "+    one();");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_tree_tab_opens_folders_and_shows_file_contents() {
    let (mut h, dir) = open_tree_fixture("file-tree");
    click(&mut h, Role::Tab, "File tree");

    // The root entries; folders are closed.
    wait_for_label(&mut h, Role::TreeItem, "README.md");
    for entry in ["docs", "src", "logo.bin", "notes.txt"] {
        assert!(has(&h, Role::TreeItem, entry), "{entry} is not listed");
    }
    assert!(!has(&h, Role::TreeItem, "src/main.rs"));

    click(&mut h, Role::Button, "Expand src");
    wait_for_label(&mut h, Role::TreeItem, "src/main.rs");
    assert!(has(&h, Role::TreeItem, "src/util"));
    assert!(!has(&h, Role::TreeItem, "src/util/helpers.rs"));

    // Selecting a file shows its lines.
    click(&mut h, Role::TreeItem, "src/main.rs");
    wait_for_label(&mut h, Role::ListItem, "    three();");
    assert!(has(&h, Role::ListItem, "fn main() {"));

    // The open folder and the selection carry over to another commit.
    row(&h, "Start").click();
    wait_for_label(&mut h, Role::ListItem, "    one();");
    assert!(has(&h, Role::TreeItem, "src/util"));
    assert!(has(&h, Role::TreeItem, "docs"));
    assert!(!has(&h, Role::TreeItem, "notes.txt"));

    // A binary file shows the message.
    click(&mut h, Role::TreeItem, "logo.bin");
    wait_for_label(&mut h, Role::Label, "Binary file: logo.bin");

    // The keyboard: up to the folder above, open it, step into it.
    click(&mut h, Role::TreeItem, "docs");
    h.key_press(Key::ArrowRight);
    wait_for_label(&mut h, Role::TreeItem, "docs/guide.md");
    h.key_press(Key::ArrowRight);
    wait_for_label(&mut h, Role::ListItem, "guide line 1");
    h.key_press(Key::ArrowLeft);
    h.step();
    h.key_press(Key::ArrowLeft);
    wait_for(&mut h, "docs to close", |h| {
        !has(h, Role::TreeItem, "docs/guide.md")
    });

    // Back on the Commit tab the header is shown again.
    click(&mut h, Role::Tab, "Commit");
    wait_for_label(&mut h, Role::Label, "Ada Lovelace <ada@example.com>");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_very_large_file_is_only_shown_on_request() {
    let dir = temp_dir("large-file");
    let date = "2020-02-01 12:00:00 +0000";
    // 6000 lines of 1000 characters: above the 5 MB limit.
    let line = "x".repeat(999);
    std::fs::write(dir.join("big.txt"), format!("{line}\n").repeat(6000)).unwrap();
    git(&dir, date, &["init", "-q", "-b", "main"]);
    git(&dir, date, &["add", "big.txt"]);
    git(&dir, date, &["commit", "-q", "-m", "Big"]);
    let mut h = harness(GitExtApp::with_options(options(None, Some(&dir))));
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    let link = |h: &Harness<'_, GitExtApp>| {
        h.query_all_by_label_contains("Click to show anyway.")
            .next()
            .is_some()
    };

    click(&mut h, Role::Tab, "Diff");
    wait_for(&mut h, "the size warning", link);
    let added = format!("+{line}");
    assert!(!has(&h, Role::ListItem, &added));
    h.get_by_label_contains("Click to show anyway.").click();
    wait_for(&mut h, "the patch", |h| {
        h.query_all_by_role_and_label(Role::ListItem, &added)
            .next()
            .is_some()
    });

    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::TreeItem, "big.txt");
    wait_for(&mut h, "the size warning", link);
    h.get_by_label_contains("Click to show anyway.").click();
    wait_for(&mut h, "the file", |h| {
        h.query_all_by_role_and_label(Role::ListItem, &line)
            .next()
            .is_some()
    });

    // Blame asks first as well.
    pick_from_menu(&mut h, Role::TreeItem, "big.txt", "Blame");
    let window_link = |h: &Harness<'_, GitExtApp>| {
        h.query_by_role(Role::Window).is_some_and(|w| {
            w.query_all_by_label_contains("Click to show anyway.")
                .next()
                .is_some()
        })
    };
    wait_for(&mut h, "the size warning of blame", window_link);
    assert!(in_window(&h, Role::ListItem, &line).is_none());
    h.get_by_role(Role::Window)
        .get_by_label_contains("Click to show anyway.")
        .click();
    wait_for(&mut h, "the blame", |h| {
        in_window(h, Role::ListItem, &line).is_some()
    });
    let _ = std::fs::remove_dir_all(dir);
}

/// A file without a diff has one column of numbers, as narrow as in Git Extensions.
#[test]
fn file_contents_have_the_narrow_line_number_gutter() {
    let dir = temp_dir("gutter");
    let date = "2020-02-01 12:00:00 +0000";
    let text: String = (1..=120).map(|n| format!("row {n}\n")).collect();
    git(&dir, date, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("long.txt"), text).unwrap();
    git(&dir, date, &["add", "-A"]);
    git(&dir, date, &["commit", "-q", "-m", "Long"]);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::TreeItem, "long.txt");
    wait_for_label(&mut h, Role::ListItem, "row 1");
    h.run();

    // Where the gutter ends and the text area starts.
    let line = h.get_by_role_and_label(Role::ListItem, "row 1").rect();
    let painted = |text: &str| {
        h.output()
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos),
                _ => None,
            })
            .find(|p| (p.y - line.top()).abs() < 8.0)
            .unwrap_or_else(|| panic!("{text} is not painted"))
    };
    let number = painted("1").x;
    // Three digits: half of seven 8 px cells, then the 2 px before the text.
    assert_eq!(line.left() - number, 28.0);
    assert_eq!(painted("row 1").x - number, 30.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_file_lists_keep_the_keyboard_after_their_context_menus() {
    let (mut h, dir) = open_tree_fixture("menu-focus-files");
    row(&h, "Change things").click();
    h.run();
    let selected = |h: &Harness<'_, GitExtApp>, name: &str| {
        h.get_by_role_and_label(Role::ListItem, name)
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
    };

    // The Diff tab.
    click(&mut h, Role::Tab, "Diff");
    right_click(&mut h, (Role::ListItem, RENAMED));
    copy_from_submenu(&mut h, "Copy path(s)", "Copy relative path");
    assert!(selected(&h, RENAMED));
    press_settled(&mut h, Key::ArrowDown);
    assert!(!selected(&h, RENAMED), "the Diff tab's list");
    let _ = std::fs::remove_dir_all(dir);

    // The commit dialog.
    let dir = make_commit_repo("menu-focus-commit");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    click_file(&mut h, UNSTAGED, "a.txt");
    file(&h, UNSTAGED, "a.txt").click_secondary();
    h.step();
    h.step();
    click(&mut h, Role::MenuItem, "Copy path");
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(
        file(&h, UNSTAGED, "new.txt").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True),
        "the commit dialog's list"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_conflicted_file_shows_its_combined_diff_below_the_banner() {
    const BANNER: &str = "There are unresolved merge conflicts";
    let dir = make_conflict_repo("commit-combined");
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "b.txt"], &["a.txt"]);
    click_file(&mut h, UNSTAGED, "b.txt");
    wait_for(&mut h, "the hunk", |h| diff_line(h, "++=======").is_some());
    h.run();
    for line in [
        "diff --cc b.txt",
        "@@@ -1 -1 +1,5 @@@",
        "++<<<<<<< HEAD",
        " +ours",
        "+ theirs",
        "++>>>>>>> other",
    ] {
        assert!(diff_line(&h, line).is_some(), "{line}");
    }
    let banner = h.get_by_role_and_label(Role::Button, BANNER).rect();
    let first = diff_line(&h, "diff --cc b.txt").unwrap().rect();
    assert!(banner.bottom() <= first.top(), "{banner} over {first}");

    diff_line(&h, " +ours").unwrap().click_secondary();
    h.step();
    h.step();
    for item in ["Stage selected line(s)", "Reset selected line(s)"] {
        let node = h.get_by_role_and_label(Role::MenuItem, item);
        assert!(node.accesskit_node().is_disabled(), "{item}");
    }

    // The Stash window shows the same of the working directory.
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_file(&mut h, "b.txt");
    wait_for(&mut h, "the hunk", |h| diff_line(h, "++=======").is_some());
    let _ = std::fs::remove_dir_all(dir);
}
