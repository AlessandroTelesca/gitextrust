//! Fetch, pull, push and deleting remote branches: what menus, toolbar and hotkeys ask for, the
//! questions in between and the git commands (GE's `GitUICommands.Start{Pull,Push}Dialog`,
//! `FormPull.PullChanges`, `FormPush.PushChanges` and `FormDeleteRemoteBranch`).
//!
//! As the branch actions, one action runs at a time, as a *session*: a dialog, with a process
//! window over it, with a question or a password prompt on top of that. Every git command runs
//! on a background thread; the operations that reach a remote report their progress and their
//! password questions over a channel.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use egui::{Context, ViewportId};
use gitext_git::askpass;
use gitext_git::{
    BranchInfo, CancelToken, FetchOptions, FetchRemote, ForceMode, GitError, GitRunner,
    ProgressEvent, PullMode, PullOptions, PushOptions, PushStatus, RejectReason, Remote,
    RemoteContext, StatusOptions, TagMode, Unfinished, fetch, list_branches, list_remotes,
    prune_remote, pull, push, redact_passwords, status, unfinished,
};
use gitext_ui::Icon;

use crate::config::{ConfigDir, PullAction, RejectedAction, RemotePrefs};
use crate::dialogs;
use crate::process_dialog::{CredentialPrompt, Process, ProcessResult, ProcessState};
use crate::remote_dialogs::{DialogOutcome, RemoteDialog};
use crate::repo::RepoView;

/// The remote choice "every remote" of the pull dialog (`FormPull.AllRemotes`).
pub(crate) const ALL_REMOTES: &str = "[ All ]";
/// The branch choice "every branch" of the push dialog (`FormPush.AllRefs`).
pub(crate) const ALL_REFS: &str = "[ All ]";
pub(crate) const HEAD: &str = "HEAD";
/// What the commands report is taken over in portions, so that a flood cannot stall a frame.
const EVENTS_PER_FRAME: usize = 10_000;

/// What a menu, a button or a hotkey asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RemoteCommand {
    /// "Pull/Fetch..." and "Open pull dialog...".
    PullDialog,
    /// An entry of the Pull button's drop-down: run it without the dialog.
    Pull(PullAction),
    /// The Pull button itself (and F8): its default action.
    PullDefault,
    /// "Push..."; `now` pushes with the dialog's defaults (GE's quick push).
    Push { now: bool },
    /// "Delete remote branch..." with `name` (`origin/topic`) preselected.
    DeleteBranch { name: String },
    /// "Set default Pull button action".
    SetDefaultPull(PullAction),
}

impl RemoteCommand {
    fn title(&self) -> &'static str {
        match self {
            Self::Push { .. } => "Push",
            Self::DeleteBranch { .. } => "Delete branch",
            _ => "Pull",
        }
    }
}

/// What the dialogs and the decisions need to know about the repository, read before they open.
#[derive(Debug, Default)]
pub(crate) struct RemoteData {
    pub(crate) work_tree: PathBuf,
    pub(crate) remotes: Vec<Remote>,
    /// Local branches, then remote-tracking branches.
    pub(crate) branches: Vec<BranchInfo>,
    /// The checked-out branch; `None` on a detached head.
    pub(crate) current: Option<String>,
    pub(crate) tags: Vec<String>,
    /// `branch.*`, `remote.*` and `pull.*`, in git's order.
    config: Vec<(String, String)>,
    /// Full names of the remote-tracking branches that are merged into HEAD.
    pub(crate) merged_remotes: HashSet<String>,
}

impl RemoteData {
    fn load(runner: &GitRunner, work_tree: &Path) -> Result<Self, GitError> {
        let lines = |args: &[&str]| -> Result<Vec<String>, GitError> {
            let out = runner.run(args)?;
            Ok(out.stdout_lossy().lines().map(str::to_owned).collect())
        };
        let current = lines(&["symbolic-ref", "--quiet", "HEAD"])?
            .first()
            .and_then(|r| r.strip_prefix("refs/heads/"))
            .map(str::to_owned);
        let tags = lines(&["for-each-ref", "--format=%(refname)", "refs/tags"])?
            .iter()
            .filter_map(|r| r.strip_prefix("refs/tags/").map(str::to_owned))
            .collect();
        // Fails in a repository without commits: nothing is merged then.
        let merged_remotes = lines(&[
            "for-each-ref",
            "--merged=HEAD",
            "--format=%(refname)",
            "refs/remotes",
        ])?
        .into_iter()
        .collect();
        let config = runner.run(["config", "-z", "--get-regexp", r"^(branch|remote|pull)\."])?;
        let config = config
            .stdout_lossy()
            .split('\0')
            .filter_map(|entry| entry.split_once('\n'))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Ok(Self {
            work_tree: work_tree.to_owned(),
            remotes: list_remotes(runner)?,
            branches: list_branches(runner)?,
            current,
            tags,
            config,
            merged_remotes,
        })
    }

