//! Cleaning, against what `git clean` itself removes, and what must survive.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;

use super::ops::{Fx, runner};
use super::*;

use gitext_git::{CleanMode, CleanOptions, CleanPlan, clean, clean_preview};

/// Every file and link below `root` (not in a `.git`) with its content; directories with a
/// trailing `/`.
pub(crate) fn tree(root: &Path) -> BTreeMap<Vec<u8>, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut todo = vec![PathBuf::new()];
    while let Some(directory) = todo.pop() {
        for entry in std::fs::read_dir(root.join(&directory)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".git" {
                continue;
            }
            let path = directory.join(entry.file_name());
            let mut name = path.as_os_str().as_bytes().to_vec();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                name.push(b'/');
                found.insert(name, Vec::new());
                todo.push(path);
            } else if kind.is_symlink() {
                let target = std::fs::read_link(root.join(&path)).unwrap();
                found.insert(name, target.as_os_str().as_bytes().to_vec());
            } else {
                found.insert(name, std::fs::read(root.join(&path)).unwrap());
            }
        }
    }
    found
}

fn put(root: &Path, name: impl AsRef<OsStr>) {
    let path = root.join(name.as_ref());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x\n").unwrap();
}

/// Untracked and ignored files of every kind.
fn littered() -> Fx {
    let mut fx = Fx::new();
    fx.write(".gitignore", "*.o\nbuild/\n");
    std::fs::create_dir(fx.path("src")).unwrap();
    fx.write("src/main", "m\n");
    fx.git(&["add", "-A"]);
    fx.commit("base");
    for name in [
        "top",
        "-n",
        "sp ace",
        "quo\"te",
        "back\\slash",
        "line\nbreak",
        "tab\there",
        "é",
        "src/new",
        "src/new.o",
        "un/a",
        "un/a.o",
        "un/deep/er/b",
        "mix/only.o",
        "objects/x.o",
        "objects/deeper/y.o",
        "build/out",
        "nest/beside",
        "nest/inner/file",
    ] {
        put(&fx.root, name);
    }
    put(&fx.root, OsStr::from_bytes(b"raw\xff\xfe"));
    put(&fx.root, OsStr::from_bytes(b"d\xff/f"));
    std::fs::create_dir_all(fx.path("empty/inside")).unwrap();
    super::git_in(&fx.path("nest/inner"), &["init", "-q"]);
    std::os::unix::fs::symlink("src", fx.path("link")).unwrap();
    fx
}

fn options(mode: CleanMode, directories: bool) -> CleanOptions {
    CleanOptions {
        mode,
        directories,
        ..CleanOptions::default()
    }
}

fn names(plan: &CleanPlan) -> Vec<String> {
    plan.items()
        .iter()
        .map(|i| {
            let slash = if i.directory { "/" } else { "" };
            format!("{}{slash}", i.path.to_string_lossy())
        })
        .collect()
}

#[test]
fn removes_what_git_clean_removes() {
    for mode in [
        CleanMode::NonIgnored,
        CleanMode::OnlyIgnored,
        CleanMode::All,
    ] {
        for directories in [false, true] {
            for include in [&[][..], &["un", "src", "objects"][..]] {
                let label = format!("{mode:?} {directories} {include:?}");
                let (ours, gits) = (littered(), littered());
                let chosen = CleanOptions {
                    include: include.iter().map(PathBuf::from).collect(),
                    ..options(mode, directories)
                };
                let before = tree(&ours.root);
                let plan = clean_preview(&ours.runner, &chosen).unwrap();
                assert_eq!(tree(&ours.root), before, "{label}: the preview changed");
                let report = clean(&ours.runner, &plan).unwrap();
                assert!(report.kept.is_empty(), "{label}: {report:?}");
                assert!(report.failed.is_empty(), "{label}: {report:?}");

                let mut args = vec!["clean", "-f", "-q"];
                if directories {
                    args.push("-d");
                }
                match mode {
                    CleanMode::NonIgnored => {}
                    CleanMode::OnlyIgnored => args.push("-X"),
                    CleanMode::All => args.push("-x"),
                }
                args.push("--");
                args.extend(include);
                gits.git(&args);
                let after = tree(&ours.root);
                assert_eq!(after, tree(&gits.root), "{label}");
                // The preview listed exactly what is gone.
                let gone: Vec<&Vec<u8>> =
                    before.keys().filter(|k| !after.contains_key(*k)).collect();
                let mut listed: Vec<Vec<u8>> = plan
                    .items()
                    .iter()
                    .map(|i| {
                        let mut name = i.path.as_os_str().as_bytes().to_vec();
                        if i.directory {
                            name.push(b'/');
                        }
                        name
                    })
                    .collect();
                listed.sort();
                assert_eq!(gone, listed.iter().collect::<Vec<_>>(), "{label}");
            }
        }
    }
}

#[test]
fn nested_repositories_stay_and_are_named() {
    let fx = littered();
    let plan = clean_preview(&fx.runner, &options(CleanMode::All, true)).unwrap();
    assert_eq!(plan.skipped_repositories(), [PathBuf::from("nest/inner")]);
    assert!(!names(&plan).iter().any(|n| n.starts_with("nest/inner")));
    clean(&fx.runner, &plan).unwrap();
    assert!(fx.path("nest/inner/.git").is_dir());
    assert!(fx.exists("nest/inner/file"));
    assert!(!fx.exists("nest/beside"));
}

