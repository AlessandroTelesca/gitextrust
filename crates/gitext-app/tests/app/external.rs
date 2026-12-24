//! The file explorer, the terminal, Git GUI, GitK and the Git command log. No program is
//! started: the desktop here only writes down what it was asked to start.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::{Desktop, Host, Launch};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

#[derive(Clone, Default)]
pub(crate) struct Fake {
    programs: Vec<&'static str>,
    started: Arc<Mutex<Vec<Launch>>>,
    /// Every program ends with an error at once.
    fails: bool,
}

impl Fake {
    pub(crate) fn with(programs: &[&'static str]) -> Self {
        Self {
            programs: programs.to_vec(),
            ..Self::default()
        }
    }

    /// The launches since the last call: program name, arguments, folder.
    pub(crate) fn take(&self) -> Vec<(String, Vec<String>, PathBuf)> {
        let launches = std::mem::take(&mut *self.started.lock().unwrap());
        launches
            .into_iter()
            .map(|l| {
                let name = l.program.file_name().unwrap().to_string_lossy();
                let args = l.args.iter().map(|a| a.to_string_lossy().into_owned());
                (name.into_owned(), args.collect(), l.dir)
            })
            .collect()
    }
}

impl Host for Fake {
    fn find(&self, program: &str) -> Option<PathBuf> {
        let name = program.rsplit('/').next().unwrap_or(program);
        self.programs
            .contains(&name)
            .then(|| PathBuf::from(format!("/fake/{name}")))
    }

    fn var(&self, _: &str) -> Option<OsString> {
        None
    }

    fn start(&self, launch: &Launch, failed: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
        self.started.lock().unwrap().push(launch.clone());
        if self.fails {
            failed("it broke".to_owned());
        }
        Ok(())
    }
}

fn with_desktop(fake: &Fake, conf: Option<&Path>, dir: &Path) -> AppOptions {
    AppOptions {
        desktop: Desktop::of(fake.clone()),
        ..options(conf, Some(dir))
    }
}

fn open(fake: &Fake, dir: &Path) -> Harness<'static, GitExtApp> {
    open_with(with_desktop(fake, None, dir))
}

fn menu(h: &mut Harness<'_, GitExtApp>, menu: &str, item: &str) {
    click(h, Role::Button, menu);
    click(h, Role::MenuItem, item);
    h.run();
}

fn hotkey(h: &mut Harness<'_, GitExtApp>, modifiers: Modifiers, key: Key) {
    h.run();
    h.key_press_modifiers(modifiers, key);
    h.run();
}

fn disabled(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
}

const EXPLORER: &str = "Browse in file explorer (Ctrl+Shift+O)";

#[test]
fn the_file_explorer_shows_the_repository_folder() {
    let dir = make_fixture("ext-explorer");
    let fake = Fake::with(&["xdg-open"]);
    let mut h = open(&fake, &dir);
    let expected = (
        "xdg-open".to_owned(),
        vec![dir.display().to_string()],
        dir.clone(),
    );
    menu(&mut h, "Repository", "File Explorer");
    assert_eq!(fake.take(), std::slice::from_ref(&expected));
    click(&mut h, Role::Button, EXPLORER);
    h.run();
    assert_eq!(fake.take(), std::slice::from_ref(&expected));
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    hotkey(&mut h, shift, Key::O);
    assert_eq!(fake.take(), [expected]);
    // Not the Open dialog, which is Ctrl+O.
    assert!(!has(&h, Role::Button, "Cancel"));
}

#[test]
fn without_xdg_open_that_is_said() {
    let dir = make_fixture("ext-no-explorer");
    let fake = Fake::with(&[]);
    let mut h = open(&fake, &dir);
    menu(&mut h, "Repository", "File Explorer");
    let text = close_message(&mut h);
    assert!(text.contains("xdg-open"), "{text}");
    assert!(fake.take().is_empty());
}

