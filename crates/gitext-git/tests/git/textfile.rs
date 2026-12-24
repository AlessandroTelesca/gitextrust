//! git's text files and the ignore patterns.

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use gitext_git::{
    DEFAULT_IGNORE_PATTERNS, GitTextFile, SaveOutcome, TextEncoding, TextFile, add_ignore_patterns,
    git_text_file_path, missing_patterns, preview_ignored, read_text_file, save_text_file,
};

use super::ops::{Fx, refused};

#[track_caller]
fn saved(outcome: SaveOutcome) -> TextFile {
    match outcome {
        SaveOutcome::Saved(file) => file,
        SaveOutcome::ChangedOnDisk(file) => panic!("changed on disk: {file:?}"),
    }
}

#[test]
fn bytes_come_back_as_they_were() {
    let fx = Fx::new();
    let path = fx.path(".mailmap");
    for (bytes, encoding, crlf) in [
        (&b""[..], TextEncoding::Utf8, false),
        (b"a\nb", TextEncoding::Utf8, false),
        (b"a\r\nb\r\n", TextEncoding::Utf8, true),
        (b"a\r\nb\n", TextEncoding::Utf8, false),
        (b"\xef\xbb\xbfa\r\nb", TextEncoding::Utf8Bom, true),
        (b"J\xfcrgen <j@x>\nno end", TextEncoding::Latin1, false),
    ] {
        std::fs::write(&path, bytes).unwrap();
        let file = read_text_file(&path).unwrap();
        let (text, format) = file.text();
        assert_eq!(
            (format.encoding, format.crlf),
            (encoding, crlf),
            "{bytes:?}"
        );
        assert_eq!(format.encode(&text).unwrap(), bytes);
        saved(save_text_file(&file, &format.encode(&text).unwrap()).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    let (_, latin1) = read_text_file(&path).unwrap().text();
    refused(latin1.encode("€"));
}

#[test]
fn a_file_changed_meanwhile_is_not_overwritten() {
    let fx = Fx::new();
    let path = git_text_file_path(&fx.runner, GitTextFile::GitAttributes).unwrap();
    assert_eq!(path, fx.path(".gitattributes"));
    let missing = read_text_file(&path).unwrap();
    assert_eq!(missing.contents, None);
    fx.write(".gitattributes", "theirs\n");
    let SaveOutcome::ChangedOnDisk(now) = save_text_file(&missing, b"mine\n").unwrap() else {
        panic!("overwritten");
    };
    assert_eq!(fx.read(".gitattributes"), "theirs\n");
    let done = saved(save_text_file(&now, b"mine\n").unwrap());
    assert_eq!(done.bytes(), b"mine\n");
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        save_text_file(&done, b"again\n").unwrap(),
        SaveOutcome::ChangedOnDisk(_)
    ));
    assert!(!fx.exists(".gitattributes"));
}

#[test]
fn links_and_permissions_stay() {
    let fx = Fx::new();
    fx.write("shared/ignore", "a\n");
    let target = fx.path("shared/ignore");
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
    symlink("shared/ignore", fx.path(".gitignore")).unwrap();
    let file = read_text_file(fx.path(".gitignore")).unwrap();
    assert_eq!(file.symlink_target.as_deref(), Some(target.as_path()));
    saved(save_text_file(&file, b"b\n").unwrap());
    assert!(fx.path(".gitignore").is_symlink());
    assert_eq!(fx.read("shared/ignore"), "b\n");
    let mode = std::fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert_eq!(std::fs::read_dir(fx.path("shared")).unwrap().count(), 1);

    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o440)).unwrap();
    let file = read_text_file(fx.path(".gitignore")).unwrap();
    // Root writes read-only files all the same.
    if std::fs::OpenOptions::new()
        .write(true)
        .open(&target)
        .is_err()
    {
        assert!(save_text_file(&file, b"c\n").is_err());
        assert_eq!(fx.read("shared/ignore"), "b\n");
    }
}

#[test]
fn patterns_are_previewed_and_added() {
    let mut fx = Fx::new();
    fx.change("tracked.log", "x\n", "tracked");
    fx.write("new.log", "x\n");
    fx.write("dir/other.log", "x\n");
    fx.write("dir/keep", "x\n");
    let found = preview_ignored(&fx.runner, &["*.log"]).unwrap();
    assert_eq!(
        found,
        ["dir/other.log", "new.log", "tracked.log"].map(Path::new)
    );
    assert!(preview_ignored(&fx.runner, &[" "]).unwrap().is_empty());

    let add = |patterns: &[&str]| add_ignore_patterns(&fx.runner, GitTextFile::GitIgnore, patterns);
    saved(add(&["*.log"]).unwrap());
    assert_eq!(fx.read(".gitignore"), "*.log\n");
    fx.write(".gitignore", "a\r\nb");
    saved(add(&["c", "", "d"]).unwrap());
    assert_eq!(fx.read(".gitignore"), "a\r\nb\r\nc\r\nd\r\n");
    refused(add(&["a\nb"]));

    let exclude = git_text_file_path(&fx.runner, GitTextFile::InfoExclude).unwrap();
    assert_eq!(exclude, fx.path(".git/info/exclude"));
    std::fs::remove_dir_all(fx.path(".git/info")).unwrap();
    saved(add_ignore_patterns(&fx.runner, GitTextFile::InfoExclude, &["dir/"]).unwrap());
    assert_eq!(fx.read(".git/info/exclude"), "dir/\n");

    let missing = missing_patterns("*.obj\r\nThumbs.db\n", &DEFAULT_IGNORE_PATTERNS);
    assert_eq!(missing.len(), DEFAULT_IGNORE_PATTERNS.len() - 2);
    assert!(!missing.contains(&"*.obj"));
}

#[test]
fn a_link_out_of_the_work_tree_is_not_followed_blindly() {
    let fx = Fx::new();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("secrets");
    std::fs::write(&target, "mine\n").unwrap();
    symlink(&target, fx.path(".gitignore")).unwrap();
    refused(add_ignore_patterns(
        &fx.runner,
        GitTextFile::GitIgnore,
        &["x"],
    ));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine\n");
}

#[test]
fn a_link_into_a_git_directory_is_not_followed() {
    let fx = Fx::new();
    std::fs::create_dir_all(fx.path("sub/.git")).unwrap();
    std::fs::create_dir_all(fx.path(".git/hooks")).unwrap();
    for target in [".git/hooks/pre-commit", "sub/.git/config"] {
        fx.write(target, "mine\n");
        symlink(target, fx.path(".gitignore")).unwrap();
        refused(add_ignore_patterns(
            &fx.runner,
            GitTextFile::GitIgnore,
            &["x"],
        ));
        assert_eq!(std::fs::read_to_string(fx.path(target)).unwrap(), "mine\n");
        std::fs::remove_file(fx.path(".gitignore")).unwrap();
    }
    // A git directory by another name.
    fx.git(&["init", "-q", "--separate-git-dir", "store"]);
    fx.write("store/description", "mine\n");
    symlink("store/description", fx.path(".gitignore")).unwrap();
    refused(add_ignore_patterns(
        &fx.runner,
        GitTextFile::GitIgnore,
        &["x"],
    ));
    assert_eq!(
        std::fs::read_to_string(fx.path("store/description")).unwrap(),
        "mine\n"
    );
}
