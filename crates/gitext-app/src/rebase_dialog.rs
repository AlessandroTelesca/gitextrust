//! "Rebase" (GE's `FormRebase`): the dialog, what is read off the UI thread before a rebase
//! starts, and what is said about it afterwards. [`crate::sequencer_ops`] runs it; the todo list
//! of an interactive rebase is [`crate::todo_editor`].
//!
//! What can cost the user work is checked before anything starts:
//!
//! * uncommitted changes without "Auto stash" are refused, also before the todo list is read,
//!   which git would not refuse;
//! * commits that are on a remote are asked about, once, if the rebase rewrites them;
//! * the branch's old commit id is told afterwards, to go back to.
//!
//! Not ported from GE: the help picture and the button to choose the "From" commit from a list.

use gitext_i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::SystemTime;

use egui::{Context, TextEdit, Ui, vec2};
use gitext_git::{
    GitRunner, ObjectId, Operation, OperationState, RebaseOptions, RefNames, TodoList, head_branch,
    operation_state, rebase_todo, remaining_todo, supports_update_refs,
};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use crate::branch_dialogs::{combo_box, error_line, focus_selected, labeled};
use crate::dialogs;
use crate::op_prefs::OperationPrefs;
use crate::ops::OpCommand;
use crate::sequencer_dialogs::{DialogData, DialogResult};
use crate::sequencer_ops::error_text;

const WIDTH: f32 = 600.0;
const LABEL: f32 = 110.0;
const IGNORE_DATE_TIP: &str = "Sets the author date to the current date (same as\ncommit date), \
                               ignoring the original author date.";
const COMMITTER_DATE_TIP: &str =
    "Sets the commit date to the original author date\n(instead of the current date).";

/// How "Rebase" was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RebaseMode {
    /// Show the dialog.
    Dialog,
    /// "Selected commit": rebase right away, after a confirmation.
    Now,
    /// "Selected commit interactively...": to the todo list, after a confirmation.
    Interactive,
}

/// What a menu entry or key asks for.
#[derive(Clone, Debug)]
pub(crate) struct RebaseStart {
    /// What "Rebase on" starts with.
    pub(crate) onto: String,
    /// The commit `onto` was taken from: a name that means another commit is replaced by the id.
    pub(crate) at: Option<ObjectId>,
    pub(crate) mode: RebaseMode,
}

/// "Rebase..." of the Commands menu and Ctrl+Shift+E: the dialog, on the selected commit.
pub(crate) fn dialog_for(selected: Option<ObjectId>) -> OpCommand {
    OpCommand::Rebase(RebaseStart {
        onto: selected.map_or_else(String::new, |id| id.to_hex().to_string()),
        at: selected,
        mode: RebaseMode::Dialog,
    })
}

/// "Rebase current branch on this branch...": the dialog, on a ref of the side panel.
pub(crate) fn dialog_on(name: String, at: ObjectId) -> OpCommand {
    OpCommand::Rebase(RebaseStart {
        onto: name,
        at: Some(at),
        mode: RebaseMode::Dialog,
    })
}

pub(crate) struct RebaseDialog {
    pub(crate) mode: RebaseMode,
    /// `None` for a detached HEAD.
    current: Option<String>,
    refs: Vec<String>,
    heads: Vec<String>,
    onto: String,
    range: bool,
    from: String,
    to: String,
    interactive: bool,
    autosquash: bool,
    autosquash_config: Option<bool>,
    rebase_merges: bool,
    autostash: bool,
    dirty: bool,
    ignore_date: bool,
    committer_date: bool,
    /// `None` if git is too old for it.
    update_refs: Option<bool>,
    update_refs_config: Option<bool>,
    pub(crate) error: Option<String>,
    focus: bool,
}

/// What a commit of the todo list is shown with.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommitDetails {
    pub(crate) parents: Vec<ObjectId>,
    pub(crate) author: String,
    pub(crate) email: String,
    pub(crate) time: i64,
    pub(crate) message: String,
    /// Status letter and path; none for a merge.
    pub(crate) files: Vec<(String, String)>,
}

/// A todo list and what the editor shows with it.
#[derive(Debug)]
pub(crate) struct TodoData {
    pub(crate) list: TodoList,
    pub(crate) commits: HashMap<ObjectId, CommitDetails>,
    /// Commits of the list that are on a remote.
    pub(crate) pushed: HashSet<ObjectId>,
    pub(crate) onto: Option<ObjectId>,
    /// "topic onto main".
    pub(crate) what: String,
}