#[test]
fn git_bash_opens_a_terminal_that_is_found() {
    let dir = make_fixture("ext-terminal");
    let fake = Fake::with(&["ptyxis", "konsole"]);
    let mut h = open(&fake, &dir);
    let folder = format!("--working-directory={}", dir.display());
    let ptyxis = (
        "ptyxis".to_owned(),
        vec!["--new-window".to_owned(), folder],
        dir.clone(),
    );
    hotkey(&mut h, Modifiers::COMMAND, Key::G);
    assert_eq!(fake.take(), std::slice::from_ref(&ptyxis));
    let button = "Git bash: open Ptyxis in the repository folder (Ctrl+G)";
    click(&mut h, Role::Button, button);
    h.run();
    assert_eq!(fake.take(), std::slice::from_ref(&ptyxis));
    menu(&mut h, "Tools", "Git bash");
    assert_eq!(fake.take(), [ptyxis]);
    // The drop-down has the others too.
    click(&mut h, Role::Button, "Terminals");
    assert!(has(&h, Role::MenuItem, "Ptyxis"));
    click(&mut h, Role::MenuItem, "Konsole");
    h.run();
    let folder = vec!["--workdir".to_owned(), dir.display().to_string()];
    assert_eq!(fake.take(), [("konsole".to_owned(), folder, dir)]);
}

#[test]
fn the_terminal_of_the_settings_comes_first() {
    let dir = make_fixture("ext-terminal-set");
    let conf = temp_dir("ext-terminal-set-conf");
    std::fs::write(conf.join("shell.txt"), "terminal=myterm -d {dir}\n").unwrap();
    let fake = Fake::with(&["ptyxis", "myterm", "foot"]);
    let mut h = open_with(with_desktop(&fake, Some(&conf), &dir));
    hotkey(&mut h, Modifiers::COMMAND, Key::G);
    let args = vec!["-d".to_owned(), dir.display().to_string()];
    assert_eq!(fake.take(), [("myterm".to_owned(), args, dir.clone())]);

    // Changed in the settings, it counts at once.
    menu(&mut h, "Tools", "Settings...");
    replace_text(&mut h, "Terminal command", "foot");
    click(&mut h, Role::Button, "OK");
    h.run();
    assert_eq!(
        std::fs::read_to_string(conf.join("shell.txt")).unwrap(),
        "terminal=foot\n"
    );
    hotkey(&mut h, Modifiers::COMMAND, Key::G);
    let args = vec![format!("--working-directory={}", dir.display())];
    assert_eq!(fake.take(), [("foot".to_owned(), args, dir)]);
}

#[test]
fn no_terminal_is_said_and_the_setting_named() {
    let dir = make_fixture("ext-no-terminal");
    let fake = Fake::with(&[]);
    let mut h = open(&fake, &dir);
    menu(&mut h, "Tools", "Git bash");
    let text = close_message(&mut h);
    assert!(text.contains("No terminal was found"), "{text}");
    assert!(text.contains("Settings"), "{text}");
    assert!(fake.take().is_empty());
}

#[test]
fn a_program_that_fails_to_start_is_told() {
    let dir = make_fixture("ext-fails");
    let fake = Fake {
        fails: true,
        ..Fake::with(&["xterm"])
    };
    let mut h = open(&fake, &dir);
    hotkey(&mut h, Modifiers::COMMAND, Key::G);
    assert_eq!(close_message(&mut h), "it broke");
}

/// Hover the entry of the Tools menu once it is known whether it works.
fn tool(h: &mut Harness<'_, GitExtApp>, item: &str, enabled: bool) {
    click(h, Role::Button, "Tools");
    wait_for(h, item, |h| {
        has(h, Role::MenuItem, item) && disabled(h, Role::MenuItem, item) != enabled
    });
}

#[test]
fn git_gui_and_gitk_are_started_when_installed() {
    let dir = make_fixture("ext-gui");
    let fake = Fake::with(&["git", "git-gui", "gitk", "wish"]);
    let mut h = open(&fake, &dir);
    tool(&mut h, "Git GUI", true);
    click(&mut h, Role::MenuItem, "Git GUI");
    h.run();
    let gui = vec!["gui".to_owned()];
    assert_eq!(fake.take(), [("git".to_owned(), gui, dir.clone())]);
    tool(&mut h, "GitK", true);
    click(&mut h, Role::MenuItem, "GitK");
    h.run();
    assert_eq!(fake.take(), [("gitk".to_owned(), Vec::new(), dir)]);
}

