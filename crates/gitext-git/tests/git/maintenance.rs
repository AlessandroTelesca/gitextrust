//! gc, lost objects and the index lock.

use std::process::{Command, Stdio};

use gitext_git::{
    LostKind, LostObject, LostOptions, LostState, delete_index_lock, delete_lost_found_tags, gc,
    index_locks, lost_file_name, lost_object_content, lost_objects, prune_lost_objects,
    repository_config_path, save_blob, save_lost_objects, tag_lost_objects,
};

use super::git_cmd;
use super::ops::{Fx, context, refused};

/// A commit, a blob and an annotated tag that nothing refers to any more.
fn with_lost_things() -> (Fx, String) {
    let mut fx = Fx::new();
    fx.change("a", "a\n", "base");
    let lost = fx.change("a", "b\n", "lost commit");
    fx.git(&["tag", "-a", "-m", "tag message", "v1"]);
    fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let id = fx.rev("v1");
    fx.git(&["update-ref", "-d", "refs/tags/v1"]);
    assert_ne!(id, lost);
    fx.write("loose", "#!/bin/sh\nforgotten\n");
    fx.git(&["add", "loose"]);
    fx.git(&["rm", "-q", "--cached", "loose"]);
    std::fs::remove_file(fx.path("loose")).unwrap();
    (fx, lost)
}

fn find(fx: &Fx, options: LostOptions) -> Vec<LostObject> {
    let found = lost_objects(&fx.runner, options, &context(), |_| {}).unwrap();
    assert!(found.result.success(), "{}", found.result.output_log);
    found.objects
}

#[test]
fn lost_objects_are_found_and_brought_back() {
    let (fx, lost) = with_lost_things();
    let objects = find(&fx, LostOptions::default());
    let tag = objects.iter().find(|o| o.kind == LostKind::Tag).unwrap();
    assert_eq!(tag.tag_name.as_deref(), Some("v1"));
    assert_eq!(tag.subject, "v1: tag message");
    assert_eq!(tag.author, "Carl Committer");
    assert_eq!(tag.parent.map(|p| p.to_hex()).as_ref(), Some(&lost));
    let blob = objects.iter().find(|o| o.kind == LostKind::Blob).unwrap();
    assert_eq!(blob.state, LostState::Dangling);
    assert!(blob.date.is_some());
    let content = lost_object_content(&fx.runner, blob.id, LostKind::Blob).unwrap();
    assert!(lost_file_name(blob.id, &content).ends_with(".sh"));
    save_blob(&fx.runner, blob.id, &fx.path("back.sh")).unwrap();
    assert_eq!(fx.read("back.sh"), "#!/bin/sh\nforgotten\n");

    // The commit is held by the tag object; all unreachable ones list it too.
    let all = LostOptions {
        unreachable: true,
        ..LostOptions::default()
    };
    let objects = find(&fx, all);
    let commit = objects.iter().find(|o| o.kind == LostKind::Commit).unwrap();
    assert_eq!(commit.id.to_hex(), lost);
    assert_eq!(commit.subject, "lost commit");
    assert_eq!(commit.author, "Ada Author");
    assert!(commit.date.is_some() && commit.parent.is_some());
    let patch = lost_object_content(&fx.runner, commit.id, LostKind::Commit).unwrap();
    assert!(String::from_utf8_lossy(&patch).contains("+b\n"));

    let tag = objects.iter().find(|o| o.kind == LostKind::Tag).unwrap();
    assert_eq!(
        tag_lost_objects(&fx.runner, &[commit, tag]).unwrap(),
        ["LOST_FOUND_1", "LOST_FOUND_v1"]
    );
    // Existing ones are not moved.
    assert_eq!(
        tag_lost_objects(&fx.runner, &[commit, tag]).unwrap(),
        ["LOST_FOUND_2", "LOST_FOUND_3"]
    );
    assert_eq!(fx.rev("LOST_FOUND_1"), lost);
    let mut deleted = delete_lost_found_tags(&fx.runner).unwrap();
    deleted.sort();
    assert_eq!(deleted.len(), 4);
    assert_eq!(fx.git(&["tag"]), "");
}

#[test]
fn saved_and_pruned() {
    let (fx, lost) = with_lost_things();
    let (result, dir) = save_lost_objects(&fx.runner, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert!(dir.join("other").read_dir().unwrap().next().is_some());
    let prune = || prune_lost_objects(&fx.runner, &context(), |_| {}).unwrap();
    // The reflog still holds the commit for prune.
    assert!(prune().success());
    assert_eq!(fx.rev(&lost), lost);
    fx.git(&["reflog", "expire", "--expire=now", "--all"]);
    let done = prune();
    assert!(done.success(), "{}", done.output_log);
    let left = git_cmd(&fx.root)
        .args(["cat-file", "-e", &lost])
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!left.success());
    assert!(gc(&fx.runner, &context(), |_| {}).unwrap().success());
    assert_eq!(
        repository_config_path(&fx.runner).unwrap(),
        fx.path(".git/config")
    );
}

/// A git that waits for its input, in the work tree.
struct Busy(std::process::Child);

impl Busy {
    fn in_tree(fx: &Fx) -> Busy {
        let child = Command::new("git")
            .current_dir(&fx.root)
            .args(["hash-object", "--stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Busy(child)
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_lock_in_use_is_not_deleted() {
    let mut fx = Fx::new();
    fx.change("a", "a\n", "a");
    assert!(index_locks(&fx.runner, true).unwrap().is_empty());
    fx.write(".git/index.lock", "");
    let locks = index_locks(&fx.runner, false).unwrap();
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0].path, fx.path(".git/index.lock"));
    assert!(locks[0].age.is_some_and(|age| age.as_secs() < 60));
    assert!(locks[0].users.is_empty(), "{:?}", locks[0].users);

    let busy = Busy::in_tree(&fx);
    let pid = busy.0.id();
    let seen = index_locks(&fx.runner, false).unwrap();
    assert!(
        seen[0].users.iter().any(|p| p.pid == pid),
        "{:?}",
        seen[0].users
    );
    refused(delete_index_lock(&locks[0], false));
    assert!(fx.exists(".git/index.lock"));
    drop(busy);

    // A new lock is not the one that was looked at.
    std::fs::remove_file(fx.path(".git/index.lock")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    fx.write(".git/index.lock", "x");
    refused(delete_index_lock(&locks[0], true));
    let locks = index_locks(&fx.runner, false).unwrap();
    assert!(delete_index_lock(&locks[0], false).unwrap());
    assert!(!fx.exists(".git/index.lock"));
    assert!(!delete_index_lock(&locks[0], false).unwrap());
}
