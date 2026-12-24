//! Stashes: saving, listing, content, applying and dropping.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use gitext_git::{
    CommandCache, GitError, GitRunner, LineKind, PatchOptions, SaveStash, Stash, apply_stash,
    clear_stashes, drop_stash, file_diff, list_stashes, pop_stash, save_stash, stash_files,
};

use super::Repo;
use super::staging::isolated;

/// `main` with the committed files `a` and `b`.
fn repo() -> (Repo, GitRunner) {
    let mut r = Repo::new();
    write(&r, "a", "1\n2\n3\n");
    write(&r, "b", "1\n");
    r.git(&["add", "."]);
    r.commit("base");
    let runner = isolated(r.path());
    (r, runner)
}

fn write(r: &Repo, name: impl AsRef<Path>, content: &str) {
    std::fs::write(r.path().join(name), content).unwrap();
}

fn read(r: &Repo, name: &str) -> String {
    std::fs::read_to_string(r.path().join(name)).unwrap()
}

fn status(r: &Repo) -> String {
    r.git(&["status", "--porcelain", "--untracked-files=all"])
}

fn save(runner: &GitRunner, options: &SaveStash) {
    let saved = save_stash(runner, options).unwrap();
    assert!(saved.id.is_some(), "{}", saved.output);
}

fn named(message: &str) -> SaveStash {
    SaveStash {
        message: message.into(),
        ..SaveStash::default()
    }
}

fn selected(paths: &[&Path]) -> SaveStash {
    SaveStash {
        paths: Some(paths.iter().map(|p| p.to_path_buf()).collect()),
        ..SaveStash::default()
    }
}

fn stashes(runner: &GitRunner) -> Vec<Stash> {
    list_stashes(runner).unwrap()
}

fn is_invalid<T: std::fmt::Debug>(result: Result<T, GitError>) -> bool {
    matches!(result, Err(GitError::Io(ref e)) if e.kind() == ErrorKind::InvalidInput)
}

/// Untracked names that would break a careless command line.
fn odd_names() -> Vec<PathBuf> {
    let mut names: Vec<PathBuf> = [" spa ce ", "new\nline", "-dash", "st*r", ":colon", "\"q\""]
        .iter()
        .map(PathBuf::from)
        .collect();
    names.push(PathBuf::from(OsStr::from_bytes(b"latin\xff1")));
    names
}

#[test]
pub(super) fn saving_listing_applying_popping_and_dropping() {
    let (r, runner) = repo();
    assert!(stashes(&runner).is_empty());
    let nothing = save_stash(&runner, &SaveStash::default()).unwrap();
    assert_eq!(nothing.id, None);
    assert!(stashes(&runner).is_empty());

    write(&r, "a", "changed\n");
    save(&runner, &named("-first: with colon"));
    assert_eq!(status(&r), "");
    write(&r, "b", "changed\n");
    save(&runner, &SaveStash::default());

    let list = stashes(&runner);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].selector, "stash@{0}");
    assert_eq!(list[0].branch.as_deref(), Some("main"));
    assert!(list[0].message.ends_with("base"), "{}", list[0].message);
    assert!(list[0].subject.starts_with("WIP on main: "));
    assert_eq!(list[1].message, "-first: with colon");
    assert_eq!(list[1].subject, "On main: -first: with colon");
    assert_eq!(list[1].time, 1_600_000_100);
    assert_eq!(list[0].id.to_hex(), r.git(&["rev-parse", "stash@{0}"]));

    let applied = apply_stash(&runner, &list[1]).unwrap();
    assert!(!applied.has_conflicts() && !applied.dropped);
    assert_eq!(read(&r, "a"), "changed\n");
    assert_eq!(stashes(&runner).len(), 2);
    r.git(&["checkout", "-q", "a"]);

    let popped = pop_stash(&runner, &list[1]).unwrap();
    assert!(popped.dropped && !popped.has_conflicts());
    assert_eq!(read(&r, "a"), "changed\n");
    let left = stashes(&runner);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, list[0].id);

    drop_stash(&runner, &left[0]).unwrap();
    assert!(stashes(&runner).is_empty());

    save(&runner, &named("x"));
    write(&r, "a", "again\n");
    save(&runner, &named("y"));
    clear_stashes(&runner).unwrap();
    assert!(stashes(&runner).is_empty());
}

