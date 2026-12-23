//! Listing, creating, checking out, deleting and renaming branches.

use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use gitext_git::{
    BranchInfo, CheckoutResult, CheckoutTarget, GitError, GitRunner, LocalChanges, ObjectId,
    Orphan, checkout, create_branch, delete_branches, is_merged, list_branches, merge_base,
    normalise_branch_name, remote_checkout_names, rename_branch, stash_pop, validate_branch_name,
    validate_rename,
};

use super::{Repo, git_in};

fn runner(r: &Repo) -> GitRunner {
    super::staging::isolated(r.path()).with_env("LC_ALL", "C")
}

fn write(r: &Repo, name: &str, content: &str) {
    std::fs::write(r.path().join(name), content).unwrap();
}

fn read(r: &Repo, name: &str) -> String {
    std::fs::read_to_string(r.path().join(name)).unwrap()
}

fn add_commit(r: &mut Repo, name: &str, content: &str) -> ObjectId {
    write(r, name, content);
    r.git(&["add", "--", name]);
    r.commit(&format!("add {name}"))
}

/// A bare repository added as remote `name`.
fn remote(r: &Repo, name: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git_in(dir.path(), &["init", "-q", "--bare", "-b", "main"]);
    r.git(&["remote", "add", name, dir.path().to_str().unwrap()]);
    dir
}

fn names(r: &Repo) -> Vec<String> {
    list_branches(&runner(r))
        .unwrap()
        .into_iter()
        .map(|b| b.name)
        .collect()
}

fn branch(r: &Repo, name: &str) -> BranchInfo {
    list_branches(&runner(r))
        .unwrap()
        .into_iter()
        .find(|b| b.name == name)
        .unwrap_or_else(|| panic!("no branch {name}"))
}

/// The checked-out branch; `HEAD` when detached.
fn current(r: &Repo) -> String {
    r.git(&["rev-parse", "--abbrev-ref", "HEAD"])
}

fn config(r: &Repo, key: &str) -> String {
    r.git(&["config", "--default", "", "--get", key])
}

fn local(name: &str) -> CheckoutTarget {
    CheckoutTarget::Local(name.to_owned())
}

fn tracking(remote_branch: &str, new_local: Option<&str>) -> CheckoutTarget {
    CheckoutTarget::Remote {
        remote_branch: remote_branch.to_owned(),
        new_local: new_local.map(str::to_owned),
        reset: false,
        track: true,
    }
}

fn switch(r: &Repo, target: &CheckoutTarget, changes: LocalChanges) -> CheckoutResult {
    checkout(&runner(r), target, changes, false).unwrap()
}

fn git_message<T: std::fmt::Debug>(result: gitext_git::Result<T>) -> String {
    match result {
        Err(GitError::Failed { stderr, .. }) => stderr,
        other => panic!("expected git to fail, got {other:?}"),
    }
}

fn rejected<T: std::fmt::Debug>(result: gitext_git::Result<T>) -> String {
    match result {
        Err(GitError::Io(e)) if e.kind() == ErrorKind::InvalidInput => e.to_string(),
        other => panic!("expected InvalidInput, got {other:?}"),
    }
}

/// `main` with file `f`; `other` changes its first line.
fn diverging() -> Repo {
    let mut r = Repo::new();
    add_commit(&mut r, "f", "a\n1\n2\n3\n4\n5\nz\n");
    r.git(&["checkout", "-q", "-b", "other"]);
    add_commit(&mut r, "f", "other\n1\n2\n3\n4\n5\nz\n");
    r.git(&["checkout", "-q", "main"]);
    r
}

