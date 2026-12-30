//! The editors of git's files, "Add file to .gitignore", the sparse working copy, Git
//! maintenance and Repository settings; and that the tests stay out of the developer's home.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::{Desktop, Host, Launch};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

type App<'a> = Harness<'a, GitExtApp>;

const IGNORE: &str = "Content of .gitignore";
const EXCLUDE: &str = "Content of .git/info/exclude";
const NO_REFLOGS: &str =
    "Do not consider commits that are referenced only by an entry in a \nreflog to be reachable.";
const PRUNE: &str = "Remove all dangling objects";

/// A commit repository, opened.
fn open(name: &str) -> (App<'static>, PathBuf) {
    let dir = make_commit_repo(name);
    let h = open_app(&dir);
    (h, dir)
}

fn repository(h: &mut App<'_>, item: &str) {
    repository_menu_pick(h, item);
    manage_settle(h);
}

fn maintenance(h: &mut App<'_>, item: &str) {
    click(h, Role::Button, "Repository");
    pick_from_submenu(h, "Git maintenance", item);
    manage_settle(h);
}

fn content(h: &App<'_>, label: &str) -> String {
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

fn set_content(h: &mut App<'_>, label: &str, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, label);
    h.run();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .click();
    h.step();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.step();
    h.key_press(Key::Backspace);
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, label)
        .type_text(text);
    h.run();
    assert_eq!(content(h, label), text);
}

/// Click the button `label` that is not greyed: a question lies over a dialog with buttons of
/// the same name.
fn answer(h: &mut App<'_>, label: &str) {
    fn enabled<'a>(h: &'a App<'_>, label: &'a str) -> Option<egui_kittest::Node<'a>> {
        h.query_all_by_role_and_label(Role::Button, label)
            .find(|n| !n.accesskit_node().is_disabled())
    }
    wait_for(h, label, |h| enabled(h, label).is_some());
    enabled(h, label).unwrap().click();
    h.step();
    h.step();
    manage_settle(h);
}

