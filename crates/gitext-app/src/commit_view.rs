//! Draws the Commit dialog: GE's `FormCommit.axaml`. The unstaged and staged files on the left,
//! the diff of the selected file above the commit buttons and the message on the right, and a
//! status bar.

use std::path::{Path, PathBuf};

use egui::text::{CCursor, CCursorRange};
use egui::{
    Align, CentralPanel, Context, EventFilter, FontId, Frame, Key, Layout, Margin, Modifiers,
    Panel, Rect, RichText, Role, ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, Vec2, vec2,
};
use gitext_git::{GitTextFile, ResetScope};
use gitext_ui::diff_view::{DiffView, show_message};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, fonts, icons, widgets};

use crate::browse::{display, note};
use crate::commit_menus;
use crate::commit_window::{Busy, CommitWindow, Content, Focus, Prompt, Side};
use crate::dialogs;
use crate::diff_tab::{FileRow, IGNORE_ENTRIES, ROW_HEIGHT, file_row};
use crate::discard_ops::DiscardCommand;
use crate::submodule_ops::SubmoduleCommand;
use crate::ui_chrome::{context_menu, menu_item, menu_separator};

// `FormCommit.axaml`.
/// `splitMain ColumnDefinitions="397,6,*"`.
const LEFT_WIDTH: f32 = 397.0;
/// `splitLeft RowDefinitions="268,6,*"`.
const UNSTAGED_HEIGHT: f32 = 268.0;
/// `splitRight RowDefinitions="*,6,192"`.
const COMMIT_HEIGHT: f32 = 192.0;
/// The splitters.
const GAP: f32 = 6.0;
/// `toolbarStaged` and `toolbarCommit`.
const STRIP_HEIGHT: f32 = 28.0;
/// `commitStatusStrip`.
const STATUS_HEIGHT: f32 = 22.0;
/// `flowCommitButtons MinWidth="171"`.
const BUTTON_WIDTH: f32 = 171.0;
const BUTTON_HEIGHT: f32 = 26.0;
const FILTER_HEIGHT: f32 = 23.0;
/// `SolveMergeconflicts Width="188" Height="42" Margin="14,12,0,0"`.
const BANNER_SIZE: Vec2 = vec2(188.0, 42.0);
const BANNER_OFFSET: Vec2 = vec2(14.0, 12.0);

/// What a click in a list asks for.
enum ListCommand {
    Move,
    Reset,
    CopyPaths,
    Ignore(GitTextFile),
}

/// Draw the dialog. `keys` is set while its window has the keyboard.
pub(crate) fn show(ui: &mut Ui, w: &mut CommitWindow, keys: bool) {
    let keys = keys && w.prompt.is_none() && !w.is_covered();
    if keys {
        // Before the message box sees them: Ctrl+Enter would be a new line there.
        let (commit, stage_all) = ui.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Enter),
                i.consume_key(Modifiers::COMMAND, Key::S),
            )
        });
        if commit {
            w.start_commit(false);
        }
        if stage_all {
            w.move_all(Side::Unstaged);
        }
    }
    let p = palette();
    Panel::bottom("commit_status")
        .exact_size(STATUS_HEIGHT)
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
            left: 6,
            right: 12,
            top: 3,
            bottom: 2,
        }))
        .show(ui, |ui| status_bar(ui, w));

    let width = ui.available_width();
    let left = Panel::left("commit_lists")
        .default_size((LEFT_WIDTH + GAP).min(width / 2.0))
        .size_range(180.0..=(width - 300.0).max(180.0))
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
            left: GAP as i8,
            right: GAP as i8,
            top: GAP as i8,
            bottom: GAP as i8,
        }));
    widgets::splitter_panel(ui, left, |ui| lists(ui, w, keys));

    CentralPanel::default()
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
            left: 0,
            right: GAP as i8,
            top: GAP as i8,
            bottom: GAP as i8,
        }))
        .show(ui, |ui| {
            let height = ui.available_height();
            let bottom = Panel::bottom("commit_message_area")
                .default_size(COMMIT_HEIGHT + GAP)
                .size_range(150.0..=(height - 80.0).max(150.0))
                .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
                    top: GAP as i8,
                    ..Margin::ZERO
                }));
            widgets::splitter_panel(ui, bottom, |ui| commit_area(ui, w));
            CentralPanel::default()
                .frame(Frame::NONE)
                .show(ui, |ui| diff_area(ui, w, keys));
        });

    prompts(ui.ctx(), w);
    w.show_sessions(ui.ctx());
    w.show_conflicts(ui.ctx());
}

