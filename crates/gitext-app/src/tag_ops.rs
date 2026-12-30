//! Creating, deleting, pushing and showing tags: the dialog of the action, the local commands on
//! a background thread and the network ones in a process window.
//!
//! One action runs at a time.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::Context;
use gitext_git::{
    CreateTag, DeleteReport, ForceMode, GitError, GitRunner, ObjectId, ProgressEvent, RefKind,
    RemoteContext, TagDetails, create_tag, delete_remote_tag, delete_tags, list_remotes, push_tag,
    tag_details, validate_tag_name,
};
use gitext_ui::Icon;

use crate::artificial::is_artificial;
use crate::dialogs;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Wake, Window};
use crate::repo::RepoView;
use crate::stash_ops::error_text;
use crate::tag_dialogs::{CreateDialog, DeleteDialog, PushDialog, Remotes, TagDialog, TagResult};

/// What a menu or a hotkey asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TagCommand {
    /// "Create new tag here..." / "Create tag..."; `None`: at the selected commit.
    Create {
        target: Option<ObjectId>,
    },
    /// "Delete tag...", with these tags chosen already.
    Delete {
        names: Vec<String>,
    },
    Push {
        name: String,
    },
    Details {
        name: String,
    },
}

/// What the owner has to do after a call of [`TagOps`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// The refs changed: read the repository again.
    pub(crate) changed: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
}

/// How a network command ended.
pub(crate) struct Sent {
    success: bool,
    cancelled: bool,
    error: Option<String>,
}

impl CommandResult for Sent {
    fn end(&self) -> End {
        if self.success {
            End::Succeeded
        } else if self.cancelled {
            End::Aborted
        } else {
            End::Failed
        }
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

enum Event {
    Remotes(Result<Remotes, String>),
    Details(Result<TagDetails, String>),
    Checked(String, Result<(), String>),
    Created(Result<(), String>),
    Deleted(Result<DeleteReport, String>),
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    command: TagCommand,
    /// The tags there were when the action started.
    tags: Vec<String>,
    /// Reading before the dialog.
    loading: bool,
    dialog: Option<TagDialog>,
    /// The progress text of the local command that is running.
    busy: Option<&'static str>,
    /// Push the new tag to this remote once it is created.
    push_to: Option<(String, String)>,
    /// Delete the tags from this remote once they are deleted here.
    delete_from: Option<String>,
}

pub(crate) struct TagOps {
    pub(crate) runner: CommandRunner<Sent>,
    session: Option<Session>,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    opened: u64,
}

impl Default for TagOps {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            runner: CommandRunner::new(),
            session: None,
            tx,
            rx,
            opened: 0,
        }
    }
}

/// The remotes and the one of the checked-out `branch`.
fn read_remotes(runner: &GitRunner, branch: Option<&str>) -> Result<Remotes, String> {
    let names: Vec<String> = list_remotes(runner)
        .map_err(error_text)?
        .into_iter()
        .map(|r| r.name)
        .collect();
    let configured = branch.and_then(|branch| {
        let key = format!("branch.{branch}.remote");
        let out = runner.run(["config", "--get", &key]).ok()?;
        let name = out.stdout_lossy().trim().to_owned();
        names.contains(&name).then_some(name)
    });
    let current = configured
        .or_else(|| names.iter().find(|n| *n == "origin").cloned())
        .or_else(|| names.first().cloned());
    Ok(Remotes { names, current })
}

fn thread(name: &str, job: impl FnOnce() + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name(name.into())
        .spawn(job)
        .map(|_| ())
        .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))
}