#[test]
fn lists_local_and_remote_branches_with_upstream_and_counts() {
    let mut r = Repo::new();
    let _origin = remote(&r, "origin");
    let _fork = remote(&r, "my/fork");
    let base = r.commit("base");
    r.git(&["branch", "synced"]);
    r.git(&["branch", "gone"]);
    r.commit("remote one");
    r.commit("remote two");
    r.git(&["push", "-q", "-u", "origin", "main", "synced", "gone"]);
    r.git(&["push", "-q", "my/fork", "synced:topic/x"]);
    r.git(&["remote", "set-head", "origin", "main"]);
    r.git(&["reset", "-q", "--hard", &base.to_hex()]);
    let mine = r.commit("local one\nwrapped subject\n\nbody");
    r.git(&["branch", "alone"]);
    // Its remote-tracking ref disappears.
    r.git(&["update-ref", "-d", "refs/remotes/origin/gone"]);
    // Names that make git's short forms ambiguous.
    r.git(&["tag", "main"]);

    assert_eq!(
        names(&r),
        [
            "alone",
            "gone",
            "main",
            "synced",
            "my/fork/topic/x",
            "origin/main",
            "origin/synced"
        ]
    );
    let main = branch(&r, "main");
    assert_eq!(main.full_ref, "refs/heads/main");
    assert!(main.is_head && !main.is_remote);
    assert_eq!(main.remote, None);
    assert_eq!(main.target, mine);
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert_eq!(main.ahead_behind, Some((1, 2)));
    assert_eq!(main.subject, "local one wrapped subject");

    let synced = branch(&r, "synced");
    assert!(!synced.is_head);
    assert_eq!(synced.ahead_behind, Some((0, 0)));
    assert_eq!(synced.target, base);
    let gone = branch(&r, "gone");
    assert_eq!(gone.upstream.as_deref(), Some("origin/gone"));
    assert_eq!(gone.ahead_behind, None);
    let alone = branch(&r, "alone");
    assert_eq!((alone.upstream, alone.ahead_behind), (None, None));

    let remote_main = branch(&r, "origin/main");
    assert_eq!(remote_main.full_ref, "refs/remotes/origin/main");
    assert!(remote_main.is_remote && !remote_main.is_head);
    assert_eq!(remote_main.remote.as_deref(), Some("origin"));
    assert_eq!(
        (remote_main.upstream, remote_main.ahead_behind),
        (None, None)
    );
    assert_eq!(
        branch(&r, "my/fork/topic/x").remote.as_deref(),
        Some("my/fork")
    );
}

#[test]
fn lists_with_a_detached_head_and_on_an_unborn_branch() {
    let mut r = Repo::new();
    assert_eq!(list_branches(&runner(&r)).unwrap(), []);
    let first = r.commit("one");
    r.git(&["checkout", "-q", "--detach"]);
    let list = list_branches(&runner(&r)).unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].is_head);
    assert_eq!(list[0].target, first);

    r.git(&["checkout", "-q", "--orphan", "new"]);
    assert_eq!(names(&r), ["main"]);
    assert!(!branch(&r, "main").is_head);
}

#[test]
fn validates_names() {
    let mut r = Repo::new();
    r.commit("one");
    r.git(&["branch", "taken"]);
    let check = |name: &str| validate_branch_name(&runner(&r), name);
    assert_eq!(check("  feature/x  ").unwrap(), "feature/x");
    for bad in ["a b", "a..b", "-x", "HEAD", "x.lock", "x/", "a~1", "a:b"] {
        let reason = check(bad).unwrap_err();
        assert!(reason.contains("is not valid branch name"), "{reason}");
    }
    assert_eq!(check("   ").unwrap_err(), "Enter branch name.");
    assert!(check("taken").unwrap_err().contains("already exists"));

    // What the normaliser repairs passes git.
    for name in ["a b..c?.lock", ".x//y/.", "@{a}\\", "@", "t.lock/"] {
        let repaired = normalise_branch_name(name, Some('_'));
        assert_eq!(check(&repaired).as_deref(), Ok(repaired.as_str()), "{name}");
    }
}

#[test]
fn creates_branches_from_a_revision_with_and_without_checkout() {
    let mut r = Repo::new();
    let _origin = remote(&r, "origin");
    let first = add_commit(&mut r, "f", "1\n");
    r.git(&["tag", "-a", "-m", "tagged", "v1"]);
    let second = add_commit(&mut r, "f", "2\n");
    r.git(&["push", "-q", "origin", "main"]);
    let git = runner(&r);

    create_branch(&git, "at-head", "", false, Orphan::No).unwrap();
    create_branch(&git, " at-tag ", "v1", false, Orphan::No).unwrap();
    assert_eq!(current(&r), "main");
    assert_eq!(branch(&r, "at-head").target, second);
    assert_eq!(branch(&r, "at-tag").target, first);

    create_branch(&git, "at-hash", &first.to_hex(), true, Orphan::No).unwrap();
    assert_eq!(current(&r), "at-hash");
    assert_eq!(read(&r, "f"), "1\n");

    // As in GE git gets a commit id, so there is no upstream.
    create_branch(&git, "from-remote", "origin/main", false, Orphan::No).unwrap();
    assert_eq!(branch(&r, "from-remote").upstream, None);

    let before = names(&r);
    let reason = rejected(create_branch(&git, "a..b", "", true, Orphan::No));
    assert!(reason.contains("is not valid branch name"), "{reason}");
    let reason = rejected(create_branch(&git, "-f", "", true, Orphan::No));
    assert!(reason.contains("is not valid branch name"), "{reason}");
    for checkout in [false, true] {
        let message = git_message(create_branch(&git, "main", "v1", checkout, Orphan::No));
        assert!(message.contains("already exists"), "{message}");
    }
    let reason = rejected(create_branch(&git, "x", "nowhere", true, Orphan::No));
    assert!(reason.contains("does not name a commit"), "{reason}");
    assert_eq!(names(&r), before);
    assert_eq!(current(&r), "at-hash");
}