fn status_bar(ui: &mut Ui, w: &CommitWindow) {
    ui.horizontal_centered(|ui| {
        ui.label(w.committer());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (line, column) = w.cursor;
            ui.label(format!("Col {column}"));
            ui.add_space(16.0);
            ui.label(format!("Ln {line}"));
            ui.add_space(16.0);
            let staged = w.entries(Side::Staged).len();
            let total = staged + w.entries(Side::Unstaged).len();
            ui.label(format!("Staged {staged}/{total}"));
            ui.add_space(20.0);
            if let Some((branch, upstream)) = w.push_target() {
                // Right to left. The UI font has no arrow.
                ui.label(upstream);
                ui.label(RichText::new("→").monospace());
                ui.label(branch);
            } else if w.snapshot.is_some() {
                ui.label("(no branch)");
            }
            if w.busy == Some(Busy::Committing) {
                ui.add_space(20.0);
                ui.label("Committing…");
            }
        });
    });
}

/// The unstaged files, the stage buttons and the staged files.
fn lists(ui: &mut Ui, w: &mut CommitWindow, keys: bool) {
    let p = palette();
    let height = ui.available_height();
    let top = Panel::top("commit_unstaged")
        .default_size(UNSTAGED_HEIGHT + GAP)
        .size_range(60.0..=(height - 120.0).max(60.0))
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
            bottom: GAP as i8,
            ..Margin::ZERO
        }));
    widgets::splitter_panel(ui, top, |ui| file_list(ui, w, Side::Unstaged, keys));
    CentralPanel::default()
        .frame(Frame::NONE.fill(p.control_bg))
        .show(ui, |ui| {
            stage_strip(ui, w);
            file_list(ui, w, Side::Staged, keys);
        });
}

/// `toolbarStaged`: Unstage all, Unstage, Stage, Stage all.
fn stage_strip(ui: &mut Ui, w: &mut CommitWindow) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
    let idle = w.busy.is_none();
    let has = |w: &CommitWindow, side| !w.entries(side).is_empty();
    let selected = |w: &CommitWindow, side| w.current == side && !w.selected(side).is_empty();
    let row = UiBuilder::new()
        .max_rect(rect)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(row, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.add_space(2.0);
        ui.add_enabled_ui(idle && has(w, Side::Staged), |ui| {
            if widgets::toolbar_button(ui, Icon::UnstageAll, "Unstage all").clicked() {
                w.move_all(Side::Staged);
            }
        });
        widgets::toolbar_separator(ui);
        ui.add_enabled_ui(idle && selected(w, Side::Staged), |ui| {
            let tooltip = "Unstage selected files (U)";
            if widgets::toolbar_button_text(ui, Icon::Unstage, "Unstage", tooltip).clicked() {
                w.move_selected(Side::Staged);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(2.0);
            ui.add_enabled_ui(idle && has(w, Side::Unstaged), |ui| {
                if widgets::toolbar_button(ui, Icon::StageAll, "Stage all").clicked() {
                    w.move_all(Side::Unstaged);
                }
            });
            widgets::toolbar_separator(ui);
            ui.add_enabled_ui(idle && selected(w, Side::Unstaged), |ui| {
                let tooltip = "Stage selected files (S)";
                if widgets::toolbar_button_text(ui, Icon::Stage, "Stage", tooltip).clicked() {
                    w.move_selected(Side::Unstaged);
                }
            });
        });
    });
}

/// One list with its filter box, filling the remaining space.
fn file_list(ui: &mut Ui, w: &mut CommitWindow, side: Side, keys: bool) {
    let name = match side {
        Side::Unstaged => "Unstaged changes",
        Side::Staged => "Staged changes",
    };
    let p = palette();
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, p.window_bg);
    ui.painter().rect_stroke(
        area,
        0.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    let builder = UiBuilder::new()
        .id_salt(name)
        .max_rect(area.shrink(1.0))
        .accessibility_role(Role::List)
        .accessibility_label(name);
    ui.scope_builder(builder, |ui| list_content(ui, w, side, keys));
    ui.allocate_rect(area, Sense::hover());
}

