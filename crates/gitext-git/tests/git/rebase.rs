//! Rebasing: plain, onto, interactive; stops, continue, skip, abort.

use std::os::unix::process::CommandExt;
use std::time::{Duration, Instant};

use gitext_git::{
    ContinueOptions, GitError, GitRunner, MergeOptions, Operation, OperationResult, Outcome,
    RebaseOptions, Side, StagedWork, TodoCommand, TodoItem, TodoList, abort_operation,
    continue_operation, edit_todo, merge, prepared_message, rebase, rebase_todo, remaining_todo,
    side_labels, skip_operation, supports_update_refs,
};

use super::ops::{Fx, context, diverged, expect, refused, runner, state_of};

fn onto(branch: &str) -> RebaseOptions {
    RebaseOptions {
        onto: branch.to_owned(),
        ..RebaseOptions::default()
    }
}

fn interactive(branch: &str) -> RebaseOptions {
    RebaseOptions {
        interactive: true,
        ..onto(branch)
    }
}

fn run(fx: &Fx, options: &RebaseOptions, todo: Option<&TodoList>) -> OperationResult {
    rebase(&fx.runner, options, todo, &context(), |_| {}).unwrap()
}

fn todo(fx: &Fx, options: &RebaseOptions) -> TodoList {
    rebase_todo(&fx.runner, options).unwrap()
}

fn lines(list: &TodoList) -> Vec<(TodoCommand, &str)> {
    list.items
        .iter()
        .map(|i| (i.command, i.subject.as_str()))
        .collect()
}

fn with_message(message: &str) -> ContinueOptions {
    ContinueOptions {
        message: Some(message.into()),
        ..ContinueOptions::default()
    }
}

/// `main` has `base`; `topic`, checked out, adds `one`, `two`, `three`, a file each.
fn series_in(name: Option<&str>) -> Fx {
    let mut fx = Fx::at(name);
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("one", "1\n", "one");
    fx.change("two", "2\n", "two");
    fx.change("three", "3\n", "three");
    fx
}

fn series() -> Fx {
    series_in(None)
}

#[test]
fn plain_rebase_onto_the_other_branch() {
    let fx = diverged();
    fx.git(&["checkout", "-q", "-b", "other", "main"]);
    fx.git(&["checkout", "-q", "topic"]);
    // Conflict free: without the conflicting commit.
    fx.git(&["reset", "-q", "--hard", "main"]);
    fx.write("new", "new\n");
    fx.git(&["add", "new"]);
    fx.git(&["commit", "-q", "-m", "new"]);
    fx.git(&["checkout", "-q", "main"]);
    fx.write("m", "m\n");
    fx.git(&["add", "m"]);
    fx.git(&["commit", "-q", "-m", "more main"]);

    // Naming the branch checks it out, also with its full name.
    let result = run(
        &fx,
        &RebaseOptions {
            branch: Some("refs/heads/topic".into()),
            ..onto("main")
        },
        None,
    );
    expect(&result, Outcome::Finished);
    assert!(result.head_changed && result.state.is_none());
    assert_eq!(fx.branch(), "topic");
    assert_eq!(fx.subjects("main..HEAD"), ["new"]);

    let again = run(&fx, &onto("main"), None);
    expect(&again, Outcome::Finished);
    assert!(!again.head_changed);
}

#[test]
fn onto_moves_only_the_range() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    let options = RebaseOptions {
        from: Some("topic~1".into()),
        branch: Some("topic".into()),
        ..onto("main")
    };
    expect(&run(&fx, &options, None), Outcome::Finished);
    assert_eq!(fx.subjects("HEAD"), ["three", "main work", "base"]);
    assert!(!fx.exists("one"));
}

