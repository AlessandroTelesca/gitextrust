//! A rebase that was cut off, or that another program runs.

use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use egui::{Key, Role};

use crate::support::*;

/// A git of "another program", in a process group of its own: dropping kills it with what it
/// started.
struct Elsewhere(std::process::Child);

impl Elsewhere {
    /// `git rebase main`, held in the hook of its first step.
    fn rebase(dir: &Path) -> Self {
        hook(
            &dir.join(".git/hooks"),
            "prepare-commit-msg",
            "touch .git/in-hook\nexec sleep 60",
        );
        let child = Command::new("git")
            .args(["rebase", "-q", "main"])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let this = Self(child);
        let start = std::time::Instant::now();
        while !dir.join(".git/in-hook").exists() {
            assert!(start.elapsed().as_secs() < 30, "the hook");
            std::thread::yield_now();
        }
        this
    }

    /// `git rebase -i main`, held in the editor of a `reword` of its first step, whose commit
    /// it has made by then.
    fn reword(dir: &Path) -> Self {
        let child = Command::new("git")
            .args(["rebase", "-q", "-i", "main"])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_SEQUENCE_EDITOR", "sed -i '1s/^pick/reword/'")
            .env("GIT_EDITOR", "sh -c 'touch .git/in-editor; exec sleep 60'")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let this = Self(child);
        let start = std::time::Instant::now();
        while !dir.join(".git/in-editor").exists() {
            assert!(start.elapsed().as_secs() < 30, "the editor");
            std::thread::yield_now();
        }
        this
    }

