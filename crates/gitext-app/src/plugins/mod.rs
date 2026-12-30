//! The built-in plugins (GE's `src/plugins`). Rust cannot load .NET plugins, so they are part of
//! the program: [`PLUGINS`] is the whole list, and nothing is loaded at run time.
//!
//! A plugin is a module of this directory and an entry of [`PLUGINS`] with its [`PluginId`]:
//! its name and icon, what its menu entry does, and its page of the settings dialog. Settings are
//! a [`Prefs`] struct (a file of its own, the same for every repository) and a field of
//! [`PluginSettings`]; a window implements [`PluginWindow`]. A new one is also sorted in
//! [`PluginCommand::needs_work_tree`].

pub(crate) mod background_fetch;
mod create_local_branches;
mod delete_unused_branches;
mod find_large_files;
mod gource;
pub(crate) mod impact;
mod job;
mod line_count;
mod pie;
mod proxy_switcher;
mod release_notes;
pub(crate) mod statistics;

use gitext_i18n::tr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Context, Ui, ViewportId};
use gitext_git::GitRunner;
use gitext_ui::Icon;

use crate::config::{ConfigDir, Prefs};
use crate::desktop::Launch;
use crate::github::settings::{self as github, GitHubPrefs};
use crate::settings_ops::{cannot, store};
use crate::{Dialog, GitExtApp};

use background_fetch::{BackgroundFetch, FetchPrefs};
use delete_unused_branches::DeletePrefs;
use find_large_files::LargeFilesPrefs;
use gource::GourcePrefs;
use proxy_switcher::ProxyPrefs;
use statistics::StatisticsPrefs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginId {
    CreateLocalBranches,
    DeleteUnusedBranches,
    BackgroundFetch,
    ProxySwitcher,
    FindLargeFiles,
    Gource,
    Impact,
    ReleaseNotes,
    Statistics,
    GitHub,
}

/// One built-in plugin.
pub(crate) struct Plugin {
    pub(crate) id: PluginId,
    /// GE's name of it, in English: translated where it is shown.
    pub(crate) name: &'static str,
    pub(crate) icon: Icon,
    pub(crate) needs_repository: bool,
    /// What its entry of the Plugins menu does.
    run: fn(&mut GitExtApp, &Context),
    /// Its page of the settings dialog; returns whether Enter was pressed in a field.
    pub(crate) settings: fn(&mut Ui, &mut PluginSettings) -> bool,
}

/// Every plugin, by name as GE's menu and settings tree list them.
pub(crate) static PLUGINS: [Plugin; 10] = [
    Plugin {
        id: PluginId::CreateLocalBranches,
        name: "Create local tracking branches",
        icon: Icon::PluginCreateLocalBranches,
        needs_repository: true,
        run: create_local_branches::run,
        settings: create_local_branches::settings,
    },
    Plugin {
        id: PluginId::DeleteUnusedBranches,
        name: "Delete obsolete branches",
        icon: Icon::PluginDeleteBranches,
        needs_repository: true,
        run: delete_unused_branches::run,
        settings: delete_unused_branches::settings,
    },
    Plugin {
        id: PluginId::FindLargeFiles,
        name: "Find large files",
        icon: Icon::PluginFindLargeFiles,
        needs_repository: true,
        run: find_large_files::run,
        settings: find_large_files::settings,
    },
    Plugin {
        id: PluginId::GitHub,
        name: "GitHub",
        icon: Icon::Remote,
        needs_repository: false,
        run: GitExtApp::open_github_settings,
        settings: github::page,
    },
    Plugin {
        id: PluginId::Gource,
        name: "Gource",
        icon: Icon::PluginGource,
        needs_repository: true,
        run: gource::run,
        settings: gource::settings,
    },
    Plugin {
        id: PluginId::Impact,
        name: "Impact Graph",
        icon: Icon::PluginImpact,
        needs_repository: true,
        run: impact::run,
        settings: no_settings,
    },
    Plugin {
        id: PluginId::BackgroundFetch,
        name: "Periodic background fetch",
        icon: Icon::PluginBackgroundFetch,
        needs_repository: true,
        run: background_fetch::run,
        settings: background_fetch::settings,
    },
    Plugin {
        id: PluginId::ProxySwitcher,
        name: "Proxy Switcher",
        icon: Icon::PluginProxySwitcher,
        // git's global configuration needs none.
        needs_repository: false,
        run: proxy_switcher::run,
        settings: proxy_switcher::settings,
    },
    Plugin {
        id: PluginId::ReleaseNotes,
        name: "Release Notes Generator",
        icon: Icon::PluginReleaseNotes,
        needs_repository: true,
        run: release_notes::run,
        settings: no_settings,
    },
    Plugin {
        id: PluginId::Statistics,
        name: "Statistics",
        icon: Icon::PluginStatistics,
        needs_repository: true,
        run: statistics::run,
        settings: statistics::settings,
    },
];

