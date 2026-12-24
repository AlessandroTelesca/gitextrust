//! Resetting the current branch and moving others.

use std::path::{Path, PathBuf};

use gitext_git::{GitError, ResetMode, branch_checked_out_in, move_branch, reset, reset_preview};

use super::ops::{Fx, refused, runner};

/// Two commits to `f` and one to `g`; then staged, unstaged and untracked changes elsewhere.
fn dirty() -> (Fx, String, String) {
    let mut fx = Fx::new();
    fx.write("s", "s\n");
    fx.write("u", "u\n");
    fx.git(&["add", "-A"]);
    let first = fx.change("f", "1\n", "one");
    let second = fx.change("f", "2\n", "two");
    fx.write("s", "staged\n");
    fx.git(&["add", "s"]);
    fx.write("u", "unstaged\n");
    fx.write("new", "untracked\n");
    (fx, first, second)
}

/// `git status --short` with leading blanks made visible.
fn status(fx: &Fx) -> String {
    fx.git(&["status", "--porcelain=v1", "--untracked-files=all"])
}

fn run(fx: &Fx, target: &str, mode: ResetMode) -> gitext_git::ResetResult {
    reset(&fx.runner, target, mode).unwrap()
}

#[test]
fn each_mode_with_uncommitted_changes() {
    for mode in [
        ResetMode::Soft,
        ResetMode::Mixed,
        ResetMode::Keep,
        ResetMode::Merge,
        ResetMode::Hard,
    ] {
        let (fx, first, second) = dirty();
        let result = run(&fx, "HEAD~1", mode);
        assert_eq!(result.old_head.unwrap().to_string(), second);
        assert_eq!(result.new_head.to_string(), first);
        assert_eq!(fx.head(), first);
        assert_eq!(fx.branch(), "main");
        // Untracked files that are not in the way always stay.
        assert_eq!(fx.read("new"), "untracked\n", "{mode:?}");
        let (f, s, u) = (fx.read("f"), fx.read("s"), fx.read("u"));
        let index = fx.git(&["show", ":f"]);
        let staged = fx.staged();
        match mode {
            ResetMode::Soft => {
                assert_eq!((f.as_str(), index.as_str()), ("2\n", "2"));
                assert_eq!((staged.as_str(), u.as_str()), ("f\ns", "unstaged\n"));
            }
            ResetMode::Mixed => {
                assert_eq!((f.as_str(), index.as_str()), ("2\n", "1"));
                assert_eq!(staged, "");
                assert_eq!((s.as_str(), u.as_str()), ("staged\n", "unstaged\n"));
            }
            ResetMode::Keep => {
                // The staged change is unstaged, both stay.
                assert_eq!(f, "1\n");
                assert_eq!(staged, "");
                assert_eq!((s.as_str(), u.as_str()), ("staged\n", "unstaged\n"));
            }
            ResetMode::Merge => {
                // The staged change goes, the unstaged one stays.
                assert_eq!(f, "1\n");
                assert_eq!((s.as_str(), u.as_str()), ("s\n", "unstaged\n"));
            }
            ResetMode::Hard => {
                assert_eq!(f, "1\n");
                assert_eq!((s.as_str(), u.as_str()), ("s\n", "u\n"));
                assert_eq!(status(&fx), "?? new");
            }
        }
        // The way back.
        let old = result.old_head.unwrap().to_string();
        run(&fx, &old, ResetMode::Soft);
        assert_eq!(fx.head(), second);
    }
}

#[test]
fn keep_and_merge_refuse_to_lose_changes() {
    for mode in [ResetMode::Keep, ResetMode::Merge] {
        let (fx, _, _) = dirty();
        fx.write("f", "mine\n");
        let before = fx.snapshot();
        let result = reset(&fx.runner, "HEAD~1", mode);
        assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
        assert_eq!(fx.snapshot(), before);
    }
    let (fx, _, _) = dirty();
    for bad in ["", "--hard", "no-such-commit", "HEAD:f"] {
        let result = reset(&fx.runner, bad, ResetMode::Mixed);
        assert!(result.is_err(), "{bad}");
    }
    refused(reset(&fx.runner, "--hard", ResetMode::Mixed));
}

