//! Listing and resolving conflicts, saving versions, the merge tool.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::time::{Duration, Instant};

use gitext_git::{
    CancelToken, ConflictKind, ConflictedFile, GitError, RemoteContext, Resolution, Side,
    StatusOptions, list_conflicts, list_merge_tools, mark_resolved, merge_tool_config, resolve,
    run_merge_tool, side_labels, status, write_conflict_stage,
};

use super::git_cmd;
use super::ops::{Fx, context, diverged, refused};

fn resolve_ok(fx: &Fx, path: &str, resolution: Resolution) {
    resolve(&fx.runner, Path::new(path), resolution).unwrap();
}

fn conflicts(fx: &Fx) -> Vec<ConflictedFile> {
    list_conflicts(&fx.runner).unwrap()
}

fn kinds(fx: &Fx) -> Vec<(String, ConflictKind)> {
    conflicts(fx)
        .iter()
        .map(|f| (f.path.display().to_string(), f.conflict.kind))
        .collect()
}

/// A merge with every kind of conflict.
fn every_kind() -> Fx {
    let mut fx = Fx::new();
    for name in ["uu", "ud", "du"] {
        fx.write(name, "base\n");
    }
    fx.write("r", "a file that is renamed\non both sides\nto two names\n");
    fx.git(&["add", "-A"]);
    fx.commit("base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.write("uu", "theirs\n");
    fx.write("du", "theirs\n");
    fx.write("aa", "theirs\n");
    fx.git(&["rm", "-q", "ud"]);
    fx.git(&["mv", "r", "r-theirs"]);
    fx.git(&["add", "-A"]);
    fx.commit("theirs");
    fx.git(&["checkout", "-q", "main"]);
    fx.write("uu", "ours\n");
    fx.write("ud", "ours\n");
    fx.write("aa", "ours\n");
    fx.git(&["rm", "-q", "du"]);
    fx.git(&["mv", "r", "r-ours"]);
    fx.git(&["add", "-A"]);
    fx.commit("ours");
    fx.try_git(&["merge", "other"]);
    fx
}

#[test]
fn every_kind_is_listed_as_status_reports_it() {
    let fx = every_kind();
    use ConflictKind as K;
    let expected = [
        ("aa", K::BothAdded),
        ("du", K::DeletedByUs),
        ("r", K::BothDeleted),
        ("r-ours", K::AddedByUs),
        ("r-theirs", K::AddedByThem),
        ("ud", K::DeletedByThem),
        ("uu", K::BothModified),
    ]
    .map(|(name, kind)| (name.to_owned(), kind));
    assert_eq!(kinds(&fx), expected);
    let status = status(&fx.runner, &StatusOptions::default()).unwrap();
    for file in conflicts(&fx) {
        let entry = status.entry(&file.path).unwrap();
        assert_eq!(entry.conflict, Some(file.conflict), "{:?}", file.path);
    }
}

#[test]
pub(super) fn every_kind_is_resolved() {
    let fx = every_kind();
    use Resolution::{Delete, Take};
    // The side without the file is not guessed to mean "delete".
    for (name, side) in [
        ("du", Side::Ours),
        ("ud", Side::Theirs),
        ("aa", Side::Base),
        ("r", Side::Theirs),
    ] {
        refused(resolve(&fx.runner, Path::new(name), Take(side)));
    }
    resolve_ok(&fx, "uu", Take(Side::Base));
    resolve_ok(&fx, "aa", Take(Side::Theirs));
    resolve_ok(&fx, "du", Take(Side::Theirs));
    resolve_ok(&fx, "ud", Delete);
    resolve_ok(&fx, "r", Delete);
    resolve_ok(&fx, "r-ours", Take(Side::Ours));
    resolve_ok(&fx, "r-theirs", Delete);
    assert_eq!(kinds(&fx), []);
    assert_eq!(fx.read("uu"), "base\n");
    assert_eq!(fx.read("aa"), "theirs\n");
    assert_eq!(fx.read("du"), "theirs\n");
    assert!(!fx.exists("ud") && !fx.exists("r") && !fx.exists("r-theirs"));
    assert!(fx.exists("r-ours"));
    // Work tree and index agree.
    assert_eq!(fx.git(&["diff", "--name-only"]), "");
    assert_eq!(fx.git(&["show", ":uu"]), "base");
    refused(resolve(&fx.runner, Path::new("uu"), Take(Side::Ours)));
    refused(resolve(&fx.runner, Path::new("../x"), Delete));
}

#[test]
fn keeping_a_modified_file_and_marking_as_solved() {
    let fx = every_kind();
    resolve_ok(&fx, "ud", Resolution::Take(Side::Ours));
    resolve_ok(&fx, "du", Resolution::Delete);
    fx.write("uu", "by hand\n");
    mark_resolved(&fx.runner, &["uu"]).unwrap();
    assert_eq!(fx.git(&["show", ":ud"]), "ours");
    assert_eq!(fx.git(&["show", ":uu"]), "by hand");
    assert!(!fx.exists("du"));
    assert_eq!(kinds(&fx).len(), 4);
}

/// A merge of `theirs` into `ours` for each name.
fn both_modified(names: &[&OsStr]) -> Fx {
    let mut fx = Fx::new();
    let write = |fx: &Fx, text: &str| {
        for name in names {
            std::fs::write(fx.root.join(name), text).unwrap();
        }
        fx.git(&["add", "-A"]);
    };
    write(&fx, "base\n");
    fx.commit("base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    write(&fx, "theirs\n");
    fx.commit("theirs");
    fx.git(&["checkout", "-q", "main"]);
    write(&fx, "ours\n");
    fx.commit("ours");
    fx.try_git(&["merge", "other"]);
    fx
}

const ODD: [&[u8]; 8] = [
    b"a b",
    b"-dash",
    b"glob*",
    b"glob1",
    b":(top)x",
    b"new\nline",
    b"caf\xe9",
    b"semi;$(touch PWNED)",
];

#[test]
fn odd_names_are_taken_literally() {
    let names: Vec<&OsStr> = ODD.iter().map(|n| OsStr::from_bytes(n)).collect();
    let fx = both_modified(&names);
    assert_eq!(conflicts(&fx).len(), names.len());
    for (done, name) in names.iter().enumerate() {
        let path = Path::new(name);
        resolve(&fx.runner, path, Resolution::Take(Side::Theirs)).unwrap();
        let left = conflicts(&fx);
        // Only this one.
        assert_eq!(left.len(), names.len() - done - 1, "{path:?}");
        assert!(left.iter().all(|f| f.path != path));
        assert_eq!(std::fs::read(fx.root.join(path)).unwrap(), b"theirs\n");
    }
    assert!(!fx.exists("PWNED"));
}

#[test]
fn odd_names_are_deleted_and_marked() {
    let names: Vec<&OsStr> = ODD.iter().map(|n| OsStr::from_bytes(n)).collect();
    let fx = both_modified(&names);
    let path = Path::new("glob*");
    resolve(&fx.runner, path, Resolution::Delete).unwrap();
    assert!(!fx.exists("glob*") && fx.exists("glob1"));
    assert_eq!(conflicts(&fx).len(), names.len() - 1);
    let rest: Vec<&Path> = names.iter().map(Path::new).filter(|p| *p != path).collect();
    mark_resolved(&fx.runner, &rest).unwrap();
    assert_eq!(conflicts(&fx).len(), 0);
}

#[test]
fn links_modes_and_submodules() {
    let mut fx = Fx::new();
    fx.change("run", "base\n", "base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.write("run", "theirs\n");
    std::fs::set_permissions(fx.path("run"), std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink("theirs-target", fx.path("link")).unwrap();
    fx.git(&["add", "-A"]);
    fx.commit("theirs");
    fx.git(&["checkout", "-q", "main"]);
    fx.write("run", "ours\n");
    symlink("ours-target", fx.path("link")).unwrap();
    fx.git(&["add", "-A"]);
    fx.commit("ours");
    fx.try_git(&["merge", "other"]);

    resolve_ok(&fx, "run", Resolution::Take(Side::Theirs));
    let mode = std::fs::metadata(fx.path("run")).unwrap().permissions();
    assert_eq!(mode.mode() & 0o111, 0o111);
    assert!(fx.git(&["ls-files", "-s", "run"]).starts_with("100755"));

    resolve_ok(&fx, "link", Resolution::Take(Side::Theirs));
    assert_eq!(
        std::fs::read_link(fx.path("link")).unwrap(),
        Path::new("theirs-target")
    );
    assert!(fx.git(&["ls-files", "-s", "link"]).starts_with("120000"));

    // A conflicting submodule, made by hand.
    let (a, b) = (fx.rev("main"), fx.rev("other"));
    let info = format!("160000 {a} 2\tsub\n160000 {b} 3\tsub\n");
    let out = fx
        .runner
        .run_with_input(["update-index", "--index-info"], info.as_bytes())
        .unwrap();
    assert!(out.success());
    std::fs::create_dir(fx.path("sub")).unwrap();
    fx.write("sub/keep", "keep\n");
    refused(write_conflict_stage(
        &fx.runner,
        Path::new("sub"),
        Side::Ours,
        Path::new("saved"),
    ));
    resolve_ok(&fx, "sub", Resolution::Take(Side::Theirs));
    assert_eq!(
        fx.git(&["ls-files", "-s", "sub"]),
        format!("160000 {b} 0\tsub")
    );
    assert_eq!(fx.read("sub/keep"), "keep\n");
}

#[test]
fn a_directory_in_the_way_is_not_removed() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    std::fs::remove_file(fx.path("f")).unwrap();
    fx.write("f/mine", "mine\n");
    refused(resolve(
        &fx.runner,
        Path::new("f"),
        Resolution::Take(Side::Theirs),
    ));
    assert_eq!(fx.read("f/mine"), "mine\n");
    resolve_ok(&fx, "f", Resolution::Delete);
    assert_eq!(fx.read("f/mine"), "mine\n");
}

#[test]
fn a_linked_directory_is_not_followed() {
    let fx = both_modified(&[OsStr::new("top")]);
    fx.git(&["merge", "--abort"]);
    let mut fx = fx;
    fx.change("dir/f", "base\n", "base dir");
    fx.git(&["checkout", "-q", "-b", "third"]);
    fx.change("dir/f", "theirs\n", "theirs dir");
    fx.git(&["checkout", "-q", "main"]);
    fx.change("dir/f", "ours\n", "ours dir");
    fx.try_git(&["merge", "third"]);
    fake_tool(&fx, UNION);
    // The directory is replaced by a link to somebody else's files.
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("f"), "not ours\n").unwrap();
    std::fs::remove_dir_all(fx.path("dir")).unwrap();
    symlink(elsewhere.path(), fx.path("dir")).unwrap();

    let path = Path::new("dir/f");
    refused(resolve(&fx.runner, path, Resolution::Take(Side::Theirs)));
    refused(run_merge_tool(&fx.runner, path, None, &context(), |_| {}));
    resolve(&fx.runner, path, Resolution::Delete).unwrap();
    assert_eq!(
        std::fs::read_to_string(elsewhere.path().join("f")).unwrap(),
        "not ours\n"
    );
}

#[test]
fn a_version_is_saved_elsewhere() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("saved");
    std::fs::write(&target, "old contents, longer than the new ones\n").unwrap();
    for (side, text) in [
        (Side::Base, "base\n"),
        (Side::Ours, "main\n"),
        (Side::Theirs, "topic\n"),
    ] {
        write_conflict_stage(&fx.runner, Path::new("f"), side, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    // With the line endings of the work tree.
    fx.git(&["config", "core.autocrlf", "true"]);
    write_conflict_stage(&fx.runner, Path::new("f"), Side::Ours, &target).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"main\r\n");
    // The conflict is still there.
    assert_eq!(kinds(&fx).len(), 1);
    refused(write_conflict_stage(
        &fx.runner,
        Path::new("g"),
        Side::Ours,
        &target,
    ));
}

#[test]
fn labels_without_an_operation() {
    let fx = diverged();
    let labels = side_labels(&fx.runner).unwrap();
    assert_eq!(labels.label(Side::Ours), "ours (main)");
    assert_eq!(labels.label(Side::Theirs), "theirs (incoming)");
    fx.try_git(&["merge", "topic"]);
    let labels = side_labels(&fx.runner).unwrap();
    assert_eq!(labels.label(Side::Theirs), "theirs (topic)");
}

/// Configures a tool `fake` that runs `script`.
fn fake_tool(fx: &Fx, script: &str) {
    fx.git(&["config", "merge.tool", "fake"]);
    fx.git(&["config", "mergetool.fake.cmd", script]);
    fx.git(&["config", "mergetool.fake.trustExitCode", "true"]);
}

fn merge_with_tool(fx: &Fx, path: &Path) -> gitext_git::MergeToolResult {
    run_merge_tool(&fx.runner, path, None, &context(), |_| {}).unwrap()
}

const UNION: &str = r#"cat "$LOCAL" "$REMOTE" >"$MERGED""#;

#[test]
fn the_merge_tool_resolves_a_file() {
    let names: Vec<&OsStr> = [
        &b"a b"[..],
        b"caf\xe9",
        b"x [1].txt",
        b":(top)x",
        b"sub-dir",
    ]
    .iter()
    .map(|n| OsStr::from_bytes(n))
    .collect();
    let fx = both_modified(&names);
    fake_tool(&fx, UNION);
    for (done, name) in names.iter().enumerate() {
        let path = Path::new(name);
        let result = merge_with_tool(&fx, path);
        assert!(result.resolved, "{path:?}: {}", result.result.output_log);
        assert!(result.result.success());
        assert_eq!(result.preserved_backup, None);
        assert_eq!(
            std::fs::read(fx.root.join(path)).unwrap(),
            b"ours\ntheirs\n"
        );
        assert_eq!(conflicts(&fx).len(), names.len() - done - 1);
        // git keeps the conflicted file (mergetool.keepBackup).
        let mut backup = OsString::from(name);
        backup.push(".orig");
        assert!(fx.exists(&backup), "{backup:?}");
    }
}

#[test]
fn an_existing_orig_file_is_kept() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    fake_tool(&fx, UNION);
    fx.write("f.orig", "precious\n");
    fx.write("f.orig.1", "also mine\n");

    // A tool that fails changes nothing.
    fx.git(&["config", "mergetool.fake.cmd", "false"]);
    let conflicted = fx.read("f");
    let result = merge_with_tool(&fx, Path::new("f"));
    assert!(!result.resolved && !result.result.success());
    assert_eq!(result.preserved_backup, None);
    assert_eq!(fx.read("f"), conflicted);
    assert_eq!(fx.read("f.orig"), "precious\n");
    assert!(!fx.exists("f.orig.2"));

    fx.git(&["config", "mergetool.fake.cmd", UNION]);
    let result = merge_with_tool(&fx, Path::new("f"));
    assert!(result.resolved);
    let kept = result.preserved_backup.unwrap();
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "precious\n");
    assert!(kept.ends_with("f.orig.2"), "{kept:?}");
    assert_eq!(fx.read("f.orig"), conflicted);
    assert_eq!(fx.read("f.orig.1"), "also mine\n");
}

