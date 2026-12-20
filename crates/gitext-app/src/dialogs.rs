//! Modal dialogs: open repository (a minimal folder browser), about and message boxes.
//!
//! There is no native file dialog (no GTK, no portal), so the open dialog is an egui folder
//! browser: a path field, the sub-folders of that path (or of its parent, filtered by what is
//! typed, which doubles as path completion) and OK / Cancel.

use std::path::{Path, PathBuf};

use egui::{
    Align, Context, Id, Key, Layout, Modal, RichText, ScrollArea, Sense, TextEdit, Ui, vec2,
};
use gitext_git::{RepoInfo, discover};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

/// Project home page, shown in the About dialog.
pub const REPOSITORY_URL: &str = "https://github.com/AlessandroTelesca/gitextrust";

/// A folder shown in the browser list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Folder name.
    pub name: String,
    /// Whether it contains a `.git`.
    pub is_repo: bool,
}

/// Sub-folders of `dir` whose names start with `prefix` (hidden folders only when the prefix
/// starts with a dot), sorted case-insensitively. At most 2000 entries.
pub fn list_dirs(dir: &Path, prefix: &str) -> Vec<DirEntry> {
    let show_hidden = prefix.starts_with('.');
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<DirEntry> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !show_hidden) {
                return None;
            }
            let path = e.path();
            path.is_dir().then(|| DirEntry {
                is_repo: path.join(".git").exists(),
                name,
            })
        })
        .take(2000)
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Split what the user typed into the folder to list and the name prefix to filter by.
pub fn split_typed(text: &str) -> (PathBuf, String) {
    let path = Path::new(text);
    if text.is_empty() || text.ends_with('/') || path.is_dir() && !text.ends_with('.') {
        // Typed a folder: list it fully.
        return (
            PathBuf::from(if text.is_empty() { "/" } else { text }),
            String::new(),
        );
    }
    let parent = path
        .parent()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let prefix = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent, prefix)
}

/// What the open dialog decided.
#[derive(Debug)]
pub enum OpenOutcome {
    /// Still open.
    Pending,
    /// Closed without choosing.
    Cancelled,
    /// A valid repository was chosen.
    Chosen(RepoInfo),
}

/// The "Open repository" dialog state.
pub struct OpenDialog {
    text: String,
    error: Option<String>,
    listing: Option<(String, Vec<DirEntry>)>,
    focus_field: bool,
}

impl OpenDialog {
    /// A dialog starting in `start` (the folder is shown with a trailing slash).
    pub fn new(start: &Path) -> Self {
        let mut text = start.to_string_lossy().into_owned();
        if !text.ends_with('/') {
            text.push('/');
        }
        Self {
            text,
            error: None,
            listing: None,
            focus_field: true,
        }
    }

    /// The current path text.
    pub fn text(&self) -> &str {
        &self.text
    }

    fn entries(&mut self) -> &[DirEntry] {
        let stale = self.listing.as_ref().is_none_or(|(t, _)| *t != self.text);
        if stale {
            let (dir, prefix) = split_typed(&self.text);
            self.listing = Some((self.text.clone(), list_dirs(&dir, &prefix)));
        }
        self.listing.as_ref().map_or(&[], |(_, e)| e.as_slice())
    }

    fn try_choose(&mut self) -> Option<RepoInfo> {
        let path = PathBuf::from(self.text.trim());
        match discover(&path) {
            Ok(info) => Some(info),
            Err(e) => {
                self.error = Some(crate::describe_open_error(&path, &e));
                None
            }
        }
    }