fn said(h: &App<'_>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Wait for a label containing `text`.
fn says(h: &mut App<'_>, text: &str) {
    wait_for(h, text, |h| said(h, text));
}

fn closed(h: &mut App<'_>, label: &str) {
    wait_for(h, "the window to close", |h| {
        !has(h, Role::MultilineTextInput, label)
    });
}

fn right_click_file(h: &mut App<'_>, name: &str) {
    file(h, UNSTAGED, name).click_secondary();
    h.step();
    h.step();
}

fn menu_disabled(h: &App<'_>, item: &str) -> bool {
    h.get_by_role_and_label(Role::MenuItem, item)
        .accesskit_node()
        .is_disabled()
}

// -------------------------------------------------------------------------------------------------
// The tests' home
// -------------------------------------------------------------------------------------------------

#[test]
fn the_tests_run_in_a_home_of_their_own() {
    let home = test_home();
    assert!(home.starts_with(std::env::temp_dir()), "{home:?}");
    assert_eq!(std::env::var_os("HOME").unwrap(), home.as_os_str());
    for variable in [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
        "XDG_CACHE_HOME",
    ] {
        let folder = PathBuf::from(std::env::var_os(variable).unwrap());
        assert!(folder.starts_with(home), "{variable}={folder:?}");
    }
    assert!(std::env::var_os("XDG_RUNTIME_DIR").is_none());
    // git, started as the application starts it, sees the test home's configuration only.
    let out = Command::new("git")
        .args(["config", "--global", "--list", "--show-origin"])
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    let own = format!("file:{}", home.join(".gitconfig").display());
    assert!(!listed.is_empty());
    assert!(listed.lines().all(|l| l.starts_with(&own)), "{listed}");
}

/// The folder a path field proposes is none, or one of the tests'.
fn proposes(h: &App<'_>, label: &str) -> String {
    let value = value_of(h, label);
    assert!(
        value.is_empty() || Path::new(&value).starts_with(std::env::temp_dir()),
        "{label} proposes {value}"
    );
    value
}

/// Open the folder list of the `at`th button named `button`; `marker` is only in the test home.
fn lists_the_test_home(h: &mut App<'_>, button: &str, at: usize, marker: &str) {
    h.query_all_by_role_and_label(Role::Button, button)
        .nth(at)
        .unwrap()
        .click();
    h.run();
    assert!(has(h, Role::Button, marker), "{button} {at}");
}

fn leave(h: &mut App<'_>, field: &str) {
    for _ in 0..3 {
        if has(h, Role::TextInput, field) {
            escape(h);
            h.run();
        }
    }
    assert!(!has(h, Role::TextInput, field), "{field} is still open");
}

/// Fails if a dialog proposes a folder, or lists one, that is not one of the tests'.
#[test]
fn every_dialog_starts_in_a_folder_of_the_tests() {
    std::fs::create_dir_all(test_home().join("start-folder-marker")).unwrap();
    let marker = "folder start-folder-marker";

    // Without a repository.
    let conf = temp_dir("start-folders-conf");
    let mut h = harness(GitExtApp::with_options(options(Some(&conf), None)));
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    assert_eq!(Path::new(&proposes(&h, "Directory:")), test_home());
    leave(&mut h, "Directory:");

    click(&mut h, Role::Link, "Create new repository...");
    h.run();
    if proposes(&h, "Directory:").is_empty() {
        lists_the_test_home(&mut h, "Browse", 0, marker);
    }
    leave(&mut h, "Directory:");

    click(&mut h, Role::Button, "Start");
    click(&mut h, Role::MenuItem, "Clone repository...");
    h.run();
    if proposes(&h, "Repository to clone:").is_empty() {
        lists_the_test_home(&mut h, "Browse", 0, marker);
    }
    if proposes(&h, "Destination:").is_empty() {
        lists_the_test_home(&mut h, "Browse", 1, marker);
    }
    leave(&mut h, "Destination:");

    // The settings' default clone destination.
    h.key_press_modifiers(Modifiers::COMMAND, Key::Comma);
    h.run();
    if proposes(&h, "Default clone destination").is_empty() {
        lists_the_test_home(&mut h, "Browse...", 0, marker);
    }
    drop(h);

    // With a repository: its parent, and the dialogs about it.
    let dir = make_commit_repo("start-folders");
    let mut h = open_app(&dir);
    h.key_press_modifiers(Modifiers::COMMAND, Key::O);
    h.run();
    proposes(&h, "Directory:");
    leave(&mut h, "Directory:");
    open_remotes_dialog(&mut h);
    if proposes(&h, "Url").is_empty() {
        lists_the_test_home(&mut h, "Browse", 0, marker);
    }
    drop(h);

    let mut h = open_app(&dir);
    repository(&mut h, "Manage worktrees...");
    click(&mut h, Role::Button, "Create...");
    wait_for_label(&mut h, Role::TextInput, "New worktree directory:");
    assert!(!proposes(&h, "New worktree directory:").is_empty());
    drop(h);

    // "Save as..." of a lost blob proposes a file of the work tree.
    std::fs::write(dir.join("lost.txt"), "lost\n").unwrap();
    run(&dir, &["hash-object", "-w", "lost.txt"]);
    let mut h = open_closing("start-folders-lost", &dir);
    maintenance(&mut h, "Recover lost objects...");
    click(&mut h, Role::CheckBox, "Show blobs and trees");
    let row = lost_row(&mut h, "dangling blob");
    pick_from_menu(&mut h, Role::ListItem, &row, "Save as...");
    wait_for_label(&mut h, Role::TextInput, "Save the file as:");
    let proposed = proposes(&h, "Save the file as:");
    assert!(proposed.starts_with(dir.to_str().unwrap()), "{proposed}");
}

// -------------------------------------------------------------------------------------------------
// The editors
// -------------------------------------------------------------------------------------------------

#[test]
fn gitignore_is_edited_saved_and_asks_before_losing_changes() {
    let (mut h, dir) = open("edit-ignore");
    let file = dir.join(".gitignore");

    // Not there yet: nothing is made by looking.
    repository(&mut h, "Edit .gitignore");
    says(&mut h, "Specify filepatterns you want git to ignore.");
    assert_eq!(content(&h, IGNORE), "");
    answer(&mut h, "Save");
    closed(&mut h, IGNORE);
    assert!(!file.exists());

    repository(&mut h, "Edit .gitignore");
    click(&mut h, Role::Button, "Add default ignores");
    assert!(content(&h, IGNORE).contains("Thumbs.db\n"));
    answer(&mut h, "Save");
    closed(&mut h, IGNORE);
    let defaults = read(file.clone());
    assert!(defaults.contains("*.exe\n"), "{defaults}");

    // Cancel with a change: Cancel stays, No drops it, Yes saves it.
    repository(&mut h, "Edit .gitignore");
    set_content(&mut h, IGNORE, "*.log\n");
    answer(&mut h, "Cancel");
    says(&mut h, "Save changes to .gitignore?");
    answer(&mut h, "Cancel");
    assert_eq!(content(&h, IGNORE), "*.log\n");
    answer(&mut h, "Cancel");
    answer(&mut h, "No");
    closed(&mut h, IGNORE);
    assert_eq!(read(file.clone()), defaults);

    repository(&mut h, "Edit .gitignore");
    set_content(&mut h, IGNORE, "*.log\n");
    escape(&mut h);
    says(&mut h, "Save changes to .gitignore?");
    answer(&mut h, "Yes");
    closed(&mut h, IGNORE);
    assert_eq!(read(file), "*.log\n");
}

#[test]
fn a_file_changed_on_disk_is_not_written_over_unasked() {
    let (mut h, dir) = open("edit-changed");
    let file = dir.join(".gitignore");
    std::fs::write(&file, "one\n").unwrap();

    repository(&mut h, "Edit .gitignore");
    set_content(&mut h, IGNORE, "mine\n");
    std::fs::write(&file, "theirs\n").unwrap();
    answer(&mut h, "Save");
    says(&mut h, "changed on disk since it was opened");
    assert_eq!(read(file.clone()), "theirs\n");
    answer(&mut h, "Cancel");
    assert_eq!(content(&h, IGNORE), "mine\n");

    // Reload takes theirs.
    answer(&mut h, "Save");
    answer(&mut h, "Reload");
    assert_eq!(content(&h, IGNORE), "theirs\n");

    set_content(&mut h, IGNORE, "mine again\n");
    std::fs::write(&file, "theirs again\n").unwrap();
    answer(&mut h, "Save");
    answer(&mut h, "Overwrite");
    closed(&mut h, IGNORE);
    assert_eq!(read(file), "mine again\n");
}

#[test]
fn a_link_out_of_the_repository_is_shown_and_followed_only_when_said() {
    let (mut h, dir) = open("edit-link");
    let outside = temp_dir("edit-link-outside").join("victim");
    std::fs::write(&outside, "precious\n").unwrap();
    std::os::unix::fs::symlink(&outside, dir.join(".gitignore")).unwrap();

    repository(&mut h, "Edit .gitignore");
    says(&mut h, ".gitignore is a link to");
    assert_eq!(content(&h, IGNORE), "precious\n");
    set_content(&mut h, IGNORE, "changed\n");
    answer(&mut h, "Save");
    says(&mut h, "leads out of the repository");
    answer(&mut h, "No");
    assert_eq!(read(outside.clone()), "precious\n");
    answer(&mut h, "Save");
    answer(&mut h, "Yes");
    closed(&mut h, IGNORE);
    assert_eq!(read(outside.clone()), "changed\n");

    // Into the git directory: asked about too.
    std::fs::remove_file(dir.join(".gitignore")).unwrap();
    std::fs::create_dir_all(dir.join(".git/hooks")).unwrap();
    std::fs::write(dir.join(".git/hooks/pre-commit"), "hook\n").unwrap();
    std::os::unix::fs::symlink(".git/hooks/pre-commit", dir.join(".gitignore")).unwrap();
    repository(&mut h, "Edit .gitignore");
    set_content(&mut h, IGNORE, "evil\n");
    answer(&mut h, "Save");
    says(&mut h, "leads out of the repository");
    answer(&mut h, "No");
    answer(&mut h, "Cancel");
    answer(&mut h, "No");
    closed(&mut h, IGNORE);
    assert_eq!(read(dir.join(".git/hooks/pre-commit")), "hook\n");

    // Within the repository: shown, not asked about.
    std::fs::remove_file(dir.join(".gitignore")).unwrap();
    std::fs::write(dir.join("ignores"), "a\n").unwrap();
    std::os::unix::fs::symlink("ignores", dir.join(".gitignore")).unwrap();
    repository(&mut h, "Edit .gitignore");
    says(&mut h, ".gitignore is a link to");
    set_content(&mut h, IGNORE, "b\n");
    answer(&mut h, "Save");
    closed(&mut h, IGNORE);
    assert_eq!(read(dir.join("ignores")), "b\n");
}

#[test]
fn a_link_to_no_regular_file_is_not_read() {
    let (mut h, dir) = open("edit-zero");
    std::os::unix::fs::symlink("/dev/zero", dir.join(".gitattributes")).unwrap();
    repository_menu_pick(&mut h, "Edit .gitattributes");
    assert!(close_message(&mut h).contains("not a regular file"));
}

#[test]
fn attributes_mailmap_and_exclude_have_their_own_editor() {
    let (mut h, dir) = open("edit-others");
    for (item, file, help) in [
        (
            "Edit .gitattributes",
            ".gitattributes",
            "Define attributes per path",
        ),
        ("Edit .mailmap", ".mailmap", "Edit the mailmap."),
        (
            "Edit .git/info/exclude",
            ".git/info/exclude",
            "Specify filepatterns",
        ),
    ] {
        repository(&mut h, item);
        says(&mut h, help);
        assert!(has(&h, Role::Label, &format!("Edit {file}")), "{item}");
        let label = format!("Content of {file}");
        set_content(&mut h, &label, "x y\n");
        h.key_press_modifiers(Modifiers::COMMAND, Key::S);
        h.run();
        closed(&mut h, &label);
        assert_eq!(read(dir.join(file)), "x y\n", "{file}");
    }
}

#[derive(Clone, Default)]
struct Browser(Arc<Mutex<Vec<OsString>>>);

impl Host for Browser {
    fn find(&self, program: &str) -> Option<PathBuf> {
        (program == "xdg-open").then(|| PathBuf::from("/fake/xdg-open"))
    }

    fn var(&self, _: &str) -> Option<OsString> {
        None
    }

    fn start(&self, launch: &Launch, _: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
        self.0.lock().unwrap().extend(launch.args.clone());
        Ok(())
    }
}

#[test]
fn the_links_of_the_ignore_editor_open_in_the_browser() {
    let dir = make_commit_repo("edit-links");
    let browser = Browser::default();
    let mut h = open_with(AppOptions {
        desktop: Desktop::of(browser.clone()),
        ..options(None, Some(&dir))
    });
    repository(&mut h, "Edit .gitignore");
    click(&mut h, Role::Link, "Generate a custom ignore file for git");
    click(&mut h, Role::Link, "Example ignore patterns");
    assert_eq!(
        *browser.0.lock().unwrap(),
        [
            "https://www.gitignore.io/",
            "https://github.com/github/gitignore"
        ]
    );
}

#[test]
fn add_pattern_saves_the_draft_and_reloads_what_was_added() {
    let (mut h, dir) = open("edit-add-pattern");
    std::fs::write(dir.join("lib.dll"), "x").unwrap();
    repository(&mut h, "Edit .gitignore");
    set_content(&mut h, IGNORE, "*.log\n");
    click(&mut h, Role::Button, "Add pattern");
    says(&mut h, "Add file(s) to .gitignore");
    assert_eq!(read(dir.join(".gitignore")), "*.log\n");
    assert_eq!(content(&h, "File pattern"), "*.dll");
    says(&mut h, "1 file(s) matched");
    answer(&mut h, "Ignore");
    wait_for(&mut h, "the editor to reload", |h| {
        content(h, IGNORE) == "*.log\n*.dll\n"
    });
    assert_eq!(read(dir.join(".gitignore")), "*.log\n*.dll\n");
    answer(&mut h, "Cancel");
    closed(&mut h, IGNORE);
}

#[test]
fn git_config_is_warned_about_and_checked_before_it_is_saved() {
    let (mut h, dir) = open("edit-config");
    let file = dir.join(".git/config");
    let before = read(file.clone());
    let label = "Content of .git/config";

    maintenance(&mut h, "Edit .git/config");
    says(&mut h, "Here be dragons!");
    assert_eq!(content(&h, label), before);
    set_content(&mut h, label, "[core\nbroken\n");
    answer(&mut h, "Save");
    says(&mut h, "git cannot read this configuration");
    assert_eq!(read(file.clone()), before);
    answer(&mut h, "OK");
    assert_eq!(content(&h, label), "[core\nbroken\n");

    let changed = format!("{before}[test]\n\tvalue = 1\n");
    set_content(&mut h, label, &changed);
    answer(&mut h, "Save");
    closed(&mut h, label);
    assert_eq!(read(file), changed);
}

// -------------------------------------------------------------------------------------------------
// Add to .gitignore
// -------------------------------------------------------------------------------------------------

#[test]
fn the_commit_window_adds_a_file_to_gitignore() {
    let dir = make_commit_repo("ignore-commit");
    std::fs::write(dir.join("my file[1].log"), "x").unwrap();
    std::fs::write(dir.join("other.txt"), "x").unwrap();
    let mut h = open_app(&dir);
    open_commit_dialog(&mut h);

    right_click_file(&mut h, "my file[1].log");
    click(&mut h, Role::MenuItem, "Add file to .gitignore");
    wait_for_label(&mut h, Role::MultilineTextInput, "File pattern");
    assert_eq!(content(&h, "File pattern"), r"/my\ file\[1\].log");
    says(&mut h, "1 file(s) matched");
    click(&mut h, Role::Button, "Ignore");
    wait_files(&mut h, &[".gitignore", "other.txt"], &[]);
    assert_eq!(read(dir.join(".gitignore")), "/my\\ file\\[1\\].log\n");

    // Cancel writes nothing.
    right_click_file(&mut h, "other.txt");
    click(&mut h, Role::MenuItem, "Add file to .git/info/exclude");
    says(&mut h, "Add file(s) to .git/info/exclude");
    click(&mut h, Role::Button, "Cancel");
    wait_for(&mut h, "the dialog to close", |h| {
        !has(h, Role::MultilineTextInput, "File pattern")
    });
    assert!(!read(dir.join(".git/info/exclude")).contains("other.txt"));
    wait_files(&mut h, &[".gitignore", "other.txt"], &[]);
}

#[test]
fn the_diff_of_the_working_directory_adds_a_file_to_the_exclude_file() {
    let dir = make_commit_repo("ignore-diff");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    let mut h = open_app(&dir);
    wait_for_label(&mut h, Role::ListItem, WORK_TREE_ROW);
    row(&h, WORK_TREE_ROW).click();
    h.run();
    click(&mut h, Role::Tab, "Diff");
    pick_from_menu(
        &mut h,
        Role::ListItem,
        "a.txt",
        "Add file to .git/info/exclude",
    );
    wait_for_label(&mut h, Role::MultilineTextInput, "File pattern");
    assert_eq!(content(&h, "File pattern"), "/a.txt");
    answer(&mut h, "Ignore");
    assert!(read(dir.join(".git/info/exclude")).ends_with("/a.txt\n"));
}

// -------------------------------------------------------------------------------------------------
// Sparse working copy
// -------------------------------------------------------------------------------------------------

/// Close the process windows that stayed open: one command, and the listing that follows it.
fn close_process(h: &mut App<'_>) {
    for _ in 0..4 {
        manage_settle(h);
        h.run();
        if !has(h, Role::Button, "Abort") {
            return;
        }
        answer(h, "OK");
    }
    panic!("process windows keep coming");
}

#[test]
fn sparse_checkout_is_turned_on_and_off_and_keeps_changed_files() {
    let dir = make_commit_repo("sparse");
    for folder in ["keep", "drop"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("f.txt"), "1\n").unwrap();
    }
    std::fs::write(dir.join("drop/edited.txt"), "1\n").unwrap();
    run(&dir, &["add", "-A"]);
    run(&dir, &["commit", "-q", "-m", "Folders"]);
    std::fs::write(dir.join("drop/edited.txt"), "mine\n").unwrap();
    let mut h = open_app(&dir);

    repository(&mut h, "Sparse Working Copy");
    says(&mut h, "has not been enabled");
    click(&mut h, Role::Button, "Enable");
    set_content(&mut h, "Sparse rules", "/keep/\n");
    // Unsaved: closing asks.
    answer(&mut h, "Cancel");
    says(&mut h, "Would you like to save them?");
    answer(&mut h, "Cancel");
    answer(&mut h, "Save");
    wait_until(&mut h, "the checkout", |_| !dir.join("drop/f.txt").exists());
    manage_settle(&mut h);
    assert!(dir.join("keep/f.txt").is_file());
    assert_eq!(read(dir.join("drop/edited.txt")), "mine\n");
    assert_eq!(run(&dir, &["config", "core.sparsecheckout"]), "true");
    close_process(&mut h);

    // Off, with rules that leave files out: the full working copy is offered.
    repository(&mut h, "Sparse Working Copy");
    says(&mut h, "currently enabled");
    click(&mut h, Role::Link, "Disable for this repository");
    answer(&mut h, "Save");
    says(&mut h, "Would you like to have the filter modified");
    answer(&mut h, "Yes");
    wait_until(&mut h, "the checkout", |_| dir.join("drop/f.txt").exists());
    manage_settle(&mut h);
    assert_eq!(read(dir.join("drop/edited.txt")), "mine\n");
    assert_eq!(run(&dir, &["config", "core.sparsecheckout"]), "false");
    close_process(&mut h);
    assert!(!has(&h, Role::Link, "Disable for this repository"));
}