#[test]
fn creates_orphan_branches() {
    let mut r = Repo::new();
    create_branch(&runner(&r), "unborn", "", true, Orphan::ClearFiles).unwrap();
    assert_eq!(current_unborn(&r), "refs/heads/unborn");
    add_commit(&mut r, "f", "1\n");
    write(&r, "untracked", "u\n");

    // Always checked out.
    create_branch(&runner(&r), "kept", "", false, Orphan::KeepFiles).unwrap();
    assert_eq!(current_unborn(&r), "refs/heads/kept");
    assert_eq!(r.git(&["diff", "--cached", "--name-only"]), "f");
    r.commit("root");
    assert_eq!(r.git(&["rev-list", "--count", "HEAD"]), "1");

    // A clean tree is emptied; untracked files stay.
    create_branch(&runner(&r), "cleared", "", false, Orphan::ClearFiles).unwrap();
    assert_eq!(current_unborn(&r), "refs/heads/cleared");
    assert!(!r.path().join("f").exists());
    assert_eq!(r.git(&["ls-files"]), "");
    assert_eq!(read(&r, "untracked"), "u\n");
}

#[test]
fn clearing_an_orphan_refuses_to_drop_changes() {
    for staged in [false, true] {
        let mut r = Repo::new();
        add_commit(&mut r, "f", "1\n");
        let head = r.git(&["rev-parse", "HEAD"]);
        write(&r, "f", "mine\n");
        if staged {
            r.git(&["add", "f"]);
        }
        let status = r.git(&["status", "--porcelain"]);

        for start in ["", "HEAD"] {
            let result = create_branch(&runner(&r), "cleared", start, true, Orphan::ClearFiles);
            let message = git_message(result);
            assert!(message.contains("would be overwritten"), "{message}");
        }
        assert_eq!(read(&r, "f"), "mine\n");
        assert_eq!(r.git(&["status", "--porcelain"]), status);
        assert_eq!(current(&r), "main");
        assert_eq!(r.git(&["rev-parse", "HEAD"]), head);
        assert_eq!(names(&r), ["main"]);
    }
}

#[test]
fn clearing_an_orphan_keeps_newly_added_files() {
    let mut r = Repo::new();
    add_commit(&mut r, "f", "1\n");
    write(&r, "added", "a\n");
    r.git(&["add", "added"]);
    write(&r, "added", "a\nmore\n");

    create_branch(&runner(&r), "cleared", "", true, Orphan::ClearFiles).unwrap();
    assert_eq!(current_unborn(&r), "refs/heads/cleared");
    assert!(!r.path().join("f").exists());
    assert_eq!(r.git(&["ls-files"]), "added");
    assert_eq!(r.git(&["show", ":added"]), "a");
    assert_eq!(read(&r, "added"), "a\nmore\n");
}

fn current_unborn(r: &Repo) -> String {
    r.git(&["symbolic-ref", "HEAD"])
}