    /// The last value of a configuration key (section and variable names in lower case).
    pub(crate) fn config(&self, key: &str) -> Option<&str> {
        self.config
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn config_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.config
            .iter()
            .filter(move |(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn has_remote(&self, name: &str) -> bool {
        self.remotes.iter().any(|r| r.name == name)
    }

    /// `branch.<current>.remote`.
    pub(crate) fn current_remote(&self) -> Option<&str> {
        self.current
            .as_ref()
            .and_then(|b| self.config(&format!("branch.{b}.remote")))
    }

    pub(crate) fn locals(&self) -> impl Iterator<Item = &BranchInfo> {
        self.branches.iter().filter(|b| !b.is_remote)
    }

    /// The branches of `remote` by their name there.
    pub(crate) fn branches_of<'a>(&'a self, remote: &'a str) -> impl Iterator<Item = &'a str> {
        self.branches
            .iter()
            .filter(move |b| b.is_remote && b.remote.as_deref() == Some(remote))
            .filter_map(move |b| b.name.strip_prefix(remote)?.strip_prefix('/'))
    }

    /// `remote.<name>.push` for `branch` (`ConfigFileRemoteSettingsManager.GetDefaultPushRemote`).
    fn default_push(&self, remote: &str, branch: &str) -> Option<String> {
        let key = format!("remote.{remote}.push");
        let pairs: Vec<(&str, &str)> = self
            .config_all(&key)
            .filter_map(|spec| spec.trim_start_matches('+').split_once(':'))
            .collect();
        let head = |full: &str| full.strip_prefix("refs/heads/").map(str::to_owned);
        pairs
            .iter()
            .filter(|(from, _)| head(from).is_some_and(|f| f.eq_ignore_ascii_case(branch)))
            .find_map(|(_, to)| head(to))
            .or_else(|| {
                pairs
                    .iter()
                    .filter(|(from, _)| head(from).as_deref() == Some("*"))
                    .find_map(|(_, to)| head(&to.replace('*', branch)))
            })
    }

    /// The name a push of the local `branch` to `remote` proposes
    /// (`FormPush.BranchSelectedValueChanged`).
    pub(crate) fn push_target(&self, remote: &str, branch: &str) -> String {
        if let Some(to) = self.default_push(remote, branch) {
            return to;
        }
        let tracks = self.config(&format!("branch.{branch}.remote")) == Some(remote);
        let merge = self
            .config(&format!("branch.{branch}.merge"))
            .map(|m| m.strip_prefix("refs/heads/").unwrap_or(m));
        match merge {
            Some(merge) if tracks && !merge.is_empty() => merge.to_owned(),
            _ => branch.to_owned(),
        }
    }

    /// `FormPush.IsBranchKnownToRemote`.
    fn known_to_remote(&self, remote: &str, branch: &str) -> bool {
        self.branches_of(remote).any(|b| b == branch)
            || self.locals().any(|b| {
                b.name == branch && self.config(&format!("branch.{branch}.remote")) == Some(remote)
            })
    }

    /// Whether GE would offer to make `branch` track what it is pushed to.
    fn needs_tracking(&self, branch: &str) -> bool {
        let tracks = self
            .config(&format!("branch.{branch}.remote"))
            .is_some_and(|r| !r.is_empty());
        let named_like_a_remote = self
            .remotes
            .iter()
            .any(|r| branch.to_lowercase().starts_with(&r.name.to_lowercase()));
        let autosetup_off = self
            .config("branch.autosetupmerge")
            .is_some_and(|v| v.eq_ignore_ascii_case("false"));
        self.locals().any(|b| b.name == branch) && !tracks && !named_like_a_remote && !autosetup_off
    }

    /// `origin/feature/x` as remote and branch.
    pub(crate) fn split_remote(&self, name: &str) -> Option<(String, String)> {
        self.remotes
            .iter()
            .filter_map(|r| {
                let branch = name.strip_prefix(r.name.as_str())?.strip_prefix('/')?;
                Some((r.name.clone(), branch.to_owned()))
            })
            .max_by_key(|(remote, _)| remote.len())
    }
}

/// What the pull dialog asks for.
#[derive(Clone, Debug)]
pub(crate) struct PullPlan {
    /// A remote's name, or a URL or path.
    pub(crate) source: String,
    pub(crate) is_url: bool,
    pub(crate) all: bool,
    /// The branch on the remote; empty leaves it to git.
    pub(crate) branch: String,
    /// Where a fetch puts it.
    pub(crate) local_branch: String,
    /// Merge, rebase or fetch.
    pub(crate) action: PullAction,
    pub(crate) tags: TagMode,
    pub(crate) prune: bool,
    pub(crate) autostash: bool,
    /// The questions that have been answered.
    pub(crate) merge_commit_checked: bool,
    pub(crate) detached_accepted: bool,
}

impl PullPlan {
    pub(crate) fn fetches(&self) -> bool {
        !matches!(self.action, PullAction::Merge | PullAction::Rebase)
    }
}

/// What the push dialog pushes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PushWhat {
    /// A local branch, `HEAD` or [`ALL_REFS`].
    Branch {
        local: String,
        remote_branch: String,
    },
    /// One tag, or all of them.
    Tag(Option<String>),
}

/// What the push dialog asks for.
#[derive(Clone, Debug)]
pub(crate) struct PushPlan {
    /// A remote's name, or a URL or path.
    pub(crate) destination: String,
    pub(crate) is_url: bool,
    pub(crate) what: PushWhat,
    pub(crate) force: ForceMode,
    /// "Replace tracking reference".
    pub(crate) set_upstream: bool,
    /// The questions that have been answered.
    pub(crate) new_branch_accepted: bool,
    pub(crate) tracking_answered: bool,
    pub(crate) force_answered: bool,
    /// The push is repeated after a pull: a second rejection is not answered without asking.
    pub(crate) retried: bool,
}

/// The branches "Delete remote branch" removes, one push per remote.
#[derive(Clone, Debug, Default)]
pub(crate) struct DeletePlan {
    /// Remote and the names of its branches.
    pub(crate) groups: VecDeque<(String, Vec<String>)>,
    /// Local tracking branches to delete afterwards.
    pub(crate) locals: Vec<String>,
    pub(crate) unmerged: bool,
}

/// What a process window runs.
#[derive(Clone, Debug)]
pub(crate) enum Job {
    Pull {
        plan: PullPlan,
        /// The push that was rejected and is repeated after a successful pull.
        then_push: Option<PushPlan>,
    },
    Push(PushPlan),
    Delete {
        remote: String,
        branches: Vec<String>,
        rest: DeletePlan,
    },
    Prune(String),
}

/// The pull mode of a merging or rebasing pull: `pull.ff=only` makes a merge fast-forward only.
fn pull_mode(plan: &PullPlan, ff_only: bool) -> PullMode {
    match plan.action {
        PullAction::Rebase => PullMode::Rebase,
        _ if ff_only => PullMode::FastForwardOnly,
        _ => PullMode::Merge,
    }
}

fn tag_flag(tags: TagMode) -> &'static str {
    match tags {
        TagMode::Default => "",
        TagMode::All => " --tags",
        TagMode::None => " --no-tags",
    }
}

fn fetch_options(plan: &PullPlan) -> FetchOptions {
    let refspec = (!plan.all && !plan.branch.is_empty()).then(|| {
        let branch = plan.branch.replace(' ', "");
        let mut spec = format!("+{}", branch.trim_start_matches('+'));
        let local = plan.local_branch.replace(' ', "");
        if !local.is_empty() {
            let prefix = if local.starts_with("refs/") {
                ""
            } else {
                "refs/heads/"
            };
            spec = format!("{spec}:{prefix}{local}");
        }
        spec
    });
    FetchOptions {
        remote: if plan.all {
            FetchRemote::All
        } else {
            FetchRemote::Named(plan.source.clone())
        },
        prune: plan.prune,
        tags: plan.tags,
        refspec,
    }
}

fn push_options(plan: &PushPlan) -> PushOptions {
    let mut options = PushOptions {
        remote: plan.destination.clone(),
        force: plan.force,
        ..PushOptions::default()
    };
    match &plan.what {
        PushWhat::Branch {
            local,
            remote_branch,
        } => {
            options.set_upstream = plan.set_upstream;
            if local == ALL_REFS {
                options.all = true;
            } else {
                options.refspecs = vec![(local.clone(), remote_branch.clone())];
            }
        }
        PushWhat::Tag(Some(tag)) => {
            let full = format!("refs/tags/{tag}");
            options.refspecs = vec![(full.clone(), full)];
        }
        PushWhat::Tag(None) => options.tags = true,
    }
    options
}

/// The command as the process window names it.
fn command_line(job: &Job, ff_only: bool) -> String {
    match job {
        Job::Pull { plan, .. } if plan.fetches() => {
            let options = fetch_options(plan);
            let source = if plan.all { "--all" } else { &plan.source };
            let spec = options.refspec.map(|s| format!(" {s}")).unwrap_or_default();
            let prune = if plan.prune { " --prune --force" } else { "" };
            format!("git fetch {source}{spec}{}{prune}", tag_flag(plan.tags))
        }
        Job::Pull { plan, .. } => {
            let mode = match pull_mode(plan, ff_only) {
                PullMode::Rebase => " --rebase",
                PullMode::FastForwardOnly => " --ff-only",
                PullMode::Merge | PullMode::FetchOnly => " --no-rebase",
            };
            let stash = if plan.autostash { " --autostash" } else { "" };
            let branch = if plan.branch.is_empty() {
                String::new()
            } else {
                format!(" {}", plan.branch)
            };
            format!(
                "git pull{mode}{stash} {}{branch}{}",
                plan.source,
                tag_flag(plan.tags)
            )
        }
        Job::Push(plan) => {
            let options = push_options(plan);
            let mut line = "git push".to_owned();
            line += match options.force {
                ForceMode::None => "",
                ForceMode::WithLease => " --force-with-lease",
                ForceMode::Force => " -f",
            };
            if options.set_upstream {
                line += " -u";
            }
            if options.all {
                line += " --all";
            }
            line += &format!(" {}", options.remote);
            if options.tags {
                line += " --tags";
            }
            for (from, to) in &options.refspecs {
                line += &format!(" {from}:{to}");
            }
            line
        }
        Job::Delete {
            remote, branches, ..
        } => {
            let refs: Vec<String> = branches
                .iter()
                .map(|b| format!(":refs/heads/{b}"))
                .collect();
            format!("git push {remote} {}", refs.join(" "))
        }
        Job::Prune(remote) => format!("git remote prune {remote}"),
    }
}

/// How a job ended.
#[derive(Debug, Default)]
pub(crate) struct Done {
    pub(crate) success: bool,
    pub(crate) cancelled: bool,
    /// git could not be run.
    error: Option<String>,
    /// The checked-out branch's push was rejected because the remote moved on.
    rejected: bool,
    /// A rebase would rewrite a merge commit of the rejected branch.
    merge_commit: bool,
    conflicts: bool,
    /// What the pull left in the repository.
    unfinished: Unfinished,
    /// The auto stash could not be applied again and is still in the stash list.
    stash_kept: bool,
    upstream_removed: bool,
}

fn stash_count(runner: &GitRunner) -> usize {
    runner
        .run(["stash", "list", "--format=%H"])
        .map_or(0, |out| out.stdout_lossy().lines().count())
}

/// Whether `branch` has merge commits that `onto` lacks (`GitModule.ExistsMergeCommit`).
fn merge_commit_exists(runner: &GitRunner, onto: &str, branch: &str) -> bool {
    let range = format!("{onto}..{branch}");
    runner
        .run([
            "rev-list",
            "--merges",
            "--max-count=1",
            "--end-of-options",
            &range,
            "--",
        ])
        .is_ok_and(|out| out.success() && !out.stdout.is_empty())
}

impl Done {
    /// Whether the pull did all it was asked to: what a repeated push needs.
    fn is_clean_pull(&self) -> bool {
        self.success
            && !self.conflicts
            && !self.stash_kept
            && self.unfinished == Unfinished::default()
    }

