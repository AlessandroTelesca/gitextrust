//! "Create a new worktree" and "Existing worktrees" (GE's `FormCreateWorktree` and
//! `FormManageWorktree`): what they show and what is typed into them.
//! [`crate::worktree_ops`] runs git.

use gitext_i18n::{tr, trf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use egui::{Context, Key, Modifiers, Ui, vec2};
use gitext_git::{Worktree, WorktreeTarget, suggested_worktree_path};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{
    combo_box, default_button, error_slot, focus_selected, group, labeled,
};
use crate::dialogs::{self, FolderBrowser, Picked};
use crate::remotes_dialog::{list_frame, list_row};

const CREATE_WIDTH: f32 = 608.0;
const MANAGE_WIDTH: f32 = 860.0;
const LIST_HEIGHT: f32 = 180.0;
const LABEL_WIDTH: f32 = 160.0;
const BROWSE_WIDTH: f32 = 80.0;

/// What the create dialog needs of the repository.
pub(crate) struct CreateData {
    pub(crate) worktrees: Vec<Worktree>,
    /// Local branches.
    pub(crate) branches: Vec<String>,
}

/// What the create dialog asks of its owner.
pub(crate) enum CreateRequest {
    Create {
        directory: PathBuf,
        target: WorktreeTarget,
    },
    Close,
}

pub(crate) struct CreateDialog {
    /// The main work tree, whose name the proposed directory begins with.
    main: PathBuf,
    /// The open work tree, where a relative directory starts.
    here: PathBuf,
    /// All local branches, and those to choose from: not the checked-out one.
    all: Vec<String>,
    choices: Vec<String>,
    /// Branches other work trees have checked out.
    taken: HashMap<String, PathBuf>,
    new_branch: bool,
    branch: String,
    name: String,
    directory: String,
    /// The directory was typed: no more proposals.
    edited: bool,
    browsing: bool,
    /// The first field has yet to take the keyboard.
    focus: bool,
    folders: FolderBrowser,
}

impl CreateDialog {
    pub(crate) fn new(data: CreateData, here: &Path) -> Self {
        let main = data
            .worktrees
            .first()
            .map_or_else(|| here.to_owned(), |w| w.path.clone());
        let current = data
            .worktrees
            .iter()
            .find(|w| w.current)
            .and_then(|w| w.branch.clone());
        let taken: HashMap<String, PathBuf> = data
            .worktrees
            .iter()
            .filter_map(|w| Some((w.branch.clone()?, w.path.clone())))
            .collect();
        let choices: Vec<String> = data
            .branches
            .iter()
            .filter(|b| Some(*b) != current.as_ref())
            .cloned()
            .collect();
        let branch = choices
            .iter()
            .find(|b| !taken.contains_key(*b))
            .or_else(|| choices.first())
            .cloned()
            .unwrap_or_default();
        let mut dialog = Self {
            main,
            here: here.to_owned(),
            new_branch: choices.is_empty(),
            all: data.branches,
            choices,
            taken,
            branch,
            name: String::new(),
            directory: String::new(),
            edited: false,
            browsing: false,
            focus: true,
            folders: FolderBrowser::default(),
        };
        dialog.propose();
        dialog
    }

    fn chosen(&self) -> &str {
        if self.new_branch {
            self.name.trim()
        } else {
            self.branch.trim()
        }
    }

    fn propose(&mut self) {
        if !self.edited {
            let path = suggested_worktree_path(&self.main, self.chosen());
            self.directory = path.display().to_string();
        }
    }

    /// What is wrong with the branch.
    fn branch_problem(&self) -> Option<String> {
        let chosen = self.chosen();
        if self.new_branch {
            self.all
                .iter()
                .any(|b| b == chosen)
                .then(|| trf("A branch named '{0}' already exists.", &[&chosen]))
        } else if !self.choices.iter().any(|b| b == chosen) {
            Some(tr("Choose a local branch that is not checked out here.").to_owned())
        } else {
            self.taken.get(chosen).map(|path| {
                trf(
                    "'{0}' is already checked out in {1}.",
                    &[&chosen, &path.display()],
                )
            })
        }
    }

    fn directory_problem(&self) -> Option<&'static str> {
        let typed = self.directory.trim();
        if typed.is_empty() {
            return None;
        }
        let path = self.here.join(typed);
        match std::fs::read_dir(&path) {
            Ok(mut entries) => entries
                .next()
                .is_some()
                .then_some(tr("The directory is not empty.")),
            Err(_) if path.symlink_metadata().is_ok() => {
                Some(tr("Something of that name is there."))
            }
            Err(_) => None,
        }
    }

    fn request(&self) -> CreateRequest {
        let target = if self.new_branch {
            WorktreeTarget::NewBranch {
                name: self.name.trim().to_owned(),
                start: String::new(),
            }
        } else {
            WorktreeTarget::Branch(self.branch.trim().to_owned())
        };
        CreateRequest::Create {
            directory: self.here.join(self.directory.trim()),
            target,
        }
    }

    /// Draw the dialog. `busy`: the worktree is being made.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        busy: bool,
        covered: bool,
    ) -> Option<CreateRequest> {
        let mut request = None;
        let ((), close) = dialogs::dialog(
            ctx,
            "create_worktree_dialog",
            tr("Create a new worktree"),
            CREATE_WIDTH,
            |ui| {
                if covered || busy {
                    ui.disable();
                }
                // Enter is the default button, unless a focused widget takes it itself.
                let pressed =
                    dialogs::nothing_focused(ui) && ui.input(|i| i.key_pressed(Key::Enter));
                let enter = self.fields(ui) || pressed;
                let problem = self
                    .branch_problem()
                    .filter(|_| !self.chosen().is_empty())
                    .or_else(|| self.directory_problem().map(str::to_owned));
                let ready = problem.is_none()
                    && !self.chosen().is_empty()
                    && !self.directory.trim().is_empty();
                error_slot(ui, problem.as_deref());
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("Creating the worktree…"));
                    });
                }
                let text = tr("Create the new worktree");
                if default_button(ui, Some(Icon::Worktree), text, 200.0, ready) || (enter && ready)
                {
                    request = Some(self.request());
                }
            },
        );
        if close && !busy && !covered {
            request = Some(CreateRequest::Close);
        }
        request
    }

    /// The fields; `true` if Enter was pressed in one.
    fn fields(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        let entered = |ui: &Ui, field: &egui::Response| {
            field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        };
        let before = (self.new_branch, self.chosen().to_owned());
        group(ui, tr("What to checkout:"), |ui| {
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(230.0, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(230.0);
                        let radio = egui::RadioButton::new(
                            !self.new_branch,
                            tr("Checkout an existing branch:"),
                        );
                        widgets::with_toggle_border(ui, |ui| {
                            ui.add_enabled(!self.choices.is_empty(), radio)
                        })
                    })
                    .inner;
                if radio.clicked() {
                    self.new_branch = false;
                }
                ui.add_enabled_ui(!self.new_branch, |ui| {
                    let width = ui.available_width();
                    let field = combo_box(
                        ui,
                        &mut self.branch,
                        "worktree_branch",
                        tr("Branches"),
                        radio.id,
                        width,
                        &self.choices,
                    );
                    if self.focus && !self.new_branch && !ui.is_sizing_pass() && ui.is_enabled() {
                        focus_selected(ui, &field, &self.branch);
                        self.focus = false;
                    }
                    enter |= entered(ui, &field);
                });
            });
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(230.0, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(230.0);
                        widgets::radio(ui, self.new_branch, tr("Create a new branch:"))
                    })
                    .inner
                    .on_hover_text(tr("From the current commit"));
                if radio.clicked() {
                    self.new_branch = true;
                }
                ui.add_enabled_ui(self.new_branch, |ui| {
                    let width = ui.available_width();
                    let field = ui
                        .add_sized(
                            vec2(width, metrics::TEXT_BOX_HEIGHT),
                            widgets::text_box(&mut self.name)
                                .id(egui::Id::unique("worktree_new_branch")),
                        )
                        .labelled_by(radio.id);
                    if self.focus && self.new_branch && !ui.is_sizing_pass() && ui.is_enabled() {
                        field.request_focus();
                        self.focus = false;
                    }
                    enter |= entered(ui, &field);
                });
            });
        });
        if before != (self.new_branch, self.chosen().to_owned()) {
            self.propose();
        }
        ui.add_space(6.0);
        let browse = labeled(
            ui,
            tr("New worktree directory:"),
            LABEL_WIDTH,
            |ui, label| {
                let width =
                    (ui.available_width() - BROWSE_WIDTH - ui.spacing().item_spacing.x).max(0.0);
                let field = ui
                    .add_sized(
                        vec2(width, metrics::TEXT_BOX_HEIGHT),
                        widgets::text_box(&mut self.directory)
                            .id(egui::Id::unique("worktree_directory")),
                    )
                    .labelled_by(label);
                // The field shows the start of a long path.
                let field = field.on_hover_text(&self.directory);
                if field.changed() {
                    self.edited = true;
                }
                enter |= entered(ui, &field);
                let size = vec2(BROWSE_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
                ui.add_sized(size, egui::Button::new(tr("Browse")))
                    .clicked()
            },
        );
        self.browsing ^= browse;
        if self.browsing
            && let Some(picked) = self
                .folders
                .show(ui, &self.directory, "worktree_folders", 120.0)
        {
            if let Picked::Folder(chosen) = picked {
                // A new folder inside the chosen one.
                let name = suggested_worktree_path(&self.main, self.chosen());
                let name = name.file_name().unwrap_or_default();
                self.directory = Path::new(&chosen).join(name).display().to_string();
                self.edited = true;
            }
            self.browsing = false;
        }
        enter
    }
}