#[test]
fn a_stash_that_moved_is_not_touched() {
    let (r, runner) = repo();
    write(&r, "a", "one\n");
    save(&runner, &named("one"));
    write(&r, "a", "two\n");
    save(&runner, &named("two"));
    let seen = stashes(&runner);
    // Somebody else drops the newest: `stash@{0}` is another stash now.
    r.git(&["stash", "drop", "-q"]);
    for stale in &seen {
        assert!(is_invalid(drop_stash(&runner, stale)), "{stale:?}");
        assert!(is_invalid(pop_stash(&runner, stale)), "{stale:?}");
        assert!(is_invalid(apply_stash(&runner, stale)), "{stale:?}");
    }
    assert_eq!(status(&r), "");
    let now = stashes(&runner);
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].id, seen[1].id);

    // And a new one in front.
    write(&r, "b", "three\n");
    save(&runner, &named("three"));
    assert!(is_invalid(drop_stash(&runner, &now[0])));
    assert_eq!(stashes(&runner).len(), 2);
    drop_stash(&runner, &stashes(&runner)[1]).unwrap();
    assert_eq!(stashes(&runner)[0].message, "three");
}

#[test]
pub(super) fn untracked_files_and_the_content_of_a_stash() {
    let (r, runner) = repo();
    write(&r, "a", "1\nnew\n3\n");
    let names = odd_names();
    for name in &names {
        write(&r, name, "untracked\n");
    }
    // Without `-u` they stay.
    save(&runner, &named("tracked"));
    assert!(names.iter().all(|n| r.path().join(n).exists()));
    pop_stash(&runner, &stashes(&runner)[0]).unwrap();

    save(
        &runner,
        &SaveStash {
            include_untracked: true,
            ..named("all")
        },
    );
    assert_eq!(status(&r), "");
    let stash = stashes(&runner).remove(0);
    let cache = CommandCache::default();
    let files = stash_files(&runner, &cache, stash.id).unwrap();
    let tracked: Vec<_> = files.iter().filter(|f| !f.untracked).collect();
    assert_eq!(tracked.len(), 1);
    assert_eq!(tracked[0].file.path, Path::new("a"));
    let mut untracked: Vec<PathBuf> = files
        .iter()
        .filter(|f| f.untracked)
        .map(|f| f.file.path.clone())
        .collect();
    untracked.sort();
    let mut expected = names.clone();
    expected.sort();
    assert_eq!(untracked, expected);
    for file in &files {
        let diff = file_diff(
            &runner,
            &cache,
            &file.spec,
            &file.file.path,
            None,
            &PatchOptions::default(),
        )
        .unwrap();
        assert_eq!(diff.files.len(), 1, "{:?}", file.file.path);
        let added = diff.files[0]
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.kind == LineKind::Added);
        assert!(added, "{:?}", file.file.path);
    }
    let head = r.head();
    assert!(is_invalid(stash_files(&runner, &cache, head)));

    let popped = pop_stash(&runner, &stash).unwrap();
    assert!(popped.dropped);
    assert!(names.iter().all(|n| r.path().join(n).exists()));
    assert_eq!(read(&r, "a"), "1\nnew\n3\n");
}

