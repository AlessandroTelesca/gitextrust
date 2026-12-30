//! Managing remotes (GE's `FormRemotes` and the menus of the remote nodes): the dialog of
//! [`crate::remotes_dialog`], the changes of the configuration on a background thread and the
//! fetch that follows in a process window.
//!
//! One action runs at a time. No message repeats a URL: they may hold passwords.

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use egui::{Context, ViewportId};
use gitext_git::{
    FetchOptions, FetchRemote, GitError, GitRunner, RemoteContext, TagMode, add_remote,
    branch_upstreams, configured_remotes, fetch, redact_passwords, remove_disabled_remote,
    remove_remote, rename_remote, set_branch_merge, set_branch_remote, set_remote_enabled,
    set_remote_urls,
};
use gitext_ui::Icon;

use crate::dialogs;
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Wake, Window};
use crate::remote_ops::RemoteCommand;
use crate::remotes_dialog::{Fields, RemotesData, RemotesDialog, RemotesRequest};
use crate::repo::RepoView;
use crate::stash_ops::error_text;

const TITLE: &str = "Remote repositories";

/// What a menu or a button asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RemotesCommand {
    /// The dialog, showing `remote`; `then` is run once it is closed (the pull or push dialog
    /// it was opened from).
    Manage {
        remote: Option<String>,
        then: Option<RemoteCommand>,
    },
    Fetch {
        remote: String,
        prune: bool,
    },
    SetEnabled {
        remote: String,
        enabled: bool,
        fetch: bool,
    },
}

/// What the owner has to do after a call of [`RemotesOps`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// The configuration or the refs changed: read the repository again.
    pub(crate) changed: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    pub(crate) then: Option<RemoteCommand>,
}

/// How a fetch ended.
pub(crate) struct Fetched {
    success: bool,
    cancelled: bool,
    error: Option<String>,
}

impl CommandResult for Fetched {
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

/// What a change of the configuration leaves to be done.
#[derive(Default)]
struct Applied {
    changed: bool,
    /// The remote to show.
    select: Option<String>,
    /// Fetch this remote now.
    fetch: Option<String>,
    /// What git had to say.
    note: Option<String>,
    /// The upstream of a branch was saved.
    upstream: bool,
}

struct Reply {
    result: Result<Applied, String>,
    /// Read after the change, for the dialog.
    data: Option<Result<RemotesData, String>>,
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    dialog: Option<Box<RemotesDialog>>,
    /// The configuration is being read or written.
    busy: bool,
    /// "Fetch and prune" of this remote waits for a yes.
    confirm_prune: Option<String>,
    then: Option<RemoteCommand>,
    drawn: bool,
}

pub(crate) struct RemotesOps {
    pub(crate) runner: CommandRunner<Fetched>,
    session: Option<Session>,
    tx: Sender<(u64, Reply)>,
    rx: Receiver<(u64, Reply)>,
    opened: u64,
}

impl Default for RemotesOps {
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

fn warning(text: &str) -> Option<(&'static str, String, Icon)> {
    let text = dialogs::sentence(&redact_passwords(text));
    Some((tr(TITLE), text, Icon::Warning))
}

fn read(runner: &GitRunner) -> Result<RemotesData, GitError> {
    let refs = runner.run_ok(["for-each-ref", "--format=%(refname)", "refs/remotes"])?;
    Ok(RemotesData {
        remotes: configured_remotes(runner)?,
        branches: branch_upstreams(runner)?,
        remote_branches: refs
            .stdout_lossy()
            .lines()
            .filter_map(|l| l.strip_prefix("refs/remotes/"))
            .filter(|name| !name.ends_with("/HEAD"))
            .map(str::to_owned)
            .collect(),
    })
}

/// "Save changes": add the remote, or rename it and change its URLs.
fn save(
    runner: &GitRunner,
    original: Option<Fields>,
    fields: &Fields,
) -> Result<Applied, GitError> {
    let invalid = |text: &str| {
        GitError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            text.to_owned(),
        ))
    };
    let (name, url) = (fields.name.trim(), fields.url.trim());
    let push = fields.push();
    let mut applied = Applied {
        changed: true,
        select: Some(name.to_owned()),
        ..Applied::default()
    };
    let Some(old) = original else {
        add_remote(runner, name, url, push.map(std::ffi::OsStr::new))?;
        applied.fetch = Some(name.to_owned());
        return Ok(applied);
    };
    let urls = url != old.url.trim() || push != old.push();
    // Refused before the remote is renamed, not after.
    if urls && url.is_empty() {
        return Err(invalid(tr("no URL given")));
    }
    if urls && (url.starts_with('-') || push.is_some_and(|p| p.starts_with('-'))) {
        return Err(invalid(tr("a URL cannot start with '-'")));
    }
    if name != old.name {
        let note = rename_remote(runner, &old.name, name)?;
        applied.note = (!note.trim().is_empty()).then_some(note);
    }
    if urls {
        set_remote_urls(runner, name, url, push.map(std::ffi::OsStr::new))?;
    }
    applied.fetch = (url != old.url.trim()).then(|| name.to_owned());
    Ok(applied)
}

