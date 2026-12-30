//! Fixtures and helpers that more than one area uses.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, HarnessBuilder};
use gitext_app::artificial::is_artificial;
use gitext_app::config::ConfigDir;
use gitext_app::repo::LoadState;
use gitext_app::{AppOptions, GitExtApp};

/// GE's default window width; tall enough for the fixture's commits below the two artificial rows.
pub(crate) const WINDOW: Vec2 = Vec2::new(923.0, 640.0);

/// The most frames `Harness::run` may take to settle before it panics. Its own limit of 4 is
/// about what handing the keyboard back after a menu takes by itself; a background read that
/// answers meanwhile, or a list that scrolls, adds more, depending on how busy the machine is.
pub(crate) const MAX_STEPS: u64 = 64;

// The tests never see the developer's home: before `main`, while the process has one thread,
// `HOME` and the XDG directories are pointed at an empty folder of this run, and it becomes the
// current directory. The application, git and every other child inherit that, so nothing a dialog
// proposes as a start folder, and no `~/.gitconfig`, is the developer's.
#[used]
// SAFETY: glibc calls the functions listed here once, before `main`.
#[unsafe(link_section = ".init_array")]
static ISOLATE: extern "C" fn() = isolate;
#[used]
// SAFETY: as above, after `main`.
#[unsafe(link_section = ".fini_array")]
static REMOVE_HOME: extern "C" fn() = remove_home;

static TEST_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The home folder of this test run.
pub(crate) fn test_home() -> &'static Path {
    TEST_HOME.get().expect("set before main")
}

extern "C" fn isolate() {
    let name = format!("gitextrust-app-home-{}", std::process::id());
    let home = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&home);
    let made = std::fs::create_dir_all(&home).and_then(|()| {
        // An identity for the commits the application makes; nothing else.
        let config = "[user]\n\tname = Test Home\n\temail = home@example.com\n";
        std::fs::write(home.join(".gitconfig"), config)
    });
    // Without it the tests would run in the developer's home.
    if made.is_err() || std::env::set_current_dir(&home).is_err() {
        std::process::abort();
    }
    let folders = [
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_STATE_HOME", ".local/state"),
        ("XDG_CACHE_HOME", ".cache"),
    ];
    // SAFETY: no other thread exists yet, so nothing reads the environment meanwhile.
    unsafe {
        std::env::set_var("HOME", &home);
        for (variable, folder) in folders {
            std::env::set_var(variable, home.join(folder));
        }
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        for variable in [
            "XDG_RUNTIME_DIR",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_SYSTEM",
            "GIT_DIR",
            "GIT_WORK_TREE",
        ] {
            std::env::remove_var(variable);
        }
    }
    let _ = TEST_HOME.set(home);
}

extern "C" fn remove_home() {
    if let Some(home) = TEST_HOME.get() {
        let _ = std::fs::remove_dir_all(home);
    }
}

thread_local! {
    static SHA256: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Until dropped, the repositories this test makes with [`git`] are SHA-256 ones: for the
/// tests that run once more against those.
pub(crate) struct Sha256;

impl Sha256 {
    pub(crate) fn on() -> Sha256 {
        SHA256.set(true);
        Sha256
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        SHA256.set(false);
    }
}

/// Run git in `dir` with a hermetic environment and fixed identity.
pub(crate) fn git(dir: &Path, date: &str, args: &[&str]) -> String {
    let mut command = Command::new("git");
    if SHA256.get() {
        command.env("GIT_DEFAULT_HASH", "sha256");
    }
    let out = command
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
pub(crate) struct Leftovers(pub(crate) RefCell<Vec<PathBuf>>);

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
pub(crate) fn temp_path(name: &str) -> PathBuf {
    // A test that runs once more with SHA-256 has folders of its own.
    let format = if SHA256.get() { "-sha256" } else { "" };
    let name = format!("gitextrust-app-{name}{format}-{}", std::process::id());
    let path = std::env::temp_dir().join(name);
    LEFTOVERS.with(|left| left.0.borrow_mut().push(path.clone()));
    path
}

pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let dir = temp_path(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Subjects of the fixture, newest first as the grid shows them.
pub(crate) const SUBJECTS: [&str; 8] = [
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
pub(crate) fn make_fixture(name: &str) -> PathBuf {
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
pub(crate) fn row<'a>(h: &'a Harness<'_, GitExtApp>, subject: &'a str) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::ListItem, subject)
}

/// The ref label `name` in the grid (role label); the left panel and toolbar use other roles.
pub(crate) fn ref_label<'a>(
    h: &'a Harness<'_, GitExtApp>,
    name: &'a str,
) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::Label, name)
}

