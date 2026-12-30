//! One git command at a time on a thread of its own, with everything it reports: the process
//! window (GE's `FormProcess`), the password questions and Abort. It needs no open repository.
//! Fetch, pull, push and clone are built on it; so is anything else that runs git for long or
//! may be asked for a password.
//!
//! The owner of a [`CommandRunner`]
//!
//! 1. [`start`](CommandRunner::start)s a command, with a window or without one;
//! 2. calls [`poll`](CommandRunner::poll) every frame, which returns what the command made
//!    once it is done (the window then shows how it ended);
//! 3. draws, after its own dialog, the window ([`show_window`](CommandRunner::show_window)) and,
//!    on top of everything, the password question ([`show_prompt`](CommandRunner::show_prompt));
//! 4. calls [`cancel`](CommandRunner::cancel) when it gives the command up, and
//!    [`shutdown`](CommandRunner::shutdown) when the application ends.

use gitext_i18n::trf;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use egui::Context;
use gitext_git::askpass;
use gitext_git::{CancelToken, ProgressEvent, RemoteContext};

use crate::process_dialog::{CredentialPrompt, End, Process, ProcessResult};

/// What the commands report is taken over in portions, so that a flood cannot stall a frame.
const EVENTS_PER_FRAME: usize = 10_000;

/// Wakes the user interface from the command's thread.
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a command made.
pub(crate) trait CommandResult: Send + 'static {
    /// How its process window says it ended.
    fn end(&self) -> End;

    /// Why git could not be run, for the window's log.
    fn error(&self) -> Option<&str> {
        None
    }
}

/// The process window of a command.
pub(crate) struct Window {
    pub(crate) title: String,
    /// The command line, the first line of the log.
    pub(crate) command: String,
    /// What the window says after an Abort.
    pub(crate) aborted_text: &'static str,
}

enum Message<T> {
    Progress(ProgressEvent),
    Done(T),
}

struct Running {
    /// Tells the messages of this command from those of one that was given up.
    serial: u64,
    cancel: CancelToken,
    wake: Wake,
}

pub(crate) struct CommandRunner<T> {
    /// The program git and ssh ask for passwords; `None`: this program.
    pub(crate) askpass: Option<PathBuf>,
    tx: Sender<(u64, Message<T>)>,
    rx: Receiver<(u64, Message<T>)>,
    /// Numbers the commands and the password prompts.
    serial: u64,
    running: Option<Running>,
    window: Option<Process>,
    /// Whether the window was drawn in the last frame.
    window_drawn: bool,
    /// Password questions of the running command, shown one at a time.
    prompts: VecDeque<CredentialPrompt>,
    /// The threads of the commands that may still be running.
    threads: Vec<(CancelToken, JoinHandle<()>)>,
}