#[test]
fn turning_sparse_checkout_on_asks_before_skip_worktree_marks_are_lost() {
    let dir = make_commit_repo("sparse-marks");
    std::fs::write(dir.join("local.cfg"), "shared\n").unwrap();
    std::fs::write(dir.join("absent.cfg"), "shared\n").unwrap();
    run(&dir, &["add", "-A"]);
    run(&dir, &["commit", "-q", "-m", "Settings"]);
    run(
        &dir,
        &["update-index", "--skip-worktree", "local.cfg", "absent.cfg"],
    );
    std::fs::write(dir.join("local.cfg"), "mine\n").unwrap();
    std::fs::remove_file(dir.join("absent.cfg")).unwrap();
    let marked = || run(&dir, &["ls-files", "-v", "local.cfg"]) == "S local.cfg";
    let mut h = open_app(&dir);

    repository(&mut h, "Sparse Working Copy");
    click(&mut h, Role::Button, "Enable");
    set_content(&mut h, "Sparse rules", "/*\n");
    answer(&mut h, "Save");
    // Only the files that are there lose their mark.
    says(&mut h, "these files");
    says(&mut h, "local.cfg");
    assert!(!said(&h, "absent.cfg"));
    answer(&mut h, "Cancel");
    manage_settle(&mut h);
    assert!(marked());
    let setting = Command::new("git")
        .args(["config", "core.sparsecheckout"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(setting.stdout.is_empty(), "nothing was written");

    answer(&mut h, "Save");
    says(&mut h, "these files");
    answer(&mut h, "Yes");
    wait_until(&mut h, "the setting", |_| {
        std::fs::read_to_string(dir.join(".git/config")).is_ok_and(|c| c.contains("sparsecheckout"))
    });
    manage_settle(&mut h);
    assert_eq!(read(dir.join("local.cfg")), "mine\n");
    close_process(&mut h);
}

// -------------------------------------------------------------------------------------------------
// Maintenance
// -------------------------------------------------------------------------------------------------

#[test]
fn compress_git_database_runs_gc() {
    let (mut h, dir) = open("gc");
    let loose = || run(&dir, &["count-objects"]);
    assert!(!loose().starts_with("0 objects"));
    maintenance(&mut h, "Compress git database");
    close_process(&mut h);
    assert!(loose().starts_with("0 objects"), "{}", loose());
}

/// The label of the row of the lost objects that starts with `start`.
fn lost_row(h: &mut App<'_>, start: &str) -> String {
    let find = |h: &App<'_>| {
        h.query_all_by_role(Role::ListItem)
            .filter_map(|n| n.accesskit_node().label())
            .find(|l| l.starts_with(start))
    };
    wait_for(h, start, |h| find(h).is_some());
    find(h).unwrap()
}

/// The app with process windows that close when their command succeeded, so that the lost
/// objects show at once.
fn open_closing(name: &str, dir: &Path) -> App<'static> {
    let conf = temp_dir(&format!("{name}-conf"));
    std::fs::write(conf.join("remote.txt"), CLOSE_ON_SUCCESS).unwrap();
    open_configured(&conf, dir)
}