#[test]
pub(super) fn the_todo_list_is_read_without_changing_anything() {
    let fx = series();
    fx.write("f", "unstaged\n");
    fx.write("staged", "staged\n");
    fx.git(&["add", "staged"]);
    fx.write("two", "changed\n");
    fx.write("untracked", "u\n");
    let before = fx.snapshot();
    let refs = fx.git(&["for-each-ref"]);

    let list = todo(&fx, &interactive("main"));
    use TodoCommand::Pick;
    assert_eq!(
        lines(&list),
        [(Pick, "one"), (Pick, "two"), (Pick, "three")]
    );
    let ids: Vec<String> = list
        .items
        .iter()
        .map(|i| i.commit.unwrap().to_string())
        .collect();
    assert_eq!(ids, [fx.rev("topic~2"), fx.rev("topic~1"), fx.rev("topic")]);
    assert_eq!(fx.snapshot(), before);
    assert_eq!(fx.git(&["for-each-ref"]), refs);
    assert!(fx.state().is_none());
    let left: Vec<_> = std::fs::read_dir(fx.path(".git"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("gitextrust") || n.starts_with("rebase"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Another branch is not checked out for it.
    fx.git(&["stash", "-q", "-u"]);
    fx.git(&["checkout", "-q", "main"]);
    let other = RebaseOptions {
        branch: Some("topic".into()),
        ..interactive("main")
    };
    assert_eq!(todo(&fx, &other).items.len(), 3);
    assert_eq!(fx.branch(), "main");
}

#[test]
pub(super) fn an_edited_list_reorders_drops_and_rewords() {
    // Quoting: the message files are named in shell commands.
    let fx = series_in(Some("it's a $(repo) \"here\""));
    fx.git(&["config", "rebase.missingCommitsCheck", "error"]);
    let mut list = todo(&fx, &interactive("main"));
    let one = list.items.remove(0);
    list.items.remove(0); // "two" is gone.
    list.items.push(one);
    list.items[0].command = TodoCommand::Reword;
    list.items[0].message = Some("THREE\n\n# a line with 'quotes' and $(this)\nbody".into());
    let result = run(&fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Finished);
    assert_eq!(
        fx.subjects("HEAD"),
        ["one", "THREE", "base"],
        "{}",
        result.result.output_log
    );
    assert_eq!(
        fx.message("HEAD~1"),
        "THREE\n\n# a line with 'quotes' and $(this)\nbody"
    );
    assert!(!fx.exists("two"));
    assert!(!fx.exists(".git/gitextrust-rebase"));
}

#[test]
fn squash_takes_a_message_or_combines() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items[1].command = TodoCommand::Squash;
    list.items[2].command = TodoCommand::Fixup;
    list.items[1].message = Some("one and two and three".into());
    expect(
        &run(&fx, &interactive("main"), Some(&list)),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["one and two and three"]);
    assert_eq!(fx.message("HEAD"), "one and two and three");

    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items[1].command = TodoCommand::Squash;
    expect(
        &run(&fx, &interactive("main"), Some(&list)),
        Outcome::Finished,
    );
    assert_eq!(fx.subjects("main..HEAD"), ["three", "one"]);
    assert_eq!(fx.message("HEAD~1"), "one\n\ntwo");
}

#[test]
fn autosquash_moves_fixups() {
    let mut fx = series();
    fx.change("one", "fixed\n", "fixup! one");
    let options = RebaseOptions {
        autosquash: true,
        ..interactive("main")
    };
    let list = todo(&fx, &options);
    use TodoCommand::{Fixup, Pick};
    assert_eq!(
        lines(&list),
        [
            (Pick, "one"),
            (Fixup, "fixup! one"),
            (Pick, "two"),
            (Pick, "three")
        ]
    );
    // Without a list git's own is run.
    expect(&run(&fx, &options, None), Outcome::Finished);
    assert_eq!(fx.subjects("main..HEAD"), ["three", "two", "one"]);
    assert_eq!(fx.git(&["show", "HEAD~2:one"]), "fixed");
}

#[test]
fn a_list_of_older_commits_is_not_run() {
    let mut fx = series();
    let list = todo(&fx, &interactive("main"));
    fx.change("four", "4\n", "four");
    let before = fx.snapshot();
    let result = run(&fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Failed);
    assert!(
        result.result.output_log.contains("changed since"),
        "{}",
        result.result.output_log
    );
    assert!(result.state.is_none());
    assert_eq!(fx.snapshot(), before);
}

#[test]
fn a_bad_list_or_options_are_refused() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    refused(rebase(
        &fx.runner,
        &onto("main"),
        Some(&list),
        &context(),
        |_| {},
    ));
    list.items[0].message = Some(" ".into());
    refused(rebase(
        &fx.runner,
        &interactive("main"),
        Some(&list),
        &context(),
        |_| {},
    ));
    refused(rebase(
        &fx.runner,
        &onto("--exec=true"),
        None,
        &context(),
        |_| {},
    ));
    assert!(fx.state().is_none());
}

#[test]
fn a_conflict_is_reported_with_progress_and_swapped_sides() {
    let fx = diverged();
    fx.git(&["checkout", "-q", "topic"]);
    let topic = fx.head();
    let result = run(&fx, &onto("main"), None);
    expect(&result, Outcome::Conflicts);
    let state = state_of(&result);
    assert_eq!(state.operation, Operation::Rebase);
    let progress = state.rebase.as_ref().unwrap();
    assert_eq!((progress.done, progress.total), (1, 2));
    assert_eq!(progress.head_name.as_deref(), Some("topic"));
    assert_eq!(progress.onto.unwrap().to_string(), fx.rev("main"));
    assert_eq!(state.subject.as_deref(), Some("topic f"));
    assert!(!state.empty && !state.editing);

    let labels = side_labels(&fx.runner).unwrap();
    assert!(labels.swapped);
    assert_eq!(labels.label(Side::Ours), "theirs (main)");
    assert_eq!(labels.label(Side::Theirs), "ours (topic)");
    // What "ours" is in the index.
    assert_eq!(fx.git(&["show", ":2:f"]), "main");

    fx.solve("f", "both\n");
    let result = fx.resume(Operation::Rebase, &with_message("topic f, merged"));
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("main..HEAD"), ["topic g", "topic f, merged"]);
    assert_eq!(fx.branch(), "topic");
    assert_ne!(fx.head(), topic);
}

