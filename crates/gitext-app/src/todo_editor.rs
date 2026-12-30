//! The todo list of an interactive rebase. GE hands git's file to an editor; here it is a list:
//! an action per commit (by combo box or by the letters of git's file), moving by button, keys or
//! drag, the messages of `reword` and `squash` typed up front, and the commit beside it. It
//! edits the list before a rebase starts, and the steps left of a stopped one.
//!
//! Lines that keep the structure of `--rebase-merges` (`label`, `reset`, `merge`), and the `exec`
//! lines of a message under way, stay where they are: commits move only between them.

use gitext_i18n::{tr, trf};
use std::collections::BTreeSet;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align2, Context, EventFilter, FontId, Frame, Id, Key, Modifiers, Popup, Rect, Response,
    ScrollArea, Sense, Stroke, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use gitext_git::{RebaseOptions, TodoCommand, TodoItem, TodoList};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::branch_dialogs::{DropDown, error_line};
use crate::dialogs;
use crate::fmt;
use crate::rebase_dialog::{CommitDetails, RebaseDialog, TodoData};
use crate::sequencer_dialogs::DialogResult;

const WIDTH: f32 = 880.0;
const ROW_HEIGHT: f32 = 22.0;
const COMBO_WIDTH: f32 = 90.0;
const DETAILS_HEIGHT: f32 = 160.0;

const COMMIT_COMMANDS: [TodoCommand; 6] = [
    TodoCommand::Pick,
    TodoCommand::Reword,
    TodoCommand::Edit,
    TodoCommand::Squash,
    TodoCommand::Fixup,
    TodoCommand::Drop,
];
const MERGE_COMMANDS: [TodoCommand; 2] = [TodoCommand::Merge, TodoCommand::MergeReword];

/// git's word for a command.
fn word(command: TodoCommand) -> &'static str {
    use TodoCommand as C;
    match command {
        C::Pick => "pick",
        C::Reword => "reword",
        C::Edit => "edit",
        C::Squash => "squash",
        C::Fixup => "fixup",
        C::FixupMessage => "fixup -C",
        C::FixupEditMessage => "fixup -c",
        C::Drop => "drop",
        C::Exec => "exec",
        C::Break => "break",
        C::Label => "label",
        C::Reset => "reset",
        C::Merge => "merge",
        C::MergeReword => "merge -c",
        C::UpdateRef => "update-ref",
        C::Noop => "noop",
    }
}

/// Melds into the commit before it.
fn melds(command: TodoCommand) -> bool {
    use TodoCommand as C;
    matches!(
        command,
        C::Squash | C::Fixup | C::FixupMessage | C::FixupEditMessage
    )
}

/// Makes a commit of its own.
fn heads(command: TodoCommand) -> bool {
    use TodoCommand as C;
    matches!(
        command,
        C::Pick | C::Reword | C::Edit | C::Merge | C::MergeReword
    )
}

fn is_merge(command: TodoCommand) -> bool {
    matches!(command, TodoCommand::Merge | TodoCommand::MergeReword)
}

#[derive(Clone, Debug)]
struct Row {
    item: TodoItem,
    /// What it is to do now.
    command: TodoCommand,
    /// What it did in the list as read.
    was: TodoCommand,
    /// A message the user typed.
    typed: Option<String>,
    /// Stays the same when the row moves.
    key: usize,
}

impl Row {
    /// A step of a commit, whose action can be chosen and which can be moved.
    fn is_commit(&self) -> bool {
        self.item.commit.is_some() && !is_merge(self.was)
    }

    /// Commits do not move past it.
    fn is_fixed(&self, rebase_merges: bool) -> bool {
        use TodoCommand as C;
        match self.was {
            C::UpdateRef => rebase_merges,
            _ => !self.is_commit(),
        }
    }
}

/// What the list is edited for.
pub(crate) enum Purpose {
    /// A rebase about to start; `back` is the dialog it came from.
    Start {
        options: RebaseOptions,
        back: Option<Box<RebaseDialog>>,
    },
    /// The steps left of a stopped rebase.
    Remaining,
}

