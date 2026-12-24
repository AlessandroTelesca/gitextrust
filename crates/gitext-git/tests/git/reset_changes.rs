//! "Reset all" and "reset unstaged": the preview lists exactly what is destroyed.

use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;

use super::clean::tree;
use super::ops::{Fx, diverged};
use super::*;

use gitext_git::{
    Operation, ResetChangesPreview, ResetScope, preview_reset_changes, reset_changes,
};

const SCOPES: [ResetScope; 2] = [ResetScope::All, ResetScope::Unstaged];

fn remove(fx: &Fx, name: &str) {
    std::fs::remove_file(fx.path(name)).unwrap();
}

/// Every kind of change.
fn dirty() -> Fx {
    let mut fx = Fx::new();
    std::fs::create_dir_all(fx.path("dir")).unwrap();
    for name in [
        "staged", "unstaged", "both", "gone", "unadded", "renamed", "to-dir", "dir/file", "linked",
        "hidden", "same",
    ] {
        fx.write(name, &format!("{name}\n"));
    }
    fx.write("moved", "one\ntwo\nthree\nfour\n");
    fx.write(".gitignore", "*.log\n");
    fx.git(&["add", "-A"]);
    fx.commit("base");

    fx.write("staged", "changed\n");
    fx.write("both", "changed\n");
    fx.git(&["add", "staged", "both"]);
    fx.write("both", "changed again\n");
    fx.write("unstaged", "changed\n");
    remove(&fx, "gone");
    // Removed from the index, kept (and changed) on disk.
    fx.git(&["rm", "-q", "--cached", "unadded"]);
    fx.write("unadded", "precious\n");
    fx.git(&["mv", "renamed", "renamed-new"]);
    // Moved without telling git, but for the intent to add.
    std::fs::rename(fx.path("moved"), fx.path("moved-new")).unwrap();
    fx.git(&["add", "-N", "moved-new"]);
    // A directory where a file was, and a file where a directory was.
    remove(&fx, "to-dir");
    std::fs::create_dir_all(fx.path("to-dir/sub")).unwrap();
    fx.write("to-dir/sub/untracked", "u\n");
    fx.write("to-dir/ignored.log", "i\n");
    std::fs::remove_dir_all(fx.path("dir")).unwrap();
    fx.write("dir", "a file now\n");
    remove(&fx, "linked");
    std::os::unix::fs::symlink("same", fx.path("linked")).unwrap();
    fx.git(&["update-index", "--assume-unchanged", "hidden"]);
    fx.write("hidden", "hidden change\n");
    fx.write("added", "added\n");
    fx.write("tentative", "tentative\n");
    fx.git(&["add", "added"]);
    fx.git(&["add", "-N", "tentative"]);
    fx.write("new", "untracked\n");
    std::fs::create_dir_all(fx.path("newdir/deeper")).unwrap();
    fx.write("newdir/deeper/new", "untracked\n");
    fx.write("trace.log", "ignored\n");
    fx
}

/// The files and links that are gone or different.
fn damaged(before: &[(Vec<u8>, Vec<u8>)], root: &Path) -> BTreeSet<Vec<u8>> {
    let after = tree(root);
    before
        .iter()
        .filter(|(name, _)| !name.ends_with(b"/"))
        .filter(|(name, content)| after.get(name) != Some(content))
        .map(|(name, _)| name.clone())
        .collect()
}

fn texts<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Vec<String> {
    names
        .into_iter()
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect()
}

fn paths(list: &[PathBuf]) -> Vec<&str> {
    list.iter().map(|p| p.to_str().unwrap()).collect()
}

