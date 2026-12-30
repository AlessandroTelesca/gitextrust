//! The Clone dialog: state and layout. The git commands are in [`crate::clone_ops`].
//!
//! Labels, sizes and defaults follow `CommandsDialogs/FormClone.axaml` of the C# port.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{Align, Context, Frame, Key, Layout, Margin, RichText, Ui, vec2};
use gitext_git::{CloneBranch, CloneOptions, clone_directory_name};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;
use gitext_ui::{Icon, icons};

use crate::branch_dialogs::{combo_box, combo_box_with_arrow, group, labeled};
use crate::config::strip_password;
use crate::dialogs::{self, FolderBrowser, Picked};

/// `FormClone.axaml`: `Width="647"`.
const WIDTH: f32 = 647.0;
const LABEL_WIDTH: f32 = 126.0;
const BROWSE_WIDTH: f32 = 94.0;
const CLONE_BUTTON_WIDTH: f32 = 100.0;
/// The folder browser's height: with it the dialog still fits the default window.
const FOLDERS_HEIGHT: f32 = 140.0;
/// The two entries of the branch box that are not branches. A branch name has no colon.
pub(crate) const DEFAULT_BRANCH: &str = "(default: remote HEAD)";
pub(crate) const NO_CHECKOUT: &str = "(none: don't checkout after clone)";
const FULL_HISTORY_HINT: &str = "The default Git behavior is to download all historical \
    revisions.\nIf you turn this off, we'll only download the latest revision for all \
    branches.\n\nActual command line (if unchecked): --depth 1 --no-single-branch";

/// What a frame of the dialog asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DialogAction {
    Open,
    Close,
    /// The Clone button.
    Submit,
    /// The branch list was opened and the branches of the source are not known.
    LoadBranches,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Browsing {
    Source,
    Destination,
}

#[derive(Default)]
pub(crate) struct CloneDialog {
    source: String,
    /// The user chose the source: nothing is filled in over that.
    pub(crate) source_edited: bool,
    source_history: Vec<String>,
    destination: String,
    destination_history: Vec<String>,
    subdirectory: String,
    /// The user named the folder: the source no longer proposes one.
    subdirectory_edited: bool,
    branch: String,
    /// The branches of `branches_of`.
    branches: Vec<String>,
    branches_of: Option<String>,
    /// The branches are being read.
    pub(crate) loading: bool,
    bare: bool,
    pub(crate) submodules: bool,
    full_history: bool,
    /// What a failed clone left behind, and in which folder.
    pub(crate) note: Option<(PathBuf, String)>,
    browsing: Option<Browsing>,
    folders: FolderBrowser,
}

impl CloneDialog {
    pub(crate) fn new(
        source_history: Vec<String>,
        destination: String,
        destination_history: Vec<String>,
        submodules: bool,
    ) -> Self {
        Self {
            source_history,
            destination,
            destination_history,
            submodules,
            full_history: true,
            branch: tr(DEFAULT_BRANCH).to_owned(),
            ..Self::default()
        }
    }

    /// The source as typed.
    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    /// The destination folder as typed.
    pub(crate) fn destination(&self) -> &str {
        &self.destination
    }

    /// Fill in the source.
    pub(crate) fn set_source(&mut self, source: String) {
        self.source = source;
        self.source_changed();
    }

    /// `FromTextUpdate`.
    fn source_changed(&mut self) {
        if !self.subdirectory_edited {
            // Without its password: in a URL with no path it would be part of the name.
            let name = clone_directory_name(strip_password(&self.source));
            if !name.is_empty() {
                self.subdirectory = name.to_string_lossy().into_owned();
            }
        }
        if self.branches_of.as_ref().is_some_and(|s| *s != self.source) {
            // A branch picked from the other repository's list means nothing here.
            if self.branches.contains(&self.branch) {
                tr(DEFAULT_BRANCH).clone_into(&mut self.branch);
            }
            self.branches.clear();
            self.branches_of = None;
        }
    }

    /// The branches of `source` were read.
    pub(crate) fn set_branches(&mut self, source: String, branches: Vec<String>) {
        self.branches = branches;
        self.branches_of = Some(source);
    }

