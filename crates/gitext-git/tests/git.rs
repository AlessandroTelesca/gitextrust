//! Integration tests for gitext-git against throw-away repositories built with the real `git`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use gitext_git::{
    Blame, BlameOptions, CancelToken, ChangeStatus, ChangedFile, CommandCache, DiffBase, DiffSpec,
    EntryKind, FileDiff, FileHistory, FilePatch, FileRevision, GitError, GitRunner, GitTextFile,
    HistoryOptions, IgnoreWhitespace, LineKind, LogEvent, LogOptions, LogReader, LogTask,
    ObjectFormat, ObjectId, PatchOptions, RefKind, RefsSnapshot, Revision, SortOrder, TreeEntry,
    blame, changed_files, discover, file_diff, file_history, is_binary, list_tree, read_blob,
    read_file, read_revision,
};

#[path = "git/archive.rs"]
mod archive;
#[path = "git/bisect.rs"]
mod bisect;
#[path = "git/branch.rs"]
mod branch;
#[path = "git/clean.rs"]
mod clean;
#[path = "git/clone.rs"]
mod clone;
#[path = "git/command_log.rs"]
mod command_log;
#[path = "git/commit.rs"]
mod commit;
#[path = "git/conflicts.rs"]
mod conflicts;
#[path = "git/filters.rs"]
mod filters;
#[path = "git/history.rs"]
mod history;
#[path = "git/history_random.rs"]
mod history_random;
#[path = "git/housekeeping.rs"]
mod housekeeping;
#[path = "git/init.rs"]
mod init;
#[path = "git/interrupted.rs"]
mod interrupted;
#[path = "git/maintenance.rs"]
mod maintenance;
#[path = "git/merge.rs"]
mod merge;
#[path = "git/ops.rs"]
mod ops;
#[path = "git/patches.rs"]
mod patches;
#[path = "git/pick.rs"]
mod pick;
#[path = "git/place.rs"]
mod place;
#[path = "git/rebase.rs"]
mod rebase;
#[path = "git/ref_names.rs"]
mod ref_names;
#[path = "git/reflog.rs"]
mod reflog;
#[path = "git/remote.rs"]
mod remote;
#[path = "git/remote_config.rs"]
mod remote_config;
#[path = "git/reset.rs"]
mod reset;
#[path = "git/reset_changes.rs"]
mod reset_changes;
#[path = "git/sha256.rs"]
mod sha256;
#[path = "git/sparse.rs"]
mod sparse;
#[path = "git/staging.rs"]
mod staging;
#[path = "git/stash.rs"]
mod stash;
#[path = "git/submodules.rs"]
mod submodules;
#[path = "git/tag.rs"]
mod tag;
#[path = "git/textfile.rs"]
mod textfile;
#[path = "git/undo.rs"]
mod undo;
#[path = "git/worktrees.rs"]
mod worktrees;