#[test]
fn checks_out_local_branches_only_by_that_name() {
    let r = diverging();
    let _origin = remote(&r, "origin");
    r.git(&["push", "-q", "origin", "other:only-remote"]);
    r.git(&["tag", "only-tag"]);
    let result = switch(&r, &local("other"), LocalChanges::Keep);
    assert!(result.output.contains("other"), "{}", result.output);
    assert!(!result.stashed);
    assert_eq!(current(&r), "other");

    // No guessing from the remote, no detaching at a tag, no restoring a file.
    for name in ["only-remote", "only-tag", "f", "-f"] {
        let reason = rejected(checkout(
            &runner(&r),
            &local(name),
            LocalChanges::Keep,
            false,
        ));
        assert!(reason.contains("no local branch"), "{reason}");
    }
    assert_eq!(current(&r), "other");
    assert_eq!(names(&r), ["main", "other", "origin/only-remote"]);

    // A file of the same name does not make it ambiguous.
    r.git(&["branch", "f", "main"]);
    switch(&r, &local("f"), LocalChanges::Keep);
    assert_eq!(current(&r), "f");
}

#[test]
fn checks_out_a_remote_branch_as_a_tracking_branch() {
    let mut r = Repo::new();
    let _origin = remote(&r, "origin");
    let first = r.commit("one");
    let second = r.commit("two");
    r.git(&["push", "-q", "origin", "main:topic"]);
    r.git(&["reset", "-q", "--hard", &first.to_hex()]);

    let names_for = |r: &Repo| remote_checkout_names(&runner(r), "origin/topic").unwrap();
    let proposed = names_for(&r);
    assert_eq!(proposed.local, "topic");
    assert!(!proposed.local_exists);
    assert_eq!(proposed.custom, "origin_topic");

    switch(
        &r,
        &tracking("origin/topic", Some("topic")),
        LocalChanges::Keep,
    );
    assert_eq!(current(&r), "topic");
    assert_eq!(r.head(), second);
    assert_eq!(
        branch(&r, "topic").upstream.as_deref(),
        Some("origin/topic")
    );
    assert_eq!(config(&r, "branch.topic.merge"), "refs/heads/topic");

    // The branch that tracks it is proposed, under whatever name.
    r.git(&["branch", "-m", "topic", "work"]);
    let proposed = names_for(&r);
    assert_eq!(proposed.local, "work");
    assert!(proposed.local_exists);
    // GE's numbering of a taken custom name.
    r.git(&["branch", "origin_topic"]);
    r.git(&["branch", "origin_work_2"]);
    assert_eq!(names_for(&r).custom, "origin_work_3");

    // Without tracking.
    r.git(&["checkout", "-q", "main"]);
    let untracked = CheckoutTarget::Remote {
        remote_branch: "origin/topic".to_owned(),
        new_local: Some("plain".to_owned()),
        reset: false,
        track: false,
    };
    switch(&r, &untracked, LocalChanges::Keep);
    assert_eq!(current(&r), "plain");
    assert_eq!(branch(&r, "plain").upstream, None);

    // An existing branch is only moved with `reset`.
    r.git(&["checkout", "-q", "main"]);
    let message = git_message(checkout(
        &runner(&r),
        &tracking("origin/topic", Some("main")),
        LocalChanges::Keep,
        false,
    ));
    assert!(message.contains("already exists"), "{message}");
    assert_eq!(r.head(), first);
    assert!(is_merged(&runner(&r), "main", "origin/topic").unwrap());
    let reset = CheckoutTarget::Remote {
        remote_branch: "origin/topic".to_owned(),
        new_local: Some("main".to_owned()),
        reset: true,
        track: true,
    };
    switch(&r, &reset, LocalChanges::Keep);
    assert_eq!((current(&r).as_str(), r.head()), ("main", second));
    assert_eq!(branch(&r, "main").upstream.as_deref(), Some("origin/topic"));

    // Without a local branch, even if a tag has the remote branch's name.
    r.git(&["tag", "origin/topic", &first.to_hex()]);
    switch(&r, &tracking("origin/topic", None), LocalChanges::Keep);
    assert_eq!((current(&r).as_str(), r.head()), ("HEAD", second));

    let reason = rejected(checkout(
        &runner(&r),
        &tracking("origin/nothing", Some("n")),
        LocalChanges::Keep,
        false,
    ));
    assert!(reason.contains("no remote branch"), "{reason}");
    let reason = rejected(checkout(
        &runner(&r),
        &tracking("origin/topic", Some("a..b")),
        LocalChanges::Keep,
        false,
    ));
    assert!(reason.contains("is not valid branch name"), "{reason}");
}

