//! The Plugins menu and the built-in plugins, with plain git checking what they did.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

const FETCH: &str = "Periodic background fetch";
const FETCH_FILE: &str = "plugin_background_fetch.txt";
const DELETE: &str = "Delete obsolete branches";
const DELETE_FILE: &str = "plugin_delete_branches.txt";
const TRACKING: &str = "Create local tracking branches";
const PROXY: &str = "Proxy Switcher";
const PROXY_FILE: &str = "plugin_proxy.txt";

/// Open the Plugins menu and pick `item`.
fn pick(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Plugins");
    click(h, Role::MenuItem, item);
}

/// The branch fixture with `text` in the plugin's settings file, not opened yet.
fn fixture(name: &str, file: &str, text: &str) -> (PathBuf, PathBuf) {
    let (h, dir) = open_branch_fixture(name);
    drop(h);
    let conf = dir.join(".git/test-conf");
    std::fs::write(conf.join(file), text).unwrap();
    (dir, conf)
}

/// The app with a "second" of the fetch interval lasting `second`.
fn open_fetching(conf: &Path, dir: &Path, second: Duration) -> Harness<'static, GitExtApp> {
    let mut app = GitExtApp::with_options(options(Some(conf), Some(dir)));
    app.set_background_fetch_second(second);
    let mut h = harness(app);
    wait_until(&mut h, "the history to load", loaded);
    h
}

