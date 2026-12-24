//! Submodules.

use std::path::{Path, PathBuf};

use gitext_git::{
    AddSubmodule, RemoteContext, SubmoduleRelation, SubmoduleStatus, SubmoduleUpdate,
    add_submodule, list_submodules, remove_submodule, submodule_change, submodule_head,
    submodule_summary, submodule_tree, superproject, sync_submodules, update_submodules,
};

use super::git_cmd;
use super::ops::{Fx, context, refused};

/// git refuses `file://` and local submodules unless it is allowed; the library never does that.
fn allowing(mut fx: Fx) -> Fx {
    fx.runner = fx.runner.clone().with_env("GIT_ALLOW_PROTOCOL", "file");
    fx
}

fn setup_git(dir: &Path, args: &[&str]) {
    let out = git_cmd(dir)
        .env("GIT_ALLOW_PROTOCOL", "file")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A repository with one commit of `file`.
fn library(name: &str) -> Fx {
    let mut fx = Fx::at(Some(name));
    fx.change("file", "1\n", "one");
    fx
}

fn superrepo() -> Fx {
    let mut fx = allowing(Fx::at(Some("super")));
    fx.change("own", "own\n", "own");
    fx
}

fn add(fx: &Fx, url: &Path, path: &str) -> gitext_git::Result<gitext_git::RemoteResult> {
    let options = AddSubmodule {
        url: url.into(),
        path: path.into(),
        ..AddSubmodule::default()
    };
    add_submodule(&fx.runner, &options, &context(), |_| {})
}

#[track_caller]
fn added(fx: &Fx, url: &Path, path: &str) {
    let result = add(fx, url, path).unwrap();
    assert!(result.success(), "{}", result.output_log);
}

fn statuses(fx: &Fx) -> Vec<(PathBuf, SubmoduleStatus)> {
    list_submodules(&fx.runner)
        .unwrap()
        .into_iter()
        .map(|s| (s.path, s.status))
        .collect()
}

fn update(fx: &Fx, options: &SubmoduleUpdate) {
    let result = update_submodules(&fx.runner, options, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
}

#[test]
fn added_listed_and_followed_through_its_states() {
    let mut lib = library("lib");
    let mut fx = superrepo();
    assert!(list_submodules(&fx.runner).unwrap().is_empty());
    // Without the user's permission git refuses a local submodule: the library does not give it.
    let mut strict = superrepo();
    strict.runner = strict
        .runner
        .clone()
        .with_env("GIT_ALLOW_PROTOCOL", "https");
    let result = add(&strict, &lib.root, "lib").unwrap();
    assert!(!result.success(), "{}", result.output_log);

    let options = AddSubmodule {
        url: lib.root.clone().into(),
        path: "sub dir/lib".into(),
        branch: Some("main".into()),
        force: false,
    };
    let result = add_submodule(&fx.runner, &options, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
    let list = list_submodules(&fx.runner).unwrap();
    assert_eq!(list.len(), 1);
    let sub = &list[0];
    assert_eq!(sub.name, "sub dir/lib");
    assert_eq!(sub.url.as_deref(), lib.root.to_str());
    assert_eq!(sub.branch.as_deref(), Some("main"));
    assert_eq!(sub.status, SubmoduleStatus::UpToDate);
    assert_eq!(sub.commit, sub.head);
    assert!(sub.describe.as_deref().is_some_and(|d| d.contains("main")));
    fx.commit("add lib");

    let path = Path::new("sub dir/lib");
    let inside = fx.path("sub dir/lib");
    std::fs::write(inside.join("file"), "changed\n").unwrap();
    let sub = list_submodules(&fx.runner).unwrap().remove(0);
    assert_eq!(sub.status, SubmoduleStatus::Modified);
    assert!(sub.modified && !sub.new_commits);
    let change = submodule_change(&fx.runner, path, false).unwrap().unwrap();
    assert_eq!(change.relation, SubmoduleRelation::SameCommit);
    assert!(change.dirty);

    setup_git(&inside, &["commit", "-q", "-am", "two"]);
    let sub = list_submodules(&fx.runner).unwrap().remove(0);
    assert_eq!(sub.status, SubmoduleStatus::NewCommits);
    assert_ne!(sub.commit, sub.head);
    let change = submodule_change(&fx.runner, path, false).unwrap().unwrap();
    assert_eq!(change.relation, SubmoduleRelation::FastForward);
    assert_eq!(
        (change.added, change.removed, change.dirty),
        (Some(1), Some(0), false)
    );
    assert_eq!(change.new_commit.unwrap().subject, "two");
    assert!(submodule_summary(&fx.runner, path).unwrap().contains("two"));
    assert_eq!(submodule_head(&fx.runner, path).unwrap(), sub.head);
    assert_eq!(submodule_change(&fx.runner, path, true).unwrap(), None);
    fx.git(&["add", "sub dir/lib"]);
    let staged = submodule_change(&fx.runner, path, true).unwrap().unwrap();
    assert_eq!(staged.relation, SubmoduleRelation::FastForward);
    fx.commit("lib two");
    setup_git(&inside, &["checkout", "-q", "HEAD~1"]);
    let change = submodule_change(&fx.runner, path, false).unwrap().unwrap();
    assert_eq!(change.relation, SubmoduleRelation::Rewind);

    update(&fx, &SubmoduleUpdate::default());
    assert_eq!(
        statuses(&fx),
        [(path.to_owned(), SubmoduleStatus::UpToDate)]
    );

    fx.git(&["submodule", "deinit", "-q", "-f", "--all"]);
    assert_eq!(
        statuses(&fx),
        [(path.to_owned(), SubmoduleStatus::NotInitialised)]
    );
    assert_eq!(submodule_head(&fx.runner, path).unwrap(), None);
    update(&fx, &SubmoduleUpdate::default());
    assert_eq!(statuses(&fx)[0].1, SubmoduleStatus::UpToDate);

    lib.change("file", "other\n", "moved");
    let url = lib.root.to_str().unwrap().to_owned() + "/.";
    fx.git(&[
        "config",
        "-f",
        ".gitmodules",
        "submodule.sub dir/lib.url",
        &url,
    ]);
    let result = sync_submodules(&fx.runner, &[], false, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(fx.git(&["config", "submodule.sub dir/lib.url"]), url);
}

#[test]
fn a_conflicted_submodule() {
    let lib = library("lib");
    let mut fx = superrepo();
    added(&fx, &lib.root, "lib");
    fx.commit("add lib");
    let inside = fx.path("lib");
    let commit_in = |branch: &str, content: &str| {
        setup_git(&inside, &["checkout", "-q", "-B", branch, "origin/main"]);
        std::fs::write(inside.join("file"), content).unwrap();
        setup_git(&inside, &["commit", "-q", "-am", branch]);
    };
    fx.git(&["checkout", "-q", "-b", "topic"]);
    commit_in("a", "a\n");
    fx.git(&["add", "lib"]);
    fx.commit("a");
    fx.git(&["checkout", "-q", "main"]);
    commit_in("b", "b\n");
    fx.git(&["add", "lib"]);
    fx.commit("b");
    fx.try_git(&["merge", "-q", "topic"]);
    let sub = list_submodules(&fx.runner).unwrap().remove(0);
    assert_eq!(sub.status, SubmoduleStatus::Conflicted);
    assert_eq!((sub.commit, sub.head), (None, None));
    assert_eq!(
        submodule_change(&fx.runner, "lib".as_ref(), false).unwrap(),
        None
    );
    assert!(
        submodule_head(&fx.runner, "lib".as_ref())
            .unwrap()
            .is_some()
    );
    let conflicts = gitext_git::list_conflicts(&fx.runner).unwrap();
    assert_eq!(conflicts[0].path, Path::new("lib"));
    // Staging what is checked out resolves it.
    gitext_git::stage_paths(&fx.runner, &["lib"]).unwrap();
    assert_eq!(statuses(&fx)[0].1, SubmoduleStatus::UpToDate);
}

#[test]
fn the_tree_and_its_superproject() {
    let leaf = library("leaf");
    let middle = allowing(library("middle"));
    added(&middle, &leaf.root, "deep/leaf");
    let mut middle = middle;
    middle.commit("add leaf");
    let mut fx = superrepo();
    added(&fx, &middle.root, "middle");
    fx.commit("add middle");

    // Not yet initialised below the first level.
    let tree = submodule_tree(&fx.runner).unwrap();
    assert!(tree.top_is_current && tree.superproject.is_none());
    assert!(!tree.submodules[0].children[0].initialised);
    update(&fx, &SubmoduleUpdate::default());

    let inner = fx.runner.in_dir(fx.path("middle/deep/leaf"));
    let parent = superproject(&inner).unwrap().unwrap();
    assert_eq!(parent.path, Path::new("deep/leaf"));
    assert_eq!(parent.work_tree, fx.path("middle").canonicalize().unwrap());
    assert_eq!(superproject(&fx.runner).unwrap(), None);

    let tree = submodule_tree(&inner).unwrap();
    assert_eq!(tree.top, fx.root.canonicalize().unwrap());
    assert!(!tree.top_is_current);
    assert_eq!(tree.top_branch.as_deref(), Some("main"));
    let middle_node = &tree.submodules[0];
    assert!(middle_node.initialised && !middle_node.current);
    assert_eq!(middle_node.branch.as_deref(), Some("main"));
    let leaf_node = &middle_node.children[0];
    assert_eq!(
        leaf_node.branch, None,
        "a submodule that update clones is detached"
    );
    assert!(leaf_node.current && leaf_node.initialised);
    assert_eq!(leaf_node.path, Path::new("deep/leaf"));
}

#[test]
fn removed_as_ge_does_it() {
    let one = library("one");
    let two = library("two");
    let mut fx = superrepo();
    added(&fx, &one.root, "one");
    added(&fx, &two.root, "sub/two");
    fx.commit("add both");

    refused(remove_submodule(&fx.runner, "own".as_ref()));
    // git will not edit a `.gitmodules` with unstaged changes: nothing happens.
    let modules = fx.read(".gitmodules");
    fx.write(".gitmodules", &format!("{modules}# mine\n"));
    assert!(remove_submodule(&fx.runner, "one".as_ref()).is_err());
    assert_eq!(statuses(&fx).len(), 2);
    assert!(fx.read(".gitmodules").ends_with("# mine\n"));
    fx.write(".gitmodules", &modules);

    remove_submodule(&fx.runner, "one".as_ref()).unwrap();
    assert!(fx.exists("one/file"), "nothing of it is deleted");
    assert!(fx.exists(".git/modules/one"));
    assert_eq!(fx.git(&["ls-files", "one"]), "");
    assert!(!fx.read(".gitmodules").contains("\"one\""));
    assert!(!fx.read(".git/config").contains("\"one\""));
    assert_eq!(fx.git(&["diff", "--name-only"]), "");
    assert_eq!(statuses(&fx).len(), 1);

    remove_submodule(&fx.runner, "sub/two".as_ref()).unwrap();
    assert!(!fx.exists(".gitmodules"));
    assert_eq!(fx.git(&["ls-files"]), "own");
}

#[test]
fn bad_input_and_passwords() {
    let fx = superrepo();
    let options = |url: &str, path: &str| AddSubmodule {
        url: url.into(),
        path: path.into(),
        ..AddSubmodule::default()
    };
    for bad in [
        options("", "a"),
        options("--upload-pack=x", "a"),
        options("x", "../a"),
        options("x", "/a"),
        options("x", ""),
    ] {
        refused(add_submodule(&fx.runner, &bad, &context(), |_| {}));
    }
    // Nothing listens there, and the password is in nothing that comes back.
    let url = "http://me:hunter2secret@127.0.0.1:1/r.git";
    let mut log = String::new();
    let result = add_submodule(
        &fx.runner,
        &options(url, "r"),
        &RemoteContext::default(),
        |e| {
            log.push_str(&format!("{e:?}"));
        },
    )
    .unwrap();
    assert!(!result.success());
    assert!(
        !result.output_log.contains("hunter2secret"),
        "{}",
        result.output_log
    );
    assert!(!log.contains("hunter2secret"), "{log}");

    let lib = library("lib");
    added(&fx, &lib.root, "lib");
    fx.git(&["config", "-f", ".gitmodules", "submodule.lib.url", url]);
    let listed = list_submodules(&fx.runner).unwrap().remove(0);
    assert_eq!(
        listed.url.as_deref(),
        Some("http://me:***@127.0.0.1:1/r.git")
    );
}
