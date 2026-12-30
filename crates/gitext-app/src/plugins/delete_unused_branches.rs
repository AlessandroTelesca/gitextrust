//! "Delete obsolete branches" (GE's `DeleteUnusedBranchesForm`): the branches merged into one,
//! or all others too, of this repository or of a remote, ticked where their last commit is old.
//!
//! It destroys refs, so: the current branch, one a worktree has checked out and the reference
//! branch are never listed; each branch is looked at again right before it goes; unmerged ones
//! need GE's option, are not ticked by it and are named in the question; a remote branch is
//! deleted with a lease; and the ids are shown afterwards, to restore a branch by.

use gitext_i18n::{tr, trf};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Align, Context, Layout, ScrollArea, Ui, vec2};
use gitext_git::{
    BranchPush, GitError, GitRunner, ProgressEvent, RemoteContext, UnusedBranch, UnusedQuery,
    delete_unused_branch, list_remotes, push_branches, unused_branch_changed, unused_branches,
};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};
use regex::{Regex, RegexBuilder};

use super::{Outcome, PluginCommand, PluginId, PluginSettings, PluginTarget, PluginWindow};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, group, labeled};
use crate::config::{Line, Prefs};
use crate::dialogs;
use crate::fmt;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Window};

/// The plugin's settings, under GE's defaults: what the window opens with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeletePrefs {
    /// Branches older than this are ticked.
    pub(crate) days: u32,
    /// The branch the others should be merged into.
    pub(crate) merged_into: String,
    pub(crate) from_remote: bool,
    pub(crate) remote: String,
    pub(crate) use_regex: bool,
    pub(crate) regex: String,
    pub(crate) ignore_case: bool,
    pub(crate) does_not_match: bool,
    pub(crate) include_unmerged: bool,
}

impl Default for DeletePrefs {
    fn default() -> Self {
        Self {
            days: 30,
            merged_into: "HEAD".to_owned(),
            from_remote: false,
            remote: "origin".to_owned(),
            use_regex: false,
            regex: "/(feature|develop)/".to_owned(),
            ignore_case: false,
            does_not_match: false,
            include_unmerged: false,
        }
    }
}

impl Prefs for DeletePrefs {
    const FILE: &'static str = "plugin_delete_branches.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            let on = value == "yes";
            match key.trim() {
                "days" => prefs.days = value.parse().unwrap_or(prefs.days),
                "merged_into" => value.clone_into(&mut prefs.merged_into),
                "from_remote" => prefs.from_remote = on,
                "remote" => value.clone_into(&mut prefs.remote),
                "use_regex" => prefs.use_regex = on,
                "regex" => value.clone_into(&mut prefs.regex),
                "ignore_case" => prefs.ignore_case = on,
                "does_not_match" => prefs.does_not_match = on,
                "include_unmerged" => prefs.include_unmerged = on,
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let yes_no = |on: bool| vec![if on { "yes" } else { "no" }.to_owned()];
        vec![
            ("days", vec![self.days.to_string()]),
            ("merged_into", vec![self.merged_into.clone()]),
            ("from_remote", yes_no(self.from_remote)),
            ("remote", vec![self.remote.clone()]),
            ("use_regex", yes_no(self.use_regex)),
            ("regex", vec![self.regex.clone()]),
            ("ignore_case", yes_no(self.ignore_case)),
            ("does_not_match", yes_no(self.does_not_match)),
            ("include_unmerged", yes_no(self.include_unmerged)),
        ]
    }
}

const CAPTION: f32 = 260.0;
const FIELD: f32 = 220.0;

/// The width of the captions: less than [`CAPTION`] where a narrow settings page leaves no
/// room for a field beside it. A longer caption takes a second line.
fn caption_width(ui: &Ui) -> f32 {
    CAPTION.min(ui.available_width() * 0.62).max(120.0)
}

/// The width of the fields: less than [`FIELD`] where a narrow settings page asks for it.
fn field_width(ui: &Ui) -> f32 {
    let room = ui.available_width() - ui.spacing().item_spacing.x;
    FIELD.min(room).max(80.0)
}