/// What became of the reading before a rebase.
pub(crate) enum Prepared {
    /// It cannot start; why.
    Refused(String),
    /// It can; `pushed` commits that are on a remote get rewritten.
    Run {
        options: RebaseOptions,
        pushed: usize,
    },
    /// The todo list of an interactive rebase.
    Edit {
        options: RebaseOptions,
        data: Box<TodoData>,
    },
}

fn output(runner: &GitRunner, args: &[&str]) -> Result<String, String> {
    let out = runner.run_ok(args).map_err(|e| error_text(&e))?;
    Ok(out.stdout_lossy().trim_end().to_owned())
}

fn resolve(runner: &GitRunner, name: &str) -> Option<ObjectId> {
    if name.is_empty() || name.starts_with('-') {
        return None;
    }
    let rev = format!("{name}^{{commit}}");
    let out = runner
        .run(["rev-parse", "--verify", "--quiet", &rev])
        .ok()?;
    ObjectId::from_hex(out.stdout.trim_ascii())
}

fn config_bool(runner: &GitRunner, key: &str) -> Option<bool> {
    let out = runner
        .run(["config", "--type=bool", "--get", key])
        .ok()
        .filter(|out| out.success())?;
    Some(out.stdout.trim_ascii() == b"true")
}

/// Tracked files differ from HEAD or the index.
fn uncommitted(runner: &GitRunner) -> Result<bool, String> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=no",
        "--ignore-submodules=all",
    ];
    Ok(!output(runner, &args)?.is_empty())
}

fn ids(text: &str) -> impl Iterator<Item = ObjectId> + '_ {
    text.lines().filter_map(|l| l.trim().parse().ok())
}

/// Those of `commits`, ancestors of `tip`, that a remote-tracking branch has.
fn on_a_remote(
    runner: &GitRunner,
    tip: ObjectId,
    commits: &[ObjectId],
) -> Result<HashSet<ObjectId>, String> {
    let tip = tip.to_hex().to_string();
    let local = output(runner, &["rev-list", "--not", "--remotes", "--not", &tip])?;
    let local: HashSet<ObjectId> = ids(&local).collect();
    Ok(commits
        .iter()
        .copied()
        .filter(|id| !local.contains(id))
        .collect())
}

/// Author, message and changed files of `commits`.
fn details(
    runner: &GitRunner,
    commits: &[ObjectId],
) -> Result<HashMap<ObjectId, CommitDetails>, String> {
    if commits.is_empty() {
        return Ok(HashMap::new());
    }
    let input: String = commits
        .iter()
        .map(|c| format!("{}\n", c.to_hex()))
        .collect();
    let args = [
        "log",
        "--no-walk=unsorted",
        "--stdin",
        "--no-show-signature",
        "--encoding=UTF-8",
        "--name-status",
        "--no-renames",
        "-z",
        "--format=%x01%H%x00%P%x00%an%x00%ae%x00%at%x00%B%x00",
    ];
    let out = runner
        .run_ok_with_input(args, input.as_bytes())
        .map_err(|e| error_text(&e))?;
    let text = out.stdout_lossy();
    Ok(text.split('\u{1}').filter_map(parse_details).collect())
}

fn parse_details(record: &str) -> Option<(ObjectId, CommitDetails)> {
    let mut fields = record.split('\0');
    let id: ObjectId = fields.next()?.parse().ok()?;
    let parents = fields
        .next()?
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    let author = fields.next()?.to_owned();
    let email = fields.next()?.to_owned();
    let time = fields.next()?.parse().unwrap_or(0);
    let message = fields.next()?.trim_end().to_owned();
    let mut rest = fields.map(|f| f.trim_start_matches('\n'));
    let mut files = Vec::new();
    while let Some(status) = rest.next() {
        if status.is_empty() {
            continue;
        }
        let Some(path) = rest.next() else { break };
        files.push((status.to_owned(), path.to_owned()));
    }
    Some((
        id,
        CommitDetails {
            parents,
            author,
            email,
            time,
            message,
            files,
        },
    ))
}

