//! How the commits of a file's history hang together (`HistoryGraph`).

use std::collections::HashMap;

use super::*;

use gitext_git::{HistoryGraph, history_of};

/// The history of `file` as the File history window ends up with it.
fn rows(r: &Repo, file: &str) -> (HistoryGraph, Vec<FileRevision>) {
    let options = HistoryOptions::default();
    let listed = file_history(&r.runner(), Path::new(file), &options).unwrap();
    let mut names = vec![PathBuf::from(file)];
    names.extend(listed.iter().map(|h| h.path.clone()));
    names.extend(listed.iter().filter_map(|h| h.old_path.clone()));
    names.sort();
    names.dedup();
    let runner = r.runner();
    let graph = HistoryGraph::read(&runner, &names, None, CancelToken::new()).unwrap();
    let mut by_id: HashMap<ObjectId, FileRevision> =
        listed.into_iter().map(|h| (h.revision.id, h)).collect();
    let file = Path::new(file);
    let token = CancelToken::new();
    let unlisted = graph
        .read_unlisted(
            &runner,
            &names,
            file,
            |id| by_id.contains_key(id),
            true,
            token,
        )
        .unwrap();
    by_id.extend(unlisted.into_iter().map(|h| (h.revision.id, h)));
    let rows = graph.rows(|id| by_id.contains_key(id));
    let rows = rows.iter().map(|id| by_id.remove(id).unwrap()).collect();
    (graph, rows)
}

/// The rows, each with the subjects of its parents among them.
fn lines(r: &Repo, file: &str) -> Vec<(String, Vec<String>)> {
    let (graph, rows) = rows(r, file);
    let subject = |id: &ObjectId| {
        let row = rows.iter().find(|h| h.revision.id == *id);
        row.map(|h| h.revision.subject.clone())
    };
    rows.iter()
        .map(|h| {
            let parents = graph.parents_among(h.revision.id, |p| subject(p).is_some());
            // Rewritten to rows of the list, or none for a first one.
            let parents = parents.iter().map(|p| subject(p).unwrap()).collect();
            (h.revision.subject.clone(), parents)
        })
        .collect()
}

fn expect(got: Vec<(String, Vec<String>)>, expected: &[(&str, &[&str])]) {
    let got: Vec<(&str, Vec<&str>)> = got
        .iter()
        .map(|(s, p)| (s.as_str(), p.iter().map(String::as_str).collect()))
        .collect();
    let expected: Vec<(&str, Vec<&str>)> = expected.iter().map(|(s, p)| (*s, p.to_vec())).collect();
    assert_eq!(got, expected);
}

/// `f` with twenty lines, one of them replaced.
fn text(replaced: &[(usize, &str)]) -> String {
    let mut lines: Vec<String> = (1..=20).map(|n| format!("line {n}")).collect();
    for &(at, new) in replaced {
        lines[at - 1] = new.to_owned();
    }
    lines.join("\n") + "\n"
}

fn change(r: &mut Repo, file: &str, content: &str, subject: &str) -> ObjectId {
    r.write(file, content);
    r.commit_all(subject)
}