fn step_for(h: &mut Harness<'_, GitExtApp>, time: Duration) {
    let start = Instant::now();
    while start.elapsed() < time {
        h.step();
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn row_top(h: &Harness<'_, GitExtApp>, subject: &str) -> f32 {
    row(h, subject).rect().min.y
}

#[test]
fn a_background_fetch_lists_what_is_new_without_moving_the_list() {
    let name = "plugin-fetch";
    let (dir, conf) = fixture(name, FETCH_FILE, "interval=5\nrefresh=yes\n");
    // Enough commits that the list can be scrolled.
    for i in 0..60 {
        let subject = format!("Filler {i}");
        run(&dir, &["commit", "-q", "--allow-empty", "-m", &subject]);
    }
    let other = Other::new(name);
    let mut h = open_fetching(&conf, &dir, Duration::from_millis(40));
    wait_until(&mut h, "a first fetch", |app| app.background_fetches() > 0);

    // To the end of the list: what is new will appear far above.
    row(&h, "Filler 59").click();
    h.step();
    h.step();
    h.key_press(Key::End);
    wait_for(&mut h, "the last row", |h| {
        has(h, Role::ListItem, "Initial commit")
    });
    step_for(&mut h, Duration::from_millis(300));
    let before = row_top(&h, "Initial commit");
    assert_eq!(selected_subject(&h), "Initial commit");
    let rows = h.state().repo().unwrap().commit_count();

    other.push("news.txt", "news\n", "Remote news");
    let news = rev(&other.0, "refs/heads/main");
    wait_until(&mut h, "the new commit in the list", |app| {
        app.repo().unwrap().commit_count() > rows && loaded(app)
    });
    step_for(&mut h, Duration::from_millis(300));

    assert_eq!(rev(&dir, "refs/remotes/origin/main"), news);
    assert_eq!(selected_subject(&h), "Initial commit");
    let after = row_top(&h, "Initial commit");
    assert!(
        (after - before).abs() < 1.0,
        "the list moved from {before} to {after}"
    );
    assert!(h.state().message_text().is_none());
    assert!(h.state().process_log().is_none());
    clean_up(name, dir);
}

#[test]
fn a_background_fetch_asks_for_no_password() {
    let name = "plugin-fetch-password";
    let (dir, conf) = fixture(name, FETCH_FILE, "interval=5\n");
    let origin = temp_path(&format!("{name}-origin"));
    run(&origin, &["update-server-info"]);
    let port = serve_with_password(origin);
    let url = format!("http://127.0.0.1:{port}");
    run(&dir, &["remote", "set-url", "origin", &url]);
    // What git would ask, were it let: it answers, and leaves a mark.
    let asked = dir.join(".git/asked");
    hook(
        &dir.join(".git"),
        "askpass.sh",
        &format!(
            "touch '{}'\ncase \"$1\" in Username*) echo alice;; *) echo s3cret;; esac",
            asked.display()
        ),
    );
    let askpass = dir.join(".git/askpass.sh");
    run(&dir, &["config", "core.askPass", askpass.to_str().unwrap()]);
    run(&dir, &["config", "credential.helper", ""]);

    let mut h = open_fetching(&conf, &dir, Duration::from_millis(40));
    wait_until(&mut h, "a fetch", |app| app.background_fetches() > 0);
    step_for(&mut h, Duration::from_millis(200));
    assert!(!asked.exists(), "git asked for a password");
    assert!(h.state().message_text().is_none());
    assert!(h.state().process_log().is_none());
    // It failed, and the menu says so.
    click(&mut h, Role::Button, "Plugins");
    wait_for(&mut h, "the failure in the menu", |h| {
        h.query_all_by_label_contains("Last fetch failed: fatal:")
            .next()
            .is_some()
    });
    drop(h);

    // Not an empty promise: a git that may ask does, and gets through.
    let out = Command::new("git")
        .args(["ls-remote", "origin"])
        .current_dir(&dir)
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(asked.exists());
    clean_up(name, dir);
}

#[test]
fn an_open_dialog_holds_the_background_fetch_back() {
    let name = "plugin-fetch-held";
    let (dir, conf) = fixture(name, FETCH_FILE, "interval=5\nrefresh=yes\n");
    let other = Other::new(name);
    // Due two seconds after the repository is opened.
    let mut h = open_fetching(&conf, &dir, Duration::from_millis(400));
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    wait_for_label(&mut h, Role::Button, "Cancel");
    other.push("news.txt", "news\n", "Remote news");
    let news = rev(&other.0, "refs/heads/main");
    step_for(&mut h, Duration::from_secs(3));
    assert_eq!(h.state().background_fetches(), 0);
    assert_ne!(rev(&dir, "refs/remotes/origin/main"), news);

    click(&mut h, Role::Button, "Cancel");
    wait_until(&mut h, "the fetch", |app| app.background_fetches() > 0);
    assert_eq!(rev(&dir, "refs/remotes/origin/main"), news);
    wait_for(&mut h, "the new commit", |h| {
        has(h, Role::ListItem, "Remote news")
    });
    clean_up(name, dir);
}

#[test]
fn the_background_fetch_is_off_by_default() {
    let (mut h, dir) = open_branch_fixture("plugin-fetch-off");
    h.state_mut()
        .set_background_fetch_second(Duration::from_millis(1));
    step_for(&mut h, Duration::from_millis(500));
    assert_eq!(h.state().background_fetches(), 0);
    assert!(!h.state().is_background_fetching());
    clean_up("plugin-fetch-off", dir);
}

/// The branch fixture with more branches: `old1` and `old2` merged into main, `busy` merged but
/// checked out in another worktree.
fn delete_fixture(name: &str, prefs: &str) -> (Harness<'static, GitExtApp>, PathBuf) {
    let (dir, conf) = fixture(name, DELETE_FILE, prefs);
    run(&dir, &["branch", "old1", "v0.1"]);
    run(&dir, &["branch", "old2", "v1.0"]);
    let tree = temp_path(&format!("{name}-tree"));
    let _ = std::fs::remove_dir_all(&tree);
    let tree = tree.to_str().unwrap();
    run(&dir, &["worktree", "add", "-q", "-b", "busy", tree, "v1.0"]);
    (open_configured(&conf, &dir), dir)
}

fn delete_clean_up(name: &str, dir: PathBuf) {
    let _ = std::fs::remove_dir_all(temp_path(&format!("{name}-tree")));
    clean_up(name, dir);
}

/// The window with its list of branches.
fn open_delete(h: &mut Harness<'_, GitExtApp>, expected: &str) {
    pick(h, DELETE);
    wait_for_label(h, Role::CheckBox, expected);
}

fn listed(h: &Harness<'_, GitExtApp>, name: &str) -> bool {
    has(h, Role::CheckBox, name)
}

fn report(h: &mut Harness<'_, GitExtApp>) -> String {
    wait_until(h, "the report", |app| {
        app.plugin_report().is_some() && !app.is_plugin_busy()
    });
    h.state().plugin_report().unwrap().to_owned()
}

#[test]
fn a_branch_that_moved_since_it_was_listed_stays() {
    let name = "plugin-delete";
    let (mut h, dir) = delete_fixture(name, "");
    let old1 = rev(&dir, "refs/heads/old1");
    open_delete(&mut h, "old1");
    for offered in ["feature", "old1", "old2"] {
        assert!(listed(&h, offered), "{offered} is not offered");
        assert!(is_checked(&h, Role::CheckBox, offered));
    }
    // The current branch, the one of the other worktree, and the unmerged ones.
    for kept in ["main", "busy", "other", "unmerged"] {
        assert!(!listed(&h, kept), "{kept} is offered");
    }

    // No: nothing happens.
    let before = branches(&dir);
    click(&mut h, Role::Button, "Delete");
    click(&mut h, Role::Button, "No");
    step_for(&mut h, Duration::from_millis(200));
    assert_eq!(branches(&dir), before);
    assert!(h.state().plugin_report().is_none());

    // Escape takes the question away, not the window under it.
    click(&mut h, Role::Button, "Delete");
    wait_for_label(&mut h, Role::Button, "Yes");
    press(&mut h, Modifiers::NONE, Key::Escape);
    assert!(!has(&h, Role::Button, "Yes"));
    assert!(listed(&h, "old1"), "the window is closed");
    assert_eq!(branches(&dir), before);

    // While the question is up, someone commits on old2.
    click(&mut h, Role::Button, "Delete");
    wait_for_label(&mut h, Role::Button, "Yes");
    run(&dir, &["branch", "-f", "old2", "main~1"]);
    let moved = rev(&dir, "refs/heads/old2");
    click(&mut h, Role::Button, "Yes");
    let report = report(&mut h);
    assert_eq!(
        branches(&dir),
        ["busy", "main", "old2", "other", "unmerged"]
    );
    assert_eq!(rev(&dir, "refs/heads/old2"), moved);
    assert!(report.starts_with("Deleted 2 branches."), "{report}");
    assert!(
        report.contains(&format!("git branch old1 {old1}")),
        "{report}"
    );
    assert!(report.contains("old2: it has moved to"), "{report}");
    delete_clean_up(name, dir);
}

#[test]
fn unmerged_branches_need_the_option_and_are_named() {
    let name = "plugin-delete-unmerged";
    let (mut h, dir) = delete_fixture(name, "");
    let unmerged = rev(&dir, "refs/heads/unmerged");
    open_delete(&mut h, "old1");
    check(&mut h, "Include unmerged branches");
    click(&mut h, Role::Button, "Search branches");
    wait_for_label(&mut h, Role::CheckBox, "unmerged");
    assert!(listed(&h, "other"));
    // Never ticked by the program.
    assert!(!is_checked(&h, Role::CheckBox, "unmerged"));
    check(&mut h, "unmerged");
    for name in ["feature", "old1", "old2"] {
        check(&mut h, name);
    }
    click(&mut h, Role::Button, "Delete");
    let question = label_with(&mut h, "Are you sure to delete");
    assert!(
        question.contains("NOT merged into HEAD, their commits are left dangling:\nunmerged"),
        "{question}"
    );
    click(&mut h, Role::Button, "Yes");
    let report = report(&mut h);
    assert!(report.contains(&format!("git branch unmerged {unmerged}")));
    assert_eq!(
        branches(&dir),
        ["busy", "feature", "main", "old1", "old2", "other"]
    );
    delete_clean_up(name, dir);
}

#[test]
fn remote_branches_are_deleted_with_a_lease() {
    let name = "plugin-delete-remote";
    let prefs = "from_remote=yes\ninclude_unmerged=yes\n";
    let (dir, conf) = fixture(name, DELETE_FILE, prefs);
    let other = Other::new(name);
    let origin = temp_path(&format!("{name}-origin"));
    let topic = rev(&origin, "refs/heads/topic");
    let mut h = open_configured(&conf, &dir);
    open_delete(&mut h, "origin/feature");
    assert!(!listed(&h, "origin/main"));
    check(&mut h, "origin/topic");

    // Someone pushes to feature: the remote-tracking branch here does not know.
    run(
        &other.0,
        &["checkout", "-q", "-b", "feature", "origin/feature"],
    );
    commit_file(&other.0, "late.txt", "late\n", "Late work");
    run(&other.0, &["push", "-q", "origin", "feature"]);
    let late = rev(&origin, "refs/heads/feature");

    click(&mut h, Role::Button, "Delete");
    click(&mut h, Role::Button, "Yes");
    // The second question, about the remote.
    let question = label_with(&mut h, "DANGEROUS ACTION!");
    assert!(question.contains("remote 'origin'"), "{question}");
    assert!(has_ref(&origin, "refs/heads/topic"));
    click(&mut h, Role::Button, "Yes");
    let report = report(&mut h);
    // The window of the push stays, with what the remote said, until it is closed.
    let log = h.state().process_log().unwrap().to_owned();
    assert!(log.contains("feature"), "{log}");
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    label_with(&mut h, "git push origin");

    assert_eq!(rev(&origin, "refs/heads/feature"), late);
    assert!(!has_ref(&origin, "refs/heads/topic"), "{report}");
    assert!(
        report.contains(&format!("git push origin {topic}:refs/heads/topic")),
        "{report}"
    );
    assert!(report.contains("Kept:\norigin/feature:"), "{report}");
    clean_up(name, dir);
}

#[test]
fn tracking_branches_are_created_for_the_remote_ones() {
    let (mut h, dir) = open_branch_fixture("plugin-tracking");
    let main = rev(&dir, "refs/heads/main");
    pick(&mut h, TRACKING);
    label_with(&mut h, "topic  (tracks origin/topic)");
    click(&mut h, Role::Button, TRACKING);
    let report = report(&mut h);
    assert_eq!(report, "1 local tracking branch has been created.");
    assert_eq!(
        rev(&dir, "refs/heads/topic"),
        rev(&dir, "refs/remotes/origin/topic")
    );
    assert_eq!(run(&dir, &["config", "branch.topic.remote"]), "origin");
    // The existing ones are left alone.
    assert_eq!(rev(&dir, "refs/heads/main"), main);
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the new branch in the history", |h| {
        h.state().repo().unwrap().ref_tree.branches.leaf_count() == 5
    });
    clean_up("plugin-tracking", dir);
}

