//! Bisect.

use gitext_git::{BisectMark, BisectResult, bisect_mark, bisect_reset, bisect_start, bisect_state};

use super::ops::{Fx, context, refused};

/// Ten commits; `f` holds the number.
fn history() -> (Fx, Vec<String>) {
    let mut fx = Fx::new();
    let ids = (0..10)
        .map(|n| fx.change("f", &format!("{n}\n"), &format!("c{n}")))
        .collect();
    (fx, ids)
}

fn start(fx: &Fx, good: Option<&str>, bad: Option<&str>) -> gitext_git::Result<BisectResult> {
    bisect_start(&fx.runner, good, bad, &context(), |_| {})
}

fn mark(fx: &Fx, mark: BisectMark, revisions: &[&str]) -> BisectResult {
    bisect_mark(&fx.runner, mark, revisions, &context(), |_| {}).unwrap()
}

fn reset(fx: &Fx) -> gitext_git::Result<BisectResult> {
    bisect_reset(&fx.runner, &context(), |_| {})
}

#[test]
fn the_first_bad_commit_is_found() {
    let (fx, ids) = history();
    assert_eq!(bisect_state(&fx.runner).unwrap(), None);
    refused(reset(&fx));

    let begun = start(&fx, None, None).unwrap();
    assert!(begun.result.success(), "{}", begun.result.output_log);
    let state = begun.state.unwrap();
    assert_eq!(state.start, "main");
    assert_eq!((state.bad, state.steps_left), (None, None));
    refused(start(&fx, None, None));

    mark(&fx, BisectMark::Bad, &[]);
    let marked = mark(&fx, BisectMark::Good, &[&ids[0]]);
    let said = &marked.result.output_log;
    assert!(
        said.contains("4 revisions left to test after this (roughly 2 steps)"),
        "{said}"
    );
    let mut state = marked.state.unwrap();
    assert_eq!(state.bad.unwrap().to_hex(), ids[9]);
    assert_eq!(state.good.len(), 1);
    assert_eq!(state.revisions_left, Some(4));
    assert_eq!(state.steps_left, Some(2));
    // The bug came with commit 6.
    for _ in 0..10 {
        if state.first_bad.is_some() {
            break;
        }
        let number: u32 = fx.read("f").trim().parse().unwrap();
        let verdict = if number >= 6 {
            BisectMark::Bad
        } else {
            BisectMark::Good
        };
        state = mark(&fx, verdict, &[]).state.unwrap();
    }
    assert_eq!(
        state.first_bad.map(|id| id.to_hex()).as_ref(),
        Some(&ids[6])
    );
    assert_eq!(state.revisions_left, None);

    let done = reset(&fx).unwrap();
    assert!(done.result.success(), "{}", done.result.output_log);
    assert_eq!(done.state, None);
    assert_eq!(fx.branch(), "main");
    assert_eq!(fx.head(), ids[9]);
}

#[test]
fn marked_from_the_start_and_skipped_to_the_end() {
    let (fx, ids) = history();
    let begun = start(&fx, Some(&ids[6]), Some(&ids[9])).unwrap();
    let mut state = begun.state.unwrap();
    assert_eq!(state.good.len(), 1);
    assert!(state.current.is_some_and(|c| c.to_hex() != ids[9]));
    let mut last = None;
    for _ in 0..4 {
        if !state.candidates.is_empty() {
            break;
        }
        let result = mark(&fx, BisectMark::Skip, &[]);
        state = result.state.unwrap();
        last = result.result.exit;
    }
    assert_eq!(last, Some(2));
    assert_eq!(state.first_bad, None);
    assert_eq!(state.candidates.len(), 3);
    assert_eq!(state.skipped.len(), 2);
    reset(&fx).unwrap();
}

#[test]
fn a_bisect_with_other_words_and_paths() {
    let (fx, ids) = history();
    fx.git(&[
        "bisect",
        "start",
        "--term-new=new",
        "--term-old=old",
        "--",
        "f",
    ]);
    fx.git(&["bisect", "new", &ids[9]]);
    fx.git(&["bisect", "old", &ids[0]]);
    let state = bisect_state(&fx.runner).unwrap().unwrap();
    assert_eq!(
        (state.bad_term.as_str(), state.good_term.as_str()),
        ("new", "old")
    );
    assert_eq!(state.good.len(), 1);
    assert!(state.revisions_left.is_some());
    let state = mark(&fx, BisectMark::Good, &[]).state.unwrap();
    assert_eq!(state.good.len(), 2);
}

#[test]
fn local_changes_in_the_way_are_kept() {
    let (fx, ids) = history();
    fx.write("f", "mine\n");
    let begun = start(&fx, Some(&ids[0]), Some(&ids[9])).unwrap();
    assert!(!begun.result.success(), "{}", begun.result.output_log);
    assert_eq!(fx.read("f"), "mine\n");
    refused(bisect_mark(
        &fx.runner,
        BisectMark::Good,
        &["--no-such"],
        &context(),
        |_| {},
    ));
}