pub(crate) struct TodoEditor {
    data: Box<TodoData>,
    purpose: Purpose,
    rows: Vec<Row>,
    /// Keys of the selected rows.
    selection: BTreeSet<usize>,
    /// The key of the row the keyboard is at, and of the one a range started at.
    cursor: usize,
    anchor: usize,
    /// The pointer drags the selection.
    dragging: bool,
    error: Option<String>,
    /// Give the list the keyboard.
    focus: bool,
    /// Scroll to the cursor.
    reveal: bool,
}

impl TodoEditor {
    pub(crate) fn new(data: Box<TodoData>, purpose: Purpose) -> Self {
        let rows: Vec<Row> = data
            .list
            .items
            .iter()
            .enumerate()
            .map(|(key, item)| {
                // A step with a message of its own is a reword.
                let command = match item.command {
                    TodoCommand::Pick if item.message.is_some() => TodoCommand::Reword,
                    TodoCommand::Merge if item.message.is_some() => TodoCommand::MergeReword,
                    other => other,
                };
                Row {
                    item: item.clone(),
                    command,
                    was: command,
                    typed: None,
                    key,
                }
            })
            .collect();
        let first = rows.iter().find(|r| r.is_commit()).map_or(0, |r| r.key);
        Self {
            data,
            purpose,
            rows,
            selection: BTreeSet::from([first]),
            cursor: first,
            anchor: first,
            dragging: false,
            error: None,
            focus: true,
            reveal: false,
        }
    }

    /// The dialog to go back to on Cancel.
    pub(crate) fn take_back(&mut self) -> Option<Box<RebaseDialog>> {
        match &mut self.purpose {
            Purpose::Start { back, .. } => back.take(),
            Purpose::Remaining => None,
        }
    }

    /// Whether leaving loses something the user did.
    pub(crate) fn is_changed(&self) -> bool {
        self.rows
            .iter()
            .enumerate()
            .any(|(at, r)| r.key != at || r.command != r.was || r.typed.is_some())
    }

    fn rebase_merges(&self) -> bool {
        self.rows
            .iter()
            .any(|r| matches!(r.was, TodoCommand::Label | TodoCommand::Reset) || is_merge(r.was))
    }

    fn at(&self, key: usize) -> usize {
        self.rows.iter().position(|r| r.key == key).unwrap_or(0)
    }

    fn details(&self, row: &Row) -> Option<&CommitDetails> {
        self.data.commits.get(&row.item.commit?)
    }

    fn message_of(&self, row: &Row) -> String {
        self.details(row)
            .map_or_else(|| row.item.subject.clone(), |d| d.message.clone())
    }

    /// The rows that make one commit together with the row `at`: the step that makes it, and
    /// what melds into it, dropped ones in between.
    fn group(&self, at: usize) -> Vec<usize> {
        let passes = |c: TodoCommand| matches!(c, TodoCommand::Drop | TodoCommand::Noop);
        let command = self.rows[at].command;
        if !heads(command) && !melds(command) {
            return Vec::new();
        }
        let mut start = at;
        if melds(command) {
            for i in (0..at).rev() {
                let c = self.rows[i].command;
                if heads(c) || melds(c) {
                    start = i;
                    if heads(c) {
                        break;
                    }
                } else if !passes(c) {
                    break;
                }
            }
        }
        let mut group = vec![start];
        for (i, row) in self.rows.iter().enumerate().skip(start + 1) {
            let c = row.command;
            if melds(c) {
                group.push(i);
            } else if !passes(c) {
                break;
            }
        }
        group
    }

    /// The message of the group as git would combine it: what the editor starts with.
    fn combined(&self, group: &[usize]) -> String {
        // git leaves out the line that says where a `squash!` or `fixup!` commit belongs.
        let unmarked = |message: String| {
            let first = message.lines().next().unwrap_or_default();
            if ["squash!", "fixup!", "amend!"]
                .iter()
                .any(|m| first.starts_with(m))
            {
                message
                    .split_once('\n')
                    .map_or(String::new(), |(_, rest)| rest.trim().to_owned())
            } else {
                message
            }
        };
        let mut parts = Vec::new();
        for &i in group {
            let row = &self.rows[i];
            use TodoCommand as C;
            match row.command {
                C::Squash => parts.push(unmarked(self.message_of(row))),
                C::FixupMessage | C::FixupEditMessage => {
                    parts = vec![unmarked(self.message_of(row))];
                }
                C::Fixup => {}
                _ => parts.push(self.message_of(row)),
            }
        }
        parts.retain(|p| !p.trim().is_empty());
        parts.join("\n\n")
    }