#[test]
fn checks_out_a_revision_detached() {
    let r = diverging();
    let other = branch(&r, "other").target;
    let first = r.head();
    r.git(&["tag", "-a", "-m", "t", "v1", "other"]);
    let detached = |rev: &str| CheckoutTarget::Detached(rev.to_owned());
    for (rev, expected) in [("v1", other), (&first.to_hex(), first), ("other", other)] {
        switch(&r, &detached(rev), LocalChanges::Keep);
        assert_eq!(
            (current(&r).as_str(), r.head()),
            ("HEAD", expected),
            "{rev}"
        );
    }
    let reason = rejected(checkout(
        &runner(&r),
        &detached("--orphan"),
        LocalChanges::Keep,
        false,
    ));
    assert!(reason.contains("does not name a commit"), "{reason}");
    r.git(&["checkout", "-q", "main"]);
    assert_eq!(r.head(), first);
}

#[test]
fn keeping_changes_fails_when_they_would_be_overwritten() {
    let r = diverging();
    write(&r, "f", "mine\n1\n2\n3\n4\n5\nz\n");
    let message = git_message(checkout(
        &runner(&r),
        &local("other"),
        LocalChanges::Keep,
        false,
    ));
    assert!(message.contains("would be overwritten"), "{message}");
    assert_eq!(current(&r), "main");
    assert_eq!(read(&r, "f"), "mine\n1\n2\n3\n4\n5\nz\n");
    assert_eq!(r.git(&["stash", "list"]), "");
}

#[test]
fn merging_carries_the_changes_along() {
    let r = diverging();
    write(&r, "f", "a\n1\n2\n3\n4\n5\nmine\n");
    switch(&r, &local("other"), LocalChanges::Merge);
    assert_eq!(current(&r), "other");
    assert_eq!(read(&r, "f"), "other\n1\n2\n3\n4\n5\nmine\n");

    // A conflict is not an error: the status shows it.
    r.git(&["checkout", "-q", "-f", "main"]);
    write(&r, "f", "mine\n1\n2\n3\n4\n5\nz\n");
    switch(&r, &local("other"), LocalChanges::Merge);
    assert_eq!(current(&r), "other");
    assert!(read(&r, "f").contains("<<<<<<<"));
    let status = gitext_git::status(&runner(&r), &Default::default()).unwrap();
    assert!(status.has_conflicts());
}

#[test]
fn stashing_leaves_untracked_files_alone() {
    let r = diverging();
    write(&r, "f", "a\n1\n2\n3\n4\n5\nmine\n");
    write(&r, "new", "n\n");
    let result = switch(&r, &local("other"), LocalChanges::Stash);
    assert!(result.stashed);
    assert_eq!(current(&r), "other");
    assert_eq!(r.git(&["status", "--porcelain"]), "?? new");
    assert_eq!(read(&r, "new"), "n\n");

    stash_pop(&runner(&r)).unwrap();
    assert_eq!(read(&r, "f"), "other\n1\n2\n3\n4\n5\nmine\n");
    assert_eq!(read(&r, "new"), "n\n");
}

#[test]
fn stashing_only_untracked_files_makes_no_stash_by_default() {
    let r = diverging();
    write(&r, "new", "n\n");
    let result = switch(&r, &local("other"), LocalChanges::Stash);
    assert!(!result.stashed);
    assert_eq!(current(&r), "other");
    assert_eq!(read(&r, "new"), "n\n");
    assert_eq!(r.git(&["stash", "list"]), "");
}

#[test]
fn stashing_can_include_untracked_files() {
    let r = diverging();
    write(&r, "f", "a\n1\n2\n3\n4\n5\nmine\n");
    write(&r, "new", "n\n");
    let result = checkout(&runner(&r), &local("other"), LocalChanges::Stash, true).unwrap();
    assert!(result.stashed);
    assert_eq!(current(&r), "other");
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    assert!(!r.path().join("new").exists());
    assert_eq!(r.git(&["stash", "list"]).lines().count(), 1);

    // Popping it, as GE does when the user agrees.
    stash_pop(&runner(&r)).unwrap();
    assert_eq!(read(&r, "f"), "other\n1\n2\n3\n4\n5\nmine\n");
    assert_eq!(read(&r, "new"), "n\n");
    assert_eq!(r.git(&["stash", "list"]), "");
}