fn todo_data(
    runner: &GitRunner,
    list: TodoList,
    tip: Option<ObjectId>,
    onto: Option<ObjectId>,
    what: String,
) -> Result<Box<TodoData>, String> {
    let commits: Vec<ObjectId> = list.items.iter().filter_map(|i| i.commit).collect();
    let pushed = match tip {
        Some(tip) => on_a_remote(runner, tip, &commits)?,
        None => HashSet::new(),
    };
    Ok(Box::new(TodoData {
        commits: details(runner, &commits)?,
        list,
        pushed,
        onto,
        what,
    }))
}

fn prepare_rebase(runner: &GitRunner, options: RebaseOptions) -> Result<Prepared, String> {
    if let Some(state) = operation_state(runner).map_err(|e| error_text(&e))? {
        return Err(trf(
            "A {0} is in progress: finish or abort it first.",
            &[&state.operation.name()],
        ));
    }
    if !options.autostash && uncommitted(runner)? {
        return Err(tr(
            "Cannot rebase: you have uncommitted changes. Commit or stash them, or tick \
             \"Auto stash\".",
        )
        .to_owned());
    }
    let named =
        |name: &str| resolve(runner, name).ok_or_else(|| trf("'{0}' is not a commit.", &[&name]));
    let onto = named(&options.onto)?;
    let from = options.from.as_deref().map(named).transpose()?;
    let tip = options.branch.as_deref().unwrap_or("HEAD");
    let tip = resolve_branch(runner, tip).ok_or_else(|| trf("'{0}' is not a commit.", &[&tip]))?;
    if options.interactive {
        let list = rebase_todo(runner, &options).map_err(|e| error_text(&e))?;
        let branch = match &options.branch {
            Some(branch) => branch.clone(),
            None => current_branch(runner).unwrap_or_else(|| "HEAD".to_owned()),
        };
        let what = trf("Rebase {0} onto {1}", &[&branch, &options.onto]);
        let data = todo_data(runner, list, Some(tip), Some(onto), what)?;
        return Ok(Prepared::Edit { options, data });
    }
    let base = from.unwrap_or(onto);
    let range = format!("{}..{}", base.to_hex(), tip.to_hex());
    let merges = output(runner, &["rev-list", "--merges", "--max-count=1", &range])?;
    // git leaves commits that are on the new base already: nothing is rewritten.
    let stays = merges.is_empty()
        && !options.ignore_date
        && !options.committer_date_is_author_date
        && match from {
            Some(from) => from == onto,
            None => runner
                .run([
                    "merge-base",
                    "--is-ancestor",
                    &onto.to_hex().to_string(),
                    &tip.to_hex().to_string(),
                ])
                .map_err(|e| error_text(&e))?
                .success(),
        };
    let pushed = if stays {
        0
    } else {
        let commits: Vec<ObjectId> = ids(&output(runner, &["rev-list", &range])?).collect();
        on_a_remote(runner, tip, &commits)?.len()
    };
    Ok(Prepared::Run { options, pushed })
}

/// Read what decides whether `options` can be run. Blocks.
pub(crate) fn prepare(runner: &GitRunner, options: RebaseOptions) -> Prepared {
    prepare_rebase(runner, options).unwrap_or_else(Prepared::Refused)
}

fn current_branch(runner: &GitRunner) -> Option<String> {
    head_branch(runner).ok().flatten()
}

/// The commit of the branch `name`, which a tag of that name would hide from `rev-parse`; of
/// anything else that is no branch, such as `HEAD`, the commit it names.
fn resolve_branch(runner: &GitRunner, name: &str) -> Option<ObjectId> {
    resolve(runner, &format!("refs/heads/{name}")).or_else(|| resolve(runner, name))
}

/// The steps a stopped rebase has left.
pub(crate) fn remaining(runner: &GitRunner) -> Result<DialogData, String> {
    let state = operation_state(runner).map_err(|e| error_text(&e))?;
    let Some(state) = state.filter(|s| s.operation == Operation::Rebase) else {
        return Err(tr("There is no rebase in progress any more.").to_owned());
    };
    if state.unstarted {
        return Err(tr("The rebase never started: abort it.").to_owned());
    }
    let list = remaining_todo(runner).map_err(|e| error_text(&e))?;
    let mut what = match &state.rebase {
        Some(p) => trf(
            "Rebase in progress (step {0} of {1}). ",
            &[&p.done, &p.total],
        ),
        None => String::new(),
    };
    if state.interrupted {
        what += tr("The step that was cut off is not listed: Continue runs it first. ");
    }
    what += tr("Commits to re-apply");
    Ok(DialogData::Remaining(todo_data(
        runner, list, None, None, what,
    )?))
}

