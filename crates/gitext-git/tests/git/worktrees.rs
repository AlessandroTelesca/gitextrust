//! Linked work trees.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use gitext_git::{
    GitError, GitRunner, RemoveForce, Worktree, WorktreeRemoval, WorktreeTarget, add_worktree,
    list_worktrees, prune_worktrees, remove_worktree, worktree_record,
};

use super::staging::isolated;
use super::{Repo, canon};

/// A repository on `main` and a directory for its work trees.
fn repo() -> (Repo, GitRunner, tempfile::TempDir) {
    let mut r = Repo::new();
    std::fs::write(r.path().join("f"), "f\n").unwrap();
    r.git(&["add", "f"]);
    r.commit("first");
    let runner = isolated(r.path());
    (r, runner, tempfile::tempdir().unwrap())
}

fn new_branch(name: &str) -> WorktreeTarget {
    WorktreeTarget::NewBranch {
        name: name.into(),
        start: String::new(),
    }
}

fn add(runner: &GitRunner, dir: &Path, target: &WorktreeTarget) {
    add_worktree(runner, dir, target).unwrap();
}

fn find<'a>(list: &'a [Worktree], dir: &Path) -> &'a Worktree {
    let dir = canon(dir);
    list.iter()
        .find(|w| w.path == dir)
        .unwrap_or_else(|| panic!("{dir:?} not in {list:?}"))
}

fn is_invalid<T: std::fmt::Debug>(result: Result<T, GitError>) -> bool {
    matches!(result, Err(GitError::Io(ref e)) if e.kind() == ErrorKind::InvalidInput)
}

#[test]
pub(super) fn adding_and_listing() {
    let (r, runner, trees) = repo();
    let fresh = trees.path().join("new\nline");
    let existing = trees.path().join("-dash");
    let detached = trees.path().join("detached");
    r.git(&["branch", "other"]);
    // The branch wins over a tag of the same name.
    r.git(&["tag", "other"]);

    add(&runner, &fresh, &new_branch("feature"));
    add(&runner, &existing, &WorktreeTarget::Branch("other".into()));
    add(&runner, &detached, &WorktreeTarget::Detached("main".into()));
    r.git(&[
        "worktree",
        "lock",
        "--reason",
        "on a\nstick",
        detached.to_str().unwrap(),
    ]);

    let list = list_worktrees(&runner).unwrap();
    assert_eq!(list.len(), 4);
    assert!(list[0].main && list[0].current);
    assert_eq!(list[0].path, canon(r.path()));
    assert_eq!(list[0].branch.as_deref(), Some("main"));
    assert_eq!(list[0].head, Some(r.head()));
    let w = find(&list, &fresh);
    assert_eq!(w.branch.as_deref(), Some("feature"));
    assert!(!w.main && !w.current && w.locked.is_none() && w.prunable.is_none());
    assert_eq!(find(&list, &existing).branch.as_deref(), Some("other"));
    let w = find(&list, &detached);
    assert!(w.detached && w.branch.is_none() && !w.bare);
    assert_eq!(w.locked.as_deref(), Some("on a\nstick"));
    // Seen from a linked work tree.
    let from_there = list_worktrees(&isolated(&fresh)).unwrap();
    assert!(find(&from_there, &fresh).current && !from_there[0].current);

    // A git without `-z` says the same, as long as no path has a line break.
    let shim = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/git/git-shim.sh");
    let without_z = runner.clone().with_program(shim);
    let old = list_worktrees(&without_z.with_env("GITEXT_SHIM_NO_Z", "1")).unwrap();
    assert_eq!(old.len(), 4);
    assert_eq!(find(&old, &detached), find(&list, &detached));
    assert_eq!(find(&old, &existing), find(&list, &existing));
}

#[test]
pub(super) fn a_bare_repository_has_an_entry_without_files() {
    let (r, _, trees) = repo();
    let bare = trees.path().join("bare.git");
    r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    let list = list_worktrees(&isolated(&bare)).unwrap();
    // What is open in a bare repository is its own entry.
    assert!(list[0].bare && list[0].main && list[0].current);
    assert_eq!(list[0].head, None);
}