fn list_content(ui: &mut Ui, w: &mut CommitWindow, side: Side, keys: bool) {
    let index = side as usize;
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    let filter_name = match side {
        Side::Unstaged => "Filter unstaged files",
        Side::Staged => "Filter staged files",
    };
    ui.add_sized(
        vec2(ui.available_width(), FILTER_HEIGHT),
        widgets::text_box(&mut w.lists[index].filter).hint_text(
            RichText::new("Filter files using a regular expression...")
                .family(fonts::bold_family()),
        ),
    )
    .accessible_name(filter_name);

    if w.snapshot.is_none() {
        note(ui, "Loading…");
        return;
    }
    if let Some(error) = w.status_error() {
        note(ui, error);
        return;
    }
    let area = ui.available_rect_before_wrap();
    let id = ui.make_persistent_id(("commit_list", side));
    ui.interact(area, id, Sense::focusable_noninteractive());
    if w.focus == Some(Focus::List(side)) {
        ui.memory_mut(|m| m.request_focus(id));
        w.focus = None;
    }
    let focused = ui.memory(|m| m.has_focus(id));
    // Tabbing into a list makes it the current one.
    if focused && !w.lists[index].had_focus && w.current != side && !w.entries(side).is_empty() {
        w.enter(side);
    }
    w.lists[index].had_focus = focused;

    if w.entries(side).is_empty() {
        note(
            ui,
            match side {
                Side::Unstaged => "There are no unstaged changes",
                Side::Staged => "There are no staged changes",
            },
        );
        return;
    }
    let visible = w.visible(side);
    let mut command = None;
    if focused && keys {
        command = list_keys(ui, w, side, id, &visible);
    }

    let active = w.current == side;
    // GE: not for a submodule that is selected alone.
    let offer_ignore = !matches!(w.selected(side)[..], [one] if one.submodule.is_some());
    let mut clicked: Option<(PathBuf, bool)> = None;
    let mut double = None;
    let mut submodule = None;
    let mut scroll = std::mem::take(&mut w.lists[index].scroll);
    scroll.show(
        ui,
        "commit_scroll",
        ROW_HEIGHT,
        visible.len(),
        |ui, range| {
            for row in range {
                let entry = &w.entries(side)[visible[row]];
                let old_path = side.old_path(entry);
                let file = FileRow {
                    path: &entry.path,
                    old_path,
                    icon: icon(w, side, visible[row]),
                };
                let selected = active && w.lists[index].selected.contains(&entry.path);
                let response = file_row(ui, id, &file, selected, focused);
                if response.clicked() || response.secondary_clicked() {
                    clicked = Some((entry.path.clone(), response.secondary_clicked()));
                }
                if response.double_clicked() {
                    double = Some(entry.path.clone());
                }
                context_menu(&response, |ui| {
                    let (stage, key, stage_icon) = match side {
                        Side::Unstaged => ("Stage", "S", Icon::Stage),
                        Side::Staged => ("Unstage", "U", Icon::Unstage),
                    };
                    let idle = w.busy.is_none();
                    if menu_item(ui, Some(stage_icon), stage, Some(key), idle).clicked() {
                        command = Some(ListCommand::Move);
                    }
                    if menu_item(ui, None, "Reset file changes...", Some("R"), idle).clicked() {
                        command = Some(ListCommand::Reset);
                    }
                    let alone = w.lists[index].selected.iter().all(|p| *p == entry.path);
                    if entry.submodule.is_some() && alone {
                        menu_separator(ui);
                        submodule_menu(ui, w, &entry.path, idle, &mut submodule);
                    }
                    menu_separator(ui);
                    if side == Side::Unstaged && offer_ignore {
                        for (file, text) in IGNORE_ENTRIES {
                            if menu_item(ui, None, text, None, idle).clicked() {
                                command = Some(ListCommand::Ignore(file));
                            }
                        }
                        menu_separator(ui);
                    }
                    if menu_item(ui, None, "Copy path", None, true).clicked() {
                        command = Some(ListCommand::CopyPaths);
                    }
                });
            }
        },
    );
    w.lists[index].scroll = scroll;

    if let Some((path, secondary)) = clicked {
        let modifiers = ui.input(|i| i.modifiers);
        // A right click keeps a selection it hits, so the menu acts on all of it.
        if secondary && w.current == side && w.lists[index].selected.contains(&path) {
            w.lists[index].focused = Some(path);
        } else {
            w.select(side, &path, modifiers.shift, modifiers.command);
        }
        ui.memory_mut(|m| m.request_focus(id));
        w.lists[index].had_focus = true;
        ui.ctx().request_repaint();
    }
    if double.is_some() {
        command = Some(ListCommand::Move);
    }
    if let Some(command) = submodule {
        w.submodule_command(ui.ctx(), command);
    }
    match command {
        Some(ListCommand::Move) => w.move_selected(side),
        Some(ListCommand::Reset) => w.ask_reset_files(side),
        Some(ListCommand::Ignore(file)) => w.ask_ignore(file),
        Some(ListCommand::CopyPaths) => {
            let paths: Vec<String> = w
                .selected(side)
                .iter()
                .map(|e| w.work_tree().join(&e.path).display().to_string())
                .collect();
            ui.ctx().copy_text(paths.join("\n"));
        }
        None => {}
    }
}