/// The settings page of a plugin that has none.
fn no_settings(ui: &mut Ui, _: &mut PluginSettings) -> bool {
    ui.label(tr("This plugin has no settings."));
    false
}

impl PluginId {
    pub(crate) fn plugin(self) -> &'static Plugin {
        PLUGINS.iter().find(|p| p.id == self).unwrap_or(&PLUGINS[0])
    }
}

impl Plugin {
    /// Why the menu entry is greyed, apart from what a bare repository cannot do.
    pub(crate) fn unavailable(&self, has_repository: bool) -> Option<&'static str> {
        (self.needs_repository && !has_repository).then_some(tr("Open a repository first."))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PluginCommand {
    /// The plugin's entry of the menu.
    Run(PluginId),
    /// The settings dialog on a plugin's page, the first one with `None`.
    Settings(Option<PluginId>),
}

impl PluginCommand {
    /// Gource reads the history of a work tree; the other plugins work on refs, objects and
    /// configuration (see `bare`).
    pub(crate) fn needs_work_tree(self) -> bool {
        match self {
            Self::Run(PluginId::Gource) => true,
            Self::Run(
                PluginId::CreateLocalBranches
                | PluginId::DeleteUnusedBranches
                | PluginId::BackgroundFetch
                | PluginId::ProxySwitcher
                | PluginId::FindLargeFiles
                | PluginId::Impact
                | PluginId::ReleaseNotes
                | PluginId::Statistics
                | PluginId::GitHub,
            )
            | Self::Settings(_) => false,
        }
    }
}

/// The settings of all plugins.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PluginSettings {
    pub(crate) background_fetch: FetchPrefs,
    pub(crate) delete_branches: DeletePrefs,
    pub(crate) proxy: ProxyPrefs,
    pub(crate) large_files: LargeFilesPrefs,
    pub(crate) gource: GourcePrefs,
    pub(crate) statistics: StatisticsPrefs,
    pub(crate) github: GitHubPrefs,
}

impl PluginSettings {
    pub(crate) fn load(dir: Option<&ConfigDir>) -> Self {
        let mut settings = Self::default();
        if let Some(dir) = dir {
            settings.reload(dir, &mut Vec::new());
        }
        settings
    }

    /// Read the files again; what cannot be read stays and is said in `errors`.
    pub(crate) fn reload(&mut self, dir: &ConfigDir, errors: &mut Vec<String>) {
        fn read<T: Prefs>(dir: &ConfigDir, errors: &mut Vec<String>, into: &mut T) {
            match T::try_load(dir) {
                Ok(prefs) => *into = prefs,
                Err(e) => errors.push(cannot("read", dir, T::FILE, &e)),
            }
        }
        read(dir, errors, &mut self.background_fetch);
        read(dir, errors, &mut self.delete_branches);
        read(dir, errors, &mut self.proxy);
        read(dir, errors, &mut self.large_files);
        read(dir, errors, &mut self.gource);
        read(dir, errors, &mut self.statistics);
        read(dir, errors, &mut self.github);
    }

    /// Save what the settings dialog changed from `before` to `edit` and take it over; both
    /// then say what is saved.
    pub(crate) fn save(
        &mut self,
        dir: Option<&ConfigDir>,
        before: &mut Self,
        edit: &mut Self,
        errors: &mut Vec<String>,
    ) {
        fn one<T: Prefs>(
            dir: Option<&ConfigDir>,
            current: &mut T,
            before: &mut T,
            edit: &mut T,
            errors: &mut Vec<String>,
        ) {
            if before == edit {
                return;
            }
            match store(dir, current, before, edit) {
                Ok(saved) => {
                    *before = saved.clone();
                    *edit = saved.clone();
                    *current = saved;
                }
                Err(e) => errors.push(e),
            }
        }
        one(
            dir,
            &mut self.background_fetch,
            &mut before.background_fetch,
            &mut edit.background_fetch,
            errors,
        );
        one(
            dir,
            &mut self.delete_branches,
            &mut before.delete_branches,
            &mut edit.delete_branches,
            errors,
        );
        one(
            dir,
            &mut self.proxy,
            &mut before.proxy,
            &mut edit.proxy,
            errors,
        );
        one(
            dir,
            &mut self.large_files,
            &mut before.large_files,
            &mut edit.large_files,
            errors,
        );
        one(
            dir,
            &mut self.gource,
            &mut before.gource,
            &mut edit.gource,
            errors,
        );
        one(
            dir,
            &mut self.statistics,
            &mut before.statistics,
            &mut edit.statistics,
            errors,
        );
        one(
            dir,
            &mut self.github,
            &mut before.github,
            &mut edit.github,
            errors,
        );
    }
}

