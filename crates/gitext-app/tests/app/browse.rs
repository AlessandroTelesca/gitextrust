//! Opening a repository and the browse window as a whole.

use egui::Key;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

#[test]
fn browse_window_lists_fixture_commits_and_refs() {
    let (mut h, dir) = open_fixture("acceptance");
    h.run();

    // Every commit subject of the fixture is a row of the grid.
    for subject in SUBJECTS {
        row(&h, subject);
    }
    // Every ref of the fixture is a ref label in the grid: the checked out branch, the other
    // branch, both tags and the remote-tracking branch.
    for label in ["main", "feature", "v0.1", "v1.0", "origin/main"] {
        ref_label(&h, label);
    }
    assert_eq!(h.state().repo().unwrap().commit_count(), SUBJECTS.len());
    assert_eq!(
        h.state().title(),
        "gitextrust-app-acceptance-".to_owned()
            + &std::process::id().to_string()
            + " (main) - GitExtRust"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn selecting_a_row_shows_the_commit_in_the_commit_tab() {
    let (mut h, dir) = open_fixture("select");
    h.run();
    // The checked out commit is selected on load.
    let head = h.state().repo().unwrap().selected.expect("HEAD selected");
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "After the merge"
    );
    h.get_by_label_contains(&head.to_hex());

    // Click the row of "Add readme": the Commit tab shows its message and hash.
    row(&h, "Add readme").click();
    wait_until(&mut h, "the full message", |a| {
        a.repo()
            .and_then(|r| r.detail.full(&r.selected.unwrap()))
            .is_some()
    });
    let id = h.state().repo().unwrap().selected.unwrap();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Add readme"
    );
    h.get_by_label_contains("Second paragraph of the body.");
    // The body already holds the subject: the message is shown once, not "subject + body".
    h.get_by_label("Add readme\n\nThis explains the project.\n\nSecond paragraph of the body.");
    h.get_by_label(&id.to_hex());
    h.get_by_label("Ada Lovelace <ada@example.com>");

    // Keyboard: Up moves to "Add license"? No: the grid lists newest first, so Down goes older.
    h.key_press(Key::ArrowDown);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Initial commit"
    );
    // The top row is the working directory, as in GE.
    h.key_press(Key::Home);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Working directory"
    );
    h.key_press(Key::End);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        *SUBJECTS.last().unwrap()
    );
    h.key_press(Key::ArrowUp);
    h.step();
    h.step();
    assert_eq!(
        h.state()
            .repo()
            .unwrap()
            .selected_revision()
            .unwrap()
            .subject,
        "Add readme"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn opening_a_non_repository_shows_an_error_and_does_not_panic() {
    let dir = temp_dir("notrepo");
    let app = GitExtApp::with_options(options(None, Some(&dir)));
    let mut h = harness(app);
    h.run();
    assert!(h.state().repo().is_none());
    let text = h.state().message_text().expect("an error message");
    assert!(text.contains("is not a git repository"), "{text}");
    h.get_by_label("Cannot open repository");
    h.get_by_label("OK").click();
    h.run();
    assert!(h.state().message_text().is_none());

    // A path that does not exist is reported the same way.
    h.state_mut().request_open(dir.join("missing"));
    h.run();
    assert!(
        h.state()
            .message_text()
            .unwrap()
            .contains("is not a folder")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn refresh_reloads_and_keeps_the_selection() {
    let (mut h, dir) = open_fixture("refresh");
    row(&h, "Add license").click();
    h.step();
    let selected = h.state().repo().unwrap().selected.unwrap();
    // F5 reloads the log.
    h.key_press(Key::F5);
    h.step();
    assert!(h.state().is_loading() || loaded(h.state()));
    wait_until(&mut h, "the reload", loaded);
    assert_eq!(h.state().repo().unwrap().selected, Some(selected));
    assert_eq!(h.state().repo().unwrap().commit_count(), SUBJECTS.len());
    h.run();
    row(&h, "Add license");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bench_pipeline_loads_every_row() {
    let dir = make_fixture("bench");
    let report = gitext_app::bench::bench_load(&dir).unwrap();
    assert_eq!(report.commits, SUBJECTS.len());
    assert!(gitext_app::bench::bench_load(&dir.join("missing")).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_title_of_a_detached_head_is_the_one_git_extensions_shows() {
    let dir = make_fixture("title-detached");
    run(&dir, &["checkout", "-q", "--detach"]);
    let mut h = open_app(&dir);
    h.run();
    let name = dir.file_name().unwrap().to_str().unwrap();
    assert_eq!(
        h.state().title(),
        format!("{name} (no branch) - GitExtRust")
    );
    let _ = std::fs::remove_dir_all(dir);
}