/// GE's entries for a submodule in the file lists.
fn submodule_menu(
    ui: &mut Ui,
    w: &CommitWindow,
    path: &Path,
    idle: bool,
    picked: &mut Option<SubmoduleCommand>,
) {
    let dir = w.work_tree().join(path);
    let update = SubmoduleCommand::Update {
        superproject: w.work_tree().to_owned(),
        path: path.to_owned(),
    };
    let entries = [
        (Some(Icon::SubmodulesUpdate), "Update submodule", update),
        (
            Some(Icon::ResetWorkingDirChanges),
            "Reset submodule changes",
            SubmoduleCommand::Reset(dir.clone()),
        ),
        (
            Some(Icon::Stash),
            "Stash submodule changes",
            SubmoduleCommand::Stash(dir.clone()),
        ),
        (
            Some(Icon::CommitDirtySubmodules),
            "Commit submodule changes",
            SubmoduleCommand::Commit(dir.clone()),
        ),
        (
            None,
            "Open with Git Extensions",
            SubmoduleCommand::OpenNew(dir),
        ),
    ];
    for (icon, text, command) in entries {
        if menu_item(ui, icon, text, None, idle).clicked() {
            *picked = Some(command);
            ui.close();
        }
    }
}

/// GE's status icon of a file of the work tree or the index.
fn icon(w: &CommitWindow, side: Side, index: usize) -> Icon {
    use gitext_git::ChangeStatus;
    let entry = &w.entries(side)[index];
    if entry.conflict.is_some() {
        return Icon::Warning;
    }
    match side.change(entry) {
        Some(ChangeStatus::Deleted) => Icon::Removed,
        Some(ChangeStatus::Added) => Icon::Added,
        _ if entry.submodule.is_some() => Icon::Submodules,
        Some(ChangeStatus::Renamed { .. }) => Icon::Renamed,
        Some(ChangeStatus::Copied { .. }) => Icon::Copied,
        _ => Icon::Modified,
    }
}

/// The keyboard of a list: arrows (with shift for a range), Enter and GE's S, U and R.
fn list_keys(
    ui: &mut Ui,
    w: &mut CommitWindow,
    side: Side,
    id: egui::Id,
    visible: &[usize],
) -> Option<ListCommand> {
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            id,
            EventFilter {
                vertical_arrows: true,
                ..Default::default()
            },
        );
    });
    if visible.is_empty() {
        return None;
    }
    let list = &w.lists[side as usize];
    let at = visible
        .iter()
        .position(|&i| list.focused.as_ref() == Some(&w.entries(side)[i].path))
        .unwrap_or(0);
    let last = visible.len() - 1;
    let page = list.scroll.page(ROW_HEIGHT);
    let moves = [
        (Key::ArrowUp, at.saturating_sub(1)),
        (Key::ArrowDown, (at + 1).min(last)),
        (Key::PageUp, at.saturating_sub(page)),
        (Key::PageDown, (at + page).min(last)),
        (Key::Home, 0),
        (Key::End, last),
    ];
    let target = ui.input_mut(|i| {
        // Shift first: a key without modifiers matches with shift held too.
        [(Modifiers::SHIFT, true), (Modifiers::NONE, false)]
            .into_iter()
            .find_map(|(modifiers, range)| {
                moves
                    .iter()
                    .find(|(key, _)| i.consume_key(modifiers, *key))
                    .map(|&(_, row)| (row, range))
            })
    });
    if let Some((row, range)) = target {
        let path = w.entries(side)[visible[row]].path.clone();
        w.select(side, &path, range, false);
        w.lists[side as usize].scroll.reveal = Some(row);
    }
    let stage_key = match side {
        Side::Unstaged => Key::S,
        Side::Staged => Key::U,
    };
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
        w.select_all(side);
    }
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, stage_key) {
            Some(ListCommand::Move)
        } else if i.consume_key(Modifiers::NONE, Key::R) {
            Some(ListCommand::Reset)
        } else {
            None
        }
    })
}