    /// The folder the repository is cloned into.
    pub(crate) fn target(&self) -> PathBuf {
        if self.subdirectory.is_empty() {
            PathBuf::from(&self.destination)
        } else {
            Path::new(&self.destination).join(&self.subdirectory)
        }
    }

    /// What the Clone button asks git to do, or why it cannot.
    pub(crate) fn options(&self) -> Result<CloneOptions, String> {
        if self.destination.trim().is_empty() {
            return Err(tr("You need to specify destination folder.").to_owned());
        }
        if !Path::new(&self.destination).is_absolute() {
            return Err(tr("Destination folder must be an absolute path.").to_owned());
        }
        if self.source.trim().is_empty() {
            return Err(tr("You need to specify the repository to clone.").to_owned());
        }
        let destination = self.target();
        if taken(&destination).is_some() {
            return Err(trf(
                "\"{0}\" already exists and is not an empty directory.",
                &[&destination.display()],
            ));
        }
        // The box shows the two entries translated.
        let is = |entry: &str| self.branch == entry || self.branch == tr(entry);
        let branch = match self.branch.as_str() {
            _ if is(NO_CHECKOUT) => CloneBranch::NoCheckout,
            _ if is(DEFAULT_BRANCH) => CloneBranch::Default,
            name if name.trim().is_empty() => CloneBranch::Default,
            name => CloneBranch::Named(name.trim().to_owned()),
        };
        Ok(CloneOptions {
            source: self.source.clone().into(),
            destination,
            branch,
            bare: self.bare,
            // git takes a single branch with a depth; GE turns that off again.
            depth: (!self.full_history).then_some(1),
            single_branch: (!self.full_history).then_some(false),
            recurse_submodules: self.submodules,
        })
    }

    /// The info line: where the repository goes, or why it cannot (`ToTextUpdate`). `true`
    /// marks the latter.
    fn info(&self) -> (String, bool) {
        let or = |text: &str, caption: &str| {
            if text.is_empty() {
                format!("[{caption}]")
            } else {
                text.to_owned()
            }
        };
        let path = Path::new(&or(&self.destination, tr("Destination:")))
            .join(or(&self.subdirectory, tr("Subdirectory to create:")));
        let location = trf(
            "The repository will be cloned to a new directory located here:\n{0}",
            &[&path.display()],
        );
        if self.destination.is_empty() || self.subdirectory.is_empty() {
            (location, true)
        } else if !Path::new(&self.destination).is_absolute() {
            (
                format!(
                    "{location}
{}",
                    tr("Destination folder must be an absolute path.")
                ),
                true,
            )
        } else {
            match taken(&self.target()) {
                Some(why) => (format!("{location} {why}"), true),
                None => (format!("{location} {}", tr("(New directory)")), false),
            }
        }
    }

    /// Draw the dialog. A dialog that is `covered` by another window takes no input.
    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> DialogAction {
        let (action, close) = dialogs::dialog(ctx, "clone_dialog", tr("Clone"), WIDTH, |ui| {
            if covered {
                ui.disable();
            }
            self.contents(ui)
        });
        if covered {
            DialogAction::Open
        } else if close && action != DialogAction::Submit {
            DialogAction::Close
        } else {
            action
        }
    }

