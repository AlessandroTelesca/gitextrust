//! Submodules: the Repository menu, the manage window, the toolbar button, the left panel, the
//! diff views, the commit window, conflicts, the recursive push and the update after a
//! checkout or a pull.
//!
//! git does not clone a submodule from a local path unless it is told to, so the fixtures serve
//! their sources over git's "dumb" HTTP protocol, which needs a plain file server only.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::{Desktop, Host, Launch};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

/// Serves the files of `root` over HTTP. Returns the port.
fn serve(root: PathBuf) -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut lines = BufReader::new(stream.try_clone().ok()?).lines();
                let request = lines.next()?.ok()?;
                let path = request.split(' ').nth(1)?.split('?').next()?.to_owned();
                while !lines.next()?.ok()?.is_empty() {}
                let file = std::fs::read(root.join(path.trim_start_matches('/')));
                let (status, body) = match file {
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

fn identify(dir: &Path) {
    run(dir, &["config", "user.name", "Grace Hopper"]);
    run(dir, &["config", "user.email", "grace@example.com"]);
}

fn init(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run(dir, &["init", "-q", "-b", "main"]);
    identify(dir);
}

/// The programs started.
#[derive(Clone, Default)]
struct Started(Arc<Mutex<Vec<Launch>>>);

impl Started {
    /// The arguments of the last one.
    fn args(&self) -> Vec<OsString> {
        let started = self.0.lock().unwrap();
        started.last().map(|l| l.args.clone()).unwrap_or_default()
    }
}

impl Host for Started {
    fn find(&self, _: &str) -> Option<PathBuf> {
        None
    }

    fn var(&self, _: &str) -> Option<OsString> {
        None
    }

    fn start(&self, launch: &Launch, _: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
        self.0.lock().unwrap().push(launch.clone());
        Ok(())
    }
}

/// `project` with the submodule `lib`, which has the submodule `inner`.
struct Project {
    root: PathBuf,
    top: PathBuf,
    url: String,
    conf: PathBuf,
}

impl Project {
    fn new(name: &str) -> Self {
        let root = temp_dir(name).canonicalize().unwrap();
        std::fs::create_dir_all(root.join("served")).unwrap();
        let url = format!("http://127.0.0.1:{}", serve(root.join("served")));
        let conf = root.join("conf");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
        let fx = Self {
            top: root.join("project"),
            root,
            url,
            conf,
        };

        fx.source("inner");
        fx.publish("inner");
        let library = fx.source("library");
        let inner = fx.url_of("inner");
        run(&library, &["submodule", "--quiet", "add", &inner, "inner"]);
        run(&library, &["commit", "-q", "-m", "Add inner"]);
        fx.publish("library");

        init(&fx.top);
        commit_file(&fx.top, "a.txt", "one\n", "Start");
        let library = fx.url_of("library");
        run(&fx.top, &["submodule", "--quiet", "add", &library, "lib"]);
        let update = ["submodule", "--quiet", "update", "--init", "--recursive"];
        run(&fx.top, &update);
        run(&fx.top, &["commit", "-q", "-m", "Add lib"]);
        identify(&fx.lib());
        identify(&fx.inner());
        fx
    }

    fn lib(&self) -> PathBuf {
        self.top.join("lib")
    }

    fn inner(&self) -> PathBuf {
        self.top.join("lib/inner")
    }

    fn url_of(&self, name: &str) -> String {
        format!("{}/{name}.git", self.url)
    }

    /// A repository with one commit, to be published.
    fn source(&self, name: &str) -> PathBuf {
        let dir = self.root.join(format!("src-{name}"));
        init(&dir);
        let subject = format!("{name} one");
        commit_file(&dir, &format!("{name}.txt"), "one\n", &subject);
        dir
    }

    fn published(&self, name: &str) -> PathBuf {
        self.root.join(format!("served/{name}.git"))
    }

    fn publish(&self, name: &str) {
        let source = self.root.join(format!("src-{name}"));
        let bare = self.published(name);
        run(
            &self.root,
            &[
                "clone",
                "-q",
                "--bare",
                source.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        run(&bare, &["update-server-info"]);
    }

    fn open(&self, dir: &Path) -> Harness<'static, GitExtApp> {
        open_configured(&self.conf, dir)
    }

    /// Open with a desktop that only takes down what would have been started.
    fn open_with_desktop(&self, dir: &Path) -> (Harness<'static, GitExtApp>, Started) {
        let started = Started::default();
        let options = AppOptions {
            desktop: Desktop::of(started.clone()),
            ..options(Some(&self.conf), Some(dir))
        };
        (open_with(options), started)
    }

    fn setting(&self, file: &str) -> String {
        std::fs::read_to_string(self.conf.join(file)).unwrap_or_default()
    }

    /// Commit `file` in `lib`, on its branch.
    fn commit_in_lib(&self, file: &str, subject: &str) -> String {
        commit_file(&self.lib(), file, "more\n", subject);
        head(&self.lib())
    }

    /// Record in `project` what `lib` has checked out.
    fn record_lib(&self, subject: &str) {
        run(&self.top, &["add", "lib"]);
        run(&self.top, &["commit", "-q", "-m", subject]);
    }
}

/// The commit checked out in `dir`.
fn head(dir: &Path) -> String {
    run(dir, &["rev-parse", "HEAD"])
}

/// The commit `dir` records for the submodule at `path`; empty if it is none.
fn recorded(dir: &Path, path: &str) -> String {
    let listed = run(dir, &["ls-files", "--stage", "--", path]);
    listed.split_whitespace().nth(1).unwrap_or("").to_owned()
}

fn gitmodules(dir: &Path, key: &str) -> String {
    let listed = run(dir, &["config", "-f", ".gitmodules", "--list"]);
    let prefix = format!("{key}=");
    listed
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .unwrap_or("")
        .to_owned()
}

fn wait_shown(h: &mut Harness<'_, GitExtApp>, dir: &Path) {
    let what = format!("{} shown", dir.display());
    wait_for(h, &what, |h| {
        h.state().repo().is_some_and(|r| r.info.root() == dir) && loaded(h.state())
    });
    h.run();
}

fn titles(h: &Harness<'_, GitExtApp>) -> Vec<String> {
    h.state().window_titles()
}

/// Right click and pick `item`, once the node is there.
fn menu_of(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str, item: &str) {
    wait_for_label(h, role, label);
    h.run();
    pick_from_menu(h, role, label, item);
}

/// The button `label` that is furthest down: not the one of the toolbar or the side panel.
fn click_lowest(h: &mut Harness<'_, GitExtApp>, label: &str) {
    wait_for_label(h, Role::Button, label);
    h.run();
    h.get_all_by_role_and_label(Role::Button, label)
        .max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .click();
    h.step();
    h.step();
}

/// The toolbar's drop-down, once its list is that of the repository shown.
fn submodule_list(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Submodule list");
    wait_for_label(h, Role::MenuItem, item);
    h.run();
}

#[test]
fn the_manage_window_adds_updates_synchronizes_and_removes_submodules() {
    let fx = Project::new("sub-manage");
    fx.source("extra");
    fx.publish("extra");
    // `lib` stands one commit behind what is recorded.
    let lib_recorded = recorded(&fx.top, "lib");
    run(&fx.lib(), &["checkout", "-q", "HEAD~1"]);
    let mut h = fx.open(&fx.top);

    repository_menu_pick(&mut h, "Manage submodules...");
    wait_for_label(&mut h, Role::ListItem, "lib");
    manage_settle(&mut h);
    label_with(&mut h, "Modified (another commit is checked out");
    label_with(&mut h, &fx.url_of("library"));

    click(&mut h, Role::Button, "Update");
    wait_idle(&mut h, "the update", || head(&fx.lib()) == lib_recorded);
    manage_settle(&mut h);
    label_with(&mut h, "Up-to-date");

    // Add: nothing typed is refused; the local path follows the URL.
    click(&mut h, Role::Button, "Add submodule");
    wait_for_label(&mut h, Role::TextInput, "Path to submodule");
    click(&mut h, Role::Button, "Add");
    label_with(&mut h, "A remote path and local path are required");
    let extra = fx.url_of("extra");
    replace_text(&mut h, "Path to submodule", &extra);
    assert_eq!(value_of(&h, "Local path"), "extra");
    click(&mut h, Role::Button, "Add");
    wait_for_label(&mut h, Role::ListItem, "extra");
    manage_settle(&mut h);
    assert_eq!(gitmodules(&fx.top, "submodule.extra.url"), extra);
    assert_eq!(
        read(fx.top.join("extra/extra.txt")),
        "one\n",
        "the submodule was cloned"
    );
    assert!(!recorded(&fx.top, "extra").is_empty());

    // Synchronize takes the URL of .gitmodules.
    let moved = fx.url_of("moved");
    let set = ["config", "-f", ".gitmodules", "submodule.lib.url", &moved];
    run(&fx.top, &set);
    click(&mut h, Role::ListItem, "lib");
    click(&mut h, Role::Button, "Synchronize");
    wait_idle(&mut h, "the synchronisation", || {
        run(&fx.top, &["config", "submodule.lib.url"]) == moved
            && run(&fx.lib(), &["config", "remote.origin.url"]) == moved
    });
    manage_settle(&mut h);

    // A removal that is not confirmed changes nothing.
    click(&mut h, Role::ListItem, "extra");
    click(&mut h, Role::Button, "Remove");
    label_with(
        &mut h,
        "Are you sure you want to remove the submodule 'extra'?",
    );
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);
    assert_eq!(gitmodules(&fx.top, "submodule.extra.url"), extra);
    assert!(!recorded(&fx.top, "extra").is_empty());

    // git refuses while .gitmodules has changes that are not staged: it says so over the
    // window.
    click(&mut h, Role::Button, "Remove");
    click(&mut h, Role::Button, "Yes");
    label_with(&mut h, "stage your changes to .gitmodules");
    click(&mut h, Role::Button, "OK");
    manage_settle(&mut h);
    assert!(!recorded(&fx.top, "extra").is_empty());

    run(&fx.top, &["add", ".gitmodules"]);
    click(&mut h, Role::Button, "Remove");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the removal", || {
        recorded(&fx.top, "extra").is_empty()
    });
    manage_settle(&mut h);
    assert_eq!(gitmodules(&fx.top, "submodule.extra.url"), "");
    assert!(!has(&h, Role::ListItem, "extra"));
    escape(&mut h);
    manage_settle(&mut h);
    assert!(!has(&h, Role::Button, "Add submodule"));
}

