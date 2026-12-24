//! The reflogs.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

use super::ops::Fx;

use gitext_git::{CancelToken, GitRunner, ReflogEntry, read_reflog, reflog_refs};

fn entries(fx: &Fx, name: &str) -> Vec<ReflogEntry> {
    read_reflog(&fx.runner, name, None, CancelToken::new()).unwrap()
}

/// `selector id subject` as `git reflog` prints it.
fn plain(fx: &Fx, name: &str) -> Vec<String> {
    fx.git(&["reflog", "--no-abbrev", "--format=%gd %H %gs", name, "--"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn shown(found: &[ReflogEntry]) -> Vec<String> {
    found
        .iter()
        .map(|e| format!("{} {} {}", e.selector, e.id, e.subject))
        .collect()
}

fn history() -> Fx {
    let mut fx = Fx::new();
    fx.commit("one");
    fx.commit("two");
    fx.git(&["checkout", "-q", "-b", "side"]);
    fx.commit("three");
    // A rename writes an entry into HEAD's log that is counted but not listed.
    fx.git(&["branch", "-m", "side", "renamed"]);
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["reset", "-q", "--hard", "HEAD~1"]);
    fx.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fx.git(&["tag", "v1"]);
    fx
}

#[test]
pub(super) fn entries_are_those_of_git_reflog() {
    let fx = history();
    for name in ["HEAD", "refs/heads/main", "refs/heads/renamed"] {
        let found = entries(&fx, name);
        assert_eq!(shown(&found), plain(&fx, name), "{name}");
        assert!(found.iter().all(|e| e.time > 1_500_000_000));
    }
    let head = entries(&fx, "HEAD");
    assert!(
        head.windows(2).any(|w| w[1].index == w[0].index + 2),
        "{head:?}"
    );
    assert_eq!(head[0].action(), "reset");
    assert_eq!(head[0].message(), "moving to HEAD~1");
    assert_eq!(head[0].selector, "HEAD@{0}");
    let main = entries(&fx, "refs/heads/main");
    assert_eq!(main[0].selector, "main@{0}");
    let first = &main[main.len() - 1];
    assert_eq!(first.action(), "commit (initial)");
    assert_eq!(first.time, 1_600_000_100);
    assert_eq!(
        read_reflog(&fx.runner, "HEAD", Some(2), CancelToken::new()).unwrap(),
        head[..2]
    );
    // A date format of the configuration does not turn selectors into dates.
    fx.git(&["config", "log.date", "iso"]);
    assert_eq!(entries(&fx, "HEAD"), head);
}

#[test]
fn refs_with_a_reflog() {
    let fx = history();
    let expected = [
        "HEAD",
        "refs/heads/main",
        "refs/heads/renamed",
        "refs/remotes/origin/main",
    ];
    assert_eq!(reflog_refs(&fx.runner).unwrap(), expected);
    // git before `reflog list`: the files are read.
    let shim = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/git/git-shim.sh");
    let old: GitRunner = fx
        .runner
        .clone()
        .with_program(shim)
        .with_env("GITEXT_SHIM_VERSION", "2.31.0");
    assert_eq!(reflog_refs(&old).unwrap(), expected);
    let linked = fx.root.join("linked");
    fx.git(&["worktree", "add", "-q", linked.to_str().unwrap()]);
    let found = reflog_refs(&old.in_dir(&linked)).unwrap();
    assert!(found.contains(&"refs/heads/main".to_owned()), "{found:?}");
    assert_eq!(found[0], "HEAD");
}

#[test]
fn refs_without_a_reflog_and_names_that_are_none() {
    let mut fx = Fx::new();
    assert!(reflog_refs(&fx.runner).unwrap().is_empty());
    assert!(entries(&fx, "HEAD").is_empty());
    fx.commit("one");
    fx.git(&["tag", "v1"]);
    assert!(entries(&fx, "refs/tags/v1").is_empty());
    for name in ["gone", "--all", "-n1"] {
        let result = read_reflog(&fx.runner, name, None, CancelToken::new());
        assert!(result.is_err(), "{name}");
    }
    let token = CancelToken::new();
    token.cancel();
    let error = read_reflog(&fx.runner, "HEAD", None, token).unwrap_err();
    assert!(error.is_cancelled());
}

#[test]
fn odd_bytes_in_messages() {
    let mut fx = Fx::new();
    fx.commit("one");
    let args = [
        OsStr::new("update-ref"),
        OsStr::new("-m"),
        OsStr::from_bytes(b"odd: \xff\xfe \t {x} @{9} %s"),
        OsStr::new("refs/heads/odd"),
        OsStr::new("HEAD"),
    ];
    assert!(
        super::git_cmd(&fx.root)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
    let found = entries(&fx, "refs/heads/odd");
    assert_eq!(found[0].subject, "odd: \u{fffd}\u{fffd} {x} @{9} %s");
    assert_eq!(found[0].selector, "odd@{0}");
    assert_eq!(found[0].message(), "\u{fffd}\u{fffd} {x} @{9} %s");
}

#[test]
fn a_large_reflog() {
    let mut fx = Fx::new();
    let head = fx.commit("one");
    let log = fx.root.join(".git/logs/HEAD");
    let mut file = std::fs::OpenOptions::new().append(true).open(log).unwrap();
    let mut lines = String::new();
    for i in 0..30_000 {
        lines.push_str(&format!(
            "{head} {head} C <c@x> {} +0000\tentry: number {i}\n",
            1_700_000_000 + i
        ));
    }
    file.write_all(lines.as_bytes()).unwrap();
    let found = entries(&fx, "HEAD");
    assert_eq!(found.len(), 30_001);
    assert_eq!(found[0].subject, "entry: number 29999");
    assert_eq!(found[0].time, 1_700_029_999);
    assert_eq!(found[30_000].selector, "HEAD@{30000}");
}