    /// The message box about what a pull left behind. `then_push`: a push was to follow.
    fn pull_report(&self, then_push: bool) -> Option<(&'static str, String)> {
        let mut title = "Push";
        let mut parts = Vec::new();
        if let Some(text) = self.unfinished_text() {
            title = "Pull not finished";
            parts.push(text);
        }
        if self.stash_kept {
            title = "Auto stash";
            parts.push(
                "The stashed changes could not be applied again. They are still in the stash \
                 list (git stash list).",
            );
        }
        if then_push && !self.is_clean_pull() && (self.success || !parts.is_empty()) {
            parts.push("The push was not repeated.");
        }
        (!parts.is_empty()).then(|| (title, parts.join("\n\n")))
    }

    /// The state of the repository and the way out of it, if the pull's own report and the
    /// question about conflicts do not say it.
    fn unfinished_text(&self) -> Option<&'static str> {
        let Unfinished {
            rebase,
            merge,
            autostash,
        } = self.unfinished;
        // Changes that were set aside are always worth a word. A rebase or merge alone is not
        // when the pull succeeded, or stopped in conflicts.
        if !autostash && (self.success || (self.conflicts && !self.cancelled)) {
            return None;
        }
        Some(match (rebase, merge, autostash) {
            (true, _, true) => {
                "A rebase is not finished, and HEAD is detached until it is. Your uncommitted \
                 changes are saved in its autostash.\n\n\"git rebase --abort\" undoes the rebase \
                 and puts them back. \"git rebase --continue\" finishes it and puts them back \
                 afterwards."
            }
            (true, _, false) => {
                "A rebase is not finished. Finish it with \"git rebase --continue\" or undo it \
                 with \"git rebase --abort\"."
            }
            (false, true, true) => {
                "A merge is not finished. Your uncommitted changes are saved in its autostash \
                 (MERGE_AUTOSTASH).\n\n\"git merge --abort\" puts them back; so does committing \
                 the merge once it is resolved."
            }
            (false, true, false) => {
                "A merge is not finished. Commit it, or undo it with \"git merge --abort\"."
            }
            // git was stopped before it noted the merge, or after it was done with it.
            (false, false, true) => {
                "The pull was stopped before the end. Your uncommitted changes are saved in the \
                 merge autostash (MERGE_AUTOSTASH).\n\n\"git reset --merge\" moves them to the \
                 stash list (and drops what the pull had staged); \"git stash pop\" then puts \
                 them back."
            }
            (false, false, false) => return None,
        })
    }
}

struct JobRunner {
    runner: GitRunner,
    context: RemoteContext,
    ff_only: bool,
    /// The checked-out branch.
    current: Option<String>,
}

impl JobRunner {
    fn run(&self, job: &Job, emit: impl FnMut(ProgressEvent)) -> Done {
        let mut done = Done::default();
        if let Err(error) = self.try_run(job, emit, &mut done) {
            match error {
                GitError::Cancelled => done.cancelled = true,
                GitError::Io(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                    done.error = Some(e.to_string());
                }
                other => done.error = Some(other.to_string()),
            }
            done.success = false;
        }
        done
    }

