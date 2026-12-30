//! What ties the settings dialog into the application: the settings it opens with, saving them
//! and taking them over in the open windows.

use egui::Context;
use gitext_git::GitRunner;
use gitext_i18n::trf;

use crate::GitExtApp;
use crate::build_server::page::{BuildPage, Target};
use crate::config::{
    CheckoutPrefs, ClonePrefs, CommitPrefs, ConfigDir, GridPrefs, LayoutPrefs, Prefs, RemotePrefs,
    ShellPrefs, StashPrefs, ThemeChoice,
};
use crate::language::{self, LanguageChoice};
use crate::op_prefs::OperationPrefs;
use crate::plugins::PluginId;
use crate::settings_dialog::{Answer, AppSettings, GitPage, SettingsDialog};
use crate::submodule_ops::SubmodulePrefs;

/// Save what changed from `before` to `after`, and say what the settings are now. `current` is
/// what the application holds.
pub(crate) fn store<T: Prefs>(
    dir: Option<&ConfigDir>,
    current: &T,
    before: &T,
    after: &T,
) -> Result<T, String> {
    let Some(dir) = dir else {
        return Ok(current.merged(before, after));
    };
    after
        .save(dir, before)
        .and_then(|()| T::try_load(dir))
        .map_err(|e| cannot("save", dir, T::FILE, &e))
}

pub(crate) fn cannot(what: &str, dir: &ConfigDir, file: &str, error: &std::io::Error) -> String {
    let path = dir.path().join(file);
    trf("Cannot {0} {1}: {2}", &[&what, &path.display(), &error])
}

impl GitExtApp {
    /// Show the settings dialog, unless something else is in progress.
    pub(crate) fn open_settings(&mut self, ctx: &Context) {
        if self.settings.is_some() || !self.free_to_manage() {
            return;
        }
        let mut errors = self.reload_settings(ctx);
        // Outside a repository, the system's and the user's configuration are what is left.
        let mut runner = match &self.repo {
            Some(r) => r.info.runner(),
            None => GitRunner::new("/"),
        };
        for (key, value) in &self.options.git_env {
            runner = runner.with_env(key, value);
        }
        let (git, error) = GitPage::new(runner, self.repo.is_some());
        errors.extend(error);
        let build = BuildPage::new(self.build_target()).unwrap_or_else(|(page, error)| {
            errors.push(error);
            *page
        });
        let mut dialog = SettingsDialog::new(self.settings_in_use(), git, build);
        dialog.error = (!errors.is_empty()).then(|| errors.join("\n\n"));
        self.settings = Some(Box::new(dialog));
        // The Appearance page asks which languages' own names can be drawn.
        gitext_ui::fonts::list_ahead(ctx);
        ctx.request_repaint();
    }

    /// The settings dialog on the page of a plugin.
    pub(crate) fn open_plugin_settings(&mut self, ctx: &Context, id: PluginId) {
        self.open_settings(ctx);
        if let Some(dialog) = &mut self.settings {
            dialog.show_plugin(id);
        }
    }

    /// The repository the build server page is about.
    fn build_target(&self) -> Option<Target> {
        let info = &self.repo.as_ref()?.info;
        Some(Target {
            common_dir: info.common_dir.clone(),
            work_tree: info.work_tree.clone(),
            folder: info
                .root()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            config: self.options.config_dir.clone()?,
            git: self.build_git(),
        })
    }

    fn settings_in_use(&self) -> AppSettings {
        AppSettings {
            theme: self.appearance.choice(),
            language: self.language,
            checkout: self.branches.prefs(),
            stash: self.stash.prefs(),
            grid: self.grid_prefs,
            remote: self.remotes.prefs,
            clone: self.clone.prefs().clone(),
            operations: self.ops.prefs(),
            // The commit windows hold these; the file is what counts.
            commit: self
                .options
                .config_dir
                .as_ref()
                .map_or_else(CommitPrefs::default, CommitPrefs::load),
            shell: self.external.prefs().clone(),
            // Read from its file whenever it is wanted.
            submodules: self.manage.submodules.prefs(),
            plugins: self.plugins.settings.clone(),
        }
    }