/// The patch of the selected file.
fn diff_area(ui: &mut Ui, w: &mut CommitWindow, keys: bool) {
    let p = palette();
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, p.window_bg);
    ui.painter().rect_stroke(
        area,
        0.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    let mut text = area.shrink(1.0);
    // The banner of conflicts has a strip of its own above the text.
    if w.has_conflicts() {
        text.min.y = (area.min.y + 2.0 * BANNER_OFFSET.y + BANNER_SIZE.y).min(text.max.y);
    }
    let builder = UiBuilder::new()
        .id_salt("commit_diff_area")
        .max_rect(text)
        .accessibility_role(Role::Group)
        .accessibility_label("Selected diff");
    ui.scope_builder(builder, |ui| diff_content(ui, w, keys));
    if w.has_conflicts() {
        conflicts_banner(ui, w, area);
    }
    ui.allocate_rect(area, Sense::hover());
}

/// GE's `SolveMergeconflicts`, at the top left of the diff.
fn conflicts_banner(ui: &mut Ui, w: &mut CommitWindow, area: Rect) {
    let p = palette();
    let rect = Rect::from_min_size(area.min + BANNER_OFFSET, BANNER_SIZE);
    let text = RichText::new("There are unresolved merge conflicts")
        .family(fonts::bold_family())
        .color(p.merge_conflicts_fg);
    let image = icons::image(ui.ctx(), Icon::SolveMerge);
    let button = egui::Button::image_and_text(image, text)
        .fill(p.merge_conflicts_bg)
        .stroke(Stroke::new(1.0, p.merge_conflicts_fg))
        .corner_radius(0.0)
        .wrap();
    if ui.put(rect, button).clicked() {
        w.resolve_conflicts();
    }
}

fn diff_content(ui: &mut Ui, w: &mut CommitWindow, keys: bool) {
    if !w.shows_current() {
        if w.current_entry().is_some() {
            note(ui, "Loading…");
        }
        return;
    }
    let side = w.current;
    let changes = w.selected_changes();
    let idle = w.busy.is_none();
    let Some(shown) = &w.shown else {
        return;
    };
    let mut command = None;
    match &shown.content {
        Content::Message(message) => {
            let clicked = show_message(ui, message).clicked();
            if clicked && matches!(message, gitext_ui::diff_view::ViewMessage::TooLarge(_)) {
                w.show_anyway();
                ui.ctx().request_repaint();
            }
            return;
        }
        Content::Document {
            doc, partial, diff, ..
        } => {
            let out = DiffView::new(doc)
                .id_salt("commit_diff")
                .show(ui, &mut w.view);
            if diff.files.iter().any(|f| f.is_combined) {
                context_menu(&out.response, |ui| combined_menu(ui, side));
                return;
            }
            if !partial {
                return;
            }
            // GE's hotkeys of the file viewer.
            if keys && out.response.has_focus() {
                let line_keys: &[Key] = match side {
                    Side::Unstaged => &[Key::S, Key::R],
                    Side::Staged => &[Key::U],
                };
                command = ui.input_mut(|i| {
                    line_keys
                        .iter()
                        .copied()
                        .find(|&k| i.consume_key(Modifiers::NONE, k))
                });
            }
            context_menu(&out.response, |ui| {
                let can = idle && !changes.is_empty();
                let (text, key, icon, letter) = match side {
                    Side::Unstaged => ("Stage selected line(s)", "S", Icon::Stage, Key::S),
                    Side::Staged => ("Unstage selected line(s)", "U", Icon::Unstage, Key::U),
                };
                if menu_item(ui, Some(icon), text, Some(key), can).clicked() {
                    command = Some(letter);
                }
                let reset = can && side == Side::Unstaged;
                if menu_item(ui, None, "Reset selected line(s)", Some("R"), reset).clicked() {
                    command = Some(Key::R);
                }
            });
            // The menu's items follow the selection of this frame.
            if out.selection_changed {
                ui.ctx().request_repaint();
            }
        }
    }
    match command {
        Some(Key::S) => w.stage_selected_lines(),
        Some(Key::U) => w.unstage_selected_lines(),
        Some(Key::R) => w.ask_reset_lines(),
        _ => {}
    }
}

/// Why no lines of a conflicted file are staged or reset.
const NO_LINES: &str = "A conflicted file has no lines of its own to stage or reset. Resolve the \
                        conflict, then stage the whole file.";

