//! Creating repositories and keeping the lists of them: the favourites by category, the entries
//! of the lists that are no repository any more, and the questions about all that.

use gitext_i18n::{tr, trf};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::Context;
use gitext_git::{GitRunner, InitResult, InitTarget, init_repository, inspect_init_target};
use gitext_ui::Icon;

use crate::config::{ClonePrefs, ConfigDir, Favourites, Prefs};
use crate::repo_dialogs::{Answer, CategoryDialog, InitDialog};
use crate::{Action, Dialog, GitExtApp, dialogs};

/// What is asked for.
#[derive(Clone, Debug)]
pub(crate) enum RepoCommand {
    /// The "Create new repository" dialog.
    Create,
    /// Open an entry of the recent or the favourite repositories. One that is no repository any
    /// more is asked about.
    Open(PathBuf),
    /// Put a repository into a category; `None` makes it no favourite.
    Assign(PathBuf, Option<String>),
    /// Ask for the name of a new category for it.
    NewCategory(PathBuf),
    RenameCategory(String),
    DeleteCategory(String),
    /// Ask whether to forget the recent repositories.
    ClearRecent,
    RemoveRecent(PathBuf),
    /// Remove every entry that is no repository from both lists.
    RemoveMissing,
    /// Read the lists again and look anew which of them are there.
    Reload,
}

/// Whether `path` is a repository (GE's `GitModule.IsValidGitWorkingDir`).
fn is_repository(path: &Path) -> bool {
    let dot_git = path.join(".git");
    dot_git.is_file()
        || dot_git.join("HEAD").is_file()
        || ["info", "objects", "refs"]
            .iter()
            .all(|name| path.join(name).is_dir())
}

/// What is being asked.
enum Pending {
    Create(Box<InitDialog>),
    /// Whether to create a repository in this one.
    Inside(Box<InitDialog>, PathBuf),
    /// The category of a repository, or a new name for one.
    Category(Box<CategoryDialog>, Option<PathBuf>),
    Delete(String),
    ClearRecent,
    /// This entry is no repository.
    Invalid(PathBuf),
}

#[derive(Default)]
pub(crate) struct RepoOps {
    pub(crate) favourites: Favourites,
    pending: Option<Pending>,
    /// Which of the listed folders were repositories when they were first shown.
    checked: RefCell<HashMap<PathBuf, bool>>,
}

impl RepoOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        Self {
            favourites: Favourites::load(config_dir),
            ..Self::default()
        }
    }

    /// Whether a dialog or a question is up.
    pub(crate) fn is_active(&self) -> bool {
        self.pending.is_some()
    }

    /// Whether the listed folder is a repository. Looked up once, until [`RepoOps::forget`].
    pub(crate) fn is_there(&self, path: &Path) -> bool {
        let mut checked = self.checked.borrow_mut();
        if let Some(&there) = checked.get(path) {
            return there;
        }
        let there = is_repository(path);
        checked.insert(path.to_owned(), there);
        there
    }

    /// Look again which folders are there.
    pub(crate) fn forget(&mut self) {
        self.checked.get_mut().clear();
    }
}

impl GitExtApp {
    /// Read both lists again: another instance may have written them.
    pub(crate) fn reload_lists(&mut self) {
        self.recent.reload();
        self.repo_ops.favourites.reload();
        self.repo_ops.forget();
    }

    /// The recent and favourite repositories that are no repository, each once.
    pub(crate) fn missing_repositories(&self) -> Vec<&Path> {
        let favourites = self.repo_ops.favourites.entries().iter();
        let recent = self.recent.paths().iter().map(PathBuf::as_path);
        let mut missing: Vec<&Path> = recent
            .chain(favourites.map(|f| f.path.as_path()))
            .filter(|path| !self.repo_ops.is_there(path))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        missing
    }

    fn git_for_init(&self) -> GitRunner {
        let mut runner = GitRunner::new("/");
        for (key, value) in &self.options.git_env {
            runner = runner.with_env(key, value);
        }
        runner
    }