/// The commit `name` stands for.
fn id_of(dir: &Path, name: &str) -> String {
    run(dir, &["rev-parse", name])
}

/// A repository with a lost commit and a lost blob.
fn lost_repo(name: &str) -> (PathBuf, String, String) {
    let dir = make_commit_repo(name);
    commit_file(&dir, "work.txt", "work\n", "Lost work");
    let commit = id_of(&dir, "HEAD");
    run(&dir, &["reset", "-q", "--hard", "HEAD~1"]);
    std::fs::write(dir.join("draft.txt"), "a lost draft\n").unwrap();
    let blob = run(&dir, &["hash-object", "-w", "draft.txt"]);
    std::fs::remove_file(dir.join("draft.txt")).unwrap();
    (dir, commit, blob)
}

fn exists(dir: &Path, object: &str) -> bool {
    Command::new("git")
        .args(["cat-file", "-e", object])
        .current_dir(dir)
        .status()
        .unwrap()
        .success()
}

#[test]
fn lost_objects_are_listed_viewed_saved_tagged_and_branched() {
    let (dir, commit, blob) = lost_repo("lost-list");
    let mut h = open_closing("lost-list", &dir);
    maintenance(&mut h, "Recover lost objects...");
    let row = lost_row(&mut h, "dangling commit");
    assert!(row.contains(&commit[..8]), "{row}");
    assert!(row.ends_with("Lost work"), "{row}");
    assert!(!said(&h, "dangling blob"), "blobs are off at first");

    // The content of the chosen one.
    click(&mut h, Role::ListItem, &row);
    wait_for(&mut h, "the content", |h| {
        content(h, "Object content").contains("+work")
    });

    click(&mut h, Role::CheckBox, "Show blobs and trees");
    let blob_row = lost_row(&mut h, "dangling blob");
    assert!(blob_row.contains(&blob[..8]), "{blob_row}");
    click(&mut h, Role::ListItem, &blob_row);
    wait_for(&mut h, "the blob", |h| {
        content(h, "Object content") == "a lost draft\n"
    });

    // Save the blob; its kind has been guessed by now or not.
    let blob_row = h
        .query_all_by_role(Role::ListItem)
        .filter_map(|n| n.accesskit_node().label())
        .find(|l| l.contains(&blob[..8]))
        .unwrap();
    pick_from_menu(&mut h, Role::ListItem, &blob_row, "Save as...");
    let saved = dir.join("saved.txt");
    replace_text(&mut h, "Save the file as:", saved.to_str().unwrap());
    answer(&mut h, "Save");
    wait_until(&mut h, "the file", |_| saved.is_file());
    assert_eq!(read(saved.clone()), "a lost draft\n");

    // A tag, with the dialog of the rest of the program.
    pick_from_menu(&mut h, Role::ListItem, &row, "Create tag");
    replace_text(&mut h, "Tag name", "rescued");
    wait_for(&mut h, "the button", |h| !button_disabled(h, "Create tag"));
    click(&mut h, Role::Button, "Create tag");
    wait_until(&mut h, "the tag", |_| {
        run(&dir, &["tag", "-l"]) == "rescued"
    });
    assert_eq!(id_of(&dir, "rescued^{commit}"), commit);
    // Back to the list, which is read again: the commit is not lost any more.
    wait_for(&mut h, "the list again", |h| {
        has(h, Role::Button, PRUNE) && !said(h, "dangling commit")
    });

    run(&dir, &["tag", "-d", "rescued"]);
    // Two changes of an option: fsck runs again.
    for _ in 0..2 {
        click(&mut h, Role::CheckBox, NO_REFLOGS);
        manage_settle(&mut h);
    }
    let row = lost_row(&mut h, "dangling commit");
    pick_from_menu(&mut h, Role::ListItem, &row, "Create branch");
    replace_text(&mut h, "Branch name", "from-lost");
    click(&mut h, Role::CheckBox, "Checkout after create");
    click(&mut h, Role::Button, "Create branch");
    wait_until(&mut h, "the branch", |_| {
        branches(&dir).contains(&"from-lost".to_owned())
    });
    assert_eq!(id_of(&dir, "from-lost"), commit);
}