#[test]
fn what_add_refuses() {
    let (r, runner, trees) = repo();
    let full = trees.path().join("full");
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("keep"), "x").unwrap();
    assert!(is_invalid(add_worktree(&runner, &full, &new_branch("a"))));
    assert!(is_invalid(add_worktree(
        &runner,
        &full.join("keep"),
        &new_branch("a")
    )));
    assert_eq!(r.git(&["branch", "--list", "a"]), "");

    let dir = trees.path().join("x");
    for target in [
        new_branch("main"),
        new_branch("-b"),
        new_branch("a..b"),
        WorktreeTarget::Branch("nothing".into()),
        WorktreeTarget::Detached("--force".into()),
        WorktreeTarget::NewBranch {
            name: "a".into(),
            start: "nothing".into(),
        },
    ] {
        assert!(
            is_invalid(add_worktree(&runner, &dir, &target)),
            "{target:?}"
        );
    }
    // Checked out already: git says no.
    let taken = add_worktree(&runner, &dir, &WorktreeTarget::Branch("main".into()));
    assert!(matches!(taken, Err(GitError::Failed { .. })), "{taken:?}");
    assert!(!dir.exists());
    // An empty directory is fine.
    std::fs::create_dir(&dir).unwrap();
    add(&runner, &dir, &new_branch("b"));
}

#[test]
fn removing_needs_force_for_changes_and_locks() {
    let (r, runner, trees) = repo();
    let dirty = trees.path().join("dirty");
    add(&runner, &dirty, &new_branch("dirty"));
    std::fs::write(dirty.join("untracked"), "work").unwrap();

    let result = remove_worktree(&runner, &dirty, RemoveForce::No).unwrap();
    assert!(matches!(result, WorktreeRemoval::Dirty(_)), "{result:?}");
    assert!(dirty.join("untracked").exists());

    r.git(&[
        "worktree",
        "lock",
        "--reason",
        "busy",
        dirty.to_str().unwrap(),
    ]);
    for force in [RemoveForce::No, RemoveForce::Dirty] {
        match remove_worktree(&runner, &dirty, force).unwrap() {
            WorktreeRemoval::Locked(message) => assert!(message.contains("busy"), "{message}"),
            other => panic!("{other:?}"),
        }
    }
    assert!(dirty.join("untracked").exists());
    let result = remove_worktree(&runner, &dirty, RemoveForce::Locked).unwrap();
    assert_eq!(result, WorktreeRemoval::Removed);
    assert!(!dirty.exists());
    assert_eq!(list_worktrees(&runner).unwrap().len(), 1);
    // The branch stays.
    assert_ne!(r.git(&["branch", "--list", "dirty"]), "");
}

#[test]
fn the_open_and_the_main_work_tree_stay() {
    let (r, runner, trees) = repo();
    let dir = trees.path().join("open");
    add(&runner, &dir, &new_branch("open"));
    std::fs::create_dir(dir.join("sub")).unwrap();
    for from in [dir.clone(), dir.join("sub")] {
        for force in [RemoveForce::No, RemoveForce::Locked] {
            assert!(is_invalid(remove_worktree(&isolated(&from), &dir, force)));
        }
    }
    assert!(is_invalid(remove_worktree(
        &runner,
        Path::new("."),
        RemoveForce::Locked
    )));
    // From a linked work tree the main one is git's to refuse.
    let main = remove_worktree(&isolated(&dir), r.path(), RemoveForce::Locked);
    assert!(matches!(main, Err(GitError::Failed { .. })), "{main:?}");
    assert!(dir.join("f").exists() && r.path().join("f").exists());

    let stranger = remove_worktree(&runner, trees.path(), RemoveForce::Dirty);
    assert!(
        matches!(stranger, Err(GitError::Failed { .. })),
        "{stranger:?}"
    );
    assert!(dir.join("f").exists());
}

#[test]
fn pruning_forgets_what_is_gone() {
    let (_r, runner, trees) = repo();
    let gone: PathBuf = trees.path().join("gone");
    add(&runner, &gone, &new_branch("gone"));
    std::fs::remove_dir_all(&gone).unwrap();
    let list = list_worktrees(&runner).unwrap();
    assert!(list[1].prunable.is_some(), "{list:?}");
    let output = prune_worktrees(&runner).unwrap();
    assert!(output.contains("gone"), "{output}");
    assert_eq!(list_worktrees(&runner).unwrap().len(), 1);
}

#[test]
fn untracked_files_count_however_status_is_configured() {
    let (r, runner, trees) = repo();
    let dir = trees.path().join("linked");
    add(&runner, &dir, &new_branch("f2"));
    std::fs::write(dir.join("notes.txt"), "work\n").unwrap();
    r.git(&["config", "status.showUntrackedFiles", "no"]);
    let removed = remove_worktree(&runner, &dir, RemoveForce::No).unwrap();
    assert!(matches!(removed, WorktreeRemoval::Dirty(_)), "{removed:?}");
    assert!(dir.join("notes.txt").exists());
}