std::thread_local! {
    /// Set by the `sha256` module: the repositories this test makes are SHA-256 ones.
    static SHA256: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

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
    if SHA256.get() {
        c.env("GIT_DEFAULT_HASH", "sha256");
    }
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
fn stash_entries_are_rows_of_one_parent_when_asked_for() {
    let mut r = Repo::new();
    r.write("file.txt", "one\n");
    r.git(&["add", "file.txt"]);
    let base = r.commit("base");
    r.write("file.txt", "two\n");
    r.git(&["stash", "push", "-q", "-m", "older"]);
    r.write("new.txt", "new\n");
    r.git(&["stash", "push", "-q", "-u", "-m", "newer"]);
    let entry = |n: usize| r.git(&["rev-parse", &format!("stash@{{{n}}}")]);

    let (without, _) = r.read_all(&LogOptions::default());
    assert_eq!(without.iter().map(|x| x.id).collect::<Vec<_>>(), [base]);

    let (with, _) = r.read_all(&LogOptions {
        stashes: true,
        ..LogOptions::default()
    });
    let mut rows: Vec<(String, Vec<String>, Vec<ObjectId>)> = with
        .iter()
        .map(|x| {
            let labels = x.refs.iter().map(|r| r.short_name().to_owned());
            (x.id.to_hex(), labels.collect(), x.parents.clone())
        })
        .collect();
    rows.sort();
    let mut expected = vec![
        (entry(0), vec!["stash@{0}".to_owned()], vec![base]),
        (entry(1), vec!["stash@{1}".to_owned()], vec![base]),
        (base.to_hex(), vec!["main".to_owned()], Vec::new()),
    ];
    expected.sort();
    assert_eq!(rows, expected);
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
        assert_eq!(canon(info.root()), canon(r.path()));
        assert!(!info.is_bare());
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
fn a_line_break_in_a_path_does_not_lead_to_another_repository() {
    let holder = tempfile::tempdir().unwrap();
    let root = holder.path().canonicalize().unwrap();
    // Split at the line break, the first part is a repository of its own.
    let (other, main) = (root.join("repo"), root.join("repo\nsecond"));
    let linked = root.join("linked");
    let git = |dir: &Path, args: &[&str]| {
        let mut command = std::process::Command::new("git");
        command.args(["-c", "user.name=a", "-c", "user.email=a@x"]);
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        assert!(
            command
                .current_dir(dir)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    };
    for dir in [&other, &main] {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
    }
    git(&main, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let info = discover(&main).unwrap();
    assert_eq!(info.root(), main);
    assert_eq!(info.git_dir, main.join(".git"));
    assert_eq!(info.common_dir, main.join(".git"));

    git(
        &main,
        &["worktree", "add", "-q", linked.to_str().unwrap(), "-b", "w"],
    );
    let info = discover(&linked).unwrap();
    assert_eq!(info.root(), linked);
    assert_eq!(info.common_dir, main.join(".git"));
    // The files of a merge are found in its git directory, whose path has the line break.
    git(&main, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&linked, &["merge", "-q", "--no-commit", "--no-ff", "main"]);
    let state = gitext_git::operation_state(&info.runner()).unwrap();
    assert_eq!(
        state.map(|s| s.operation),
        Some(gitext_git::Operation::Merge)
    );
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
    assert_eq!(canon(info.root()), canon(&wt));
    assert_eq!(canon(&info.common_dir), canon(&r.path().join(".git")));
    assert!(canon(&info.git_dir).starts_with(canon(&r.path().join(".git/worktrees"))));
    // The worktree's own HEAD is its branch.
    let snap = RefsSnapshot::load(&info.runner(), &Default::default()).unwrap();
    assert_eq!(snap.head.branch_short_name(), Some("wtbranch"));

    let bare = holder.path().join("bare.git");
    r.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    for start in [bare.clone(), bare.join("refs/heads")] {
        let info = discover(&start).unwrap();
        assert!(info.is_bare() && !info.is_linked_worktree());
        assert_eq!(info.work_tree, None);
        assert_eq!(canon(info.root()), canon(&bare));
        assert_eq!(canon(&info.common_dir), canon(&bare));
    }
    // What writes files itself does not take the repository for a work tree.
    let runner = discover(&bare).unwrap().runner();
    let ignore = gitext_git::git_text_file_path(&runner, GitTextFile::GitIgnore);
    assert!(ignore.is_err(), "{ignore:?}");
    gitext_git::git_text_file_path(&runner, GitTextFile::InfoExclude).unwrap();
    assert!(!bare.join(".gitignore").exists());
    // A linked worktree of a bare repository is a work tree like any other.
    let of_bare = holder.path().join("of-bare");
    git_in(&bare, &["worktree", "add", "-q", of_bare.to_str().unwrap()]);
    let info = discover(&of_bare).unwrap();
    assert!(!info.is_bare() && info.is_linked_worktree());
    assert_eq!(canon(info.root()), canon(&of_bare));
    assert_eq!(canon(&info.common_dir), canon(&bare));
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

// ---------------------------------------------------------------------------------------------
// Diffs, blame, file history and trees.

impl Repo {
    fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        let path = self.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    /// Stages everything and commits.
    fn commit_all(&mut self, msg: &str) -> ObjectId {
        self.git(&["add", "-A"]);
        self.commit(msg)
    }
}

fn numbered(range: std::ops::RangeInclusive<u32>) -> String {
    range.map(|i| format!("line {i}\n")).collect()
}

fn find<'a>(files: &'a [ChangedFile], name: &str) -> &'a ChangedFile {
    files
        .iter()
        .find(|f| f.path == Path::new(name))
        .unwrap_or_else(|| panic!("{name} not in {files:?}"))
}

/// A diff of `name` against the first parent, expecting exactly one file patch.
fn patch_of(r: &Repo, commit: ObjectId, name: &str, old: Option<&str>) -> FilePatch {
    let diff = file_diff(
        &r.runner(),
        &CommandCache::default(),
        &DiffSpec::new(commit),
        Path::new(name),
        old.map(Path::new),
        &PatchOptions::default(),
    )
    .unwrap();
    assert_eq!(diff.files.len(), 1, "{}", diff.raw_text());
    assert!(diff.raw_text().starts_with("diff --git "));
    diff.files.into_iter().next().unwrap()
}

fn line_texts(p: &FilePatch, kind: LineKind) -> Vec<&str> {
    p.hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == kind)
        .map(|l| l.text.as_str())
        .collect()
}

/// Root commit plus one commit with every kind of change.
fn change_repo() -> (Repo, ObjectId, ObjectId) {
    let mut r = Repo::new();
    r.write("keep.txt", numbered(1..=30));
    r.write("gone.txt", "bye\n");
    r.write("old name.txt", numbered(100..=110));
    r.write("pure.txt", numbered(200..=210));
    r.write("source.txt", numbered(300..=330));
    r.write("run.sh", "#!/bin/sh\n");
    r.write("data.bin", b"a\0b\n");
    r.write("eol", "one\ntwo");
    r.write("crlf.txt", "a\r\nb\r\n");
    r.write("to-link", "target\n");
    r.write("[a]*.txt", "literal\n");
    r.write("a1.txt", "would match the glob\n");
    let first = r.commit_all("root");

    r.write(
        "keep.txt",
        numbered(1..=30)
            .replace("line 2\n", "line two\n")
            .replace("line 25\n", ""),
    );
    std::fs::remove_file(r.path().join("gone.txt")).unwrap();
    std::fs::create_dir(r.path().join("dir")).unwrap();
    r.git(&["mv", "old name.txt", "dir/ünï name.txt"]);
    r.write(
        "dir/ünï name.txt",
        numbered(100..=110).replace("line 105\n", "line 105!\n"),
    );
    r.git(&["mv", "pure.txt", "moved.txt"]);
    r.write("copy.txt", numbered(300..=330));
    r.write("source.txt", numbered(300..=330) + "more\n");
    r.git(&["update-index", "--add", "--chmod=+x", "run.sh"]);
    std::fs::set_permissions(
        r.path().join("run.sh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    r.write("data.bin", b"a\0c\n");
    r.write("eol", "one\ntwo!");
    r.write("crlf.txt", "a\r\nc\r\n");
    r.write("empty", "");
    std::fs::remove_file(r.path().join("to-link")).unwrap();
    std::os::unix::fs::symlink("keep.txt", r.path().join("to-link")).unwrap();
    r.write("[a]*.txt", "literal!\n");
    r.write("a1.txt", "changed too\n");
    let second = r.commit_all("changes");
    (r, first, second)
}

#[test]
fn changed_files_of_a_commit_and_of_the_root() {
    let (r, first, second) = change_repo();
    // Settings that change `git diff` output must not reach the parsers.
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.mnemonicprefix", "true"),
        ("color.ui", "always"),
        ("diff.external", "/bin/false"),
        ("diff.suppressBlankEmpty", "true"),
    ] {
        r.git(&["config", key, value]);
    }
    let cache = CommandCache::default();
    let files = changed_files(&r.runner(), &cache, &DiffSpec::new(second)).unwrap();

    let keep = find(&files, "keep.txt");
    assert_eq!(keep.status, ChangeStatus::Modified);
    assert_eq!((keep.additions, keep.deletions), (Some(1), Some(2)));
    assert_eq!(find(&files, "gone.txt").status, ChangeStatus::Deleted);
    let renamed = find(&files, "dir/ünï name.txt");
    assert!(matches!(renamed.status, ChangeStatus::Renamed { score } if score < 100));
    assert_eq!(renamed.old_path.as_deref(), Some(Path::new("old name.txt")));
    assert_eq!((renamed.additions, renamed.deletions), (Some(1), Some(1)));
    assert_eq!(
        find(&files, "moved.txt").status,
        ChangeStatus::Renamed { score: 100 }
    );
    let copy = find(&files, "copy.txt");
    assert_eq!(copy.status, ChangeStatus::Copied { score: 100 });
    assert_eq!(copy.old_path.as_deref(), Some(Path::new("source.txt")));
    let mode = find(&files, "run.sh");
    assert_eq!((mode.old_mode, mode.new_mode), (0o100644, 0o100755));
    let bin = find(&files, "data.bin");
    assert!(bin.is_binary && bin.additions.is_none());
    assert_eq!(find(&files, "empty").status, ChangeStatus::Added);
    assert_eq!(find(&files, "to-link").status, ChangeStatus::TypeChange);
    assert_eq!(files.len(), 14);

    // Cached: the same answer without new entries.
    let entries = cache.len();
    assert_eq!(
        changed_files(&r.runner(), &cache, &DiffSpec::new(second)).unwrap(),
        files
    );
    assert_eq!(cache.len(), entries);

    let root = changed_files(&r.runner(), &cache, &DiffSpec::new(first)).unwrap();
    assert_eq!(root.len(), 12);
    assert!(root.iter().all(|f| f.status == ChangeStatus::Added));
    assert_eq!(find(&root, "keep.txt").additions, Some(30));

    // Any two commits, and a parent that does not exist.
    let back = changed_files(
        &r.runner(),
        &cache,
        &DiffSpec::against(first, DiffBase::Commit(second)),
    )
    .unwrap();
    assert_eq!(find(&back, "gone.txt").status, ChangeStatus::Added);
    let missing = DiffSpec::against(second, DiffBase::Parent(1));
    assert!(matches!(
        changed_files(&r.runner(), &cache, &missing),
        Err(GitError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidInput
    ));
}

#[test]
fn patches_of_every_kind_of_change() {
    let (r, first, second) = change_repo();
    r.git(&["config", "diff.noprefix", "true"]);
    r.git(&["config", "diff.suppressBlankEmpty", "true"]);

    let keep = patch_of(&r, second, "keep.txt", None);
    assert_eq!(keep.hunks.len(), 2);
    assert_eq!(keep.hunks[1].section_header, "line 21");
    assert_eq!(line_texts(&keep, LineKind::Added), ["line two"]);
    assert_eq!(line_texts(&keep, LineKind::Removed), ["line 2", "line 25"]);
    let last = keep.hunks[1].lines.last().unwrap();
    assert_eq!((last.old_lineno, last.new_lineno), (Some(28), Some(27)));

    let gone = patch_of(&r, second, "gone.txt", None);
    assert_eq!((gone.new_path, gone.old_mode), (None, Some(0o100644)));

    let renamed = patch_of(&r, second, "dir/ünï name.txt", Some("old name.txt"));
    assert_eq!(renamed.old_path.as_deref(), Some(Path::new("old name.txt")));
    assert_eq!(
        renamed.new_path.as_deref(),
        Some(Path::new("dir/ünï name.txt"))
    );
    assert_eq!(line_texts(&renamed, LineKind::Added), ["line 105!"]);
    // Without the old name git cannot pair them.
    let unpaired = patch_of(&r, second, "dir/ünï name.txt", None);
    assert_eq!(unpaired.old_path, None);

    let pure = patch_of(&r, second, "moved.txt", Some("pure.txt"));
    assert_eq!(pure.similarity, Some(100));
    assert!(pure.hunks.is_empty());

    // The source changed too: only the copy is returned.
    let copy = patch_of(&r, second, "copy.txt", Some("source.txt"));
    assert!(copy.is_copy && copy.hunks.is_empty());

    let mode = patch_of(&r, second, "run.sh", None);
    assert!(mode.mode_changed() && mode.hunks.is_empty());

    let bin = patch_of(&r, second, "data.bin", None);
    assert!(bin.is_binary && bin.hunks.is_empty());

    let eol = patch_of(&r, second, "eol", None);
    assert_eq!(
        eol.hunks[0]
            .lines
            .iter()
            .filter(|l| l.kind == LineKind::NoNewlineMarker)
            .count(),
        2
    );

    let crlf = patch_of(&r, second, "crlf.txt", None);
    assert_eq!(line_texts(&crlf, LineKind::Added), ["c\r"]);

    let empty = patch_of(&r, second, "empty", None);
    assert!(empty.old_path.is_none() && empty.hunks.is_empty());

    // Glob characters are taken literally.
    let literal = patch_of(&r, second, "[a]*.txt", None);
    assert_eq!(line_texts(&literal, LineKind::Added), ["literal!"]);

    // File to symlink: deletion and addition.
    let cache = CommandCache::default();
    let link = file_diff(
        &r.runner(),
        &cache,
        &DiffSpec::new(second),
        Path::new("to-link"),
        None,
        &PatchOptions::default(),
    )
    .unwrap();
    assert_eq!(link.files.len(), 2);
    assert_eq!(link.files[1].new_mode, Some(0o120000));

    // Root commit, and options.
    let root = patch_of(&r, first, "eol", None);
    assert_eq!(line_texts(&root, LineKind::Added), ["one", "two"]);
    let options = PatchOptions {
        context_lines: 0,
        ignore_whitespace: IgnoreWhitespace::All,
    };
    let narrow = file_diff(
        &r.runner(),
        &cache,
        &DiffSpec::new(second),
        Path::new("keep.txt"),
        None,
        &options,
    )
    .unwrap();
    assert!(
        narrow.files[0]
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .all(|l| l.kind != LineKind::Context)
    );
    let unchanged = file_diff(
        &r.runner(),
        &cache,
        &DiffSpec::new(second),
        Path::new("no such file"),
        None,
        &PatchOptions::default(),
    )
    .unwrap();
    assert!(unchanged.files.is_empty() && unchanged.raw.is_empty());
}

#[test]
fn merge_is_compared_with_the_chosen_parent_and_submodules_are_flagged() {
    let mut r = Repo::new();
    r.write("base", "base\n");
    r.commit_all("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("from-side", "s\n");
    r.commit_all("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("from-main", "m\n");
    let main = r.commit_all("main");
    r.git(&["merge", "-q", "--no-ff", "side", "-m", "merge"]);
    let merge = r.head();

    let cache = CommandCache::default();
    let names = |base| {
        changed_files(&r.runner(), &cache, &DiffSpec::against(merge, base))
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(DiffBase::Parent(0)), [PathBuf::from("from-side")]);
    assert_eq!(names(DiffBase::Parent(1)), [PathBuf::from("from-main")]);
    assert_eq!(
        DiffSpec::new(merge)
            .resolve_base(&r.runner(), &cache)
            .unwrap(),
        main
    );

    // A gitlink entry; the submodule repository itself is not needed.
    let entry = format!("160000,{main},sub mod");
    r.git(&["update-index", "--add", "--cacheinfo", &entry]);
    let with_sub = r.commit("submodule");
    let files = changed_files(&r.runner(), &cache, &DiffSpec::new(with_sub)).unwrap();
    assert!(files[0].is_submodule);
    let patch = patch_of(&r, with_sub, "sub mod", None);
    assert!(patch.is_submodule());
    assert_eq!(
        line_texts(&patch, LineKind::Added),
        [format!("Subproject commit {main}")]
    );
    let tree = list_tree(&r.runner(), &cache, &with_sub, Path::new("")).unwrap();
    let sub = tree
        .iter()
        .find(|e| e.name == Path::new("sub mod"))
        .unwrap();
    assert_eq!(
        (sub.kind, sub.id, sub.size),
        (EntryKind::Commit, main, None)
    );
}

#[test]
fn blame_follows_renames_and_shows_uncommitted_lines() {
    let mut r = Repo::new();
    r.write("old ü name", "one\r\ntwo\r\nthree\r\n");
    let first = r.commit_all("first\n\nbody");
    r.git(&["mv", "old ü name", "new name"]);
    r.commit_all("rename");
    r.write("new name", "one\r\nTWO\r\nthree\r\n");
    let third = r.commit_all("edit");
    r.git(&["config", "color.ui", "always"]);

    let cache = CommandCache::default();
    let options = BlameOptions::default();
    let file = Path::new("new name");
    let result = blame(&r.runner(), &cache, Some(&third), file, &options).unwrap();
    assert_eq!(
        result
            .lines
            .iter()
            .map(|l| (l.commit, l.orig_lineno, l.final_lineno, l.text.as_str()))
            .collect::<Vec<_>>(),
        [
            (first, 1, 1, "one\r"),
            (third, 2, 2, "TWO\r"),
            (first, 3, 3, "three\r"),
        ]
    );
    assert_eq!(result.lines[0].origin.path, Path::new("old ü name"));
    assert_eq!(result.lines[1].origin.path, file);
    let (previous, name) = result.lines[1].origin.previous.clone().unwrap();
    assert_eq!(name, file);
    assert_ne!(previous, third);
    let root = result.commit_of(&result.lines[0]).unwrap();
    assert!(root.boundary);
    assert_eq!(root.author, "Ada Author");
    assert_eq!(root.author_mail, "ada@example.com");
    assert_eq!(root.committer, "Carl Committer");
    assert_eq!(root.summary, "first");
    assert_eq!(
        (root.author_time, root.author_tz_minutes),
        (1_600_000_100, 0)
    );
    assert!(!result.commit_of(&result.lines[1]).unwrap().boundary);

    // The work tree copy has a new line; nothing of this is cached.
    let cached = cache.len();
    r.write("new name", "one\r\nTWO\r\nthree\r\nfour\n");
    let work = blame(&r.runner(), &cache, None, file, &options).unwrap();
    assert_eq!(work.lines.len(), 4);
    assert!(work.lines[3].commit.is_zero());
    assert!(work.commit_of(&work.lines[3]).unwrap().is_uncommitted());
    assert_eq!(cache.len(), cached);

    let missing = blame(
        &r.runner(),
        &cache,
        Some(&third),
        Path::new("nope"),
        &options,
    );
    assert!(matches!(missing, Err(GitError::Failed { .. })));
}

#[test]
fn file_history_follows_renames() {
    let mut r = Repo::new();
    r.write("a[1].txt", numbered(1..=20));
    let add = r.commit_all("add");
    r.write("unrelated", "x\n");
    r.commit_all("unrelated");
    r.write("a[1].txt", numbered(1..=21));
    let grow = r.commit_all("grow\n\nwith a body\n\n\nand blank lines");
    r.git(&["mv", "a[1].txt", "b ü.txt"]);
    let rename = r.commit_all("rename");
    r.write("b ü.txt", numbered(1..=22));
    let last = r.commit_all("more");
    r.git(&["config", "log.showSignature", "true"]);
    r.git(&["config", "diff.noprefix", "true"]);

    let file = Path::new("b ü.txt");
    let history = file_history(&r.runner(), file, &HistoryOptions::default()).unwrap();
    let got: Vec<_> = history
        .iter()
        .map(|h| (h.revision.id, h.status, h.path.to_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            (last, ChangeStatus::Modified, "b ü.txt"),
            (rename, ChangeStatus::Renamed { score: 100 }, "b ü.txt"),
            (grow, ChangeStatus::Modified, "a[1].txt"),
            (add, ChangeStatus::Added, "a[1].txt"),
        ]
    );
    assert_eq!(history[1].old_path.as_deref(), Some(Path::new("a[1].txt")));
    assert_eq!(history[2].revision.subject, "grow");
    assert!(history[2].revision.has_multiline_message);

    let plain = HistoryOptions {
        follow_renames: false,
        ..HistoryOptions::default()
    };
    assert_eq!(file_history(&r.runner(), file, &plain).unwrap().len(), 2);
    let from_old = HistoryOptions {
        start: Some(grow),
        max_count: Some(1),
        ..HistoryOptions::default()
    };
    let old = file_history(&r.runner(), Path::new("a[1].txt"), &from_old).unwrap();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].revision.id, grow);
    assert!(
        file_history(&r.runner(), Path::new("never"), &HistoryOptions::default())
            .unwrap()
            .is_empty()
    );
    let token = CancelToken::new();
    let mut reader =
        FileHistory::open_with(&r.runner(), file, &HistoryOptions::default(), token).unwrap();
    reader.cancel_token().cancel();
    assert!(reader.any(|item| matches!(item, Err(GitError::Cancelled))));
}

#[test]
fn file_history_lists_merges_that_changed_the_file() {
    let mut r = Repo::new();
    r.write("f", numbered(1..=20));
    r.commit_all("base");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.write("f", numbered(1..=20).replace("line 2\n", "side\n"));
    r.commit_all("side");
    r.git(&["checkout", "-q", "main"]);
    r.write("f", numbered(1..=20).replace("line 19\n", "main\n"));
    r.commit_all("main");
    r.git(&["merge", "-q", "--no-ff", "side", "-m", "both sides"]);
    let both = r.head();
    // A merge that brings only another file.
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write("other", "o\n");
    r.commit_all("other");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--no-ff", "other", "-m", "nothing of f"]);

    let history = file_history(&r.runner(), Path::new("f"), &HistoryOptions::default()).unwrap();
    let subjects: Vec<_> = history
        .iter()
        .map(|h| h.revision.subject.as_str())
        .collect();
    assert_eq!(history.len(), 4, "{subjects:?}");
    assert!(!subjects.contains(&"nothing of f"));
    let merge = history.iter().find(|h| h.revision.id == both).unwrap();
    assert_eq!(merge.status, ChangeStatus::Modified);
    assert_eq!(merge.path, Path::new("f"));
}

#[test]
fn tree_listing_and_file_contents() {
    let mut r = Repo::new();
    r.write("readme", "hello\n");
    r.write("src/ü dir/code [1].rs", "fn main() {}\n");
    r.write("src/blob", b"\x89PNG\0\x01");
    std::os::unix::fs::symlink("readme", r.path().join("link")).unwrap();
    let id = r.commit_all("tree");
    let cache = CommandCache::default();

    let root = list_tree(&r.runner(), &cache, &id, Path::new("")).unwrap();
    let got: Vec<_> = root
        .iter()
        .map(|e| (e.name.to_str().unwrap(), e.kind, e.size))
        .collect();
    assert_eq!(
        got,
        [
            ("link", EntryKind::Symlink, Some(6)),
            ("readme", EntryKind::Blob, Some(6)),
            ("src", EntryKind::Tree, None),
        ]
    );
    let src = list_tree(&r.runner(), &cache, &id, Path::new("src/")).unwrap();
    assert_eq!(src.len(), 2);
    let dir = Path::new("src").join(&src[1].name);
    let deep = list_tree(&r.runner(), &cache, &id, &dir).unwrap();
    assert_eq!(deep[0].name, Path::new("code [1].rs"));
    // From a runner in a subdirectory, paths are still relative to the root.
    let below = r.runner().in_dir(r.path().join("src"));
    let again = list_tree(&below, &CommandCache::default(), &id, Path::new("src")).unwrap();
    assert_eq!(again, src);

    let code = read_file(&r.runner(), &id, &dir.join(&deep[0].name)).unwrap();
    assert_eq!(code, b"fn main() {}\n");
    assert!(!is_binary(&code));
    let blob = read_file(&r.runner(), &id, Path::new("src/blob")).unwrap();
    assert_eq!(blob, b"\x89PNG\0\x01");
    assert!(is_binary(&blob));
    assert_eq!(read_blob(&r.runner(), &root[1].id).unwrap(), b"hello\n");
    assert!(read_file(&r.runner(), &id, Path::new("src")).is_err());
    assert!(list_tree(&r.runner(), &cache, &id, Path::new("nope")).is_err());
}

#[test]
fn results_are_send() {
    fn send<T: Send + 'static>() {}
    send::<Vec<ChangedFile>>();
    send::<FileDiff>();
    send::<Blame>();
    send::<Vec<FileRevision>>();
    send::<FileHistory>();
    send::<Vec<TreeEntry>>();
}

#[test]
fn paths_that_are_not_utf8_or_need_quoting_round_trip() {
    use std::os::unix::ffi::OsStrExt;
    let latin1 = PathBuf::from(std::ffi::OsStr::from_bytes(b"caf\xe9 dir/na\xefve"));
    let quoted = PathBuf::from("say \"hi\"\tnow\\then");
    let mut r = Repo::new();
    for name in [&latin1, &quoted] {
        let full = r.path().join(name);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, "one\n").unwrap();
    }
    r.commit_all("add");
    for name in [&latin1, &quoted] {
        std::fs::write(r.path().join(name), "two\n").unwrap();
    }
    let edit = r.commit_all("edit");
    let cache = CommandCache::default();
    let files = changed_files(&r.runner(), &cache, &DiffSpec::new(edit)).unwrap();
    assert_eq!(files.len(), 2);
    for name in [&latin1, &quoted] {
        assert!(files.iter().any(|f| &f.path == name), "{files:?}");
        let diff = file_diff(
            &r.runner(),
            &cache,
            &DiffSpec::new(edit),
            name,
            None,
            &PatchOptions::default(),
        )
        .unwrap();
        assert_eq!(diff.files.len(), 1, "{}", diff.raw_text());
        assert_eq!(diff.files[0].new_path.as_ref(), Some(name));
        assert_eq!(diff.files[0].old_path.as_ref(), Some(name));
        let blamed = blame(
            &r.runner(),
            &cache,
            Some(&edit),
            name,
            &BlameOptions::default(),
        )
        .unwrap();
        assert_eq!(&blamed.lines[0].origin.path, name);
        let history = file_history(&r.runner(), name, &HistoryOptions::default()).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(&history[0].path, name);
        assert_eq!(read_file(&r.runner(), &edit, name).unwrap(), b"two\n");
    }
    let dir = latin1.parent().unwrap();
    let entries = list_tree(&r.runner(), &cache, &edit, dir).unwrap();
    assert_eq!(Some(entries[0].name.as_os_str()), latin1.file_name());
}
