//! The bar above the history while a merge, rebase, cherry-pick, revert, `am` or bisect is in
//! progress, files are in conflict or an autostash waits to be saved (GE's
//! `InteractiveGitActionControl`), however it was started. Its buttons follow the table of
//! `OperationState`; [`crate::sequencer_ops`] carries them out.

use gitext_i18n::{Language, language, tr, trf};
use std::borrow::Cow;

use egui::{Align, Frame, Layout, Margin, Ui, vec2};
use gitext_git::{BisectState, ObjectId, Operation, OperationState};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons};

use crate::Action;
use crate::history_tools::ToolCommand;
use crate::ops::{OpCommand, operation_name};
use crate::rebase_dialog;
use crate::repo::RepoView;

/// What the bar says about `state`.
fn headline(state: Option<&OperationState>, conflicts: bool) -> String {
    let Some(state) = state else {
        return tr("There are unresolved merge conflicts.").to_owned();
    };
    // GE's whole sentence, whose full stop comes after what is appended here. Where it has no
    // translation, the name in it stays English too.
    let english = if conflicts {
        "{0} is currently in progress with merge conflicts."
    } else {
        "{0} is currently in progress."
    };
    let language = one_language(&[english]);
    let title = language.tr(operation_name(state.operation));
    let sentence = language.trf(english, &[&title]);
    let mut text = sentence.trim_end_matches(['.', '。']).to_owned();
    // Only numbers where the words around them have no translation.
    let worded = |english: &str| language == Language::ENGLISH || language.tr(english) != english;
    if let Some(progress) = &state.rebase {
        let step = " (step {0} of {1})";
        let args: [&dyn std::fmt::Display; 2] = [&progress.done, &progress.total];
        text += &if worded(step) {
            language.trf(step, &args)
        } else {
            format!(" ({}/{})", progress.done, progress.total)
        };
    } else if state.remaining > 0 {
        let more = " ({0} more to come)";
        text += &if worded(more) {
            language.trf(more, &[&state.remaining])
        } else {
            format!(" (+{})", state.remaining)
        };
    }
    text + "."
}

/// The chosen language if it has all of these texts, which make one sentence, else English.
fn one_language(texts: &[&str]) -> Language {
    let chosen = language();
    if texts.iter().all(|&english| chosen.tr(english) != english) {
        chosen
    } else {
        Language::ENGLISH
    }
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
            staged_before: true,
            ..
        } => tr("No patch was applied, because changes were staged. Abort keeps them."),
        OperationState {
            operation: Operation::Am,
            conflicts: false,
            empty: true,
            ..
        } => tr(
            "Nothing of this patch is staged. Skip it, or apply it by hand, stage the result and \
             continue.",
        ),
        OperationState {
            unstarted: true,
            partly_changed: true,
            ..
        } => tr(
            "It never started, but the work tree may be partly changed. Abort only forgets it: \
             look at the changes before you go on.",
        ),
        OperationState {
            unstarted: true, ..
        } => tr("It never started. Abort only forgets it."),
        OperationState {
            not_applied: true, ..
        } => tr(
            "git could not start this step, because files were in the way. Move them away, then \
             continue.",
        ),
        OperationState {
            conflicts: true, ..
        } => return None,
        OperationState { empty: true, .. } => {
            tr("The commit would be empty. Skip it, or continue to record it anyway.")
        }
        OperationState { editing: true, .. } => tr("Stopped to edit the commit."),
        OperationState {
            no_commit: true, ..
        } => tr("Nothing is committed (--no-commit): the changes are left staged."),
        _ => return None,
    })
}

/// What is said about a step that was cut off, or that another program is running right now:
/// git's files do not tell.
fn cut_note(state: &OperationState) -> Option<String> {
    state.interrupted.then(|| {
        let what = rebase_dialog::cut_name(state);
        let mut text = trf(
            "The rebase stopped in the middle of {0}, or is still running in another program.",
            &[&what],
        );
        if state.partly_changed {
            text += tr(
                " The work tree may be partly changed: Continue is refused until the files \
                     are restored, Skip and Abort discard the changes to tracked files.",
            );
        }
        text + "\n" + &rebase_dialog::cut_warning(state)
    })
}

/// What is said about changes an autostash set aside: with a merge in progress or, `pending`,
/// with nothing in progress that would apply them.
fn autostash_note(state: Option<&OperationState>, pending: bool) -> Option<&'static str> {
    if pending {
        return Some(tr(
            "Your changes were stashed before the merge: they are neither in your files nor in \
             the stash list. Committing the merge (the next commit) applies them again.",
        ));
    }
    state
        .is_some_and(|s| s.operation == Operation::Merge && s.autostash)
        .then_some(tr(
            "Your uncommitted changes are stashed (autostash): committing the merge applies them \
             again.",
        ))
}