#[test]
fn a_submodule_is_added_on_a_branch_listed_from_its_source_and_pulled() {
    let fx = Project::new("sub-add");
    let extra = fx.source("extra");
    run(&extra, &["checkout", "-q", "-b", "side"]);
    commit_file(&extra, "side.txt", "side\n", "On the side");
    fx.publish("extra");
    let mut h = fx.open(&fx.top);
    repository_menu_pick(&mut h, "Manage submodules...");
    wait_for_label(&mut h, Role::ListItem, "lib");
    manage_settle(&mut h);

    // A password in the URL ends up in .gitmodules, which is asked about.
    click(&mut h, Role::Button, "Add submodule");
    wait_for_label(&mut h, Role::TextInput, "Path to submodule");
    let secret = fx.url_of("extra").replace("://", "://ada:s3cret@");
    replace_text(&mut h, "Path to submodule", &secret);
    click(&mut h, Role::Button, "Add");
    label_with(&mut h, "The URL contains a password.");
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);
    assert_eq!(gitmodules(&fx.top, "submodule.extra.url"), "");

    replace_text(&mut h, "Path to submodule", &fx.url_of("extra"));
    // The side panel has a toggle of the same name.
    click_lowest(&mut h, "Branches");
    wait_for_label(&mut h, Role::ListBoxOption, "side");
    click(&mut h, Role::ListBoxOption, "side");
    assert_eq!(value_of(&h, "Branch"), "side");
    click(&mut h, Role::Button, "Add");
    wait_for_label(&mut h, Role::ListItem, "extra");
    manage_settle(&mut h);
    assert_eq!(gitmodules(&fx.top, "submodule.extra.branch"), "side");
    assert_eq!(read(fx.top.join("extra/side.txt")), "side\n");

    // "Pull" of the selected submodule.
    let library = fx.root.join("src-library");
    commit_file(&library, "more.txt", "more\n", "More of the library");
    let published = fx.published("library");
    let to = published.to_str().unwrap();
    run(&library, &["push", "-q", to, "main"]);
    run(&published, &["update-server-info"]);
    click(&mut h, Role::ListItem, "lib");
    click(&mut h, Role::Button, "Pull");
    wait_for_label(&mut h, Role::Button, "Stash changes");
    let want = head(&library);
    click_lowest(&mut h, "Pull");
    wait_idle(&mut h, "the pull", || head(&fx.lib()) == want);
}