#[test]
fn without_backup_and_with_the_gui_tool() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    fake_tool(&fx, "false");
    fx.git(&["config", "merge.guitool", "shiny"]);
    fx.git(&["config", "mergetool.shiny.cmd", UNION]);
    fx.git(&["config", "mergetool.shiny.trustExitCode", "true"]);
    fx.git(&["config", "mergetool.keepBackup", "false"]);
    let config = merge_tool_config(&fx.runner).unwrap();
    assert_eq!(config.tool.as_deref(), Some("fake"));
    assert_eq!(config.effective(), Some("shiny"));
    assert!(!config.keep_backup);
    // A given tool wins.
    let failed = run_merge_tool(&fx.runner, Path::new("f"), Some("fake"), &context(), |_| {});
    assert!(!failed.unwrap().resolved);
    assert!(merge_with_tool(&fx, Path::new("f")).resolved);
    assert!(!fx.exists("f.orig"));

    let tools = list_merge_tools(&fx.runner, CancelToken::new()).unwrap();
    for name in ["fake", "shiny"] {
        let tool = tools.iter().find(|t| t.name == name).unwrap();
        assert!(tool.user_defined && tool.available);
    }
    assert!(tools.iter().any(|t| t.name == "kdiff3" && !t.user_defined));
}

#[test]
fn what_the_merge_tool_is_not_given() {
    let names: Vec<&OsStr> = [
        &b"-dash"[..],
        b"glob*",
        b"glob1",
        b"q\"uote",
        b"back\\slash",
        b"new\nline",
    ]
    .iter()
    .map(|n| OsStr::from_bytes(n))
    .collect();
    let fx = both_modified(&names);
    refused(run_merge_tool(
        &fx.runner,
        Path::new("glob1"),
        None,
        &context(),
        |_| {},
    ));
    fake_tool(&fx, UNION);
    for name in [
        "-dash",
        "glob*",
        "q\"uote",
        "back\\slash",
        "new\nline",
        "no",
    ] {
        refused(run_merge_tool(
            &fx.runner,
            Path::new(name),
            None,
            &context(),
            |_| {},
        ));
    }
    assert_eq!(conflicts(&fx).len(), names.len());

    let fx = every_kind();
    fake_tool(&fx, UNION);
    for name in ["ud", "du", "r"] {
        refused(run_merge_tool(
            &fx.runner,
            Path::new(name),
            None,
            &context(),
            |_| {},
        ));
    }
    // Added on both sides: no common ancestor, but two files.
    assert!(merge_with_tool(&fx, Path::new("aa")).resolved);
}

