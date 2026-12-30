//! "Create new repository" (GE's `FormInit`) and the name of a favourites category
//! (`FormDashboardCategoryTitle`).

use gitext_i18n::tr;
use std::path::{Path, PathBuf};

use egui::{Align, Context, Id, Key, Layout, Ui, vec2};
use gitext_git::RepositoryKind;
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, icons, widgets};

use crate::branch_dialogs::{
    combo_box, default_button_response, error_slot, focus_selected, group, labeled,
};
use crate::config::category_name;
use crate::dialogs::{self, FolderBrowser, Picked};

/// `FormInit.axaml`: `Width="542"`.
const INIT_WIDTH: f32 = 542.0;
const INIT_LABEL: f32 = 70.0;
const BROWSE_WIDTH: f32 = 94.0;
const FOLDERS_HEIGHT: f32 = 160.0;
const CATEGORY_WIDTH: f32 = 360.0;
const CATEGORY_LABEL: f32 = 100.0;

/// What a frame of a dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Open,
    Close,
    /// The default button.
    Accept,
}

fn answer(accept: bool, close: bool) -> Answer {
    if accept {
        Answer::Accept
    } else if close {
        Answer::Close
    } else {
        Answer::Open
    }
}

pub(crate) struct InitDialog {
    directory: String,
    history: Vec<String>,
    central: bool,
    browsing: bool,
    folders: FolderBrowser,
    /// Why it cannot be done there.
    pub(crate) error: Option<String>,
    /// The field has not had the keyboard yet.
    focus: bool,
}

impl InitDialog {
    pub(crate) fn new(directory: String, history: &[PathBuf]) -> Self {
        Self {
            directory,
            history: history.iter().map(|p| p.display().to_string()).collect(),
            central: false,
            browsing: false,
            folders: FolderBrowser::default(),
            error: None,
            focus: true,
        }
    }

    pub(crate) fn kind(&self) -> RepositoryKind {
        if self.central {
            RepositoryKind::Central
        } else {
            RepositoryKind::Personal
        }
    }

    /// The folder typed, or why it is none.
    pub(crate) fn directory(&self) -> Result<PathBuf, &'static str> {
        let typed = self.directory.trim();
        let path = Path::new(typed);
        if typed.is_empty() {
            Err(tr("Please choose a directory."))
        } else if !path.is_absolute() {
            Err(tr("Choose a directory by its full path."))
        } else if path.exists() && !path.is_dir() {
            Err(tr(
                "Cannot initialize a new repository on a file.\nPlease choose a directory.",
            ))
        } else {
            // Without a trailing slash.
            Ok(path.components().collect())
        }
    }

    /// Draw it. A dialog that is `covered` by a question takes no input.
    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> Answer {
        let title = tr("Create new repository");
        let (accept, close) = dialogs::dialog(ctx, "init_dialog", title, INIT_WIDTH, |ui| {
            if covered {
                ui.disable();
            }
            self.contents(ui)
        });
        if covered {
            Answer::Open
        } else {
            answer(accept, close)
        }
    }

    fn contents(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        let browse = labeled(ui, tr("Directory:"), INIT_LABEL, |ui, label| {
            let width =
                (ui.available_width() - BROWSE_WIDTH - ui.spacing().item_spacing.x).max(0.0);
            let field = combo_box(
                ui,
                &mut self.directory,
                "init_directory",
                tr("Directory history"),
                label,
                width,
                &self.history,
            );
            if field.changed() {
                self.error = None;
            }
            if std::mem::take(&mut self.focus) {
                focus_selected(ui, &field, &self.directory);
            }
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let image = icons::image(ui.ctx(), Icon::FileExplorer);
            let button = egui::Button::image_and_text(image, tr("Browse"));
            let size = vec2(BROWSE_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
            ui.add_sized(size, button).clicked()
        });
        self.browsing ^= browse;
        if self.browsing {
            ui.add_space(4.0);
            let start = if self.directory.starts_with('/') {
                self.directory.clone()
            } else {
                std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
            };
            match self
                .folders
                .show(ui, &start, "init_folders", FOLDERS_HEIGHT)
            {
                Some(Picked::Folder(chosen)) => {
                    self.directory = chosen;
                    self.error = None;
                }
                Some(Picked::Close) => self.browsing = false,
                None => {}
            }
        }
        group(ui, tr("Repository type"), |ui| {
            widgets::radio_value(ui, &mut self.central, false, tr("Personal repository"));
            widgets::radio_value(
                ui,
                &mut self.central,
                true,
                tr("Central repository, no working directory  (--bare --shared=all)"),
            );
        });
        ui.add_space(4.0);
        error_slot(ui, self.error.as_deref());
        let create = default_button_response(ui, None, tr("Create"), 100.0, true);
        dialogs::default_focus(ui, &create, "init_dialog");
        create.clicked() || enter
    }
}

pub(crate) struct CategoryDialog {
    name: String,
    /// The category that is renamed, if one is.
    pub(crate) rename: Option<String>,
    existing: Vec<String>,
    error: Option<&'static str>,
    focus: bool,
}

impl CategoryDialog {
    pub(crate) fn new(rename: Option<String>, existing: &[&str]) -> Self {
        Self {
            name: rename.clone().unwrap_or_default(),
            rename,
            existing: existing.iter().map(|c| (*c).to_owned()).collect(),
            error: None,
            focus: true,
        }
    }

    /// The name, as it is stored.
    pub(crate) fn name(&self) -> String {
        category_name(&self.name)
    }

    /// Whether the name can be taken; says why not.
    pub(crate) fn check(&mut self) -> bool {
        let name = self.name();
        self.error = if name.is_empty() {
            Some(tr("Category name is required"))
        } else if self.existing.contains(&name) && self.rename.as_ref() != Some(&name) {
            Some(tr("Category name already exists"))
        } else {
            None
        };
        self.error.is_none()
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Answer {
        let title = if self.rename.is_some() {
            tr("Rename category")
        } else {
            tr("Enter Caption")
        };
        let (accept, close) =
            dialogs::dialog(ctx, "category_dialog", title, CATEGORY_WIDTH, |ui| {
                let mut enter = false;
                labeled(ui, tr("Category name"), CATEGORY_LABEL, |ui, label| {
                    let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                    let text = widgets::text_box(&mut self.name).id(Id::unique("category_name"));
                    let field = ui.add_sized(size, text).labelled_by(label);
                    if field.changed() {
                        self.error = None;
                    }
                    if std::mem::take(&mut self.focus) {
                        focus_selected(ui, &field, &self.name);
                    }
                    enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                });
                error_slot(ui, self.error);
                // Renaming needs another name.
                let changed = self.rename.as_deref() != Some(&*self.name);
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                let row = vec2(ui.available_width(), size.y);
                let mut accept = enter && changed;
                let mut cancel = false;
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                    cancel = ui
                        .add(egui::Button::new(tr("Cancel")).min_size(size))
                        .clicked();
                    let ok = ui.add_enabled(changed, egui::Button::new(tr("OK")).min_size(size));
                    accept |= ok.clicked();
                });
                if cancel {
                    ui.close();
                }
                accept
            });
        answer(accept, close)
    }
}
