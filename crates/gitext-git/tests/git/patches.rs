//! format-patch, apply, am and reading patch files.

use std::path::PathBuf;

use gitext_git::{
    AmOptions, AmPatchState, ContinueOptions, Operation, OperationResult, Outcome, PatchSelection,
    StagedWork, abort_operation, am_patches, apply_diff, apply_mail_patches, format_patch,
    is_diff_file, patch_files_in, quit_operation, read_patch_file, skip_operation,
};

use super::ops::{Fx, context, expect, refused, state_of};

/// `main` at a commit of `f`; the branch `topic` has two commits on top, the first of which
/// conflicts with a later commit of `main`. Returns the patches of `topic`.
fn conflicting() -> (Fx, Vec<PathBuf>) {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.change("other", "other\n", "other file");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("f", "topic\n", "topic f");
    fx.change("g", "g\n", "topic g");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main f");
    let since = Some("topic~2".into());
    let selection = PatchSelection::Range {
        since,
        to: "topic".into(),
    };
    let patches = format_patch(&fx.runner, &selection, &fx.path(".git/out")).unwrap();
    (fx, patches)
}

fn am(fx: &Fx, files: &[PathBuf], options: AmOptions) -> gitext_git::Result<OperationResult> {
    apply_mail_patches(&fx.runner, files, options, &context(), |_| {})
}

fn states(fx: &Fx) -> Vec<AmPatchState> {
    am_patches(&fx.runner)
        .unwrap()
        .iter()
        .map(|p| p.state)
        .collect()
}

