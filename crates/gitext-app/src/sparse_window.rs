//! "Sparse Working Copy" (GE's `FormSparseWorkingCopy`): turning sparse checkout on and off and
//! editing `info/sparse-checkout`. The git work is `gitext_git`'s `sparse` module; the owner runs
//! what [`SparseWindow::show`] asks to be saved.

use std::path::PathBuf;

use egui::{Context, Key, Modifiers, ScrollArea, TextEdit, Ui, vec2};
use gitext_git::{
    GitRunner, SparseChange, SparseCheckout, SparseWarning, TextFormat, read_text_file,
    skip_worktree_present, sparse_checkout, sparse_warning,
};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::dialogs;

const TITLE: &str = "Sparse Working Copy";
const HEADER: &str = "Need only a small part of a large repository?\nWith sparse checkout, you can \
                      skip the rest from being extracted into your working copy.";
const RULES: &str = "Specify the pass-filter rules for files and directories:";
const RULES_HINT: &str = "The rules have the same format as the \u{201c}.gitignore\u{201d} file, \
                          matched items are included. To exclude, prefix a rule with an \
                          exclamation mark \u{201c}!\u{201d}.\n\u{201c}#\u{201d} comments a line. \
                          This is only a filter, so it cannot change the structure like pulling \
                          up a deep subfolder to the first level.";
/// As many of the files that lose their mark are named.
const NAMED: usize = 200;

/// A question that lies over the window.
enum Ask {
    /// Closed with unsaved changes.
    Unsaved,
    /// The rules file is not what was read any more.
    Changed,
    /// Turned off while the rules leave files out.
    LeftOut { empty: bool },
    /// Turned on with no rule at all.
    RemovesEverything,
    /// Turned on while these files are marked skip-worktree.
    DropsMarks(Vec<PathBuf>),
}

/// What a frame of the window asks of its owner.
pub(crate) enum SparseOutcome {
    Open,
    Close,
    /// Save `change` over `current`; every question about it was answered.
    Save(SparseCheckout, SparseChange),
}

pub(crate) struct SparseWindow {
    runner: GitRunner,
    current: SparseCheckout,
    format: TextFormat,
    /// The rules as read.
    original: String,
    text: String,
    enabled: bool,
    refresh: bool,
    ask: Option<Ask>,
    /// The change that the question is about.
    pending: Option<SparseChange>,
    pub(crate) error: Option<String>,
}

impl SparseWindow {
    pub(crate) fn open(runner: GitRunner) -> Result<Self, String> {
        let current = sparse_checkout(&runner).map_err(|e| e.to_string())?;
        let (text, format) = current.rules.text();
        Ok(Self {
            runner,
            enabled: current.enabled,
            current,
            format,
            original: text.clone(),
            text,
            refresh: true,
            ask: None,
            pending: None,
            error: None,
        })
    }

    pub(crate) fn dirty(&self) -> bool {
        self.enabled != self.current.enabled || self.text != self.original
    }