#[test]
fn the_update_after_a_checkout_is_a_setting() {
    let fx = Project::new("sub-setting");
    let mut h = fx.open(&fx.top);
    press(&mut h, Modifiers::COMMAND, Key::Comma);
    click(&mut h, Role::Button, "Confirmations");
    click(&mut h, Role::ComboBox, "Update submodules on checkout");
    click(&mut h, Role::ListBoxOption, "Leave them");
    click(&mut h, Role::Button, "OK");
    wait_idle(&mut h, "the setting saved", || {
        fx.setting("submodules.txt")
            .contains("update_on_checkout=no")
    });
}

#[test]
fn the_repository_menu_updates_and_synchronizes_every_submodule() {
    let fx = Project::new("sub-all");
    // A clone without its submodules.
    let fresh = fx.root.join("fresh");
    let top = fx.top.to_str().unwrap();
    run(&fx.root, &["clone", "-q", top, "fresh"]);
    let mut h = fx.open(&fresh);

    repository_menu_pick(&mut h, "Update all submodules");
    wait_idle(&mut h, "the nested submodule", || {
        fresh.join("lib/inner/inner.txt").exists()
    });
    manage_settle(&mut h);
    assert_eq!(head(&fresh.join("lib")), recorded(&fresh, "lib"));

    let moved = fx.url_of("moved");
    let set = ["config", "-f", ".gitmodules", "submodule.lib.url", &moved];
    run(&fresh, &set);
    repository_menu_pick(&mut h, "Synchronize all submodules");
    wait_idle(&mut h, "the synchronisation", || {
        run(&fresh, &["config", "submodule.lib.url"]) == moved
    });
    manage_settle(&mut h);
}

