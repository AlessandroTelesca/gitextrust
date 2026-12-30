//! Refs that share a short name: the name handed to git has to mean the ref it was made of.

use std::path::Path;

use gitext_git::{
    FetchOptions, FetchRemote, GitRunner, PullMode, PullOptions, RebaseOptions, RefFilter,
    RefNames, RefsSnapshot, RemoteContext, TagMode, WorktreeTarget, add_worktree, fetch, git_name,
    head_branch, pull, rebase, submodule_branches_containing,
};

use super::{Repo, git_in};

fn runner(path: &Path) -> GitRunner {
    super::staging::isolated(path).with_env("LC_ALL", "C")
}

/// A ref on a commit of its own.
fn ref_at_new_commit(r: &mut Repo, name: &str) {
    r.commit(name);
    r.git(&["update-ref", name, "HEAD"]);
    r.git(&["reset", "-q", "--soft", "HEAD~1"]);
}

/// Each ref with the name git is to be handed for it.
const NAMES: [(&str, &str); 14] = [
    ("refs/heads/alice/topic", "alice/topic"),
    ("refs/remotes/alice/topic", "remotes/alice/topic"),
    ("refs/heads/pair", "heads/pair"),
    ("refs/tags/pair", "tags/pair"),
    ("refs/remotes/o/v", "remotes/o/v"),
    ("refs/tags/o/v", "tags/o/v"),
    // A branch whose name is another ref's in full or with its kind.
    ("refs/heads/tags/deep", "heads/tags/deep"),
    ("refs/tags/deep", "deep"),
    ("refs/heads/stash", "heads/stash"),
    ("refs/tags/ORIG_HEAD", "tags/ORIG_HEAD"),
    ("refs/heads/remotes/o/w", "heads/remotes/o/w"),
    ("refs/remotes/o/w", "o/w"),
    ("refs/tags/v1", "v1"),
    ("refs/remotes/o/main", "o/main"),
];

#[test]
fn git_reads_each_name_as_its_ref() {
    let mut r = Repo::new();
    r.commit("base");
    for (full, _) in NAMES {
        ref_at_new_commit(&mut r, full);
    }
    ref_at_new_commit(&mut r, "refs/stash");
    let runner = runner(r.path());
    let refs = RefsSnapshot::load(&runner, &RefFilter::default()).unwrap();
    let names = RefNames::load(&runner).unwrap();
    for (full, name) in NAMES {
        let found = refs.refs.iter().find(|r| r.full_name == full).unwrap();
        assert_eq!(found.git_name(), name, "{full}");
        assert_eq!(names.git_name(full), name, "{full}");
        let read = format!("{name}^{{commit}}");
        assert_eq!(
            r.git(&["rev-parse", "--verify", "--quiet", &read]),
            r.git(&["rev-parse", full]),
            "git reads {name} as {full}"
        );
    }
    // Refs of other kinds keep their full names.
    assert_eq!(
        git_name("refs/notes/commits", |_| true),
        "refs/notes/commits"
    );
    // A name that reads as an object id.
    let hex = "1234567890123456789012345678901234567890";
    let full = format!("refs/heads/{hex}");
    assert_eq!(git_name(&full, |_| false), format!("heads/{hex}"));
}

#[test]
fn the_branch_of_head_is_named_as_a_branch() {
    let mut r = Repo::new();
    r.commit("base");
    r.git(&["tag", "main"]);
    assert_eq!(
        head_branch(&runner(r.path())).unwrap().as_deref(),
        Some("main")
    );
    r.git(&["checkout", "-q", "--detach"]);
    assert_eq!(head_branch(&runner(r.path())).unwrap(), None);
}

#[test]
fn rebasing_a_branch_written_with_its_kind_stays_on_it() {
    let mut r = Repo::new();
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "pair"]);
    r.commit("on the branch");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["tag", "pair", "main"]);
    r.commit("on main");
    let options = RebaseOptions {
        onto: "main".into(),
        branch: Some("heads/pair".into()),
        ..RebaseOptions::default()
    };
    let runner = runner(r.path());
    rebase(&runner, &options, None, &RemoteContext::default(), |_| {}).unwrap();
    assert_eq!(r.git(&["symbolic-ref", "HEAD"]), "refs/heads/pair");
    assert_eq!(r.git(&["log", "-1", "--format=%s", "HEAD~1"]), "on main");
}

#[test]
fn a_remote_branch_is_fetched_beside_a_tag_of_its_name() {
    let origin = tempfile::tempdir().unwrap();
    git_in(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    let mut r = Repo::new();
    r.commit("base");
    r.git(&["remote", "add", "origin", origin.path().to_str().unwrap()]);
    r.git(&["tag", "x"]);
    r.git(&["checkout", "-q", "-b", "x"]);
    r.commit("on the branch");
    let branch = r.git(&["rev-parse", "HEAD"]);
    r.git(&["push", "-q", "origin", "refs/heads/x", "refs/tags/x"]);
    r.git(&["checkout", "-q", "main"]);
    r.git(&["branch", "-q", "-D", "x"]);
    r.git(&["fetch", "-q", "origin"]);
    let runner = runner(r.path());
    let context = RemoteContext::default();

    let options = FetchOptions {
        remote: FetchRemote::Named("origin".into()),
        prune: false,
        prune_tags: false,
        tags: TagMode::None,
        refspec: Some("+x:refs/heads/fetched".into()),
    };
    let done = fetch(&runner, &options, &context, |_| {}).unwrap();
    assert!(done.success(), "{}", done.output_log);
    assert_eq!(r.git(&["rev-parse", "refs/heads/fetched"]), branch);

    let options = PullOptions {
        remote: "origin".into(),
        branch: Some("x".into()),
        mode: PullMode::FastForwardOnly,
        ..PullOptions::default()
    };
    let done = pull(&runner, &options, &context, |_| {}).unwrap();
    assert!(done.success(), "{}", done.output_log);
    assert_eq!(r.git(&["rev-parse", "HEAD"]), branch);
}

#[test]
fn the_branches_of_a_submodule_are_told_apart() {
    let outer = Repo::new();
    let inner = outer.path().join("sub");
    std::fs::create_dir(&inner).unwrap();
    git_in(&inner, &["init", "-q", "-b", "main"]);
    git_in(&inner, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git_in(&inner, &["branch", "alice/topic"]);
    git_in(&inner, &["update-ref", "refs/remotes/alice/topic", "HEAD"]);
    let head = git_in(&inner, &["rev-parse", "HEAD"]).parse().unwrap();
    let branches =
        submodule_branches_containing(&runner(outer.path()), Path::new("sub"), &[head]).unwrap();
    assert_eq!(branches, ["alice/topic", "main", "remotes/alice/topic"]);
}

#[test]
fn a_work_tree_of_a_branch_is_on_it_beside_a_tag_of_its_name() {
    let mut r = Repo::new();
    r.commit("base");
    r.git(&["tag", "pair"]);
    r.git(&["checkout", "-q", "-b", "pair"]);
    r.commit("on the branch");
    let branch = r.git(&["rev-parse", "HEAD"]);
    r.git(&["checkout", "-q", "main"]);
    let beside = tempfile::tempdir().unwrap();
    let dir = beside.path().join("tree");
    let target = WorktreeTarget::Branch("pair".into());
    add_worktree(&runner(r.path()), &dir, &target).unwrap();
    assert_eq!(git_in(&dir, &["symbolic-ref", "HEAD"]), "refs/heads/pair");
    assert_eq!(git_in(&dir, &["rev-parse", "HEAD"]), branch);
}
