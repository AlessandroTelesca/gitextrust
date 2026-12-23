//! Creating, reading, deleting and pushing tags.

use std::process::Command;

use gitext_git::{
    CreateTag, ForceMode, GitError, GitRunner, PushStatus, RejectReason, RemoteContext, TagKind,
    create_tag, delete_remote_tag, delete_tags, push_all_tags, push_tag, tag_details,
    validate_tag_name,
};

use super::staging::isolated;
use super::{Repo, git_in};

fn repo() -> (Repo, GitRunner) {
    let mut r = Repo::new();
    r.commit("first");
    r.commit("second");
    let runner = isolated(r.path());
    (r, runner)
}

fn tag(name: &str, kind: TagKind) -> CreateTag {
    CreateTag {
        name: name.into(),
        target: "HEAD".into(),
        kind,
        message: "release".into(),
        force: false,
    }
}

#[test]
fn lightweight_and_annotated_tags() {
    let (r, runner) = repo();
    let first = r.git(&["rev-parse", "HEAD^"]);
    // The configuration does not turn a lightweight tag into another kind.
    r.git(&["config", "tag.gpgSign", "true"]);
    create_tag(
        &runner,
        &CreateTag {
            target: first.clone(),
            ..tag("light", TagKind::Lightweight)
        },
    )
    .unwrap();
    r.git(&["config", "--unset", "tag.gpgSign"]);
    assert_eq!(r.git(&["cat-file", "-t", "refs/tags/light"]), "commit");
    let details = tag_details(&runner, "light").unwrap();
    assert_eq!(details.object, details.target);
    assert_eq!(details.target.to_hex(), first);
    assert!(details.annotation.is_none());

    let message = "-v1 release\n\n# not a comment\nümlaut";
    create_tag(
        &runner,
        &CreateTag {
            message: message.into(),
            ..tag("rel/v1", TagKind::Annotated)
        },
    )
    .unwrap();
    let details = tag_details(&runner, "rel/v1").unwrap();
    assert_ne!(details.object, details.target);
    assert_eq!(details.target, r.head());
    let annotation = details.annotation.unwrap();
    assert_eq!(annotation.message, message);
    assert_eq!(annotation.tagger_name, "Carl Committer");
    assert_eq!(annotation.tagger_email, "carl@example.com");
    assert_eq!(annotation.time, 1_600_000_100);
    assert!(!annotation.signed);
}

#[test]
fn moving_a_tag_needs_force() {
    let (r, runner) = repo();
    let mut options = tag("v1", TagKind::Lightweight);
    options.target = "HEAD^".into();
    create_tag(&runner, &options).unwrap();
    options.target = "HEAD".into();
    match create_tag(&runner, &options) {
        Err(GitError::Failed { stderr, .. }) => assert!(stderr.contains("already exists")),
        other => panic!("{other:?}"),
    }
    assert_ne!(r.git(&["rev-parse", "v1"]), r.git(&["rev-parse", "HEAD"]));
    options.force = true;
    let output = create_tag(&runner, &options).unwrap();
    assert!(output.contains("Updated tag"), "{output}");
    assert_eq!(r.git(&["rev-parse", "v1"]), r.git(&["rev-parse", "HEAD"]));
}

#[test]
fn tag_names_and_targets_are_checked() {
    let (r, runner) = repo();
    create_tag(&runner, &tag("a/b", TagKind::Lightweight)).unwrap();
    for bad in [
        "", "  ", "-d", "HEAD", "a b", "x..y", "x:y", "x*", "end.lock",
    ] {
        assert!(validate_tag_name(&runner, bad).is_err(), "{bad}");
        assert!(
            create_tag(&runner, &tag(bad, TagKind::Lightweight)).is_err(),
            "{bad}"
        );
    }
    assert_eq!(validate_tag_name(&runner, " v2 ").unwrap(), "v2");
    for taken in ["a/b", "a", "a/b/c"] {
        assert!(validate_tag_name(&runner, taken).is_err(), "{taken}");
    }
    for target in ["--all", "nothing", "HEAD^{tree}"] {
        let options = CreateTag {
            target: target.into(),
            ..tag("v3", TagKind::Lightweight)
        };
        assert!(create_tag(&runner, &options).is_err(), "{target}");
    }
    assert_eq!(r.git(&["tag"]), "a/b");
    assert!(tag_details(&runner, "missing").is_err());
}