/// Resets, and checks that what was damaged is what the preview said.
fn run(fx: &Fx, scope: ResetScope, delete: bool) -> ResetChangesPreview {
    let label = format!("{scope:?}, delete {delete}");
    let before: Vec<_> = tree(&fx.root).into_iter().collect();
    let preview = preview_reset_changes(&fx.runner, scope).unwrap();
    assert_eq!(
        tree(&fx.root).into_iter().collect::<Vec<_>>(),
        before,
        "the preview changed"
    );
    let report = reset_changes(&fx.runner, &preview, delete)
        .unwrap()
        .unwrap();
    assert!(report.failed.is_empty(), "{label}: {report:?}");
    let damaged = damaged(&before, &fx.root);
    let lost: BTreeSet<Vec<u8>> = preview
        .lost(delete)
        .iter()
        .map(|p| p.as_os_str().as_bytes().to_vec())
        .collect();
    // Listed files that are not there were deletions, which are undone.
    let listed_and_there: BTreeSet<Vec<u8>> = lost
        .iter()
        .filter(|n| before.iter().any(|(name, _)| name == *n))
        .cloned()
        .collect();
    assert_eq!(
        texts(damaged.iter().map(Vec::as_slice)),
        texts(listed_and_there.iter().map(Vec::as_slice)),
        "{label}"
    );
    preview
}

#[test]
fn all_changes_go_and_only_the_listed_files_are_touched() {
    for delete in [false, true] {
        let fx = dirty();
        let preview = run(&fx, ResetScope::All, delete);
        assert_eq!(
            paths(&preview.changed),
            [
                "both", "dir/file", "gone", "hidden", "linked", "moved", "renamed", "staged",
                "to-dir", "unadded", "unstaged"
            ]
        );
        assert_eq!(
            paths(&preview.added),
            ["added", "moved-new", "renamed-new", "tentative"]
        );
        assert_eq!(
            paths(&preview.overwritten),
            [
                "dir",
                "to-dir/ignored.log",
                "to-dir/sub/untracked",
                "unadded"
            ]
        );
        assert!(preview.has_changes() && preview.has_new_files());
        for name in ["staged", "both", "unadded", "gone", "renamed", "hidden"] {
            assert_eq!(fx.read(name), format!("{name}\n"), "{name}");
        }
        assert_eq!(fx.read("dir/file"), "dir/file\n");
        assert_eq!(fx.read("to-dir"), "to-dir\n");
        assert!(!fx.exists("added") && !fx.exists("renamed-new") && !fx.exists("tentative"));
        assert_eq!(fx.exists("new"), !delete);
        assert_eq!(fx.exists("newdir"), !delete);
        assert!(fx.exists("trace.log"));
        let left = fx.git(&["status", "--porcelain", "--untracked-files=all"]);
        assert_eq!(
            left,
            if delete {
                ""
            } else {
                "?? new\n?? newdir/deeper/new"
            }
        );
    }
}

#[test]
fn unstaged_changes_go_and_the_index_stays() {
    for delete in [false, true] {
        let fx = dirty();
        let staged = fx.git(&["diff", "--cached", "--name-status"]);
        let preview = run(&fx, ResetScope::Unstaged, delete);
        assert_eq!(
            paths(&preview.changed),
            [
                "both", "dir/file", "gone", "linked", "moved", "to-dir", "unstaged"
            ]
        );
        assert_eq!(paths(&preview.added), ["moved-new", "tentative"]);
        assert_eq!(
            paths(&preview.overwritten),
            ["dir", "to-dir/ignored.log", "to-dir/sub/untracked"]
        );
        assert_eq!(fx.read("both"), "changed\n");
        assert_eq!(fx.read("staged"), "changed\n");
        assert_eq!(fx.read("moved"), "one\ntwo\nthree\nfour\n");
        assert_eq!(fx.read("to-dir"), "to-dir\n");
        // Left alone, unlike git checkout.
        assert_eq!(fx.read("hidden"), "hidden change\n");
        assert_eq!(fx.exists("tentative"), !delete);
        assert_eq!(fx.exists("new"), !delete);
        // Removed from the index, so an untracked file.
        assert_eq!(fx.exists("unadded"), !delete);
        if !delete {
            assert_eq!(fx.read("tentative"), "tentative\n");
            assert_eq!(fx.read("unadded"), "precious\n");
        }
        assert_eq!(fx.git(&["diff", "--cached", "--name-status"]), staged);
    }
}

