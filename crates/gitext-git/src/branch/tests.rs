//! The argument and name cases of GE's `GitCheckoutBranchCmdTest`, `CommandsTests`,
//! `GitRefNameTests` and `GitBranchNameNormaliserTest`.

use super::*;

fn line(args: &[&str]) -> String {
    args.join(" ")
}

/// `GitCheckoutBranchCmdTest.TestCollectArgumentsMergeReset`. Unlike GE, `-B` also gets
/// `--track`, so that the choice does not depend on `branch.autoSetupMerge`.
#[test]
fn checkout_branch_arguments() {
    let cases = [
        (
            LocalChanges::Merge,
            NewBranch::DontCreate,
            "checkout --merge branchName",
        ),
        (
            LocalChanges::Merge,
            NewBranch::Create("newBranchName", true),
            "checkout --merge -b newBranchName --track branchName",
        ),
        (
            LocalChanges::Merge,
            NewBranch::Reset("newBranchName", true),
            "checkout --merge -B newBranchName --track branchName",
        ),
        (
            LocalChanges::Reset,
            NewBranch::DontCreate,
            "checkout --force branchName",
        ),
        (
            LocalChanges::Reset,
            NewBranch::Create("newBranchName", true),
            "checkout --force -b newBranchName --track branchName",
        ),
        (
            LocalChanges::Reset,
            NewBranch::Reset("newBranchName", true),
            "checkout --force -B newBranchName --track branchName",
        ),
    ];
    for (changes, new_branch, expected) in cases {
        assert_eq!(
            line(&checkout_args("branchName", changes, new_branch)),
            expected
        );
    }
}

/// `CommandsTests.CheckoutCmd`.
#[test]
fn checkout_arguments() {
    let cases = [
        (LocalChanges::Keep, "checkout branch"),
        (LocalChanges::Merge, "checkout --merge branch"),
        (LocalChanges::Reset, "checkout --force branch"),
        (LocalChanges::Stash, "checkout branch"),
    ];
    for (changes, expected) in cases {
        let args = checkout_args("branch", changes, NewBranch::DontCreate);
        assert_eq!(line(&args), expected);
    }
}

/// `CommandsTests.BranchCmd` (the three `Commands.Branch` lines) and `RenameBranch`.
#[test]
fn branch_and_rename_arguments() {
    let id = "1234567890123456789012345678901234567890";
    assert_eq!(
        line(&branch_args("branch", Some(id), true)),
        format!("checkout -b branch {id}")
    );
    assert_eq!(
        line(&branch_args("branch", Some(id), false)),
        format!("branch branch {id}")
    );
    assert_eq!(
        line(&branch_args("branch", None, true)),
        "checkout -b branch"
    );
    assert_eq!(
        line(&rename_args("foo", "far", false)),
        "branch -m -- foo far"
    );
}

/// `CommandsTests.CreateOrphanCmd`, and the command that also clears the files.
#[test]
fn orphan_arguments() {
    assert_eq!(
        line(&orphan_args("new", Some("abc"), Orphan::KeepFiles)),
        "checkout --orphan new abc --"
    );
    assert_eq!(
        line(&orphan_args("new", Some("abc"), Orphan::ClearFiles)),
        "switch --orphan new"
    );
}

/// `GitRefNameTests.GetRemoteName` (with configured remotes) and `GetRemoteBranch`.
#[test]
fn remote_and_branch_of_a_remote_branch_name() {
    let remotes = ["foo".to_owned(), "bar".to_owned()];
    assert_eq!(
        split_remote("foo/master", &remotes),
        Some(("foo", "master"))
    );
    assert_eq!(split_remote("food/master", &remotes), None);
    assert_eq!(split_remote("refs/tags/1.0.0", &remotes), None);
    assert_eq!(
        split_remote("foo/tmp/master", &remotes),
        Some(("foo", "tmp/master"))
    );
    assert_eq!(split_remote("foo", &remotes), None);
    // A remote name may contain a slash.
    let nested = ["my".to_owned(), "my/fork".to_owned()];
    assert_eq!(
        split_remote("my/fork/main", &nested),
        Some(("my/fork", "main"))
    );
}

#[test]
fn upstream_track() {
    assert_eq!(parse_track(""), Some((0, 0)));
    assert_eq!(parse_track("ahead 3"), Some((3, 0)));
    assert_eq!(parse_track("behind 12"), Some((0, 12)));
    assert_eq!(parse_track("ahead 1, behind 2"), Some((1, 2)));
    assert_eq!(parse_track("gone"), None);
    assert_eq!(parse_track("sideways 1"), None);
}

/// `GitBranchNameNormaliserTest.Normalise`.
#[test]
fn normalise() {
    let input =
        "[BUG-1234] some long description located [//test/*/dir?/.lock]{3,} and foo:bar\\can...";
    let cases = [
        (
            Some('_'),
            "_BUG-1234]_some_long_description_located__/test/_/dir_/_lock]{3,}_and_foo_bar_can_",
        ),
        (
            Some('-'),
            "-BUG-1234]-some-long-description-located--/test/-/dir-/-lock]{3,}-and-foo-bar-can-",
        ),
        (
            None,
            "BUG-1234]somelongdescriptionlocated/test/dir/lock]{3,}andfoobarcan",
        ),
    ];
    for (token, expected) in cases {
        assert_eq!(normalise_branch_name(input, token), expected, "{token:?}");
    }
    assert_eq!(normalise_branch_name("  ", Some('_')), "");
}

