//! The window of a running fetch, pull or push (GE's `FormProcess` / `FormStatus`) and the
//! password question that lies over it.

use egui::text_edit::TextEditState;
use egui::{Align, Context, FontFamily, FontId, Id, Key, Layout, ScrollArea, TextEdit, vec2};
use gitext_git::askpass::Prompt;
use gitext_git::{CancelToken, ProgressEvent, redact_passwords};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::dialogs;
use crate::remote_ops::{Done, Job};

/// `FormStatus.axaml`: `Width="549" Height="327"`.
const PROCESS_WIDTH: f32 = 549.0;
const LOG_HEIGHT: f32 = 180.0;
/// The most the log keeps of a very long output, and how much of that is its beginning.
const MAX_LOG: usize = 4 << 20;
const LOG_HEAD: usize = 1 << 20;
/// An aborted push may have been done by then: git cannot take it back.
const ABORTED_PUSH: &str =
    "Aborted. The remote may already have received the push; fetch to check.";
/// How much of a very long output is shown (the end of it).
const SHOWN_LOG: usize = 200_000;
const PROMPT_WIDTH: f32 = 420.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProcessState {
    Running,
    /// Cancelled, waiting for git to end.
    Aborting,
    Succeeded,
    Failed,
    Aborted,
}

/// What the user asked of the process window.
pub(crate) enum ProcessResult {
    Open,
    Close,
    Abort,
    /// The "Keep dialog open" box was changed.
    KeepOpen(bool),
}

/// What was left out of the middle of the log.
#[derive(Default)]
struct Cut {
    /// Where the marker line starts, and its length.
    at: usize,
    marker: usize,
    lines: usize,
}

impl Cut {
    /// Keep `log` under [`MAX_LOG`]: its beginning, a marker and its end.
    fn apply(&mut self, log: &mut String) {
        if log.len() <= MAX_LOG {
            return;
        }
        let line_end = |from: usize| {
            let rest = &log.as_bytes()[from..];
            let end = rest.iter().position(|&b| b == b'\n');
            end.map_or(log.len(), |i| from + i + 1)
        };
        if self.lines == 0 {
            self.at = line_end(LOG_HEAD);
        }
        // Well below the limit, or every further line would move the whole end again.
        let from = self.at + self.marker;
        let to = line_end((log.len() - MAX_LOG / 2).max(from));
        self.lines += log[from..to].bytes().filter(|&b| b == b'\n').count();
        let marker = format!("… {} lines omitted …\n", self.lines);
        log.replace_range(self.at..to, &marker);
        self.marker = marker.len();
    }
}

pub(crate) struct Process {
    /// Tells the events of this command from those of an earlier one in the same window.
    pub(crate) serial: u64,
    title: String,
    pub(crate) job: Job,
    pub(crate) cancel: CancelToken,
    pub(crate) log: String,
    cut: Cut,
    /// The running phase and how far it got.
    phase: Option<(String, Option<u8>)>,
    pub(crate) state: ProcessState,
    pub(crate) show_log: bool,
}

impl Process {
    pub(crate) fn new(
        serial: u64,
        title: String,
        command: &str,
        job: Job,
        cancel: CancelToken,
    ) -> Self {
        Self {
            serial,
            title: redact_passwords(&title).into_owned(),
            job,
            cancel,
            log: format!("{}\n", redact_passwords(command)),
            cut: Cut::default(),
            phase: None,
            state: ProcessState::Running,
            show_log: true,
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        matches!(self.state, ProcessState::Running | ProcessState::Aborting)
    }

    pub(crate) fn progress(&mut self, event: ProgressEvent) {
        match event {
            ProgressEvent::Phase { name, percent, .. } => self.phase = Some((name, percent)),
            ProgressEvent::Line(line) => self.push_line(&line),
            ProgressEvent::Prompt(_) => {}
        }
    }

    fn push_line(&mut self, line: &str) {
        self.log.push_str(line);
        self.log.push('\n');
        self.cut.apply(&mut self.log);
    }

    pub(crate) fn abort(&mut self) {
        if self.state == ProcessState::Running {
            self.cancel.cancel();
            self.state = ProcessState::Aborting;
        }
    }

    pub(crate) fn finish(&mut self, done: &Done, error: Option<&str>) {
        self.phase = None;
        if let Some(error) = error {
            self.push_line(&redact_passwords(error));
        }
        self.state = if done.success {
            ProcessState::Succeeded
        } else if done.cancelled {
            let text = self.aborted_text();
            self.push_line("");
            self.push_line(text);
            ProcessState::Aborted
        } else {
            ProcessState::Failed
        };
        if !done.success {
            self.show_log = true;
        }
    }

    fn aborted_text(&self) -> &'static str {
        match self.job {
            Job::Push(_) | Job::Delete { .. } => ABORTED_PUSH,
            Job::Pull { .. } | Job::Prune(_) => "Aborted",
        }
    }