    fn try_run(
        &self,
        job: &Job,
        emit: impl FnMut(ProgressEvent),
        done: &mut Done,
    ) -> Result<(), GitError> {
        let (runner, context) = (&self.runner, &self.context);
        match job {
            Job::Pull { plan, .. } if plan.fetches() => {
                let result = fetch(runner, &fetch_options(plan), context, emit)?;
                done.success = result.success();
            }
            Job::Pull { plan, .. } => {
                let options = PullOptions {
                    remote: plan.source.clone(),
                    branch: (!plan.branch.is_empty()).then(|| plan.branch.clone()),
                    mode: pull_mode(plan, self.ff_only),
                    autostash: plan.autostash,
                    prune: false,
                    tags: plan.tags,
                };
                let stashes = stash_count(runner);
                let result = pull(runner, &options, context, emit);
                // Looked at however git ended, also after an Abort: it may have been stopped
                // half way. And whatever the dialog said: the configuration can turn auto
                // stash on by itself.
                done.stash_kept = stash_count(runner) > stashes;
                done.unfinished = unfinished(runner).unwrap_or_default();
                done.conflicts =
                    status(runner, &StatusOptions::default()).is_ok_and(|s| s.has_conflicts());
                let result = result?;
                done.success = result.success();
                done.upstream_removed = !done.success && result.upstream_was_removed();
            }
            Job::Push(plan) => {
                let result = push(runner, &push_options(plan), context, emit)?;
                done.success = result.success();
                if let (PushWhat::Branch { local, .. }, Some(current)) = (&plan.what, &self.current)
                    && local == current
                    && !plan.is_url
                    && !done.success
                {
                    let full = format!("refs/heads/{current}");
                    let rejected = result.refs.iter().find(|r| {
                        r.local.as_deref() == Some(full.as_str())
                            && matches!(
                                r.status,
                                PushStatus::Rejected(
                                    RejectReason::NonFastForward
                                        | RejectReason::FetchFirst
                                        | RejectReason::StaleInfo
                                )
                            )
                    });
                    if let Some(rejected) = rejected {
                        done.rejected = true;
                        let theirs = rejected
                            .remote
                            .strip_prefix("refs/heads/")
                            .unwrap_or(&rejected.remote);
                        let onto = format!("refs/remotes/{}/{theirs}", plan.destination);
                        done.merge_commit = merge_commit_exists(runner, &onto, &full);
                    }
                }
            }
            Job::Delete {
                remote, branches, ..
            } => {
                let options = PushOptions {
                    remote: remote.clone(),
                    delete: branches.clone(),
                    ..PushOptions::default()
                };
                done.success = push(runner, &options, context, emit)?.success();
            }
            Job::Prune(remote) => {
                done.success = prune_remote(runner, remote, context, emit)?.success();
            }
        }
        Ok(())
    }
}

/// A question asked before, between or after commands.
enum Question {
    FetchPrune {
        plan: PullPlan,
        dont_ask: bool,
    },
    RebaseMerge(PullPlan),
    DetachedPull(PullPlan),
    /// `local_branch` is the branch git would have to be told about.
    NoRemoteBranch(PullPlan, String),
    NewBranch {
        plan: PushPlan,
        dont_ask: bool,
    },
    Tracking(PushPlan),
    ForceWithLease(PushPlan),
    ForceTags(PushPlan),
    Rejected {
        plan: PushPlan,
        merge_commit: bool,
        dont_ask: bool,
    },
    DeleteUnmerged(DeletePlan),
    Conflicts {
        rebasing: bool,
    },
    PruneStale(String),
}

enum Event {
    Loaded(RemoteCommand, Result<Arc<RemoteData>, String>),
    /// Whether the rebase of this pull would rewrite a merge commit.
    MergeCommit(PullPlan, bool),
    Progress(u64, ProgressEvent),
    Done(u64, Box<Done>),
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The text of the progress box while the repository is read.
    loading: Option<&'static str>,
    data: Arc<RemoteData>,
    dialog: Option<RemoteDialog>,
    process: Option<Process>,
    question: Option<Question>,
    /// Whether the dialog and the process window were drawn in the last frame.
    drawn: (bool, bool),
    /// Local branches to delete once this session is over.
    then_delete: Vec<String>,
    /// Password questions of the running command, shown one at a time.
    prompts: VecDeque<CredentialPrompt>,
}

impl Session {
    /// Close the process window. Never while its command runs: that would go on unseen.
    fn close_process(&mut self) {
        let running = self.process.as_ref().is_some_and(Process::is_running);
        debug_assert!(!running, "the session loses a running command");
        if !running {
            self.process = None;
        }
    }
}

/// What the app has to do after [`RemoteOps::poll`] or [`RemoteOps::show`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// Read the repository again.
    pub(crate) reload: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Open the commit dialog (to solve conflicts).
    pub(crate) open_commit: bool,
    /// Open the checkout branch dialog (to leave a detached head).
    pub(crate) checkout: bool,
    /// Ask to delete these local branches.
    pub(crate) delete_branches: Vec<String>,
}

/// The state of the fetch, pull and push actions.
pub(crate) struct RemoteOps {
    session: Option<Session>,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    opened: u64,
    /// Numbers the commands and the password prompts.
    serial: u64,
    config_dir: Option<ConfigDir>,
    pub(crate) prefs: RemotePrefs,
    /// The program git and ssh ask for passwords; `None`: this program.
    pub(crate) askpass: Option<PathBuf>,
    /// The threads of the commands that may still be running.
    threads: Vec<(CancelToken, JoinHandle<()>)>,
}

fn warning(title: &'static str, text: impl Into<String>) -> Option<(&'static str, String, Icon)> {
    let text = redact_passwords(&text.into()).into_owned();
    Some((title, text, Icon::Warning))
}