#[test]
fn signed_tags_with_an_ssh_key() {
    let (r, runner) = repo();
    let keys = tempfile::tempdir().unwrap();
    let key = keys.path().join("key");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(made.success());
    let key = key.to_str().unwrap().to_owned();
    r.git(&["config", "gpg.format", "ssh"]);

    let given = TagKind::Signed {
        key: Some(key.clone()),
    };
    create_tag(&runner, &tag("given", given)).unwrap();
    r.git(&["config", "user.signingkey", &key]);
    create_tag(&runner, &tag("default", TagKind::Signed { key: None })).unwrap();
    for name in ["given", "default"] {
        let annotation = tag_details(&runner, name).unwrap().annotation.unwrap();
        assert!(annotation.signed, "{name}");
        assert_eq!(annotation.message, "release");
    }
    let missing = TagKind::Signed {
        key: Some("/nowhere/key".into()),
    };
    assert!(create_tag(&runner, &tag("bad", missing)).is_err());
    assert_eq!(r.git(&["tag"]), "default\ngiven");
}

#[test]
fn deleting_several_tags() {
    let (r, runner) = repo();
    for name in ["a", "b", "c"] {
        r.git(&["tag", name]);
    }
    let report = delete_tags(&runner, &["a", "nope", "c", "--all"]).unwrap();
    assert_eq!(report.deleted, ["a", "c"]);
    let refused: Vec<&str> = report.refused.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(refused, ["nope", "--all"]);
    assert_eq!(r.git(&["tag"]), "b");
}

#[test]
fn pushing_tags_and_deleting_them_on_the_remote() {
    let (mut r, runner) = repo();
    let origin = tempfile::tempdir().unwrap();
    git_in(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
    r.git(&["remote", "add", "origin", origin.path().to_str().unwrap()]);
    r.git(&["tag", "v1"]);
    r.git(&["tag", "-a", "-m", "two", "v2"]);
    let remote_tags = || git_in(origin.path(), &["tag"]);
    let context = RemoteContext::default();
    let push_one =
        |name: &str, force| push_tag(&runner, "origin", name, force, &context, |_| {}).unwrap();

    let result = push_one("v1", ForceMode::None);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(result.refs[0].status, PushStatus::New);
    assert_eq!(remote_tags(), "v1");

    let result = push_all_tags(&runner, "origin", ForceMode::None, &context, |_| {}).unwrap();
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(remote_tags(), "v1\nv2");
    // No branch went with them.
    assert_eq!(git_in(origin.path(), &["for-each-ref", "refs/heads"]), "");

    r.commit("third");
    r.git(&["tag", "-f", "v1"]);
    let result = push_one("v1", ForceMode::None);
    assert_eq!(
        result.refs[0].status,
        PushStatus::Rejected(RejectReason::AlreadyExists)
    );
    let result = push_one("v1", ForceMode::Force);
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(
        git_in(origin.path(), &["rev-parse", "v1"]),
        r.head().to_hex()
    );

    for bad in ["*", "v1:main", "-f"] {
        assert!(push_tag(&runner, "origin", bad, ForceMode::None, &context, |_| {}).is_err());
        assert!(delete_remote_tag(&runner, "origin", bad, &context, |_| {}).is_err());
    }
    let result = delete_remote_tag(&runner, "origin", "v1", &context, |_| {}).unwrap();
    assert!(result.success(), "{}", result.result.output_log);
    assert_eq!(result.refs[0].status, PushStatus::Deleted);
    assert_eq!(remote_tags(), "v2");
    assert_eq!(r.git(&["tag"]), "v1\nv2");
    let gone = delete_remote_tag(&runner, "origin", "v1", &context, |_| {}).unwrap();
    // git accepts deleting what is not there.
    assert!(gone.success(), "{}", gone.result.output_log);
}

#[test]
fn signing_has_no_terminal_to_block_on() {
    let (r, runner) = repo();
    let dir = tempfile::tempdir().unwrap();
    let (gpg, seen) = (dir.path().join("gpg"), dir.path().join("session"));
    // The session of the signing program; it fails like a pinentry that cannot ask.
    std::fs::write(
        &gpg,
        format!(
            "#!/bin/sh\ncut -d' ' -f6 /proc/$$/stat >'{}'\nexit 1\n",
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gpg, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    r.git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    let signed = tag("s1", TagKind::Signed { key: None });
    assert!(matches!(
        create_tag(&runner, &signed),
        Err(GitError::Failed { .. })
    ));
    let own = std::fs::read_to_string("/proc/self/stat").unwrap();
    let own = own
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(3)
        .unwrap();
    assert_ne!(std::fs::read_to_string(seen).unwrap().trim(), own);
}