fn merge(r: &mut Repo, side: &str, subject: &str) {
    r.clock += 100;
    let date = format!("{} +0000", r.clock);
    let out = git_cmd(r.path())
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(["merge", "-q", "--no-ff", "-m", subject, side])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_linear_history_skips_the_commits_that_are_not_listed() {
    let mut r = Repo::new();
    change(&mut r, "f", &text(&[]), "add");
    change(&mut r, "other", "1\n", "other");
    change(&mut r, "f", &text(&[(2, "two")]), "edit");
    change(&mut r, "other", "2\n", "other again");
    change(
        &mut r,
        "f",
        &text(&[(2, "two"), (3, "three")]),
        "edit again",
    );
    expect(
        lines(&r, "f"),
        &[("edit again", &["edit"]), ("edit", &["add"]), ("add", &[])],
    );
}

#[test]
pub(super) fn a_merge_of_changes_on_both_sides_joins_two_lines() {
    let mut r = Repo::new();
    change(&mut r, "f", &text(&[]), "base");
    r.git(&["checkout", "-q", "-b", "side"]);
    change(&mut r, "f", &text(&[(2, "side")]), "side");
    r.git(&["checkout", "-q", "main"]);
    change(&mut r, "f", &text(&[(19, "main")]), "main");
    merge(&mut r, "side", "both");
    expect(
        lines(&r, "f"),
        &[
            ("both", &["main", "side"]),
            ("main", &["base"]),
            ("side", &["base"]),
            ("base", &[]),
        ],
    );
}

#[test]
fn a_merge_that_takes_one_side_is_passed_through() {
    let mut r = Repo::new();
    change(&mut r, "f", &text(&[]), "base");
    r.git(&["checkout", "-q", "-b", "side"]);
    change(&mut r, "f", &text(&[(2, "side")]), "side");
    r.git(&["checkout", "-q", "main"]);
    change(&mut r, "other", "o\n", "main, another file");
    merge(&mut r, "side", "merge");
    change(&mut r, "f", &text(&[(2, "side"), (3, "later")]), "later");
    expect(
        lines(&r, "f"),
        &[("later", &["side"]), ("side", &["base"]), ("base", &[])],
    );
}

#[test]
fn a_change_that_a_merge_dropped_is_not_part_of_it() {
    let mut r = Repo::new();
    change(&mut r, "f", &text(&[]), "base");
    r.git(&["checkout", "-q", "-b", "side"]);
    change(&mut r, "f", &text(&[(2, "dropped")]), "dropped");
    r.git(&["checkout", "-q", "main"]);
    change(&mut r, "f", &text(&[(19, "kept")]), "kept");
    r.git(&["merge", "-q", "-s", "ours", "-m", "ours", "side"]);
    // `--follow` lists it all the same.
    let log = file_history(&r.runner(), Path::new("f"), &HistoryOptions::default()).unwrap();
    assert!(log.iter().any(|h| h.revision.subject == "dropped"));
    expect(lines(&r, "f"), &[("kept", &["base"]), ("base", &[])]);
}

#[test]
fn a_rename_on_a_side_branch_keeps_both_lines() {
    let mut r = Repo::new();
    change(&mut r, "old", &text(&[]), "add");
    r.git(&["checkout", "-q", "-b", "side"]);
    r.git(&["mv", "old", "new"]);
    r.commit_all("rename");
    change(&mut r, "new", &text(&[(2, "side")]), "side");
    r.git(&["checkout", "-q", "main"]);
    let main = change(&mut r, "old", &text(&[(19, "main")]), "main");
    merge(&mut r, "side", "both");
    // `--follow` has gone over to the old name only where it meets the rename.
    let options = HistoryOptions::default();
    let log = file_history(&r.runner(), Path::new("new"), &options).unwrap();
    assert!(log.iter().all(|h| h.revision.id != main));
    expect(
        lines(&r, "new"),
        &[
            ("both", &["main", "side"]),
            ("main", &["add"]),
            ("side", &["rename"]),
            ("rename", &["add"]),
            ("add", &[]),
        ],
    );
    let (_, rows) = rows(&r, "new");
    let row = rows.iter().find(|h| h.revision.id == main).unwrap();
    // As it was then, with its real parent.
    assert_eq!(row.path, Path::new("old"));
    assert_eq!(row.status, ChangeStatus::Modified);
    assert_eq!(row.revision.parents.len(), 1);
}

/// A former name may have been that of another file, before or after. As in Git Extensions,
/// which logs all the names, both are part of the history.
#[test]
fn another_file_under_a_former_name() {
    let mut r = Repo::new();
    change(&mut r, "old", "of another time\n", "other file");
    r.git(&["rm", "-q", "old"]);
    r.commit_all("other file gone");
    change(&mut r, "old", &text(&[]), "add");
    r.git(&["mv", "old", "new"]);
    r.commit_all("rename");
    change(&mut r, "old", "a new one\n", "reused");
    change(&mut r, "new", &text(&[(2, "two")]), "edit");
    change(&mut r, "old", "a new one, changed\n", "reused again");
    expect(
        lines(&r, "new"),
        &[
            ("reused again", &["edit"]),
            ("edit", &["reused"]),
            ("reused", &["rename"]),
            ("rename", &["add"]),
            ("add", &["other file gone"]),
            ("other file gone", &["other file"]),
            ("other file", &[]),
        ],
    );
}

#[test]
fn a_commit_dated_after_its_child_is_listed_below_it() {
    let mut r = Repo::new();
    change(&mut r, "f", &text(&[]), "base");
    r.git(&["checkout", "-q", "-b", "side"]);
    change(&mut r, "f", &text(&[(2, "side")]), "side");
    r.git(&["checkout", "-q", "main"]);
    // A clock far ahead: newer than its child and than "side".
    r.clock += 10_000;
    change(&mut r, "f", &text(&[(19, "ahead")]), "ahead");
    r.clock -= 10_000;
    change(&mut r, "f", &text(&[(19, "ahead"), (18, "child")]), "child");
    merge(&mut r, "side", "both");
    let got = lines(&r, "f");
    let at = |subject: &str| got.iter().position(|row| row.0 == subject).unwrap();
    for (subject, parents) in &got {
        for parent in parents {
            assert!(at(subject) < at(parent), "{got:?}");
        }
    }
    assert_eq!(got.len(), 5, "{got:?}");
}

#[test]
fn the_history_of_a_commit_tells_which_rows_lead_to_it() {
    let mut r = Repo::new();
    let base = change(&mut r, "f", &text(&[]), "base");
    r.git(&["checkout", "-q", "-b", "topic"]);
    let topic = change(&mut r, "f", &text(&[(2, "topic")]), "topic");
    r.git(&["checkout", "-q", "main"]);
    let main = change(&mut r, "f", &text(&[(19, "main")]), "main");
    let names = [PathBuf::from("f")];
    let head = history_of(&r.runner(), &names, "HEAD", CancelToken::new()).unwrap();
    assert!(head.contains(&base) && head.contains(&main));
    assert!(!head.contains(&topic));
    // From a commit off HEAD.
    let graph = HistoryGraph::read(&r.runner(), &names, Some(topic), CancelToken::new()).unwrap();
    assert!(graph.contains(&topic) && !graph.contains(&main));
    assert_eq!(graph.parents_among(topic, |_| true), [base]);
    let token = CancelToken::new();
    token.cancel();
    let cancelled = HistoryGraph::read(&r.runner(), &names, None, token);
    assert!(matches!(cancelled, Err(GitError::Cancelled)));
}
