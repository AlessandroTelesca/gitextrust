//! Fetch, pull, push and deleting remote branches: what menus, toolbar and hotkeys ask for, the
//! questions in between and the git commands (GE's `GitUICommands.Start{Pull,Push}Dialog`,
//! `FormPull.PullChanges`, `FormPush.PushChanges` and `FormDeleteRemoteBranch`).
//!
//! As the branch actions, one action runs at a time, as a *session*: a dialog, with a process
//! window over it, with a question or a password prompt on top of that. Every git command runs
//! on a background thread; those that reach a remote run through a
//! [`CommandRunner`](crate::process_runner::CommandRunner).

use gitext_i18n::{tr, trf};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use egui::{Context, ViewportId};
use gitext_git::{
    BranchInfo, BranchPush, FetchOptions, FetchRemote, ForceMode, GitError, GitRunner, LeaseBase,
    ObjectId, ProgressEvent, PullMode, PullOptions, PushOptions, PushResult, PushStatus, PushedRef,
    RecurseSubmodules, RejectReason, Remote, RemoteContext, StatusOptions, TagMode, Unfinished,
    fetch, list_branches, list_remotes, prune_remote, pull, push, push_branches,
    push_destination_heads, redact_passwords, status, unfinished, upstream_was_removed,
};
use gitext_ui::Icon;

use crate::config::Prefs;
use crate::config::{ConfigDir, PullAction, RejectedAction, RemotePrefs};
use crate::config::{keep_choice, remember};
use crate::conflicts_dialog::ConflictsDialog;
use crate::dialogs;
use crate::github;
use crate::ops::{OpCommand, Target};
use crate::process_dialog::End;
use crate::process_runner::{CommandResult, CommandRunner, Wake, Window};
use crate::push_multiple::Listing;
use crate::rebase_dialog::{self, Cut, OwnCut};
use crate::remote_dialogs::{DialogOutcome, RemoteDialog};
use crate::remotes_ops::RemotesCommand;
use crate::repo::RepoView;

/// The remote choice "every remote" of the pull dialog (`FormPull.AllRemotes`).
pub(crate) const ALL_REMOTES: &str = "[ All ]";
/// The branch choice "every branch" of the push dialog (`FormPush.AllRefs`).
pub(crate) const ALL_REFS: &str = "[ All ]";
pub(crate) const HEAD: &str = "HEAD";
/// What the reading threads send is taken over in portions.
const EVENTS_PER_FRAME: usize = 10_000;
/// An aborted push may have been done by then: git cannot take it back.
const ABORTED_PUSH: &str =
    "Aborted. The remote may already have received the push; fetch to check.";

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
    /// "Commit & push" of the commit window: push at once. `force_with_lease` is GE's "Commit &
    /// force push"; after `amended` a rejected push is always asked about, as the saved choice
    /// to pull would merge the replaced commit back.
    CommitPush {
        force_with_lease: bool,
        amended: bool,
        /// Noted before the commit was replaced.
        lease_base: Option<Arc<LeaseBase>>,
    },
    /// The pull or push dialog as it was left for "Manage remotes".
    Reopen { push: bool },
    /// "Delete remote branch..." with `name` (`origin/topic`) preselected.
    DeleteBranch { name: String },
    /// "Set default Pull button action".
    SetDefaultPull(PullAction),
}

impl RemoteCommand {
    fn title(&self) -> &'static str {
        match self {
            Self::Push { .. } | Self::CommitPush { .. } | Self::Reopen { push: true } => tr("Push"),
            Self::DeleteBranch { .. } => tr("Delete branch"),
            _ => tr("Pull"),
        }
    }
}

/// What the dialogs and the decisions need to know about the repository, read before they open.
#[derive(Debug, Default)]
pub(crate) struct RemoteData {
    /// The folder of the repository (the repository itself if it is bare).
    pub(crate) work_tree: PathBuf,
    /// No working directory: a pull can only fetch.
    pub(crate) bare: bool,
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
    /// Whether a remote is on GitHub, where a pull request can be asked for after a push;
    /// `None` in a window that cannot open one.
    pub(crate) on_github: Option<bool>,
}

impl RemoteData {
    fn load(runner: &GitRunner, work_tree: &Path) -> Result<Self, GitError> {
        // "false" in a linked work tree of a bare repository.
        let bare = runner.run_ok(["rev-parse", "--is-bare-repository"])?;
        let bare = bare.stdout.starts_with(b"true");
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
            bare,
            remotes: list_remotes(runner)?,
            branches: list_branches(runner)?,
            current,
            tags,
            config,
            merged_remotes,
            on_github: None,
        })
    }

    /// Note whether a remote is on one of `hosts` (none: nothing is offered).
    fn find_github(&mut self, hosts: &[String]) {
        self.on_github = (!hosts.is_empty()).then(|| {
            self.remotes.iter().any(|remote| {
                let configured = self.config(&format!("remote.{}.url", remote.name));
                github::is_hosted(configured, &remote.fetch_url, hosts)
            })
        });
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
    pub(crate) prune_tags: bool,
    pub(crate) autostash: bool,
    /// What the dialog showed for "action" and "autostash".
    pub(crate) shown: (PullAction, bool),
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
    /// The rows chosen on "Push multiple branches".
    Multiple(Vec<BranchPush>),
}