/// A check box in the caption column and the field that belongs to it, named `name`.
fn ticked_field(
    ui: &mut Ui,
    tick: &mut bool,
    caption: &str,
    value: &mut String,
    name: &'static str,
) -> egui::Response {
    let width = caption_width(ui);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(width, metrics::TEXT_BOX_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(width);
                ui.set_max_width(width);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.checkbox(tick, caption);
            },
        );
        let size = vec2(field_width(ui), metrics::TEXT_BOX_HEIGHT);
        let field = ui.add_sized(size, widgets::text_box(value));
        ui.ctx()
            .accesskit_node_builder(field.id, |node| node.set_label(name));
        field
    })
    .inner
}

/// The fields of the form, shared by the window and the settings page. Returns whether Enter
/// was pressed in one.
fn form(ui: &mut Ui, prefs: &mut DeletePrefs, remotes: &[String]) -> bool {
    let entered = |ui: &Ui, field: &egui::Response| {
        field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    };
    let mut enter = false;
    let width = caption_width(ui);
    let caption = tr("Delete branches older than x days");
    labeled(ui, caption, width, |ui, label| {
        enter |= super::number(ui, &mut prefs.days, label);
    });
    let caption = tr("Delete branches fully merged into branch");
    labeled(ui, caption, width, |ui, label| {
        let size = vec2(field_width(ui), metrics::TEXT_BOX_HEIGHT);
        let field = ui
            .add_sized(size, widgets::text_box(&mut prefs.merged_into))
            .labelled_by(label);
        enter |= entered(ui, &field);
    });
    let field = ticked_field(
        ui,
        &mut prefs.from_remote,
        tr("Delete remote branches from"),
        &mut prefs.remote,
        tr("Remote name"),
    );
    enter |= entered(ui, &field);
    if !remotes.is_empty() {
        field.on_hover_text(trf("Remotes: {0}", &[&remotes.join(", ")]));
    }
    let field = ticked_field(
        ui,
        &mut prefs.use_regex,
        tr("Use regex to filter branches"),
        &mut prefs.regex,
        tr("Regular expression"),
    );
    enter |= entered(ui, &field);
    let under_the_fields = ui.available_width() >= CAPTION + FIELD;
    ui.horizontal_wrapped(|ui| {
        if under_the_fields {
            ui.add_space(width);
        }
        ui.checkbox(&mut prefs.ignore_case, tr("Case insensitive"));
        ui.checkbox(&mut prefs.does_not_match, tr("Does not match"));
    });
    ui.checkbox(&mut prefs.include_unmerged, tr("Include unmerged branches"));
    if prefs.include_unmerged {
        error_line(
            ui,
            tr("Deleting unmerged branches will result in dangling commits. Use with caution!"),
        );
    }
    enter
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let mut enter = false;
    group(ui, tr("Delete obsolete branches"), |ui| {
        enter = form(ui, &mut settings.delete_branches, &[]);
    });
    enter
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let target = app.plugin_target(ctx);
    let remotes = list_remotes(&target.runner)
        .map(|remotes| remotes.into_iter().map(|r| r.name).collect())
        .unwrap_or_default();
    let mut window = DeleteWindow {
        form: app.plugins.settings.delete_branches.clone(),
        remotes,
        job: CommandRunner::new(),
        listed: None,
        rows: Vec::new(),
        confirm: None,
        deleting: false,
        search_again: false,
        error: None,
        report: None,
        report_seen: false,
        target,
    };
    window.job.askpass.clone_from(&window.target.askpass);
    // As GE: the search runs at once.
    window.search();
    app.open_plugin_window(ctx, Box::new(window));
}

/// How the listed branches are filtered by name.
fn name_filter(form: &DeletePrefs) -> Result<Option<Regex>, String> {
    if !form.use_regex || form.regex.is_empty() {
        return Ok(None);
    }
    RegexBuilder::new(&form.regex)
        .case_insensitive(form.ignore_case)
        .build()
        .map(Some)
        .map_err(|e| trf("Invalid regular expression:\n{0}", &[&e]))
}

