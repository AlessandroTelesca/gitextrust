//! What the Commit dialog does beyond staging and committing: "Commit & push", "Create branch",
//! the reset buttons and the menus of the message, the templates and the options.
//!
//! The push, branch and reset dialogs are those of the main window, run by controllers of this
//! window's own so that they lie over it.

use std::path::PathBuf;
use std::sync::Arc;

use egui::Context;
use gitext_git::{GpgSign, previous_commit_messages, submodule_changes_message};
use gitext_ui::Icon;

use super::{CommitWindow, Event, Focus, Prompt, Side};
use crate::branch_ops::{self, BranchCommand, BranchOps};
use crate::commit_templates::{self, TemplateDialog};
use crate::config::{CommitPrefs, ConfigDir, Prefs, remember};
use crate::discard_ops::{self, DiscardCommand, DiscardOps};
use crate::ops::Target;
use crate::remote_ops::{self, RemoteCommand, RemoteOps};

/// The GPG choice of the "Options" menu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Gpg {
    /// "Git default GPG signing".
    #[default]
    Default,
    /// "Do not sign commit".
    NoSign,
    /// "Sign with default GPG".
    Sign,
    /// "Sign with specific GPG".
    SignWithKey,
}

/// The choices of the "Options" menu that hold for this window only, as in GE.
#[derive(Debug, Default)]
pub(crate) struct Options {
    pub(crate) sign_off: bool,
    /// `name <mail>`; empty leaves the author to git.
    pub(crate) author: String,
    /// Skip the hooks. Never on from the start, and off again after each commit.
    pub(crate) no_verify: bool,
    pub(crate) gpg: Gpg,
    /// The key of [`Gpg::SignWithKey`].
    pub(crate) gpg_key: String,
}

impl Options {
    pub(super) fn gpg_sign(&self) -> GpgSign {
        match self.gpg {
            Gpg::Default => GpgSign::Default,
            Gpg::NoSign => GpgSign::No,
            Gpg::Sign => GpgSign::Yes,
            Gpg::SignWithKey => GpgSign::Key(self.gpg_key.clone()),
        }
    }

    /// The commit is signed because of this menu.
    pub(crate) fn signs(&self) -> bool {
        matches!(self.gpg, Gpg::Sign | Gpg::SignWithKey)
    }
}

/// The controllers and dialogs that lie over the window.
pub(super) struct Sessions {
    remotes: RemoteOps,
    branches: BranchOps,
    discard: DiscardOps,
    templates: Option<Box<TemplateDialog>>,
}

impl Sessions {
    pub(super) fn new(config_dir: Option<ConfigDir>, askpass: Option<PathBuf>) -> Self {
        let mut remotes = RemoteOps::new(config_dir.clone());
        remotes.runner.askpass = askpass;
        Self {
            remotes,
            branches: BranchOps::new(config_dir.clone()),
            discard: DiscardOps::new(config_dir),
            templates: None,
        }
    }
}

/// A push of this window that is not over.
pub(super) struct Pushing {
    /// A commit was made first.
    committed: bool,
    pushed: bool,
}

impl CommitWindow {
    /// Whether a dialog, a question or a command of another controller lies over the window.
    pub(crate) fn is_covered(&self) -> bool {
        let sessions = &self.sessions;
        self.conflicts.is_some()
            || sessions.remotes.is_active()
            || sessions.branches.is_active()
            || sessions.discard.is_active()
            || sessions.templates.is_some()
    }

    /// Whether such a command is running, which closing the window would stop halfway.
    pub(crate) fn is_working(&self) -> bool {
        let sessions = &self.sessions;
        sessions.remotes.is_busy() || sessions.branches.is_busy() || sessions.discard.is_busy()
    }

    /// The application ends: stop a running push.
    pub(crate) fn shutdown(&mut self) {
        self.sessions.remotes.shutdown();
    }

    fn target(&self) -> Target {
        Target {
            runner: self.runner.clone(),
            work_tree: self.work_tree.clone(),
            wake: Arc::clone(&self.wake),
        }
    }

    /// [`CommitWindow::inform`], below a message that is still up.
    fn say(&mut self, title: &'static str, text: String, icon: Icon) {
        match &mut self.prompt {
            Some(Prompt::Info { text: shown, .. }) => {
                shown.push_str("\n\n");
                shown.push_str(&text);
            }
            _ => self.inform(title, text, icon),
        }
    }

    // -----------------------------------------------------------------------------------------
    // After a commit, and the push
    // -----------------------------------------------------------------------------------------

    /// The commit was made: empty the editor, then push if that was asked for, or close.
    pub(super) fn after_commit(&mut self) {
        let amended = std::mem::take(&mut self.amend);
        let message = std::mem::take(&mut self.message);
        let last = message.trim_end().to_owned();
        self.set_pref(|p| p.last_message.clone_from(&last));
        self.prefill = None;
        self.picked = None;
        self.previous = None;
        self.options.no_verify = false;
        self.from_template = self.template.is_some();
        self.message = self.template.clone().unwrap_or_default();
        // The draft is used up.
        self.save_message();
        self.focus = Some(if self.entries(Side::Unstaged).is_empty() {
            Focus::Message
        } else {
            Focus::List(Side::Unstaged)
        });
        if std::mem::take(&mut self.then_push) {
            self.start_push(true, amended);
        } else {
            self.close_after_commit();
        }
    }