#[test]
fn saving_only_the_selected_files() {
    let (r, runner) = repo();
    write(&r, "a", "changed\n");
    write(&r, "b", "changed\n");
    write(&r, "stray", "not selected\n");
    let names = odd_names();
    for name in &names {
        write(&r, name, "untracked\n");
    }

    assert!(is_invalid(save_stash(&runner, &selected(&[]))));
    // An untracked file needs `include_untracked`: git refuses and nothing happens.
    let refused = save_stash(&runner, &selected(&[&names[0]]));
    assert!(
        matches!(refused, Err(GitError::Failed { .. })),
        "{refused:?}"
    );
    assert!(stashes(&runner).is_empty());

    let mut paths: Vec<&Path> = names.iter().map(PathBuf::as_path).collect();
    paths.push(Path::new("a"));
    save(
        &runner,
        &SaveStash {
            include_untracked: true,
            message: "some".into(),
            ..selected(&paths)
        },
    );
    assert_eq!(read(&r, "a"), "1\n2\n3\n");
    assert_eq!(read(&r, "b"), "changed\n");
    assert!(r.path().join("stray").exists());
    assert!(names.iter().all(|n| !r.path().join(n).exists()));
    pop_stash(&runner, &stashes(&runner)[0]).unwrap();
    assert!(names.iter().all(|n| r.path().join(n).exists()));
    assert_eq!(read(&r, "a"), "changed\n");

    // A name with a wildcard in it means that file only.
    write(&r, "stXr", "x\n");
    save(
        &runner,
        &SaveStash {
            include_untracked: true,
            ..selected(&[Path::new("st*r")])
        },
    );
    assert!(r.path().join("stXr").exists());
}

#[test]
fn keep_index_and_staged_only() {
    let (r, runner) = repo();
    write(&r, "a", "staged\n");
    r.git(&["add", "a"]);
    write(&r, "b", "unstaged\n");
    save(
        &runner,
        &SaveStash {
            keep_index: true,
            ..SaveStash::default()
        },
    );
    assert_eq!(status(&r), "M  a");
    r.git(&["reset", "-q", "--hard"]);
    clear_stashes(&runner).unwrap();

    write(&r, "a", "staged\n");
    r.git(&["add", "a"]);
    write(&r, "b", "unstaged\n");
    let staged = SaveStash {
        staged: true,
        ..SaveStash::default()
    };
    save(&runner, &staged);
    assert_eq!(status(&r), "M b");
    let files = stash_files(&runner, &CommandCache::default(), stashes(&runner)[0].id).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].file.path, Path::new("a"));

    for options in [
        SaveStash {
            keep_index: true,
            ..staged.clone()
        },
        SaveStash {
            include_untracked: true,
            ..staged.clone()
        },
        SaveStash {
            staged: true,
            ..selected(&[Path::new("b")])
        },
    ] {
        assert!(is_invalid(save_stash(&runner, &options)), "{options:?}");
    }
}