    fn reload(&mut self) {
        match Self::open(self.runner.clone()) {
            Ok(mut fresh) => {
                fresh.refresh = self.refresh;
                *self = fresh;
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn change(&self) -> Result<SparseChange, String> {
        let rules = if self.text == self.original {
            None
        } else {
            Some(self.format.encode(&self.text).map_err(|e| e.to_string())?)
        };
        Ok(SparseChange {
            enabled: self.enabled,
            rules,
            restore_all: false,
            refresh: self.refresh,
        })
    }

    /// "Save": ask what is to be asked, then hand the change out.
    fn save(&mut self) -> SparseOutcome {
        match read_text_file(&self.current.rules.path) {
            Ok(now) if now.contents != self.current.rules.contents => {
                self.ask = Some(Ask::Changed);
                return SparseOutcome::Open;
            }
            Ok(_) => {}
            Err(e) => {
                self.error = Some(e.to_string());
                return SparseOutcome::Open;
            }
        }
        let change = match self.change() {
            Ok(change) => change,
            Err(e) => {
                self.error = Some(e);
                return SparseOutcome::Open;
            }
        };
        if change.enabled && !self.current.enabled {
            match skip_worktree_present(&self.runner) {
                Ok(files) if !files.is_empty() => {
                    self.ask = Some(Ask::DropsMarks(files));
                    self.pending = Some(change);
                    return SparseOutcome::Open;
                }
                Ok(_) => {}
                Err(e) => {
                    self.error = Some(e.to_string());
                    return SparseOutcome::Open;
                }
            }
        }
        self.ask_about_rules(change)
    }

    /// Ask what there is to ask about the rules, else hand `change` out.
    fn ask_about_rules(&mut self, change: SparseChange) -> SparseOutcome {
        self.ask = match sparse_warning(&self.current, &change) {
            None => return SparseOutcome::Save(self.current.clone(), change),
            Some(SparseWarning::RulesLeftOut { empty }) => Some(Ask::LeftOut { empty }),
            Some(SparseWarning::RemovesEverything) => Some(Ask::RemovesEverything),
        };
        self.pending = Some(change);
        SparseOutcome::Open
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> SparseOutcome {
        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).min(760.0);
        let height = (screen.height() - 420.0).clamp(80.0, 300.0);
        let covered = self.ask.is_some() || self.error.is_some();
        let mut save = false;
        let mut cancel = false;
        let ((), closed) = dialogs::dialog(ctx, "sparse_window", tr(TITLE), width, |ui| {
            if covered {
                ui.disable();
            }
            ui.label(egui::RichText::new(tr(HEADER)));
            ui.separator();
            self.on_off(ui);
            if self.enabled {
                ui.separator();
                ui.label(tr(RULES));
                ui.add(egui::Label::new(
                    egui::RichText::new(tr(RULES_HINT)).color(palette().text_muted),
                ));
                self.editor(ui, height);
            }
            ui.separator();
            ui.checkbox(
                &mut self.refresh,
                tr("Refresh working copy using the current settings and rules"),
            )
            .on_hover_text(tr(
                "Checks files out and removes them as the rules say (git sparse-checkout reapply).",
            ));
            ui.horizontal(|ui| {
                let size = vec2(84.0, metrics::DIALOG_BUTTON_HEIGHT);
                let room = 2.0 * (size.x + ui.spacing().item_spacing.x);
                ui.add_space((ui.available_width() - room).max(0.0));
                save = ui
                    .add(egui::Button::new(tr("Save")).min_size(size))
                    .clicked();
                cancel = ui
                    .add(egui::Button::new(tr("Cancel")).min_size(size))
                    .clicked();
            });
        });
        if !covered {
            save |= ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        }
        if save {
            ctx.request_repaint();
            return self.save();
        }
        if cancel || closed {
            if !self.dirty() {
                return SparseOutcome::Close;
            }
            self.ask = Some(Ask::Unsaved);
            ctx.request_repaint();
            return SparseOutcome::Open;
        }
        self.questions(ctx)
    }

    fn on_off(&mut self, ui: &mut Ui) {
        if self.enabled {
            ui.horizontal(|ui| {
                ui.label(tr("Git Sparse feature is currently enabled."));
                if ui
                    .link(tr("Disable for this repository"))
                    .on_hover_text(tr(
                        "Sets \u{201c}core.sparsecheckout\u{201d} to False here.",
                    ))
                    .clicked()
                {
                    self.enabled = false;
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.add(icons::image(ui.ctx(), Icon::Information));
                ui.label(tr(
                    "Git Sparse feature has not been enabled for this repository.",
                ));
                if ui
                    .button(tr("Enable"))
                    .on_hover_text(tr("Sets \u{201c}core.sparsecheckout\u{201d} to True here."))
                    .clicked()
                {
                    self.enabled = true;
                }
            });
        }
    }

    fn editor(&mut self, ui: &mut Ui, height: f32) {
        let area = ScrollArea::both()
            .id_salt("sparse_rules")
            .max_height(height)
            .auto_shrink([false, false]);
        egui::Frame::NONE
            .fill(palette().window_bg)
            .stroke(egui::Stroke::new(1.0, palette().control_border))
            .show(ui, |ui| {
                widgets::scroll_area(ui, area, |ui| {
                    let field = TextEdit::multiline(&mut self.text)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .desired_rows((height / 16.0) as usize)
                        .desired_width(f32::INFINITY);
                    ui.add(field).accessible_name(tr("Sparse rules"));
                });
            });
    }

    fn questions(&mut self, ctx: &Context) -> SparseOutcome {
        if let Some(error) = &self.error {
            if dialogs::message(ctx, tr(TITLE), error, Icon::Warning) {
                self.error = None;
                ctx.request_repaint();
            }
            return SparseOutcome::Open;
        }
        let Some(ask) = &self.ask else {
            return SparseOutcome::Open;
        };
        let yes_no = [(tr("Yes"), true), (tr("No"), true)];
        let (title, text, icon, buttons, default): (_, _, _, &[(&str, bool)], _) = match ask {
            Ask::Unsaved => (
                tr("Sparse Working Copy \u{2013} Cancel"),
                tr("You have made changes to settings or rules.\nWould you like to save them?")
                    .to_owned(),
                Icon::Information,
                &[(tr("Yes"), true), (tr("No"), true), (tr("Cancel"), true)],
                0,
            ),
            Ask::Changed => (
                tr("File changed on disk"),
                tr(
                    "info/sparse-checkout was changed on disk since it was opened.\n\nOverwrite it \
                 with your rules, or reload it and lose your changes?",
                )
                .to_owned(),
                Icon::Warning,
                &[
                    (tr("Overwrite"), true),
                    (tr("Reload"), true),
                    (tr("Cancel"), true),
                ],
                2,
            ),
            Ask::LeftOut { empty } => (
                tr("Disable Git Sparse"),
                trf(
                    "You are about to disable Git Sparse feature for this repository, {0}.\nGit \
                     won't be able to restore the working copy to its full content this \
                     way.\n\nWould you like to have the filter modified so that it allowed for \
                     the full working copy?",
                    &[&if *empty {
                        tr("with the sparse pass-filter empty or missing")
                    } else {
                        tr("with some rules still in the sparse pass-filter")
                    }],
                ),
                Icon::Warning,
                &yes_no,
                0,
            ),
            Ask::RemovesEverything => (
                tr(TITLE),
                tr(
                    "There is no active rule: refreshing the working copy removes every file that \
                 has no changes.\n\nDo you want to continue?",
                )
                .to_owned(),
                Icon::Warning,
                &yes_no,
                1,
            ),
            Ask::DropsMarks(files) => {
                let mut list: Vec<String> = files
                    .iter()
                    .take(NAMED)
                    .map(|f| f.display().to_string())
                    .collect();
                if files.len() > NAMED {
                    list.push(trf("... and {0} more", &[&(files.len() - NAMED)]));
                }
                (
                    tr(TITLE),
                    trf(
                        "Turning sparse checkout on makes Git drop the skip-worktree mark of \
                         these files. Their local changes will show up as changes again:\n\n{0}\n\n\
                         Do you want to continue?",
                        &[&list.join("\n")],
                    ),
                    Icon::Warning,
                    &[(tr("Yes"), true), (tr("Cancel"), true)],
                    1,
                )
            }
        };
        let Some(answer) = dialogs::choose(ctx, title, &text, icon, None, buttons, default) else {
            return SparseOutcome::Open;
        };
        ctx.request_repaint();
        match (self.ask.take(), answer) {
            (Some(Ask::Unsaved), Some(0)) => self.save(),
            (Some(Ask::Unsaved), Some(1)) => SparseOutcome::Close,
            (Some(Ask::Changed), Some(0)) => {
                // What is there now is what gets overwritten.
                match read_text_file(&self.current.rules.path) {
                    Ok(now) => {
                        // Written whatever it was compared with.
                        self.original = now.text().0;
                        self.current.rules = now;
                        self.save()
                    }
                    Err(e) => {
                        self.error = Some(e.to_string());
                        SparseOutcome::Open
                    }
                }
            }
            (Some(Ask::Changed), Some(1)) => {
                self.reload();
                SparseOutcome::Open
            }
            (Some(Ask::DropsMarks(_)), Some(0)) => match self.pending.take() {
                Some(change) => self.ask_about_rules(change),
                None => SparseOutcome::Open,
            },
            (Some(Ask::LeftOut { .. }), Some(at)) => match self.pending.take() {
                Some(mut change) => {
                    change.restore_all = at == 0;
                    SparseOutcome::Save(self.current.clone(), change)
                }
                None => SparseOutcome::Open,
            },
            (Some(Ask::RemovesEverything), Some(0)) => match self.pending.take() {
                Some(change) => SparseOutcome::Save(self.current.clone(), change),
                None => SparseOutcome::Open,
            },
            _ => {
                self.pending = None;
                SparseOutcome::Open
            }
        }
    }
}
