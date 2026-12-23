//! The bar above the history while a merge, rebase, cherry-pick or revert is in progress,
//! files are in conflict or an autostash waits to be saved (GE's `InteractiveGitActionControl`),
//! however it was started. Its
//! buttons follow the table of `OperationState`; [`crate::sequencer_ops`] carries them out.

use std::borrow::Cow;

use egui::{Align, Frame, Layout, Margin, Ui, vec2};
use gitext_git::{Operation, OperationState};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

use crate::Action;
use crate::ops::{OpCommand, operation_title};
use crate::rebase_dialog;
use crate::repo::RepoView;

/// What the bar says about `state`.
fn headline(state: Option<&OperationState>, conflicts: bool) -> String {
    let Some(state) = state else {
        return "There are unresolved merge conflicts.".to_owned();
    };
    let mut text = format!(
        "{} is currently in progress",
        operation_title(state.operation)
    );
    if conflicts {
        text += " with merge conflicts";
    }
    if let Some(progress) = &state.rebase {
        text += &format!(" (step {} of {})", progress.done, progress.total);
    } else if state.remaining > 0 {
        text += &format!(" ({} more to come)", state.remaining);
    }
    text + "."
}

/// What the state needs said besides.
fn note(state: &OperationState) -> Option<&'static str> {
    Some(match state {
        // Said by `cut_note`.
        OperationState {
            interrupted: true, ..
        } => return None,
        OperationState {
            operation: Operation::Am,
            ..
        } => "Continue or abort it with \"git am\" in a terminal.",
        OperationState {
            unstarted: true,
            partly_changed: true,
            ..
        } => {
            "It never started, but the work tree may be partly changed. Abort only forgets it: \
             look at the changes before you go on."
        }
        OperationState {
            unstarted: true, ..
        } => "It never started. Abort only forgets it.",
        OperationState {
            not_applied: true, ..
        } => {
            "git could not start this step, because files were in the way. Move them away, then \
             continue."
        }
        OperationState {
            conflicts: true, ..
        } => return None,
        OperationState { empty: true, .. } => {
            "The commit would be empty. Skip it, or continue to record it anyway."
        }
        OperationState { editing: true, .. } => "Stopped to edit the commit.",
        OperationState {
            no_commit: true, ..
        } => "Nothing is committed (--no-commit): the changes are left staged.",
        _ => return None,
    })
}

/// What is said about a step that was cut off, or that another program is running right now:
/// git's files do not tell.
fn cut_note(state: &OperationState) -> Option<String> {
    state.interrupted.then(|| {
        let what = rebase_dialog::cut_name(state);
        let mut text = format!(
            "The rebase stopped in the middle of {what}, or is still running in another program."
        );
        if state.partly_changed {
            text += " The work tree may be partly changed: Continue is refused until the files \
                     are restored, Skip and Abort discard the changes to tracked files.";
        }
        text + "\n" + &rebase_dialog::cut_warning(state)
    })
}

/// What is said about changes an autostash set aside: with a merge in progress or, `pending`,
/// with nothing in progress that would apply them.
fn autostash_note(state: Option<&OperationState>, pending: bool) -> Option<&'static str> {
    if pending {
        return Some(
            "Your changes were stashed before the merge: they are neither in your files nor in \
             the stash list. Committing the merge (the next commit) applies them again.",
        );
    }
    state
        .is_some_and(|s| s.operation == Operation::Merge && s.autostash)
        .then_some(
            "Your uncommitted changes are stashed (autostash): committing the merge applies them \
             again.",
        )
}

/// Draw the bar, if there is something to say.
pub(crate) fn show(ui: &mut Ui, repo: &RepoView, actions: &mut Vec<Action>) {
    let state = repo.operation();
    let conflicts = repo.status().is_some_and(|s| s.has_conflicts());
    let pending = repo.pending_autostash();
    if state.is_none() && !conflicts && !pending {
        return;
    }
    let p = palette();
    let (fill, color, icon) = if conflicts {
        (p.notice_conflict_bg, p.notice_conflict_fg, Icon::SolveMerge)
    } else {
        (p.notice_bg, p.notice_fg, Icon::Information)
    };
    let headline = if state.is_none() && !conflicts {
        "Changes of yours are set aside (autostash).".to_owned()
    } else {
        headline(state, conflicts)
    };
    Frame::NONE
        .fill(fill)
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            let mut offered = state.map_or_else(Vec::new, buttons);
            if pending {
                offered.push(("Save to stash list", OpCommand::SaveAutostash));
            }
            if conflicts {
                offered.push(("Resolve...", OpCommand::ResolveConflicts));
            }
            let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT + 2.0);
            // Right to left, so the buttons read in GE's order.
            let layout = Layout::right_to_left(Align::Center);
            let subject = state.and_then(|s| s.subject.as_deref());
            let title = |ui: &mut Ui, label: egui::Label| {
                ui.add(icons::image(ui.ctx(), icon));
                let label = ui.add(label);
                if let Some(subject) = subject {
                    label.on_hover_text(subject);
                }
            };
            let mut add = |ui: &mut Ui| {
                for (text, command) in offered.iter().cloned() {
                    if ui.button(text).clicked() {
                        actions.push(Action::Operation(command));
                    }
                }
            };
            let text = egui::RichText::new(&headline).color(color);
            let width = |text: &str| text_width(ui, text) + ui.spacing().item_spacing.x;
            let needed = metrics::ICON_SIZE
                + ui.spacing().item_spacing.x
                + width(&headline)
                + offered
                    .iter()
                    .map(|(text, _)| width(text) + 2.0 * ui.spacing().button_padding.x)
                    .sum::<f32>();
            if needed <= row.x {
                ui.allocate_ui_with_layout(row, layout, |ui| {
                    add(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        title(ui, egui::Label::new(text).truncate());
                    });
                });
            } else {
                // The buttons go under the headline rather than cut it off.
                ui.horizontal(|ui| title(ui, egui::Label::new(text).wrap()));
                ui.allocate_ui_with_layout(row, layout.with_main_wrap(true), add);
            }
            let notes = [
                state.and_then(note).map(Cow::Borrowed),
                state.and_then(cut_note).map(Cow::Owned),
                autostash_note(state, pending).map(Cow::Borrowed),
            ];
            for note in notes.into_iter().flatten() {
                ui.add(egui::Label::new(egui::RichText::new(note.as_ref()).color(color)).wrap());
            }
        });
}

/// How wide `text` is in one line.
fn text_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
    let color = ui.visuals().text_color();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    galley.size().x
}

/// The buttons of the operation, from the right.
fn buttons(state: &OperationState) -> Vec<(&'static str, OpCommand)> {
    let operation = state.operation;
    let mut offered = Vec::new();
    if operation == Operation::Am {
        return offered;
    }
    if operation != Operation::Rebase && !state.unstarted {
        offered.push(("End and keep...", OpCommand::EndAndKeep(operation)));
    }
    offered.push(("Abort", OpCommand::Abort(operation)));
    // A cut off step without a commit has nothing to skip.
    let skippable = !(state.interrupted && state.current.is_none());
    if operation != Operation::Merge && !state.unstarted && skippable {
        offered.push(("Skip", OpCommand::Skip(operation)));
    }
    if !state.conflicts && !state.unstarted {
        offered.push(("Continue", OpCommand::Continue(operation)));
    }
    if operation == Operation::Rebase && !state.unstarted {
        offered.push(("Edit todo...", OpCommand::RebaseTodo));
    }
    offered
}