impl TagOps {
    /// Whether a dialog, a command or its window is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.loading || s.busy.is_some())
            || self.runner.is_running()
    }

    /// Drop a session that belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if self
            .session
            .take_if(|s| Some(s.work_tree.as_path()) != work_tree)
            .is_some()
        {
            self.runner.cancel();
        }
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.session = None;
        self.runner.shutdown();
    }

    /// Something else lies over the windows: they appear anew afterwards.
    pub(crate) fn hidden(&mut self) {
        self.runner.hidden();
    }

    /// Run `send` on a thread for the current session.
    fn in_background(
        &mut self,
        name: &str,
        job: impl FnOnce(&GitRunner) -> Event + Send + 'static,
    ) -> Result<(), String> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        let (id, runner, tx, wake) = (
            session.id,
            session.runner.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        thread(name, move || {
            let _ = tx.send((id, job(&runner)));
            wake();
        })
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    pub(crate) fn run(&mut self, ctx: &Context, repo: &RepoView, command: TagCommand) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let refs = repo.refs.as_deref();
        let mut tags: Vec<String> = refs
            .map(|s| {
                s.refs
                    .iter()
                    .filter(|r| r.kind == RefKind::Tag)
                    .map(|r| r.short_name().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        tags.sort_by_key(|t| t.to_lowercase());
        let branch = refs.and_then(|s| s.head.branch_short_name().map(str::to_owned));
        let command = match command {
            TagCommand::Create { target } => TagCommand::Create {
                // An artificial row stands for the checked-out commit.
                target: target
                    .or(repo.selected)
                    .filter(|&id| !is_artificial(id))
                    .or_else(|| refs.and_then(|s| s.head.id)),
            },
            other => other,
        };
        let ctx = ctx.clone();
        self.opened += 1;
        self.session = Some(Session {
            id: self.opened,
            runner: repo.info.runner(),
            work_tree: repo.root(),
            wake: Arc::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT)),
            command: command.clone(),
            tags,
            loading: true,
            dialog: None,
            busy: None,
            push_to: None,
            delete_from: None,
        });
        // The window of an earlier command.
        self.runner.cancel();
        let started = match command {
            TagCommand::Details { name } => self.in_background("git-tag-read", move |runner| {
                Event::Details(tag_details(runner, &name).map_err(error_text))
            }),
            _ => self.in_background("git-tag-read", move |runner| {
                Event::Remotes(read_remotes(runner, branch.as_deref()))
            }),
        };
        if let Err(e) = started {
            self.session = None;
            out.message = Some((tr("Tag"), e, Icon::Warning));
        }
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while out.message.is_none()
            && let Ok((id, event)) = self.rx.try_recv()
        {
            if self.session.as_ref().is_some_and(|s| s.id == id) {
                self.event(event, &mut out);
            }
        }
        if let Some(sent) = self.runner.poll()
            && !sent.success
            && let Some(session) = &self.session
            && matches!(session.command, TagCommand::Delete { .. })
        {
            self.runner.note(tr(
                "The tags that are gone here may still be on the remote.",
            ));
        }
        self.drop_finished();
        out
    }

    fn drop_finished(&mut self) {
        let window = self.runner.has_window();
        if self
            .session
            .as_ref()
            .is_some_and(|s| !s.loading && s.dialog.is_none() && s.busy.is_none() && !window)
        {
            self.session = None;
        }
    }

    fn event(&mut self, event: Event, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        match event {
            Event::Remotes(remotes) => {
                session.loading = false;
                let remotes = match remotes {
                    Ok(remotes) => remotes,
                    Err(e) => {
                        out.message = Some((tr("Tag"), e, Icon::Warning));
                        self.session = None;
                        return;
                    }
                };
                let tags = session.tags.clone();
                session.dialog = match &session.command {
                    TagCommand::Create { target } => Some(TagDialog::Create(Box::new(
                        CreateDialog::new(*target, tags, &remotes),
                    ))),
                    TagCommand::Delete { names } => {
                        Some(TagDialog::Delete(DeleteDialog::new(names, tags, &remotes)))
                    }
                    TagCommand::Push { name } if !remotes.names.is_empty() => {
                        Some(TagDialog::Push(PushDialog::new(name.clone(), &remotes)))
                    }
                    TagCommand::Push { .. } => {
                        out.message = Some((
                            tr("Push tag"),
                            tr("The repository has no remote.").to_owned(),
                            Icon::Information,
                        ));
                        None
                    }
                    TagCommand::Details { .. } => None,
                };
                (session.wake)();
            }
            Event::Details(details) => {
                session.loading = false;
                match details {
                    Ok(details) => {
                        session.dialog = Some(TagDialog::Details(Box::new(details)));
                        (session.wake)();
                    }
                    Err(e) => {
                        out.message = Some((tr("Tag details"), e, Icon::Warning));
                        self.session = None;
                    }
                }
            }
            Event::Checked(name, result) => {
                if let Some(TagDialog::Create(d)) = &mut session.dialog {
                    d.name_checked(name, result);
                    (session.wake)();
                }
            }
            Event::Created(result) => {
                session.busy = None;
                (session.wake)();
                match result {
                    Ok(()) => {
                        out.changed = true;
                        session.dialog = None;
                        if let Some((remote, tag)) = session.push_to.take() {
                            self.push(remote, tag, ForceMode::None, out);
                        }
                    }
                    // The dialog stays, to try again.
                    Err(e) => out.message = Some((tr("Tag"), dialogs::sentence(&e), Icon::Warning)),
                }
            }
            Event::Deleted(result) => {
                session.busy = None;
                session.dialog = None;
                out.changed = true;
                (session.wake)();
                let report = match result {
                    Ok(report) => report,
                    Err(e) => {
                        out.message =
                            Some((tr("Delete tag"), dialogs::sentence(&e), Icon::Warning));
                        return;
                    }
                };
                if !report.refused.is_empty() {
                    let kept: Vec<String> = report
                        .refused
                        .iter()
                        .map(|(tag, why)| format!("{tag}: {}", why.trim()))
                        .collect();
                    out.message = Some((tr("Delete tag"), kept.join("\n"), Icon::Warning));
                }
                if let Some(remote) = session.delete_from.take()
                    && !report.deleted.is_empty()
                {
                    self.delete_from_remote(remote, report.deleted, out);
                }
            }
        }
    }

    /// Run a network command in a process window.
    fn send(
        &mut self,
        title: String,
        command: String,
        job: impl FnOnce(&GitRunner, &RemoteContext, &mut dyn FnMut(ProgressEvent)) -> Sent
        + Send
        + 'static,
        out: &mut Outcome,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let (runner, wake) = (session.runner.clone(), Arc::clone(&session.wake));
        let window = Window {
            title,
            command,
            aborted_text: tr("Aborted"),
        };
        let started =
            self.runner
                .start("git-tag-push", Some(window), wake, move |context, emit| {
                    job(&runner, &context, emit)
                });
        match started {
            Ok(()) => {
                if let Some(session) = &self.session {
                    (session.wake)();
                }
            }
            Err(e) => out.message = Some((tr("Tag"), dialogs::sentence(&e), Icon::Warning)),
        }
    }

    fn push(&mut self, remote: String, tag: String, force: ForceMode, out: &mut Outcome) {
        let title = trf("Push tag to '{0}'", &[&remote]);
        let flag = if force == ForceMode::Force { " -f" } else { "" };
        let command = format!("git push{flag} {remote} refs/tags/{tag}");
        self.send(
            title,
            command,
            move |runner, context, emit| {
                let result = push_tag(runner, &remote, &tag, force, context, emit);
                sent(context, result.map(|r| r.success()))
            },
            out,
        );
    }

    fn delete_from_remote(&mut self, remote: String, tags: Vec<String>, out: &mut Outcome) {
        let title = trf("Delete tag from '{0}'", &[&remote]);
        let refs: Vec<String> = tags.iter().map(|t| format!(":refs/tags/{t}")).collect();
        let command = format!("git push {remote} {}", refs.join(" "));
        self.send(
            title,
            command,
            move |runner, context, emit| {
                let mut all = Sent {
                    success: true,
                    cancelled: false,
                    error: None,
                };
                for tag in &tags {
                    let result = delete_remote_tag(runner, &remote, tag, context, &mut *emit);
                    let one = sent(context, result.map(|r| r.success()));
                    all.success &= one.success;
                    all.error = one.error.or(all.error);
                    if one.cancelled {
                        all.cancelled = true;
                        all.success = false;
                        break;
                    }
                }
                all
            },
            out,
        );
    }

    fn submit(&mut self, result: TagResult, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        if !matches!(result, TagResult::Open) {
            (session.wake)();
        }
        match result {
            TagResult::Open => {}
            TagResult::Close => session.dialog = None,
            TagResult::Refuse(title, text) => {
                out.message = Some((title, text, Icon::Warning));
            }
            TagResult::Create { options, push_to } => {
                session.push_to = push_to.map(|remote| (remote, options.name.clone()));
                session.busy = Some(tr("Creating tag…"));
                self.create(options, out);
            }
            TagResult::Delete { names, remote } => {
                session.delete_from = remote;
                session.busy = Some(tr("Deleting…"));
                let started = self.in_background("git-tag", move |runner| {
                    Event::Deleted(delete_tags(runner, &names).map_err(error_text))
                });
                self.not_started(started, out);
            }
            TagResult::Push { tag, remote, force } => {
                session.dialog = None;
                self.push(remote, tag, force, out);
            }
        }
    }

    fn create(&mut self, options: CreateTag, out: &mut Outcome) {
        let started = self.in_background("git-tag", move |runner| {
            Event::Created(create_tag(runner, &options).map(|_| ()).map_err(error_text))
        });
        self.not_started(started, out);
    }

    fn not_started(&mut self, started: Result<(), String>, out: &mut Outcome) {
        if let Err(e) = started {
            self.session = None;
            out.message = Some((tr("Tag"), e, Icon::Warning));
        }
    }

    /// Draw the dialog or the process window. `keep_open`: "Keep dialog open" of the latter; the
    /// new value is returned if the box was clicked.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        repo: Option<&RepoView>,
        keep_open: bool,
    ) -> (Outcome, Option<bool>) {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return (out, None);
        };
        let mut result = TagResult::Open;
        let mut to_check = None;
        if let Some(dialog) = &mut session.dialog {
            result = dialog.show(ctx, repo, session.busy);
            if let TagDialog::Create(d) = dialog {
                to_check = d.name_to_check();
            }
        } else if session.loading {
            dialogs::progress(ctx, tr("Reading…"));
        }
        if let Some(name) = to_check {
            let checked = name.clone();
            let started = self.in_background("git-tag-check", move |runner| {
                let result = validate_tag_name(runner, &checked).map(|_| ());
                Event::Checked(checked, result)
            });
            self.not_started(started, &mut out);
        }
        let mut hold = false;
        let keep = self.runner.show_window(ctx, keep_open, false, &mut hold);
        if hold {
            ctx.request_repaint();
        } else {
            self.runner.show_prompt(ctx);
        }
        self.submit(result, &mut out);
        if !keep.unwrap_or(keep_open) && self.runner.window_succeeded() {
            self.runner.close_window();
            ctx.request_repaint();
        }
        self.drop_finished();
        (out, keep)
    }
}

/// How a push ended.
fn sent(context: &RemoteContext, result: Result<bool, GitError>) -> Sent {
    let (success, error) = match result {
        Ok(success) => (success, None),
        Err(GitError::Cancelled) => (false, None),
        Err(e) => (false, Some(error_text(e))),
    };
    Sent {
        success,
        cancelled: !success && context.cancel.is_cancelled(),
        error,
    }
}