fn delete(runner: &GitRunner, name: &str, disabled: bool) -> Result<Applied, GitError> {
    let mut applied = Applied {
        changed: true,
        ..Applied::default()
    };
    // An inactive remote goes like an active one, with its tracking branches, unless an active
    // one has its name.
    if disabled && set_remote_enabled(runner, name, true).is_err() {
        remove_disabled_remote(runner, name)?;
        return Ok(applied);
    }
    let note = remove_remote(runner, name)?;
    applied.note = (!note.trim().is_empty()).then_some(note);
    Ok(applied)
}

fn toggle(
    runner: &GitRunner,
    name: &str,
    enabled: bool,
    then_fetch: bool,
) -> Result<Applied, GitError> {
    set_remote_enabled(runner, name, enabled)?;
    Ok(Applied {
        changed: true,
        select: Some(name.to_owned()),
        fetch: then_fetch.then(|| name.to_owned()),
        ..Applied::default()
    })
}

fn upstream(
    runner: &GitRunner,
    branch: &str,
    remote: Option<&str>,
    merge: Option<&str>,
) -> Result<Applied, GitError> {
    if let Some(remote) = remote {
        set_branch_remote(runner, branch, Some(remote))?;
    }
    if let Some(merge) = merge {
        set_branch_merge(runner, branch, Some(merge))?;
    }
    Ok(Applied {
        changed: true,
        upstream: true,
        ..Applied::default()
    })
}