#[test]
fn the_toolbar_button_leads_into_nested_submodules_and_back() {
    let fx = Project::new("sub-toolbar");
    let mut h = fx.open(&fx.top);

    submodule_list(&mut h, "lib (main)");
    assert!(!has(&h, Role::MenuItem, "Update current submodule"));
    assert!(!has(&h, Role::MenuItem, "Superproject: project"));
    click(&mut h, Role::MenuItem, "lib/inner (no branch)");
    wait_shown(&mut h, &fx.inner());

    // Two levels down: the superproject and the top project are different ones.
    submodule_list(&mut h, "Superproject: lib");
    assert!(has(&h, Role::MenuItem, "Top project: project"));
    assert!(has(&h, Role::MenuItem, "No submodules"));
    assert!(has(&h, Role::MenuItem, "lib/inner (no branch) — open"));
    escape(&mut h);
    // In a submodule the button itself goes up.
    click(&mut h, Role::Button, "Go to superproject");
    wait_shown(&mut h, &fx.lib());

    // "Update current submodule" is run in the superproject.
    let want = recorded(&fx.top, "lib");
    run(&fx.lib(), &["checkout", "-q", "HEAD~1"]);
    submodule_list(&mut h, "Superproject: project");
    assert!(!has(&h, Role::MenuItem, "Top project: project"));
    assert!(has(&h, Role::MenuItem, "inner (no branch)") || has(&h, Role::MenuItem, "inner"));
    click(&mut h, Role::MenuItem, "Update current submodule");
    wait_idle(&mut h, "lib", || head(&fx.lib()) == want);
    manage_settle(&mut h);

    click(&mut h, Role::Button, "Go to superproject");
    wait_shown(&mut h, &fx.top);
    // At the top the button opens the list. The side panel's toggle has the same name; the
    // toolbar is above it.
    wait_for(&mut h, "the button", |h| {
        !has(h, Role::Button, "Go to superproject")
    });
    h.query_all_by_role_and_label(Role::Button, "Submodules")
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .unwrap()
        .click();
    wait_for_label(&mut h, Role::MenuItem, "Update all submodules");
}

#[test]
fn a_repository_without_submodules_lists_none() {
    let dir = make_commit_repo("sub-none");
    let mut h = open_app(&dir);
    click(&mut h, Role::Button, "Submodule list");
    wait_for_label(&mut h, Role::MenuItem, "No submodules");
    escape(&mut h);
    assert!(has(&h, Role::TreeItem, "Submodules"));
}

