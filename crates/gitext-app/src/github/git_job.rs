//! The git commands of the windows (clone, fetch), with their process window and password
//! questions.

use gitext_i18n::tr;
use std::path::PathBuf;
use std::sync::Arc;

use egui::{Context, ViewportId};
use gitext_git::{GitError, ProgressEvent, RemoteContext, RemoteResult};

use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Window};

/// How a command of a window ended.
#[derive(Debug, Default)]
pub(super) struct Done {
    pub(super) success: bool,
    cancelled: bool,
    /// git could not be run, or a step after the first one did not work.
    pub(super) error: Option<String>,
}

impl Done {
    /// What a command that talks to a server came to.
    pub(super) fn of(result: Result<RemoteResult, GitError>) -> Self {
        match result {
            Ok(result) => Self {
                success: result.success(),
                ..Self::default()
            },
            Err(GitError::Cancelled) => Self {
                cancelled: true,
                ..Self::default()
            },
            Err(e) => Self::failed(e.to_string()),
        }
    }

    pub(super) fn failed(error: String) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

impl CommandResult for Done {
    fn end(&self) -> End {
        match self {
            Self { success: true, .. } => End::Succeeded,
            Self {
                cancelled: true, ..
            } => End::Aborted,
            _ => End::Failed,
        }
    }

    fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

pub(super) struct Jobs {
    runner: CommandRunner<Done>,
}

impl Jobs {
    pub(super) fn new(askpass: Option<PathBuf>) -> Self {
        let mut runner = CommandRunner::new();
        runner.askpass = askpass;
        Self { runner }
    }

    pub(super) fn start(
        &mut self,
        ctx: &Context,
        title: &str,
        command: &str,
        job: impl FnOnce(RemoteContext, &mut dyn FnMut(ProgressEvent)) -> Done + Send + 'static,
    ) -> Result<(), String> {
        let window = Window {
            title: title.to_owned(),
            command: command.to_owned(),
            aborted_text: tr("Aborted"),
        };
        let wake = ctx.clone();
        let wake = Arc::new(move || wake.request_repaint_of(ViewportId::ROOT));
        self.runner.start("github-git", Some(window), wake, job)
    }

    /// Take over what the command made, once.
    pub(super) fn poll(&mut self, keep_open: bool) -> Option<Done> {
        let done = self.runner.poll()?;
        if done.success && !keep_open {
            self.runner.close_window();
        }
        Some(done)
    }

    /// A command runs, or its window is still open.
    pub(super) fn is_busy(&self) -> bool {
        self.runner.is_running() || self.runner.has_window()
    }

    pub(super) fn is_running(&self) -> bool {
        self.runner.is_running()
    }

    pub(super) fn log(&self) -> Option<&str> {
        self.runner.log()
    }

    /// Draw the process window and the password question; the new "Keep dialog open".
    pub(super) fn show(&mut self, ctx: &Context, keep_open: bool) -> Option<bool> {
        let mut hold = false;
        let keep = self.runner.show_window(ctx, keep_open, false, &mut hold);
        self.runner.show_prompt(ctx);
        keep
    }
}