/// The menu of a combined diff: what other diffs offer, and why not here.
fn combined_menu(ui: &mut Ui, side: Side) {
    let (text, key, icon) = match side {
        Side::Unstaged => ("Stage selected line(s)", "S", Icon::Stage),
        Side::Staged => ("Unstage selected line(s)", "U", Icon::Unstage),
    };
    menu_item(ui, Some(icon), text, Some(key), false).on_disabled_hover_text(NO_LINES);
    menu_item(ui, None, "Reset selected line(s)", Some("R"), false)
        .on_disabled_hover_text(NO_LINES);
}

/// The buttons, the toolbar and the message.
fn commit_area(ui: &mut Ui, w: &mut CommitWindow) {
    let p = palette();
    Panel::left("commit_buttons")
        .exact_size(BUTTON_WIDTH + 2.0 * GAP)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::NONE.fill(p.control_bg).inner_margin(Margin {
            left: GAP as i8,
            right: GAP as i8,
            top: GAP as i8,
            bottom: 0,
        }))
        .show(ui, |ui| commit_buttons(ui, w));
    CentralPanel::default()
        .frame(Frame::NONE.fill(p.control_bg))
        .show(ui, |ui| {
            message_strip(ui, w);
            message_editor(ui, w);
        });
}

fn commit_buttons(ui: &mut Ui, w: &mut CommitWindow) {
    ui.spacing_mut().item_spacing.y = 3.0;
    let size = vec2(BUTTON_WIDTH, BUTTON_HEIGHT);
    let button = |ui: &mut Ui, icon: Icon, text: &str, enabled: bool| {
        let image = icons::image(ui.ctx(), icon);
        let button = egui::Button::image_and_text(image, text).min_size(size);
        ui.add_enabled(enabled, button)
    };
    let ready = w.busy.is_none() && w.snapshot.is_some();
    let icon = if w.options.signs() {
        Icon::Key
    } else {
        Icon::CommitClean
    };
    if button(ui, icon, "Commit", ready)
        .on_hover_text("Commit (Ctrl+Enter)")
        .clicked()
    {
        w.start_commit(false);
    }
    let (text, push_only) = w.push_button();
    if button(ui, Icon::ArrowUp, text, ready).clicked() {
        if push_only {
            w.push_only();
        } else {
            w.start_commit(true);
        }
    }
    if let Some(mut stage) = w.stage_in_superproject() {
        let checkbox = egui::Checkbox::new(&mut stage, "Stage in superproject");
        let tooltip = "Stage current submodule in superproject after commit";
        if ui.add(checkbox).on_hover_text(tooltip).changed() {
            w.set_stage_in_superproject(stage);
        }
    }
    let mut amend = w.amend;
    let enabled = ready && w.can_amend();
    if ui
        .add_enabled(enabled, egui::Checkbox::new(&mut amend, "Amend commit"))
        .changed()
    {
        w.set_amend(amend);
    }
    if w.amend {
        // `AmendPanel`, indented under the box.
        ui.indent("amend_panel", |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add_enabled(
                ready,
                egui::Checkbox::new(&mut w.reset_author, "Reset author"),
            );
            let image = icons::image(ui.ctx(), Icon::ResetCurrentBranchToHere);
            let width = BUTTON_WIDTH - ui.spacing().indent;
            let reset = egui::Button::image_and_text(image, "Reset soft")
                .min_size(vec2(width, BUTTON_HEIGHT));
            let enabled = ready && w.can_reset_soft();
            let tooltip = "Perform a soft reset to the previous commit; leaves working \
                           directory and index untouched";
            if ui
                .add_enabled(enabled, reset)
                .on_hover_text(tooltip)
                .clicked()
            {
                w.ask_soft_reset();
            }
        });
    }
    let unstaged = !w.entries(Side::Unstaged).is_empty();
    let any = unstaged || !w.entries(Side::Staged).is_empty();
    if button(ui, Icon::Refresh, "Reset all changes", ready && any).clicked() {
        w.discard(DiscardCommand::Reset(ResetScope::All));
    }
    let text = "Reset unstaged changes";
    if button(ui, Icon::Refresh, text, ready && unstaged).clicked() {
        w.discard(DiscardCommand::Reset(ResetScope::Unstaged));
    }
}

/// `toolbarCommit`.
fn message_strip(ui: &mut Ui, w: &mut CommitWindow) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), STRIP_HEIGHT), Sense::hover());
    let row = UiBuilder::new()
        .max_rect(rect)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(row, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.add_enabled_ui(w.busy.is_none(), |ui| {
            if widgets::toolbar_button(ui, Icon::Refresh, "Refresh (F5)").clicked() {
                w.refresh();
            }
            widgets::toolbar_separator(ui);
            commit_menus::strip(ui, w);
        });
    });
}

