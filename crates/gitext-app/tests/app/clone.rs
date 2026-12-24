//! The Clone dialog and cloning.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::GitExtApp;

use crate::support::*;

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

    let work_tree = h.state().repo().unwrap().root();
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
    let before = h.state().repo().unwrap().root();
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
    assert_eq!(h.state().repo().unwrap().root(), before);
    let cloned = std::fs::canonicalize(fx.work.join("mine")).unwrap();
    assert_eq!(h.state().recent().paths(), [cloned, before.clone()]);

    // The last destination comes back; a bare clone is offered like any other.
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
    wait_for_label(&mut h, Role::Label, "Open");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the bare repository", |app| {
        app.repo().is_some_and(|r| r.is_bare()) && loaded(app)
    });
    let central = fx.work.join("central.git");
    assert_eq!(
        run(&central, &["rev-parse", "--is-bare-repository"]),
        "true"
    );
    assert_eq!(h.state().recent().paths()[0], central);
    assert!(!has(&h, Role::TextInput, "Repository to clone:"));
    assert_eq!(h.state().repo().unwrap().root(), central);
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
