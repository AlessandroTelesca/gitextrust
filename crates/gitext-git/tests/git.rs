//! Integration tests for gitext-git against throw-away repositories built with the real `git`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use gitext_git::{
    CommandCache, GitError, GitRunner, LogEvent, LogOptions, LogReader, LogTask, ObjectId, RefKind,
    RefsSnapshot, Revision, SortOrder, discover, read_revision,
};

/// A temporary repository. Commits get strictly increasing, fixed dates.
struct Repo {
    dir: tempfile::TempDir,
    clock: i64,
}

fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Author")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Carl Committer")
        .env("GIT_COMMITTER_EMAIL", "carl@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE");
    c
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = git_cmd(dir).args(args).output().expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

impl Repo {
    fn new() -> Repo {
        let dir = tempfile::tempdir().expect("tempdir");
        let r = Repo {
            dir,
            clock: 1_600_000_000,
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> String {
        git_in(self.path(), args)
    }

    /// An empty commit with the given message; returns its id.
    fn commit(&mut self, msg: &str) -> ObjectId {
        self.clock += 100;
        let date = format!("{} +0000", self.clock);
        let out = git_cmd(self.path())
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .args([
                "commit",
                "-q",
                "--allow-empty",
                "--allow-empty-message",
                "-m",
                msg,
            ])
            .output()
            .expect("git commit");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        self.head()
    }

    fn head(&self) -> ObjectId {
        self.git(&["rev-parse", "HEAD"]).parse().unwrap()
    }

    fn runner(&self) -> GitRunner {
        GitRunner::new(self.path())
    }

    fn read_all(&self, options: &LogOptions) -> (Vec<Revision>, std::sync::Arc<RefsSnapshot>) {
        let mut reader = LogReader::open(&self.runner(), options).unwrap();
        let revs: Vec<Revision> = reader.by_ref().map(|r| r.unwrap()).collect();
        assert_eq!(reader.parse_errors(), 0);
        (revs, reader.refs().clone())
    }
}

/// A repository with `n` linear commits made by `git fast-import` (fast), 'main' checked out.
fn big_repo(n: usize) -> Repo {
    let r = Repo::new();
    let mut script = String::new();
    for i in 1..=n {
        let msg = format!("commit number {i}\n\nsome body text to make the record longer\n");
        script.push_str(&format!(
            "commit refs/heads/main\nmark :{i}\ncommitter T <t@example.com> {} +0000\ndata {}\n{msg}\n",
            1_600_000_000 + i as i64,
            msg.len()
        ));
        if i > 1 {
            script.push_str(&format!("from :{}\n", i - 1));
        }
        script.push('\n');
    }
    let mut child = git_cmd(r.path())
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    r
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

#[test]
fn linear_history_newest_first_with_head_and_branch() {
    let mut r = Repo::new();
    let a = r.commit("first");
    let b = r.commit("second");
    let c = r.commit("third");
    let (revs, refs) = r.read_all(&LogOptions::default());
    let ids: Vec<_> = revs.iter().map(|x| x.id).collect();
    assert_eq!(ids, [c, b, a]);
    assert_eq!(revs[0].parents, [b]);
    assert_eq!(revs[1].parents, [a]);
    assert!(revs[2].parents.is_empty());
    assert_eq!(revs[2].subject, "first");
    assert_eq!(revs[2].commit_time, 1_600_000_100);
    assert_eq!(revs[2].author_time, 1_600_000_100);
    assert_eq!(&*revs[0].author, "Ada Author");
    assert_eq!(&*revs[0].author_email, "ada@example.com");
    assert_eq!(&*revs[0].committer, "Carl Committer");
    assert_eq!(&*revs[0].committer_email, "carl@example.com");
    assert!(!revs[0].has_multiline_message && revs[0].body.is_none());
    assert_eq!(revs[0].tree.to_hex(), r.git(&["rev-parse", "HEAD^{tree}"]));
    // HEAD / branch decoration.
    assert!(revs[0].is_head && !revs[1].is_head);
    assert_eq!(refs.head.branch_short_name(), Some("main"));
    assert!(!refs.head.is_detached());
    assert_eq!(revs[0].refs.len(), 1);
    assert_eq!(revs[0].refs[0].full_name, "refs/heads/main");
    assert!(revs[0].refs[0].is_checked_out);
    assert_eq!(revs[0].refs[0].kind, RefKind::LocalBranch);
    assert!(revs[1].refs.is_empty());
}

#[test]
fn merge_has_two_parents_and_branch_refs() {
    let mut r = Repo::new();
    let base = r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    let f1 = r.commit("feature work");
    r.git(&["checkout", "-q", "main"]);
    let m1 = r.commit("main work");
    r.clock += 100;
    let date = format!("{} +0000", r.clock);
    let out = git_cmd(r.path())
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let merge = r.head();

    let (revs, refs) = r.read_all(&LogOptions::default());
    assert_eq!(revs.len(), 4);
    assert_eq!(revs[0].id, merge);
    assert_eq!(
        revs[0].parents,
        [m1, f1],
        "first parent is the branch merged into"
    );
    assert_eq!(revs[0].subject, "Merge feature");
    assert!(revs.iter().any(|x| x.id == base && x.parents.is_empty()));
    let feature = refs
        .refs
        .iter()
        .find(|x| x.full_name == "refs/heads/feature")
        .unwrap();
    assert_eq!(feature.target, f1);
    assert!(!feature.is_checked_out);
    let on_f1 = revs.iter().find(|x| x.id == f1).unwrap();
    assert_eq!(on_f1.refs.len(), 1);

    // --topo-order never shows a parent before its children.
    let (topo, _) = r.read_all(&LogOptions {
        sort: SortOrder::Topology,
        ..LogOptions::default()
    });
    let expected = r.git(&["log", "--all", "--topo-order", "--format=%H"]);
    let got: Vec<String> = topo.iter().map(|x| x.id.to_hex()).collect();
    assert_eq!(got.join("\n"), expected);
}

#[test]
fn tags_lightweight_annotated_and_remote_branches() {
    let mut r = Repo::new();
    let a = r.commit("one");
    let b = r.commit("two");
    r.git(&["tag", "light", &a.to_hex()]);
    r.git(&[
        "-c",
        "tag.gpgSign=false",
        "tag",
        "-a",
        "annotated",
        "-m",
        "release",
        &b.to_hex(),
    ]);
    let tag_obj: ObjectId = r
        .git(&["rev-parse", "refs/tags/annotated"])
        .parse()
        .unwrap();
    assert_ne!(tag_obj, b);
    r.git(&["update-ref", "refs/remotes/origin/main", &b.to_hex()]);
    r.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    r.git(&["update-ref", "refs/remotes/up/dev", &a.to_hex()]);
    r.git(&[
        "symbolic-ref",
        "refs/remotes/up/HEAD",
        "refs/remotes/up/dev",
    ]);
    r.git(&["update-ref", "refs/notes/commits", &a.to_hex()]);

    let (revs, snap) = r.read_all(&LogOptions::default());
    let by_id = |id: ObjectId| revs.iter().find(|x| x.id == id).unwrap();
    let names = |rev: &Revision| {
        rev.refs
            .iter()
            .map(|x| x.full_name.clone())
            .collect::<Vec<_>>()
    };

    // The annotated tag decorates the commit, not the tag object.
    assert_eq!(
        names(by_id(b)),
        [
            "refs/heads/main",
            "refs/remotes/origin/main",
            "refs/tags/annotated"
        ]
    );
    let ann = snap
        .refs
        .iter()
        .find(|x| x.kind == RefKind::Tag && x.short_name() == "annotated")
        .unwrap();
    assert_eq!(ann.target, b);
    assert_eq!(ann.tag_object, Some(tag_obj));
    assert!(ann.is_annotated_tag());
    // Lightweight tag. origin/HEAD is hidden because origin/main is on the same commit, and so is
    // up/HEAD because up/dev is.
    assert_eq!(names(by_id(a)), ["refs/remotes/up/dev", "refs/tags/light"]);
    let light = snap
        .refs
        .iter()
        .find(|x| x.short_name() == "light")
        .unwrap();
    assert!(!light.is_annotated_tag());
    assert_eq!(
        snap.refs
            .iter()
            .find(|x| x.short_name() == "origin/main")
            .unwrap()
            .remote(),
        Some("origin")
    );
    // Notes refs are off by default.
    assert!(
        snap.refs
            .iter()
            .all(|x| !x.full_name.starts_with("refs/notes/"))
    );
    assert_eq!(snap.refs_at(&b).len(), 3);
}

#[test]
fn detached_head() {
    let mut r = Repo::new();
    let a = r.commit("one");
    let _b = r.commit("two");
    r.git(&["checkout", "-q", "--detach", &a.to_hex()]);
    let (revs, snap) = r.read_all(&LogOptions::default());
    assert!(snap.head.is_detached());
    assert_eq!(snap.head.id, Some(a));
    assert!(snap.head.branch.is_none());
    assert!(snap.refs.iter().all(|x| !x.is_checked_out));
    assert_eq!(revs.iter().filter(|x| x.is_head).count(), 1);
    assert!(revs.iter().find(|x| x.id == a).unwrap().is_head);
}

#[test]
fn unborn_branch_has_no_commits() {
    let r = Repo::new();
    let (revs, snap) = r.read_all(&LogOptions::default());
    assert!(revs.is_empty() && snap.is_empty());
    assert_eq!(snap.head.id, None);
    assert_eq!(snap.head.branch.as_deref(), Some("refs/heads/main"));
    assert!(!snap.head.is_detached());
}

#[test]
fn unicode_empty_message_and_multiline_body() {
    let mut r = Repo::new();
    r.git(&["config", "user.name", "Zoë Ünïcode 日本"]);
    let out = git_cmd(r.path())
        .env("GIT_AUTHOR_NAME", "Zoë Ünïcode 日本")
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .args([
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Fix café ✓  \n\nLonger text — with “quotes”.\nSecond line.",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let uni = r.head();
    let empty = r.commit("");
    // A commit whose message is only whitespace/newlines.
    let (revs, _) = r.read_all(&LogOptions {
        all_bodies: true,
        ..LogOptions::default()
    });
    let u = revs.iter().find(|x| x.id == uni).unwrap();
    assert_eq!(&*u.author, "Zoë Ünïcode 日本");
    assert_eq!(u.subject, "Fix café ✓");
    assert!(u.has_multiline_message);
    assert_eq!(
        u.body.as_deref(),
        Some("Fix café ✓\n\nLonger text — with “quotes”.\nSecond line.")
    );
    let e = revs.iter().find(|x| x.id == empty).unwrap();
    assert_eq!(e.subject, "");
    assert!(!e.has_multiline_message && e.body.is_none());
    // The unicode commit is from 2023, so a default reader (bodies of the last six months only)
    // drops the body but keeps the flag.
    let (revs, _) = r.read_all(&LogOptions::default());
    let u = revs.iter().find(|x| x.id == uni).unwrap();
    assert!(u.has_multiline_message && u.body.is_none());
}

#[test]
fn options_revisions_and_max_count() {
    let mut r = Repo::new();
    let a = r.commit("one");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.commit("side");
    r.git(&["checkout", "-q", "main"]);
    let c = r.commit("two");
    let (revs, _) = r.read_all(&LogOptions {
        revisions: vec!["HEAD".into()],
        ..LogOptions::default()
    });
    assert_eq!(revs.iter().map(|x| x.id).collect::<Vec<_>>(), [c, a]);
    let (revs, _) = r.read_all(&LogOptions {
        max_count: Some(1),
        ..LogOptions::default()
    });
    assert_eq!(revs.len(), 1);
}

#[test]
fn stash_is_hidden_by_default() {
    let mut r = Repo::new();
    r.commit("one");
    std::fs::write(r.path().join("f.txt"), "x").unwrap();
    r.git(&["add", "f.txt"]);
    r.git(&["stash", "push", "-q", "-m", "wip"]);
    let (revs, snap) = r.read_all(&LogOptions::default());
    assert_eq!(revs.len(), 1, "stash commits are not walked");
    assert!(snap.refs.iter().all(|x| x.kind != RefKind::Stash));
    let mut with = LogOptions::default();
    with.refs.include_stash = true;
    let (revs, snap) = r.read_all(&with);
    assert!(revs.len() > 1);
    assert!(snap.refs.iter().any(|x| x.kind == RefKind::Stash));
}

#[test]
fn discovery_normal_subdirectory_and_non_repo() {
    let mut r = Repo::new();
    r.commit("one");
    std::fs::create_dir_all(r.path().join("a/b")).unwrap();
    for start in [r.path().to_owned(), r.path().join("a/b")] {
        let info = discover(&start).unwrap();
        assert_eq!(canon(&info.work_tree), canon(r.path()));
        assert_eq!(canon(&info.git_dir), canon(&r.path().join(".git")));
        assert_eq!(info.git_dir, info.common_dir);
        assert!(!info.is_linked_worktree());
    }
    let plain = tempfile::tempdir().unwrap();
    match discover(plain.path()) {
        Err(GitError::NotARepository { .. }) => {}
        other => panic!("expected NotARepository, got {other:?}"),
    }
    match discover(plain.path().join("missing")) {
        Err(GitError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::NotFound),
        other => panic!("expected Io(NotFound), got {other:?}"),
    }
}

#[test]
fn discovery_linked_worktree_and_bare() {
    let mut r = Repo::new();
    r.commit("one");
    let holder = tempfile::tempdir().unwrap();
    let wt = holder.path().join("wt");
    r.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "wtbranch",
        wt.to_str().unwrap(),
    ]);
    let info = discover(&wt).unwrap();
    assert!(info.is_linked_worktree());
    assert_eq!(canon(&info.work_tree), canon(&wt));
    assert_eq!(canon(&info.common_dir), canon(&r.path().join(".git")));
    assert!(canon(&info.git_dir).starts_with(canon(&r.path().join(".git/worktrees"))));
    // The worktree's own HEAD is its branch.
    let snap = RefsSnapshot::load(&info.runner(), &Default::default()).unwrap();
    assert_eq!(snap.head.branch_short_name(), Some("wtbranch"));

    let bare = holder.path().join("bare.git");
    r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    match discover(&bare) {
        Err(GitError::BareRepository { git_dir }) => assert_eq!(canon(&git_dir), canon(&bare)),
        other => panic!("expected BareRepository, got {other:?}"),
    }
}

#[test]
fn runner_run_and_failure() {
    let r = Repo::new();
    let out = r
        .runner()
        .run(["rev-parse", "--is-inside-work-tree"])
        .unwrap();
    assert!(out.success());
    assert_eq!(out.stdout_lossy().trim(), "true");
    match r.runner().run_ok(["rev-parse", "--verify", "nonexistent"]) {
        Err(GitError::Failed { code, stderr, .. }) => {
            assert_eq!(code, Some(128));
            assert!(stderr.contains("Needed a single revision"), "{stderr}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    let bad = r.runner().with_program("/nonexistent/git");
    assert!(matches!(bad.run(["version"]), Err(GitError::Spawn { .. })));
}

#[test]
fn command_cache_hit_miss_and_eviction() {
    let mut r = Repo::new();
    let a = r.commit("one");
    let b = r.commit("two");
    let c = r.commit("three");
    let runner = r.runner();
    let dead = runner.clone().with_program("/nonexistent/git");
    let cache = CommandCache::new(2);

    // Miss: has to run git.
    assert!(
        read_revision(&dead, &cache, &a, true).is_err(),
        "no git, no cache: error"
    );
    let rev = read_revision(&runner, &cache, &a, true).unwrap().unwrap();
    assert_eq!(rev.subject, "one");
    assert_eq!(cache.len(), 1);
    // Hit: succeeds even though the program does not exist.
    let again = read_revision(&dead, &cache, &a, true).unwrap().unwrap();
    assert_eq!(again, rev);

    read_revision(&runner, &cache, &b, true).unwrap().unwrap();
    // Touch `a` so `b` is the least recently used, then add `c`: `b` is evicted.
    read_revision(&dead, &cache, &a, true).unwrap().unwrap();
    read_revision(&runner, &cache, &c, true).unwrap().unwrap();
    assert_eq!(cache.len(), 2);
    assert!(read_revision(&dead, &cache, &a, true).is_ok(), "a survived");
    assert!(read_revision(&dead, &cache, &c, true).is_ok(), "c cached");
    assert!(
        read_revision(&dead, &cache, &b, true).is_err(),
        "b was evicted"
    );

    // Unknown commits are None and are not cached.
    let unknown: ObjectId = "1".repeat(40).parse().unwrap();
    assert!(
        read_revision(&runner, &cache, &unknown, true)
            .unwrap()
            .is_none()
    );
    assert_eq!(cache.len(), 2);
}

#[test]
fn streaming_big_log_in_batches_matches_git() {
    let r = big_repo(2500);
    let expected = r.git(&["log", "--all", "--format=%H"]);
    let (tx, rx) = mpsc::channel();
    let task = LogTask::spawn(r.runner(), LogOptions::default(), tx, || {});
    let mut batches = Vec::new();
    let mut refs_seen = false;
    let mut finished = None;
    while let Ok(ev) = rx.recv_timeout(Duration::from_secs(30)) {
        match ev {
            LogEvent::Refs(s) => {
                assert!(batches.is_empty(), "refs come first");
                assert_eq!(s.len(), 1);
                refs_seen = true;
            }
            LogEvent::Batch(b) => batches.push(b),
            LogEvent::Finished {
                count,
                parse_errors,
            } => {
                finished = Some((count, parse_errors));
                break;
            }
            LogEvent::Failed(e) => panic!("{e}"),
        }
    }
    task.join();
    assert!(refs_seen);
    assert_eq!(finished, Some((2500, 0)));
    assert_eq!(
        batches[0].len(),
        LogTask::INITIAL_BATCH,
        "quick first batch"
    );
    let got: Vec<String> = batches.iter().flatten().map(|x| x.id.to_hex()).collect();
    assert_eq!(got.join("\n"), expected);
    assert!(batches.iter().flatten().next().unwrap().is_head);
}

#[test]
fn cancelling_a_stream_kills_git() {
    // 6000 records of ~150 bytes are far more than a pipe buffer, so git blocks writing if we stop reading.
    let r = big_repo(6000);
    let mut reader = LogReader::open(&r.runner(), &LogOptions::default()).unwrap();
    let token = reader.cancel_token();
    assert_eq!(reader.by_ref().take(10).filter(|x| x.is_ok()).count(), 10);
    token.cancel();
    assert!(token.is_cancelled());
    // The iterator ends, reporting the cancellation once.
    let rest: Vec<_> = reader.by_ref().collect();
    assert!(
        rest.iter().filter(|x| x.is_ok()).count() < 6000 - 10,
        "stopped early"
    );
    assert!(
        matches!(rest.last(), Some(Err(GitError::Cancelled))),
        "{:?}",
        rest.last()
    );
    assert!(reader.next().is_none());

    // A token cancelled before start prevents the process from starting.
    let token = gitext_git::CancelToken::new();
    token.cancel();
    assert!(matches!(
        r.runner().stream_with(["log"], token),
        Err(GitError::Cancelled)
    ));
}

#[test]
fn cancelling_a_log_task_from_another_thread_and_dropping_a_reader() {
    let r = big_repo(6000);
    let (tx, rx) = mpsc::channel();
    let task = LogTask::spawn(r.runner(), LogOptions::default(), tx, || {});
    // Wait for the first batch (the reader thread is now parsing / blocked on a full channel-less pipe).
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            LogEvent::Batch(_) => break,
            LogEvent::Refs(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    task.cancel();
    assert!(task.is_cancelled());
    task.join();
    // After the thread ended, no Finished event may be among the rest.
    for ev in rx.try_iter() {
        assert!(
            !matches!(ev, LogEvent::Finished { .. } | LogEvent::Failed(_)),
            "{ev:?}"
        );
    }

    // Dropping a half-read reader reaps git without hanging.
    let mut reader = LogReader::open(&r.runner(), &LogOptions::default()).unwrap();
    assert!(reader.next().unwrap().is_ok());
    drop(reader);
}