    fn is_running(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Elsewhere {
    fn drop(&mut self) {
        let group = format!("-{}", self.0.id());
        let _ = Command::new("kill").args(["-KILL", "--", &group]).status();
        let _ = self.0.wait();
    }
}

const ELSEWHERE: &str = "finish it there. Continue here only if it was stopped.";

#[test]
fn a_rebase_another_program_may_still_run_is_continued_only_after_a_question() {
    let dir = make_rebase_repo("rb-elsewhere");
    let mut other = Elsewhere::rebase(&dir);
    let done = std::fs::read(dir.join(".git/rebase-merge/done")).unwrap();
    let mut h = open_ops(&dir);
    label_with(&mut h, "or is still running in another program.");
    label_with(&mut h, "git itself would leave out commit");

    // Cancel is the default of both.
    click(&mut h, Role::Button, "Continue");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Continue here", Key::Enter);
    click(&mut h, Role::Button, "Skip");
    let text = label_with(&mut h, ELSEWHERE);
    assert!(text.contains("\"One\""), "{text}");
    dismiss(&mut h, "Skip commit", Key::Enter);
    assert!(other.is_running());
    assert_eq!(
        std::fs::read(dir.join(".git/rebase-merge/done")).unwrap(),
        done
    );

    // It stops, and the user knows.
    drop(other);
    std::fs::remove_file(dir.join(".git/hooks/prepare-commit-msg")).unwrap();
    click(&mut h, Role::Button, "Continue");
    click(&mut h, Role::Button, "Continue here");
    rebase_report(&mut h);
    let subjects: Vec<String> = series_of(&dir)
        .iter()
        .map(|l| l.split('|').next().unwrap().to_owned())
        .collect();
    assert_eq!(subjects, ["One", "Two", "Three"]);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_own_cancel_is_continued_without_a_question_and_loses_no_commit() {
    let dir = make_rebase_repo("rb-own-cancel");
    // Holds the second step.
    hook(
        &dir.join(".git/hooks"),
        "prepare-commit-msg",
        "if [ -f .git/first ]; then touch .git/in-hook; exec sleep 60; fi\ntouch .git/first",
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the hook", |_| dir.join(".git/in-hook").exists());
    click(&mut h, Role::Button, "Abort");
    let warning = "Continue here, not in a terminal: git itself would leave out commit";
    wait_for(&mut h, "the warning", |h| {
        h.state()
            .process_log()
            .is_some_and(|log| log.contains(warning))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    label_with(&mut h, "stopped in the middle of commit");
    label_with(&mut h, warning);
    std::fs::remove_file(dir.join(".git/hooks/prepare-commit-msg")).unwrap();

    // What is left, without the step that was cut off.
    click(&mut h, Role::Button, "Edit todo...");
    wait_for_label(&mut h, Role::ListItem, "pick Three");
    h.run();
    label_with(&mut h, "The step that was cut off is not listed");
    assert!(!has(&h, Role::ListItem, "pick Two"));
    key(&mut h, Key::Escape);
    assert!(!has(&h, Role::ListItem, "pick Three"), "closed");

    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cancel_in_the_middle_of_a_checkout_refuses_continue_and_names_what_abort_discards() {
    let dir = make_commit_repo("rb-partly");
    run(&dir, &["checkout", "-q", "-b", "topic"]);
    commit_file(&dir, "one.txt", "1\n", "One");
    std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
    std::fs::write(dir.join("z.txt"), "z\n").unwrap();
    run(&dir, &["add", "a.txt", "z.txt"]);
    run(&dir, &["commit", "-q", "-m", "Two"]);
    run(&dir, &["checkout", "-q", "main"]);
    commit_file(&dir, "m.txt", "m\n", "Main moves");
    run(&dir, &["checkout", "-q", "topic"]);
    let old = commit_of(&dir, "topic");
    // Writing z.txt, after a.txt, hangs.
    let attributes = dir.join(".git/info/attributes");
    std::fs::create_dir_all(dir.join(".git/info")).unwrap();
    std::fs::write(&attributes, "z.txt filter=hold\n").unwrap();
    run(
        &dir,
        &[
            "config",
            "filter.hold.smudge",
            "touch .git/in-filter; exec sleep 60",
        ],
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the filter", |_| {
        dir.join(".git/in-filter").exists()
    });
    click(&mut h, Role::Button, "Abort");
    wait_for(&mut h, "the warning", |h| {
        h.state()
            .process_log()
            .is_some_and(|log| log.contains("would leave out commit"))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    std::fs::remove_file(&attributes).unwrap();
    label_with(&mut h, "The work tree may be partly changed");

    click(&mut h, Role::Button, "Continue");
    let why = close_message(&mut h);
    assert!(why.contains("Two"), "{why}");
    h.run();
    assert!(git_keeps(&dir, "rebase-merge"));

    let named = "your own edits among them:\n  a.txt";
    click(&mut h, Role::Button, "Skip");
    label_with(&mut h, named);
    dismiss(&mut h, "Skip commit", Key::Enter);
    click(&mut h, Role::Button, "Abort");
    label_with(&mut h, named);
    click(&mut h, Role::Button, "Abort the rebase");
    wait_op(&mut h, "the abort", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(commit_of(&dir, "topic"), old);
    assert_eq!(head_branch(&dir), "topic");
    assert_eq!(read_file_of(&dir, "a.txt"), "changed\n");
    assert_eq!(read_file_of(&dir, "z.txt"), "z\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_steps_left_of_a_stopped_rebase_are_edited_from_the_bar() {
    let dir = make_rebase_repo("rb-edit-todo");
    let mut h = open_ops(&dir);
    open_todo(&mut h);
    click(&mut h, Role::ListItem, "pick One");
    h.run();
    key(&mut h, Key::E);
    click(&mut h, Role::Button, "Rebase");
    wait_op(&mut h, "the stop", || git_keeps(&dir, "rebase-merge"));
    click(&mut h, Role::Button, "Edit todo...");
    wait_for_label(&mut h, Role::ListItem, "pick Three");
    h.run();
    click(&mut h, Role::ListItem, "pick Three");
    h.run();
    key(&mut h, Key::D);
    click(&mut h, Role::Button, "Save todo list (drop 1 commit)");
    wait_for(&mut h, "the list to be saved", |h| {
        !h.state().is_operation_busy()
    });
    h.run();
    if h.state().process_log().is_some() {
        click(&mut h, Role::Button, "OK");
    }
    h.run();
    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two"].map(rewritten));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cancelled_pull_with_rebase_points_to_continue_here() {
    let (mut h, dir) = open_remote_fixture("fx-rebase-cut", "");
    Other::new("fx-rebase-cut").push("theirs.txt", "t\n", "Theirs");
    commit_file(&dir, "mine.txt", "m\n", "Mine");

    abort_pull_in_hook(&mut h, &dir, "prepare-commit-msg", "Pull - rebase");
    let text = pull_left(&mut h, &dir, "prepare-commit-msg");
    assert!(
        text.contains("Continue here, not in a terminal: git itself would leave out commit"),
        "{text}"
    );
    assert!(text.contains("\"Continue\" above the history"), "{text}");
    assert!(!text.contains("git rebase --continue"), "{text}");
    click(&mut h, Role::Button, "Continue");
    wait_op(&mut h, "the rebase", || !git_keeps(&dir, "rebase-merge"));
    assert_eq!(head_subject(&dir), "Mine");
    clean_up("fx-rebase-cut", dir);
}

#[test]
fn a_step_another_program_has_committed_is_taken_over_only_after_a_question() {
    let dir = make_rebase_repo("rb-unsettled");
    let mut other = Elsewhere::reword(&dir);
    let done = std::fs::read(dir.join(".git/rebase-merge/done")).unwrap();
    let mut h = open_ops(&dir);

    // Cancel is the default of each.
    click(&mut h, Role::Button, "Continue");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Continue here", Key::Enter);
    click(&mut h, Role::Button, "Skip");
    label_with(&mut h, ELSEWHERE);
    dismiss(&mut h, "Skip commit", Key::Enter);
    click(&mut h, Role::Button, "Abort");
    let text = label_with(&mut h, ELSEWHERE);
    assert!(text.contains("Abort the rebase?"), "{text}");
    dismiss(&mut h, "Abort the rebase", Key::Enter);
    assert!(other.is_running());
    assert_eq!(
        std::fs::read(dir.join(".git/rebase-merge/done")).unwrap(),
        done
    );

    drop(other);
    click(&mut h, Role::Button, "Continue");
    click(&mut h, Role::Button, "Continue here");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir).len(), 3);
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_own_cancel_after_the_commit_of_a_step_is_continued_without_a_question() {
    let dir = make_rebase_repo("rb-own-unsettled");
    hook(
        &dir.join(".git/hooks"),
        "post-commit",
        "touch .git/in-hook; exec sleep 60",
    );
    let mut h = open_ops(&dir);
    rebase_on_row(&mut h, "Main moves", "Selected commit");
    click(&mut h, Role::Button, "Yes");
    wait_until(&mut h, "the hook", |_| dir.join(".git/in-hook").exists());
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "the cancel", |app| {
        !app.is_operation_busy() && app.process_log().is_some_and(|l| l.contains("Aborted"))
    });
    click(&mut h, Role::Button, "OK");
    h.run();
    std::fs::remove_file(dir.join(".git/hooks/post-commit")).unwrap();

    click(&mut h, Role::Button, "Continue");
    rebase_report(&mut h);
    assert_eq!(series_of(&dir), ["One", "Two", "Three"].map(rewritten));
    assert_no_rebase_state(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_cut_off_step_without_a_commit_offers_no_skip() {
    let dir = make_rebase_repo("rb-no-skip");
    let stop = "sequence.editor=sed -i '1i break'";
    run(&dir, &["-c", stop, "rebase", "-q", "-i", "main"]);
    // As if a `label` after the stop had been cut off.
    let done = dir.join(".git/rebase-merge/done");
    let steps = std::fs::read_to_string(&done).unwrap();
    std::fs::write(&done, steps + "label here\n").unwrap();
    let mut h = open_ops(&dir);
    label_with(&mut h, "stopped in the middle of the step that was cut off");
    assert!(has(&h, Role::Button, "Continue"));
    assert!(has(&h, Role::Button, "Abort"));
    assert!(!has(&h, Role::Button, "Skip"));
    let _ = std::fs::remove_dir_all(dir);
}
