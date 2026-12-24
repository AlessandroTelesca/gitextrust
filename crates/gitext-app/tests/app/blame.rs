//! The Blame window.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn blame_window_attributes_lines_and_steps_back_through_revisions() {
    let (mut h, dir) = open_history_fixture("blame");
    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::Button, "Expand docs");
    pick_from_menu(&mut h, Role::TreeItem, JOURNAL, "Blame");
    assert_eq!(h.state().window_titles(), [format!("Blame ({JOURNAL})")]);

    // One label per block: the two commits from before the rename name the old file.
    let delta = blame_label(3, false);
    wait_in_window(&mut h, Role::Label, &delta);
    let count = |h: &Harness<'_, GitExtApp>, label: &str| {
        h.get_by_role(Role::Window)
            .query_all_by_role_and_label(Role::Label, label)
            .count()
    };
    assert_eq!(count(&h, &blame_label(0, true)), 2);
    assert_eq!(count(&h, &blame_label(1, true)), 1);
    assert_eq!(count(&h, &delta), 1);
    let top = |h: &Harness<'_, GitExtApp>, role: Role, label: &str| {
        in_window(h, role, label).unwrap().rect().center().y
    };
    // The labels sit on the lines of their commit.
    for (line, label) in [("BRAVO", blame_label(1, true)), ("delta", delta.clone())] {
        let line_y = top(&h, Role::ListItem, line);
        assert!(
            (line_y - top(&h, Role::Label, &label)).abs() < 1.0,
            "{line}"
        );
    }

    // The blamed revision is described above; clicking a line shows its commit instead.
    let head = commit_hex(&dir, "Add other");
    wait_in_window(&mut h, Role::Label, &head);
    click_in_window(&mut h, Role::ListItem, "BRAVO");
    wait_in_window(&mut h, Role::Label, &commit_hex(&dir, "Change bravo"));

    // Pointing at the margin describes the commit.
    in_window(&h, Role::Label, &delta).unwrap().hover();
    let hash = format!("Commit hash: {}", &commit_hex(&dir, "Append delta")[..8]);
    wait_for(&mut h, "the tooltip", |h| {
        h.query_all_by_label_contains(&hash).next().is_some()
    });

    // "Blame previous revision" of the appended line: the file before "Append delta".
    in_window(&h, Role::ListItem, "delta")
        .unwrap()
        .click_secondary();
    h.step();
    h.step();
    click(&mut h, Role::MenuItem, "Blame previous revision");
    wait_for(&mut h, "the previous blame", |h| {
        in_window(h, Role::ListItem, "foxtrot").is_some()
            && in_window(h, Role::ListItem, "delta").is_none()
    });
    assert!(in_window(&h, Role::Label, &delta).is_none());

    // A double click does the same: before "Change bravo" the line was lower case.
    in_window(&h, Role::ListItem, "BRAVO").unwrap().click();
    h.step();
    in_window(&h, Role::ListItem, "BRAVO").unwrap().click();
    h.step();
    wait_in_window(&mut h, Role::ListItem, "bravo");
    assert!(in_window(&h, Role::ListItem, "BRAVO").is_none());
    // That revision is from before the rename, and the title says what is blamed.
    assert_eq!(h.state().window_titles(), ["Blame (notes.txt)"]);

    // Escape closes the window; the main one stays.
    h.key_press(Key::Escape);
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());
    assert!(h.query_by_role(Role::Window).is_none());
    assert!(has(&h, Role::TreeItem, JOURNAL));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn both_tabs_offer_history_and_blame_by_menu_and_hotkey() {
    let (mut h, dir) = open_history_fixture("entry-points");
    let work_tree = h.state().repo().unwrap().work_tree();
    let history = |path: &str| format!("File History - {path} - {}", work_tree.display());

    click(&mut h, Role::Tab, "Diff");
    // HEAD changes only other.txt. H is the history, B the blame, as in GE.
    click(&mut h, Role::ListItem, "other.txt");
    h.key_press(Key::H);
    h.step();
    h.step();
    assert_eq!(h.state().window_titles(), [history("other.txt")]);
    wait_in_window(&mut h, Role::Row, "Add other");

    // Move the window aside and open a second one: they are independent.
    let title_bar = h.get_by_role(Role::Window).rect().center_top() + egui::vec2(0.0, 12.0);
    let aside = title_bar + egui::vec2(900.0, 0.0);
    h.drag_at(title_bar);
    h.step();
    h.hover_at(aside);
    h.step();
    h.drop_at(aside);
    h.run();
    pick_from_menu(&mut h, Role::ListItem, "other.txt", "Blame");
    assert_eq!(
        h.state().window_titles(),
        [history("other.txt"), "Blame (other.txt)".to_owned()]
    );
    wait_for_label(&mut h, Role::Label, &blame_label(3, false));
    // Escape closes the one that has the keyboard only.
    h.get_by_role_and_label(Role::Window, "Blame (other.txt)")
        .get_by_role_and_label(Role::ListItem, "other")
        .click();
    h.run();
    h.key_press(Key::Escape);
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(h.state().window_titles(), [history("other.txt")]);
    in_window(&h, Role::Row, "Add other").unwrap().click();
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());

    // The file tree: B on a file.
    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::TreeItem, "other.txt");
    h.key_press(Key::B);
    h.step();
    h.step();
    assert_eq!(h.state().window_titles(), ["Blame (other.txt)"]);
    wait_in_window(&mut h, Role::ListItem, "other");
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());

    // A folder has a history but nothing to blame.
    h.get_by_role_and_label(Role::TreeItem, "docs")
        .click_secondary();
    h.step();
    h.step();
    assert!(
        h.get_by_role_and_label(Role::MenuItem, "Blame")
            .accesskit_node()
            .is_disabled()
    );
    click(&mut h, Role::MenuItem, "File history");
    assert_eq!(h.state().window_titles(), [history("docs")]);
    wait_in_window(&mut h, Role::Row, "Rename notes");
    assert!(in_window(&h, Role::Tab, "Commit").is_some());
    assert!(in_window(&h, Role::Tab, "Diff").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The left and right edges of a node in the file window.
fn edges(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> (f32, f32) {
    let rect = in_window(h, role, label).expect(label).rect();
    (rect.left(), rect.right())
}

#[test]
fn the_blame_author_column_is_186_wide_and_its_splitter_resizes_it() {
    let (mut h, dir) = open_history_fixture("blame-column");
    click(&mut h, Role::Tab, "File tree");
    pick_from_menu(&mut h, Role::TreeItem, "other.txt", "Blame");
    let label = blame_label(3, false);
    wait_in_window(&mut h, Role::Label, &label);
    h.run();

    const SPLITTER: &str = "Resize the annotation column";
    // The column, the splitter's 6 px, then the file.
    let columns = |h: &Harness<'_, GitExtApp>| {
        let (left, right) = edges(h, Role::Label, &label);
        let splitter = edges(h, Role::Splitter, SPLITTER);
        assert_eq!(splitter, (right, right + 6.0));
        assert_eq!(edges(h, Role::ListItem, "other").0, right + 6.0);
        right - left
    };
    assert_eq!(columns(&h), 186.0);
    // The label is longer than the column and is cut at its edge.
    let edge = edges(&h, Role::Label, &label).1;
    let clip = h
        .output()
        .shapes
        .iter()
        .find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == label => {
                assert!(t.pos.x + t.galley.size().x > edge, "the label fits");
                Some(c.clip_rect)
            }
            _ => None,
        })
        .expect("the label is painted");
    assert_eq!(clip.right(), edge);

    let drag = |h: &mut Harness<'_, GitExtApp>, by: f32| {
        let from = in_window(h, Role::Splitter, SPLITTER)
            .unwrap()
            .rect()
            .center();
        h.drag_at(from);
        h.step();
        h.hover_at(from + egui::vec2(by, 0.0));
        h.step();
        h.drop_at(from + egui::vec2(by, 0.0));
        h.run();
    };
    drag(&mut h, 80.0);
    assert_eq!(columns(&h), 266.0);
    drag(&mut h, -150.0);
    assert_eq!(columns(&h), 116.0);
    // Neither side can be dragged away.
    drag(&mut h, -1000.0);
    assert_eq!(columns(&h), 10.0);
    drag(&mut h, 3000.0);
    let (left, right) = edges(&h, Role::Splitter, SPLITTER);
    let window = h.get_by_role(Role::Window).rect();
    assert!(left > window.center().x && right < window.right() - 40.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether a `git blame` runs in `dir`.
fn git_blame_running(dir: &Path) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        let process = entry.path();
        std::fs::read_link(process.join("cwd")).is_ok_and(|cwd| cwd == dir)
            && std::fs::read(process.join("cmdline"))
                .is_ok_and(|c| c.split(|&b| b == 0).any(|arg| arg == b"blame"))
    })
}