/// What the manage dialog asks of its owner.
pub(crate) enum ManageRequest {
    Open(PathBuf),
    Delete(PathBuf),
    Create,
    Prune,
    Close,
}

#[derive(Default)]
pub(crate) struct ManageDialog {
    worktrees: Option<Vec<Worktree>>,
    selected: Option<PathBuf>,
}

/// What a work tree is, in words.
fn state(worktree: &Worktree) -> String {
    let words = [
        (worktree.main, "main"),
        (worktree.current, "open"),
        (worktree.locked.is_some(), "locked"),
        (worktree.prunable.is_some(), "deleted"),
    ];
    let words: Vec<&str> = words.iter().filter(|w| w.0).map(|w| w.1).collect();
    words.join(", ")
}

/// The branch of a work tree, or what it has instead.
fn head(worktree: &Worktree) -> String {
    match &worktree.branch {
        Some(branch) => branch.clone(),
        None if worktree.bare => "(bare)".to_owned(),
        None => "(detached)".to_owned(),
    }
}

fn openable(worktree: &Worktree) -> bool {
    !worktree.current && worktree.prunable.is_none()
}

/// The main work tree and the open one cannot be removed.
fn removable(worktree: &Worktree) -> bool {
    !worktree.main && !worktree.current && worktree.prunable.is_none()
}

