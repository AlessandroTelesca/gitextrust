//! The gitextrust application: the testable [`GitExtApp`] and the window setup used by `main`.
//!
//! Layout follows Git Extensions' `FormBrowse.axaml`: menu bar (27), toolbar (25), then a 6 px
//! padded area with the repository tree on the left (260) and, on the right, the revision grid
//! above the Commit/Diff/File tree tabs.
//!
//! # Modules
//!
//! | Module | Content |
//! | --- | --- |
//! | `ui_chrome` | menu bar, toolbar, tab strip, start page |
//! | `revision_filter` | the filters of the commit list and the `git log` options they stand for |
//! | `filter_ops` | what the toolbar's filter strip and the filter hotkeys do |
//! | `filter_dialog` | the advanced filter |
//! | [`grid`] | the virtualised revision grid (columns, painting, keyboard, accessibility nodes) |
//! | `branch_menu` | the branch entries of the context menus and of the toolbar's branch button |
//! | `branch_dialogs` | the Create, Checkout, Delete and Rename branch dialogs |
//! | `branch_ops` | the branch actions: their git commands and questions |
//! | `clone_dialog` | the Clone dialog |
//! | `clone_ops` | cloning: its git commands, questions and what follows |
//! | `remote_dialogs` | the Pull, Push and Delete remote branch dialogs |
//! | `remote_ops` | fetch, pull and push: their git commands and questions |
//! | `process_dialog` | the window of a running fetch, pull, push or clone, and the password prompt |
//! | `process_runner` | one git command on a thread with that window, its questions and Abort |
//! | `quit` | the question before closing while git writes |
//! | [`graph_paint`] | stroking `gitext-graph` rows with egui, graph column width |
//! | [`repo`] | one open repository: log task, graph, refs, selection, full-message loader |
//! | [`left_panel`] | branches / remotes / tags / submodules / stashes tree |
//! | [`commit_info`] | the Commit tab |
//! | `browse` | shared state and background reads of the Diff and File tree tabs |
//! | `diff_tab` | the Diff tab: changed files and their patches |
//! | `tree_tab` | the File tree tab: the commit's tree and file contents |
//! | `windows` | the Blame, File history, Commit, Stash and patch windows (egui viewports) |
//! | `commit_window` | the state of the Commit dialog and its git commands |
//! | `commit_view` | the layout of the Commit dialog |
//! | `blame_view` | the blame of one file with the commit info above it |
//! | `history_window` | the content of the File history window |
//! | [`dialogs`] | open-repository folder browser, About, message box |
//! | [`appearance`] | light or dark: the View menu's choice and the desktop's preference |
//! | [`language`] | the language of the texts, chosen in the settings, and its fonts |
//! | [`config`] | recent repositories and window geometry files |
//! | [`fmt`] | relative and absolute dates |
//! | [`artificial`] | the working directory and commit index rows and the Commit button's state |
//! | `reset_changes` | "Reset changes" of those rows |
//! | `commit_menus`, `commit_templates` | The menus of the commit dialog's message strip and "Commit message settings" |
//! | `discard_ops` | "Reset changes" of everything, "Clean working directory", "Undo last commit" |
//! | `bare` | what a bare repository cannot do, and how the menus show it |
//! | `ops` | merge, cherry-pick, revert, reset and conflicts: the controllers behind one door |
//! | `sequencer_ops` | merge, cherry-pick, revert, continue, skip and abort |
//! | `sequencer_dialogs` | the Merge, Cherry pick and Revert dialogs |
//! | `reset_branch` | "Reset current branch" and "Reset another branch" |
//! | `conflicts_dialog` | "Resolve merge conflicts" |
//! | `history_tools` | bisect, the reflog, archive, format patch, apply patch and view patch file |
//! | `operation_notice` | the bar above the history while something is in progress |
//! | `op_prefs` | what those dialogs remember |
//! | `settings_dialog` | the Settings dialog: its pages, and git's configuration by level |
//! | `settings_ops` | what it opens with, saving it and taking it over in the windows |
//! | `push_multiple` | the "Push multiple branches" page of the push dialog |
//! | `repo_ops`, `repo_dialogs` | creating repositories, favourites, entries that are gone |
//! | `external_ops` | the file explorer, the terminal, Git GUI, GitK and the command log |
//! | `submodule_ops`, `submodule_dialogs` | the submodule commands, the manage, add and conflict windows |
//! | `submodule_tree`, `submodule_text` | the tree of projects, and a submodule in the diff views |
//! | [`desktop`] | starting other programs |
//! | `terminal` | which terminal that is |
//! | `plugins` | the built-in plugins, their menu entries, settings and windows |
//! | `github` | GitHub: fork and clone, pull requests, upstream remote, access tokens, REST API |
//! | `build_server` | build status of commits from six build servers: column, report tab, settings |
//! | `web` | addresses, times and texts of web servers, and opening their pages |
//! | `upkeep` | the editors of git's files, "add to .gitignore", sparse working copy, maintenance |
//! | `file_editor`, `ignore_dialog`, `sparse_window`, `lost_objects` | their windows |
//! | `command_log_window` | the Git command log window |
//! | `view_ops` | what the View menu and the layout buttons change |
//! | `navigate` | the Navigate menu: back and forward, parents, "Go to commit" |
//! | `update` | "Check for updates" |
//! | `http` | the HTTP client |
//! | [`bench`] | headless load benchmark (`gitextrust --bench-load PATH`) |
//!
//! # State machine
//!
//! * **No repository**: [`GitExtApp::repo`] is `None`; the start page is shown.
//! * **Loading**: a [`repo::RepoView`] exists and its [`repo::LoadState`] is `Loading`; rows appear
//!   as batches arrive.
//! * **Loaded**: `LoadState::Finished`.
//! * **Error**: either a modal message (the repository could not be opened; the previous state is
//!   kept) or `LoadState::Failed` (reading the history failed; shown in the grid).