impl RemoteOps {
    pub(crate) fn new(config_dir: Option<ConfigDir>) -> Self {
        let (tx, rx) = mpsc::channel();
        let prefs = config_dir
            .as_ref()
            .map_or_else(RemotePrefs::default, RemotePrefs::load);
        Self {
            session: None,
            tx,
            rx,
            opened: 0,
            serial: 0,
            config_dir,
            prefs,
            askpass: None,
            threads: Vec::new(),
        }
    }

    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running (or the repository is being read for a dialog).
    pub(crate) fn is_busy(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.loading.is_some() || s.process.as_ref().is_some_and(Process::is_running)
        })
    }

    /// The output of the command in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        Some(&self.session.as_ref()?.process.as_ref()?.log)
    }

    fn save_prefs(&self) {
        if let Some(dir) = &self.config_dir {
            self.prefs.save(dir);
        }
    }

    /// Stop every running command and wait for it: git has a session of its own and would
    /// outlive the application.
    pub(crate) fn shutdown(&mut self) {
        // Dropping the session first cancels its open password questions.
        self.session = None;
        for (cancel, _) in &self.threads {
            cancel.cancel();
        }
        for (_, thread) in self.threads.drain(..) {
            let _ = thread.join();
        }
    }

    /// Something else lies over the session: its windows appear anew afterwards, one at a
    /// time, so that each lands over the ones before.
    pub(crate) fn hidden(&mut self) {
        if let Some(session) = &mut self.session {
            session.drawn = (false, false);
        }
    }

    /// Drop a session that belongs to another repository than the one shown.
    pub(crate) fn retain(&mut self, work_tree: Option<&Path>) {
        if let Some(session) = self
            .session
            .take_if(|s| Some(s.work_tree.as_path()) != work_tree)
            && let Some(process) = session.process
        {
            process.cancel.cancel();
        }
    }

    fn thread(
        &self,
        name: &str,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<JoinHandle<()>, String> {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(job)
            .map_err(|e| format!("Cannot start a thread: {e}"))
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        repo: &RepoView,
        command: RemoteCommand,
    ) -> Outcome {
        let mut out = Outcome::default();
        if let RemoteCommand::SetDefaultPull(action) = command {
            self.prefs.default_pull = action;
            self.save_prefs();
            return out;
        }
        if self.session.is_some() {
            return out;
        }
        self.opened += 1;
        let id = self.opened;
        let wake_ctx = ctx.clone();
        let session = Session {
            id,
            runner: repo.info.runner(),
            work_tree: repo.work_tree(),
            wake: Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT)),
            loading: Some("Loading…"),
            data: Arc::default(),
            dialog: None,
            process: None,
            question: None,
            drawn: (false, false),
            then_delete: Vec::new(),
            prompts: VecDeque::new(),
        };
        let (runner, work_tree, tx, wake) = (
            session.runner.clone(),
            session.work_tree.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        let title = command.title();
        match self.thread("git-remote-read", move || {
            let data = RemoteData::load(&runner, &work_tree)
                .map(Arc::new)
                .map_err(|e| e.to_string());
            let _ = tx.send((id, Event::Loaded(command, data)));
            wake();
        }) {
            Ok(_) => self.session = Some(session),
            Err(e) => out.message = warning(title, e),
        }
        ctx.request_repaint();
        out
    }

    /// Take over what the threads sent.
    pub(crate) fn poll(&mut self) -> Outcome {
        let mut out = Outcome::default();
        let mut budget = EVENTS_PER_FRAME;
        while budget > 0
            && let Ok((id, event)) = self.rx.try_recv()
        {
            budget -= 1;
            // A dropped prompt is cancelled, so events of an old session need nothing.
            let Some(session) = self.session.as_mut().filter(|s| s.id == id) else {
                continue;
            };
            match event {
                Event::Loaded(command, data) => {
                    session.loading = None;
                    match data {
                        Ok(data) => {
                            session.data = data;
                            self.open(command, &mut out);
                        }
                        Err(e) => out.message = warning(command.title(), e),
                    }
                }
                Event::MergeCommit(mut plan, exists) => {
                    session.loading = None;
                    plan.merge_commit_checked = true;
                    if exists {
                        session.question = Some(Question::RebaseMerge(plan));
                    } else {
                        self.advance_pull(plan, &mut out);
                    }
                }
                Event::Progress(serial, event) => {
                    let Some(process) = session.process.as_mut().filter(|p| p.serial == serial)
                    else {
                        continue;
                    };
                    if let ProgressEvent::Prompt(prompt) = event {
                        self.serial += 1;
                        session
                            .prompts
                            .push_back(CredentialPrompt::new(self.serial, prompt));
                    } else {
                        process.progress(event);
                    }
                }
                Event::Done(serial, done) => {
                    if session.process.as_ref().is_some_and(|p| p.serial == serial) {
                        self.finished(*done, &mut out);
                    }
                }
            }
        }
        if budget == 0
            && let Some(session) = &self.session
        {
            // The rest in the next frame.
            (session.wake)();
        }
        self.threads.retain(|(_, t)| !t.is_finished());
        self.drop_finished(&mut out);
        out
    }

    fn drop_finished(&mut self, out: &mut Outcome) {
        if let Some(session) = self.session.take_if(|s| {
            s.loading.is_none() && s.dialog.is_none() && s.process.is_none() && s.question.is_none()
        }) && !session.then_delete.is_empty()
        {
            out.delete_branches = session.then_delete;
        }
    }

    /// The repository is read: open the dialog of `command`, or run it at once.
    fn open(&mut self, command: RemoteCommand, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let data = Arc::clone(&session.data);
        match command {
            RemoteCommand::SetDefaultPull(_) => {}
            RemoteCommand::PullDialog => {
                let dialog = RemoteDialog::pull(&data, &self.prefs, self.prefs.form_pull);
                session.dialog = Some(dialog);
            }
            RemoteCommand::PullDefault if self.prefs.default_pull == PullAction::OpenDialog => {
                let dialog = RemoteDialog::pull(&data, &self.prefs, self.prefs.form_pull);
                session.dialog = Some(dialog);
            }
            RemoteCommand::PullDefault => {
                let action = self.prefs.default_pull;
                self.open(RemoteCommand::Pull(action), out);
            }
            RemoteCommand::Pull(PullAction::OpenDialog) => {
                self.open(RemoteCommand::PullDialog, out);
            }
            RemoteCommand::Pull(action) => {
                session.dialog = Some(RemoteDialog::pull(&data, &self.prefs, action));
                self.submit(Some(action), out);
            }
            RemoteCommand::Push { now } => {
                session.dialog = Some(RemoteDialog::push(&data));
                if now {
                    self.submit(None, out);
                }
            }
            RemoteCommand::DeleteBranch { name } => {
                session.dialog = Some(RemoteDialog::delete(&data, name));
            }
        }
    }

    /// Press the dialog's default button without showing it (`quick`: the pull action that
    /// was asked for).
    fn submit(&mut self, quick: Option<PullAction>, out: &mut Outcome) {
        let Some(dialog) = self.session.as_mut().and_then(|s| s.dialog.as_mut()) else {
            return;
        };
        let outcome = dialog.submit();
        match outcome {
            DialogOutcome::Pull(plan)
                if quick == Some(PullAction::FetchPruneAll) && self.prefs.confirm_fetch_prune =>
            {
                if let Some(session) = &mut self.session {
                    session.question = Some(Question::FetchPrune {
                        plan,
                        dont_ask: false,
                    });
                }
            }
            outcome => self.dialog_outcome(outcome, out),
        }
    }

    fn dialog_outcome(&mut self, outcome: DialogOutcome, out: &mut Outcome) {
        match outcome {
            DialogOutcome::Open => {}
            DialogOutcome::Close => {
                if let Some(session) = &mut self.session {
                    session.dialog = None;
                }
            }
            DialogOutcome::Refuse(title, text) => out.message = warning(title, text),
            DialogOutcome::OpenPull => {
                if let Some(session) = &mut self.session {
                    let data = Arc::clone(&session.data);
                    let dialog = RemoteDialog::pull(&data, &self.prefs, self.prefs.form_pull);
                    session.dialog = Some(dialog);
                }
            }
            DialogOutcome::Pull(plan) => {
                // `UpdateSettingsDuringPull`.
                self.prefs.form_pull = match plan.action {
                    PullAction::Merge | PullAction::Rebase => plan.action,
                    _ => PullAction::Fetch,
                };
                self.prefs.autostash = plan.autostash;
                self.save_prefs();
                self.advance_pull(plan, out);
            }
            DialogOutcome::Push(plan) => self.advance_push(plan, out),
            DialogOutcome::Delete(plan) => self.advance_delete(plan, out),
        }
    }

    /// Ask what still has to be asked about a pull, then run it.
    fn advance_pull(&mut self, mut plan: PullPlan, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let data = Arc::clone(&session.data);
        if plan.action == PullAction::Rebase && !plan.is_url && !plan.merge_commit_checked {
            let theirs = match data.current.as_deref() {
                _ if !plan.branch.is_empty() => Some(plan.branch.clone()),
                Some(current) => data
                    .config(&format!("branch.{current}.merge"))
                    .map(|m| m.strip_prefix("refs/heads/").unwrap_or(m).to_owned()),
                None => None,
            };
            if let (Some(theirs), Some(current)) = (theirs, data.current.clone()) {
                let onto = format!("refs/remotes/{}/{theirs}", plan.source);
                let (runner, tx, wake, id) = (
                    session.runner.clone(),
                    self.tx.clone(),
                    Arc::clone(&session.wake),
                    session.id,
                );
                session.loading = Some("Checking…");
                let job_plan = plan.clone();
                let spawned = self.thread("git-remote-check", move || {
                    let exists = merge_commit_exists(&runner, &onto, &current);
                    let _ = tx.send((id, Event::MergeCommit(job_plan, exists)));
                    wake();
                });
                if let Err(e) = spawned {
                    out.message = warning("Pull", e);
                    if let Some(session) = &mut self.session {
                        session.loading = None;
                    }
                }
                return;
            }
        }
        if !plan.fetches()
            && plan.branch.is_empty()
            && data.current.is_none()
            && !plan.detached_accepted
        {
            session.question = Some(Question::DetachedPull(plan));
            return;
        }
        // `CalculateLocalBranch`: git does not know which branch of another remote is meant.
        if !plan.all && plan.branch.is_empty() {
            let local = if plan.fetches() {
                Some(plan.local_branch.clone())
                    .filter(|l| !l.is_empty() && Some(l) != data.current.as_ref())
            } else {
                data.current.clone().filter(|_| {
                    data.current_remote()
                        .is_some_and(|r| !r.is_empty() && r != plan.source)
                })
            };
            if let Some(local) = local {
                session.question = Some(Question::NoRemoteBranch(plan, local));
                return;
            }
            plan.local_branch.clear();
        }
        // The dialog is done once git runs (GE closes it whatever git answers).
        session.dialog = None;
        self.start(
            Job::Pull {
                plan,
                then_push: None,
            },
            out,
        );
    }

    /// Ask what still has to be asked about a push, then run it.
    fn advance_push(&mut self, mut plan: PushPlan, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let data = Arc::clone(&session.data);
        if let PushWhat::Branch {
            local,
            remote_branch,
        } = &plan.what
        {
            if !plan.is_url
                && !plan.new_branch_accepted
                && self.prefs.confirm_new_branch
                && local != ALL_REFS
                && data.default_push(&plan.destination, local).as_deref()
                    != Some(remote_branch.as_str())
                && !data.known_to_remote(&plan.destination, remote_branch)
            {
                session.question = Some(Question::NewBranch {
                    plan,
                    dont_ask: false,
                });
                return;
            }
            if !plan.tracking_answered
                && !plan.set_upstream
                && !plan.is_url
                && !remote_branch.is_empty()
                && data.needs_tracking(local)
            {
                if self.prefs.confirm_tracking {
                    session.question = Some(Question::Tracking(plan));
                    return;
                }
                plan.set_upstream = true;
            }
        }
        if !plan.force_answered && plan.force == ForceMode::Force {
            session.question = Some(match plan.what {
                PushWhat::Branch { .. } => Question::ForceWithLease(plan),
                PushWhat::Tag(_) => Question::ForceTags(plan),
            });
            return;
        }
        self.start(Job::Push(plan), out);
    }

    /// `FormDeleteRemoteBranch.Delete_Click`.
    fn advance_delete(&mut self, mut plan: DeletePlan, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        if plan.unmerged {
            plan.unmerged = false;
            session.question = Some(Question::DeleteUnmerged(plan));
            return;
        }
        let Some((remote, branches)) = plan.groups.pop_front() else {
            return;
        };
        session.dialog = None;
        self.start(
            Job::Delete {
                remote,
                branches,
                rest: plan,
            },
            out,
        );
    }

    /// Run `job` in the process window.
    fn start(&mut self, job: Job, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        self.serial += 1;
        let serial = self.serial;
        let cancel = CancelToken::new();
        let ff_only = session.data.config("pull.ff") == Some("only");
        let title = match &job {
            Job::Push(plan) => format!("Push to {}", plan.destination),
            Job::Prune(remote) => format!("Prune remote branches from {remote}"),
            _ => command_line(&job, ff_only),
        };
        let command = command_line(&job, ff_only);
        let job_runner = JobRunner {
            runner: session.runner.clone(),
            context: RemoteContext {
                askpass: self.askpass.clone().or_else(askpass::current_program),
                cancel: cancel.clone(),
            },
            ff_only,
            current: session.data.current.clone(),
        };
        let (tx, wake, id) = (self.tx.clone(), Arc::clone(&session.wake), session.id);
        session.prompts.clear();
        debug_assert!(
            !session.process.as_ref().is_some_and(Process::is_running),
            "one command at a time"
        );
        let show_log = session.process.as_ref().is_none_or(|p| p.show_log);
        let mut process = Process::new(serial, title, &command, job.clone(), cancel.clone());
        process.show_log = show_log;
        session.process = Some(process);
        let spawned = self.thread("git-remote", move || {
            let done = job_runner.run(&job, |event| {
                let _ = tx.send((id, Event::Progress(serial, event)));
                wake();
            });
            let _ = tx.send((id, Event::Done(serial, Box::new(done))));
            wake();
        });
        match spawned {
            Ok(thread) => self.threads.push((cancel, thread)),
            Err(e) => {
                out.message = warning("Git Extensions", e);
                if let Some(session) = &mut self.session {
                    session.process = None;
                }
            }
        }
    }

    /// The command in the process window ended.
    fn finished(&mut self, done: Done, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(process) = &mut session.process else {
            return;
        };
        // Whatever still waits for an answer is moot.
        session.prompts.clear();
        out.reload = true;
        process.finish(&done, done.error.as_deref());
        let job = process.job.clone();
        match job {
            Job::Pull { plan, then_push } => {
                if let Some((title, text)) = done.pull_report(then_push.is_some()) {
                    out.message = warning(title, text);
                }
                if done.conflicts {
                    session.question = Some(Question::Conflicts {
                        rebasing: done.unfinished.rebase,
                    });
                } else if done.upstream_removed && !plan.is_url {
                    session.question = Some(Question::PruneStale(plan.source.clone()));
                }
                if done.is_clean_pull()
                    && let Some(push) = then_push
                {
                    self.start(Job::Push(push), out);
                    return;
                }
            }
            Job::Push(plan) => {
                if done.success {
                    session.dialog = None;
                } else if done.rejected {
                    // One pull and push without asking: where git pushes need not be where it
                    // pulls from (`pushurl`), and then this would go round for ever.
                    match self.prefs.on_rejected.filter(|_| !plan.retried) {
                        Some(action) => self.pull_and_push(plan, action, done.merge_commit, out),
                        None => {
                            session.question = Some(Question::Rejected {
                                plan,
                                merge_commit: done.merge_commit,
                                dont_ask: false,
                            });
                        }
                    }
                    return;
                }
            }
            Job::Delete { rest, .. } => {
                if done.success {
                    if rest.groups.is_empty() {
                        // The branch dialog opens when this window is closed.
                        session.then_delete = rest.locals;
                    } else {
                        self.advance_delete(rest, out);
                        return;
                    }
                }
            }
            Job::Prune(_) => {}
        }
        self.close_if_done();
    }

    /// GE's `CloseProcessDialog`: a successful command closes its window.
    fn close_if_done(&mut self) {
        let keep = self.prefs.keep_dialog_open;
        if let Some(session) = &mut self.session
            && !keep
            && session
                .process
                .as_ref()
                .is_some_and(|p| p.state == ProcessState::Succeeded)
        {
            session.process = None;
        }
    }

    /// What `HandlePushOnExit` does with the chosen action for a rejected push.
    fn pull_and_push(
        &mut self,
        plan: PushPlan,
        action: RejectedAction,
        merge_commit: bool,
        out: &mut Outcome,
    ) {
        let action = match action {
            RejectedAction::Stop => return,
            RejectedAction::Merge => PullAction::Merge,
            RejectedAction::Rebase => PullAction::Rebase,
            RejectedAction::DefaultPull => match self.prefs.default_pull {
                PullAction::OpenDialog => return,
                action => action,
            },
        };
        if !matches!(action, PullAction::Merge | PullAction::Rebase) {
            out.message = warning(
                "Error",
                "Automatical pull can only be performed, when the default pull action is either \
                 set to Merge or Rebase.",
            );
            return;
        }
        if action == PullAction::Rebase && merge_commit {
            out.message = warning(
                "Error",
                "Can not perform automatical pull, when the pull action is set to Rebase and one \
                 of the commits that are about to be rebased is a merge commit.",
            );
            return;
        }
        let mut plan = plan;
        plan.retried = true;
        let PushWhat::Branch { remote_branch, .. } = &plan.what else {
            return;
        };
        let pull = PullPlan {
            source: plan.destination.clone(),
            is_url: false,
            all: false,
            branch: remote_branch.clone(),
            local_branch: String::new(),
            action,
            tags: TagMode::Default,
            prune: false,
            autostash: self.prefs.autostash,
            merge_commit_checked: true,
            detached_accepted: true,
        };
        self.start(
            Job::Pull {
                plan: pull,
                then_push: Some(plan),
            },
            out,
        );
    }

    /// Draw the dialog, process window, question and password prompt of the session.
    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let mut out = Outcome::default();
        let Some(session) = &mut self.session else {
            return out;
        };
        if let Some(text) = session.loading
            && session.dialog.is_none()
        {
            session.drawn = (false, false);
            dialogs::progress(ctx, text);
            return out;
        }
        // What lies under another window takes no keys.
        let covered =
            session.process.is_some() || session.question.is_some() || session.loading.is_some();
        // Windows that appear in the same frame keep the order egui had for them before, which
        // may put a question under its dialog. So only one new window appears per frame, the
        // lowest first.
        let mut outcome = DialogOutcome::Open;
        let mut hold = false;
        if let Some(dialog) = &mut session.dialog {
            outcome = dialog.show(ctx, covered);
            hold = !session.drawn.0;
        }
        session.drawn.0 = session.dialog.is_some();
        let mut result = ProcessResult::Open;
        let mut process_drawn = false;
        if let Some(process) = &mut session.process
            && !hold
        {
            let covered = session.question.is_some() || !session.prompts.is_empty();
            let keep = self.prefs.keep_dialog_open;
            result = process.show(ctx, keep, covered);
            hold = !session.drawn.1;
            process_drawn = true;
        }
        session.drawn.1 = process_drawn;
        let mut answer = None;
        if hold {
            ctx.request_repaint();
        } else if let Some(question) = &mut session.question {
            answer = ask(ctx, question, self.prefs.default_pull);
        } else if let Some(prompt) = session.prompts.front_mut()
            && prompt.show(ctx)
        {
            session.prompts.pop_front();
            ctx.request_repaint();
        }

        match result {
            ProcessResult::Open => {}
            ProcessResult::Close => {
                session.close_process();
                ctx.request_repaint();
            }
            ProcessResult::Abort => {
                if let Some(process) = &mut session.process {
                    process.abort();
                }
                session.prompts.clear();
                ctx.request_repaint();
            }
            ProcessResult::KeepOpen(keep) => {
                self.prefs.keep_dialog_open = keep;
                self.save_prefs();
                self.close_if_done();
                ctx.request_repaint();
            }
        }
        if !covered && !matches!(outcome, DialogOutcome::Open) {
            self.dialog_outcome(outcome, &mut out);
            ctx.request_repaint();
        }
        if let Some(answer) = answer {
            self.answered(answer, &mut out);
            ctx.request_repaint();
        }
        self.drop_finished(&mut out);
        out
    }

    /// The button `answer` of the open question was clicked (`None`: the question was closed).
    fn answered(&mut self, answer: Option<usize>, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        let yes = answer == Some(0);
        match session.question.take() {
            None => {}
            Some(Question::FetchPrune { plan, dont_ask }) => {
                if yes && dont_ask {
                    self.prefs.confirm_fetch_prune = false;
                }
                if yes {
                    self.dialog_outcome(DialogOutcome::Pull(plan), out);
                } else {
                    self.dialog_outcome(DialogOutcome::Close, out);
                }
            }
            Some(Question::RebaseMerge(plan)) => {
                // "No" leaves the dialog, to choose something else.
                if yes {
                    self.advance_pull(plan, out);
                } else if answer != Some(1) {
                    session.dialog = None;
                }
            }
            Some(Question::DetachedPull(mut plan)) => match answer {
                Some(0) => {
                    // "Checkout branch": that dialog takes over.
                    session.dialog = None;
                    out.checkout = true;
                }
                Some(1) => {
                    plan.detached_accepted = true;
                    self.advance_pull(plan, out);
                }
                _ => session.dialog = None,
            },
            Some(Question::NoRemoteBranch(mut plan, local)) => {
                if yes {
                    plan.branch.clone_from(&local);
                    plan.local_branch = if plan.fetches() { local } else { String::new() };
                    self.advance_pull(plan, out);
                }
            }
            Some(Question::NewBranch { mut plan, dont_ask }) => {
                if yes {
                    if dont_ask {
                        self.prefs.confirm_new_branch = false;
                        self.save_prefs();
                    }
                    plan.new_branch_accepted = true;
                    self.advance_push(plan, out);
                }
            }
            Some(Question::Tracking(mut plan)) => {
                if matches!(answer, Some(0 | 1)) {
                    plan.tracking_answered = true;
                    plan.set_upstream = yes;
                    self.advance_push(plan, out);
                }
            }
            Some(Question::ForceWithLease(mut plan)) => {
                if matches!(answer, Some(0 | 1)) {
                    plan.force_answered = true;
                    if yes {
                        plan.force = ForceMode::WithLease;
                    }
                    self.advance_push(plan, out);
                }
            }
            Some(Question::ForceTags(mut plan)) => {
                if yes {
                    plan.force_answered = true;
                    self.advance_push(plan, out);
                }
            }
            Some(Question::Rejected {
                mut plan,
                merge_commit,
                dont_ask,
            }) => {
                let action = match answer {
                    Some(0) => Some(RejectedAction::DefaultPull),
                    Some(1) => Some(RejectedAction::Rebase),
                    Some(2) => Some(RejectedAction::Merge),
                    Some(3) => None,
                    _ => Some(RejectedAction::Stop),
                };
                // Closing the question is not an answer to remember.
                if dont_ask && answer.is_some() && action.is_some() {
                    self.prefs.on_rejected = action;
                    self.save_prefs();
                }
                match action {
                    Some(action) => self.pull_and_push(plan, action, merge_commit, out),
                    None => {
                        if plan.force == ForceMode::None {
                            plan.force = ForceMode::WithLease;
                        }
                        plan.retried = false;
                        self.start(Job::Push(plan), out);
                    }
                }
            }
            Some(Question::DeleteUnmerged(plan)) => {
                if yes {
                    self.advance_delete(plan, out);
                }
            }
            Some(Question::Conflicts { .. }) => {
                if yes {
                    session.close_process();
                    session.dialog = None;
                    out.open_commit = true;
                }
            }
            Some(Question::PruneStale(remote)) if yes => self.start(Job::Prune(remote), out),
            Some(Question::PruneStale(_)) => {}
        }
    }
}

