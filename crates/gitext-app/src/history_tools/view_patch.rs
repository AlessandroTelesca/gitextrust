//! GE's `FormViewPatch`: the files of a patch file and the diff of the chosen one, in a window of
//! its own.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use egui::{Key, Modifiers, Role, Ui, UiBuilder};
use gitext_git::{FileDiff, PatchDocument, PatchedFile, read_patch_file};
use gitext_ui::diff_view::{DiffDocument, DiffView, DiffViewState, ViewMessage, show_message};

use super::path_field::{Kind, PathField};
use super::table::{self, Row, column};
use crate::browse::{self, ListScroll, note};
use crate::diff_tab::build_document;
use crate::process_runner::Wake;
use crate::sequencer_ops::error_text;

/// One file of the patch, ready to show.
struct Entry {
    name: String,
    change: &'static str,
    kind: &'static str,
    /// `None` for a binary file.
    document: Option<DiffDocument>,
}

impl Entry {
    fn new(file: PatchedFile) -> Self {
        let patch = &file.patch;
        let change = match (&patch.old_path, &patch.new_path) {
            (None, _) => "Added",
            (_, None) => "Deleted",
            (Some(old), Some(new)) if old != new && patch.is_copy => "Copied",
            (Some(old), Some(new)) if old != new => "Renamed",
            _ => "Changed",
        };
        let name = patch.path().map(browse::display).unwrap_or_default();
        let binary = patch.is_binary;
        let document = (!binary).then(|| {
            let diff = FileDiff {
                files: vec![file.patch.clone()],
                raw: file.text,
            };
            build_document(&diff).0
        });
        Self {
            name,
            change,
            kind: if binary { "Binary" } else { "Text" },
            document,
        }
    }
}

type Read = Result<Vec<Entry>, String>;

pub(crate) struct PatchView {
    base: PathBuf,
    wake: Wake,
    field: PathField,
    /// The file shown.
    path: Option<PathBuf>,
    reading: Option<Receiver<Read>>,
    entries: Vec<Entry>,
    error: Option<String>,
    selected: usize,
    scroll: ListScroll,
    diff: DiffViewState,
    split: f32,
}

impl PatchView {
    /// Relative paths are taken from `base`; `file` is shown at once.
    pub(crate) fn new(base: &Path, file: Option<PathBuf>, wake: Wake) -> Self {
        let mut view = Self {
            base: base.to_owned(),
            wake,
            field: PathField::default(),
            path: None,
            reading: None,
            entries: Vec::new(),
            error: None,
            selected: 0,
            scroll: ListScroll::default(),
            diff: DiffViewState::default(),
            split: 160.0,
        };
        if let Some(file) = file {
            view.field.text = file.to_string_lossy().into_owned();
            view.load(file);
        }
        view
    }

    /// Read `path` on a thread.
    fn load(&mut self, path: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let wake = Arc::clone(&self.wake);
        self.entries.clear();
        self.error = None;
        self.selected = 0;
        self.path = Some(path.clone());
        let spawned = std::thread::Builder::new()
            .name("git-patch".into())
            .spawn(move || {
                let read = read_patch_file(&path)
                    .map(|PatchDocument { files, .. }| files.into_iter().map(Entry::new).collect())
                    .map_err(|e| error_text(&e));
                let _ = tx.send(read);
                wake();
            });
        match spawned {
            Ok(_) => self.reading = Some(rx),
            Err(e) => self.error = Some(format!("Cannot start a thread: {e}")),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.reading else { return };
        let Ok(read) = rx.try_recv() else { return };
        self.reading = None;
        match read {
            Ok(entries) => self.entries = entries,
            Err(e) => self.error = Some(e),
        }
    }

    pub(crate) fn show(&mut self, ui: &mut Ui) {
        self.poll();
        // An open list goes before the window.
        if self.field.is_browsing() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.field.close_list();
        }
        ui.add_space(4.0);
        let base = self.base.clone();
        let changed = self.field.show(
            ui,
            "Patch",
            40.0,
            Kind::File,
            "view_patch_files",
            &base,
            "Browse for a patch file",
        );
        // Picked from the list, Enter, or a whole path typed.
        if let Some(path) = self.field.path(&base)
            && self.path.as_ref() != Some(&path)
            && (changed.picked || (changed.changed && path.is_file()))
        {
            self.load(path);
        }
        ui.add_space(4.0);
        if let Some(error) = &self.error {
            crate::branch_dialogs::error_line(ui, error);
        }
        let columns = [
            column("Filename", 0.0),
            column("Change", 90.0),
            column("Type", 70.0),
        ];
        let height = self.split.min(ui.available_height() * 0.5);
        let entries = &self.entries;
        let selected = self.selected;
        let response = table::show(
            ui,
            "patch_files",
            &columns,
            entries.len(),
            height,
            Some(selected),
            &mut self.scroll,
            |at| {
                let entry = &entries[at];
                Row {
                    cells: vec![
                        Cow::Borrowed(&entry.name),
                        Cow::Borrowed(entry.change),
                        Cow::Borrowed(entry.kind),
                    ],
                    label: entry.name.clone(),
                    selected: at == selected,
                    icon: None,
                }
            },
            None,
        );
        if let Some(at) = response.clicked.map(|c| c.0).or(response.moved) {
            self.selected = at;
        }
        ui.add_space(4.0);
        match self.entries.get(self.selected) {
            Some(Entry {
                document: Some(document),
                ..
            }) => {
                let id = ("patch_diff", self.selected);
                let diff = &mut self.diff;
                let builder = UiBuilder::new()
                    .id_salt("patch_diff_area")
                    .accessibility_role(Role::Group)
                    .accessibility_label("Selected diff");
                ui.scope_builder(builder, |ui| {
                    DiffView::new(document).id_salt(id).show(ui, diff);
                });
            }
            Some(entry) => {
                show_message(ui, &ViewMessage::Binary(entry.name.clone()));
            }
            None if self.reading.is_some() => note(ui, "Loading…"),
            None if self.path.is_some() && self.error.is_none() => {
                note(ui, "There is no change of a file in this patch.");
            }
            None => note(ui, "Choose a patch file."),
        }
    }
}