#[test]
fn cancelling_kills_the_tool() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    fake_tool(&fx, "echo started >.git/started; sleep 60");
    let cancel = CancelToken::new();
    let context = RemoteContext {
        cancel: cancel.clone(),
        ..RemoteContext::default()
    };
    let started = fx.path(".git/started");
    let begin = Instant::now();
    let canceller = std::thread::spawn(move || {
        while !started.exists() && begin.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        cancel.cancel();
    });
    let result = run_merge_tool(&fx.runner, Path::new("f"), None, &context, |_| {});
    canceller.join().unwrap();
    assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    assert!(begin.elapsed() < Duration::from_secs(30));
    assert_eq!(kinds(&fx).len(), 1);
    assert!(fx.exists("f"));
    // Nothing of it is left running.
    let out = git_cmd(&fx.root).args(["status", "--short"]).output();
    assert!(out.unwrap().status.success());
}

#[test]
fn a_failing_filter_does_not_cost_the_file() {
    let fx = diverged();
    fx.try_git(&["merge", "topic"]);
    fx.write("f", "solved by hand\n");
    fx.write(".gitattributes", "f filter=broken\n");
    fx.git(&["config", "filter.broken.smudge", "false"]);
    fx.git(&["config", "filter.broken.required", "true"]);
    let result = resolve(&fx.runner, Path::new("f"), Resolution::Take(Side::Theirs));
    assert!(result.is_err(), "{result:?}");
    assert_eq!(fx.read("f"), "solved by hand\n");
    assert_eq!(fx.conflicted(), ["f"]);
}

