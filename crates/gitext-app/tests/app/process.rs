//! The process window: passwords, output and Abort.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role};
use egui_kittest::kittest::{NodeT, Queryable};

use crate::support::*;

#[test]
fn aborting_a_fetch_stops_git() {
    use std::os::unix::fs::PermissionsExt;

    let (mut h, dir) = open_branch_fixture("rm-abort");
    let pids = dir.join(".git/slow-pids");
    let slow = dir.join(".git/slow-upload-pack");
    std::fs::write(
        &slow,
        format!(
            "#!/bin/sh\nsleep 60 &\necho \"$$ $!\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nwait\n",
            pids.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(
        &dir,
        &["config", "remote.origin.uploadpack", slow.to_str().unwrap()],
    );

    pull_menu(&mut h, "Fetch");
    wait_until(&mut h, "upload-pack to start", |_| pids.exists());
    assert!(button_disabled(&h, "OK"));
    click(&mut h, Role::Button, "Abort");
    wait_until(&mut h, "git to end", |app| !app.is_remote_busy());
    wait_for_label(&mut h, Role::Label, "Aborted");
    assert!(h.state().process_log().unwrap().ends_with("\nAborted\n"));
    let running = |pid: &str| {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with('Z'))
        })
    };
    let pids = std::fs::read_to_string(&pids).unwrap();
    for pid in pids.split_whitespace() {
        wait_until(&mut h, "the process to die", |_| !running(pid));
    }
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    clean_up("rm-abort", dir);
}

#[test]
fn a_password_is_asked_for_over_the_process_window() {
    let (mut h, dir) = open_branch_fixture("rm-password");
    let origin = temp_path("rm-password-origin");
    let other = Other::new("rm-password");
    other.push("secret.txt", "s\n", "Behind a password");
    run(&origin, &["update-server-info"]);
    let port = serve_with_password(origin.clone());
    let url = format!("http://127.0.0.1:{port}/");
    run(&dir, &["remote", "set-url", "origin", &url]);
    run(&dir, &["config", "credential.helper", ""]);
    h.state_mut()
        .set_askpass_program(env!("CARGO_BIN_EXE_gitextrust").into());
    let user = format!("Username for 'http://127.0.0.1:{port}':");
    let password = format!("Password for 'http://alice@127.0.0.1:{port}':");

    // Cancel and Escape end the command cleanly.
    for escape in [false, true] {
        pull_menu(&mut h, "Fetch");
        wait_for_label(&mut h, Role::TextInput, &user);
        if escape {
            h.key_press(Key::Escape);
            h.step();
        } else {
            click(&mut h, Role::Button, "Cancel");
        }
        wait_for_label(&mut h, Role::Label, "Failed");
        assert!(!has(&h, Role::Label, "Authentication"));
        let log = h.state().process_log().unwrap();
        assert!(log.contains("could not read Username"), "{log}");
        click(&mut h, Role::Button, "OK");
    }

    pull_menu(&mut h, "Fetch");
    wait_for_label(&mut h, Role::TextInput, &user);
    h.step();
    h.get_by_role_and_label(Role::TextInput, &user)
        .type_text("alice");
    h.step();
    h.key_press(Key::Enter);
    h.step();
    wait_for_label(&mut h, Role::PasswordInput, &password);
    h.step();
    h.get_by_role_and_label(Role::PasswordInput, &password)
        .type_text("s3cret");
    h.step();
    let shown = h
        .get_by_role_and_label(Role::PasswordInput, &password)
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(shown.chars().count(), 6, "{shown}");
    assert!(!shown.contains("s3cret"), "the field is masked");
    // The process window underneath has an OK button too, a disabled one.
    h.query_all_by_role_and_label(Role::Button, "OK")
        .find(|n| !n.accesskit_node().is_disabled())
        .unwrap()
        .click();
    h.step();
    h.step();
    wait_remote(&mut h, "the fetch", || {
        rev(&dir, "refs/remotes/origin/main") == rev(&origin, "refs/heads/main")
    });
    assert!(h.state().process_log().is_none());
    wait_for_label(&mut h, Role::ListItem, "Behind a password");
    clean_up("rm-password", dir);
}