#[test]
fn lost_objects_are_recovered_and_pruned_only_when_confirmed() {
    let (dir, commit, blob) = lost_repo("lost-prune");
    let mut h = open_app(&dir);
    maintenance(&mut h, "Recover lost objects...");
    // As GE, the output stays until it is closed, unless "Keep dialog open" is off.
    close_process(&mut h);
    let row = lost_row(&mut h, "dangling commit");

    // Cancelled: everything is still there.
    let question = "Are you sure you want to delete all dangling objects?";
    click(&mut h, Role::Button, PRUNE);
    says(&mut h, question);
    answer(&mut h, "No");
    click(&mut h, Role::Button, PRUNE);
    escape(&mut h);
    wait_for(&mut h, "no question", |h| !said(h, question));
    assert!(has(&h, Role::ListItem, &row));
    assert!(exists(&dir, &commit) && exists(&dir, &blob));

    // Recover what is checked.
    click(&mut h, Role::Button, "Recover selected objects");
    says(&mut h, "Select objects to restore.");
    answer(&mut h, "OK");
    click(&mut h, Role::CheckBox, &format!("Select {}", &commit[..8]));
    click(&mut h, Role::Button, "Recover selected objects");
    says(&mut h, "1 Tags created.");
    assert!(run(&dir, &["tag", "-l"]).starts_with("LOST_FOUND_"));
    answer(&mut h, "OK");
    // It was the only one shown: the window closes.
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::Button, PRUNE)
    });

    maintenance(&mut h, "Recover lost objects...");
    close_process(&mut h);
    wait_for_label(&mut h, Role::Button, PRUNE);
    click(&mut h, Role::Button, "Delete all LOST_FOUND tags");
    answer(&mut h, "Yes");
    wait_until(&mut h, "no tag", |_| run(&dir, &["tag", "-l"]).is_empty());
    manage_settle(&mut h);
    close_process(&mut h);

    click(&mut h, Role::Button, "Save objects to .git/lost-found");
    wait_until(&mut h, "the objects", |_| {
        dir.join(".git/lost-found/other").join(&blob).is_file()
    });
    manage_settle(&mut h);
    close_process(&mut h);

    // The commit is still in the reflog, which prune keeps; the blob goes.
    click(&mut h, Role::Button, PRUNE);
    answer(&mut h, "Yes");
    wait_until(&mut h, "the prune", |_| !exists(&dir, &blob));
    manage_settle(&mut h);
    close_process(&mut h);
    assert!(exists(&dir, &commit));
    answer(&mut h, "Cancel");
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::Button, PRUNE)
    });
}