/// What a plugin's window asks the application for.
#[derive(Default)]
pub(crate) struct Outcome {
    /// It is done.
    pub(crate) close: bool,
    /// Refs changed: the history is read again.
    pub(crate) changed: bool,
    /// What to do once it is closed.
    pub(crate) then: Option<PluginCommand>,
    /// A program to start and leave running.
    pub(crate) launch: Option<Launch>,
}

/// The window of a plugin.
pub(crate) trait PluginWindow {
    /// Take over finished background work.
    fn poll(&mut self) -> Outcome {
        Outcome::default()
    }

    /// Draw it, with its questions. `keep_open`: the process window's "Keep dialog open".
    fn show(&mut self, ctx: &Context, keep_open: bool) -> Outcome;

    /// Whether git runs for it.
    fn is_busy(&self) -> bool {
        false
    }

    /// The output of its process window.
    fn log(&self) -> Option<&str> {
        None
    }

    /// What it says about the last thing it did.
    fn report(&self) -> Option<&str> {
        None
    }

    /// Something else lies over it.
    fn hidden(&mut self) {}
}

/// The repository a plugin works on and how its threads reach the window.
pub(crate) struct PluginTarget {
    pub(crate) runner: GitRunner,
    pub(crate) wake: Arc<dyn Fn() + Send + Sync>,
    pub(crate) askpass: Option<PathBuf>,
}

/// The plugins' part of the application.
pub(crate) struct Plugins {
    /// The settings in use.
    pub(crate) settings: PluginSettings,
    pub(crate) fetch: BackgroundFetch,
    /// The open window and the repository it is about.
    window: Option<(Option<PathBuf>, Box<dyn PluginWindow>)>,
    /// The program git and ssh ask for passwords; `None`: this program.
    pub(crate) askpass: Option<PathBuf>,
}

impl Plugins {
    pub(crate) fn new(dir: Option<&ConfigDir>) -> Self {
        Self {
            settings: PluginSettings::load(dir),
            fetch: BackgroundFetch::default(),
            window: None,
            askpass: None,
        }
    }

    /// Whether a plugin's window is open.
    pub(crate) fn is_active(&self) -> bool {
        self.window.is_some()
    }

    pub(crate) fn log(&self) -> Option<&str> {
        self.window.as_ref()?.1.log()
    }

    pub(crate) fn hidden(&mut self) {
        if let Some((_, window)) = &mut self.window {
            window.hidden();
        }
    }

    /// The application ends.
    pub(crate) fn shutdown(&mut self) {
        self.window = None;
        self.fetch.shutdown();
    }
}

impl GitExtApp {
    /// Whether git runs for the window of a plugin.
    pub fn is_plugin_busy(&self) -> bool {
        self.plugins.window.as_ref().is_some_and(|w| w.1.is_busy())
    }

    /// Whether a Statistics or Impact window still reads the repository.
    pub fn is_plugin_counting(&self) -> bool {
        self.windows.is_counting()
    }

    /// What the window of a plugin says about the last thing it did.
    pub fn plugin_report(&self) -> Option<&str> {
        self.plugins.window.as_ref()?.1.report()
    }

    /// The repository shown, for a plugin; the user's configuration alone without one.
    pub(crate) fn plugin_target(&self, ctx: &Context) -> PluginTarget {
        let mut runner = match &self.repo {
            Some(r) => r.info.runner(),
            None => GitRunner::new("/"),
        };
        for (key, value) in &self.options.git_env {
            runner = runner.with_env(key, value);
        }
        let wake = ctx.clone();
        PluginTarget {
            runner,
            wake: Arc::new(move || wake.request_repaint_of(ViewportId::ROOT)),
            askpass: self.plugins.askpass.clone(),
        }
    }

    pub(crate) fn open_plugin_window(&mut self, ctx: &Context, window: Box<dyn PluginWindow>) {
        let root = self.repo.as_ref().map(|r| r.info.root().to_owned());
        self.plugins.window = Some((root, window));
        ctx.request_repaint();
    }