pub mod appearance;
pub mod artificial;
mod bare;
pub mod bench;
mod blame_view;
mod branch_dialogs;
mod branch_menu;
mod branch_ops;
mod browse;
mod build_server;
mod clone_dialog;
mod clone_ops;
mod command_log_window;
pub mod commit_info;
mod commit_menus;
mod commit_templates;
mod commit_view;
mod commit_window;
pub mod config;
mod conflicts_dialog;
mod copy_menu;
pub mod desktop;
pub mod dialogs;
mod diff_tab;
mod discard_ops;
mod external_ops;
mod file_editor;
mod filter_dialog;
mod filter_ops;
pub mod fmt;
mod github;
pub mod graph_paint;
pub mod grid;
mod history_tools;
mod history_window;
pub mod http;
mod ignore_dialog;
pub mod language;
pub mod left_panel;
mod lost_objects;
mod manage;
mod navigate;
mod op_prefs;
mod operation_notice;
mod ops;
mod plugins;
mod process_dialog;
mod process_runner;
mod push_multiple;
mod quit;
mod rebase_dialog;
mod remote_dialogs;
mod remote_ops;
mod remotes_dialog;
mod remotes_menu;
mod remotes_ops;
pub mod repo;
mod repo_dialogs;
mod repo_ops;
mod reset_branch;
mod reset_changes;
mod revision_filter;
mod sequencer_dialogs;
mod sequencer_ops;
mod settings_dialog;
mod settings_ops;
mod sparse_window;
mod stash_menu;
mod stash_ops;
mod stash_view;
mod stash_window;
mod submodule_dialogs;
mod submodule_ops;
mod submodule_text;
mod submodule_tree;
mod tag_dialogs;
mod tag_menu;
mod tag_notes;
mod tag_ops;
mod terminal;
mod todo_editor;
mod tree_tab;
mod ui_chrome;
mod update;
mod upkeep;
mod view_ops;
mod web;
mod windows;
mod worktree_dialogs;
mod worktree_menu;
mod worktree_ops;

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Key, Modifiers, Panel, ViewportId};
use gitext_git::{GitError, discover};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, fonts, widgets};

use appearance::{Appearance, SchemeReader};
use artificial::{Artificial, is_artificial};
use branch_ops::{BranchCommand, BranchOps};
use clone_ops::CloneOps;
use config::{
    CommitInfoPosition, ConfigDir, GridPrefs, LayoutPrefs, Prefs, PullAction, RecentRepos,
    ThemeChoice, WindowGeometry,
};
use dialogs::{OpenDialog, OpenOutcome};
use grid::GridState;
use language::LanguageChoice;
use ops::{OpCommand, Ops};
use remote_ops::{RemoteCommand, RemoteOps};
use repo::{LoadState, RepoView};
use reset_changes::ResetChanges;
use stash_ops::{StashCommand, StashOps};
use tag_ops::{TagCommand, TagOps};

/// Window title when no repository is open.
pub const APP_TITLE: &str = "GitExtRust";

/// Wayland `app_id` / X11 `WM_CLASS`. It must equal the basename and `StartupWMClass` of
/// `packaging/linux/<APP_ID>.desktop`, or the desktop does not group the window under its launcher.
pub const APP_ID: &str = "io.github.alessandrotelesca.gitextrust";

/// The window icon (used by X11; Wayland takes the icon from the desktop entry).
const WINDOW_ICON: &[u8] = include_bytes!(
    "../../../packaging/linux/icons/hicolor/256x256/apps/io.github.alessandrotelesca.gitextrust.png"
);

/// What to do on start-up and where to keep settings.
#[derive(Clone, Debug, Default)]
pub struct AppOptions {
    /// Settings directory; `None` keeps everything in memory (tests).
    pub config_dir: Option<ConfigDir>,
    /// Repository (or a folder inside one) to open on the first frame.
    pub initial_path: Option<PathBuf>,
    /// Do not show an error if `initial_path` is not a repository (used for the current directory).
    pub quiet_initial: bool,
    /// How the "System" theme learns the desktop's preference; the default reads nothing.
    pub scheme_reader: SchemeReader,
    /// More environment for the git that reads and writes the configuration in the settings
    /// dialog and for that of the commands. For the headless tests, which must not touch the
    /// user's.
    #[doc(hidden)]
    pub git_env: Vec<(String, std::ffi::OsString)>,
    /// The programs of the desktop (file manager, terminal, ...); the default has none.
    pub desktop: desktop::Desktop,
}

/// A modal dialog.
enum Dialog {
    Open(Box<OpenDialog>),
    About,
    Message {
        title: String,
        text: String,
        icon: Icon,
    },
}

/// What the user asked for through menus, toolbar and keys; applied after drawing.
#[derive(Debug)]
pub(crate) enum Action {
    OpenDialog,
    OpenPath(PathBuf),
    CloseRepo,
    Refresh,
    ClearRecent,
    Exit,
    About,
    Settings,
    ToggleLeftPanel,
    OpenCommit,
    GoTo(gitext_git::ObjectId),
    View(view_ops::ViewCommand),
    Layout(view_ops::LayoutCommand),
    Navigate(navigate::NavCommand),
    CheckForUpdates,
    /// The left panel's "Filter for selected": list the history of one ref.
    FilterForRef(String),
    ResetChanges(Artificial),
    Branch(BranchCommand),
    Remote(RemoteCommand),
    Clone,
    Theme(ThemeChoice),
    Stash(StashCommand),
    Tag(TagCommand),
    Operation(OpCommand),
    Remotes(remotes_ops::RemotesCommand),
    Worktree(worktree_ops::WorktreeCommand),
    Filter(filter_ops::FilterCommand),
    Repos(repo_ops::RepoCommand),
    External(external_ops::ExternalCommand),
    Submodule(submodule_ops::SubmoduleCommand),
    Upkeep(upkeep::UpkeepCommand),
    Plugin(plugins::PluginCommand),
    GitHub(github::Command),
    Build(build_server::BuildCommand),
}