/// What the push dialog asks for.
#[derive(Clone, Debug)]
pub(crate) struct PushPlan {
    /// A remote's name, or a URL or path.
    pub(crate) destination: String,
    pub(crate) is_url: bool,
    pub(crate) what: PushWhat,
    pub(crate) force: ForceMode,
    /// [`PushOptions::lease`], of a branch push.
    pub(crate) lease: Option<Option<ObjectId>>,
    /// "Replace tracking reference".
    pub(crate) set_upstream: bool,
    /// The questions that have been answered.
    pub(crate) new_branch_accepted: bool,
    pub(crate) tracking_answered: bool,
    pub(crate) force_answered: bool,
    pub(crate) delete_answered: bool,
    /// The push is repeated after a pull: a second rejection is not answered without asking.
    pub(crate) retried: bool,
    /// "Recursive submodules", of a branch push.
    pub(crate) recurse_submodules: RecurseSubmodules,
    /// "Create pull request after push".
    pub(crate) create_pull_request: bool,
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
        prune_tags: plan.prune_tags,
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
            options.lease = plan.lease;
            options.set_upstream = plan.set_upstream;
            options.recurse_submodules = plan.recurse_submodules;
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
        // Not pushed through these options.
        PushWhat::Multiple(_) => {}
    }
    options
}

/// What a push of one branch with lease expects the remote to hold: what the dialog showed when
/// it opened, or what was there before the commit was amended.
fn set_lease(plan: &mut PushPlan, session: &Session) {
    let PushWhat::Branch {
        local,
        remote_branch,
    } = &plan.what
    else {
        return;
    };
    if plan.is_url || local == ALL_REFS {
        return;
    }
    let short = remote_branch.strip_prefix("refs/heads/");
    let tracking = format!(
        "refs/remotes/{}/{}",
        plan.destination,
        short.unwrap_or(remote_branch)
    );
    let shown = session.data.branches.iter();
    let shown = shown
        .filter(|b| b.full_ref == tracking)
        .map(|b| b.target)
        .next();
    plan.lease = match &session.lease_base {
        Some(base) => base.lease(&session.runner, &tracking, shown.is_some()),
        None => shown.map(Some),
    };
}