    /// Draw the dialog.
    pub fn show(&mut self, ctx: &Context) -> OpenOutcome {
        let mut outcome = OpenOutcome::Pending;
        let modal = Modal::new(Id::unique("open_repository_dialog")).show(ctx, |ui| {
            ui.set_width(520.0);
            ui.label(RichText::new("Open repository").strong());
            ui.add_space(6.0);
            let caption = ui.label("Folder:");
            let field = ui
                .add_sized(
                    vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT),
                    TextEdit::singleline(&mut self.text).id(Id::unique("open_dialog_path")),
                )
                .labelled_by(caption.id);
            if std::mem::take(&mut self.focus_field) {
                field.request_focus();
            }
            if field.changed() {
                self.error = None;
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.add_space(4.0);
            let mut go_to: Option<String> = None;
            let (dir, _) = split_typed(&self.text);
            let entries = self.entries().to_vec();
            ScrollArea::vertical()
                .id_salt("open_dialog_list")
                .max_height(240.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(parent) = dir.parent()
                        && folder_row(ui, "..", Icon::FolderOpen, false).clicked()
                    {
                        go_to = Some(slash(parent));
                    }
                    for e in &entries {
                        let icon = if e.is_repo {
                            Icon::OpenRepo
                        } else {
                            Icon::FolderClosed
                        };
                        if folder_row(ui, &e.name, icon, e.is_repo).clicked() {
                            go_to = Some(slash(&dir.join(&e.name)));
                        }
                    }
                });
            if let Some(t) = go_to {
                self.text = t;
                self.error = None;
            }
            if let Some(err) = &self.error {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::Warning));
                    ui.colored_label(palette().ref_remote_branch, err);
                });
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                if ui.add_sized(size, egui::Button::new("Cancel")).clicked() {
                    outcome = OpenOutcome::Cancelled;
                }
                let ok = ui.add_sized(size, egui::Button::new("OK")).clicked() || enter;
                if ok && let Some(info) = self.try_choose() {
                    outcome = OpenOutcome::Chosen(info);
                }
            });
        });
        if modal.should_close() && matches!(outcome, OpenOutcome::Pending) {
            outcome = OpenOutcome::Cancelled;
        }
        outcome
    }
}

fn slash(p: &Path) -> String {
    let mut s = p.to_string_lossy().into_owned();
    if !s.ends_with('/') {
        s.push('/');
    }
    s
}

fn folder_row(ui: &mut Ui, name: &str, icon: Icon, bold: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("folder {name}"))
    });
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, palette().toolbar_hover_bg);
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    icons::image(ui.ctx(), icon).paint_at(ui, icon_rect);
    let family = if bold {
        gitext_ui::fonts::bold_family()
    } else {
        egui::FontFamily::Proportional
    };
    ui.painter().text(
        egui::pos2(icon_rect.right() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::new(metrics::UI_FONT_SIZE, family),
        palette().text,
    );
    resp
}

/// The About dialog. Returns `true` when closed.
pub fn about(ctx: &Context) -> bool {
    let mut close = false;
    let modal = Modal::new(Id::unique("about_dialog")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new("About gitextrust").strong());
        ui.add_space(8.0);
        ui.label(format!("gitextrust {}", env!("CARGO_PKG_VERSION")));
        ui.label("A Rust rewrite of the Git Extensions revision browser.");
        ui.add_space(6.0);
        ui.label("License: GPL-3.0-or-later");
        ui.label(format!("Source: {REPOSITORY_URL}"));
        ui.add_space(6.0);
        ui.label("Based on Git Extensions (https://gitextensions.github.io), whose look, layout and behaviour this program follows.");
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let size = vec2(metrics::DIALOG_BUTTON_MIN_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
            if ui.add_sized(size, egui::Button::new("OK")).clicked() {
                close = true;
            }
        });
    });
    close || modal.should_close()
}

/// A message box with an OK button. Returns `true` when closed.
pub fn message(ctx: &Context, title: &str, text: &str, icon: Icon) -> bool {
    let mut close = false;
    let modal = Modal::new(Id::unique("message_dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new(title).strong());
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.add(icons::image(ui.ctx(), icon));
            ui.add_space(6.0);
            ui.label(text);
        });
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            if ui.add_sized(size, egui::Button::new("OK")).clicked() {
                close = true;
            }
        });
    });
    close || modal.should_close()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_path_splits_into_folder_and_prefix() {
        assert_eq!(split_typed(""), (PathBuf::from("/"), String::new()));
        assert_eq!(
            split_typed("/usr/"),
            (PathBuf::from("/usr/"), String::new())
        );
        assert_eq!(split_typed("/usr"), (PathBuf::from("/usr"), String::new()));
        assert_eq!(
            split_typed("/usr/li"),
            (PathBuf::from("/usr"), "li".to_owned())
        );
        assert_eq!(
            split_typed("/definitely/not/there"),
            (PathBuf::from("/definitely/not"), "there".to_owned())
        );
    }

    #[test]
    fn listing_filters_by_prefix_and_hides_dot_folders() {
        let dir = std::env::temp_dir().join(format!("gitextrust-dlg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["alpha/.git", "beta", ".hidden", "Alps"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("file.txt"), "x").unwrap();
        let all = list_dirs(&dir, "");
        let names: Vec<_> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Alps", "beta"]);
        assert!(all.iter().find(|e| e.name == "alpha").unwrap().is_repo);
        assert_eq!(list_dirs(&dir, "al").len(), 1);
        assert_eq!(list_dirs(&dir, ".").len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