impl ManageDialog {
    pub(crate) fn set_worktrees(&mut self, worktrees: Vec<Worktree>) {
        let kept = self
            .selected
            .take()
            .filter(|path| worktrees.iter().any(|w| &w.path == path));
        self.selected = kept.or_else(|| worktrees.first().map(|w| w.path.clone()));
        self.worktrees = Some(worktrees);
    }

    fn selected(&self) -> Option<&Worktree> {
        let path = self.selected.as_ref()?;
        self.worktrees.as_ref()?.iter().find(|w| &w.path == path)
    }

    /// The arrows move the selection, Enter opens.
    fn keys(&mut self, ui: &Ui, request: &mut Option<ManageRequest>) {
        let Some(worktrees) = &self.worktrees else {
            return;
        };
        let at = worktrees
            .iter()
            .position(|w| Some(&w.path) == self.selected.as_ref());
        let step = ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                1
            } else if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                -1
            } else {
                0
            }
        });
        if step != 0
            && let Some(at) = at
            && let Some(to) = worktrees.get(at.saturating_add_signed(step))
        {
            self.selected = Some(to.path.clone());
        }
        if dialogs::nothing_focused(ui)
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter))
            && let Some(worktree) = self.selected().filter(|w| openable(w))
        {
            *request = Some(ManageRequest::Open(worktree.path.clone()));
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> Option<ManageRequest> {
        let mut request = None;
        let ((), close) = dialogs::dialog(
            ctx,
            "manage_worktrees_dialog",
            tr("Existing worktrees"),
            MANAGE_WIDTH,
            |ui| {
                if covered {
                    ui.disable();
                } else {
                    self.keys(ui, &mut request);
                }
                self.contents(ui, &mut request);
            },
        );
        if close && !covered {
            request = Some(ManageRequest::Close);
        }
        request
    }

    fn contents(&mut self, ui: &mut Ui, request: &mut Option<ManageRequest>) {
        let at = [0.0, 440.0, 560.0, 750.0];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (i, title) in [tr("Path"), tr("State"), tr("Branch"), "SHA-1"]
                .iter()
                .enumerate()
            {
                let width = at.get(i + 1).map_or(60.0, |next| next - at[i]);
                ui.allocate_ui(vec2(width, metrics::TEXT_BOX_HEIGHT), |ui| {
                    ui.set_min_width(width);
                    ui.strong(*title);
                });
            }
        });
        let mut open = None;
        list_frame(ui, "worktree_list", LIST_HEIGHT, |ui| {
            let Some(worktrees) = &self.worktrees else {
                ui.label(tr("Reading…"));
                return;
            };
            for worktree in worktrees {
                let selected = self.selected.as_ref() == Some(&worktree.path);
                let path = worktree.path.display().to_string();
                let (state, branch) = (state(worktree), head(worktree));
                let id = worktree.head.map(|id| id.short(10)).unwrap_or_default();
                let label = format!("{path}, {branch}, {state}");
                let columns = [
                    (path.as_str(), at[0]),
                    (state.as_str(), at[1]),
                    (branch.as_str(), at[2]),
                    (id.as_str(), at[3]),
                ];
                let gone = worktree.prunable.is_some();
                let row = list_row(ui, selected, &label, &columns, gone).on_hover_text(&path);
                if row.clicked() {
                    self.selected = Some(worktree.path.clone());
                }
                if row.double_clicked() && openable(worktree) {
                    open = Some(worktree.path.clone());
                }
            }
        });
        if let Some(path) = open {
            *request = Some(ManageRequest::Open(path));
        }
        ui.add_space(6.0);
        let selected = self.selected().cloned();
        let prunable = self
            .worktrees
            .as_ref()
            .is_some_and(|all| all.iter().any(|w| !w.main && w.prunable.is_some()));
        ui.horizontal(|ui| {
            let size = vec2(0.0, metrics::DIALOG_BUTTON_HEIGHT);
            let button = |ui: &mut Ui, text: &str, enabled: bool| {
                let button = egui::Button::new(text).min_size(size);
                ui.add_enabled(enabled, button).clicked()
            };
            if button(ui, tr("Prune deleted worktrees"), prunable) {
                *request = Some(ManageRequest::Prune);
            }
            if button(ui, tr("Create..."), self.worktrees.is_some()) {
                *request = Some(ManageRequest::Create);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let open = selected.as_ref().filter(|w| openable(w));
                if button(ui, tr("Open selected"), open.is_some())
                    && let Some(worktree) = open
                {
                    *request = Some(ManageRequest::Open(worktree.path.clone()));
                }
                let delete = selected.as_ref().filter(|w| removable(w));
                if button(ui, tr("Delete selected"), delete.is_some())
                    && let Some(worktree) = delete
                {
                    *request = Some(ManageRequest::Delete(worktree.path.clone()));
                }
            });
        });
    }
}
