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
//! | Object ids, SHA-1 and SHA-256 | [`ObjectId`], [`ObjectFormat`] | `ObjectId` |
//! | Files a commit changed | [`changed_files`], [`DiffSpec`], [`ChangedFile`] | `RevisionDiffProvider`, `GetDiffFiles` |
//! | The patch of a file | [`file_diff`], [`parse_patch`], [`FilePatch`] | `Patches/PatchProcessor.cs`, `DiffLineNumAnalyzer` |
//! | Blame | [`blame`](fn@blame), [`parse_blame`], [`Blame`] | `GitModule.Blame/ParseGitBlame` |
//! | History of a file | [`file_history`], [`FileHistory`] (iterator) | `FormFileHistory` |
//! | Status of the work tree | [`status`](fn@status), [`WorkTreeStatus`] | `GetAllChangedFilesOutputParser` |
//! | Diffs of work tree and index | [`unstaged_diff`], [`staged_diff`] | `Commands.GetCurrentChanges` |
//! | Stage, unstage, discard files | [`stage_paths`], [`unstage_paths`], [`reset_paths_worktree`] | `GitModule.StageFiles/UnstageFiles/ResetChanges` |
//! | Stage single lines and hunks | [`stage_lines`], [`stage_hunk`], [`partial`] | `Patches/PatchManager.cs` |
//! | Discard single lines | [`reset_lines_worktree`] | `PatchManager.GetResetWorkTreeLinesAsPatch` |
//! | Branches: list, create, checkout, delete, rename | [`list_branches`], [`create_branch`], [`checkout`], [`delete_branches`], [`rename_branch`] | `FormCheckoutBranch`, `FormCreateBranch`, `FormDeleteBranch`, `FormRenameBranch` |
//! | Commit and amend | [`commit`](fn@commit), [`last_commit_message`], [`commit_template`], [`submodule_changes_message`] | `Commands.Commit`, `CommitMessageManager`, `CommitTemplateManager` |
//! | Browse a commit's files | [`list_tree`], [`read_file`], [`is_binary`] | `Git/GitTreeParser.cs` |
//! | Browse the index | [`list_index`] | `Git/GitModule.cs` `GetTree` |
//! | Merge | [`merge`](fn@merge), [`MergeOptions`] | `Commands.MergeBranch`, `FormMergeBranch` |
//! | Rebase, interactive too | [`rebase`](fn@rebase), [`rebase_todo`], [`TodoList`], [`edit_todo`] | `Commands.Rebase`, `FormRebase` |
//! | Cherry-pick, revert | [`cherry_pick`](fn@cherry_pick), [`revert`](fn@revert) | `FormCherryPick`, `FormRevertCommit` |
//! | What is in progress; continue, skip, abort | [`operation_state`], [`continue_operation`], [`skip_operation`], [`abort_operation`], [`quit_operation`], [`pending_autostash`] | `GitModule.InTheMiddleOf*`, `MergeConflictHandler` |
//! | Conflicted files | [`list_conflicts`], [`resolve`], [`mark_resolved`], [`side_labels`], [`write_conflict_stage`] | `FormResolveConflicts` |
//! | Merge tool | [`run_merge_tool`], [`merge_tool_config`], [`list_merge_tools`] | `GitModule.RunMergeTool` |
//! | Reset the branch, move another one | [`reset`](fn@reset), [`reset_preview`], [`move_branch`] | `FormResetCurrentBranch`, `FormResetAnotherBranch` |
//! | Remotes: list, fetch, pull, push, delete a remote branch | [`list_remotes`], [`fetch`], [`pull`], [`push`], [`delete_remote_branch`], [`ProgressEvent`] | `FormPull`, `FormPush`, `FormRemoteProcess` |
//! | Commits ahead and behind | [`ahead_behind`] | `FormPush`, the left panel |
//! | Passwords for git and ssh | [`askpass`] | `EnvironmentConfiguration` (`SSH_ASKPASS`) |
//! | Tokens kept by git's credential helpers | [`credential_fill`], [`credential_approve`], [`credential_reject`], [`credential_helper_configured`] | |
//! | The built-in plugins: unused branches, tracking branches, unattended fetch | [`unused_branches`], [`create_tracking_branch`], [`run_unattended`] | `src/plugins/*` |
//! | The plugins' counts: large files in the history, commits per author, the committed files, changed lines per commit | [`find_large_files`], [`commits_by_author`], [`committed_files`], [`read_blobs`], [`read_impact`] | `src/plugins/FindLargeFiles`, `Statistics` |
//! | Stashes: list, save, apply, pop, drop, content | [`list_stashes`], [`save_stash`], [`apply_stash`], [`pop_stash`], [`drop_stash`], [`clear_stashes`], [`stash_files`] | `FormStash`, `Commands.StashSave` |
//! | Tags: create, delete, push, read | [`create_tag`], [`delete_tags`], [`push_tag`], [`push_all_tags`], [`delete_remote_tag`], [`tag_details`] | `FormCreateTag`, `FormDeleteTag` |
//! | Manage remotes and branch upstreams | [`configured_remotes`], [`add_remote`], [`set_remote_urls`], [`set_remote_enabled`], [`rename_remote`], [`remove_remote`], [`branch_upstreams`] | `FormRemotes`, `ConfigFileRemoteSettingsManager` |
//! | Linked work trees | [`list_worktrees`], [`add_worktree`], [`remove_worktree`], [`prune_worktrees`] | `FormManageWorktree`, `FormCreateWorktree` |
//! | Commit list filters: revision, path, branch, reflog | [`LogOptions::filter`], [`LogFilter`], [`parse_branch_filter`], [`Revision::graph_parents`] | `FormRevisionFilter`, `FilterInfo`, `FilterToolBar` |
//! | Reflog | [`reflog_refs`], [`read_reflog`] | `FormReflog` |
//! | Undo the last commit | [`check_undo_last_commit`], [`undo_last_commit`] | `FormBrowse` |
//! | Reset all or unstaged changes | [`preview_reset_changes`], [`reset_changes`] | `FormResetChanges`, `GitModule.ResetAllChanges` |
//! | Remove untracked files | [`clean_preview`], [`clean`] | `FormCleanupRepository`, `Commands.Clean` |
//! | Create a repository | [`init_repository`] | `FormInit`, `GitModule.Init` |
//! | Earlier commit messages | [`previous_commit_messages`] | `GitModule.GetPreviousCommitMessages` |
//! | Clone, list a remote's branches | [`clone_repository`], [`list_remote_branches`], [`clone_directory_name`] | `FormClone`, `Commands.Clone` |
//! | Submodules: list, tree, add, update, sync, remove, change | [`list_submodules`], [`submodule_tree`], [`superproject`], [`add_submodule`], [`update_submodules`], [`sync_submodules`], [`remove_submodule`], [`submodule_change`] | `FormSubmodules`, `FormAddSubmodule`, `SubmoduleStatusProvider` |
//! | Bisect | [`bisect_state`], [`bisect_start`], [`bisect_mark`], [`bisect_reset`] | `FormBisect` |
//! | Archive to zip or tar | [`archive`](fn@archive), [`suggested_archive_name`] | `FormArchive` |
//! | Patches: write, apply, `am`, view | [`format_patch`], [`apply_diff`], [`apply_mail_patches`], [`am_patches`], [`read_patch_file`] | `FormFormatPatch`, `FormApplyPatch`, `FormViewPatch` |
//! | Sparse working copy | [`sparse_checkout`], [`sparse_warning`], [`save_sparse_checkout`] | `FormSparseWorkingCopy` |
//! | gc, lost objects, stale `index.lock` | [`gc`], [`lost_objects`], [`tag_lost_objects`], [`index_locks`], [`delete_index_lock`], [`repository_config_path`] | `FormVerify`, `IndexLockManager`, `FormBrowse` |
//! | `.gitignore`, exclude, `.gitattributes`, `.mailmap` | [`git_text_file_path`], [`read_text_file`], [`save_text_file`], [`add_ignore_patterns`], [`preview_ignored`] | `FormGitIgnore`, `FormAddToGitIgnore`, `FormGitAttributes`, `FormMailMap` |
//! | The git command log | [`command_log`](fn@command_log), [`command_log_revision`], [`CommandEntry`] | `Logging/CommandLog.cs`, `FormGitCommandLog` |
//!
//! Run them with a runner rooted at the repository ([`RepoInfo::runner`]; in a bare repository
//! what needs a work tree fails). The diff, blame,
//! history and tree functions block: call them off the UI thread. Their results are
//! `Send`. Paths are [`PathBuf`](std::path::PathBuf)s relative to the work tree root with git's
//! bytes unchanged; text content is decoded as UTF-8, lossily.
//!
//! The functions that write (stage, unstage, discard, apply, commit, merge, rebase, reset, ...)
//! never go through the
//! [`CommandCache`], which only holds answers about immutable objects, and there is nothing to
//! invalidate in it. Caches keyed by [`settled_stamp`] notice the new index and HEAD by
//! themselves. A UI reads [`status`](fn@status) again after each of them.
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
//! Stashes as revisions, git notes, the reflog selector as a column of the commit list,
//! `GetRevisionsFromRange/List`, tar.gz archives (GE has none), GE's ignore-pattern override
//! file,
//! `--boundary` and `FilterInfo.LastRevisionToDisplayHash`, the encodings other than UTF-8 for commit data and file contents, resetting selected
//! lines of staged changes, GE's own commit templates (an
//! application setting), `SSH_ASKPASS`/`DISPLAY`/`HOME`
//! overrides and `TERM=msys` of `EnvironmentConfiguration` (Windows/network specific).

