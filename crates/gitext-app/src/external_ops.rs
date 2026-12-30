//! The file explorer, the terminal, Git GUI, GitK and the Git command log: what the menus and
//! the toolbar ask for, and which of them there are.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ViewportId};
use gitext_git::GitRunner;
use gitext_ui::Icon;

use crate::config::{ConfigDir, Prefs, ShellPrefs};
use crate::desktop::{Desktop, Launch};
use crate::repo::RepoView;
use crate::terminal::{self, Terminal};
use crate::{Action, Dialog, GitExtApp};

/// What is asked for.
#[derive(Clone, Debug)]
pub(crate) enum ExternalCommand {
    /// The repository folder, or the one given, in the file manager.
    FileExplorer(Option<PathBuf>),
    /// A terminal in the repository folder: the one to open, or that of this program.
    Terminal(Option<PathBuf>),
    GitGui,
    GitK,
    CommandLog,
}

impl ExternalCommand {
    pub(crate) fn needs_work_tree(&self) -> bool {
        match self {
            ExternalCommand::GitGui => true,
            ExternalCommand::FileExplorer(_)
            | ExternalCommand::Terminal(_)
            | ExternalCommand::GitK
            | ExternalCommand::CommandLog => false,
        }
    }
}

/// Whether Git GUI and GitK can be started, or why not.
#[derive(Clone, Debug)]
pub(crate) struct Installed {
    pub(crate) git_gui: Result<(), String>,
    pub(crate) gitk: Result<PathBuf, String>,
}

/// Looked for once, off the UI thread.
#[derive(Default)]
enum Tools {
    #[default]
    Unchecked,
    Checking(Receiver<Installed>),
    Known(Installed),
}

/// Both are Tcl/Tk scripts.
fn look_for(desktop: &Desktop) -> Installed {
    let wish = desktop.find("wish").is_some();
    let exec_path = GitRunner::new("/")
        .run(["--exec-path"])
        .map(|out| out.stdout_lossy().trim().to_owned())
        .unwrap_or_default();
    let missing =
        |name: &str, package: &str| trf("{0} is not installed (package {1}).", &[&name, &package]);
    let needs_tk = |name: &str| {
        trf(
            "{0} needs Tcl/Tk: the program wish was not found.",
            &[&name],
        )
    };
    let git_gui = if desktop.find(&format!("{exec_path}/git-gui")).is_none()
        && desktop.find("git-gui").is_none()
    {
        Err(missing(tr("Git GUI"), "git-gui"))
    } else if !wish {
        Err(needs_tk(tr("Git GUI")))
    } else {
        Ok(())
    };
    let gitk = match desktop.find("gitk") {
        None => Err(missing(tr("GitK"), "gitk")),
        Some(_) if !wish => Err(needs_tk(tr("GitK"))),
        Some(gitk) => Ok(gitk),
    };
    Installed { git_gui, gitk }
}

pub(crate) struct External {
    desktop: Desktop,
    prefs: ShellPrefs,
    /// The terminal the toolbar's button names, or why there is none; `None` until asked.
    terminal: Option<Result<Terminal, String>>,
    tools: Tools,
    /// Programs that ended with an error as they started.
    failures: (Sender<String>, Receiver<String>),
}

impl External {
    pub(crate) fn new(desktop: Desktop, config_dir: Option<&ConfigDir>) -> Self {
        Self {
            desktop,
            prefs: config_dir.map(ShellPrefs::load).unwrap_or_default(),
            terminal: None,
            tools: Tools::default(),
            failures: mpsc::channel(),
        }
    }

    pub(crate) fn prefs(&self) -> &ShellPrefs {
        &self.prefs
    }

    pub(crate) fn set_prefs(&mut self, prefs: ShellPrefs) {
        self.prefs = prefs;
        self.terminal = None;
    }

    /// The terminal "Git bash" opens.
    pub(crate) fn terminal(&mut self) -> &Result<Terminal, String> {
        self.terminal
            .get_or_insert_with(|| terminal::preferred(&self.desktop, &self.prefs.terminal))
    }

    /// The terminals of the toolbar's drop-down.
    pub(crate) fn terminals(&self) -> Vec<Terminal> {
        terminal::all(&self.desktop, &self.prefs.terminal)
    }

    /// Which of Git GUI and GitK there are; `None` while that is looked for, which the first
    /// call starts.
    pub(crate) fn installed(&mut self, ctx: &Context) -> Option<&Installed> {
        if matches!(self.tools, Tools::Unchecked) {
            let (tx, rx) = mpsc::channel();
            let (desktop, ctx) = (self.desktop.clone(), ctx.clone());
            std::thread::spawn(move || {
                // The receiver is gone when the program ends.
                let _ = tx.send(look_for(&desktop));
                ctx.request_repaint_of(ViewportId::ROOT);
            });
            self.tools = Tools::Checking(rx);
        }
        if let Tools::Checking(rx) = &self.tools
            && let Ok(installed) = rx.try_recv()
        {
            self.tools = Tools::Known(installed);
        }
        match &self.tools {
            Tools::Known(installed) => Some(installed),
            Tools::Unchecked | Tools::Checking(_) => None,
        }
    }

