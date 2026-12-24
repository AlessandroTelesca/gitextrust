//! Archive.

use std::path::PathBuf;
use std::process::Command;

use gitext_git::{
    ArchiveFilter, ArchiveFormat, ArchiveOptions, GitError, RemoteContext, archive,
    files_changed_since, suggested_archive_name,
};

use super::ops::{Fx, context, refused};

fn history() -> Fx {
    let mut fx = Fx::new();
    fx.change("keep", "keep\n", "keep");
    fx.change("gone", "gone\n", "gone");
    fx.change("dir/[a]", "1\n", "brackets");
    fx.change("dir/a", "1\n", "a");
    fx.git(&["tag", "base"]);
    fx.git(&["rm", "-q", "gone"]);
    fx.write("dir/[a]", "2\n");
    fx.write("new file", "new\n");
    fx.git(&["add", "-A"]);
    fx.commit("changes");
    fx
}

fn options(fx: &Fx, format: ArchiveFormat, filter: ArchiveFilter) -> ArchiveOptions {
    ArchiveOptions {
        revision: "HEAD".into(),
        format,
        filter,
        output: fx.path(".git/out.bin"),
    }
}

fn listed(fx: &Fx, filter: ArchiveFilter) -> Vec<String> {
    let options = options(fx, ArchiveFormat::Tar, filter);
    let result = archive(&fx.runner, &options, &context(), |_| {}).unwrap();
    assert!(result.success(), "{}", result.output_log);
    let out = Command::new("tar")
        .arg("-tf")
        .arg(&options.output)
        .output()
        .unwrap();
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|name| !name.ends_with('/'))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

fn leftovers(fx: &Fx) -> usize {
    std::fs::read_dir(fx.path(".git"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
        .count()
}

#[test]
fn all_some_or_the_changed_files() {
    let fx = history();
    assert_eq!(
        listed(&fx, ArchiveFilter::All),
        ["dir/[a]", "dir/a", "keep", "new file"]
    );
    let dir = ArchiveFilter::Paths(vec![PathBuf::from("dir")]);
    assert_eq!(listed(&fx, dir), ["dir/[a]", "dir/a"]);
    // Deleted files are left out, and `[a]` is a name, not a pattern for `a`.
    let since = ArchiveFilter::ChangedSince("base".into());
    assert_eq!(listed(&fx, since), ["dir/[a]", "new file"]);
    assert_eq!(
        files_changed_since(&fx.runner, "base", "HEAD")
            .unwrap()
            .len(),
        2
    );

    let zip = options(&fx, ArchiveFormat::Zip, ArchiveFilter::All);
    assert!(
        archive(&fx.runner, &zip, &context(), |_| {})
            .unwrap()
            .success()
    );
    assert!(std::fs::read(&zip.output).unwrap().starts_with(b"PK"));
    assert_eq!(leftovers(&fx), 0);
}

#[test]
fn a_failed_run_leaves_the_old_file() {
    let fx = history();
    fx.write(".git/out.bin", "old\n");
    let mut wanted = options(
        &fx,
        ArchiveFormat::Zip,
        ArchiveFilter::Paths(vec!["no/such".into()]),
    );
    let result = archive(&fx.runner, &wanted, &context(), |_| {}).unwrap();
    assert!(!result.success(), "{}", result.output_log);
    assert_eq!(fx.read(".git/out.bin"), "old\n");

    let cancelled = RemoteContext::default();
    cancelled.cancel.cancel();
    wanted.filter = ArchiveFilter::All;
    assert!(matches!(
        archive(&fx.runner, &wanted, &cancelled, |_| {}),
        Err(GitError::Cancelled)
    ));
    assert_eq!(fx.read(".git/out.bin"), "old\n");

    wanted.filter = ArchiveFilter::Paths(vec![PathBuf::new()]);
    refused(archive(&fx.runner, &wanted, &context(), |_| {}));
    wanted.filter = ArchiveFilter::ChangedSince("HEAD".into());
    refused(archive(&fx.runner, &wanted, &context(), |_| {}));
    wanted.filter = ArchiveFilter::All;
    wanted.output = fx.path("dir");
    refused(archive(&fx.runner, &wanted, &context(), |_| {}));
    assert_eq!(fx.read(".git/out.bin"), "old\n");
    assert_eq!(leftovers(&fx), 0);
}

#[test]
fn the_suggested_name() {
    let id = "c85de2b78bec74a6fbc484f9aea1a80e41b4b0b8".parse().unwrap();
    let name = |filter: &ArchiveFilter| {
        suggested_archive_name("/a/repo".as_ref(), id, filter, ArchiveFormat::Zip)
    };
    assert_eq!(
        name(&ArchiveFilter::All),
        "repo_c85de2b78bec74a6fbc484f9aea1a80e41b4b0b8.zip"
    );
    assert_eq!(
        name(&ArchiveFilter::Paths(vec!["src/a.rs".into()])),
        "repo_c85de2b78bec74a6fbc484f9aea1a80e41b4b0b8_src_a_rs.zip"
    );
}