fn query(form: &DeletePrefs) -> UnusedQuery {
    UnusedQuery {
        remote: form.from_remote.then(|| form.remote.trim().to_owned()),
        reference: form.merged_into.trim().to_owned(),
        include_unmerged: form.include_unmerged,
    }
}

struct Listed {
    /// The fields the list was made with: it is dropped as soon as they differ.
    form: DeletePrefs,
    query: UnusedQuery,
}

struct Row {
    branch: UnusedBranch,
    ticked: bool,
}

/// The question before the deletion.
struct Confirm {
    query: UnusedQuery,
    branches: Vec<UnusedBranch>,
    /// Asking the second one, about the remote.
    dangerous: bool,
}

struct Deleted {
    deleted: Vec<UnusedBranch>,
    /// With why.
    kept: Vec<(String, String)>,
}

enum Done {
    Found(Listed, Result<Vec<UnusedBranch>, String>),
    Deleted(UnusedQuery, Deleted),
}

impl CommandResult for Done {
    fn end(&self) -> End {
        match self {
            Done::Deleted(_, d) if !d.kept.is_empty() => End::Failed,
            _ => End::Succeeded,
        }
    }
}

/// Delete `branch` of `query`'s remote, if it still is where the list showed it.
fn delete_remote(
    runner: &GitRunner,
    query: &UnusedQuery,
    branch: &UnusedBranch,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Result<Option<String>, GitError> {
    let remote = query.remote.as_deref().unwrap_or_default();
    if let Some(why) = unused_branch_changed(runner, query, branch)? {
        return Ok(Some(why));
    }
    let name = branch.name.strip_prefix(&format!("{remote}/"));
    let delete = BranchPush::Delete {
        branch: name.unwrap_or(&branch.name).to_owned(),
        expected: branch.id,
    };
    let result = push_branches(runner, remote, &[delete], context, on_event)?;
    let rejected: Vec<String> = result
        .rejected()
        .map(|r| match &r.reason {
            Some(reason) => format!("{} ({reason})", r.summary),
            None => r.summary.clone(),
        })
        .collect();
    if result.success() && rejected.is_empty() {
        return Ok(None);
    }
    Ok(Some(if rejected.is_empty() {
        result.result.output_log.trim().to_owned()
    } else {
        rejected.join(", ")
    }))
}

fn delete(
    runner: &GitRunner,
    query: &UnusedQuery,
    branches: Vec<UnusedBranch>,
    context: &RemoteContext,
    on_event: &mut dyn FnMut(ProgressEvent),
) -> Deleted {
    let mut done = Deleted {
        deleted: Vec::new(),
        kept: Vec::new(),
    };
    for branch in branches {
        let kept = if context.cancel.is_cancelled() {
            Ok(Some(tr("aborted").to_owned()))
        } else if query.remote.is_some() {
            delete_remote(runner, query, &branch, context, on_event)
        } else {
            delete_unused_branch(runner, query, &branch)
        };
        match kept {
            Ok(None) => done.deleted.push(branch),
            Ok(Some(why)) => done.kept.push((branch.name, why)),
            Err(e) => done.kept.push((branch.name, e.to_string())),
        }
    }
    done
}

/// What was deleted, with the ids to restore it by, and what was kept.
fn report(query: &UnusedQuery, done: &Deleted) -> String {
    let count = done.deleted.len();
    let mut text = trf("Deleted {0} {0:branch|branches}.", &[&count]);
    if !done.deleted.is_empty() {
        text += tr(" To restore one:\n");
        for branch in &done.deleted {
            let id = branch.id.to_hex();
            text += "\n";
            text += &match &query.remote {
                Some(remote) => {
                    let name = branch.name.strip_prefix(&format!("{remote}/"));
                    let name = name.unwrap_or(&branch.name);
                    format!("git push {remote} {id}:refs/heads/{name}")
                }
                None => format!("git branch {} {id}", branch.name),
            };
        }
    }
    if !done.kept.is_empty() {
        text += tr("\n\nKept:");
        for (name, why) in &done.kept {
            text += &format!("\n{name}: {why}");
        }
    }
    text
}

struct DeleteWindow {
    target: PluginTarget,
    form: DeletePrefs,
    remotes: Vec<String>,
    job: CommandRunner<Done>,
    listed: Option<Listed>,
    rows: Vec<Row>,
    confirm: Option<Confirm>,
    deleting: bool,
    /// The list is to be read again once the window of the push is closed: a new command of
    /// the runner would take that away.
    search_again: bool,
    error: Option<String>,
    report: Option<String>,
    /// The report was closed; it stays readable.
    report_seen: bool,
}

impl DeleteWindow {
    /// List the branches the fields ask for.
    fn search(&mut self) {
        self.listed = None;
        self.rows.clear();
        let filter = match name_filter(&self.form) {
            Ok(filter) => filter,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let listed = Listed {
            form: self.form.clone(),
            query: query(&self.form),
        };
        let runner = self.target.runner.clone();
        let wake = self.target.wake.clone();
        let started = self
            .job
            .start("git-unused-branches", None, wake, move |_, _| {
                let found = unused_branches(&runner, &listed.query)
                    .map(|mut branches| {
                        if let Some(filter) = &filter {
                            let wanted = !listed.form.does_not_match;
                            branches.retain(|b| filter.is_match(&b.name) == wanted);
                        }
                        branches
                    })
                    .map_err(|e| e.to_string());
                Done::Found(listed, found)
            });
        self.error = started.err();
    }

    fn delete(&mut self, query: UnusedQuery, branches: Vec<UnusedBranch>) {
        let runner = self.target.runner.clone();
        let wake = self.target.wake.clone();
        // A push has a window, for its output and Abort.
        let window = query.remote.as_ref().map(|remote| Window {
            title: tr("Delete Branches").to_owned(),
            command: format!("git push --force-with-lease {remote} --delete"),
            aborted_text: tr("Aborted. Branches that are already deleted stay deleted."),
        });
        let started = self.job.start(
            "git-delete-branches",
            window,
            wake,
            move |context, on_event| {
                let done = delete(&runner, &query, branches, &context, on_event);
                Done::Deleted(query, done)
            },
        );
        match started {
            Ok(()) => self.deleting = true,
            Err(e) => self.error = Some(e),
        }
    }

    fn ticked(&self) -> Vec<UnusedBranch> {
        let ticked = self.rows.iter().filter(|r| r.ticked);
        ticked.map(|r| r.branch.clone()).collect()
    }

    fn table(&mut self, ui: &mut Ui, height: f32) {
        const WIDTHS: [f32; 4] = [230.0, 130.0, 100.0, 220.0];
        fn cell(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
            ui.allocate_ui_with_layout(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(width);
                    ui.set_max_width(width);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    add(ui);
                },
            );
        }
        ui.horizontal(|ui| {
            cell(ui, WIDTHS[0], |ui| {
                let mut all = !self.rows.is_empty() && self.rows.iter().all(|r| r.ticked);
                let any = !self.rows.is_empty();
                let header = ui.add_enabled(any, egui::Checkbox::without_text(&mut all));
                ui.ctx()
                    .accesskit_node_builder(header.id, |node| node.set_label(tr("Select all")));
                if header.changed() {
                    for row in &mut self.rows {
                        row.ticked = all;
                    }
                }
                ui.strong(tr("Name"));
            });
            let names = [tr("Last activity"), tr("Last author"), tr("Last message")];
            for (width, name) in WIDTHS[1..].iter().zip(names) {
                cell(ui, *width, |ui| {
                    ui.strong(name);
                });
            }
        });
        ui.separator();
        let area = ScrollArea::vertical()
            .id_salt("unused_branches_list")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        widgets::scroll_area(ui, area, |ui| {
            for row in &mut self.rows {
                ui.horizontal(|ui| {
                    cell(ui, WIDTHS[0], |ui| {
                        // The mark after the name keeps its room.
                        let mark = (!row.branch.merged).then(|| {
                            let font = egui::TextStyle::Body.resolve(ui.style());
                            let color = palette().ref_remote_branch;
                            let text = tr("(unmerged)").to_owned();
                            ui.painter().layout_no_wrap(text, font, color)
                        });
                        let taken = mark
                            .as_ref()
                            .map_or(0.0, |m| m.size().x + ui.spacing().item_spacing.x);
                        ui.scope(|ui| {
                            ui.set_max_width(ui.available_width() - taken);
                            ui.checkbox(&mut row.ticked, &row.branch.name)
                                .on_hover_text(&row.branch.name);
                        });
                        if mark.is_some() {
                            ui.colored_label(palette().ref_remote_branch, tr("(unmerged)"));
                        }
                    });
                    let date = fmt::full_date(row.branch.date);
                    let texts = [&date, &row.branch.author, &row.branch.subject];
                    for (width, text) in WIDTHS[1..].iter().zip(texts) {
                        cell(ui, *width, |ui| {
                            ui.add(egui::Label::new(text.as_str()).truncate());
                        });
                    }
                });
            }
        });
    }

    fn questions(&mut self, ctx: &Context) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        let text = if confirm.dangerous {
            trf(
                "DANGEROUS ACTION!\nBranches will be deleted on the remote '{0}'. This can not \
                 be undone.\nAre you sure you want to continue?",
                &[&confirm.query.remote.as_deref().unwrap_or_default()],
            )
        } else {
            let names = |unmerged: bool| -> String {
                let branches = confirm.branches.iter();
                let of = branches.filter(|b| !unmerged || !b.merged);
                of.map(|b| format!("\n{}", b.name)).collect()
            };
            let mut text = format!(
                "{}
{}",
                trf(
                    "Are you sure to delete {0} selected branches?",
                    &[&confirm.branches.len()]
                ),
                names(false)
            );
            let unmerged = names(true);
            if !unmerged.is_empty() {
                let into = &confirm.query.reference;
                let into = if into.is_empty() { "HEAD" } else { into };
                text += &trf(
                    "\n\nNOT merged into {0}, their commits are left dangling:{1}",
                    &[&into, &unmerged],
                );
            }
            text
        };
        let buttons = [(tr("Yes"), true), (tr("No"), true)];
        let Some(answer) =
            dialogs::choose(ctx, tr("Delete"), &text, Icon::Warning, None, &buttons, 1)
        else {
            return;
        };
        ctx.request_repaint();
        let Some(mut confirm) = self.confirm.take() else {
            return;
        };
        if answer != Some(0) {
            return;
        }
        if confirm.query.remote.is_some() && !confirm.dangerous {
            confirm.dangerous = true;
            self.confirm = Some(confirm);
        } else {
            self.delete(confirm.query, confirm.branches);
        }
    }
}