    fn start(&self, ctx: &Context, launch: &Launch) -> Result<(), String> {
        let (tx, ctx) = (self.failures.0.clone(), ctx.clone());
        let failed = Box::new(move |message| {
            let _ = tx.send(message);
            ctx.request_repaint_of(ViewportId::ROOT);
        });
        self.desktop
            .start(launch, failed)
            .map_err(|e| trf("Cannot start {0}: {1}", &[&launch.program.display(), &e]))
    }
}

impl GitExtApp {
    pub(crate) fn external_command(&mut self, ctx: &Context, command: ExternalCommand) {
        if let Err(text) = self.run_external(ctx, command) {
            self.dialog = Some(Dialog::Message {
                title: tr("Cannot open").to_owned(),
                text,
                icon: Icon::Warning,
            });
        }
        ctx.request_repaint();
    }

    fn run_external(&mut self, ctx: &Context, command: ExternalCommand) -> Result<(), String> {
        let root = self.repo.as_ref().map(|r| r.info.root().to_owned());
        let launch = match command {
            ExternalCommand::CommandLog => {
                self.windows.open_command_log(ctx);
                return Ok(());
            }
            ExternalCommand::FileExplorer(folder) => {
                let Some(dir) = folder.or(root) else {
                    return Ok(());
                };
                if !dir.is_dir() {
                    return Err(trf("The folder was not found:\n{0}", &[&dir.display()]));
                }
                let program = self.external.desktop.find("xdg-open").ok_or(tr(
                    "xdg-open was not found (package xdg-utils): it opens the file manager.",
                ))?;
                Launch {
                    program,
                    args: vec![dir.clone().into_os_string()],
                    dir,
                }
            }
            ExternalCommand::Terminal(program) => {
                let Some(dir) = root else { return Ok(()) };
                let External { desktop, prefs, .. } = &self.external;
                let chosen = match program {
                    Some(program) => terminal::all(desktop, &prefs.terminal)
                        .into_iter()
                        .find(|t| t.program == program)
                        .ok_or_else(|| trf("{0} is gone.", &[&program.display()]))?,
                    // Looked up anew: it may have been installed or removed.
                    None => terminal::preferred(desktop, &prefs.terminal)?,
                };
                chosen.launch(&dir)
            }
            ExternalCommand::GitGui | ExternalCommand::GitK => {
                let bare = self.repo.as_ref().is_some_and(RepoView::is_bare);
                let gui = matches!(command, ExternalCommand::GitGui);
                let Some(dir) = root.filter(|_| !(gui && bare)) else {
                    return Ok(());
                };
                let Some(installed) = self.external.installed(ctx) else {
                    return Ok(());
                };
                let (program, args) = if gui {
                    installed.git_gui.clone()?;
                    let git = self.external.desktop.find("git");
                    let git = git.ok_or("git was not found.")?;
                    (git, vec!["gui".into()])
                } else {
                    (installed.gitk.clone()?, Vec::new())
                };
                Launch { program, args, dir }
            }
        };
        self.external.start(ctx, &launch)
    }

    /// Start a program and leave it running; a failure is told as for the others.
    pub(crate) fn start_program(&mut self, ctx: &Context, launch: &Launch) {
        if let Err(text) = self.external.start(ctx, launch) {
            self.dialog = Some(Dialog::Message {
                title: tr("Cannot open").to_owned(),
                text,
                icon: Icon::Warning,
            });
        }
        ctx.request_repaint();
    }

    /// Tell what a program that failed to start said, once no other box is up.
    pub(crate) fn poll_external(&mut self, ctx: &Context) {
        if self.dialog.is_none()
            && let Ok(text) = self.external.failures.1.try_recv()
        {
            self.dialog = Some(Dialog::Message {
                title: tr("Cannot open").to_owned(),
                text,
                icon: Icon::Warning,
            });
            ctx.request_repaint();
        }
    }
}

/// The hotkeys of the two that have one (GE's `GitBash`, and File Explorer's gesture).
pub(crate) fn hotkeys(i: &mut egui::InputState, actions: &mut Vec<Action>) {
    let shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    if i.consume_key(shift, egui::Key::O) {
        actions.push(Action::External(ExternalCommand::FileExplorer(None)));
    }
    if i.consume_key(egui::Modifiers::COMMAND, egui::Key::G) {
        actions.push(Action::External(ExternalCommand::Terminal(None)));
    }
}