#[test]
fn what_appears_after_the_preview_stays() {
    let fx = littered();
    let plan = clean_preview(&fx.runner, &options(CleanMode::NonIgnored, true)).unwrap();
    assert!(!plan.is_empty());
    // New files, in the open and in a directory that was to be removed.
    fx.write("later", "new\n");
    fx.write("un/deep/er/later", "new\n");
    // Ignored ones that came too.
    fx.write("un/deep/later.o", "new\n");
    // A listed file that is tracked now.
    fx.git(&["add", "top"]);
    let report = clean(&fx.runner, &plan).unwrap();
    for name in ["later", "un/deep/er/later", "un/deep/later.o", "top"] {
        assert!(fx.exists(name), "{name}");
    }
    assert!(!fx.exists("un/a"));
    assert!(!fx.exists("un/deep/er/b"));
    assert!(report.kept.contains(&PathBuf::from("top")), "{report:?}");
    assert!(report.kept.contains(&PathBuf::from("un/deep/er")));
    assert!(report.failed.is_empty());
}

#[test]
fn a_listed_file_written_after_the_preview_stays() {
    let fx = littered();
    let plan = clean_preview(&fx.runner, &options(CleanMode::NonIgnored, true)).unwrap();
    fx.write("top", "typed while the question was open\n");
    let report = clean(&fx.runner, &plan).unwrap();
    assert_eq!(fx.read("top"), "typed while the question was open\n");
    assert!(report.kept.contains(&PathBuf::from("top")), "{report:?}");
    assert!(!fx.exists("un/a"));
}

#[test]
fn a_new_repository_and_a_link_in_place_of_a_directory_are_not_entered() {
    let fx = littered();
    let plan = clean_preview(&fx.runner, &options(CleanMode::All, true)).unwrap();
    super::git_in(&fx.path("un/deep"), &["init", "-q"]);
    // `objects` now leads outside, where a file of a listed name is.
    let outside = tempfile::tempdir().unwrap();
    put(outside.path(), "x.o");
    put(outside.path(), "deeper/y.o");
    std::fs::remove_dir_all(fx.path("objects")).unwrap();
    std::os::unix::fs::symlink(outside.path(), fx.path("objects")).unwrap();
    let report = clean(&fx.runner, &plan).unwrap();
    assert!(fx.exists("un/deep/er/b"));
    assert!(!fx.exists("un/a"));
    assert!(outside.path().join("x.o").exists());
    assert!(outside.path().join("deeper/y.o").exists());
    assert!(fx.path("objects").is_symlink(), "{report:?}");
}

#[test]
fn excluded_files_are_kept_in_every_mode() {
    for mode in [
        CleanMode::NonIgnored,
        CleanMode::OnlyIgnored,
        CleanMode::All,
    ] {
        let fx = littered();
        let chosen = CleanOptions {
            exclude: vec![
                "un/".into(),
                "*.o".into(),
                String::new(),
                "./sp ace".into(),
                "./objects/".into(),
            ],
            ..options(mode, true)
        };
        let plan = clean_preview(&fx.runner, &chosen).unwrap();
        clean(&fx.runner, &plan).unwrap();
        for name in ["un/a", "un/a.o", "objects/x.o", "mix/only.o", "src/new.o"] {
            assert!(fx.exists(name), "{mode:?}: {name}");
        }
        if mode != CleanMode::OnlyIgnored {
            assert!(fx.exists("sp ace"), "{mode:?}");
            assert!(!fx.exists("top"), "{mode:?}");
        } else {
            assert!(!fx.exists("build/out"));
            assert!(fx.exists("top"));
        }
    }
}

#[test]
fn submodules_only_if_asked() {
    let mut lib = Fx::new();
    lib.write(".gitignore", "*.o\n");
    lib.git(&["add", "-A"]);
    lib.commit("lib");
    let mut fx = Fx::new();
    fx.commit("base");
    let url = lib.root.to_str().unwrap();
    fx.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        url,
        "mod ule",
    ]);
    fx.commit("sub");
    put(&fx.root, "junk");
    put(&fx.root, "mod ule/junk");
    put(&fx.root, "mod ule/dir/junk");
    put(&fx.root, "mod ule/keep");
    put(&fx.root, "mod ule/x.o");
    let top = clean_preview(&fx.runner, &options(CleanMode::NonIgnored, true)).unwrap();
    assert_eq!(names(&top), ["junk"]);
    let chosen = CleanOptions {
        submodules: true,
        exclude: vec!["keep".into()],
        ..options(CleanMode::NonIgnored, true)
    };
    let plan = clean_preview(&fx.runner, &chosen).unwrap();
    assert_eq!(
        names(&plan),
        ["junk", "mod ule/dir/", "mod ule/dir/junk", "mod ule/junk"]
    );
    let report = clean(&fx.runner, &plan).unwrap();
    assert!(report.kept.is_empty(), "{report:?}");
    assert!(!fx.exists("mod ule/dir"));
    assert!(fx.exists("mod ule/keep") && fx.exists("mod ule/x.o"));
    assert!(fx.exists("mod ule/.git"));
}

#[test]
fn a_plan_can_be_thinned_and_belongs_to_its_work_tree() {
    let fx = littered();
    let mut plan = clean_preview(&fx.runner, &options(CleanMode::NonIgnored, true)).unwrap();
    plan.retain(|item| item.path != Path::new("un/deep/er/b"));
    let left = names(&plan);
    assert!(left.contains(&"un/a".to_owned()));
    for kept in ["un/", "un/deep/", "un/deep/er/", "un/deep/er/b"] {
        assert!(!left.contains(&kept.to_owned()), "{kept}");
    }
    let other = Fx::new();
    let error = clean(&runner(&other.root), &plan).unwrap_err();
    assert!(matches!(error, GitError::Io(e) if e.kind() == ErrorKind::InvalidInput));
    clean(&fx.runner, &plan).unwrap();
    assert!(fx.exists("un/deep/er/b"));
}