#[test]
fn the_side_panel_opens_updates_resets_stashes_and_commits_submodules() {
    let fx = Project::new("sub-panel");
    let (mut h, started) = fx.open_with_desktop(&fx.top);
    wait_for_label(&mut h, Role::TreeItem, "project (main)");
    wait_for_label(&mut h, Role::TreeItem, "inner (no branch)");

    // The project shown has "Manage...", a submodule of it has not.
    right_click(&mut h, (Role::TreeItem, "lib (main)"));
    wait_for_label(&mut h, Role::MenuItem, "Commit");
    assert!(!has(&h, Role::MenuItem, "Manage..."));
    assert!(!has(&h, Role::MenuItem, "Synchronize"));
    escape(&mut h);
    menu_of(&mut h, Role::TreeItem, "project (main)", "Manage...");
    wait_for_label(&mut h, Role::Button, "Add submodule");
    manage_settle(&mut h);
    escape(&mut h);
    manage_settle(&mut h);

    let want = recorded(&fx.top, "lib");
    run(&fx.lib(), &["checkout", "-q", "HEAD~1"]);
    menu_of(&mut h, Role::TreeItem, "lib (main)", "Update");
    wait_idle(&mut h, "the update", || head(&fx.lib()) == want);
    manage_settle(&mut h);

    // Reset asks first.
    write(&fx.lib(), "library.txt", "changed\n");
    let label = "lib (no branch)";
    press(&mut h, Modifiers::NONE, Key::F5);
    menu_of(&mut h, Role::TreeItem, label, "Reset");
    click(&mut h, Role::Button, "Cancel");
    manage_settle(&mut h);
    assert_eq!(text_of(&fx.lib(), "library.txt"), "changed\n");
    menu_of(&mut h, Role::TreeItem, label, "Reset");
    click(&mut h, Role::Button, "Reset");
    wait_idle(&mut h, "the reset", || {
        // git replaces the file: it is not there for a moment.
        std::fs::read_to_string(fx.lib().join("library.txt")).is_ok_and(|t| t == "one\n")
    });
    manage_settle(&mut h);

    write(&fx.lib(), "library.txt", "stashed\n");
    menu_of(&mut h, Role::TreeItem, label, "Stash");
    wait_idle(&mut h, "the stash", || stashes(&fx.lib()).len() == 1);
    manage_settle(&mut h);
    assert_eq!(text_of(&fx.lib(), "library.txt"), "one\n");

    write(&fx.lib(), "library.txt", "to commit\n");
    menu_of(&mut h, Role::TreeItem, label, "Commit");
    let title = format!("Commit to (no branch) ({})", fx.lib().display());
    wait_for(&mut h, "the commit window of lib", |h| {
        titles(h) == [title.clone()]
    });
    escape(&mut h);
    wait_for(&mut h, "it closed", |h| titles(h).is_empty());

    // A second window is this program started again.
    menu_of(&mut h, Role::TreeItem, label, "Open in a new window");
    wait_for(&mut h, "the second instance", |_| {
        started.args() == [fx.lib().into_os_string()]
    });

    // A double click goes there, and back.
    double_click(&mut h, (Role::TreeItem, label));
    wait_shown(&mut h, &fx.lib());
    wait_for_label(&mut h, Role::TreeItem, "project (main)");
    double_click(&mut h, (Role::TreeItem, "project (main)"));
    wait_shown(&mut h, &fx.top);
    menu_of(&mut h, Role::TreeItem, "inner (no branch)", "Open");
    wait_shown(&mut h, &fx.inner());
}

#[test]
fn a_changed_submodule_shows_its_commits_and_opens_at_the_new_one() {
    let fx = Project::new("sub-diff");
    let old = head(&fx.lib());
    let new = fx.commit_in_lib("two.txt", "lib two");
    fx.record_lib("Move lib");
    let mut h = fx.open(&fx.top);

    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "Type: Fast Forward");

    assert!(has(&h, Role::ListItem, "Submodule lib"));
    // The view shows a tab as spaces up to the next eighth column.
    assert!(has(&h, Role::ListItem, &format!("From:   {old}")));
    assert!(has(&h, Role::ListItem, &format!("To:     {new}")));
    assert!(has(&h, Role::ListItem, "Commits: 1 added, 0 removed"));
    assert!(has(
        &h,
        Role::ListItem,
        &format!("  > {}  lib two", &new[..8])
    ));
    let bare = format!("+Subproject commit {new}");
    assert!(!has(&h, Role::ListItem, &bare));

    // The work tree: nothing but a change of the submodule's files.
    write(&fx.lib(), "two.txt", "dirty\n");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_for_label(&mut h, Role::ListItem, "Working directory");
    h.run();
    row(&h, "Working directory").click();
    wait_for_label(&mut h, Role::ListItem, "Type: Same commit Dirty");
    assert!(has(&h, Role::ListItem, &format!("Commit: {new} (dirty)")));

    row(&h, "Move lib").click();
    wait_for_label(&mut h, Role::ListItem, "Type: Fast Forward");
    h.run();
    right_click(&mut h, (Role::ListItem, "lib"));
    wait_for_label(&mut h, Role::MenuItem, "Open submodule");
    escape(&mut h);
    double_click(&mut h, (Role::ListItem, "lib"));
    wait_shown(&mut h, &fx.lib());
    wait_for(&mut h, "the commit selected", |h| {
        selected_subject(h) == "lib two"
    });
}