    pub(crate) fn plugin_command(&mut self, ctx: &Context, command: PluginCommand) {
        if !self.free_to_manage() {
            return;
        }
        match command {
            PluginCommand::Run(id) => {
                let plugin = id.plugin();
                if plugin.unavailable(self.repo.is_some()).is_some() {
                    return;
                }
                // Another instance may have saved something else since.
                if let Some(dir) = self.options.config_dir.clone() {
                    let mut errors = Vec::new();
                    self.plugins.settings.reload(&dir, &mut errors);
                    if let Some(error) = errors.into_iter().next() {
                        self.dialog = Some(Dialog::Message {
                            title: tr(plugin.name).to_owned(),
                            text: error,
                            icon: Icon::Warning,
                        });
                        return;
                    }
                }
                (plugin.run)(self, ctx);
            }
            PluginCommand::Settings(id) => {
                self.open_plugin_settings(ctx, id.unwrap_or(PLUGINS[0].id));
            }
        }
    }

    /// Before anything draws: a window of another repository is closed, and what the open one
    /// ran is taken over.
    pub(crate) fn poll_plugins(&mut self, ctx: &Context) {
        let shown = self.repo.as_ref().map(|r| r.info.root());
        let Some((root, window)) = &mut self.plugins.window else {
            return;
        };
        if root.as_deref() != shown.map(Path::new) {
            self.plugins.window = None;
            return;
        }
        let outcome = window.poll();
        self.after_plugin(ctx, outcome);
    }

    pub(crate) fn show_plugins(&mut self, ctx: &Context) {
        let keep_open = self.remotes.prefs.keep_dialog_open;
        let Some((_, window)) = &mut self.plugins.window else {
            return;
        };
        let outcome = window.show(ctx, keep_open);
        self.after_plugin(ctx, outcome);
    }

    fn after_plugin(&mut self, ctx: &Context, outcome: Outcome) {
        if outcome.changed {
            if let Some(r) = &mut self.repo {
                r.reload_after_commit();
            }
            self.windows.reload();
            ctx.request_repaint();
        }
        if outcome.close {
            self.plugins.window = None;
            ctx.request_repaint();
        }
        if let Some(launch) = outcome.launch {
            self.start_program(ctx, &launch);
        }
        if let Some(command) = outcome.then {
            self.plugin_command(ctx, command);
        }
    }
}

/// A text box for a number; anything but digits is left out. Returns whether Enter was pressed.
fn number(ui: &mut Ui, value: &mut u32, label: egui::Id) -> bool {
    let mut text = value.to_string();
    let size = egui::vec2(90.0, gitext_ui::theme::metrics::TEXT_BOX_HEIGHT);
    let field = ui
        .add_sized(size, gitext_ui::widgets::text_box(&mut text))
        .labelled_by(label);
    if field.changed() {
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        *value = match digits.parse() {
            Ok(number) => number,
            Err(_) if digits.is_empty() => 0,
            Err(_) => u32::MAX,
        };
    }
    field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// The arguments of a command line as typed in a field: split at blanks, `"` and `'` hold one
/// together, a backslash takes the next quote, blank or backslash as it is. No shell reads it.
fn arguments(line: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut current: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quote != Some('\'') => {
                let escaped = chars
                    .next_if(|&next| matches!(next, '"' | '\'' | '\\') || next.is_whitespace());
                current.get_or_insert_default().push(escaped.unwrap_or(c));
            }
            '"' | '\'' if quote.is_none() => {
                quote = Some(c);
                current.get_or_insert_default();
            }
            c if quote == Some(c) => quote = None,
            c if c.is_whitespace() && quote.is_none() => all.extend(current.take()),
            c => current.get_or_insert_default().push(c),
        }
    }
    all.extend(current);
    all
}

/// `number` with a comma every three digits, as .NET's `N0` format writes it.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() * 4 / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_is_split_at_blanks_outside_quotes() {
        let line = r#"  --pretty="format:%h@%s %b"  --x 'a "b" c' d\ e "" C:\dir \"q "#;
        let expected = [
            "--pretty=format:%h@%s %b",
            "--x",
            r#"a "b" c"#,
            "d e",
            "",
            r"C:\dir",
            "\"q",
        ];
        assert_eq!(arguments(line), expected);
        assert!(arguments("   ").is_empty());
    }

    #[test]
    fn numbers_are_grouped_by_thousands() {
        for (number, text) in [
            (0, "0"),
            (7, "7"),
            (999, "999"),
            (1000, "1,000"),
            (12345, "12,345"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(grouped(number), text);
        }
    }
}