/// Top-level application state.
///
/// All drawing goes through [`GitExtApp::ui`], which takes a plain `egui::Ui`, so tests can drive
/// it with `egui_kittest::Harness` without a window, display or GPU.
pub struct GitExtApp {
    options: AppOptions,
    recent: RecentRepos,
    repo: Option<RepoView>,
    grid: GridState,
    /// The page shown below the grid.
    tab: browse::Tab,
    dialog: Option<Dialog>,
    layout: LayoutPrefs,
    nav: navigate::Navigation,
    /// "Check for update" while it is open.
    update: update::UpdateCheck,
    /// Text of the Dashboard's repository search box (filters the recent list).
    dashboard_search: String,
    styled: bool,
    appearance: Appearance,
    /// The language of the settings. The texts stay English without a font for its script.
    language: LanguageChoice,
    pending_open: Option<(PathBuf, bool)>,
    title: String,
    geometry: Option<WindowGeometry>,
    /// The open blame, file history and commit windows; they outlive the repository view.
    windows: windows::Windows,
    /// The branch dialog, question or command in progress.
    branches: BranchOps,
    /// The fetch, pull or push in progress.
    remotes: RemoteOps,
    /// The clone dialog and its clone.
    clone: CloneOps,
    /// The "Reset changes" question or command in progress.
    reset: ResetChanges,
    /// The stash question or command in progress.
    stash: StashOps,
    /// The tag dialog or command in progress.
    tags: TagOps,
    /// The merge, cherry-pick, revert, reset or conflict solving in progress.
    ops: Ops,
    /// The remotes dialog, the worktree dialogs and their commands.
    manage: manage::Manage,
    /// Whether the main window had the input focus at the last frame.
    was_focused: bool,
    quit: quit::Quit,
    /// The open settings dialog.
    settings: Option<Box<settings_dialog::SettingsDialog>>,
    /// The settings of the revision grid, for the repository shown.
    grid_prefs: GridPrefs,
    /// The revision filters and the toolbar's filter boxes.
    filter: filter_ops::FilterState,
    /// The favourite repositories and the dialogs about them and about new ones.
    repo_ops: repo_ops::RepoOps,
    /// The other programs.
    external: external_ops::External,
    /// The built-in plugins: their settings, window and background fetch.
    plugins: plugins::Plugins,
    github: github::GitHub,
    /// The build server of the repository shown.
    builds: build_server::BuildServers,
}

impl Default for GitExtApp {
    fn default() -> Self {
        Self::new()
    }
}

/// A user-facing sentence for a failure to open `path`.
pub fn describe_open_error(path: &Path, err: &GitError) -> String {
    match err {
        GitError::NotARepository { .. } => trf("{0} is not a git repository.", &[&path.display()]),
        GitError::Spawn { source, .. } => trf(
            "git could not be started: {0}

Install git (version 2.31 or newer) and make sure it \
             is on the PATH.",
            &[&source],
        ),
        GitError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
            trf("{0} is not a folder.", &[&path.display()])
        }
        GitError::Failed { stderr, .. } if stderr.contains("path-format") => {
            tr("The installed git is too old. GitExtRust needs git 2.31 or newer.").to_owned()
        }
        // git's two refusals to use a repository it can see (`safe.*` of git-config).
        GitError::Failed { stderr, .. } if stderr.contains("dubious ownership") => format!(
            "git refuses to open {}: it belongs to another user, and it is not in git's \
             safe.directory setting.\n\n{stderr}",
            path.display()
        ),
        GitError::Failed { stderr, .. } if stderr.contains("safe.bareRepository") => format!(
            "git refuses to open the bare repository {}: the setting safe.bareRepository is \
             \"explicit\".\n\nTo open bare repositories, set it to \"all\":\n    git config \
             --global safe.bareRepository all",
            path.display()
        ),
        other => trf("Cannot open {0}: {1}", &[&path.display(), &other]),
    }
}

impl GitExtApp {
    /// An app with default options (settings from the environment, no repository).
    pub fn new() -> Self {
        Self::with_options(AppOptions {
            config_dir: ConfigDir::from_env(),
            scheme_reader: SchemeReader::portal(),
            desktop: desktop::Desktop::system(),
            ..Default::default()
        })
    }

    /// An app with explicit options.
    pub fn with_options(options: AppOptions) -> Self {
        let recent = RecentRepos::load(options.config_dir.clone());
        let branches = BranchOps::new(options.config_dir.clone());
        let mut remotes = RemoteOps::new(options.config_dir.clone());
        remotes.git_env.clone_from(&options.git_env);
        let clone = CloneOps::new(options.config_dir.clone());
        let stash = StashOps::new(options.config_dir.clone());
        let mut ops = Ops::new(options.config_dir.clone());
        ops.git_env.clone_from(&options.git_env);
        let appearance = Appearance::new(options.config_dir.clone(), options.scheme_reader.clone());
        let language = options.config_dir.as_ref().map(LanguageChoice::load);
        let language = language.unwrap_or_default();
        let grid_prefs = options.config_dir.as_ref().map(GridPrefs::load);
        let layout = options.config_dir.as_ref().map(LayoutPrefs::load);
        let layout = layout.unwrap_or_default();
        let pending_open = options
            .initial_path
            .clone()
            .map(|p| (p, !options.quiet_initial));
        let filter = filter_ops::FilterState::new(options.config_dir.clone());
        let repo_ops = repo_ops::RepoOps::new(options.config_dir.clone());
        let external =
            external_ops::External::new(options.desktop.clone(), options.config_dir.as_ref());
        let manage = manage::Manage::new(options.config_dir.clone());
        let plugins = plugins::Plugins::new(options.config_dir.as_ref());
        Self {
            options,
            recent,
            repo: None,
            grid: GridState::default(),
            // Beside the grid, the commit info is no tab.
            tab: match layout.commit_info {
                CommitInfoPosition::Below => browse::Tab::Commit,
                CommitInfoPosition::Left | CommitInfoPosition::Right => browse::Tab::Diff,
            },
            dialog: None,
            layout,
            nav: navigate::Navigation::default(),
            update: update::UpdateCheck::default(),
            dashboard_search: String::new(),
            styled: false,
            appearance,
            language,
            pending_open,
            title: APP_TITLE.to_owned(),
            geometry: None,
            windows: windows::Windows::default(),
            branches,
            remotes,
            clone,
            reset: ResetChanges::default(),
            stash,
            tags: TagOps::default(),
            ops,
            manage,
            was_focused: true,
            quit: quit::Quit::default(),
            settings: None,
            grid_prefs: grid_prefs.unwrap_or_default(),
            filter,
            repo_ops,
            external,
            plugins,
            github: github::GitHub::default(),
            builds: build_server::BuildServers::default(),
        }
    }