#[test]
fn skip_and_abort() {
    let fx = diverged();
    fx.git(&["checkout", "-q", "topic"]);
    expect(&run(&fx, &onto("main"), None), Outcome::Conflicts);
    let result = fx.skip(Operation::Rebase);
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("main..HEAD"), ["topic g"]);
    assert_eq!(fx.read("f"), "main\n");

    let fx = diverged();
    fx.git(&["checkout", "-q", "topic"]);
    fx.write("staged", "staged\n");
    fx.git(&["add", "staged"]);
    fx.write("g", "unstaged\n");
    let before = fx.snapshot();
    let options = RebaseOptions {
        autostash: true,
        ..onto("main")
    };
    let result = run(&fx, &options, None);
    expect(&result, Outcome::Conflicts);
    assert!(state_of(&result).autostash);
    fx.write("f", "half solved\n");
    let result = fx.abort(Operation::Rebase);
    expect(&result, Outcome::Finished);
    assert_eq!(fx.read("g"), "unstaged\n");
    assert_eq!(fx.read("staged"), "staged\n");
    let after = fx.snapshot();
    assert_eq!(after, before);
}

#[test]
fn a_message_survives_a_conflict_and_is_not_applied_to_a_skipped_commit() {
    for skip in [false, true] {
        let fx = diverged();
        fx.git(&["checkout", "-q", "topic"]);
        let mut list = todo(&fx, &interactive("main"));
        list.items[0].message = Some("new words".into());
        let result = run(&fx, &interactive("main"), Some(&list));
        expect(&result, Outcome::Conflicts);
        let progress = state_of(&result).rebase.clone().unwrap();
        // The steps this crate adds are not counted.
        assert_eq!((progress.done, progress.total), (1, 2));

        let result = if skip {
            fx.skip(Operation::Rebase)
        } else {
            fx.solve("f", "both\n");
            fx.resume(Operation::Rebase, &ContinueOptions::default())
        };
        expect(&result, Outcome::Finished);
        let expected: &[&str] = if skip {
            &["topic g", "main f", "base"]
        } else {
            &["topic g", "new words", "main f", "base"]
        };
        assert_eq!(fx.subjects("HEAD"), expected);
    }
}

#[test]
fn edit_break_and_the_remaining_list() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items[0].command = TodoCommand::Edit;
    list.items.insert(2, TodoItem::new(TodoCommand::Break));
    let result = run(&fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Stopped);
    let state = state_of(&result);
    assert!(state.editing && !state.empty && !state.conflicts);
    assert_eq!(state.subject.as_deref(), Some("one"));

    fx.write("one", "amended\n");
    fx.git(&["commit", "-q", "-a", "--amend", "--no-edit"]);
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Stopped);
    let state = state_of(&result);
    assert!(!state.editing && !state.empty);
    assert_eq!(state.current, None);
    let progress = state.rebase.as_ref().unwrap();
    assert_eq!((progress.done, progress.total), (3, 4));

    let mut remaining = remaining_todo(&fx.runner).unwrap();
    assert_eq!(lines(&remaining), [(TodoCommand::Pick, "three")]);
    remaining.items[0].command = TodoCommand::Reword;
    remaining.items[0].message = Some("third".into());
    remaining.items.push(TodoItem {
        argument: "printf done >marker".into(),
        ..TodoItem::new(TodoCommand::Exec)
    });
    let result = edit_todo(&fx.runner, &remaining, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Stopped);
    // The messages are read back.
    let again = remaining_todo(&fx.runner).unwrap();
    assert_eq!(again.items[0].message.as_deref(), Some("third"));
    assert_eq!(again.items.len(), 2);

    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("main..HEAD"), ["third", "two", "one"]);
    assert_eq!(fx.read("marker"), "done");
    refused(remaining_todo(&fx.runner));
}

#[test]
fn a_failing_exec_stops_the_rebase() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items.insert(
        1,
        TodoItem {
            argument: "false".into(),
            ..TodoItem::new(TodoCommand::Exec)
        },
    );
    let result = run(&fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Failed);
    assert_eq!(state_of(&result).operation, Operation::Rebase);
    refused(rebase(&fx.runner, &onto("main"), None, &context(), |_| {}));
    refused(rebase_todo(&fx.runner, &interactive("main")));
    let before_message = with_message("nothing to commit here");
    refused(gitext_git::continue_operation(
        &fx.runner,
        Operation::Rebase,
        &before_message,
        &context(),
        |_| {},
    ));
    expect(
        &fx.resume(Operation::Rebase, &ContinueOptions::default()),
        Outcome::Finished,
    );
}

#[test]
fn empty_after_resolution_is_dropped_or_kept() {
    for allow_empty in [false, true] {
        let fx = diverged();
        fx.git(&["checkout", "-q", "topic"]);
        expect(&run(&fx, &onto("main"), None), Outcome::Conflicts);
        fx.git(&["checkout", "-q", "HEAD", "--", "f"]);
        let state = fx.state().unwrap();
        assert!(state.empty, "{state:?}");
        let options = ContinueOptions {
            allow_empty,
            ..ContinueOptions::default()
        };
        expect(&fx.resume(Operation::Rebase, &options), Outcome::Finished);
        let expected: &[&str] = if allow_empty {
            &["topic g", "topic f"]
        } else {
            &["topic g"]
        };
        assert_eq!(fx.subjects("main..HEAD"), expected);
        // The author of the commit stays.
        assert_eq!(fx.git(&["log", "-1", "--format=%an", "HEAD"]), "Ada Author");
    }
}