fn check(rule: impl Fn(&str) -> String, cases: &[(&str, &str)]) {
    for (input, expected) in cases {
        assert_eq!(rule(input), *expected, "{input:?}");
    }
}

#[test]
fn normalise_rule01() {
    check(
        |s| rule01(s, "_"),
        &[
            (".test", "_test"),
            ("hierarchy/.test", "hierarchy/_test"),
            ("hierarchy/.test/foo", "hierarchy/_test/foo"),
            (".lock", "_lock"),
            ("pad.lock", "pad_lock"),
            ("pad.lock.lock", "pad.lock_lock"),
            ("hierarchy/sher.lock", "hierarchy/sher_lock"),
            ("hierarchy/sher.lok", "hierarchy/sher.lok"),
            ("hierarchy/sher.lock/foo", "hierarchy/sher_lock/foo"),
            ("hierarchy/sher.lok/foo", "hierarchy/sher.lok/foo"),
        ],
    );
}

#[test]
fn normalise_rule03() {
    check(
        |s| collapse_runs(s, '.', 2, "_"),
        &[
            ("..test", "_test"),
            ("...test", "_test"),
            ("hierarchy/..test", "hierarchy/_test"),
            ("hierarchy/...test", "hierarchy/_test"),
            ("hierarchy/..test/foo", "hierarchy/_test/foo"),
            ("hierarchy/...test/foo", "hierarchy/_test/foo"),
            ("..lock", "_lock"),
            ("pad..lock", "pad_lock"),
            ("pad...lock", "pad_lock"),
            ("hierarchy/sher..lock", "hierarchy/sher_lock"),
            ("padlock...", "padlock_"),
            ("hierarchy/sher...lock", "hierarchy/sher_lock"),
            ("hierarchy/sher..lock/foo", "hierarchy/sher_lock/foo"),
            ("hierarchy/sher...lock/foo", "hierarchy/sher_lock/foo"),
            ("hierarchy/sher..lok/foo", "hierarchy/sher_lok/foo"),
            (
                "hier.....archy/sher...lok/fo..o",
                "hier_archy/sher_lok/fo_o",
            ),
        ],
    );
}

#[test]
fn normalise_rule04() {
    check(
        |s| rule04(s, "_"),
        &[
            ("test:test", "test_test"),
            ("test test", "test_test"),
            ("test^test", "test_test"),
            ("test~test", "test_test"),
            ("hier archy:sher~lok/fo^o", "hier_archy_sher_lok/fo_o"),
            ("błąd", "błąd"),
            ("привет, ё-маё!", "привет,_ё-маё!"),
            ("Pokémon 195", "Pokémon_195"),
            ("Anhörung`!@#$%", "Anhörung`!@#$%"),
            ("test\"test", "test_test"),
            ("test<test>test", "test_test_test"),
            // `Normalise_rule04_should_follow_native_path_rules_for_pipe`, the Unix half.
            ("test|test", "test|test"),
        ],
    );
}

#[test]
fn normalise_rule05() {
    check(
        |s| s.replace(['?', '*', '['], "_"),
        &[
            ("test?", "test_"),
            ("?test", "_test"),
            ("test???test", "test___test"),
            ("test*", "test_"),
            ("*test", "_test"),
            ("test***test", "test___test"),
            ("test[foo]", "test_foo]"),
            ("[test]", "_test]"),
            ("testing?[*]*test", "testing___]_test"),
        ],
    );
}

#[test]
fn normalise_rule06() {
    let cases = [
        ("test/", false, "test"),
        ("test/", true, "test/"),
        ("/test", false, "test"),
        ("/test/", false, "test"),
        ("/test/", true, "test/"),
        ("/test/test/", false, "test/test"),
        ("/test/test/", true, "test/test/"),
        ("///test///test///", false, "test/test"),
        ("///test///test///", true, "test/test/"),
    ];
    for (input, trailing, expected) in cases {
        assert_eq!(rule06(input, trailing), expected, "{input:?} {trailing}");
    }
}

/// Rules 7 to 10.
#[test]
fn normalise_rule07_to_10() {
    check(
        |s| rule07(s, "_"),
        &[
            ("test.", "test_"),
            ("test..", "test_"),
            ("test...", "test_"),
        ],
    );
    check(
        |s| s.replace("@{", "_"),
        &[
            ("@{", "_"),
            ("@{test}", "_test}"),
            ("test@foo", "test@foo"),
            ("test@{bla}", "test_bla}"),
        ],
    );
    check(|s| rule09(s, "_"), &[("@", "_")]);
    check(
        |s| collapse_runs(s, '\\', 1, "_"),
        &[(r"test\foo\\bar\", "test_foo_bar_")],
    );
}
