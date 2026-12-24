//! Closing the application while git writes.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::GitExtApp;

use crate::support::*;

/// What a window manager does when the close button is pressed.
fn close_the_window(h: &mut Harness<'_, GitExtApp>) {
    h.input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    h.step();
}

/// Whether the last frame asked for `command` for the main window.
fn told_the_window(h: &Harness<'_, GitExtApp>, command: &egui::ViewportCommand) -> bool {
    h.output().viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(command)
}

#[test]
fn closing_the_window_asks_while_git_writes() {
    let dir = make_commit_repo("quit-running");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    run(&dir, &["add", "a.txt"]);
    // A commit that lasts until the test lets it end.
    let hooks = dir.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(
        hooks.join("pre-commit"),
        "#!/bin/sh\n: >.git/in-hook\nwhile [ ! -e .git/go ]; do sleep 0.02; done\n",
    )
    .unwrap();
    std::fs::set_permissions(
        hooks.join("pre-commit"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let mut h = open_app(&dir);
    h.state_mut().set_quit_scope(dir.clone());
    let cancel_close = egui::ViewportCommand::CancelClose;

    // Nothing runs: the window closes.
    wait_until(&mut h, "the status", |app| {
        app.repo().is_some_and(|r| r.status().is_some())
    });
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &cancel_close));

    open_commit_dialog(&mut h);
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Commit message")
        .type_text("slow");
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    let start = Instant::now();
    while !dir.join(".git/in-hook").exists() {
        assert!(start.elapsed() < Duration::from_secs(30), "no commit");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }

    // Cancel is the default: Enter keeps the application open.
    const QUESTION: &str = "git commit is still running. Quitting stops it halfway.";
    close_the_window(&mut h);
    assert!(told_the_window(&h, &cancel_close));
    h.step();
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.key_press(Key::Enter);
    h.step();
    h.step();
    assert!(!has(&h, Role::Label, QUESTION));

    close_the_window(&mut h);
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.get_by_role_and_label(Role::Button, "Quit").click();
    h.step();
    assert!(told_the_window(&h, &egui::ViewportCommand::Close));
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &cancel_close));

    std::fs::write(dir.join(".git/go"), "").unwrap();
    wait_for(&mut h, "the commit", |_| {
        run(&dir, &["log", "-1", "--format=%s"]).trim() == "slow"
    });
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_quit_question_lies_over_the_process_window_and_takes_its_escape() {
    let (mut h, dir) = open_branch_fixture("quit-fetch");
    h.state_mut().set_quit_scope(dir.clone());
    let pid = dir.join(".git/slow-pid");
    let slow = dir.join(".git/slow-upload-pack");
    hook(
        &dir.join(".git"),
        "slow-upload-pack",
        &format!(": >'{}'\nexec sleep 60", pid.display()),
    );
    run(
        &dir,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );
    pull_menu(&mut h, "Fetch");
    wait_until(&mut h, "upload-pack to start", |_| pid.exists());

    const QUESTION: &str = "git fetch is still running. Quitting stops it halfway.";
    close_the_window(&mut h);
    wait_for_label(&mut h, Role::Label, QUESTION);
    h.key_press(Key::Escape);
    h.step();
    h.step();
    assert!(!has(&h, Role::Label, QUESTION));
    // Escape did not reach the process window under it, where it would abort.
    assert!(h.state().is_remote_busy());
    assert!(!h.state().process_log().unwrap().contains("Aborted"));

    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    close_the_window(&mut h);
    assert!(!told_the_window(&h, &egui::ViewportCommand::CancelClose));
    clean_up("quit-fetch", dir);
}

#[test]
fn closing_the_window_asks_about_unsaved_text() {
    let dir = make_commit_repo("quit-unsaved");
    let mut h = open_app(&dir);
    h.state_mut().set_quit_scope(dir.clone());
    let cancel_close = egui::ViewportCommand::CancelClose;

    for (item, field, what) in [
        ("Edit .gitignore", "Content of .gitignore", ".gitignore"),
        ("Sparse Working Copy", "Sparse rules", "Sparse Working Copy"),
    ] {
        repository_menu_pick(&mut h, item);
        manage_settle(&mut h);
        if item == "Sparse Working Copy" {
            click(&mut h, Role::Button, "Enable");
        }
        wait_for_label(&mut h, Role::MultilineTextInput, field);
        h.run();
        // Nothing typed: nothing to lose.
        if item != "Sparse Working Copy" {
            close_the_window(&mut h);
            assert!(!told_the_window(&h, &cancel_close));
        }
        h.get_by_role_and_label(Role::MultilineTextInput, field)
            .click();
        h.step();
        h.get_by_role_and_label(Role::MultilineTextInput, field)
            .type_text("x");
        h.run();

        let question = format!("{what} has unsaved changes. Quitting loses them.");
        close_the_window(&mut h);
        assert!(told_the_window(&h, &cancel_close));
        h.step();
        wait_for_label(&mut h, Role::Label, &question);
        // Not quitting is the default, and the editor stays.
        h.key_press(Key::Enter);
        h.step();
        h.step();
        assert!(!has(&h, Role::Label, &question));
        assert!(has(&h, Role::MultilineTextInput, field));
        click(&mut h, Role::Button, "Cancel");
        click(&mut h, Role::Button, "No");
        wait_for(&mut h, "the window to close", |h| {
            !has(h, Role::MultilineTextInput, field)
        });
    }
    let _ = std::fs::remove_dir_all(dir);
}