    /// Draw the window. While it is `covered` by a question it takes no keys.
    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool, covered: bool) -> ProcessResult {
        let running = self.is_running();
        let title = self.title.clone();
        let mut result = ProcessResult::Open;
        let mut free = false;
        let ((), close) = dialogs::dialog(ctx, "process_dialog", &title, PROCESS_WIDTH, |ui| {
            free = dialogs::nothing_focused(ui);
            let arrow = if self.show_log { "⏷" } else { "⏵" };
            if ui
                .add(egui::Button::new(format!("{arrow} Output")).frame(false))
                .clicked()
            {
                self.show_log = !self.show_log;
            }
            if self.show_log {
                egui::Frame::NONE
                    .fill(palette().window_bg)
                    .stroke((1.0, palette().control_border))
                    .show(ui, |ui| {
                        let size = vec2(ui.available_width(), LOG_HEIGHT);
                        ui.allocate_ui(size, |ui| {
                            ui.set_min_size(size);
                            self.output(ui);
                        });
                    });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let (icon, text) = match self.state {
                    ProcessState::Running => (None, self.phase_text()),
                    ProcessState::Aborting => (None, "Aborting…".to_owned()),
                    ProcessState::Succeeded => (Some(Icon::Information), "Done".to_owned()),
                    ProcessState::Failed => (Some(Icon::Warning), "Failed".to_owned()),
                    ProcessState::Aborted => (Some(Icon::Warning), self.aborted_text().to_owned()),
                };
                match icon {
                    Some(icon) => {
                        ui.add(icons::image(ui.ctx(), icon));
                    }
                    None => {
                        ui.spinner();
                    }
                }
                ui.add(egui::Label::new(text).truncate());
            });
            if running {
                let percent = self.phase.as_ref().and_then(|p| p.1).unwrap_or(0);
                ui.add(egui::ProgressBar::new(f32::from(percent) / 100.0).desired_height(10.0));
            }
            ui.add_space(8.0);
            // A row of its own height, or the dialog would grow with every frame.
            let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                let size = vec2(
                    metrics::DIALOG_BUTTON_MIN_WIDTH,
                    metrics::DIALOG_BUTTON_HEIGHT,
                );
                let abort = egui::Button::new("Abort").min_size(size);
                if ui
                    .add_enabled(self.state == ProcessState::Running, abort)
                    .clicked()
                {
                    result = ProcessResult::Abort;
                }
                let ok = egui::Button::new("OK").min_size(size);
                if ui.add_enabled(!running, ok).clicked() {
                    result = ProcessResult::Close;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let mut keep = keep_open;
                    if ui.checkbox(&mut keep, "Keep dialog open").changed() {
                        result = ProcessResult::KeepOpen(keep);
                    }
                });
            });
        });
        let enter = !running && !covered && free && ctx.input(|i| i.key_pressed(Key::Enter));
        if !running && !covered && (close || enter) {
            result = ProcessResult::Close;
        }
        result
    }

    /// The output, selectable and copyable.
    fn output(&self, ui: &mut egui::Ui) {
        let mut shown = self.log.as_str();
        if shown.len() > SHOWN_LOG {
            let mut start = shown.len() - SHOWN_LOG;
            while !shown.is_char_boundary(start) {
                start += 1;
            }
            shown = &shown[start..];
        }
        let area = ScrollArea::vertical()
            .id_salt("process_output")
            .max_height(LOG_HEIGHT)
            .auto_shrink([false, false])
            .stick_to_bottom(true);
        widgets::scroll_area(ui, area, |ui| {
            ui.add(
                TextEdit::multiline(&mut shown)
                    .id(Id::unique("process_log"))
                    .font(FontId::new(metrics::MONO_FONT_SIZE, FontFamily::Monospace))
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            );
        });
    }

    fn phase_text(&self) -> String {
        match &self.phase {
            Some((name, Some(percent))) => format!("{name}: {percent}%"),
            Some((name, None)) => name.clone(),
            None => "Running…".to_owned(),
        }
    }
}