    /// Read the settings files again: another instance may have written them. Returns why some
    /// of them cannot be read.
    fn reload_settings(&mut self, ctx: &Context) -> Vec<String> {
        let mut errors = Vec::new();
        let Some(dir) = self.options.config_dir.clone() else {
            return errors;
        };
        fn read<T: Prefs>(dir: &ConfigDir, errors: &mut Vec<String>, take: impl FnOnce(T)) {
            match T::try_load(dir) {
                Ok(prefs) => take(prefs),
                Err(e) => errors.push(cannot("read", dir, T::FILE, &e)),
            }
        }
        let errors_of = &mut errors;
        read(&dir, errors_of, |p: ThemeChoice| {
            self.appearance.set(ctx, p)
        });
        read(&dir, errors_of, |p: LanguageChoice| {
            self.take_language(ctx, p)
        });
        read(&dir, errors_of, |p: CheckoutPrefs| {
            self.branches.set_prefs(p)
        });
        read(&dir, errors_of, |p: StashPrefs| self.stash.set_prefs(p));
        read(&dir, errors_of, |p: GridPrefs| self.take_grid_prefs(p));
        read(&dir, errors_of, |p: LayoutPrefs| self.take_layout(p));
        read(&dir, errors_of, |p: RemotePrefs| self.remotes.prefs = p);
        read(&dir, errors_of, |p: ClonePrefs| self.clone.set_prefs(p));
        read(&dir, errors_of, |p: OperationPrefs| self.ops.set_prefs(p));
        read(&dir, errors_of, |_: CommitPrefs| {});
        read(&dir, errors_of, |p: ShellPrefs| self.external.set_prefs(p));
        read(&dir, errors_of, |_: SubmodulePrefs| {});
        self.plugins.settings.reload(&dir, errors_of);
        errors
    }

    fn take_language(&mut self, ctx: &Context, choice: LanguageChoice) {
        if choice != self.language {
            self.language = choice;
            language::apply(ctx, choice.0);
        }
    }

    pub(crate) fn take_grid_prefs(&mut self, prefs: GridPrefs) {
        self.grid_prefs = prefs;
        self.grid.view = prefs;
        if let Some(r) = &mut self.repo {
            r.set_show_artificial(prefs.show_artificial_commits);
            r.set_list_view(prefs.sort, prefs.show_stashes);
        }
    }

    /// Draw the dialog and do what it asks for.
    pub(crate) fn show_settings(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.settings.take() else {
            return;
        };
        match dialog.show(ctx) {
            Answer::Open => self.settings = Some(dialog),
            Answer::Cancel => ctx.request_repaint(),
            Answer::Apply { close } => {
                self.save_settings(ctx, &mut dialog);
                // What failed stays in the dialog.
                if !close || dialog.error.is_some() {
                    self.settings = Some(dialog);
                }
                ctx.request_repaint();
            }
        }
    }

    /// Save what the dialog changed and take it over. Its `error` says what could not be saved.
    fn save_settings(&mut self, ctx: &Context, dialog: &mut SettingsDialog) {
        let dir = self.options.config_dir.clone();
        let current = self.settings_in_use();
        let mut errors = Vec::new();
        macro_rules! save {
            ($field:ident, $take:expr) => {
                let (before, after) = (&dialog.before.$field, &dialog.edit.$field);
                if before != after {
                    match store(dir.as_ref(), &current.$field, before, after) {
                        Ok(saved) => {
                            dialog.before.$field = saved.clone();
                            dialog.edit.$field = saved.clone();
                            #[allow(clippy::redundant_closure_call)]
                            ($take)(saved);
                        }
                        Err(e) => errors.push(e),
                    }
                }
            };
        }
        save!(theme, |p| self.appearance.set(ctx, p));
        save!(language, |p| self.take_language(ctx, p));
        save!(checkout, |p| self.branches.set_prefs(p));
        save!(stash, |p| self.stash.set_prefs(p));
        save!(grid, |p| self.take_grid_prefs(p));
        save!(remote, |p| self.remotes.prefs = p);
        save!(clone, |p| self.clone.set_prefs(p));
        save!(operations, |p| self.ops.set_prefs(p));
        save!(commit, |_| {});
        save!(shell, |p| self.external.set_prefs(p));
        save!(submodules, |_| {});
        self.plugins.settings.save(
            dir.as_ref(),
            &mut dialog.before.plugins,
            &mut dialog.edit.plugins,
            &mut errors,
        );
        self.windows.reload_prefs(ctx);

        let (written, result) = dialog.git.save();
        errors.extend(result.err());
        if written {
            // What git says about the files may have changed with it.
            if let Some(r) = &mut self.repo {
                r.refresh_status();
            }
            self.windows.reload();
        }
        match dialog.build.save(ctx) {
            Ok(Some(saved)) => {
                errors.extend(saved.warning.clone());
                self.build_settings_saved(ctx, saved);
            }
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
        dialog.error = (!errors.is_empty()).then(|| errors.join("\n\n"));
    }
}
