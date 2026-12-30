//! A path text box with a "Browse" button and, below it, the list of folders or files: what this
//! program has in place of the desktop's file chooser (as the Open and Clone dialogs).

use gitext_i18n::tr;
use std::path::{Path, PathBuf};

use egui::{Align, Align2, FontId, Frame, Layout, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::dialogs::{self, FolderBrowser, Picked};

const BROWSE_WIDTH: f32 = 94.0;
const LIST_HEIGHT: f32 = 140.0;

/// What is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Folder,
    File,
    /// A file to write: a clicked folder keeps the file name.
    Save,
}

#[derive(Default)]
pub(crate) struct PathField {
    pub(crate) text: String,
    browsing: bool,
    folders: FolderBrowser,
    /// The files of the folder last listed.
    files: Option<(PathBuf, Vec<String>)>,
}

/// What happened to the field in a frame.
#[derive(Default)]
pub(crate) struct Changed {
    pub(crate) changed: bool,
    /// A file was picked from the list, or Enter was pressed in the box.
    pub(crate) picked: bool,
}

impl PathField {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Close the list, for a window that has no dialog to do it at Escape. `false`: there was
    /// none.
    pub(crate) fn close_list(&mut self) -> bool {
        std::mem::take(&mut self.browsing)
    }

    pub(crate) fn is_browsing(&self) -> bool {
        self.browsing
    }

    /// The path typed, relative ones from `base`; `None` if there is none.
    pub(crate) fn path(&self, base: &Path) -> Option<PathBuf> {
        let text = self.text.trim();
        (!text.is_empty()).then(|| base.join(text))
    }

