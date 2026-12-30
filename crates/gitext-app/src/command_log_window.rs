//! The "Git Command Log" window (GE's `BrowseDialog/FormGitCommandLog`): every git process the
//! program started, the newest last, and everything about the selected one below. Its
//! "Command cache" tab is not ported: each repository view has a cache of its own.

use gitext_i18n::tr;
use std::time::{Duration, UNIX_EPOCH};

use egui::{
    CentralPanel, Event, FontId, Frame, Key, Margin, Modifiers, Panel, Role, ScrollArea, Sense, Ui,
    WidgetInfo, pos2, vec2,
};
use gitext_git::{CommandEntry, clear_command_log, command_log, command_log_revision};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::fmt::local_offset;
use crate::ui_chrome::{context_menu, menu_item};

/// `FormGitCommandLog.axaml`: `Width="659" Height="470"`.
pub(crate) const SIZE: [f32; 2] = [659.0, 470.0];
pub(crate) const TITLE: &str = "Git Command Log";
const ROW_HEIGHT: f32 = 15.0;
/// `RowDefinitions="*,7,150"`: the height of the detail pane.
const DETAIL_HEIGHT: f32 = 150.0;
/// How often the window looks for new commands: they end on threads that wake nothing here.
const POLL: Duration = Duration::from_millis(250);

pub(crate) struct LogWindow {
    /// [`command_log_revision`] of `entries`.
    revision: Option<u64>,
    entries: Vec<CommandEntry>,
    /// The id of the selected entry; `None` follows the newest.
    selected: Option<u64>,
    wrap: bool,
    /// Scroll to the selection.
    reveal: bool,
}

impl Default for LogWindow {
    fn default() -> Self {
        Self {
            revision: None,
            entries: Vec::new(),
            selected: None,
            wrap: true,
            reveal: false,
        }
    }
}

/// `HH:MM:SS.mmm` of the local time.
fn time(entry: &CommandEntry) -> String {
    let since = entry.started.duration_since(UNIX_EPOCH).unwrap_or_default();
    let unix = i64::try_from(since.as_secs()).unwrap_or(0);
    let day = (unix + local_offset(unix)).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        day / 3600,
        (day / 60) % 60,
        day % 60,
        since.subsec_millis()
    )
}

/// The row of `entry`: one line, whatever its arguments hold.
fn row_text(entry: &CommandEntry) -> String {
    format!("{} {}", time(entry), entry.line()).replace(['\n', '\r'], " ")
}

/// What "Copy full command line" puts on the clipboard (`CommandLogEntry.CommandLine`).
fn command_line(entry: &CommandEntry) -> String {
    format!("git {}", entry.args)
}