/// What the dialog starts with. While a rebase is stopped it is what is left of it instead.
pub(crate) fn load(
    runner: &GitRunner,
    start: RebaseStart,
    prefs: OperationPrefs,
) -> Result<DialogData, String> {
    if let Some(state) = operation_state(runner).map_err(|e| error_text(&e))? {
        if state.operation == Operation::Rebase {
            return remaining(runner);
        }
        return Err(trf(
            "A {0} is in progress: finish or abort it first.",
            &[&state.operation.name()],
        ));
    }
    let listed = output(
        runner,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(symref)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;
    let names = RefNames::load(runner).map_err(|e| error_text(&e))?;
    let (mut refs, mut heads) = (Vec::new(), Vec::new());
    for line in listed.lines() {
        let Some((full, "")) = line.split_once('\0') else {
            continue;
        };
        // "To" is the branch git checks out, which it takes by its name among the branches.
        if let Some(branch) = full.strip_prefix("refs/heads/") {
            heads.push(branch.to_owned());
        }
        refs.push(names.git_name(full).to_owned());
    }
    let current = current_branch(runner);
    let onto = match start.at {
        Some(at) if resolve(runner, &start.onto) != Some(at) => at.to_hex().to_string(),
        _ => start.onto,
    };
    let interactive = start.mode == RebaseMode::Interactive;
    let autosquash_config = config_bool(runner, "rebase.autosquash");
    let update_refs_config = config_bool(runner, "rebase.updaterefs");
    let supported = supports_update_refs(runner).map_err(|e| error_text(&e))?;
    let dirty = uncommitted(runner)?;
    Ok(DialogData::Rebase(Box::new(RebaseDialog {
        mode: start.mode,
        to: current.clone().unwrap_or_default(),
        current,
        refs,
        heads,
        onto,
        range: false,
        from: String::new(),
        interactive,
        autosquash: autosquash_config.unwrap_or(interactive),
        autosquash_config,
        rebase_merges: false,
        autostash: prefs.rebase_autostash,
        dirty,
        ignore_date: false,
        committer_date: false,
        update_refs: supported.then(|| update_refs_config.unwrap_or(false)),
        update_refs_config,
        error: None,
        focus: true,
    })))
}

impl RebaseDialog {
    /// What the dialog asks git for.
    pub(crate) fn options(&self) -> Result<RebaseOptions, String> {
        let onto = self.onto.trim();
        if onto.is_empty() {
            return Err(tr("Please select a branch").to_owned());
        }
        let (mut from, mut branch) = (None, None);
        if self.range {
            let (start, end) = (self.from.trim(), self.to.trim());
            if start.is_empty() || end.is_empty() {
                return Err(
                    tr("Give both ends of the range, or untick \"Specific range\".").to_owned(),
                );
            }
            from = Some(start.to_owned());
            // The current branch needs no checkout.
            branch = (Some(end) != self.current.as_deref()).then(|| end.to_owned());
        }
        Ok(RebaseOptions {
            onto: onto.to_owned(),
            from,
            branch,
            interactive: self.interactive,
            autosquash: self.interactive && self.autosquash,
            rebase_merges: self.rebase_merges,
            autostash: self.autostash,
            ignore_date: self.ignore_date,
            committer_date_is_author_date: !self.ignore_date && self.committer_date,
            // As GE: left to git's setting while the box says the same.
            update_refs: self
                .update_refs
                .filter(|&value| self.update_refs_config != Some(value)),
        })
    }

    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> DialogResult {
        let (submit, close) = dialogs::dialog(ctx, "rebase_dialog", tr("Rebase"), WIDTH, |ui| {
            if covered {
                ui.disable();
            }
            self.form(ui, covered)
        });
        if covered {
            return DialogResult::Open;
        }
        if close {
            return DialogResult::Close;
        }
        if !submit {
            return DialogResult::Open;
        }
        match self.options() {
            Ok(options) => {
                self.error = None;
                DialogResult::Prepare(options)
            }
            Err(e) => {
                self.error = Some(e);
                DialogResult::Open
            }
        }
    }

    /// `true` when "Rebase" was asked for.
    fn form(&mut self, ui: &mut Ui, covered: bool) -> bool {
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = false;
        let mut changed = false;
        ui.label(tr("Rebase current branch on top of another branch"));
        ui.add_space(6.0);
        labeled(ui, tr("Current branch:"), LABEL, |ui, _| {
            ui.strong(self.current.as_deref().unwrap_or(tr("(detached HEAD)")));
        });
        labeled(ui, tr("Rebase on"), LABEL, |ui, label| {
            let field = combo_box(
                ui,
                &mut self.onto,
                "rebase_onto",
                tr("Rebase on list"),
                label,
                width,
                &self.refs,
            );
            if std::mem::take(&mut self.focus) && !covered {
                focus_selected(ui, &field, &self.onto);
            }
            changed |= field.changed();
            submit |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let interactive = ui.checkbox(&mut self.interactive, tr("Interactive Rebase"));
            if interactive.changed() && self.interactive && self.autosquash_config.is_none() {
                self.autosquash = true;
            }
            changed |= interactive.changed();
            changed |= ui
                .checkbox(&mut self.rebase_merges, tr("Preserve Merges"))
                .changed();
            let squash = egui::Checkbox::new(&mut self.autosquash, tr("Autosquash"));
            ui.add_enabled(self.interactive, squash);
            let stash = egui::Checkbox::new(&mut self.autostash, tr("Auto stash"));
            changed |= ui.add_enabled(self.dirty, stash).changed();
        });
        ui.horizontal_wrapped(|ui| {
            let ignore = egui::Checkbox::new(&mut self.ignore_date, tr("Ignore date"));
            ui.add_enabled(!self.committer_date, ignore)
                .on_hover_text(tr(IGNORE_DATE_TIP));
            let committer = egui::Checkbox::new(
                &mut self.committer_date,
                tr("Committer date is author date"),
            );
            ui.add_enabled(!self.ignore_date, committer)
                .on_hover_text(tr(COMMITTER_DATE_TIP));
            if let Some(update) = &mut self.update_refs {
                ui.checkbox(update, tr("Update dependent refs"));
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            changed |= ui.checkbox(&mut self.range, tr("Specific range")).changed();
            ui.add_enabled_ui(self.range, |ui| {
                let label = ui.label(tr("From (exc.)")).id;
                let from = TextEdit::singleline(&mut self.from);
                let size = vec2(110.0, metrics::TEXT_BOX_HEIGHT);
                let from = from
                    .margin(widgets::TEXT_BOX_MARGIN)
                    .id(egui::Id::unique("rebase_from"));
                changed |= ui.add_sized(size, from).labelled_by(label).changed();
                let label = ui.label(tr("To")).id;
                let field = combo_box(
                    ui,
                    &mut self.to,
                    "rebase_to",
                    tr("To list"),
                    label,
                    170.0,
                    &self.heads,
                );
                changed |= field.changed();
            });
        });
        if changed {
            self.error = None;
        }
        if let Some(error) = &self.error {
            ui.add_space(4.0);
            error_line(ui, error);
        }
        ui.add_space(8.0);
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            let response = ui.add(egui::Button::new(tr("Rebase")).min_size(size));
            dialogs::default_focus(ui, &response, "rebase_dialog");
            submit |= response.clicked();
        });
        submit
    }
}