#[test]
fn staged_only_that_cannot_be_taken_out_says_that_it_was_saved() {
    let (r, runner) = repo();
    write(&r, "a", "staged\n2\n3\n");
    r.git(&["add", "a"]);
    write(&r, "a", "both\n2\n3\n");
    let staged = SaveStash {
        staged: true,
        ..SaveStash::default()
    };
    match save_stash(&runner, &staged) {
        Err(GitError::Failed { stderr, .. }) => {
            assert!(stderr.contains("saved as a stash entry"), "{stderr}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(stashes(&runner).len(), 1);
    assert_eq!(read(&r, "a"), "both\n2\n3\n");
    assert_eq!(status(&r), "MM a");
}

#[test]
fn an_old_git_is_told_apart_for_staged_only() {
    let (r, runner) = repo();
    let bin = tempfile::tempdir().unwrap();
    let fake = bin.path().join("git");
    std::fs::write(&fake, "#!/bin/sh\necho 'git version 2.34.1'\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let staged = SaveStash {
        staged: true,
        ..SaveStash::default()
    };
    let result = save_stash(&runner.with_program(&fake), &staged);
    match result {
        Err(GitError::Io(e)) => {
            assert_eq!(e.kind(), ErrorKind::Unsupported);
            assert!(e.to_string().contains("git 2.35"), "{e}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(status(&r), "");
}

#[test]
fn a_pop_with_conflicts_keeps_the_stash() {
    let (mut r, runner) = repo();
    write(&r, "a", "mine\n2\n3\n");
    save(&runner, &named("mine"));
    write(&r, "a", "theirs\n2\n3\n");
    r.git(&["add", "a"]);
    r.commit("theirs");

    let stash = stashes(&runner).remove(0);
    let popped = pop_stash(&runner, &stash).unwrap();
    assert!(popped.has_conflicts() && !popped.dropped);
    assert_eq!(popped.conflicts, [PathBuf::from("a")]);
    assert!(popped.output.contains("CONFLICT"), "{}", popped.output);
    assert_eq!(status(&r), "UU a");
    assert_eq!(stashes(&runner), std::slice::from_ref(&stash));

    // With conflicts in the index git applies nothing: an error, not new conflicts.
    let again = apply_stash(&runner, &stash);
    assert!(matches!(again, Err(GitError::Failed { .. })), "{again:?}");
}

#[test]
fn changes_in_the_way_of_a_stash() {
    let (r, runner) = repo();
    write(&r, "a", "stashed\n");
    write(&r, "u", "stashed\n");
    save(
        &runner,
        &SaveStash {
            include_untracked: true,
            ..SaveStash::default()
        },
    );
    let stash = stashes(&runner).remove(0);
    write(&r, "a", "dirty\n");
    match pop_stash(&runner, &stash) {
        Err(GitError::Failed { stderr, .. }) => {
            assert!(stderr.contains("overwritten by merge"), "{stderr}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(read(&r, "a"), "dirty\n");

    // An untracked file of the stash that now exists is not overwritten.
    r.git(&["checkout", "-q", "a"]);
    write(&r, "u", "newer\n");
    let result = pop_stash(&runner, &stash);
    assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
    assert_eq!(read(&r, "u"), "newer\n");
    assert_eq!(stashes(&runner).len(), 1);
}

#[test]
fn selected_staged_deletions_and_renames_are_stashed_alone() {
    let r = Repo::new();
    write(&r, "old.txt", "one\ntwo\nthree\n");
    write(&r, "gone.txt", "bye\n");
    write(&r, "other.txt", "o\n");
    write(&r, "staged.txt", "s\n");
    r.git(&["add", "-A"]);
    r.git(&["commit", "-q", "-m", "base"]);
    let runner = r.runner();
    r.git(&["mv", "old.txt", "new.txt"]);
    write(&r, "other.txt", "changed\n");
    write(&r, "staged.txt", "changed\n");
    r.git(&["add", "staged.txt"]);
    write(&r, "loose.txt", "untracked\n");
    let kept = "M  staged.txt\nM other.txt\n?? loose.txt";

    // The preference for untracked files must not take one that was not selected.
    let rename = SaveStash {
        include_untracked: true,
        ..selected(&[Path::new("old.txt"), Path::new("new.txt")])
    };
    save(&runner, &rename);
    let now = status(&r);
    for line in kept.lines() {
        assert!(now.contains(line), "{now}");
    }
    assert!(r.path().join("old.txt").exists() && !r.path().join("new.txt").exists());

    r.git(&["rm", "-q", "gone.txt"]);
    save(&runner, &selected(&[Path::new("gone.txt")]));
    assert!(r.path().join("gone.txt").exists());
    assert_eq!(read(&r, "other.txt"), "changed\n");

    r.git(&["rm", "-q", "gone.txt"]);
    let mixed = selected(&[Path::new("gone.txt"), Path::new("loose.txt")]);
    let before = stashes(&runner).len();
    assert!(is_invalid(save_stash(&runner, &mixed)));
    assert_eq!(stashes(&runner).len(), before);
    assert!(r.path().join("loose.txt").exists());
}