    fn contents(&mut self, ui: &mut Ui) -> DialogAction {
        let mut action = DialogAction::Open;
        // Enter in a text box presses the default button (GE's `AcceptButton`).
        let mut enter = false;
        let entered = |ui: &Ui, field: &egui::Response| {
            field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
        };

        let browse = labeled(ui, tr("Repository to clone:"), LABEL_WIDTH, |ui, label| {
            let width = field_width(ui);
            let field = combo_box(
                ui,
                &mut self.source,
                "clone_source",
                tr("Repository history"),
                label,
                width,
                &self.source_history,
            );
            enter |= entered(ui, &field);
            if field.changed() {
                self.source_edited = true;
                self.source_changed();
            }
            browse_button(ui)
        });
        if browse {
            self.toggle(Browsing::Source);
        }
        if self.browsing == Some(Browsing::Source)
            && let Some(chosen) = self.folder_list(ui, &self.source.clone())
        {
            self.source_edited = true;
            self.set_source(chosen);
        }

        let browse = labeled(ui, tr("Destination:"), LABEL_WIDTH, |ui, label| {
            let width = field_width(ui);
            let field = combo_box(
                ui,
                &mut self.destination,
                "clone_destination",
                tr("Destination history"),
                label,
                width,
                &self.destination_history,
            );
            enter |= entered(ui, &field);
            browse_button(ui)
        });
        if browse {
            self.toggle(Browsing::Destination);
        }
        if self.browsing == Some(Browsing::Destination)
            && let Some(chosen) = self.folder_list(ui, &self.destination.clone())
        {
            self.destination = chosen;
        }

        labeled(
            ui,
            tr("Subdirectory to create:"),
            LABEL_WIDTH,
            |ui, label| {
                let width = field_width(ui);
                let field = ui
                    .add_sized(
                        vec2(width, metrics::TEXT_BOX_HEIGHT),
                        gitext_ui::widgets::text_box(&mut self.subdirectory)
                            .id(egui::Id::unique("clone_subdirectory")),
                    )
                    .labelled_by(label);
                enter |= entered(ui, &field);
                if field.changed() {
                    self.subdirectory_edited = !self.subdirectory.is_empty();
                }
            },
        );

        labeled(ui, tr("Branch:"), LABEL_WIDTH, |ui, label| {
            let width = field_width(ui);
            let items: Vec<String> = [tr(DEFAULT_BRANCH), tr(NO_CHECKOUT)]
                .into_iter()
                .map(str::to_owned)
                .chain(self.branches.iter().cloned())
                .collect();
            let (field, arrow) = combo_box_with_arrow(
                ui,
                &mut self.branch,
                "clone_branch",
                tr("Branches"),
                label,
                width,
                &items,
            );
            enter |= entered(ui, &field);
            if arrow.clicked()
                && !self.loading
                && self.branches_of.is_none()
                && !self.source.trim().is_empty()
            {
                action = DialogAction::LoadBranches;
            }
            if self.loading {
                ui.spinner();
                ui.label(tr("Loading…"));
            }
        });

        ui.add_space(8.0);
        let (info, wrong) = self.info();
        let color = if wrong {
            palette().tooltip_error
        } else {
            palette().tooltip_text
        };
        Frame::NONE
            .fill(palette().tooltip_bg)
            .inner_margin(Margin::symmetric(6, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(34.0);
                ui.add(egui::Label::new(RichText::new(info).color(color)).wrap());
            });
        if let Some((directory, note)) = &self.note
            && *directory == self.target()
        {
            ui.add_space(4.0);
            crate::branch_dialogs::error_line(ui, note);
        }

        group(ui, tr("Repository type"), |ui| {
            widgets::radio_value(ui, &mut self.bare, false, tr("Personal repository"));
            widgets::radio_value(
                ui,
                &mut self.bare,
                true,
                tr("Public repository, no working directory  (--bare)"),
            );
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.submodules, tr("Initialize all submodules"));
            ui.add_space(16.0);
            ui.checkbox(&mut self.full_history, tr("Download full history"))
                .on_hover_text(tr(FULL_HISTORY_HINT));
        });

        ui.add_space(8.0);
        // A row of its own height, or the dialog would grow with every frame.
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let clone = ui
            .allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                let size = vec2(CLONE_BUTTON_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
                let clone = ui.add(egui::Button::new(tr("Clone")).min_size(size));
                dialogs::default_focus(ui, &clone, "clone_dialog");
                clone.clicked()
            })
            .inner;
        if clone || enter {
            action = DialogAction::Submit;
        }
        action
    }

    fn toggle(&mut self, which: Browsing) {
        self.browsing = (self.browsing != Some(which)).then_some(which);
    }

    /// The folder browser of a path field. Returns the folder that was clicked.
    fn folder_list(&mut self, ui: &mut Ui, typed: &str) -> Option<String> {
        // A URL is no place to start from.
        let start = if typed.starts_with('/') {
            typed.to_owned()
        } else if self.destination.starts_with('/') {
            self.destination.clone()
        } else {
            std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
        };
        ui.add_space(4.0);
        let picked = self
            .folders
            .show(ui, &start, "clone_folders", FOLDERS_HEIGHT)?;
        let Picked::Folder(chosen) = picked else {
            self.browsing = None;
            return None;
        };
        let trimmed = chosen.trim_end_matches('/');
        Some(if trimmed.is_empty() {
            chosen
        } else {
            trimmed.to_owned()
        })
    }
}

