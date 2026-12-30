//! The Stash window (GE's `FormStash`): which changes are shown, their files, the message and the
//! buttons on the left, the patch of the focused file on the right. [`crate::stash_window`] has the
//! state.

use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    Align, EventFilter, Frame, Galley, Key, Margin, Modifiers, Panel, Response, Role, Sense,
    TextEdit, Ui, UiBuilder, Vec2, vec2,
};
use gitext_git::Stash;
use gitext_i18n::tr;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{COMBO_ARROW_WIDTH, DropDown};
use crate::browse::{Loader, note, split_panes};
use crate::dialogs;
use crate::diff_tab::{FileRow, ROW_HEIGHT, file_row, patch_view};
use crate::stash_window::{FileId, Group, StashWindow};

const WORK_TREE_ITEM: &str = "Current working directory changes";

/// A stash as GE lists it.
pub(crate) fn stash_label(stash: &Stash) -> String {
    format!("@{{{}}}: {}", stash.index, stash.subject)
}

/// Draw the window. `keys`: it takes the keyboard.
pub(crate) fn show(ui: &mut Ui, w: &mut StashWindow, loader: &mut Loader, keys: bool) {
    if w.stale {
        loader.abandon();
        w.contents.clear();
        w.stale = false;
    }
    // What the buttons show has to be what the repository has, and only one action runs.
    let idle = !w.is_modal() && !w.is_reading() && !w.is_blocked();
    if keys && !w.is_modal() {
        newer_or_older(ui, w);
    }
    widgets::content_frame().show(ui, |ui| {
        split_panes(
            ui,
            "stash_panes",
            w,
            |ui, w| left(ui, w, idle, keys),
            |ui, w| patch(ui, w, loader),
        );
    });
    let outcome = w.ops.show(ui.ctx());
    w.apply(outcome);
    if let Some((title, text, icon)) = &w.message_box
        && dialogs::message(ui.ctx(), title, text, *icon)
    {
        w.message_box = None;
    }
    w.show_conflicts(ui.ctx());
}

/// Ctrl+N and Ctrl+P: GE's next and previous entry of the "Show" list.
fn newer_or_older(ui: &mut Ui, w: &mut StashWindow) {
    let step = ui.input_mut(|i| {
        if i.consume_key(Modifiers::COMMAND, Key::N) {
            Some(-1)
        } else if i.consume_key(Modifiers::COMMAND, Key::P) {
            Some(1)
        } else {
            None
        }
    });
    let Some(step) = step else { return };
    let stashes = w.stashes();
    // 0 is the working directory, 1 the newest stash.
    let at = w.shown_stash().map_or(0, |s| s.index.saturating_add(1)) as isize;
    let to = (at + step).clamp(0, stashes.len() as isize) as usize;
    let shown = to.checked_sub(1).and_then(|i| stashes.get(i)).map(|s| s.id);
    if shown != w.shown {
        w.show(shown);
    }
}

fn left(ui: &mut Ui, w: &mut StashWindow, idle: bool, keys: bool) {
    let p = palette();
    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
    show_combo(ui, w);
    Panel::bottom("stash_actions")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin::same(4)))
        .show(ui, |ui| actions(ui, w, idle));
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(p.window_bg))
        .show(ui, |ui| {
            let builder = UiBuilder::new()
                .id_salt("stash_files")
                .accessibility_role(Role::List)
                .accessibility_label(tr("Files"));
            ui.scope_builder(builder, |ui| files(ui, w, keys));
        });
}

fn show_combo(ui: &mut Ui, w: &mut StashWindow) {
    let mut pick = None;
    // A translated entry may not fit beside the caption; then it goes below.
    ui.horizontal_wrapped(|ui| {
        let row = ui.available_width() - 30.0;
        let label = ui.label(tr("Show:"));
        let current = w
            .shown_stash()
            .map_or_else(|| tr(WORK_TREE_ITEM).to_owned(), stash_label);
        let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
        let needed = ui
            .painter()
            .layout_no_wrap(current.clone(), font, egui::Color32::PLACEHOLDER)
            .size()
            .x
            + COMBO_ARROW_WIDTH
            + 12.0;
        let beside = ui.available_width() - 30.0;
        let width = beside.max(needed.min(row)).max(60.0);
        let ids: Vec<_> = std::iter::once(None)
            .chain(w.stashes().iter().map(|stash| Some(stash.id)))
            .collect();
        let items: Vec<String> = std::iter::once(tr(WORK_TREE_ITEM).to_owned())
            .chain(w.stashes().iter().map(stash_label))
            .collect();
        let (response, picked) = DropDown {
            id: ui.make_persistent_id("stash_show"),
            size: vec2(width, metrics::TEXT_BOX_HEIGHT),
            name: "",
            shown: &current,
            current: ids.iter().position(|id| *id == w.shown),
            focusable: true,
        }
        .show(ui, &items);
        response.labelled_by(label.id);
        if let Some(i) = picked {
            pick = Some(ids[i]);
        }
        if widgets::toolbar_button(ui, Icon::Refresh, tr("Refresh (F5)")).clicked() {
            w.refresh();
        }
    });
    if let Some(shown) = pick
        && shown != w.shown
    {
        w.show(shown);
    }
}

