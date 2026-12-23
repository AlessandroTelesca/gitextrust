//! Adding, changing, disabling and removing remotes, and the branches' upstream settings.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use gitext_git::{
    BranchUpstream, GitRunner, RemoteConfig, add_remote, branch_upstreams, configured_remotes,
    list_remotes, remove_disabled_remote, remove_remote, rename_remote, set_branch_merge,
    set_branch_remote, set_remote_enabled, set_remote_urls, validate_remote_name,
};

use super::Repo;
use super::staging::isolated;

fn repo() -> (Repo, GitRunner) {
    let mut r = Repo::new();
    r.commit("first");
    let runner = isolated(r.path());
    (r, runner)
}

fn remote(name: &str, url: &str, push_url: Option<&str>, disabled: bool) -> RemoteConfig {
    RemoteConfig {
        name: name.into(),
        url: url.into(),
        push_url: push_url.map(str::to_owned),
        disabled,
    }
}

fn remotes(runner: &GitRunner) -> Vec<RemoteConfig> {
    configured_remotes(runner).unwrap()
}

/// All values of `key`, one per line.
fn config(r: &Repo, key: &str) -> String {
    let out = super::git_cmd(r.path())
        .args(["config", "--get-all", key])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn push(url: &str) -> Option<&OsStr> {
    Some(OsStr::new(url))
}

#[test]
fn adding_renaming_and_removing() {
    let (r, runner) = repo();
    assert!(remotes(&runner).is_empty());
    add_remote(&runner, " origin ", " /a b ", push("/a b")).unwrap();
    add_remote(&runner, "up/stream.x", "/fetch", push("/push")).unwrap();
    assert_eq!(
        remotes(&runner),
        [
            remote("origin", "/a b", None, false),
            remote("up/stream.x", "/fetch", Some("/push"), false),
        ]
    );

    r.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    r.git(&["branch", "--set-upstream-to=origin/main", "main"]);
    rename_remote(&runner, "origin", "home").unwrap();
    assert_eq!(config(&r, "branch.main.remote"), "home");
    assert_eq!(r.git(&["rev-parse", "home/main"]), r.head().to_hex());
    assert!(rename_remote(&runner, "home", "up/stream.x").is_err());
    assert!(rename_remote(&runner, "home", "-x").is_err());
    assert!(rename_remote(&runner, "gone", "other").is_err());

    remove_remote(&runner, "home").unwrap();
    assert_eq!(config(&r, "branch.main.remote"), "");
    assert_eq!(r.git(&["for-each-ref", "refs/remotes"]), "");
    assert!(remove_remote(&runner, "home").is_err());
    assert_eq!(remotes(&runner).len(), 1);
}

#[test]
fn names_and_urls_are_checked() {
    let (_r, runner) = repo();
    add_remote(&runner, "origin", "/x", None).unwrap();
    for bad in ["", "-f", "a b", "a..b", "a:b", "x/", "origin"] {
        assert!(validate_remote_name(&runner, bad).is_err(), "{bad}");
        assert!(add_remote(&runner, bad, "/y", None).is_err(), "{bad}");
    }
    for bad in ["", " ", "-u", " --upload-pack=touch x"] {
        assert!(add_remote(&runner, "new", bad, None).is_err(), "{bad}");
        assert!(add_remote(&runner, "new", "/y", push(bad)).is_err() || bad.trim().is_empty());
        assert!(
            set_remote_urls(&runner, "origin", bad, None).is_err(),
            "{bad}"
        );
    }
    assert!(set_remote_urls(&runner, "nobody", "/y", None).is_err());
    assert_eq!(remotes(&runner), [remote("origin", "/x", None, false)]);
}

#[test]
fn urls_of_any_bytes() {
    let (r, runner) = repo();
    let odd = OsStr::from_bytes(b"/tmp/new\nline \xff");
    add_remote(&runner, "odd", odd, None).unwrap();
    let out = runner
        .run(["config", "-z", "--get", "remote.odd.url"])
        .unwrap();
    assert_eq!(out.stdout, b"/tmp/new\nline \xff\0");
    // Setting the same value again writes nothing and a password stays in the file only.
    set_remote_urls(&runner, "odd", odd, None).unwrap();
    add_remote(&runner, "secret", "https://me:pw@host/r", None).unwrap();
    assert_eq!(config(&r, "remote.secret.url"), "https://me:pw@host/r");
}

#[test]
fn errors_do_not_show_passwords() {
    let (r, runner) = repo();
    add_remote(&runner, "origin", "/x", None).unwrap();
    std::fs::write(r.path().join(".git/config.lock"), "").unwrap();
    let url = "https://me:s3cret@host/r";
    for error in [
        add_remote(&runner, "new", url, None).unwrap_err(),
        set_remote_urls(&runner, "origin", url, None).unwrap_err(),
        set_remote_urls(&runner, "origin", "/x", push(url)).unwrap_err(),
    ] {
        let text = format!("{error} {error:?}");
        assert!(!text.contains("s3cret"), "{text}");
    }
}

#[test]
fn changing_urls_keeps_what_was_not_changed() {
    let (r, runner) = repo();
    add_remote(&runner, "origin", "/one", None).unwrap();
    r.git(&["config", "--add", "remote.origin.pushurl", "/p1"]);
    r.git(&["config", "--add", "remote.origin.pushurl", "/p2"]);
    let shown = remotes(&runner);
    assert_eq!(shown[0].push_url.as_deref(), Some("/p2"));
    // Saved as shown, with another fetch URL: both push URLs stay.
    set_remote_urls(&runner, "origin", "/two", push("/p2")).unwrap();
    assert_eq!(config(&r, "remote.origin.url"), "/two");
    assert_eq!(config(&r, "remote.origin.pushurl"), "/p1\n/p2");
    set_remote_urls(&runner, "origin", "/two", push("/p3")).unwrap();
    assert_eq!(config(&r, "remote.origin.pushurl"), "/p3");
    set_remote_urls(&runner, "origin", "/two", None).unwrap();
    assert_eq!(config(&r, "remote.origin.pushurl"), "");
    set_remote_urls(&runner, "origin", "/two", push("/two")).unwrap();
    assert_eq!(remotes(&runner), [remote("origin", "/two", None, false)]);
}

#[test]
fn disabling_and_enabling_a_remote() {
    let (r, runner) = repo();
    add_remote(&runner, "a.b", "/fetch", push("/push")).unwrap();
    r.git(&[
        "config",
        "--add",
        "remote.a.b.fetch",
        "+refs/notes/*:refs/notes/*",
    ]);
    r.git(&["update-ref", "refs/remotes/a.b/main", "HEAD"]);
    r.git(&["config", "branch.main.remote", "a.b"]);
    r.git(&["config", "branch.main.merge", "refs/heads/main"]);
    // The settings of the section `<prefix>.a.b`, without the prefix.
    let section = |prefix: &str| {
        r.git(&[
            "config",
            "--local",
            "--get-regexp",
            &format!("^{prefix}\\."),
        ])
        .replace(&format!("{prefix}."), "")
    };
    let before = section("remote");

    set_remote_enabled(&runner, "a.b", false).unwrap();
    set_remote_enabled(&runner, "a.b", false).unwrap();
    assert!(list_remotes(&runner).unwrap().is_empty());
    assert_eq!(
        remotes(&runner),
        [remote("a.b", "/fetch", Some("/push"), true)]
    );
    assert_eq!(section("-remote"), before);
    // Nothing else is lost.
    assert_eq!(config(&r, "branch.main.remote"), "a.b");
    assert_eq!(r.git(&["rev-parse", "a.b/main"]), r.head().to_hex());
    let taken = validate_remote_name(&runner, "a.b").unwrap_err();
    assert!(taken.contains("inactive"), "{taken}");
    assert!(add_remote(&runner, "a.b", "/other", None).is_err());

    set_remote_enabled(&runner, "a.b", true).unwrap();
    set_remote_enabled(&runner, "a.b", true).unwrap();
    assert_eq!(section("remote"), before);
    assert_eq!(
        remotes(&runner),
        [remote("a.b", "/fetch", Some("/push"), false)]
    );
    assert!(set_remote_enabled(&runner, "nobody", false).is_err());
    assert!(set_remote_enabled(&runner, "nobody", true).is_err());
}

#[test]
fn a_disabled_and_an_active_remote_of_one_name() {
    let (r, runner) = repo();
    add_remote(&runner, "o", "/old", None).unwrap();
    set_remote_enabled(&runner, "o", false).unwrap();
    // Only git on the command line can make the second one.
    r.git(&["remote", "add", "o", "/new"]);
    assert_eq!(
        remotes(&runner),
        [
            remote("o", "/new", None, false),
            remote("o", "/old", None, true)
        ]
    );
    // The active one is never overwritten.
    assert!(set_remote_enabled(&runner, "o", true).is_err());
    assert_eq!(config(&r, "remote.o.url"), "/new");
    // Disabling it replaces the older one, as GE does.
    set_remote_enabled(&runner, "o", false).unwrap();
    assert_eq!(remotes(&runner), [remote("o", "/new", None, true)]);
    assert!(remove_remote(&runner, "o").is_err());
    remove_disabled_remote(&runner, "o").unwrap();
    assert!(remotes(&runner).is_empty());
    assert!(remove_disabled_remote(&runner, "o").is_err());
}

#[test]
fn upstream_settings_of_branches() {
    let (r, runner) = repo();
    r.git(&["branch", "topic/x.y"]);
    let upstream = |branch: &str, remote: Option<&str>, merge: Option<&str>| BranchUpstream {
        branch: branch.into(),
        remote: remote.map(str::to_owned),
        merge: merge.map(str::to_owned),
    };
    assert_eq!(
        branch_upstreams(&runner).unwrap(),
        [
            upstream("main", None, None),
            upstream("topic/x.y", None, None)
        ]
    );
    // A remote without a merge setting merges the branch of its own name.
    set_branch_remote(&runner, "topic/x.y", Some("origin")).unwrap();
    assert_eq!(config(&r, "branch.topic/x.y.merge"), "refs/heads/topic/x.y");
    set_branch_merge(&runner, "topic/x.y", Some("other")).unwrap();
    set_branch_remote(&runner, "topic/x.y", Some(".")).unwrap();
    assert_eq!(
        branch_upstreams(&runner).unwrap()[1],
        upstream("topic/x.y", Some("."), Some("other"))
    );
    set_branch_remote(&runner, "topic/x.y", None).unwrap();
    set_branch_merge(&runner, "topic/x.y", Some("")).unwrap();
    set_branch_merge(&runner, "topic/x.y", None).unwrap();
    assert_eq!(
        branch_upstreams(&runner).unwrap()[1],
        upstream("topic/x.y", None, None)
    );
    assert!(set_branch_remote(&runner, "none", Some("origin")).is_err());
    assert!(set_branch_remote(&runner, "main", Some("-x")).is_err());
    assert!(set_branch_merge(&runner, "main", Some("--unset")).is_err());
}
