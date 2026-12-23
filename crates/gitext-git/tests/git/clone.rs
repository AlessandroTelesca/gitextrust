//! Cloning from local repositories, without a network.

use std::ffi::{OsStr, OsString};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gitext_git::{
    CancelToken, CloneBranch, CloneOptions, CloneResult, GitError, GitRunner, ProgressEvent,
    RemoteContext, clone_repository, list_remote_branches,
};

use super::staging::isolated;
use super::{Repo, git_in};

struct Setup {
    origin: Repo,
    /// Where the clones go.
    into: tempfile::TempDir,
}

impl Setup {
    /// An origin with the branches `main` (two commits) and `side`.
    fn new() -> Setup {
        let mut origin = Repo::new();
        for name in ["one", "two"] {
            std::fs::write(origin.path().join(name), name).unwrap();
            origin.git(&["add", name]);
            origin.commit(name);
        }
        origin.git(&["branch", "side", "HEAD^"]);
        Setup {
            origin,
            into: tempfile::tempdir().unwrap(),
        }
    }

    fn url(&self) -> String {
        format!("file://{}", self.origin.path().display())
    }

    fn runner(&self) -> GitRunner {
        isolated(self.into.path())
    }

    fn options(&self, name: &str) -> CloneOptions {
        CloneOptions {
            source: self.url().into(),
            destination: self.into.path().join(name),
            ..CloneOptions::default()
        }
    }

    fn clone(&self, options: &CloneOptions) -> CloneResult {
        clone_repository(&self.runner(), options, &RemoteContext::default(), |_| {}).unwrap()
    }

    fn clone_ok(&self, options: &CloneOptions) -> PathBuf {
        let report = self.clone(options);
        let result = report.result.unwrap();
        assert!(result.success(), "{}", result.output_log);
        assert_eq!(report.partial, None);
        options.destination.clone()
    }
}

fn script(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-ssh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn is_invalid<T: std::fmt::Debug>(result: Result<T, GitError>) -> bool {
    matches!(result, Err(GitError::Io(ref e)) if e.kind() == ErrorKind::InvalidInput)
}

#[test]
fn a_clone_reports_progress() {
    let s = Setup::new();
    let options = s.options("copy");
    let mut events = Vec::new();
    let report = clone_repository(&s.runner(), &options, &RemoteContext::default(), |e| {
        events.push(e)
    })
    .unwrap();
    let result = report.result.unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert!(
        events.iter().any(|e| matches!(
            e,
            ProgressEvent::Phase { name, percent: Some(100), .. } if name == "Receiving objects"
        )),
        "{events:?}"
    );
    assert!(result.output_log.contains("Cloning into"));
    let copy = options.destination;
    assert_eq!(git_in(&copy, &["branch", "--show-current"]), "main");
    assert!(copy.join("two").exists());
}

#[test]
fn what_to_check_out_and_how_much() {
    let s = Setup::new();
    let named = s.clone_ok(&CloneOptions {
        branch: CloneBranch::Named("side".into()),
        ..s.options("named")
    });
    assert_eq!(git_in(&named, &["branch", "--show-current"]), "side");
    assert!(!named.join("two").exists());

    let empty = s.clone_ok(&CloneOptions {
        branch: CloneBranch::NoCheckout,
        ..s.options("no-checkout")
    });
    assert!(!empty.join("one").exists() && empty.join(".git").is_dir());

    let bare = s.clone_ok(&CloneOptions {
        bare: true,
        ..s.options("bare.git")
    });
    assert_eq!(
        git_in(&bare, &["rev-parse", "--is-bare-repository"]),
        "true"
    );

    let shallow = s.clone_ok(&CloneOptions {
        depth: Some(1),
        single_branch: Some(false),
        ..s.options("shallow")
    });
    assert_eq!(git_in(&shallow, &["rev-list", "--count", "HEAD"]), "1");
    assert_ne!(
        git_in(&shallow, &["branch", "-r", "--list", "origin/side"]),
        ""
    );

    let single = s.clone_ok(&CloneOptions {
        single_branch: Some(true),
        ..s.options("single")
    });
    assert_eq!(
        git_in(&single, &["branch", "-r", "--list", "origin/side"]),
        ""
    );
}

#[test]
fn local_paths_of_any_bytes() {
    let s = Setup::new();
    let odd = s.into.path().join(OsStr::from_bytes(b"new\nline \xff sp "));
    git_in(s.into.path(), &["clone", "-q", &s.url(), "plain"]);
    std::fs::rename(s.into.path().join("plain"), &odd).unwrap();
    let destination = s.into.path().join(OsStr::from_bytes(b"to \xfe\n"));
    let copy = s.clone_ok(&CloneOptions {
        source: odd.into_os_string(),
        destination,
        ..CloneOptions::default()
    });
    assert!(copy.join("two").exists());
}

#[test]
fn a_destination_that_is_not_empty_is_left_alone() {
    let s = Setup::new();
    let options = s.options("full");
    std::fs::create_dir(&options.destination).unwrap();
    std::fs::write(options.destination.join("keep"), "x").unwrap();
    let context = RemoteContext::default();
    assert!(is_invalid(clone_repository(
        &s.runner(),
        &options,
        &context,
        |_| {}
    )));
    let left: Vec<_> = std::fs::read_dir(&options.destination)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, [OsString::from("keep")]);

    let file = CloneOptions {
        destination: options.destination.join("keep"),
        ..options.clone()
    };
    let relative = CloneOptions {
        destination: "relative".into(),
        ..options.clone()
    };
    let option = CloneOptions {
        source: "--upload-pack=touch pwned".into(),
        ..s.options("y")
    };
    let nothing = CloneOptions {
        source: "  ".into(),
        ..s.options("y")
    };
    for bad in [file, relative, option, nothing] {
        let result = clone_repository(&s.runner(), &bad, &context, |_| {});
        assert!(is_invalid(result.map(|r| r.partial)), "{bad:?}");
    }
}

