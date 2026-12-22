//! Listing remotes, fetching, pulling and pushing against local bare repositories.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gitext_git::{
    CancelToken, FetchOptions, FetchRemote, ForceMode, GitError, GitRunner, ProgressEvent,
    PullMode, PullOptions, PushOptions, PushResult, PushStatus, RejectReason, RemoteContext,
    RemoteResult, TagMode, ahead_behind, delete_remote_branch, fetch, list_branches, list_remotes,
    pull, push,
};

use super::{Repo, git_in};

/// A bare `origin`, a clone `local` to run the operations in, and a clone `other` that stands
/// for somebody else pushing.
struct Setup {
    origin: tempfile::TempDir,
    local: Repo,
    other: Repo,
}

fn file_url(dir: &Path) -> String {
    format!("file://{}", dir.display())
}

fn clone(origin: &Path, clock: i64) -> Repo {
    let dir = tempfile::tempdir().unwrap();
    git_in(dir.path(), &["clone", "-q", &file_url(origin), "."]);
    Repo { dir, clock }
}

fn add_commit(r: &mut Repo, name: &str, content: &str) {
    write(r, name, content);
    r.git(&["add", "--", name]);
    r.commit(&format!("add {name}"));
}

fn write(r: &Repo, name: &str, content: &str) {
    std::fs::write(r.path().join(name), content).unwrap();
}