impl RemotesOps {
    /// Whether a dialog, a command or its window is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running.
    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.busy) || self.runner.is_running()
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
        if let Some(session) = &mut self.session {
            session.drawn = false;
        }
        self.runner.hidden();
    }

    /// Run `job` for the current session, and read for its dialog afterwards.
    fn start(
        &mut self,
        job: impl FnOnce(&GitRunner) -> Result<Applied, GitError> + Send + 'static,
        out: &mut Outcome,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let (id, runner, tx, wake) = (
            session.id,
            session.runner.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        let dialog = session.dialog.is_some();
        let spawned = std::thread::Builder::new()
            .name("git-remotes".into())
            .spawn(move || {
                let result = job(&runner).map_err(error_text);
                let data = dialog.then(|| read(&runner).map_err(error_text));
                let _ = tx.send((id, Reply { result, data }));
                wake();
            });
        match spawned {
            Ok(_) => session.busy = true,
            Err(e) => out.message = warning(&trf("Cannot start a thread: {0}", &[&e])),
        }
    }

    fn fetch(&mut self, remote: String, prune: bool, out: &mut Outcome) {
        let Some(session) = &self.session else {
            return;
        };
        let (runner, wake) = (session.runner.clone(), Arc::clone(&session.wake));
        let (title, flags) = if prune {
            (tr("Fetch and prune"), " --prune --force")
        } else {
            (tr("Fetch"), "")
        };
        let window = Window {
            title: format!("{title} '{remote}'"),
            command: format!("git fetch --progress{flags} {remote}"),
            aborted_text: tr("Aborted"),
        };
        let options = FetchOptions {
            remote: FetchRemote::Named(remote),
            prune,
            prune_tags: false,
            tags: TagMode::Default,
            refspec: None,
        };
        let started = self.runner.start(
            "git-fetch-remote",
            Some(window),
            wake,
            move |context: RemoteContext, emit| {
                let result = fetch(&runner, &options, &context, &mut *emit);
                let (success, error) = match result {
                    Ok(result) => (result.success(), None),
                    Err(GitError::Cancelled) => (false, None),
                    Err(e) => (false, Some(error_text(e))),
                };
                Fetched {
                    success,
                    cancelled: !success && context.cancel.is_cancelled(),
                    error,
                }
            },
        );
        match started {
            Ok(()) => (session.wake)(),
            Err(e) => out.message = warning(&e),
        }
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    /// `confirm_prune`: ask before pruning, as the pull settings say.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        repo: &RepoView,
        command: RemotesCommand,
        confirm_prune: bool,
    ) -> Outcome {
        let mut out = Outcome::default();
        if self.session.is_some() {
            return out;
        }
        let wake_ctx = ctx.clone();
        self.opened += 1;
        // The window of an earlier command.
        self.runner.cancel();
        self.session = Some(Session {
            id: self.opened,
            runner: repo.info.runner(),
            work_tree: repo.root(),
            wake: Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT)),
            dialog: None,
            busy: false,
            confirm_prune: None,
            then: None,
            drawn: false,
        });
        let Some(session) = &mut self.session else {
            return out;
        };
        match command {
            RemotesCommand::Manage { remote, then } => {
                session.dialog = Some(Box::new(RemotesDialog::new(remote)));
                session.then = then;
                self.start(|_| Ok(Applied::default()), &mut out);
            }
            RemotesCommand::Fetch { remote, prune } => {
                if prune && confirm_prune {
                    session.confirm_prune = Some(remote);
                } else {
                    self.fetch(remote, prune, &mut out);
                }
            }
            RemotesCommand::SetEnabled {
                remote,
                enabled,
                fetch,
            } => self.start(
                move |runner| toggle(runner, &remote, enabled, fetch),
                &mut out,
            ),
        }
        self.drop_finished(&mut out);
        ctx.request_repaint();
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        while out.message.is_none()
            && let Ok((id, reply)) = self.rx.try_recv()
        {
            let Some(session) = self.session.as_mut().filter(|s| s.id == id) else {
                continue;
            };
            session.busy = false;
            (session.wake)();
            let applied = match reply.result {
                Ok(applied) => applied,
                Err(e) => {
                    out.message = warning(&e);
                    // A rename may have happened before the URL was refused.
                    Applied {
                        changed: true,
                        ..Applied::default()
                    }
                }
            };
            out.changed |= applied.changed;
            if let Some(note) = applied.note {
                let note = redact_passwords(&note).into_owned();
                out.message = Some((tr(TITLE), note, Icon::Information));
            }
            match reply.data {
                Some(Ok(data)) => {
                    if let Some(dialog) = &mut session.dialog {
                        dialog.set_data(data, applied.select, applied.upstream);
                    }
                }
                Some(Err(e)) => {
                    out.message = warning(&e);
                    session.dialog = None;
                }
                None => {}
            }
            if let Some(remote) = applied.fetch {
                self.fetch(remote, false, &mut out);
            }
        }
        if let Some(fetched) = self.runner.poll() {
            out.changed = true;
            // The dialog lists the branches of the remote.
            if self.session.as_ref().is_some_and(|s| s.dialog.is_some()) && fetched.success {
                self.start(|_| Ok(Applied::default()), &mut out);
            }
        }
        self.drop_finished(&mut out);
        out
    }

    fn drop_finished(&mut self, out: &mut Outcome) {
        let window = self.runner.has_window();
        if let Some(session) = self
            .session
            .take_if(|s| !window && s.dialog.is_none() && !s.busy && s.confirm_prune.is_none())
        {
            out.then = session.then;
        }
    }

    /// Draw the dialog, the question and the process window. Returns the new value of "Keep
    /// dialog open" if the box was clicked.
    pub(crate) fn show(&mut self, ctx: &Context, keep_open: bool) -> (Outcome, Option<bool>) {
        let mut out = Outcome::default();
        let covered = self.runner.has_window();
        let Some(session) = &mut self.session else {
            return (out, None);
        };
        let mut request = None;
        let mut hold = false;
        if let Some(dialog) = &mut session.dialog {
            request = dialog.show(ctx, session.busy, covered);
            // A process window that appears in the same frame would land under the dialog.
            hold = !session.drawn;
            session.drawn = true;
        }
        if let Some(remote) = session.confirm_prune.clone() {
            let text = trf(
                "Are you sure you want to prune the branches of '{0}' that are gone there?",
                &[&remote],
            );
            let buttons = [(tr("Yes"), true), (tr("Cancel"), true)];
            let title = tr("Fetch and prune");
            if let Some(answer) =
                dialogs::choose(ctx, title, &text, Icon::Warning, None, &buttons, 1)
            {
                session.confirm_prune = None;
                if answer == Some(0) {
                    self.fetch(remote, true, &mut out);
                }
                ctx.request_repaint();
            }
        }
        let keep = self.runner.show_window(ctx, keep_open, false, &mut hold);
        if hold {
            ctx.request_repaint();
        } else {
            self.runner.show_prompt(ctx);
        }
        if let Some(request) = request {
            self.submit(request, &mut out);
            ctx.request_repaint();
        }
        if !keep.unwrap_or(keep_open) && self.runner.window_succeeded() {
            self.runner.close_window();
            ctx.request_repaint();
        }
        self.drop_finished(&mut out);
        (out, keep)
    }

    fn submit(&mut self, request: RemotesRequest, out: &mut Outcome) {
        match request {
            RemotesRequest::Close => {
                if let Some(session) = &mut self.session {
                    session.dialog = None;
                }
            }
            RemotesRequest::Save { original, fields } => {
                self.start(move |runner| save(runner, original, &fields), out);
            }
            RemotesRequest::Delete { name, disabled } => {
                self.start(move |runner| delete(runner, &name, disabled), out);
            }
            RemotesRequest::SetEnabled { name, enabled } => {
                self.start(move |runner| toggle(runner, &name, enabled, false), out);
            }
            RemotesRequest::Upstream {
                branch,
                remote,
                merge,
            } => {
                self.start(
                    move |runner| upstream(runner, &branch, remote.as_deref(), merge.as_deref()),
                    out,
                );
            }
        }
    }
}