impl<T: CommandResult> CommandRunner<T> {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            askpass: None,
            tx,
            rx,
            serial: 0,
            running: None,
            window: None,
            window_drawn: false,
            prompts: VecDeque::new(),
            threads: Vec::new(),
        }
    }

    /// Run `job` on a thread called `name`. It gets the [`RemoteContext`] to hand to
    /// `gitext-git` and where to report to. With a `window` its progress and output are shown
    /// there (which replaces the window of an earlier command); without one only its password
    /// questions are. An earlier command that still runs is given up.
    pub(crate) fn start(
        &mut self,
        name: &str,
        window: Option<Window>,
        wake: Wake,
        job: impl FnOnce(RemoteContext, &mut dyn FnMut(ProgressEvent)) -> T + Send + 'static,
    ) -> Result<(), String> {
        if let Some(earlier) = self.running.take() {
            earlier.cancel.cancel();
        }
        self.prompts.clear();
        self.serial += 1;
        let serial = self.serial;
        let cancel = CancelToken::new();
        let show_log = self.window.as_ref().is_none_or(|p| p.show_log);
        self.window = window.map(|w| {
            let mut process = Process::new(w.title, &w.command, w.aborted_text, cancel.clone());
            process.show_log = show_log;
            process
        });
        let context = RemoteContext {
            askpass: self.askpass.clone().or_else(askpass::current_program),
            cancel: cancel.clone(),
        };
        let (tx, thread_wake) = (self.tx.clone(), Arc::clone(&wake));
        let spawned = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let result = job(context, &mut |event| {
                    let _ = tx.send((serial, Message::Progress(event)));
                    thread_wake();
                });
                let _ = tx.send((serial, Message::Done(result)));
                thread_wake();
            });
        match spawned {
            Ok(thread) => {
                self.threads.push((cancel.clone(), thread));
                self.running = Some(Running {
                    serial,
                    cancel,
                    wake,
                });
                Ok(())
            }
            Err(e) => {
                self.window = None;
                Err(trf("Cannot start a thread: {0}", &[&e]))
            }
        }
    }

    /// Take over what the thread sent. `Some` once, when the command is done.
    pub(crate) fn poll(&mut self) -> Option<T> {
        self.threads.retain(|(_, t)| !t.is_finished());
        let mut budget = EVENTS_PER_FRAME;
        while budget > 0
            && let Ok((serial, message)) = self.rx.try_recv()
        {
            budget -= 1;
            // A dropped prompt is cancelled, so messages of a command given up need nothing.
            if self.running.as_ref().is_none_or(|r| r.serial != serial) {
                continue;
            }
            match message {
                Message::Progress(ProgressEvent::Prompt(prompt)) => {
                    self.serial += 1;
                    self.prompts
                        .push_back(CredentialPrompt::new(self.serial, prompt));
                }
                Message::Progress(event) => {
                    if let Some(window) = &mut self.window {
                        window.progress(event);
                    }
                }
                Message::Done(result) => {
                    self.running = None;
                    // Whatever still waits for an answer is moot.
                    self.prompts.clear();
                    if let Some(window) = &mut self.window {
                        window.finish(result.end(), result.error());
                    }
                    return Some(result);
                }
            }
        }
        if budget == 0
            && let Some(running) = &self.running
        {
            // The rest in the next frame.
            (running.wake)();
        }
        None
    }

    /// Whether a command is running.
    pub(crate) fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Whether there is a process window.
    pub(crate) fn has_window(&self) -> bool {
        self.window.is_some()
    }

    /// Whether the window shows a command that succeeded.
    pub(crate) fn window_succeeded(&self) -> bool {
        self.window.as_ref().is_some_and(Process::succeeded)
    }

    /// The output in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        Some(&self.window.as_ref()?.log)
    }

    /// Add `text` to the output in the process window.
    pub(crate) fn note(&mut self, text: &str) {
        if let Some(window) = &mut self.window {
            window.note(text);
        }
    }

    /// Close the process window. Never while its command runs: that would go on unseen.
    pub(crate) fn close_window(&mut self) {
        let running = self.window.as_ref().is_some_and(Process::is_running);
        debug_assert!(!running, "a running command loses its window");
        if !running {
            self.window = None;
        }
    }

    /// Something else lies over the window: it appears anew afterwards.
    pub(crate) fn hidden(&mut self) {
        self.window_drawn = false;
    }

    /// Draw the process window and take care of its buttons.
    ///
    /// `covered`: a question of the owner lies over it. `hold`: a window under it is new in
    /// this frame, so this one has to wait (egui keeps the old order of windows that appear in
    /// the same frame); it is set if this one is new, for the windows above. Returns the new
    /// value of "Keep dialog open" if the box was clicked.
    pub(crate) fn show_window(
        &mut self,
        ctx: &Context,
        keep_open: bool,
        covered: bool,
        hold: &mut bool,
    ) -> Option<bool> {
        let mut result = ProcessResult::Open;
        let mut drawn = false;
        if let Some(window) = &mut self.window
            && !*hold
        {
            let covered = covered || !self.prompts.is_empty();
            result = window.show(ctx, keep_open, covered);
            *hold = !self.window_drawn;
            drawn = true;
        }
        self.window_drawn = drawn;
        match result {
            ProcessResult::Open => return None,
            ProcessResult::Close => self.close_window(),
            ProcessResult::Abort => {
                if let Some(window) = &mut self.window {
                    window.abort();
                }
                self.prompts.clear();
            }
            ProcessResult::KeepOpen(keep) => {
                ctx.request_repaint();
                return Some(keep);
            }
        }
        ctx.request_repaint();
        None
    }

    /// Whether a password question waits for an answer.
    pub(crate) fn has_prompt(&self) -> bool {
        !self.prompts.is_empty()
    }

    /// Draw the password question, if there is one. It is the topmost window.
    pub(crate) fn show_prompt(&mut self, ctx: &Context) {
        if let Some(prompt) = self.prompts.front_mut()
            && prompt.show(ctx)
        {
            self.prompts.pop_front();
            ctx.request_repaint();
        }
    }
}

impl<T> Drop for CommandRunner<T> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl<T> CommandRunner<T> {
    /// Give up the command, its window and its questions. git is killed.
    pub(crate) fn cancel(&mut self) {
        // Dropping the open password questions cancels them.
        self.prompts.clear();
        if let Some(running) = self.running.take() {
            running.cancel.cancel();
        }
        self.window = None;
    }

    /// Stop every command and wait for it: git has a session of its own and would outlive the
    /// application.
    pub(crate) fn shutdown(&mut self) {
        self.cancel();
        for (cancel, _) in &self.threads {
            cancel.cancel();
        }
        for (_, thread) in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}