#[test]
fn taking_a_side_keeps_links_modes_and_filters() {
    let mut fx = Fx::new();
    fx.write(".gitattributes", "*.txt text eol=crlf\n");
    fx.write("x.txt", "base\n");
    fx.write("run", "base\n");
    fx.git(&["add", "-A"]);
    fx.commit("base");
    fx.git(&["checkout", "-q", "-b", "other"]);
    fx.write("x.txt", "theirs\n");
    fx.write("run", "theirs\n");
    std::fs::set_permissions(fx.path("run"), std::fs::Permissions::from_mode(0o755)).unwrap();
    symlink("x.txt", fx.path("link")).unwrap();
    fx.git(&["add", "-A"]);
    fx.commit("theirs");
    fx.git(&["checkout", "-q", "main"]);
    fx.write("x.txt", "ours\n");
    fx.write("run", "ours\n");
    fx.write("link", "a file\n");
    fx.git(&["add", "-A"]);
    fx.commit("ours");
    fx.try_git(&["merge", "other"]);
    for name in ["x.txt", "run"] {
        resolve_ok(&fx, name, Resolution::Take(Side::Theirs));
    }
    assert_eq!(fx.read("x.txt"), "theirs\r\n");
    let mode = |name: &str| fx.path(name).metadata().unwrap().permissions().mode();
    assert_ne!(mode("run") & 0o111, 0);
    assert_eq!(mode("x.txt") & 0o111, 0);
    assert_eq!(
        fx.git(&["status", "--porcelain", "--", "x.txt", "run"]),
        "M  run\nM  x.txt"
    );
    // git renames our file aside for the two kinds; the link keeps the path.
    let link = conflicts(&fx)
        .into_iter()
        .find(|f| f.conflict.theirs.mode == 0o120000)
        .unwrap();
    resolve_ok(
        &fx,
        link.path.to_str().unwrap(),
        Resolution::Take(Side::Theirs),
    );
    let read = std::fs::read_link(fx.path(link.path.to_str().unwrap())).unwrap();
    assert_eq!(read, Path::new("x.txt"));
}
