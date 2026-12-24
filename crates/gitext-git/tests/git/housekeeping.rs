//! What the built-in plugins do with git: which branches may be deleted, and deleting them.

use gitext_git::{
    UnusedBranch, UnusedQuery, branches_without_local, create_tracking_branch,
    delete_unused_branch, unused_branches,
};

use super::Repo;
use super::staging::isolated;

fn names(branches: &[UnusedBranch]) -> Vec<&str> {
    branches.iter().map(|b| b.name.as_str()).collect()
}

#[test]
fn branches_in_use_are_neither_listed_nor_deleted() {
    let mut r = Repo::new();
    r.commit("one");
    for name in ["rebasing", "bisected", "checked-out", "free", "late"] {
        r.git(&["branch", name]);
    }
    r.commit("two");
    let other = tempfile::tempdir().unwrap();
    let tree = other.path().join("tree");
    r.git(&[
        "worktree",
        "add",
        "-q",
        tree.to_str().unwrap(),
        "checked-out",
    ]);
    let runner = isolated(r.path());
    let query = UnusedQuery::default();
    let all = unused_branches(&runner, &query).unwrap();
    assert_eq!(names(&all), ["bisected", "free", "late", "rebasing"]);

    // What a rebase and a bisect leave while their worktree has its HEAD detached.
    let git_dir = r.path().join(".git");
    std::fs::create_dir(git_dir.join("rebase-merge")).unwrap();
    let head_name = git_dir.join("rebase-merge/head-name");
    std::fs::write(head_name, "refs/heads/rebasing\n").unwrap();
    std::fs::write(git_dir.join("BISECT_START"), "bisected\n").unwrap();
    let left = unused_branches(&runner, &query).unwrap();
    assert_eq!(names(&left), ["free", "late"]);

    // Listed, then checked out: looked at again right before it goes.
    let late = &left[1];
    let second = other.path().join("second");
    r.git(&["worktree", "add", "-q", second.to_str().unwrap(), "late"]);
    let why = delete_unused_branch(&runner, &query, late)
        .unwrap()
        .unwrap();
    assert!(why.contains("checked out in"), "{why}");
    assert_eq!(
        delete_unused_branch(&runner, &query, &left[0]).unwrap(),
        None
    );
    let kept = r.git(&["for-each-ref", "--format=%(refname:short)", "refs/heads"]);
    assert!(!kept.contains("free"), "{kept}");
    assert!(kept.contains("late"), "{kept}");
}

#[test]
fn a_branch_that_is_no_longer_merged_is_kept() {
    let mut r = Repo::new();
    let one = r.commit("one");
    r.commit("two");
    r.git(&["branch", "base"]);
    r.git(&["branch", "old", &one.to_hex()]);
    let runner = isolated(r.path());
    let query = UnusedQuery {
        reference: "base".to_owned(),
        ..Default::default()
    };
    let listed = unused_branches(&runner, &query).unwrap();
    assert_eq!(names(&listed), ["old"]);
    assert!(listed[0].merged);
    // The branch it was merged into is set back behind it.
    r.git(&["commit", "-q", "--allow-empty", "-m", "three"]);
    let root = r.git(&["commit-tree", "-m", "elsewhere", "HEAD^{tree}"]);
    r.git(&["branch", "-f", "base", root.trim()]);
    let why = delete_unused_branch(&runner, &query, &listed[0])
        .unwrap()
        .unwrap();
    assert!(why.contains("not merged into base any more"), "{why}");
}

#[test]
fn a_tracking_branch_never_replaces_one() {
    let mut r = Repo::new();
    let one = r.commit("one");
    r.git(&["remote", "add", "up", "/nowhere"]);
    for name in ["main", "topic"] {
        let full = format!("refs/remotes/up/{name}");
        r.git(&["update-ref", &full, &one.to_hex()]);
    }
    r.commit("two");
    let runner = isolated(r.path());
    let (missing, present) = branches_without_local(&runner, "up").unwrap();
    assert_eq!(missing, ["topic"]);
    assert_eq!(present, ["main"]);
    create_tracking_branch(&runner, "up", "topic").unwrap();
    assert!(create_tracking_branch(&runner, "up", "main").is_err());
    assert_eq!(r.git(&["rev-parse", "topic"]).trim(), one.to_hex());
    assert_eq!(r.git(&["config", "branch.topic.remote"]).trim(), "up");
}