pub(crate) fn builder() -> HarnessBuilder<GitExtApp> {
    Harness::builder()
        .with_max_steps(MAX_STEPS)
        .with_size(WINDOW)
}

pub(crate) fn harness(app: GitExtApp) -> Harness<'static, GitExtApp> {
    builder().build_eframe(|_cc| app)
}

pub(crate) fn options(config: Option<&Path>, path: Option<&Path>) -> AppOptions {
    AppOptions {
        config_dir: config.map(ConfigDir::new),
        initial_path: path.map(Path::to_path_buf),
        quiet_initial: false,
        scheme_reader: Default::default(),
        git_env: Vec::new(),
        // Nothing of the user's is started.
        desktop: Default::default(),
    }
}

/// Step frames until `done` holds for the app, or panic after a timeout.
pub(crate) fn wait_until(
    h: &mut Harness<'_, GitExtApp>,
    what: &str,
    done: impl Fn(&GitExtApp) -> bool,
) {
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

pub(crate) fn loaded(app: &GitExtApp) -> bool {
    app.repo()
        .is_some_and(|r| matches!(r.state, LoadState::Finished { .. }))
}

pub(crate) fn open_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let dir = make_fixture(name);
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    (h, dir)
}

/// Step frames until `done` holds for the accessibility tree, or panic after a timeout.
pub(crate) fn wait_for(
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

pub(crate) fn wait_for_label(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for(h, label, |h| has(h, role, label));
}

pub(crate) fn click(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click();
    h.step();
    h.step();
}

/// Whether there is at least one such node. (`query_by…` panics on two, and some labels, such as
/// "Loading…", can show twice.)
pub(crate) fn has(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.query_all_by_role_and_label(role, label).next().is_some()
}

/// A file that is changed, renamed and appended to, and an unrelated commit on top.
///
/// The dates are [`NOTES_DATES`]; `docs/journal.txt` was `notes.txt` until "Rename notes".
pub(crate) fn open_history_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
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
pub(crate) const NOTES_DATES: [(&str, i64); 4] = [
    ("2020-01-01 12:00:00 +0000", 1_577_880_000),
    ("2020-02-01 12:00:00 +0000", 1_580_558_400),
    ("2020-03-01 12:00:00 +0000", 1_583_064_000),
    ("2020-04-01 12:00:00 +0000", 1_585_742_400),
];

pub(crate) const JOURNAL: &str = "docs/journal.txt";

/// The margin text of a block of commit `date`, with the old name if it had one.
pub(crate) fn blame_label(date: usize, old_name: bool) -> String {
    let date = gitext_app::fmt::full_date(NOTES_DATES[date].1);
    let name = if old_name { " - notes.txt" } else { "" };
    format!("{} - Ada Lovelace{name}", &date[..16])
}

/// The node inside the (only) file window.
pub(crate) fn in_window<'a>(
    h: &'a Harness<'_, GitExtApp>,
    role: Role,
    label: &'a str,
) -> Option<egui_kittest::Node<'a>> {
    h.query_by_role(Role::Window)?
        .query_all_by_role_and_label(role, label)
        .next()
}

pub(crate) fn wait_in_window(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_for(h, label, |h| in_window(h, role, label).is_some());
}

pub(crate) fn click_in_window(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    wait_in_window(h, role, label);
    in_window(h, role, label).unwrap().click();
    h.step();
    h.step();
}

