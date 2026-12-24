//! Sparse checkout.

use gitext_git::{
    SparseChange, SparseWarning, save_sparse_checkout, sparse_checkout, sparse_warning,
};

use super::ops::{Fx, context, refused};

fn files() -> Fx {
    let mut fx = Fx::new();
    fx.change("keep/a", "a\n", "a");
    fx.change("drop/b", "b\n", "b");
    fx.change("drop/c", "c\n", "c");
    fx
}

fn change(enabled: bool, rules: Option<&str>, restore_all: bool) -> SparseChange {
    SparseChange {
        enabled,
        rules: rules.map(|r| r.as_bytes().to_vec()),
        restore_all,
        refresh: true,
    }
}

#[track_caller]
fn save(fx: &Fx, wanted: &SparseChange) {
    let current = sparse_checkout(&fx.runner).unwrap();
    let result = save_sparse_checkout(&fx.runner, &current, wanted, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
}

fn warning(fx: &Fx, wanted: &SparseChange) -> Option<SparseWarning> {
    sparse_warning(&sparse_checkout(&fx.runner).unwrap(), wanted)
}

#[test]
fn files_leave_and_come_back() {
    let fx = files();
    let off = sparse_checkout(&fx.runner).unwrap();
    assert!(!off.enabled && off.rules.contents.is_none());

    save(&fx, &change(true, Some("/keep/\n"), false));
    assert!(fx.exists("keep/a") && !fx.exists("drop/b"));
    let on = sparse_checkout(&fx.runner).unwrap();
    assert!(on.enabled);
    assert_eq!(on.rules.bytes(), b"/keep/\n");

    let leave = change(false, None, true);
    assert_eq!(
        warning(&fx, &leave),
        Some(SparseWarning::RulesLeftOut { empty: false })
    );
    save(&fx, &leave);
    assert!(fx.exists("drop/b") && fx.exists("drop/c"));
    let done = sparse_checkout(&fx.runner).unwrap();
    assert!(!done.enabled);
    assert_eq!(done.rules.bytes(), b"/*\n#/keep/\n");
    assert_eq!(fx.git(&["status", "--porcelain"]), "");
}

#[test]
fn staged_and_changed_files_survive_a_refresh() {
    let fx = files();
    fx.write("keep/a", "staged\n");
    fx.git(&["add", "keep/a"]);
    fx.write("drop/b", "edited\n");
    save(&fx, &change(true, Some("/keep/\n"), false));
    assert_eq!(fx.staged(), "keep/a");
    assert_eq!(fx.read("keep/a"), "staged\n");
    assert_eq!(fx.read("drop/b"), "edited\n");
    assert!(!fx.exists("drop/c"));
    save(&fx, &change(false, None, true));
    assert_eq!(fx.staged(), "keep/a");
    assert_eq!(fx.read("drop/b"), "edited\n");
    assert_eq!(fx.read("drop/c"), "c\n");
}

#[test]
fn declining_the_adjustment_removes_nothing_more() {
    let fx = files();
    save(&fx, &change(true, Some("/keep/\n"), false));
    // New rules that would drop everything must not be applied on the way out.
    save(&fx, &change(false, Some(""), false));
    assert!(fx.exists("keep/a") && !fx.exists("drop/b"));
    assert!(!sparse_checkout(&fx.runner).unwrap().enabled);
}

#[test]
fn empty_rules_are_warned_about() {
    let fx = files();
    assert_eq!(
        warning(&fx, &change(true, Some("# nothing\n"), false)),
        Some(SparseWarning::RemovesEverything)
    );
    assert_eq!(warning(&fx, &change(false, Some(""), false)), None);
    save(&fx, &change(true, Some("/*\n"), false));
    assert_eq!(warning(&fx, &change(false, None, false)), None);
    assert_eq!(
        warning(&fx, &change(false, Some(""), false)),
        Some(SparseWarning::RulesLeftOut { empty: true })
    );
}

#[test]
fn rules_changed_meanwhile_are_not_overwritten() {
    let fx = files();
    let current = sparse_checkout(&fx.runner).unwrap();
    fx.write(".git/info/sparse-checkout", "/drop/\n");
    refused(save_sparse_checkout(
        &fx.runner,
        &current,
        &change(true, Some("/keep/\n"), false),
        &context(),
        |_| {},
    ));
    assert!(!sparse_checkout(&fx.runner).unwrap().enabled);
    assert_eq!(fx.read(".git/info/sparse-checkout"), "/drop/\n");
    assert!(fx.exists("keep/a"));
}