impl LogWindow {
    fn read(&mut self) {
        let revision = command_log_revision();
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.entries = command_log();
        }
    }

    /// The selected row; the last one if the selection follows or has left the log.
    fn selected_row(&self) -> Option<usize> {
        let found = self
            .selected
            .and_then(|id| self.entries.iter().position(|e| e.id == id));
        found.or_else(|| self.entries.len().checked_sub(1))
    }

    fn select(&mut self, row: usize) {
        let newest = row + 1 >= self.entries.len();
        self.selected = self.entries.get(row).map(|e| e.id).filter(|_| !newest);
    }

    fn clear(&mut self) {
        clear_command_log();
        self.selected = None;
        self.read();
    }

    fn keys(&mut self, ui: &mut Ui) {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L)) {
            self.clear();
        }
        // Text selected in the detail pane is what Ctrl+C copies then.
        let labels = ui
            .ctx()
            .plugin::<egui::text_selection::LabelSelectionState>();
        let selection = labels.lock().has_selection();
        if !selection
            && ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)))
            && let Some(entry) = self.selected_row().and_then(|at| self.entries.get(at))
        {
            ui.ctx().copy_text(command_line(entry));
        }
        let Some(at) = self.selected_row() else {
            return;
        };
        let to = ui.input_mut(|i| {
            let mut key = |key| i.consume_key(Modifiers::NONE, key);
            let last = self.entries.len() - 1;
            if key(Key::ArrowUp) {
                Some(at.saturating_sub(1))
            } else if key(Key::ArrowDown) {
                Some((at + 1).min(last))
            } else if key(Key::Home) {
                Some(0)
            } else if key(Key::End) {
                Some(last)
            } else {
                None
            }
        });
        if let Some(to) = to {
            self.select(to);
            self.reveal = true;
        }
    }

    /// Draw the window. It takes keys only when `keys`.
    pub(crate) fn show(&mut self, ui: &mut Ui, keys: bool) {
        ui.ctx().request_repaint_after(POLL);
        self.read();
        if keys {
            self.keys(ui);
        }
        let p = palette();
        Panel::bottom("command_log_options")
            .show_separator_line(false)
            .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin::same(4)))
            .show(ui, |ui| {
                ui.checkbox(&mut self.wrap, tr("Word wrap"));
            });
        Panel::bottom("command_log_detail")
            .resizable(true)
            .default_size(DETAIL_HEIGHT)
            .size_range(40.0..=(ui.available_height() - 60.0).max(40.0))
            .frame(Frame::NONE.fill(p.panel_bg).inner_margin(Margin::same(2)))
            .show(ui, |ui| self.detail(ui));
        CentralPanel::default()
            .frame(Frame::NONE.fill(p.window_bg))
            .show(ui, |ui| self.list(ui));
    }

    fn detail(&self, ui: &mut Ui) {
        let entry = self.selected_row().and_then(|at| self.entries.get(at));
        let text = entry.map_or_else(String::new, CommandEntry::detail);
        let area = ScrollArea::both()
            .id_salt("command_log_detail")
            .auto_shrink([false, false]);
        widgets::scroll_area(ui, area, |ui| {
            let text = egui::RichText::new(text)
                .font(FontId::monospace(metrics::MONO_FONT_SIZE))
                .color(palette().text);
            let label = egui::Label::new(text);
            ui.add(if self.wrap {
                label.wrap()
            } else {
                label.extend()
            });
        });
    }

    fn list(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let at = self.selected_row();
        let mut area = ScrollArea::both()
            .id_salt("command_log_list")
            .auto_shrink([false, false])
            .stick_to_bottom(self.selected.is_none());
        if std::mem::take(&mut self.reveal)
            && let Some(at) = at
        {
            let above = at as f32 * ROW_HEIGHT;
            let below = (ui.available_height() - ROW_HEIGHT) / 2.0;
            area = area.vertical_scroll_offset((above - below).max(0.0));
        }
        let mut picked = None;
        let mut action = None;
        widgets::scroll_area_rows(ui, area, ROW_HEIGHT, self.entries.len(), |ui, rows| {
            for row in rows {
                let Some(entry) = self.entries.get(row) else {
                    break;
                };
                let response = list_row(ui, &row_text(entry), at == Some(row));
                if response.clicked() || response.secondary_clicked() {
                    picked = Some(row);
                }
                context_menu(&response, |ui| {
                    let copy = tr("Copy full command line");
                    if menu_item(ui, None, copy, Some("Ctrl+C"), true).clicked() {
                        ui.ctx().copy_text(command_line(entry));
                        ui.close();
                    }
                    if menu_item(ui, None, tr("Clear"), Some("Ctrl+L"), true).clicked() {
                        action = Some(());
                        ui.close();
                    }
                });
            }
        });
        if let Some(row) = picked {
            self.select(row);
            ui.ctx().request_repaint();
        }
        if action.is_some() {
            self.clear();
            ui.ctx().request_repaint();
        }
    }
}

fn list_row(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let p = palette();
    let color = if selected {
        p.text_on_selection
    } else {
        p.text
    };
    let font = FontId::monospace(metrics::MONO_FONT_SIZE);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let width = (galley.size().x + 4.0).max(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::ListItem, true, selected, text));
    if ui.is_rect_visible(rect) {
        if selected {
            ui.painter().rect_filled(rect, 0.0, p.accent);
        }
        let at = pos2(rect.left() + 2.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, color);
    }
    response
}