#[test]
fn a_restored_gitignore_does_not_cost_more_files() {
    for scope in SCOPES {
        let mut fx = Fx::new();
        fx.write(".gitignore", "*.log\n");
        fx.git(&["add", "-A"]);
        fx.commit("base");
        fx.write(".gitignore", "secret\n");
        fx.write("secret", "keep me\n");
        fx.write("a.log", "now untracked\n");
        let preview = run(&fx, scope, true);
        assert_eq!(paths(&preview.changed), [".gitignore"]);
        // git clean after the reset would delete `secret`.
        assert_eq!(fx.read("secret"), "keep me\n", "{scope:?}");
        assert!(!fx.exists("a.log"));
    }
}

#[test]
fn nothing_happens_if_more_would_be_lost_than_shown() {
    for scope in SCOPES {
        let fx = dirty();
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.write("same", "edited after the preview\n");
        let before = tree(&fx.root);
        let outdated = reset_changes(&fx.runner, &preview, true)
            .unwrap()
            .unwrap_err();
        assert!(outdated.0.changed.contains(&PathBuf::from("same")));
        assert_eq!(tree(&fx.root), before, "{scope:?}");

        // A file in the new directory in place of a tracked one.
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.write("to-dir/later", "l\n");
        assert!(reset_changes(&fx.runner, &preview, false).unwrap().is_err());
        assert!(fx.exists("to-dir/later"));

        // HEAD moved.
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.git(&["commit", "-q", "--allow-empty", "--only", "-m", "other"]);
        assert!(reset_changes(&fx.runner, &preview, false).unwrap().is_err());
    }
}

#[test]
fn a_listed_file_written_after_the_preview_is_not_lost() {
    for scope in SCOPES {
        let fx = dirty();
        // The same paths as shown, but other content.
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.write("unstaged", "typed while the question was open\n");
        let before = tree(&fx.root);
        let outdated = reset_changes(&fx.runner, &preview, false)
            .unwrap()
            .unwrap_err();
        assert_eq!(tree(&fx.root), before, "{scope:?}");
        // Asked again with the new list, it goes ahead.
        reset_changes(&fx.runner, &outdated.0, false)
            .unwrap()
            .unwrap();
        assert_eq!(fx.read("unstaged"), "unstaged\n");

        // An untracked file only counts if new files are deleted.
        let fx = dirty();
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.write("new", "typed while the question was open\n");
        assert!(reset_changes(&fx.runner, &preview, true).unwrap().is_err());
        assert_eq!(fx.read("new"), "typed while the question was open\n");
        reset_changes(&fx.runner, &preview, false).unwrap().unwrap();
        assert_eq!(fx.read("new"), "typed while the question was open\n");
    }

    // What is staged counts too: the file is the same, the index is not.
    let fx = dirty();
    let preview = preview_reset_changes(&fx.runner, ResetScope::All).unwrap();
    let blob = fx.git(&["rev-parse", "HEAD:same"]);
    let entry = format!("100644,{},staged", blob.trim());
    fx.git(&["update-index", "--cacheinfo", &entry]);
    assert!(reset_changes(&fx.runner, &preview, false).unwrap().is_err());
}

#[test]
fn untracked_files_made_after_the_preview_stay() {
    for scope in SCOPES {
        let fx = dirty();
        let preview = preview_reset_changes(&fx.runner, scope).unwrap();
        fx.write("later", "l\n");
        fx.write("newdir/later", "l\n");
        reset_changes(&fx.runner, &preview, true).unwrap().unwrap();
        assert!(fx.exists("later") && fx.exists("newdir/later"), "{scope:?}");
        assert!(!fx.exists("new") && !fx.exists("newdir/deeper"));
    }
}

