//! The question before the main window closes while git changes something (quitting stops it
//! halfway) or an editor holds unsaved text. A signal (SIGTERM at a shutdown) is not asked about:
//! the process just ends.

use gitext_i18n::{tr, trf};
use std::path::PathBuf;

use egui::{Align, Context, Layout, ViewportCommand, vec2};
use gitext_git::running_writes;
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, icons};

use crate::dialogs;

const ID: &str = "quit_question";

#[derive(Default)]
pub(crate) struct Quit {
    /// The text of the question, while it is asked.
    question: Option<String>,
    /// The user chose to quit: the window may close.
    confirmed: bool,
    /// Only commands below this directory count: the headless tests run many applications in
    /// one process.
    pub(crate) below: Option<PathBuf>,
}

impl Quit {
    /// Whether the question is open.
    pub(crate) fn is_asking(&self) -> bool {
        self.question.is_some()
    }

    /// Keep the window from closing while git writes or `unsaved` names what would be lost,
    /// and ask. Call this before anything else draws, so that the question takes the keys.
    pub(crate) fn show(&mut self, ctx: &Context, unsaved: Option<&str>) {
        if !self.confirmed
            && ctx.input(|i| i.viewport().close_requested())
            && let Some(question) = self.ask(unsaved)
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // Also over a command of another window, which the main one may not be seen behind.
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            if self.question.is_none() {
                ctx.memory_mut(|m| {
                    if let Some(focused) = m.focused() {
                        m.surrender_focus(focused);
                    }
                });
            }
            self.question = Some(question);
        }
        let Some(question) = &self.question else {
            return;
        };
        let (answer, close) = dialogs::dialog(ctx, ID, tr("Quit"), 420.0, |ui| {
            ui.horizontal_top(|ui| {
                ui.add(icons::image(ui.ctx(), Icon::Warning));
                ui.add_space(6.0);
                ui.add(egui::Label::new(question).wrap());
            });
            ui.add_space(10.0);
            let mut answer = None;
            // A row of its own height, as in the other question boxes: the labels are centred.
            let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                let cancel = ui.add(egui::Button::new(tr("Cancel")).min_size(size));
                dialogs::default_focus(ui, &cancel, ID);
                let quit = ui.add(egui::Button::new(tr("Quit")).min_size(size));
                if cancel.clicked() {
                    answer = Some(false);
                } else if quit.clicked() {
                    answer = Some(true);
                }
            });
            answer
        });
        if answer == Some(true) {
            self.question = None;
            self.confirmed = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if answer == Some(false) || close {
            self.question = None;
        }
    }

    /// What to ask, if something would be lost now.
    fn ask(&self, unsaved: Option<&str>) -> Option<String> {
        let mut names: Vec<String> = Vec::new();
        for git in running_writes() {
            let name = format!("git {}", git.command);
            let counts = self.below.as_ref().is_none_or(|d| git.cwd.starts_with(d));
            if counts && !names.contains(&name) {
                names.push(name);
            }
        }
        let running = match names.as_slice() {
            [] => None,
            [name] => Some(trf(
                "{0} is still running. Quitting stops it halfway.",
                &[&name],
            )),
            [first @ .., last] => Some(trf(
                "{0} and {1} are still running. Quitting stops them halfway.",
                &[&first.join(", "), &last],
            )),
        };
        let unsaved =
            unsaved.map(|what| trf("{0} has unsaved changes. Quitting loses them.", &[&what]));
        let parts: Vec<String> = running.into_iter().chain(unsaved).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}
