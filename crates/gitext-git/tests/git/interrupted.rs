//! A rebase cut off in the middle of a step: continuing it loses no commit.
//!
//! The kills are made by git's own hooks and filters, which signal the process group git leads
//! (as cancelling does): no timing is involved.

use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

use gitext_git::{
    CherryPickOptions, ContinueOptions, GitError, GitRunner, Operation, Outcome, PullMode,
    PullOptions, RebaseOptions, StagedWork, TodoCommand, TodoItem, TodoList, cherry_pick,
    continue_operation, operation_state, pull, rebase, rebase_todo, skip_operation,
};

use super::git_cmd;
use super::ops::{Fx, context, expect, refused, state_of};

fn shim(runner: &GitRunner) -> GitRunner {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/git/git-shim.sh");
    runner.clone().with_program(script)
}

/// The library with a git that has no `merge-tree --write-tree` (before 2.38).
fn old_git(runner: &GitRunner) -> GitRunner {
    shim(runner).with_env("GITEXT_SHIM_OLD", "1")
}

fn hook(fx: &Fx, name: &str, body: &str) {
    let path = fx.path(&format!(".git/hooks/{name}"));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// Kills git and all it started, as a cancel does. Only in scripts git runs for the library (or
/// in a process group of their own): anywhere else it would end the tests.
const KILL: &str = "kill -TERM 0; sleep 5";

/// Counts down `.git/<name>`; kills at zero.
fn countdown(name: &str) -> String {
    format!(
        "f=.git/{name}; [ -e $f ] || exit 0; n=$(($(cat $f) - 1)); \
         if [ $n -le 0 ]; then rm $f; {KILL}; else echo $n >$f; fi"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// The step has not written any file yet.
    Before,
    /// Its checkout is half done.
    Checkout,
    /// The changes are staged, the commit is being made.
    CommitHook,
    /// The commit is made.
    PostCommit,
}

/// Sets the traps: a smudge filter for the checkout, hooks for the commit. Nothing happens until
/// one is armed.
fn traps(fx: &Fx) {
    let script = format!(
        "key=$(printf %s \"$1\" | tr / _)\n\
         f=.git/smudge-$key\n\
         if [ -e $f ]; then n=$(($(cat $f) - 1)); \
         if [ $n -le 0 ]; then rm $f; {KILL}; else echo $n >$f; fi; fi\n\
         cat\n"
    );
    std::fs::write(fx.path(".git/smudge.sh"), script).unwrap();
    fx.git(&["config", "filter.trap.smudge", "sh .git/smudge.sh %f"]);
    std::fs::write(fx.path(".git/info/attributes"), "* filter=trap\n").unwrap();
    hook(fx, "prepare-commit-msg", &countdown("commit-msg"));
    hook(fx, "post-commit", &countdown("post-commit"));
}

/// Arms the trap for the `nth` time the file is checked out or the hook runs.
fn arm(fx: &Fx, trap: &str, nth: usize) {
    std::fs::write(fx.path(&format!(".git/{trap}")), nth.to_string()).unwrap();
}

fn armed(fx: &Fx) -> bool {
    std::fs::read_dir(fx.path(".git")).unwrap().any(|e| {
        let name = e.unwrap().file_name();
        let name = name.to_string_lossy();
        name.starts_with("smudge-") || name == "commit-msg" || name == "post-commit"
    })
}

/// `main` adds `m` to `base`. `topic`, checked out, adds `one`, `two` and `three`, each with the
/// files `a_<name>` and `b_<name>` and a body of its own.
fn series() -> Fx {
    series_of(|name| format!("{name}\n\nbody of {name}"))
}

/// As [`series`], with subjects and body lines that begin like a comment.
fn hashes() -> Fx {
    series_of(|name| {
        format!("#1 {name}\n\n#42 is fixed by this\n\n# Why\n## Details\nbody of {name}")
    })
}

fn series_of(message: fn(&str) -> String) -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    for name in ["one", "two", "three"] {
        add(&mut fx, name, &message(name), &[]);
    }
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    traps(&fx);
    fx
}

/// Commits `a_<name>`, `b_<name>` and `more`.
fn add(fx: &mut Fx, name: &str, message: &str, more: &[&str]) {
    for file in [format!("a_{name}"), format!("b_{name}")] {
        fx.write(&file, &format!("{name}\n"));
        fx.git(&["add", &file]);
    }
    for file in more {
        fx.write(file, &format!("{name}\n"));
        fx.git(&["add", file]);
    }
    fx.commit(message);
}

/// As [`series`], with `side` branched off `one` (it changes `f` too) and merged back.
fn merged() -> Fx {
    merged_from(series(), "merge side")
}

/// As [`merged`], with comment lines in the messages.
fn merged_hashes() -> Fx {
    merged_from(hashes(), "#9 merge side\n\n# Why\nboth")
}

fn merged_from(mut fx: Fx, message: &str) -> Fx {
    fx.git(&["checkout", "-q", "-b", "side", "topic~2"]);
    add(&mut fx, "side", "side\n\nbody of side", &["f"]);
    fx.git(&["checkout", "-q", "topic"]);
    // With a fixed date, so that two of these are alike.
    let merged = git_cmd(&fx.root)
        .env("GIT_AUTHOR_DATE", "1700000000 +0000")
        .env("GIT_COMMITTER_DATE", "1700000000 +0000")
        .args([
            "merge",
            "-q",
            "--no-ff",
            "--cleanup=verbatim",
            "-m",
            message,
            "side",
        ])
        .output()
        .unwrap();
    assert!(merged.status.success());
    fx
}

fn interactive(merges: bool) -> RebaseOptions {
    RebaseOptions {
        onto: "main".into(),
        interactive: true,
        rebase_merges: merges,
        ..RebaseOptions::default()
    }
}

/// What a rebase left on top of `main`: parents' subjects, author, date, message, files.
fn history(fx: &Fx) -> String {
    let mut text = String::new();
    for id in fx
        .git(&["rev-list", "--reverse", "--topo-order", "main..HEAD"])
        .lines()
    {
        let parents = fx.git(&["log", "-1", "--format=%p", id]);
        let parents: Vec<String> = parents
            .split_whitespace()
            .map(|p| fx.git(&["log", "-1", "--format=%s", p]))
            .collect();
        text.push_str(&fx.git(&["log", "-1", "--format=%an <%ae> %ad%n%B", id]));
        text.push_str(&format!("parents: {parents:?}\n"));
        text.push_str(&fx.git(&["ls-tree", "-r", "--format=%(objectname) %(path)", id]));
        text.push_str("\n\n");
    }
    text
}

/// Removes by hand what half a checkout left.
fn clean_up(fx: &Fx) {
    fx.git(&["checkout", "-q", "--", "."]);
    for file in fx.git(&["ls-files", "--others"]).lines() {
        std::fs::remove_file(fx.path(file)).unwrap();
    }
}

/// Continues until nothing is in progress (`edit` stops on the way).
fn to_the_end(fx: &Fx, case: &str) {
    for _ in 0..4 {
        let Some(state) = fx.state() else { return };
        assert!(!state.conflicts, "{case}: {state:?}");
        let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
        assert!(
            matches!(result.outcome, Outcome::Finished | Outcome::Stopped),
            "{case}: {:?}\n{}",
            result.outcome,
            result.result.output_log
        );
    }
    assert!(fx.state().is_none(), "{case}: no end");
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Continue,
    Skip,
    Abort,
}

/// Changes git's list before it runs.
type Edit = fn(&mut TodoList);

/// A list to run, the step that is hit, and when.
struct Case {
    name: String,
    fixture: fn() -> Fx,
    merges: bool,
    edit: Edit,
    /// Which step of the list is hit, for the list without it.
    target: fn(&TodoList) -> usize,
    moment: Moment,
    trap: &'static str,
    nth: usize,
}

impl Case {
    fn list(&self, fx: &Fx) -> TodoList {
        let mut list = rebase_todo(&fx.runner, &interactive(self.merges)).unwrap();
        (self.edit)(&mut list);
        list
    }

    /// What an uninterrupted rebase of `list` gives.
    fn reference(&self, skip: bool) -> String {
        let fx = (self.fixture)();
        let mut list = self.list(&fx);
        if skip {
            list.items.remove((self.target)(&list));
        }
        let options = interactive(self.merges);
        let result = rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
        if result.state.is_some() {
            to_the_end(&fx, &self.name);
        }
        history(&fx)
    }

    fn run(&self, action: Action, old: bool) {
        let case = format!("{} {:?} {action:?} old={old}", self.name, self.moment);
        let mut fx = (self.fixture)();
        if old {
            fx.runner = old_git(&fx.runner);
        }
        let original = fx.snapshot();
        let list = self.list(&fx);
        let target = list.items[(self.target)(&list)].clone();
        arm(&fx, self.trap, self.nth);
        let options = interactive(self.merges);
        let result = rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
        assert!(!armed(&fx), "{case}: not hit\n{}", result.result.output_log);
        let state = fx.state().unwrap_or_else(|| panic!("{case}: not stopped"));
        let done = self.moment == Moment::PostCommit;
        assert_eq!(state.interrupted, !done, "{case}: {state:?}");
        assert_eq!(
            state.partly_changed,
            self.moment == Moment::Checkout,
            "{case}: {state:?}"
        );
        if !done {
            assert_eq!(state.current, target.commit, "{case}: {state:?}");
        }
        assert!(!state.conflicts && !state.empty, "{case}: {state:?}");
        // An `edit` that made its commit is where git would have stopped.
        let edit = target.command == TodoCommand::Edit;
        assert_eq!(state.editing, done && edit, "{case}: {state:?}");
        // Its commit is made and not recorded; the library has made a stop of an `edit`.
        assert_eq!(state.unsettled, done && !edit, "{case}: {state:?}");

        match action {
            Action::Abort => {
                let mut result = fx.abort(Operation::Rebase);
                // Half a checkout leaves untracked files, which git does not overwrite.
                if self.moment == Moment::Checkout && !result.finished() {
                    for file in fx.git(&["ls-files", "--others"]).lines() {
                        let log = &result.result.output_log;
                        assert!(log.contains(file), "{case}: {log}");
                        std::fs::remove_file(fx.path(file)).unwrap();
                    }
                    result = fx.abort(Operation::Rebase);
                }
                expect(&result, Outcome::Finished);
                assert_eq!(fx.snapshot(), original, "{case}");
                return;
            }
            Action::Skip => {
                let left = fx.git(&["ls-files", "--others"]);
                let result = fx.skip(Operation::Rebase);
                assert!(
                    matches!(result.outcome, Outcome::Finished | Outcome::Stopped),
                    "{case}: {}",
                    result.result.output_log
                );
                to_the_end(&fx, &case);
                // Never removed.
                for file in left.lines() {
                    assert!(fx.exists(file), "{case}: {file} is gone");
                }
            }
            Action::Continue => {
                if self.moment == Moment::Checkout {
                    let before = fx.snapshot();
                    let why = refused(continue_operation(
                        &fx.runner,
                        Operation::Rebase,
                        &ContinueOptions::default(),
                        &context(),
                        |_| {},
                    ));
                    assert!(why.contains("partly changed"), "{case}: {why}");
                    assert_eq!(fx.snapshot(), before, "{case}");
                    clean_up(&fx);
                }
                to_the_end(&fx, &case);
            }
        }
        // A step that made its commit has nothing left to skip.
        let skipped = action == Action::Skip && !done;
        assert_eq!(history(&fx), self.reference(skipped), "{case}");
        assert_eq!(fx.branch(), "topic", "{case}");
        assert_eq!(fx.git(&["diff", "HEAD"]), "", "{case}");
    }
}

fn run_all(cases: Vec<Case>, actions: &[Action]) {
    let mut failed = Vec::new();
    for case in cases {
        for &action in actions {
            // With this git, and with one that cannot merge without a work tree.
            for old in [false, true] {
                let run = std::panic::AssertUnwindSafe(|| case.run(action, old));
                if std::panic::catch_unwind(run).is_err() {
                    let name = format!("{} {:?} {action:?}", case.name, case.moment);
                    failed.push(format!("{name} old={old}"));
                }
            }
        }
    }
    assert!(
        failed.is_empty(),
        "{} cases:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

const ALL: [Action; 3] = [Action::Continue, Action::Skip, Action::Abort];

/// The position of the step of `two` (the second commit).
fn two(list: &TodoList) -> usize {
    list.items
        .iter()
        .position(|i| i.subject.ends_with("two"))
        .unwrap()
}

fn three(list: &TodoList) -> usize {
    list.items
        .iter()
        .position(|i| i.subject.ends_with("three"))
        .unwrap()
}

fn merge_step(list: &TodoList) -> usize {
    list.items
        .iter()
        .position(|i| i.command == TodoCommand::Merge || i.command == TodoCommand::MergeReword)
        .unwrap()
}

fn case(name: &str, edit: Edit, moment: Moment) -> Case {
    let (trap, nth) = match moment {
        Moment::Before => ("smudge-a_two", 1),
        Moment::Checkout => ("smudge-b_two", 1),
        Moment::CommitHook => ("commit-msg", 2),
        Moment::PostCommit => ("post-commit", 2),
    };
    Case {
        name: name.to_owned(),
        fixture: series,
        merges: false,
        edit,
        target: two,
        moment,
        trap,
        nth,
    }
}

const MOMENTS: [Moment; 4] = [
    Moment::Before,
    Moment::Checkout,
    Moment::CommitHook,
    Moment::PostCommit,
];

#[test]
fn every_moment_of_a_pick_reword_or_edit() {
    let kinds: [(&str, Edit); 4] = [
        ("pick", |_| {}),
        ("reword", |l| l.items[1].command = TodoCommand::Reword),
        ("reword with a message", |l| {
            l.items[1].command = TodoCommand::Reword;
            l.items[1].message = Some("second\n\nreworded".into());
        }),
        ("edit", |l| l.items[1].command = TodoCommand::Edit),
    ];
    let mut cases = Vec::new();
    for (name, edit) in kinds {
        for moment in MOMENTS {
            cases.push(case(name, edit, moment));
        }
    }
    run_all(cases, &ALL);
}

#[test]
fn every_moment_of_a_squash_or_fixup() {
    let kinds: [(&str, Edit); 4] = [
        ("squash", |l| l.items[1].command = TodoCommand::Squash),
        ("fixup", |l| l.items[1].command = TodoCommand::Fixup),
        ("fixup -C", |l| {
            l.items[1].command = TodoCommand::FixupMessage
        }),
        ("squash with a message", |l| {
            l.items[1].command = TodoCommand::Squash;
            l.items[1].message = Some("both of them".into());
        }),
    ];
    let mut cases = Vec::new();
    for (name, edit) in kinds {
        for moment in MOMENTS {
            cases.push(case(name, edit, moment));
        }
    }
    run_all(cases, &ALL);
}

#[test]
fn every_moment_of_a_chain_of_squashes_and_fixups() {
    let chains: [(&str, Edit); 4] = [
        ("squash squash", |l| {
            l.items[1].command = TodoCommand::Squash;
            l.items[2].command = TodoCommand::Squash;
        }),
        ("fixup fixup", |l| {
            l.items[1].command = TodoCommand::Fixup;
            l.items[2].command = TodoCommand::Fixup;
        }),
        ("squash fixup", |l| {
            l.items[1].command = TodoCommand::Squash;
            l.items[2].command = TodoCommand::Fixup;
        }),
        ("squash fixup -C", |l| {
            l.items[1].command = TodoCommand::Squash;
            l.items[2].command = TodoCommand::FixupMessage;
        }),
    ];
    let mut cases = Vec::new();
    for (name, edit) in chains {
        for moment in MOMENTS {
            // The first of the chain, and the last.
            cases.push(case(&format!("{name}, first"), edit, moment));
            let mut last = case(&format!("{name}, last"), edit, moment);
            last.target = three;
            (last.trap, last.nth) = match moment {
                Moment::Before => ("smudge-a_three", 1),
                Moment::Checkout => ("smudge-b_three", 1),
                Moment::CommitHook => ("commit-msg", 3),
                Moment::PostCommit => ("post-commit", 3),
            };
            cases.push(last);
        }
    }
    run_all(cases, &ALL);
}

#[test]
fn every_moment_of_a_merge() {
    let kinds: [(&str, Edit); 2] = [
        ("merge", |_| {}),
        ("merge with a message", |l| {
            let at = merge_step(l);
            l.items[at].message = Some("merged".into());
        }),
    ];
    let mut cases = Vec::new();
    for (name, edit) in kinds {
        for moment in MOMENTS {
            // The side's files are checked out by its pick first, then by the merge.
            let (trap, nth) = match moment {
                Moment::Before => ("smudge-a_side", 2),
                Moment::Checkout => ("smudge-b_side", 2),
                // one, side, (two, three), merge: the merge commit is the last one.
                Moment::CommitHook => ("commit-msg", 5),
                Moment::PostCommit => ("post-commit", 5),
            };
            let mut case = case(name, edit, moment);
            case.fixture = merged;
            case.merges = true;
            case.target = merge_step;
            (case.trap, case.nth) = (trap, nth);
            cases.push(case);
        }
    }
    run_all(cases, &ALL);
}

/// Runs an uninterrupted rebase and one cut off by `set_trap`, continues it and compares.
#[track_caller]
fn continued_as_uncut(fixture: fn() -> Fx, merges: bool, set_trap: impl Fn(&Fx)) {
    let reference = {
        let fx = fixture();
        let options = interactive(merges);
        expect(
            &rebase(&fx.runner, &options, None, &context(), |_| {}).unwrap(),
            Outcome::Finished,
        );
        history(&fx)
    };
    let fx = fixture();
    set_trap(&fx);
    let result = rebase(&fx.runner, &interactive(merges), None, &context(), |_| {}).unwrap();
    let state = fx
        .state()
        .unwrap_or_else(|| panic!("{}", result.result.output_log));
    assert!(state.interrupted && state.current.is_none(), "{state:?}");
    // Nothing to skip: the rebase would be wrong without the step.
    let protect = StagedWork::Protect;
    refused(skip_operation(
        &fx.runner,
        Operation::Rebase,
        protect,
        &context(),
        |_| {},
    ));
    if state.partly_changed {
        refused(continue_operation(
            &fx.runner,
            Operation::Rebase,
            &ContinueOptions::default(),
            &context(),
            |_| {},
        ));
        clean_up(&fx);
    }
    to_the_end(&fx, "continued");
    assert_eq!(history(&fx), reference);
}

#[test]
fn a_label_that_was_not_set_is_set() {
    // Without it, `merge side` would take the old branch of that name.
    for name in ["branch-point", "merge-side", "onto"] {
        continued_as_uncut(merged, true, |fx| {
            let body = format!(
                "[ \"$1\" = prepared ] && grep -q ' refs/rewritten/{name}$' && \
                 rm .git/hooks/reference-transaction && {{ {KILL}; }}\nexit 0"
            );
            hook(fx, "reference-transaction", &body);
        });
    }
}

#[test]
fn a_reset_that_was_cut_off_is_run_again() {
    // `reset branch-point` takes `f` back to what it was before `side`.
    continued_as_uncut(merged, true, |fx| arm(fx, "smudge-f", 3));
}

#[test]
fn a_cut_off_message_step_still_sets_the_message() {
    for moment in [Moment::CommitHook, Moment::PostCommit] {
        let fx = series();
        let mut list = rebase_todo(&fx.runner, &interactive(false)).unwrap();
        list.items[1].message = Some("second".into());
        // The amend is the commit after the pick.
        match moment {
            Moment::CommitHook => arm(&fx, "commit-msg", 3),
            _ => arm(&fx, "post-commit", 3),
        }
        let options = interactive(false);
        rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
        assert!(!armed(&fx));
        assert!(fx.state().unwrap().interrupted, "{moment:?}");
        to_the_end(&fx, "amend");
        assert_eq!(fx.subjects("main..HEAD"), ["three", "second", "one"]);
    }
}

#[test]
fn a_cut_off_exec_of_the_user_is_not_run_twice() {
    let fx = series();
    let mut list = rebase_todo(&fx.runner, &interactive(false)).unwrap();
    let exec = TodoItem {
        argument: format!("echo run >>.git/runs; {KILL}"),
        ..TodoItem::new(TodoCommand::Exec)
    };
    list.items.insert(1, exec);
    let options = interactive(false);
    rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    assert!(!fx.state().unwrap().interrupted);
    to_the_end(&fx, "exec");
    assert_eq!(fx.read(".git/runs"), "run\n");
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

#[test]
fn a_rebase_started_elsewhere_and_killed_loses_nothing() {
    for moment in MOMENTS {
        let fx = series();
        match moment {
            Moment::Before => arm(&fx, "smudge-a_two", 1),
            Moment::Checkout => arm(&fx, "smudge-b_two", 1),
            Moment::CommitHook => arm(&fx, "commit-msg", 2),
            Moment::PostCommit => arm(&fx, "post-commit", 2),
        }
        // Not interactive, in a process group of its own: the trap kills nothing else.
        git_cmd(&fx.root)
            .args(["rebase", "-q", "main"])
            .process_group(0)
            .output()
            .unwrap();
        assert!(!armed(&fx), "{moment:?}");
        if moment == Moment::Checkout {
            assert!(fx.state().unwrap().partly_changed);
            fx.git(&["config", "--unset", "filter.trap.smudge"]);
            std::fs::remove_file(fx.path("a_two")).unwrap();
        }
        to_the_end(&fx, "elsewhere");
        assert_eq!(
            fx.subjects("main..topic"),
            ["three", "two", "one"],
            "{moment:?}"
        );
    }
}

/// Cancels `action` once git runs the armed filter, which waits for that.
fn cancel_in_checkout(fx: &Fx, file: &str, action: impl FnOnce(&gitext_git::RemoteContext) + Send) {
    let flag = fx.path(".git/waiting");
    std::fs::write(
        fx.path(".git/smudge.sh"),
        format!(
            "if [ \"$1\" = {file} ] && [ -e .git/wait ]; then rm .git/wait; \
             : >.git/waiting; sleep 20; fi\ncat\n"
        ),
    )
    .unwrap();
    std::fs::write(fx.path(".git/wait"), "").unwrap();
    let context = context();
    let cancel = context.cancel.clone();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| action(&context));
        let start = Instant::now();
        while !flag.exists() && !running.is_finished() {
            assert!(start.elapsed() < Duration::from_secs(20), "no filter");
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        running.join().unwrap();
    });
    std::fs::remove_file(flag).unwrap();
}

#[test]
fn a_cancelled_rebase_keeps_its_commit_when_continued() {
    let fx = series();
    cancel_in_checkout(&fx, "a_two", |context| {
        let options = RebaseOptions {
            onto: "main".into(),
            ..RebaseOptions::default()
        };
        let result = rebase(&fx.runner, &options, None, context, |_| {});
        assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    });
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

#[test]
fn a_cancel_while_continuing_a_conflict_keeps_the_next_commit() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("a_one", "theirs\n", "conflicting");
    fx.git(&["checkout", "-q", "topic"]);
    let options = RebaseOptions {
        onto: "main".into(),
        ..RebaseOptions::default()
    };
    let result = rebase(&fx.runner, &options, None, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Conflicts);
    fx.solve("a_one", "solved\n");
    cancel_in_checkout(&fx, "a_two", |context| {
        let options = ContinueOptions::default();
        let result = continue_operation(&fx.runner, Operation::Rebase, &options, context, |_| {});
        assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    });
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

#[test]
fn a_cancelled_pull_keeps_its_commit_when_continued() {
    let fx = series();
    let dir = tempfile::tempdir().unwrap();
    let remote = dir.path().join("remote.git");
    let remote = remote.to_str().unwrap();
    fx.git(&["init", "-q", "--bare", remote]);
    fx.git(&["remote", "add", "origin", remote]);
    fx.git(&["push", "-q", "origin", "main"]);
    cancel_in_checkout(&fx, "a_two", |context| {
        let options = PullOptions {
            remote: "origin".into(),
            branch: Some("main".into()),
            mode: PullMode::Rebase,
            ..PullOptions::default()
        };
        let result = pull(&fx.runner, &options, context, |_| {});
        assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    });
    assert!(fx.state().unwrap().interrupted);
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

/// git notes the picks it need not do before it checks out the new base.
#[test]
fn a_rebase_killed_before_the_new_base_is_out_never_started() {
    let mut fx = series();
    fx.change("f", "changed\n", "four");
    let base = fx.rev("main~1");
    let options = RebaseOptions {
        onto: base,
        ..interactive(false)
    };
    let mut list = rebase_todo(&fx.runner, &options).unwrap();
    list.items[1].command = TodoCommand::Drop;
    let original = fx.head();
    // `one` stays as it is; going back to it writes `f`.
    arm(&fx, "smudge-f", 1);
    rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    assert!(!armed(&fx));
    let state = fx.state().unwrap();
    assert!(state.unstarted && !state.interrupted, "{state:?}");
    refused(continue_operation(
        &fx.runner,
        Operation::Rebase,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
    fx.abort(Operation::Rebase);
    assert!(fx.state().is_none());
    assert_eq!((fx.head(), fx.branch()), (original, "topic".into()));
}

/// A pick that was not committed, after a commit with the same author, date and subject.
fn twins() -> (Fx, String, String) {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "feature"]);
    let first = fx.change("a", "a\n", "feature");
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.git(&["reset", "-q", "--hard", "main"]);
    fx.git(&["cherry-pick", &first]);
    fx.write("b", "b\n");
    fx.git(&["add", "b"]);
    fx.git(&["commit", "-q", "--amend", "-m", "feature\n\nwith b"]);
    let second = fx.head();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    (fx, first, second)
}

#[test]
fn a_twin_of_the_commit_before_is_not_taken_for_committed() {
    let (fx, first, second) = twins();
    hook(&fx, "prepare-commit-msg", &countdown("commit-msg"));
    arm(&fx, "commit-msg", 2);
    let options = CherryPickOptions {
        commits: vec![first, second],
        commit: true,
        ..CherryPickOptions::default()
    };
    cherry_pick(&fx.runner, &options, &context(), |_| {}).unwrap();
    assert!(!fx.exists(".git/commit-msg"));
    assert_eq!(fx.staged(), "b");
    assert!(fx.exists(".git/CHERRY_PICK_HEAD"), "forgotten");
    let result = fx.resume(Operation::CherryPick, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.message("HEAD"), "feature\n\nwith b");
    assert_eq!(fx.read("b"), "b\n");
}

#[test]
fn a_twin_of_the_commit_before_is_rebased() {
    for trap in ["commit-msg", "post-commit"] {
        let (fx, _, second) = twins();
        fx.git(&["checkout", "-q", "other"]);
        fx.git(&["reset", "-q", "--hard", "feature"]);
        fx.git(&["cherry-pick", "--allow-empty", &second]);
        assert_eq!(fx.subjects("main..other"), ["feature", "feature"]);
        hook(&fx, "prepare-commit-msg", &countdown("commit-msg"));
        hook(&fx, "post-commit", &countdown("post-commit"));
        arm(&fx, trap, 2);
        let options = RebaseOptions {
            onto: "main".into(),
            ..RebaseOptions::default()
        };
        rebase(&fx.runner, &options, None, &context(), |_| {}).unwrap();
        assert!(!armed(&fx));
        to_the_end(&fx, trap);
        assert_eq!(fx.subjects("main..HEAD"), ["feature", "feature"], "{trap}");
        assert_eq!(fx.read("b"), "b\n", "{trap}");
    }
}

#[test]
fn a_stop_of_git_is_not_taken_for_a_cut() {
    // `edit`, `break`, a failed `exec`, a conflict committed by hand.
    let fx = series();
    let mut list = rebase_todo(&fx.runner, &interactive(false)).unwrap();
    list.items[0].command = TodoCommand::Edit;
    list.items.insert(1, TodoItem::new(TodoCommand::Break));
    let exec = TodoItem {
        argument: "false".into(),
        ..TodoItem::new(TodoCommand::Exec)
    };
    list.items.insert(3, exec);
    let options = interactive(false);
    let mut result = rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    for _ in 0..3 {
        assert!(!state_of(&result).interrupted, "{:?}", result.state);
        result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    }
    expect(&result, Outcome::Finished);

    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("a_two", "theirs\n", "conflicting");
    fx.git(&["checkout", "-q", "topic"]);
    let result = rebase(&fx.runner, &interactive(false), None, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Conflicts);
    fx.solve("a_two", "solved\n");
    assert!(!fx.state().unwrap().interrupted);
    fx.git(&["commit", "-q", "--no-edit"]);
    assert!(!fx.state().unwrap().interrupted);
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

#[test]
fn staged_changes_of_the_user_are_not_committed_as_the_step() {
    let fx = series();
    arm(&fx, "smudge-a_two", 1);
    rebase(&fx.runner, &interactive(false), None, &context(), |_| {}).unwrap();
    fx.write("mine", "mine\n");
    fx.git(&["add", "mine"]);
    let why = refused(continue_operation(
        &fx.runner,
        Operation::Rebase,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
    assert!(why.contains("(two)"), "{why}");
    assert_eq!(fx.staged(), "mine");
    fx.git(&["reset", "-q"]);
    std::fs::remove_file(fx.path("mine")).unwrap();
    to_the_end(&fx, "unstaged");
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

/// git comments out what it has taken out of the message of a group: after a conflict, HEAD no
/// longer says how far the group got.
#[test]
fn a_group_cut_off_after_a_conflict_keeps_every_message_once() {
    for (first, second) in [
        (TodoCommand::Fixup, TodoCommand::Fixup),
        (TodoCommand::Fixup, TodoCommand::Squash),
        (TodoCommand::Squash, TodoCommand::Squash),
        (TodoCommand::Squash, TodoCommand::Fixup),
    ] {
        let run = |trap: Option<&str>| {
            let mut fx = series();
            fx.git(&["checkout", "-q", "main"]);
            fx.change("a_two", "theirs\n", "conflicting");
            fx.git(&["checkout", "-q", "topic"]);
            let options = interactive(false);
            let mut list = rebase_todo(&fx.runner, &options).unwrap();
            list.items[1].command = first;
            list.items[2].command = second;
            let result = rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
            expect(&result, Outcome::Conflicts);
            fx.solve("a_two", "two\n");
            if let Some(trap) = trap {
                arm(&fx, trap, if trap.starts_with("smudge") { 1 } else { 2 });
            }
            fx.resume(Operation::Rebase, &ContinueOptions::default());
            if trap.is_some() {
                assert!(!armed(&fx), "{first:?} {second:?} {trap:?}");
                to_the_end(&fx, "group");
            }
            assert!(fx.state().is_none());
            history(&fx)
        };
        let reference = run(None);
        for trap in ["smudge-a_three", "commit-msg", "post-commit"] {
            assert_eq!(run(Some(trap)), reference, "{first:?} {second:?} {trap}");
        }
    }
}

#[test]
fn a_squash_that_may_be_made_already_is_not_run() {
    let fx = series();
    let options = interactive(false);
    let mut list = rebase_todo(&fx.runner, &options).unwrap();
    list.items[1].command = TodoCommand::Squash;
    // The commit does not have the message git prepared.
    hook(&fx, "prepare-commit-msg", "echo 'Change-Id: 1' >>\"$1\"");
    arm(&fx, "post-commit", 2);
    rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    assert!(!armed(&fx));
    let why = refused(continue_operation(
        &fx.runner,
        Operation::Rebase,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
    assert!(why.contains("(two)"), "{why}");
    std::fs::remove_file(fx.path(".git/hooks/prepare-commit-msg")).unwrap();
    fx.skip(Operation::Rebase);
    assert!(fx.state().is_none());
    assert_eq!(fx.subjects("main..HEAD"), ["three", "one"]);
    let message = fx.message("HEAD~1");
    assert_eq!(message.matches("body of two").count(), 1, "{message}");
    assert_eq!(fx.read("a_two"), "two\n");
}

#[test]
fn a_group_split_by_message_steps_keeps_every_message_once() {
    let edit = |list: &mut TodoList| {
        list.items[1].command = TodoCommand::Squash;
        list.items[1].message = Some("first two".into());
        list.items[2].command = TodoCommand::Fixup;
    };
    for (trap, nth) in [
        ("smudge-a_two", 1),
        ("commit-msg", 2),
        ("post-commit", 2),
        ("smudge-a_three", 1),
        ("commit-msg", 3),
        ("post-commit", 3),
    ] {
        let run = |trap: Option<&str>| {
            let fx = series();
            let options = interactive(false);
            let mut list = rebase_todo(&fx.runner, &options).unwrap();
            edit(&mut list);
            if let Some(trap) = trap {
                arm(&fx, trap, nth);
            }
            rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
            assert!(!armed(&fx), "{trap:?} {nth}");
            to_the_end(&fx, "split group");
            history(&fx)
        };
        assert_eq!(run(Some(trap)), run(None), "{trap} {nth}");
    }
}

#[test]
fn a_cut_off_pick_that_was_committed_by_hand_is_not_run_again() {
    let fx = series();
    arm(&fx, "commit-msg", 2);
    rebase(&fx.runner, &interactive(false), None, &context(), |_| {}).unwrap();
    assert!(fx.state().unwrap().interrupted);
    hook(&fx, "prepare-commit-msg", "exit 0");
    fx.git(&["commit", "-q", "--no-edit"]);
    assert!(!fx.state().unwrap().interrupted);
    to_the_end(&fx, "by hand");
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
    assert_eq!(fx.message("HEAD~1"), "two\n\nbody of two");
}

/// Left out, as git itself takes the comment lines there: a `reword` without a message, and a
/// skipped `squash` before a `fixup -C`.
#[test]
fn every_moment_of_steps_with_comment_lines() {
    let kinds: [(&str, Edit); 6] = [
        ("pick", |_| {}),
        ("edit", |l| l.items[1].command = TodoCommand::Edit),
        ("squash", |l| l.items[1].command = TodoCommand::Squash),
        ("fixup", |l| l.items[1].command = TodoCommand::Fixup),
        ("fixup -C", |l| {
            l.items[1].command = TodoCommand::FixupMessage
        }),
        ("fixup -C fixup", |l| {
            l.items[1].command = TodoCommand::FixupMessage;
            l.items[2].command = TodoCommand::Fixup;
        }),
    ];
    let mut cases = Vec::new();
    let mut unskipped = Vec::new();
    for moment in MOMENTS {
        let edit: Edit = |l| {
            l.items[1].command = TodoCommand::Squash;
            l.items[2].command = TodoCommand::FixupMessage;
        };
        let mut chain = case("# squash fixup -C", edit, moment);
        chain.fixture = hashes;
        unskipped.push(chain);
        for (name, edit) in kinds {
            let mut case = case(&format!("# {name}"), edit, moment);
            case.fixture = hashes;
            cases.push(case);
        }
        let (trap, nth) = match moment {
            Moment::Before => ("smudge-a_side", 2),
            Moment::Checkout => ("smudge-b_side", 2),
            Moment::CommitHook => ("commit-msg", 5),
            Moment::PostCommit => ("post-commit", 5),
        };
        let mut case = case("# merge", |_| {}, moment);
        case.fixture = merged_hashes;
        case.merges = true;
        case.target = merge_step;
        (case.trap, case.nth) = (trap, nth);
        cases.push(case);
    }
    run_all(cases, &ALL);
    run_all(unskipped, &[Action::Continue, Action::Abort]);
}

/// Cancels in the hook while `two` is committed, with a git before 2.38 if `old`.
fn cut_in_commit(fixture: fn() -> Fx, old: bool, options: &RebaseOptions) -> Fx {
    let mut fx = fixture();
    if old {
        fx.runner = old_git(&fx.runner);
    }
    arm(&fx, "commit-msg", 2);
    rebase(&fx.runner, options, None, &context(), |_| {}).unwrap();
    assert!(!armed(&fx));
    assert!(fx.state().unwrap().interrupted);
    fx
}

fn uncut(fixture: fn() -> Fx, options: &RebaseOptions) -> String {
    let fx = fixture();
    let result = rebase(&fx.runner, options, None, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Finished);
    history(&fx)
}

#[test]
fn a_cancel_while_the_step_is_committed_again_is_told_too() {
    let reference = uncut(hashes, &interactive(false));
    for trap in ["commit-msg", "post-commit"] {
        let fx = cut_in_commit(hashes, false, &interactive(false));
        arm(&fx, trap, 1);
        fx.resume(Operation::Rebase, &ContinueOptions::default());
        assert!(!armed(&fx), "{trap}");
        let state = fx.state().unwrap();
        assert_eq!(state.interrupted, trap == "commit-msg", "{state:?}");
        assert!(state.rebase.is_some(), "{trap}");
        to_the_end(&fx, trap);
        assert_eq!(history(&fx), reference, "{trap}");
    }
}

#[test]
fn a_cut_off_step_is_committed_with_the_hooks_of_its_step() {
    // git runs neither `pre-commit` nor `commit-msg` for a pick.
    let reference = uncut(series, &interactive(false));
    let fx = cut_in_commit(series, false, &interactive(false));
    hook(&fx, "pre-commit", "exit 1");
    hook(&fx, "commit-msg", "echo verified >>\"$1\"");
    to_the_end(&fx, "hooks");
    assert_eq!(history(&fx), reference);

    // It runs both for a `reword`.
    let fx = series();
    let mut list = rebase_todo(&fx.runner, &interactive(false)).unwrap();
    list.items[1].command = TodoCommand::Reword;
    arm(&fx, "commit-msg", 2);
    rebase(
        &fx.runner,
        &interactive(false),
        Some(&list),
        &context(),
        |_| {},
    )
    .unwrap();
    hook(&fx, "pre-commit", ": >.git/pre-commit-ran");
    hook(&fx, "commit-msg", "echo verified >>\"$1\"");
    to_the_end(&fx, "reword hooks");
    assert!(fx.exists(".git/pre-commit-ran"));
    assert_eq!(fx.message("HEAD~1"), "two\n\nbody of two\nverified");
}

#[test]
fn a_cut_off_step_can_be_given_a_message() {
    let fx = cut_in_commit(series, false, &interactive(false));
    let options = ContinueOptions {
        message: Some("#2 second\n\n# new".into()),
        ..ContinueOptions::default()
    };
    expect(&fx.resume(Operation::Rebase, &options), Outcome::Finished);
    assert_eq!(fx.message("HEAD~1"), "#2 second\n\n# new");
    assert_eq!(fx.message("HEAD"), "three\n\nbody of three");
}

#[test]
fn a_cut_off_step_keeps_the_dates_the_rebase_asks_for() {
    for ignore_date in [false, true] {
        let options = RebaseOptions {
            ignore_date,
            committer_date_is_author_date: !ignore_date,
            ..interactive(false)
        };
        let fx = cut_in_commit(series, false, &options);
        to_the_end(&fx, "dates");
        for line in fx
            .git(&["log", "--format=%at %ct %s", "main..HEAD"])
            .lines()
        {
            let mut words = line.split(' ');
            let author: u64 = words.next().unwrap().parse().unwrap();
            let committer: u64 = words.next().unwrap().parse().unwrap();
            if ignore_date {
                assert!(author > 1_700_000_000, "{line}");
            } else {
                assert_eq!(author, committer, "{line}");
            }
        }
    }
}

#[test]
fn a_cut_off_step_of_a_signing_rebase_is_signed() {
    let fx = series();
    // What it is given stands in the signature.
    hook(
        &fx,
        "fake-gpg",
        "cat >/dev/null\n\
         echo '[GNUPG:] SIG_CREATED D 1 8 00 1 F' >&2\n\
         printf -- '-----BEGIN PGP SIGNATURE-----\\n%s\\n-----END PGP SIGNATURE-----\\n' \"$*\"",
    );
    fx.git(&["config", "gpg.program", ".git/hooks/fake-gpg"]);
    arm(&fx, "commit-msg", 2);
    git_cmd(&fx.root)
        .args(["rebase", "-q", "-SKEY123", "main"])
        .process_group(0)
        .output()
        .unwrap();
    assert!(!armed(&fx));
    assert!(fx.state().unwrap().interrupted);
    to_the_end(&fx, "signing");
    for rev in ["HEAD", "HEAD~1", "HEAD~2"] {
        let commit = fx.git(&["cat-file", "commit", rev]);
        assert!(commit.contains("KEY123"), "{rev}: {commit}");
    }
}

/// `other`, checked out: two commits `feature` with the same author, date and subject.
fn twins_in_a_row() -> Fx {
    let (fx, _, second) = twins();
    fx.git(&["checkout", "-q", "other"]);
    fx.git(&["reset", "-q", "--hard", "feature"]);
    fx.git(&["cherry-pick", "--allow-empty", &second]);
    assert_eq!(fx.subjects("main..other"), ["feature", "feature"]);
    traps(&fx);
    fx
}

#[test]
fn a_twin_of_an_amended_commit_is_not_lost() {
    // Both leave a HEAD that git did not record, alike the next commit.
    let edits: [(&str, Edit); 2] = [
        ("new message", |l| {
            l.items[0].message = Some("feature\n\nreworded".into());
            l.items[0].command = TodoCommand::Reword;
        }),
        ("exec", |l| {
            let exec = TodoItem {
                argument: "git commit -q --amend --no-edit -s".into(),
                ..TodoItem::new(TodoCommand::Exec)
            };
            l.items.insert(1, exec);
        }),
    ];
    for (name, edit) in edits {
        let run = |trap: Option<(&str, usize)>, old: bool| {
            let case = format!("{name} {trap:?} old={old}");
            let mut fx = twins_in_a_row();
            if old {
                fx.runner = old_git(&fx.runner);
            }
            let options = interactive(false);
            let mut list = rebase_todo(&fx.runner, &options).unwrap();
            edit(&mut list);
            if let Some((trap, nth)) = trap {
                arm(&fx, trap, nth);
            }
            rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
            if trap.is_some() {
                assert!(!armed(&fx), "{case}");
                let state = fx.state().unwrap();
                let made = trap.is_some_and(|(name, _)| name == "post-commit");
                assert_eq!(state.interrupted, !made, "{case}: {state:?}");
                if state.partly_changed {
                    clean_up(&fx);
                }
                to_the_end(&fx, &case);
            }
            assert_eq!(fx.subjects("main..HEAD"), ["feature", "feature"], "{case}");
            history(&fx)
        };
        let reference = run(None, false);
        for old in [false, true] {
            for trap in [("smudge-b", 1), ("commit-msg", 3), ("post-commit", 3)] {
                assert_eq!(run(Some(trap), old), reference, "{name} {trap:?} old={old}");
            }
        }
    }
}

/// `topic` and `main` add a line to the same place of a file that is merged by union.
fn union() -> Fx {
    let mut fx = Fx::new();
    fx.change("notes", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("notes", "base\ntopic\n", "#7 notes\n\n# body");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("notes", "base\nmain\n", "main notes");
    fx.git(&["checkout", "-q", "topic"]);
    traps(&fx);
    std::fs::write(
        fx.path(".git/info/attributes"),
        "* filter=trap\nnotes merge=union\n",
    )
    .unwrap();
    fx
}

#[test]
fn an_old_git_that_cannot_tell_says_how_to_keep_the_commit() {
    let reference = uncut(union, &interactive(false));
    for old in [false, true] {
        let mut fx = union();
        let commit = fx.head();
        if old {
            fx.runner = old_git(&fx.runner);
        }
        arm(&fx, "commit-msg", 1);
        rebase(&fx.runner, &interactive(false), None, &context(), |_| {}).unwrap();
        assert!(!armed(&fx));
        if old {
            let before = fx.snapshot();
            let why = refused(continue_operation(
                &fx.runner,
                Operation::Rebase,
                &ContinueOptions::default(),
                &context(),
                |_| {},
            ));
            assert!(why.contains("cannot tell"), "{why}");
            assert!(why.contains(&format!("git commit -C {commit}")), "{why}");
            assert_eq!(fx.snapshot(), before);
            fx.git(&["commit", "-q", "--cleanup=verbatim", "-C", &commit]);
            fx.skip(Operation::Rebase);
        }
        to_the_end(&fx, "union");
        assert_eq!(history(&fx), reference, "old={old}");
    }
}

/// `main` renamed the file the commit changes: an old git has to follow it.
fn renamed() -> Fx {
    let mut fx = Fx::new();
    let text = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    fx.change("old", text, "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("old", &text.replace('9', "nine"), "nine");
    fx.git(&["checkout", "-q", "main"]);
    fx.git(&["mv", "old", "new"]);
    fx.change("new", &text.replace('1', "one"), "renamed");
    fx.git(&["checkout", "-q", "topic"]);
    traps(&fx);
    fx
}

#[test]
fn a_cut_off_step_on_a_renamed_file_is_told() {
    let reference = uncut(renamed, &interactive(false));
    for old in [false, true] {
        for trap in ["commit-msg", "post-commit"] {
            let mut fx = renamed();
            if old {
                fx.runner = old_git(&fx.runner);
            }
            arm(&fx, trap, 1);
            rebase(&fx.runner, &interactive(false), None, &context(), |_| {}).unwrap();
            assert!(!armed(&fx));
            to_the_end(&fx, trap);
            assert_eq!(history(&fx), reference, "{trap} old={old}");
        }
    }
}

#[test]
fn an_edit_cut_off_after_its_commit_stops() {
    let fx = series();
    let commit = fx.rev("HEAD~1");
    arm(&fx, "post-commit", 2);
    // Started elsewhere: nothing is noted when it is cancelled.
    git_cmd(&fx.root)
        .args(["rebase", "-q", "-i", "main"])
        .env("GIT_SEQUENCE_EDITOR", "sed -i 2s/^pick/edit/")
        .process_group(0)
        .output()
        .unwrap();
    assert!(!armed(&fx));
    let state = fx.state().unwrap();
    assert!(state.editing && !state.interrupted, "{state:?}");
    assert_eq!(state.current.map(|id| id.to_string()), Some(commit));
    // What is staged at the stop goes into its commit.
    fx.write("a_two", "edited\n");
    fx.git(&["add", "a_two"]);
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
    assert_eq!(fx.git(&["show", "HEAD~1:a_two"]), "edited");
}

#[test]
fn an_edit_cancelled_after_its_commit_stays_stopped_when_it_is_amended() {
    let fx = series();
    let options = interactive(false);
    let mut list = rebase_todo(&fx.runner, &options).unwrap();
    list.items[1].command = TodoCommand::Edit;
    arm(&fx, "post-commit", 2);
    rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    assert!(!armed(&fx));
    fx.write("a_two", "amended\n");
    fx.git(&["commit", "-q", "--amend", "-a", "--no-edit"]);
    let state = fx.state().unwrap();
    assert!(state.editing && !state.interrupted, "{state:?}");
    to_the_end(&fx, "amended");
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
    assert_eq!(fx.git(&["show", "HEAD~1:a_two"]), "amended");
}

#[test]
fn a_cut_off_edit_stops_once_it_is_committed() {
    let fx = series();
    let options = interactive(false);
    let mut list = rebase_todo(&fx.runner, &options).unwrap();
    list.items[1].command = TodoCommand::Edit;
    arm(&fx, "commit-msg", 2);
    rebase(&fx.runner, &options, Some(&list), &context(), |_| {}).unwrap();
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Stopped);
    assert!(state_of(&result).editing, "{:?}", result.state);
    assert_eq!(fx.subjects("main..HEAD"), ["two", "one"]);
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
}

#[test]
fn an_idle_repository_is_told_with_one_git_command() {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    let other = fx.change("f", "other\n", "other");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main");
    let linked = fx.path("linked");
    fx.git(&["worktree", "add", "-q", "-b", "linked", "linked"]);
    let log = fx.path(".git/calls");
    let runner = shim(&fx.runner).with_env("GITEXT_SHIM_LOG", &log);
    for runner in [runner.clone(), runner.in_dir(&linked)] {
        let _ = std::fs::remove_file(&log);
        assert_eq!(operation_state(&runner).unwrap(), None);
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().count(), 1, "{calls}");
    }
    // What is in progress in one worktree is found there only.
    git_cmd(&linked)
        .args(["cherry-pick", &other])
        .output()
        .unwrap();
    let state = operation_state(&fx.runner.in_dir(&linked)).unwrap();
    assert_eq!(state.map(|s| s.operation), Some(Operation::CherryPick));
    assert!(fx.state().is_none());
}

/// There `CHERRY_PICK_HEAD` and `REVERT_HEAD` are no files.
#[test]
fn a_pick_and_a_revert_are_found_in_a_reftable_repository() {
    let mut fx = Fx::new();
    let made = git_cmd(&fx.root)
        .args(["init", "-q", "-b", "main", "--ref-format=reftable", "r"])
        .output()
        .unwrap();
    // git before 2.45 has no reftable.
    if !made.status.success() {
        return;
    }
    fx.root = fx.path("r");
    fx.runner = super::ops::runner(&fx.root);
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    let other = fx.change("f", "other\n", "other");
    fx.git(&["checkout", "-q", "main"]);
    let main = fx.change("f", "main\n", "main");
    fx.change("f", "more\n", "more");
    fx.git(&["worktree", "add", "-q", "-b", "linked", "../linked", "HEAD"]);
    let linked = fx.root.parent().unwrap().join("linked");
    for (dir, args, operation) in [
        (&fx.root, ["cherry-pick", &other], Operation::CherryPick),
        (&fx.root, ["revert", &main], Operation::Revert),
        (&linked, ["cherry-pick", &other], Operation::CherryPick),
        (&linked, ["revert", &main], Operation::Revert),
    ] {
        let runner = fx.runner.in_dir(dir);
        assert_eq!(operation_state(&runner).unwrap(), None);
        git_cmd(dir).args(args).output().unwrap();
        let state = operation_state(&runner).unwrap();
        assert_eq!(state.map(|s| s.operation), Some(operation), "{dir:?}");
        git_cmd(dir).args([args[0], "--abort"]).output().unwrap();
    }
}