/// The message box, monospace.
fn message_editor(ui: &mut Ui, w: &mut CommitWindow) {
    let p = palette();
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0.0, p.window_bg);
    ui.painter().rect_stroke(
        area,
        0.0,
        Stroke::new(1.0, p.control_border),
        egui::StrokeKind::Inside,
    );
    let inner = area.shrink(1.0);
    let enabled = w.busy != Some(Busy::Committing);
    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
        widgets::scroll_area(
            ui,
            ScrollArea::vertical()
                .id_salt("commit_message_scroll")
                .auto_shrink([false, false]),
            |ui| {
                let font = FontId::monospace(metrics::MONO_FONT_SIZE);
                let row = ui.fonts_mut(|f| f.row_height(&font));
                let rows = (inner.height() / row).floor().max(1.0) as usize;
                let id = ui.make_persistent_id("commit_message");
                if let Some(at) = w.cursor_to.take() {
                    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    let range = CCursorRange::one(CCursor::new(at));
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(), id);
                }
                let output = ui
                    .add_enabled_ui(enabled, |ui| {
                        TextEdit::multiline(&mut w.message)
                            .id(id)
                            .font(font)
                            .hint_text("Enter commit message")
                            .desired_width(f32::INFINITY)
                            .desired_rows(rows)
                            .frame(Frame::NONE.inner_margin(Margin::symmetric(3, 1)))
                            .show(ui)
                    })
                    .inner;
                if w.focus == Some(Focus::Message) && enabled {
                    ui.memory_mut(|m| m.request_focus(id));
                    w.focus = None;
                }
                if let Some(range) = output.cursor_range {
                    w.cursor = line_and_column(&w.message, range.primary);
                }
                // GE's "Select staged on entering message editor".
                if output.response.response.gained_focus()
                    && w.prefs.select_staged_on_message
                    && !w.entries(Side::Staged).is_empty()
                {
                    w.enter(Side::Staged);
                    ui.ctx().request_repaint();
                }
                output.response.response.accessible_name("Commit message");
            },
        );
    });
    ui.allocate_rect(area, Sense::hover());
}

/// Line and column of a text cursor, from 1.
fn line_and_column(text: &str, cursor: CCursor) -> (usize, usize) {
    text.chars()
        .take(cursor.index.0)
        .fold((1, 1), |(line, column), c| match c {
            '\n' => (line + 1, 1),
            _ => (line, column + 1),
        })
}