impl PluginWindow for DeleteWindow {
    fn poll(&mut self) -> Outcome {
        let mut outcome = Outcome::default();
        match self.job.poll() {
            Some(Done::Found(listed, Ok(branches))) => {
                let now = SystemTime::now().duration_since(UNIX_EPOCH);
                let now = now.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
                let oldest = now - i64::from(listed.form.days) * 86_400;
                self.rows = branches
                    .into_iter()
                    .map(|branch| Row {
                        // As GE ticks the old ones, but never one whose commits would be lost.
                        ticked: branch.merged && branch.date <= oldest,
                        branch,
                    })
                    .collect();
                self.listed = Some(listed);
            }
            Some(Done::Found(_, Err(error))) => self.error = Some(error),
            Some(Done::Deleted(query, done)) => {
                self.deleting = false;
                self.report = Some(report(&query, &done));
                self.report_seen = false;
                outcome.changed = true;
                self.rows.clear();
                self.listed = None;
                self.search_again = true;
            }
            None => {}
        }
        outcome
    }

    fn is_busy(&self) -> bool {
        self.job.is_running()
    }

    fn log(&self) -> Option<&str> {
        self.job.log()
    }

    fn report(&self) -> Option<&str> {
        self.report.as_deref()
    }

    fn hidden(&mut self) {
        self.job.hidden();
    }