#[test]
fn the_commit_window_acts_on_a_submodule_entry() {
    let fx = Project::new("sub-commit");
    let want = recorded(&fx.top, "lib");
    write(&fx.lib(), "library.txt", "changed\n");
    let (mut h, started) = fx.open_with_desktop(&fx.top);

    open_commit_dialog(&mut h);
    wait_files(&mut h, &["lib"], &[]);
    // Not in a submodule.
    assert!(!has(&h, Role::CheckBox, "Stage in Superproject"));
    wait_for_label(&mut h, Role::ListItem, "Type: Same commit Dirty");
    assert!(has(&h, Role::ListItem, &format!("Commit: {want} (dirty)")));

    let entry = |h: &mut Harness<'_, GitExtApp>, item: &str| {
        h.run();
        file(h, UNSTAGED, "lib").click_secondary();
        h.step();
        h.step();
        click(h, Role::MenuItem, item);
    };
    entry(&mut h, "Open with Git Extensions");
    wait_for(&mut h, "the second instance", |_| {
        started.args() == [fx.lib().into_os_string()]
    });

    entry(&mut h, "Stash submodule changes");
    wait_idle(&mut h, "the stash", || stashes(&fx.lib()).len() == 1);
    wait_files(&mut h, &[], &[]);
    assert_eq!(text_of(&fx.lib(), "library.txt"), "one\n");

    // Another commit checked out and a changed file.
    fx.commit_in_lib("two.txt", "lib two");
    write(&fx.lib(), "two.txt", "dirty\n");
    click_in_window(&mut h, Role::Button, "Refresh (F5)");
    wait_files(&mut h, &["lib"], &[]);
    entry(&mut h, "Reset submodule changes");
    click(&mut h, Role::Button, "Reset");
    wait_idle(&mut h, "the reset", || {
        text_of(&fx.lib(), "two.txt") == "more\n"
    });
    wait_until(&mut h, "it to end", |app| !app.is_manage_busy());
    h.run();

    wait_files(&mut h, &["lib"], &[]);
    entry(&mut h, "Update submodule");
    wait_idle(&mut h, "the update", || head(&fx.lib()) == want);
    wait_files(&mut h, &[], &[]);

    write(&fx.lib(), "library.txt", "to commit\n");
    click_in_window(&mut h, Role::Button, "Refresh (F5)");
    wait_files(&mut h, &["lib"], &[]);
    entry(&mut h, "Commit submodule changes");
    let lib = format!("({})", fx.lib().display());
    wait_for(&mut h, "the commit window of lib", |h| {
        titles(h).iter().any(|title| title.ends_with(&lib))
    });
}

#[test]
fn a_commit_in_a_submodule_is_staged_in_the_superproject() {
    let fx = Project::new("sub-stage");
    write(&fx.lib(), "library.txt", "first\n");
    let mut h = fx.open(&fx.lib());
    open_commit_dialog(&mut h);
    wait_for_label(&mut h, Role::CheckBox, "Stage in Superproject");
    let commit = |h: &mut Harness<'_, GitExtApp>, subject: &str| {
        wait_files(h, &["library.txt"], &[]);
        double_click_file(h, UNSTAGED, "library.txt");
        wait_files(h, &[], &["library.txt"]);
        type_message(h, subject);
        dialog_button(h, "Commit").click();
        wait_idle(h, "the commit", || head_subject(&fx.lib()) == subject);
    };
    commit(&mut h, "Staged above");
    let new = head(&fx.lib());
    wait_idle(&mut h, "the superproject", || {
        recorded(&fx.top, "lib") == new
    });
    assert_eq!(run(&fx.top, &["diff", "--cached", "--name-only"]), "lib");

    wait_for(&mut h, "the window closed", |h| titles(h).is_empty());
    write(&fx.lib(), "library.txt", "second\n");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);
    open_commit_dialog(&mut h);
    click(&mut h, Role::CheckBox, "Stage in Superproject");
    h.run();
    assert!(
        fx.setting("submodules.txt")
            .contains("stage_in_superproject=no")
    );
    commit(&mut h, "Not staged above");
    wait_for(&mut h, "the window closed", |h| titles(h).is_empty());
    assert_eq!(recorded(&fx.top, "lib"), new);
}

/// `main` and `other` record commits of `lib` that do not follow each other.
fn conflicting_project(name: &str) -> (Project, String, String) {
    let fx = Project::new(name);
    let base = head(&fx.lib());
    run(&fx.lib(), &["checkout", "-q", "-b", "theirs"]);
    let theirs = fx.commit_in_lib("theirs.txt", "lib theirs");
    run(&fx.top, &["checkout", "-q", "-b", "other"]);
    fx.record_lib("Other lib");
    run(&fx.top, &["checkout", "-q", "main"]);
    run(&fx.lib(), &["checkout", "-q", "-b", "ours", &base]);
    let ours = fx.commit_in_lib("ours.txt", "lib ours");
    fx.record_lib("Main lib");
    (fx, ours, theirs)
}

