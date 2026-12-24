//! The command log. It is one for the whole test program: entries are found by directory.

use gitext_git::{CommandCache, CommandEntry, CommandStatus, command_log, command_log_revision};

use super::ops::Fx;

fn mine(fx: &Fx) -> Vec<CommandEntry> {
    command_log()
        .into_iter()
        .filter(|e| e.cwd == fx.root)
        .collect()
}

#[test]
fn every_run_is_logged_and_secrets_are_not() {
    let mut fx = Fx::new();
    let head = fx.change("a", "a\n", "a");
    let before = command_log_revision();
    let url = "https://me:hunter2secret@127.0.0.1:1/r.git";
    let out = fx
        .runner
        .run([
            "-c",
            "http.extraHeader=Authorization: hunter2secret",
            "ls-remote",
            "--",
            url,
        ])
        .unwrap();
    assert!(!out.success());
    let error = fx.runner.run_ok(["ls-remote", "--", url]).unwrap_err();
    assert!(!error.to_string().contains("hunter2secret"), "{error}");
    fx.runner
        .run_with_input(["hash-object", "--stdin"], b"hunter2secret")
        .unwrap();
    let cache = CommandCache::default();
    for _ in 0..2 {
        fx.runner
            .run_cached(&cache, ["cat-file", "-t", &head])
            .unwrap();
    }
    let mut log = fx.runner.stream(["log"]).unwrap();
    std::io::Read::read_to_end(&mut log, &mut Vec::new()).unwrap();
    log.finish().unwrap();
    drop(fx.runner.stream(["rev-list", "HEAD"]).unwrap());
    assert!(command_log_revision() > before);

    let entries = mine(&fx);
    for entry in &entries {
        eprintln!("{}", entry.line());
    }
    eprintln!("{}", entries[0].detail());
    assert_eq!(entries.len(), 7, "{entries:#?}");
    let dump = format!("{entries:?}");
    assert!(!dump.contains("hunter2secret"), "{dump}");
    assert_eq!(
        entries[0].args,
        "-c http.extraHeader=*** ls-remote -- https://me:***@127.0.0.1:1/r.git"
    );
    assert_eq!(
        entries[0].short_args(),
        "ls-remote -- https://me:***@127.0.0.1:1/r.git"
    );
    assert!(matches!(entries[0].status, CommandStatus::Exited(128)));
    assert!(entries.iter().all(|e| e.duration.is_some()));
    assert_eq!(entries[2].args, "hash-object --stdin");
    assert!(!entries[3].cached && entries[3].pid.is_some());
    assert!(entries[4].cached && entries[4].pid.is_none());
    assert_eq!(entries[5].status, CommandStatus::Exited(0));
    assert_ne!(entries[6].status, CommandStatus::Running);
    assert!(entries.windows(2).all(|w| w[0].id < w[1].id));
}