/// The question before rebasing commits that are on a remote.
pub(crate) fn pushed_text(pushed: usize) -> String {
    trf(
        "{0} {0:commit|commits} this rebases {0:is|are} on a remote already. Rebasing rewrites history: the remote \
         keeps the old commits, you will have to force push, and others who have them get \
         diverging copies.\n\nRebase anyway?",
        &[&pushed],
    )
}

/// The command line, for the process window.
pub(crate) fn command_line(options: &RebaseOptions) -> String {
    let mut words = vec!["git rebase".to_owned()];
    let mut add = |on: bool, word: &str| {
        if on {
            words.push(word.to_owned());
        }
    };
    add(options.ignore_date, "--ignore-date");
    add(
        options.committer_date_is_author_date,
        "--committer-date-is-author-date",
    );
    add(options.interactive, "-i");
    add(options.interactive && options.autosquash, "--autosquash");
    add(options.rebase_merges, "--rebase-merges");
    add(options.update_refs == Some(true), "--update-refs");
    add(options.update_refs == Some(false), "--no-update-refs");
    add(options.autostash, "--autostash");
    match &options.from {
        Some(from) => words.extend([format!("--onto={}", options.onto), from.clone()]),
        None => words.push(options.onto.clone()),
    }
    words.extend(options.branch.clone());
    words.join(" ")
}