#[test]
fn a_commit_that_became_empty_stops_an_interactive_rebase() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    // The change of "one", and more: a different patch.
    fx.write("one", "1\n");
    fx.write("extra", "x\n");
    fx.git(&["add", "one", "extra"]);
    fx.commit("one and more");
    fx.git(&["checkout", "-q", "topic"]);
    let result = run(&fx, &interactive("main"), None);
    expect(&result, Outcome::Empty);
    assert!(state_of(&result).empty);
    let options = ContinueOptions {
        allow_empty: true,
        message: Some("kept although empty".into()),
    };
    expect(&fx.resume(Operation::Rebase, &options), Outcome::Finished);
    assert_eq!(
        fx.subjects("main..HEAD"),
        ["three", "two", "kept although empty"]
    );
}

#[test]
fn merges_are_recreated_and_refs_moved() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "-b", "side", "topic~2"]);
    fx.change("s", "s\n", "side");
    fx.git(&["checkout", "-q", "topic"]);
    fx.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
    fx.git(&["branch", "half", "topic~2"]);
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    assert!(supports_update_refs(&fx.runner).unwrap());
    let options = RebaseOptions {
        rebase_merges: true,
        update_refs: Some(true),
        ..interactive("main")
    };
    let mut list = todo(&fx, &options);
    assert!(
        list.items
            .iter()
            .any(|i| i.command == TodoCommand::UpdateRef && i.argument == "refs/heads/half")
    );
    let merge = list
        .items
        .iter_mut()
        .find(|i| i.command == TodoCommand::Merge)
        .unwrap();
    merge.message = Some("merged the side".into());
    let result = run(&fx, &options, Some(&list));
    expect(&result, Outcome::Finished);
    assert_eq!(fx.message("HEAD"), "merged the side");
    assert_eq!(
        fx.git(&["rev-list", "--merges", "--count", "main..HEAD"]),
        "1"
    );
    assert_eq!(fx.git(&["merge-base", "main", "half"]), fx.rev("main"));
}

#[test]
fn committer_date_stays_the_author_date_when_rewording() {
    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    let options = RebaseOptions {
        committer_date_is_author_date: true,
        ..interactive("main")
    };
    let mut list = todo(&fx, &options);
    list.items[0].message = Some("reworded".into());
    expect(&run(&fx, &options, Some(&list)), Outcome::Finished);
    let dates = fx.git(&["log", "--format=%s %at %ct", "main..HEAD"]);
    for line in dates.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        assert_eq!(fields[1], fields[2], "{dates}");
    }
    assert!(dates.contains("reworded"), "{dates}");
}

#[test]
fn a_linked_work_tree_has_its_own_rebase() {
    let fx = diverged();
    let dir = tempfile::tempdir().unwrap();
    let linked = dir.path().join("linked");
    fx.git(&["worktree", "add", "-q", linked.to_str().unwrap(), "topic"]);
    let there = runner(&linked);
    let mut list = rebase_todo(&there, &interactive("main")).unwrap();
    list.items[1].message = Some("g reworded".into());
    let result = rebase(
        &there,
        &interactive("main"),
        Some(&list),
        &context(),
        |_| {},
    )
    .unwrap();
    expect(&result, Outcome::Conflicts);
    assert!(fx.state().is_none(), "the main work tree is not rebasing");
    let state = gitext_git::operation_state(&there).unwrap().unwrap();
    assert_eq!(state.operation, Operation::Rebase);
    assert_eq!(state.rebase.unwrap().head_name.as_deref(), Some("topic"));

    std::fs::write(linked.join("f"), "both\n").unwrap();
    super::git_in(&linked, &["add", "f"]);
    let result = gitext_git::continue_operation(
        &there,
        Operation::Rebase,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    )
    .unwrap();
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("main..topic"), ["g reworded", "topic f"]);
}

#[test]
fn a_branch_named_like_an_option_runs_nothing() {
    let mut fx = diverged();
    let name = "--exec=touch${IFS}PWNED";
    let full = format!("refs/heads/{name}");
    fx.git(&["update-ref", &full, "topic"]);
    fx.change("m", "m\n", "more main");
    for (from, interactive) in [(None, false), (Some("main~1"), false), (None, true)] {
        let options = RebaseOptions {
            from: from.map(str::to_owned),
            branch: Some(full.clone()),
            interactive,
            ..onto("main")
        };
        refused(rebase(&fx.runner, &options, None, &context(), |_| {}));
        assert!(!fx.exists("PWNED"));
    }
}

#[test]
fn the_todo_list_is_read_with_any_comment_string() {
    for (key, value) in [("core.commentChar", ";"), ("core.commentString", "//")] {
        let fx = series();
        fx.git(&["config", key, value]);
        let mut list = todo(&fx, &interactive("main"));
        use TodoCommand as C;
        assert_eq!(
            lines(&list),
            [(C::Pick, "one"), (C::Pick, "two"), (C::Pick, "three")],
            "{key}"
        );
        list.items[1].command = C::Edit;
        expect(
            &run(&fx, &interactive("main"), Some(&list)),
            Outcome::Stopped,
        );
        let left = remaining_todo(&fx.runner).unwrap();
        assert_eq!(lines(&left), [(C::Pick, "three")], "{key}");
        let result = edit_todo(&fx.runner, &left, &context(), |_| {}).unwrap();
        expect(&result, Outcome::Stopped);
        // Read again after git rewrote the file with its comments.
        let left = remaining_todo(&fx.runner).unwrap();
        assert_eq!(lines(&left), [(C::Pick, "three")], "{key}");
        expect(
            &fx.resume(Operation::Rebase, &ContinueOptions::default()),
            Outcome::Finished,
        );
    }
}