    pub(crate) fn repo_command(&mut self, ctx: &Context, command: RepoCommand) {
        ctx.request_repaint();
        match command {
            RepoCommand::Create => {
                if !self.free_to_manage() {
                    return;
                }
                // Never a folder nobody chose: Enter would make a repository of it.
                let prefs = self.options.config_dir.as_ref().map(ClonePrefs::load);
                let mut start = prefs.and_then(|p| p.destination).unwrap_or_default();
                if !start.is_empty() && !start.ends_with('/') {
                    start.push('/');
                }
                let dialog = InitDialog::new(start, self.recent.paths());
                self.repo_ops.pending = Some(Pending::Create(Box::new(dialog)));
            }
            RepoCommand::Open(path) => {
                // Looked at anew: it may have been removed or restored meanwhile.
                self.repo_ops.forget();
                if self.repo_ops.is_there(&path) {
                    self.apply(ctx, vec![Action::OpenPath(path)]);
                } else if self.free_to_manage() {
                    self.repo_ops.pending = Some(Pending::Invalid(path));
                }
            }
            RepoCommand::Assign(path, category) => {
                self.repo_ops.favourites.assign(&path, category.as_deref());
            }
            RepoCommand::NewCategory(path) => {
                let dialog = CategoryDialog::new(None, &self.repo_ops.favourites.categories());
                self.repo_ops.pending = Some(Pending::Category(Box::new(dialog), Some(path)));
            }
            RepoCommand::RenameCategory(category) => {
                let categories = self.repo_ops.favourites.categories();
                let dialog = CategoryDialog::new(Some(category), &categories);
                self.repo_ops.pending = Some(Pending::Category(Box::new(dialog), None));
            }
            RepoCommand::DeleteCategory(category) => {
                self.repo_ops.pending = Some(Pending::Delete(category));
            }
            RepoCommand::ClearRecent => self.repo_ops.pending = Some(Pending::ClearRecent),
            RepoCommand::RemoveRecent(path) => self.recent.retain(|p| p != path),
            RepoCommand::RemoveMissing => self.remove_missing(),
            RepoCommand::Reload => self.reload_lists(),
        }
    }

    fn remove_missing(&mut self) {
        self.repo_ops.forget();
        self.recent.retain(is_repository);
        self.repo_ops.favourites.retain(is_repository);
    }

    /// Draw the dialog or question about repositories and do what was answered.
    pub(crate) fn show_repo_dialogs(&mut self, ctx: &Context) {
        let Some(pending) = self.repo_ops.pending.take() else {
            return;
        };
        self.repo_ops.pending = self.show_pending(ctx, pending);
        if self.repo_ops.pending.is_none() {
            ctx.request_repaint();
        }
    }