/// Right click the node and pick `item` from the menu.
pub(crate) fn pick_from_menu(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str, item: &str) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click_secondary();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

pub(crate) fn commit_hex(dir: &Path, subject: &str) -> String {
    let grep = format!("--grep={subject}");
    git(dir, NOTES_DATES[0].0, &["log", "-1", "--format=%H", &grep])
}

pub(crate) const UNSTAGED: &str = "Unstaged changes";

pub(crate) const STAGED: &str = "Staged changes";

pub(crate) const COMMIT_DATE: &str = "2020-05-01 12:00:00 +0000";

/// git in `dir` for the commit dialog tests.
pub(crate) fn run(dir: &Path, args: &[&str]) -> String {
    git(dir, COMMIT_DATE, args)
}

pub(crate) fn staged_names(dir: &Path) -> Vec<String> {
    run(dir, &["diff", "--cached", "--name-status"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// One commit with `a.txt`, `gone.txt` and `noeol.txt`. The app's git reads the configuration of
/// the test home; what matters is set in the repository.
pub(crate) fn make_commit_repo(name: &str) -> PathBuf {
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
pub(crate) fn open_app(dir: &Path) -> Harness<'static, GitExtApp> {
    open_with(options(None, Some(dir)))
}

pub(crate) fn open_configured(conf: &Path, dir: &Path) -> Harness<'static, GitExtApp> {
    open_with(options(Some(conf), Some(dir)))
}

pub(crate) fn open_with(options: AppOptions) -> Harness<'static, GitExtApp> {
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
pub(crate) fn files(h: &Harness<'_, GitExtApp>, list: &str) -> Vec<String> {
    let Some(list) = h.query_by_role_and_label(Role::List, list) else {
        return Vec::new();
    };
    list.query_all_by_role(Role::ListItem)
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect()
}

pub(crate) fn wait_files(h: &mut Harness<'_, GitExtApp>, unstaged: &[&str], staged: &[&str]) {
    let what = format!("unstaged {unstaged:?} and staged {staged:?}");
    wait_for(h, &what, |h| {
        files(h, UNSTAGED) == unstaged && files(h, STAGED) == staged
    });
}

/// The toolbar's Commit button once the status is read: `Commit (N)`.
pub(crate) fn commit_button<'a>(h: &'a Harness<'_, GitExtApp>) -> egui_kittest::Node<'a> {
    h.get_by(|node| {
        node.role() == Role::Button
            && node
                .label()
                .is_some_and(|label| label.starts_with("Commit ("))
    })
}

pub(crate) fn click_commit_button(h: &mut Harness<'_, GitExtApp>) {
    wait_until(h, "the status", |app| {
        app.repo().is_some_and(|r| r.status().is_some())
    });
    // Not by its place: the toolbar still moves while the repository is read.
    commit_button(h).click_accesskit();
}

/// Open the dialog with the toolbar button and wait for its lists.
pub(crate) fn open_commit_dialog(h: &mut Harness<'_, GitExtApp>) {
    click_commit_button(h);
    h.step();
    h.step();
    wait_for_label(h, Role::List, UNSTAGED);
    wait_for(h, "the status", |h| {
        !has(h, Role::Label, "Loading…")
            && (!files(h, UNSTAGED).is_empty() || !files(h, STAGED).is_empty())
    });
}

pub(crate) fn file<'a>(
    h: &'a Harness<'_, GitExtApp>,
    list: &'a str,
    name: &'a str,
) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::List, list)
        .get_by_role_and_label(Role::ListItem, name)
}

pub(crate) fn click_file(h: &mut Harness<'_, GitExtApp>, list: &str, name: &str) {
    file(h, list, name).click();
    h.step();
    h.step();
}

pub(crate) fn double_click_file(h: &mut Harness<'_, GitExtApp>, list: &str, name: &str) {
    // Far enough from an earlier click not to be its third.
    for _ in 0..12 {
        h.step();
    }
    file(h, list, name).click();
    h.step();
    file(h, list, name).click();
    h.step();
}