    /// "Close dialog after each commit" and "… when all changes are committed".
    fn close_after_commit(&mut self) {
        let clean = self.status_error().is_none()
            && self.entries(Side::Unstaged).is_empty()
            && self.entries(Side::Staged).is_empty();
        if self.prefs.close_after_commit || (self.prefs.close_after_last_commit && clean) {
            self.done = true;
        }
    }

    /// The text of the "Commit & push" button, and whether it only pushes.
    pub(crate) fn push_button(&self) -> (&'static str, bool) {
        let nothing = self.snapshot.as_ref().is_some_and(|s| {
            s.status.is_ok() && !s.merging && self.entries.iter().all(Vec::is_empty)
        });
        if self.amend && self.prefs.force_push_when_amend {
            ("Commit & force push", false)
        } else if nothing && !self.amend {
            ("Push", true)
        } else {
            ("Commit & push", false)
        }
    }

    /// The "Push" button: there is nothing to commit.
    pub(crate) fn push_only(&mut self) {
        if self.busy.is_none() && !self.is_covered() {
            self.start_push(false, false);
        }
    }

    fn start_push(&mut self, committed: bool, amended: bool) {
        self.sessions.remotes.reload_prefs();
        let command = RemoteCommand::CommitPush {
            force_with_lease: amended && self.prefs.force_push_when_amend,
            amended,
        };
        self.push = Some(Pushing {
            committed,
            pushed: false,
        });
        let wake = Arc::clone(&self.wake);
        let (runner, work_tree) = (self.runner.clone(), self.work_tree.clone());
        let out = self
            .sessions
            .remotes
            .run_on(runner, work_tree, wake, command);
        self.after_remote(out);
    }

    /// Once the push and its windows are gone: close, or say that the commit stayed here.
    fn settle_push(&mut self) {
        if self.sessions.remotes.is_active() {
            return;
        }
        let Some(push) = self.push.take() else {
            return;
        };
        if !push.committed {
            return;
        }
        if push.pushed {
            self.close_after_commit();
        } else {
            let text = "The commit was made, but it was not pushed.".to_owned();
            self.say("Commit & push", text, Icon::Warning);
        }
    }