/// The question or message in front of the dialog.
fn prompts(ctx: &Context, w: &mut CommitWindow) {
    let Some(mut prompt) = w.prompt.take() else {
        return;
    };
    // An answer that acts would be lost while git runs.
    let idle = w.busy.is_none();
    let yes_no: [(&str, bool); 2] = [("Yes", idle), ("No", true)];
    let answer = match &mut prompt {
        Prompt::Info { title, text, icon } => {
            dialogs::choose(ctx, title, text, *icon, None, &[("OK", true)], 0)
        }
        Prompt::ConfirmAmend => {
            let text = "You are about to rewrite history.\nOnly use Amend if the commit has not \
                        been published yet!\n\nDo you want to continue?";
            dialogs::choose(ctx, "Amend commit", text, Icon::Warning, None, &yes_no, 0)
        }
        Prompt::ConfirmSoftReset => {
            let text = "You are about to rewrite history by Soft Reset to the previous \
                        commit.\nOnly use Amend / Reset if the commit has not been published \
                        yet!\n\nDo you want to continue?";
            dialogs::choose(ctx, "Amend commit", text, Icon::Warning, None, &yes_no, 0)
        }
        Prompt::ConfirmEmptyMerge => {
            let text = "There are no files staged for this commit.\nAre you sure you want to \
                        commit?";
            let title = "There are no staged changes";
            dialogs::choose(ctx, title, text, Icon::Information, None, &yes_no, 0)
        }
        Prompt::NothingStaged => {
            let text = "There aren't any changes in the staging area.\nHow do you want to \
                        proceed?";
            let filtered = !w.lists[Side::Unstaged as usize].filter.is_empty();
            let stage = if filtered {
                "Stage and commit the unstaged files that match your filter"
            } else {
                "Stage and commit all unstaged files"
            };
            let buttons = [
                (stage, idle && !w.visible(Side::Unstaged).is_empty()),
                ("Make an empty commit", idle),
                ("Cancel", true),
            ];
            dialogs::choose(
                ctx,
                "Confirm commit",
                text,
                Icon::Warning,
                None,
                &buttons,
                0,
            )
        }
        Prompt::Validation(text) => {
            let title = "Commit validation";
            dialogs::choose(ctx, title, text, Icon::Warning, None, &yes_no, 0)
        }
        Prompt::ReplaceMessage(_) => {
            let text = "Replace the message you typed?";
            let title = "Commit message";
            dialogs::choose(ctx, title, text, Icon::Warning, None, &yes_no, 1)
        }
        Prompt::DetachedHead => {
            let text = "This commit will be unreferenced when switching to another branch and \
                        can be lost.\n\nDo you want to continue?";
            let buttons = [("Continue", idle), ("Cancel", true)];
            dialogs::choose(
                ctx,
                "Not on a branch",
                text,
                Icon::Warning,
                None,
                &buttons,
                0,
            )
        }
        Prompt::ResetLines { .. } => {
            let text = "Are you sure you want to reset the changes to the selected lines?";
            dialogs::choose(ctx, "Reset changes", text, Icon::Warning, None, &yes_no, 0)
        }
        Prompt::ResetFiles {
            side,
            entries,
            delete_new,
        } => {
            let mut text = "Are you sure you want to reset your changes?\n\nThis will delete any \
                            uncommitted work."
                .to_owned();
            // From the staged list this also throws away the merge of a conflicted file.
            let conflicted: Vec<String> = entries
                .iter()
                .filter(|e| *side == Side::Staged && e.conflict.is_some())
                .map(|e| display(&e.path))
                .collect();
            if !conflicted.is_empty() {
                text.push_str(&format!(
                    "\n\nIn a merge conflict: {}\nResetting discards the conflict and any work on \
                     resolving it.",
                    conflicted.join(", ")
                ));
            }
            let check = CommitWindow::has_new(*side, entries)
                .then_some(("Also delete new files and/or directories", delete_new));
            let buttons = [("Reset", idle), ("Cancel", true)];
            // `FormResetChanges`: `AcceptButton = btnCancel`.
            dialogs::choose(
                ctx,
                "Reset changes",
                &text,
                Icon::Warning,
                check,
                &buttons,
                1,
            )
        }
        Prompt::ConflictMarkers { marked, .. } => {
            let names: Vec<String> = marked.iter().map(display).collect();
            let text = format!(
                "{} file(s) still contain conflict markers. Stage anyway (marks them \
                 resolved)?\n\n{}",
                marked.len(),
                names.join("\n")
            );
            let buttons = [("Stage anyway", idle), ("Cancel", true)];
            let title = "Conflict markers";
            dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1)
        }
        Prompt::ConflictedUnstage { conflicted, .. } => {
            let names: Vec<String> = conflicted.iter().map(display).collect();
            let text = format!(
                "{} file(s) are in a merge conflict; unstaging drops the conflict state (git will \
                 no longer see the conflict). Unstage anyway?\n\n{}",
                conflicted.len(),
                names.join("\n")
            );
            let buttons = [("Unstage anyway", idle), ("Cancel", true)];
            let title = "Merge conflicts";
            dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1)
        }
    };
    let Some(answer) = answer else {
        w.prompt = Some(prompt);
        return;
    };
    // The dialog is drawn on top: the frame after it closed shows what is below.
    ctx.request_repaint();
    match (prompt, answer) {
        (Prompt::ConfirmAmend | Prompt::ConfirmEmptyMerge, Some(0)) => w.check_and_commit(),
        (Prompt::NothingStaged, Some(0)) => w.stage_all_and_commit(),
        (Prompt::NothingStaged, Some(1)) => w.check_and_commit(),
        (Prompt::Validation(_), Some(0)) => w.commit_checked(),
        (Prompt::ReplaceMessage(message), Some(0)) => w.put_message(message),
        (Prompt::DetachedHead, Some(0)) => w.commit(),
        (Prompt::ConfirmSoftReset, Some(0)) => w.reset_soft(),
        (Prompt::ResetLines { diff, lines }, Some(0)) => w.reset_lines(diff, lines),
        (
            Prompt::ResetFiles {
                side,
                entries,
                delete_new,
            },
            Some(0),
        ) => w.reset_files(side, entries, delete_new),
        (
            Prompt::ConflictMarkers {
                paths, then_commit, ..
            },
            Some(0),
        ) => w.stage_with_markers(paths, then_commit),
        (Prompt::ConflictedUnstage { paths, .. }, Some(0)) => w.unstage_conflicted(paths),
        _ => {}
    }
}