/// A question of git or ssh and what is typed as the answer.
pub(crate) struct CredentialPrompt {
    serial: u64,
    /// Gone once it is answered.
    prompt: Option<Prompt>,
    answer: String,
    focus: bool,
}

impl CredentialPrompt {
    pub(crate) fn new(serial: u64, prompt: Prompt) -> Self {
        Self {
            serial,
            prompt: Some(prompt),
            answer: String::new(),
            focus: true,
        }
    }

    /// Draw the question. `true` once it is answered or cancelled.
    pub(crate) fn show(&mut self, ctx: &Context) -> bool {
        let Some(prompt) = &self.prompt else {
            return true;
        };
        let text = redact_passwords(prompt.text.trim_end()).into_owned();
        let secret = prompt.is_secret;
        let field_id = Id::unique(("credential_answer", self.serial));
        let (answer, close) = dialogs::dialog(
            ctx,
            "credential_dialog",
            "Authentication",
            PROMPT_WIDTH,
            |ui| {
                let label = ui.add(egui::Label::new(&text).wrap());
                ui.add_space(6.0);
                let field = ui
                    .add_sized(
                        vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT),
                        widgets::text_box(&mut self.answer)
                            .id(field_id)
                            .password(secret),
                    )
                    .labelled_by(label.id);
                if std::mem::take(&mut self.focus) {
                    field.request_focus();
                }
                let mut answer =
                    (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))).then_some(true);
                ui.add_space(10.0);
                let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                    let size = vec2(
                        metrics::DIALOG_BUTTON_MIN_WIDTH,
                        metrics::DIALOG_BUTTON_HEIGHT,
                    );
                    if ui.add(egui::Button::new("Cancel").min_size(size)).clicked() {
                        answer = Some(false);
                    }
                    if ui.add(egui::Button::new("OK").min_size(size)).clicked() {
                        answer = Some(true);
                    }
                });
                answer
            },
        );
        let Some(ok) = answer.or(close.then_some(false)) else {
            return false;
        };
        // The box keeps an undo history of what was typed.
        ctx.data_mut(|d| d.remove::<TextEditState>(field_id));
        let typed = std::mem::take(&mut self.answer);
        if let Some(prompt) = self.prompt.take() {
            if ok {
                prompt.reply.answer(typed);
            } else {
                prompt.reply.cancel();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_very_long_log_keeps_its_beginning_and_its_end() {
        let mut log = String::from("git push\n");
        let mut cut = Cut::default();
        let total = 300_000;
        for i in 0..total {
            log.push_str(&format!("line {i:0>60}\n"));
            cut.apply(&mut log);
            assert!(log.len() <= MAX_LOG);
        }
        assert!(log.starts_with("git push\nline 000"));
        assert!(log.ends_with(&format!("line {:0>60}\n", total - 1)));
        // One marker, and it counts what is missing.
        let lines: Vec<&str> = log.lines().collect();
        let markers: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i].contains("lines omitted"))
            .collect();
        assert_eq!(markers.len(), 1, "{markers:?}");
        assert_eq!(
            lines[markers[0]],
            format!("… {} lines omitted …", cut.lines)
        );
        assert_eq!(cut.lines + lines.len() - 1, total + 1);
        assert!(log.len() > MAX_LOG / 2);
    }
}