    /// What is still up afterwards.
    fn show_pending(&mut self, ctx: &Context, pending: Pending) -> Option<Pending> {
        const UNDONE: &str = "The action cannot be undone.";
        match pending {
            Pending::Create(mut dialog) => match dialog.show(ctx, false) {
                Answer::Open => Some(Pending::Create(dialog)),
                Answer::Close => None,
                Answer::Accept => self.check_and_create(ctx, dialog),
            },
            Pending::Inside(mut dialog, outer) => {
                dialog.show(ctx, true);
                let text = trf(
                    "The folder lies in the repository\n{0}\n\nCreate a new repository inside \
                     it?",
                    &[&outer.display()],
                );
                let title = tr("Create new repository");
                let buttons = [(tr("Yes"), true), (tr("No"), true)];
                match dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1) {
                    None => Some(Pending::Inside(dialog, outer)),
                    Some(Some(0)) => {
                        self.create(ctx, &dialog);
                        None
                    }
                    Some(_) => Some(Pending::Create(dialog)),
                }
            }
            Pending::Category(mut dialog, path) => match dialog.show(ctx) {
                Answer::Open => Some(Pending::Category(dialog, path)),
                Answer::Close => None,
                Answer::Accept if !dialog.check() => Some(Pending::Category(dialog, path)),
                Answer::Accept => {
                    let name = dialog.name();
                    let favourites = &mut self.repo_ops.favourites;
                    match (&dialog.rename, path) {
                        (Some(old), _) => favourites.rename_category(old, Some(&name)),
                        (None, Some(path)) => favourites.assign(&path, Some(&name)),
                        (None, None) => {}
                    }
                    None
                }
            },
            Pending::Delete(category) => {
                let count = self.repo_ops.favourites.of(&category).count();
                let text = trf(
                    "Do you want to delete category \"{0}\" with {1} \
                     repositories?\n\n{2}",
                    &[&category, &count, &tr(UNDONE)],
                );
                let buttons = [(tr("Yes"), true), (tr("No"), true)];
                let title = tr("Delete Category");
                match dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1) {
                    None => Some(Pending::Delete(category)),
                    Some(answer) => {
                        if answer == Some(0) {
                            self.repo_ops.favourites.rename_category(&category, None);
                        }
                        None
                    }
                }
            }
            Pending::ClearRecent => {
                let text = trf(
                    "Do you want to clear the list of recent repositories?\n\n{0}",
                    &[&tr(UNDONE)],
                );
                let buttons = [(tr("Yes"), true), (tr("No"), true)];
                let title = tr("Clear recent repositories");
                match dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1) {
                    None => Some(Pending::ClearRecent),
                    Some(answer) => {
                        if answer == Some(0) {
                            self.recent.clear();
                        }
                        None
                    }
                }
            }
            Pending::Invalid(path) => self.ask_about_missing(ctx, path),
        }
    }

    /// GE's `InvalidRepositoryRemover`.
    fn ask_about_missing(&mut self, ctx: &Context, path: PathBuf) -> Option<Pending> {
        let count = self.missing_repositories().len();
        let text = format!(
            "{}

{}",
            tr("The selected item is not a valid git repository."),
            path.display()
        );
        let all = trf("Remove all {0} invalid repositories", &[&count]);
        let mut buttons = vec![(tr("Remove the selected invalid repository"), true)];
        if count > 1 {
            buttons.push((&all, true));
        }
        buttons.push((tr("Cancel"), true));
        let cancel = buttons.len() - 1;
        match dialogs::choose(
            ctx,
            tr("Open"),
            &text,
            Icon::Warning,
            None,
            &buttons,
            cancel,
        ) {
            None => Some(Pending::Invalid(path)),
            Some(Some(0)) => {
                self.recent.retain(|p| p != path);
                self.repo_ops.favourites.assign(&path, None);
                None
            }
            Some(Some(1)) if count > 1 => {
                self.remove_missing();
                None
            }
            Some(_) => None,
        }
    }

    /// The Create button: say what is in the way before anything happens.
    fn check_and_create(&mut self, ctx: &Context, mut dialog: Box<InitDialog>) -> Option<Pending> {
        let inspected = dialog
            .directory()
            .map_err(str::to_owned)
            .and_then(|directory| {
                inspect_init_target(&self.git_for_init(), &directory)
                    .map_err(|e| dialogs::sentence(&e.to_string()))
            });
        match inspected {
            Err(error) => dialog.error = Some(error),
            Ok(InitTarget::AlreadyRepository { bare }) => {
                let kind = if bare { tr("a bare") } else { "a" };
                dialog.error = Some(trf("This folder already is {0} git repository.", &[&kind]));
            }
            Ok(InitTarget::Free {
                inside: Some(outer),
            }) => {
                return Some(Pending::Inside(dialog, outer));
            }
            Ok(InitTarget::Free { inside: None }) => {
                self.create(ctx, &dialog);
                return None;
            }
        }
        Some(Pending::Create(dialog))
    }

    /// Create the repository, open it (which makes it a recent one) and say what git said.
    fn create(&mut self, ctx: &Context, dialog: &InitDialog) {
        let title = tr("Create new repository");
        let created = dialog
            .directory()
            .map_err(str::to_owned)
            .and_then(|directory| {
                init_repository(&self.git_for_init(), &directory, dialog.kind())
                    .map(|result| (directory, result))
                    .map_err(|e| dialogs::sentence(&e.to_string()))
            });
        let (text, icon) = match created {
            Ok((directory, InitResult::Created { output, .. })) => {
                self.apply(ctx, vec![Action::OpenPath(directory)]);
                (output, Icon::Information)
            }
            Ok((_, InitResult::AlreadyRepository { .. })) => (
                tr("This folder already is a git repository.").to_owned(),
                Icon::Warning,
            ),
            Err(error) => (error, Icon::Warning),
        };
        // Why it cannot be opened comes before.
        if self.dialog.is_none() {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_is_told_from_any_folder() {
        let dir = std::env::temp_dir().join(format!("gitextrust-valid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let make = |name: &str| std::fs::create_dir_all(dir.join(name)).unwrap();
        let file = |name: &str| std::fs::write(dir.join(name), "x").unwrap();
        make("plain/.git");
        make("tree/.git");
        file("tree/.git/HEAD");
        make("linked");
        file("linked/.git");
        for name in ["bare/info", "bare/objects", "bare/refs", "half/objects"] {
            make(name);
        }
        for (name, expected) in [
            ("plain", false),
            ("tree", true),
            ("linked", true),
            ("bare", true),
            ("half", false),
            ("gone", false),
        ] {
            assert_eq!(is_repository(&dir.join(name)), expected, "{name}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
