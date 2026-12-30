//! GE's `FormReflog`: where a ref was, newest first, to go back to it.
//!
//! The entries are acted on by their commit, not by `HEAD@{n}`, which shifts with every move.
//! "Reset current branch" is the reset dialog, with its confirmations; GE's own extra question
//! about uncommitted changes would only repeat what that dialog says is lost.

use gitext_i18n::tr;
use std::borrow::Cow;
use std::sync::mpsc::{self, Receiver};

use egui::Context;
use gitext_git::{CancelToken, ObjectId, ReflogEntry, read_reflog, reflog_refs};
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use super::table::{self, Row, column, mono};
use super::{Asked, button, button_row, show_message};
use crate::branch_dialogs::{DropDown, error_line, labeled};
use crate::branch_ops::BranchCommand;
use crate::browse::ListScroll;
use crate::dialogs;
use crate::ops::{OpCommand, Target};
use crate::repo::RepoView;
use crate::sequencer_ops::error_text;

const WIDTH: f32 = 780.0;
const HEIGHT: f32 = 360.0;
const LABEL: f32 = 130.0;

/// What is read for the reference shown.
struct Read {
    refs: Vec<String>,
    /// The branch checked out, `None` on a detached HEAD.
    branch: Option<String>,
    name: String,
    entries: Result<Vec<ReflogEntry>, String>,
}

/// The column the entries are sorted by; `None`: as git lists them, newest first.
type Sort = Option<(usize, bool)>;