    /// Install fonts and theme (once). `run` does this at start-up; `ui` does it on the first
    /// frame otherwise (tests).
    pub fn install_style(&mut self, ctx: &Context) {
        if !self.styled {
            fonts::install(ctx);
            language::apply(ctx, self.language.0);
            self.options.desktop.clone().install(ctx);
            self.appearance.install(ctx);
            ctx.on_end_pass(
                "restore_menu_focus",
                Arc::new(|ui| ui_chrome::restore_menu_focus(ui.ctx())),
            );
            self.styled = true;
        }
    }

    /// The open repository, if any.
    pub fn repo(&self) -> Option<&RepoView> {
        self.repo.as_ref()
    }

    /// The recent repositories list.
    pub fn recent(&self) -> &RecentRepos {
        &self.recent
    }

    /// The current window title.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Text of the message box that is currently shown, if any.
    pub fn message_text(&self) -> Option<&str> {
        match &self.dialog {
            Some(Dialog::Message { text, .. }) => Some(text),
            _ => None,
        }
    }

    /// Whether a git command of a branch action is running.
    pub fn is_branch_busy(&self) -> bool {
        self.branches.is_busy()
    }

    /// Whether a fetch, pull or push (or the reading before its dialog) is running.
    pub fn is_remote_busy(&self) -> bool {
        self.remotes.is_busy()
    }

    /// The output shown in the process window, if it is open.
    pub fn process_log(&self) -> Option<&str> {
        let log = self.remotes.log().or_else(|| self.clone.log());
        log.or_else(|| self.ops.log())
            .or_else(|| self.tags.runner.log())
            .or_else(|| self.manage.remotes.runner.log())
            .or_else(|| self.manage.submodules.log())
            .or_else(|| self.manage.upkeep.log())
            .or_else(|| self.plugins.log())
            .or_else(|| self.github.log())
    }

    /// Whether a merge, cherry-pick, revert, reset or conflict command (or the reading before
    /// its dialog) is running.
    pub fn is_operation_busy(&self) -> bool {
        self.ops.is_busy()
    }

    /// Whether a clone, or the listing of a repository's branches for the clone dialog, is
    /// running.
    pub fn is_clone_busy(&self) -> bool {
        self.clone.is_busy()
    }

    /// Ask before quitting only for git commands below `dir`: the headless tests run several
    /// applications in one process.
    #[doc(hidden)]
    pub fn set_quit_scope(&mut self, dir: PathBuf) {
        self.quit.below = Some(dir);
    }

    /// The program git and ssh ask for passwords, instead of this one. For the headless tests,
    /// where this program is the test binary.
    #[doc(hidden)]
    pub fn set_askpass_program(&mut self, program: PathBuf) {
        self.clone.set_askpass(program.clone());
        self.tags.runner.askpass = Some(program.clone());
        self.windows.set_askpass(program.clone());
        self.manage.remotes.runner.askpass = Some(program.clone());
        self.manage.submodules.set_askpass(program.clone());
        self.manage.upkeep.set_askpass(program.clone());
        self.plugins.askpass = Some(program.clone());
        self.github.askpass = Some(program.clone());
        self.remotes.runner.askpass = Some(program);
    }

    /// The titles of the open blame, file history and commit windows, oldest first.
    pub fn window_titles(&self) -> Vec<String> {
        self.windows.titles()
    }

    /// The graph of the newest File history window: subject, node lane and number of lanes of
    /// each row, `None` until it is drawn. For the headless tests.
    #[doc(hidden)]
    pub fn history_lanes(&self) -> Option<Vec<(String, i32, i32)>> {
        self.windows.history_lanes()
    }

    /// What F5 in one of those windows does, for the headless tests.
    #[doc(hidden)]
    pub fn reload_windows(&mut self) {
        self.windows.reload();
    }

    /// Ask the app to open `path` (or the repository containing it) on the next frame.
    pub fn request_open(&mut self, path: impl Into<PathBuf>) {
        self.pending_open = Some((path.into(), true));
    }

    /// Open `path` now. Shows a message box on failure when `report` is set.
    fn open_repo(&mut self, ctx: &Context, path: &Path, report: bool) {
        match discover(path) {
            Ok(info) => {
                self.recent.push(info.root());
                self.repo_ops.forget();
                let wake_ctx = ctx.clone();
                // Always the root: `request_repaint` from a thread would hit whichever window is
                // being drawn at that moment.
                if let Some(dir) = &self.options.config_dir {
                    self.grid_prefs = GridPrefs::load(dir);
                }
                let prefs = self.grid_prefs;
                let mut filtered = self.filter.repository_opened();
                filtered.sort = prefs.sort;
                filtered.stashes = prefs.show_stashes;
                self.repo = Some(RepoView::open_filtered(
                    info,
                    prefs.show_artificial_commits,
                    filtered,
                    move || wake_ctx.request_repaint_of(ViewportId::ROOT),
                ));
                self.grid = GridState::default();
                self.builds.close();
                self.grid.view = prefs;
                self.nav = navigate::Navigation::default();
                ctx.request_repaint();
            }
            Err(e) => {
                // A missing git executable is always worth telling, even for the implicit
                // "current directory" open.
                if report || matches!(e, GitError::Spawn { .. }) {
                    self.dialog = Some(Dialog::Message {
                        title: tr("Cannot open repository").to_owned(),
                        text: describe_open_error(path, &e),
                        icon: Icon::Warning,
                    });
                }
            }
        }
    }

    fn compute_title(&self) -> String {
        match &self.repo {
            None => APP_TITLE.to_owned(),
            // `AppTitleGenerator`; its name for a detached head has no parentheses of its own.
            Some(r) => match r.branch_name().map(|b| match b.as_str() {
                "(no branch)" => tr("no branch").to_owned(),
                _ => b,
            }) {
                Some(b) => format!("{} ({b}) - {APP_TITLE}", r.name()),
                None => format!("{} - {APP_TITLE}", r.name()),
            },
        }
    }