#[test]
fn only_an_absolute_path_is_removed() {
    let (r, runner, trees) = repo();
    let dir = trees.path().join("open");
    add(&runner, &dir, &new_branch("f3"));
    // git would take the suffix `open` for the work tree the runner is in.
    let inside = isolated(&dir);
    for given in ["open", "./open"] {
        let result = remove_worktree(&inside, Path::new(given), RemoveForce::No);
        assert!(is_invalid(result), "{given}");
    }
    assert!(dir.join("f").exists());
    drop(r);
}

#[test]
fn a_branch_named_like_an_option_is_not_added() {
    let (r, runner, trees) = repo();
    r.git(&["update-ref", "refs/heads/-f", "HEAD"]);
    let dir = trees.path().join("dash");
    // git would detach HEAD there without saying so.
    let result = add_worktree(&runner, &dir, &WorktreeTarget::Branch("-f".into()));
    assert!(is_invalid(result));
    assert!(!dir.exists());
}

#[test]
fn changes_git_was_told_to_overlook_count_too() {
    let (r, runner, trees) = repo();
    for (flag, name) in [
        ("--assume-unchanged", "assumed"),
        ("--skip-worktree", "skipped"),
    ] {
        let dir = trees.path().join(name);
        add(&runner, &dir, &new_branch(name));
        let there = |args: &[&str]| super::git_in(&dir, args);
        there(&["update-index", flag, "f"]);
        // Flagged and not changed: nothing to lose.
        let unchanged = trees.path().join(format!("{name}-clean"));
        add(&runner, &unchanged, &new_branch(&format!("{name}-clean")));
        super::git_in(&unchanged, &["update-index", flag, "f"]);
        assert_eq!(
            remove_worktree(&runner, &unchanged, RemoveForce::No).unwrap(),
            WorktreeRemoval::Removed
        );
        std::fs::write(dir.join("f"), "precious\n").unwrap();
        assert_eq!(there(&["status", "--porcelain"]), "");
        let result = remove_worktree(&runner, &dir, RemoveForce::No).unwrap();
        assert!(
            matches!(&result, WorktreeRemoval::Dirty(message) if message.contains('f')),
            "{name}: {result:?}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("f")).unwrap(),
            "precious\n"
        );
        // The flag is still set.
        assert_eq!(there(&["status", "--porcelain"]), "");
        assert_eq!(
            remove_worktree(&runner, &dir, RemoveForce::Dirty).unwrap(),
            WorktreeRemoval::Removed
        );
        assert!(!dir.exists());
    }
    assert!(r.path().join("f").exists());
}

#[test]
fn a_directory_in_the_place_of_an_overlooked_file_counts_too() {
    let (_r, runner, trees) = repo();
    let dir = trees.path().join("replaced");
    add(&runner, &dir, &new_branch("replaced"));
    super::git_in(&dir, &["update-index", "--assume-unchanged", "f"]);
    std::fs::remove_file(dir.join("f")).unwrap();
    std::fs::create_dir(dir.join("f")).unwrap();
    std::fs::write(dir.join("f/notes"), "only\n").unwrap();
    let result = remove_worktree(&runner, &dir, RemoveForce::No).unwrap();
    assert!(matches!(&result, WorktreeRemoval::Dirty(_)), "{result:?}");
    assert!(dir.join("f/notes").exists());
}

#[test]
fn the_record_of_a_gone_work_tree_names_what_is_in_progress() {
    let (r, runner, dirs) = repo();
    let dir = dirs.path().join("side");
    add(&runner, &dir, &new_branch("side"));
    let admin = r.path().join(".git/worktrees/side");
    let operations = || worktree_record(&runner, &dir).unwrap().operations;
    assert!(operations().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();

    std::fs::create_dir(admin.join("sequencer")).unwrap();
    std::fs::write(admin.join("sequencer/todo"), "pick 1234 one\n").unwrap();
    assert_eq!(operations(), ["cherry-pick"]);
    std::fs::write(admin.join("sequencer/todo"), "revert 1234 one\n").unwrap();
    std::fs::write(admin.join("BISECT_LOG"), "").unwrap();
    assert_eq!(operations(), ["revert", "bisect"]);
    std::fs::create_dir(admin.join("rebase-apply")).unwrap();
    std::fs::write(admin.join("rebase-apply/applying"), "").unwrap();
    assert_eq!(operations(), ["am", "revert", "bisect"]);

    assert!(worktree_record(&runner, &dirs.path().join("other")).is_err());
}
