//! Headless tests of the browse window with `egui_kittest`: a real git fixture repository is
//! opened in the real app struct and the accessibility tree is queried.

use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, HarnessBuilder};
use gitext_app::appearance::SchemeReader;
use gitext_app::config::ConfigDir;
use gitext_app::repo::LoadState;
use gitext_app::{AppOptions, GitExtApp};

/// GE's default window width; tall enough for the fixture's commits below the two artificial rows.
const WINDOW: Vec2 = Vec2::new(923.0, 640.0);

/// The most frames `Harness::run` may take to settle before it panics. Its own limit of 4 is
/// about what handing the keyboard back after a menu takes by itself; a background read that
/// answers meanwhile, or a list that scrolls, adds more, depending on how busy the machine is.
const MAX_STEPS: u64 = 64;

/// Run git in `dir` with a hermetic environment and fixed identity.
fn git(dir: &Path, date: &str, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Lovelace")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Ada Lovelace")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date)
        .output()
        .expect("git must be installed");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// The paths a test asked [`temp_path`] for, removed when its thread ends: after the harness is
/// gone, which may save its settings once more, and also when the test fails.
struct Leftovers(RefCell<Vec<PathBuf>>);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for path in self.0.get_mut() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

thread_local! {
    static LEFTOVERS: Leftovers = const { Leftovers(RefCell::new(Vec::new())) };
}

/// A path for a temporary folder of this test.
fn temp_path(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("gitextrust-app-{name}-{}", std::process::id()));
    LEFTOVERS.with(|left| left.0.borrow_mut().push(path.clone()));
    path
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = temp_path(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Subjects of the fixture, newest first as the grid shows them.
const SUBJECTS: [&str; 8] = [
    "After the merge",
    "Merge branch 'feature'",
    "Main continues",
    "Feature work two",
    "Feature work one",
    "Add license",
    "Add readme",
    "Initial commit",
];

/// A repository with linear history, a merged feature branch, two tags and a remote ref.
fn make_fixture(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    let d = |n: u32| format!("2020-01-{n:02} 12:00:00 +0000");
    let commit = |n: u32, msg: &str| {
        let file = format!("file{n}.txt");
        std::fs::write(dir.join(&file), format!("{msg}\n")).unwrap();
        git(&dir, &d(n), &["add", &file]);
        git(&dir, &d(n), &["commit", "-q", "-m", msg]);
    };
    git(&dir, &d(1), &["init", "-q", "-b", "main"]);
    commit(1, "Initial commit");
    commit(
        2,
        "Add readme\n\nThis explains the project.\n\nSecond paragraph of the body.",
    );
    git(&dir, &d(2), &["tag", "v0.1"]);
    commit(3, "Add license");
    git(&dir, &d(3), &["tag", "-a", "v1.0", "-m", "Release 1.0"]);
    git(&dir, &d(4), &["checkout", "-q", "-b", "feature"]);
    commit(4, "Feature work one");
    commit(5, "Feature work two");
    git(&dir, &d(6), &["checkout", "-q", "main"]);
    commit(6, "Main continues");
    let main_id = git(&dir, &d(6), &["rev-parse", "HEAD"]);
    git(
        &dir,
        &d(7),
        &[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge branch 'feature'",
            "feature",
        ],
    );
    commit(8, "After the merge");
    git(
        &dir,
        &d(8),
        &["update-ref", "refs/remotes/origin/main", &main_id],
    );
    dir
}

/// The grid row of a commit (the accessible node of role list item whose label is the subject).
fn row<'a>(h: &'a Harness<'_, GitExtApp>, subject: &'a str) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::ListItem, subject)
}

/// The ref label `name` in the grid (role label); the left panel and toolbar use other roles.
fn ref_label<'a>(h: &'a Harness<'_, GitExtApp>, name: &'a str) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::Label, name)
}

fn builder() -> HarnessBuilder<GitExtApp> {
    Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(WINDOW)
}

fn harness(app: GitExtApp) -> Harness<'static, GitExtApp> {
    builder().build_eframe(|_cc| app)
}

fn options(config: Option<&Path>, path: Option<&Path>) -> AppOptions {
    AppOptions {
        config_dir: config.map(ConfigDir::new),
        initial_path: path.map(Path::to_path_buf),
        quiet_initial: false,
        scheme_reader: Default::default(),
        git_env: Vec::new(),
    }
}

/// Step frames until `done` holds for the app, or panic after a timeout.
fn wait_until(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn(&GitExtApp) -> bool) {
    let start = Instant::now();
    loop {
        h.step();
        if done(h.state()) {
            h.step();
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn loaded(app: &GitExtApp) -> bool {
    app.repo()
        .is_some_and(|r| matches!(r.state, LoadState::Finished { .. }))
}

fn open_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = make_fixture(name);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    (h, dir)
}

#[test]
fn browse_window_lists_fixture_commits_and_refs() {
    let (mut h, dir) = open_fixture("acceptance");
    h.run();

    // Every commit subject of the fixture is a row of the grid.
    for subject in SUBJECTS {
        row(&h, subject);
    }
    // Every ref of the fixture is a ref label in the grid: the checked out branch, the other
    // branch, both tags and the remote-tracking branch.
    for label in ["main", "feature", "v0.1", "v1.0", "origin/main"] {
        ref_label(&h, label);
    }
    assert_eq!(h.state().repo().unwrap().commit_count(), SUBJECTS.len());
    assert_eq!(
        h.state().title(),
        "gitextrust-app-acceptance-".to_owned()
            + &std::process::id().to_string()
            + " (main) - GitExtRust"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn selecting_a_row_shows_the_commit_in_the_commit_tab() {
    let (mut h, dir) = open_fixture("select");
    h.run();
    // The checked out commit is selected on load.
    let head = h.state().repo().unwrap().selected.expect("HEAD selected");
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "After the merge"
    );
    h.get_by_label_contains(&head.to_hex());

    // Click the row of "Add readme": the Commit tab shows its message and hash.
    row(&h, "Add readme").click();
    wait_until(&mut h, "the full message", |a| {
        a.repo()
            .and_then(|r| r.detail.full(&r.selected.unwrap()))
            .is_some()
    });
    let id = h.state().repo().unwrap().selected.unwrap();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Add readme"
    );
    h.get_by_label_contains("Second paragraph of the body.");
    // The body already holds the subject: the message is shown once, not "subject + body".
    h.get_by_label("Add readme\n\nThis explains the project.\n\nSecond paragraph of the body.");
    h.get_by_label(&id.to_hex());
    h.get_by_label("Ada Lovelace <ada@example.com>");

    // Keyboard: Up moves to "Add license"? No: the grid lists newest first, so Down goes older.
    h.key_press(Key::ArrowDown);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Initial commit"
    );
    // The top row is the working directory, as in GE.
    h.key_press(Key::Home);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Working directory"
    );
    h.key_press(Key::End);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        *SUBJECTS.last().unwrap()
    );
    h.key_press(Key::ArrowUp);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Add readme"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn start_page_is_shown_without_a_repository() {
    let cfg = temp_dir("start-cfg");
    let mut app = GitExtApp::with_options(options(Some(&cfg), None));
    assert!(app.repo().is_none());
    let mut h = {
        app.request_open(PathBuf::from("/nonexistent-gitextrust-path"));
        harness(GitExtApp::with_options(options(Some(&cfg), None)))
    };
    h.run();
    h.get_by_label("Open repository...");
    h.get_by_label("Recent repositories");
    h.get_by_label("No recent repositories");
    assert!(h.state().repo().is_none());
    assert_eq!(h.state().title(), "GitExtRust");
    let _ = std::fs::remove_dir_all(cfg);
}

#[test]
fn opening_a_non_repository_shows_an_error_and_does_not_panic() {
    let dir = temp_dir("notrepo");
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    h.run();
    assert!(h.state().repo().is_none());
    let text = h.state().message_text().expect("an error message");
    assert!(text.contains("is not a git repository"), "{text}");
    h.get_by_label("Cannot open repository");
    h.get_by_label("OK").click();
    h.run();
    assert!(h.state().message_text().is_none());

    // A path that does not exist is reported the same way.
    h.state_mut().request_open(dir.join("missing"));
    h.run();
    assert!(
        h.state()
            .message_text()
            .unwrap()
            .contains("is not a folder")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn recent_repositories_persist_through_the_config_dir() {
    let repo = make_fixture("recent-repo");
    let cfg = temp_dir("recent-cfg");
    {
        let mut h = harness(GitExtApp::with_options(options(Some(&cfg), Some(&repo))));
        wait_until(&mut h, "the history to load", loaded);
        let work_tree = h.state().repo().unwrap().info.work_tree.clone();
        assert_eq!(h.state().recent().paths(), std::slice::from_ref(&work_tree));
        let text = std::fs::read_to_string(cfg.join("recent.txt")).unwrap();
        assert_eq!(text.trim(), work_tree.to_string_lossy());
    }
    // A new app (new process, in effect) shows the entry on its start page.
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    let label = h.state().recent().paths()[0].display().to_string();
    h.get_by_label(&label);
    // Clicking it opens the repository.
    h.get_by_label(&label).click();
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    row(&h, "Initial commit");
    let _ = std::fs::remove_dir_all(repo);
    let _ = std::fs::remove_dir_all(cfg);
}

#[test]
fn refresh_reloads_and_keeps_the_selection() {
    let (mut h, dir) = open_fixture("refresh");
    row(&h, "Add license").click();
    h.step();
    let selected = h.state().repo().unwrap().selected.unwrap();
    // F5 reloads the log.
    h.key_press(Key::F5);
    h.step();
    assert!(h.state().is_loading() || loaded(h.state()));
    wait_until(&mut h, "the reload", loaded);
    assert_eq!(h.state().repo().unwrap().selected, Some(selected));
    assert_eq!(h.state().repo().unwrap().commit_count(), SUBJECTS.len());
    h.run();
    row(&h, "Add license");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_o_opens_the_open_dialog_and_cancel_closes_it() {
    let mut h = harness(GitExtApp::with_options(options(None, None)));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    h.get_by_label("Open repository");
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.query_by_label("Cancel").is_none());
}

#[test]
fn left_panel_lists_refs_and_selects_the_commit_of_a_clicked_branch() {
    let (mut h, dir) = open_fixture("tree");
    h.run();
    for full in [
        "refs/heads/main",
        "refs/heads/feature",
        "refs/tags/v0.1",
        "refs/tags/v1.0",
        "refs/remotes/origin/main",
    ] {
        h.get_by_role_and_label(Role::TreeItem, full);
    }
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/feature")
        .click();
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Feature work two"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether the left-panel leaf `full` is the selected tree item.
fn tree_item_selected(h: &Harness<'_, GitExtApp>, full: &str) -> bool {
    h.get_by_role_and_label(Role::TreeItem, full)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

#[test]
fn left_panel_tree_follows_the_grid_selection_only_for_ref_tips() {
    let (mut h, dir) = open_fixture("tree-sync");
    h.run();
    // Loading selects HEAD, which is the tip of main.
    assert!(tree_item_selected(&h, "refs/heads/main"));
    row(&h, "Feature work two").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/heads/feature"));
    assert!(!tree_item_selected(&h, "refs/heads/main"));
    row(&h, "Add readme").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/tags/v0.1"));
    // A commit that is no ref tip leaves the tree selection where it was.
    row(&h, "Initial commit").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/tags/v0.1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn left_panel_strip_collapses_and_toggles_sections_and_search_selects_a_match() {
    let (mut h, dir) = open_fixture("tree-strip");
    h.run();
    h.get_by_role_and_label(Role::Button, "Collapse all")
        .click();
    h.run();
    assert!(
        h.query_by_role_and_label(Role::TreeItem, "refs/heads/main")
            .is_none()
    );
    h.get_by_role_and_label(Role::TreeItem, "Tags");
    // Expand the Tags section again by its chevron (double click on the row toggles it too).
    h.get_by_role_and_label(Role::TreeItem, "Tags").click();
    h.get_by_role_and_label(Role::TreeItem, "Tags").click();
    h.run();
    // The tags toggle hides the section.
    h.get_by_role_and_label(Role::Button, "Tags").click();
    h.run();
    assert!(h.query_by_role_and_label(Role::TreeItem, "Tags").is_none());
    h.get_by_role_and_label(Role::Button, "Tags").click();
    h.run();
    h.get_by_role_and_label(Role::TreeItem, "Tags");
    // Searching expands the path of the match, selects it and goes to its commit.
    let search = h.get_by_role_and_label(Role::TextInput, "Search branches, remotes and tags");
    search.click();
    search.type_text("feat");
    h.run();
    h.get_by_role_and_label(Role::Button, "Search").click();
    h.run();
    assert!(tree_item_selected(&h, "refs/heads/feature"));
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Feature work two"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bench_pipeline_loads_every_row() {
    let dir = make_fixture("bench");
    let report = gitext_app::bench::bench_load(&dir).unwrap();
    assert_eq!(report.commits, SUBJECTS.len());
    assert!(gitext_app::bench::bench_load(&dir.join("missing")).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

/// Run with `GITEXTRUST_BIG_REPO=/path/to/big/repo cargo test -- --ignored big_repo`: jump around
/// a large history and report how long a frame takes.
#[test]
#[ignore = "needs GITEXTRUST_BIG_REPO"]
fn big_repo_scrolls_to_both_ends() {
    let Some(path) = std::env::var_os("GITEXTRUST_BIG_REPO") else {
        return;
    };
    let mut h = harness(GitExtApp::with_options(options(
        None,
        Some(Path::new(&path)),
    )));
    wait_until(&mut h, "the history to load", loaded);
    let count = h.state().repo().unwrap().commit_count();
    h.key_press(Key::End);
    for _ in 0..40 {
        h.step();
    }
    let last = h
        .state()
        .repo()
        .unwrap()
        .selected_revision()
        .unwrap()
        .subject
        .clone();
    assert!(
        h.query_all_by_role_and_label(Role::ListItem, &last)
            .next()
            .is_some(),
        "the last row is visible"
    );
    h.key_press(Key::Home);
    for _ in 0..5 {
        h.step();
    }
    let start = Instant::now();
    for _ in 0..50 {
        h.key_press(Key::PageDown);
        h.step();
    }
    eprintln!(
        "{count} commits, {:?} per frame (debug build, with accessibility tree)",
        start.elapsed() / 50
    );
}

/// The grid/tabs split is proportional (GE's `RightSplitContainer` has no fixed panel): the top of
/// the tab strip keeps its share of the right column when the window grows.
#[test]
fn grid_tabs_split_scales_with_the_window() {
    let (mut h, dir) = open_fixture("split");
    // GE's default window size, which the numbers below are for.
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    h.run();
    let tab_top =
        |h: &Harness<'_, GitExtApp>| h.get_by_role_and_label(Role::Tab, "Commit").rect().top();
    // Right column: below menu (27) + toolbar (25) + 6 margin; 509 px high at 923x573.
    let top_default = 58.0;
    let share_default = (tab_top(&h) - top_default) / 509.0;
    assert!(
        (share_default - 217.0 / 509.0).abs() < 0.01,
        "default share {share_default}"
    );
    h.set_size(Vec2::new(1920.0, 1080.0));
    h.run();
    h.run();
    let column = 1080.0 - 27.0 - 25.0 - 12.0;
    let share_big = (tab_top(&h) - top_default) / column;
    assert!(
        (share_big - share_default).abs() < 0.01,
        "share after growing: {share_big} vs {share_default}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The dropdowns are custom rows with icons and shortcuts: open one and a submenu.
#[test]
fn start_menu_opens_with_its_items_and_submenu() {
    let cfg = temp_dir("menu-cfg");
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Open...");
    h.get_by_role_and_label(Role::MenuItem, "Exit");
    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "(none)");
    h.get_by_role_and_label(Role::MenuItem, "Open...").click();
    h.run();
    assert!(h.state().message_text().is_none());
    let _ = std::fs::remove_dir_all(cfg);
}

/// Dropdowns are sized to their widest row: the separators must not widen them, yet reach their
/// right edge, and a submenu has room to open beside its row.
#[test]
fn start_menu_is_sized_to_its_items() {
    let cfg = temp_dir("menu-width-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    // Rows are justified, so a row is as wide as the inside of its dropdown.
    let create = h
        .get_by_role_and_label(Role::MenuItem, "Create new repository...")
        .rect();
    let exit = h.get_by_role_and_label(Role::MenuItem, "Exit").rect();
    assert!(exit.width() < 320.0, "popup is {} px wide", exit.width());

    // Both separators start at the caption column (28 px) and end 1 px short of the right edge.
    let lines: Vec<[egui::Pos2; 2]> = h
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::LineSegment { points, .. }
                if points[0].y == points[1].y
                    && points[0].y > create.top()
                    && points[0].y < exit.bottom()
                    && points[0].x == create.left() + 28.0 =>
            {
                Some(points)
            }
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "separators: {lines:?}");
    for line in lines {
        assert_eq!(line[1].x, exit.right() - 1.0);
    }

    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    let parent = h
        .get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .rect();
    let clear = h.get_by_role_and_label(Role::MenuItem, "Clear list").rect();
    assert!(
        clear.left() >= parent.right(),
        "the submenu covers the Start menu: {clear:?} vs {parent:?}"
    );
    let _ = std::fs::remove_dir_all(cfg);
}

/// Rows narrower than their dropdown still put the hover highlight, the shortcut and the submenu
/// arrow at the dropdown's right edge.
#[test]
fn menu_rows_paint_to_the_dropdown_edge() {
    let (mut h, dir) = open_fixture("menu-edge");
    h.get_by_label("Repository").click();
    h.run();
    h.run();
    // Rows are justified, so a row is as wide as the inside of its dropdown.
    let refresh = h.get_by_role_and_label(Role::MenuItem, "Refresh").rect();
    let maintenance = h
        .get_by_role_and_label(Role::MenuItem, "Git maintenance")
        .rect();
    // "File Explorer  Ctrl+Shift+O" makes the dropdown wider than the 180 px minimum.
    assert!(refresh.width() > 182.0, "popup is {} px", refresh.width());
    h.get_by_role_and_label(Role::MenuItem, "Refresh").hover();
    h.run();
    h.run();
    assert_eq!(highlight_right(&h, refresh), refresh.right() - 1.0);

    let shortcut = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(t) if t.galley.text() == "F5" => Some(t.pos.x + t.galley.size().x),
            _ => None,
        })
        .expect("the F5 shortcut is painted");
    let gap = refresh.right() - shortcut;
    assert!((gap - 10.0).abs() < 1.0, "shortcut ends {gap} px short");

    let arrow = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Path(path)
                if path
                    .points
                    .iter()
                    .all(|p| maintenance.y_range().contains(p.y)) =>
            {
                Some(clipped.shape.visual_bounding_rect())
            }
            _ => None,
        })
        .expect("the submenu arrow is painted");
    let gap = maintenance.right() - arrow.center().x;
    assert!((gap - 13.0).abs() < 2.0, "arrow centre is {gap} px short");
    let _ = std::fs::remove_dir_all(dir);
}

/// Same in a submenu sized by a long recent path: a short row's highlight spans it.
#[test]
fn submenu_highlight_spans_a_wide_dropdown() {
    let cfg = temp_dir("menu-edge-cfg");
    std::fs::write(
        cfg.join("recent.txt"),
        "/tmp/a-rather-long-directory-name/another-long-one/Alpha-Repo\n",
    )
    .unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("Start").click();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Recent repositories")
        .hover();
    h.run();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Clear list")
        .hover();
    h.run();
    h.run();
    let clear = h.get_by_role_and_label(Role::MenuItem, "Clear list").rect();
    assert!(clear.width() > 250.0, "popup is {} px", clear.width());
    assert_eq!(highlight_right(&h, clear), clear.right() - 1.0);
    let _ = std::fs::remove_dir_all(cfg);
}

/// Right edge of the selection fill painted in the menu row `row`.
fn highlight_right(h: &Harness<'_, GitExtApp>, row: egui::Rect) -> f32 {
    let fill = gitext_ui::theme::palette().menu_selected_bg;
    h.output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(r)
                if r.fill == fill
                    && r.rect.y_range() == row.y_range()
                    && r.rect.left() == row.left() + 2.0 =>
            {
                Some(r.rect.right())
            }
            _ => None,
        })
        .expect("the row is highlighted")
}

/// The Dashboard search box filters the recent list by case-insensitive substring.
#[test]
fn dashboard_search_filters_the_recent_list() {
    let cfg = temp_dir("dash-search-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n/tmp/beta-repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.get_by_label("/tmp/Alpha-Repo");
    h.get_by_label("/tmp/beta-repo");
    // GE's cue banner: painted while the box is empty and unfocused.
    let banner = |h: &Harness<'_, GitExtApp>| {
        h.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(t) if t.galley.text() == "Search repositories...")
        })
    };
    assert!(banner(&h));
    h.get_by_label("Search repositories").click();
    h.run();
    assert!(!banner(&h));
    h.get_by_label("Search repositories").type_text("ALPHA");
    h.run();
    h.run();
    h.get_by_label("/tmp/Alpha-Repo");
    assert!(h.query_by_label("/tmp/beta-repo").is_none());
    let _ = std::fs::remove_dir_all(cfg);
}

/// The drop-down of the "Directory:" combo is as wide as the field, whatever its items, and
/// highlights the selected and the hovered item across the whole row.
#[test]
fn open_dialog_combo_popup_spans_the_field() {
    let cfg = temp_dir("combo-cfg");
    let long = format!(
        "/tmp/{}/Alpha-Repo",
        "a-very-long-directory-name/".repeat(4)
    );
    std::fs::write(cfg.join("recent.txt"), format!("/tmp/b\n{long}\n")).unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    let field = h
        .get_by_role_and_label(Role::TextInput, "Directory:")
        .rect();
    h.get_by_label("Recent folders").click();
    h.run();
    h.run();

    let p = gitext_ui::theme::palette();
    let frame = h
        .output()
        .shapes
        .iter()
        .find_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(r) if r.fill == p.window_bg && r.stroke.color == p.text => {
                Some(r.rect)
            }
            _ => None,
        })
        .expect("the popup frame is painted");
    assert!(
        (frame.width() - field.width()).abs() <= 2.0,
        "popup {frame:?} vs field {field:?}"
    );
    assert!((frame.left() - field.left()).abs() <= 2.0);

    // The dialog starts in the home folder, which is therefore the selected item.
    let home = format!("{}/", std::env::var("HOME").unwrap().trim_end_matches('/'));
    let selected = h.get_by_role_and_label(Role::ListBoxOption, &home).rect();
    let other = h
        .get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .rect();
    for item in [selected, other] {
        assert!(
            (item.width() - (field.width() - 2.0)).abs() <= 1.0,
            "item {item:?} vs field {field:?}"
        );
    }
    let fills = |h: &Harness<'_, GitExtApp>| -> Vec<egui::Rect> {
        h.output()
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(r) if r.fill == p.accent => Some(r.rect),
                _ => None,
            })
            .collect()
    };
    assert_eq!(fills(&h), [selected]);
    h.get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .hover();
    h.run();
    h.run();
    assert_eq!(fills(&h), [selected, other]);
    h.get_by_role_and_label(Role::ListBoxOption, "/tmp/b")
        .click();
    h.run();
    h.run();
    assert!(h.query_by_role(Role::ListBoxOption).is_none());
    let text = h
        .get_by_role_and_label(Role::TextInput, "Directory:")
        .accesskit_node()
        .value();
    assert_eq!(text.as_deref(), Some("/tmp/b"));
    let _ = std::fs::remove_dir_all(cfg);
}

/// The Dashboard search box has GE's native search chrome (a light rim and an underline that
/// turns blue and 2 px high with the focus), not a border; the empty-list label lines up with the
/// icons of the list.
#[test]
fn dashboard_search_is_underlined_not_bordered() {
    let cfg = temp_dir("dash-underline-cfg");
    std::fs::write(cfg.join("recent.txt"), "/tmp/Alpha-Repo\n").unwrap();
    let mut h = harness(GitExtApp::with_options(options(Some(&cfg), None)));
    h.run();
    let search = h.get_by_label("Search repositories").rect();
    let entry = h.get_by_label("/tmp/Alpha-Repo").rect();
    assert_eq!(search.size(), egui::vec2(439.0, 23.0));

    // Stroke colours of the rectangles around the box, and its filled underline.
    let chrome = |h: &Harness<'_, GitExtApp>| {
        let mut strokes = Vec::new();
        let mut underlines = Vec::new();
        for clipped in &h.output().shapes {
            let egui::Shape::Rect(r) = &clipped.shape else {
                continue;
            };
            if !search.expand(1.0).contains_rect(r.rect) {
                continue;
            }
            if r.stroke.width > 0.0 {
                strokes.push(r.stroke.color);
            }
            if r.rect.height() <= 2.0 && (r.rect.width() - search.width()).abs() < 0.5 {
                assert!((r.rect.bottom() - search.bottom()).abs() < 0.5);
                underlines.push((r.fill, r.rect.height()));
            }
        }
        (strokes, underlines)
    };
    let rims = [
        egui::Color32::from_rgb(0xEC, 0xEC, 0xEC),
        egui::Color32::WHITE,
    ];
    let (strokes, underlines) = chrome(&h);
    assert_eq!(strokes, rims);
    let grey = egui::Color32::from_rgb(0x83, 0x83, 0x83);
    assert_eq!(underlines, [(grey, 1.0)]);

    h.get_by_label("Search repositories").click();
    h.run();
    let (strokes, underlines) = chrome(&h);
    assert_eq!(strokes, rims);
    let blue = egui::Color32::from_rgb(0x00, 0x67, 0xC0);
    assert_eq!(underlines, [(blue, 2.0)]);

    h.get_by_label("Search repositories").type_text("zzz");
    h.run();
    h.run();
    let label = h.get_by_label("No matching repositories").rect();
    // The icon of a list row is 8 px inside it.
    assert!((label.left() - (entry.left() + 8.0)).abs() < 0.5);
    let _ = std::fs::remove_dir_all(cfg);
}

/// Step frames until `done` holds for the accessibility tree, or panic after a timeout.
fn wait_for(
    h: &mut Harness<'_, GitExtApp>,
    what: &str,
    done: impl Fn(&Harness<'_, GitExtApp>) -> bool,
) {
    let start = Instant::now();
    loop {
        h.step();
        if done(h) {
            h.step();
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_label(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for(h, label, |h| has(h, role, label));
}

fn click(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click();
    h.step();
    h.step();
}

/// Whether there is at least one such node. (`query_by…` panics on two, and some labels, such as
/// "Loading…", can show twice.)
fn has(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.query_all_by_role_and_label(role, label).next().is_some()
}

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

/// A file that is changed, renamed and appended to, and an unrelated commit on top.
///
/// The dates are [`NOTES_DATES`]; `docs/journal.txt` was `notes.txt` until "Rename notes".
fn open_history_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = temp_dir(name);
    git(&dir, NOTES_DATES[0].0, &["init", "-q", "-b", "main"]);
    let commit = |date: usize, msg: &str| {
        git(&dir, NOTES_DATES[date].0, &["add", "-A"]);
        git(&dir, NOTES_DATES[date].0, &["commit", "-q", "-m", msg]);
    };
    let write = |file: &str, content: &str| std::fs::write(dir.join(file), content).unwrap();
    write("notes.txt", "alpha\nbravo\ncharlie\necho\nfoxtrot\n");
    commit(0, "Add notes");
    write("notes.txt", "alpha\nBRAVO\ncharlie\necho\nfoxtrot\n");
    commit(1, "Change bravo");
    std::fs::create_dir(dir.join("docs")).unwrap();
    git(
        &dir,
        NOTES_DATES[2].0,
        &["mv", "notes.txt", "docs/journal.txt"],
    );
    commit(2, "Rename notes");
    write(
        "docs/journal.txt",
        "alpha\nBRAVO\ncharlie\necho\nfoxtrot\ndelta\n",
    );
    commit(3, "Append delta");
    write("other.txt", "other\n");
    commit(3, "Add other");

    let app = GitExtApp::with_options(options(None, Some(&dir)));
    // Wide, so that a file window can be moved aside; short steps, so that two clicks make a
    // double click.
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(Vec2::new(1900.0, 900.0))
        .with_step_dt(0.05)
        .build_eframe(|_cc| app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    (h, dir)
}

/// Git's date argument and the same moment as a unix time.
const NOTES_DATES: [(&str, i64); 4] = [
    ("2020-01-01 12:00:00 +0000", 1_577_880_000),
    ("2020-02-01 12:00:00 +0000", 1_580_558_400),
    ("2020-03-01 12:00:00 +0000", 1_583_064_000),
    ("2020-04-01 12:00:00 +0000", 1_585_742_400),
];

const JOURNAL: &str = "docs/journal.txt";

/// The margin text of a block of commit `date`, with the old name if it had one.
fn blame_label(date: usize, old_name: bool) -> String {
    let date = gitext_app::fmt::full_date(NOTES_DATES[date].1);
    let name = if old_name { " - notes.txt" } else { "" };
    format!("{} - Ada Lovelace{name}", &date[..16])
}

/// The node inside the (only) file window.
fn in_window<'a>(
    h: &'a Harness<'_, GitExtApp>,
    role: Role,
    label: &'a str,
) -> Option<egui_kittest::Node<'a>> {
    h.query_by_role(Role::Window)?
        .query_all_by_role_and_label(role, label)
        .next()
}

fn wait_in_window(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for(h, label, |h| in_window(h, role, label).is_some());
}

fn click_in_window(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_in_window(h, role, label);
    in_window(h, role, label).unwrap().click();
    h.step();
    h.step();
}

/// Right click the node and pick `item` from the menu.
fn pick_from_menu(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str, item: &str) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click_secondary();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

fn commit_hex(dir: &Path, subject: &str) -> String {
    let grep = format!("--grep={subject}");
    git(dir, NOTES_DATES[0].0, &["log", "-1", "--format=%H", &grep])
}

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
fn file_history_window_follows_the_rename_and_shows_each_revision() {
    let (mut h, dir) = open_history_fixture("history");
    row(&h, "Append delta").click();
    h.step();
    click(&mut h, Role::Tab, "Diff");
    pick_from_menu(&mut h, Role::ListItem, JOURNAL, "File history");

    let work_tree = h.state().repo().unwrap().work_tree();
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

// ---------------------------------------------------------------------------------------------
// The commit dialog
// ---------------------------------------------------------------------------------------------

const UNSTAGED: &str = "Unstaged changes";
const STAGED: &str = "Staged changes";
const COMMIT_DATE: &str = "2020-05-01 12:00:00 +0000";

/// git in `dir` for the commit dialog tests.
fn run(dir: &Path, args: &[&str]) -> String {
    git(dir, COMMIT_DATE, args)
}

/// git's stdout as it is.
fn run_raw(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git must be installed");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// `git diff --cached` without the `index` lines (object ids).
fn cached(dir: &Path) -> String {
    run_raw(dir, &["diff", "--cached"])
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("index "))
        .collect()
}

fn staged_names(dir: &Path) -> Vec<String> {
    run(dir, &["diff", "--cached", "--name-status"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// One commit with `a.txt`, `gone.txt` and `noeol.txt`. The app's git reads the user's
/// configuration, so what matters is set in the repository.
fn make_commit_repo(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    run(&dir, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Grace Hopper"),
        ("user.email", "grace@example.com"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
        ("commit.gpgsign", "false"),
        ("commit.template", ""),
        ("commit.cleanup", "default"),
    ] {
        run(&dir, &["config", key, value]);
    }
    std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(dir.join("gone.txt"), "bye\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nb").unwrap();
    run(&dir, &["add", "-A"]);
    run(&dir, &["commit", "-q", "-m", "Base"]);
    dir
}

/// The app on `dir`, large enough for the dialog; short steps, so two clicks are a double click.
fn open_app(dir: &Path) -> Harness<'static, GitExtApp> {
    open_with(options(None, Some(dir)))
}

fn open_configured(conf: &Path, dir: &Path) -> Harness<'static, GitExtApp> {
    open_with(options(Some(conf), Some(dir)))
}

fn open_with(options: AppOptions) -> Harness<'static, GitExtApp> {
    let app = GitExtApp::with_options(options);
    let mut h = Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(Vec2::new(1400.0, 900.0))
        .with_step_dt(0.05)
        .build_eframe(|_cc| app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    h
}

/// The labels of the files in one list of the dialog.
fn files(h: &Harness<'_, GitExtApp>, list: &str) -> Vec<String> {
    let Some(list) = h.query_by_role_and_label(Role::List, list) else {
        return Vec::new();
    };
    list.query_all_by_role(Role::ListItem)
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect()
}

fn wait_files(h: &mut Harness<'_, GitExtApp>, unstaged: &[&str], staged: &[&str]) {
    let what = format!("unstaged {unstaged:?} and staged {staged:?}");
    wait_for(h, &what, |h| {
        files(h, UNSTAGED) == unstaged && files(h, STAGED) == staged
    });
}

/// The toolbar's Commit button once the status is read: `Commit (N)`.
fn commit_button<'a>(h: &'a Harness<'_, GitExtApp>) -> egui_kittest::Node<'a> {
    h.get_by(|node| {
        node.role() == Role::Button
            && node
                .label()
                .is_some_and(|label| label.starts_with("Commit ("))
    })
}

fn click_commit_button(h: &mut Harness<'_, GitExtApp>) {
    wait_until(h, "the status", |app| {
        app.repo().is_some_and(|r| r.status().is_some())
    });
    commit_button(h).click();
}

/// Open the dialog with the toolbar button and wait for its lists.
fn open_commit_dialog(h: &mut Harness<'_, GitExtApp>) {
    click_commit_button(h);
    h.step();
    h.step();
    wait_for_label(h, Role::List, UNSTAGED);
    wait_for(h, "the status", |h| {
        !has(h, Role::Label, "Loading…")
            && (!files(h, UNSTAGED).is_empty() || !files(h, STAGED).is_empty())
    });
}

fn file<'a>(h: &'a Harness<'_, GitExtApp>, list: &'a str, name: &'a str) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::List, list)
        .get_by_role_and_label(Role::ListItem, name)
}

fn click_file(h: &mut Harness<'_, GitExtApp>, list: &str, name: &str) {
    file(h, list, name).click();
    h.step();
    h.step();
}

fn double_click_file(h: &mut Harness<'_, GitExtApp>, list: &str, name: &str) {
    // Far enough from an earlier click not to be its third.
    for _ in 0..12 {
        h.step();
    }
    file(h, list, name).click();
    h.step();
    file(h, list, name).click();
    h.step();
}

fn diff_line<'a>(h: &'a Harness<'_, GitExtApp>, line: &'a str) -> Option<egui_kittest::Node<'a>> {
    h.query_by_role_and_label(Role::Group, "Selected diff")?
        .query_all_by_role_and_label(Role::ListItem, line)
        .next()
}

/// Wait for the line in the diff and for the frame in which the diff is current, then click it.
fn click_line(h: &mut Harness<'_, GitExtApp>, line: &str, modifiers: Modifiers) {
    wait_for(h, line, |h| diff_line(h, line).is_some());
    h.run();
    diff_line(h, line).unwrap().click_modifiers(modifiers);
    h.step();
    h.step();
}

fn right_click_line(h: &mut Harness<'_, GitExtApp>, line: &str, item: &str) {
    wait_for(h, line, |h| diff_line(h, line).is_some());
    h.run();
    diff_line(h, line).unwrap().click_secondary();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

fn dialog_button<'a>(h: &'a Harness<'_, GitExtApp>, label: &'a str) -> egui_kittest::Node<'a> {
    h.get_by_role(Role::Window)
        .get_by_role_and_label(Role::Button, label)
}

fn message_box<'a>(h: &'a Harness<'_, GitExtApp>) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
}

fn message(h: &Harness<'_, GitExtApp>) -> String {
    message_box(h).accesskit_node().value().unwrap_or_default()
}

fn type_message(h: &mut Harness<'_, GitExtApp>, text: &str) {
    message_box(h).click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    message_box(h).type_text(text);
    h.run();
}

fn dialog_closed(h: &Harness<'_, GitExtApp>) -> bool {
    h.state().window_titles().is_empty()
}

#[test]
fn commit_dialog_opens_from_toolbar_menu_and_hotkey_and_lists_the_files() {
    let dir = make_commit_repo("commit-open");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nc").unwrap();
    run(&dir, &["add", "noeol.txt"]);
    let mut h = open_app(&dir);

    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &["noeol.txt"]);
    let work_tree = h.state().repo().unwrap().work_tree();
    let title = format!("Commit to main ({})", work_tree.display());
    assert_eq!(h.state().window_titles(), std::slice::from_ref(&title));
    h.get_by_label("Grace Hopper <grace@example.com>");
    h.get_by_label("Staged 1/4");
    // The first unstaged file is selected and its patch shown.
    wait_for(&mut h, "its patch", |h| diff_line(h, "+TWO").is_some());

    // Opening again does not make a second dialog.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    h.run();
    assert_eq!(h.state().window_titles().len(), 1);
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &["noeol.txt"]);
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Commit...");
    // The title names the branch once git was read.
    wait_for(&mut h, "the dialog", |h| {
        h.state().window_titles() == std::slice::from_ref(&title)
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn double_click_enter_and_the_buttons_stage_and_unstage_whole_files() {
    let dir = make_commit_repo("commit-files");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);

    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["gone.txt", "new.txt"], &["a.txt"]);
    assert_eq!(staged_names(&dir), ["M\ta.txt"]);
    double_click_file(&mut h, STAGED, "a.txt");
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);
    assert_eq!(staged_names(&dir), [""; 0]);

    // A deleted file, staged whole.
    double_click_file(&mut h, UNSTAGED, "gone.txt");
    wait_files(&mut h, &["a.txt", "new.txt"], &["gone.txt"]);
    assert_eq!(staged_names(&dir), ["D\tgone.txt"]);

    // Ctrl-click selects both, Enter stages them; with nothing left, on to the message.
    click_file(&mut h, UNSTAGED, "a.txt");
    file(&h, UNSTAGED, "new.txt").click_modifiers(Modifiers::COMMAND);
    h.step();
    h.step();
    h.key_press(Key::Enter);
    wait_files(&mut h, &[], &["a.txt", "gone.txt", "new.txt"]);
    assert_eq!(
        staged_names(&dir),
        ["M\ta.txt", "D\tgone.txt", "A\tnew.txt"]
    );
    h.run();
    assert!(message_box(&h).accesskit_node().is_focused());

    dialog_button(&h, "Unstage all").click();
    wait_files(&mut h, &["a.txt", "gone.txt", "new.txt"], &[]);
    assert_eq!(staged_names(&dir), [""; 0]);
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["a.txt", "gone.txt", "new.txt"]);

    // Shift-arrow extends, U unstages.
    click_file(&mut h, STAGED, "a.txt");
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    h.step();
    h.key_press(Key::U);
    wait_files(&mut h, &["a.txt", "gone.txt"], &["new.txt"]);
    assert_eq!(staged_names(&dir), ["A\tnew.txt"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn single_lines_are_staged_and_unstaged_from_the_diff() {
    let dir = make_commit_repo("commit-lines");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    const HEADER: &str = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n";

    right_click_line(&mut h, "+four", "Stage selected line(s)");
    wait_files(&mut h, &["a.txt"], &["a.txt"]);
    let four = "@@ -1,3 +1,4 @@\n one\n two\n three\n+four\n";
    assert_eq!(cached(&dir), format!("{HEADER}{four}"));

    // The diff was read again; S stages the line clicked in it.
    wait_for(&mut h, "the new patch", |h| diff_line(h, " four").is_some());
    click_line(&mut h, "+TWO", Modifiers::NONE);
    h.key_press(Key::S);
    let both = "@@ -1,3 +1,5 @@\n one\n two\n+TWO\n three\n+four\n";
    wait_for(&mut h, "the second line in the index", |_| {
        cached(&dir) == format!("{HEADER}{both}")
    });

    // Unstage one line.
    click_file(&mut h, STAGED, "a.txt");
    click_line(&mut h, "+four", Modifiers::NONE);
    h.key_press(Key::U);
    let two = "@@ -1,3 +1,4 @@\n one\n two\n+TWO\n three\n";
    wait_for(&mut h, "the line out of the index", |_| {
        cached(&dir) == format!("{HEADER}{two}")
    });
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\nTWO\nthree\nfour\n"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lines_of_a_new_file_and_without_a_final_newline_are_staged() {
    let dir = make_commit_repo("commit-new-noeol");
    std::fs::write(dir.join("new.txt"), "1\n2\n3\n4\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nb\nc").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["new.txt", "noeol.txt"], &[]);

    click_line(&mut h, "+2", Modifiers::NONE);
    click_line(&mut h, "+3", Modifiers::SHIFT);
    h.key_press(Key::S);
    wait_files(&mut h, &["new.txt", "noeol.txt"], &["new.txt"]);
    assert_eq!(
        cached(&dir),
        "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n\
         +++ b/new.txt\n@@ -0,0 +1,2 @@\n+2\n+3\n"
    );
    run(&dir, &["reset", "-q"]);

    // The appended line brings the line break of the one before with it.
    click_file(&mut h, UNSTAGED, "noeol.txt");
    click_line(&mut h, "+c", Modifiers::NONE);
    h.key_press(Key::S);
    wait_for(&mut h, "the line in the index", |_| {
        !cached(&dir).is_empty()
    });
    assert_eq!(
        cached(&dir),
        "diff --git a/noeol.txt b/noeol.txt\n--- a/noeol.txt\n+++ b/noeol.txt\n\
         @@ -1,2 +1,3 @@\n a\n-b\n\\ No newline at end of file\n+b\n+c\n\
         \\ No newline at end of file\n"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reset_selected_lines_asks_and_then_changes_the_file() {
    let dir = make_commit_repo("commit-reset-lines");
    let text = "one\nTWO\nthree\nfour\n";
    std::fs::write(dir.join("a.txt"), text).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    let read = || std::fs::read_to_string(dir.join("a.txt")).unwrap();
    const QUESTION: &str = "Are you sure you want to reset the changes to the selected lines?";

    click_line(&mut h, "+four", Modifiers::NONE);
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(!has(&h, Role::Label, QUESTION));
    assert_eq!(read(), text);

    right_click_line(&mut h, "+four", "Reset selected line(s)");
    wait_for_label(&mut h, Role::Label, QUESTION);
    assert_eq!(read(), text);
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the line to go", |_| read() == "one\nTWO\nthree\n");
    wait_for(&mut h, "the new patch", |h| {
        diff_line(h, "+TWO").is_some() && diff_line(h, "+four").is_none()
    });
    assert_eq!(cached(&dir), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reset_file_changes_asks_and_keeps_new_files_unless_told_to_delete_them() {
    let dir = make_commit_repo("commit-reset-files");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    const DELETE: &str = "Also delete new files and/or directories";
    let ask = |h: &mut Harness<'_, GitExtApp>| {
        click_file(h, UNSTAGED, "a.txt");
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.step();
        file(h, UNSTAGED, "new.txt").click_secondary();
        h.step();
        h.step();
        click(h, Role::MenuItem, "Reset file changes...");
        wait_for_label(h, Role::CheckBox, DELETE);
    };

    ask(&mut h);
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "changed\n"
    );

    ask(&mut h);
    click(&mut h, Role::Button, "Reset");
    wait_files(&mut h, &["new.txt"], &[]);
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert!(dir.join("new.txt").exists());

    click_file(&mut h, UNSTAGED, "new.txt");
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::CheckBox, DELETE);
    click(&mut h, Role::CheckBox, DELETE);
    click(&mut h, Role::Button, "Reset");
    wait_for(&mut h, "the file to go", |_| !dir.join("new.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commit_and_amend_through_the_dialog() {
    let dir = make_commit_repo("commit-amend");
    let base = run(&dir, &["rev-parse", "HEAD"]);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["new.txt"], &["a.txt"]);

    type_message(&mut h, "Change two");
    dialog_button(&h, "Commit").click();
    // The dialog closes and the grid shows the commit, which is selected.
    wait_for(&mut h, "the new commit", |h| {
        dialog_closed(h) && has(h, Role::ListItem, "Change two")
    });
    wait_until(&mut h, "the history", loaded);
    h.run();
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Change two");
    assert_eq!(run(&dir, &["rev-parse", "HEAD^"]), base);
    assert_eq!(
        run(&dir, &["diff", "--name-status", "HEAD^", "HEAD"]),
        "M\ta.txt"
    );
    assert_eq!(run(&dir, &["status", "--porcelain"]), "?? new.txt");
    let repo = h.state().repo().unwrap();
    assert_eq!(repo.selected_revision().unwrap().subject, "Change two");

    // Amend: the empty box gets the last message, and is empty again when unticked.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["new.txt"], &[]);
    assert_eq!(message(&h), "");
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "Change two");
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "");
    click(&mut h, Role::CheckBox, "Amend commit");
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["new.txt"]);
    type_message(&mut h, "Change two, and a file");
    dialog_button(&h, "Commit").click();
    wait_for_label(&mut h, Role::Label, "Amend commit");
    click(&mut h, Role::Button, "No");
    assert_eq!(run(&dir, &["log", "-1", "--format=%s"]), "Change two");
    dialog_button(&h, "Commit").click();
    h.step();
    h.step();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", |h| {
        dialog_closed(h) && has(h, Role::ListItem, "Change two, and a file")
    });
    assert_eq!(
        run(&dir, &["log", "--format=%s"]),
        "Change two, and a file\nBase"
    );
    assert_eq!(run(&dir, &["rev-parse", "HEAD^"]), base);
    assert_eq!(
        run(&dir, &["diff", "--name-status", "HEAD^", "HEAD"]),
        "M\ta.txt\nA\tnew.txt"
    );
    assert!(!has(&h, Role::ListItem, "Change two"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failing_hook_shows_its_output_and_commits_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let dir = make_commit_repo("commit-hook");
    let base = run(&dir, &["rev-parse", "HEAD"]);
    let hook = dir.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho 'no tabs allowed' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);

    type_message(&mut h, "Refused");
    dialog_button(&h, "Commit").click();
    wait_for_label(&mut h, Role::Label, "no tabs allowed");
    h.get_by_label("Commit failed");
    click(&mut h, Role::Button, "OK");
    h.run();
    assert_eq!(run(&dir, &["rev-parse", "HEAD"]), base);
    assert_eq!(staged_names(&dir), ["M\ta.txt"]);
    // The dialog stays, with the message.
    assert_eq!(h.state().window_titles().len(), 1);
    assert_eq!(message(&h), "Refused");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ctrl_enter_commits_and_asks_about_what_is_missing() {
    let dir = make_commit_repo("commit-ctrl-enter");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    let commit = |h: &mut Harness<'_, GitExtApp>| {
        h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        h.step();
        h.step();
    };

    // Nothing staged: GE asks. Then there is no message yet.
    commit(&mut h);
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(staged_names(&dir), [""; 0]);
    commit(&mut h);
    click(&mut h, Role::Button, "Stage and commit all unstaged files");
    wait_for_label(&mut h, Role::Label, "Please enter commit message");
    click(&mut h, Role::Button, "OK");
    wait_files(&mut h, &[], &["a.txt", "new.txt"]);
    assert_eq!(run(&dir, &["log", "--format=%s"]), "Base");

    type_message(&mut h, "Subject");
    h.key_press(Key::Enter);
    h.run();
    message_box(&h).type_text("Body");
    h.run();
    assert_eq!(message(&h), "Subject\nBody");
    commit(&mut h);
    wait_for(&mut h, "the commit", dialog_closed);
    // GE keeps the second line empty.
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Subject\n\nBody");
    assert_eq!(run(&dir, &["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_typed_message_is_kept_for_the_next_time() {
    let dir = make_commit_repo("commit-draft");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    type_message(&mut h, "Half done");
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));
    let file = dir.join(".git/COMMITMESSAGE");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "Half done");
    open_commit_dialog(&mut h);
    wait_for(&mut h, "the draft", |h| message(h) == "Half done");
    let _ = std::fs::remove_dir_all(dir);
}

/// What the dialog says instead of applying lines of a patch that is out of date.
const STALE: &str = "The file changed; the diff was refreshed. Select the lines again.";
const RESET_LINES: &str = "Are you sure you want to reset the changes to the selected lines?";

#[test]
fn a_changed_symlink_is_a_whole_file_in_the_dialog() {
    use std::os::unix::fs::symlink;

    let dir = make_commit_repo("commit-symlink");
    symlink("target-a", dir.join("l")).unwrap();
    run(&dir, &["add", "l"]);
    run(&dir, &["commit", "-q", "-m", "Link"]);
    std::fs::remove_file(dir.join("l")).unwrap();
    symlink("target-b", dir.join("l")).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["l"], &[]);

    click_line(&mut h, "+target-b", Modifiers::NONE);
    h.key_press(Key::R);
    h.run();
    assert!(!has(&h, Role::Label, RESET_LINES));
    h.key_press(Key::S);
    h.run();
    diff_line(&h, "+target-b").unwrap().click_secondary();
    h.run();
    assert!(!has(&h, Role::MenuItem, "Reset selected line(s)"));
    assert!(!has(&h, Role::MenuItem, "Stage selected line(s)"));
    assert_eq!(staged_names(&dir), [""; 0]);
    assert_eq!(
        std::fs::read_link(dir.join("l")).unwrap(),
        Path::new("target-b")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lines_of_a_file_that_changed_since_its_diff_was_read_are_not_applied() {
    let dir = make_commit_repo("commit-stale");
    // Two equal blocks: a patch of one of them also fits the other.
    let block = |line: &str| format!("a\nb\nc\n{line}\nd\ne\nf\n");
    let twins = |one: &str, two: &str| format!("{}-\n{}", block(one), block(two));
    let write = |text: &str| std::fs::write(dir.join("t.txt"), text).unwrap();
    let read = || std::fs::read_to_string(dir.join("t.txt")).unwrap();
    write(&twins("v", "v"));
    run(&dir, &["add", "t.txt"]);
    run(&dir, &["commit", "-q", "-m", "Twins"]);
    write(&twins("NEW", "NEW"));
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["t.txt"], &[]);
    let select = |h: &mut Harness<'_, GitExtApp>, new: &str| {
        click_line(h, "-v", Modifiers::NONE);
        click_line(h, new, Modifiers::SHIFT);
    };
    let dismiss = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, STALE);
        click(h, Role::Button, "OK");
        h.run();
    };

    // Reset: the file changes while the question is open.
    select(&mut h, "+NEW");
    h.key_press(Key::R);
    wait_for_label(&mut h, Role::Label, RESET_LINES);
    let external = twins("EXTERNAL", "NEW");
    write(&external);
    click(&mut h, Role::Button, "Yes");
    dismiss(&mut h);
    assert_eq!(read(), external);

    // The new patch is shown; stage from one that is out of date again.
    select(&mut h, "+EXTERNAL");
    write(&twins("AGAIN", "NEW"));
    h.key_press(Key::S);
    dismiss(&mut h);
    assert_eq!(cached(&dir), "");

    // Unstage: the index changes.
    dialog_button(&h, "Stage all").click();
    wait_files(&mut h, &[], &["t.txt"]);
    click_file(&mut h, STAGED, "t.txt");
    select(&mut h, "+AGAIN");
    write(&twins("LAST", "NEW"));
    run(&dir, &["add", "t.txt"]);
    let index = cached(&dir);
    h.key_press(Key::U);
    dismiss(&mut h);
    assert_eq!(cached(&dir), index);
    wait_for(&mut h, "the new patch", |h| diff_line(h, "+LAST").is_some());
    let _ = std::fs::remove_dir_all(dir);
}

/// `a.txt` (added on both sides) and `b.txt` (changed on both) in a merge conflict.
fn make_conflict_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    let write = |text: &str| {
        std::fs::write(dir.join("a.txt"), format!("{text}\n")).unwrap();
        std::fs::write(dir.join("b.txt"), format!("{text}\n")).unwrap();
        run(&dir, &["add", "a.txt", "b.txt"]);
        run(&dir, &["commit", "-q", "-m", text]);
    };
    run(&dir, &["rm", "-q", "a.txt"]);
    std::fs::write(dir.join("b.txt"), "base\n").unwrap();
    run(&dir, &["add", "b.txt"]);
    run(&dir, &["commit", "-q", "-m", "Base of the conflict"]);
    run(&dir, &["checkout", "-q", "-b", "other"]);
    write("theirs");
    run(&dir, &["checkout", "-q", "main"]);
    write("ours");
    let merge = Command::new("git")
        .args(["merge", "-q", "other"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_COMMITTER_NAME", "Grace Hopper")
        .env("GIT_COMMITTER_EMAIL", "grace@example.com")
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1), "the merge must conflict");
    dir
}

#[test]
fn conflicted_files_show_the_banner_and_are_not_resolved_without_asking() {
    const BANNER: &str = "There are unresolved merge conflicts";
    const QUESTION: &str = "1 file(s) still contain conflict markers. Stage anyway (marks them \
                            resolved)?\n\na.txt";
    let dir = make_conflict_repo("commit-conflict");
    let unmerged = || run(&dir, &["ls-files", "-u"]);
    let before = unmerged();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "b.txt"], &["a.txt"]);

    // The banner opens the conflicts dialog over the commit dialog.
    click(&mut h, Role::Button, BANNER);
    wait_for_label(&mut h, Role::Label, "Unresolved merge conflicts");
    // The commit dialog under it lists the file too; this is the conflicts dialog's line.
    wait_for(&mut h, "the sides", |h| {
        h.query_by_label("ours (main): a.txt").is_some()
    });
    // Escape closes the conflicts dialog and leaves the commit dialog.
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::Label, "Unresolved merge conflicts"));
    h.get_by_role_and_label(Role::List, UNSTAGED);

    // Resetting from the staged list says what else is lost.
    click_file(&mut h, STAGED, "a.txt");
    h.key_press(Key::R);
    wait_for_label(
        &mut h,
        Role::Label,
        "Are you sure you want to reset your changes?\n\nThis will delete any uncommitted \
         work.\n\nIn a merge conflict: a.txt\nResetting discards the conflict and any work on \
         resolving it.",
    );
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(unmerged(), before);

    // Stage all, Ctrl+S and a double click all ask; `b.txt` is resolved and needs no question.
    std::fs::write(dir.join("b.txt"), "both\n").unwrap();
    let refuse = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, QUESTION);
        click(h, Role::Button, "Cancel");
        h.run();
        assert_eq!(unmerged(), before);
    };
    dialog_button(&h, "Stage all").click();
    refuse(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::S);
    refuse(&mut h);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    refuse(&mut h);

    double_click_file(&mut h, UNSTAGED, "b.txt");
    wait_files(&mut h, &["a.txt"], &["a.txt", "b.txt"]);
    assert!(!has(&h, Role::Label, QUESTION));

    assert!(!unmerged().contains("b.txt"));
    assert!(has(&h, Role::Button, BANNER));

    dialog_button(&h, "Stage all").click();
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "Stage anyway");
    wait_files(&mut h, &[], &["a.txt", "b.txt"]);
    assert_eq!(unmerged(), "");
    assert!(!has(&h, Role::Button, BANNER));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn unstaging_a_conflicted_file_asks_before_the_conflict_is_dropped() {
    const QUESTION: &str = "1 file(s) are in a merge conflict; unstaging drops the conflict state \
                            (git will no longer see the conflict). Unstage anyway?\n\na.txt";
    let dir = make_conflict_repo("commit-unstage-conflict");
    std::fs::write(dir.join("c.txt"), "new\n").unwrap();
    run(&dir, &["add", "c.txt"]);
    let unmerged = || run(&dir, &["ls-files", "-u"]);
    let before = unmerged();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "b.txt"], &["a.txt", "c.txt"]);
    let refuse = |h: &mut Harness<'_, GitExtApp>| {
        wait_for_label(h, Role::Label, QUESTION);
        click(h, Role::Button, "Cancel");
        h.run();
        assert_eq!(unmerged(), before);
        assert_eq!(files(h, STAGED), ["a.txt", "c.txt"]);
    };

    dialog_button(&h, "Unstage all").click();
    refuse(&mut h);
    click_file(&mut h, STAGED, "a.txt");
    h.key_press(Key::U);
    refuse(&mut h);
    double_click_file(&mut h, STAGED, "a.txt");
    refuse(&mut h);
    click_file(&mut h, STAGED, "a.txt");
    dialog_button(&h, "Unstage").click();
    refuse(&mut h);

    // A file without a conflict is unstaged as before.
    double_click_file(&mut h, STAGED, "c.txt");
    wait_files(&mut h, &["a.txt", "b.txt", "c.txt"], &["a.txt"]);
    assert!(!has(&h, Role::Label, QUESTION));

    dialog_button(&h, "Unstage all").click();
    wait_for_label(&mut h, Role::Label, QUESTION);
    click(&mut h, Role::Button, "Unstage anyway");
    wait_files(&mut h, &["a.txt", "b.txt", "c.txt"], &[]);
    let left = unmerged();
    assert!(!left.contains("a.txt") && left.contains("b.txt"), "{left}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_answer_given_while_git_runs_does_not_commit_later() {
    use std::os::unix::fs::PermissionsExt;

    const STAGE_AND_COMMIT: &str = "Stage and commit all unstaged files";
    let dir = make_commit_repo("commit-busy-prompt");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    // `git status` asks this hook, which keeps the read running while `hold` exists.
    let hold = dir.join(".git/hold");
    let hook = dir.join(".git/fsmonitor");
    let script = format!(
        "#!/bin/sh\nn=0\nwhile [ -e '{}' ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); \
         done\nexit 1\n",
        hold.display()
    );
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(&dir, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    type_message(&mut h, "Not yet");

    let disabled = |h: &Harness<'_, GitExtApp>| {
        h.get_by_role_and_label(Role::Button, STAGE_AND_COMMIT)
            .accesskit_node()
            .is_disabled()
    };
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    wait_for_label(&mut h, Role::Button, STAGE_AND_COMMIT);
    assert!(!disabled(&h));
    std::fs::write(&hold, "").unwrap();
    // F5 in the dialog's window.
    h.state_mut().reload_windows();
    h.step();
    assert!(disabled(&h), "the answer would be dropped");
    click(&mut h, Role::Button, STAGE_AND_COMMIT);
    std::fs::remove_file(&hold).unwrap();
    wait_for(&mut h, "the read to end", |h| !disabled(h));
    click(&mut h, Role::Button, "Cancel");
    h.run();

    // Staging a file later only stages it.
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &[], &["a.txt"]);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(50));
        h.step();
    }
    assert!(!dialog_closed(&h));
    assert_eq!(run(&dir, &["log", "--format=%s"]), "Base");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn hash_lines_are_only_dropped_from_a_message_that_began_as_the_template() {
    let dir = make_commit_repo("commit-hash-lines");
    std::fs::write(dir.join(".git/template"), "# Explain why\n").unwrap();
    run(&dir, &["config", "commit.template", ".git/template"]);
    std::fs::write(dir.join(".git/COMMITMESSAGE"), "Fix\n\n#123 fix").unwrap();
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let body = || run(&dir, &["log", "-1", "--format=%B"]);
    let mut h = open_app(&dir);

    // A draft of the last time.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);
    assert_eq!(message(&h), "Fix\n\n#123 fix");
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    assert_eq!(body(), "Fix\n\n#123 fix");
    wait_until(&mut h, "the history", loaded);
    h.run();

    // The message of the commit to amend, which takes the place of the template.
    open_commit_dialog_without_files(&mut h);
    wait_for(&mut h, "the template", |h| message(h) == "# Explain why\n");
    message_box(&h).click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.key_press(Key::Backspace);
    h.run();
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "Fix\n\n#123 fix");
    dialog_button(&h, "Commit").click();
    h.step();
    h.step();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", dialog_closed);
    assert_eq!(body(), "Fix\n\n#123 fix");
    wait_until(&mut h, "the history", loaded);
    h.run();

    // What is written over the template has its comments removed.
    std::fs::write(dir.join("a.txt"), "again\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &[], &["a.txt"]);
    wait_for(&mut h, "the template", |h| message(h) == "# Explain why\n");
    type_message(&mut h, "Subject");
    h.key_press(Key::Enter);
    h.run();
    message_box(&h).type_text("# a comment");
    h.run();
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    assert_eq!(body(), "Subject");
    let _ = std::fs::remove_dir_all(dir);
}

/// [`open_commit_dialog`] for a clean work tree.
fn open_commit_dialog_without_files(h: &mut Harness<'_, GitExtApp>) {
    click_commit_button(h);
    h.step();
    h.step();
    wait_for_label(h, Role::List, UNSTAGED);
}

#[test]
fn removed_lines_and_lines_of_a_deleted_file_are_staged_and_unstaged_by_menu() {
    let dir = make_commit_repo("commit-removed-lines");
    std::fs::write(dir.join("gone.txt"), "bye\nnow\n").unwrap();
    run(&dir, &["commit", "-q", "-a", "-m", "Two lines"]);
    std::fs::write(dir.join("a.txt"), "one\nthree\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt"], &[]);
    assert!(!has(
        &h,
        Role::Button,
        "There are unresolved merge conflicts"
    ));

    click_line(&mut h, "-two", Modifiers::NONE);
    h.key_press(Key::S);
    wait_files(&mut h, &["gone.txt"], &["a.txt"]);
    assert_eq!(run_raw(&dir, &["show", ":a.txt"]), "one\nthree\n");

    // Some lines of a deleted file: it stays, with the others.
    click_line(&mut h, "-bye", Modifiers::NONE);
    h.key_press(Key::S);
    wait_files(&mut h, &["gone.txt"], &["a.txt", "gone.txt"]);
    assert_eq!(run_raw(&dir, &["show", ":gone.txt"]), "now\n");

    click_file(&mut h, STAGED, "a.txt");
    right_click_line(&mut h, "-two", "Unstage selected line(s)");
    wait_files(&mut h, &["a.txt", "gone.txt"], &["gone.txt"]);
    assert_eq!(staged_names(&dir), ["M\tgone.txt"]);
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// Branch actions
// ---------------------------------------------------------------------------------------------

const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

/// The fixture with a bare `origin`: `main` (checked out), `feature` (merged), `unmerged` and
/// `other` (one commit each; `other` changes the first line of `lines.txt`) and `origin/topic`
/// without a local branch.
fn open_branch_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = make_fixture(name);
    let origin = temp_dir(&format!("{name}-origin"));
    run(&origin, &["init", "-q", "--bare"]);
    for (key, value) in [
        ("user.name", "Grace Hopper"),
        ("user.email", "grace@example.com"),
        ("core.autocrlf", "false"),
        ("core.hooksPath", ".git/hooks"),
        ("commit.gpgsign", "false"),
    ] {
        run(&dir, &["config", key, value]);
    }
    // The fixture's remote ref was made by hand; let a push make the real one.
    run(&dir, &["update-ref", "-d", "refs/remotes/origin/main"]);
    run(&dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
    let commit = |file: &str, text: &str, subject: &str| {
        std::fs::write(dir.join(file), text).unwrap();
        run(&dir, &["add", file]);
        run(&dir, &["commit", "-q", "-m", subject]);
    };
    commit("lines.txt", LINES, "Add lines");
    run(&dir, &["checkout", "-q", "-b", "other"]);
    commit("lines.txt", &LINES.replacen('1', "one", 1), "Other work");
    run(&dir, &["checkout", "-q", "-b", "unmerged", "v1.0"]);
    commit("unmerged.txt", "u\n", "Unmerged work");
    run(&dir, &["checkout", "-q", "-b", "topic", "v1.0"]);
    commit("topic.txt", "t\n", "Topic work");
    run(&dir, &["checkout", "-q", "main"]);
    run(
        &dir,
        &["push", "-q", "-u", "origin", "main", "feature", "topic"],
    );
    run(&dir, &["branch", "-q", "-D", "topic"]);
    // Most tests are about what a command does, not about its window: close that on success.
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    let h = open_configured(&conf, &dir);
    (h, dir)
}

const CLOSE_ON_SUCCESS: &str = "close_process_dialog=yes\n";

fn head_branch(dir: &Path) -> String {
    run(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
}

fn branches(dir: &Path) -> Vec<String> {
    run(
        dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// Wait until the branch command is done and the history it asked for is loaded.
fn wait_idle(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    // `done` last: it runs git, which must not look while the app's git is still writing.
    wait_until(h, what, |app| {
        !app.is_branch_busy() && loaded(app) && done()
    });
    h.run();
}

fn tree_item(full: &str) -> (Role, &str) {
    (Role::TreeItem, full)
}

fn right_click(h: &mut Harness<'_, GitExtApp>, (role, label): (Role, &str)) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click_secondary();
    h.step();
    h.step();
}

fn double_click(h: &mut Harness<'_, GitExtApp>, (role, label): (Role, &str)) {
    wait_for_label(h, role, label);
    // Far enough from an earlier click not to be its third.
    for _ in 0..12 {
        h.step();
    }
    h.get_by_role_and_label(role, label).click();
    h.step();
    h.get_by_role_and_label(role, label).click();
    h.step();
    h.step();
}

/// Hover the submenu row `menu` and click `item` in it.
fn pick_from_submenu(h: &mut Harness<'_, GitExtApp>, menu: &str, item: &str) {
    wait_for_label(h, Role::MenuItem, menu);
    h.get_by_role_and_label(Role::MenuItem, menu).hover();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

/// Replace the text of the box labelled `label`.
fn replace_text(h: &mut Harness<'_, GitExtApp>, label: &str, text: &str) {
    wait_for_label(h, Role::TextInput, label);
    // Let a dialog that just opened, or a key still held, settle.
    h.run();
    h.get_by_role_and_label(Role::TextInput, label).click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.run();
}

fn value_of(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::TextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

fn button_disabled(h: &Harness<'_, GitExtApp>, label: &str) -> bool {
    h.get_by_role_and_label(Role::Button, label)
        .accesskit_node()
        .is_disabled()
}

fn selected_subject(h: &Harness<'_, GitExtApp>) -> String {
    h.state()
        .repo()
        .unwrap()
        .selected_revision()
        .map(|r| r.subject.clone())
        .unwrap_or_default()
}

fn clean_up(name: &str, dir: PathBuf) {
    let _ = std::fs::remove_dir_all(temp_path(&format!("{name}-origin")));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_branch_is_created_at_a_commit_from_the_grid_menu_and_checked_out() {
    let (mut h, dir) = open_branch_fixture("br-create");
    right_click(&mut h, (Role::ListItem, "Add license"));
    assert_eq!(selected_subject(&h), "Add license");
    click(&mut h, Role::MenuItem, "Create new branch here...");
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    // GE proposes the name of the commit's branch or tag.
    assert_eq!(value_of(&h, "Branch name"), "v1.0");
    replace_text(&mut h, "Branch name", "from-license");
    click(&mut h, Role::Button, "Create branch");
    wait_idle(&mut h, "the new branch", || {
        head_branch(&dir) == "from-license"
    });
    assert!(!has(&h, Role::TextInput, "Branch name"), "dialog closed");
    assert_eq!(
        run(&dir, &["rev-parse", "from-license"]),
        run(&dir, &["rev-parse", "v1.0^{commit}"])
    );
    ref_label(&h, "from-license");
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/from-license");
    h.get_by_role_and_label(Role::Button, "from-license");
    assert_eq!(selected_subject(&h), "Add license");
    clean_up("br-create", dir);
}

#[test]
fn local_branches_are_checked_out_by_double_click_and_from_the_toolbar_and_grid() {
    let (mut h, dir) = open_branch_fixture("br-switch");
    // A clean work tree needs no dialog.
    double_click(&mut h, tree_item("refs/heads/feature"));
    wait_idle(&mut h, "feature", || head_branch(&dir) == "feature");
    assert!(!has(&h, Role::RadioButton, "Local branch"));
    assert_eq!(selected_subject(&h), "Feature work two");

    click(&mut h, Role::Button, "feature");
    click(&mut h, Role::MenuItem, "main");
    wait_idle(&mut h, "main", || head_branch(&dir) == "main");

    // The "Checkout branch" submenu of the commit.
    right_click(&mut h, (Role::ListItem, "Other work"));
    pick_from_submenu(&mut h, "Checkout branch...", "other");
    wait_idle(&mut h, "other", || head_branch(&dir) == "other");

    // Ctrl+. opens the dialog; Enter is its default button, although the grid had the keyboard.
    row(&h, "Other work").click();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Period);
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    h.get_by_role_and_label(Role::Button, "Checkout").click();
    h.run();
    h.get_by_label("An existing branch must be selected.");
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::ListBoxOption, "main");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "main again", || head_branch(&dir) == "main");
    clean_up("br-switch", dir);
}

#[test]
fn checking_out_a_remote_branch_creates_a_tracking_branch() {
    let (mut h, dir) = open_branch_fixture("br-remote");
    double_click(&mut h, tree_item("refs/remotes/origin/topic"));
    wait_for_label(&mut h, Role::Label, "'topic'");
    h.get_by_role_and_label(Role::RadioButton, "Create local branch with same name:");
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "topic", || head_branch(&dir) == "topic");
    assert_eq!(
        run(&dir, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
        "origin/topic"
    );
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/topic");

    // Resetting a branch with commits of its own asks first.
    std::fs::write(dir.join("local.txt"), "x\n").unwrap();
    run(&dir, &["add", "local.txt"]);
    run(&dir, &["commit", "-q", "-m", "Local only"]);
    let local = run(&dir, &["rev-parse", "topic"]);
    run(&dir, &["checkout", "-q", "main"]);
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    right_click(&mut h, tree_item("refs/remotes/origin/topic"));
    click(&mut h, Role::MenuItem, "Checkout remote branch...");
    wait_for_label(&mut h, Role::Label, "'topic'");
    h.get_by_role_and_label(Role::RadioButton, "Reset local branch with the name:");
    click(&mut h, Role::Button, "Checkout");
    wait_for_label(&mut h, Role::Label, "Reset branch");
    click(&mut h, Role::Button, "No");
    assert_eq!(run(&dir, &["rev-parse", "topic"]), local);
    assert_eq!(head_branch(&dir), "main");
    click(&mut h, Role::Button, "Checkout");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the reset", || head_branch(&dir) == "topic");
    assert_eq!(
        run(&dir, &["rev-parse", "topic"]),
        run(&dir, &["rev-parse", "origin/topic"])
    );
    clean_up("br-remote", dir);
}

#[test]
fn a_dirty_tree_is_kept_on_refusal_and_can_be_stashed_and_popped() {
    let (mut h, dir) = open_branch_fixture("br-dirty");
    let changed = LINES.replace("12", "twelve");
    std::fs::write(dir.join("lines.txt"), &changed).unwrap();
    double_click(&mut h, tree_item("refs/heads/other"));
    wait_for_label(&mut h, Role::RadioButton, "Don't change");
    click(&mut h, Role::Button, "Checkout");
    wait_until(&mut h, "git's refusal", |app| app.message_text().is_some());
    let message = h.state().message_text().unwrap().to_owned();
    assert!(message.contains("would be overwritten"), "{message}");
    assert_eq!(head_branch(&dir), "main");
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        changed
    );
    assert_eq!(run(&dir, &["stash", "list"]), "");
    // The dialog comes back when the message is closed.
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::RadioButton, "Stash");
    click(&mut h, Role::Button, "Checkout");
    wait_for_label(
        &mut h,
        Role::Label,
        "Apply stashed items to working directory again?",
    );
    assert_eq!(head_branch(&dir), "other");
    assert_ne!(run(&dir, &["stash", "list"]), "");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the stash", || {
        run(&dir, &["stash", "list"]).is_empty()
    });
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        changed.replacen('1', "one", 1)
    );
    assert!(h.state().message_text().is_none());
    clean_up("br-dirty", dir);
}

#[test]
fn deleting_asks_only_about_unmerged_branches() {
    let (mut h, dir) = open_branch_fixture("br-delete");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Delete branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "feature");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "feature to go", || {
        !branches(&dir).contains(&"feature".to_owned())
    });
    assert!(!has(&h, Role::Label, "Delete Confirmation"));
    assert!(!has(&h, Role::TreeItem, "refs/heads/feature"));

    right_click(&mut h, tree_item("refs/heads/unmerged"));
    click(&mut h, Role::MenuItem, "Delete branch...");
    click(&mut h, Role::Button, "Delete");
    wait_for_label(&mut h, Role::Label, "Delete Confirmation");
    click(&mut h, Role::Button, "No");
    assert!(branches(&dir).contains(&"unmerged".to_owned()));
    click(&mut h, Role::Button, "Delete");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "unmerged to go", || {
        !branches(&dir).contains(&"unmerged".to_owned())
    });
    assert!(!has(&h, Role::TextInput, "Select branches"));

    // The current branch is refused; this dialog lists no remote ones.
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Delete branch...");
    replace_text(&mut h, "Select branches", "main");
    click(&mut h, Role::Button, "Delete");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("currently on"));
    click(&mut h, Role::Button, "OK");
    // The drop-down of the box ticks branches in and out.
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::CheckBox, "other");
    assert_eq!(value_of(&h, "Select branches"), "main other");
    click(&mut h, Role::CheckBox, "main");
    assert_eq!(value_of(&h, "Select branches"), "other");
    click(&mut h, Role::Button, "Close");
    // A remote branch has a dialog of its own.
    right_click(&mut h, tree_item("refs/remotes/origin/topic"));
    click(&mut h, Role::MenuItem, "Delete remote branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "origin/topic");
    click(&mut h, Role::Button, "Close");
    clean_up("br-delete", dir);
}

#[test]
fn renaming_from_the_tree_keeps_the_upstream() {
    let (mut h, dir) = open_branch_fixture("br-rename");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "feature");
    replace_text(&mut h, "New name", "main");
    wait_for_label(&mut h, Role::Label, "A branch named 'main' already exists");
    assert!(button_disabled(&h, "Rename"));
    replace_text(&mut h, "New name", "renamed");
    click(&mut h, Role::Button, "Rename");
    wait_idle(&mut h, "the rename", || {
        branches(&dir).contains(&"renamed".to_owned())
    });
    assert!(!branches(&dir).contains(&"feature".to_owned()));
    assert_eq!(
        run(&dir, &["config", "branch.renamed.merge"]),
        "refs/heads/feature"
    );
    h.get_by_role_and_label(Role::TreeItem, "refs/heads/renamed");

    // F2 on the selected tree item opens the same dialog, Delete the delete dialog.
    click(&mut h, Role::TreeItem, "refs/heads/renamed");
    h.key_press(Key::F2);
    wait_for_label(&mut h, Role::TextInput, "New name");
    click(&mut h, Role::Button, "Close");
    click(&mut h, Role::TreeItem, "refs/heads/renamed");
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "renamed");
    clean_up("br-rename", dir);
}

#[test]
fn an_invalid_name_is_explained_and_normalised_when_the_box_is_left() {
    let (mut h, dir) = open_branch_fixture("br-name");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "bad name");
    wait_for_label(&mut h, Role::Label, "“bad name” is not valid branch name.");
    assert!(button_disabled(&h, "Create branch"));
    // Leaving the box repairs the name.
    click(&mut h, Role::CheckBox, "Checkout after create");
    assert_eq!(value_of(&h, "Branch name"), "bad_name");
    wait_for(&mut h, "the check", |h| {
        !button_disabled(h, "Create branch")
    });
    assert!(!has(
        &h,
        Role::Label,
        "“bad name” is not valid branch name."
    ));
    replace_text(&mut h, "Branch name", "feature");
    wait_for_label(
        &mut h,
        Role::Label,
        "A branch named 'feature' already exists",
    );
    assert!(button_disabled(&h, "Create branch"));
    // Enter normalises and creates; "Checkout after create" was switched off above.
    replace_text(&mut h, "Branch name", "two words");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "the branch", || {
        branches(&dir).contains(&"two_words".to_owned())
    });
    assert_eq!(head_branch(&dir), "main");
    clean_up("br-name", dir);
}

#[test]
fn a_commit_is_checked_out_detached_from_the_grid_menu() {
    let (mut h, dir) = open_branch_fixture("br-detach");
    let id = run(&dir, &["rev-parse", "v1.0^{commit}"]);
    right_click(&mut h, (Role::ListItem, "Add license"));
    click(&mut h, Role::MenuItem, "Checkout this commit...");
    wait_for_label(&mut h, Role::TextInput, "Checkout this revision");
    assert_eq!(value_of(&h, "Checkout this revision"), id[..10]);
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "the detached head", || head_branch(&dir) == "HEAD");
    assert_eq!(run(&dir, &["rev-parse", "HEAD"]), id);
    h.get_by_role_and_label(Role::Button, "(no branch)");
    assert_eq!(selected_subject(&h), "Add license");
    clean_up("br-detach", dir);
}

#[test]
fn a_right_clicked_ref_label_narrows_the_menu_to_that_branch() {
    let (mut h, dir) = open_branch_fixture("br-label");
    // `feature` is nestled with `origin/feature`; only the clicked one is offered.
    right_click(&mut h, (Role::Label, "feature"));
    assert!(!has(&h, Role::MenuItem, "Checkout this commit..."));
    h.get_by_role_and_label(Role::MenuItem, "Other actions");
    pick_from_submenu(&mut h, "Rename branch...", "feature");
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "feature");
    assert!(!has(&h, Role::MenuItem, "origin/feature"));
    click(&mut h, Role::Button, "Close");

    // F2 and Delete in the grid act on the only branch of the selected commit.
    row(&h, "Unmerged work").click();
    h.run();
    h.key_press(Key::F2);
    wait_for_label(&mut h, Role::TextInput, "New name");
    assert_eq!(value_of(&h, "New name"), "unmerged");
    click(&mut h, Role::Button, "Close");
    row(&h, "Unmerged work").click();
    h.run();
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), "unmerged");
    clean_up("br-label", dir);
}

#[test]
fn an_orphan_branch_does_not_drop_uncommitted_changes() {
    let (mut h, dir) = open_branch_fixture("br-orphan");
    std::fs::write(dir.join("lines.txt"), "changed\n").unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "empty");
    click(&mut h, Role::CheckBox, "Create orphan");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("lines.txt"));
    assert_eq!(head_branch(&dir), "main");
    assert_eq!(
        std::fs::read_to_string(dir.join("lines.txt")).unwrap(),
        "changed\n"
    );
    run(&dir, &["checkout", "-q", "--", "lines.txt"]);
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the orphan", |app| !app.is_branch_busy());
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::TextInput, "Branch name")
    });
    assert_eq!(run(&dir, &["symbolic-ref", "--short", "HEAD"]), "empty");
    assert!(!dir.join("lines.txt").exists());
    clean_up("br-orphan", dir);
}

/// Open the delete dialog from the menu bar with `names` typed into it.
fn delete_dialog(h: &mut Harness<'_, GitExtApp>, names: &str) {
    click(h, Role::Button, "Commands");
    click(h, Role::MenuItem, "Delete branch...");
    replace_text(h, "Select branches", names);
}

#[test]
fn a_partly_refused_delete_can_be_tried_again() {
    let (mut h, dir) = open_branch_fixture("br-partial");
    let worktree = temp_path("br-partial-worktree");
    let _ = std::fs::remove_dir_all(&worktree);
    let worktree_path = worktree.to_str().unwrap();
    run(&dir, &["branch", "extra"]);
    run(&dir, &["worktree", "add", "-q", worktree_path, "feature"]);
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);

    delete_dialog(&mut h, "extra feature");
    click(&mut h, Role::Button, "Delete");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    assert!(h.state().message_text().unwrap().contains("feature"));
    assert!(!branches(&dir).contains(&"extra".to_owned()));
    click(&mut h, Role::Button, "OK");
    // What is gone is gone from the box too.
    assert_eq!(value_of(&h, "Select branches"), "feature");

    run(&dir, &["worktree", "remove", worktree_path]);
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "feature to go", || {
        !branches(&dir).contains(&"feature".to_owned())
    });
    assert!(h.state().message_text().is_none());
    assert!(!has(&h, Role::TextInput, "Select branches"));
    clean_up("br-partial", dir);
}

#[test]
fn only_spaces_separate_the_names_of_branches_to_delete() {
    let (mut h, dir) = open_branch_fixture("br-nbsp");
    let odd = "a\u{a0}b";
    for name in ["a", "b", odd] {
        run(&dir, &["branch", name]);
    }
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    right_click(&mut h, tree_item(&format!("refs/heads/{odd}")));
    click(&mut h, Role::MenuItem, "Delete branch...");
    wait_for_label(&mut h, Role::TextInput, "Select branches");
    assert_eq!(value_of(&h, "Select branches"), odd);
    // Ticking another branch in and out keeps the name whole.
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::CheckBox, "a");
    assert_eq!(value_of(&h, "Select branches"), format!("{odd} a"));
    click(&mut h, Role::CheckBox, "a");
    assert_eq!(value_of(&h, "Select branches"), odd);
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "the branch to go", || {
        !branches(&dir).contains(&odd.to_owned())
    });
    let left = branches(&dir);
    for name in ["a", "b"] {
        assert!(left.contains(&name.to_owned()), "{left:?}");
    }
    clean_up("br-nbsp", dir);
}

#[test]
fn dialogs_read_the_branches_when_they_open() {
    let (mut h, dir) = open_branch_fixture("br-fresh");
    // Made behind the window's back.
    run(&dir, &["branch", "outside"]);
    delete_dialog(&mut h, "outside");
    click(&mut h, Role::Button, "Delete");
    wait_idle(&mut h, "outside to go", || {
        !branches(&dir).contains(&"outside".to_owned())
    });
    assert!(h.state().message_text().is_none());

    // F5 and the hotkey in one frame: the window has no refs when the dialog is asked for.
    let press = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    h.input_mut().events.extend([
        press(Key::F5, Modifiers::NONE),
        press(Key::Period, Modifiers::COMMAND),
    ]);
    h.step();
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    click(&mut h, Role::Button, "Branch list");
    click(&mut h, Role::ListBoxOption, "feature");
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "feature", || head_branch(&dir) == "feature");
    clean_up("br-fresh", dir);
}

#[test]
fn names_that_collide_as_directories_are_explained() {
    let (mut h, dir) = open_branch_fixture("br-collide");
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    replace_text(&mut h, "New name", "main/x");
    wait_for_label(
        &mut h,
        Role::Label,
        "A branch named 'main' exists; cannot create 'main/x'",
    );
    assert!(button_disabled(&h, "Rename"));
    // The branch being renamed is not in its own way. Give the live check time to say so.
    replace_text(&mut h, "New name", "feature/x");
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(25));
        h.step();
    }
    assert!(!button_disabled(&h, "Rename"));
    click(&mut h, Role::Button, "Rename");
    wait_idle(&mut h, "the rename", || {
        branches(&dir).contains(&"feature/x".to_owned())
    });
    clean_up("br-collide", dir);
}

#[test]
fn a_dialog_does_not_grow_while_its_command_runs() {
    use std::os::unix::fs::PermissionsExt;
    let (mut h, dir) = open_branch_fixture("br-slow");
    // Long enough for many frames, then a failure, which keeps the dialog.
    let hook = dir.join(".git/hooks/post-checkout");
    std::fs::write(&hook, "#!/bin/sh\nsleep 0.5\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "slow");
    let caption =
        |h: &Harness<'_, GitExtApp>| h.get_by_role_and_label(Role::Button, "Close").rect().top();
    let before = caption(&h);
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the failure", |app| app.message_text().is_some());
    click(&mut h, Role::Button, "OK");
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert_eq!(caption(&h), before);
    clean_up("br-slow", dir);
}

// ---------------------------------------------------------------------------------------------
// Fetch, pull and push against local bare repositories and a loopback HTTP server
// ---------------------------------------------------------------------------------------------

/// Another clone of the fixture's origin, whose pushes are the "remote changes".
struct Other(PathBuf);

impl Other {
    fn new(name: &str) -> Other {
        let origin = temp_path(&format!("{name}-origin"));
        let dir = temp_path(&format!("{name}-other"));
        let _ = std::fs::remove_dir_all(&dir);
        run(
            &std::env::temp_dir(),
            &[
                "clone",
                "-q",
                "-b",
                "main",
                origin.to_str().unwrap(),
                dir.to_str().unwrap(),
            ],
        );
        Other(dir)
    }

    /// Commit `file` on main and push it.
    fn push(&self, file: &str, text: &str, subject: &str) {
        run(&self.0, &["pull", "-q", "--ff-only"]);
        commit_file(&self.0, file, text, subject);
        run(&self.0, &["push", "-q", "origin", "main"]);
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn commit_file(dir: &Path, file: &str, text: &str, subject: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    run(dir, &["add", file]);
    run(dir, &["commit", "-q", "-m", subject]);
}

/// The id of `rev` in `dir`, or an empty string.
fn rev(dir: &Path, rev: &str) -> String {
    run(dir, &["for-each-ref", "--format=%(objectname)", rev])
}

/// Wait until the remote command is done and the history it asked for is loaded.
fn wait_remote(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    wait_until(h, what, |app| {
        !app.is_remote_busy() && loaded(app) && done()
    });
    h.run();
}

/// Pick `item` in the drop-down of the Pull button.
fn pull_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Pull options");
    click(h, Role::MenuItem, item);
}

fn press(h: &mut Harness<'_, GitExtApp>, modifiers: Modifiers, key: Key) {
    h.run();
    h.key_press_modifiers(modifiers, key);
    h.step();
    h.step();
}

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
    assert!(!rev(&dir, "refs/remotes/origin/topic").is_empty());
    click(&mut h, Role::Button, "Fetch and prune all (F8)");
    wait_for_label(&mut h, Role::Label, "Prune remote branches from [ All ]");
    click(&mut h, Role::Button, "Yes");
    wait_remote(&mut h, "the prune", || {
        rev(&dir, "refs/remotes/origin/topic").is_empty()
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
fn aborting_a_fetch_stops_git() {
    use std::os::unix::fs::PermissionsExt;

    let (mut h, dir) = open_branch_fixture("rm-abort");
    let pids = dir.join(".git/slow-pids");
    let slow = dir.join(".git/slow-upload-pack");
    std::fs::write(
        &slow,
        format!(
            "#!/bin/sh\nsleep 60 &\necho \"$$ $!\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nwait\n",
            pids.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(
        &dir,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );

    pull_menu(&mut h, "Fetch");
    wait_until(&mut h, "upload-pack to start", |_| pids.exists());
    assert!(button_disabled(&h, "OK"));
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    wait_for_label(&mut h, Role::Label, "Aborted");
    assert!(h.state().process_log().unwrap().ends_with("\nAborted\n"));
    let running = |pid: &str| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with('Z'))
        })
    };
    let pids = std::fs::read_to_string(&pids).unwrap();
    for pid in pids.split_whitespace() {
        wait_until(&mut h, "the process to die", |_| !running(pid));
    }
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    clean_up("rm-abort", dir);
}

/// Serves the files of `root` over HTTP behind basic authentication (`alice:s3cret`), as
/// `tests/askpass.rs` does. Returns the port.
fn serve_with_password(root: PathBuf) -> u16 {
    use std::io::{BufRead, BufReader, Write};

    const AUTHORIZATION: &str = "Basic YWxpY2U6czNjcmV0";
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(stream.try_clone().ok()?).lines();
                let request = lines.next()?.ok()?;
                let path = request.split(' ').nth(1)?.split('?').next()?.to_owned();
                let mut authorised = false;
                for line in lines {
                    let line = line.ok()?;
                    if line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        authorised |= name.eq_ignore_ascii_case("authorization")
                            && value.trim() == AUTHORIZATION;
                    }
                }
                let file = std::fs::read(root.join(path.trim_start_matches('/')));
                let (status, body) = match file {
                    _ if !authorised => (
                        "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"",
                        Vec::new(),
                    ),
                    Ok(body) => ("200 OK", body),
                    Err(_) => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).ok()?;
                stream.write_all(&body).ok()
            });
        }
    });
    port
}

#[test]
fn a_password_is_asked_for_over_the_process_window() {
    let (mut h, dir) = open_branch_fixture("rm-password");
    let origin = temp_path("rm-password-origin");
    let other = Other::new("rm-password");
    other.push("secret.txt", "s\n", "Behind a password");
    run(&origin, &["update-server-info"]);
    let port = serve_with_password(origin.clone());
    let url = format!("http://127.0.0.1:{port}/");
    run(&dir, &["remote", "set-url", "origin", &url]);
    run(&dir, &["config", "credential.helper", ""]);
    h.state_mut()
        .set_askpass_program(env!("CARGO_BIN_EXE_gitextrust").into());
    let user = format!("Username for 'http://127.0.0.1:{port}':");
    let password = format!("Password for 'http://alice@127.0.0.1:{port}':");

    // Cancel and Escape end the command cleanly.
    for escape in [false, true] {
        pull_menu(&mut h, "Fetch");
        wait_for_label(&mut h, Role::TextInput, &user);
        if escape {
            h.key_press(Key::Escape);
            h.step();
        } else {
            click(&mut h, Role::Button, "Cancel");
        }
        wait_for_label(&mut h, Role::Label, "Failed");
        assert!(!has(&h, Role::Label, "Authentication"));
        let log = h.state().process_log().unwrap();
        assert!(log.contains("could not read Username"), "{log}");
        click(&mut h, Role::Button, "OK");
    }

    pull_menu(&mut h, "Fetch");
    wait_for_label(&mut h, Role::TextInput, &user);
    h.step();
    h.get_by_role_and_label(Role::TextInput, &user)
        .type_text("alice");
    h.step();
    h.key_press(Key::Enter);
    h.step();
    wait_for_label(&mut h, Role::PasswordInput, &password);
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, &password)
        .type_text("s3cret");
    h.step();
    let shown = h
        .get_by_role_and_label(Role::PasswordInput, &password)
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(shown.chars().count(), 6, "{shown}");
    assert!(!shown.contains("s3cret"), "the field is masked");
    // The process window underneath has an OK button too, a disabled one.
    h.query_all_by_role_and_label(Role::Button, "OK")
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.step();
    h.step();
    wait_remote(&mut h, "the fetch", || {
        rev(&dir, "refs/remotes/origin/main") == rev(&origin, "refs/heads/main")
    });
    assert!(h.state().process_log().is_none());
    wait_for_label(&mut h, Role::ListItem, "Behind a password");
    clean_up("rm-password", dir);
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

/// egui keeps the old order of windows that appear in the same frame.
#[test]
fn a_quick_pushs_window_lies_over_the_dialog_that_appears_with_it() {
    let (mut h, dir) = open_branch_fixture("rm-stacking");
    pull_menu(&mut h, "Fetch");
    wait_remote(&mut h, "the fetch", || true);
    run(&dir, &["remote", "set-url", "origin", "/nowhere.git"]);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_for_label(&mut h, Role::Label, "Failed");
    wait_remote(&mut h, "the push", || true);
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    // The push dialog is left, to try again.
    wait_for_label(&mut h, Role::TextInput, "Branch to push");
    clean_up("rm-stacking", dir);
}

/// The branch fixture, opened with these remote preferences.
fn open_remote_fixture(name: &str, prefs: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let (h, dir) = open_branch_fixture(name);
    drop(h);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    // A later line wins.
    let prefs = format!("{CLOSE_ON_SUCCESS}{prefs}");
    std::fs::write(conf.join("remote.txt"), prefs).unwrap();
    (open_configured(&conf, &dir), dir)
}

fn hook(dir: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Wait for a message box, return its text and close it.
fn close_message(h: &mut Harness<'_, GitExtApp>) -> String {
    wait_until(h, "a message box", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    click(h, Role::Button, "OK");
    text
}

/// Someone else changes the first line of `lines.txt`, and so does the work tree here.
fn clash_with_uncommitted_change(name: &str, dir: &Path) {
    Other::new(name).push("lines.txt", &LINES.replacen('1', "theirs", 1), "Theirs");
    std::fs::write(dir.join("lines.txt"), LINES.replacen('1', "dirty", 1)).unwrap();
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

/// Start a pull that waits in the hook `name`, and abort it there.
fn abort_pull_in_hook(h: &mut Harness<'_, GitExtApp>, dir: &Path, name: &str, item: &str) {
    let marker = dir.join(".git/in-hook");
    hook(
        &dir.join(".git/hooks"),
        name,
        "touch .git/in-hook\nsleep 60",
    );
    pull_menu(h, item);
    wait_until(h, "the hook", |_| marker.exists());
    click(h, Role::Button, "Abort");
}

/// The message about what the pull left, then the window of the pull is closed. The hook is
/// removed, so that the way out can be taken.
fn pull_left(h: &mut Harness<'_, GitExtApp>, dir: &Path, hook: &str) -> String {
    let text = close_message(h);
    click(h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    std::fs::remove_file(dir.join(".git/hooks").join(hook)).unwrap();
    text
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
fn a_question_stays_on_top_after_a_message_box() {
    let prefs = "autostash=yes\nclose_process_dialog=no\n";
    let (mut h, dir) = open_remote_fixture("fx-layers", prefs);
    // A first question makes the question window older than the process window.
    run(&dir, &["checkout", "-q", "-b", "fresh"]);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Button, "Yes");
    for _ in 0..2 {
        h.key_press(Key::Escape);
        for _ in 0..4 {
            h.step();
        }
    }
    assert!(!has(&h, Role::TextInput, "Branch to push"));
    run(&dir, &["checkout", "-q", "main"]);
    clash_with_uncommitted_change("fx-layers", &dir);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);

    pull_menu(&mut h, "Pull - merge");
    close_message(&mut h);
    wait_for_label(&mut h, Role::Button, "Yes");
    for _ in 0..6 {
        h.step();
    }
    assert!(h.state().process_log().is_some(), "kept open");
    let top = h.ctx.memory(|m| m.top_modal_layer()).map(|l| l.id);
    assert_eq!(top, Some(egui::Id::unique("choice_dialog")));
    clean_up("fx-layers", dir);
}

/// The lines of a log, with those that were cut out.
fn lines_reported(log: &str) -> usize {
    let omitted = log.lines().find_map(|line| {
        line.strip_prefix("… ")?
            .strip_suffix(" lines omitted …")?
            .parse::<usize>()
            .ok()
    });
    log.lines().count() + omitted.unwrap_or(0)
}

#[test]
fn a_flood_of_output_is_taken_over_in_portions_and_capped() {
    const LINES_SENT: usize = 200_000;
    let (mut h, dir) = open_remote_fixture("fx-flood", "close_process_dialog=no\n");
    let origin = temp_path("fx-flood-origin");
    let flood = format!("yes {} | head -n {LINES_SENT}", "x".repeat(60));
    hook(&origin.join("hooks"), "pre-receive", &flood);
    commit_file(&dir, "f.txt", "f\n", "Flood");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_until(&mut h, "the push", |app| app.process_log().is_some());
    let mut before = lines_reported(h.state().process_log().unwrap());
    let start = Instant::now();
    // Let the output pile up before the first frames.
    let mut pause = Duration::from_secs(1);
    while h.state().is_remote_busy() {
        std::thread::sleep(pause);
        pause = Duration::from_millis(2);
        h.step();
        let now = lines_reported(h.state().process_log().unwrap());
        // A step may draw more than once.
        assert!(now - before <= 30_000, "{} lines in a frame", now - before);
        before = now;
        assert!(start.elapsed() < Duration::from_secs(60), "{before}");
    }
    let log = h.state().process_log().unwrap();
    assert!(lines_reported(log) > LINES_SENT);
    assert!(log.len() <= 4 << 20, "{}", log.len());
    assert!(log.starts_with("git push origin main:main\n"));
    assert!(log.contains(" lines omitted …\n"));
    assert!(
        log.contains("refs/heads/main:refs/heads/main"),
        "the end is there"
    );
    clean_up("fx-flood", dir);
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
fn a_password_in_a_url_is_not_shown() {
    let (mut h, dir) = open_branch_fixture("fx-redact");
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::RadioButton, "Url");
    // Nothing listens there.
    replace_text(&mut h, "Url", "http://me:s3cret@127.0.0.1:1/x.git");
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, "Failed");
    wait_for_label(
        &mut h,
        Role::Label,
        "Push to http://me:***@127.0.0.1:1/x.git",
    );
    let log = h.state().process_log().unwrap();
    assert!(
        log.starts_with("git push http://me:***@127.0.0.1:1/x.git main:main\n"),
        "{log}"
    );
    assert!(!log.contains("s3cret"), "{log}");
    clean_up("fx-redact", dir);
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
fn enter_presses_ok_of_a_message_box_that_opens_over_a_dialog() {
    let (mut h, dir) = open_branch_fixture("dflt-ok");
    // A change that checking out an older commit would overwrite.
    std::fs::write(dir.join("lines.txt"), "local\n").unwrap();
    right_click(&mut h, (Role::ListItem, "Add license"));
    click(&mut h, Role::MenuItem, "Create new branch here...");
    replace_text(&mut h, "Branch name", "from-license");
    // Enter in the name box asks git, which refuses.
    h.key_press(Key::Enter);
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    h.run();
    assert!(
        h.get_by_role_and_label(Role::Button, "OK")
            .accesskit_node()
            .is_focused()
    );
    press(&mut h, Modifiers::NONE, Key::Enter);
    h.run();
    assert!(h.state().message_text().is_none(), "Enter pressed OK");
    // The dialog under it is left, and was not submitted again by that Enter.
    assert!(has(&h, Role::TextInput, "Branch name"));
    assert!(h.state().message_text().is_none());
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();
    assert!(!has(&h, Role::TextInput, "Branch name"));
    clean_up("dflt-ok", dir);
}

#[test]
fn enter_presses_the_default_button_of_a_question_and_escape_cancels_it() {
    let (mut h, dir) = open_branch_fixture("dflt-choice");
    delete_dialog(&mut h, "unmerged");
    for key in [Key::Enter, Key::Escape] {
        click(&mut h, Role::Button, "Delete");
        wait_for_label(&mut h, Role::Button, "Yes");
        h.run();
        // GE's default for deleting an unmerged branch is No.
        assert!(
            h.get_by_role_and_label(Role::Button, "No")
                .accesskit_node()
                .is_focused()
        );
        press(&mut h, Modifiers::NONE, key);
        h.run();
        assert!(!has(&h, Role::Button, "Yes"), "{key:?} closed it");
        assert!(branches(&dir).contains(&"unmerged".to_owned()));
    }
    clean_up("dflt-choice", dir);
}

/// Hover the submenu row `menu`, click `item` in it and return what that copied.
fn copy_from_submenu(h: &mut Harness<'_, GitExtApp>, menu: &str, item: &str) -> String {
    wait_for_label(h, Role::MenuItem, menu);
    h.get_by_role_and_label(Role::MenuItem, menu).hover();
    h.step();
    h.step();
    wait_for_label(h, Role::MenuItem, item);
    h.get_by_role_and_label(Role::MenuItem, item).click();
    // The clipboard command is in the output of the frame that sees the click.
    h.step();
    h.output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("something copied")
}

/// Type into whatever has the keyboard.
fn type_keys(h: &mut Harness<'_, GitExtApp>, text: &str) {
    h.event(egui::Event::Text(text.to_owned()));
    h.run();
}

#[test]
fn branch_dialogs_open_with_the_keyboard_in_their_first_box() {
    let (mut h, dir) = open_branch_fixture("br-focus");
    press(&mut h, Modifiers::COMMAND, Key::Period);
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    h.run();
    type_keys(&mut h, "other");
    assert_eq!(value_of(&h, "Select branch"), "other");
    h.key_press(Key::Enter);
    wait_idle(&mut h, "the checkout", || head_branch(&dir) == "other");

    press(&mut h, Modifiers::COMMAND, Key::B);
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    h.run();
    // The proposed name is selected too.
    type_keys(&mut h, "fresh");
    assert_eq!(value_of(&h, "Branch name"), "fresh");
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();

    // Rename: the name is selected, so typing replaces it.
    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    h.run();
    type_keys(&mut h, "renamed");
    assert_eq!(value_of(&h, "New name"), "renamed");
    clean_up("br-focus", dir);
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
    assert!(
        h.get_by_role_and_label(Role::MenuItem, "Open with difftool")
            .accesskit_node()
            .is_disabled()
    );
    click(&mut h, Role::MenuItem, "Blame");
    wait_in_window(&mut h, Role::Label, &blame_label(1, false));

    open_menu(&mut h);
    let hash = copy_from_submenu(&mut h, "Copy to clipboard", "Commit hash");
    assert_eq!(hash, commit_hex(&dir, "Change bravo"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_grid_menu_copies_the_parts_of_a_commit_and_the_file_menus_copy_paths() {
    let (mut h, dir) = open_history_fixture("copy-menu");
    let hex = commit_hex(&dir, "Append delta");
    for (item, value) in [
        ("Commit hash", hex.as_str()),
        ("Short hash", &hex[..8]),
        ("Message", "Append delta"),
        ("Author", "Ada Lovelace <ada@example.com>"),
    ] {
        right_click(&mut h, (Role::ListItem, "Append delta"));
        assert_eq!(copy_from_submenu(&mut h, "Copy to clipboard", item), value);
        h.run();
    }
    // Branch names are offered on the commit that has them.
    right_click(&mut h, (Role::ListItem, "Add other"));
    assert_eq!(
        copy_from_submenu(&mut h, "Copy to clipboard", "main"),
        "main"
    );
    h.run();

    row(&h, "Append delta").click();
    h.step();
    let full = h.state().repo().unwrap().work_tree().join(JOURNAL);
    for tab in ["Diff", "File tree"] {
        click(&mut h, Role::Tab, tab);
        let (role, label) = if tab == "Diff" {
            (Role::ListItem, JOURNAL)
        } else {
            click(&mut h, Role::TreeItem, "docs");
            h.key_press(Key::ArrowRight);
            h.run();
            (Role::TreeItem, JOURNAL)
        };
        right_click(&mut h, (role, label));
        let copied = copy_from_submenu(&mut h, "Copy path(s)", "Copy full path");
        assert_eq!(copied, full.display().to_string(), "{tab}");
        h.run();
        right_click(&mut h, (role, label));
        let copied = copy_from_submenu(&mut h, "Copy path(s)", "Copy relative path");
        assert_eq!(copied, JOURNAL, "{tab}");
        h.run();
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_working_directory_button_lists_recent_repositories_and_opens_the_dialog() {
    let cfg = temp_dir("workdir-cfg");
    let other = make_fixture("workdir-other");
    std::fs::write(cfg.join("recent.txt"), format!("{}\n", other.display())).unwrap();
    let dir = make_fixture("workdir");
    let app = GitExtApp::with_options(options(Some(&cfg), Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    let name = |dir: &Path| dir.file_name().unwrap().to_str().unwrap().to_owned();
    let tree = |h: &Harness<'_, GitExtApp>| h.state().repo().unwrap().work_tree();

    click(&mut h, Role::Button, &name(&dir));
    click(&mut h, Role::MenuItem, "Open...");
    h.run();
    wait_for_label(&mut h, Role::Button, "Browse...");
    press(&mut h, Modifiers::NONE, Key::Escape);
    h.run();

    click(&mut h, Role::Button, &name(&dir));
    click(&mut h, Role::MenuItem, &other.display().to_string());
    wait_until(&mut h, "the other repository", |app| {
        app.repo().is_some_and(|r| r.work_tree() == other)
    });
    assert_eq!(tree(&h), other);
    for dir in [cfg, other, dir] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn the_overflow_button_lists_the_hidden_items_and_covers_no_button() {
    let dir = make_fixture("overflow");
    run(&dir, &["checkout", "-q", "-b", "a-rather-long-branch-name"]);
    let mut narrowed = false;
    for width in (760..=1500).step_by(20) {
        let app = GitExtApp::with_options(options(None, Some(&dir)));
        let mut h = Harness::builder()
            .with_max_steps(MAX_STEPS)
            .with_size(Vec2::new(width as f32, 600.0))
            .build_eframe(|_cc| app);
        wait_until(&mut h, "the history to load", loaded);
        h.run();
        let not_yet = |name: &str| format!("{name} (not implemented yet)");
        // The last button of each group of the filter toolbar.
        let ends = ["Branch type", "Show only first parent"].map(|name| {
            h.query_by_role_and_label(Role::Button, &not_yet(name))
                .map(|n| n.rect())
        });
        let overflow = h.query_by_role_and_label(Role::Button, "More toolbar items");
        let Some(overflow) = overflow else {
            assert!(ends.iter().all(Option::is_some), "{width}: items are lost");
            continue;
        };
        let rect = overflow.rect();
        for end in ends.into_iter().flatten() {
            assert!(
                !rect.intersects(end.shrink(0.5)),
                "{width}: {rect} on {end}"
            );
        }
        assert!(rect.right() <= width as f32, "{width}: off the window");
        if ends[0].is_some() && ends[1].is_none() {
            narrowed = true;
            overflow.click();
            h.run();
            let item = h.get_by_role_and_label(Role::MenuItem, "Revision filter");
            assert!(item.accesskit_node().is_disabled());
            assert!(
                h.query_by_role_and_label(Role::MenuItem, "Branch filter")
                    .is_none()
            );
        }
    }
    assert!(narrowed, "no width showed one group only");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_process_window_stays_open_after_success_unless_unticked() {
    let (h, dir) = open_branch_fixture("rm-keep");
    drop(h);
    // With nothing saved: GE's `CloseProcessDialog` is off.
    let conf = dir.join(".git/test-conf");
    std::fs::remove_file(conf.join("remote.txt")).unwrap();
    let mut h = open_configured(&conf, &dir);

    pull_menu(&mut h, "Fetch");
    wait_remote(&mut h, "the fetch", || true);
    wait_for_label(&mut h, Role::CheckBox, "Keep dialog open");
    let keep = h.get_by_role_and_label(Role::CheckBox, "Keep dialog open");
    assert_eq!(
        keep.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert!(h.state().process_log().is_some(), "kept open");
    // Unticking closes the finished window, and is remembered.
    click(&mut h, Role::CheckBox, "Keep dialog open");
    assert!(h.state().process_log().is_none());
    let saved = std::fs::read_to_string(conf.join("remote.txt")).unwrap();
    assert!(saved.contains("close_process_dialog=yes"), "{saved}");
    clean_up("rm-keep", dir);
}

#[test]
fn the_title_of_a_detached_head_is_the_one_git_extensions_shows() {
    let dir = make_fixture("title-detached");
    run(&dir, &["checkout", "-q", "--detach"]);
    let mut h = open_app(&dir);
    h.run();
    let name = dir.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        h.state().title(),
        format!("{name} (no branch) - GitExtRust")
    );
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// The working directory and commit index rows

const WORK_TREE_ROW: &str = "Working directory";
const INDEX_ROW: &str = "Commit index";

/// The label of the toolbar's Commit button.
fn commit_text(h: &Harness<'_, GitExtApp>) -> String {
    commit_button(h)
        .accesskit_node()
        .label()
        .unwrap_or_default()
}

/// Wait until the button reads `Commit (count)` and the counts of both rows are `counts`.
fn wait_counts(h: &mut Harness<'_, GitExtApp>, count: usize, counts: &[&str]) {
    let button = format!("Commit ({count})");
    wait_for(h, &format!("{button} and {counts:?}"), |h| {
        commit_text(h) == button
            && counts.iter().all(|c| has(h, Role::Label, c))
            && h.query_all_by_role(Role::Label)
                .filter(|n| {
                    // The text of a label is its value.
                    n.accesskit_node().value().is_some_and(|l| {
                        l.starts_with("Working directory: ") || l.starts_with("Commit index: ")
                    })
                })
                .count()
                == counts.len()
    });
}

/// Press a key and let the selection settle.
fn tap(h: &mut Harness<'_, GitExtApp>, key: Key) {
    h.key_press(key);
    h.step();
    h.step();
}

/// One unstaged change (`a.txt`) and two staged ones (`gone.txt`, `noeol.txt`).
fn make_dirty_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    std::fs::write(dir.join("gone.txt"), "bye\nstaged\n").unwrap();
    std::fs::write(dir.join("noeol.txt"), "a\nstaged").unwrap();
    run(&dir, &["add", "gone.txt", "noeol.txt"]);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    dir
}

#[test]
fn a_clean_repository_still_has_both_artificial_rows_and_selects_head() {
    let dir = make_commit_repo("artificial-clean");
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        0,
        &["Working directory: no changes", "Commit index: no changes"],
    );
    // Above HEAD, the working directory first.
    let top = |subject: &str| row(&h, subject).rect().top();
    assert!(top(WORK_TREE_ROW) < top(INDEX_ROW));
    assert!(top(INDEX_ROW) < top("Base"));
    assert_eq!(selected_subject(&h), "Base");
    assert_eq!(h.state().repo().unwrap().commit_count(), 1);

    // They are rows like any other for the keyboard.
    tap(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), INDEX_ROW);
    tap(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);
    tap(&mut h, Key::End);
    assert_eq!(selected_subject(&h), "Base");
    // HEAD's child is the index, which its Commit tab names.
    h.get_by_role_and_label(Role::Label, INDEX_ROW);
    tap(&mut h, Key::Home);
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);

    // The selection stays on the row across a reload.
    h.key_press(Key::F5);
    h.step();
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert_eq!(selected_subject(&h), WORK_TREE_ROW);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_empty_repository_lists_its_changes_too() {
    let dir = temp_dir("artificial-unborn");
    run(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("new.txt"), "new\n").unwrap();
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        1,
        &["Working directory: New 1", "Commit index: no changes"],
    );
    row(&h, INDEX_ROW);
    assert_eq!(h.state().repo().unwrap().commit_count(), 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_artificial_rows_count_and_show_their_changes() {
    let dir = make_dirty_repo("artificial-dirty");
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        3,
        &["Working directory: Changed 1", "Commit index: Changed 2"],
    );
    // The tooltip names the files.
    let counts = h.get_by_role_and_label(Role::Label, "Commit index: Changed 2");
    let pointer = counts.rect().center();
    counts.hover();
    let tooltip = "2 changed files\n- gone.txt\n- noeol.txt";
    wait_for_label(&mut h, Role::Label, tooltip);
    // It opens at the pointer, not at the row's left edge over the graph.
    h.step();
    let left = h.get_by_role_and_label(Role::Label, tooltip).rect().left();
    assert!(
        left >= pointer.x - 1.0 && left <= pointer.x + 40.0,
        "tooltip at {left}, pointer at {}",
        pointer.x
    );

    // Unstaged changes: the work tree against the index.
    row(&h, WORK_TREE_ROW).click();
    h.run();
    // The Commit tab says who would commit; there is no hash yet.
    h.get_by_label("Grace Hopper <grace@example.com>");
    assert!(!has(&h, Role::Label, "Commit hash:"));
    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    assert!(has(&h, Role::ListItem, "a.txt"));
    assert!(!has(&h, Role::ListItem, "gone.txt"));
    assert!(!has(&h, Role::ListItem, "noeol.txt"));

    // Staged changes: the index against HEAD.
    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+staged");
    assert!(has(&h, Role::ListItem, "gone.txt"));
    assert!(has(&h, Role::ListItem, "noeol.txt"));
    assert!(!has(&h, Role::ListItem, "a.txt"));

    // An edit to a file that was changed already shows after F5.
    row(&h, WORK_TREE_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    std::fs::write(dir.join("a.txt"), "one\nTOO\nthree\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_for_label(&mut h, Role::ListItem, "+TOO");

    // The file tree lists the index's files; the working directory's are read from disk.
    std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_counts(
        &mut h,
        4,
        &[
            "Working directory: Changed 1",
            "Working directory: New 1",
            "Commit index: Changed 2",
        ],
    );
    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::TreeItem, "a.txt");
    wait_for_label(&mut h, Role::ListItem, "TOO");
    assert!(!has(&h, Role::TreeItem, "untracked.txt"));
    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "two");
    assert!(!has(&h, Role::ListItem, "TOO"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_counts_follow_the_commit_dialog_f5_and_the_window_focus() {
    let dir = make_commit_repo("artificial-refresh");
    let mut h = open_app(&dir);
    let clean = ["Working directory: no changes", "Commit index: no changes"];
    wait_counts(&mut h, 0, &clean);

    // A change from outside: F5.
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    h.key_press(Key::F5);
    h.step();
    wait_counts(
        &mut h,
        1,
        &["Working directory: Changed 1", "Commit index: no changes"],
    );

    // Or by coming back to the window.
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    h.step();
    wait_counts(
        &mut h,
        2,
        &[
            "Working directory: Changed 1",
            "Working directory: Deleted 1",
            "Commit index: no changes",
        ],
    );

    // Staging in the commit dialog updates the rows behind it, and so does committing.
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "gone.txt"], &[]);
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &["gone.txt"], &["a.txt"]);
    wait_counts(
        &mut h,
        2,
        &["Working directory: Deleted 1", "Commit index: Changed 1"],
    );
    type_message(&mut h, "Second");
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_counts(
        &mut h,
        1,
        &["Working directory: Deleted 1", "Commit index: no changes"],
    );
    wait_until(&mut h, "the reload", loaded);
    h.run();
    assert!(row(&h, INDEX_ROW).rect().top() < row(&h, "Second").rect().top());
    assert_eq!(selected_subject(&h), "Second");
    let _ = std::fs::remove_dir_all(dir);
}

fn dialog_closed_app(app: &GitExtApp) -> bool {
    app.window_titles().is_empty()
}

/// Click the grid row of `subject` and wait until it is the selected one.
fn select_row(h: &mut Harness<'_, GitExtApp>, subject: &str) {
    row(h, subject).click();
    wait_until(h, "the row to be selected", |app| {
        app.repo()
            .and_then(|r| r.selected_revision())
            .is_some_and(|r| r.subject == subject)
    });
}

#[test]
fn a_file_of_an_artificial_row_blames_the_checked_out_commit() {
    let dir = make_dirty_repo("artificial-blame");
    std::fs::write(dir.join("fresh.txt"), "fresh\n").unwrap();
    run(&dir, &["add", "fresh.txt"]);
    let mut h = open_app(&dir);
    wait_counts(
        &mut h,
        4,
        &[
            "Working directory: Changed 1",
            "Commit index: Changed 2",
            "Commit index: New 1",
        ],
    );
    let blame = |h: &mut Harness<'_, GitExtApp>, file: &str, committed: &str, pending: &str| {
        pick_from_menu(h, Role::ListItem, file, "Blame");
        assert_eq!(h.state().window_titles(), [format!("Blame ({file})")]);
        wait_in_window(h, Role::ListItem, committed);
        // What is not committed yet is not part of the blame, as in GE.
        assert!(in_window(h, Role::ListItem, pending).is_none());
        h.key_press(Key::Escape);
        wait_until(h, "the blame window to close", dialog_closed_app);
    };

    select_row(&mut h, WORK_TREE_ROW);
    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "+TWO");
    blame(&mut h, "a.txt", "two", "TWO");

    row(&h, INDEX_ROW).click();
    wait_for_label(&mut h, Role::ListItem, "+fresh");
    blame(&mut h, "gone.txt", "bye", "staged");
    // A staged new file is in no commit.
    h.get_by_role_and_label(Role::ListItem, "fresh.txt")
        .click_secondary();
    h.step();
    h.step();
    assert!(
        h.get_by_role_and_label(Role::MenuItem, "Blame")
            .accesskit_node()
            .is_disabled()
    );
    h.key_press(Key::Escape);
    wait_for(&mut h, "the menu to close", |h| {
        !has(h, Role::MenuItem, "Blame")
    });

    // The file tree of both rows too.
    select_row(&mut h, WORK_TREE_ROW);
    click(&mut h, Role::Tab, "File tree");
    wait_for_label(&mut h, Role::TreeItem, "a.txt");
    pick_from_menu(&mut h, Role::TreeItem, "a.txt", "Blame");
    assert_eq!(h.state().window_titles(), ["Blame (a.txt)"]);
    wait_in_window(&mut h, Role::ListItem, "two");
    h.key_press(Key::Escape);
    wait_until(&mut h, "the blame window to close", dialog_closed_app);
    select_row(&mut h, INDEX_ROW);
    click(&mut h, Role::TreeItem, "gone.txt");
    h.key_press(Key::B);
    h.step();
    h.step();
    assert_eq!(h.state().window_titles(), ["Blame (gone.txt)"]);
    wait_in_window(&mut h, Role::ListItem, "bye");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_menu_of_an_artificial_row_commits_and_resets() {
    let dir = make_dirty_repo("artificial-menu");
    std::fs::write(dir.join("untracked.txt"), "u\n").unwrap();
    let mut h = open_app(&dir);
    let all = [
        "Working directory: Changed 1",
        "Working directory: New 1",
        "Commit index: Changed 2",
    ];
    wait_counts(&mut h, 4, &all);

    row(&h, INDEX_ROW).click_secondary();
    h.step();
    h.step();
    assert_eq!(selected_subject(&h), INDEX_ROW);
    let disabled = |h: &Harness<'_, GitExtApp>, item: &str| {
        h.get_by_role_and_label(Role::MenuItem, item)
            .accesskit_node()
            .is_disabled()
    };
    assert!(!disabled(&h, "Stash"));
    assert!(!has(&h, Role::MenuItem, "Create new branch here..."));
    click(&mut h, Role::MenuItem, "Commit...");
    wait_files(
        &mut h,
        &["a.txt", "untracked.txt"],
        &["gone.txt", "noeol.txt"],
    );
    h.key_press(Key::Escape);
    h.run();
    assert!(dialog_closed(&h));

    // Reset of the working directory: asks, keeps the new file and the index.
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Reset changes...");
    wait_for_label(&mut h, Role::Button, "Reset");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Reset changes...");
    click(&mut h, Role::Button, "Reset");
    wait_counts(
        &mut h,
        3,
        &["Working directory: New 1", "Commit index: Changed 2"],
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert!(dir.join("untracked.txt").exists());

    // Of the index: everything back to HEAD, new files too when asked.
    pick_from_menu(&mut h, Role::ListItem, INDEX_ROW, "Reset changes...");
    click(
        &mut h,
        Role::CheckBox,
        "Also delete new files and/or directories",
    );
    click(&mut h, Role::Button, "Reset");
    wait_counts(
        &mut h,
        0,
        &["Working directory: no changes", "Commit index: no changes"],
    );
    assert!(!dir.join("untracked.txt").exists());
    assert_eq!(run(&dir, &["status", "--porcelain"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn artificial_rows_can_be_switched_off() {
    let dir = make_dirty_repo("artificial-off");
    let conf = temp_dir("artificial-off-cfg");
    std::fs::write(conf.join("grid.txt"), "show_artificial_commits=no\n").unwrap();
    let mut h = open_configured(&conf, &dir);
    // The button still counts.
    wait_for(&mut h, "the status", |h| commit_text(h) == "Commit (3)");
    assert!(!has(&h, Role::ListItem, WORK_TREE_ROW));
    assert!(!has(&h, Role::ListItem, INDEX_ROW));
    tap(&mut h, Key::Home);
    assert_eq!(selected_subject(&h), "Base");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(conf);
}

/// Press `key` once the frames that follow a closed menu are over.
fn press_settled(h: &mut Harness<'_, GitExtApp>, key: Key) {
    settle(h);
    h.key_press(key);
    settle(h);
}

#[test]
fn the_grid_keeps_the_keyboard_after_its_context_menu() {
    let (mut h, dir) = open_fixture("menu-focus-grid");
    row(&h, "Main continues").click();
    h.run();
    let after = |h: &Harness<'_, GitExtApp>, was: &str| {
        let now = selected_subject(h);
        assert_ne!(now, was, "Down did not move the selection");
        now
    };

    // An entry of a submenu.
    right_click(&mut h, (Role::ListItem, "Main continues"));
    copy_from_submenu(&mut h, "Copy to clipboard", "Short hash");
    press_settled(&mut h, Key::ArrowDown);
    let below = after(&h, "Main continues");

    // Escape.
    right_click(&mut h, (Role::ListItem, &below));
    press_settled(&mut h, Key::Escape);
    press_settled(&mut h, Key::ArrowUp);
    assert_eq!(selected_subject(&h), "Main continues");

    // A dialog of the menu has the keyboard while it is open, and then the grid again.
    right_click(&mut h, (Role::ListItem, "Main continues"));
    click(&mut h, Role::MenuItem, "Create new branch here...");
    press_settled(&mut h, Key::ArrowDown);
    assert!(has(&h, Role::TextInput, "Branch name"));
    assert_eq!(selected_subject(&h), "Main continues");
    press_settled(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Branch name"));
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), below);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_left_tree_keeps_the_keyboard_after_its_context_menu() {
    let (mut h, dir) = open_fixture("menu-focus-tree");

    right_click(&mut h, tree_item("refs/heads/feature"));
    press_settled(&mut h, Key::Escape);
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), "After the merge", "Escape");

    right_click(&mut h, tree_item("refs/heads/feature"));
    click(&mut h, Role::MenuItem, "Rename branch...");
    wait_for_label(&mut h, Role::TextInput, "New name");
    press_settled(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "New name"));
    press_settled(&mut h, Key::ArrowDown);
    assert_eq!(selected_subject(&h), "After the merge", "a dialog");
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

// Cloning.

/// `<root>/sample.git`, a bare repository with the branches `main` (two commits) and `topic`,
/// to be cloned into `<root>/work`, with settings in `<root>/conf`.
struct CloneFixture {
    root: PathBuf,
    source: String,
    work: PathBuf,
    conf: PathBuf,
}

impl CloneFixture {
    fn new(name: &str) -> CloneFixture {
        let root = temp_dir(name);
        let seed = root.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        run(&seed, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Grace Hopper"),
            ("user.email", "grace@example.com"),
            ("commit.gpgsign", "false"),
        ] {
            run(&seed, &["config", key, value]);
        }
        commit_file(&seed, "a.txt", "one\n", "First");
        run(&seed, &["branch", "topic"]);
        commit_file(&seed, "a.txt", "two\n", "Second");
        run(&root, &["clone", "-q", "--bare", "seed", "sample.git"]);
        let (work, conf) = (root.join("work"), root.join("conf"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&conf).unwrap();
        let source = root.join("sample.git").to_str().unwrap().to_owned();
        CloneFixture {
            root,
            source,
            work,
            conf,
        }
    }

    fn work(&self) -> &str {
        self.work.to_str().unwrap()
    }

    fn setting(&self, file: &str) -> String {
        read(self.conf.join(file))
    }

    /// The app without a repository: the start page.
    fn dashboard(&self) -> Harness<'static, GitExtApp> {
        let app = GitExtApp::with_options(options(Some(&self.conf), None));
        let mut h = Harness::builder()
            .with_max_steps(MAX_STEPS)
            .with_size(Vec2::new(923.0, 573.0))
            .with_step_dt(0.05)
            .build_eframe(|_cc| app);
        h.step();
        h
    }
}

impl Drop for CloneFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Open the clone dialog from the link of the start page.
fn open_clone_dialog(h: &mut Harness<'_, GitExtApp>) {
    click(h, Role::Link, "Clone repository...");
    wait_for_label(h, Role::Button, "Clone");
}

/// Replace the text of the box labelled `label`.
fn fill(h: &mut Harness<'_, GitExtApp>, label: &str, text: &str) {
    wait_for_label(h, Role::TextInput, label);
    h.get_by_role_and_label(Role::TextInput, label).click();
    h.step();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.get_by_role_and_label(Role::TextInput, label)
        .type_text(text);
    h.step();
    h.step();
}

/// The info line of the clone dialog.
fn clone_info(h: &Harness<'_, GitExtApp>) -> String {
    h.query_all_by_role(Role::Label)
        .filter_map(|n| n.accesskit_node().value())
        .find(|v| v.starts_with("The repository will be cloned"))
        .unwrap_or_default()
}

fn clone_dialog_is_open(h: &Harness<'_, GitExtApp>) -> bool {
    has(h, Role::Button, "Clone") && has(h, Role::TextInput, "Repository to clone:")
}

#[test]
fn cloning_from_the_start_page_shows_progress_and_opens_the_repository() {
    let fx = CloneFixture::new("clone-dashboard");
    let mut h = fx.dashboard();
    open_clone_dialog(&mut h);
    // What is on the clipboard is proposed, and names the folder.
    h.event(egui::Event::Paste(format!("see {}\n", fx.source)));
    h.step();
    h.step();
    assert_eq!(value_of(&h, "Repository to clone:"), fx.source);
    assert_eq!(value_of(&h, "Subdirectory to create:"), "sample");
    // The destination can be picked from the folders.
    fill(&mut h, "Destination:", fx.root.to_str().unwrap());
    let browse = |h: &mut Harness<'_, GitExtApp>| {
        // The second "Browse" is the destination's.
        h.query_all_by_role_and_label(Role::Button, "Browse")
            .nth(1)
            .unwrap()
            .click();
        h.step();
        h.step();
    };
    browse(&mut h);
    wait_for_label(&mut h, Role::Button, "folder work");
    let bottom = h
        .get_by_role_and_label(Role::Button, "Clone")
        .rect()
        .bottom();
    assert!(bottom <= 573.0, "the dialog fits the window: {bottom}");
    click(&mut h, Role::Button, "folder work");
    assert_eq!(value_of(&h, "Destination:"), fx.work());
    browse(&mut h);
    assert!(!has(&h, Role::Button, "folder .."));
    let target = fx.work.join("sample");
    let info = clone_info(&h);
    assert!(info.contains(target.to_str().unwrap()), "{info}");
    assert!(info.ends_with("(New directory)"), "{info}");

    click(&mut h, Role::Button, "Clone");
    // The window stays ("Keep dialog open" is the default).
    wait_for_label(&mut h, Role::Label, "Done");
    let log = h.state().process_log().unwrap();
    assert!(log.starts_with("git clone -v "), "{log}");
    assert!(log.contains("Cloning into"), "{log}");
    assert!(!has(&h, Role::Button, "Yes"), "asked only afterwards");
    click(&mut h, Role::Button, "OK");
    wait_for_label(&mut h, Role::Label, "Open");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the history to load", loaded);
    wait_for_label(&mut h, Role::ListItem, "Second");
    row(&h, "First");
    assert!(!has(&h, Role::TextInput, "Repository to clone:"));

    let work_tree = h.state().repo().unwrap().info.work_tree.clone();
    assert_eq!(
        std::fs::canonicalize(&work_tree).unwrap(),
        std::fs::canonicalize(&target).unwrap()
    );
    assert_eq!(h.state().recent().paths(), std::slice::from_ref(&work_tree));
    assert_eq!(
        fx.setting("clone.txt"),
        // Only what the clone changed: "submodules" is the default.
        format!("source={}\ndestination={}\n", fx.source, fx.work())
    );
}

#[test]
fn cloning_from_the_start_menu_of_an_open_repository_asks_before_it_switches() {
    let fx = CloneFixture::new("clone-menu");
    std::fs::write(fx.conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    let current = fx.root.join("current");
    run(&fx.root, &["clone", "-q", "sample.git", "current"]);
    let mut h = open_configured(&fx.conf, &current);
    let before = h.state().repo().unwrap().info.work_tree.clone();
    let start_clone = |h: &mut Harness<'_, GitExtApp>| {
        h.get_by_label("Start").click();
        h.step();
        click(h, Role::MenuItem, "Clone repository...");
        wait_for_label(h, Role::Button, "Clone");
    };

    start_clone(&mut h);
    // Without a clipboard the remote of the open repository is proposed, and its parent.
    wait_for(&mut h, "the remote's URL", |h| {
        value_of(h, "Repository to clone:") == fx.source
    });
    assert_eq!(
        value_of(&h, "Destination:"),
        before.parent().unwrap().display().to_string()
    );
    assert_eq!(value_of(&h, "Subdirectory to create:"), "sample");
    fill(&mut h, "Destination:", fx.work());
    // The folder follows the source, until it is named by hand.
    fill(
        &mut h,
        "Repository to clone:",
        "https://example.com/a/tool.git",
    );
    assert_eq!(value_of(&h, "Subdirectory to create:"), "tool");
    fill(&mut h, "Subdirectory to create:", "mine");
    fill(&mut h, "Repository to clone:", &fx.source);
    assert_eq!(value_of(&h, "Subdirectory to create:"), "mine");
    click(&mut h, Role::Button, "Clone");
    wait_for_label(&mut h, Role::Label, "Open");
    assert!(h.state().process_log().is_none(), "closes on success");
    click(&mut h, Role::Button, "No");
    assert!(!has(&h, Role::TextInput, "Repository to clone:"));
    assert_eq!(h.state().repo().unwrap().info.work_tree, before);
    let cloned = std::fs::canonicalize(fx.work.join("mine")).unwrap();
    assert_eq!(h.state().recent().paths(), [cloned, before.clone()]);

    // The last destination comes back; a bare clone cannot be opened.
    start_clone(&mut h);
    assert_eq!(value_of(&h, "Destination:"), fx.work());
    fill(&mut h, "Repository to clone:", &fx.source);
    click(
        &mut h,
        Role::RadioButton,
        "Public repository, no working directory  (--bare)",
    );
    fill(&mut h, "Subdirectory to create:", "central.git");
    click(&mut h, Role::Button, "Clone");
    wait_until(&mut h, "the message", |app| app.message_text().is_some());
    let text = close_message(&mut h);
    assert!(text.contains("bare repository"), "{text}");
    let central = fx.work.join("central.git");
    assert_eq!(
        run(&central, &["rev-parse", "--is-bare-repository"]),
        "true"
    );
    assert_eq!(h.state().recent().paths()[0], central);
    assert!(!has(&h, Role::TextInput, "Repository to clone:"));
    assert_eq!(h.state().repo().unwrap().info.work_tree, before);
}

#[test]
fn a_refused_or_failed_clone_keeps_the_dialog_and_its_input() {
    let fx = CloneFixture::new("clone-refused");
    let taken = fx.work.join("missing");
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join("mine.txt"), "mine\n").unwrap();
    let missing = fx.root.join("missing.git").to_str().unwrap().to_owned();
    let mut h = fx.dashboard();
    open_clone_dialog(&mut h);
    fill(&mut h, "Repository to clone:", &missing);
    assert!(clone_info(&h).contains("[Destination:]"));
    fill(&mut h, "Destination:", "relative");
    click(&mut h, Role::Button, "Clone");
    let text = close_message(&mut h);
    assert!(text.contains("absolute path"), "{text}");

    // Not into a folder that has something in it.
    fill(&mut h, "Destination:", fx.work());
    let info = clone_info(&h);
    assert!(info.ends_with("(Directory already exists)"), "{info}");
    click(&mut h, Role::Button, "Clone");
    let text = close_message(&mut h);
    assert!(text.contains("not an empty directory"), "{text}");
    assert!(h.state().process_log().is_none(), "git never ran");

    // Enter in a box presses Clone.
    fill(&mut h, "Subdirectory to create:", "new");
    h.key_press(Key::Enter);
    wait_for_label(&mut h, Role::Label, "Failed");
    let log = h.state().process_log().unwrap();
    assert!(log.contains("does not exist"), "{log}");
    assert!(!log.contains("partial clone"), "{log}");
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    assert!(!h.state().is_clone_busy());
    assert!(clone_dialog_is_open(&h));
    assert_eq!(value_of(&h, "Repository to clone:"), missing);
    assert_eq!(value_of(&h, "Destination:"), fx.work());
    assert_eq!(value_of(&h, "Subdirectory to create:"), "new");
    assert!(!fx.work.join("new").exists());
    assert_eq!(read(taken.join("mine.txt")), "mine\n");
    assert!(h.state().recent().paths().is_empty());
    // A source that never worked is not remembered.
    assert!(!fx.setting("clone.txt").contains("source="));
    // The dialog closes without a word.
    click(&mut h, Role::Button, "Close");
    assert!(!has(&h, Role::TextInput, "Repository to clone:"));
}

#[test]
fn a_clone_that_stops_half_way_says_what_it_left() {
    let fx = CloneFixture::new("clone-partial");
    // git refuses to clone a submodule from a local path, after the repository itself is there.
    let seed = fx.root.join("seed");
    run(
        &seed,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &fx.source,
            "lib",
        ],
    );
    run(&seed, &["commit", "-q", "-m", "A submodule"]);
    let source = seed.to_str().unwrap();
    let mut h = fx.dashboard();
    open_clone_dialog(&mut h);
    fill(&mut h, "Repository to clone:", source);
    fill(&mut h, "Destination:", fx.work());
    click(&mut h, Role::Button, "Clone");
    wait_for_label(&mut h, Role::Label, "Failed");
    let target = fx.work.join("seed");
    let note = format!("A partial clone was left in {}.", target.display());
    let log = h.state().process_log().unwrap();
    assert!(log.contains(&note), "{log}");
    click(&mut h, Role::Button, "OK");
    // It stays on the disk, and the dialog goes on saying so.
    assert!(target.join(".git").is_dir());
    assert!(clone_info(&h).ends_with("(Directory already exists)"));
    assert!(
        h.query_all_by_role(Role::Label)
            .filter_map(|n| n.accesskit_node().value())
            .any(|v| v.starts_with(&note))
    );
}

/// A server that takes git's connection and never answers. The first channel says that a
/// client connected, the second that one hung up.
fn silent_server() -> (u16, Receiver<()>, Receiver<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (connected_tx, connected) = std::sync::mpsc::channel();
    let (closed_tx, closed) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let closed_tx = closed_tx.clone();
            let _ = connected_tx.send(());
            std::thread::spawn(move || {
                let _ = std::io::copy(&mut stream, &mut std::io::sink());
                let _ = closed_tx.send(());
            });
        }
    });
    (port, connected, closed)
}

#[test]
fn aborting_a_clone_or_closing_the_application_stops_git() {
    let fx = CloneFixture::new("clone-abort");
    let (port, connected, closed) = silent_server();
    let url = format!("http://127.0.0.1:{port}/slow.git");
    let mut h = fx.dashboard();
    open_clone_dialog(&mut h);
    fill(&mut h, "Repository to clone:", &url);
    fill(&mut h, "Destination:", fx.work());

    click(&mut h, Role::Button, "Clone");
    wait_until(&mut h, "git to connect", |_| connected.try_recv().is_ok());
    assert!(h.state().is_clone_busy());
    assert!(button_disabled(&h, "OK"));
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_clone_busy());
    wait_until(&mut h, "git to hang up", |_| closed.try_recv().is_ok());
    wait_for_label(&mut h, Role::Label, "Aborted");
    // Whatever git had no time to remove is named.
    let log = h.state().process_log().unwrap();
    assert_eq!(
        log.contains("A partial clone was left"),
        fx.work.join("slow").exists(),
        "{log}"
    );
    click(&mut h, Role::Button, "OK");
    assert!(clone_dialog_is_open(&h));
    assert_eq!(value_of(&h, "Repository to clone:"), url);

    fill(&mut h, "Subdirectory to create:", "again");
    click(&mut h, Role::Button, "Clone");
    wait_until(&mut h, "git to connect", |_| connected.try_recv().is_ok());
    eframe::App::on_exit(h.state_mut(), None);
    closed
        .recv_timeout(Duration::from_secs(10))
        .expect("git is stopped with the application");
}

#[test]
fn the_branches_of_the_source_are_listed_on_demand() {
    let fx = CloneFixture::new("clone-branches");
    std::fs::write(fx.conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    let mut h = fx.dashboard();
    open_clone_dialog(&mut h);
    assert_eq!(value_of(&h, "Branch:"), "(default: remote HEAD)");
    fill(&mut h, "Repository to clone:", &fx.source);
    fill(&mut h, "Destination:", fx.work());
    click(&mut h, Role::Button, "Branches");
    wait_for_label(&mut h, Role::ListBoxOption, "topic");
    for option in ["main", "(none: don't checkout after clone)"] {
        h.get_by_role_and_label(Role::ListBoxOption, option);
    }
    click(&mut h, Role::ListBoxOption, "topic");
    assert_eq!(value_of(&h, "Branch:"), "topic");
    click(&mut h, Role::Button, "Clone");
    wait_for_label(&mut h, Role::Label, "Open");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the history to load", loaded);
    assert_eq!(head_branch(&fx.work.join("sample")), "topic");
}

#[test]
fn a_clone_asks_for_the_password_and_never_keeps_one() {
    let fx = CloneFixture::new("clone-password");
    std::fs::write(fx.conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    run(&fx.root.join("sample.git"), &["update-server-info"]);
    let port = serve_with_password(fx.root.clone());
    let plain = format!("http://127.0.0.1:{port}/sample.git");
    let secret = format!("http://alice:s3cret@127.0.0.1:{port}/sample.git");
    let remembered = format!("http://alice@127.0.0.1:{port}/sample.git");
    let mut h = fx.dashboard();
    h.state_mut()
        .set_askpass_program(env!("CARGO_BIN_EXE_gitextrust").into());

    // git and ssh ask over the process window.
    open_clone_dialog(&mut h);
    fill(&mut h, "Repository to clone:", &plain);
    fill(&mut h, "Destination:", fx.work());
    click(&mut h, Role::Button, "Clone");
    let user = format!("Username for 'http://127.0.0.1:{port}':");
    let password = format!("Password for 'http://alice@127.0.0.1:{port}':");
    wait_for_label(&mut h, Role::TextInput, &user);
    h.step();
    h.get_by_role_and_label(Role::TextInput, &user)
        .type_text("alice");
    h.step();
    h.key_press(Key::Enter);
    h.step();
    wait_for_label(&mut h, Role::PasswordInput, &password);
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, &password)
        .type_text("s3cret");
    h.step();
    h.key_press(Key::Enter);
    h.step();
    wait_for_label(&mut h, Role::Label, "Open");
    click(&mut h, Role::Button, "No");

    // A password typed with the URL is neither shown nor saved.
    open_clone_dialog(&mut h);
    fill(&mut h, "Repository to clone:", &secret);
    fill(&mut h, "Subdirectory to create:", "typed");
    click(&mut h, Role::Button, "Clone");
    wait_for_label(&mut h, Role::Label, "Open");
    click(&mut h, Role::Button, "No");
    assert!(fx.work.join("typed/a.txt").is_file());
    let saved: String = std::fs::read_dir(&fx.conf)
        .unwrap()
        .map(|e| read(e.unwrap().path()))
        .collect();
    assert!(!saved.contains("s3cret"), "{saved}");
    assert!(saved.contains(&format!("source={remembered}\n")), "{saved}");

    // Nor is one that comes with the clipboard.
    open_clone_dialog(&mut h);
    h.event(egui::Event::Paste(secret));
    h.step();
    h.step();
    assert_eq!(value_of(&h, "Repository to clone:"), remembered);
}

// ---------------------------------------------------------------------------------------------
// Themes
// ---------------------------------------------------------------------------------------------

/// Run until nothing repaints any more, however long a loading thread takes.
fn settle(h: &mut Harness<'_, GitExtApp>) {
    let start = Instant::now();
    while h.try_run().is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "the UI keeps repainting"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the main window is drawn with the dark theme.
fn is_dark(h: &Harness<'_, GitExtApp>) -> bool {
    h.ctx.global_style().visuals.dark_mode
}

/// Pick a theme in the View menu.
fn pick_theme(h: &mut Harness<'_, GitExtApp>, label: &str) {
    // Through accesskit: an embedded child window may lie over the menu bar.
    h.get_by_label("View").click_accesskit();
    settle(h);
    settle(h);
    h.get_by_role_and_label(Role::RadioButton, label).click();
    settle(h);
    settle(h);
}

/// Every painted shape, groups taken apart.
fn painted(h: &Harness<'_, GitExtApp>) -> Vec<egui::Shape> {
    fn add(shape: &egui::Shape, out: &mut Vec<egui::Shape>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| add(s, out)),
            other => out.push(other.clone()),
        }
    }
    let mut out = Vec::new();
    for clipped in &h.output().shapes {
        add(&clipped.shape, &mut out);
    }
    out
}

fn brightness(c: egui::Color32) -> f32 {
    (0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b())) / 255.0
}

/// In a dark window no area is filled light and no text is near black.
fn assert_dark_everywhere(h: &Harness<'_, GitExtApp>, what: &str) {
    for shape in painted(h) {
        match shape {
            // With a brush it is an image (an icon) and the fill its tint; small ones are graph
            // nodes and lines.
            egui::Shape::Rect(r)
                if r.brush.is_none()
                    && r.fill.a() == 255
                    && r.rect.width().min(r.rect.height()) > 12.0 =>
            {
                assert!(brightness(r.fill) < 0.5, "{what}: {r:?} is left light");
            }
            egui::Shape::Text(t) => {
                for section in &t.galley.job.sections {
                    let mut color = section.format.color;
                    if color == egui::Color32::PLACEHOLDER {
                        color = t.fallback_color;
                    }
                    let color = t.override_text_color.unwrap_or(color);
                    let text = t.galley.text();
                    assert!(
                        color.a() == 0 || brightness(color) > 0.3,
                        "{what}: {color:?} text {text:?} is unreadable"
                    );
                }
            }
            _ => {}
        }
    }
}

/// Whether something is filled with `color` inside `area`.
fn filled(h: &Harness<'_, GitExtApp>, area: egui::Rect, color: egui::Color32) -> bool {
    painted(h).iter().any(|shape| {
        matches!(shape, egui::Shape::Rect(r) if r.fill == color && area.contains_rect(r.rect))
    })
}

#[test]
fn dark_theme_switches_the_main_and_an_open_window_and_is_remembered() {
    let conf = temp_dir("theme-conf");
    let (history, dir) = open_history_fixture("theme");
    drop(history);
    let mut h = open_configured(&conf, &dir);
    let light = gitext_ui::theme::Palette::of(gitext_ui::theme::Theme::Light);
    let dark = gitext_ui::theme::Palette::of(gitext_ui::theme::Theme::Dark);
    assert!(!is_dark(&h));

    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::Button, "Expand docs");
    pick_from_menu(&mut h, Role::TreeItem, JOURNAL, "Blame");
    wait_in_window(&mut h, Role::ListItem, "BRAVO");
    settle(&mut h);
    let window = h.get_by_role(Role::Window).rect();
    assert!(filled(&h, window, light.window_bg));
    let marked = |h: &Harness<'_, GitExtApp>, p: &gitext_ui::Palette| {
        p.blame_age.iter().any(|&age| filled(h, window, age))
    };
    assert!(marked(&h, light));

    pick_theme(&mut h, "Dark theme");
    settle(&mut h);
    assert!(is_dark(&h));
    assert_eq!(h.state().window_titles().len(), 1, "the window stayed open");
    assert!(filled(&h, window, dark.window_bg));
    assert!(marked(&h, dark) && !marked(&h, light));
    assert_dark_everywhere(&h, "the blame window over the main window");
    assert_eq!(
        std::fs::read_to_string(conf.join("theme.txt")).unwrap(),
        "theme=dark\n"
    );

    // The other pages and windows.
    h.key_press(Key::Escape);
    settle(&mut h);
    for tab in ["Diff", "Commit", "File tree"] {
        click(&mut h, Role::Tab, tab);
        settle(&mut h);
        assert_dark_everywhere(&h, tab);
    }
    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    wait_for(&mut h, "the commit dialog", |h| {
        h.query_by_role_and_label(Role::MultilineTextInput, "Commit message")
            .is_some()
    });
    settle(&mut h);
    assert_dark_everywhere(&h, "the commit dialog");
    h.key_press(Key::Escape);
    settle(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    settle(&mut h);
    settle(&mut h);
    assert_dark_everywhere(&h, "the create branch dialog");

    // The next start is dark too, the start page included.
    drop(h);
    let mut h = harness(GitExtApp::with_options(options(Some(&conf), None)));
    settle(&mut h);
    assert!(is_dark(&h));
    assert_dark_everywhere(&h, "the start page");

    pick_theme(&mut h, "Light theme");
    settle(&mut h);
    assert!(!is_dark(&h));
    assert!(filled(&h, h.ctx.content_rect(), light.window_bg));
    assert_eq!(
        std::fs::read_to_string(conf.join("theme.txt")).unwrap(),
        "theme=light\n"
    );
    let _ = std::fs::remove_dir_all(conf);
    let _ = std::fs::remove_dir_all(dir);
}

/// The window loses the focus and gets it back.
fn refocus(h: &mut Harness<'_, GitExtApp>) {
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    h.step();
}

/// [`refocus`] until the theme is dark, or light: a focus change while the desktop is still being
/// asked does not ask again.
fn refocus_until_dark(h: &mut Harness<'_, GitExtApp>, what: &str, dark: bool) {
    let start = Instant::now();
    while is_dark(h) != dark {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        refocus(h);
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
}

#[test]
fn the_system_theme_follows_the_desktop_and_is_light_when_it_does_not_answer() {
    let conf = temp_dir("system-theme-conf");
    // Anything unknown in the file means "System".
    std::fs::write(conf.join("theme.txt"), "theme=purple\n").unwrap();
    let script = conf.join("desktop.sh");
    let desktop = |answer: &str| std::fs::write(&script, answer).unwrap();
    desktop("echo '(<<uint32 1>>,)'");
    let reader = vec!["sh".to_owned(), script.to_str().unwrap().to_owned()];
    let app = GitExtApp::with_options(AppOptions {
        scheme_reader: SchemeReader::new(vec![reader], Duration::from_millis(500)),
        ..options(Some(&conf), None)
    });
    let mut h = harness(app);
    wait_for(&mut h, "the dark desktop", is_dark);

    pick_theme(&mut h, "System theme");
    assert!(is_dark(&h));

    // Read again when the window gets the focus: light, then no answer of two kinds.
    for (answer, what) in [
        ("echo '(<<uint32 2>>,)'", "a light desktop"),
        ("exit 1", "a failed read"),
        ("exec sleep 30", "a desktop that does not answer"),
    ] {
        desktop(answer);
        refocus_until_dark(&mut h, what, false);
        desktop("echo '(<<uint32 1>>,)'");
        refocus_until_dark(&mut h, "the dark desktop again", true);
    }

    // A chosen theme does not follow the desktop.
    pick_theme(&mut h, "Light theme");
    refocus(&mut h);
    std::thread::sleep(Duration::from_millis(200));
    h.step();
    assert!(!is_dark(&h));
    pick_theme(&mut h, "System theme");
    wait_for(&mut h, "the desktop's theme at once", is_dark);
    let _ = std::fs::remove_dir_all(conf);
}

// ---------------------------------------------------------------------------------------------
// Merge, cherry-pick, revert, reset and conflicts
// ---------------------------------------------------------------------------------------------

/// The id of the commit `name` names ([`rev`] only knows refs).
fn commit_of(dir: &Path, name: &str) -> String {
    run(dir, &["rev-parse", "--verify", name])
}

/// Change the first line of `a.txt` and commit.
fn edit_a(dir: &Path, first: &str, subject: &str) {
    commit_file(dir, "a.txt", &format!("{first}\ntwo\nthree\n"), subject);
}

/// The app on `dir`; process windows close on success.
fn open_ops(dir: &Path) -> Harness<'static, GitExtApp> {
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    open_configured(&conf, dir)
}

/// `main` has "Main change"; `topic`, from "Base", changes `a.txt` and adds `t.txt`.
fn make_topic_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    run(&dir, &["checkout", "-q", "-b", "topic"]);
    edit_a(&dir, "TOPIC", "Topic change");
    commit_file(&dir, "t.txt", "t\n", "Topic file");
    run(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "m.txt", "m\n", "Main change");
    dir
}

/// `main` ("Ours") and `other` ("Theirs") change the same line of `a.txt`.
fn make_clash_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    run(&dir, &["checkout", "-q", "-b", "other"]);
    edit_a(&dir, "theirs", "Theirs");
    run(&dir, &["checkout", "-q", "main"]);
    edit_a(&dir, "ours", "Ours");
    dir
}

/// git that is expected to stop at a conflict.
fn run_conflicting(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "git {args:?} must conflict");
}

/// Wait until no operation command runs, the history is read and `done` holds.
fn wait_op(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    wait_until(h, what, |app| {
        !app.is_operation_busy() && loaded(app) && done()
    });
    h.run();
}

fn read_file_of(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// Whether git keeps `name` (`MERGE_HEAD`, `CHERRY_PICK_HEAD`, ...).
fn git_keeps(dir: &Path, name: &str) -> bool {
    dir.join(".git").join(name).exists()
}

fn head_subject(dir: &Path) -> String {
    run(dir, &["log", "-1", "--format=%s"])
}

fn parents(dir: &Path) -> usize {
    run(dir, &["log", "-1", "--format=%P"])
        .split_whitespace()
        .count()
}

/// The label that contains `part`, once there is one.
/// The text of the label that contains `part`, if one is there now.
fn label_containing(h: &Harness<'_, GitExtApp>, part: &str) -> Option<String> {
    h.query_all(egui_kittest::kittest::by().role(Role::Label))
        .filter_map(|n| n.accesskit_node().value().or(n.accesskit_node().label()))
        .find(|text| text.contains(part))
}

fn label_with(h: &mut Harness<'_, GitExtApp>, part: &str) -> String {
    wait_for(h, part, |h| label_containing(h, part).is_some());
    label_containing(h, part).unwrap()
}

/// Open the menu of the grid row `subject` and click `item`.
fn pick_on_row(h: &mut Harness<'_, GitExtApp>, subject: &str, item: &str) {
    right_click(h, (Role::ListItem, subject));
    click(h, Role::MenuItem, item);
}

#[test]
fn merging_from_the_menu_and_hotkey_makes_the_merge_commit() {
    let dir = make_topic_repo("op-merge");
    let before = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Merge branches...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::TextInput, "Merge branch"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), before);

    press(&mut h, Modifiers::COMMAND, Key::M);
    replace_text(&mut h, "Merge branch", "topic");
    click(
        &mut h,
        Role::RadioButton,
        "Always create a new merge commit",
    );
    click(&mut h, Role::Button, "Merge");
    wait_op(&mut h, "the merge", || parents(&dir) == 2);
    assert_eq!(head_subject(&dir), "Merge branch 'topic'");
    assert_eq!(commit_of(&dir, "HEAD^1"), before);
    assert!(!has(&h, Role::TextInput, "Merge branch"), "dialog closed");
    assert!(h.state().process_log().is_none());
    row(&h, "Merge branch 'topic'");
    assert!(dialog_closed(&h), "no commit dialog");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_prefilled_combo_is_selected_when_its_dialog_opens() {
    let dir = make_topic_repo("op-combo-selected");
    let mut h = open_ops(&dir);
    for label in ["Merge branch", "Rebase on"] {
        if label == "Merge branch" {
            pick_on_row(&mut h, "Topic file", "Merge into current branch...");
        } else {
            press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
        }
        wait_for_label(&mut h, Role::TextInput, label);
        h.run();
        assert!(!value_of(&h, label).is_empty());
        h.get_by_role_and_label(Role::TextInput, label)
            .type_text("x");
        h.run();
        assert_eq!(value_of(&h, label), "x", "typing replaces it");
        h.key_press(Key::Escape);
        h.run();
        assert!(!has(&h, Role::TextInput, label));
    }
}

#[test]
fn a_merge_without_commit_is_finished_in_the_commit_dialog() {
    let dir = make_topic_repo("op-merge-nocommit");
    let before = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Merge into current branch...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    assert_eq!(value_of(&h, "Merge branch"), "topic");
    click(&mut h, Role::CheckBox, "Do not commit");
    click(&mut h, Role::Button, "Merge");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the files", |h| !files(h, STAGED).is_empty());
    assert_eq!(commit_of(&dir, "HEAD"), before);
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    // git's message, and nothing to amend while the merge is in progress.
    assert_eq!(message(&h), "Merge branch 'topic'");
    assert!(
        h.get_by_role_and_label(Role::CheckBox, "Amend commit")
            .accesskit_node()
            .is_disabled()
    );
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress."
    );
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    assert!(!git_keeps(&dir, "MERGE_HEAD"));
    wait_for(&mut h, "the bar to go", |h| !has(h, Role::Button, "Abort"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failed_first_read_closes_the_conflicts_dialog() {
    let dir = make_clash_repo("op-conflict-broken");
    let mut h = open_ops(&dir);
    std::fs::write(dir.join(".git/index"), "no index").unwrap();
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Solve merge conflicts...");
    wait_for_label(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "OK");
    wait_until(&mut h, "no dialog", |app| !app.is_operation_busy());
    h.run();
    assert!(!has(&h, Role::Label, "Reading the conflicts…"));
    assert!(!has(&h, Role::Label, "Resolve merge conflicts"));
}

#[test]
fn the_conflicts_dialog_fits_a_narrow_window_with_level_buttons() {
    let dir = make_clash_repo("op-conflict-narrow");
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(708.0, 573.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Solve merge conflicts...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    let rect = |label: &str| {
        h.get_by_role_and_label(Role::Button, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    // The other "Close" is the cross in the caption.
    let close = h
        .get_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap())
        .max_by(|a, b| a.y0.total_cmp(&b.y0))
        .unwrap();
    assert!(close.x1 <= 708.0, "{close:?}");
    for label in ["Mark as solved", "Rescan merge conflicts", "Abort merge"] {
        let other = rect(label);
        assert!(
            (other.y0 - close.y0).abs() < 0.5,
            "{label}: {other:?} {close:?}"
        );
        assert!(
            (other.y1 - close.y1).abs() < 0.5,
            "{label}: {other:?} {close:?}"
        );
    }
}

#[test]
fn a_conflicted_merge_is_solved_in_the_conflicts_dialog_and_committed() {
    const EDITED: &str = "'a.txt' was changed since git wrote the conflict. Your changes to it \
                          are lost if you go on.";
    let dir = make_clash_repo("op-conflict");
    let mut h = open_ops(&dir);
    right_click(&mut h, tree_item("refs/heads/other"));
    click(&mut h, Role::MenuItem, "Merge into current branch...");
    wait_for_label(&mut h, Role::TextInput, "Merge branch");
    click(&mut h, Role::Button, "Merge");
    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    h.get_by_label("ours (main): a.txt");
    h.get_by_label("theirs (other): a.txt");
    h.get_by_label("base: a.txt");

    // Saving a version does not touch the conflict.
    click(&mut h, Role::Button, "Save version as...");
    wait_for_label(&mut h, Role::TextInput, "File, relative to the work tree");
    click(&mut h, Role::Button, "Save");
    wait_op(&mut h, "the copy", || dir.join("a.txt.ours").exists());
    assert_eq!(read_file_of(&dir, "a.txt.ours"), "ours\ntwo\nthree\n");

    // A partly resolved file is only overwritten, or marked as solved, with a yes.
    std::fs::write(
        dir.join("a.txt"),
        "half done\n<<<<<<< HEAD\nours\n=======\n",
    )
    .unwrap();
    click(&mut h, Role::Button, "Choose ours (main)");
    wait_for_label(&mut h, Role::Label, EDITED);
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(!has(&h, Role::Label, EDITED), "Cancel is the default");
    assert!(read_file_of(&dir, "a.txt").starts_with("half done"));
    click(&mut h, Role::Button, "Mark as solved");
    wait_for_label(
        &mut h,
        Role::Label,
        "'a.txt' still contains conflict markers. Mark it as solved anyway?",
    );
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(run(&dir, &["ls-files", "-u"]).contains("a.txt"));

    // Escape closes the dialog and changes nothing; the bar leads back.
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::ListItem, "a.txt"));
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress with merge conflicts."
    );
    assert!(!has(&h, Role::Button, "Continue"));
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");

    click(&mut h, Role::Button, "Choose theirs (other)");
    wait_for_label(&mut h, Role::Label, EDITED);
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the message", |h| {
        message(h) == "Merge branch 'other'"
    });
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    assert!(!dir.join(".git/gitextrust-check").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_tool_solves_the_conflict_and_the_bar_continues_the_merge() {
    let dir = make_clash_repo("op-mergetool");
    for (key, value) in [
        ("merge.tool", "fake"),
        ("mergetool.fake.cmd", "printf 'merged\\n' > \"$MERGED\""),
        ("mergetool.fake.trustExitCode", "true"),
        ("mergetool.keepBackup", "false"),
    ] {
        run(&dir, &["config", key, value]);
    }
    // Started elsewhere.
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    click(&mut h, Role::Button, "Open in fake");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    assert_eq!(read_file_of(&dir, "a.txt"), "merged\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    click(&mut h, Role::Button, "No");
    h.run();
    assert!(git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Merge is currently in progress."
    );
    click(&mut h, Role::Button, "Continue");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the message", |h| {
        message(h) == "Merge branch 'other'"
    });
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_op(&mut h, "the merge commit", || parents(&dir) == 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cherry_pick_with_conflicts_is_aborted_skipped_and_continued() {
    let dir = make_clash_repo("op-pick-conflict");
    let ours = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    let pick = |h: &mut Harness<'_, GitExtApp>, solve: &str| {
        pick_on_row(h, "Theirs", "Cherry pick this commit...");
        click(h, Role::Button, "Cherry pick");
        wait_for_label(h, Role::Label, "Merge conflicts");
        click(h, Role::Button, solve);
        h.run();
    };
    let close_window = |h: &mut Harness<'_, GitExtApp>| {
        click(h, Role::Button, "OK");
        h.run();
        assert_eq!(
            label_with(h, "in progress"),
            "Cherry pick is currently in progress with merge conflicts."
        );
    };

    pick(&mut h, "No");
    close_window(&mut h);
    // Abort asks; Escape and Enter leave everything as it is.
    for key in [Key::Escape, Key::Enter] {
        click(&mut h, Role::Button, "Abort");
        wait_for_label(&mut h, Role::Button, "Abort the cherry-pick");
        h.run();
        h.key_press(key);
        h.run();
        assert!(!has(&h, Role::Button, "Abort the cherry-pick"));
        assert!(git_keeps(&dir, "CHERRY_PICK_HEAD"));
    }
    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort the cherry-pick");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "CHERRY_PICK_HEAD"));
    assert_eq!(commit_of(&dir, "HEAD"), ours);
    assert_eq!(run(&dir, &["status", "--porcelain", "-uno"]), "");

    pick(&mut h, "No");
    close_window(&mut h);
    click(&mut h, Role::Button, "Skip");
    click(&mut h, Role::Button, "Skip commit");
    wait_op(&mut h, "the skip", || !git_keeps(&dir, "CHERRY_PICK_HEAD"));
    assert_eq!(commit_of(&dir, "HEAD"), ours);
    assert_eq!(run(&dir, &["status", "--porcelain", "-uno"]), "");

    pick(&mut h, "Yes");
    // A cherry-pick names the picked commit.
    let other = run(&dir, &["rev-parse", "--short", "other"]);
    click(&mut h, Role::Button, &format!("Choose theirs ({other})"));
    label_with(&mut h, "Do you want to continue the cherry-pick now?");
    click(&mut h, Role::Button, "Yes");
    wait_op(&mut h, "the continue", || {
        !git_keeps(&dir, "CHERRY_PICK_HEAD") && head_subject(&dir) == "Theirs"
    });
    assert_eq!(commit_of(&dir, "HEAD^"), ours);
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebase_from_a_terminal_shows_the_bar_and_is_aborted_and_continued() {
    let dir = make_clash_repo("op-rebase");
    run(&dir, &["checkout", "-q", "other"]);
    let theirs = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    assert!(!has(&h, Role::Button, "Abort"));

    // Started while the window is open: coming back to it shows the bar.
    let come_back = |h: &mut Harness<'_, GitExtApp>| {
        h.input_mut().focused = false;
        h.step();
        h.input_mut().focused = true;
        h.step();
        wait_for_label(h, Role::Button, "Abort");
        h.run();
    };
    run_conflicting(&dir, &["rebase", "main"]);
    come_back(&mut h);
    assert_eq!(
        label_with(&mut h, "in progress"),
        "Rebase is currently in progress with merge conflicts (step 1 of 1)."
    );
    assert!(!has(&h, Role::Button, "End and keep..."));
    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort the rebase");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(commit_of(&dir, "HEAD"), theirs);
    assert_eq!(head_branch(&dir), "other");

    run_conflicting(&dir, &["rebase", "main"]);
    come_back(&mut h);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    // In a rebase "ours" is the branch rebased onto, for git; the labels say whose it is.
    h.get_by_label("theirs (main): a.txt");
    h.get_by_label("ours (other): a.txt");
    click(&mut h, Role::Button, "Choose ours (other)");
    label_with(&mut h, "Do you want to continue the rebase now?");
    click(&mut h, Role::Button, "No");
    h.run();
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the end of the rebase", || {
        !git_keeps(&dir, "rebase-merge")
    });
    assert_eq!(head_branch(&dir), "other");
    assert_eq!(head_subject(&dir), "Theirs");
    assert_eq!(commit_of(&dir, "HEAD^"), commit_of(&dir, "main"));
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    wait_for(&mut h, "the bar to go", |h| !has(h, Role::Button, "Abort"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn staged_work_from_before_a_revert_is_not_thrown_away_by_abort() {
    let dir = make_commit_repo("op-staged-before");
    edit_a(&dir, "first", "First edit");
    edit_a(&dir, "second", "Second edit");
    std::fs::write(dir.join("s.txt"), "mine\n").unwrap();
    run(&dir, &["add", "s.txt"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "First edit", "Revert this commit...");
    click(&mut h, Role::CheckBox, "Automatically create a commit");
    click(&mut h, Role::Button, "Revert this commit");
    wait_for_label(&mut h, Role::Label, "Merge conflicts");
    click(&mut h, Role::Button, "No");
    click(&mut h, Role::Button, "OK");
    h.run();
    let kept = || git_keeps(&dir, "REVERT_HEAD") && staged_names(&dir).contains(&"A\ts.txt".into());
    assert!(kept());

    click(&mut h, Role::Button, "Abort");
    let text = label_with(&mut h, "staged changes before this revert");
    assert!(text.contains("\n  s.txt"), "{text}");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(kept(), "Cancel is the default");
    assert!(!has(&h, Role::Button, "End and keep everything"));

    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "Abort and discard…");
    let text = label_with(&mut h, "are lost for good");
    assert!(text.contains("\n  s.txt"), "{text}");
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(kept(), "Cancel is the default here too");

    click(&mut h, Role::Button, "Abort");
    click(&mut h, Role::Button, "End and keep everything");
    wait_op(&mut h, "the end", || !git_keeps(&dir, "REVERT_HEAD"));
    assert!(staged_names(&dir).contains(&"A\ts.txt".into()));
    assert_eq!(read_file_of(&dir, "s.txt"), "mine\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_cherry_picked_and_reverted_from_the_grid() {
    let dir = make_topic_repo("op-pick");
    run(&dir, &["branch", "old", "main~1"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Cherry pick this commit...");
    click(
        &mut h,
        Role::CheckBox,
        "Add commit reference to commit message",
    );
    click(&mut h, Role::Button, "Cherry pick");
    wait_op(&mut h, "the pick", || head_subject(&dir) == "Topic file");
    assert!(run(&dir, &["log", "-1", "--format=%B"]).contains("cherry picked from commit"));
    assert_eq!(read_file_of(&dir, "t.txt"), "t\n");
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::Button, "Cherry pick")
    });

    pick_on_row(&mut h, "Main change", "Revert this commit...");
    wait_for_label(&mut h, Role::Button, "Revert this commit");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert_eq!(head_subject(&dir), "Topic file");
    pick_on_row(&mut h, "Main change", "Revert this commit...");
    click(&mut h, Role::Button, "Revert this commit");
    wait_op(&mut h, "the revert", || {
        head_subject(&dir) == "Revert \"Main change\""
    });
    assert!(!dir.join("m.txt").exists());

    // Without a commit: the commit dialog has it, prefilled.
    pick_on_row(&mut h, "Topic change", "Cherry pick this commit...");
    click(&mut h, Role::CheckBox, "Automatically create a commit");
    click(&mut h, Role::Button, "Cherry pick");
    wait_for_label(&mut h, Role::CheckBox, "Amend commit");
    wait_for(&mut h, "the files", |h| files(h, STAGED) == ["a.txt"]);
    assert!(message(&h).starts_with("Topic change"), "{}", message(&h));
    assert_eq!(head_subject(&dir), "Revert \"Main change\"");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_commit_is_cherry_picked_against_the_chosen_parent() {
    let dir = make_topic_repo("op-pick-merge");
    run(&dir, &["branch", "old", "main~1"]);
    run(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "The merge", "topic"],
    );
    run(&dir, &["checkout", "-q", "old"]);
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "The merge", "Cherry pick this commit...");
    wait_for_label(
        &mut h,
        Role::Label,
        "This commit is a merge, select parent:",
    );
    click(&mut h, Role::Button, "Cherry pick");
    wait_op(&mut h, "the pick", || head_subject(&dir) == "The merge");
    // Against the first parent: what `topic` brought.
    assert_eq!(
        run(&dir, &["diff", "--name-only", "HEAD^", "HEAD"]),
        "a.txt\nt.txt"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_hard_reset_says_what_is_lost_and_cancel_is_the_safe_choice() {
    const HARD: &str = "Hard: reset working directory and index (discard ALL local changes, even \
                        uncommitted changes)";
    let dir = make_topic_repo("op-reset");
    run(&dir, &["rm", "-q", "gone.txt"]);
    run(&dir, &["commit", "-q", "-m", "Remove gone"]);
    std::fs::write(dir.join("a.txt"), "uncommitted\n").unwrap();
    std::fs::write(dir.join("gone.txt"), "untracked\n").unwrap();
    let before = commit_of(&dir, "HEAD");
    let base = commit_of(&dir, "main~2");
    let unchanged =
        || commit_of(&dir, "HEAD") == before && read_file_of(&dir, "a.txt") == "uncommitted\n";
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Base", "Reset current branch to here...");
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    click(&mut h, Role::RadioButton, HARD);
    click(&mut h, Role::Button, "OK");
    let text = label_with(&mut h, "discard ALL local changes, are you sure?");
    for part in [
        "Uncommitted changes that are lost:\n  a.txt",
        "Untracked files that are overwritten:\n  gone.txt",
        "Commits that no branch or tag keeps any more:",
        " Main change",
        " Remove gone",
    ] {
        assert!(text.contains(part), "{text}");
    }
    h.run();
    h.key_press(Key::Enter);
    h.run();
    assert!(unchanged(), "Cancel is the default");
    click(&mut h, Role::Button, "OK");
    wait_for_label(&mut h, Role::Button, "Reset hard");
    h.run();
    h.key_press(Key::Escape);
    h.run();
    assert!(unchanged());
    // Escape on the dialog itself does nothing either.
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(&h, Role::RadioButton, HARD));
    assert!(unchanged());

    pick_on_row(&mut h, "Base", "Reset current branch to here...");
    click(&mut h, Role::RadioButton, HARD);
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset hard");
    let text = close_message(&mut h);
    assert!(text.contains(&format!("It was at {before}")), "{text}");
    wait_op(&mut h, "the reset", || commit_of(&dir, "HEAD") == base);
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");

    // The default mode is Soft: from the left panel, back to `topic`, nothing is lost.
    right_click(&mut h, tree_item("refs/heads/topic"));
    click(&mut h, Role::MenuItem, "Reset current branch to here...");
    wait_for_label(&mut h, Role::Label, "Reset branch 'main' to revision:");
    click(&mut h, Role::Button, "OK");
    close_message(&mut h);
    wait_op(&mut h, "the soft reset", || {
        commit_of(&dir, "HEAD") == commit_of(&dir, "topic")
    });
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_branch_is_only_moved_back_after_a_question() {
    let dir = make_topic_repo("op-reset-other");
    run(&dir, &["branch", "behind", "main~1"]);
    let topic = commit_of(&dir, "topic");
    let base = commit_of(&dir, "main~1");
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Base", "Reset another branch to here...");
    replace_text(&mut h, "Reset local branch:", "nonsense");
    click(&mut h, Role::Button, "OK");
    wait_for_label(
        &mut h,
        Role::Label,
        "The entered value 'nonsense' is not the name of an existing local branch.",
    );
    replace_text(&mut h, "Reset local branch:", "topic");
    for key in [Key::Escape, Key::Enter] {
        click(&mut h, Role::Button, "OK");
        wait_for_label(&mut h, Role::Button, "Reset anyway");
        h.run();
        h.key_press(key);
        h.run();
        assert!(!has(&h, Role::Button, "Reset anyway"));
        assert_eq!(commit_of(&dir, "topic"), topic);
    }
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    let text = close_message(&mut h);
    assert!(
        text.contains(&format!("git branch --force topic {topic}")),
        "{text}"
    );
    wait_op(&mut h, "the move", || commit_of(&dir, "topic") == base);
    assert_eq!(head_branch(&dir), "main");

    // Forwards needs no question; "Checkout branch after reset" goes on to the checkout.
    pick_on_row(&mut h, "Main change", "Reset another branch to here...");
    replace_text(&mut h, "Reset local branch:", "behind");
    click(&mut h, Role::CheckBox, "Checkout branch after reset");
    click(&mut h, Role::Button, "OK");
    close_message(&mut h);
    wait_idle(&mut h, "the checkout", || head_branch(&dir) == "behind");
    assert_eq!(commit_of(&dir, "behind"), main);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_deleted_on_one_side_is_deleted_or_kept_without_a_needless_question() {
    let dir = make_commit_repo("op-modify-delete");
    run(&dir, &["checkout", "-q", "-b", "other"]);
    commit_file(&dir, "gone.txt", "changed\n", "Theirs keeps");
    commit_file(&dir, "a.txt", "theirs\ntwo\nthree\n", "Theirs edits");
    run(&dir, &["checkout", "-q", "main"]);
    run(&dir, &["rm", "-q", "gone.txt"]);
    run(&dir, &["rm", "-q", "a.txt"]);
    run(&dir, &["commit", "-q", "-m", "Ours deletes"]);
    run_conflicting(&dir, &["merge", "other"]);
    let mut h = open_ops(&dir);
    click(&mut h, Role::Button, "Resolve...");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    h.get_by_label("ours (main): deleted");
    // The file is the one git left there: it is deleted, or kept, without a question.
    click(&mut h, Role::Button, "Delete file");
    wait_for(&mut h, "one file left", |h| {
        !has(h, Role::ListItem, "a.txt")
    });
    h.run();
    assert!(!dir.join("a.txt").exists());
    click(&mut h, Role::Button, "Keep modified, theirs (other)");
    label_with(&mut h, "All merge conflicts are resolved, you can commit.");
    assert_eq!(read_file_of(&dir, "gone.txt"), "changed\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

// Stashes and tags.

/// The messages of the stash list, newest first.
fn stashes(dir: &Path) -> Vec<String> {
    run(dir, &["stash", "list", "--format=%gs"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn text_of(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap()
}

fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

/// Pick `item` in the Commands menu of the menu bar.
fn command_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Commands");
    click(h, Role::MenuItem, item);
}

/// Pick `item` in the menu of the toolbar's stash button.
fn stash_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Stash options");
    click(h, Role::MenuItem, item);
}

fn wait_stashes(h: &mut Harness<'_, GitExtApp>, dir: &Path, count: usize) {
    let what = format!("{count} stashes");
    wait_for(h, &what, |h| {
        !h.state().is_stash_busy() && stashes(dir).len() == count
    });
}

/// Wait for a message box, check that it says `part` and close it.
fn expect_message(h: &mut Harness<'_, GitExtApp>, part: &str) {
    wait_until(h, part, |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(text.contains(part), "{text}");
    click(h, Role::Button, "OK");
    settle(h);
}

/// A file of the Stash window's list.
fn stash_file(h: &mut Harness<'_, GitExtApp>, name: &str) {
    wait_for(h, name, |h| {
        h.query_by_role_and_label(Role::List, "Files")
            .is_some_and(|list| {
                list.query_all_by_role_and_label(Role::ListItem, name)
                    .next()
                    .is_some()
            })
    });
    h.get_by_role_and_label(Role::List, "Files")
        .get_by_role_and_label(Role::ListItem, name)
        .click();
    h.step();
    h.step();
}

/// Click a button of the Stash window once it is enabled.
fn stash_button(h: &mut Harness<'_, GitExtApp>, label: &str) {
    wait_for(h, label, |h| {
        has(h, Role::Button, label) && !button_disabled(h, label)
    });
    click(h, Role::Button, label);
}

/// The repository of [`make_commit_repo`] with `a.txt` changed and an untracked `new.txt`.
fn make_stash_repo(name: &str) -> (PathBuf, PathBuf) {
    let dir = make_commit_repo(name);
    write(&dir, "a.txt", "changed\n");
    write(&dir, "new.txt", "new\n");
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    (dir, conf)
}

const BASE_A: &str = "one\ntwo\nthree\n";

#[test]
fn the_toolbar_and_the_hotkeys_stash_pop_and_apply() {
    let (dir, conf) = make_stash_repo("st-toolbar");
    let mut h = open_configured(&conf, &dir);
    stash_menu(&mut h, "Stash");
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert!(
        dir.join("new.txt").exists(),
        "untracked files stay unless asked for"
    );

    stash_menu(&mut h, "Stash apply latest");
    wait_for(&mut h, "the stash applied", |_| {
        text_of(&dir, "a.txt") == "changed\n"
    });
    wait_stashes(&mut h, &dir, 1);

    run(&dir, &["checkout", "-q", "--", "a.txt"]);
    stash_menu(&mut h, "Stash pop");
    wait_stashes(&mut h, &dir, 0);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    let alt = Modifiers::COMMAND | Modifiers::ALT;
    h.key_press_modifiers(alt, Key::ArrowUp);
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    h.key_press_modifiers(alt, Key::ArrowDown);
    wait_stashes(&mut h, &dir, 0);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // Only the index: what is not staged stays.
    run(&dir, &["add", "a.txt"]);
    write(&dir, "gone.txt", "kept\n");
    h.key_press_modifiers(alt | Modifiers::SHIFT, Key::ArrowUp);
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert_eq!(text_of(&dir, "gone.txt"), "kept\n");
    // None of these keys pushed or pulled.
    settle(&mut h);
    assert!(h.state().process_log().is_none() && h.state().message_text().is_none());

    stash_menu(&mut h, "Stash pop");
    wait_stashes(&mut h, &dir, 0);
    stash_menu(&mut h, "Stash pop");
    expect_message(&mut h, "There are no stashes.");
    run(&dir, &["checkout", "-q", "HEAD", "--", "."]);
    std::fs::remove_file(dir.join("new.txt")).unwrap();
    stash_menu(&mut h, "Stash");
    expect_message(&mut h, "No local changes");
    assert!(stashes(&dir).is_empty());

    // Escape leaves the menu without doing anything.
    write(&dir, "a.txt", "changed\n");
    click(&mut h, Role::Button, "Stash options");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(!has(&h, Role::MenuItem, "Stash pop"));
    assert!(stashes(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_stash_window_stashes_shows_applies_and_drops() {
    let (dir, conf) = make_stash_repo("st-window");
    let mut h = open_configured(&conf, &dir);
    command_menu(&mut h, "Manage stashes...");
    wait_for_label(&mut h, Role::Button, "Stash all changes");
    assert_eq!(h.state().window_titles(), ["Stash"]);
    stash_file(&mut h, "new.txt");
    wait_for(&mut h, "the new file's patch", |h| {
        diff_line(h, "+new").is_some()
    });
    click(&mut h, Role::CheckBox, "Include untracked files");
    stash_button(&mut h, "Stash all changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    let saved = std::fs::read_to_string(conf.join("stash.txt")).unwrap();
    assert!(saved.contains("include_untracked=yes"), "{saved}");

    // The stash, its tracked and its untracked file.
    wait_for_label(&mut h, Role::ComboBox, "Show:");
    let item = format!("@{{0}}: {}", stashes(&dir)[0]);
    click(&mut h, Role::ComboBox, "Show:");
    h.get_by_label(&item).click();
    settle(&mut h);
    stash_file(&mut h, "a.txt");
    wait_for(&mut h, "the tracked file's patch", |h| {
        diff_line(h, "+changed").is_some()
    });
    stash_file(&mut h, "new.txt");
    wait_for(&mut h, "the untracked file's patch", |h| {
        diff_line(h, "+new").is_some()
    });

    stash_button(&mut h, "Apply Selected Stash");
    wait_for(&mut h, "the stash applied", |_| {
        dir.join("new.txt").exists()
    });
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // Back on the working directory: show the stash again and drop it.
    wait_for(&mut h, "the working directory", |h| {
        has(h, Role::Button, "Drop Selected Stash") && button_disabled(h, "Drop Selected Stash")
    });
    click(&mut h, Role::ComboBox, "Show:");
    h.get_by_label(&item).click();
    settle(&mut h);
    stash_button(&mut h, "Drop Selected Stash");
    wait_for_label(&mut h, Role::Button, "No");
    click(&mut h, Role::Button, "No");
    settle(&mut h);
    assert_eq!(stashes(&dir).len(), 1, "No keeps the stash");
    stash_button(&mut h, "Drop Selected Stash");
    wait_for_label(&mut h, Role::Button, "No");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert_eq!(stashes(&dir).len(), 1, "Escape keeps the stash");
    assert_eq!(h.state().window_titles(), ["Stash"], "the window stays");
    stash_button(&mut h, "Drop Selected Stash");
    click(&mut h, Role::Button, "Yes");
    wait_stashes(&mut h, &dir, 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn selected_and_staged_files_are_stashed_from_the_window() {
    let (dir, conf) = make_stash_repo("st-selected");
    write(&dir, "gone.txt", "changed too\n");
    write(&dir, "other.txt", "other\n");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    // An untracked file alone; the other one stays.
    stash_file(&mut h, "new.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "other.txt"), "other\n");
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    stash_file(&mut h, "a.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 2);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert_eq!(text_of(&dir, "gone.txt"), "changed too\n");

    run(&dir, &["add", "gone.txt"]);
    write(&dir, "a.txt", "not staged\n");
    h.state_mut().reload_windows();
    // Typed while the window is still reading, under load the text can get lost.
    wait_for(&mut h, "the staged file to be read", |h| {
        !button_disabled(h, "Stash staged changes")
    });
    h.run();
    replace_text_in_window_message(&mut h, "only the index");
    stash_button(&mut h, "Stash staged changes");
    wait_stashes(&mut h, &dir, 3);
    assert_eq!(text_of(&dir, "gone.txt"), "bye\n");
    assert_eq!(text_of(&dir, "a.txt"), "not staged\n");
    assert!(stashes(&dir)[0].ends_with("only the index"));
    let _ = std::fs::remove_dir_all(dir);
}

fn replace_text_in_window_message(h: &mut Harness<'_, GitExtApp>, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, "Message:");
    h.get_by_role_and_label(Role::MultilineTextInput, "Message:")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Message:")
        .type_text(text);
    h.run();
}

/// Show the stashes of the side panel and give the label of the newest.
fn show_stash_nodes(h: &mut Harness<'_, GitExtApp>, dir: &Path) -> String {
    let label = format!("@{{0}}: {}", stashes(dir)[0]);
    double_click(h, (Role::TreeItem, "Stashes"));
    wait_for_label(h, Role::TreeItem, &label);
    label
}

/// `a.txt` is changed in a stash and, differently, in the commit on top of it.
fn make_stash_clash(name: &str) -> (PathBuf, PathBuf) {
    let (dir, conf) = make_stash_repo(name);
    run(&dir, &["stash", "push", "-q"]);
    write(&dir, "a.txt", "committed\n");
    run(&dir, &["commit", "-q", "-am", "Conflicting"]);
    (dir, conf)
}

/// The question after a stash ran into conflicts in `a.txt`.
fn expect_stash_conflicts(h: &mut Harness<'_, GitExtApp>) {
    let text = label_with(h, "Solve the merge conflicts now?");
    assert!(text.contains("a.txt") && text.contains("kept"), "{text}");
}

#[test]
fn the_conflicts_of_a_pop_are_solved_in_the_dialog_and_the_stash_stays() {
    let (dir, conf) = make_stash_clash("st-conflict");
    let mut h = open_configured(&conf, &dir);
    stash_menu(&mut h, "Stash pop");
    expect_stash_conflicts(&mut h);
    assert_eq!(stashes(&dir).len(), 1);
    assert!(text_of(&dir, "a.txt").contains("<<<<<<<"));
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the conflicts dialog", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_some()
    });
    // Nothing of the stash starts while it is up.
    h.key_press_modifiers(Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp);
    h.step();
    assert!(!h.state().is_stash_busy());
    h.get_by_label_contains("Choose theirs").click();
    wait_for(&mut h, "the question whether to commit", |h| {
        has(h, Role::Button, "No")
    });
    click(&mut h, Role::Button, "No");
    settle(&mut h);
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    assert_eq!(stashes(&dir).len(), 1, "the stash is kept");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_conflicts_of_an_apply_in_the_stash_window_are_solved_there() {
    let (dir, conf) = make_stash_clash("st-window-conflict");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_button(&mut h, "Apply Selected Stash");
    expect_stash_conflicts(&mut h);
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the conflicts dialog", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_some()
    });
    assert_eq!(h.state().window_titles(), ["Stash"]);
    h.get_by_label_contains("Choose theirs").click();
    // As GE's Stash form: no question whether to commit, the dialog just goes.
    wait_for(&mut h, "the conflicts dialog gone", |h| {
        h.query_all_by_label_contains("Choose theirs")
            .next()
            .is_none()
    });
    settle(&mut h);
    assert_eq!(run(&dir, &["ls-files", "-u"]), "");
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    assert_eq!(stashes(&dir).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_typed_stash_message_is_there_again_after_closing_the_window() {
    let (dir, conf) = make_stash_repo("st-draft");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    replace_text_in_window_message(&mut h, "half typed");
    close_stash_window(&mut h);
    // With a stash the window would open on it, and show its message instead.
    run(&dir, &["stash", "push", "-q"]);
    click(&mut h, Role::Button, "Manage stashes");
    wait_for(&mut h, "the message", |h| {
        h.query_by_role_and_label(Role::MultilineTextInput, "Message:")
            .is_some_and(|n| n.accesskit_node().value().as_deref() == Some("half typed"))
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_side_panel_applies_pops_opens_and_drops_stashes() {
    let (dir, conf) = make_stash_repo("st-tree");
    run(&dir, &["stash", "push", "-q", "-m", "first"]);
    let mut h = open_configured(&conf, &dir);
    let label = show_stash_nodes(&mut h, &dir);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Apply stash");
    wait_for(&mut h, "the stash applied", |_| {
        text_of(&dir, "a.txt") == "changed\n"
    });
    wait_stashes(&mut h, &dir, 1);
    run(&dir, &["checkout", "-q", "--", "a.txt"]);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Pop stash");
    wait_stashes(&mut h, &dir, 0);
    wait_for(&mut h, "the node gone", |h| !has(h, Role::TreeItem, &label));

    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Stash");
    wait_stashes(&mut h, &dir, 1);
    let label = format!("@{{0}}: {}", stashes(&dir)[0]);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Open stash");
    wait_for(&mut h, "the window on the stash", |h| {
        h.state().window_titles() == ["Stash"]
            && has(h, Role::Button, "Drop Selected Stash")
            && !button_disabled(h, "Drop Selected Stash")
    });
    h.key_press(Key::Escape);
    wait_for(&mut h, "the window closed", |h| {
        h.state().window_titles().is_empty()
    });

    pick_from_menu(&mut h, Role::TreeItem, &label, "Drop stash...");
    click(&mut h, Role::CheckBox, "Don't show again");
    click(&mut h, Role::Button, "Yes");
    wait_stashes(&mut h, &dir, 0);
    let saved = std::fs::read_to_string(conf.join("stash.txt")).unwrap();
    assert!(saved.contains("drop_without_asking=yes"), "{saved}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_stash_list_that_changed_meanwhile_is_read_again_and_nothing_is_dropped() {
    let (dir, conf) = make_stash_repo("st-changed");
    run(&dir, &["stash", "push", "-q", "-m", "first"]);
    let mut h = open_configured(&conf, &dir);
    let label = show_stash_nodes(&mut h, &dir);
    pick_from_menu(&mut h, Role::TreeItem, &label, "Drop stash...");
    wait_for_label(&mut h, Role::Button, "Yes");
    write(&dir, "a.txt", "behind your back\n");
    run(&dir, &["stash", "push", "-q", "-m", "second"]);
    click(&mut h, Role::Button, "Yes");
    expect_message(&mut h, "list changed");
    assert_eq!(stashes(&dir).len(), 2);
    let newest = format!("@{{0}}: {}", stashes(&dir)[0]);
    wait_for_label(&mut h, Role::TreeItem, &newest);

    // The same in the window, for a pop-like action there.
    pick_from_menu(&mut h, Role::TreeItem, &newest, "Open stash");
    wait_for(&mut h, "the window", |h| {
        has(h, Role::Button, "Apply Selected Stash") && !button_disabled(h, "Apply Selected Stash")
    });
    write(&dir, "a.txt", "once more\n");
    run(&dir, &["stash", "push", "-q", "-m", "third"]);
    click(&mut h, Role::Button, "Apply Selected Stash");
    wait_for_label(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the report", |h| {
        h.query_all_by_label_contains("list changed")
            .next()
            .is_some()
    });
    click(&mut h, Role::Button, "OK");
    assert_eq!(text_of(&dir, "a.txt"), BASE_A, "nothing was applied");
    let _ = std::fs::remove_dir_all(dir);
}

fn tags(dir: &Path) -> Vec<String> {
    run(dir, &["tag", "--list"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn origin_of(dir: &Path) -> PathBuf {
    PathBuf::from(run(dir, &["remote", "get-url", "origin"]).trim())
}

/// Right click `subject` in the grid and open "Create new tag here...".
fn create_tag_here(h: &mut Harness<'_, GitExtApp>, subject: &str) {
    settle(h);
    right_click(h, (Role::ListItem, subject));
    click(h, Role::MenuItem, "Create new tag here...");
    wait_for_label(h, Role::TextInput, "Tag name");
}

#[test]
fn the_bar_wraps_its_buttons_in_a_narrow_window_and_leaves_the_selected_row_in_view() {
    let dir = make_clash_repo("op-bar-narrow");
    for i in 0..12 {
        commit_file(&dir, "more.txt", &format!("{i}\n"), &format!("More {i}"));
    }
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(600.0, 640.0));
    h.run();
    let rect = |h: &Harness<'_, GitExtApp>, role, label: &str| {
        h.get_by_role_and_label(role, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    // The lowest row that is wholly in the grid, above the tabs.
    let tabs = h
        .get_by_label("File tree")
        .accesskit_node()
        .bounding_box()
        .unwrap()
        .y0;
    let subject = (0..12)
        .rev()
        .map(|i| format!("More {i}"))
        .take_while(|label| {
            h.query_by_role_and_label(Role::ListItem, label)
                .and_then(|node| node.accesskit_node().bounding_box())
                .is_some_and(|row| row.y1 <= tabs)
        })
        .last()
        .unwrap();
    click(&mut h, Role::ListItem, &subject);
    h.run();
    run_conflicting(&dir, &["merge", "other"]);
    h.state_mut().reload_windows();
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::Button, "Abort");
    // The button comes from the status: the rows are read again beside it.
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    let row = rect(&h, Role::ListItem, &subject);
    let tabs = h
        .get_by_label("File tree")
        .accesskit_node()
        .bounding_box()
        .unwrap()
        .y0;
    assert!(row.y1 <= tabs, "{row:?} {tabs}");
    let headline = rect(
        &h,
        Role::Label,
        "Merge is currently in progress with merge conflicts.",
    );
    let abort = rect(&h, Role::Button, "Abort");
    assert!(abort.y0 >= headline.y1, "{headline:?} {abort:?}");
    assert!(abort.x1 <= 600.0, "{abort:?}");
}

#[test]
fn a_menu_higher_than_the_window_leaves_the_menu_bar_free() {
    let dir = make_commit_repo("menu-high");
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    h.run();
    let bar = h
        .get_by_role_and_label(Role::Button, "Commands")
        .accesskit_node()
        .bounding_box()
        .unwrap();
    let top = h
        .query_all_by_role(Role::MenuItem)
        .filter_map(|n| n.accesskit_node().bounding_box())
        .map(|r| r.y0)
        .fold(f64::MAX, f64::min);
    assert!(top >= bar.y1, "{top} {bar:?}");
}

#[test]
fn a_menu_scrolls_to_the_entry_the_keys_highlight() {
    let dir = make_commit_repo("menu-keys");
    let mut h = open_ops(&dir);
    h.set_size(Vec2::new(923.0, 420.0));
    h.run();
    click(&mut h, Role::Button, "Commands");
    h.run();
    let focused = |h: &Harness<'_, GitExtApp>| {
        h.query_all_by_role(Role::MenuItem)
            .map(|n| n.accesskit_node())
            .find(|n| n.is_focused())
            .map(|n| (n.label().unwrap_or_default(), n.bounding_box().unwrap()))
    };
    let mut seen = Vec::new();
    for way in [Key::ArrowDown, Key::ArrowUp] {
        for _ in 0..30 {
            key(&mut h, way);
            if let Some((label, rect)) = focused(&h) {
                assert!(rect.y0 >= 23.0 && rect.y1 <= 420.0, "{label}: {rect:?}");
                seen.push(label);
            }
        }
    }
    seen.sort();
    seen.dedup();
    let enabled = h
        .query_all_by_role(Role::MenuItem)
        .filter(|n| !n.accesskit_node().is_disabled())
        .count();
    assert_eq!(seen.len(), enabled, "{seen:?}");
}

#[test]
fn a_click_beside_a_dialog_leaves_it_and_what_was_typed() {
    let dir = make_topic_repo("op-click-beside");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Create new tag here...");
    replace_text(&mut h, "Tag name", "typed");
    let aside = egui::pos2(5.0, 300.0);
    h.drag_at(aside);
    h.step();
    h.drop_at(aside);
    h.run();
    assert_eq!(value_of(&h, "Tag name"), "typed");
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Tag name"));
}

/// The right edge of that button.
fn caption_right(h: &Harness<'_, GitExtApp>) -> f64 {
    h.query_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap().x1)
        .max_by(f64::total_cmp)
        .unwrap()
}

/// The top edge of the dialog with the close button in its caption.
fn caption_top(h: &Harness<'_, GitExtApp>) -> f64 {
    h.query_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap().y0)
        .min_by(f64::total_cmp)
        .unwrap()
}

#[test]
fn a_dialog_that_grows_keeps_its_top_edge() {
    let dir = make_topic_repo("op-steady");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Merge into current branch...");
    wait_for_label(&mut h, Role::CheckBox, "Show advanced options");
    h.run();
    let top = caption_top(&h);
    click(&mut h, Role::CheckBox, "Show advanced options");
    h.run();
    assert!(
        (caption_top(&h) - top).abs() < 1.0,
        "{top} {}",
        caption_top(&h)
    );
    key(&mut h, Key::Escape);

    open_remotes_dialog(&mut h);
    h.run();
    let (top, right) = (caption_top(&h), caption_right(&h));
    click(
        &mut h,
        Role::Button,
        "Default pull behavior (fetch & merge)",
    );
    h.run();
    assert_eq!(caption_right(&h), right, "the width");
    assert!(
        (caption_top(&h) - top).abs() < 1.0,
        "{top} {}",
        caption_top(&h)
    );
}

/// Whether the widget has the keyboard.
fn focused(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_focused()
}

/// The text a combo box without a text field shows.
fn shown_in(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::ComboBox, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

#[test]
fn a_combo_box_without_a_text_field_is_used_with_the_keys() {
    let dir = make_topic_repo("op-drop-down");
    let mut h = open_ops(&dir);
    pick_on_row(&mut h, "Topic file", "Create new tag here...");
    wait_for_label(&mut h, Role::ComboBox, "Type of tag");
    h.run();
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");
    h.get_by_role_and_label(Role::ComboBox, "Type of tag")
        .focus();
    h.run();
    key(&mut h, Key::ArrowDown);
    assert_eq!(shown_in(&h, "Type of tag"), "Annotated tag");
    key(&mut h, Key::ArrowUp);
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");

    // Enter opens the list; Escape leaves the choice and the dialog, Enter takes it.
    key(&mut h, Key::Enter);
    assert!(has(&h, Role::ListBoxOption, "Annotated tag"));
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::ListBoxOption, "Annotated tag"));
    assert_eq!(shown_in(&h, "Type of tag"), "Lightweight tag");
    key(&mut h, Key::Enter);
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Enter);
    assert!(!has(&h, Role::ListBoxOption, "Annotated tag"));
    assert_eq!(shown_in(&h, "Type of tag"), "Annotated tag");
}

fn pick_tag_kind(h: &mut Harness<'_, GitExtApp>, kind: &str) {
    click(h, Role::ComboBox, "Type of tag");
    h.get_by_label(kind).click();
    settle(h);
}

fn submit_tag(h: &mut Harness<'_, GitExtApp>, done: impl Fn() -> bool) {
    wait_for(h, "an enabled button", |h| {
        !button_disabled(h, "Create tag")
    });
    click(h, Role::Button, "Create tag");
    wait_for(h, "the tag", |h| !h.state().is_tag_busy() && done());
    wait_for(h, "the dialog closed", |h| {
        !has(h, Role::TextInput, "Tag name")
    });
}

#[test]
fn tags_of_each_kind_are_created_checked_moved_and_pushed() {
    let (mut h, dir) = open_branch_fixture("tag-create");
    let license = commit_hex(&dir, "Add license");

    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "bad name");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("is not valid tag name")
            .next()
            .is_some()
            && button_disabled(h, "Create tag")
    });
    replace_text(&mut h, "Tag name", "v1.0");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("already exists")
            .next()
            .is_some()
    });
    // "Force" allows the name of a tag that is there.
    click(&mut h, Role::CheckBox, "Force");
    wait_for(&mut h, "an enabled button", |h| {
        !button_disabled(h, "Create tag")
    });
    click(&mut h, Role::CheckBox, "Force");
    replace_text(&mut h, "Tag name", "light");
    submit_tag(&mut h, || tags(&dir).contains(&"light".to_owned()));
    assert_eq!(run(&dir, &["cat-file", "-t", "light"]).trim(), "commit");
    assert_eq!(run(&dir, &["rev-parse", "light"]).trim(), license.trim());

    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "noted");
    pick_tag_kind(&mut h, "Annotated tag");
    h.get_by_role_and_label(Role::MultilineTextInput, "Message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Message")
        .type_text("A note on it");
    h.run();
    submit_tag(&mut h, || tags(&dir).contains(&"noted".to_owned()));
    let object = run(&dir, &["cat-file", "tag", "noted"]);
    assert!(object.contains("A note on it"), "{object}");

    // Signed, with an SSH key, the configured one and a named one.
    let key = dir.join(".git/test-key");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(made.success());
    let key = key.to_str().unwrap().to_owned();
    run(&dir, &["config", "gpg.format", "ssh"]);
    run(&dir, &["config", "user.signingkey", &key]);
    let signed = |tag: &str| run(&dir, &["cat-file", "tag", tag]).contains("BEGIN SSH SIGNATURE");
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "signed");
    pick_tag_kind(&mut h, "Sign with default GPG");
    submit_tag(&mut h, || tags(&dir).contains(&"signed".to_owned()));
    assert!(signed("signed"));
    run(&dir, &["config", "--unset", "user.signingkey"]);
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "signed-with");
    pick_tag_kind(&mut h, "Sign with specific GPG");
    replace_text(&mut h, "Specific Key Id", &key);
    submit_tag(&mut h, || tags(&dir).contains(&"signed-with".to_owned()));
    assert!(signed("signed-with"));

    // A revision the history does not name is left to git.
    create_tag_here(&mut h, "Add license");
    replace_text(&mut h, "Tag name", "parent");
    replace_text(&mut h, "Create tag at this revision", "main~1");
    submit_tag(&mut h, || tags(&dir).contains(&"parent".to_owned()));
    assert_eq!(
        run(&dir, &["rev-parse", "parent"]),
        run(&dir, &["rev-parse", "main~1"])
    );

    // Move a tag and push it.
    let other = commit_hex(&dir, "Add lines");
    create_tag_here(&mut h, "Add lines");
    replace_text(&mut h, "Tag name", "light");
    click(&mut h, Role::CheckBox, "Force");
    click(&mut h, Role::CheckBox, "Push tag to 'origin'");
    let origin = origin_of(&dir);
    submit_tag(&mut h, || {
        run(&origin, &["tag", "--list", "light"]).trim() == "light"
    });
    assert_eq!(run(&origin, &["rev-parse", "light"]).trim(), other.trim());
    wait_for(&mut h, "the process window closed", |h| {
        h.state().process_log().is_none()
    });

    // Ctrl+T and the Commands menu open the same dialog; Escape does nothing.
    let before = tags(&dir);
    h.key_press_modifiers(Modifiers::COMMAND, Key::T);
    replace_text(&mut h, "Tag name", "never");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(!has(&h, Role::TextInput, "Tag name"));
    command_menu(&mut h, "Create tag...");
    wait_for_label(&mut h, Role::TextInput, "Tag name");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert_eq!(tags(&dir), before);
    clean_up("tag-create", dir);
}

#[test]
fn tags_are_shown_pushed_and_deleted_from_the_side_panel_and_menus() {
    let (mut h, dir) = open_branch_fixture("tag-tree");
    let origin = origin_of(&dir);
    let tag = "refs/tags/v1.0";

    // The message of an annotated tag is below its commit's.
    click(&mut h, Role::TreeItem, tag);
    wait_for(&mut h, "the tag's message", |h| {
        h.query_all_by_label("v1.0: Release 1.0").next().is_some()
    });
    pick_from_menu(&mut h, Role::TreeItem, tag, "Show tag details...");
    wait_for(&mut h, "the details", |h| {
        h.query_all_by_label_contains("Commit:").next().is_some()
    });
    assert!(
        h.query_all_by_label_contains("Release 1.0")
            .next()
            .is_some()
    );
    h.run();
    // The other "Close" is the cross in the caption.
    assert!(
        h.query_all_by_role_and_label(Role::Button, "Close")
            .any(|n| n.accesskit_node().is_focused())
    );
    h.key_press(Key::Escape);
    settle(&mut h);
    pick_from_menu(&mut h, Role::TreeItem, tag, "Checkout tag revision...");
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.key_press(Key::Escape);
    settle(&mut h);
    pick_from_menu(&mut h, Role::TreeItem, tag, "Create branch...");
    wait_for_label(&mut h, Role::TextInput, "Branch name");
    h.key_press(Key::Escape);
    settle(&mut h);

    for (item, button) in [
        ("Merge into current branch...", "Merge"),
        ("Reset current branch to here...", "OK"),
    ] {
        pick_from_menu(&mut h, Role::TreeItem, tag, item);
        wait_for_label(&mut h, Role::Button, button);
        h.key_press(Key::Escape);
        settle(&mut h);
        assert!(!has(&h, Role::Button, button), "{item}");
    }

    pick_from_menu(&mut h, Role::TreeItem, tag, "Push tag...");
    wait_for_label(&mut h, Role::ComboBox, "Remote");
    h.run();
    assert!(focused(&h, Role::ComboBox, "Remote"));
    key(&mut h, Key::Enter);
    wait_for(&mut h, "the pushed tag", |h| {
        !h.state().is_tag_busy() && run(&origin, &["tag", "--list"]).contains("v1.0")
    });
    wait_for(&mut h, "the process window closed", |h| {
        h.state().process_log().is_none()
    });

    // Escape leaves it alone.
    click(&mut h, Role::TreeItem, tag);
    h.key_press(Key::Delete);
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    assert_eq!(value_of(&h, "Select tags"), "v1.0");
    h.key_press(Key::Escape);
    settle(&mut h);
    assert!(tags(&dir).contains(&"v1.0".to_owned()));

    pick_from_menu(&mut h, Role::TreeItem, tag, "Delete tag...");
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    click(
        &mut h,
        Role::CheckBox,
        "Delete tag also from the following remote:",
    );
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the tag gone on both sides", |h| {
        !h.state().is_tag_busy()
            && !tags(&dir).contains(&"v1.0".to_owned())
            && run(&origin, &["tag", "--list"]).trim().is_empty()
    });
    wait_for(&mut h, "the node gone", |h| !has(h, Role::TreeItem, tag));

    // Several at once, from the Commands menu; an unknown name is refused.
    run(&dir, &["tag", "one"]);
    run(&dir, &["tag", "two"]);
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "refs/tags/two");
    command_menu(&mut h, "Delete tag...");
    replace_text(&mut h, "Select tags", "one nope");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the refusal", |h| {
        h.query_all_by_label_contains("is not a tag")
            .next()
            .is_some()
    });
    replace_text(&mut h, "Select tags", "one two");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "both gone", |h| {
        !h.state().is_tag_busy() && tags(&dir) == ["v0.1"]
    });
    clean_up("tag-tree", dir);
}

#[test]
fn the_other_menus_reach_stashes_and_tags() {
    let (dir, conf) = make_stash_repo("st-menus");
    run(&dir, &["stash", "push", "-q", "-m", "older"]);
    write(&dir, "a.txt", "newer\n");
    run(&dir, &["stash", "push", "-q", "-m", "newer"]);
    write(&dir, "a.txt", "now\n");
    write(&conf, "stash.txt", "show_count=yes\n");
    let mut h = open_configured(&conf, &dir);

    // "Create a stash..." opens on the working directory, "Manage stashes..." on the newest.
    stash_menu(&mut h, "Create a stash...");
    wait_for(&mut h, "the working directory", |h| {
        has(h, Role::Button, "Stash all changes")
            && !button_disabled(h, "Stash all changes")
            && button_disabled(h, "Apply Selected Stash")
    });
    close_stash_window(&mut h);
    stash_menu(&mut h, "Manage stashes...");
    let applies = |h: &Harness<'_, GitExtApp>| !button_disabled(h, "Apply Selected Stash");
    wait_for(&mut h, "the newest stash", applies);
    // Ctrl+P and Ctrl+N walk the list: one older, then back past the newest.
    let subject = stashes(&dir)[1].clone();
    let older = format!("@{{1}}: {subject}");
    h.key_press_modifiers(Modifiers::COMMAND, Key::P);
    wait_for(&mut h, "the older stash", |h| {
        h.query_all_by_value(&older).next().is_some()
    });
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    wait_for(&mut h, "the working directory", |h| !applies(h));
    close_stash_window(&mut h);

    double_click(&mut h, (Role::TreeItem, "Stashes"));
    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Manage stashes...");
    wait_for(&mut h, "the window", |h| {
        h.state().window_titles() == ["Stash"]
    });
    wait_for_label(&mut h, Role::Button, "Stash all changes");
    close_stash_window(&mut h);
    run(&dir, &["add", "a.txt"]);
    pick_from_menu(&mut h, Role::TreeItem, "Stashes", "Stash staged");
    wait_stashes(&mut h, &dir, 3);

    write(&dir, "a.txt", "from the grid\n");
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::ListItem, WORK_TREE_ROW);
    pick_from_menu(&mut h, Role::ListItem, WORK_TREE_ROW, "Stash");
    wait_stashes(&mut h, &dir, 4);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);

    // The grid menu offers to delete the tags of its commit.
    run(&dir, &["tag", "here"]);
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "refs/tags/here");
    settle(&mut h);
    right_click(&mut h, (Role::ListItem, "Base"));
    pick_from_submenu(&mut h, "Delete tag...", "here");
    wait_for_label(&mut h, Role::TextInput, "Select tags");
    assert_eq!(value_of(&h, "Select tags"), "here");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the tag gone", |h| {
        !h.state().is_tag_busy() && tags(&dir).is_empty()
    });
    let _ = std::fs::remove_dir_all(dir);
}

fn close_stash_window(h: &mut Harness<'_, GitExtApp>) {
    h.key_press(Key::Escape);
    wait_for(h, "the window closed", |h| {
        h.state().window_titles().is_empty()
    });
    settle(h);
}

/// A value of the git configuration, empty if it is not set.
fn config_of(dir: &Path, key: &str) -> String {
    run(dir, &["config", "--default", "", "--get", key])
        .trim()
        .to_owned()
}

/// A bare repository holding `main` of `dir`, to add as a remote.
fn bare_copy(dir: &Path, name: &str) -> PathBuf {
    let bare = temp_dir(&format!("{name}-origin"));
    run(&bare, &["init", "-q", "--bare", "-b", "main"]);
    run(dir, &["push", "-q", bare.to_str().unwrap(), "main"]);
    bare
}

fn repository_menu_pick(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Repository");
    click(h, Role::MenuItem, item);
}

/// Wait until no command of the remotes and worktree dialogs runs.
fn manage_settle(h: &mut Harness<'_, GitExtApp>) {
    wait_until(h, "the command to end", |app| !app.is_manage_busy());
    settle(h);
}

fn open_remotes_dialog(h: &mut Harness<'_, GitExtApp>) {
    repository_menu_pick(h, "Remote repositories...");
    wait_for_label(h, Role::Button, "Save changes");
    manage_settle(h);
}

/// Click the button named `label` that can be clicked: a question repeats the names of the
/// buttons of the dialog under it.
fn click_enabled(h: &mut Harness<'_, GitExtApp>, label: &str) {
    let enabled = |h: &Harness<'_, GitExtApp>| {
        h.query_all_by_role_and_label(Role::Button, label)
            .filter(|n| !n.accesskit_node().is_disabled())
            .count()
    };
    wait_for(h, label, |h| enabled(h) == 1);
    h.query_all_by_role_and_label(Role::Button, label)
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.step();
    h.step();
}

/// Escape, once what was opened has settled.
fn escape(h: &mut Harness<'_, GitExtApp>) {
    h.run();
    h.key_press(Key::Escape);
    h.step();
    h.step();
}

/// Whether anything outside a text field shows `part`.
fn shows_text(h: &Harness<'_, GitExtApp>, part: &str) -> bool {
    h.query_all(egui_kittest::kittest::by()).any(|n| {
        let node = n.accesskit_node();
        // A text field's content is in its runs.
        !matches!(node.role(), Role::TextInput | Role::TextRun)
            && [node.label(), node.value()]
                .into_iter()
                .flatten()
                .any(|text| text.contains(part))
    })
}

#[test]
fn remotes_are_added_edited_deactivated_and_removed_in_the_dialog() {
    let dir = make_commit_repo("rm-dialog");
    let source = bare_copy(&dir, "rm-dialog");
    let source = source.to_str().unwrap();
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    let mut h = open_configured(&conf, &dir);
    open_remotes_dialog(&mut h);
    assert!(button_disabled(&h, "Save changes"), "no name yet");
    assert!(focused(&h, Role::TextInput, "Name"));
    // Nothing else starts while the dialog is up.
    write(&dir, "a.txt", "changed\n");
    press(&mut h, Modifiers::COMMAND | Modifiers::ALT, Key::ArrowUp);
    assert!(!h.state().is_stash_busy() && stashes(&dir).is_empty());
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    // A new remote is fetched.
    replace_text(&mut h, "Name", "origin");
    replace_text(&mut h, "Url", source);
    key(&mut h, Key::Enter);
    wait_for(&mut h, "the fetch after adding", |_| {
        run(&dir, &["for-each-ref", "refs/remotes"]).contains("refs/remotes/origin/main")
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), source);

    replace_text(&mut h, "Name", "upstream");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the rename", |_| {
        config_of(&dir, "remote.upstream.url") == source
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), "");

    // A push URL of its own, and back to one URL.
    click(&mut h, Role::CheckBox, "Separate Push Url");
    replace_text(&mut h, "Push Url", "/nowhere/push.git");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the push URL", |_| {
        config_of(&dir, "remote.upstream.pushurl") == "/nowhere/push.git"
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.upstream.url"), source);
    click(&mut h, Role::CheckBox, "Separate Push Url");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "no push URL", |_| {
        config_of(&dir, "remote.upstream.pushurl").is_empty()
    });
    manage_settle(&mut h);

    click(&mut h, Role::Button, "Deactivate");
    wait_for(&mut h, "the remote inactive", |h| {
        config_of(&dir, "remote.upstream.url").is_empty() && has(h, Role::Button, "Activate")
    });
    manage_settle(&mut h);
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("upstream/main"));
    click(&mut h, Role::Button, "Activate");
    wait_for(&mut h, "the remote active", |_| {
        config_of(&dir, "remote.upstream.url") == source
    });
    manage_settle(&mut h);

    // Deleting is asked about; Escape keeps the remote.
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"upstream\"");
    escape(&mut h);
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.upstream.url"), source);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"upstream\"");
    click_enabled(&mut h, "Delete");
    wait_for(&mut h, "the remote gone", |_| {
        config_of(&dir, "remote.upstream.url").is_empty()
    });
    manage_settle(&mut h);
    assert_eq!(run(&dir, &["for-each-ref", "refs/remotes"]).trim(), "");
    escape(&mut h);
    wait_for(&mut h, "the dialog closed", |h| {
        !has(h, Role::Button, "Save changes")
    });
    clean_up("rm-dialog", dir);
}

#[test]
fn unsaved_remote_edits_are_asked_about_and_passwords_stay_out_of_messages() {
    let dir = make_commit_repo("rm-secret");
    let secret = "https://ada:hunter2@127.0.0.1:1/x.git";
    run(&dir, &["remote", "add", "origin", "/nowhere/origin.git"]);
    run(&dir, &["remote", "add", "secret", secret]);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let mut h = open_configured(&conf, &dir);
    open_remotes_dialog(&mut h);
    assert_eq!(value_of(&h, "Url"), "/nowhere/origin.git");

    replace_text(&mut h, "Url", "/nowhere/other.git");
    click(&mut h, Role::ListItem, "secret");
    label_with(&mut h, "Discard them?");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(value_of(&h, "Url"), "/nowhere/other.git");
    escape(&mut h);
    label_with(&mut h, "Discard them?");
    click(&mut h, Role::Button, "Cancel");
    assert_eq!(value_of(&h, "Url"), "/nowhere/other.git");
    click(&mut h, Role::ListItem, "secret");
    click(&mut h, Role::Button, "Discard changes");
    manage_settle(&mut h);
    assert_eq!(
        value_of(&h, "Url"),
        secret,
        "the field shows what is configured"
    );
    assert!(!shows_text(&h, "hunter2"));
    assert_eq!(config_of(&dir, "remote.origin.url"), "/nowhere/origin.git");

    // A failed add and a failed fetch say nothing of the password.
    click(&mut h, Role::Button, "New remote");
    h.run();
    assert!(focused(&h, Role::TextInput, "Name"));
    replace_text(&mut h, "Name", "bad..name");
    replace_text(&mut h, "Url", secret);
    click(&mut h, Role::Button, "Save changes");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!shows_text(&h, "hunter2"));
    click(&mut h, Role::Button, "OK");
    manage_settle(&mut h);
    replace_text(&mut h, "Name", "third");
    click(&mut h, Role::Button, "Save changes");
    wait_for(&mut h, "the fetch to fail", |h| {
        config_of(&dir, "remote.third.url") == secret
            && !h.state().is_manage_busy()
            && has(h, Role::Button, "OK")
    });
    let log = h.state().process_log().unwrap_or_default().to_owned();
    assert!(log.contains("127.0.0.1"), "{log}");
    assert!(!log.contains("hunter2"), "{log}");
    // The process window's text is among what is looked through.
    assert!(shows_text(&h, "127.0.0.1"));
    assert!(!shows_text(&h, "hunter2"));
    clean_up("rm-secret", dir);
}

#[test]
fn the_default_pull_tab_sets_the_upstream_of_a_branch() {
    let (mut h, dir) = open_branch_fixture("rm-upstream");
    open_remotes_dialog(&mut h);
    click(
        &mut h,
        Role::Button,
        "Default pull behavior (fetch & merge)",
    );
    click(&mut h, Role::ListItem, "unmerged, , ");
    assert!(button_disabled(&h, "Save"));
    click(&mut h, Role::Button, "Remote repository list");
    click(&mut h, Role::ListBoxOption, "origin");
    click(&mut h, Role::Button, "Remote branches");
    click(&mut h, Role::ListBoxOption, "main");
    assert_eq!(
        config_of(&dir, "branch.unmerged.remote"),
        "",
        "not yet saved"
    );
    click(&mut h, Role::Button, "Save");
    wait_for(&mut h, "the upstream", |_| {
        config_of(&dir, "branch.unmerged.merge") == "refs/heads/main"
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "branch.unmerged.remote"), "origin");
    assert!(button_disabled(&h, "Save"));
    clean_up("rm-upstream", dir);
}

#[test]
fn the_menus_of_the_side_panel_manage_fetch_and_toggle_remotes() {
    let (mut h, dir) = open_branch_fixture("rm-tree");
    let origin = config_of(&dir, "remote.origin.url");
    let other = Other::new("rm-tree");
    other.push("news.txt", "n\n", "Remote news");

    pick_from_menu(&mut h, Role::TreeItem, "Remotes", "Manage...");
    wait_for_label(&mut h, Role::Button, "Save changes");
    escape(&mut h);
    manage_settle(&mut h);

    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch");
    wait_for(&mut h, "the fetch", |_| {
        run(&dir, &["log", "-1", "--format=%s", "origin/main"]).trim() == "Remote news"
    });
    manage_settle(&mut h);

    run(&dir, &["update-ref", "refs/remotes/origin/stale", "HEAD"]);
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch and prune");
    label_with(&mut h, "prune the branches of 'origin'");
    escape(&mut h);
    manage_settle(&mut h);
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/stale"));
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Fetch and prune");
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the prune", |_| {
        !run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/stale")
    });
    manage_settle(&mut h);

    pick_from_menu(&mut h, Role::TreeItem, "origin", "Deactivate");
    wait_for(&mut h, "the folder of inactive remotes", |h| {
        has(h, Role::TreeItem, "Inactive")
    });
    manage_settle(&mut h);
    assert_eq!(config_of(&dir, "remote.origin.url"), "");
    assert!(run(&dir, &["for-each-ref", "refs/remotes"]).contains("origin/main"));
    pick_from_menu(&mut h, Role::TreeItem, "origin", "Activate");
    wait_for(&mut h, "the remote active", |h| {
        config_of(&dir, "remote.origin.url") == origin && !has(h, Role::TreeItem, "Inactive")
    });
    manage_settle(&mut h);

    double_click(&mut h, (Role::TreeItem, "origin"));
    wait_for_label(&mut h, Role::Button, "Save changes");
    clean_up("rm-tree", dir);
}

#[test]
fn manage_remotes_in_the_push_dialog_comes_back_to_it() {
    let (mut h, dir) = open_branch_fixture("rm-from-push");
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Button, "Manage remotes");
    wait_for_label(&mut h, Role::Button, "Save changes");
    manage_settle(&mut h);
    assert_eq!(value_of(&h, "Name"), "origin");
    escape(&mut h);
    wait_for(&mut h, "the push dialog again", |h| {
        has(h, Role::Button, "Manage remotes") && !has(h, Role::Button, "Save changes")
    });
    clean_up("rm-from-push", dir);
}

/// A repository with a second branch `side`, and where its work trees are proposed.
fn open_worktree_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
    let dir = make_commit_repo(name);
    run(&dir, &["branch", "side"]);
    let dir = dir.canonicalize().unwrap();
    let side = gitext_git::suggested_worktree_path(&dir, "side");
    let _ = std::fs::remove_dir_all(&side);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let h = open_configured(&conf, &dir);
    (h, dir, side)
}

fn worktrees_of(dir: &Path) -> String {
    run(dir, &["worktree", "list", "--porcelain"])
}

fn shown_work_tree(h: &Harness<'_, GitExtApp>) -> PathBuf {
    h.state().repo().unwrap().info.work_tree.clone()
}

/// Open the toolbar's list of worktrees and wait until `read` says that it is the list of now.
/// Until git has answered, it shows "Reading…" or the list read before, and the entries move
/// when the answer comes, also under a click that is on its way.
fn open_worktree_list(
    h: &mut Harness<'_, GitExtApp>,
    read: impl Fn(&Harness<'_, GitExtApp>) -> bool,
) {
    click(h, Role::Button, "Worktree list");
    wait_for(h, "the list of worktrees", |h| {
        !has(h, Role::MenuItem, "Reading…") && read(h)
    });
    h.run();
}

/// Whether the toolbar's list has an entry for the worktree at `path`.
fn lists_worktree(h: &Harness<'_, GitExtApp>, path: &Path) -> bool {
    let start = format!("{} (", path.file_name().unwrap().to_string_lossy());
    h.query_all_by_role(Role::MenuItem).any(|n| {
        n.accesskit_node()
            .label()
            .is_some_and(|l| l.starts_with(&start))
    })
}

fn open_worktrees_dialog(h: &mut Harness<'_, GitExtApp>) {
    click(h, Role::Button, "Worktrees");
    wait_for_label(h, Role::Button, "Delete selected");
    manage_settle(h);
}

/// The row of the worktree at `path` in "Existing worktrees".
fn worktree_row(h: &mut Harness<'_, GitExtApp>, path: &Path) {
    let start = format!("{}, ", path.display());
    wait_for(h, &start, |h| {
        h.query_all_by_role(Role::ListItem).any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(&start))
        })
    });
    h.query_all_by_role(Role::ListItem)
        .find(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.starts_with(&start))
        })
        .unwrap()
        .click();
    h.step();
    h.step();
}

#[test]
fn worktrees_are_created_for_existing_and_new_branches() {
    let (mut h, dir, side) = open_worktree_fixture("wt-create");
    open_worktrees_dialog(&mut h);
    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    assert_eq!(
        value_of(&h, "New worktree directory:"),
        side.display().to_string()
    );
    // Escape changes nothing.
    escape(&mut h);
    manage_settle(&mut h);
    assert!(!side.exists());

    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    h.run();
    assert!(focused(&h, Role::TextInput, "Checkout an existing branch:"));
    key(&mut h, Key::Enter);
    label_with(&mut h, "Do you want to switch to it?");
    assert!(worktrees_of(&dir).contains("branch refs/heads/side"));
    assert!(side.join("a.txt").exists());
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);
    assert_eq!(shown_work_tree(&h), dir);

    // `side` is taken now.
    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::Button, "Create the new worktree");
    label_with(&mut h, "'side' is already checked out in");
    assert!(button_disabled(&h, "Create the new worktree"));

    let fresh = gitext_git::suggested_worktree_path(&dir, "fresh");
    let _ = std::fs::remove_dir_all(&fresh);
    click(&mut h, Role::RadioButton, "Create a new branch:");
    replace_text(&mut h, "Create a new branch:", "side");
    label_with(&mut h, "A branch named 'side' already exists.");
    replace_text(&mut h, "Create a new branch:", "fresh");
    assert_eq!(
        value_of(&h, "New worktree directory:"),
        fresh.display().to_string()
    );
    click(&mut h, Role::Button, "Create the new worktree");
    label_with(&mut h, "Do you want to switch to it?");
    assert!(worktrees_of(&dir).contains("branch refs/heads/fresh"));
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the new worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == fresh) && loaded(h.state())
    });
    for path in [side, fresh, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn a_dirty_worktree_is_asked_about_twice_and_the_main_one_cannot_be_removed() {
    let (mut h, dir, side) = open_worktree_fixture("wt-delete");
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    let clean = gitext_git::suggested_worktree_path(&dir, "clean");
    let _ = std::fs::remove_dir_all(&clean);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            clean.to_str().unwrap(),
            "-b",
            "clean",
        ],
    );
    write(&side, "a.txt", "changed in the worktree\n");
    write(&side, "untracked-note.txt", "note\n");
    open_worktrees_dialog(&mut h);

    worktree_row(&mut h, &dir);
    assert!(button_disabled(&h, "Delete selected"), "main and open");
    assert!(button_disabled(&h, "Open selected"));

    worktree_row(&mut h, &clean);
    click(&mut h, Role::Button, "Delete selected");
    label_with(&mut h, "ignored files included");
    escape(&mut h);
    manage_settle(&mut h);
    assert!(clean.exists());
    click(&mut h, Role::Button, "Delete selected");
    label_with(&mut h, "ignored files included");
    click(&mut h, Role::Button, "Delete");
    wait_for(&mut h, "the clean worktree gone", |_| !clean.exists());
    manage_settle(&mut h);
    assert!(
        run(&dir, &["branch", "--list", "clean"]).contains("clean"),
        "the branch stays"
    );

    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "Delete it anyway?");
    assert!(
        text.contains("a.txt") && text.contains("untracked-note.txt"),
        "{text}"
    );
    // Cancel is what Enter does.
    h.run();
    h.key_press(Key::Enter);
    h.step();
    manage_settle(&mut h);
    assert_eq!(text_of(&side, "a.txt"), "changed in the worktree\n");
    assert!(side.join("untracked-note.txt").exists());

    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "Delete it anyway?");
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the dirty worktree gone", |_| !side.exists());
    manage_settle(&mut h);
    assert!(!worktrees_of(&dir).contains("refs/heads/side"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_toolbar_list_prunes_and_switches_worktrees() {
    let (mut h, dir, side) = open_worktree_fixture("wt-toolbar");
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    let gone = gitext_git::suggested_worktree_path(&dir, "gone");
    let _ = std::fs::remove_dir_all(&gone);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            gone.to_str().unwrap(),
            "-b",
            "gone",
        ],
    );
    std::fs::remove_dir_all(&gone).unwrap();

    open_worktree_list(&mut h, |h| lists_worktree(h, &gone));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    label_with(&mut h, &gone.display().to_string());
    click(&mut h, Role::Button, "Prune");
    wait_for(&mut h, "the pruning", |_| {
        !worktrees_of(&dir).contains("refs/heads/gone")
    });
    manage_settle(&mut h);
    assert!(worktrees_of(&dir).contains("refs/heads/side"));

    let name = |path: &Path| path.file_name().unwrap().to_string_lossy().into_owned();
    let entry = format!("{} (side)", name(&side));
    open_worktree_list(&mut h, |h| !lists_worktree(h, &gone));
    click(&mut h, Role::MenuItem, &entry);
    wait_for(&mut h, "the other worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == side) && loaded(h.state())
    });
    settle(&mut h);

    // From there, neither the open one nor the main one can be removed.
    open_worktrees_dialog(&mut h);
    worktree_row(&mut h, &side);
    assert!(button_disabled(&h, "Delete selected"));
    worktree_row(&mut h, &dir);
    assert!(button_disabled(&h, "Delete selected"));
    click(&mut h, Role::Button, "Open selected");
    label_with(&mut h, "Do you want to switch to the worktree?");
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the main worktree shown", |h| {
        h.state().repo().is_some_and(|r| r.info.work_tree == dir) && loaded(h.state())
    });
    for path in [side, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn stash_selected_takes_a_deleted_and_a_renamed_file() {
    let (dir, conf) = make_stash_repo("st-del-ren");
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    run(&dir, &["mv", "noeol.txt", "moved.txt"]);
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_file(&mut h, "gone.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(dir.join("gone.txt").exists(), "the deletion is put away");
    assert!(dir.join("moved.txt").exists());
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");

    stash_file(&mut h, "moved.txt (noeol.txt)");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 2);
    let status = run(&dir, &["status", "--porcelain"]);
    assert!(
        dir.join("noeol.txt").exists() && !dir.join("moved.txt").exists(),
        "{status}"
    );
    assert_eq!(text_of(&dir, "a.txt"), "changed\n");
    let _ = std::fs::remove_dir_all(dir);
}

/// The names of the selected files of the Stash window's list.
fn selected_stash_files(h: &Harness<'_, GitExtApp>) -> Vec<String> {
    h.get_by_role_and_label(Role::List, "Files")
        .query_all_by_role(Role::ListItem)
        .filter(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True))
        .filter_map(|n| n.accesskit_node().label())
        .collect()
}

#[test]
fn the_files_of_the_stash_window_are_selected_with_ctrl_shift_and_the_keys() {
    let (dir, conf) = make_stash_repo("st-select");
    write(&dir, "gone.txt", "edited\n");
    let mut h = open_configured(&conf, &dir);
    click(&mut h, Role::Button, "Manage stashes");
    stash_file(&mut h, "a.txt");
    assert_eq!(selected_stash_files(&h), ["a.txt"]);
    let item = |h: &Harness<'_, GitExtApp>, name: &str, modifiers| {
        h.get_by_role_and_label(Role::List, "Files")
            .get_by_role_and_label(Role::ListItem, name)
            .click_modifiers(modifiers);
    };
    item(&h, "new.txt", Modifiers::COMMAND);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "new.txt"]);
    item(&h, "a.txt", Modifiers::NONE);
    h.run();
    item(&h, "new.txt", Modifiers::SHIFT);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt", "new.txt"]);
    h.key_press(Key::Home);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt"]);
    h.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt"]);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run();
    assert_eq!(selected_stash_files(&h), ["a.txt", "gone.txt", "new.txt"]);

    // Two of the three go into the stash.
    item(&h, "a.txt", Modifiers::NONE);
    h.run();
    item(&h, "new.txt", Modifiers::COMMAND);
    h.run();
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert_eq!(text_of(&dir, "a.txt"), BASE_A);
    assert!(!dir.join("new.txt").exists());
    assert_eq!(text_of(&dir, "gone.txt"), "edited\n");
    let _ = std::fs::remove_dir_all(dir);
}

const SOFT: &str = "Soft: leave working directory and index untouched";
const MIXED: &str = "Mixed: leave working directory untouched, reset index";
const KEEP: &str = "Keep: update working directory to the commit (abort if there are local \
                    changes), reset index";
const MERGE_MODE: &str = "Merge: update working directory to the commit and keep local changes \
                          (abort if there are conflicts), reset index";

/// "Reset current branch to here..." on the row `subject`, with `mode`, and OK.
fn reset_to(h: &mut Harness<'_, GitExtApp>, subject: &str, mode: &str) {
    pick_on_row(h, subject, "Reset current branch to here...");
    click(h, Role::RadioButton, mode);
    click(h, Role::Button, "OK");
}

/// Press `key` on the question with the button `button`: it goes away.
fn dismiss(h: &mut Harness<'_, GitExtApp>, button: &str, key: Key) {
    wait_for_label(h, Role::Button, button);
    h.run();
    h.key_press(key);
    h.run();
    assert!(!has(h, Role::Button, button), "{key:?}");
}

/// Close the reset dialog that is left after its question was dismissed.
fn close_reset(h: &mut Harness<'_, GitExtApp>) {
    h.key_press(Key::Escape);
    h.run();
    assert!(!has(h, Role::RadioButton, SOFT));
}

#[test]
fn a_reset_that_drops_staged_content_asks_and_a_plain_one_does_not() {
    let dir = make_commit_repo("op-reset-staged");
    let index = |file: &str| run(&dir, &["show", &format!(":{file}")]);
    let staged = || staged_names(&dir).join(" ");
    let mut h = open_ops(&dir);

    // Staged, the file unchanged since: a mixed reset loses nothing and asks nothing.
    std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    reset_to(&mut h, "Base", MIXED);
    wait_op(&mut h, "the reset", || staged().is_empty());
    assert!(!has(&h, Role::Button, "Reset anyway"));
    assert!(!has(&h, Role::RadioButton, MIXED), "one click");
    assert_eq!(read_file_of(&dir, "a.txt"), "staged\n");

    // Changed again after staging, and a staged file deleted again.
    run(&dir, &["add", "a.txt"]);
    std::fs::write(dir.join("a.txt"), "later\n").unwrap();
    std::fs::write(dir.join("n.txt"), "only staged\n").unwrap();
    run(&dir, &["add", "n.txt"]);
    std::fs::remove_file(dir.join("n.txt")).unwrap();
    let before = staged();
    let kept = || staged() == before && index("a.txt") == "staged";

    // Soft touches nothing.
    reset_to(&mut h, "Base", SOFT);
    wait_op(&mut h, "the soft reset", || true);
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::RadioButton, SOFT)
    });
    assert!(kept());

    for mode in [MIXED, KEEP] {
        reset_to(&mut h, "Base", mode);
        let text = label_with(&mut h, "Staged changes that are lost");
        assert!(text.contains("\n  a.txt\n  n.txt"), "{text}");
        dismiss(&mut h, "Reset anyway", Key::Enter);
        click(&mut h, Role::Button, "OK");
        dismiss(&mut h, "Reset anyway", Key::Escape);
        close_reset(&mut h);
        assert!(kept(), "{mode}");
    }

    // What changes while the question is up is asked about again.
    reset_to(&mut h, "Base", MIXED);
    wait_for_label(&mut h, Role::Button, "Reset anyway");
    std::fs::write(dir.join("gone.txt"), "staged too\n").unwrap();
    run(&dir, &["add", "gone.txt"]);
    std::fs::write(dir.join("gone.txt"), "and changed\n").unwrap();
    click(&mut h, Role::Button, "Reset anyway");
    let text = label_with(&mut h, "The repository changed meanwhile");
    assert!(text.contains("\n  gone.txt"), "{text}");
    assert_eq!(index("gone.txt"), "staged too");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the mixed reset", || staged().is_empty());
    assert_eq!(read_file_of(&dir, "a.txt"), "later\n");

    // Merge mode throws away whatever is staged, the file with it.
    run(&dir, &["add", "a.txt"]);
    reset_to(&mut h, "Base", MERGE_MODE);
    let text = label_with(&mut h, "Staged changes that are thrown away");
    assert!(text.contains("\n  a.txt"), "{text}");
    dismiss(&mut h, "Reset anyway", Key::Enter);
    assert_eq!(index("a.txt"), "later");
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the merge reset", || staged().is_empty());
    assert_eq!(read_file_of(&dir, "a.txt"), "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_keep_reset_does_not_overwrite_an_ignored_file_without_a_question() {
    let dir = make_commit_repo("op-reset-ignored");
    commit_file(&dir, "local.cfg", "committed\n", "Add the file");
    run(&dir, &["rm", "-q", "local.cfg"]);
    commit_file(&dir, ".gitignore", "local.cfg\n", "Ignore it");
    std::fs::write(dir.join("local.cfg"), "precious\n").unwrap();
    let head = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    for mode in [KEEP, MERGE_MODE] {
        reset_to(&mut h, "Add the file", mode);
        let text = label_with(&mut h, "Ignored files that are overwritten");
        assert!(text.contains("\n  local.cfg"), "{text}");
        dismiss(&mut h, "Reset anyway", Key::Enter);
        close_reset(&mut h);
        assert_eq!(commit_of(&dir, "HEAD"), head);
        assert_eq!(read_file_of(&dir, "local.cfg"), "precious\n");
    }
    // Mixed leaves every file alone.
    reset_to(&mut h, "Add the file", MIXED);
    close_message(&mut h);
    wait_op(&mut h, "the reset", || commit_of(&dir, "HEAD") != head);
    assert_eq!(read_file_of(&dir, "local.cfg"), "precious\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_reset_during_an_operation_asks_first() {
    const RED: &str = "A merge is in progress: resetting can end it and drop what was resolved.";
    let dir = make_clash_repo("op-reset-merge");
    run_conflicting(&dir, &["merge", "other"]);
    std::fs::write(dir.join("a.txt"), "resolved\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    let mut h = open_ops(&dir);

    // git refuses a soft reset during a merge: nothing to ask.
    reset_to(&mut h, "Ours", SOFT);
    let text = close_message(&mut h);
    assert!(text.contains("in the middle of a merge"), "{text}");
    wait_for_label(&mut h, Role::Label, RED);
    close_reset(&mut h);
    assert!(git_keeps(&dir, "MERGE_HEAD"));

    reset_to(&mut h, "Ours", MIXED);
    let text = label_with(&mut h, "the merge is forgotten");
    assert!(text.contains("has one parent only"), "{text}");
    assert!(text.contains("\"Abort\""), "{text}");
    for key in [Key::Enter, Key::Escape] {
        dismiss(&mut h, "Reset anyway", key);
        assert!(git_keeps(&dir, "MERGE_HEAD"));
        assert_eq!(staged_names(&dir), ["M\ta.txt"]);
        if key == Key::Enter {
            click(&mut h, Role::Button, "OK");
        }
    }
    click(&mut h, Role::Button, "OK");
    click(&mut h, Role::Button, "Reset anyway");
    wait_op(&mut h, "the reset", || !git_keeps(&dir, "MERGE_HEAD"));
    assert_eq!(read_file_of(&dir, "a.txt"), "resolved\n");
    assert!(staged_names(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Set the change of `a.txt` aside as an autostash nothing will apply.
fn leave_autostash(dir: &Path) {
    std::fs::write(dir.join("a.txt"), "set aside\n").unwrap();
    let id = run(dir, &["stash", "create"]);
    run(dir, &["update-ref", "MERGE_AUTOSTASH", &id]);
    run(dir, &["checkout", "-q", "a.txt"]);
}

#[test]
fn a_waiting_autostash_is_shown_and_saved_to_the_stash_list() {
    let dir = make_commit_repo("op-autostash");
    let linked = temp_path("op-autostash-linked");
    let _ = std::fs::remove_dir_all(&linked);
    run(
        &dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "side",
            linked.to_str().unwrap(),
        ],
    );
    for tree in [&dir, &linked] {
        leave_autostash(tree);
        let before = run(tree, &["stash", "list"]).lines().count();
        let pending = || run_status(tree, &["rev-parse", "-q", "--verify", "MERGE_AUTOSTASH"]);
        // As after a restart: the app knows nothing of it but what it reads.
        let mut h = open_configured(&dir.join(".git/test-conf"), tree);
        wait_for_label(&mut h, Role::Button, "Save to stash list");
        label_with(
            &mut h,
            "Committing the merge (the next commit) applies them",
        );
        assert!(pending());
        click(&mut h, Role::Button, "Save to stash list");
        let text = close_message(&mut h);
        assert!(text.contains("in the stash list now"), "{text}");
        wait_for(&mut h, "the bar to go", |h| {
            !has(h, Role::Button, "Save to stash list")
        });
        assert!(!pending());
        assert_eq!(run(tree, &["stash", "list"]).lines().count(), before + 1);
    }
    let _ = std::fs::remove_dir_all(linked);
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether git succeeds.
fn run_status(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn a_merge_with_an_autostash_says_that_committing_applies_it() {
    let dir = make_clash_repo("op-autostash-merge");
    std::fs::write(dir.join("gone.txt"), "dirty\n").unwrap();
    run_conflicting(&dir, &["merge", "--autostash", "other"]);
    let mut h = open_ops(&dir);
    label_with(&mut h, "committing the merge applies them again");
    assert!(!has(&h, Role::Button, "Save to stash list"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebase_stopped_to_edit_a_commit_is_amended_and_continued() {
    let dir = make_commit_repo("op-edit");
    commit_file(&dir, "one.txt", "1\n", "First");
    commit_file(&dir, "two.txt", "2\n", "Second");
    let rebase = Command::new("git")
        .args(["rebase", "-q", "-i", "HEAD~2"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_SEQUENCE_EDITOR", "sed -i 1s/^pick/edit/")
        .output()
        .unwrap();
    assert!(rebase.status.success());
    let mut h = open_ops(&dir);
    label_with(&mut h, "Stopped to edit the commit.");
    open_commit_dialog_without_files(&mut h);
    wait_for(&mut h, "Amend to be offered", |h| {
        h.query_by_role_and_label(Role::CheckBox, "Amend commit")
            .is_some_and(|n| !n.accesskit_node().is_disabled())
    });
    click(&mut h, Role::CheckBox, "Amend commit");
    assert_eq!(message(&h), "First");
    type_message(&mut h, "First, amended");
    dialog_button(&h, "Commit").click();
    click(&mut h, Role::Button, "Yes");
    wait_for(&mut h, "the amended commit", dialog_closed);
    wait_op(&mut h, "the new message", || {
        head_subject(&dir) == "First, amended"
    });
    assert!(git_keeps(&dir, "rebase-merge"));
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the end of the rebase", || {
        !git_keeps(&dir, "rebase-merge")
    });
    assert_eq!(
        run(&dir, &["log", "--format=%s"]),
        "Second\nFirst, amended\nBase"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_rebase_stopped_at_a_conflict_offers_no_amend() {
    let dir = make_clash_repo("op-edit-conflict");
    run(&dir, &["checkout", "-q", "other"]);
    run_conflicting(&dir, &["rebase", "main"]);
    let mut h = open_ops(&dir);
    open_commit_dialog(&mut h);
    let amend = h.get_by_role_and_label(Role::CheckBox, "Amend commit");
    assert!(amend.accesskit_node().is_disabled());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_open_commit_dialog_takes_the_message_of_what_git_leaves_to_commit() {
    let dir = make_commit_repo("op-prefill");
    edit_a(&dir, "first", "First edit");
    let mut h = open_ops(&dir);
    open_commit_dialog_without_files(&mut h);
    h.run();
    assert_eq!(message(&h), "");
    let reread = |h: &mut Harness<'_, GitExtApp>, args: &[&str], file: &str| {
        run(&dir, args);
        // F5 in the dialog's window.
        h.state_mut().reload_windows();
        let file = file.to_owned();
        wait_for(h, "the files", move |h| files(h, STAGED) == [file.clone()]);
        h.run();
    };
    reread(&mut h, &["revert", "--no-commit", "HEAD"], "a.txt");
    assert!(
        message(&h).starts_with("Revert \"First edit\""),
        "{}",
        message(&h)
    );

    // What was typed stays when git has another message ready.
    type_message(&mut h, "mine");
    run(&dir, &["revert", "--abort"]);
    edit_a(&dir, "second", "Second edit");
    reread(&mut h, &["revert", "--no-commit", "HEAD"], "a.txt");
    assert_eq!(message(&h), "mine");
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// Rebase
// ---------------------------------------------------------------------------------------------

/// `topic`, checked out, adds "One", "Two" and "Three" (by Ada Lovelace, committed by the test)
/// to "Base"; `main` has "Main moves".
fn make_rebase_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    run(&dir, &["checkout", "-q", "-b", "topic"]);
    commit_file(&dir, "one.txt", "1\n", "One");
    commit_file(&dir, "two.txt", "2\n", "Two");
    commit_file(&dir, "three.txt", "3\n", "Three");
    run(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "m.txt", "m\n", "Main moves");
    run(&dir, &["checkout", "-q", "topic"]);
    dir
}

/// "subject|author|committer" of the commits above `main`, the oldest first.
fn series_of(dir: &Path) -> Vec<String> {
    let format = "--format=%s|%an|%cn";
    run(dir, &["log", "--reverse", format, "main..HEAD"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// What [`series_of`] says of a commit of the fixture that the app rewrote.
fn rewritten(subject: &str) -> String {
    format!("{subject}|Ada Lovelace|Grace Hopper")
}

/// No rebase and nothing left of one is in the git directory.
fn assert_no_rebase_state(dir: &Path) {
    let left: Vec<String> = std::fs::read_dir(dir.join(".git"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("rebase-") || n.starts_with("gitextrust-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

/// "Rebase current branch on" of the row `subject`, then `item`.
fn rebase_on_row(h: &mut Harness<'_, GitExtApp>, subject: &str, item: &str) {
    right_click(h, (Role::ListItem, subject));
    pick_from_submenu(h, "Rebase current branch on", item);
    h.run();
}

#[test]
fn the_todo_rows_keep_their_height_and_tab_goes_to_the_message() {
    let dir = make_rebase_repo("rb-todo-tab");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    let row = |h: &Harness<'_, GitExtApp>, label| {
        h.get_by_role_and_label(Role::ListItem, label)
            .accesskit_node()
            .bounding_box()
            .unwrap()
    };
    let (one, two) = (row(&h, "pick One"), row(&h, "pick Two"));
    assert!((two.y0 - one.y0 - 22.0).abs() < 0.5, "{one:?} {two:?}");
    assert!(one.y1 <= two.y0 + 0.5, "{one:?} {two:?}");

    key(&mut h, Key::R);
    wait_for_label(&mut h, Role::MultilineTextInput, "Message:");
    h.run();
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::MultilineTextInput, "Message:"));
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::Button, "Cancel"));
}

/// The todo list of an interactive rebase of `topic` onto `main`.
fn open_todo(h: &mut Harness<'_, GitExtApp>) {
    rebase_on_row(h, "Main moves", "Selected commit interactively...");
    click(h, Role::Button, "Yes");
    wait_for_label(h, Role::ListItem, "pick One");
    h.run();
}

fn key(h: &mut Harness<'_, GitExtApp>, key: Key) {
    h.key_press(key);
    h.run();
}

fn todo_message(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

fn type_todo_message(h: &mut Harness<'_, GitExtApp>, label: &str, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, label);
    h.run();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .type_text(text);
    h.run();
}

/// Wait for the message box after a rebase and close it.
fn rebase_report(h: &mut Harness<'_, GitExtApp>) -> String {
    let text = close_message(h);
    h.run();
    text
}

#[test]
fn a_branch_is_rebased_from_the_commands_menu_the_hotkey_and_the_grid_submenu() {
    let dir = make_rebase_repo("rb-plain");
    let old = commit_of(&dir, "HEAD");
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    wait_for_label(&mut h, Role::TextInput, "Rebase on");
    h.run();
    assert_eq!(value_of(&h, "Rebase on"), old, "the selected commit");
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::TextInput, "Rebase on"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);

    click(&mut h, Role::Button, "Commands");
    click(&mut h, Role::MenuItem, "Rebase...");
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::Button, "Rebase");
    let report = rebase_report(&mut h);
    assert!(report.starts_with("topic was rebased."), "{report}");
    assert!(report.contains(&old), "{report}");
    assert_eq!(commit_of(&dir, "HEAD~3"), main);
    let expected = ["One", "Two", "Three"].map(rewritten);
    assert_eq!(series_of(&dir), expected);
    assert_eq!(head_branch(&dir), "topic");

    // "Selected commit" of the grid: a question, then the rebase without the dialog's button.
    run(&dir, &["reset", "-q", "--hard", &old]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    label_with(&mut h, "Are you sure you want to rebase?");
    click(&mut h, Role::Button, "No");
    h.run();
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert!(!has(&h, Role::TextInput, "Rebase on"), "nothing stays open");
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::CheckBox, "Don't ask again");
    click(&mut h, Role::Button, "Yes");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), expected);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_reordered_reworded_and_dropped_in_the_todo_list() {
    let dir = make_rebase_repo("rb-reorder");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    // Cancel changes nothing and leaves nothing behind.
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert!(!has(&h, Role::ListItem, "pick One"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);

    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Three");
    press(&mut h, Modifiers::ALT, Key::ArrowUp);
    h.run();
    click(&mut h, Role::Button, "Move up");
    h.run();
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::R);
    assert_eq!(todo_message(&h, "Message:"), "One");
    type_todo_message(&mut h, "Message:", "One, reworded\n\nWith a body.");
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::D);
    h.get_by_role_and_label(Role::ListItem, "drop Two");
    // Escape asks before the changes are thrown away.
    key(&mut h, Key::Escape);
    label_with(&mut h, "Discard what you changed");
    click(&mut h, Role::Button, "Keep editing");
    h.run();
    click(&mut h, Role::Button, "Rebase (drop 1 commit)");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    assert_eq!(
        series_of(&dir),
        [rewritten("Three"), rewritten("One, reworded")]
    );
    assert_eq!(
        run(&dir, &["log", "-1", "--format=%B"]),
        "One, reworded\n\nWith a body."
    );
    assert_eq!(read_file_of(&dir, "one.txt"), "1\n");
    assert_eq!(read_file_of(&dir, "three.txt"), "3\n");
    assert!(!dir.join("two.txt").exists());
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn commits_are_squashed_with_a_message_and_fixed_up() {
    let dir = make_rebase_repo("rb-squash");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::S);
    let label = "Message:";
    wait_for_label(
        &mut h,
        Role::MultilineTextInput,
        "Message of the 2 commits squashed into one:",
    );
    let both = "Message of the 2 commits squashed into one:";
    assert_eq!(todo_message(&h, both), "One\n\nTwo");
    assert!(!has(&h, Role::MultilineTextInput, label));
    type_todo_message(&mut h, both, "One and two");
    // The action can be chosen in the row's combo box too.
    click(&mut h, Role::ComboBox, "Action of Three");
    click(&mut h, Role::ListBoxOption, "fixup");
    h.run();
    h.get_by_role_and_label(Role::ListItem, "fixup Three");
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), [rewritten("One and two")]);
    for (file, text) in [("one.txt", "1\n"), ("two.txt", "2\n"), ("three.txt", "3\n")] {
        assert_eq!(read_file_of(&dir, file), text);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_squash_left_alone_keeps_both_messages() {
    let dir = make_rebase_repo("rb-squash-default");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::S);
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two"].map(rewritten));
    assert_eq!(run(&dir, &["log", "-1", "--format=%B"]), "Two\n\nThree");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_edit_stops_for_an_amend_and_continues() {
    let dir = make_rebase_repo("rb-edit");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick Two");
    h.run();
    key(&mut h, Key::E);
    click(&mut h, Role::Button, "Rebase");
    wait_op(&mut h, "the stop", || git_keeps(&dir, "rebase-merge"));
    label_with(&mut h, "Stopped to edit the commit.");
    assert_eq!(head_subject(&dir), "Two");
    std::fs::write(dir.join("two.txt"), "amended\n").unwrap();
    run(
        &dir,
        &["commit", "-q", "-a", "--amend", "-m", "Two, amended"],
    );
    click(&mut h, Role::Button, "Continue");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    let subjects: Vec<String> = series_of(&dir)
        .iter()
        .map(|l| l.split('|').next().unwrap().to_owned())
        .collect();
    assert_eq!(subjects, ["One", "Two, amended", "Three"]);
    assert_eq!(read_file_of(&dir, "two.txt"), "amended\n");
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lists_git_cannot_run_are_refused_before_anything_starts() {
    let dir = make_rebase_repo("rb-invalid");
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    // The hint below the list says so at once, for a squash too.
    for command in [Key::S, Key::F] {
        key(&mut h, command);
        label_with(&mut h, "There is no commit above to meld this one into.");
        assert!(label_containing(&h, "Melded into").is_none());
        assert!(!has(&h, Role::MultilineTextInput, "Message:"));
    }
    click(&mut h, Role::Button, "Rebase");
    label_with(&mut h, "'fixup' cannot be the first");
    press(&mut h, Modifiers::COMMAND, Key::A);
    h.run();
    // The list has the keyboard again after a click on a row.
    click(&mut h, Role::ListItem, "fixup One");
    h.run();
    press(&mut h, Modifiers::COMMAND, Key::A);
    h.run();
    key(&mut h, Key::Delete);
    click(&mut h, Role::Button, "Rebase (drop 3 commits)");
    label_with(&mut h, "Every commit is dropped");
    key(&mut h, Key::P);
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::R);
    type_todo_message(&mut h, "Message:", " ");
    click(&mut h, Role::Button, "Rebase");
    label_with(&mut h, "The message of \"One\" is empty.");
    click(&mut h, Role::Button, "Cancel");
    click(&mut h, Role::Button, "Discard");
    h.run();
    assert!(!has(&h, Role::Button, "Move up"), "closed");
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_dirty_tree_is_refused_without_autostash_and_kept_with_it() {
    let dir = make_rebase_repo("rb-autostash");
    let old = commit_of(&dir, "HEAD");
    std::fs::write(dir.join("a.txt"), "dirty\n").unwrap();
    let mut h = open_ops(&dir);
    // Before the todo list is read: git would read it and refuse only the start.
    rebase_on_row(&mut h, "Main moves", "Selected commit interactively...");
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "you have uncommitted changes");
    assert!(!has(&h, Role::Button, "Move up"));
    assert_eq!(commit_of(&dir, "HEAD"), old);
    assert_no_rebase_state(&dir);
    click(&mut h, Role::CheckBox, "Auto stash");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_eq!(read_file_of(&dir, "a.txt"), "dirty\n");
    assert_eq!(run(&dir, &["stash", "list"]), "");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_conflicted_rebase_is_solved_and_continued() {
    let dir = make_clash_repo("rb-conflict");
    run(&dir, &["checkout", "-q", "other"]);
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Ours", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "There are unresolved merge conflicts.");
    click(&mut h, Role::Button, "Yes");
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    h.run();
    click(&mut h, Role::Button, "Choose ours (other)");
    label_with(&mut h, "Do you want to continue the rebase now?");
    click(&mut h, Role::Button, "Yes");
    let report = rebase_report(&mut h);
    assert!(report.contains(&old), "{report}");
    assert_eq!(head_subject(&dir), "Theirs");
    assert_eq!(commit_of(&dir, "HEAD^"), commit_of(&dir, "main"));
    assert_eq!(read_file_of(&dir, "a.txt"), "theirs\ntwo\nthree\n");
    assert_eq!(head_branch(&dir), "other");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_merge_is_kept_with_preserve_merges_and_its_lines_cannot_be_broken() {
    let dir = make_rebase_repo("rb-merges");
    run(&dir, &["checkout", "-q", "-b", "side", "topic~1"]);
    commit_file(&dir, "s.txt", "s\n", "Side");
    run(&dir, &["checkout", "-q", "topic"]);
    run(
        &dir,
        &["merge", "-q", "--no-ff", "-m", "Merge side", "side"],
    );
    let old = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    rebase_on_row(
        &mut h,
        "Main moves",
        "Selected commit with advanced options...",
    );
    wait_for_label(&mut h, Role::CheckBox, "Preserve Merges");
    h.run();
    click(&mut h, Role::CheckBox, "Preserve Merges");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Side");
    h.run();
    label_with(&mut h, "keep the branch structure");
    let labels: Vec<String> = h
        .query_all(egui_kittest::kittest::by().role(Role::ListItem))
        .filter_map(|n| n.accesskit_node().label())
        .collect();
    assert!(
        labels.iter().any(|l| l == "merge Merge side (Merge-side)"),
        "{labels:?}"
    );
    // The first commit of the side branch cannot leave it.
    click(&mut h, Role::ListItem, "pick Side");
    h.run();
    press(&mut h, Modifiers::ALT, Key::ArrowUp);
    h.run();
    assert!(!has(&h, Role::Button, "Discard"));
    click(&mut h, Role::Button, "Cancel");
    h.run();
    // Nothing moved, so there was nothing to ask about; back to the dialog.
    wait_for_label(&mut h, Role::CheckBox, "Preserve Merges");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Side");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_ne!(commit_of(&dir, "HEAD"), old);
    assert_eq!(parents(&dir), 2);
    assert_eq!(head_subject(&dir), "Merge side");
    assert_eq!(
        run(&dir, &["merge-base", "HEAD", "main"]),
        commit_of(&dir, "main")
    );
    assert_eq!(read_file_of(&dir, "s.txt"), "s\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rebasing_commits_that_are_on_a_remote_is_asked_about() {
    let dir = make_rebase_repo("rb-pushed");
    let old = commit_of(&dir, "HEAD");
    run(&dir, &["update-ref", "refs/remotes/origin/topic", "HEAD~1"]);
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    label_with(&mut h, "2 commits this rebases are on a remote already.");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(commit_of(&dir, "HEAD"), old);

    // In the todo list only what is rewritten counts: onto the commit they are on already,
    // untouched commits stay.
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "topic~3");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::R);
    type_todo_message(&mut h, "Message:", "Three, local");
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(head_subject(&dir), "Three, local");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "topic~3");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::D);
    click(&mut h, Role::Button, "Rebase (drop 1 commit)");
    label_with(&mut h, "on a remote already");
    click(&mut h, Role::Button, "Rebase anyway");
    rebase_report(&mut h);
    assert_eq!(run(&dir, &["rev-list", "--count", "main~1..HEAD"]), "2");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_todo_row_is_moved_by_dragging() {
    let dir = make_rebase_repo("rb-drag");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    let from = h
        .get_by_role_and_label(Role::ListItem, "pick Three")
        .rect()
        .center();
    let one = h.get_by_role_and_label(Role::ListItem, "pick One").rect();
    let to = egui::pos2(from.x, one.top() + 2.0);
    let button = |h: &mut Harness<'_, GitExtApp>, pos, pressed| {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        h.step();
    };
    h.hover_at(from);
    h.step();
    button(&mut h, from, true);
    for step in 1..=4u8 {
        h.hover_at(from + (to - from) * (f32::from(step) / 4.0));
        h.step();
    }
    button(&mut h, to, false);
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["Three", "One", "Two"].map(rewritten));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_specific_range_of_another_branch_is_moved_and_an_empty_list_only_moves_the_branch() {
    let dir = make_rebase_repo("rb-range");
    let topic = commit_of(&dir, "topic");
    run(&dir, &["checkout", "-q", "main"]);
    run(&dir, &["branch", "-q", "behind", "main~1"]);
    let main = commit_of(&dir, "main");
    let mut h = open_ops(&dir);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::CheckBox, "Specific range");
    replace_text(&mut h, "From (exc.)", "topic~2");
    replace_text(&mut h, "To", "topic");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Two");
    h.run();
    assert!(!has(&h, Role::ListItem, "pick One"), "below the range");
    // Reading the list has not switched branches; nor does leaving.
    assert_eq!(head_branch(&dir), "main");
    click(&mut h, Role::Button, "Cancel");
    h.run();
    assert_eq!(commit_of(&dir, "topic"), topic);
    assert_eq!(head_branch(&dir), "main");
    assert_no_rebase_state(&dir);
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "pick Two");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(head_branch(&dir), "topic");
    assert_eq!(series_of(&dir), ["Two", "Three"].map(rewritten));

    // Nothing to replay: git's list is "noop", and the branch moves to the new base.
    run(&dir, &["checkout", "-q", "behind"]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::E);
    replace_text(&mut h, "Rebase on", "main");
    click(&mut h, Role::CheckBox, "Interactive Rebase");
    click(&mut h, Role::Button, "Rebase");
    wait_for_label(&mut h, Role::ListItem, "noop ");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    rebase_report(&mut h);
    assert_eq!(commit_of(&dir, "behind"), main);
    let _ = std::fs::remove_dir_all(dir);
}

/// A git of "another program", in a process group of its own: dropping kills it with what it
/// started.
struct Elsewhere(std::process::Child);

impl Elsewhere {
    /// `git rebase main`, held in the hook of its first step.
    fn rebase(dir: &Path) -> Self {
        hook(
            &dir.join(".git/hooks"),
            "prepare-commit-msg",
            "touch .git/in-hook\nexec sleep 60",
        );
        let child = Command::new("git")
            .args(["rebase", "-q", "main"])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let this = Self(child);
        let start = std::time::Instant::now();
        while !dir.join(".git/in-hook").exists() {
            assert!(start.elapsed().as_secs() < 30, "the hook");
            std::thread::yield_now();
        }
        this
    }

    /// `git rebase -i main`, held in the editor of a `reword` of its first step, whose commit
    /// it has made by then.
    fn reword(dir: &Path) -> Self {
        let child = Command::new("git")
            .args(["rebase", "-q", "-i", "main"])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_SEQUENCE_EDITOR", "sed -i '1s/^pick/reword/'")
            .env("GIT_EDITOR", "sh -c 'touch .git/in-editor; exec sleep 60'")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let this = Self(child);
        let start = std::time::Instant::now();
        while !dir.join(".git/in-editor").exists() {
            assert!(start.elapsed().as_secs() < 30, "the editor");
            std::thread::yield_now();
        }
        this
    }

    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Elsewhere {
    fn drop(&mut self) {
        let group = format!("-{}", self.0.id());
        let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        let _ = self.0.wait();
    }
}

const ELSEWHERE: &str = "finish it there. Continue here only if it was stopped.";

#[test]
fn a_rebase_another_program_may_still_run_is_continued_only_after_a_question() {
    let dir = make_rebase_repo("rb-elsewhere");
    let mut other = Elsewhere::rebase(&dir);
    let done = std::fs::read(dir.join(".git/rebase-merge/done")).unwrap();
    let mut h = open_ops(&dir);
    label_with(&mut h, "or is still running in another program.");
    label_with(&mut h, "git itself would leave out commit");

    // Cancel is the default of both.
    click(&mut h, Role::Button, "Continue");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Continue here", Key::Enter);
    click(&mut h, Role::Button, "Skip");
    let text = label_with(&mut h, ELSEWHERE);
    assert!(text.contains("\"One\""), "{text}");
    dismiss(&mut h, "Skip commit", Key::Enter);
    assert!(other.is_running());
    assert_eq!(
        std::fs::read(dir.join(".git/rebase-merge/done")).unwrap(),
        done
    );

    // It stops, and the user knows.
    drop(other);
    std::fs::remove_file(dir.join(".git/hooks/prepare-commit-msg")).unwrap();
    click(&mut h, Role::Button, "Continue");
    click(&mut h, Role::Button, "Continue here");
    rebase_report(&mut h);
    let subjects: Vec<String> = series_of(&dir)
        .iter()
        .map(|l| l.split('|').next().unwrap().to_owned())
        .collect();
    assert_eq!(subjects, ["One", "Two", "Three"]);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_own_cancel_is_continued_without_a_question_and_loses_no_commit() {
    let dir = make_rebase_repo("rb-own-cancel");
    // Holds the second step.
    hook(
        &dir.join(".git/hooks"),
        "prepare-commit-msg",
        "if [ -f .git/first ]; then touch .git/in-hook; exec sleep 60; fi\ntouch .git/first",
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the hook", |_| dir.join(".git/in-hook").exists());
    click(&mut h, Role::Button, "Abort");
    let warning = "Continue here, not in a terminal: git itself would leave out commit";
    wait_for(&mut h, "the warning", |h| {
        h.state()
            .process_log()
            .is_some_and(|log| log.contains(warning))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    label_with(&mut h, "stopped in the middle of commit");
    label_with(&mut h, warning);
    std::fs::remove_file(dir.join(".git/hooks/prepare-commit-msg")).unwrap();

    // What is left, without the step that was cut off.
    click(&mut h, Role::Button, "Edit todo...");
    wait_for_label(&mut h, Role::ListItem, "pick Three");
    h.run();
    label_with(&mut h, "The step that was cut off is not listed");
    assert!(!has(&h, Role::ListItem, "pick Two"));
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::ListItem, "pick Three"), "closed");

    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cancel_in_the_middle_of_a_checkout_refuses_continue_and_names_what_abort_discards() {
    let dir = make_commit_repo("rb-partly");
    run(&dir, &["checkout", "-q", "-b", "topic"]);
    commit_file(&dir, "one.txt", "1\n", "One");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("z.txt"), "z\n").unwrap();
    run(&dir, &["add", "a.txt", "z.txt"]);
    run(&dir, &["commit", "-q", "-m", "Two"]);
    run(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "m.txt", "m\n", "Main moves");
    run(&dir, &["checkout", "-q", "topic"]);
    let old = commit_of(&dir, "topic");
    // Writing z.txt, after a.txt, hangs.
    let attributes = dir.join(".git/info/attributes");
    std::fs::create_dir_all(dir.join(".git/info")).unwrap();
    std::fs::write(&attributes, "z.txt filter=hold\n").unwrap();
    run(
        &dir,
        &[
            "config",
            "filter.hold.smudge",
            "touch .git/in-filter; exec sleep 60",
        ],
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the filter", |_| {
        dir.join(".git/in-filter").exists()
    });
    click(&mut h, Role::Button, "Abort");
    wait_for(&mut h, "the warning", |h| {
        h.state()
            .process_log()
            .is_some_and(|log| log.contains("would leave out commit"))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    std::fs::remove_file(&attributes).unwrap();
    label_with(&mut h, "The work tree may be partly changed");

    click(&mut h, Role::Button, "Continue");
    let why = close_message(&mut h);
    assert!(why.contains("Two"), "{why}");
    h.run();
    assert!(git_keeps(&dir, "rebase-merge"));

    let named = "your own edits among them:\n  a.txt";
    click(&mut h, Role::Button, "Skip");
    label_with(&mut h, named);
    dismiss(&mut h, "Skip commit", Key::Enter);
    click(&mut h, Role::Button, "Abort");
    label_with(&mut h, named);
    click(&mut h, Role::Button, "Abort the rebase");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(commit_of(&dir, "topic"), old);
    assert_eq!(head_branch(&dir), "topic");
    assert_eq!(read_file_of(&dir, "a.txt"), "changed\n");
    assert_eq!(read_file_of(&dir, "z.txt"), "z\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_steps_left_of_a_stopped_rebase_are_edited_from_the_bar() {
    let dir = make_rebase_repo("rb-edit-todo");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::E);
    click(&mut h, Role::Button, "Rebase");
    wait_op(&mut h, "the stop", || git_keeps(&dir, "rebase-merge"));
    click(&mut h, Role::Button, "Edit todo...");
    wait_for_label(&mut h, Role::ListItem, "pick Three");
    h.run();
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::D);
    click(&mut h, Role::Button, "Save todo list (drop 1 commit)");
    wait_for(&mut h, "the list to be saved", |h| {
        !h.state().is_operation_busy()
    });
    h.run();
    if h.state().process_log().is_some() {
        click(&mut h, Role::Button, "OK");
    }
    h.run();
    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two"].map(rewritten));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cancelled_pull_with_rebase_points_to_continue_here() {
    let (mut h, dir) = open_remote_fixture("fx-rebase-cut", "");
    Other::new("fx-rebase-cut").push("theirs.txt", "t\n", "Theirs");
    commit_file(&dir, "mine.txt", "m\n", "Mine");

    abort_pull_in_hook(&mut h, &dir, "prepare-commit-msg", "Pull - rebase");
    let text = pull_left(&mut h, &dir, "prepare-commit-msg");
    assert!(
        text.contains("Continue here, not in a terminal: git itself would leave out commit"),
        "{text}"
    );
    assert!(text.contains("\"Continue\" above the history"), "{text}");
    assert!(!text.contains("git rebase --continue"), "{text}");
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the rebase", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(head_subject(&dir), "Mine");
    clean_up("fx-rebase-cut", dir);
}

/// Run git where it is expected to stop: a conflict, a failing `rebase --exec`.
fn git_stops(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git must be installed");
    assert!(!out.status.success(), "git {args:?} went through");
}

/// A worktree fixture with `side` checked out in the proposed folder.
fn open_side_worktree(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
    let (h, dir, side) = open_worktree_fixture(name);
    run(
        &dir,
        &["worktree", "add", "-q", side.to_str().unwrap(), "side"],
    );
    (h, dir, side)
}

/// "Delete selected" for the worktree at `path`; the text of the first question.
fn ask_to_delete(h: &mut Harness<'_, GitExtApp>, path: &Path) -> String {
    worktree_row(h, path);
    click(h, Role::Button, "Delete selected");
    label_with(h, "Are you sure you want to delete the worktree")
}

/// No question is left and no command runs.
fn answered(h: &mut Harness<'_, GitExtApp>) {
    manage_settle(h);
    assert!(!has(h, Role::Button, "Delete") && !has(h, Role::Button, "Delete anyway"));
}

#[test]
fn a_locked_worktree_is_asked_about_and_kept_until_forced() {
    let (mut h, dir, side) = open_side_worktree("wt-locked");
    let lock = [
        "worktree",
        "lock",
        "--reason",
        "on a stick",
        side.to_str().unwrap(),
    ];
    run(&dir, &lock);
    open_worktrees_dialog(&mut h);
    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "is locked: on a stick.");
    escape(&mut h);
    answered(&mut h);
    assert!(side.join("a.txt").exists());
    assert!(worktrees_of(&dir).contains("locked on a stick"));

    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "is locked: on a stick.");
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the locked worktree gone", |_| !side.exists());
    answered(&mut h);
    assert!(!worktrees_of(&dir).contains("refs/heads/side"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_worktree_that_holds_another_one_is_not_removed() {
    let (mut h, dir, side) = open_side_worktree("wt-nested");
    let inner = side.join("inner");
    let add = [
        "worktree",
        "add",
        "-q",
        inner.to_str().unwrap(),
        "-b",
        "inner",
    ];
    run(&dir, &add);
    open_worktrees_dialog(&mut h);
    worktree_row(&mut h, &side);
    click(&mut h, Role::Button, "Delete selected");
    wait_until(&mut h, "the refusal", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(text.contains("holds the worktree"), "{text}");
    assert!(text.contains(&inner.display().to_string()), "{text}");
    click(&mut h, Role::Button, "OK");
    answered(&mut h);
    assert!(inner.join("a.txt").exists());
    for path in [side, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn deleting_warns_of_a_detached_head_nothing_holds_and_of_an_operation() {
    let (mut h, dir, side) = open_side_worktree("wt-warn");
    let merging = gitext_git::suggested_worktree_path(&dir, "merging");
    let _ = std::fs::remove_dir_all(&merging);
    run(&dir, &["branch", "other"]);
    let add = [
        "worktree",
        "add",
        "-q",
        merging.to_str().unwrap(),
        "-b",
        "merging",
    ];
    run(&dir, &add);
    run(&side, &["checkout", "-q", "other"]);
    commit_file(&side, "new.txt", "new\n", "Other work");
    run(
        &merging,
        &["merge", "-q", "--no-ff", "--no-commit", "other"],
    );
    // Detached at a commit `side` still holds: nothing to warn of.
    run(&side, &["checkout", "-q", "--detach", "side"]);
    open_worktrees_dialog(&mut h);
    let text = ask_to_delete(&mut h, &side);
    assert!(
        !text.contains("detached") && !text.contains("in progress"),
        "{text}"
    );
    escape(&mut h);
    answered(&mut h);

    commit_file(&side, "kept.txt", "kept\n", "Only here");
    let head = commit_of(&side, "HEAD");
    let text = ask_to_delete(&mut h, &side);
    assert!(
        text.contains(&format!("detached at {}", &head[..10])),
        "{text}"
    );
    escape(&mut h);
    answered(&mut h);
    let text = ask_to_delete(&mut h, &merging);
    assert!(text.contains("A merge is in progress there"), "{text}");
    escape(&mut h);
    answered(&mut h);
    assert!(side.exists() && merging.exists());
    for path in [side, merging, dir] {
        let _ = std::fs::remove_dir_all(path);
    }
}

#[test]
fn what_appears_after_a_question_about_a_worktree_is_asked_about_again() {
    let (mut h, dir, side) = open_side_worktree("wt-again");
    open_worktrees_dialog(&mut h);

    // A commit on a detached HEAD while the first question is up.
    run(&side, &["checkout", "-q", "--detach"]);
    let text = ask_to_delete(&mut h, &side);
    assert!(!text.contains("detached"), "{text}");
    commit_file(&side, "late.txt", "late\n", "Late");
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(text.contains("detached at"), "{text}");
    escape(&mut h);
    answered(&mut h);
    assert!(side.join("late.txt").exists());

    // A file while the list of files is up.
    write(&side, "first.txt", "1\n");
    ask_to_delete(&mut h, &side);
    click(&mut h, Role::Button, "Delete");
    let text = label_with(&mut h, "Delete it anyway?");
    assert!(
        text.contains("first.txt") && !text.contains("second.txt"),
        "{text}"
    );
    write(&side, "second.txt", "2\n");
    click(&mut h, Role::Button, "Delete anyway");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(
        text.contains("first.txt") && text.contains("second.txt"),
        "{text}"
    );
    assert!(side.join("second.txt").exists() && side.join("first.txt").exists());
    click(&mut h, Role::Button, "Delete anyway");
    wait_for(&mut h, "the worktree gone", |_| !side.exists());
    answered(&mut h);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn pruning_names_the_commits_and_operations_that_would_be_lost() {
    let (mut h, dir, side) = open_side_worktree("wt-prune");
    let rebasing = gitext_git::suggested_worktree_path(&dir, "rebasing");
    let _ = std::fs::remove_dir_all(&rebasing);
    let add = [
        "worktree",
        "add",
        "-q",
        rebasing.to_str().unwrap(),
        "-b",
        "rebasing",
    ];
    run(&dir, &add);
    commit_file(&rebasing, "r.txt", "r\n", "Rebased");
    write(&rebasing, "a.txt", "set aside\n");
    git_stops(
        &rebasing,
        &[
            "-c",
            "rebase.autostash=true",
            "rebase",
            "-q",
            "--no-ff",
            "--exec",
            "false",
            "HEAD~1",
        ],
    );
    let autostash = std::fs::read_to_string(
        dir.join(".git/worktrees")
            .join(rebasing.file_name().unwrap())
            .join("rebase-merge/autostash"),
    )
    .unwrap();
    run(&side, &["checkout", "-q", "--detach"]);
    commit_file(&side, "s.txt", "s\n", "Only here");
    let head = commit_of(&side, "HEAD");
    std::fs::remove_dir_all(&side).unwrap();
    std::fs::remove_dir_all(&rebasing).unwrap();

    open_worktree_list(&mut h, |h| lists_worktree(h, &rebasing));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    let text = label_with(&mut h, "Forget the worktrees whose folder is gone?");
    for part in [
        format!("Its HEAD is at commit {}, which no branch", &head[..10]),
        "A rebase is in progress there.".to_owned(),
        format!("autostash set aside are in commit {}", &autostash[..10]),
        "create a branch at it first".to_owned(),
    ] {
        assert!(text.contains(&part), "{part}: {text}");
    }
    escape(&mut h);
    manage_settle(&mut h);
    assert!(worktrees_of(&dir).contains(&head));

    // Another folder that goes while the question is up is asked about too.
    let late = gitext_git::suggested_worktree_path(&dir, "late");
    let _ = std::fs::remove_dir_all(&late);
    let add = [
        "worktree",
        "add",
        "-q",
        late.to_str().unwrap(),
        "-b",
        "late",
    ];
    run(&dir, &add);
    open_worktree_list(&mut h, |h| lists_worktree(h, &late));
    click(&mut h, Role::MenuItem, "Prune worktrees");
    label_with(&mut h, "Forget the worktrees whose folder is gone?");
    std::fs::remove_dir_all(&late).unwrap();
    click(&mut h, Role::Button, "Prune");
    let text = label_with(&mut h, "It has changed since you were asked.");
    assert!(text.contains(&late.display().to_string()), "{text}");
    assert!(worktrees_of(&dir).contains("refs/heads/late"));
    click(&mut h, Role::Button, "Prune");
    wait_for(&mut h, "the pruning", |_| {
        !worktrees_of(&dir).contains("refs/heads/late")
    });
    manage_settle(&mut h);
    assert!(!worktrees_of(&dir).contains(&head));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_toolbar_list_says_why_it_cannot_be_read() {
    let (mut h, dir, _) = open_worktree_fixture("wt-list-error");
    run(&dir, &["config", "core.repositoryformatversion", "99"]);
    click(&mut h, Role::Button, "Worktree list");
    wait_for(&mut h, "the reason", |h| {
        h.query_all_by_role(Role::MenuItem).any(|n| {
            n.accesskit_node()
                .label()
                .is_some_and(|l| l.contains("repo version"))
        })
    });
    assert!(has(&h, Role::MenuItem, "Manage worktrees..."));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_disabled_remote_is_deleted_with_all_that_belongs_to_it() {
    let (mut h, dir) = open_branch_fixture("rm-delete-off");
    open_remotes_dialog(&mut h);
    click(&mut h, Role::Button, "Deactivate");
    wait_for(&mut h, "the remote inactive", |h| {
        has(h, Role::Button, "Activate")
    });
    manage_settle(&mut h);
    // `git config --get` would take the name of the section for an option.
    let settings = || run(&dir, &["config", "--list", "--local"]);
    assert!(settings().contains("-remote.origin.url="));
    click(&mut h, Role::Button, "Delete");
    label_with(&mut h, "delete the remote \"origin\"");
    click_enabled(&mut h, "Delete");
    wait_for(&mut h, "the remote gone", |_| {
        !settings().contains("-remote.origin.url=")
    });
    manage_settle(&mut h);
    let config = settings();
    assert!(!config.contains("remote.origin."), "{config}");
    assert_eq!(config_of(&dir, "branch.main.remote"), "");
    assert_eq!(run(&dir, &["for-each-ref", "refs/remotes"]).trim(), "");
    assert!(h.state().message_text().is_none());
    clean_up("rm-delete-off", dir);
}

fn checked(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

/// "Manage remotes", and back again after `change` in the remotes dialog.
fn manage_remotes_and_back(
    h: &mut Harness<'_, GitExtApp>,
    change: impl FnOnce(&mut Harness<'_, GitExtApp>),
) {
    click(h, Role::Button, "Manage remotes");
    wait_for_label(h, Role::Button, "Save changes");
    manage_settle(h);
    change(h);
    escape(h);
    wait_for(h, "the dialog again", |h| {
        has(h, Role::Button, "Manage remotes") && !has(h, Role::Button, "Save changes")
    });
    settle(h);
}

/// Delete the remote the dialog shows.
fn delete_shown_remote(h: &mut Harness<'_, GitExtApp>, name: &str) {
    assert_eq!(value_of(h, "Name"), name);
    click(h, Role::Button, "Delete");
    click_enabled(h, "Delete");
    wait_for(h, "the other remote", |h| value_of(h, "Name") == "origin");
    manage_settle(h);
}

#[test]
fn the_pull_dialog_comes_back_from_manage_remotes_as_it_was_left() {
    let (mut h, dir) = open_branch_fixture("rm-keep-pull");
    run(&dir, &["remote", "add", "second", "/nowhere/second.git"]);
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    replace_text(&mut h, "Remote", "second");
    replace_text(&mut h, "Remote branch", "typed-branch");
    click(
        &mut h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes",
    );
    click(&mut h, Role::RadioButton, "Fetch no tag");
    click(&mut h, Role::CheckBox, "Prune remote branches");

    manage_remotes_and_back(&mut h, |_| {});
    assert_eq!(value_of(&h, "Remote"), "second");
    assert_eq!(value_of(&h, "Remote branch"), "typed-branch");
    assert!(checked(
        &h,
        Role::RadioButton,
        "Do not merge, only fetch remote changes"
    ));
    assert!(checked(&h, Role::RadioButton, "Fetch no tag"));
    assert!(checked(&h, Role::CheckBox, "Prune remote branches"));

    // The chosen remote is gone: the default one, the rest as it was.
    manage_remotes_and_back(&mut h, |h| delete_shown_remote(h, "second"));
    assert_eq!(value_of(&h, "Remote"), "origin");
    assert_eq!(value_of(&h, "Remote branch"), "");
    assert!(checked(&h, Role::RadioButton, "Fetch no tag"));
    assert!(checked(&h, Role::CheckBox, "Prune remote branches"));

    // Closed and opened again, it starts anew.
    escape(&mut h);
    press(&mut h, Modifiers::COMMAND, Key::ArrowDown);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    assert!(!checked(&h, Role::CheckBox, "Prune remote branches"));
    clean_up("rm-keep-pull", dir);
}

#[test]
fn the_push_dialog_comes_back_from_manage_remotes_as_it_was_left() {
    let (mut h, dir) = open_branch_fixture("rm-keep-push");
    run(&dir, &["remote", "add", "second", "/nowhere/second.git"]);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    wait_for_label(&mut h, Role::Button, "Manage remotes");
    replace_text(&mut h, "Remote", "second");
    replace_text(&mut h, "to", "elsewhere");
    click(&mut h, Role::Link, "Show options");
    click(&mut h, Role::CheckBox, "Force with lease");

    manage_remotes_and_back(&mut h, |_| {});
    assert_eq!(value_of(&h, "Remote"), "second");
    assert_eq!(value_of(&h, "to"), "elsewhere");
    assert!(checked(&h, Role::CheckBox, "Force with lease"));

    manage_remotes_and_back(&mut h, |h| delete_shown_remote(h, "second"));
    assert_eq!(value_of(&h, "Remote"), "origin");
    assert_eq!(value_of(&h, "to"), "main");
    assert!(checked(&h, Role::CheckBox, "Force with lease"));
    clean_up("rm-keep-push", dir);
}

/// Make `git stash` wait, at the moment it writes `refs/stash`, until [`release_stash`].
fn hold_stash(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let hook = dir.join(".git/hooks/reference-transaction");
    // It gives up after 30 seconds, so that a failing test leaves nothing behind.
    let script = "#!/bin/sh\ngrep -q refs/stash || exit 0\ni=0\n\
                  while [ ! -e .git/go ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done\n";
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, script).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn release_stash(dir: &Path) {
    std::fs::write(dir.join(".git/go"), "").unwrap();
}

/// Ask for the remotes dialog through whatever lies over the menu bar.
fn force_remotes_dialog(h: &mut Harness<'_, GitExtApp>) {
    h.get_by_role_and_label(Role::Button, "Repository")
        .click_accesskit();
    h.step();
    h.step();
    wait_for_label(h, Role::MenuItem, "Remote repositories...");
    h.get_by_role_and_label(Role::MenuItem, "Remote repositories...")
        .click_accesskit();
    for _ in 0..5 {
        h.step();
    }
}

#[test]
fn the_remotes_dialog_is_refused_while_a_stash_command_runs() {
    let (dir, conf) = make_stash_repo("rm-while-stash");
    run(&dir, &["config", "core.hooksPath", ".git/hooks"]);
    hold_stash(&dir);
    let mut h = open_configured(&conf, &dir);
    // The toolbar's stash, then the Stash window's.
    for window in [false, true] {
        let _ = std::fs::remove_file(dir.join(".git/go"));
        // Not the same twice: two equal stashes made within a second are one commit.
        write(&dir, "a.txt", &format!("changed, window: {window}\n"));
        if window {
            click(&mut h, Role::Button, "Manage stashes");
            stash_button(&mut h, "Stash all changes");
        } else {
            stash_menu(&mut h, "Stash");
        }
        wait_for(&mut h, "the command", |h| h.state().is_stash_busy());
        force_remotes_dialog(&mut h);
        assert!(!has(&h, Role::Button, "Save changes"), "window: {window}");
        assert!(h.state().is_stash_busy() && !h.state().is_manage_busy());
        if window {
            // "Manage remotes" of a pull dialog is refused the same way: the dialog stays.
            // (`press` would wait for the spinner to stop.)
            h.key_press_modifiers(Modifiers::COMMAND, Key::ArrowDown);
            wait_for_label(&mut h, Role::Button, "Manage remotes");
            h.get_by_role_and_label(Role::Button, "Manage remotes")
                .click_accesskit();
            for _ in 0..5 {
                h.step();
            }
            wait_for(&mut h, "the pull dialog back", |h| {
                has(h, Role::Button, "Manage remotes") && !h.state().is_remote_busy()
            });
            assert!(!has(&h, Role::Button, "Save changes"));
            h.key_press(Key::Escape);
            for _ in 0..3 {
                h.step();
            }
            assert!(!has(&h, Role::Button, "Manage remotes"));
        }

        release_stash(&dir);
        wait_stashes(&mut h, &dir, if window { 2 } else { 1 });
        settle(&mut h);
        // The same clicks open it once nothing runs.
        force_remotes_dialog(&mut h);
        wait_for_label(&mut h, Role::Button, "Save changes");
        manage_settle(&mut h);
        escape(&mut h);
        wait_for(&mut h, "the dialog closed", |h| {
            !has(h, Role::Button, "Save changes")
        });
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_step_another_program_has_committed_is_taken_over_only_after_a_question() {
    let dir = make_rebase_repo("rb-unsettled");
    let mut other = Elsewhere::reword(&dir);
    let done = std::fs::read(dir.join(".git/rebase-merge/done")).unwrap();
    let mut h = open_ops(&dir);

    // Cancel is the default of each.
    click(&mut h, Role::Button, "Continue");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Continue here", Key::Enter);
    click(&mut h, Role::Button, "Skip");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Skip commit", Key::Enter);
    click(&mut h, Role::Button, "Abort");
    let text = label_with(&mut h, ELSEWHERE);
    assert!(text.contains("Abort the rebase?"), "{text}");
    dismiss(&mut h, "Abort the rebase", Key::Enter);
    assert!(other.is_running());
    assert_eq!(
        std::fs::read(dir.join(".git/rebase-merge/done")).unwrap(),
        done
    );

    drop(other);
    click(&mut h, Role::Button, "Continue");
    click(&mut h, Role::Button, "Continue here");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir).len(), 3);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_own_cancel_after_the_commit_of_a_step_is_continued_without_a_question() {
    let dir = make_rebase_repo("rb-own-unsettled");
    hook(
        &dir.join(".git/hooks"),
        "post-commit",
        "touch .git/in-hook; exec sleep 60",
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the hook", |_| dir.join(".git/in-hook").exists());
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "the cancel", |app| {
        !app.is_operation_busy() && app.process_log().is_some_and(|l| l.contains("Aborted"))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    std::fs::remove_file(dir.join(".git/hooks/post-commit")).unwrap();

    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cut_off_step_without_a_commit_offers_no_skip() {
    let dir = make_rebase_repo("rb-no-skip");
    let stop = "sequence.editor=sed -i '1i break'";
    run(&dir, &["-c", stop, "rebase", "-q", "-i", "main"]);
    // As if a `label` after the stop had been cut off.
    let done = dir.join(".git/rebase-merge/done");
    let steps = std::fs::read_to_string(&done).unwrap();
    std::fs::write(&done, steps + "label here\n").unwrap();
    let mut h = open_ops(&dir);
    label_with(&mut h, "stopped in the middle of the step that was cut off");
    assert!(has(&h, Role::Button, "Continue"));
    assert!(has(&h, Role::Button, "Abort"));
    assert!(!has(&h, Role::Button, "Skip"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_left_panel_rebases_onto_a_branch_and_a_tag_and_names_the_branch_up_to_date() {
    let dir = make_rebase_repo("rb-panel");
    run(&dir, &["tag", "onto-here", "main"]);
    let old = commit_of(&dir, "topic");
    let mut h = open_ops(&dir);
    for (node, item) in [
        ("refs/heads/main", "Rebase current branch on this branch..."),
        (
            "refs/tags/onto-here",
            "Rebase current branch on this tag revision...",
        ),
    ] {
        run(&dir, &["reset", "-q", "--hard", &old]);
        key(&mut h, Key::F5);
        wait_until(&mut h, "the history", loaded);
        h.run();
        if node.starts_with("refs/tags/") {
            click(&mut h, Role::TreeItem, "Tags");
        }
        pick_from_menu(&mut h, Role::TreeItem, node, item);
        wait_for_label(&mut h, Role::Button, "Rebase");
        h.run();
        click(&mut h, Role::Button, "Rebase");
        rebase_report(&mut h);
        assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    }

    pick_from_menu(
        &mut h,
        Role::TreeItem,
        "refs/heads/main",
        "Rebase current branch on this branch...",
    );
    wait_for_label(&mut h, Role::Button, "Rebase");
    h.run();
    click(&mut h, Role::Button, "Rebase");
    let text = close_message(&mut h);
    assert_eq!(
        text,
        "Current branch topic is up to date.\nNothing to rebase."
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// git lets all of these through, from a rebase or a merge started in a terminal too.
#[test]
fn nothing_else_is_checked_out_while_an_operation_is_in_progress() {
    let dir = make_rebase_repo("rb-no-checkout");
    run(&dir, &["branch", "-q", "other", "main~1"]);
    run(&dir, &["tag", "base", "main~1"]);
    let stop = "sequence.editor=sed -i '1i break'";
    run(&dir, &["-c", stop, "rebase", "-q", "-i", "main"]);
    let head = commit_of(&dir, "HEAD");
    let mut h = open_ops(&dir);
    let refused = |h: &mut Harness<'_, GitExtApp>, operation: &str| {
        let text = close_message(h);
        assert!(
            text.starts_with(&format!("A {operation} is in progress")),
            "{text}"
        );
        assert!(text.contains("Continue or Abort in the bar"), "{text}");
        h.run();
        if has(h, Role::Button, "Close") {
            click(h, Role::Button, "Close");
        }
        h.run();
    };

    double_click(&mut h, (Role::TreeItem, "refs/heads/other"));
    refused(&mut h, "rebase");
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    replace_text(&mut h, "Branch name", "new");
    click(&mut h, Role::Button, "Create branch");
    refused(&mut h, "rebase");
    click(&mut h, Role::TreeItem, "Tags");
    let item = "Checkout tag revision...";
    pick_from_menu(&mut h, Role::TreeItem, "refs/tags/base", item);
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.run();
    click(&mut h, Role::Button, "Checkout");
    refused(&mut h, "rebase");
    assert_eq!(head_branch(&dir), "HEAD");
    assert_eq!(commit_of(&dir, "HEAD"), head);
    assert_eq!(branches(&dir), ["main", "other", "topic"]);

    // A merge without a conflict: git would drop it.
    run(&dir, &["rebase", "--abort"]);
    run(&dir, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
    key(&mut h, Key::F5);
    wait_until(&mut h, "the history", loaded);
    h.run();
    double_click(&mut h, (Role::TreeItem, "refs/heads/other"));
    wait_for_label(&mut h, Role::Button, "Checkout");
    h.run();
    click(&mut h, Role::Button, "Checkout");
    refused(&mut h, "merge");
    assert_eq!(head_branch(&dir), "topic");
    assert!(git_keeps(&dir, "MERGE_HEAD"));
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

/// Through accesskit: an embedded window may lie over the toolbar.
fn click_below(h: &mut Harness<'_, GitExtApp>, label: &str) {
    wait_for_label(h, Role::Button, label);
    h.get_by_role_and_label(Role::Button, label)
        .click_accesskit();
    h.step();
    h.step();
}

#[test]
fn the_commit_dialog_reads_again_after_a_stash_of_the_stash_window() {
    let (dir, conf) = make_stash_repo("commit-after-stash");
    let mut h = open_configured(&conf, &dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .type_text("typed by hand");
    h.run();
    click_file(&mut h, UNSTAGED, "new.txt");
    h.run();

    click_below(&mut h, "Manage stashes");
    stash_button(&mut h, "Stash all changes");
    wait_stashes(&mut h, &dir, 1);
    let tracked_gone = |h: &Harness<'_, GitExtApp>| !files(h, UNSTAGED).contains(&"a.txt".into());
    wait_for(&mut h, "the commit dialog to read again", tracked_gone);

    h.get_by_role_and_label(Role::Button, "Stash options")
        .click_accesskit();
    h.step();
    h.step();
    h.get_by_role_and_label(Role::MenuItem, "Stash pop")
        .click_accesskit();
    wait_stashes(&mut h, &dir, 0);
    wait_files(&mut h, &["a.txt", "new.txt"], &[]);
    let message = h.get_by_role_and_label(Role::MultilineTextInput, "Commit message");
    assert_eq!(
        message.accesskit_node().value().as_deref(),
        Some("typed by hand")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_commit_dialog_reads_again_when_it_gets_the_focus_back() {
    let dir = make_commit_repo("commit-focus");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    wait_for(&mut h, "the patch", |h| diff_line(h, "+TWO").is_some());
    click_line(&mut h, "+TWO", Modifiers::NONE);

    std::fs::write(dir.join("later.txt"), "later\n").unwrap();
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    wait_files(&mut h, &["a.txt", "later.txt"], &[]);
    h.run();
    // The same patch is still there, its selected line too.
    let line = diff_line(&h, "+TWO").unwrap();
    assert_eq!(
        line.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn remotes_without_fetched_branches_are_in_the_side_panel() {
    let (mut h, dir) = open_branch_fixture("rm-empty");
    let url = config_of(&dir, "remote.origin.url");
    for name in ["zz", "backup"] {
        run(&dir, &["remote", "add", name, &url]);
    }
    h.key_press(Key::F5);
    wait_for_label(&mut h, Role::TreeItem, "zz");
    let top = |h: &Harness<'_, GitExtApp>, name: &str| {
        h.get_by_role_and_label(Role::TreeItem, name).rect().top()
    };
    assert!(top(&h, "backup") < top(&h, "origin"));
    assert!(top(&h, "origin") < top(&h, "zz"));

    // With its menu: fetching brings its branches, under the one row.
    pick_from_menu(&mut h, Role::TreeItem, "backup", "Fetch");
    wait_for(&mut h, "the fetch", |_| {
        run(&dir, &["for-each-ref", "refs/remotes"]).contains("backup/main")
    });
    manage_settle(&mut h);
    assert_eq!(
        h.query_all_by_role_and_label(Role::TreeItem, "backup")
            .count(),
        1
    );
    clean_up("rm-empty", dir);
}

#[test]
fn stashing_does_not_end_an_unfinished_merge_or_rebase() {
    let dir = make_conflict_repo("st-merging");
    for file in ["a.txt", "b.txt"] {
        write(&dir, file, "resolved\n");
    }
    run(&dir, &["add", "a.txt", "b.txt"]);
    write(&dir, "noeol.txt", "a\nchanged");
    let mut h = open_ops(&dir);

    stash_menu(&mut h, "Stash");
    expect_message(
        &mut h,
        "A merge is in progress: stashing now would end it without its commit.",
    );
    assert!(dir.join(".git/MERGE_HEAD").exists());
    assert!(stashes(&dir).is_empty());

    // Selected files may be stashed: git keeps the merge.
    click(&mut h, Role::Button, "Manage stashes");
    stash_button(&mut h, "Stash all changes");
    label_with(&mut h, "A merge is in progress");
    click(&mut h, Role::Button, "OK");
    stash_file(&mut h, "noeol.txt");
    stash_button(&mut h, "Stash selected changes");
    wait_stashes(&mut h, &dir, 1);
    assert!(dir.join(".git/MERGE_HEAD").exists());
    let _ = std::fs::remove_dir_all(dir);

    // A rebase stopped at a conflict, resolved.
    let dir = make_conflict_repo("st-rebasing");
    run(&dir, &["merge", "--abort"]);
    run(&dir, &["checkout", "-q", "other"]);
    let rebase = Command::new("git")
        .args(["rebase", "main"])
        .current_dir(&dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(!rebase.status.success(), "the rebase must conflict");
    for file in ["a.txt", "b.txt"] {
        write(&dir, file, "resolved\n");
    }
    run(&dir, &["add", "a.txt", "b.txt"]);
    let mut h = open_ops(&dir);
    stash_menu(&mut h, "Stash");
    expect_message(
        &mut h,
        "A rebase is in progress: stashing now would take the changes of its unfinished commit",
    );
    assert!(stashes(&dir).is_empty());
    assert_eq!(text_of(&dir, "a.txt"), "resolved\n");
    let _ = std::fs::remove_dir_all(dir);
}

/// What a window manager does when the close button is pressed.
fn close_the_window(h: &mut Harness<'_, GitExtApp>) {
    h.input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    h.step();
}

/// Whether the last frame asked for `command` for the main window.
fn told_the_window(h: &Harness<'_, GitExtApp>, command: &egui::ViewportCommand) -> bool {
    h.output().viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(command)
}

#[test]
fn closing_the_window_asks_while_git_writes() {
    let dir = make_commit_repo("quit-running");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    // A commit that lasts until the test lets it end.
    let hooks = dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(
        hooks.join("pre-commit"),
        "#!/bin/sh\n: >.git/in-hook\nwhile [ ! -e .git/go ]; do sleep 0.02; done\n",
    )
    .unwrap();
    std::fs::set_permissions(
        hooks.join("pre-commit"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let mut h = open_app(&dir);
    h.state_mut().set_quit_scope(dir.clone());
    let cancel_close = egui::ViewportCommand::CancelClose;

    // Nothing runs: the window closes.
    wait_until(&mut h, "the status", |app| {
        app.repo().is_some_and(|r| r.status().is_some())
    });
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &cancel_close));

    open_commit_dialog(&mut h);
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .type_text("slow");
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    let start = Instant::now();
    while !dir.join(".git/in-hook").exists() {
        assert!(start.elapsed() < Duration::from_secs(30), "no commit");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }

    // Cancel is the default: Enter keeps the application open.
    const QUESTION: &str = "git commit is still running. Quitting stops it halfway.";
    close_the_window(&mut h);
    assert!(told_the_window(&h, &cancel_close));
    h.step();
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.key_press(Key::Enter);
    h.step();
    h.step();
    assert!(!has(&h, Role::Label, QUESTION));

    close_the_window(&mut h);
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.get_by_role_and_label(Role::Button, "Quit").click();
    h.step();
    assert!(told_the_window(&h, &egui::ViewportCommand::Close));
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &cancel_close));

    std::fs::write(dir.join(".git/go"), "").unwrap();
    wait_for(&mut h, "the commit", |_| {
        run(&dir, &["log", "-1", "--format=%s"]).trim() == "slow"
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_quit_question_lies_over_the_process_window_and_takes_its_escape() {
    let (mut h, dir) = open_branch_fixture("quit-fetch");
    h.state_mut().set_quit_scope(dir.clone());
    let pid = dir.join(".git/slow-pid");
    let slow = dir.join(".git/slow-upload-pack");
    hook(
        &dir.join(".git"),
        "slow-upload-pack",
        &format!(": >'{}'\nexec sleep 60", pid.display()),
    );
    run(
        &dir,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );
    pull_menu(&mut h, "Fetch");
    wait_until(&mut h, "upload-pack to start", |_| pid.exists());

    const QUESTION: &str = "git fetch is still running. Quitting stops it halfway.";
    close_the_window(&mut h);
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.key_press(Key::Escape);
    h.step();
    h.step();
    assert!(!has(&h, Role::Label, QUESTION));
    // Escape did not reach the process window under it, where it would abort.
    assert!(h.state().is_remote_busy());
    assert!(!h.state().process_log().unwrap().contains("Aborted"));

    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &egui::ViewportCommand::CancelClose));
    clean_up("quit-fetch", dir);
}

// Whether `git stash list` is worth starting is told from the files.
#[test]
fn a_packed_stash_and_one_in_a_reftable_are_listed() {
    let (dir, conf) = make_stash_repo("st-packed");
    run(&dir, &["stash", "push", "-q"]);
    run(&dir, &["pack-refs", "--all"]);
    assert!(!dir.join(".git/refs/stash").exists());
    let mut h = open_configured(&conf, &dir);
    show_stash_nodes(&mut h, &dir);
    let _ = std::fs::remove_dir_all(dir);

    let dir = temp_dir("st-reftable");
    // git 2.45 and newer.
    let made = Command::new("git")
        .args(["init", "-q", "-b", "main", "--ref-format=reftable"])
        .current_dir(&dir)
        .output()
        .unwrap();
    if made.status.success() {
        run(&dir, &["config", "user.name", "Grace Hopper"]);
        run(&dir, &["config", "user.email", "grace@example.com"]);
        write(&dir, "a.txt", "one\n");
        run(&dir, &["add", "a.txt"]);
        run(&dir, &["commit", "-q", "-m", "Base"]);
        write(&dir, "a.txt", "two\n");
        run(&dir, &["stash", "push", "-q"]);
        let mut h = open_app(&dir);
        show_stash_nodes(&mut h, &dir);
    }
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------------------------
// The settings dialog
// ---------------------------------------------------------------------------------------------

/// A repository, a settings directory and a global git configuration of its own: a test of the
/// dialog must not touch the user's.
struct Settings {
    repo: PathBuf,
    conf: PathBuf,
    global: PathBuf,
}

fn settings_fixture(name: &str) -> Settings {
    let repo = make_commit_repo(name);
    let conf = repo.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let global = repo.join(".git/test-global");
    Settings { repo, conf, global }
}

impl Settings {
    fn options(&self, repo: Option<&Path>) -> AppOptions {
        let env = [
            ("GIT_CONFIG_GLOBAL", self.global.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ];
        AppOptions {
            git_env: env.map(|(key, value)| (key.to_owned(), value)).to_vec(),
            ..options(Some(&self.conf), repo)
        }
    }

    /// The app on the repository.
    fn app(&self) -> Harness<'static, GitExtApp> {
        open_with(self.options(Some(&self.repo)))
    }

    /// The app on the start page.
    fn start_page(&self) -> Harness<'static, GitExtApp> {
        let mut h = harness(GitExtApp::with_options(self.options(None)));
        h.run();
        h
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.conf.join(name)).unwrap_or_default()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.conf.join(name), text).unwrap();
    }

    /// Every settings file and both git configurations.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&self.conf)
            .unwrap()
            .map(|e| e.unwrap().path())
            // Geometry is state of the window, not a setting.
            .filter(|p| !p.ends_with("window.txt"))
            .collect();
        paths.extend([self.global.clone(), self.repo.join(".git/config")]);
        paths.sort();
        paths
            .into_iter()
            .map(|p| (p.clone(), std::fs::read(p).unwrap_or_default()))
            .collect()
    }

    /// The values of `key` in the global file, or in the repository's.
    fn git_values(&self, global: bool, key: &str) -> Vec<String> {
        let file = if global {
            self.global.clone()
        } else {
            self.repo.join(".git/config")
        };
        let out = Command::new("git")
            .args(["config", "--file"])
            .arg(file)
            .args(["--get-all", key])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn settings_open(h: &Harness<'_, GitExtApp>) -> bool {
    has(h, Role::Button, "Apply") && has(h, Role::Button, "Appearance")
}

fn open_settings(h: &mut Harness<'_, GitExtApp>) {
    press(h, Modifiers::COMMAND, Key::Comma);
    wait_for(h, "the settings dialog", settings_open);
    h.run();
}

fn settings_button(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::Button, label);
    h.run();
}

fn is_checked(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

fn tick(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    click(h, role, label);
    h.run();
}

/// Pick `item` in the drop-down list `name`.
fn pick_choice(h: &mut Harness<'_, GitExtApp>, name: &str, item: &str) {
    click(h, Role::ComboBox, name);
    h.run();
    click(h, Role::ListBoxOption, item);
    h.run();
}

fn choice_of(h: &Harness<'_, GitExtApp>, name: &str) -> String {
    h.get_by_role_and_label(Role::ComboBox, name)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

#[test]
fn both_entries_and_the_shortcut_open_the_settings() {
    let fx = settings_fixture("set-open");
    let mut h = fx.start_page();
    // Ctrl+comma, and Escape closes.
    open_settings(&mut h);
    assert!(has(&h, Role::Label, "Settings - General"));
    key(&mut h, Key::Escape);
    assert!(!settings_open(&h));
    // The gear of the toolbar; a click beside the dialog does not close it.
    click(&mut h, Role::Button, "Settings (Ctrl+,)");
    h.run();
    assert!(settings_open(&h));
    h.drag_at(egui::pos2(5.0, 300.0));
    h.drop_at(egui::pos2(5.0, 300.0));
    h.run();
    assert!(settings_open(&h));
    settings_button(&mut h, "Cancel");
    assert!(!settings_open(&h));
    // Tools > Settings...
    h.get_by_label("Tools").click_accesskit();
    h.run();
    h.get_by_label_contains("Settings...").click();
    h.run();
    assert!(settings_open(&h));
    // Without a repository there is no local configuration.
    settings_button(&mut h, "Config");
    assert!(button_disabled_of(
        &h,
        Role::RadioButton,
        "Local for current repository"
    ));
    assert!(!button_disabled_of(
        &h,
        Role::RadioButton,
        "Global for all repositories"
    ));
    // And the global one can be written.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    replace_text(&mut h, "User name", "Start Page");
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));
    assert_eq!(fx.git_values(true, "user.name"), ["Start Page"]);
    let _ = std::fs::remove_dir_all(fx.repo);
}

fn button_disabled_of(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
}

#[test]
fn settings_apply_at_once_survive_a_restart_and_keep_unknown_lines() {
    let fx = settings_fixture("set-apply");
    fx.write("stash.txt", "future_stash=1\n");
    fx.write("remote.txt", "close_process_dialog=yes\nfuture_remote=2\n");
    fx.write("theme.txt", "future_theme=3\n");
    fx.write("grid.txt", "future_grid=4\n");
    fx.write("checkout.txt", "future_checkout=5\n");
    fx.write("operations.txt", "future_operations=6\n");
    fx.write("clone.txt", "future_clone=7\nsource=/kept\n");
    let mut h = fx.app();
    // The row that the dialog is going to hide is the selected one.
    click(&mut h, Role::ListItem, "Working directory");
    h.run();
    open_settings(&mut h);

    tick(
        &mut h,
        Role::CheckBox,
        "Show stash count on status bar in browse window",
    );
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Close Process dialog when process succeeds"
    ));
    tick(
        &mut h,
        Role::CheckBox,
        "Close Process dialog when process succeeds",
    );
    tick(
        &mut h,
        Role::CheckBox,
        "Initialize all submodules after cloning",
    );
    pick_choice(&mut h, "Default pull action", "Pull - rebase");
    replace_text(&mut h, "Default clone destination", "/somewhere/else");
    settings_button(&mut h, "Appearance");
    tick(&mut h, Role::RadioButton, "Dark theme");
    tick(&mut h, Role::CheckBox, "Show artificial commits");
    tick(&mut h, Role::CheckBox, "Draw non relatives text gray");
    settings_button(&mut h, "Confirmations");
    tick(&mut h, Role::CheckBox, "Drop stash");
    pick_choice(&mut h, "Changes stashed by a checkout", "Apply it again");
    settings_button(&mut h, "Detailed");
    tick(&mut h, Role::RadioButton, "Stash");
    tick(&mut h, Role::CheckBox, "Always create a new merge commit");
    // Nothing is in effect before Apply.
    assert!(!is_dark(&h));
    assert_eq!(fx.file("theme.txt"), "future_theme=3\n");
    assert!(has(&h, Role::ListItem, "Working directory"));

    // Another instance writes in between.
    fx.write("stash.txt", "future_stash=1\nkeep_index=yes\n");
    settings_button(&mut h, "Apply");
    assert!(settings_open(&h), "Apply leaves it open");
    assert!(is_dark(&h));
    wait_for(&mut h, "no artificial rows", |h| {
        loaded(h.state()) && !has(h, Role::ListItem, "Working directory")
    });
    assert_eq!(
        fx.file("stash.txt"),
        "future_stash=1\nkeep_index=yes\ndrop_without_asking=yes\nshow_count=yes\n"
    );
    assert_eq!(
        fx.file("remote.txt"),
        "close_process_dialog=no\nfuture_remote=2\ndefault_pull=rebase\n"
    );
    assert_eq!(fx.file("theme.txt"), "future_theme=3\ntheme=dark\n");
    assert_eq!(
        fx.file("grid.txt"),
        "future_grid=4\nshow_artificial_commits=no\ndraw_non_relatives_text_gray=yes\n"
    );
    assert_eq!(
        fx.file("checkout.txt"),
        "future_checkout=5\nlocal_changes=stash\npop_stash=yes\n"
    );
    assert_eq!(
        fx.file("operations.txt"),
        "future_operations=6\nmerge_no_ff=yes\n"
    );
    assert_eq!(
        fx.file("clone.txt"),
        "future_clone=7\nsource=/kept\ndestination=/somewhere/else\nsubmodules=no\n"
    );
    // What the other instance wrote is shown now.
    settings_button(&mut h, "General");
    assert!(is_checked(&h, Role::CheckBox, "Keep index when stashing"));
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));

    // The merge dialog opens with the choice.
    press(&mut h, Modifiers::COMMAND, Key::M);
    wait_for_label(
        &mut h,
        Role::RadioButton,
        "Always create a new merge commit",
    );
    assert!(is_checked(
        &h,
        Role::RadioButton,
        "Always create a new merge commit"
    ));
    key(&mut h, Key::Escape);

    // A new start from the same files.
    drop(h);
    let mut h = fx.app();
    assert!(is_dark(&h));
    assert!(!has(&h, Role::ListItem, "Working directory"));
    open_settings(&mut h);
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Show stash count on status bar in browse window"
    ));
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Close Process dialog when process succeeds"
    ));
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Initialize all submodules after cloning"
    ));
    assert_eq!(choice_of(&h, "Default pull action"), "Pull - rebase");
    assert_eq!(value_of(&h, "Default clone destination"), "/somewhere/else");
    settings_button(&mut h, "Appearance");
    assert!(is_checked(&h, Role::RadioButton, "Dark theme"));
    assert!(!is_checked(&h, Role::CheckBox, "Show artificial commits"));
    settings_button(&mut h, "Confirmations");
    assert!(!is_checked(&h, Role::CheckBox, "Drop stash"));
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Rebase on top of selected commit"
    ));
    assert_eq!(
        choice_of(&h, "Changes stashed by a checkout"),
        "Apply it again"
    );
    assert_eq!(choice_of(&h, "When a push is rejected"), "Ask");
    // "Don't ask again" answers can be turned back on, and defaults taken back.
    tick(&mut h, Role::CheckBox, "Drop stash");
    pick_choice(
        &mut h,
        "Changes stashed by a checkout",
        "Ask whether to apply it",
    );
    settings_button(&mut h, "Appearance");
    tick(&mut h, Role::CheckBox, "Show artificial commits");
    settings_button(&mut h, "OK");
    assert_eq!(
        fx.file("checkout.txt"),
        "future_checkout=5\nlocal_changes=stash\n"
    );
    assert_eq!(
        fx.file("stash.txt"),
        "future_stash=1\nkeep_index=yes\nshow_count=yes\n"
    );
    wait_for_label(&mut h, Role::ListItem, "Working directory");
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn cancel_leaves_every_file_and_the_theme_as_they_were() {
    let fx = settings_fixture("set-cancel");
    fx.write("remote.txt", "close_process_dialog=yes\nfuture=1\n");
    fx.write("theme.txt", "theme=light\n");
    std::fs::write(&fx.global, "[user]\n\tname = Keep Me\n").unwrap();
    let mut h = fx.app();
    for escape in [false, true] {
        let before = fx.files();
        open_settings(&mut h);
        tick(&mut h, Role::CheckBox, "Include untracked files in stash");
        pick_choice(&mut h, "Default pull action", "Fetch all");
        settings_button(&mut h, "Appearance");
        tick(&mut h, Role::RadioButton, "Dark theme");
        tick(&mut h, Role::CheckBox, "Show artificial commits");
        assert!(!is_dark(&h), "no preview, as in GE");
        settings_button(&mut h, "Config");
        tick(&mut h, Role::RadioButton, "Global for all repositories");
        replace_text(&mut h, "User name", "Changed");
        if escape {
            key(&mut h, Key::Escape);
        } else {
            settings_button(&mut h, "Cancel");
        }
        assert!(!settings_open(&h));
        assert_eq!(fx.files(), before);
        assert!(!is_dark(&h));
    }
    open_settings(&mut h);
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Include untracked files in stash"
    ));
    assert_eq!(choice_of(&h, "Default pull action"), "Pull - merge");
    // OK without a change writes nothing either.
    let before = fx.files();
    settings_button(&mut h, "OK");
    assert_eq!(fx.files(), before);
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn the_view_menu_and_the_dialog_agree_on_the_theme() {
    let fx = settings_fixture("set-theme");
    let mut h = fx.app();
    pick_theme(&mut h, "Dark theme");
    open_settings(&mut h);
    settings_button(&mut h, "Appearance");
    assert!(is_checked(&h, Role::RadioButton, "Dark theme"));
    tick(&mut h, Role::RadioButton, "Light theme");
    settings_button(&mut h, "OK");
    assert!(!is_dark(&h));
    h.get_by_label("View").click_accesskit();
    h.run();
    assert!(is_checked(&h, Role::RadioButton, "Light theme"));
    key(&mut h, Key::Escape);
    let _ = std::fs::remove_dir_all(fx.repo);
}

/// Select all of the field and delete it.
fn empty_field(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::TextInput, label);
    press(h, Modifiers::COMMAND, Key::A);
    key(h, Key::Delete);
    assert_eq!(value_of(h, label), "");
}

#[test]
fn git_configuration_is_shown_and_written_by_level() {
    let fx = settings_fixture("set-git");
    std::fs::write(
        &fx.global,
        "[user]\n\tname = Global Name\n\temail = global@example.com\n[core]\n\tautocrlf = yes\n\
         [merge]\n\ttool = one\n\ttool = two\n[other]\n\tkey = stays\n",
    )
    .unwrap();
    run(&fx.repo, &["config", "user.email", "local@example.com"]);
    run(&fx.repo, &["config", "--unset", "user.name"]);
    let mut h = fx.app();
    open_settings(&mut h);
    settings_button(&mut h, "Config");
    // Effective: what git uses, and nothing to change.
    assert!(is_checked(&h, Role::RadioButton, "Effective"));
    assert_eq!(value_of(&h, "User name"), "Global Name");
    assert_eq!(value_of(&h, "User email"), "local@example.com");
    assert!(button_disabled_of(&h, Role::TextInput, "User name"));

    tick(&mut h, Role::RadioButton, "Global for all repositories");
    assert_eq!(value_of(&h, "User email"), "global@example.com");
    assert_eq!(value_of(&h, "Mergetool"), "one, two");
    assert!(button_disabled_of(&h, Role::TextInput, "Mergetool"));
    label_with(&mut h, "merge.tool has 2 values here");
    let crlf = |word: &str| format!("(\"core.autocrlf\" is set to \"{word}\")");
    let radio = |h: &Harness<'_, GitExtApp>, word: &str| {
        h.get_by_label_contains(&crlf(word))
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    assert!(radio(&h, "true"), "\"yes\" is true");
    h.get_by_label_contains(&crlf("input")).click();
    h.run();
    replace_text(&mut h, "User name", "New Name");
    replace_text(&mut h, "Editor", "vim --nofork");
    replace_text(&mut h, "Path to commit template", "~/template");

    tick(&mut h, Role::RadioButton, "Local for current repository");
    assert_eq!(value_of(&h, "User name"), "");
    assert_eq!(value_of(&h, "User email"), "local@example.com");
    empty_field(&mut h, "User email");
    replace_text(&mut h, "Difftool", "meld");
    // The other level keeps what was typed there.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    assert_eq!(value_of(&h, "User name"), "New Name");

    settings_button(&mut h, "Apply");
    assert!(!has(&h, Role::Label, "Settings"), "no error box");
    assert_eq!(fx.git_values(true, "user.name"), ["New Name"]);
    assert_eq!(fx.git_values(true, "user.email"), ["global@example.com"]);
    assert_eq!(fx.git_values(true, "core.editor"), ["vim --nofork"]);
    assert_eq!(fx.git_values(true, "core.autocrlf"), ["input"]);
    assert_eq!(fx.git_values(true, "commit.template"), ["~/template"]);
    assert_eq!(fx.git_values(true, "merge.tool"), ["one", "two"]);
    assert_eq!(fx.git_values(true, "other.key"), ["stays"]);
    assert!(fx.git_values(false, "user.email").is_empty());
    assert_eq!(fx.git_values(false, "diff.tool"), ["meld"]);
    assert!(fx.git_values(false, "user.name").is_empty());
    tick(&mut h, Role::RadioButton, "Effective");
    assert_eq!(value_of(&h, "User email"), "global@example.com");

    // Emptied, a value is unset. What another program changed meanwhile is left alone.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    empty_field(&mut h, "Editor");
    run(
        &fx.repo,
        &["config", "--file", ".git/test-global", "user.name", "Other"],
    );
    settings_button(&mut h, "OK");
    assert!(fx.git_values(true, "core.editor").is_empty());
    assert_eq!(fx.git_values(true, "user.name"), ["Other"]);
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn what_cannot_be_saved_is_told_and_the_dialog_keeps_the_input() {
    let fx = settings_fixture("set-fail");
    // A file that cannot be read: said when the dialog opens.
    std::fs::create_dir(fx.conf.join("grid.txt")).unwrap();
    let mut h = fx.app();
    open_settings(&mut h);
    label_with(&mut h, "Cannot read");
    key(&mut h, Key::Escape);
    assert!(settings_open(&h), "Escape closes the error box only");
    assert!(label_containing(&h, "Cannot read").is_none());
    std::fs::remove_dir(fx.conf.join("grid.txt")).unwrap();

    // A file that cannot be written.
    fx.write("stash.txt", "");
    let mode = |mode| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            fx.conf.join("stash.txt"),
            std::fs::Permissions::from_mode(mode),
        )
        .unwrap();
    };
    mode(0o444);
    tick(
        &mut h,
        Role::CheckBox,
        "Show stash count on status bar in browse window",
    );
    settings_button(&mut h, "OK");
    label_with(&mut h, "Cannot save");
    h.run();
    assert!(disabled(&h, Role::Button, "Apply"), "grey behind the box");
    // Enter closes the box and does not reach the dialog under it, which would try again.
    key(&mut h, Key::Enter);
    h.run();
    assert!(settings_open(&h));
    assert!(!disabled(&h, Role::Button, "Apply"));
    assert!(label_containing(&h, "Cannot save").is_none());
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Show stash count on status bar in browse window"
    ));
    mode(0o644);
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));
    assert_eq!(fx.file("stash.txt"), "show_count=yes\n");

    // git cannot write its file.
    let fx2 = Settings {
        global: fx.repo.join(".git/no-such-folder/config"),
        repo: fx.repo.clone(),
        conf: fx.conf.clone(),
    };
    drop(h);
    let mut h = fx2.app();
    open_settings(&mut h);
    settings_button(&mut h, "Config");
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    replace_text(&mut h, "User name", "Nowhere");
    settings_button(&mut h, "OK");
    label_with(&mut h, "could not lock config file");
    key(&mut h, Key::Escape);
    assert_eq!(value_of(&h, "User name"), "Nowhere");
    settings_button(&mut h, "Cancel");

    // git cannot read its file.
    std::fs::write(&fx.global, "[user\n").unwrap();
    drop(h);
    let mut h = fx.app();
    open_settings(&mut h);
    label_with(&mut h, "Cannot read the git configuration");
    key(&mut h, Key::Escape);
    settings_button(&mut h, "Config");
    label_with(&mut h, "cannot be read");
    assert!(button_disabled_of(&h, Role::TextInput, "User name"));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn an_open_stash_window_takes_the_settings() {
    let fx = settings_fixture("set-stash-window");
    let mut h = fx.app();
    command_menu(&mut h, "Manage stashes...");
    wait_for_label(&mut h, Role::CheckBox, "Include untracked files");
    assert!(!is_checked(&h, Role::CheckBox, "Include untracked files"));
    // Through accesskit and the keyboard: the embedded window may lie over the menu bar.
    open_settings(&mut h);
    tick(&mut h, Role::CheckBox, "Include untracked files in stash");
    settings_button(&mut h, "OK");
    assert!(is_checked(&h, Role::CheckBox, "Include untracked files"));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn the_settings_fit_the_smallest_window_and_the_tree_takes_the_arrow_keys() {
    let fx = settings_fixture("set-small");
    let mut h = fx.app();
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    open_settings(&mut h);
    assert!(focused(&h, Role::Button, "General"));
    let pages = [
        "General",
        "Appearance",
        "Confirmations",
        "Detailed",
        "Config",
    ];
    let inside = |h: &Harness<'_, GitExtApp>, role, label: &str| {
        let bounds = h
            .get_by_role_and_label(role, label)
            .accesskit_node()
            .bounding_box()
            .unwrap();
        assert!(
            bounds.y0 >= 0.0 && bounds.y1 <= 573.0,
            "{label}: {bounds:?}"
        );
    };
    for (at, page) in pages.into_iter().enumerate() {
        if at > 0 {
            key(&mut h, Key::ArrowDown);
        }
        assert!(
            has(&h, Role::Label, &format!("Settings - {page}")),
            "{page}"
        );
        assert!(focused(&h, Role::Button, page), "{page}");
        for button in ["OK", "Cancel", "Apply"] {
            inside(&h, Role::Button, button);
        }
        inside(&h, Role::Label, &format!("Settings - {page}"));
    }
    key(&mut h, Key::ArrowUp);
    assert!(focused(&h, Role::Button, "Detailed"));
    // The tree is one stop: Tab goes into the page, and back.
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::RadioButton, "Don't change"));
    press(&mut h, Modifiers::SHIFT, Key::Tab);
    h.run();
    assert!(focused(&h, Role::Button, "Detailed"));
    // A click in the tree takes the keyboard there.
    settings_button(&mut h, "General");
    assert!(focused(&h, Role::Button, "General"));
    // Enter is OK.
    key(&mut h, Key::Enter);
    assert!(!settings_open(&h));
    let _ = std::fs::remove_dir_all(fx.repo);
}

// ---------------------------------------------------------------------------------------------
// Push multiple branches
// ---------------------------------------------------------------------------------------------

/// [`open_branch_fixture`] with the new branches `one`, `two` and `three`: its origin has
/// `main`, `feature` and `topic`, the last of which is no local branch any more.
fn open_multiple_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
    let (mut h, dir) = open_branch_fixture(name);
    for branch in ["one", "two", "three"] {
        run(&dir, &["branch", "-q", branch, "main"]);
    }
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the history to load", loaded);
    let origin = temp_path(&format!("{name}-origin"));
    (h, dir, origin)
}

/// The branches of `origin` with what they point to.
fn heads_of(origin: &Path) -> Vec<(String, String)> {
    let format = "--format=%(refname:short) %(objectname)";
    run(origin, &["for-each-ref", format, "refs/heads"])
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(name, id)| (name.to_owned(), id.to_owned()))
        .collect()
}

fn open_multiple(h: &mut Harness<'_, GitExtApp>) {
    press(h, Modifiers::COMMAND, Key::ArrowUp);
    click(h, Role::Button, "Push multiple branches");
    wait_for_label(h, Role::CheckBox, "Push main");
    h.run();
}

fn check(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::CheckBox, label);
    h.run();
}

fn disabled(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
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

// ---------------------------------------------------------------------------------------------
// The graph of the File history window
// ---------------------------------------------------------------------------------------------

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
fn an_older_instance_saves_only_what_was_chosen_in_it() {
    let fx = settings_fixture("older-instance");
    run(&fx.repo, &["checkout", "-q", "-b", "side"]);
    commit_file(&fx.repo, "s.txt", "s\n", "Side work");
    run(&fx.repo, &["checkout", "-q", "main"]);
    run(&fx.repo, &["config", "user.name", "A"]);
    run(&fx.repo, &["config", "user.email", "a@example.com"]);
    let mut old = fx.app();
    let mut new = fx.app();
    open_settings(&mut new);
    tick(&mut new, Role::CheckBox, "Include untracked files in stash");
    settings_button(&mut new, "Detailed");
    tick(&mut new, Role::CheckBox, "Always create a new merge commit");
    tick(&mut new, Role::CheckBox, "Do not commit");
    settings_button(&mut new, "OK");
    drop(new);
    let saved = fx.file("operations.txt");
    assert!(!saved.is_empty());

    // The older one cherry picks, and ticks one box of the Stash window.
    old.get_by_role_and_label(Role::ListItem, "Side work")
        .click_secondary();
    old.step();
    old.step();
    click(&mut old, Role::MenuItem, "Cherry pick this commit...");
    click(&mut old, Role::Button, "Cherry pick");
    wait_for(&mut old, "the pick", |_| {
        run(&fx.repo, &["log", "-1", "--format=%s"]).trim() == "Side work"
    });
    old.run();
    assert_eq!(fx.file("operations.txt"), saved);

    let untracked = fx.file("stash.txt");
    assert!(untracked.contains("include_untracked=yes"), "{untracked}");
    old.run();
    click(&mut old, Role::Button, "OK");
    old.run();
    click(&mut old, Role::Button, "Manage stashes");
    wait_for_label(&mut old, Role::CheckBox, "Keep index");
    click(&mut old, Role::CheckBox, "Keep index");
    old.run();
    let stash = fx.file("stash.txt");
    assert!(stash.contains("include_untracked=yes"), "{stash}");
    assert!(stash.contains("keep_index=yes"), "{stash}");
    let _ = std::fs::remove_dir_all(fx.repo);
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
fn escape_closes_the_folder_list_of_the_settings_before_the_dialog() {
    let fx = settings_fixture("settings-browse-escape");
    let mut h = fx.app();
    open_settings(&mut h);
    replace_text(&mut h, "Default clone destination", "/nowhere/typed");
    click(&mut h, Role::Button, "Browse...");
    h.run();
    assert!(has(&h, Role::Button, "folder .."));
    key(&mut h, Key::Escape);
    assert!(settings_open(&h));
    assert!(!has(&h, Role::Button, "folder .."));
    assert_eq!(value_of(&h, "Default clone destination"), "/nowhere/typed");
    key(&mut h, Key::Escape);
    assert!(!settings_open(&h));
    let _ = std::fs::remove_dir_all(fx.repo);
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

#[test]
fn the_settings_pages_need_no_scroll_bar_in_a_small_window() {
    let fx = settings_fixture("settings-height");
    let mut h = fx.app();
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    open_settings(&mut h);
    for page in ["Detailed", "Appearance", "Confirmations"] {
        settings_button(&mut h, page);
        h.run();
        assert_eq!(h.query_all_by_role(Role::ScrollBar).count(), 0, "{page}");
    }
    let _ = std::fs::remove_dir_all(fx.repo);
}
