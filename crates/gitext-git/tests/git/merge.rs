//! Merging, and continuing or aborting a merge.

use gitext_git::{
    CancelToken, ContinueOptions, GitError, MergeOptions, Operation, OperationResult, Outcome,
    RemoteContext, StagedWork, merge, pending_autostash, prepared_message, quit_operation,
    save_pending_autostash, skip_operation,
};

use super::ops::{Fx, context, diverged, expect, refused, state_of};

fn options(branch: &str) -> MergeOptions {
    MergeOptions {
        branch: branch.to_owned(),
        ..MergeOptions::default()
    }
}

fn run(fx: &Fx, options: &MergeOptions) -> OperationResult {
    merge(&fx.runner, options, &context(), |_| {}).unwrap()
}

/// `topic` two commits ahead of `main`.
fn ahead() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("a", "a\n", "add a");
    fx.change("b", "b\n", "add b");
    fx.git(&["checkout", "-q", "main"]);
    fx
}

#[test]
fn fast_forward_then_nothing_to_do() {
    let fx = ahead();
    let result = run(&fx, &options("topic"));
    expect(&result, Outcome::Finished);
    assert!(result.head_changed && result.state.is_none());
    assert_eq!(fx.head(), fx.rev("topic"));

    let again = run(&fx, &options("topic"));
    expect(&again, Outcome::Finished);
    assert!(!again.head_changed);
    assert!(again.result.output_log.contains("Already up to date"));
}

#[test]
fn no_fast_forward_with_message_and_log() {
    let fx = ahead();
    // The dialog's choice wins over the configuration.
    fx.git(&["config", "merge.ff", "only"]);
    let result = run(
        &fx,
        &MergeOptions {
            fast_forward: false,
            message: Some("My merge\n\n# not a comment".into()),
            log: Some(5),
            ..options("topic")
        },
    );
    expect(&result, Outcome::Finished);
    assert_eq!(fx.rev("HEAD^2"), fx.rev("topic"));
    let message = fx.message("HEAD");
    assert!(
        message.starts_with("My merge\n\n# not a comment\n"),
        "{message}"
    );
    assert!(message.contains("add b"), "{message}");
    assert!(!fx.exists(".git/GITEXTRUST_MERGE_MSG"));
}

#[test]
fn squash_stages_and_prepares_the_message() {
    let fx = ahead();
    let before = fx.head();
    let result = run(
        &fx,
        &MergeOptions {
            squash: true,
            ..options("topic")
        },
    );
    expect(&result, Outcome::Finished);
    assert!(!result.head_changed && result.state.is_none());
    assert_eq!(fx.head(), before);
    assert_eq!(fx.staged(), "a\nb");
    let message = prepared_message(&fx.runner).unwrap().unwrap();
    assert!(
        message.starts_with("Squashed commit of the following:"),
        "{message}"
    );
}

#[test]
fn no_commit_stops_and_continues_with_a_message() {
    let fx = ahead();
    let result = run(
        &fx,
        &MergeOptions {
            fast_forward: false,
            no_commit: true,
            ..options("topic")
        },
    );
    expect(&result, Outcome::Stopped);
    let state = state_of(&result);
    assert_eq!(state.operation, Operation::Merge);
    assert_eq!(state.current.unwrap().to_string(), fx.rev("topic"));
    assert_eq!(state.subject.as_deref(), Some("add b"));
    assert!(!state.conflicts && !state.empty);
    assert_eq!(
        prepared_message(&fx.runner).unwrap().as_deref(),
        Some("Merge branch 'topic'")
    );

    let message = ContinueOptions {
        message: Some("Chosen\n# kept".into()),
        ..ContinueOptions::default()
    };
    expect(&fx.resume(Operation::Merge, &message), Outcome::Finished);
    assert_eq!(fx.message("HEAD"), "Chosen\n# kept");
    assert_eq!(fx.rev("HEAD^2"), fx.rev("topic"));
}