#[test]
fn stashing_reports_only_a_stash_it_made() {
    let r = diverging();
    write(&r, "f", "older\n");
    r.git(&["stash", "push", "-q"]);
    let result = switch(&r, &local("other"), LocalChanges::Stash);
    assert!(!result.stashed);
    assert_eq!(r.git(&["stash", "list"]).lines().count(), 1);

    // A pop that conflicts fails and keeps the entry.
    let message = git_message(stash_pop(&runner(&r)));
    assert!(message.contains("CONFLICT"), "{message}");
    assert_eq!(r.git(&["stash", "list"]).lines().count(), 1);
}

#[test]
fn a_failing_checkout_does_not_lose_stashed_changes() {
    let r = diverging();
    write(&r, "f", "mine\n");
    // A target that cannot work is refused before anything is stashed.
    for target in [
        local("nope"),
        tracking("origin/nope", None),
        CheckoutTarget::Detached("nope".to_owned()),
    ] {
        rejected(checkout(&runner(&r), &target, LocalChanges::Stash, false));
    }
    assert_eq!(r.git(&["stash", "list"]), "");
    assert_eq!(read(&r, "f"), "mine\n");

    // git refuses a branch that another work tree holds.
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    r.git(&["worktree", "add", "-q", linked.to_str().unwrap(), "other"]);
    let message = git_message(checkout(
        &runner(&r),
        &local("other"),
        LocalChanges::Stash,
        false,
    ));
    assert!(message.contains("already"), "{message}");
    assert!(message.contains("git stash pop"), "{message}");
    assert_eq!(r.git(&["stash", "list"]).lines().count(), 1);
}

#[test]
fn stashing_during_a_conflict_fails_and_stays_put() {
    let r = diverging();
    write(&r, "f", "mine\n1\n2\n3\n4\n5\nz\n");
    switch(&r, &local("other"), LocalChanges::Merge);
    let conflicted = read(&r, "f");
    let message = git_message(checkout(
        &runner(&r),
        &local("main"),
        LocalChanges::Stash,
        false,
    ));
    assert!(message.contains("needs merge"), "{message}");
    assert_eq!(current(&r), "other");
    assert_eq!(read(&r, "f"), conflicted);
    assert_eq!(r.git(&["stash", "list"]), "");
}

#[test]
fn resetting_discards_the_changes() {
    let r = diverging();
    write(&r, "f", "mine\n");
    r.git(&["add", "f"]);
    write(&r, "f", "mine too\n");
    write(&r, "untracked", "u\n");
    switch(&r, &local("other"), LocalChanges::Reset);
    assert_eq!(current(&r), "other");
    assert_eq!(read(&r, "f"), "other\n1\n2\n3\n4\n5\nz\n");
    assert_eq!(r.git(&["status", "--porcelain"]), "?? untracked");
    assert_eq!(r.git(&["stash", "list"]), "");
}