/// The options with a global git configuration of the test's own.
fn with_global(conf: &Path, dir: Option<&Path>, global: &Path) -> AppOptions {
    let env = [
        ("GIT_CONFIG_GLOBAL", global.as_os_str().to_owned()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ];
    AppOptions {
        git_env: env.map(|(key, value)| (key.to_owned(), value)).to_vec(),
        ..options(Some(conf), dir)
    }
}

fn config_of(file: &Path, key: &str) -> String {
    let out = Command::new("git")
        .args(["config", "--file"])
        .arg(file)
        .args(["--get", key])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// Nothing on the screen or in the command log says the password.
fn assert_hidden(h: &Harness<'_, GitExtApp>, secret: &str) {
    for node in h.query_all(egui_kittest::kittest::by()) {
        let node = node.accesskit_node();
        for text in [node.label(), node.value()].into_iter().flatten() {
            assert!(!text.contains(secret), "{text} shows the password");
        }
    }
    for entry in gitext_git::command_log() {
        let line = format!("{entry:?}");
        assert!(!line.contains(secret), "the log has the password: {line}");
    }
}

#[test]
fn the_proxy_is_set_and_unset_without_showing_its_password() {
    let prefs = "username=alice\npassword=pr0xy word\nproxy=proxy.example\nport=3128\n";
    let (dir, conf) = fixture("plugin-proxy", PROXY_FILE, prefs);
    let global = dir.join(".git/test-global");
    let local = dir.join(".git/config");
    let mut h = open_with(with_global(&conf, Some(&dir), &global));
    pick(&mut h, PROXY);
    wait_for_label(&mut h, Role::TextInput, "Global http.proxy:");
    click(&mut h, Role::Button, "Set proxy");
    h.run();
    let value = "alice:pr0xy%20word@proxy.example:3128";
    assert_eq!(config_of(&global, "http.proxy"), value);
    assert_eq!(config_of(&local, "http.proxy"), "");
    let shown = "alice:***@proxy.example:3128";
    assert_eq!(value_of(&h, "Global http.proxy:"), shown);
    assert_eq!(value_of(&h, "Local http.proxy:"), shown);
    assert_hidden(&h, "pr0xy");

    // For this repository alone.
    check(&mut h, "Apply globally");
    click(&mut h, Role::Button, "Set proxy");
    h.run();
    assert_eq!(config_of(&local, "http.proxy"), value);
    click(&mut h, Role::Button, "Unset proxy");
    h.run();
    assert_eq!(config_of(&local, "http.proxy"), "");
    assert_eq!(config_of(&global, "http.proxy"), value);
    assert_hidden(&h, "pr0xy");
    clean_up("plugin-proxy", dir);
}

#[test]
fn the_settings_of_the_plugins_survive_a_restart() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = make_fixture("plugin-settings");
    let conf = dir.join(".git/test-conf");
    let global = dir.join(".git/test-global");
    let mut h = open_with(with_global(&conf, Some(&dir), &global));
    pick(&mut h, "Plugins settings...");
    click(&mut h, Role::Button, FETCH);
    replace_text(&mut h, "Fetch every (seconds) - set to 0 to disable", "600");
    check(&mut h, "Refresh view after fetch");
    click(&mut h, Role::Button, DELETE);
    replace_text(&mut h, "Delete branches older than x days", "90");
    click(&mut h, Role::Button, PROXY);
    replace_text(&mut h, "HTTP proxy", "proxy.example");
    h.get_by_role_and_label(Role::PasswordInput, "Password")
        .click();
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, "Password")
        .type_text("pr0xy");
    h.run();
    assert_hidden(&h, "pr0xy");
    click(&mut h, Role::Button, "OK");
    h.run();
    drop(h);

    let read = |file: &str| std::fs::read_to_string(conf.join(file)).unwrap();
    assert!(read(FETCH_FILE).contains("interval=600\n"));
    assert!(read(FETCH_FILE).contains("refresh=yes\n"));
    assert!(read(DELETE_FILE).contains("days=90\n"));
    assert!(read(PROXY_FILE).contains("proxy=proxy.example\n"));
    let mode = std::fs::metadata(conf.join(PROXY_FILE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut h = open_with(with_global(&conf, Some(&dir), &global));
    // The fetch plugin's own entry opens its page.
    pick(&mut h, FETCH);
    wait_for_label(&mut h, Role::CheckBox, "Refresh view after fetch");
    assert!(is_checked(&h, Role::CheckBox, "Refresh view after fetch"));
    let every = "Fetch every (seconds) - set to 0 to disable";
    assert_eq!(value_of(&h, every), "600");
    click(&mut h, Role::Button, DELETE);
    assert_eq!(value_of(&h, "Delete branches older than x days"), "90");
    click(&mut h, Role::Button, PROXY);
    assert_eq!(value_of(&h, "HTTP proxy"), "proxy.example");
    assert_hidden(&h, "pr0xy");
    clean_up("plugin-settings", dir);
}

#[test]
fn entries_are_greyed_without_a_repository_and_work_in_a_bare_one() {
    let dir = make_fixture("plugin-bare");
    let mut h = harness(GitExtApp::with_options(options(None, None)));
    h.run();
    click(&mut h, Role::Button, "Plugins");
    for item in [TRACKING, DELETE, FETCH] {
        assert!(disabled(&h, Role::MenuItem, item), "{item}");
    }
    assert!(!disabled(&h, Role::MenuItem, PROXY));
    assert!(!disabled(&h, Role::MenuItem, "Plugins settings..."));
    drop(h);

    let bare = temp_path("plugin-bare-clone");
    let _ = std::fs::remove_dir_all(&bare);
    let from = dir.to_str().unwrap();
    run(
        &dir,
        &["clone", "-q", "--bare", from, bare.to_str().unwrap()],
    );
    let mut h = open_app(&bare);
    click(&mut h, Role::Button, "Plugins");
    for item in [TRACKING, DELETE, FETCH, PROXY] {
        assert!(!disabled(&h, Role::MenuItem, item), "{item}");
    }
    click(&mut h, Role::MenuItem, DELETE);
    wait_for_label(&mut h, Role::CheckBox, "Include unmerged branches");
    let _ = std::fs::remove_dir_all(bare);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_long_branch_name_does_not_shift_the_columns() {
    let name = "plugin-delete-long";
    let (mut h, dir) = delete_fixture(name, "");
    let long = "old-and-merged/with-a-name-that-is-much-wider-than-the-column-of-names";
    run(&dir, &["branch", long, "refs/heads/old1"]);
    open_delete(&mut h, "old1");
    wait_for_label(&mut h, Role::CheckBox, long);
    h.run();
    // The dates, authors and messages start under their headers.
    let header = h
        .get_all_by_role_and_label(Role::Label, "Last activity")
        .map(|node| node.rect().left())
        .next()
        .unwrap();
    let row = h.get_by_role_and_label(Role::CheckBox, long).rect();
    let date = h
        .get_all_by_role(Role::Label)
        .map(|node| node.rect())
        .filter(|rect| (rect.center().y - row.center().y).abs() < 4.0)
        .map(|rect| rect.left())
        .fold(f32::INFINITY, f32::min);
    assert!((date - header).abs() < 1.0, "{date} {header} {row:?}");
    assert!(row.right() <= header, "{row:?} {header}");
    delete_clean_up(name, dir);
}