#[test]
pub(super) fn a_conflict_is_resolved_and_continued() {
    let fx = diverged();
    let result = run(&fx, &options("topic"));
    expect(&result, Outcome::Conflicts);
    let state = state_of(&result);
    assert!(state.conflicts);
    assert_eq!(state.merge_heads.len(), 1);
    assert_eq!(fx.conflicted(), ["f"]);

    // Still unresolved.
    expect(
        &fx.resume(Operation::Merge, &ContinueOptions::default()),
        Outcome::Conflicts,
    );
    fx.solve("f", "both\n");
    let result = fx.resume(Operation::Merge, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert!(result.head_changed);
    // git's message, without its "# Conflicts" lines.
    assert_eq!(fx.message("HEAD"), "Merge branch 'topic'");
}

#[test]
pub(super) fn abort_brings_the_autostash_back() {
    let fx = diverged();
    fx.write("staged", "staged\n");
    fx.git(&["add", "staged"]);
    fx.write("untracked", "untracked\n");
    let before = fx.snapshot();
    let result = run(
        &fx,
        &MergeOptions {
            autostash: true,
            ..options("topic")
        },
    );
    expect(&result, Outcome::Conflicts);
    assert!(state_of(&result).autostash);

    let result = fx.abort(Operation::Merge);
    expect(&result, Outcome::Finished);
    assert!(result.state.is_none());
    assert_eq!(fx.snapshot(), before);
    assert_eq!(fx.read("f"), "main\n");
}

#[test]
fn a_conflicting_autostash_is_reported() {
    let fx = ahead();
    fx.git(&["checkout", "-q", "topic"]);
    fx.write("f", "committed on topic\n");
    fx.git(&["commit", "-q", "-am", "topic f"]);
    fx.git(&["checkout", "-q", "main"]);
    fx.write("f", "not committed\n");
    let result = run(
        &fx,
        &MergeOptions {
            autostash: true,
            ..options("topic")
        },
    );
    expect(&result, Outcome::Conflicts);
    assert!(result.state.is_none() && result.head_changed);
    assert!(!fx.git(&["stash", "list"]).is_empty(), "the stash is kept");
}

#[test]
fn refusals_leave_everything_alone() {
    let mut fx = diverged();
    fx.write("f", "dirty\n");
    let before = fx.snapshot();
    let result = run(&fx, &options("topic"));
    expect(&result, Outcome::Failed);
    assert!(result.state.is_none() && !result.head_changed);
    assert_eq!(fx.snapshot(), before);

    for bad in ["", "-s", "--strategy=ours", "no-such-branch"] {
        refused(merge(&fx.runner, &options(bad), &context(), |_| {}));
    }
    let strategy = MergeOptions {
        strategy: Some("ours;true".into()),
        ..options("topic")
    };
    refused(merge(&fx.runner, &strategy, &context(), |_| {}));

    // A second merge during one is not reported as the first one's conflicts.
    fx.git(&["checkout", "-q", "f"]);
    expect(&run(&fx, &options("topic")), Outcome::Conflicts);
    expect(&run(&fx, &options("topic")), Outcome::Failed);
    refused(skip_operation(
        &fx.runner,
        Operation::Merge,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
    fx.abort(Operation::Merge);
    refused(gitext_git::abort_operation(
        &fx.runner,
        Operation::Merge,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));

    fx.git(&["checkout", "-q", "--orphan", "lonely"]);
    fx.commit("unrelated");
    fx.git(&["checkout", "-q", "main"]);
    expect(&run(&fx, &options("lonely")), Outcome::Failed);
    let allowed = MergeOptions {
        allow_unrelated_histories: true,
        ..options("lonely")
    };
    expect(&run(&fx, &allowed), Outcome::Finished);
}

#[test]
fn a_cancelled_token_runs_nothing() {
    let fx = ahead();
    let cancel = CancelToken::new();
    cancel.cancel();
    let context = RemoteContext {
        cancel,
        ..RemoteContext::default()
    };
    let result = merge(&fx.runner, &options("topic"), &context, |_| {});
    assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    assert_eq!(fx.subjects("HEAD"), ["base"]);
}

/// `topic` changes `f`; `main` does too, and has `g` with a change that is not committed.
fn autostash_fixture(conflicting: bool) -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.change("g", "base\n", "g");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change(if conflicting { "f" } else { "h" }, "topic\n", "topic");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main");
    fx.write("g", "not committed\n");
    fx
}

fn hook(fx: &Fx, name: &str) {
    let path = fx.path(&format!(".git/hooks/{name}"));
    std::fs::write(&path, "#!/bin/sh\nkill -9 $PPID\n").unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn an_autostash_left_by_a_killed_merge_is_reported_and_saved() {
    let fx = autostash_fixture(false);
    hook(&fx, "pre-merge-commit");
    let with_stash = MergeOptions {
        autostash: true,
        ..options("topic")
    };
    let result = run(&fx, &with_stash);
    expect(&result, Outcome::Failed);
    assert!(result.state.is_none() && !result.squash);
    let pending = result.pending_autostash.expect("an autostash");
    assert_eq!(pending_autostash(&fx.runner).unwrap(), Some(pending));
    assert_eq!(fx.read("g"), "base\n");
    let index = fx.git(&["ls-files", "--stage"]);

    // Where the stash list cannot take it, it stays where it is.
    let lock = fx.path(".git/refs/stash.lock");
    std::fs::write(&lock, "").unwrap();
    assert!(save_pending_autostash(&fx.runner).is_err());
    assert_eq!(pending_autostash(&fx.runner).unwrap(), Some(pending));
    std::fs::remove_file(lock).unwrap();

    assert_eq!(save_pending_autostash(&fx.runner).unwrap(), pending);
    assert_eq!(fx.git(&["rev-parse", "stash@{0}"]), pending.to_string());
    assert_eq!(pending_autostash(&fx.runner).unwrap(), None);
    assert_eq!(fx.git(&["ls-files", "--stage"]), index);
    fx.git(&["reset", "-q", "--hard"]);
    fx.git(&["stash", "pop", "-q"]);
    assert_eq!(fx.read("g"), "not committed\n");
    refused(save_pending_autostash(&fx.runner));
}

#[test]
fn the_conflicts_without_a_state_can_be_told_apart() {
    let squash = |autostash| MergeOptions {
        squash: true,
        autostash,
        ..options("topic")
    };
    let fx = autostash_fixture(true);
    let result = run(&fx, &squash(true));
    expect(&result, Outcome::Conflicts);
    assert!(result.state.is_none() && result.squash);
    assert!(result.pending_autostash.is_some());
    assert!(fx.git(&["stash", "list"]).is_empty());
    // Committing the squash applies it.
    fx.solve("f", "solved\n");
    fx.git(&["commit", "-q", "-m", "squashed"]);
    assert_eq!(fx.read("g"), "not committed\n");
    assert_eq!(pending_autostash(&fx.runner).unwrap(), None);

    let fx = autostash_fixture(true);
    fx.git(&["checkout", "-q", "g"]);
    let result = run(&fx, &squash(false));
    expect(&result, Outcome::Conflicts);
    assert!(result.state.is_none() && result.squash && result.pending_autostash.is_none());
    // An autostash that conflicts when applied: see `a_conflicting_autostash_is_reported`.
}

#[test]
fn prepared_messages_keep_lines_that_look_like_comments() {
    for comment in ["#", ";"] {
        let mut fx = Fx::new();
        fx.git(&["config", "core.commentChar", comment]);
        fx.change("f", "base\n", "base");
        fx.git(&["checkout", "-q", "-b", "topic"]);
        fx.write("f", "topic\n");
        fx.git(&["add", "f"]);
        let message = "subject\n\n#123 is fixed here\n; and this";
        fx.git(&["commit", "-q", "--cleanup=verbatim", "-m", message]);
        fx.git(&["checkout", "-q", "main"]);
        fx.change("f", "main\n", "main");
        fx.try_git(&["cherry-pick", "topic"]);
        assert_eq!(
            prepared_message(&fx.runner).unwrap().as_deref(),
            Some(message),
            "{comment}"
        );
    }
}

#[test]
fn quitting_a_merge_keeps_what_it_staged_and_its_autostash() {
    let fx = autostash_fixture(false);
    let held = MergeOptions {
        autostash: true,
        no_commit: true,
        ..options("topic")
    };
    expect(&run(&fx, &held), Outcome::Stopped);
    let index = fx.git(&["ls-files", "--stage"]);
    let message = prepared_message(&fx.runner).unwrap();
    let result = quit_operation(&fx.runner, Operation::Merge, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Finished);
    assert!(result.state.is_none() && result.pending_autostash.is_none());
    assert_eq!(fx.git(&["ls-files", "--stage"]), index);
    assert_eq!(prepared_message(&fx.runner).unwrap(), message);
    assert_eq!(fx.git(&["stash", "list", "--format=%gs"]), "autostash");
}

#[test]
fn a_squash_conflict_prepares_the_squash_message() {
    let fx = diverged();
    let options = MergeOptions {
        squash: true,
        ..options("topic")
    };
    let result = run(&fx, &options);
    expect(&result, Outcome::Conflicts);
    assert!(result.squash);
    let message = prepared_message(&fx.runner).unwrap().unwrap();
    assert!(
        message.starts_with("Squashed commit of the following:"),
        "{message:?}"
    );
    assert!(message.contains("topic f") && !message.contains("# Conflicts"));
}

#[test]
fn a_signed_tag_is_merged_without_its_signature_in_the_message() {
    let fx = ahead();
    let gpg = fx.path(".git/fake-gpg");
    // Signs with a block, verifies with two lines about it.
    std::fs::write(
        &gpg,
        "#!/bin/sh\ncase \"$*\" in\n\
         *--verify*) echo 'gpg: Signature made today' >&2; echo 'gpg: Good signature' >&2;\n\
         echo '[GNUPG:] GOODSIG 1234 me';;\n\
         *) cat >/dev/null; printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nabc\\n=xy\\n\
         -----END PGP SIGNATURE-----\\n'; echo '[GNUPG:] SIG_CREATED ' >&2;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&gpg, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fx.git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    let text = "first tag\n\n#5 is in it";
    fx.git(&[
        "tag",
        "-s",
        "--cleanup=whitespace",
        "-m",
        text,
        "v1",
        "topic",
    ]);
    let options = MergeOptions {
        fast_forward: false,
        no_commit: true,
        log: Some(5),
        ..options("v1")
    };
    expect(&run(&fx, &options), Outcome::Stopped);
    assert!(fx.read(".git/MERGE_MSG").contains("BEGIN PGP SIGNATURE"));
    let message = prepared_message(&fx.runner).unwrap().unwrap();
    assert!(message.starts_with("Merge tag 'v1'"), "{message:?}");
    assert!(message.contains("first tag\n\n#5 is in it"), "{message:?}");
    assert!(message.contains("* tag 'v1':"), "{message:?}");
    assert!(
        !message.contains("SIGNATURE") && !message.contains("gpg:"),
        "{message:?}"
    );
}