    /// The message of the group, if the list is to say one.
    fn group_message(&self, group: &[usize]) -> Option<String> {
        use TodoCommand as C;
        let rows = || group.iter().map(|&i| &self.rows[i]);
        let asked = rows().any(|r| matches!(r.command, C::Reword | C::MergeReword | C::Squash));
        // One that came with the list stays while its step does.
        let read = rows()
            .rev()
            .filter(|r| r.command == r.was)
            .find_map(|r| r.item.message.clone());
        if !asked && read.is_none() {
            return None;
        }
        rows().rev().find_map(|r| r.typed.clone()).or(read)
    }

    /// The row a group's message is put on.
    fn owner(&self, group: &[usize]) -> Option<usize> {
        let takes = |i: &usize| self.rows[*i].command.takes_message();
        group
            .iter()
            .rev()
            .copied()
            .find(|&i| self.rows[i].command == TodoCommand::Squash)
            .or_else(|| group.first().copied().filter(takes))
            .or_else(|| group.iter().copied().find(takes))
    }

    fn set_message(&mut self, at: usize, text: String) {
        let group = self.group(at);
        let Some(owner) = self.owner(&group) else {
            return;
        };
        for i in group {
            self.rows[i].typed = None;
        }
        self.rows[owner].typed = Some(text);
    }

    /// The list as git gets it.
    fn list(&self) -> TodoList {
        let mut list = self.data.list.clone();
        list.items = self
            .rows
            .iter()
            .map(|r| {
                let mut item = r.item.clone();
                item.command = r.command;
                item.message = None;
                item
            })
            .collect();
        for at in 0..self.rows.len() {
            let group = self.group(at);
            if group.first() == Some(&at)
                && let Some(message) = self.group_message(&group)
                && let Some(owner) = self.owner(&group)
            {
                list.items[owner].message = Some(message);
            }
        }
        list
    }

    /// The row melds, and there is no commit before it to meld into.
    fn nothing_to_meld_into(&self, at: usize) -> bool {
        use TodoCommand as C;
        if !melds(self.rows[at].command) {
            return false;
        }
        for row in self.rows[..at].iter().rev() {
            match row.command {
                c if heads(c) => return false,
                C::Label | C::Reset | C::UpdateRef => return true,
                _ => {}
            }
        }
        // The steps left may go on with a commit that is made already.
        let made = matches!(self.purpose, Purpose::Remaining)
            && self
                .data
                .list
                .items
                .iter()
                .find(|i| heads(i.command) || melds(i.command))
                .is_some_and(|i| melds(i.command));
        !made
    }

    /// Why git would not take the list, or would do what nobody wants.
    fn check(&self) -> Result<(), String> {
        let remaining = matches!(self.purpose, Purpose::Remaining);
        // A list without commits (`noop`) only moves the branch, which is fine.
        if !remaining
            && self.rows.iter().any(Row::is_commit)
            && !self
                .rows
                .iter()
                .any(|r| heads(r.command) || melds(r.command))
        {
            return Err(tr(
                "Every commit is dropped: nothing would be left to rebase. Keep at least one, or \
                 reset the branch instead.",
            )
            .to_owned());
        }
        if let Some(at) = (0..self.rows.len()).find(|&at| self.nothing_to_meld_into(at)) {
            let row = &self.rows[at];
            return Err(trf(
                "'{0}' cannot be the first: there is no commit before \"{1}\" to meld it into. \
                 Move it below another commit, or pick it.",
                &[&word(row.command), &row.item.subject],
            ));
        }
        for at in 0..self.rows.len() {
            let group = self.group(at);
            if group.first() == Some(&at)
                && self
                    .group_message(&group)
                    .is_some_and(|m| m.trim().is_empty())
            {
                return Err(trf(
                    "The message of \"{0}\" is empty.",
                    &[&self.rows[at].item.subject],
                ));
            }
        }
        Ok(())
    }