    /// The row: `label` (also the name of the box), the box and "Browse". The list opens below.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        label: &str,
        label_width: f32,
        kind: Kind,
        id: &'static str,
        base: &Path,
        browse_name: &str,
    ) -> Changed {
        let mut out = Changed::default();
        ui.horizontal(|ui| {
            let caption = ui
                .allocate_ui_with_layout(
                    vec2(label_width, metrics::TEXT_BOX_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(label_width);
                        ui.label(label)
                    },
                )
                .inner;
            // A longer word for "Browse" takes its room from the box, not from the margin.
            let font = egui::TextStyle::Button.resolve(ui.style());
            let color = ui.visuals().text_color();
            let word = ui
                .painter()
                .layout_no_wrap(tr("Browse").to_owned(), font, color);
            let spacing = ui.spacing();
            let around = 16.0 + spacing.icon_spacing + 2.0 * spacing.button_padding.x;
            let browse_width = BROWSE_WIDTH.max(word.size().x + around + 2.0);
            let width = (ui.available_width() - browse_width - spacing.item_spacing.x).max(120.0);
            let field = ui
                .add_sized(
                    vec2(width, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.text).id(egui::Id::unique((id, "path"))),
                )
                .labelled_by(caption.id);
            out.changed = field.changed();
            out.picked = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let button = egui::Button::image_and_text(
                icons::image(ui.ctx(), Icon::FileExplorer),
                tr("Browse"),
            );
            let button = ui.add_sized(vec2(browse_width, metrics::DIALOG_BUTTON_HEIGHT), button);
            button.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), browse_name)
            });
            if button.clicked() {
                self.browsing = !self.browsing;
                self.files = None;
            }
        });
        if self.browsing {
            ui.add_space(4.0);
            let typed = self.text.trim();
            // Where to list: what is typed, from the base if it is relative.
            let mut start = if typed.is_empty() {
                base.to_string_lossy().into_owned() + "/"
            } else {
                base.join(typed).to_string_lossy().into_owned()
            };
            if typed.ends_with('/') && !start.ends_with('/') {
                start.push('/');
            }
            match kind {
                Kind::Folder => match self.folders.show(ui, &start, id, LIST_HEIGHT) {
                    Some(Picked::Folder(chosen)) => {
                        self.text = trimmed(&chosen);
                        out.changed = true;
                    }
                    Some(Picked::Close) => self.browsing = false,
                    None => {}
                },
                Kind::Save => {
                    let path = PathBuf::from(&start);
                    let (folder, name) = match (path.parent(), path.file_name()) {
                        (Some(folder), Some(name)) if !start.ends_with('/') && !path.is_dir() => {
                            (folder.to_owned(), Some(name.to_owned()))
                        }
                        _ => (path.clone(), None),
                    };
                    let listed = folder.to_string_lossy().into_owned() + "/";
                    match self.folders.show(ui, &listed, id, LIST_HEIGHT) {
                        Some(Picked::Folder(chosen)) => {
                            self.text = match name {
                                Some(name) => {
                                    Path::new(&chosen).join(name).to_string_lossy().into_owned()
                                }
                                None => chosen,
                            };
                            out.changed = true;
                        }
                        Some(Picked::Close) => self.browsing = false,
                        None => {}
                    }
                }
                Kind::File if dialogs::list_escaped(ui) => self.browsing = false,
                Kind::File => self.file_list(ui, &start, id, &mut out),
            }
        }
        out
    }

    /// The folders and files of the folder typed so far.
    fn file_list(&mut self, ui: &mut Ui, typed: &str, id: &'static str, out: &mut Changed) {
        // A chosen file stays listed with its neighbours.
        let (dir, prefix) = if Path::new(typed).is_file() {
            let path = Path::new(typed);
            let parent = path.parent().unwrap_or(Path::new("/")).to_owned();
            (parent, String::new())
        } else {
            dialogs::split_typed(typed)
        };
        if self.files.as_ref().is_none_or(|(d, _)| *d != dir) {
            let mut names: Vec<String> = std::fs::read_dir(&dir)
                .map(|read| {
                    read.flatten()
                        .filter(|e| e.path().is_file())
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .take(2000)
                        .collect()
                })
                .unwrap_or_default();
            names.sort_by_key(|n| n.to_lowercase());
            self.files = Some((dir.clone(), names));
        }
        let folders = dialogs::list_dirs(&dir, &prefix);
        let hidden = prefix.starts_with('.');
        let mut go_to = None;
        let mut chosen = None;
        Frame::NONE
            .fill(palette().panel_bg)
            .stroke(Stroke::new(1.0, palette().control_border))
            .show(ui, |ui| {
                let area = ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(LIST_HEIGHT)
                    .auto_shrink([false, false]);
                widgets::scroll_area(ui, area, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(parent) = dir.parent()
                        && entry(ui, "..", Icon::FolderOpen).clicked()
                    {
                        go_to = Some(parent.to_owned());
                    }
                    for folder in &folders {
                        if entry(ui, &folder.name, Icon::FolderClosed).clicked() {
                            go_to = Some(dir.join(&folder.name));
                        }
                    }
                    if let Some((_, names)) = &self.files {
                        for name in names {
                            if name.starts_with(&prefix)
                                && (hidden || !name.starts_with('.'))
                                && entry(ui, name, Icon::File).clicked()
                            {
                                chosen = Some(dir.join(name));
                            }
                        }
                    }
                });
            });
        if let Some(folder) = go_to {
            let mut text = folder.to_string_lossy().into_owned();
            if !text.ends_with('/') {
                text.push('/');
            }
            self.text = text;
            out.changed = true;
        }
        if let Some(file) = chosen {
            self.text = file.to_string_lossy().into_owned();
            self.browsing = false;
            out.changed = true;
            out.picked = true;
        }
    }
}

fn trimmed(folder: &str) -> String {
    let short = folder.trim_end_matches('/');
    if short.is_empty() { folder } else { short }.to_owned()
}

fn entry(ui: &mut Ui, name: &str, icon: Icon) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, name));
    let p = palette();
    let color = if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.grid_row_selected);
        p.grid_row_selected_text
    } else {
        p.text
    };
    let place = Rect::from_min_size(
        pos2(rect.left() + 3.0, rect.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    icons::image(ui.ctx(), icon).paint_at(ui, place);
    ui.painter_at(rect).text(
        pos2(place.right() + 4.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(metrics::UI_FONT_SIZE),
        color,
    );
    response
}
