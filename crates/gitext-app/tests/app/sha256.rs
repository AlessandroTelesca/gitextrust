//! A repository whose object ids are SHA-256 ones.

use egui::Role;

use crate::support::*;

#[test]
fn history_diff_staging_and_committing() {
    let _format = Sha256::on();
    let dir = make_commit_repo("sha256");
    std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    run(&dir, &["commit", "-q", "-a", "-m", "Change"]);
    let parent = run(&dir, &["rev-parse", "HEAD"]);
    assert_eq!(parent.len(), 64);
    std::fs::write(dir.join("a.txt"), "one\nTWO\nTHREE\n").unwrap();
    let mut h = open_app(&dir);
    wait_until(&mut h, "the history to load", loaded);
    h.run();
    row(&h, "Base");
    row(&h, "Change").click();
    h.run();
    click(&mut h, Role::Tab, "Diff");
    wait_for_label(&mut h, Role::ListItem, "+TWO");

    open_commit_dialog(&mut h);
    wait_files(&mut h, &["a.txt"], &[]);
    wait_for(&mut h, "the patch", |h| diff_line(h, "+THREE").is_some());
    double_click_file(&mut h, UNSTAGED, "a.txt");
    wait_files(&mut h, &[], &["a.txt"]);
    assert_eq!(staged_names(&dir), ["M\ta.txt"]);
    type_message(&mut h, "Third");
    dialog_button(&h, "Commit").click();
    wait_for(&mut h, "the commit", dialog_closed);
    wait_until(&mut h, "the history", loaded);
    h.run();
    row(&h, "Third");
    assert_eq!(run(&dir, &["rev-parse", "HEAD~"]), parent);
    assert_eq!(run(&dir, &["log", "-1", "--format=%s"]), "Third");
    let _ = std::fs::remove_dir_all(dir);
}