impl Setup {
    fn new() -> Setup {
        let origin = tempfile::tempdir().unwrap();
        git_in(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
        let mut seed = clone(origin.path(), 1_600_000_000);
        add_commit(&mut seed, "base", "base\n");
        seed.git(&["push", "-q", "origin", "HEAD:refs/heads/main"]);
        Setup {
            local: clone(origin.path(), 1_600_100_000),
            other: clone(origin.path(), 1_600_200_000),
            origin,
        }
    }

    fn origin_git(&self, args: &[&str]) -> String {
        git_in(self.origin.path(), args)
    }

    /// `other` commits a file and pushes its branch.
    fn other_pushes(&mut self, name: &str) {
        add_commit(&mut self.other, name, name);
        self.other.git(&["push", "-q", "origin", "HEAD"]);
    }

    fn runner(&self) -> GitRunner {
        runner(self.local.path())
    }
}

fn runner(path: &Path) -> GitRunner {
    super::staging::isolated(path).with_env("LC_ALL", "C")
}

fn exists(r: &Repo, name: &str) -> bool {
    !r.git(&["for-each-ref", name]).is_empty()
}

fn rev(r: &Repo, name: &str) -> String {
    r.git(&["rev-parse", name])
}

fn config(r: &Repo, key: &str) -> String {
    r.git(&["config", "--default", "", "--get", key])
}

fn fetch_ok(s: &Setup, options: &FetchOptions) -> RemoteResult {
    let result = fetch(&s.runner(), options, &RemoteContext::default(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
    result
}

fn origin_fetch(prune: bool, tags: TagMode) -> FetchOptions {
    FetchOptions {
        remote: FetchRemote::Named("origin".into()),
        prune,
        tags,
        refspec: None,
    }
}

fn pulling(mode: PullMode) -> PullOptions {
    PullOptions {
        remote: "origin".into(),
        mode,
        ..PullOptions::default()
    }
}

fn do_pull(s: &Setup, options: &PullOptions) -> RemoteResult {
    pull(&s.runner(), options, &RemoteContext::default(), |_| {}).unwrap()
}

fn pushing(refspecs: &[(&str, &str)]) -> PushOptions {
    PushOptions {
        remote: "origin".into(),
        refspecs: refspecs
            .iter()
            .map(|&(a, b)| (a.to_owned(), b.to_owned()))
            .collect(),
        ..PushOptions::default()
    }
}

fn do_push(s: &Setup, options: &PushOptions) -> PushResult {
    push(&s.runner(), options, &RemoteContext::default(), |_| {}).unwrap()
}

fn statuses(result: &PushResult) -> Vec<(&str, PushStatus)> {
    result
        .refs
        .iter()
        .map(|r| (r.remote.as_str(), r.status))
        .collect()
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn remotes_with_their_urls() {
    let s = Setup::new();
    let origin = file_url(s.origin.path());
    s.local
        .git(&["remote", "add", "backup/one", "/nowhere/a b.git"]);
    s.local
        .git(&["config", "remote.backup/one.pushurl", "/nowhere/push.git"]);
    let remotes = list_remotes(&s.runner()).unwrap();
    let seen: Vec<(&str, &str, &str)> = remotes
        .iter()
        .map(|r| (r.name.as_str(), r.fetch_url.as_str(), r.push_url.as_str()))
        .collect();
    assert_eq!(
        seen,
        [
            ("backup/one", "/nowhere/a b.git", "/nowhere/push.git"),
            ("origin", origin.as_str(), origin.as_str()),
        ]
    );
}

#[test]
fn fetch_brings_new_commits_and_reports_progress() {
    let mut s = Setup::new();
    s.other_pushes("one");
    let mut events = Vec::new();
    let result = fetch(
        &s.runner(),
        &FetchOptions::default(),
        &RemoteContext::default(),
        |e| events.push(e),
    )
    .unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(rev(&s.local, "origin/main"), rev(&s.other, "HEAD"));
    assert!(
        events.iter().any(|e| matches!(
            e,
            ProgressEvent::Phase { name, percent: Some(100), done, total }
                if name.ends_with("objects") && done == total && done.is_some()
        )),
        "{events:?}"
    );
    // The log is what arrived as lines.
    let lines: Vec<&str> = events
        .iter()
        .filter_map(|e| match e {
            ProgressEvent::Line(l) => Some(l.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(result.output_log.lines().collect::<Vec<_>>(), lines);
    assert!(result.output_log.contains("-> origin/main"), "{lines:?}");
}

#[test]
fn fetch_all_reads_every_remote() {
    let mut s = Setup::new();
    let second = tempfile::tempdir().unwrap();
    git_in(second.path(), &["init", "-q", "--bare", "-b", "main"]);
    s.local
        .git(&["remote", "add", "second", &file_url(second.path())]);
    s.local
        .git(&["push", "-q", "second", "HEAD:refs/heads/there"]);
    s.local
        .git(&["update-ref", "-d", "refs/remotes/second/there"]);
    s.other_pushes("one");

    fetch_ok(&s, &FetchOptions::default());
    assert_eq!(rev(&s.local, "origin/main"), rev(&s.other, "HEAD"));
    assert!(exists(&s.local, "refs/remotes/second/there"));
}

#[test]
fn prune_removes_deleted_remote_branches() {
    let s = Setup::new();
    s.origin_git(&["branch", "doomed", "main"]);
    fetch_ok(&s, &origin_fetch(false, TagMode::Default));
    assert!(exists(&s.local, "refs/remotes/origin/doomed"));
    s.origin_git(&["branch", "-D", "doomed"]);

    fetch_ok(&s, &origin_fetch(false, TagMode::Default));
    assert!(exists(&s.local, "refs/remotes/origin/doomed"));
    fetch_ok(&s, &origin_fetch(true, TagMode::Default));
    assert!(!exists(&s.local, "refs/remotes/origin/doomed"));
}

#[test]
fn tag_modes() {
    let mut s = Setup::new();
    // A tag on a commit that is on no branch: only `--tags` fetches it.
    add_commit(&mut s.other, "loose", "loose");
    s.other.git(&["tag", "loose"]);
    s.other.git(&["push", "-q", "origin", "refs/tags/loose"]);
    s.origin_git(&["tag", "onmain", "main"]);

    fetch_ok(&s, &origin_fetch(false, TagMode::None));
    assert!(!exists(&s.local, "refs/tags/onmain"));
    s.other.git(&["reset", "-q", "--hard", "origin/main"]);
    s.other_pushes("next");
    s.origin_git(&["tag", "next", "main"]);
    fetch_ok(&s, &origin_fetch(false, TagMode::Default));
    assert!(exists(&s.local, "refs/tags/next"));
    assert!(!exists(&s.local, "refs/tags/loose"));
    fetch_ok(&s, &origin_fetch(false, TagMode::All));
    assert!(exists(&s.local, "refs/tags/loose"));
}

#[test]
fn fetch_of_one_refspec() {
    let s = Setup::new();
    s.origin_git(&["branch", "topic", "main"]);
    let options = FetchOptions {
        refspec: Some("+topic:refs/heads/copy".into()),
        ..origin_fetch(false, TagMode::Default)
    };
    fetch_ok(&s, &options);
    assert_eq!(rev(&s.local, "copy"), rev(&s.local, "HEAD"));
}

#[test]
fn failed_fetch_keeps_the_message() {
    let s = Setup::new();
    s.local.git(&["remote", "add", "gone", "/nowhere/at/all"]);
    let options = FetchOptions {
        remote: FetchRemote::Named("gone".into()),
        ..FetchOptions::default()
    };
    let result = fetch(&s.runner(), &options, &RemoteContext::default(), |_| {}).unwrap();
    assert!(!result.success());
    assert!(
        result
            .output_log
            .contains("does not appear to be a git repository"),
        "{}",
        result.output_log
    );
}

#[test]
fn ahead_and_behind_after_a_fetch() {
    let mut s = Setup::new();
    s.other_pushes("theirs");
    add_commit(&mut s.local, "mine", "mine");
    add_commit(&mut s.local, "more", "more");
    let count = || ahead_behind(&s.runner(), "main", "origin/main").unwrap();
    assert_eq!(count(), (2, 0));
    fetch_ok(&s, &FetchOptions::default());
    assert_eq!(count(), (2, 1));
    let main = list_branches(&s.runner()).unwrap().remove(0);
    assert_eq!(main.ahead_behind, Some((2, 1)));
    assert!(ahead_behind(&s.runner(), "main", "origin/nothing").is_err());
}

#[test]
fn pull_fast_forwards() {
    for mode in [PullMode::Merge, PullMode::Rebase, PullMode::FastForwardOnly] {
        let mut s = Setup::new();
        s.other_pushes("theirs");
        let result = do_pull(&s, &pulling(mode));
        assert!(result.success(), "{mode:?}: {}", result.output_log);
        assert_eq!(rev(&s.local, "HEAD"), rev(&s.other, "HEAD"), "{mode:?}");
    }
}

fn diverged() -> Setup {
    let mut s = Setup::new();
    s.other_pushes("theirs");
    add_commit(&mut s.local, "mine", "mine");
    // The choice in the dialog wins over the configuration.
    s.local.git(&["config", "pull.ff", "only"]);
    s
}

fn parents(r: &Repo) -> usize {
    r.git(&["log", "-1", "--format=%P"]).split(' ').count()
}

#[test]
fn pull_merge_makes_a_merge_commit_when_diverged() {
    let s = diverged();
    s.local.git(&["config", "pull.rebase", "true"]);
    let result = do_pull(&s, &pulling(PullMode::Merge));
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(parents(&s.local), 2);
    assert_eq!(rev(&s.local, "HEAD^2"), rev(&s.other, "HEAD"));
}

#[test]
fn pull_rebase_replays_local_commits() {
    let s = diverged();
    let mut options = pulling(PullMode::Rebase);
    options.branch = Some("main".into());
    let result = do_pull(&s, &options);
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(parents(&s.local), 1);
    assert_eq!(rev(&s.local, "HEAD^"), rev(&s.other, "HEAD"));
    assert_eq!(s.local.git(&["log", "-1", "--format=%s"]), "add mine");
}

#[test]
fn pull_ff_only_refuses_when_diverged() {
    let s = diverged();
    s.local.git(&["config", "pull.rebase", "true"]);
    let before = rev(&s.local, "HEAD");
    let result = do_pull(&s, &pulling(PullMode::FastForwardOnly));
    assert!(!result.success());
    assert!(
        result.output_log.contains("Not possible to fast-forward"),
        "{}",
        result.output_log
    );
    assert_eq!(rev(&s.local, "HEAD"), before);
}

#[test]
fn pull_fetch_only_leaves_the_branch() {
    let mut s = Setup::new();
    let before = rev(&s.local, "HEAD");
    s.other_pushes("theirs");
    let mut options = pulling(PullMode::FetchOnly);
    options.branch = Some("main".into());
    assert!(do_pull(&s, &options).success());
    assert_eq!(rev(&s.local, "HEAD"), before);
    assert_eq!(rev(&s.local, "origin/main"), rev(&s.other, "HEAD"));
}

#[test]
fn pull_autostash_keeps_local_changes() {
    for mode in [PullMode::Merge, PullMode::Rebase] {
        let mut s = diverged();
        write(&s.local, "base", "changed\n");
        s.other_pushes("again");
        let mut options = pulling(mode);
        if mode == PullMode::Rebase {
            // Without the option git refuses.
            let result = do_pull(&s, &options);
            assert!(!result.success(), "{}", result.output_log);
            assert!(result.output_log.contains("unstaged changes"));
        }
        options.autostash = true;
        let result = do_pull(&s, &options);
        assert!(result.success(), "{mode:?}: {}", result.output_log);
        let content = std::fs::read_to_string(s.local.path().join("base")).unwrap();
        assert_eq!(content, "changed\n");
        assert!(s.local.path().join("again").exists());
        assert_eq!(s.local.git(&["stash", "list"]), "");
    }
}

#[test]
fn pull_of_a_removed_upstream_branch_is_recognised() {
    let s = Setup::new();
    s.local.git(&["checkout", "-q", "-b", "topic"]);
    s.local.git(&["push", "-q", "-u", "origin", "topic"]);
    s.origin_git(&["branch", "-D", "topic"]);
    let result = do_pull(&s, &pulling(PullMode::Merge));
    assert!(!result.success());
    assert!(result.upstream_was_removed(), "{}", result.output_log);
}

#[test]
fn push_of_a_new_branch_sets_the_upstream() {
    let mut s = Setup::new();
    s.local.git(&["checkout", "-q", "-b", "feature"]);
    add_commit(&mut s.local, "f", "f");
    let mut options = pushing(&[("feature", "feature")]);
    options.set_upstream = true;
    let mut events = Vec::new();
    let result = push(&s.runner(), &options, &RemoteContext::default(), |e| {
        events.push(e)
    })
    .unwrap();
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(statuses(&result), [("refs/heads/feature", PushStatus::New)]);
    assert_eq!(result.refs[0].local.as_deref(), Some("refs/heads/feature"));
    assert_eq!(config(&s.local, "branch.feature.remote"), "origin");
    assert_eq!(
        config(&s.local, "branch.feature.merge"),
        "refs/heads/feature"
    );
    assert_eq!(
        s.origin_git(&["rev-parse", "feature"]),
        rev(&s.local, "HEAD")
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            ProgressEvent::Phase { name, percent: Some(100), .. } if name == "Writing objects"
        )),
        "{events:?}"
    );

    let again = do_push(&s, &options);
    assert_eq!(
        statuses(&again),
        [("refs/heads/feature", PushStatus::UpToDate)]
    );
}

#[test]
fn rejected_push_and_force_with_lease() {
    let mut s = Setup::new();
    s.other_pushes("theirs");
    add_commit(&mut s.local, "mine", "mine");
    let mut options = pushing(&[("main", "main")]);
    let rejected = |result: &PushResult, reason| {
        assert!(!result.success(), "{}", result.result.output_log);
        assert_eq!(
            statuses(result),
            [("refs/heads/main", PushStatus::Rejected(reason))],
            "{}",
            result.result.output_log
        );
        assert_eq!(result.rejected().count(), 1);
    };

    let result = do_push(&s, &options);
    rejected(&result, RejectReason::FetchFirst);
    assert!(result.is_non_fast_forward());
    fetch_ok(&s, &FetchOptions::default());
    let result = do_push(&s, &options);
    rejected(&result, RejectReason::NonFastForward);
    assert!(result.is_non_fast_forward());
    assert_eq!(result.refs[0].summary, "[rejected]");

    // The remote moved after our fetch: the lease does not hold.
    s.other_pushes("sneaked");
    options.force = ForceMode::WithLease;
    let result = do_push(&s, &options);
    rejected(&result, RejectReason::StaleInfo);
    assert!(!result.is_non_fast_forward());
    assert_eq!(s.origin_git(&["rev-parse", "main"]), rev(&s.other, "HEAD"));

    // Now it does.
    fetch_ok(&s, &FetchOptions::default());
    let result = do_push(&s, &options);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(statuses(&result), [("refs/heads/main", PushStatus::Forced)]);
    assert_eq!(s.origin_git(&["rev-parse", "main"]), rev(&s.local, "HEAD"));
}

#[test]
fn forced_push_and_rejection_by_a_hook() {
    let mut s = Setup::new();
    s.other_pushes("theirs");
    let mut options = pushing(&[("main", "main")]);
    options.force = ForceMode::Force;
    let result = do_push(&s, &options);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(statuses(&result), [("refs/heads/main", PushStatus::Forced)]);

    script(
        &s.origin.path().join("hooks"),
        "pre-receive",
        "echo 'no thanks'; exit 1",
    );
    add_commit(&mut s.local, "mine", "mine");
    let result = do_push(&s, &options);
    assert!(!result.success());
    assert_eq!(
        statuses(&result),
        [(
            "refs/heads/main",
            PushStatus::Rejected(RejectReason::Remote)
        )]
    );
    assert_eq!(
        result.refs[0].reason.as_deref(),
        Some("pre-receive hook declined")
    );
    assert!(result.result.output_log.contains("remote: no thanks"));
}

#[test]
fn push_of_tags() {
    let mut s = Setup::new();
    s.local.git(&["tag", "v1"]);
    s.local.git(&["tag", "-a", "-m", "two", "v2"]);
    let one = pushing(&[("refs/tags/v1", "refs/tags/v1")]);
    let result = do_push(&s, &one);
    assert_eq!(statuses(&result), [("refs/tags/v1", PushStatus::New)]);
    assert_eq!(s.origin_git(&["tag"]), "v1");

    let mut all = pushing(&[]);
    all.tags = true;
    let result = do_push(&s, &all);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(s.origin_git(&["tag"]), "v1\nv2");

    add_commit(&mut s.local, "x", "x");
    s.local.git(&["tag", "-f", "v1"]);
    let result = do_push(&s, &one);
    assert_eq!(
        statuses(&result),
        [(
            "refs/tags/v1",
            PushStatus::Rejected(RejectReason::AlreadyExists)
        )]
    );
}

#[test]
fn push_of_all_branches() {
    let s = Setup::new();
    s.local.git(&["branch", "a"]);
    s.local.git(&["branch", "b"]);
    let mut options = pushing(&[]);
    options.all = true;
    let result = do_push(&s, &options);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(
        s.origin_git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]),
        "a\nb\nmain"
    );
}

#[test]
fn delete_of_a_remote_branch() {
    let s = Setup::new();
    s.local.git(&["push", "-q", "origin", "main:topic/x"]);
    assert!(exists(&s.local, "refs/remotes/origin/topic/x"));
    let delete = || {
        delete_remote_branch(
            &s.runner(),
            "origin",
            "topic/x",
            &RemoteContext::default(),
            |_| {},
        )
        .unwrap()
    };
    let result = delete();
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(
        statuses(&result),
        [("refs/heads/topic/x", PushStatus::Deleted)]
    );
    assert_eq!(result.refs[0].local, None);
    assert!(!exists(&s.local, "refs/remotes/origin/topic/x"));
    assert_eq!(s.origin_git(&["for-each-ref", "refs/heads/topic"]), "");

    // A full ref that is already gone is not an error to git; the server only warns.
    let result = delete();
    assert!(result.success());
    assert!(
        result.result.output_log.contains("non-existent ref"),
        "{}",
        result.result.output_log
    );
}

#[test]
fn options_in_place_of_names_are_refused() {
    let s = Setup::new();
    let options = FetchOptions {
        remote: FetchRemote::Named("--upload-pack=touch x".into()),
        ..FetchOptions::default()
    };
    let error = fetch(&s.runner(), &options, &RemoteContext::default(), |_| {});
    assert!(matches!(error, Err(GitError::Io(_))), "{error:?}");
}

/// `true` while the process runs (a zombie is over).
fn running(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cancel_kills_git_and_what_it_started() {
    // The second round ignores SIGTERM and has to be killed.
    for trap in ["", "trap '' TERM"] {
        let s = Setup::new();
        let dir = tempfile::tempdir().unwrap();
        let pids = dir.path().join("pids");
        let upload_pack = script(
            dir.path(),
            "slow-upload-pack",
            &format!(
                "{trap}\nsleep 60 &\necho \"$$ $!\" > {0}.tmp\nmv {0}.tmp {0}\nwait",
                pids.display()
            ),
        );
        s.local.git(&[
            "config",
            "remote.origin.uploadpack",
            upload_pack.to_str().unwrap(),
        ]);

        let context = RemoteContext::default();
        let token: CancelToken = context.cancel.clone();
        let watched = pids.clone();
        let canceller = std::thread::spawn(move || {
            wait_for("upload-pack", || watched.exists());
            token.cancel();
            Instant::now()
        });
        let result = fetch(&s.runner(), &FetchOptions::default(), &context, |_| {});
        let cancelled_at = canceller.join().unwrap();
        assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
        assert!(cancelled_at.elapsed() < Duration::from_secs(10));

        let pids = std::fs::read_to_string(&pids).unwrap();
        for pid in pids.split_whitespace() {
            wait_for("the process to die", || !running(pid));
        }
    }
}

#[test]
fn cancelled_before_the_start() {
    let s = Setup::new();
    let context = RemoteContext::default();
    context.cancel.cancel();
    let result = fetch(&s.runner(), &FetchOptions::default(), &context, |_| {});
    assert!(matches!(result, Err(GitError::Cancelled)));
}

/// Something git started may outlive it and keep its output open (an ssh connection master).
#[test]
fn a_lingering_child_does_not_hang_the_operation() {
    let mut s = Setup::new();
    let pid = s.local.path().join(".git/lingering");
    script(
        &s.local.path().join(".git/hooks"),
        "pre-push",
        &format!(
            "sleep 60 >&2 &\necho $! > {}\necho from the hook >&2",
            pid.display()
        ),
    );
    add_commit(&mut s.local, "x", "x");
    let start = Instant::now();
    let result = do_push(&s, &pushing(&[("main", "main")]));
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(result.success(), "{}", result.result.output_log);
    assert!(result.result.output_log.contains("from the hook"));
    let pid = std::fs::read_to_string(pid).unwrap();
    // It was not our business to kill it; clean up.
    assert!(running(pid.trim()));
    assert!(
        std::process::Command::new("kill")
            .arg(pid.trim())
            .status()
            .unwrap()
            .success()
    );
}