#[test]
fn a_failed_clone_and_what_it_leaves() {
    let s = Setup::new();
    // git removes what it made, and keeps a directory that was there.
    let mut options = s.options("missing");
    options.branch = CloneBranch::Named("nothing".into());
    let report = s.clone(&options);
    assert!(!report.result.unwrap().success());
    assert_eq!(report.partial, None);
    assert!(!options.destination.exists());

    std::fs::create_dir(&options.destination).unwrap();
    let report = s.clone(&options);
    assert!(!report.result.unwrap().success());
    assert_eq!(report.partial, None);
    assert!(options.destination.is_dir());
}

#[test]
fn a_blocked_submodule_leaves_the_clone_and_says_so() {
    let mut s = Setup::new();
    let sub = Setup::new();
    s.origin.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        &sub.url(),
        "sm",
    ]);
    s.origin.commit("submodule");
    let mut options = s.options("with-sub");
    options.recurse_submodules = true;
    // git's protocol policy stays: a submodule over `file` is not fetched.
    let report = s.clone(&options);
    let result = report.result.unwrap();
    assert!(!result.success());
    assert!(
        result.output_log.contains("transport 'file' not allowed"),
        "{}",
        result.output_log
    );
    let partial = report.partial.unwrap();
    assert_eq!(partial.directory, options.destination);
    assert!(!partial.existed_before);
    assert!(options.destination.join(".git").is_dir());

    let allowed = isolated(s.into.path())
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "protocol.file.allow")
        .with_env("GIT_CONFIG_VALUE_0", "always");
    options.destination = s.into.path().join("with-sub-2");
    let report = clone_repository(&allowed, &options, &RemoteContext::default(), |_| {}).unwrap();
    assert!(report.result.unwrap().success());
    assert!(options.destination.join("sm/two").exists());
}

#[test]
fn an_ext_url_stays_refused() {
    let s = Setup::new();
    let marker = s.into.path().join("ran");
    let mut options = s.options("ext");
    options.source = format!("ext::sh -c touch% {}", marker.display()).into();
    let report = s.clone(&options);
    let result = report.result.unwrap();
    assert!(!result.success());
    assert!(
        result.output_log.contains("not allowed"),
        "{}",
        result.output_log
    );
    assert!(!marker.exists());
}

#[test]
fn a_clone_can_be_cancelled() {
    let s = Setup::new();
    let marker = s.into.path().join("started");
    let ssh = script(
        s.into.path(),
        &format!("touch '{}'; exec sleep 30", marker.display()),
    );
    let runner = s.runner().with_env("GIT_SSH_COMMAND", ssh.as_os_str());
    let mut options = s.options("cancelled");
    options.source = "ssh://host/repo".into();
    let cancel = CancelToken::new();
    let context = RemoteContext {
        cancel: cancel.clone(),
        ..RemoteContext::default()
    };
    let started = Instant::now();
    let report = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !marker.exists() && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(10));
            }
            cancel.cancel();
        });
        clone_repository(&runner, &options, &context, |_| {}).unwrap()
    });
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(matches!(report.result, Err(GitError::Cancelled)));
    assert_eq!(report.partial, None, "git removes its directory");
    assert!(!options.destination.exists());

    // Cancelled before it starts.
    let report = clone_repository(&runner, &options, &context, |_| {}).unwrap();
    assert!(matches!(report.result, Err(GitError::Cancelled)));
}

