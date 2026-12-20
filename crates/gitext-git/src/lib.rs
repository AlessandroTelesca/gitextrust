//! Git access layer: runs the `git` CLI, parses its output, caches immutable results.
//!
//! No UI dependencies and no C/system dependencies; everything goes through the `git`
//! executable (no libgit2). Linux only. Needs git 2.31 or newer.
//!
//! # API at a glance
//!
//! | Need | Type / function | C# origin |
//! | --- | --- | --- |
//! | Run git, capture output | [`GitRunner::run`], [`GitRunner::run_ok`] | `GitCommands/Git/Executable.cs` |
//! | Stream git's stdout, kill it | [`GitRunner::stream`], [`GitStream`], [`CancelToken`] | `Executable.ProcessWrapper` |
//! | Find the repository of a path | [`discover`], [`RepoInfo`] | `GitModule` / `GitDirectoryResolver` |
//! | Cache immutable output | [`CommandCache`], [`GitRunner::run_cached`] | `Git/CommandCache.cs`, `GitExtUtils/MruCache.cs` |
//! | Cache keyed by file state | [`settled_stamp`], [`config_stamp`], [`StampedCache`] | `GitModule.GetSettledStamp` |
//! | Branches, tags, HEAD | [`RefsSnapshot`], [`GitRef`], [`Head`] | `GitModule.GetRefs/ParseRefs`, `Commands.GetRefs` |
//! | Stream the history | [`LogReader`] (iterator), [`LogTask`] (thread + channel) | `RevisionReader.GetLog` |
//! | One commit by id | [`read_revision`] | `RevisionReader.GetRevisionAsync` |
//! | Object ids | [`ObjectId`] (SHA-1 only; SHA-256 repositories are not supported yet) | `ObjectId` |
//!
//! # Typical use from a UI
//!
//! ```no_run
//! use std::sync::mpsc;
//! use gitext_git::{discover, LogEvent, LogOptions, LogTask};
//!
//! let repo = discover("/path/to/repo")?;
//! let (tx, rx) = mpsc::channel();
//! // `wake` runs on the reader thread after every event: ask egui for a repaint.
//! let task = LogTask::spawn(repo.runner(), LogOptions::default(), tx, || { /* ctx.request_repaint() */ });
//! // Every frame: drain without blocking.
//! while let Ok(event) = rx.try_recv() {
//!     match event {
//!         LogEvent::Refs(refs) => { /* branch list, HEAD */ }
//!         LogEvent::Batch(revisions) => { /* feed the graph, append rows */ }
//!         LogEvent::Finished { .. } => {}
//!         LogEvent::Failed(err) => eprintln!("{err}"),
//!     }
//! }
//! // Switching repositories: just drop `task` (or call `task.cancel()`); git is killed.
//! drop(task);
//! # Ok::<(), gitext_git::GitError>(())
//! ```
//!
//! # What is not ported (yet)
//!
//! Stashes as revisions, git notes, reflog selector, autostash, `GetRevisionsFromRange/List`,
//! revision filters (author, date, message, path), `--boundary`/`--parents`/`--first-parent`
//! options, the encodings other than UTF-8 for commit data, `SSH_ASKPASS`/`DISPLAY`/`HOME`
//! overrides and `TERM=msys` of `EnvironmentConfiguration` (Windows/network specific),
//! `ExternalOperationException` logging (`CommandLog`).

mod cache;
mod discover;
mod error;
mod log;
mod object_id;
mod refs;
mod runner;
mod settled;

pub use cache::{CachedOutput, CommandCache, DEFAULT_CAPACITY};
pub use discover::{RepoInfo, discover};
pub use error::{GitError, Result};
pub use log::{
    LOG_FORMAT, LogEvent, LogOptions, LogReader, LogTask, Parser, Revision, SortOrder,
    read_revision,
};
pub use object_id::{ObjectId, ParseObjectIdError};
pub use refs::{GitRef, Head, RefFilter, RefKind, RefsSnapshot};
pub use runner::{CancelToken, GitRunner, GitStream, Output};
pub use settled::{SETTLE_TIME, StampedCache, config_stamp, settled_stamp};