    fn apply(&mut self, ctx: &Context, actions: Vec<Action>) {
        for action in actions {
            if self.manage_blocks(&action) {
                continue;
            }
            // Whatever a key, a double click or a menu asked for (`bare`).
            if self.repo.as_ref().is_some_and(RepoView::is_bare) && action.needs_work_tree() {
                continue;
            }
            match action {
                Action::OpenDialog => {
                    let start = self
                        .repo
                        .as_ref()
                        .and_then(|r| r.info.root().parent().map(Path::to_path_buf))
                        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
                        .unwrap_or_else(|| PathBuf::from("/"));
                    let dialog = OpenDialog::new(&start)
                        .with_recent(self.recent.paths().iter().map(PathBuf::as_path));
                    self.dialog = Some(Dialog::Open(Box::new(dialog)));
                }
                Action::OpenPath(p) => self.open_repo(ctx, &p, true),
                Action::CloseRepo => {
                    self.repo = None;
                    self.reload_lists();
                }
                Action::Refresh => {
                    self.builds.poke();
                    if let Some(r) = &mut self.repo {
                        r.reload();
                        ctx.request_repaint();
                    }
                }
                Action::Clone => {
                    if !self.branches.is_active()
                        && !self.remotes.is_active()
                        && !self.reset.is_active()
                        && !self.stash.is_active()
                        && !self.tags.is_active()
                        && !self.ops.is_active()
                        && self.dialog.is_none()
                    {
                        self.clone
                            .open(ctx, self.repo.as_ref(), self.recent.paths());
                    }
                }
                Action::ClearRecent => self.recent.clear(),
                Action::Exit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Action::About => self.dialog = Some(Dialog::About),
                Action::Settings => self.open_settings(ctx),
                Action::ToggleLeftPanel => {
                    self.layout_command(ctx, view_ops::LayoutCommand::ToggleLeftPanel);
                }
                Action::Layout(command) => self.layout_command(ctx, command),
                Action::View(command) => self.view_command(ctx, command),
                Action::Navigate(command) => self.navigate(ctx, command),
                Action::CheckForUpdates => self.check_for_updates(ctx),
                Action::FilterForRef(name) => self.filter_for_ref(ctx, &name),
                Action::Theme(choice) => self.appearance.choose(ctx, choice),
                Action::Stash(command) => self.stash_command(ctx, command),
                Action::Remotes(command) => self.remotes_command(ctx, command),
                Action::Worktree(command) => self.worktree_command(ctx, command),
                Action::Upkeep(command) => self.upkeep_command(ctx, command),
                Action::Plugin(command) => self.plugin_command(ctx, command),
                Action::GitHub(command) => self.github_command(ctx, command),
                Action::Build(command) => self.build_command(command),
                Action::Tag(command) => self.tag_command(ctx, command),
                Action::Remote(command) => {
                    if let Some(r) = &self.repo
                        && !self.stash.is_active()
                        && !self.tags.is_active()
                        && !self.branches.is_active()
                        && !self.ops.is_active()
                    {
                        self.remotes.github_hosts = self.plugins.settings.github.hosts();
                        let outcome = self.remotes.run(ctx, r, command);
                        self.after_remote_action(ctx, outcome);
                    }
                }
                Action::ResetChanges(which) => {
                    if let Some(r) = &self.repo
                        && !self.stash.is_active()
                        && !self.tags.is_active()
                        && !self.branches.is_active()
                        && !self.remotes.is_active()
                        && !self.ops.is_active()
                    {
                        self.reset.ask(r, which);
                        ctx.request_repaint();
                    }
                }
                Action::Branch(command) => {
                    if let Some(r) = &self.repo
                        && !self.stash.is_active()
                        && !self.tags.is_active()
                        && !self.remotes.is_active()
                        && !self.ops.is_active()
                    {
                        let outcome = self.branches.run(ctx, r, command);
                        self.after_branch_action(ctx, outcome);
                    }
                }
                Action::Operation(command) => {
                    if let Some(r) = &self.repo
                        && !self.stash.is_active()
                        && !self.tags.is_active()
                        && !self.windows.is_stash_busy()
                        && !self.branches.is_active()
                        && !self.remotes.is_active()
                        && !self.reset.is_active()
                        && !self.clone.is_active()
                        && self.dialog.is_none()
                    {
                        let outcome = self.ops.run(ctx, r, command);
                        self.after_operation(ctx, outcome);
                    }
                }
                Action::OpenCommit => {
                    if let Some(r) = &self.repo {
                        let config_dir = self.options.config_dir.clone();
                        self.windows.open_commit(ctx, &r.info, config_dir);
                    }
                }
                Action::Filter(command) => self.filter_command(ctx, command),
                Action::Repos(command) => self.repo_command(ctx, command),
                Action::External(command) => self.external_command(ctx, command),
                Action::Submodule(command) => self.submodule_command(ctx, command),
                Action::GoTo(id) => self.go_to(ctx, id),
            }
        }
    }

    /// Select the commit `id` and bring it into view.
    pub(crate) fn go_to(&mut self, ctx: &Context, id: gitext_git::ObjectId) {
        if let Some(r) = &mut self.repo
            && !r.is_loading()
            && r.is_filtered()
            && r.index_of(&id).is_none()
        {
            // GE's `GoToRef` of a commit that the filter hides.
            self.dialog = Some(Dialog::Message {
                title: tr("Cannot find revision").to_owned(),
                text: trf(
                    "Revision \"{0}\" is not visible in the revision grid. \
                     Remove the revision filter.",
                    &[&id.short(8)],
                ),
                icon: Icon::Warning,
            });
            ctx.request_repaint();
        } else if let Some(r) = &mut self.repo {
            let wake_ctx = ctx.clone();
            let row = r.index_of(&id).and_then(|_| r.graph.try_get_row_index(&id));
            r.select(id, row, move || {
                wake_ctx.request_repaint_of(ViewportId::ROOT)
            });
            self.grid.clear_picked();
            if let Some(row) = row {
                self.grid.reveal_row(row);
            }
            ctx.request_repaint();
        }
    }