/// Why nothing can be cloned into `path`, if something is in the way.
fn taken(path: &Path) -> Option<&'static str> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries
            .next()
            .is_some()
            .then_some(tr("(Directory already exists)")),
        Err(_) if path.exists() => Some(tr("(Something of that name is in the way)")),
        Err(_) => None,
    }
}

/// The width of a field beside which a "Browse" button (or its column) stands.
fn field_width(ui: &Ui) -> f32 {
    (ui.available_width() - browse_width(ui) - ui.spacing().item_spacing.x).max(0.0)
}

/// [`BROWSE_WIDTH`], or what a longer word for "Browse" takes: a button wider than the room left
/// for it would push every row below further out.
fn browse_width(ui: &Ui) -> f32 {
    dialogs::button_width(ui, tr("Browse"), true, BROWSE_WIDTH)
}

fn browse_button(ui: &mut Ui) -> bool {
    let button =
        egui::Button::image_and_text(icons::image(ui.ctx(), Icon::FileExplorer), tr("Browse"));
    let size = vec2(browse_width(ui), metrics::DIALOG_BUTTON_HEIGHT);
    ui.add_sized(size, button).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> CloneDialog {
        CloneDialog::new(Vec::new(), "/nowhere/src".to_owned(), Vec::new(), true)
    }

    #[test]
    fn the_folder_follows_the_source_until_it_is_named() {
        let mut d = dialog();
        d.set_source("https://example.com/team/tool.git".to_owned());
        assert_eq!(d.target(), Path::new("/nowhere/src/tool"));
        d.set_source("https://example.com/team/other".to_owned());
        assert_eq!(d.target(), Path::new("/nowhere/src/other"));
        // No name in it: the field keeps what it had.
        d.set_source("host:repo".to_owned());
        assert_eq!(d.target(), Path::new("/nowhere/src/other"));
        "mine".clone_into(&mut d.subdirectory);
        d.subdirectory_edited = true;
        d.set_source("https://example.com/team/tool.git".to_owned());
        assert_eq!(d.target(), Path::new("/nowhere/src/mine"));
        d.subdirectory_edited = false;
        d.set_source("https://ada:s3cret@example.com".to_owned());
        assert_eq!(d.target(), Path::new("/nowhere/src/ada@example.com"));
    }

    #[test]
    fn the_options_say_what_the_boxes_say() {
        let mut d = dialog();
        d.set_source("/repos/a.git".to_owned());
        let options = d.options().unwrap();
        assert_eq!(options.destination, Path::new("/nowhere/src/a"));
        assert_eq!(options.branch, CloneBranch::Default);
        assert_eq!((options.depth, options.single_branch), (None, None));
        assert!(options.recurse_submodules && !options.bare);

        NO_CHECKOUT.clone_into(&mut d.branch);
        d.full_history = false;
        d.bare = true;
        let options = d.options().unwrap();
        assert_eq!(options.branch, CloneBranch::NoCheckout);
        assert_eq!(
            (options.depth, options.single_branch),
            (Some(1), Some(false))
        );
        assert!(options.bare);
        " topic ".clone_into(&mut d.branch);
        assert_eq!(
            d.options().unwrap().branch,
            CloneBranch::Named("topic".to_owned())
        );

        "src".clone_into(&mut d.destination);
        assert!(d.options().unwrap_err().contains("absolute"));
        assert!(d.info().1);
        d.destination.clear();
        assert!(d.options().unwrap_err().contains("destination folder"));
        assert!(d.info().0.contains("[Destination:]/a"));
    }

    #[test]
    fn a_picked_branch_is_dropped_with_its_repository() {
        let mut d = dialog();
        d.set_source("/repos/a".to_owned());
        d.set_branches("/repos/a".to_owned(), vec!["topic".to_owned()]);
        "topic".clone_into(&mut d.branch);
        d.set_source("/repos/b".to_owned());
        assert_eq!(d.branch, DEFAULT_BRANCH);
        assert!(d.branches.is_empty());
        // A typed one stays.
        "typed".clone_into(&mut d.branch);
        d.set_branches("/repos/b".to_owned(), vec!["topic".to_owned()]);
        d.set_source("/repos/a".to_owned());
        assert_eq!(d.branch, "typed");
    }
}