#[test]
fn the_preview_names_what_a_hard_reset_loses() {
    let mut fx = Fx::new();
    let base = fx.change("f", "f\n", "base");
    fx.change("dir/tracked", "t\n", "adds files");
    fx.change("plain", "p\n", "more files");
    let target = fx.head();
    fx.git(&["rm", "-q", "-r", "dir", "plain"]);
    fx.commit("removes them");
    fx.change("f", "2\n", "tip");
    // Where the target has `dir/tracked` and `plain`.
    fx.write("dir", "a file where a directory belongs\n");
    fx.write("plain", "not tracked\n");
    fx.write("harmless", "h\n");
    fx.write("f", "uncommitted\n");

    let preview = reset_preview(&fx.runner, &target).unwrap();
    assert_eq!(preview.head.unwrap().to_string(), fx.head());
    assert_eq!(preview.target.to_string(), target);
    assert_eq!(preview.uncommitted, [PathBuf::from("f")]);
    assert_eq!(
        preview.overwritten_untracked,
        [PathBuf::from("dir"), PathBuf::from("plain")]
    );
    let lost: Vec<&str> = preview
        .unreachable
        .iter()
        .map(|c| c.subject.as_str())
        .collect();
    assert_eq!(lost, ["tip", "removes them"]);
    // Looking changes nothing.
    assert_eq!(fx.read("plain"), "not tracked\n");

    // A branch, a tag or a detached work tree keeps them.
    let tip = fx.head();
    for (keep, undo) in [
        (&["branch", "keep", &tip][..], &["branch", "-D", "keep"][..]),
        (&["tag", "keep", &tip][..], &["tag", "-d", "keep"][..]),
        (
            &["update-ref", "refs/remotes/o/main", &tip][..],
            &["update-ref", "-d", "refs/remotes/o/main"][..],
        ),
    ] {
        fx.git(keep);
        let preview = reset_preview(&fx.runner, &base).unwrap();
        assert!(preview.unreachable.is_empty(), "{keep:?}");
        fx.git(undo);
    }
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fx.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        linked.to_str().unwrap(),
        &tip,
    ]);
    assert!(
        reset_preview(&fx.runner, &base)
            .unwrap()
            .unreachable
            .is_empty()
    );
    fx.git(&["worktree", "remove", "--force", linked.to_str().unwrap()]);
    assert_eq!(
        reset_preview(&fx.runner, &base).unwrap().unreachable.len(),
        4
    );

    run(&fx, &target, ResetMode::Hard);
    assert_eq!(fx.read("plain"), "p\n");
    assert_eq!(fx.read("dir/tracked"), "t\n");
    assert_eq!(fx.read("harmless"), "h\n");
    assert_eq!(fx.read("f"), "f\n");
}

#[test]
fn a_directory_of_tracked_files_is_no_untracked_loss() {
    let mut fx = Fx::new();
    let target = fx.change("name", "a file\n", "file");
    fx.git(&["rm", "-q", "name"]);
    fx.write("name/inner", "tracked\n");
    fx.git(&["add", "-A"]);
    fx.commit("directory");
    let preview = reset_preview(&fx.runner, &target).unwrap();
    assert!(preview.overwritten_untracked.is_empty(), "{preview:?}");
    fx.write("name/more", "untracked\n");
    let preview = reset_preview(&fx.runner, &target).unwrap();
    assert_eq!(preview.overwritten_untracked, [PathBuf::from("name")]);
}

/// `main` checked out two commits on; `behind` at the base; `side` diverged.
fn branches() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "f\n", "base");
    fx.git(&["branch", "behind"]);
    fx.git(&["checkout", "-q", "-b", "side"]);
    fx.change("s", "s\n", "side");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main");
    fx
}

#[test]
fn another_branch_moves_forward_or_with_force() {
    let fx = branches();
    let base = fx.rev("behind");
    let before = fx.snapshot();
    let moved = move_branch(&fx.runner, "behind", "main", false).unwrap();
    assert_eq!(moved.old.to_string(), base);
    assert_eq!(moved.new.to_string(), fx.head());
    assert_eq!(fx.rev("behind"), fx.head());

    let side = fx.rev("side");
    let message = refused(move_branch(&fx.runner, "side", "main", false));
    assert!(message.contains("fast-forward"), "{message}");
    assert_eq!(fx.rev("side"), side);
    let moved = move_branch(&fx.runner, "refs/heads/side", "main", true).unwrap();
    assert_eq!(moved.old.to_string(), side);
    assert_eq!(fx.rev("side"), fx.head());
    // Nothing but the refs changed.
    assert_eq!(fx.snapshot(), before);

    for bad in ["no-such", "-d", "main~1", "origin/main"] {
        refused(move_branch(&fx.runner, bad, "main", true));
    }
    refused(move_branch(&fx.runner, "behind", "--delete", true));
}

#[test]
fn a_checked_out_branch_does_not_move() {
    let fx = branches();
    let message = refused(move_branch(&fx.runner, "main", "side", true));
    assert!(message.contains("checked out"), "{message}");

    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fx.git(&["worktree", "add", "-q", linked.to_str().unwrap(), "side"]);
    let side = fx.rev("side");
    let message = refused(move_branch(&fx.runner, "side", "main", true));
    assert!(message.contains("linked"), "{message}");
    assert_eq!(fx.rev("side"), side);
    let found = branch_checked_out_in(&fx.runner, "side").unwrap().unwrap();
    assert_eq!(super::canon(&found), super::canon(&linked));
    // Seen from there too.
    refused(move_branch(&runner(&linked), "main", "side", true));
    assert_eq!(branch_checked_out_in(&fx.runner, "behind").unwrap(), None);
}