    fn after_branch_action(&mut self, ctx: &Context, outcome: branch_ops::Outcome) {
        if outcome.reload {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            // The commit, blame and history windows show the old state.
            self.windows.reload();
            ctx.request_repaint();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if let Some((title, text)) = outcome.resolve {
            self.offer_resolve(ctx, title, text);
        }
        if outcome.checked_out {
            self.update_submodules_after_checkout(ctx);
        }
    }

    fn after_operation(&mut self, ctx: &Context, outcome: ops::Outcome) {
        if let Some(keep) = outcome.keep_dialog_open {
            self.remotes.set_keep_dialog_open(keep);
            ctx.request_repaint();
        }
        if outcome.reload {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            self.windows.reload();
            ctx.request_repaint();
        } else if outcome.refresh
            && let Some(r) = &mut self.repo
        {
            r.refresh_status();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if let Some(command) = outcome.branch {
            self.apply(ctx, vec![Action::Branch(command)]);
        }
        if let Some(id) = outcome.go_to {
            self.apply(ctx, vec![Action::GoTo(id)]);
        }
        if let Some(file) = outcome.view_patch
            && let Some(r) = &self.repo
        {
            self.windows.open_patch(ctx, &r.info, file);
        }
        if outcome.open_commit {
            self.apply(ctx, vec![Action::OpenCommit]);
        }
    }

    /// Ask whether to solve the conflicts another command ran into.
    fn offer_resolve(&mut self, ctx: &Context, title: &'static str, text: String) {
        if let Some(r) = &self.repo {
            let outcome = self
                .ops
                .run(ctx, r, OpCommand::OfferResolve { title, text });
            self.after_operation(ctx, outcome);
        }
    }

    fn after_remote_action(&mut self, ctx: &Context, outcome: remote_ops::Outcome) {
        if let Some(cut) = outcome.cut {
            self.ops.cut_off(cut);
        }
        if outcome.reload {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            self.windows.reload();
            ctx.request_repaint();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if outcome.pulled {
            self.update_submodules_after_checkout(ctx);
        }
        let mut actions = Vec::new();
        if outcome.create_pull_request {
            actions.push(Action::GitHub(github::Command::CreatePullRequest));
        }
        if outcome.resolve {
            actions.push(Action::Operation(OpCommand::ResolveConflicts));
        }
        if let Some(command) = outcome.manage {
            actions.push(Action::Remotes(command));
        }
        if outcome.stash {
            let start = stash_ops::StashStart::WorkTree;
            actions.push(Action::Stash(StashCommand::Window(start)));
        }
        if outcome.open_commit {
            actions.push(Action::OpenCommit);
        }
        if let Some(command) = outcome.then {
            actions.push(Action::Operation(command));
        }
        if outcome.checkout {
            actions.push(Action::Branch(BranchCommand::Checkout {
                branch: None,
                remote: false,
            }));
        }
        if !outcome.delete_branches.is_empty() {
            actions.push(Action::Branch(BranchCommand::Delete {
                names: outcome.delete_branches,
            }));
        }
        if !actions.is_empty() {
            self.apply(ctx, actions);
        }
    }

    fn after_clone_action(&mut self, ctx: &Context, outcome: clone_ops::Outcome) {
        if let Some(keep) = outcome.keep_dialog_open {
            self.remotes.set_keep_dialog_open(keep);
            ctx.request_repaint();
        }
        if let Some(path) = outcome.cloned {
            self.recent.push(&path);
            ctx.request_repaint();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if let Some(path) = outcome.open {
            self.apply(ctx, vec![Action::OpenPath(path)]);
        }
    }

    fn shortcuts(&self, ctx: &Context, actions: &mut Vec<Action>) {
        if self.dialog.is_some()
            || self.settings.is_some()
            || self.quit.is_asking()
            || self.clone.is_active()
            || self.branches.is_active()
            || self.remotes.is_active()
            || self.reset.is_active()
            || self.stash.is_active()
            || self.tags.is_active()
            || self.ops.is_active()
            || self.manage.is_active()
            || self.plugins.is_active()
            || self.github.is_active()
            || self.builds.is_active()
            || self.filter.dialog.is_some()
            || self.repo_ops.is_active()
            || self.nav.is_active()
            || self.update.is_active()
        {
            return;
        }
        // Escape is the revision filter's only if no drop-down or text box wants it.
        let escape = !egui::Popup::is_any_open(ctx) && !ctx.text_edit_focused();
        let typing = ctx.text_edit_focused();
        // An embedded window over the main one has its own F5, Ctrl+P, Ctrl+N and arrows.
        let window_on_top = self.windows.is_on_top(ctx);
        ctx.input_mut(|i| {
            // Before the others: Ctrl+G, Ctrl+B and Ctrl+Up also match with Shift or Alt.
            if self.repo.is_some() && !window_on_top {
                view_ops::hotkeys(i, actions);
                navigate::hotkeys(i, typing, actions);
            }
            // Before Ctrl+O, which also matches with Shift.
            if self.repo.is_some() {
                external_ops::hotkeys(i, actions);
            }
            if i.consume_key(Modifiers::COMMAND, Key::O) {
                actions.push(Action::OpenDialog);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Comma) {
                actions.push(Action::Settings);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Q) {
                actions.push(Action::Exit);
            }
            if !window_on_top && i.consume_key(Modifiers::NONE, Key::F5) && self.repo.is_some() {
                actions.push(Action::Refresh);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Space) && self.repo.is_some() {
                actions.push(Action::OpenCommit);
            }
            if let Some(r) = &self.repo {
                filter_ops::hotkeys(i, &self.filter, escape, actions);
                // Before push and pull: their Ctrl+Up and Ctrl+Down also match with Alt.
                stash_menu::hotkeys(i, actions);
                tag_menu::hotkeys(i, r.selected, actions);
                // With Shift first: a plain Ctrl pattern also matches Ctrl+Shift.
                let shift = Modifiers::COMMAND | Modifiers::SHIFT;
                for (modifiers, key, command) in [
                    (shift, Key::ArrowUp, RemoteCommand::Push { now: true }),
                    (
                        shift,
                        Key::ArrowDown,
                        RemoteCommand::Pull(PullAction::Fetch),
                    ),
                    (shift, Key::P, RemoteCommand::Pull(PullAction::Merge)),
                    (Modifiers::NONE, Key::F8, RemoteCommand::PullDefault),
                    (
                        Modifiers::COMMAND,
                        Key::ArrowDown,
                        RemoteCommand::PullDialog,
                    ),
                    (
                        Modifiers::COMMAND,
                        Key::ArrowUp,
                        RemoteCommand::Push { now: false },
                    ),
                ] {
                    if i.consume_key(modifiers, key) {
                        actions.push(Action::Remote(command));
                    }
                }
                if i.consume_key(shift, Key::E) {
                    let selected = r.selected.filter(|&id| !is_artificial(id));
                    actions.push(Action::Operation(rebase_dialog::dialog_for(selected)));
                }
                if i.consume_key(Modifiers::COMMAND, Key::M) {
                    actions.push(Action::Operation(OpCommand::Merge { branch: None }));
                }
                if i.consume_key(Modifiers::COMMAND, Key::B) {
                    // From an artificial row: from HEAD, as with nothing selected.
                    let start = r.selected.filter(|&id| !is_artificial(id));
                    actions.push(Action::Branch(BranchCommand::Create { start }));
                }
                if i.consume_key(Modifiers::COMMAND, Key::Period) {
                    actions.push(Action::Branch(BranchCommand::Checkout {
                        branch: None,
                        remote: false,
                    }));
                }
            }
        });
    }

    /// Select the checked-out commit once it is known, like GE does on load.
    fn select_head_initially(&mut self, ctx: &Context) {
        let Some(r) = &mut self.repo else { return };
        if r.selected.is_some() {
            return;
        }
        let Some(head) = r.refs.as_ref().and_then(|s| s.head.id) else {
            return;
        };
        if r.index_of(&head).is_some() {
            let wake_ctx = ctx.clone();
            r.select(head, None, move || {
                wake_ctx.request_repaint_of(ViewportId::ROOT)
            });
        }
    }

    /// Draw the whole application into `ui`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.install_style(&ctx);
        // First: its question takes the keys before anything else looks at them.
        self.quit.show(&ctx, self.manage.upkeep.unsaved());
        self.appearance.update(&ctx);
        if let Some((path, report)) = self.pending_open.take() {
            self.open_repo(&ctx, &path, report);
        }
        let written = self.windows.take_written();
        // Coming back to the window: files may have changed meanwhile.
        let focused = ctx.input(|i| i.focused);
        let regained = focused && !self.was_focused;
        self.was_focused = focused;
        if let Some(r) = &mut self.repo {
            let mine = |committed: bool| written.contains(&(r.info.root().to_owned(), committed));
            if mine(true) {
                r.reload_after_commit();
            } else if (mine(false) || regained) && !self.ops.is_previewing() {
                r.refresh_status();
            }
            r.pump();
        }
        self.poll_manage(&ctx);
        self.poll_plugins(&ctx);
        self.show_fetched(&ctx);
        self.poll_external(&ctx);
        self.poll_builds(&ctx);
        self.ops.retain(self.repo.as_ref().map(|r| r.info.root()));
        let outcome = self.ops.poll();
        self.after_operation(&ctx, outcome);
        self.reset.retain(self.repo.as_ref().map(|r| r.info.root()));
        self.branches
            .retain(self.repo.as_ref().map(|r| r.info.root()));
        let outcome = self.branches.poll();
        self.after_branch_action(&ctx, outcome);
        self.remotes
            .retain(self.repo.as_ref().map(|r| r.info.root()));
        let outcome = self.remotes.poll();
        self.after_remote_action(&ctx, outcome);
        let root = self.repo.as_ref().map(RepoView::root);
        self.github.retain(root.as_deref());
        let work_tree = self.repo.as_ref().map(|r| r.info.root());
        self.stash.retain(work_tree);
        self.tags.retain(work_tree);
        let outcome = self.stash.poll();
        self.after_stash(&ctx, outcome);
        let outcome = self.tags.poll();
        self.after_tag(&ctx, outcome);
        // Before anything draws: a text box would take the pasted clipboard.
        self.clone.take_clipboard(&ctx);
        let outcome = self.clone.poll();
        self.after_clone_action(&ctx, outcome);
        self.select_head_initially(&ctx);
        let title = self.compute_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        ctx.input(|i| {
            let vp = i.viewport();
            if let Some(inner) = vp.inner_rect {
                self.geometry = Some(WindowGeometry {
                    size: [inner.width(), inner.height()],
                    pos: vp.outer_rect.map(|o| [o.min.x, o.min.y]),
                });
            }
        });

        bare::set_shown(&ctx, self.repo.as_ref().is_some_and(RepoView::is_bare));
        let mut actions = Vec::new();
        self.shortcuts(&ctx, &mut actions);

        let bar_frame = egui::Frame::NONE.fill(gitext_ui::palette().window_bg);
        Panel::top("menu_bar")
            .exact_size(metrics::MENU_BAR_HEIGHT)
            .frame(bar_frame)
            .show_separator_line(false)
            .show(ui, |ui| ui_chrome::menu_bar(ui, self, &mut actions));
        Panel::top("toolbar")
            .exact_size(metrics::TOOLBAR_HEIGHT)
            .frame(egui::Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| ui_chrome::toolbar(ui, self, &mut actions));
        egui::CentralPanel::default()
            .frame(widgets::content_frame())
            .show(ui, |ui| ui_chrome::content(ui, self, &mut actions));

        // A message box about a failed command lies over the branch dialog, which comes back
        // when it is closed.
        if self.dialog.is_some() {
            self.remotes.hidden();
            self.clone.hidden();
            self.tags.hidden();
            self.ops.hidden();
            self.manage.hidden();
            self.plugins.hidden();
            self.show_dialog(&ctx, &mut actions);
        } else {
            self.show_settings(&ctx);
            self.show_goto(&ctx);
            self.show_update(&ctx);
            self.show_repo_dialogs(&ctx);
            let outcome = self.branches.show(&ctx, self.repo.as_ref());
            self.after_branch_action(&ctx, outcome);
            let outcome = self.remotes.show(&ctx);
            self.after_remote_action(&ctx, outcome);
            let keep_open = self.remotes.prefs.keep_dialog_open;
            let outcome = self.ops.show(&ctx, keep_open, self.repo.as_ref());
            self.after_operation(&ctx, outcome);
            self.show_manage(&ctx);
            self.show_plugins(&ctx);
            self.show_github(&ctx);
            self.show_build_login(&ctx);
            self.show_filter_dialog(&ctx);
            let outcome = self.clone.show(&ctx, self.remotes.prefs.keep_dialog_open);
            self.after_clone_action(&ctx, outcome);
            let outcome = self.stash.show(&ctx);
            self.after_stash(&ctx, outcome);
            let keep_open = self.remotes.prefs.keep_dialog_open;
            let (outcome, keep) = self.tags.show(&ctx, self.repo.as_ref(), keep_open);
            if let Some(keep) = keep {
                self.remotes.set_keep_dialog_open(keep);
            }
            self.after_tag(&ctx, outcome);
            let outcome = self.reset.show(&ctx);
            if outcome.changed {
                if let Some(r) = &mut self.repo {
                    r.refresh_status();
                }
                self.windows.reload();
                ctx.request_repaint();
            }
            if let Some((title, text)) = outcome.message {
                self.dialog = Some(Dialog::Message {
                    title: title.to_owned(),
                    text,
                    icon: Icon::Warning,
                });
                ctx.request_repaint();
            }
        }
        self.apply(&ctx, actions);
        self.nav.note(self.repo.as_ref().and_then(|r| r.selected));
        let blocked = self.quit.is_asking()
            || self.ops.is_active()
            || self.manage.is_active()
            || self.plugins.is_active()
            || self.github.is_active()
            || self.builds.is_active()
            || self.settings.is_some();
        self.windows.set_blocked(&ctx, blocked);

        let submodule = self.repo.as_mut().and_then(|r| {
            let (path, select) = r.browse.diff.open_submodule.take()?;
            let work_tree = r.info.work_tree.as_deref()?.join(path);
            Some(submodule_ops::SubmoduleCommand::Open { work_tree, select })
        });
        if let Some(command) = submodule {
            self.apply(&ctx, vec![Action::Submodule(command)]);
        }
        if let Some(r) = &mut self.repo
            && let Some(mut request) = r.browse.open.take()
        {
            // The history and the blame of a file of the work tree or the index are those of the
            // checked-out commit (GE's `RevisionDiffControl` blames `CurrentCheckout`).
            let head = r.refs.as_ref().and_then(|refs| refs.head.id);
            if is_artificial(request.commit) {
                request.commit = head.unwrap_or(request.commit);
            }
            if !is_artificial(request.commit) {
                let config_dir = self.options.config_dir.clone();
                self.windows
                    .open(&ctx, &r.info, r.refs.clone(), request, config_dir);
            }
        }
        self.windows.show(&ctx);
    }

    fn show_dialog(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let close = match dialog {
            Dialog::Open(d) => match d.show(ctx) {
                OpenOutcome::Pending => false,
                OpenOutcome::Cancelled => true,
                OpenOutcome::Chosen(info) => {
                    actions.push(Action::OpenPath(info.root().to_owned()));
                    true
                }
            },
            Dialog::About => dialogs::about(ctx),
            Dialog::Message { title, text, icon } => dialogs::message(ctx, title, text, *icon),
        };
        if close {
            self.dialog = None;
        }
    }

    /// Persist the window geometry (called when the app exits).
    pub fn save_geometry(&self) {
        if let (Some(dir), Some(g)) = (&self.options.config_dir, &self.geometry) {
            g.save(dir);
        }
    }

    /// Whether the history is still loading.
    pub fn is_loading(&self) -> bool {
        self.repo
            .as_ref()
            .is_some_and(|r| r.state == LoadState::Loading)
    }
}

impl eframe::App for GitExtApp {
    /// Also while the window is not drawn.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.background_tick(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        GitExtApp::ui(self, ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.remotes.shutdown();
        self.ops.shutdown();
        self.clone.shutdown();
        self.tags.shutdown();
        self.manage.shutdown();
        self.plugins.shutdown();
        self.github.shutdown();
        self.windows.save_messages();
        self.windows.shutdown();
        self.save_geometry();
    }
}

/// Open the native window and run until it is closed.
pub fn run(options: AppOptions) -> eframe::Result {
    let (w, h) = metrics::BROWSE_WINDOW_SIZE;
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_app_id(APP_ID)
        .with_inner_size([w, h])
        .with_min_inner_size([480.0, 320.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(WINDOW_ICON) {
        viewport = viewport.with_icon(icon);
    }
    if let Some(g) = options.config_dir.as_ref().and_then(WindowGeometry::load) {
        viewport = viewport.with_inner_size(g.size);
        if let Some(pos) = g.pos {
            viewport = viewport.with_position(pos);
        }
    }
    let native = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let mut app = GitExtApp::with_options(options);
    app.appearance.read_ahead();
    eframe::run_native(
        APP_TITLE,
        native,
        Box::new(move |cc| {
            app.install_style(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gits_refusals_of_a_repository_are_explained() {
        let explain = |stderr: &str| {
            let refused = GitError::Failed {
                args: "rev-parse".into(),
                code: Some(128),
                stderr: stderr.into(),
            };
            describe_open_error(Path::new("/r"), &refused)
        };
        let owned = explain("fatal: detected dubious ownership in repository at '/r'");
        assert!(owned.contains("safe.directory setting"), "{owned}");
        let bare =
            explain("fatal: cannot use bare repository '/r' (safe.bareRepository is 'explicit')");
        assert!(bare.contains("safe.bareRepository all"), "{bare}");
        assert!(explain("fatal: other").starts_with("Cannot open /r: "));
    }
}
