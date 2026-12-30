//! Work of a plugin on a thread of its own, which reports as it goes and stops when its window
//! is closed.

use gitext_i18n::trf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use gitext_git::CancelToken;

/// The work and what it reported; dropping it stops the work and the git it runs.
pub(crate) struct Job<T> {
    reports: Receiver<T>,
    cancel: CancelToken,
    ended: bool,
}

/// What [`Job::poll`] found.
pub(crate) enum Report<T> {
    News(T),
    /// Nothing yet.
    Running,
    /// The thread ended and everything was taken.
    Over,
}

impl<T: Send + 'static> Job<T> {
    /// Run `work` on a thread called `name`. It tells through its second argument, which also
    /// wakes the window, and stops once the token is cancelled.
    pub(crate) fn start(
        name: &str,
        wake: Arc<dyn Fn() + Send + Sync>,
        work: impl FnOnce(&CancelToken, &mut dyn FnMut(T)) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, reports) = mpsc::channel();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                work(&token, &mut |report| {
                    if tx.send(report).is_ok() {
                        wake();
                    }
                });
                drop(tx);
                wake();
            })
            .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))?;
        Ok(Self {
            reports,
            cancel,
            ended: false,
        })
    }

    pub(crate) fn poll(&mut self) -> Report<T> {
        match self.reports.try_recv() {
            Ok(report) => Report::News(report),
            Err(TryRecvError::Empty) => Report::Running,
            Err(TryRecvError::Disconnected) => {
                self.ended = true;
                Report::Over
            }
        }
    }

    /// Whether [`Job::poll`] has not seen the end yet.
    pub(crate) fn is_running(&self) -> bool {
        !self.ended
    }

    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