#[test]
fn a_branch_being_rebased_or_bisected_does_not_move() {
    let fx = branches();
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fx.git(&["worktree", "add", "-q", linked.to_str().unwrap(), "side"]);
    let out = super::git_cmd(&linked)
        .args([
            "rebase",
            "-q",
            "--exec",
            "false",
            "--force-rebase",
            "behind",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "the rebase stops");
    let found = branch_checked_out_in(&fx.runner, "side").unwrap().unwrap();
    assert_eq!(super::canon(&found), super::canon(&linked));
    refused(move_branch(&fx.runner, "side", "main", true));

    fx.git(&["branch", "-q", "bisected", "main"]);
    fx.git(&["checkout", "-q", "bisected"]);
    fx.git(&["bisect", "start", "HEAD", "HEAD~1"]);
    fx.git(&["checkout", "-q", "--detach"]);
    let found = branch_checked_out_in(&fx.runner, "bisected").unwrap();
    assert_eq!(
        found.map(|p| super::canon(&p)),
        Some(super::canon(Path::new(&fx.root)))
    );
    refused(move_branch(&fx.runner, "bisected", "behind", true));
}

#[test]
fn files_git_was_told_to_overlook_are_previewed() {
    let mut fx = Fx::new();
    fx.change("a", "1\n", "a");
    fx.change("s", "1\n", "s");
    fx.change("t", "1\n", "t");
    fx.change("u", "1\n", "u");
    fx.git(&["update-index", "--assume-unchanged", "a", "u"]);
    fx.git(&["update-index", "--skip-worktree", "s", "t"]);
    fx.write("a", "local\n");
    fx.write("s", "local\n");
    let preview = reset_preview(&fx.runner, "HEAD").unwrap();
    // `--hard` overwrites the assumed one; a skipped one is left alone while the target has the
    // same file, and unchanged files are nothing to warn about.
    assert_eq!(preview.uncommitted, [PathBuf::from("a")]);
    // The bits are still set.
    assert_eq!(fx.git(&["ls-files", "-v"]), "h a\nS s\nS t\nh u");
    let preview = reset_preview(&fx.runner, "HEAD~2").unwrap();
    assert_eq!(
        preview.uncommitted,
        [PathBuf::from("a")],
        "`s` is the same there"
    );
    let preview = reset_preview(&fx.runner, "HEAD~3").unwrap();
    assert_eq!(
        preview.uncommitted,
        [PathBuf::from("a"), PathBuf::from("s")]
    );
    run(&fx, "HEAD", ResetMode::Hard);
    assert_eq!(
        (fx.read("a"), fx.read("s")),
        ("1\n".into(), "local\n".into())
    );
}

#[test]
fn a_hard_reset_names_what_took_the_place_of_a_tracked_file() {
    for hide in [false, true] {
        let mut fx = Fx::new();
        std::fs::create_dir_all(fx.path("d")).unwrap();
        fx.change("d/y", "1\n", "y");
        fx.change("x", "1\n", "x");
        if hide {
            fx.git(&["update-index", "--assume-unchanged", "x", "d/y"]);
        }
        std::fs::remove_file(fx.path("x")).unwrap();
        std::fs::create_dir(fx.path("x")).unwrap();
        fx.write("x/notes", "only\n");
        std::fs::remove_dir_all(fx.path("d")).unwrap();
        fx.write("d", "only\n");
        let preview = reset_preview(&fx.runner, "HEAD").unwrap();
        assert_eq!(
            preview.uncommitted,
            [PathBuf::from("d/y"), PathBuf::from("x")],
            "{hide}"
        );
        assert_eq!(
            preview.overwritten_untracked,
            [PathBuf::from("d"), PathBuf::from("x")],
            "{hide}"
        );
    }
}

#[test]
fn a_stash_does_not_keep_commits_reachable() {
    let mut fx = Fx::new();
    fx.change("f", "1\n", "one");
    fx.change("f", "2\n", "two");
    fx.write("f", "3\n");
    fx.git(&["stash", "push", "-q"]);
    let preview = reset_preview(&fx.runner, "HEAD~1").unwrap();
    let subjects: Vec<_> = preview.unreachable.iter().map(|c| &*c.subject).collect();
    assert_eq!(subjects, ["two"]);
}

#[test]
fn a_branch_a_rebase_will_update_is_held() {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("g", "1\n", "g");
    fx.git(&["branch", "mid"]);
    fx.change("h", "1\n", "h");
    fx.git(&[
        "-c",
        "sequence.editor=sed -i 1ibreak",
        "rebase",
        "-q",
        "-i",
        "--update-refs",
        "main",
    ]);
    let held = branch_checked_out_in(&fx.runner, "mid").unwrap();
    assert!(held.is_some());
    refused(move_branch(&fx.runner, "mid", "main", true));
}