#[test]
fn git_gui_and_gitk_are_greyed_with_the_reason_when_missing() {
    let dir = make_fixture("ext-no-gui");
    // Without Tcl/Tk neither runs.
    for programs in [&["git"][..], &["git", "git-gui", "gitk"]] {
        let fake = Fake::with(programs);
        let mut h = open(&fake, &dir);
        click(&mut h, Role::Button, "Tools");
        // Let the answer arrive.
        std::thread::sleep(std::time::Duration::from_millis(200));
        h.run();
        for item in ["Git GUI", "GitK"] {
            assert!(disabled(&h, Role::MenuItem, item), "{item} {programs:?}");
        }
        assert!(!disabled(&h, Role::MenuItem, "Git bash"));
        h.get_by_role_and_label(Role::MenuItem, "GitK").hover();
        let reason = if programs.len() > 1 {
            "wish"
        } else {
            "GitK is not installed"
        };
        wait_for(&mut h, reason, |h| {
            h.query_all_by_role(Role::Label).any(|n| {
                n.accesskit_node()
                    .value()
                    .is_some_and(|v| v.contains(reason))
            })
        });
    }
}

#[test]
fn a_bare_repository_has_gitk_and_the_others_but_no_git_gui() {
    let dir = make_fixture("ext-bare");
    let bare = temp_path("ext-bare.git");
    let to = bare.to_str().unwrap();
    git(&dir, NOTES_DATES[0].0, &["clone", "-q", "--bare", ".", to]);
    let fake = Fake::with(&["git", "git-gui", "gitk", "wish", "xterm", "xdg-open"]);
    let mut h = open(&fake, &bare);
    tool(&mut h, "GitK", true);
    assert!(disabled(&h, Role::MenuItem, "Git GUI"));
    click(&mut h, Role::MenuItem, "GitK");
    h.run();
    hotkey(&mut h, Modifiers::COMMAND, Key::G);
    menu(&mut h, "Repository", "File Explorer");
    let launched = fake.take();
    let names: Vec<_> = launched.iter().map(|l| l.0.as_str()).collect();
    assert_eq!(names, ["gitk", "xterm", "xdg-open"]);
    assert!(launched.iter().all(|l| l.2 == bare), "{launched:?}");
}

#[test]
fn the_command_log_lists_copies_and_clears_what_git_ran() {
    let dir = make_fixture("ext-log");
    let mut h = open(&Fake::default(), &dir);
    menu(&mut h, "Tools", "Git command log");
    assert_eq!(h.state().window_titles(), ["Git Command Log"]);
    // Opening it again keeps the one window. (Here the window is drawn into the main one and
    // lies by the menu bar, so the menu is opened without the pointer.)
    h.get_by_role_and_label(Role::Button, "Tools")
        .click_accesskit();
    h.run();
    h.get_by_role_and_label(Role::MenuItem, "Git command log")
        .click_accesskit();
    h.run();
    assert_eq!(h.state().window_titles().len(), 1);
    let ran_here = || {
        gitext_git::command_log()
            .iter()
            .any(|entry| entry.cwd == dir)
    };
    assert!(ran_here());
    // The rows in sight: the newest, of every git process of this test binary.
    let rows = |h: &Harness<'_, GitExtApp>| -> Vec<egui::Rect> {
        h.query_all_by_role(Role::ListItem)
            .filter(|n| {
                let label = n.accesskit_node().label();
                label.is_some_and(|l| l.contains(" git "))
            })
            .map(|n| n.rect())
            .collect()
    };
    wait_for(&mut h, "the rows", |h| !rows(h).is_empty());
    h.run();
    // One in the middle of those, by its left end: a long command is wider than the window.
    let shown = rows(&h);
    let at = shown[shown.len() / 2].left_center() + egui::vec2(30.0, 0.0);
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    h.step();
    h.step();
    wait_for_label(&mut h, Role::MenuItem, "Copy full command line");
    h.get_by_role_and_label(Role::MenuItem, "Copy full command line")
        .click();
    // The clipboard command is in the output of the frame that sees the click.
    h.step();
    let copied = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
    let copied = copied.expect("something copied");
    assert!(copied.starts_with("git "), "{copied}");

    // The detail pane says where it ran.
    assert!(h.query_all_by_role(Role::Label).any(|n| {
        n.accesskit_node()
            .value()
            .is_some_and(|v| v.contains("Working dir:"))
    }));

    h.key_press_modifiers(Modifiers::COMMAND, Key::L);
    h.step();
    h.step();
    assert!(!ran_here(), "cleared");
}