/// A program named `git` that only waits, run in `dir`.
struct FakeGit(std::process::Child);

impl FakeGit {
    fn in_dir(dir: &Path) -> Self {
        let bin = temp_dir("fake-git-bin").join("git");
        std::fs::copy("/bin/sleep", &bin).unwrap();
        // A parallel test's fork may still hold the copy open for writing: try again.
        for _ in 0..100 {
            match Command::new(&bin).arg("120").current_dir(dir).spawn() {
                Ok(child) => return Self(child),
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        panic!("cannot start the fake git");
    }
}

impl Drop for FakeGit {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn an_index_lock_is_deleted_only_when_confirmed() {
    let (mut h, dir) = open("index-lock");
    let lock = dir.join(".git/index.lock");

    maintenance(&mut h, "Delete index.lock");
    assert!(close_message(&mut h).contains("no index.lock"));

    std::fs::write(&lock, "").unwrap();
    maintenance(&mut h, "Delete index.lock");
    says(&mut h, "No running git process seems to use it");
    assert!(said(&h, "ago."));
    answer(&mut h, "Cancel");
    assert!(lock.is_file());

    maintenance(&mut h, "Delete index.lock");
    answer(&mut h, "Delete");
    wait_until(&mut h, "the lock to go", |_| !lock.exists());
}

#[test]
fn a_lock_of_a_running_git_says_who_and_asks_again() {
    let (mut h, dir) = open("index-lock-held");
    let lock = dir.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let git = FakeGit::in_dir(&dir);

    maintenance(&mut h, "Delete index.lock");
    says(&mut h, "git is running in this repository");
    assert!(said(&h, &format!("process {}", git.0.id())));
    assert!(!has(&h, Role::Button, "Delete"));
    escape(&mut h);
    wait_for(&mut h, "no question", |h| !said(h, "git is running"));
    assert!(lock.is_file());

    maintenance(&mut h, "Delete index.lock");
    answer(&mut h, "Delete anyway");
    wait_until(&mut h, "the lock to go", |_| !lock.exists());
}

#[test]
fn repository_settings_open_on_the_repositorys_own_configuration() {
    let (mut h, _dir) = open("repo-settings");
    repository(&mut h, "Repository settings...");
    assert!(has(&h, Role::Label, "Settings - Config"));
    let local = h.get_by_role_and_label(Role::RadioButton, "Local for current repository");
    assert_eq!(
        local.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
}

// -------------------------------------------------------------------------------------------------
// Bare repository
// -------------------------------------------------------------------------------------------------

#[test]
fn a_bare_repository_offers_what_needs_no_work_tree() {
    let source = make_commit_repo("upkeep-bare");
    let bare = temp_path("upkeep-bare-git");
    let _ = std::fs::remove_dir_all(&bare);
    run(
        &source,
        &["clone", "-q", "--bare", ".", bare.to_str().unwrap()],
    );
    let mut h = open_app(&bare);

    click(&mut h, Role::Button, "Repository");
    for off in [
        "Edit .gitignore",
        "Edit .gitattributes",
        "Edit .mailmap",
        "Sparse Working Copy",
    ] {
        assert!(menu_disabled(&h, off), "{off}");
    }
    for on in ["Edit .git/info/exclude", "Repository settings..."] {
        assert!(!menu_disabled(&h, on), "{on}");
    }
    h.get_by_role_and_label(Role::MenuItem, "Git maintenance")
        .hover();
    h.step();
    h.step();
    wait_for_label(&mut h, Role::MenuItem, "Compress git database");
    assert!(menu_disabled(&h, "Delete index.lock"));
    for on in [
        "Compress git database",
        "Recover lost objects...",
        "Edit .git/config",
    ] {
        assert!(!menu_disabled(&h, on), "{on}");
    }
    escape(&mut h);
    escape(&mut h);

    repository(&mut h, "Edit .git/info/exclude");
    assert!(button_disabled(&h, "Add pattern"));
    set_content(&mut h, EXCLUDE, "x\n");
    answer(&mut h, "Save");
    closed(&mut h, EXCLUDE);
    assert_eq!(read(bare.join("info/exclude")), "x\n");
}