/// egui keeps the old order of windows that appear in the same frame.
#[test]
fn a_quick_pushs_window_lies_over_the_dialog_that_appears_with_it() {
    let (mut h, dir) = open_branch_fixture("rm-stacking");
    pull_menu(&mut h, "Fetch");
    wait_remote(&mut h, "the fetch", || true);
    run(&dir, &["remote", "set-url", "origin", "/nowhere.git"]);
    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_for_label(&mut h, Role::Label, "Failed");
    wait_remote(&mut h, "the push", || true);
    click(&mut h, Role::Button, "OK");
    assert!(h.state().process_log().is_none());
    // The push dialog is left, to try again.
    wait_for_label(&mut h, Role::TextInput, "Branch to push");
    clean_up("rm-stacking", dir);
}

/// The lines of a log, with those that were cut out.
fn lines_reported(log: &str) -> usize {
    let omitted = log.lines().find_map(|line| {
        line.strip_prefix("… ")?
            .strip_suffix(" lines omitted …")?
            .parse::<usize>()
            .ok()
    });
    log.lines().count() + omitted.unwrap_or(0)
}

#[test]
fn a_flood_of_output_is_taken_over_in_portions_and_capped() {
    const LINES_SENT: usize = 200_000;
    let (mut h, dir) = open_remote_fixture("fx-flood", "close_process_dialog=no\n");
    let origin = temp_path("fx-flood-origin");
    let flood = format!("yes {} | head -n {LINES_SENT}", "x".repeat(60));
    hook(&origin.join("hooks"), "pre-receive", &flood);
    commit_file(&dir, "f.txt", "f\n", "Flood");

    press(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::ArrowUp);
    wait_until(&mut h, "the push", |app| app.process_log().is_some());
    let mut before = lines_reported(h.state().process_log().unwrap());
    let start = Instant::now();
    // Let the output pile up before the first frames.
    let mut pause = Duration::from_secs(1);
    while h.state().is_remote_busy() {
        std::thread::sleep(pause);
        pause = Duration::from_millis(2);
        h.step();
        let now = lines_reported(h.state().process_log().unwrap());
        // A step may draw more than once.
        assert!(now - before <= 30_000, "{} lines in a frame", now - before);
        before = now;
        assert!(start.elapsed() < Duration::from_secs(60), "{before}");
    }
    let log = h.state().process_log().unwrap();
    assert!(lines_reported(log) > LINES_SENT);
    assert!(log.len() <= 4 << 20, "{}", log.len());
    assert!(log.starts_with("git push origin main:main\n"));
    assert!(log.contains(" lines omitted …\n"));
    assert!(
        log.contains("refs/heads/main:refs/heads/main"),
        "the end is there"
    );
    clean_up("fx-flood", dir);
}

#[test]
fn a_password_in_a_url_is_not_shown() {
    let (mut h, dir) = open_branch_fixture("fx-redact");
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::RadioButton, "Url");
    // Nothing listens there.
    replace_text(&mut h, "Url", "http://me:s3cret@127.0.0.1:1/x.git");
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, "Failed");
    wait_for_label(
        &mut h,
        Role::Label,
        "Push to http://me:***@127.0.0.1:1/x.git",
    );
    let log = h.state().process_log().unwrap();
    assert!(
        log.starts_with("git push http://me:***@127.0.0.1:1/x.git main:main\n"),
        "{log}"
    );
    assert!(!log.contains("s3cret"), "{log}");
    clean_up("fx-redact", dir);
}

#[test]
fn the_process_window_stays_open_after_success_unless_unticked() {
    let (h, dir) = open_branch_fixture("rm-keep");
    drop(h);
    // With nothing saved: GE's `CloseProcessDialog` is off.
    let conf = dir.join(".git/test-conf");
    std::fs::remove_file(conf.join("remote.txt")).unwrap();
    let mut h = open_configured(&conf, &dir);

    pull_menu(&mut h, "Fetch");
    wait_remote(&mut h, "the fetch", || true);
    wait_for_label(&mut h, Role::CheckBox, "Keep dialog open");
    let keep = h.get_by_role_and_label(Role::CheckBox, "Keep dialog open");
    assert_eq!(
        keep.accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert!(h.state().process_log().is_some(), "kept open");
    // Unticking closes the finished window, and is remembered.
    click(&mut h, Role::CheckBox, "Keep dialog open");
    assert!(h.state().process_log().is_none());
    let saved = std::fs::read_to_string(conf.join("remote.txt")).unwrap();
    assert!(saved.contains("close_process_dialog=yes"), "{saved}");
    clean_up("rm-keep", dir);
}