pub(crate) fn diff_line<'a>(
    h: &'a Harness<'_, GitExtApp>,
    line: &'a str,
) -> Option<egui_kittest::Node<'a>> {
    h.query_by_role_and_label(Role::Group, "Selected diff")?
        .query_all_by_role_and_label(Role::ListItem, line)
        .next()
}

pub(crate) fn dialog_button<'a>(
    h: &'a Harness<'_, GitExtApp>,
    label: &'a str,
) -> egui_kittest::Node<'a> {
    h.get_by_role(Role::Window)
        .get_by_role_and_label(Role::Button, label)
}

pub(crate) fn message_box<'a>(h: &'a Harness<'_, GitExtApp>) -> egui_kittest::Node<'a> {
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
}

pub(crate) fn message(h: &Harness<'_, GitExtApp>) -> String {
    message_box(h).accesskit_node().value().unwrap_or_default()
}

pub(crate) fn type_message(h: &mut Harness<'_, GitExtApp>, text: &str) {
    message_box(h).click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    message_box(h).type_text(text);
    h.run();
}

pub(crate) fn dialog_closed(h: &Harness<'_, GitExtApp>) -> bool {
    h.state().window_titles().is_empty()
}

/// `a.txt` (added on both sides) and `b.txt` (changed on both) in a merge conflict.
pub(crate) fn make_conflict_repo(name: &str) -> PathBuf {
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

/// [`open_commit_dialog`] for a clean work tree.
pub(crate) fn open_commit_dialog_without_files(h: &mut Harness<'_, GitExtApp>) {
    click_commit_button(h);
    h.step();
    h.step();
    wait_for_label(h, Role::List, UNSTAGED);
}

pub(crate) const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

/// The fixture with a bare `origin`: `main` (checked out), `feature` (merged), `unmerged` and
/// `other` (one commit each; `other` changes the first line of `lines.txt`) and `origin/topic`
/// without a local branch.
pub(crate) fn open_branch_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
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

/// An environment (`AppOptions::git_env`) in which git speaks German, where it has its
/// translations: what the application reads must not depend on the words.
pub(crate) fn german_git() -> Vec<(String, std::ffi::OsString)> {
    [("LANGUAGE", "de"), ("LC_ALL", "en_US.utf8")]
        .map(|(key, value)| (key.to_owned(), value.into()))
        .to_vec()
}

pub(crate) const CLOSE_ON_SUCCESS: &str = "close_process_dialog=yes\n";

pub(crate) fn head_branch(dir: &Path) -> String {
    run(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
}

pub(crate) fn branches(dir: &Path) -> Vec<String> {
    run(
        dir,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// Wait until the branch command is done and the history it asked for is loaded.
pub(crate) fn wait_idle(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    // `done` last: it runs git, which must not look while the app's git is still writing.
    wait_until(h, what, |app| {
        !app.is_branch_busy() && loaded(app) && done()
    });
    h.run();
}

pub(crate) fn tree_item(full: &str) -> (Role, &str) {
    (Role::TreeItem, full)
}

pub(crate) fn right_click(h: &mut Harness<'_, GitExtApp>, (role, label): (Role, &str)) {
    wait_for_label(h, role, label);
    h.get_by_role_and_label(role, label).click_secondary();
    h.step();
    h.step();
}

pub(crate) fn double_click(h: &mut Harness<'_, GitExtApp>, (role, label): (Role, &str)) {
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
pub(crate) fn pick_from_submenu(h: &mut Harness<'_, GitExtApp>, menu: &str, item: &str) {
    wait_for_label(h, Role::MenuItem, menu);
    h.get_by_role_and_label(Role::MenuItem, menu).hover();
    h.step();
    h.step();
    click(h, Role::MenuItem, item);
}

/// Replace the text of the box labelled `label`.
pub(crate) fn replace_text(h: &mut Harness<'_, GitExtApp>, label: &str, text: &str) {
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

pub(crate) fn value_of(h: &Harness<'_, GitExtApp>, label: &str) -> String {
    h.get_by_role_and_label(Role::TextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

pub(crate) fn button_disabled(h: &Harness<'_, GitExtApp>, label: &str) -> bool {
    h.get_by_role_and_label(Role::Button, label)
        .accesskit_node()
        .is_disabled()
}

pub(crate) fn selected_subject(h: &Harness<'_, GitExtApp>) -> String {
    h.state()
        .repo()
        .unwrap()
        .selected_revision()
        .map(|r| r.subject.clone())
        .unwrap_or_default()
}

pub(crate) fn clean_up(name: &str, dir: PathBuf) {
    let _ = std::fs::remove_dir_all(temp_path(&format!("{name}-origin")));
    let _ = std::fs::remove_dir_all(dir);
}

/// Open the delete dialog from the menu bar with `names` typed into it.
pub(crate) fn delete_dialog(h: &mut Harness<'_, GitExtApp>, names: &str) {
    click(h, Role::Button, "Commands");
    click(h, Role::MenuItem, "Delete branch...");
    replace_text(h, "Select branches", names);
}

/// Another clone of the fixture's origin, whose pushes are the "remote changes".
pub(crate) struct Other(pub(crate) PathBuf);

impl Other {
    pub(crate) fn new(name: &str) -> Other {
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
    pub(crate) fn push(&self, file: &str, text: &str, subject: &str) {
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

pub(crate) fn commit_file(dir: &Path, file: &str, text: &str, subject: &str) {
    std::fs::write(dir.join(file), text).unwrap();
    run(dir, &["add", file]);
    run(dir, &["commit", "-q", "-m", subject]);
}

/// The id of `rev` in `dir`, or an empty string.
pub(crate) fn rev(dir: &Path, rev: &str) -> String {
    let id = run(dir, &["for-each-ref", "--format=%(objectname)", rev]);
    // Two empty answers would compare equal, and `HEAD` gets one: it is no full ref name.
    assert!(!id.is_empty(), "no ref {rev} in {}", dir.display());
    id
}

/// Whether the full ref `name` (or one below it) exists.
pub(crate) fn has_ref(dir: &Path, name: &str) -> bool {
    !run(dir, &["for-each-ref", "--format=%(objectname)", name]).is_empty()
}

/// Wait until the remote command is done and the history it asked for is loaded.
pub(crate) fn wait_remote(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    wait_until(h, what, |app| {
        !app.is_remote_busy() && loaded(app) && done()
    });
    h.run();
}

/// Pick `item` in the drop-down of the Pull button.
pub(crate) fn pull_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Pull options");
    click(h, Role::MenuItem, item);
}

pub(crate) fn press(h: &mut Harness<'_, GitExtApp>, modifiers: Modifiers, key: Key) {
    h.run();
    h.key_press_modifiers(modifiers, key);
    h.step();
    h.step();
}

/// Serves the files of `root` over HTTP behind basic authentication (`alice:s3cret`), as
/// `tests/askpass.rs` does. Returns the port.
pub(crate) fn serve_with_password(root: PathBuf) -> u16 {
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

/// The branch fixture, opened with these remote preferences.
pub(crate) fn open_remote_fixture(
    name: &str,
    prefs: &str,
) -> (Harness<'static, GitExtApp>, PathBuf) {
    let (h, dir) = open_branch_fixture(name);
    drop(h);
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    // A later line wins.
    let prefs = format!("{CLOSE_ON_SUCCESS}{prefs}");
    std::fs::write(conf.join("remote.txt"), prefs).unwrap();
    (open_configured(&conf, &dir), dir)
}

pub(crate) fn hook(dir: &Path, name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub(crate) fn read(path: PathBuf) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// Wait for a message box, return its text and close it.
pub(crate) fn close_message(h: &mut Harness<'_, GitExtApp>) -> String {
    wait_until(h, "a message box", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    click(h, Role::Button, "OK");
    text
}

/// Someone else changes the first line of `lines.txt`, and so does the work tree here.
pub(crate) fn clash_with_uncommitted_change(name: &str, dir: &Path) {
    Other::new(name).push("lines.txt", &LINES.replacen('1', "theirs", 1), "Theirs");
    std::fs::write(dir.join("lines.txt"), LINES.replacen('1', "dirty", 1)).unwrap();
}

/// Start a pull that waits in the hook `name`, and abort it there.
pub(crate) fn abort_pull_in_hook(
    h: &mut Harness<'_, GitExtApp>,
    dir: &Path,
    name: &str,
    item: &str,
) {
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
pub(crate) fn pull_left(h: &mut Harness<'_, GitExtApp>, dir: &Path, hook: &str) -> String {
    let text = close_message(h);
    click(h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    std::fs::remove_file(dir.join(".git/hooks").join(hook)).unwrap();
    text
}

/// Hover the submenu row `menu`, click `item` in it and return what that copied.
pub(crate) fn copy_from_submenu(h: &mut Harness<'_, GitExtApp>, menu: &str, item: &str) -> String {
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

pub(crate) const WORK_TREE_ROW: &str = "Working directory";

/// Press `key` once the frames that follow a closed menu are over.
pub(crate) fn press_settled(h: &mut Harness<'_, GitExtApp>, key: Key) {
    settle(h);
    h.key_press(key);
    settle(h);
}

/// Run until nothing repaints any more, however long a loading thread takes.
pub(crate) fn settle(h: &mut Harness<'_, GitExtApp>) {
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
pub(crate) fn is_dark(h: &Harness<'_, GitExtApp>) -> bool {
    h.ctx.global_style().visuals.dark_mode
}

/// Pick a theme in the View menu.
pub(crate) fn pick_theme(h: &mut Harness<'_, GitExtApp>, label: &str) {
    // Through accesskit: an embedded child window may lie over the menu bar.
    h.get_by_label("View").click_accesskit();
    settle(h);
    settle(h);
    h.get_by_role_and_label(Role::RadioButton, label).click();
    settle(h);
    settle(h);
}

/// Every painted shape, groups taken apart.
pub(crate) fn painted(h: &Harness<'_, GitExtApp>) -> Vec<egui::Shape> {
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

/// The id of the commit `name` names ([`rev`] only knows refs).
pub(crate) fn commit_of(dir: &Path, name: &str) -> String {
    run(dir, &["rev-parse", "--verify", name])
}

/// Change the first line of `a.txt` and commit.
pub(crate) fn edit_a(dir: &Path, first: &str, subject: &str) {
    commit_file(dir, "a.txt", &format!("{first}\ntwo\nthree\n"), subject);
}

/// The app on `dir`; process windows close on success.
pub(crate) fn open_ops(dir: &Path) -> Harness<'static, GitExtApp> {
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    open_configured(&conf, dir)
}

/// `main` has "Main change"; `topic`, from "Base", changes `a.txt` and adds `t.txt`.
pub(crate) fn make_topic_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    run(&dir, &["checkout", "-q", "-b", "topic"]);
    edit_a(&dir, "TOPIC", "Topic change");
    commit_file(&dir, "t.txt", "t\n", "Topic file");
    run(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "m.txt", "m\n", "Main change");
    dir
}

/// `main` ("Ours") and `other` ("Theirs") change the same line of `a.txt`.
pub(crate) fn make_clash_repo(name: &str) -> PathBuf {
    let dir = make_commit_repo(name);
    run(&dir, &["checkout", "-q", "-b", "other"]);
    edit_a(&dir, "theirs", "Theirs");
    run(&dir, &["checkout", "-q", "main"]);
    edit_a(&dir, "ours", "Ours");
    dir
}

/// git that is expected to stop at a conflict.
pub(crate) fn run_conflicting(dir: &Path, args: &[&str]) {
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
pub(crate) fn wait_op(h: &mut Harness<'_, GitExtApp>, what: &str, done: impl Fn() -> bool) {
    wait_until(h, what, |app| {
        !app.is_operation_busy() && loaded(app) && done()
    });
    h.run();
}

pub(crate) fn read_file_of(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// Whether git keeps `name` (`MERGE_HEAD`, `CHERRY_PICK_HEAD`, ...).
pub(crate) fn git_keeps(dir: &Path, name: &str) -> bool {
    dir.join(".git").join(name).exists()
}

pub(crate) fn head_subject(dir: &Path) -> String {
    run(dir, &["log", "-1", "--format=%s"])
}

pub(crate) fn parents(dir: &Path) -> usize {
    run(dir, &["log", "-1", "--format=%P"])
        .split_whitespace()
        .count()
}

/// The label that contains `part`, once there is one.
/// The text of the label that contains `part`, if one is there now.
pub(crate) fn label_containing(h: &Harness<'_, GitExtApp>, part: &str) -> Option<String> {
    h.query_all(egui_kittest::kittest::by().role(Role::Label))
        .filter_map(|n| n.accesskit_node().value().or(n.accesskit_node().label()))
        .find(|text| text.contains(part))
}

pub(crate) fn label_with(h: &mut Harness<'_, GitExtApp>, part: &str) -> String {
    wait_for(h, part, |h| label_containing(h, part).is_some());
    label_containing(h, part).unwrap()
}

/// Open the menu of the grid row `subject` and click `item`.
pub(crate) fn pick_on_row(h: &mut Harness<'_, GitExtApp>, subject: &str, item: &str) {
    right_click(h, (Role::ListItem, subject));
    click(h, Role::MenuItem, item);
}

/// The messages of the stash list, newest first.
pub(crate) fn stashes(dir: &Path) -> Vec<String> {
    run(dir, &["stash", "list", "--format=%gs"])
        .lines()
        .map(str::to_owned)
        .collect()
}

pub(crate) fn text_of(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap()
}

pub(crate) fn write(dir: &Path, file: &str, text: &str) {
    std::fs::write(dir.join(file), text).unwrap();
}

/// Pick `item` in the Commands menu of the menu bar.
pub(crate) fn command_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Commands");
    click(h, Role::MenuItem, item);
}

/// Pick `item` in the menu of the toolbar's stash button.
pub(crate) fn stash_menu(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Stash options");
    click(h, Role::MenuItem, item);
}

pub(crate) fn wait_stashes(h: &mut Harness<'_, GitExtApp>, dir: &Path, count: usize) {
    let what = format!("{count} stashes");
    wait_for(h, &what, |h| {
        !h.state().is_stash_busy() && stashes(dir).len() == count
    });
}

/// A file of the Stash window's list.
pub(crate) fn stash_file(h: &mut Harness<'_, GitExtApp>, name: &str) {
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
pub(crate) fn stash_button(h: &mut Harness<'_, GitExtApp>, label: &str) {
    wait_for(h, label, |h| {
        has(h, Role::Button, label) && !button_disabled(h, label)
    });
    click(h, Role::Button, label);
}

/// The repository of [`make_commit_repo`] with `a.txt` changed and an untracked `new.txt`.
pub(crate) fn make_stash_repo(name: &str) -> (PathBuf, PathBuf) {
    let dir = make_commit_repo(name);
    write(&dir, "a.txt", "changed\n");
    write(&dir, "new.txt", "new\n");
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    (dir, conf)
}

pub(crate) const BASE_A: &str = "one\ntwo\nthree\n";

pub(crate) fn tags(dir: &Path) -> Vec<String> {
    run(dir, &["tag", "--list"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The top edge of the dialog with the close button in its caption.
pub(crate) fn caption_top(h: &Harness<'_, GitExtApp>) -> f64 {
    h.query_all_by_role_and_label(Role::Button, "Close")
        .map(|node| node.accesskit_node().bounding_box().unwrap().y0)
        .min_by(f64::total_cmp)
        .unwrap()
}

/// Whether the widget has the keyboard.
pub(crate) fn focused(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_focused()
}

pub(crate) fn close_stash_window(h: &mut Harness<'_, GitExtApp>) {
    h.key_press(Key::Escape);
    wait_for(h, "the window closed", |h| {
        h.state().window_titles().is_empty()
    });
    settle(h);
}

pub(crate) fn repository_menu_pick(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Repository");
    click(h, Role::MenuItem, item);
}

/// Wait until no command of the remotes and worktree dialogs runs.
pub(crate) fn manage_settle(h: &mut Harness<'_, GitExtApp>) {
    wait_until(h, "the command to end", |app| !app.is_manage_busy());
    settle(h);
}

pub(crate) fn open_remotes_dialog(h: &mut Harness<'_, GitExtApp>) {
    repository_menu_pick(h, "Remote repositories...");
    wait_for_label(h, Role::Button, "Save changes");
    manage_settle(h);
}

/// Escape, once what was opened has settled.
pub(crate) fn escape(h: &mut Harness<'_, GitExtApp>) {
    h.run();
    h.key_press(Key::Escape);
    h.step();
    h.step();
}

/// Press `key` on the question with the button `button`: it goes away.
pub(crate) fn dismiss(h: &mut Harness<'_, GitExtApp>, button: &str, key: Key) {
    wait_for_label(h, Role::Button, button);
    h.run();
    h.key_press(key);
    h.run();
    assert!(!has(h, Role::Button, button), "{key:?}");
}

/// `topic`, checked out, adds "One", "Two" and "Three" (by Ada Lovelace, committed by the test)
/// to "Base"; `main` has "Main moves".
pub(crate) fn make_rebase_repo(name: &str) -> PathBuf {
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
pub(crate) fn series_of(dir: &Path) -> Vec<String> {
    let format = "--format=%s|%an|%cn";
    run(dir, &["log", "--reverse", format, "main..HEAD"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// What [`series_of`] says of a commit of the fixture that the app rewrote.
pub(crate) fn rewritten(subject: &str) -> String {
    format!("{subject}|Ada Lovelace|Grace Hopper")
}

/// No rebase and nothing left of one is in the git directory.
pub(crate) fn assert_no_rebase_state(dir: &Path) {
    let left: Vec<String> = std::fs::read_dir(dir.join(".git"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("rebase-") || n.starts_with("gitextrust-"))
        .collect();
    assert_eq!(left, Vec::<String>::new());
}

/// "Rebase current branch on" of the row `subject`, then `item`.
pub(crate) fn rebase_on_row(h: &mut Harness<'_, GitExtApp>, subject: &str, item: &str) {
    right_click(h, (Role::ListItem, subject));
    pick_from_submenu(h, "Rebase current branch on", item);
    h.run();
}

/// The todo list of an interactive rebase of `topic` onto `main`.
pub(crate) fn open_todo(h: &mut Harness<'_, GitExtApp>) {
    rebase_on_row(h, "Main moves", "Selected commit interactively...");
    click(h, Role::Button, "Yes");
    wait_for_label(h, Role::ListItem, "pick One");
    h.run();
}

pub(crate) fn key(h: &mut Harness<'_, GitExtApp>, key: Key) {
    h.key_press(key);
    h.run();
}

/// Wait for the message box after a rebase and close it.
pub(crate) fn rebase_report(h: &mut Harness<'_, GitExtApp>) -> String {
    let text = close_message(h);
    h.run();
    text
}

pub(crate) fn is_checked(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .toggled()
        == Some(egui::accesskit::Toggled::True)
}

/// [`open_branch_fixture`] with the new branches `one`, `two` and `three`: its origin has
/// `main`, `feature` and `topic`, the last of which is no local branch any more.
pub(crate) fn open_multiple_fixture(name: &str) -> (Harness<'static, GitExtApp>, PathBuf, PathBuf) {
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
pub(crate) fn heads_of(origin: &Path) -> Vec<(String, String)> {
    let format = "--format=%(refname:short) %(objectname)";
    run(origin, &["for-each-ref", format, "refs/heads"])
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(name, id)| (name.to_owned(), id.to_owned()))
        .collect()
}

pub(crate) fn check(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::CheckBox, label);
    h.run();
}

pub(crate) fn disabled(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
}

/// The subjects of the commits in the grid, top to bottom, without the working directory rows.
pub(crate) fn listed(h: &Harness<'_, GitExtApp>) -> Vec<String> {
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