/// `main` has `base`; `topic`, checked out, adds A, changes `f` (B) and changes it again (C),
/// so that C conflicts where B is left out.
fn chain() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("a", "a\n", "A");
    fx.change("f", "B\n", "B");
    fx.change("f", "C\n", "C");
    fx
}

/// The list of `chain` with B left out and C squashed with a message, `between` after A.
fn squashing(fx: &Fx, between: &[TodoItem]) -> TodoList {
    let mut list = todo(fx, &interactive("main"));
    list.items[1].command = TodoCommand::Drop;
    list.items[2].command = TodoCommand::Squash;
    list.items[2].message = Some("the message of C".into());
    for item in between.iter().rev() {
        list.items.insert(1, item.clone());
    }
    list
}

fn between() -> [Vec<TodoItem>; 3] {
    let exec = TodoItem {
        argument: "true".into(),
        ..TodoItem::new(TodoCommand::Exec)
    };
    [
        Vec::new(),
        vec![TodoItem::new(TodoCommand::Break)],
        vec![exec],
    ]
}

/// Runs the list until C conflicts.
fn until_conflict(fx: &Fx, list: &TodoList) {
    let mut result = run(fx, &interactive("main"), Some(list));
    if result.outcome == Outcome::Stopped {
        result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    }
    expect(&result, Outcome::Conflicts);
}

#[test]
fn a_skipped_squash_leaves_the_commit_before_it_alone() {
    for between in between() {
        let fx = chain();
        until_conflict(&fx, &squashing(&fx, &between));
        expect(&fx.skip(Operation::Rebase), Outcome::Finished);
        assert_eq!(fx.subjects("HEAD"), ["A", "base"], "{between:?}");

        let fx = chain();
        until_conflict(&fx, &squashing(&fx, &between));
        fx.solve("f", "C\n");
        let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
        expect(&result, Outcome::Finished);
        assert_eq!(fx.message("HEAD"), "the message of C", "{between:?}");
        assert_eq!(fx.subjects("HEAD").len(), 2);
    }
}

#[test]
fn a_message_stays_on_its_squash_when_the_list_is_read_again() {
    let fx = chain();
    let list = squashing(&fx, &between()[1]);
    expect(
        &run(&fx, &interactive("main"), Some(&list)),
        Outcome::Stopped,
    );
    let left = remaining_todo(&fx.runner).unwrap();
    let squash = left.items.iter().find(|i| i.command == TodoCommand::Squash);
    assert_eq!(squash.unwrap().message.as_deref(), Some("the message of C"));
    let result = edit_todo(&fx.runner, &left, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Stopped);
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Conflicts);
    expect(&fx.skip(Operation::Rebase), Outcome::Finished);
    assert_eq!(fx.subjects("HEAD"), ["A", "base"]);
}

#[test]
fn a_new_message_replaces_the_one_of_a_group_under_way() {
    let fx = chain();
    let mut list = todo(&fx, &interactive("main"));
    // A with the old message; C conflicts inside the group, `three` is left in it.
    list.items[0].message = Some("old".into());
    list.items[1].command = TodoCommand::Drop;
    list.items[2].command = TodoCommand::Fixup;
    let mut last = list.items[0].clone();
    fx.git(&["checkout", "-q", "-b", "extra", "main"]);
    fx.write("d", "d\n");
    fx.git(&["add", "d"]);
    fx.git(&["commit", "-q", "-m", "D"]);
    let other = fx.head();
    fx.git(&["checkout", "-q", "topic"]);
    last.command = TodoCommand::Fixup;
    last.commit = Some(other.parse().unwrap());
    last.message = None;
    list.items.push(last);
    until_conflict(&fx, &list);
    let mut left = remaining_todo(&fx.runner).unwrap();
    assert_eq!(
        left.items[0].command,
        TodoCommand::Fixup,
        "{:?}",
        left.items
    );
    left.items[0].message = Some("new".into());
    let result = edit_todo(&fx.runner, &left, &context(), |_| {}).unwrap();
    assert!(result.result.success(), "{}", result.result.output_log);
    fx.solve("f", "C\n");
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.message("HEAD"), "new");
}

#[test]
fn a_list_read_before_the_rebase_went_on_replaces_nothing() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items[0].command = TodoCommand::Edit;
    list.items[1].command = TodoCommand::Edit;
    expect(
        &run(&fx, &interactive("main"), Some(&list)),
        Outcome::Stopped,
    );
    let stale = remaining_todo(&fx.runner).unwrap();
    // In a terminal.
    fx.git(&["rebase", "--continue"]);
    let now = remaining_todo(&fx.runner).unwrap();
    assert_eq!(lines(&now), [(TodoCommand::Pick, "three")]);
    let result = edit_todo(&fx.runner, &stale, &context(), |_| {}).unwrap();
    expect(&result, Outcome::Failed);
    assert_eq!(remaining_todo(&fx.runner).unwrap().items, now.items);
}