/// Where the rebased branch was before.
#[derive(Debug)]
pub(crate) struct OldTip {
    /// `None` for a detached HEAD.
    branch: Option<String>,
    id: ObjectId,
}

impl OldTip {
    /// Before a rebase with `options` starts.
    pub(crate) fn before_start(runner: &GitRunner, options: &RebaseOptions) -> Option<Self> {
        let branch = options.branch.clone().or_else(|| current_branch(runner));
        let id = resolve_branch(runner, options.branch.as_deref().unwrap_or("HEAD"))?;
        Some(Self { branch, id })
    }

    /// Of the rebase in progress, before it goes on.
    pub(crate) fn in_progress(runner: &GitRunner, work_tree: &std::path::Path) -> Option<Self> {
        let line = |name: &str| {
            let name = format!("rebase-merge/{name}");
            let path = output(runner, &["rev-parse", "--git-path", &name]).ok()?;
            let text = std::fs::read_to_string(work_tree.join(path)).ok()?;
            Some(text.trim().to_owned())
        };
        let branch =
            line("head-name").and_then(|n| n.strip_prefix("refs/heads/").map(str::to_owned));
        let id = line("orig-head")?.parse().ok()?;
        Some(Self { branch, id })
    }

    /// The branch (`None`: a detached HEAD), if it is still where it was.
    pub(crate) fn unmoved(&self, runner: &GitRunner) -> Option<Option<String>> {
        let now = resolve_branch(runner, self.branch.as_deref().unwrap_or("HEAD"))?;
        (now == self.id).then(|| self.branch.clone())
    }

    /// What is said once the rebase is done; `None` if nothing moved.
    pub(crate) fn report(&self, runner: &GitRunner) -> Option<String> {
        let now = resolve_branch(runner, self.branch.as_deref().unwrap_or("HEAD"))?;
        if now == self.id {
            return None;
        }
        let what = self.branch.as_deref().unwrap_or("HEAD");
        let id = self.id.to_hex();
        Some(trf(
            "{0} was rebased.\n\nBefore, it was at {1}.\nTo go back: check out {0} and run \
             \"git reset --keep {1}\".",
            &[&what, &id],
        ))
    }
}

/// A step this app cut off itself, by a cancel: continuing it needs no question. Told by git's
/// list of the steps taken, which any step run since, here or elsewhere, has written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnCut {
    file: PathBuf,
    steps: Vec<u8>,
    written: Option<SystemTime>,
}

impl OwnCut {
    pub(crate) fn read(runner: &GitRunner) -> Option<Self> {
        let path = output(runner, &["rev-parse", "--git-path", "rebase-merge/done"]).ok()?;
        let file = runner.cwd().join(path);
        let steps = std::fs::read(&file).ok()?;
        let written = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        Some(Self {
            file,
            steps,
            written,
        })
    }
}

/// How the step an interrupted rebase stopped in is called.
pub(crate) fn cut_name(state: &OperationState) -> String {
    match (&state.current, &state.subject) {
        (Some(id), Some(subject)) => trf("commit {0} \"{1}\"", &[&id.short(10), &subject]),
        _ => tr("the step that was cut off").to_owned(),
    }
}

/// git's own `--continue` drops the step.
pub(crate) fn cut_warning(state: &OperationState) -> String {
    let lost = cut_name(state);
    trf(
        "Continue here, not in a terminal: git itself would leave out {0}.",
        &[&lost],
    )
}

/// What a cancel in this app left: the cut to remember, and what to say about it.
#[derive(Clone, Debug)]
pub(crate) struct Cut {
    pub(crate) own: Option<OwnCut>,
    /// `None` where the step made its commit.
    pub(crate) warning: Option<String>,
}

/// Read after a command was cancelled; `None` if no step of a rebase was cut off.
pub(crate) fn cut(runner: &GitRunner) -> Option<Cut> {
    let state = operation_state(runner).ok().flatten()?;
    (state.interrupted || state.unsettled).then(|| Cut {
        own: OwnCut::read(runner),
        warning: state.interrupted.then(|| cut_warning(&state)),
    })
}