fn open_merge_submodule(h: &mut Harness<'_, GitExtApp>) {
    right_click(h, tree_item("refs/heads/other"));
    click(h, Role::MenuItem, "Merge into current branch...");
    wait_for_label(h, Role::TextInput, "Merge branch");
    click(h, Role::Button, "Merge");
    wait_for_label(h, Role::Label, "Merge conflicts");
    click(h, Role::Button, "Yes");
    wait_for_label(h, Role::ListItem, "lib");
    h.run();
    assert!(!has(h, Role::Button, "Open in mergetool"));
    click(h, Role::Button, "Merge submodule...");
    wait_for_label(h, Role::Button, "Stage Current");
    h.run();
}

#[test]
fn a_conflicted_submodule_is_solved_by_staging_what_is_checked_out() {
    let (fx, ours, theirs) = conflicting_project("sub-conflict");
    let (mut h, started) = fx.open_with_desktop(&fx.top);
    open_merge_submodule(&mut h);
    click(&mut h, Role::Button, "Open submodule");
    wait_for(&mut h, "the second instance", |_| {
        started.args() == [fx.lib().into_os_string()]
    });
    click_lowest(&mut h, "Refresh");
    label_with(&mut h, "There is a conflict on the submodule: lib");
    label_with(&mut h, &theirs);
    assert!(!run(&fx.top, &["ls-files", "--unmerged"]).is_empty());

    click(&mut h, Role::Button, "Stage Current");
    wait_idle(&mut h, "the staging", || {
        run(&fx.top, &["ls-files", "--unmerged"]).is_empty()
    });
    assert_eq!(recorded(&fx.top, "lib"), ours);
    wait_for(&mut h, "the window closed", |h| {
        !has(h, Role::Button, "Stage Current")
    });
}

#[test]
fn a_conflicted_submodule_is_solved_by_checking_out_a_branch_of_it() {
    let (fx, _, theirs) = conflicting_project("sub-conflict-checkout");
    let mut h = fx.open(&fx.top);
    open_merge_submodule(&mut h);

    click(&mut h, Role::Button, "Checkout Branch");
    wait_for_label(&mut h, Role::TextInput, "Select branch");
    replace_text(&mut h, "Select branch", "theirs");
    click(&mut h, Role::Button, "Checkout");
    wait_idle(&mut h, "the staging", || {
        run(&fx.top, &["ls-files", "--unmerged"]).is_empty()
    });
    assert_eq!(recorded(&fx.top, "lib"), theirs);
    assert_eq!(head_branch(&fx.lib()), "theirs");
}

#[test]
fn the_push_dialog_checks_or_pushes_the_submodules_too() {
    let fx = Project::new("sub-push");
    let bare = fx.root.join("origin.git");
    let origin = bare.to_str().unwrap();
    run(&fx.root, &["clone", "-q", "--bare", "project", origin]);
    run(&fx.top, &["remote", "add", "origin", origin]);
    run(&fx.top, &["fetch", "-q", "origin"]);
    run(&fx.top, &["branch", "-u", "origin/main"]);
    let library = fx.published("library");
    let set = ["remote", "set-url", "origin", library.to_str().unwrap()];
    run(&fx.lib(), &set);
    fx.commit_in_lib("two.txt", "lib two");
    fx.record_lib("Move lib");
    let on_remote = || {
        (
            head(&bare) == head(&fx.top),
            head(&library) == head(&fx.lib()),
        )
    };
    let mut h = fx.open(&fx.top);

    let push = |h: &mut Harness<'_, GitExtApp>, shown: &str, choice: Option<&str>| {
        press(h, Modifiers::COMMAND, Key::ArrowUp);
        wait_for_label(h, Role::TextInput, "Branch to push");
        if !has(h, Role::ComboBox, "Recursive submodules") {
            click(h, Role::Link, "Show options");
        }
        wait_for_label(h, Role::ComboBox, "Recursive submodules");
        h.run();
        assert_eq!(
            value_of_role(h, Role::ComboBox, "Recursive submodules"),
            shown
        );
        if let Some(choice) = choice {
            click(h, Role::ComboBox, "Recursive submodules");
            click(h, Role::Button, choice);
            h.run();
        }
        click(h, Role::Button, "Push");
    };
    // GE's default: the push is refused, the commit of `lib` being nowhere.
    push(&mut h, "Check", None);
    wait_for_label(&mut h, Role::Label, "Failed");
    assert_eq!(on_remote(), (false, false));
    escape(&mut h);
    escape(&mut h);
    wait_until(&mut h, "the push to end", |app| !app.is_remote_busy());
    h.run();

    push(&mut h, "Check", Some("On-demand"));
    wait_remote(&mut h, "both pushes", || on_remote() == (true, true));
    assert!(
        fx.setting("remote.txt")
            .contains("recursive_submodules=on-demand")
    );

    // "None" leaves the submodule alone.
    let kept = head(&fx.lib());
    fx.commit_in_lib("three.txt", "lib three");
    fx.record_lib("Move lib again");
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);
    push(&mut h, "On-demand", Some("None"));
    wait_remote(&mut h, "the push", || head(&bare) == head(&fx.top));
    assert_eq!(head(&library), kept);
}