/// The header above the files of a group.
fn header(group: Group) -> &'static str {
    match group {
        Group::Index => tr("Commit index"),
        Group::WorkTree => tr("Working directory"),
        Group::Stashed => tr("Stashed changes"),
        Group::Untracked => tr("Untracked files"),
    }
}

/// A row of the list: a header, or the file with this index.
enum Row {
    Header(Group),
    File(usize),
}

fn files(ui: &mut Ui, w: &mut StashWindow, keys: bool) {
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    if let Some(error) = w.error() {
        note(ui, error);
        return;
    }
    // Taken out while the entries are borrowed.
    let mut scroll = std::mem::take(&mut w.scroll);
    let Some(entries) = w.entries() else {
        note(ui, tr("Loading…"));
        return;
    };
    if entries.is_empty() {
        note(ui, tr("No changes"));
        return;
    }
    // A stash of tracked files only needs no header.
    let headers = entries.iter().any(|e| e.group != Group::Stashed);
    let mut rows = Vec::with_capacity(entries.len() + 2);
    let mut last = None;
    for (i, entry) in entries.iter().enumerate() {
        if headers && last != Some(entry.group) {
            rows.push(Row::Header(entry.group));
            last = Some(entry.group);
        }
        rows.push(Row::File(i));
    }

    let area = ui.available_rect_before_wrap();
    let list = ui.make_persistent_id("stash_file_focus");
    ui.interact(area, list, Sense::focusable_noninteractive());
    let focused = ui.memory(|m| m.has_focus(list));
    let mut pick: Option<(FileId, bool, bool)> = None;
    let mut all = false;
    let mut reveal = None;
    if focused && keys {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                list,
                EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let at = entries
            .iter()
            .position(|e| Some(e.id()) == w.focused)
            .unwrap_or(0);
        let end = entries.len() - 1;
        let page = scroll.page(ROW_HEIGHT);
        all = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A));
        let shift = ui.input(|i| i.modifiers.shift);
        let target = ui.input_mut(|i| {
            [
                (Key::ArrowUp, at.saturating_sub(1)),
                (Key::ArrowDown, (at + 1).min(end)),
                (Key::PageUp, at.saturating_sub(page)),
                (Key::PageDown, (at + page).min(end)),
                (Key::Home, 0),
                (Key::End, end),
            ]
            .into_iter()
            .find(|(key, _)| i.consume_key(Modifiers::NONE, *key))
            .map(|(_, row)| row)
        });
        if let Some(to) = target {
            pick = Some((entries[to].id(), shift, false));
            reveal = rows
                .iter()
                .position(|r| matches!(r, Row::File(i) if *i == to));
        }
    }

    if reveal.is_some() {
        scroll.reveal = reveal;
    }
    let mut clicked = None;
    scroll.show(ui, "stash_scroll", ROW_HEIGHT, rows.len(), |ui, range| {
        for row in &rows[range] {
            match row {
                Row::Header(group) => {
                    let size = vec2(ui.available_width(), ROW_HEIGHT);
                    ui.allocate_ui_with_layout(
                        size,
                        egui::Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_size(size);
                            ui.add_space(3.0);
                            ui.label(
                                egui::RichText::new(header(*group)).color(palette().text_muted),
                            );
                        },
                    );
                }
                Row::File(i) => {
                    let entry = &entries[*i];
                    let file = FileRow {
                        path: &entry.path,
                        old_path: entry.old_path.as_deref(),
                        icon: entry.icon,
                    };
                    let id = entry.id();
                    let selected = w.selected.contains(&id);
                    let response =
                        file_row(ui, list.with(entry.group as u8), &file, selected, focused);
                    if response.clicked() {
                        clicked = Some(id);
                    }
                }
            }
        }
    });
    if let Some(id) = clicked {
        let modifiers = ui.input(|i| i.modifiers);
        pick = Some((id, modifiers.shift, modifiers.command));
        ui.memory_mut(|m| m.request_focus(list));
    }
    w.scroll = scroll;
    if let Some((id, shift, ctrl)) = pick {
        w.select(id, shift, ctrl);
        ui.ctx().request_repaint();
    }
    if all {
        w.select_all();
        ui.ctx().request_repaint();
    }
}

/// The words of a button `width` wide: two lines rather than be cut off, each line centred.
fn button_words(ui: &Ui, width: f32, text: &str) -> Arc<Galley> {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let mut job = LayoutJob::simple(
        text.to_owned(),
        font,
        egui::Color32::PLACEHOLDER,
        width - 2.0 * ui.spacing().button_padding.x,
    );
    job.halign = Align::Center;
    ui.painter().layout_job(job)
}

/// The height of a row of those buttons: that of the one with the most lines.
fn row_height(ui: &Ui, width: f32, texts: &[&str]) -> f32 {
    texts
        .iter()
        .map(|text| button_words(ui, width, text).size().y + 6.0)
        .fold(metrics::DIALOG_BUTTON_HEIGHT, f32::max)
}

