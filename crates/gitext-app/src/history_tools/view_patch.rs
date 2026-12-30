//! GE's `FormViewPatch`: the files of a patch file and the diff of the chosen one, in a window of
//! its own.

use gitext_i18n::{tr, trf};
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
            (None, _) => tr("Added"),
            (_, None) => tr("Deleted"),
            (Some(old), Some(new)) if old != new && patch.is_copy => tr("Copied"),
            (Some(old), Some(new)) if old != new => tr("Renamed"),
            _ => tr("Changed"),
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
            kind: if binary { tr("Binary") } else { tr("Text") },
            document,
        }
    }
}

type Read = Result<PatchFiles, String>;

/// The files of a patch and the diff of the chosen one, for this window and for pull requests.
#[derive(Default)]
pub(crate) struct PatchFiles {
    entries: Vec<Entry>,
    selected: usize,
    scroll: ListScroll,
    diff: DiffViewState,
}

impl PatchFiles {
    /// Builds the diffs: best done on the thread that read the patch.
    pub(crate) fn new(document: PatchDocument) -> Self {
        Self {
            entries: document.files.into_iter().map(Entry::new).collect(),
            ..Self::default()
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The list of files, `height` high, above the diff that takes the rest. `id` names the
    /// list among others.
    pub(crate) fn show(&mut self, ui: &mut Ui, id: &'static str, height: f32) {
        let columns = [
            column(tr("Filename"), 0.0),
            column(tr("Change"), 90.0),
            column(tr("Type"), 70.0),
        ];
        let entries = &self.entries;
        let selected = self.selected;
        let response = table::show(
            ui,
            id,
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
                let diff_id = (id, "diff", self.selected);
                let diff = &mut self.diff;
                let builder = UiBuilder::new()
                    .id_salt((id, "diff_area"))
                    .accessibility_role(Role::Group)
                    .accessibility_label(tr("Selected diff"));
                ui.scope_builder(builder, |ui| {
                    DiffView::new(document).id_salt(diff_id).show(ui, diff);
                });
            }
            Some(entry) => {
                show_message(ui, &ViewMessage::Binary(entry.name.clone()));
            }
            None => {}
        }
    }
}

pub(crate) struct PatchView {
    base: PathBuf,
    wake: Wake,
    field: PathField,
    /// The file shown.
    path: Option<PathBuf>,
    reading: Option<Receiver<Read>>,
    files: PatchFiles,
    error: Option<String>,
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
            files: PatchFiles::default(),
            error: None,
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
        self.files = PatchFiles::default();
        self.error = None;
        self.path = Some(path.clone());
        let spawned = std::thread::Builder::new()
            .name("git-patch".into())
            .spawn(move || {
                let read = read_patch_file(&path)
                    .map(PatchFiles::new)
                    .map_err(|e| error_text(&e));
                let _ = tx.send(read);
                wake();
            });
        match spawned {
            Ok(_) => self.reading = Some(rx),
            Err(e) => self.error = Some(trf("Cannot start a thread: {0}", &[&e])),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.reading else { return };
        let Ok(read) = rx.try_recv() else { return };
        self.reading = None;
        match read {
            Ok(files) => self.files = files,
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
            tr("Patch"),
            40.0,
            Kind::File,
            "view_patch_files",
            &base,
            tr("Browse for a patch file"),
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
        let height = self.split.min(ui.available_height() * 0.5);
        self.files.show(ui, "patch_files", height);
        if self.files.is_empty() {
            if self.reading.is_some() {
                note(ui, tr("Loading…"));
            } else if self.path.is_some() && self.error.is_none() {
                note(ui, tr("There is no change of a file in this patch."));
            } else {
                note(ui, tr("Choose a patch file."));
            }
        }
    }
}