mod archive;
pub mod askpass;
mod atomic_write;
mod bisect;
mod blame;
mod branch;
mod cache;
mod cherry_pick;
mod clean;
mod clone;
mod command_log;
mod commit;
mod conflicts;
mod credential;
mod diff;
mod discover;
mod error;
mod git_config;
mod head_log;
mod history;
mod housekeeping;
mod impact;
mod init;
mod interrupted;
mod large_files;
mod log;
mod log_filter;
mod log_rewrite;
mod maintenance;
mod merge;
mod mergetool;
mod object_id;
pub mod partial;
mod patch;
mod patches;
mod path;
mod progress;
mod rebase;
mod reflog;
mod refs;
mod remote;
mod remote_config;
mod reset;
mod reset_changes;
mod revert;
mod runner;
mod running;
mod sequencer;
mod settled;
mod sparse;
mod stash;
mod statistics;
mod status;
mod submodules;
mod tag;
mod textfile;
mod tree;
mod undo;
mod worktree;
mod worktrees;

pub use archive::{
    ArchiveFilter, ArchiveFormat, ArchiveOptions, archive, files_changed_since,
    suggested_archive_name,
};
pub use askpass::{Prompt, PromptReply};
pub use bisect::{
    BisectMark, BisectResult, BisectState, bisect_mark, bisect_reset, bisect_start, bisect_state,
};
pub use blame::{
    Blame, BlameCommit, BlameLine, BlameOptions, BlameOrigin, blame, blame_with, parse_blame,
};
pub use branch::validate_rename;
pub use branch::{
    BranchInfo, CheckoutResult, CheckoutTarget, DeleteReport, LocalChanges, Orphan,
    RemoteCheckoutNames, checkout, create_branch, delete_branches, is_merged, list_branches,
    merge_base, normalise_branch_name, remote_checkout_names, rename_branch, resolve_commit,
    stash_pop, validate_branch_name,
};
pub use cache::{CachedOutput, CommandCache, DEFAULT_CAPACITY};
pub use cherry_pick::{CherryPickOptions, cherry_pick};
pub use clean::{CleanItem, CleanMode, CleanOptions, CleanPlan, CleanReport, clean, clean_preview};
pub use clone::{
    CloneBranch, CloneOptions, CloneResult, PartialClone, clone_directory_name, clone_repository,
    list_remote_branches,
};
pub use command_log::redact_proxy;
pub use command_log::{
    COMMAND_LOG_CAPACITY, CommandEntry, CommandStatus, clear_command_log, command_log,
    command_log_revision,
};
pub use commit::{
    CommitOptions, CommitResult, GpgSign, commit, commit_template, format_commit_message,
    last_commit_message, previous_commit_messages, submodule_changes_message,
};
pub use conflicts::{
    ConflictedFile, Resolution, Side, SideLabels, list_conflicts, mark_resolved, resolve,
    side_labels, write_conflict_stage,
};
pub use credential::{
    Credential, credential_approve, credential_fill, credential_fill_at,
    credential_helper_configured, credential_reject,
};
pub use diff::{ChangeStatus, ChangedFile, DiffBase, DiffSpec, changed_files, parse_changed_files};
pub use discover::{RepoInfo, discover};
pub use error::{GitError, Result};
pub use git_config::{ConfigLevel, GitConfig, read_git_config, set_git_config};
pub use history::{
    FileHistory, FileRevision, HistoryGraph, HistoryOptions, file_history, history_of,
};
pub use housekeeping::{
    UnusedBranch, UnusedQuery, branches_without_local, create_tracking_branch,
    delete_unused_branch, ref_state, run_unattended, unused_branch_changed, unused_branches,
};
pub use impact::{ImpactCommit, impact_commit_count, read_impact};
pub use init::{InitResult, InitTarget, RepositoryKind, init_repository, inspect_init_target};
pub use large_files::{LargeFile, LargeFilesProgress, find_large_files};
pub use log::{
    LOG_FORMAT, LogEvent, LogOptions, LogReader, LogTask, Parser, Revision, SortOrder,
    read_revision,
};
pub use log_filter::{
    BranchFilter, Branches, DiffSearch, FilterDate, LogFilter, MergeCommits, commits_with_change,
    parse_branch_filter,
};
pub use maintenance::{
    GitProcess, IndexLock, LostKind, LostObject, LostObjects, LostOptions, LostState,
    delete_index_lock, delete_lost_found_tags, gc, guess_extension, index_locks, lost_file_name,
    lost_object_content, lost_objects, prune_lost_objects, repository_config_path, save_blob,
    save_lost_objects, tag_lost_objects,
};
pub use merge::{MergeOptions, merge};
pub use mergetool::{
    MergeTool, MergeToolConfig, MergeToolResult, diff_tool_configured, list_merge_tools,
    merge_tool_config, run_diff_tool, run_merge_tool,
};
pub use object_id::{ObjectFormat, ObjectId, ParseObjectIdError};
pub use partial::{
    PartialMode, apply_cached, build_partial_patch, reset_lines_worktree, stage_hunk, stage_lines,
    unstage_hunk, unstage_lines,
};
pub use patch::{
    FileDiff, FilePatch, Hunk, IgnoreWhitespace, Line, LineKind, PatchOptions, file_diff,
    parse_patch,
};
pub use patches::{
    AmOptions, AmPatch, AmPatchState, PatchDocument, PatchMessage, PatchSelection, PatchedFile,
    add_files, am_patches, apply_diff, apply_mail_patches, format_patch, is_diff_file,
    parse_patch_document, patch_files_in, read_patch_file,
};
pub use progress::{ProgressEvent, ProgressParser};
pub use rebase::{
    RebaseOptions, TodoCommand, TodoItem, TodoList, edit_todo, rebase, rebase_todo, remaining_todo,
    supports_update_refs,
};
pub use reflog::{ReflogEntry, read_reflog, reflog_refs};
pub use refs::{GitRef, Head, RefFilter, RefKind, RefNames, RefsSnapshot, git_name, head_branch};
pub use remote::RecurseSubmodules;
pub use remote::{
    BranchPush, FetchOptions, FetchRemote, ForceMode, LeaseBase, PullMode, PullOptions,
    PushOptions, PushResult, PushStatus, PushedRef, RejectReason, Remote, RemoteContext,
    RemoteHead, RemoteResult, TagMode, Unfinished, ahead_behind, delete_remote_branch, fetch,
    list_remotes, prune_remote, pull, push, push_branches, push_destination_heads,
    redact_passwords, unfinished, upstream_was_removed,
};
pub use remote_config::{
    BranchUpstream, RemoteConfig, add_remote, branch_upstreams, configured_remotes,
    disabled_remotes, remove_disabled_remote, remove_remote, rename_remote, set_branch_merge,
    set_branch_remote, set_remote_enabled, set_remote_urls, validate_remote_name,
};
pub use reset::{
    MovedBranch, ResetMode, ResetPreview, ResetResult, UnreachableCommit, branch_checked_out_in,
    move_branch, reset, reset_preview,
};
pub use reset_changes::{
    ResetChangesPreview, ResetChangesReport, ResetOutdated, ResetScope, preview_reset_changes,
    reset_changes,
};
pub use revert::{RevertOptions, revert};
pub use runner::{CancelToken, GitRunner, GitStream, Output};
pub use running::{RunningGit, running_writes};
pub use sequencer::{
    ContinueOptions, Operation, OperationPaths, OperationResult, OperationState, Outcome,
    RebaseProgress, StagedWork, abort_operation, continue_operation, operation_paths,
    operation_state, operation_state_in, pending_autostash, prepared_message, quit_operation,
    save_pending_autostash, skip_operation,
};
pub use settled::{SETTLE_TIME, StampedCache, config_stamp, settled_stamp};
pub use sparse::{
    SparseChange, SparseCheckout, SparseWarning, save_sparse_checkout, skip_worktree_present,
    sparse_checkout, sparse_warning,
};
pub use stash::{
    AppliedStash, SaveStash, SavedStash, Stash, StashFile, apply_stash, clear_stashes, drop_stash,
    list_stashes, pop_stash, save_stash, stash_files,
};
pub use statistics::{commits_by_author, committed_files, read_blobs};
pub use status::{
    BranchStatus, Conflict, ConflictKind, Stage, StatusEntry, StatusOptions, SubmoduleState,
    WorkTreeStatus, parse_status, status,
};
pub use submodules::{
    AddSubmodule, Submodule, SubmoduleChange, SubmoduleCommit, SubmoduleDetails, SubmoduleNode,
    SubmoduleRelation, SubmoduleStatus, SubmoduleTree, SubmoduleUpdate, Superproject,
    add_submodule, list_submodules, remove_submodule, submodule_branches_containing,
    submodule_change, submodule_details, submodule_head, submodule_summary, submodule_tree,
    superproject, sync_submodules, update_submodules,
};
pub use tag::{
    CreateTag, TagAnnotation, TagDetails, TagKind, create_tag, delete_remote_tag, delete_tags,
    push_all_tags, push_tag, tag_details, validate_tag_name,
};
pub use textfile::{
    DEFAULT_IGNORE_PATTERNS, GitTextFile, SaveOutcome, TextEncoding, TextFile, TextFormat,
    add_ignore_patterns, git_text_file_path, is_work_tree_file, missing_patterns, preview_ignored,
    read_text_file, save_text_file,
};
pub use tree::{
    BINARY_PROBE_LEN, EntryKind, TreeEntry, is_binary, list_index, list_tree, parse_tree,
    read_blob, read_file,
};
pub use undo::{Undo, UndoRefusal, UndoableCommit, check_undo_last_commit, undo_last_commit};
pub use worktree::{
    ResetReport, reset_paths_worktree, stage_paths, staged_diff, unstage_paths, unstaged_diff,
};
pub use worktrees::{
    RemoveForce, Worktree, WorktreeRecord, WorktreeRemoval, WorktreeTarget, add_worktree,
    list_worktrees, prune_worktrees, remove_worktree, suggested_worktree_path, worktree_record,
};
