//! Commit, amend, hooks, the message and the template.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use gitext_git::{
    CommitOptions, CommitResult, GitError, GpgSign, commit, commit_template, last_commit_message,
    stage_lines, stage_paths, status, submodule_changes_message, unstaged_diff,
};

use super::ops::Fx;
use super::staging::Work;

fn message(text: &str) -> CommitOptions {
    CommitOptions {
        message: text.to_owned(),
        ..CommitOptions::default()
    }
}

fn hook(w: &Work, name: &str, script: &str) {
    let path = w.path_of(".git/hooks").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn body(w: &Work) -> String {
    w.raw(&["log", "-1", "--format=%B"])
}

fn failure(result: gitext_git::Result<CommitResult>) -> String {
    match result {
        Err(GitError::Failed { stderr, .. }) => stderr,
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[test]
pub(super) fn commit_on_an_unborn_branch_and_on_top_of_it() {
    let w = Work::new();
    assert_eq!(last_commit_message(&w.runner).unwrap(), None);
    w.write("a", "a\n");
    stage_paths(&w.runner, &["a"]).unwrap();
    let first = commit(&w.runner, &message("first")).unwrap();
    assert_eq!(first.id, w.repo.head());
    assert!(first.output.contains("first"), "{}", first.output);
    assert_eq!(
        w.raw(&["log", "--format=%an <%ae> %at|%cn %ct|%P|%s"]),
        "Ada Author <ada@example.com> 1600000000|Carl Committer 1600000100||first\n"
    );
    assert_eq!(w.raw(&["show", "HEAD:a"]), "a\n");
    assert!(!w.path_of(".git/COMMITMESSAGE").exists());

    w.write("a", "a\nb\nc\n");
    let entry = status(&w.runner, &Default::default()).unwrap().entries[0].clone();
    let diff = unstaged_diff(&w.runner, &entry, &Default::default()).unwrap();
    // Commit one of the two new lines.
    stage_lines(&w.runner, &diff, &[(0, 1)]).unwrap();
    let second = commit(&w.runner, &message("second")).unwrap();
    assert_eq!(w.raw(&["show", "HEAD:a"]), "a\nb\n");
    assert_eq!(
        w.raw(&["log", "-1", "--format=%H %P"]),
        format!("{} {}\n", second.id, first.id)
    );
}

#[test]
fn amend_changes_message_and_content() {
    let mut w = Work::new();
    w.add_commit("base", "base\n");
    let base = w.repo.head();
    w.add_commit("f", "one\n");
    assert_eq!(
        last_commit_message(&w.runner).unwrap().as_deref(),
        Some("add f")
    );
    let amend = |text: &str| CommitOptions {
        amend: true,
        ..message(text)
    };
    // Only the message.
    let renamed = commit(&w.runner, &amend("better")).unwrap();
    assert_eq!(body(&w), "better\n\n");
    // And the content.
    w.write("f", "two\n");
    stage_paths(&w.runner, &["f"]).unwrap();
    let changed = commit(&w.runner, &amend("better still")).unwrap();
    assert_ne!(renamed.id, changed.id);
    assert_eq!(w.raw(&["show", "HEAD:f"]), "two\n");
    assert_eq!(
        w.raw(&["log", "--format=%s %P"]).lines().next().unwrap(),
        format!("better still {base}")
    );
    assert_eq!(w.raw(&["rev-list", "--count", "HEAD"]), "2\n");
}

#[test]
fn messages_are_kept_and_formatted_as_in_ge() {
    let mut w = Work::new();
    w.add_commit("seed", "s\n");
    let allow = |text: &str| CommitOptions {
        allow_empty: true,
        ..message(text)
    };
    let long = "Subject with é\n\nFirst paragraph\n  indented\n\n#42 is not a comment\n- item";
    commit(&w.runner, &allow(long)).unwrap();
    assert_eq!(body(&w), format!("{long}\n\n"));
    assert_eq!(
        last_commit_message(&w.runner).unwrap().as_deref(),
        Some(long)
    );

    // The second line is kept empty, template comments go.
    let templated = CommitOptions {
        using_template: true,
        ..allow("# comment\nsubject\nbody\n# another")
    };
    commit(&w.runner, &templated).unwrap();
    assert_eq!(body(&w), "subject\n\nbody\n\n");
    let tight = CommitOptions {
        ensure_second_line_empty: false,
        ..allow("subject\nbody")
    };
    commit(&w.runner, &tight).unwrap();
    assert_eq!(body(&w), "subject\nbody\n\n");

    // git's own refusals.
    assert!(failure(commit(&w.runner, &allow("  \n\n"))).contains("empty commit message"));
    let nothing = failure(commit(&w.runner, &message("nothing")));
    assert!(nothing.contains("nothing to commit"), "{nothing}");
    // The message survives a failure.
    assert_eq!(w.read(".git/COMMITMESSAGE"), "nothing\n");
}

#[test]
fn sign_off_and_author() {
    let mut w = Work::new();
    w.add_commit("seed", "s\n");
    let options = CommitOptions {
        sign_off: true,
        allow_empty: true,
        author: Some("  \"Olga Other <olga@example.com>\"  ".to_owned()),
        ..message("signed")
    };
    commit(&w.runner, &options).unwrap();
    assert_eq!(
        w.raw(&["log", "-1", "--format=%an <%ae>|%cn|%B"]),
        "Olga Other <olga@example.com>|Carl Committer|signed\n\n\
         Signed-off-by: Carl Committer <carl@example.com>\n\n"
    );
}

#[test]
fn hooks_run_report_and_can_be_skipped() {
    let w = Work::new();
    w.write("a", "a\n");
    stage_paths(&w.runner, &["a"]).unwrap();
    hook(
        &w,
        "pre-commit",
        "echo to stdout\necho to stderr >&2\nexit 1",
    );
    let output = failure(commit(&w.runner, &message("blocked")));
    assert!(
        output.contains("to stdout") && output.contains("to stderr"),
        "{output}"
    );
    assert!(last_commit_message(&w.runner).unwrap().is_none());

    let skip = CommitOptions {
        no_verify: true,
        ..message("skipped")
    };
    commit(&w.runner, &skip).unwrap();
    assert_eq!(body(&w), "skipped\n\n");

    // A passing hook's output reaches the caller too.
    hook(&w, "pre-commit", "echo checked");
    hook(&w, "commit-msg", "echo tagged >> \"$1\"");
    let options = CommitOptions {
        allow_empty: true,
        ..message("hooked")
    };
    let result = commit(&w.runner, &options).unwrap();
    assert!(result.output.contains("checked"), "{}", result.output);
    assert_eq!(body(&w), "hooked\ntagged\n\n");
}

#[test]
fn commit_in_a_linked_worktree() {
    let mut w = Work::new();
    w.add_commit("seed", "s\n");
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    w.repo
        .git(&["worktree", "add", "-q", linked.to_str().unwrap()]);
    let runner = super::staging::isolated(&linked);
    std::fs::write(linked.join("n"), "n\n").unwrap();
    stage_paths(&runner, &["n"]).unwrap();
    let result = commit(&runner, &message("linked")).unwrap();
    assert_eq!(w.raw(&["rev-parse", "linked"]), format!("{}\n", result.id));
}

#[test]
fn commit_template_is_read_from_the_config() {
    let w = Work::new();
    assert_eq!(commit_template(&w.runner).unwrap(), None);
    w.write("tpl.txt", "# relative\nsubject\n");
    w.repo.git(&["config", "commit.template", "tpl.txt"]);
    assert_eq!(
        commit_template(&w.runner).unwrap().as_deref(),
        Some("# relative\nsubject\n")
    );
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("msg"), "from home\n").unwrap();
    w.repo.git(&["config", "commit.template", "~/msg"]);
    let runner = w.runner.clone().with_env("HOME", home.path());
    assert_eq!(
        commit_template(&runner).unwrap().as_deref(),
        Some("from home\n")
    );
    w.repo.git(&["config", "commit.template", "nowhere"]);
    let error = commit_template(&w.runner).unwrap_err().to_string();
    assert!(error.contains("nowhere"), "{error}");
}

#[test]
fn the_gpg_choice_reaches_git() {
    let w = Work::new();
    w.write("a", "a\n");
    stage_paths(&w.runner, &["a"]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (gpg, seen) = (dir.path().join("gpg"), dir.path().join("seen"));
    // Writes down what it was asked for and signs nothing.
    let script = format!("#!/bin/sh\necho \"$@\" >>'{}'\nexit 1\n", seen.display());
    std::fs::write(&gpg, script).unwrap();
    std::fs::set_permissions(&gpg, std::fs::Permissions::from_mode(0o755)).unwrap();
    w.repo
        .git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    let signed = |gpg_sign| CommitOptions {
        gpg_sign,
        allow_empty: true,
        ..message("signed")
    };
    failure(commit(&w.runner, &signed(GpgSign::Yes)));
    failure(commit(&w.runner, &signed(GpgSign::Key(" 0xABC ".into()))));
    let asked = std::fs::read_to_string(&seen).unwrap();
    assert!(asked.lines().nth(1).unwrap().ends_with("0xABC"), "{asked}");
    w.repo.git(&["config", "commit.gpgsign", "true"]);
    failure(commit(&w.runner, &signed(GpgSign::Default)));
    commit(&w.runner, &signed(GpgSign::No)).unwrap();
    assert_eq!(std::fs::read_to_string(&seen).unwrap().lines().count(), 3);
}

#[test]
fn the_message_for_moved_submodules() {
    let mut lib = Fx::new();
    lib.commit("one");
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
        "mod ule",
    ]);
    // A submodule that is new has no commit to come from.
    let staged = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    let message = submodule_changes_message(&fx.runner, &staged(&["mod ule"])).unwrap();
    assert_eq!(message, None);
    fx.commit("sub");
    super::git_in(
        &fx.path("mod ule"),
        &["commit", "-q", "--allow-empty", "-m", "two"],
    );
    fx.write("other", "o\n");
    fx.git(&["add", "-A"]);
    let message = submodule_changes_message(&fx.runner, &staged(&["mod ule", "other"]))
        .unwrap()
        .unwrap();
    let lines: Vec<&str> = message.lines().collect();
    assert_eq!(lines[0], "Submodule mod ule updated", "{message}");
    assert_eq!(lines[2], "Submodule mod ule:", "{message}");
    assert!(
        lines[3].starts_with("    > ") && lines[3].ends_with(" - two"),
        "{message}"
    );
    let none = submodule_changes_message(&fx.runner, &staged(&["other"])).unwrap();
    assert_eq!(none, None);
}

#[test]
fn signing_a_commit_has_no_terminal_to_block_on() {
    let w = Work::new();
    w.write("a", "a\n");
    stage_paths(&w.runner, &["a"]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (gpg, seen) = (dir.path().join("gpg"), dir.path().join("seen"));
    // The session of the signing program and its GPG_TTY; it fails like a pinentry that cannot ask.
    std::fs::write(
        &gpg,
        format!(
            "#!/bin/sh\necho \"$(cut -d' ' -f6 /proc/$$/stat) ${{GPG_TTY:-unset}}\" >'{}'\nexit 1\n",
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gpg, std::fs::Permissions::from_mode(0o755)).unwrap();
    w.repo
        .git(&["config", "gpg.program", gpg.to_str().unwrap()]);
    w.repo.git(&["config", "commit.gpgsign", "true"]);
    let runner = w.runner.clone().with_env("GPG_TTY", "/dev/pts/9");
    failure(commit(&runner, &message("signed")));
    let own = std::fs::read_to_string("/proc/self/stat").unwrap();
    let own = own
        .rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .nth(3)
        .unwrap();
    let seen = std::fs::read_to_string(seen).unwrap();
    let (session, tty) = seen.trim().split_once(' ').unwrap();
    assert_ne!(session, own);
    assert_eq!(tty, "unset");
}