    fn show(&mut self, ctx: &Context, keep_open: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::DeleteUnusedBranches.plugin().name);
        let width = (ctx.content_rect().width() - 40.0).min(740.0);
        // What the fields, the buttons and a margin leave of the window.
        let height = (ctx.content_rect().height() - 420.0).clamp(80.0, 300.0);
        let mut search = false;
        let mut delete = false;
        let ((), close) = dialogs::dialog(ctx, "delete_branches", title, width, |ui| {
            let unmerged = if self.form.include_unmerged {
                tr(", unmerged ones only if you tick them")
            } else {
                ""
            };
            ui.label(format!(
                "{}{unmerged}",
                trf(
                    "Choose branches to delete. Only branches that are fully merged in '{0}' will \
                     be deleted.",
                    &[&self.form.merged_into]
                )
            ));
            let busy = self.job.is_running();
            ui.add_enabled_ui(!busy, |ui| {
                search |= form(ui, &mut self.form, &self.remotes);
                search |= ui.button(tr("Search branches")).clicked();
            });
            // What is listed is what the fields say.
            if self.listed.as_ref().is_some_and(|l| l.form != self.form) {
                self.listed = None;
                self.rows.clear();
            }
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            let area = egui::ScrollArea::horizontal().id_salt("unused_branches_width");
            widgets::scroll_area(ui, area, |ui| {
                ui.vertical(|ui| self.table(ui, height));
            });
            ui.separator();
            let ticked = self.rows.iter().filter(|r| r.ticked).count();
            ui.label(if busy && self.deleting {
                tr("Deleting branches...").to_owned()
            } else if busy {
                tr("Loading...").to_owned()
            } else if self.listed.is_none() {
                tr("Press 'Search branches' to search for branches to delete.").to_owned()
            } else {
                trf("{0}/{1} branches selected.", &[&ticked, &self.rows.len()])
            });
            ui.horizontal(|ui| {
                let size = vec2(90.0, metrics::DIALOG_BUTTON_HEIGHT);
                if ui
                    .add_enabled(!busy, egui::Button::new(tr("Settings")).min_size(size))
                    .clicked()
                {
                    outcome.close = true;
                    outcome.then = Some(PluginCommand::Settings(Some(
                        PluginId::DeleteUnusedBranches,
                    )));
                }
                let button = egui::Button::new(tr("Delete")).min_size(size);
                delete = ui.add_enabled(!busy && ticked > 0, button).clicked();
                let button = egui::Button::new(tr("Close")).min_size(size);
                if ui.add_enabled(!self.deleting, button).clicked() {
                    outcome.close = true;
                }
            });
        });
        if search {
            self.error = None;
            self.search();
            ctx.request_repaint();
        }
        if delete && let Some(listed) = &self.listed {
            self.confirm = Some(Confirm {
                query: listed.query.clone(),
                branches: self.ticked(),
                dangerous: false,
            });
            ctx.request_repaint();
        }
        self.questions(ctx);
        let mut hold = false;
        let covered = self.confirm.is_some();
        self.job.show_window(ctx, keep_open, covered, &mut hold);
        self.job.show_prompt(ctx);
        if self.search_again && !self.job.has_window() {
            self.search_again = false;
            self.search();
            ctx.request_repaint();
        }
        if !self.job.has_window()
            && !self.report_seen
            && let Some(report) = &self.report
            && dialogs::message(ctx, title, report, Icon::Information)
        {
            self.report_seen = true;
            ctx.request_repaint();
        }
        outcome.close |= close && !self.deleting;
        outcome
    }
}
