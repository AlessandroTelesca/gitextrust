//! Creating repositories.

use std::io::ErrorKind;

use super::staging::isolated;
use super::*;

use gitext_git::{InitResult, InitTarget, RepositoryKind, init_repository, inspect_init_target};

fn init(at: &Path, kind: RepositoryKind) -> InitResult {
    let elsewhere = tempfile::tempdir().unwrap();
    init_repository(&isolated(elsewhere.path()), at, kind).unwrap()
}

fn inside_of(result: InitResult) -> Option<PathBuf> {
    match result {
        InitResult::Created { output, inside } => {
            assert!(output.contains("Git repository"), "{output}");
            inside
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_new_folder_and_an_existing_one() {
    let dir = tempfile::tempdir().unwrap();
    let new = dir.path().join("a b/c");
    assert_eq!(inside_of(init(&new, RepositoryKind::Personal)), None);
    assert!(new.join(".git/HEAD").is_file());
    let existing = dir.path().join("full");
    std::fs::create_dir(&existing).unwrap();
    std::fs::write(existing.join("f"), "kept\n").unwrap();
    inside_of(init(&existing, RepositoryKind::Personal));
    assert_eq!(git_in(&existing, &["status", "--porcelain"]), "?? f");
}

#[test]
fn a_repository_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("r");
    init(&at, RepositoryKind::Personal);
    let again = InitResult::AlreadyRepository { bare: false };
    for kind in [RepositoryKind::Personal, RepositoryKind::Central] {
        assert_eq!(init(&at, kind), again);
        assert_eq!(init(&at.join(".git"), kind), again);
    }
    assert_eq!(git_in(&at, &["config", "core.bare"]), "false");

    git_in(&at, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let linked = dir.path().join("linked");
    git_in(&at, &["worktree", "add", "-q", linked.to_str().unwrap()]);
    assert_eq!(init(&linked, RepositoryKind::Personal), again);

    let bare = dir.path().join("bare.git");
    init(&bare, RepositoryKind::Central);
    for kind in [RepositoryKind::Personal, RepositoryKind::Central] {
        assert_eq!(
            init(&bare, kind),
            InitResult::AlreadyRepository { bare: true }
        );
    }
    assert!(!bare.join(".git").exists());
}

#[test]
fn a_central_repository_is_bare_and_shared() {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("central.git");
    inside_of(init(&at, RepositoryKind::Central));
    assert_eq!(git_in(&at, &["config", "core.bare"]), "true");
    // What git writes for "all".
    assert_eq!(git_in(&at, &["config", "core.sharedrepository"]), "2");
}

#[test]
fn a_folder_inside_a_repository_gets_one_of_its_own() {
    let r = Repo::new();
    let outer = canon(r.path());
    for name in ["sub/new", "sub"] {
        let inside = inside_of(init(&outer.join(name), RepositoryKind::Personal));
        assert_eq!(inside.map(|p| canon(&p)), Some(outer.clone()), "{name}");
        assert!(outer.join(name).join(".git").is_dir());
    }
}

#[test]
fn looking_at_a_target_says_what_it_lies_in_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let inspect = |at: &Path| inspect_init_target(&isolated(dir.path()), at).unwrap();
    let new = dir.path().join("new/folder");
    assert_eq!(inspect(&new), InitTarget::Free { inside: None });
    assert!(!new.exists() && !new.parent().unwrap().exists());

    let bare = canon(dir.path()).join("bare.git");
    init(&bare, RepositoryKind::Central);
    // A bare repository and a git directory have no work tree to name.
    for (at, outer) in [
        (bare.join("sub/new"), bare.clone()),
        (bare.join("hooks"), bare.clone()),
    ] {
        match inspect(&at) {
            InitTarget::Free {
                inside: Some(found),
            } => assert_eq!(canon(&found), outer),
            other => panic!("{other:?}"),
        }
    }
    assert!(!bare.join("sub").exists());
    assert_eq!(inspect(&bare), InitTarget::AlreadyRepository { bare: true });
}

#[test]
fn files_and_relative_paths_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "x").unwrap();
    for at in [
        &file,
        &file.join("below"),
        Path::new("relative"),
        Path::new(""),
    ] {
        let result = init_repository(&isolated(dir.path()), at, RepositoryKind::Personal);
        match result {
            Err(GitError::Io(e)) => assert!(
                matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::NotADirectory),
                "{e}"
            ),
            other => panic!("{other:?}"),
        }
    }
    assert!(!dir.path().join("relative").exists());
}