    fn after_remote(&mut self, out: remote_ops::Outcome) {
        if out.pushed
            && let Some(push) = &mut self.push
        {
            push.pushed = true;
        }
        if out.reload {
            self.refresh();
            (self.committed)(true);
        }
        if let Some((title, text, icon)) = out.message {
            self.say(title, text, icon);
        }
        if out.resolve {
            self.resolve_conflicts();
        }
        if out.checkout {
            self.branch_command(BranchCommand::Checkout {
                branch: None,
                remote: false,
            });
        }
        if !out.delete_branches.is_empty() {
            let names = out.delete_branches;
            self.branch_command(BranchCommand::Delete { names });
        }
        if out.manage.is_some() {
            let text = "Add or change remotes with \"Remote repositories...\" in the Repository \
                        menu of the main window.";
            self.say("Remote repositories", text.to_owned(), Icon::Information);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Branch and reset
    // -----------------------------------------------------------------------------------------

    /// The "Create branch" button: at the checked-out commit.
    pub(crate) fn create_branch(&mut self) {
        self.branch_command(BranchCommand::Create { start: None });
    }

    fn branch_command(&mut self, command: BranchCommand) {
        if self.sessions.branches.is_active() {
            return;
        }
        let wake = Arc::clone(&self.wake);
        let (runner, work_tree) = (self.runner.clone(), self.work_tree.clone());
        let out = self
            .sessions
            .branches
            .run_on(runner, work_tree, wake, command);
        self.after_branch(out);
    }

    fn after_branch(&mut self, out: branch_ops::Outcome) {
        if out.reload {
            self.refresh();
            (self.committed)(true);
        }
        if let Some((title, text, icon)) = out.message {
            self.say(title, text, icon);
        }
        if let Some((title, text)) = out.resolve {
            self.say(title, text, Icon::Warning);
        }
    }

    /// "Reset all changes" and "Reset unstaged changes".
    pub(crate) fn discard(&mut self, command: DiscardCommand) {
        if self.busy.is_some() || self.is_covered() {
            return;
        }
        let target = self.target();
        let out = self.sessions.discard.run(target, command);
        self.after_discard(out);
    }

    fn after_discard(&mut self, out: discard_ops::Outcome) {
        if out.changed {
            self.refresh();
            (self.committed)(false);
        }
        if let Some((title, text, icon)) = out.message {
            self.say(title, text, icon);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Frames
    // -----------------------------------------------------------------------------------------

    pub(super) fn poll_sessions(&mut self) {
        let out = self.sessions.remotes.poll();
        self.after_remote(out);
        let out = self.sessions.branches.poll();
        self.after_branch(out);
        let out = self.sessions.discard.poll();
        self.after_discard(out);
        self.settle_push();
    }

    /// Draw the dialogs of the controllers.
    pub(crate) fn show_sessions(&mut self, ctx: &Context) {
        let out = self.sessions.remotes.show(ctx);
        self.after_remote(out);
        let out = self.sessions.branches.show(ctx, None);
        self.after_branch(out);
        let out = self.sessions.discard.show(ctx);
        self.after_discard(out);
        if let Some(dialog) = &mut self.sessions.templates
            && let Some(answer) = dialog.show(ctx)
        {
            self.sessions.templates = None;
            if let Some(saved) = answer {
                self.set_pref(|p| {
                    p.templates.clone_from(&saved.templates);
                    p.validation.clone_from(&saved.validation);
                });
            }
            ctx.request_repaint();
        }
        self.settle_push();
    }

    // -----------------------------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------------------------

    /// Change a remembered setting.
    pub(crate) fn set_pref(&mut self, change: impl Fn(&mut CommitPrefs)) {
        remember(&mut self.prefs, self.config_dir.as_ref(), change);
    }

    /// The settings dialog saved something.
    pub(crate) fn reload_prefs(&mut self) {
        if let Some(dir) = &self.config_dir {
            self.prefs = CommitPrefs::load(dir);
        }
    }

    /// The window has the focus again.
    pub(crate) fn refresh_on_focus(&mut self) {
        if self.prefs.refresh_on_focus {
            self.refresh_quietly();
        }
    }

    // -----------------------------------------------------------------------------------------
    // The message
    // -----------------------------------------------------------------------------------------

    /// The "Commit message" menu was opened.
    pub(crate) fn load_previous(&mut self) {
        self.previous = None;
        let (count, mine) = (self.prefs.previous_messages, self.prefs.only_my_messages);
        self.spawn(move |runner| {
            let messages = previous_commit_messages(runner, count, mine);
            Event::Messages(messages.unwrap_or_default())
        });
    }

    /// What that menu lists: the messages of the last commits, and first that of the last
    /// commit made in this program if it is not one of them. `None` while they are read.
    pub(crate) fn previous_entries(&self) -> Option<Vec<String>> {
        let mut list = self.previous.clone()?;
        let last = self.prefs.last_message.trim_end();
        let count = self.prefs.previous_messages;
        if count > 0 && !last.is_empty() && !list.iter().any(|m| m.trim_end() == last) {
            list.truncate(count - 1);
            list.insert(0, last.to_owned());
        }
        Some(list)
    }

    /// GE's "Generate a list of changes in submodules".
    pub(crate) fn generate_submodule_message(&mut self) {
        let staged: Vec<PathBuf> = self
            .entries(Side::Staged)
            .iter()
            .map(|e| e.path.clone())
            .collect();
        self.spawn(move |runner| {
            let message = submodule_changes_message(runner, &staged);
            Event::Generated(message.map_err(|e| e.to_string()))
        });
    }

    /// Put `text` into the message box for a menu. What was typed is only replaced after a
    /// question.
    pub(crate) fn offer_message(&mut self, text: String) {
        let message = Some(&self.message);
        let replaceable = self.message.trim().is_empty()
            || self.message == text
            || message == self.template.as_ref()
            || message == self.prepared.as_ref()
            || message == self.prefill.as_ref()
            || message == self.picked.as_ref();
        if replaceable {
            self.put_message(text);
        } else {
            self.prompt = Some(Prompt::ReplaceMessage(text));
        }
    }

    pub(crate) fn put_message(&mut self, text: String) {
        self.message.clone_from(&text);
        self.picked = Some(text);
        self.from_template = false;
        self.focus = Some(Focus::Message);
    }

    /// A template of the "Commit templates" menu.
    pub(crate) fn use_template(&mut self, slot: usize) {
        let Some(template) = self.prefs.templates.get(slot) else {
            return;
        };
        let branch = self.snapshot.as_ref().and_then(|s| {
            let status = s.status.as_ref().ok()?;
            status.branch.head.clone()
        });
        let text = commit_templates::apply_template(template, &branch.unwrap_or_default());
        self.offer_message(text);
    }

    /// A type of "Conventional commit".
    pub(crate) fn use_type(&mut self, kind: &str) {
        let (message, cursor) = commit_templates::with_type(&self.message, kind);
        self.message = message;
        self.cursor_to = Some(cursor);
        self.focus = Some(Focus::Message);
    }

    /// A footer of "Conventional commit".
    pub(crate) fn add_footer(&mut self, footer: &str) {
        self.message = commit_templates::with_footer(&self.message, footer);
        self.cursor_to = Some(self.message.chars().count());
        self.focus = Some(Focus::Message);
    }

    /// "Commit message settings".
    pub(crate) fn open_template_settings(&mut self) {
        self.reload_prefs();
        let prefs = &self.prefs;
        let dialog = TemplateDialog::new(&prefs.templates, &prefs.validation);
        self.sessions.templates = Some(Box::new(dialog));
    }
}