pub(crate) struct ReflogDialog {
    target: Target,
    /// The reference whose reflog is shown.
    name: String,
    refs: Vec<String>,
    branch: Option<String>,
    entries: Vec<ReflogEntry>,
    error: Option<String>,
    sort: Sort,
    selected: Option<usize>,
    scroll: ListScroll,
    reading: Option<(Receiver<Read>, CancelToken)>,
    message: Option<(&'static str, String, Icon)>,
}

impl Drop for ReflogDialog {
    fn drop(&mut self) {
        if let Some((_, cancel)) = &self.reading {
            cancel.cancel();
        }
    }
}

impl ReflogDialog {
    pub(crate) fn new(target: Target) -> Self {
        let mut dialog = Self {
            target,
            name: "HEAD".to_owned(),
            refs: vec!["HEAD".to_owned()],
            branch: None,
            entries: Vec::new(),
            error: None,
            sort: None,
            selected: None,
            scroll: ListScroll::default(),
            reading: None,
            message: None,
        };
        dialog.read();
        dialog
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Read the refs and the reflog of the reference shown.
    pub(crate) fn read(&mut self) {
        if let Some((_, cancel)) = self.reading.take() {
            cancel.cancel();
        }
        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let name = self.name.clone();
        let spawned = self.target.spawn(tx, move |runner| {
            let branch = runner
                .run(["symbolic-ref", "--quiet", "--short", "HEAD"])
                .ok()
                .filter(gitext_git::Output::success)
                .map(|out| out.stdout_lossy().trim().to_owned());
            let refs = reflog_refs(runner).unwrap_or_default();
            let entries = read_reflog(runner, &name, None, token).map_err(|e| error_text(&e));
            Read {
                refs,
                branch,
                name,
                entries,
            }
        });
        match spawned {
            Ok(()) => self.reading = Some((rx, cancel)),
            Err(e) => self.error = Some(e),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some((rx, _)) = &self.reading else { return };
        let Ok(read) = rx.try_recv() else { return };
        self.reading = None;
        if read.name != self.name {
            return;
        }
        self.refs = read.refs;
        self.branch = read.branch;
        match read.entries {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.error = Some(e);
            }
        }
        self.apply_sort();
        self.selected = (!self.entries.is_empty()).then_some(0);
        self.scroll.reveal = self.selected;
    }

    fn show_ref(&mut self, name: String) {
        if name != self.name {
            self.name.clone_from(&name);
            self.entries.clear();
            self.selected = None;
            self.read();
        }
    }

    fn apply_sort(&mut self) {
        // git's order is newest first, which is ascending by the number in the selector.
        self.entries.sort_by_key(|e| e.index);
        let Some((column, descending)) = self.sort else {
            return;
        };
        match column {
            0 => self.entries.sort_by_key(|e| e.id),
            1 => {}
            _ => self.entries.sort_by(|a, b| a.subject.cmp(&b.subject)),
        }
        if descending {
            self.entries.reverse();
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, repo: &RepoView, asked: &mut Asked) {
        let dirty = repo.status().is_some_and(|s| !s.entries.is_empty());
        let mut pick = None;
        let mut picked = None;
        let ((), close) = dialogs::dialog(ctx, "reflog_dialog", tr("Reflog"), WIDTH, |ui| {
            if dirty {
                error_line(
                    ui,
                    tr(
                        "Warning: you've got changes in your working directory that could be lost if \
                     you want to reset the current branch to another commit.\nStash them before \
                     if you don't want to lose them.",
                    ),
                );
                ui.add_space(4.0);
            }
            labeled(ui, tr("Reference:"), LABEL, |ui, label| {
                let drop_down = DropDown {
                    id: egui::Id::unique("reflog_ref"),
                    size: egui::vec2(320.0, metrics::TEXT_BOX_HEIGHT),
                    name: tr("Reference"),
                    shown: &self.name,
                    current: self.refs.iter().position(|r| *r == self.name),
                    focusable: true,
                };
                let (response, chosen) = drop_down.show(ui, &self.refs);
                response.labelled_by(label);
                if let Some(at) = chosen {
                    pick = self.refs.get(at).cloned();
                }
            });
            labeled(ui, tr("Display reflog for:"), LABEL, |ui, _| {
                if let Some(branch) = &self.branch {
                    if ui
                        .link(format!("{} ({branch})", tr("Current branch")))
                        .clicked()
                    {
                        pick = Some(branch.clone());
                    }
                    ui.add_space(8.0);
                }
                // untranslated
                if ui.link("HEAD").clicked() {
                    pick = Some("HEAD".to_owned());
                }
                if self.reading.is_some() {
                    ui.add_space(8.0);
                    ui.spinner();
                }
            });
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            ui.add_space(4.0);
            picked = self.list(ui, asked);
            button_row(ui, |ui| {
                if button(ui, tr("Close"), true).clicked() {
                    asked.close = true;
                }
            });
        });
        if let Some(name) = pick {
            self.show_ref(name);
        }
        if let Some(id) = picked {
            asked.out.go_to = Some(id);
            asked.close = true;
        }
        if !show_message(ctx, &mut self.message) {
            asked.close |= close;
        }
    }

    /// The entries. Returns the commit of a double-clicked one.
    fn list(&mut self, ui: &mut egui::Ui, asked: &mut Asked) -> Option<ObjectId> {
        let columns = [
            mono("SHA-1", 300.0), // untranslated
            column(tr("Ref"), 140.0),
            column(tr("Action"), 0.0),
        ];
        let entries = &self.entries;
        let selected = self.selected;
        let attached = self.branch.is_some();
        let mut copy = None;
        let mut create = None;
        let mut reset = None;
        let mut menu = |ui: &mut egui::Ui, at: usize| {
            use crate::ui_chrome::menu_item;
            let id = entries[at].id;
            if menu_item(ui, None, tr("Copy SHA-1"), None, true).clicked() {
                copy = Some(id);
                ui.close();
            }
            let text = tr("Create a branch on this commit...");
            if menu_item(ui, Some(Icon::BranchCreate), text, None, true).clicked() {
                create = Some(id);
                ui.close();
            }
            let text = tr("Reset current branch to this commit...");
            if menu_item(ui, None, text, None, attached).clicked() {
                reset = Some(id);
                ui.close();
            }
        };
        let response = table::show(
            ui,
            "reflog_entries",
            &columns,
            entries.len(),
            HEIGHT,
            selected,
            &mut self.scroll,
            |at| {
                let entry = &entries[at];
                Row {
                    cells: vec![
                        Cow::Owned(entry.id.to_hex().to_string()),
                        Cow::Borrowed(&entry.selector),
                        Cow::Borrowed(&entry.subject),
                    ],
                    label: format!("{} {}", entry.selector, entry.subject),
                    selected: selected == Some(at),
                    icon: None,
                }
            },
            Some(&mut menu),
        );
        if let Some((at, _)) = response.clicked {
            self.selected = Some(at);
        }
        if let Some(at) = response.secondary_clicked.or(response.moved) {
            self.selected = Some(at);
        }
        let double = response.double_clicked.map(|at| entries[at].id);
        if let Some(column) = response.header {
            self.sort = match self.sort {
                Some((c, false)) if c == column => Some((column, true)),
                Some((c, true)) if c == column => None,
                _ => Some((column, false)),
            };
            self.apply_sort();
        }
        if let Some(id) = copy {
            ui.ctx().copy_text(id.to_hex().to_string());
        }
        if let Some(id) = create {
            // The branch dialog is the app's, which wants this one out of the way.
            asked.out.branch = Some(BranchCommand::Create { start: Some(id) });
            asked.close = true;
        }
        if let Some(id) = reset {
            asked.out.then = Some(OpCommand::ResetCurrent { commit: id });
        }
        double
    }
}