/// The command as the process window names it.
fn command_line(job: &Job, ff_only: bool) -> String {
    match job {
        Job::Pull { plan, .. } if plan.fetches() => {
            let options = fetch_options(plan);
            let source = if plan.all { "--all" } else { &plan.source };
            let spec = options.refspec.map(|s| format!(" {s}")).unwrap_or_default();
            let prune = match (plan.prune, plan.prune_tags) {
                (_, true) => " --prune --force --prune-tags",
                (true, false) => " --prune --force",
                (false, false) => "",
            };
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
        Job::Push(PushPlan {
            what: PushWhat::Multiple(branches),
            destination,
            ..
        }) => {
            let mut leases = String::new();
            let mut refspecs = String::new();
            for branch in branches {
                let full = format!("refs/heads/{}", branch.destination());
                let mut lease = |expected: Option<&ObjectId>| {
                    let expected = expected.map(|id| id.short(10)).unwrap_or_default();
                    leases += &format!(" --force-with-lease={full}:{expected}");
                };
                match branch {
                    BranchPush::Update { from, .. } => {
                        refspecs += &format!(" refs/heads/{from}:{full}");
                    }
                    BranchPush::Overwrite { from, expected, .. } => {
                        lease(expected.as_ref());
                        refspecs += &format!(" refs/heads/{from}:{full}");
                    }
                    BranchPush::Delete { expected, .. } => {
                        lease(Some(expected));
                        refspecs += &format!(" :{full}");
                    }
                }
            }
            format!("git push --no-follow-tags{leases} {destination}{refspecs}")
        }
        Job::Push(plan) => {
            let options = push_options(plan);
            let mut line = "git push".to_owned();
            match (options.force, options.lease, options.refspecs.as_slice()) {
                (ForceMode::None, ..) => {}
                (ForceMode::Force, ..) => line += " -f",
                (ForceMode::WithLease, Some(expected), [(_, to)]) => {
                    let expected = expected.map(|id| id.short(10)).unwrap_or_default();
                    line += &format!(" --force-with-lease={to}:{expected}");
                }
                (ForceMode::WithLease, ..) => line += " --force-with-lease",
            }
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
    /// The step of a pull's rebase that a cancel cut off.
    cut: Option<Cut>,
    /// The auto stash could not be applied again and is still in the stash list.
    stash_kept: bool,
    upstream_removed: bool,
    /// What became of each branch of a push of several.
    report: Option<String>,
    /// The destination of "Push multiple branches" and what was read of it, which is not a
    /// command of the process window.
    listing: Option<(String, Result<Listing, String>)>,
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

impl CommandResult for Done {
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
        let mut title = tr("Push");
        let mut parts = Vec::new();
        if let Some(text) = self.unfinished_text() {
            title = tr("Pull not finished");
            parts.push(text);
        }
        if let Some(warning) = self.cut.as_ref().and_then(|c| c.warning.as_deref()) {
            parts.push(warning);
        }
        if self.stash_kept {
            title = tr("Auto stash");
            parts.push(tr(
                "The stashed changes could not be applied again. They are still in the stash \
                 list (git stash list).",
            ));
        }
        if then_push && !self.is_clean_pull() && (self.success || !parts.is_empty()) {
            parts.push(tr("The push was not repeated."));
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
            // `git rebase --continue` would lose the step that was cut off.
            (true, _, true) if self.cut.is_some() => tr(
                "A rebase is not finished, and HEAD is detached until it is. Your uncommitted \
                 changes are saved in its autostash.\n\n\"git rebase --abort\" undoes the rebase \
                 and puts them back. \"Continue\" above the history finishes it and puts them \
                 back afterwards.",
            ),
            (true, _, false) if self.cut.is_some() => tr(
                "A rebase is not finished. Finish it with \"Continue\" above the history or undo \
                 it with \"Abort\" there.",
            ),
            (true, _, true) => tr(
                "A rebase is not finished, and HEAD is detached until it is. Your uncommitted \
                 changes are saved in its autostash.\n\n\"git rebase --abort\" undoes the rebase \
                 and puts them back. \"git rebase --continue\" finishes it and puts them back \
                 afterwards.",
            ),
            (true, _, false) => tr(
                "A rebase is not finished. Finish it with \"git rebase --continue\" or undo it \
                 with \"git rebase --abort\".",
            ),
            (false, true, true) => tr(
                "A merge is not finished. Your uncommitted changes are saved in its autostash \
                 (MERGE_AUTOSTASH).\n\n\"git merge --abort\" puts them back; so does committing \
                 the merge once it is resolved.",
            ),
            (false, true, false) => {
                tr("A merge is not finished. Commit it, or undo it with \"git merge --abort\".")
            }
            // git was stopped before it noted the merge, or after it was done with it.
            (false, false, true) => tr(
                "The pull was stopped before the end. Your uncommitted changes are saved in the \
                 merge autostash (MERGE_AUTOSTASH).\n\n\"git reset --merge\" moves them to the \
                 stash list (and drops what the pull had staged); \"git stash pop\" then puts \
                 them back.",
            ),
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
                    prune_tags: false,
                    tags: plan.tags,
                };
                let stashes = stash_count(runner);
                let result = pull(runner, &options, context, emit);
                // Looked at however git ended, also after an Abort: it may have been stopped
                // half way. And whatever the dialog said: the configuration can turn auto
                // stash on by itself.
                done.stash_kept = stash_count(runner) > stashes;
                done.unfinished = unfinished(runner).unwrap_or_default();
                if matches!(result, Err(GitError::Cancelled)) {
                    done.cut = rebase_dialog::cut(runner);
                }
                done.conflicts =
                    status(runner, &StatusOptions::default()).is_ok_and(|s| s.has_conflicts());
                let result = result?;
                done.success = result.success();
                done.upstream_removed = upstream_was_removed(runner, &options.remote, &result);
            }
            Job::Push(PushPlan {
                what: PushWhat::Multiple(branches),
                destination,
                ..
            }) => {
                let result = push_branches(runner, destination, branches, context, emit)?;
                done.success = result.success();
                done.report = report(&result);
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

/// What became of each branch of a push, in words.
fn report(result: &PushResult) -> Option<String> {
    let line = |pushed: &PushedRef| {
        let name = pushed.remote.strip_prefix("refs/heads/");
        let name = name.unwrap_or(&pushed.remote);
        let what = match pushed.status {
            PushStatus::FastForward => trf("updated ({0})", &[&pushed.summary]),
            PushStatus::Forced => trf("overwritten ({0})", &[&pushed.summary]),
            PushStatus::New => tr("created").to_owned(),
            PushStatus::Deleted => tr("deleted").to_owned(),
            PushStatus::UpToDate => tr("already up to date").to_owned(),
            PushStatus::Rejected(reason) => {
                let why = match reason {
                    RejectReason::NonFastForward | RejectReason::FetchFirst => {
                        tr("the remote has commits that the local branch lacks")
                    }
                    RejectReason::StaleInfo => {
                        tr("the branch on the remote changed after the list was read")
                    }
                    _ => pushed.reason.as_deref().unwrap_or(&pushed.summary),
                };
                trf("REJECTED: {0}", &[&why])
            }
        };
        format!("{name}: {what}")
    };
    let lines: Vec<String> = result.refs.iter().map(line).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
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
    DeleteListed(PushPlan),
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
}

struct Session {
    id: u64,
    runner: GitRunner,
    work_tree: PathBuf,
    wake: Wake,
    /// The text of the progress box while the repository is read.
    loading: Option<&'static str>,
    data: Arc<RemoteData>,
    dialog: Option<RemoteDialog>,
    /// What the command in the process window does.
    job: Option<Job>,
    question: Option<Question>,
    /// Whether the dialog was drawn in the last frame.
    drawn: bool,
    /// Local branches to delete once this session is over.
    then_delete: Vec<String>,
    /// Open "Create pull request" once this session is over.
    then_pull_request: bool,
    /// The destination whose branches are being read for the push dialog.
    reading: Option<String>,
    /// "Solve conflicts" of the pull dialog, over it.
    conflicts: Option<Box<ConflictsDialog>>,
    /// The commit that is pushed replaced one.
    amended: bool,
    /// Where the remote-tracking branches stood before that.
    lease_base: Option<Arc<LeaseBase>>,
}

/// What the app has to do after [`RemoteOps::poll`] or [`RemoteOps::show`].
#[derive(Default)]
pub(crate) struct Outcome {
    /// Read the repository again.
    pub(crate) reload: bool,
    /// A message box: title, text and icon.
    pub(crate) message: Option<(&'static str, String, Icon)>,
    /// Open the conflicts dialog.
    pub(crate) resolve: bool,
    /// Open the checkout branch dialog (to leave a detached head).
    pub(crate) checkout: bool,
    /// Ask to delete these local branches.
    pub(crate) delete_branches: Vec<String>,
    /// A step of a rebase that cancelling cut off.
    pub(crate) cut: Option<OwnCut>,
    /// Open the Remote repositories dialog.
    pub(crate) manage: Option<RemotesCommand>,
    /// "Stash changes" of the pull dialog: open the Stash window.
    pub(crate) stash: bool,
    /// What "Solve conflicts" of the pull dialog leads to: the commit dialog, or continuing
    /// or aborting the operation.
    pub(crate) open_commit: bool,
    pub(crate) then: Option<OpCommand>,
    /// A push succeeded.
    pub(crate) pushed: bool,
    /// The push asked for "Create pull request" and its windows are closed.
    pub(crate) create_pull_request: bool,
    /// A pull ended without conflicts.
    pub(crate) pulled: bool,
}

/// The state of the fetch, pull and push actions.
pub(crate) struct RemoteOps {
    session: Option<Session>,
    /// The pull or push dialog behind "Manage remotes", and its work tree.
    parked: Option<(PathBuf, RemoteDialog)>,
    tx: Sender<(u64, Event)>,
    rx: Receiver<(u64, Event)>,
    opened: u64,
    config_dir: Option<ConfigDir>,
    pub(crate) prefs: RemotePrefs,
    /// github.com and the Enterprise servers, for "Create pull request after push"; empty where
    /// no window for it can be opened (the commit window).
    pub(crate) github_hosts: Vec<String>,
    /// `AppOptions::git_env`.
    pub(crate) git_env: Vec<(String, std::ffi::OsString)>,
    /// The fetches, pulls and pushes, with their process window.
    pub(crate) runner: CommandRunner<Done>,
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
            parked: None,
            tx,
            rx,
            opened: 0,
            config_dir,
            prefs,
            git_env: Vec::new(),
            github_hosts: Vec::new(),
            runner: CommandRunner::new(),
        }
    }

    /// Whether a dialog, a question or a command is in the way of everything else.
    pub(crate) fn is_active(&self) -> bool {
        self.session.is_some()
    }

    /// Whether a git command is running (or the repository is being read for a dialog).
    pub(crate) fn is_busy(&self) -> bool {
        let reading = self.session.as_ref().is_some_and(|s| {
            s.loading.is_some() || s.conflicts.as_ref().is_some_and(|c| c.is_busy())
        });
        reading || self.runner.is_running()
    }

    /// The output of the command in the process window.
    pub(crate) fn log(&self) -> Option<&str> {
        self.runner.log()
    }

    /// Change the settings and save the change.
    fn remember(&mut self, change: impl Fn(&mut RemotePrefs)) {
        remember(&mut self.prefs, self.config_dir.as_ref(), change);
    }

    /// "Keep dialog open" of the process window, which every command shares.
    pub(crate) fn set_keep_dialog_open(&mut self, keep: bool) {
        self.remember(|p| p.keep_dialog_open = keep);
    }

    /// Stop every running command and wait for it.
    pub(crate) fn shutdown(&mut self) {
        self.session = None;
        self.runner.shutdown();
    }

    /// Something else lies over the session: its windows appear anew afterwards, one at a
    /// time, so that each lands over the ones before.
    pub(crate) fn hidden(&mut self) {
        if let Some(session) = &mut self.session {
            session.drawn = false;
        }
        self.runner.hidden();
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

    fn thread(
        &self,
        name: &str,
        job: impl FnOnce() + Send + 'static,
    ) -> Result<JoinHandle<()>, String> {
        std::thread::Builder::new()
            .name(name.into())
            .spawn(job)
            .map_err(|e| trf("Cannot start a thread: {0}", &[&e]))
    }

    /// Read the saved settings again.
    pub(crate) fn reload_prefs(&mut self) {
        if let Some(dir) = &self.config_dir {
            self.prefs = RemotePrefs::load(dir);
        }
    }

    /// Start an action on the repository `repo`; ignored while another one is in progress.
    pub(crate) fn run(
        &mut self,
        ctx: &Context,
        repo: &RepoView,
        command: RemoteCommand,
    ) -> Outcome {
        let wake_ctx = ctx.clone();
        let wake: Wake = Arc::new(move || wake_ctx.request_repaint_of(ViewportId::ROOT));
        let env = self.git_env.iter();
        let runner = env.fold(repo.info.runner(), |git, (key, value)| {
            git.with_env(key, value)
        });
        let out = self.run_on(runner, repo.root(), wake, command);
        ctx.request_repaint();
        out
    }

    /// [`RemoteOps::run`] for another window than the main one, which `wake` repaints. `runner`
    /// is rooted at `work_tree`.
    pub(crate) fn run_on(
        &mut self,
        runner: GitRunner,
        work_tree: PathBuf,
        wake: Wake,
        command: RemoteCommand,
    ) -> Outcome {
        let mut out = Outcome::default();
        if let RemoteCommand::SetDefaultPull(action) = command {
            self.remember(|p| p.default_pull = action);
            return out;
        }
        if self.session.is_some() {
            return out;
        }
        if !matches!(command, RemoteCommand::Reopen { .. }) {
            self.parked = None;
        }
        self.opened += 1;
        let id = self.opened;
        let session = Session {
            id,
            runner,
            work_tree,
            wake,
            loading: Some(tr("Loading…")),
            data: Arc::default(),
            dialog: None,
            job: None,
            question: None,
            drawn: false,
            then_delete: Vec::new(),
            then_pull_request: false,
            reading: None,
            conflicts: None,
            amended: matches!(command, RemoteCommand::CommitPush { amended: true, .. }),
            lease_base: match &command {
                RemoteCommand::CommitPush { lease_base, .. } => lease_base.clone(),
                _ => None,
            },
        };
        let (runner, work_tree, tx, wake) = (
            session.runner.clone(),
            session.work_tree.clone(),
            self.tx.clone(),
            Arc::clone(&session.wake),
        );
        let title = command.title();
        let hosts = self.github_hosts.clone();
        self.runner.cancel();
        match self.thread("git-remote-read", move || {
            let data = RemoteData::load(&runner, &work_tree)
                .map(|mut data| {
                    data.find_github(&hosts);
                    data
                })
                .map(Arc::new)
                .map_err(|e| e.to_string());
            let _ = tx.send((id, Event::Loaded(command, data)));
            wake();
        }) {
            Ok(_) => self.session = Some(session),
            Err(e) => out.message = warning(title, e),
        }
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
            }
        }
        if budget == 0
            && let Some(session) = &self.session
        {
            // The rest in the next frame.
            (session.wake)();
        }
        if let Some(done) = self.runner.poll() {
            self.finished(done, &mut out);
        }
        if let Some(conflicts) = self.session.as_mut().and_then(|s| s.conflicts.as_mut()) {
            conflicts.poll();
        }
        self.drop_finished(&mut out);
        out
    }

    fn drop_finished(&mut self, out: &mut Outcome) {
        let window = self.runner.has_window();
        if let Some(session) = self.session.take_if(|s| {
            s.loading.is_none() && s.dialog.is_none() && !window && s.question.is_none()
        }) {
            out.create_pull_request = session.then_pull_request;
            if !session.then_delete.is_empty() {
                out.delete_branches = session.then_delete;
            }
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
                session.dialog = Some(RemoteDialog::push(&data, &self.prefs));
                if now {
                    self.submit(None, out);
                }
            }
            RemoteCommand::CommitPush {
                force_with_lease, ..
            } => {
                let mut dialog = RemoteDialog::push(&data, &self.prefs);
                if force_with_lease {
                    dialog.force_with_lease();
                }
                session.dialog = Some(dialog);
                self.submit(None, out);
            }
            RemoteCommand::DeleteBranch { name } => {
                session.dialog = Some(RemoteDialog::delete(&data, name));
            }
            RemoteCommand::Reopen { push } => {
                let parked = self.parked.take().filter(|(work_tree, dialog)| {
                    *work_tree == session.work_tree && dialog.is_kind(push)
                });
                match parked {
                    Some((_, mut dialog)) => {
                        dialog.reload(&data);
                        session.dialog = Some(dialog);
                    }
                    None if push => self.open(RemoteCommand::Push { now: false }, out),
                    None => self.open(RemoteCommand::PullDialog, out),
                }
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
            DialogOutcome::ManageRemotes { remote, push } => {
                // The dialog is put aside until the remotes are done with.
                if let Some(mut session) = self.session.take() {
                    if session.reading.is_some() {
                        self.runner.cancel();
                    }
                    self.parked = session
                        .dialog
                        .take()
                        .map(|dialog| (session.work_tree, dialog));
                }
                let then = RemoteCommand::Reopen { push };
                out.manage = Some(RemotesCommand::Manage {
                    remote: Some(remote),
                    then: Some(then),
                });
            }
            DialogOutcome::StashChanges => out.stash = true,
            DialogOutcome::SolveConflicts => {
                if let Some(session) = &mut self.session {
                    let target = Target {
                        runner: session.runner.clone(),
                        work_tree: session.work_tree.clone(),
                        wake: Arc::clone(&session.wake),
                    };
                    session.conflicts = Some(Box::new(ConflictsDialog::new(target, false)));
                }
            }
            DialogOutcome::OpenPull => {
                if let Some(session) = &mut self.session {
                    let data = Arc::clone(&session.data);
                    let dialog = RemoteDialog::pull(&data, &self.prefs, self.prefs.form_pull);
                    session.dialog = Some(dialog);
                }
            }
            DialogOutcome::Pull(plan) => {
                // `UpdateSettingsDuringPull`, of what the user changed only.
                let form_pull = |action| match action {
                    PullAction::Merge | PullAction::Rebase => action,
                    _ => PullAction::Fetch,
                };
                let (action, autostash) = (form_pull(plan.action), plan.autostash);
                let shown = (form_pull(plan.shown.0), plan.shown.1);
                self.remember(|p| {
                    keep_choice(&mut p.form_pull, action, &shown.0);
                    keep_choice(&mut p.autostash, autostash, &shown.1);
                });
                self.advance_pull(plan, out);
            }
            DialogOutcome::Push(mut plan) => {
                if let Some(session) = &self.session {
                    set_lease(&mut plan, session);
                }
                // Remembered, as GE does, when a push is asked for.
                let chosen = plan.recurse_submodules;
                let shown = self.prefs.recurse_submodules;
                self.remember(|p| keep_choice(&mut p.recurse_submodules, chosen, &shown));
                self.advance_push(plan, out);
            }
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
                session.loading = Some(tr("Checking…"));
                let job_plan = plan.clone();
                let spawned = self.thread("git-remote-check", move || {
                    let exists = merge_commit_exists(&runner, &onto, &current);
                    let _ = tx.send((id, Event::MergeCommit(job_plan, exists)));
                    wake();
                });
                if let Err(e) = spawned {
                    out.message = warning(tr("Pull"), e);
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
                PushWhat::Tag(_) => Question::ForceTags(plan),
                _ => Question::ForceWithLease(plan),
            });
            return;
        }
        if !plan.delete_answered
            && let PushWhat::Multiple(branches) = &plan.what
            && branches
                .iter()
                .any(|b| matches!(b, BranchPush::Delete { .. }))
        {
            session.question = Some(Question::DeleteListed(plan));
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
        let ff_only = session.data.config("pull.ff") == Some("only");
        let title = match &job {
            Job::Push(plan) => trf("Push to {0}", &[&plan.destination]),
            Job::Prune(remote) => trf("Prune remote branches from {0}", &[&remote]),
            _ => command_line(&job, ff_only),
        };
        let window = Window {
            title,
            command: command_line(&job, ff_only),
            aborted_text: match job {
                Job::Push(_) | Job::Delete { .. } => tr(ABORTED_PUSH),
                Job::Pull { .. } | Job::Prune(_) => tr("Aborted"),
            },
        };
        if session.reading.take().is_some() {
            self.runner.cancel();
        }
        let runner = session.runner.clone();
        let current = session.data.current.clone();
        let wake = Arc::clone(&session.wake);
        session.job = Some(job.clone());
        debug_assert!(!self.runner.is_running(), "one command at a time");
        let spawned = self
            .runner
            .start("git-remote", Some(window), wake, move |context, emit| {
                let job_runner = JobRunner {
                    runner,
                    context,
                    ff_only,
                    current,
                };
                job_runner.run(&job, emit)
            });
        if let Err(e) = spawned {
            out.message = warning(tr("Git Extensions"), e);
        }
    }

    /// Keep the reading of a remote's branches in step with the push dialog: start the one it
    /// waits for, give up one it no longer does.
    fn read_heads(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        // The runner belongs to the command.
        if session.job.is_some() {
            return;
        }
        let wanted = session.dialog.as_mut().and_then(RemoteDialog::heads_wanted);
        if let Some((destination, false)) = &wanted
            && session.reading.as_ref() == Some(destination)
        {
            return;
        }
        if session.reading.take().is_some() {
            self.runner.cancel();
        }
        let Some((destination, _)) = wanted else {
            return;
        };
        // A process window that is still open goes first.
        if self.runner.has_window() {
            return;
        }
        let remote = session.data.has_remote(&destination);
        let (runner, work_tree) = (session.runner.clone(), session.work_tree.clone());
        let wake = Arc::clone(&session.wake);
        let of = destination.clone();
        let spawned = self
            .runner
            .start("git-remote-heads", None, wake, move |context, emit| {
                let read = push_destination_heads(&runner, &of, &context, emit).and_then(|heads| {
                    // Again: a push may have moved the tracking branches.
                    let data = RemoteData::load(&runner, &work_tree)?;
                    Ok(Listing::new(&data, remote.then_some(of.as_str()), heads))
                });
                let listing = read.map_err(|e| {
                    // What git says goes on a line of its own, below what could not be done.
                    let why = match e {
                        GitError::Failed { ref stderr, .. } if !stderr.is_empty() => stderr.clone(),
                        e => e.to_string(),
                    };
                    let text = trf("Cannot read the branches of {0}:\n{1}", &[&of, &why]);
                    redact_passwords(&text).into_owned()
                });
                Done {
                    listing: Some((of, listing)),
                    ..Done::default()
                }
            });
        if let Some(dialog) = &mut session.dialog {
            dialog.heads_started();
            match spawned {
                Ok(()) => session.reading = Some(destination),
                Err(e) => dialog.heads_read(&destination, Err(e)),
            }
        }
    }

    /// The command in the process window ended, or the reading of a remote's branches.
    fn finished(&mut self, done: Done, out: &mut Outcome) {
        let Some(session) = &mut self.session else {
            return;
        };
        if let Some((destination, listing)) = done.listing {
            session.reading = None;
            if let Some(dialog) = &mut session.dialog {
                dialog.heads_read(&destination, listing);
            }
            return;
        }
        if let Some(report) = &done.report {
            self.runner.note(report);
        }
        let Some(job) = session.job.take() else {
            return;
        };
        out.reload = true;
        match job {
            Job::Pull { plan, then_push } => {
                out.cut = done.cut.as_ref().and_then(|c| c.own.clone());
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
                out.pulled = done.is_clean_pull();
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
                    session.then_pull_request = plan.create_pull_request;
                    out.pushed = true;
                } else if matches!(plan.what, PushWhat::Multiple(_)) {
                    // No offer to pull, which is for one branch. Some branches may have gone
                    // through: the rows are read again, once the process window is closed. A
                    // push that did not reach the branches leaves them as they are.
                    if (done.report.is_some() || done.cancelled)
                        && let Some(dialog) = &mut session.dialog
                    {
                        dialog.heads_stale();
                    }
                } else if done.rejected {
                    // One pull and push without asking: where git pushes need not be where it
                    // pulls from (`pushurl`), and then this would go round for ever.
                    // A bare repository cannot pull: of the remembered answers only "stop"
                    // holds there.
                    let bare = session.data.bare;
                    let saved = self.prefs.on_rejected;
                    let saved = saved.filter(|&a| !bare || a == RejectedAction::Stop);
                    match saved.filter(|_| !plan.retried && !session.amended) {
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
        if !self.prefs.keep_dialog_open && self.runner.window_succeeded() {
            self.runner.close_window();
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
                tr("Error"),
                tr(
                    "Automatical pull can only be performed, when the default pull action is either \
                 set to Merge or Rebase.",
                ),
            );
            return;
        }
        if action == PullAction::Rebase && merge_commit {
            out.message = warning(
                tr("Error"),
                tr(
                    "Can not perform automatical pull, when the pull action is set to Rebase and one \
                 of the commits that are about to be rebased is a merge commit.",
                ),
            );
            return;
        }
        let mut plan = plan;
        plan.retried = true;
        // What is pulled now has been seen.
        plan.lease = None;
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
            prune_tags: false,
            autostash: self.prefs.autostash,
            shown: (action, self.prefs.autostash),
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
            session.drawn = false;
            dialogs::progress(ctx, text);
            return out;
        }
        // What lies under another window takes no keys.
        let covered = self.runner.has_window()
            || session.question.is_some()
            || session.loading.is_some()
            || session.conflicts.is_some();
        // Windows that appear in the same frame keep the order egui had for them before, which
        // may put a question under its dialog. So only one new window appears per frame, the
        // lowest first.
        let mut outcome = DialogOutcome::Open;
        let mut hold = false;
        if let Some(dialog) = &mut session.dialog {
            outcome = dialog.show(ctx, covered);
            hold = !session.drawn;
        }
        session.drawn = session.dialog.is_some();
        let keep_open = self.runner.show_window(
            ctx,
            self.prefs.keep_dialog_open,
            session.question.is_some(),
            &mut hold,
        );
        if !hold && let Some(conflicts) = &mut session.conflicts {
            let result = conflicts.show(ctx);
            out.reload |= result.changed;
            if result.close {
                session.conflicts = None;
                // On to the commit dialog or the next step: the pull dialog goes.
                if result.commit || result.then.is_some() {
                    session.dialog = None;
                    out.open_commit = result.commit;
                    out.then = result.then;
                }
                ctx.request_repaint();
            }
        }
        let mut answer = None;
        if hold {
            ctx.request_repaint();
        } else if let Some(question) = &mut session.question {
            answer = ask(ctx, question, self.prefs.default_pull, session.data.bare);
        } else {
            self.runner.show_prompt(ctx);
        }

        if let Some(keep) = keep_open {
            self.set_keep_dialog_open(keep);
            self.close_if_done();
        }
        if !covered && !matches!(outcome, DialogOutcome::Open) {
            self.dialog_outcome(outcome, &mut out);
            ctx.request_repaint();
        }
        if let Some(answer) = answer {
            self.answered(answer, &mut out);
            ctx.request_repaint();
        }
        self.read_heads();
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
                    self.remember(|p| p.confirm_fetch_prune = false);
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
                        self.remember(|p| p.confirm_new_branch = false);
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
                    self.remember(|p| p.on_rejected = action);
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
            Some(Question::DeleteListed(mut plan)) => {
                // "No" goes back to the dialog, with the choices as they were.
                if yes {
                    plan.delete_answered = true;
                    self.advance_push(plan, out);
                }
            }
            Some(Question::DeleteUnmerged(plan)) => {
                if yes {
                    self.advance_delete(plan, out);
                }
            }
            Some(Question::Conflicts { .. }) => {
                if yes {
                    self.runner.close_window();
                    session.dialog = None;
                    out.resolve = true;
                }
            }
            Some(Question::PruneStale(remote)) if yes => self.start(Job::Prune(remote), out),
            Some(Question::PruneStale(_)) => {}
        }
    }
}

/// Draw `question`; `Some` once a button was clicked or it was closed.
fn ask(
    ctx: &Context,
    question: &mut Question,
    default_pull: PullAction,
    bare: bool,
) -> Option<Option<usize>> {
    const YES_NO: [(&str, bool); 2] = [("Yes", true), ("No", true)];
    const YES_NO_CANCEL: [(&str, bool); 3] = [("Yes", true), ("No", true), ("Cancel", true)];
    match question {
        Question::FetchPrune { plan, dont_ask } => dialogs::choose(
            ctx,
            &trf(
                "Prune remote branches from {0}",
                &[&if plan.all {
                    ALL_REMOTES.into()
                } else {
                    redact_passwords(&plan.source)
                }],
            ),
            tr(
                "Warning! The fetch with prune will remove all the remote-tracking references which \
             no longer exist on remotes. Do you want to proceed?",
            ),
            Icon::Warning,
            Some((tr("Don't ask me again"), dont_ask)),
            &YES_NO,
            0,
        ),
        Question::RebaseMerge(_) => dialogs::choose(
            ctx,
            tr("Rebase merge commit?"),
            tr("The current commit is a merge.\nAre you sure you want to rebase this merge?"),
            Icon::Warning,
            None,
            &YES_NO_CANCEL,
            1,
        ),
        Question::DetachedPull(_) => dialogs::choose(
            ctx,
            tr("Not on a branch"),
            tr("You cannot \"pull\" when git head detached.\n\nDo you want to continue?"),
            Icon::Warning,
            None,
            &[
                (tr("Checkout branch"), true),
                (tr("Continue"), true),
                (tr("Cancel"), true),
            ],
            0,
        ),
        Question::NoRemoteBranch(plan, local) => {
            let fetches = plan.fetches();
            let (verb, why) = if fetches {
                (tr("Fetch"), tr("Because this is not the current branch"))
            } else {
                (
                    tr("Pull"),
                    tr("Because this is not the default configured remote for your local branch"),
                )
            };
            let source = redact_passwords(&plan.source);
            let button = trf("{0} from {1}/{2}", &[&verb, &source, &local]);
            dialogs::choose(
                ctx,
                tr("Remote branch not specified"),
                &trf(
                    "You didn't specify a remote branch\n\nYou asked to {0} from the remote \
                     '{1}',\nbut did not specify a remote branch.\n{2},\nyou must specify a \
                     remote branch.",
                    &[&verb.to_lowercase(), &source, &why],
                ),
                Icon::Information,
                None,
                &[(button.as_str(), true), (tr("Cancel"), true)],
                0,
            )
        }
        Question::NewBranch { dont_ask, .. } => dialogs::choose(
            ctx,
            tr("Push"),
            tr(
                "The branch you are about to push seems to be a new branch for the remote.\nAre you \
             sure you want to push this branch?",
            ),
            Icon::Information,
            Some((tr("Don't ask me again"), dont_ask)),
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
                tr("Push"),
                &trf(
                    "The branch {0} does not have a tracking reference. Do you want to add a \
                     tracking reference to {1}?",
                    &[&local, &remote_branch],
                ),
                Icon::Information,
                None,
                &YES_NO_CANCEL,
                0,
            )
        }
        Question::ForceWithLease(_) => dialogs::choose(
            ctx,
            tr("Question"),
            tr(
                "Force push may overwrite changes since your last fetch. Do you want to use the \
             safer force with lease instead?",
            ),
            Icon::Warning,
            None,
            &YES_NO_CANCEL,
            0,
        ),
        Question::ForceTags(_) => dialogs::choose(
            ctx,
            tr("Question"),
            tr(
                "Force push replaces tags that already exist on the remote. Do you want to force \
             push?",
            ),
            Icon::Warning,
            None,
            &YES_NO,
            1,
        ),
        Question::Rejected { plan, dont_ask, .. } => {
            let default_pull = trf(
                "Pull with the default pull action ({0})",
                &[&match default_pull {
                    PullAction::Merge => "merge",
                    PullAction::Rebase => "rebase",
                    PullAction::Fetch | PullAction::FetchAll | PullAction::FetchPruneAll => "fetch",
                    PullAction::OpenDialog => "none",
                }],
            );
            dialogs::choose(
                ctx,
                &trf(
                    "Push was rejected from \"{0}\"",
                    &[&redact_passwords(&plan.destination)],
                ),
                if bare {
                    tr(
                        "The push was rejected because the tip of your current branch is behind its \
                     remote counterpart. A bare repository cannot pull; fetch the branch and \
                     update it before pushing again.",
                    )
                } else {
                    tr(
                        "Pull latest changes from remote repository\n\nThe push was rejected because \
                     the tip of your current branch is behind its remote counterpart. Merge the \
                     remote changes before pushing again.",
                    )
                },
                Icon::Warning,
                Some((tr("Don't show again"), dont_ask)),
                &[
                    (default_pull.as_str(), !bare),
                    (tr("Pull with rebase"), !bare),
                    (tr("Pull with merge"), !bare),
                    (tr("Force push with lease"), true),
                    (tr("Cancel"), true),
                ],
                if bare { 4 } else { 0 },
            )
        }
        Question::DeleteListed(plan) => {
            let PushWhat::Multiple(branches) = &plan.what else {
                return Some(None);
            };
            let names: Vec<&str> = branches
                .iter()
                .filter(|b| matches!(b, BranchPush::Delete { .. }))
                .map(BranchPush::destination)
                .collect();
            dialogs::choose(
                ctx,
                tr("Delete remote branches"),
                &trf(
                    "Delete these branches on {0}?\n\n{1}\n\nThis cannot be undone from this \
                     dialog. Deleting a branch can cause commits to be deleted too!",
                    &[&redact_passwords(&plan.destination), &names.join("\n")],
                ),
                Icon::Warning,
                None,
                &YES_NO,
                1,
            )
        }
        Question::DeleteUnmerged(_) => dialogs::choose(
            ctx,
            tr("Delete remote branches"),
            tr(
                "At least one remote branch is unmerged. Are you sure you want to delete it?\n\
             Deleting a branch can cause commits to be deleted too!",
            ),
            Icon::Warning,
            None,
            &YES_NO,
            1,
        ),
        Question::Conflicts { rebasing } => {
            let mut text = tr("There are unresolved merge conflicts. Solve them now?").to_owned();
            if *rebasing {
                text += tr(
                    "\n\nThe rebase is not finished: once the conflicts are solved it has \
                         to be continued.",
                );
            }
            dialogs::choose(
                ctx,
                tr("Merge conflicts"),
                &text,
                Icon::Warning,
                None,
                &YES_NO,
                0,
            )
        }
        Question::PruneStale(_) => dialogs::choose(
            ctx,
            tr("Pull was rejected"),
            tr(
                "Remote branch no longer exist\n\nDo you want to delete all stale remote-tracking \
             branches?",
            ),
            Icon::Information,
            None,
            &YES_NO,
            1,
        ),
    }
}