#[test]
fn passwords_are_not_shown() {
    let s = Setup::new();
    let ssh = script(s.into.path(), "echo \"args: $*\" >&2; exit 1");
    let runner = s.runner().with_env("GIT_SSH_COMMAND", ssh.as_os_str());
    let mut options = s.options("secret");
    options.source = "ssh://me:s3cret@host/repo".into();
    let mut lines = String::new();
    let report = clone_repository(&runner, &options, &RemoteContext::default(), |e| {
        if let ProgressEvent::Line(line) = e {
            lines.push_str(&line);
        }
    })
    .unwrap();
    let result = report.result.unwrap();
    assert!(!result.success());
    assert!(
        !result.output_log.contains("s3cret"),
        "{}",
        result.output_log
    );
    assert!(!lines.contains("s3cret"), "{lines}");

    let failed = list_remote_branches(&runner, &options.source, &RemoteContext::default(), |_| {});
    let text = failed.unwrap_err().to_string();
    assert!(!text.contains("s3cret"), "{text}");

    // A password that only `insteadOf` brings in.
    let runner = runner
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "url.ssh://me:s3cret@host/.insteadOf")
        .with_env("GIT_CONFIG_VALUE_0", "work:");
    options.source = "work:repo".into();
    let report = clone_repository(&runner, &options, &RemoteContext::default(), |_| {}).unwrap();
    let log = report.result.unwrap().output_log;
    assert!(log.contains("me:***@host"), "{log}");
    assert!(!log.contains("s3cret"), "{log}");
    let failed = list_remote_branches(&runner, "work:repo", &RemoteContext::default(), |_| {});
    let text = failed.unwrap_err().to_string();
    assert!(!text.contains("s3cret"), "{text}");
}

#[test]
fn branches_of_a_repository_that_is_not_cloned() {
    let s = Setup::new();
    s.origin.git(&["branch", "feature/x"]);
    s.origin.git(&["tag", "v1"]);
    let context = RemoteContext::default();
    let branches = |source: &str| list_remote_branches(&s.runner(), source, &context, |_| {});
    assert_eq!(branches(&s.url()).unwrap(), ["feature/x", "main", "side"]);
    match branches("/nowhere/at/all") {
        Err(GitError::Failed { stderr, .. }) => {
            assert!(stderr.contains("does not appear to be"), "{stderr}");
        }
        other => panic!("{other:?}"),
    }
    assert!(is_invalid(branches("--upload-pack=x")));
}

#[test]
fn a_second_clone_into_the_same_directory_reports_nothing_of_the_first() {
    let setup = Setup::new();
    let dir = tempfile::tempdir().unwrap();
    let (waiting, release) = (dir.path().join("waiting"), dir.path().join("release"));
    // A git that stops before it clones: the library has looked at the destination by then.
    let gate = script(
        dir.path(),
        &format!(
            "case \" $* \" in *\" clone \"*) : >'{}'; i=0\n\
             while [ ! -e '{}' ] && [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done;; esac\n\
             exec git \"$@\"",
            waiting.display(),
            release.display()
        ),
    );
    let options = setup.options("same");
    let slow = setup.runner().with_program(gate);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            clone_repository(&slow, &options, &RemoteContext::default(), |_| {}).unwrap()
        });
        let start = Instant::now();
        while !waiting.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "not started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let second = clone_repository(&setup.runner(), &options, &RemoteContext::default(), |_| {});
        std::fs::write(&release, "").unwrap();
        let first = first.join().unwrap();
        match second {
            // Refused while the first one runs, which then succeeds.
            Err(GitError::Io(e)) => {
                assert_eq!(e.kind(), ErrorKind::InvalidInput);
                assert!(first.result.unwrap().success());
                assert_eq!(first.partial, None);
            }
            // Had it run, the loser must not claim the directory of the winner.
            other => {
                assert!(other.unwrap().result.unwrap().success());
                assert_eq!(first.partial, None, "{:?}", first.result);
            }
        }
    });
    // The directory is free again, and now it is not empty.
    assert!(is_invalid(clone_repository(
        &setup.runner(),
        &options,
        &RemoteContext::default(),
        |_| {}
    )));
}

#[test]
fn another_spelling_of_the_destination_is_the_same_destination() {
    let setup = Setup::new();
    let dir = tempfile::tempdir().unwrap();
    let (waiting, release) = (dir.path().join("waiting"), dir.path().join("release"));
    let gate = script(
        dir.path(),
        &format!(
            "case \" $* \" in *\" clone \"*) : >'{}'; i=0\n\
             while [ ! -e '{}' ] && [ $i -lt 200 ]; do sleep 0.1; i=$((i+1)); done;; esac\n\
             exec git \"$@\"",
            waiting.display(),
            release.display()
        ),
    );
    let into = setup.into.path();
    std::fs::create_dir(into.join("real")).unwrap();
    std::fs::create_dir(into.join("real/sub")).unwrap();
    std::os::unix::fs::symlink(into.join("real"), into.join("link")).unwrap();
    let options = setup.options("real/same");
    let slow = setup.runner().with_program(gate);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            clone_repository(&slow, &options, &RemoteContext::default(), |_| {}).unwrap()
        });
        let start = Instant::now();
        while !waiting.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "not started");
            std::thread::sleep(Duration::from_millis(10));
        }
        for spelling in ["link/same", "real/sub/../same", "link/sub/../same"] {
            let other = setup.options(spelling);
            let second =
                clone_repository(&setup.runner(), &other, &RemoteContext::default(), |_| {});
            assert!(
                matches!(&second, Err(GitError::Io(e)) if e.to_string().contains("already")),
                "{spelling}: {second:?}"
            );
        }
        std::fs::write(&release, "").unwrap();
        let first = first.join().unwrap();
        assert!(first.result.unwrap().success());
    });
}