fn two_line_button(ui: &mut Ui, size: Vec2, text: &str) -> Response {
    let galley = button_words(ui, size.x, text);
    let response = ui.add_sized(size, egui::Button::new(""));
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    let color = ui.style().interact(&response).text_color();
    let top = response.rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(response.rect.center().x, top), galley, color);
    response
}

fn actions(ui: &mut Ui, w: &mut StashWindow, idle: bool) {
    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
    let work_tree = w.shown.is_none();
    let label = ui.label(tr("Message:"));
    let width = ui.available_width();
    if work_tree {
        let hint = if w.stashes().is_empty() {
            tr("There are no stashes.")
        } else {
            ""
        };
        ui.add(
            TextEdit::multiline(&mut w.message)
                .desired_rows(3)
                .desired_width(width)
                .hint_text(hint),
        )
        .labelled_by(label.id);
    } else {
        let mut text = w.shown_stash().map_or("", |s| &s.subject);
        ui.add(
            TextEdit::multiline(&mut text)
                .desired_rows(3)
                .desired_width(width),
        )
        .labelled_by(label.id);
    }
    let mut prefs = w.ops.prefs();
    let keep = ui
        .checkbox(&mut prefs.keep_index, tr("Keep index"))
        .on_hover_text(tr("All changes already added to the index are left intact"));
    let untracked = ui
        .checkbox(&mut prefs.include_untracked, tr("Include untracked files"))
        .on_hover_text(tr("All untracked files are also stashed and then cleaned"));
    // One at a time: the other box may have been saved by another instance of the program.
    if keep.changed() {
        w.ops.remember(|p| p.keep_index = prefs.keep_index);
    }
    if untracked.changed() {
        w.ops
            .remember(|p| p.include_untracked = prefs.include_untracked);
    }

    let half = (ui.available_width() - 4.0) / 2.0;
    let button = |ui: &mut Ui, height: f32, text: &str, enabled: bool, tooltip: &str| {
        ui.add_enabled_ui(enabled, |ui| two_line_button(ui, vec2(half, height), text))
            .inner
            .on_hover_text(tooltip)
            .clicked()
    };
    let staged = w
        .entries()
        .unwrap_or(&[])
        .iter()
        .any(|e| e.group == Group::Index);
    let selection = work_tree && !w.selected.is_empty() && w.entries().is_some();
    let stash = w.shown_stash().is_some();
    // The two of a row are as high as each other, whether their words take one line or two.
    let texts = [tr("Stash all changes"), tr("Stash selected changes")];
    let height = row_height(ui, half, &texts);
    ui.horizontal_top(|ui| {
        if button(
            ui,
            height,
            tr("Stash all changes"),
            idle,
            tr("Save local changes to a new stash, then revert local changes"),
        ) {
            w.stash_all();
        }
        if button(
            ui,
            height,
            tr("Stash selected changes"),
            idle && selection,
            tr("Stash changes for the selected files, then revert them to the original state"),
        ) {
            w.stash_selected();
        }
    });
    let height = row_height(ui, half, &[tr("Stash staged changes")]);
    if button(
        ui,
        height,
        tr("Stash staged changes"),
        idle && work_tree && staged,
        tr("Save only what is in the index to a new stash, then revert it"),
    ) {
        w.stash_staged();
    }
    let texts = [tr("Drop Selected Stash"), tr("Apply Selected Stash")];
    let height = row_height(ui, half, &texts);
    ui.horizontal_top(|ui| {
        if button(
            ui,
            height,
            tr("Drop Selected Stash"),
            idle && stash,
            tr("Remove the selected stash from the list"),
        ) {
            w.drop_shown();
        }
        if button(
            ui,
            height,
            tr("Apply Selected Stash"),
            idle && stash,
            tr("Apply the selected stash on top of the current working directory state"),
        ) {
            w.apply_shown();
        }
    });
    // Its room is kept: the list above does not move when it appears.
    let note = egui::RichText::new(tr(
        "git also records changes staged in other files with the selected ones.",
    ))
    .color(palette().text_muted);
    ui.add_visible(
        selection && w.staged_but_not_selected(),
        egui::Label::new(note).wrap(),
    );
}

fn patch(ui: &mut Ui, w: &mut StashWindow, loader: &mut Loader) {
    let key = w.entries().and_then(|entries| {
        let entry = entries.iter().find(|e| Some(e.id()) == w.focused)?;
        Some(entry.diff_key())
    });
    let Some(key) = key else {
        note(ui, "");
        return;
    };
    let builder = UiBuilder::new()
        .id_salt("stash_diff_area")
        .accessibility_role(Role::Group)
        .accessibility_label(tr("Selected diff"));
    ui.scope_builder(builder, |ui| {
        patch_view(
            ui,
            "stash_diff",
            loader,
            &mut w.contents,
            &mut w.forced,
            &mut w.view,
            key,
        );
    });
}