fn hook(fx: &Fx, name: &str, body: &str) {
    let path = fx.path(&format!(".git/hooks/{name}"));
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// What is true of every rebase that never started, and that aborting it costs nothing.
#[track_caller]
fn forget_unstarted(fx: &Fx) {
    let state = fx.state().expect("a rebase-merge directory");
    assert_eq!(state.operation, Operation::Rebase);
    assert!(state.unstarted && state.current.is_none());
    let context = context();
    refused(continue_operation(
        &fx.runner,
        Operation::Rebase,
        &ContinueOptions::default(),
        &context,
        |_| {},
    ));
    refused(skip_operation(
        &fx.runner,
        Operation::Rebase,
        StagedWork::Protect,
        &context,
        |_| {},
    ));
    let changes = fx.git(&["diff"]);
    let (head, branch) = (fx.head(), fx.branch());
    let result = abort_operation(
        &fx.runner,
        Operation::Rebase,
        StagedWork::Protect,
        &context,
        |_| {},
    )
    .unwrap();
    expect(&result, Outcome::Finished);
    assert_eq!((fx.head(), fx.branch()), (head, branch));
    assert_eq!(fx.git(&["diff"]), changes);
}

#[test]
fn a_rebase_killed_with_only_its_autostash_is_ended() {
    for backend in ["merge", "apply"] {
        let mut fx = diverged();
        fx.git(&["config", "rebase.backend", backend]);
        fx.git(&["checkout", "-q", "topic"]);
        fx.change("m", "m\n", "m");
        fx.write("m", "not committed\n");
        hook(&fx, "pre-rebase", "kill -9 $PPID");
        let options = RebaseOptions {
            autostash: true,
            ..onto("main")
        };
        expect(&run(&fx, &options, None), Outcome::Failed);
        assert_eq!(fx.read("m"), "m\n");
        // git would drop the autostash where the stash list cannot take it.
        let lock = fx.path(".git/refs/stash.lock");
        std::fs::write(&lock, "").unwrap();
        let protect = StagedWork::Protect;
        let abort = abort_operation(&fx.runner, Operation::Rebase, protect, &context(), |_| {});
        assert!(abort.is_err(), "{abort:?}");
        assert!(fx.state().unwrap().autostash);
        std::fs::remove_file(lock).unwrap();
        forget_unstarted(&fx);
        assert!(fx.state().is_none(), "{backend}");
        fx.git(&["stash", "pop", "-q"]);
        assert_eq!(fx.read("m"), "not committed\n");
    }
}

/// Reads a todo list with a git that is killed while the list is read.
fn killed_preview(fx: &Fx, options: &RebaseOptions) {
    let bin = tempfile::tempdir().unwrap();
    let cp = bin.path().join("cp");
    // git is the parent of the shell that runs the editor.
    std::fs::write(
        &cp,
        "#!/bin/sh\nkill -9 $(cut -d' ' -f4 /proc/$PPID/stat)\n",
    )
    .unwrap();
    std::fs::set_permissions(&cp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", bin.path().display());
    let runner: GitRunner = runner(&fx.root).with_env("PATH", path);
    assert!(rebase_todo(&runner, options).is_err());
    assert!(fx.exists(".git/rebase-merge/head-name"));
}

#[test]
fn a_killed_todo_preview_costs_nothing() {
    // The branch that is checked out, another one, and from a detached HEAD.
    for (start, branch) in [
        ("topic", None),
        ("main", Some("topic")),
        ("main^", Some("topic")),
    ] {
        for marked in [true, false] {
            let fx = diverged();
            fx.git(&["checkout", "-q", start]);
            fx.write("f", "not committed\n");
            let options = RebaseOptions {
                branch: branch.map(str::to_owned),
                ..interactive("main")
            };
            killed_preview(&fx, &options);
            if !marked {
                // Killed before git ran the editor: a detached HEAD elsewhere looks started.
                if start == "main^" {
                    continue;
                }
                std::fs::remove_file(fx.path(".git/rebase-merge/gitextrust-preview")).unwrap();
            }
            // Without the mark the user's edit looks like half of a checkout.
            assert_eq!(fx.state().unwrap().partly_changed, !marked);
            forget_unstarted(&fx);
            assert_eq!(fx.read("f"), "not committed\n");
        }
    }
}

#[test]
fn a_rebase_that_stopped_is_not_taken_for_unstarted() {
    let fx = series();
    let mut list = todo(&fx, &interactive("main"));
    list.items.insert(0, TodoItem::new(TodoCommand::Break));
    expect(
        &run(&fx, &interactive("main"), Some(&list)),
        Outcome::Stopped,
    );
    assert!(!fx.state().unwrap().unstarted);
}

#[test]
fn a_commit_made_by_hand_is_not_made_again() {
    let fx = diverged();
    fx.git(&["checkout", "-q", "topic"]);
    expect(&run(&fx, &interactive("main"), None), Outcome::Conflicts);
    fx.solve("f", "solved\n");
    fx.git(&["commit", "-q", "-m", "by hand"]);
    assert!(!fx.state().unwrap().empty);
    let options = ContinueOptions {
        allow_empty: true,
        ..ContinueOptions::default()
    };
    expect(&fx.resume(Operation::Rebase, &options), Outcome::Finished);
    assert_eq!(
        fx.subjects("HEAD"),
        ["topic g", "by hand", "main f", "base"]
    );
}

#[test]
fn a_rebase_conflict_rerere_solves_stops_ready_to_continue() {
    let fx = diverged();
    fx.git(&["config", "rerere.enabled", "true"]);
    fx.git(&["config", "rerere.autoupdate", "true"]);
    fx.git(&["checkout", "-q", "topic"]);
    let original = fx.head();
    expect(&run(&fx, &onto("main"), None), Outcome::Conflicts);
    fx.solve("f", "solved\n");
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    fx.git(&["reset", "-q", "--hard", &original]);
    let result = run(&fx, &onto("main"), None);
    expect(&result, Outcome::Stopped);
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert_eq!(fx.read("f"), "solved\n");
}

/// `main` changes `f`; `topic`, checked out, adds `a`, then changes `f` and says so.
fn melding() -> Fx {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("a", "a\n", "add a");
    fx.change("f", "topic\n", "#123 is fixed here\n\n#124 too\n\nbody");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main f");
    fx.git(&["checkout", "-q", "topic"]);
    fx
}

/// Stops in the conflict of the second commit, which is `command` of the first.
fn meld(fx: &Fx, command: TodoCommand, message: Option<&str>) -> OperationResult {
    let mut list = todo(fx, &interactive("main"));
    list.items[1].command = command;
    list.items[1].message = message.map(str::to_owned);
    let result = run(fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Conflicts);
    result
}

#[test]
fn a_squash_conflict_prepares_the_message_without_gits_comments() {
    for comment in [None, Some("//"), Some("auto")] {
        for (command, expected) in [
            (
                TodoCommand::Squash,
                "add a\n\n#123 is fixed here\n\n#124 too\n\nbody",
            ),
            (TodoCommand::Fixup, "add a"),
        ] {
            let fx = melding();
            if let Some(comment) = comment {
                fx.git(&["config", "core.commentChar", comment]);
            }
            let result = meld(&fx, command, None);
            let message = prepared_message(&fx.runner).unwrap().unwrap();
            // Blank lines are what is left of git's headings.
            let lines: Vec<&str> = message.lines().filter(|l| !l.is_empty()).collect();
            let expected: Vec<&str> = expected.lines().filter(|l| !l.is_empty()).collect();
            assert_eq!(lines, expected, "{comment:?} {command:?}");
            assert!(
                !message.starts_with('\n') && !message.contains("\n\n\n"),
                "{message:?}"
            );
            assert!(!result.squash, "{command:?}");
            assert!(!state_of(&result).editing, "{command:?}");
        }
    }
}

#[test]
fn a_rebase_leaves_no_squash_message() {
    // Resolved to nothing: no commit takes `SQUASH_MSG` away.
    let fx = melding();
    meld(&fx, TodoCommand::Squash, None);
    fx.git(&["checkout", "-q", "HEAD", "--", "f"]);
    let result = fx.resume(Operation::Rebase, &ContinueOptions::default());
    expect(&result, Outcome::Finished);
    assert!(!result.squash);
    assert!(!fx.exists(".git/SQUASH_MSG"));
    assert_eq!(prepared_message(&fx.runner).unwrap(), None);
    // What a rebase in a terminal left behind is not the next commit's message.
    fx.write(
        ".git/SQUASH_MSG",
        "# This is a combination of 2 commits.\n# This is the 1st commit message:\n\nadd a\n",
    );
    assert_eq!(prepared_message(&fx.runner).unwrap(), None);
    let options = MergeOptions {
        branch: "HEAD".into(),
        ..MergeOptions::default()
    };
    let result = merge(&fx.runner, &options, &context(), |_| {}).unwrap();
    assert!(!result.squash);
}

#[test]
fn editing_is_an_edit_stop_only() {
    let fx = melding();
    let mut list = todo(&fx, &interactive("main"));
    list.items[0].command = TodoCommand::Edit;
    let result = run(&fx, &interactive("main"), Some(&list));
    expect(&result, Outcome::Stopped);
    assert!(state_of(&result).editing);
}

#[test]
fn a_squash_message_stays_when_continued_and_goes_when_skipped() {
    for how in ["continue", "by hand", "skip"] {
        // `two` is squashed into the first commit, or into an earlier squash.
        for chain in [false, true] {
            let case = format!("{how} {chain}");
            let mut fx = Fx::new();
            fx.change("f", "base\n", "base");
            fx.change("f", "one\n", "one");
            fx.git(&["checkout", "-q", "-b", "topic"]);
            fx.change("a", "a\n", "A");
            if chain {
                fx.change("b", "b\n", "B");
            }
            fx.change("f", "two\n", "two");
            fx.change("z", "z\n", "last");
            fx.git(&["checkout", "-q", "main"]);
            fx.change("f", "main\n", "main f");
            fx.git(&["checkout", "-q", "topic"]);
            // `one` is left behind, so `two` conflicts.
            let options = RebaseOptions {
                from: Some(format!("topic~{}", if chain { 4 } else { 3 })),
                ..interactive("main")
            };
            let mut list = todo(&fx, &options);
            let two = list.items.len() - 2;
            for item in &mut list.items[1..=two] {
                item.command = TodoCommand::Squash;
            }
            list.items[two].message = Some("the typed message".into());
            expect(&run(&fx, &options, Some(&list)), Outcome::Conflicts);
            fx.git(&["checkout", "-q", "HEAD", "--", "f"]);
            let result = match how {
                "skip" => fx.skip(Operation::Rebase),
                "by hand" => {
                    fx.try_git(&["commit", "-q", "--no-edit"]);
                    fx.resume(Operation::Rebase, &ContinueOptions::default())
                }
                _ => fx.resume(Operation::Rebase, &ContinueOptions::default()),
            };
            expect(&result, Outcome::Finished);
            assert_eq!(fx.subjects("HEAD~2..HEAD")[0], "last", "{case}");
            let message = fx.message("HEAD~1");
            assert_eq!(
                message == "the typed message",
                how != "skip",
                "{case}: {message:?}"
            );
            assert_eq!(fx.rev("HEAD~2"), fx.rev("main"), "{case}");
        }
    }
}

/// Counts its runs in the git directory and kills git and all it started at the second.
const KILL_AT_THE_SECOND: &str =
    "n=.git/hook-runs; echo x >>$n; [ $(wc -l <$n) -lt 2 ] || kill -9 0";

/// `main` with a new commit; `topic`, checked out, three commits on the old one.
fn behind() -> Fx {
    let mut fx = series();
    fx.git(&["checkout", "-q", "main"]);
    fx.change("m", "m\n", "main work");
    fx.git(&["checkout", "-q", "topic"]);
    fx
}

#[test]
fn a_rebase_with_the_apply_backend_configured_can_be_aborted() {
    let fx = behind();
    let original = fx.head();
    fx.git(&["config", "rebase.backend", "apply"]);
    hook(&fx, "post-commit", KILL_AT_THE_SECOND);
    hook(&fx, "post-applypatch", KILL_AT_THE_SECOND);
    let result = run(&fx, &onto("main"), None);
    expect(&result, Outcome::Failed);
    assert!(!state_of(&result).unstarted);
    let result = fx.abort(Operation::Rebase);
    expect(&result, Outcome::Finished);
    assert_eq!((fx.branch(), fx.head()), ("topic".into(), original));
}

#[test]
fn forgetting_a_partly_applied_rebase_says_where_head_is() {
    let fx = behind();
    let original = fx.head();
    hook(&fx, "post-applypatch", KILL_AT_THE_SECOND);
    // As from a terminal: in a process group of its own, which the hook kills.
    let status = super::git_cmd(&fx.root)
        .args(["-c", "rebase.backend=apply", "rebase", "-q", "main"])
        .process_group(0)
        .output()
        .unwrap()
        .status;
    assert!(!status.success());
    assert!(fx.state().unwrap().unstarted);
    let result = fx.abort(Operation::Rebase);
    expect(&result, Outcome::Failed);
    let log = &result.result.output_log;
    assert!(log.contains("detached") && log.contains(&original), "{log}");
    assert_eq!(fx.branch(), "HEAD");
    assert_eq!(fx.rev("topic"), original);
}

#[test]
fn a_rebase_cancelled_during_the_checkout_says_the_tree_may_be_partly_changed() {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("t", "t\n", "topic work");
    fx.git(&["checkout", "-q", "main"]);
    fx.write(".gitattributes", "slow filter=slow\n");
    fx.write("a", "a\n");
    fx.write("f", "main\n");
    fx.write("slow", "slow\n");
    fx.git(&["add", "."]);
    fx.commit("main work");
    fx.git(&["checkout", "-q", "topic"]);
    let flag = fx.path(".git/smudging");
    fx.git(&["config", "filter.slow.clean", "cat"]);
    fx.git(&[
        "config",
        "filter.slow.smudge",
        &format!(": >'{}'; sleep 20; cat", flag.display()),
    ]);
    let context = context();
    let cancel = context.cancel.clone();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| rebase(&fx.runner, &onto("main"), None, &context, |_| {}));
        let start = Instant::now();
        while !flag.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "no smudge");
            std::thread::sleep(Duration::from_millis(10));
        }
        cancel.cancel();
        assert!(matches!(running.join().unwrap(), Err(GitError::Cancelled)));
    });
    let state = fx.state().expect("a rebase-merge directory");
    assert!(state.unstarted && state.partly_changed, "{state:?}");
    let changes = fx.git(&["status", "--porcelain"]);
    assert!(!changes.is_empty());
    let result = fx.abort(Operation::Rebase);
    expect(&result, Outcome::Finished);
    let log = &result.result.output_log;
    assert!(log.contains("partly changed"), "{log}");
    // Nothing is thrown away.
    assert_eq!(fx.git(&["status", "--porcelain"]), changes);
}