/// The value a node shows.
fn value_of_role(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> String {
    let node = h.get_by_role_and_label(role, label);
    node.accesskit_node().value().unwrap_or_default()
}

#[test]
fn submodules_are_updated_after_a_checkout_as_asked_and_after_a_pull() {
    let fx = Project::new("sub-checkout");
    let old = head(&fx.lib());
    run(&fx.top, &["branch", "old"]);
    let new = fx.commit_in_lib("two.txt", "lib two");
    fx.record_lib("Move lib");
    let lib = fx.lib();
    let question = "Update submodules on checkout?";
    let mut h = fx.open(&fx.top);
    let checkout = |h: &mut Harness<'_, GitExtApp>, branch: &str| {
        let full = format!("refs/heads/{branch}");
        h.run();
        double_click(h, tree_item(&full));
        // With changes in the work tree, the dialog asks what to do with them.
        wait_for(h, "the checkout or its dialog", |h| {
            head_branch(&fx.top) == branch || has(h, Role::Button, "Checkout")
        });
        if head_branch(&fx.top) != branch {
            click(h, Role::Button, "Checkout");
        }
        wait_idle(h, "the checkout", || head_branch(&fx.top) == branch);
    };

    // Asked, and "No" is not remembered.
    checkout(&mut h, "old");
    label_with(&mut h, question);
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);
    assert_eq!(head(&lib), new);
    checkout(&mut h, "main");
    label_with(&mut h, question);
    click(&mut h, Role::Button, "No");
    manage_settle(&mut h);

    // "Yes", to be remembered.
    checkout(&mut h, "old");
    label_with(&mut h, question);
    click(&mut h, Role::CheckBox, "Remember choice");
    click(&mut h, Role::Button, "Yes");
    wait_idle(&mut h, "the update", || head(&lib) == old);
    manage_settle(&mut h);
    assert!(
        fx.setting("submodules.txt")
            .contains("update_on_checkout=yes")
    );

    // Then without a question.
    checkout(&mut h, "main");
    wait_idle(&mut h, "the update", || head(&lib) == new);
    manage_settle(&mut h);
    assert!(label_containing(&h, question).is_none());

    // So does a pull.
    let origin = fx.root.join("origin.git");
    let url = origin.to_str().unwrap();
    run(&fx.root, &["clone", "-q", "--bare", "project", url]);
    run(&fx.top, &["remote", "add", "origin", url]);
    run(&fx.top, &["fetch", "-q", "origin"]);
    run(&fx.top, &["branch", "-u", "origin/main"]);
    run(&fx.top, &["reset", "-q", "--hard", "HEAD~1"]);
    run(&fx.top, &["submodule", "--quiet", "update"]);
    assert_eq!(head(&lib), old);
    press(&mut h, Modifiers::NONE, Key::F5);
    wait_until(&mut h, "the refresh", loaded);
    pull_menu(&mut h, "Pull - merge");
    wait_idle(&mut h, "the pull and the update", || {
        head(&lib) == new && head_subject(&fx.top) == "Move lib"
    });
    manage_settle(&mut h);
}

#[test]
fn a_checkout_without_submodules_asks_nothing() {
    let dir = make_commit_repo("sub-checkout-none");
    run(&dir, &["branch", "side"]);
    let mut h = open_app(&dir);
    double_click(&mut h, tree_item("refs/heads/side"));
    wait_idle(&mut h, "the checkout", || head_branch(&dir) == "side");
    h.run();
    h.run();
    assert!(label_containing(&h, "Update submodules").is_none());
}