/// A named pipe that blocks its readers until it is dropped, also when the test fails.
struct Pipe(PathBuf);

impl Pipe {
    fn new(path: PathBuf) -> Self {
        assert!(
            Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        Self(path)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        // Opening a pipe for reading and writing does not block. Readers that wait, or come
        // before the name is gone, see the end of the file once this handle closes.
        let writer = std::fs::File::options()
            .read(true)
            .write(true)
            .open(&self.0);
        let _ = std::fs::remove_file(&self.0);
        drop(writer);
    }
}

#[test]
fn closing_the_blame_window_kills_git_blame() {
    let (mut h, dir) = open_history_fixture("blame-cancel");
    let dir = dir.canonicalize().unwrap();
    click(&mut h, Role::Tab, "File tree");
    wait_for_label(&mut h, Role::TreeItem, "other.txt");
    // git reads the work tree's `.mailmap`: a pipe that nobody writes to keeps `git blame`
    // running.
    let pipe = Pipe::new(dir.join(".mailmap"));

    pick_from_menu(&mut h, Role::TreeItem, "other.txt", "Blame");
    wait_for(&mut h, "git blame to start", |_| git_blame_running(&dir));
    h.key_press(Key::Escape);
    h.step();
    h.step();
    assert!(h.state().window_titles().is_empty());
    wait_for(&mut h, "git blame to be killed", |_| {
        !git_blame_running(&dir)
    });

    // Lets go of anything else that waits for the pipe (the commit info of the window).
    drop(pipe);
    let _ = std::fs::remove_dir_all(dir);
}