#[test]
fn a_clean_work_tree_and_an_unborn_branch() {
    let mut fx = Fx::new();
    for scope in SCOPES {
        let preview = run(&fx, scope, true);
        assert!(!preview.has_changes() && !preview.has_new_files());
        assert_eq!(preview.head, None);
    }
    fx.write("staged", "s\n");
    fx.git(&["add", "staged"]);
    fx.write("untracked", "u\n");
    let preview = run(&fx, ResetScope::Unstaged, false);
    assert!(!preview.has_changes());
    assert_eq!(fx.read("staged"), "s\n");
    let preview = run(&fx, ResetScope::All, false);
    assert_eq!(paths(&preview.added), ["staged"]);
    assert!(!fx.exists("staged") && fx.exists("untracked"));

    fx.commit("base");
    for scope in SCOPES {
        let preview = run(&fx, scope, false);
        assert!(!preview.has_changes() && preview.has_new_files());
    }
}

#[test]
fn a_conflicted_merge() {
    let conflicted = || -> Fx {
        let fx = diverged();
        fx.try_git(&["merge", "topic"]);
        assert!(!fx.conflicted().is_empty());
        fx
    };
    let fx = conflicted();
    let index = fx.git(&["ls-files", "-s"]);
    let preview = run(&fx, ResetScope::Unstaged, false);
    assert_eq!(preview.operation, Some(Operation::Merge));
    assert!(!preview.conflicted.is_empty());
    assert_eq!(fx.git(&["ls-files", "-s"]), index);
    assert!(!fx.conflicted().is_empty());

    let fx = conflicted();
    let preview = run(&fx, ResetScope::All, false);
    assert!(!preview.changed.is_empty());
    assert!(fx.state().is_none());
    assert_eq!(fx.git(&["status", "--porcelain"]), "");
}

#[test]
fn submodules_are_not_entered() {
    let mut lib = Fx::new();
    lib.change("f", "1\n", "one");
    let mut fx = Fx::new();
    fx.commit("base");
    let url = lib.root.to_str().unwrap();
    fx.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        url,
        "sub",
    ]);
    fx.commit("sub");
    fx.git(&["config", "submodule.recurse", "true"]);
    fx.write("sub/f", "work in the submodule\n");
    for scope in SCOPES {
        let preview = run(&fx, scope, true);
        assert!(!preview.has_changes(), "{scope:?}: {preview:?}");
        assert_eq!(fx.read("sub/f"), "work in the submodule\n");
    }
}

#[test]
fn something_in_the_place_of_a_hidden_file_is_listed() {
    for delete in [false, true] {
        let mut fx = Fx::new();
        std::fs::create_dir_all(fx.path("d")).unwrap();
        for name in ["x", "d/y"] {
            fx.write(name, "base\n");
        }
        fx.write(".gitignore", "*.log\n");
        fx.git(&["add", "-A"]);
        fx.commit("base");
        fx.git(&["update-index", "--assume-unchanged", "x", "d/y"]);
        remove(&fx, "x");
        std::fs::create_dir_all(fx.path("x/deeper")).unwrap();
        fx.write("x/notes", "only\n");
        fx.write("x/deeper/trace.log", "only\n");
        std::fs::remove_dir_all(fx.path("d")).unwrap();
        fx.write("d", "only\n");
        let preview = run(&fx, ResetScope::All, delete);
        assert_eq!(paths(&preview.changed), ["d/y", "x"]);
        assert_eq!(
            paths(&preview.overwritten),
            ["d", "x/deeper/trace.log", "x/notes"]
        );
    }
}

#[test]
fn a_file_in_the_place_of_a_submodule_is_listed() {
    for flag in ["--no-assume-unchanged", "--assume-unchanged"] {
        let mut fx = Fx::new();
        let head = fx.change("f", "1\n", "one");
        fx.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},sub"),
        ]);
        fx.git(&["commit", "-q", "-m", "gitlink"]);
        fx.git(&["update-index", flag, "sub"]);
        fx.write("sub", "only\n");
        let preview = run(&fx, ResetScope::All, false);
        assert_eq!(paths(&preview.changed), ["sub"], "{flag}");
    }
}