fn names(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_selection_is_read_as_ge_does() {
    let mut fx = Fx::new();
    let ids: Vec<String> = (1..=4)
        .map(|n| fx.change("f", &format!("{n}\n"), &format!("c{n}")))
        .collect();
    let dir = fx.path("out dir");
    let write = |selection: PatchSelection, sub: &str| {
        format_patch(&fx.runner, &selection, &dir.join(sub)).map(|f| names(&f))
    };
    let commits =
        |c: &[usize]| PatchSelection::Commits(c.iter().map(|&n| ids[n].clone()).collect());
    assert_eq!(write(commits(&[1]), "one").unwrap(), ["0001-c2.patch"]);
    assert_eq!(write(commits(&[0]), "root").unwrap(), ["0001-c1.patch"]);
    // Two commits are the ends of a range.
    assert_eq!(
        write(commits(&[1, 3]), "two").unwrap(),
        ["0001-c2.patch", "0002-c3.patch", "0003-c4.patch"]
    );
    assert_eq!(write(commits(&[0, 1]), "from root").unwrap().len(), 2);
    // Three are each on their own, numbered on.
    assert_eq!(
        write(commits(&[0, 2, 3]), "each").unwrap(),
        ["0001-c1.patch", "0002-c3.patch", "0003-c4.patch"]
    );
    let all = PatchSelection::Range {
        since: None,
        to: "HEAD".into(),
    };
    assert_eq!(write(all, "all").unwrap().len(), 4);
    assert_eq!(patch_files_in(&dir.join("two")).unwrap().len(), 3);
    let empty = PatchSelection::Range {
        since: Some("HEAD".into()),
        to: "HEAD".into(),
    };
    refused(write(empty, "none"));
    refused(write(commits(&[]), "none"));
}

#[test]
pub(super) fn mail_patches_are_committed() {
    let (fx, patches) = conflicting();
    fx.git(&["checkout", "-q", "-b", "clean", "topic~2"]);
    let options = AmOptions {
        sign_off: true,
        ..AmOptions::default()
    };
    let result = am(&fx, &patches, options).unwrap();
    expect(&result, Outcome::Finished);
    assert_eq!(fx.subjects("HEAD~2..HEAD"), ["topic g", "topic f"]);
    assert!(fx.message("HEAD").contains("Signed-off-by: Carl Committer"));
    assert!(am_patches(&fx.runner).unwrap().is_empty());
}

#[test]
fn a_conflict_is_resolved_and_continued() {
    let (fx, patches) = conflicting();
    let result = am(&fx, &patches, AmOptions::default()).unwrap();
    expect(&result, Outcome::Conflicts);
    let state = state_of(&result);
    assert_eq!(state.operation, Operation::Am);
    assert_eq!(state.subject.as_deref(), Some("topic f"));
    assert!(state.conflicts && !state.staged_before);
    assert_eq!(states(&fx), [AmPatchState::Current, AmPatchState::Pending]);
    let grid = am_patches(&fx.runner).unwrap();
    assert_eq!(grid[1].message.subject, "[PATCH 2/2] topic g");
    assert_eq!(grid[1].message.author, "Ada Author");
    assert_eq!(read_patch_file(&grid[0].file).unwrap().files.len(), 1);

    // Unresolved: nothing happens.
    let early = fx.resume(Operation::Am, &ContinueOptions::default());
    expect(&early, Outcome::Conflicts);
    // Another one cannot be started meanwhile.
    refused(am(&fx, &patches, AmOptions::default()));

    fx.solve("f", "resolved\n");
    let done = fx.resume(Operation::Am, &ContinueOptions::default());
    expect(&done, Outcome::Finished);
    assert!(done.head_changed);
    assert_eq!(
        fx.subjects("HEAD~3..HEAD"),
        ["topic g", "topic f", "main f"]
    );
    assert_eq!(fx.read("f"), "resolved\n");
}

#[test]
fn a_patch_can_be_skipped() {
    let (fx, patches) = conflicting();
    am(&fx, &patches, AmOptions::default()).unwrap();
    // An unstaged change of a file no patch touches survives.
    fx.write("other", "edited\n");
    let done = fx.skip(Operation::Am);
    expect(&done, Outcome::Finished);
    assert_eq!(fx.subjects("HEAD~2..HEAD"), ["topic g", "main f"]);
    assert_eq!(fx.read("f"), "main\n");
    assert_eq!(fx.read("other"), "edited\n");
}

#[test]
fn skipped_patches_are_remembered() {
    let mut fx = Fx::new();
    fx.change("f", "base\n", "base");
    fx.change("g", "base\n", "base g");
    fx.git(&["checkout", "-q", "-b", "topic"]);
    fx.change("f", "topic\n", "topic f");
    fx.change("g", "topic\n", "topic g");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("f", "main\n", "main f");
    fx.change("g", "main\n", "main g");
    let selection = PatchSelection::Range {
        since: Some("topic~2".into()),
        to: "topic".into(),
    };
    let patches = format_patch(&fx.runner, &selection, &fx.path(".git/out")).unwrap();
    am(&fx, &patches, AmOptions::default()).unwrap();
    let second = fx.skip(Operation::Am);
    expect(&second, Outcome::Conflicts);
    assert_eq!(states(&fx), [AmPatchState::Skipped, AmPatchState::Current]);
}

#[test]
fn abort_goes_back_and_keeps_unrelated_changes() {
    let (fx, patches) = conflicting();
    fx.write("other", "edited\n");
    let head = fx.head();
    am(&fx, &patches, AmOptions::default()).unwrap();
    let done = fx.abort(Operation::Am);
    expect(&done, Outcome::Finished);
    assert_eq!(fx.head(), head);
    assert_eq!(fx.read("f"), "main\n");
    assert_eq!(fx.read("other"), "edited\n");
}

#[test]
fn staged_changes_are_not_put_at_risk() {
    let (fx, patches) = conflicting();
    fx.write("other", "staged\n");
    fx.git(&["add", "other"]);
    let before = fx.snapshot();
    refused(am(&fx, &patches, AmOptions::default()));
    assert_eq!(fx.snapshot(), before);
    assert!(fx.state().is_none());

    // Started on the command line all the same, git leaves the am waiting.
    fx.try_git(&["am", "--3way", patches[0].to_str().unwrap()]);
    let state = fx.state().unwrap();
    assert!(state.staged_before && !state.conflicts);
    refused(gitext_git::continue_operation(
        &fx.runner,
        Operation::Am,
        &ContinueOptions::default(),
        &context(),
        |_| {},
    ));
    refused(skip_operation(
        &fx.runner,
        Operation::Am,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
    expect(&fx.abort(Operation::Am), Outcome::Finished);
    assert_eq!(fx.snapshot(), before);
    assert_eq!(fx.read("other"), "staged\n");
}

#[test]
fn a_switched_branch_is_not_touched() {
    let (fx, patches) = conflicting();
    am(&fx, &patches, AmOptions::default()).unwrap();
    fx.git(&["checkout", "-q", "-f", "-b", "elsewhere", "main~1"]);
    let head = fx.head();
    let why = refused(skip_operation(
        &fx.runner,
        Operation::Am,
        StagedWork::Protect,
        &context(),
        |_| {},
    ));
    assert!(why.contains("main") && why.contains("elsewhere"), "{why}");
    refused(abort_operation(
        &fx.runner,
        Operation::Am,
        StagedWork::Discard,
        &context(),
        |_| {},
    ));
    assert_eq!(fx.head(), head);
    let done = quit_operation(&fx.runner, Operation::Am, &context(), |_| {}).unwrap();
    expect(&done, Outcome::Finished);
    assert_eq!(fx.head(), head);
}

#[test]
fn a_file_that_is_no_patch_leaves_nothing_behind() {
    let (fx, _) = conflicting();
    fx.write(".git/junk", "no patch\n");
    let result = am(&fx, &[fx.path(".git/junk")], AmOptions::default()).unwrap();
    expect(&result, Outcome::Failed);
    assert!(result.state.is_none(), "{}", result.result.output_log);
    refused(am(&fx, &[], AmOptions::default()));
}

#[test]
fn a_plain_diff_is_applied_whole_or_not_at_all() {
    let mut fx = Fx::new();
    fx.change("a", "a\n", "a");
    fx.change("b", "b\n", "b");
    fx.write("a", "A\n");
    fx.write("b", "B\n");
    let diff = fx.git(&["diff"]) + "\n";
    fx.git(&["checkout", "-q", "--", "."]);
    fx.write(".git/plain.diff", &diff);
    let file = fx.path(".git/plain.diff");
    assert!(is_diff_file(&file).unwrap());
    refused(am(&fx, std::slice::from_ref(&file), AmOptions::default()));
    let apply = || apply_diff(&fx.runner, &file, false, &context(), |_| {}).unwrap();

    fx.write("b", "other\n");
    let result = apply();
    assert!(!result.success(), "{}", result.output_log);
    assert_eq!(fx.read("a"), "a\n");

    fx.git(&["checkout", "-q", "--", "b"]);
    assert!(apply().success());
    assert_eq!((fx.read("a"), fx.read("b")), ("A\n".into(), "B\n".into()));
    assert_eq!(fx.staged(), "");
}

#[test]
fn patch_files_are_read_for_viewing() {
    let mut fx = Fx::new();
    fx.change("a", "a\n", "base");
    fx.write("a", "A\n");
    fx.write("new file", "n\n");
    fx.git(&["add", "-A"]);
    fx.git(&[
        "commit",
        "-q",
        "--author=Jürgen Müller <j@example.com>",
        "-m",
        "Überschrift\n\nFrom here: body",
    ]);
    fx.change("a", "A2\n", "second");
    let mbox = fx.git(&["format-patch", "-2", "--stdout"]) + "\n";
    fx.write(".git/two.mbox", &mbox);
    assert!(!is_diff_file(&fx.path(".git/two.mbox")).unwrap());
    let document = read_patch_file(&fx.path(".git/two.mbox")).unwrap();
    assert_eq!(document.messages.len(), 2);
    assert_eq!(document.messages[0].author, "Jürgen Müller");
    assert_eq!(document.messages[0].subject, "[PATCH 1/2] Überschrift");
    let files: Vec<_> = document
        .files
        .iter()
        .map(|f| (f.patch.path().unwrap().to_str().unwrap(), f.message))
        .collect();
    assert_eq!(
        files,
        [("a", Some(0)), ("new file", Some(0)), ("a", Some(1))]
    );
}