    fn dropped(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.command == TodoCommand::Drop && r.was != TodoCommand::Drop)
            .count()
    }

    /// How many commits that are on a remote get rewritten: those after the first one that is
    /// not taken over as it is.
    fn rewritten_pushed(&self) -> usize {
        let Purpose::Start { options, .. } = &self.purpose else {
            return 0;
        };
        let forced = options.ignore_date || options.committer_date_is_author_date;
        let mut base = self.data.onto.filter(|_| !forced);
        let mut kept = 0;
        for row in &self.rows {
            use TodoCommand as C;
            match row.command {
                C::Label | C::UpdateRef => kept += 1,
                C::Reset if row.item.argument == "onto" => {
                    base = self.data.onto.filter(|_| !forced);
                    kept += 1;
                }
                C::Pick
                    if row.typed.is_none()
                        && base.is_some()
                        && self.details(row).and_then(|d| d.parents.first().copied()) == base =>
                {
                    base = row.item.commit;
                    kept += 1;
                }
                _ => break,
            }
        }
        self.rows[kept..]
            .iter()
            .filter_map(|r| r.item.commit)
            .filter(|c| self.data.pushed.contains(c))
            .count()
    }

    fn set_command(&mut self, command: TodoCommand) {
        for row in &mut self.rows {
            if !self.selection.contains(&row.key) {
                continue;
            }
            let fits = if is_merge(row.was) {
                MERGE_COMMANDS.contains(&command)
            } else {
                row.is_commit() && COMMIT_COMMANDS.contains(&command)
            };
            if fits {
                row.command = command;
                self.error = None;
            }
        }
    }

    /// Move the selected commits by one, `down` or up.
    fn shift(&mut self, down: bool) {
        let merges = self.rebase_merges();
        let len = self.rows.len();
        let order: Vec<usize> = if down {
            (0..len.saturating_sub(1)).rev().collect()
        } else {
            (1..len).collect()
        };
        for at in order {
            let to = if down { at + 1 } else { at - 1 };
            let selected = |i: usize| self.selection.contains(&self.rows[i].key);
            if selected(at)
                && !selected(to)
                && !self.rows[at].is_fixed(merges)
                && !self.rows[to].is_fixed(merges)
            {
                self.rows.swap(at, to);
                self.error = None;
            }
        }
        self.reveal = true;
    }

    /// Move the selected commits before the row `before` (the end if it is the length).
    fn move_to(&mut self, before: usize) {
        let merges = self.rebase_merges();
        let picked: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.selection.contains(&self.rows[i].key))
            .collect();
        let (Some(&first), Some(&last)) = (picked.first(), picked.last()) else {
            return;
        };
        // Everything that is moved over stays between the same fixed lines.
        let span = first.min(before)..(last + 1).max(before);
        if self.rows[span.clone()].iter().any(|r| r.is_fixed(merges)) {
            self.error = Some(
                tr("Commits cannot be moved across the lines that keep the branch structure.")
                    .to_owned(),
            );
            return;
        }
        let before = before - picked.iter().filter(|&&i| i < before).count();
        let mut moved = Vec::with_capacity(picked.len());
        for &i in picked.iter().rev() {
            moved.push(self.rows.remove(i));
        }
        moved.reverse();
        self.rows.splice(before..before, moved);
        self.error = None;
    }

    /// Select the row `at` as a click with `modifiers` does.
    fn select(&mut self, at: usize, modifiers: Modifiers) {
        let key = self.rows[at].key;
        if modifiers.shift {
            let from = self.at(self.anchor);
            self.selection = (from.min(at)..=from.max(at))
                .map(|i| self.rows[i].key)
                .collect();
        } else if modifiers.command {
            if !self.selection.remove(&key) || self.selection.is_empty() {
                self.selection.insert(key);
            }
            self.anchor = key;
        } else {
            self.selection = BTreeSet::from([key]);
            self.anchor = key;
        }
        self.cursor = key;
    }

    fn keys(&mut self, ui: &mut Ui) {
        const LETTERS: [(Key, TodoCommand); 6] = [
            (Key::P, TodoCommand::Pick),
            (Key::R, TodoCommand::Reword),
            (Key::E, TodoCommand::Edit),
            (Key::S, TodoCommand::Squash),
            (Key::F, TodoCommand::Fixup),
            (Key::D, TodoCommand::Drop),
        ];
        if self.rows.is_empty() {
            return;
        }
        let end = self.rows.len() - 1;
        let at = self.at(self.cursor);
        let mut command = None;
        let mut moved = None;
        let mut go = None;
        let mut all = false;
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::ALT, Key::ArrowUp) {
                moved = Some(false);
            } else if i.consume_key(Modifiers::ALT, Key::ArrowDown) {
                moved = Some(true);
            }
            for (key, to) in [
                (Key::ArrowUp, at.saturating_sub(1)),
                (Key::ArrowDown, (at + 1).min(end)),
                (Key::Home, 0),
                (Key::End, end),
            ] {
                if i.consume_key(Modifiers::SHIFT, key) {
                    go = Some((to, Modifiers::SHIFT));
                } else if i.consume_key(Modifiers::NONE, key) {
                    go = Some((to, Modifiers::NONE));
                }
            }
            all = i.consume_key(Modifiers::COMMAND, Key::A);
            for (key, value) in LETTERS {
                if i.modifiers.is_none() && i.consume_key(Modifiers::NONE, key) {
                    command = Some(value);
                }
            }
            if i.consume_key(Modifiers::NONE, Key::Delete) {
                command = Some(TodoCommand::Drop);
            }
        });
        // A merge is reworded by the same letters.
        let merges_only = self
            .rows
            .iter()
            .filter(|r| self.selection.contains(&r.key))
            .all(|r| is_merge(r.was));
        if merges_only {
            command = match command {
                Some(TodoCommand::Pick) => Some(TodoCommand::Merge),
                Some(TodoCommand::Reword) => Some(TodoCommand::MergeReword),
                other => other,
            };
        }
        if let Some(command) = command {
            self.set_command(command);
        }
        if let Some(down) = moved {
            self.shift(down);
        }
        if let Some((to, modifiers)) = go {
            self.select(to, modifiers);
            self.reveal = true;
        }
        if all {
            self.selection = self.rows.iter().map(|r| r.key).collect();
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> DialogResult {
        let title = match self.purpose {
            Purpose::Start { .. } => tr("Interactive Rebase"),
            Purpose::Remaining => tr("Rebase"),
        };
        let width = WIDTH.min(ctx.content_rect().width() - 30.0);
        let (result, close) = dialogs::dialog(ctx, "todo_dialog", title, width, |ui| {
            if covered {
                ui.disable();
            }
            self.form(ui, covered)
        });
        if covered {
            DialogResult::Open
        } else if close && matches!(result, DialogResult::Open) {
            DialogResult::Close
        } else {
            result
        }
    }

    fn form(&mut self, ui: &mut Ui, covered: bool) -> DialogResult {
        ui.label(format!("{}:", self.data.what));
        ui.label(tr(
            "Applied from top to bottom: the oldest commit is first. Keys: P pick, R reword, E \
             edit, S squash, F fixup, D drop, Alt+Up and Alt+Down move.",
        ));
        if self.rebase_merges() {
            ui.label(tr(
                "The label, reset and merge lines keep the branch structure: commits move only \
                 between them.",
            ));
        }
        ui.horizontal(|ui| {
            if ui.button(tr("Move Up")).clicked() {
                self.shift(false);
                self.focus = true;
            }
            if ui.button(tr("Move Down")).clicked() {
                self.shift(true);
                self.focus = true;
            }
        });
        // What the rest of the dialog takes, so that it keeps a margin in the window.
        let mut around = 360.0;
        if self.rebase_merges() {
            around += 20.0;
        }
        if self.error.is_some() {
            around += 36.0;
        }
        let height = (ui.ctx().content_rect().height() - around).clamp(90.0, 300.0);
        self.list_view(ui, height, covered);
        ui.add_space(6.0);
        self.lower(ui);
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        ui.add_space(6.0);
        self.buttons(ui)
    }

    fn list_view(&mut self, ui: &mut Ui, height: f32, covered: bool) {
        let list = ui.make_persistent_id("todo_list");
        let focused = ui.memory(|m| m.has_focus(list));
        // Asked for until the list has it: a window that just opened may not take it at once.
        if self.focus && !covered {
            self.focus = !focused;
            if !focused {
                ui.memory_mut(|m| m.request_focus(list));
                ui.ctx().request_repaint();
            }
        }
        if focused && !covered && !Popup::is_any_open(ui.ctx()) {
            ui.memory_mut(|m| {
                let filter = EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                };
                m.set_focus_lock_filter(list, filter);
            });
            self.keys(ui);
        }
        let border = if focused {
            palette().focus_border
        } else {
            palette().control_border
        };
        Frame::NONE
            .fill(palette().window_bg)
            .stroke(Stroke::new(1.0, border))
            .show(ui, |ui| {
                let area = ui.available_rect_before_wrap();
                ui.interact(area, list, Sense::focusable_noninteractive());
                let area = ScrollArea::vertical()
                    .id_salt("todo_rows")
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false]);
                widgets::scroll_area(ui, area, |ui| self.rows_view(ui, list));
            });
    }

    fn rows_view(&mut self, ui: &mut Ui, list: Id) {
        ui.spacing_mut().item_spacing.y = 0.0;
        if self.rows.is_empty() {
            ui.label(tr("No steps are left after the current one."));
            return;
        }
        let modifiers = ui.input(|i| i.modifiers);
        let reveal = std::mem::take(&mut self.reveal);
        let mut rects = Vec::with_capacity(self.rows.len());
        let (mut clicked, mut dragged, mut stopped) = (None, None, false);
        let mut chosen = None;
        for at in 0..self.rows.len() {
            let size = vec2(ui.available_width(), ROW_HEIGHT);
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let row = &self.rows[at];
            // Not focusable: Tab leaves the list for the message field.
            let response = ui.interact(rect, Id::unique(("todo_row", row.key)), {
                Sense::CLICK | Sense::DRAG
            });
            let selected = self.selection.contains(&row.key);
            let label = format!("{} {}", word(row.command), self.text_of(row));
            response.widget_info(|| {
                WidgetInfo::selected(egui::Role::ListItem, true, selected, label.clone())
            });
            if response.clicked() {
                clicked = Some(at);
            }
            if response.drag_started() {
                dragged = Some(at);
            }
            stopped |= response.drag_stopped();
            if reveal && row.key == self.cursor {
                response.scroll_to_me(None);
            }
            if ui.is_rect_visible(rect) {
                self.paint_row(ui, rect, row, selected, &response);
                if let Some(command) = self.action(ui, rect, row) {
                    chosen = Some((at, command));
                }
            }
            rects.push(rect);
        }
        if let Some(at) = clicked {
            self.select(at, modifiers);
            ui.memory_mut(|m| m.request_focus(list));
        }
        if let Some(at) = dragged {
            if !self.selection.contains(&self.rows[at].key) {
                self.select(at, Modifiers::NONE);
            }
            self.dragging = true;
            ui.memory_mut(|m| m.request_focus(list));
        }
        if let Some((at, command)) = chosen {
            if !self.selection.contains(&self.rows[at].key) {
                self.select(at, Modifiers::NONE);
            }
            self.set_command(command);
            ui.memory_mut(|m| m.request_focus(list));
        }
        if self.dragging
            && let Some(pointer) = ui.input(|i| i.pointer.latest_pos())
        {
            let before = rects.iter().filter(|r| r.center().y < pointer.y).count();
            let y = rects
                .get(before)
                .map_or_else(|| rects[rects.len() - 1].bottom(), |r| r.top());
            let x = rects[0].x_range();
            ui.painter().hline(x, y, Stroke::new(2.0, palette().accent));
            if stopped {
                self.move_to(before);
            }
        }
        if stopped {
            self.dragging = false;
        }
    }

    /// The commit's subject, or what a line without commit says.
    fn text_of(&self, row: &Row) -> String {
        if row.item.commit.is_some() && row.item.argument.is_empty() {
            row.item.subject.clone()
        } else if is_merge(row.was) {
            format!("{} ({})", row.item.subject, row.item.argument)
        } else if row.item.subject.is_empty() {
            row.item.argument.clone()
        } else {
            format!("{} ({})", row.item.argument, row.item.subject)
        }
    }

    fn paint_row(&self, ui: &Ui, rect: Rect, row: &Row, selected: bool, response: &Response) {
        let p = palette();
        if selected {
            ui.painter().rect_filled(rect, 0.0, p.grid_row_selected);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, p.grid_row_hover);
        }
        let dropped = row.command == TodoCommand::Drop;
        let color = if selected {
            p.grid_row_selected_text
        } else if dropped || !row.is_commit() && !is_merge(row.was) {
            p.text_muted
        } else {
            p.text
        };
        let format = TextFormat {
            font_id: FontId::proportional(metrics::UI_FONT_SIZE),
            color,
            strikethrough: if dropped {
                Stroke::new(1.0, color)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        let cell = |from: f32, to: f32, text: String| {
            let mut job = LayoutJob::single_section(text, format.clone());
            job.wrap = egui::text::TextWrapping::truncate_at_width((to - from - 6.0).max(0.0));
            let galley = ui.painter().layout_job(job);
            let pos = pos2(rect.left() + from, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(pos, galley, color);
        };
        let start = COMBO_WIDTH + 14.0;
        let width = rect.width();
        let Some(details) = self.details(row).filter(|_| row.item.commit.is_some()) else {
            cell(start, width, self.text_of(row));
            return;
        };
        let id = row.item.commit.map(|c| c.short(8)).unwrap_or_default();
        let date = fmt::relative_date(fmt::now_unix(), details.time);
        let (author_at, date_at) = (width - 230.0, width - 110.0);
        cell(start, start + 70.0, id);
        cell(start + 70.0, author_at, self.text_of(row));
        cell(author_at, date_at, details.author.clone());
        cell(date_at, width, date);
    }

    /// The action of a row: a combo box for a commit or merge, else git's word.
    fn action(&self, ui: &mut Ui, rect: Rect, row: &Row) -> Option<TodoCommand> {
        let cell = Rect::from_min_size(
            rect.min + vec2(4.0, 2.0),
            vec2(COMBO_WIDTH, rect.height() - 4.0),
        );
        let commands: &[TodoCommand] = if is_merge(row.was) {
            &MERGE_COMMANDS
        } else if row.is_commit() {
            &COMMIT_COMMANDS
        } else {
            let color = if self.selection.contains(&row.key) {
                palette().grid_row_selected_text
            } else {
                palette().text_muted
            };
            ui.painter().text(
                pos2(cell.left() + 4.0, rect.center().y),
                Align2::LEFT_CENTER,
                word(row.command),
                FontId::proportional(metrics::UI_FONT_SIZE),
                color,
            );
            return None;
        };
        let builder = UiBuilder::new()
            .id_salt(("todo_action", row.key))
            .max_rect(cell);
        // A child that takes no room: a scope would move the next row up to the box.
        let mut ui = ui.new_child(builder);
        let items: Vec<String> = commands.iter().map(|&c| word(c).to_owned()).collect();
        let name = trf("Action of {0}", &[&row.item.subject]);
        let (_, picked) = DropDown {
            id: Id::unique(("todo_combo", row.key)),
            size: cell.size() - vec2(8.0, 0.0),
            name: &name,
            shown: word(row.command),
            current: commands.iter().position(|&c| c == row.command),
            focusable: false,
        }
        .show(&mut ui, &items);
        picked.map(|i| commands[i])
    }

    /// The message of the row at the cursor, and its commit.
    fn lower(&mut self, ui: &mut Ui) {
        let size = vec2(ui.available_width(), DETAILS_HEIGHT);
        let at = (!self.rows.is_empty()).then(|| self.at(self.cursor));
        ui.allocate_ui(size, |ui| {
            ui.set_min_size(size);
            let Some(at) = at else { return };
            ui.columns(2, |columns| {
                self.message_editor(&mut columns[0], at);
                self.commit_view(&mut columns[1], at);
            });
        });
    }

    fn message_editor(&mut self, ui: &mut Ui, at: usize) {
        use TodoCommand as C;
        if self.nothing_to_meld_into(at) {
            ui.label(tr(
                "There is no commit above to meld this one into. Move it below another commit, or \
                 pick it.",
            ));
            return;
        }
        let group = self.group(at);
        let asked = group.iter().any(|&i| {
            let row = &self.rows[i];
            matches!(row.command, C::Reword | C::MergeReword | C::Squash)
                || row.command == row.was && row.item.message.is_some()
        });
        let owner = self.owner(&group).filter(|_| asked);
        let Some(owner) = owner else {
            let hint = match self.rows[at].command {
                C::Drop => tr("The commit is left out."),
                C::Edit => tr("The rebase stops after this commit for you to change it."),
                C::Fixup => tr("Melded into the commit above, whose message stays."),
                _ => tr("Choose \"reword\" or \"squash\" to write a message here."),
            };
            ui.label(hint);
            return;
        };
        let commits = group.iter().filter(|&&i| self.rows[i].command != C::Drop);
        let count = commits.count();
        let label = ui.label(if count > 1 {
            trf("Message of the {0} commits squashed into one:", &[&count])
        } else {
            tr("Message:").to_owned()
        });
        let mut text = self
            .group_message(&group)
            .unwrap_or_else(|| self.combined(&group));
        let key = self.rows[owner].key;
        widgets::scroll_area(
            ui,
            ScrollArea::vertical()
                .id_salt("todo_message_scroll")
                .max_height(DETAILS_HEIGHT - 24.0),
            |ui| {
                let field = TextEdit::multiline(&mut text)
                    .id(Id::unique(("todo_message", key)))
                    .desired_rows(7)
                    .desired_width(f32::INFINITY)
                    // Tab goes on to the buttons.
                    .lock_focus(false);
                if ui.add(field).labelled_by(label.id).changed() {
                    self.set_message(at, text.clone());
                    self.error = None;
                }
            },
        );
    }

    fn commit_view(&self, ui: &mut Ui, at: usize) {
        let row = &self.rows[at];
        let Some(details) = self.details(row) else {
            return;
        };
        let id = row.item.commit.map(|c| c.short(10)).unwrap_or_default();
        widgets::scroll_area(
            ui,
            ScrollArea::vertical()
                .id_salt(("todo_details", row.key))
                .max_height(DETAILS_HEIGHT)
                .auto_shrink([false, false]),
            |ui| {
                ui.label(trf(
                    "Commit {0} by {1} <{2}>",
                    &[&id, &details.author, &details.email],
                ));
                if row
                    .item
                    .commit
                    .is_some_and(|c| self.data.pushed.contains(&c))
                {
                    ui.label(tr("It is on a remote already."));
                }
                ui.add_space(4.0);
                ui.add(egui::Label::new(&details.message).wrap());
                ui.add_space(4.0);
                for (status, path) in &details.files {
                    ui.label(format!("{status}  {path}"));
                }
            },
        );
    }

    fn buttons(&mut self, ui: &mut Ui) -> DialogResult {
        let dropped = self.dropped();
        let name = match self.purpose {
            Purpose::Start { .. } => tr("Rebase"),
            Purpose::Remaining => tr("Save todo list"),
        };
        let text = match dropped {
            0 => name.to_owned(),
            1 => trf("{0} (drop 1 commit)", &[&name]),
            n => trf("{0} (drop {1} commits)", &[&name, &n]),
        };
        let cancel = match self.purpose {
            Purpose::Remaining if !self.is_changed() => tr("Close"),
            _ => tr("Cancel"),
        };
        let mut result = DialogResult::Open;
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            if ui.add(egui::Button::new(cancel).min_size(size)).clicked() {
                result = DialogResult::Close;
            }
            let usable = match self.purpose {
                Purpose::Start { .. } => true,
                Purpose::Remaining => self.is_changed(),
            };
            let start = egui::Button::new(text).min_size(size);
            if ui.add_enabled(usable, start).clicked() {
                result = self.submit();
            }
        });
        result
    }

    fn submit(&mut self) -> DialogResult {
        if let Err(e) = self.check() {
            self.error = Some(e);
            self.focus = true;
            return DialogResult::Open;
        }
        self.error = None;
        match &self.purpose {
            Purpose::Start { options, .. } => DialogResult::Start {
                options: options.clone(),
                todo: self.list(),
                pushed: self.rewritten_pushed(),
            },
            Purpose::Remaining => DialogResult::SaveTodo(self.list()),
        }
    }
}