impl Drop for RemoteOps {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Draw `question`; `Some` once a button was clicked or it was closed.
fn ask(ctx: &Context, question: &mut Question, default_pull: PullAction) -> Option<Option<usize>> {
    const YES_NO: [(&str, bool); 2] = [("Yes", true), ("No", true)];
    const YES_NO_CANCEL: [(&str, bool); 3] = [("Yes", true), ("No", true), ("Cancel", true)];
    match question {
        Question::FetchPrune { plan, dont_ask } => dialogs::choose(
            ctx,
            &format!(
                "Prune remote branches from {}",
                if plan.all {
                    ALL_REMOTES.into()
                } else {
                    redact_passwords(&plan.source)
                }
            ),
            "Warning! The fetch with prune will remove all the remote-tracking references which \
             no longer exist on remotes. Do you want to proceed?",
            Icon::Warning,
            Some(("Don't ask me again", dont_ask)),
            &YES_NO,
            0,
        ),
        Question::RebaseMerge(_) => dialogs::choose(
            ctx,
            "Rebase merge commit?",
            "The current commit is a merge.\nAre you sure you want to rebase this merge?",
            Icon::Warning,
            None,
            &YES_NO_CANCEL,
            1,
        ),
        Question::DetachedPull(_) => dialogs::choose(
            ctx,
            "Not on a branch",
            "You cannot \"pull\" when git head detached.\n\nDo you want to continue?",
            Icon::Warning,
            None,
            &[
                ("Checkout branch", true),
                ("Continue", true),
                ("Cancel", true),
            ],
            0,
        ),
        Question::NoRemoteBranch(plan, local) => {
            let fetches = plan.fetches();
            let (verb, why) = if fetches {
                ("Fetch", "Because this is not the current branch")
            } else {
                (
                    "Pull",
                    "Because this is not the default configured remote for your local branch",
                )
            };
            let source = redact_passwords(&plan.source);
            let button = format!("{verb} from {source}/{local}");
            dialogs::choose(
                ctx,
                "Remote branch not specified",
                &format!(
                    "You didn't specify a remote branch\n\nYou asked to {} from the remote \
                     '{source}',\nbut did not specify a remote branch.\n{why},\nyou must specify a \
                     remote branch.",
                    verb.to_lowercase(),
                ),
                Icon::Information,
                None,
                &[(button.as_str(), true), ("Cancel", true)],
                0,
            )
        }
        Question::NewBranch { dont_ask, .. } => dialogs::choose(
            ctx,
            "Push",
            "The branch you are about to push seems to be a new branch for the remote.\nAre you \
             sure you want to push this branch?",
            Icon::Information,
            Some(("Don't ask me again", dont_ask)),
            &YES_NO,
            0,
        ),
        Question::Tracking(plan) => {
            let PushWhat::Branch {
                local,
                remote_branch,
            } = &plan.what
            else {
                return Some(None);
            };
            dialogs::choose(
                ctx,
                "Push",
                &format!(
                    "The branch {local} does not have a tracking reference. Do you want to add a \
                     tracking reference to {remote_branch}?"
                ),
                Icon::Information,
                None,
                &YES_NO_CANCEL,
                0,
            )
        }
        Question::ForceWithLease(_) => dialogs::choose(
            ctx,
            "Question",
            "Force push may overwrite changes since your last fetch. Do you want to use the \
             safer force with lease instead?",
            Icon::Warning,
            None,
            &YES_NO_CANCEL,
            0,
        ),
        Question::ForceTags(_) => dialogs::choose(
            ctx,
            "Question",
            "Force push replaces tags that already exist on the remote. Do you want to force \
             push?",
            Icon::Warning,
            None,
            &YES_NO,
            1,
        ),
        Question::Rejected { plan, dont_ask, .. } => {
            let default_pull = format!(
                "Pull with the default pull action ({})",
                match default_pull {
                    PullAction::Merge => "merge",
                    PullAction::Rebase => "rebase",
                    PullAction::Fetch | PullAction::FetchAll | PullAction::FetchPruneAll => "fetch",
                    PullAction::OpenDialog => "none",
                }
            );
            dialogs::choose(
                ctx,
                &format!(
                    "Push was rejected from \"{}\"",
                    redact_passwords(&plan.destination)
                ),
                "Pull latest changes from remote repository\n\nThe push was rejected because the tip \
             of your current branch is behind its remote counterpart. Merge the remote changes \
             before pushing again.",
                Icon::Warning,
                Some(("Don't show again", dont_ask)),
                &[
                    (default_pull.as_str(), true),
                    ("Pull with rebase", true),
                    ("Pull with merge", true),
                    ("Force push with lease", true),
                    ("Cancel", true),
                ],
                0,
            )
        }
        Question::DeleteUnmerged(_) => dialogs::choose(
            ctx,
            "Delete remote branches",
            "At least one remote branch is unmerged. Are you sure you want to delete it?\n\
             Deleting a branch can cause commits to be deleted too!",
            Icon::Warning,
            None,
            &YES_NO,
            1,
        ),
        Question::Conflicts { rebasing } => {
            let mut text = "There are unresolved merge conflicts. Solve them now? The Commit \
                            dialog lists them under its conflict banner."
                .to_owned();
            if *rebasing {
                text += "\n\nThe rebase is not finished: after resolving and staging the files, \
                         run \"git rebase --continue\" in a terminal.";
            }
            dialogs::choose(
                ctx,
                "Merge conflicts",
                &text,
                Icon::Warning,
                None,
                &YES_NO,
                0,
            )
        }
        Question::PruneStale(_) => dialogs::choose(
            ctx,
            "Pull was rejected",
            "Remote branch no longer exist\n\nDo you want to delete all stale remote-tracking \
             branches?",
            Icon::Information,
            None,
            &YES_NO,
            1,
        ),
    }
}