/// Draw the bar, if there is something to say.
pub(crate) fn show(ui: &mut Ui, repo: &RepoView, actions: &mut Vec<Action>) {
    let state = repo.operation();
    let conflicts = repo.status().is_some_and(|s| s.has_conflicts());
    let pending = repo.pending_autostash();
    if let Some(bisect) = repo.bisect() {
        bisect_bar(ui, repo, bisect, actions);
    }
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
        tr("Changes of yours are set aside (autostash).").to_owned()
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
                offered.push((tr("Save to stash list"), OpCommand::SaveAutostash));
            }
            if conflicts {
                offered.push((tr("Resolve..."), OpCommand::ResolveConflicts));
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

/// What a bisect says: how far it is, or the commit it found.
fn bisect_text(bisect: &BisectState) -> String {
    if let Some(first) = bisect.first_bad {
        return trf(
            "Bisect found the first bad commit: {0}",
            &[&first.short(10)],
        );
    }
    const RUNNING: &str = "Bisect is currently in progress";
    const LEFT: &str = " ({0} {0:revision|revisions} left to test, roughly {1} {1:step|steps})";
    const SKIPPED: &str = ". Only skipped commits are left: the first bad one is one of {0}";
    const MARK: &str = ". Mark a bad and a good revision to begin";
    let counts = bisect.revisions_left.zip(bisect.steps_left);
    let more = if counts.is_some() {
        Some(LEFT)
    } else if !bisect.candidates.is_empty() {
        Some(SKIPPED)
    } else if bisect.bad.is_none() || bisect.good.is_empty() {
        Some(MARK)
    } else {
        None
    };
    // One language for the whole sentence.
    let language = match more {
        Some(more) => one_language(&[RUNNING, more]),
        None => one_language(&[RUNNING]),
    };
    let mut text = language.tr(RUNNING).to_owned();
    if let Some((revisions, steps)) = counts {
        text += &language.trf(LEFT, &[&revisions, &steps]);
    } else if !bisect.candidates.is_empty() {
        let candidates = bisect
            .candidates
            .iter()
            .map(|id| id.short(10))
            .collect::<Vec<_>>()
            .join(", ");
        text += &language.trf(SKIPPED, &[&candidates]);
    } else if more == Some(MARK) {
        text += language.tr(MARK);
    }
    text + "."
}

/// The bar of a bisect, with the way to the commit it found.
fn bisect_bar(ui: &mut Ui, repo: &RepoView, bisect: &BisectState, actions: &mut Vec<Action>) {
    let p = palette();
    Frame::NONE
        .fill(p.notice_bg)
        .inner_margin(Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.add(icons::image(ui.ctx(), Icon::Bisect));
                let text = egui::RichText::new(bisect_text(bisect)).color(p.notice_fg);
                ui.add(egui::Label::new(text).wrap());
                let found: Option<ObjectId> = bisect.first_bad;
                if let Some(id) = found
                    && repo.index_of(&id).is_some()
                    && ui.button(tr("Go to commit")).clicked()
                {
                    actions.push(Action::GoTo(id));
                }
                let selected = repo.selected.into_iter().collect();
                if ui.button(tr("Bisect...")).clicked() {
                    let command = ToolCommand::Bisect { selected };
                    actions.push(Action::Operation(OpCommand::Tool(command)));
                }
                if ui.button(tr("Stop bisect")).clicked() {
                    let command = OpCommand::Tool(ToolCommand::BisectStop);
                    actions.push(Action::Operation(command));
                }
            });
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
        let apply = OpCommand::Tool(ToolCommand::ApplyPatch);
        offered.push((tr("Apply patch..."), apply));
    }
    if !matches!(operation, Operation::Rebase | Operation::Am) && !state.unstarted {
        offered.push((tr("End and keep..."), OpCommand::EndAndKeep(operation)));
    }
    offered.push((tr("Abort"), OpCommand::Abort(operation)));
    // A cut off step without a commit has nothing to skip.
    let skippable = !(state.interrupted && state.current.is_none());
    if operation != Operation::Merge && !state.unstarted && skippable {
        offered.push((tr("Skip"), OpCommand::Skip(operation)));
    }
    // Continuing an am over changes that were staged before would commit them as a patch.
    let refused = operation == Operation::Am && state.staged_before;
    if !state.conflicts && !state.unstarted && !refused {
        offered.push((tr("Continue"), OpCommand::Continue(operation)));
    }
    if operation == Operation::Rebase && !state.unstarted {
        offered.push((tr("Edit todo..."), OpCommand::RebaseTodo));
    }
    offered
}