#[test]
fn checkout_runs_hooks_and_returns_their_output() {
    let r = diverging();
    let hook = r.path().join(".git/hooks/post-checkout");
    std::fs::create_dir_all(Path::new(&hook).parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho hooked\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let result = switch(&r, &local("other"), LocalChanges::Keep);
    assert!(result.output.contains("hooked"), "{}", result.output);
}

/// `main` checked out; `merged` is behind it, `unmerged` and `other` have commits of their own.
fn to_delete() -> Repo {
    let mut r = Repo::new();
    r.commit("base");
    r.git(&["branch", "merged"]);
    for name in ["unmerged", "other"] {
        r.git(&["checkout", "-q", "-b", name, "main"]);
        r.commit(name);
    }
    r.git(&["checkout", "-q", "main"]);
    r.commit("more");
    r
}

#[test]
fn refuses_to_delete_an_unmerged_branch_without_force() {
    let r = to_delete();
    let git = runner(&r);
    // The commit `merged` stands on is the best common ancestor of it and HEAD.
    let base = merge_base(&git, "merged", "HEAD").unwrap();
    assert_eq!(base, Some(branch(&r, "merged").target));
    assert!(is_merged(&git, "merged", "HEAD").unwrap());
    assert!(!is_merged(&git, "unmerged", "HEAD").unwrap());

    let report = delete_branches(&git, &["unmerged"], false).unwrap();
    assert!(report.deleted.is_empty());
    let (name, reason) = &report.refused[0];
    assert_eq!(name, "unmerged");
    assert!(reason.contains("not fully merged"), "{reason}");
    assert!(!reason.contains("hint:") && !reason.starts_with("error"));
    assert!(names(&r).contains(&"unmerged".to_owned()));

    let report = delete_branches(&git, &["unmerged"], true).unwrap();
    assert_eq!(report.deleted, ["unmerged"]);
    assert!(report.refused.is_empty());
    assert_eq!(names(&r), ["main", "merged", "other"]);
}

#[test]
fn deletes_a_batch_and_reports_what_it_kept() {
    let r = to_delete();
    let report =
        delete_branches(&runner(&r), &["unmerged", "merged", "main", "nope"], false).unwrap();
    assert_eq!(report.deleted, ["merged"]);
    let refused: Vec<&str> = report.refused.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(refused, ["unmerged", "main", "nope"]);
    assert!(report.refused[1].1.contains("used by worktree"));
    assert!(report.refused[2].1.contains("not found"));
    assert_eq!(names(&r), ["main", "other", "unmerged"]);

    // The current branch stays even with force.
    let report = delete_branches(&runner(&r), &["main", "other"], true).unwrap();
    assert_eq!(report.deleted, ["other"]);
    assert_eq!(report.refused[0].0, "main");
    assert_eq!(current(&r), "main");

    let none: [&str; 0] = [];
    rejected(delete_branches(&runner(&r), &none, true));
}

#[test]
fn a_branch_merged_into_its_upstream_is_deleted_without_force() {
    let r = to_delete();
    r.git(&["branch", "-q", "--set-upstream-to=other", "unmerged"]);
    r.git(&["branch", "-f", "other", "unmerged"]);
    assert!(!is_merged(&runner(&r), "unmerged", "HEAD").unwrap());
    let report = delete_branches(&runner(&r), &["unmerged"], false).unwrap();
    assert_eq!(report.deleted, ["unmerged"], "{report:?}");
}

#[test]
fn does_not_delete_remote_branches_yet() {
    let r = to_delete();
    let _origin = remote(&r, "origin");
    r.git(&["push", "-q", "origin", "main"]);
    for name in ["origin/main", "refs/remotes/origin/main"] {
        let reason = rejected(delete_branches(&runner(&r), &["merged", name], true));
        assert!(reason.contains("not supported"), "{reason}");
    }
    assert!(names(&r).contains(&"merged".to_owned()));
    assert!(names(&r).contains(&"origin/main".to_owned()));
}

#[test]
fn renaming_keeps_upstream_and_reflog() {
    let mut r = Repo::new();
    let _origin = remote(&r, "origin");
    r.commit("one");
    r.commit("two");
    r.git(&["push", "-q", "-u", "origin", "main"]);
    let reflog = r.git(&["log", "-g", "--format=%H %gs", "main"]);
    let git = runner(&r);

    rename_branch(&git, "main", "trunk", false).unwrap();
    assert_eq!(current(&r), "trunk");
    let trunk = branch(&r, "trunk");
    assert_eq!(trunk.upstream.as_deref(), Some("origin/main"));
    assert_eq!(config(&r, "branch.trunk.merge"), "refs/heads/main");
    assert_eq!(config(&r, "branch.main.merge"), "");
    let moved = r.git(&["log", "-g", "--format=%H %gs", "trunk"]);
    assert!(moved.ends_with(&reflog), "{moved}\n---\n{reflog}");

    r.git(&["branch", "taken", "HEAD~1"]);
    let message = git_message(rename_branch(&git, "trunk", "taken", false));
    assert!(message.contains("already exists"), "{message}");
    assert_eq!(names(&r), ["taken", "trunk", "origin/main"]);

    rename_branch(&git, "trunk", "taken", true).unwrap();
    assert_eq!(names(&r), ["taken", "origin/main"]);
    assert_eq!(current(&r), "taken");
    assert_eq!(branch(&r, "taken").upstream.as_deref(), Some("origin/main"));

    rename_branch(&git, "taken", "taken", false).unwrap();
    let reason = rejected(rename_branch(&git, "taken", "a b", true));
    assert!(reason.contains("is not valid branch name"), "{reason}");
    let message = git_message(rename_branch(&git, "nope", "new", false));
    assert!(!message.is_empty(), "{message}");
}

#[test]
fn refuses_names_that_collide_as_directories() {
    let mut r = Repo::new();
    r.commit("one");
    r.git(&["branch", "deep"]);
    r.git(&["branch", "dir/a"]);
    let check = |name: &str| validate_branch_name(&runner(&r), name);
    for (name, other) in [
        ("deep/er", "deep"),
        ("deep/er/est", "deep"),
        ("dir", "dir/a"),
    ] {
        assert_eq!(
            check(name).unwrap_err(),
            format!("a branch named '{other}' exists; cannot create '{name}'")
        );
    }
    for good in ["deeper", "dee", "dir/b", "dir/a2"] {
        assert_eq!(check(good).unwrap(), good);
    }

    // The branch being renamed is not in its own way, another one below the name is.
    let rename = |old: &str, new: &str| validate_rename(&runner(&r), old, new);
    assert_eq!(rename("deep", "deep/er").unwrap(), "deep/er");
    assert_eq!(rename("dir/a", "dir").unwrap(), "dir");
    r.git(&["branch", "dir/b"]);
    assert_eq!(
        rename("dir/a", "dir").unwrap_err(),
        "a branch named 'dir/b' exists; cannot create 'dir'"
    );
    // git agrees.
    rename_branch(&runner(&r), "deep", "deep/er", false).unwrap();
}

#[test]
fn a_directory_collision_is_found_before_anything_is_stashed() {
    let mut r = diverging();
    let _origin = remote(&r, "origin");
    r.git(&["push", "-q", "origin", "other:deep/er"]);
    r.git(&["branch", "deep"]);
    write(&r, "f", "dirty\n");
    let target = |new_local: &str, reset| CheckoutTarget::Remote {
        remote_branch: "origin/deep/er".to_owned(),
        new_local: Some(new_local.to_owned()),
        reset,
        track: true,
    };
    for reset in [false, true] {
        let message = rejected(checkout(
            &runner(&r),
            &target("deep/er", reset),
            LocalChanges::Stash,
            false,
        ));
        assert_eq!(
            message,
            "a branch named 'deep' exists; cannot create 'deep/er'"
        );
        assert_eq!(r.git(&["stash", "list"]), "");
        assert_eq!(read(&r, "f"), "dirty\n");
    }
    // Resetting an existing branch is not a collision.
    r.commit("main moves on");
    r.git(&["branch", "mine"]);
    assert!(switch(&r, &target("mine", true), LocalChanges::Stash).stashed);
    assert_eq!(current(&r), "mine");
}

/// A branch whose name git would read as an option; only plumbing (or a clone) makes one.
fn dash_branch(r: &Repo, name: &str) {
    r.git(&["update-ref", &format!("refs/heads/{name}"), "HEAD"]);
}

#[test]
fn a_branch_named_like_an_option_is_not_checked_out() {
    let mut r = Repo::new();
    add_commit(&mut r, "f", "1\n");
    dash_branch(&r, "-f");
    write(&r, "f", "uncommitted\n");
    for changes in [LocalChanges::Keep, LocalChanges::Stash] {
        let target = CheckoutTarget::Local("-f".into());
        let result = checkout(&runner(&r), &target, changes, false);
        let Err(GitError::Io(e)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
        assert_eq!(read(&r, "f"), "uncommitted\n");
        assert!(r.git(&["stash", "list"]).is_empty());
    }
    // It can be renamed.
    rename_branch(&runner(&r), "-f", "usable", false).unwrap();
    assert!(names(&r).contains(&"usable".to_owned()));
}

#[test]
fn a_revision_is_never_an_option_of_log() {
    let mut r = Repo::new();
    add_commit(&mut r, "f", "1\n");
    let out = r.path().join("written");
    let options = gitext_git::LogOptions {
        revisions: vec![format!("--output={}", out.display())],
        ..gitext_git::LogOptions::default()
    };
    let read: Vec<_> = gitext_git::LogReader::open(&runner(&r), &options)
        .map(|reader| reader.collect())
        .unwrap_or_default();
    assert!(read.iter().all(|r: &gitext_git::Result<_>| r.is_err()));
    assert!(!out.exists(), "git wrote the file");
}

#[test]
fn the_previous_branch_is_not_taken_as_a_name_like_an_option() {
    let mut r = Repo::new();
    add_commit(&mut r, "f", "1\n");
    r.git(&["update-ref", "refs/heads/-f", "HEAD"]);
    r.git(&["symbolic-ref", "HEAD", "refs/heads/-f"]);
    r.git(&["checkout", "-q", "main"]);
    let result = validate_branch_name(&runner(&r), "@{-1}");
    assert!(result.is_err(), "{result:?}");
}
