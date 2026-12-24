//! Status, the dialog's diffs, whole-file and partial staging.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use gitext_git::{
    ChangeStatus, ConflictKind, FileDiff, GitError, GitRunner, LineKind, PartialMode, PatchOptions,
    StatusEntry, StatusOptions, WorkTreeStatus, build_partial_patch, reset_lines_worktree,
    reset_paths_worktree, stage_hunk, stage_lines, stage_paths, staged_diff, status, unstage_hunk,
    unstage_lines, unstage_paths, unstaged_diff,
};

use super::{Repo, git_cmd};

/// A repository whose library runner ignores the user's configuration.
pub(crate) struct Work {
    pub(crate) repo: Repo,
    pub(crate) runner: GitRunner,
}

pub(crate) fn isolated(path: &Path) -> GitRunner {
    GitRunner::new(path)
        .with_env("GIT_CONFIG_GLOBAL", "/dev/null")
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env("GIT_AUTHOR_NAME", "Ada Author")
        .with_env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .with_env("GIT_AUTHOR_DATE", "1600000000 +0000")
        .with_env("GIT_COMMITTER_NAME", "Carl Committer")
        .with_env("GIT_COMMITTER_EMAIL", "carl@example.com")
        .with_env("GIT_COMMITTER_DATE", "1600000100 +0000")
}

impl Work {
    /// An unborn `main`.
    pub(crate) fn new() -> Work {
        let repo = Repo::new();
        repo.git(&["config", "core.autocrlf", "false"]);
        repo.git(&["config", "core.safecrlf", "false"]);
        let runner = isolated(repo.path());
        Work { repo, runner }
    }

    pub(crate) fn path_of(&self, name: &str) -> PathBuf {
        self.repo.path().join(name)
    }

    pub(crate) fn write(&self, name: &str, content: &str) {
        let path = self.path_of(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub(crate) fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path_of(name)).unwrap()
    }

    pub(crate) fn add_commit(&mut self, name: &str, content: &str) {
        self.write(name, content);
        self.repo.git(&["add", "--", name]);
        self.repo.commit(&format!("add {name}"));
    }

    /// git's stdout, untrimmed.
    pub(crate) fn raw(&self, args: &[&str]) -> String {
        let out = git_cmd(self.repo.path()).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// The content of the index.
    fn index(&self, name: &str) -> String {
        self.raw(&["cat-file", "blob", &format!(":{name}")])
    }

    fn in_index(&self, name: &str) -> bool {
        !self.raw(&["ls-files", "--", name]).is_empty()
    }

    /// `git diff --cached` without the `index` lines (object ids).
    fn cached(&self) -> String {
        self.raw(&["diff", "--cached"])
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("index "))
            .collect()
    }

    fn status(&self) -> WorkTreeStatus {
        status(&self.runner, &StatusOptions::default()).unwrap()
    }

    fn entry(&self, name: &str) -> StatusEntry {
        let status = self.status();
        status
            .entry(Path::new(name))
            .unwrap_or_else(|| panic!("{name} not in {status:?}"))
            .clone()
    }

    fn unstaged(&self, name: &str) -> FileDiff {
        unstaged_diff(&self.runner, &self.entry(name), &PatchOptions::default()).unwrap()
    }

    fn staged(&self, name: &str) -> FileDiff {
        staged_diff(&self.runner, &self.entry(name), &PatchOptions::default()).unwrap()
    }

    fn stage(&self, name: &str, lines: &[&str]) {
        let diff = self.unstaged(name);
        assert!(stage_lines(&self.runner, &diff, &select(&diff, lines)).unwrap());
    }

    fn unstage(&self, name: &str, lines: &[&str]) {
        let diff = self.staged(name);
        assert!(unstage_lines(&self.runner, &diff, &select(&diff, lines)).unwrap());
    }

    fn unstage_all(&self) {
        self.repo.git(&["reset", "-q"]);
    }
}

/// The `(hunk, line)` of the changed lines written as `+text` or `-text`.
fn select(diff: &FileDiff, wanted: &[&str]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for want in wanted {
        let mut hit = None;
        for (h, hunk) in diff.files[0].hunks.iter().enumerate() {
            for (l, line) in hunk.lines.iter().enumerate() {
                let sign = match line.kind {
                    LineKind::Added => '+',
                    LineKind::Removed => '-',
                    _ => continue,
                };
                if hit.is_none() && format!("{sign}{}", line.text) == *want {
                    hit = Some((h, l));
                }
            }
        }
        found.push(hit.unwrap_or_else(|| panic!("no {want:?} in {}", diff.raw_text())));
    }
    found
}

fn numbered(n: u32) -> String {
    (1..=n).map(|i| format!("line{i:02}\n")).collect()
}

/// Two hunks: at the top one removed and two added lines, further down one of each.
fn two_hunks() -> (Work, String, String) {
    let mut w = Work::new();
    let old = numbered(30);
    w.add_commit("f", &old);
    let new = old
        .replace("line02\n", "LINE02\nextra\n")
        .replace("line28\n", "LINE28\n");
    w.write("f", &new);
    (w, old, new)
}

const HEADER: &str = "diff --git a/f b/f\n--- a/f\n+++ b/f\n";

#[test]
fn whole_file_stage_and_unstage() {
    let (w, old, new) = two_hunks();
    stage_paths(&w.runner, &["f"]).unwrap();
    assert_eq!(w.index("f"), new);
    assert_eq!(w.raw(&["diff"]), "");
    unstage_paths(&w.runner, &["f"]).unwrap();
    assert_eq!(w.index("f"), old);
    assert_eq!(w.cached(), "");
    assert_eq!(w.read("f"), new);
    // Nothing selected is nothing done, not "everything".
    let none: [&str; 0] = [];
    stage_paths(&w.runner, &["f"]).unwrap();
    unstage_paths(&w.runner, &none).unwrap();
    assert_eq!(w.index("f"), new);
}

#[test]
pub(super) fn a_hunk_stages_and_unstages_alone() {
    let (w, old, new) = two_hunks();
    let diff = w.unstaged("f");
    assert_eq!(diff.files[0].hunks.len(), 2);
    assert!(stage_hunk(&w.runner, &diff, 1).unwrap());
    let second =
        "@@ -25,6 +25,6 @@ line24\n line25\n line26\n line27\n-line28\n+LINE28\n line29\n line30\n";
    assert_eq!(w.cached(), format!("{HEADER}{second}"));
    assert_eq!(w.index("f"), old.replace("line28\n", "LINE28\n"));

    stage_hunk(&w.runner, &w.unstaged("f"), 0).unwrap();
    assert_eq!(w.index("f"), new);
    assert!(unstage_hunk(&w.runner, &w.staged("f"), 0).unwrap());
    // The later hunk sits one line higher without the first.
    assert_eq!(w.cached(), format!("{HEADER}{second}"));
    assert!(unstage_hunk(&w.runner, &w.staged("f"), 0).unwrap());
    assert_eq!(w.cached(), "");
    assert_eq!(w.read("f"), new);
    assert!(stage_hunk(&w.runner, &w.unstaged("f"), 2).is_err());
}

#[test]
pub(super) fn single_lines_and_a_mixed_selection_across_two_hunks() {
    let (w, old, new) = two_hunks();
    // One added line.
    w.stage("f", &["+extra"]);
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,5 +1,6 @@\n line01\n line02\n+extra\n line03\n line04\n line05\n")
    );
    assert_eq!(w.index("f"), old.replace("line02\n", "line02\nextra\n"));
    w.unstage("f", &["+extra"]);
    assert_eq!(w.cached(), "");

    // One removed line.
    w.stage("f", &["-line02"]);
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,5 +1,4 @@\n line01\n-line02\n line03\n line04\n line05\n")
    );
    w.unstage("f", &["-line02"]);
    assert_eq!(w.cached(), "");

    // A mix from both hunks.
    w.stage("f", &["+LINE02", "-line28"]);
    assert_eq!(
        w.index("f"),
        old.replace("line02\n", "line02\nLINE02\n")
            .replace("line28\n", "")
    );
    assert_eq!(w.read("f"), new);
    w.unstage_all();

    // Unstage the same kinds from a fully staged file.
    w.repo.git(&["add", "f"]);
    w.unstage("f", &["+extra"]);
    assert_eq!(w.index("f"), new.replace("extra\n", ""));
    w.repo.git(&["add", "f"]);
    w.unstage("f", &["-line02"]);
    assert_eq!(w.index("f"), new.replace("LINE02\n", "line02\nLINE02\n"));
    w.repo.git(&["add", "f"]);
    w.unstage("f", &["+LINE02", "+LINE28"]);
    assert_eq!(
        w.cached(),
        format!(
            "{HEADER}@@ -1,5 +1,5 @@\n line01\n-line02\n+extra\n line03\n line04\n line05\n\
             @@ -25,6 +25,5 @@ line24\n line25\n line26\n line27\n-line28\n line29\n line30\n"
        )
    );
}

#[test]
fn context_lines_and_an_empty_selection_do_nothing() {
    let (w, _, _) = two_hunks();
    let diff = w.unstaged("f");
    assert!(!stage_lines(&w.runner, &diff, &[]).unwrap());
    assert!(!stage_lines(&w.runner, &diff, &[(0, 0), (1, 0)]).unwrap());
    assert_eq!(w.cached(), "");
    assert!(stage_lines(&w.runner, &diff, &[(0, 99)]).is_err());
    assert!(stage_lines(&w.runner, &diff, &[(9, 0)]).is_err());
}

#[test]
fn untracked_file_lines_and_executable_mode() {
    let mut w = Work::new();
    w.add_commit("seed", "seed\n");
    w.write("dir/new file", "alpha\nbeta\ngamma\ndelta\n");
    let path = w.path_of("dir/new file");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(w.entry("dir/new file").untracked);
    let diff = w.unstaged("dir/new file");
    assert_eq!(diff.files[0].old_path, None);
    assert_eq!(diff.files[0].hunks[0].lines.len(), 4);

    w.stage("dir/new file", &["+beta", "+delta"]);
    assert_eq!(w.index("dir/new file"), "beta\ndelta\n");
    assert!(w.cached().contains("new file mode 100755\n"));
    let entry = w.entry("dir/new file");
    assert_eq!(entry.staged, Some(ChangeStatus::Added));
    assert_eq!(entry.unstaged, Some(ChangeStatus::Modified));

    // The rest, now as a modification.
    w.stage("dir/new file", &["+alpha"]);
    assert_eq!(w.index("dir/new file"), "alpha\nbeta\ndelta\n");

    w.unstage("dir/new file", &["+beta"]);
    assert_eq!(w.index("dir/new file"), "alpha\ndelta\n");
    // Every line: an empty new file stays staged, as in GE.
    w.unstage("dir/new file", &["+alpha", "+delta"]);
    assert_eq!(w.index("dir/new file"), "");
    assert_eq!(w.entry("dir/new file").staged, Some(ChangeStatus::Added));
    assert_eq!(w.read("dir/new file"), "alpha\nbeta\ngamma\ndelta\n");
}

#[test]
fn intent_to_add_file_lines_stage() {
    let mut w = Work::new();
    w.add_commit("seed", "seed\n");
    w.write("ita", "a\nb\n");
    w.repo.git(&["add", "-N", "ita"]);
    assert_eq!(w.entry("ita").unstaged, Some(ChangeStatus::Added));
    w.stage("ita", &["+b"]);
    assert_eq!(w.index("ita"), "b\n");
}

#[test]
fn deleted_file_lines() {
    let mut w = Work::new();
    w.add_commit("f", "one\ntwo\nthree\n");
    std::fs::remove_file(w.path_of("f")).unwrap();

    // Some lines: the file stays, with the others.
    w.stage("f", &["-two"]);
    assert_eq!(w.index("f"), "one\nthree\n");
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,3 +1,2 @@\n one\n-two\n three\n")
    );
    w.unstage_all();

    // All lines: the deletion.
    w.stage("f", &["-one", "-two", "-three"]);
    assert!(!w.in_index("f"));
    assert!(w.cached().contains("deleted file mode 100644\n"));

    // Restore some lines of the staged deletion.
    w.unstage("f", &["-two"]);
    assert_eq!(w.index("f"), "two\n");
    w.unstage_all();
    stage_paths(&w.runner, &["f"]).unwrap();
    assert!(!w.in_index("f"));
    w.unstage("f", &["-one", "-two", "-three"]);
    assert_eq!(w.cached(), "");
    assert!(!w.path_of("f").exists());

    // Whole file.
    stage_paths(&w.runner, &["f"]).unwrap();
    assert_eq!(w.entry("f").staged, Some(ChangeStatus::Deleted));
    unstage_paths(&w.runner, &["f"]).unwrap();
    assert_eq!(w.cached(), "");
}

#[test]
fn last_line_without_newline() {
    let mut w = Work::new();
    w.add_commit("f", "a\nb\n");
    // Adding the last line without a trailing newline.
    w.write("f", "a\nb\nc");
    w.stage("f", &["+c"]);
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,2 +1,3 @@\n a\n b\n+c\n\\ No newline at end of file\n")
    );
    w.unstage("f", &["+c"]);
    assert_eq!(w.cached(), "");

    // Adding it with one.
    w.write("f", "a\nb\nc\n");
    w.stage("f", &["+c"]);
    assert_eq!(w.cached(), format!("{HEADER}@@ -1,2 +1,3 @@\n a\n b\n+c\n"));
    w.unstage("f", &["+c"]);
    assert_eq!(w.cached(), "");

    // Appending after a last line that has none: it gets one, nothing is glued together.
    let mut w = Work::new();
    w.add_commit("f", "a\nb");
    w.write("f", "a\nb\nc\n");
    w.stage("f", &["+c"]);
    assert_eq!(w.index("f"), "a\nb\nc\n");
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,2 +1,3 @@\n a\n-b\n\\ No newline at end of file\n+b\n+c\n")
    );
}

#[test]
fn crlf_lines_keep_their_carriage_returns() {
    let mut w = Work::new();
    w.add_commit("f", "one\r\ntwo\r\nthree\r\n");
    w.write("f", "ONE\r\ntwo\r\nTHREE\r\n");
    w.stage("f", &["-three\r", "+THREE\r"]);
    assert_eq!(w.index("f"), "one\r\ntwo\r\nTHREE\r\n");
    assert_eq!(
        w.cached(),
        format!("{HEADER}@@ -1,3 +1,3 @@\n one\r\n two\r\n-three\r\n+THREE\r\n")
    );
    w.unstage("f", &["-three\r", "+THREE\r"]);
    assert_eq!(w.cached(), "");
}

#[test]
fn autocrlf_stages_lf() {
    let mut w = Work::new();
    w.repo.git(&["config", "core.autocrlf", "true"]);
    w.add_commit("f", "one\r\ntwo\r\n");
    w.write("f", "one\r\nTWO\r\n");
    w.stage("f", &["-two", "+TWO"]);
    assert_eq!(w.index("f"), "one\nTWO\n");
    w.write("g", "x\r\ny\r\n");
    w.stage("g", &["+y"]);
    assert_eq!(w.index("g"), "y\n");
}

/// Lines with their end; only the last may lack it.
fn split(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn join(lines: &[String]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        out.push_str(line);
        // A line without newline that is no longer last gets one.
        if i + 1 < lines.len() && !line.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// What the index must hold after the selected lines went through: in every run of changes the
/// old lines that remain come before the new lines that arrive.
fn expected(old: &str, diff: &FileDiff, selected: &[(usize, usize)], mode: PartialMode) -> String {
    let stage = mode == PartialMode::Stage;
    // The side of the diff that is the index now.
    let (old_lines, mut done) = (split(old), 0);
    let new_side = |hunk: &gitext_git::Hunk| hunk.new_start - u32::from(hunk.new_len > 0);
    let old_side = |hunk: &gitext_git::Hunk| hunk.old_start - u32::from(hunk.old_len > 0);
    let mut out: Vec<String> = Vec::new();
    for (h, hunk) in diff.files[0].hunks.iter().enumerate() {
        let start = if stage {
            old_side(hunk)
        } else {
            new_side(hunk)
        } as usize;
        out.extend(old_lines[done..start].iter().map(|s| s.to_string()));
        done = start + if stage { hunk.old_len } else { hunk.new_len } as usize;
        let text = |i: usize| {
            let no_eol = hunk
                .lines
                .get(i + 1)
                .is_some_and(|n| n.kind == LineKind::NoNewlineMarker);
            format!("{}{}", hunk.lines[i].text, if no_eol { "" } else { "\n" })
        };
        let mut arriving: Vec<String> = Vec::new();
        let mut in_adds = false;
        for (l, line) in hunk.lines.iter().enumerate() {
            let chosen = selected.contains(&(h, l));
            match line.kind {
                LineKind::Context => {
                    out.append(&mut arriving);
                    in_adds = false;
                    out.push(text(l));
                }
                LineKind::Removed => {
                    if in_adds {
                        out.append(&mut arriving);
                        in_adds = false;
                    }
                    if chosen != stage {
                        out.push(text(l));
                    }
                }
                LineKind::Added => {
                    in_adds = true;
                    if chosen == stage {
                        arriving.push(text(l));
                    }
                }
                LineKind::NoNewlineMarker => {}
            }
        }
        out.append(&mut arriving);
    }
    out.extend(
        old_lines[done.min(old_lines.len())..]
            .iter()
            .map(|s| s.to_string()),
    );
    join(&out)
}

/// Stages and unstages **every** subset of the changed lines and compares the index.
fn every_selection(old: &str, new: &str, context_lines: u32) {
    let mut w = Work::new();
    w.add_commit("f", old);
    w.write("f", new);
    let options = PatchOptions {
        context_lines,
        ..PatchOptions::default()
    };
    for mode in [PartialMode::Stage, PartialMode::Unstage] {
        if mode == PartialMode::Unstage {
            w.repo.git(&["add", "f"]);
        }
        let entry = w.entry("f");
        let diff = match mode {
            PartialMode::Stage => unstaged_diff(&w.runner, &entry, &options).unwrap(),
            PartialMode::Unstage => staged_diff(&w.runner, &entry, &options).unwrap(),
        };
        let changed: Vec<(usize, usize)> = diff.files[0]
            .hunks
            .iter()
            .enumerate()
            .flat_map(|(h, hunk)| {
                hunk.lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| matches!(l.kind, LineKind::Added | LineKind::Removed))
                    .map(move |(l, _)| (h, l))
            })
            .collect();
        assert!(changed.len() <= 8, "too many lines: {}", changed.len());
        for bits in 1..1u32 << changed.len() {
            let selected: Vec<_> = changed
                .iter()
                .enumerate()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, &line)| line)
                .collect();
            let (before, result) = match mode {
                PartialMode::Stage => {
                    w.repo.git(&["reset", "-q"]);
                    (old, stage_lines(&w.runner, &diff, &selected))
                }
                PartialMode::Unstage => {
                    w.repo.git(&["add", "f"]);
                    (new, unstage_lines(&w.runner, &diff, &selected))
                }
            };
            let patch = build_partial_patch(&diff.raw, &selected, mode)
                .unwrap()
                .unwrap();
            let patch = String::from_utf8_lossy(&patch).into_owned();
            let what = format!("{mode:?} {old:?} -> {new:?}, {selected:?}\n{patch}");
            assert!(result.unwrap_or_else(|e| panic!("{e}: {what}")), "{what}");
            assert_eq!(
                w.index("f"),
                expected(before, &diff, &selected, mode),
                "{what}"
            );
        }
    }
}

#[test]
fn every_selection_at_the_end_of_a_file() {
    for (old, new) in [
        ("a\nb", "a\nB"),
        ("a\nb", "a\nB\n"),
        ("a\nb\n", "a\nB"),
        ("a\nb", "a\nb\n"),
        ("a\nb\n", "a\nb"),
        ("a\nb", "a\nb\nc"),
        ("a\nb", "a\nb\nc\n"),
        ("a\nb\n", "a\nb\nc\nd"),
        ("a\nb\nc", "a\n"),
        ("a\nb\nc", "x\ny\nc"),
        ("a\nb", "x\ny\nz"),
        ("a\r\nb", "a\r\nB\r\n"),
    ] {
        every_selection(old, new, 3);
    }
}

#[test]
fn every_selection_with_gaps_repeated_blocks_and_no_context() {
    every_selection("a\nb\nc\n", "a\n1\n2\n3\nc\n", 3);
    every_selection("x\ny\nz\n", "1\n2\n3\n", 3);
    // Equal blocks: a hunk must land on its own one.
    let block = "{\n  a\n  b\n  c\n  d\n  e\n  f\n  g\n}\n";
    let old = block.repeat(4);
    let mut lines: Vec<&str> = split(&old);
    lines.insert(4, "  new one\n");
    lines.insert(5, "  new two\n");
    lines.insert(24, "  new one\n");
    lines.remove(33);
    let new = lines.concat();
    for context in [3, 0] {
        every_selection(&old, &new, context);
    }
    every_selection("a\nb\nc\nd\ne\n", "b\nc\nX\nd\ne\nf\n", 0);
}

#[test]
fn unstaging_lines_of_a_renamed_file_keeps_the_rename() {
    let mut w = Work::new();
    let old = numbered(10);
    w.add_commit("old name", &old);
    w.repo.git(&["mv", "old name", "new name"]);
    let new = old
        .replace("line02\n", "LINE02\n")
        .replace("line09\n", "LINE09\n");
    w.write("new name", &new);
    w.repo.git(&["add", "new name"]);
    let entry = w.entry("new name");
    assert!(matches!(entry.staged, Some(ChangeStatus::Renamed { .. })));
    assert_eq!(entry.orig_path.as_deref(), Some(Path::new("old name")));
    assert!(w.staged("new name").files[0].similarity.is_some());

    w.unstage("new name", &["-line02", "+LINE02"]);
    assert_eq!(w.index("new name"), old.replace("line09\n", "LINE09\n"));
    assert!(!w.in_index("old name"));

    // Both paths unstage the rename.
    unstage_paths(&w.runner, &w.entry("new name").paths().collect::<Vec<_>>()).unwrap();
    assert_eq!(w.cached(), "");
}

#[test]
fn quoted_names_and_mode_changes() {
    let mut w = Work::new();
    let name = "q\"uote\ttab é";
    w.add_commit(name, "a\nb\n");
    w.write(name, "A\nb\n");
    w.stage(name, &["+A"]);
    assert_eq!(w.index(name), "a\nA\nb\n");
    w.unstage(name, &["+A"]);
    assert_eq!(w.cached(), "");

    w.repo.git(&["mv", name, "r \"x"]);
    w.write("r \"x", "a\nb\nc\n");
    w.repo.git(&["add", "r \"x"]);
    w.unstage("r \"x", &["+c"]);
    assert_eq!(w.index("r \"x"), "a\nb\n");
}

#[test]
fn binary_and_type_change_are_whole_files_only() {
    let mut w = Work::new();
    w.add_commit("bin", "a\0b");
    w.add_commit("link", "text\n");
    w.write("bin", "a\0c");
    std::fs::remove_file(w.path_of("link")).unwrap();
    std::os::unix::fs::symlink("bin", w.path_of("link")).unwrap();
    for name in ["bin", "link"] {
        let diff = w.unstaged(name);
        let error = stage_lines(&w.runner, &diff, &[(0, 0)]).unwrap_err();
        assert!(matches!(error, GitError::Io(_)), "{error}");
    }
    stage_paths(&w.runner, &["bin", "link"]).unwrap();
    assert_eq!(w.entry("link").staged, Some(ChangeStatus::TypeChange));
    assert_eq!(w.raw(&["diff"]), "");

    // An untracked symlink is shown as its target.
    std::os::unix::fs::symlink("missing", w.path_of("dangling")).unwrap();
    let diff = w.unstaged("dangling");
    assert_eq!(diff.files[0].new_mode, Some(0o120000));
    assert_eq!(diff.files[0].hunks[0].lines[0].text, "missing");
}

#[test]
pub(super) fn status_of_a_real_work_tree() {
    let mut w = Work::new();
    let unborn = w.status();
    assert_eq!(unborn.branch.oid, None);
    assert_eq!(unborn.branch.head.as_deref(), Some("main"));
    for name in ["modified", "gone", "removed", "both"] {
        w.add_commit(name, &numbered(5));
    }
    w.add_commit("from", "rename me\nplease\n");
    w.add_commit(".gitignore", "*.log\n");
    w.write("modified", "x\n");
    std::fs::remove_file(w.path_of("gone")).unwrap();
    w.repo.git(&["rm", "-q", "removed"]);
    w.repo.git(&["mv", "from", "to"]);
    w.write("both", "one\n");
    w.repo.git(&["add", "both"]);
    w.write("both", "two\n");
    w.write("added", "new\n");
    w.repo.git(&["add", "added"]);
    w.write("dir/ünter sub/x", "x\n");
    w.write("a.log", "ignored\n");

    let s = w.status();
    assert_eq!(s.branch.oid, Some(w.repo.head()));
    let list = |files: Vec<&StatusEntry>| -> Vec<(String, ChangeStatus)> {
        files
            .iter()
            .map(|e| {
                let status = e.staged.or(e.unstaged).unwrap();
                (e.path.display().to_string(), status)
            })
            .collect()
    };
    use ChangeStatus::{Added, Deleted, Modified};
    let owned = |v: &[(&str, ChangeStatus)]| -> Vec<(String, ChangeStatus)> {
        v.iter().map(|(p, s)| (p.to_string(), *s)).collect()
    };
    assert_eq!(
        list(s.staged_files().collect()),
        owned(&[
            ("added", Added),
            ("both", Modified),
            ("removed", Deleted),
            ("to", ChangeStatus::Renamed { score: 100 }),
        ])
    );
    let unstaged: Vec<_> = s
        .unstaged_files()
        .map(|e| {
            (
                e.path.display().to_string(),
                e.unstaged.unwrap(),
                e.untracked,
            )
        })
        .collect();
    assert_eq!(
        unstaged,
        [
            ("both".to_owned(), Modified, false),
            ("gone".to_owned(), Deleted, false),
            ("modified".to_owned(), Modified, false),
            ("dir/ünter sub/x".to_owned(), Added, true),
        ]
    );
    let ignored = status(
        &w.runner,
        &StatusOptions {
            untracked: true,
            ignored: true,
        },
    )
    .unwrap();
    assert!(ignored.entry(Path::new("a.log")).unwrap().ignored);
    let tracked = status(
        &w.runner,
        &StatusOptions {
            untracked: false,
            ignored: false,
        },
    )
    .unwrap();
    assert!(tracked.entries.iter().all(|e| !e.untracked));
    // The staged diff of a rename pairs both names.
    let diff = w.staged("to");
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].similarity, Some(100));
}

#[test]
pub(super) fn unborn_branch_stage_and_unstage() {
    let w = Work::new();
    w.write("a", "1\n2\n");
    w.write("sub/b", "b\n");
    stage_paths(&w.runner, &["a", "sub/b"]).unwrap();
    assert_eq!(w.status().staged_files().count(), 2);
    assert_eq!(w.staged("a").files[0].hunks[0].lines.len(), 2);
    w.unstage("a", &["+1"]);
    assert_eq!(w.index("a"), "2\n");
    // Index, HEAD (none) and work tree all differ now.
    unstage_paths(&w.runner, &["a", "sub/b"]).unwrap();
    assert_eq!(w.status().staged_files().count(), 0);
    assert_eq!(w.status().unstaged_files().count(), 2);
    assert_eq!(w.read("a"), "1\n2\n");
}

#[test]
fn odd_path_names_are_literal() {
    let mut w = Work::new();
    w.add_commit("seed", "seed\n");
    let names: [&OsStr; 6] = [
        OsStr::new("*"),
        OsStr::new("-x"),
        OsStr::new(":(top)"),
        OsStr::new("new\nline"),
        OsStr::new("\"quoted\""),
        OsStr::from_bytes(b"latin1-\xe9"),
    ];
    for name in names {
        std::fs::write(w.repo.path().join(name), "x\n").unwrap();
    }
    w.write("other", "keep\n");
    stage_paths(&w.runner, &names).unwrap();
    assert_eq!(w.status().staged_files().count(), 6);
    assert!(w.entry("other").untracked);
    for name in names {
        let entry = w.status().entry(Path::new(name)).unwrap().clone();
        let diff = staged_diff(&w.runner, &entry, &PatchOptions::default()).unwrap();
        assert!(unstage_lines(&w.runner, &diff, &[(0, 0)]).unwrap());
    }
    unstage_paths(&w.runner, &names).unwrap();
    assert_eq!(w.status().staged_files().count(), 0);
    assert_eq!(w.status().unstaged_files().count(), 7);
    let report = reset_paths_worktree(&w.runner, &names, true).unwrap();
    assert_eq!(report.deleted.len(), 6);
    assert!(w.path_of("other").exists() && w.path_of("seed").exists());
}

#[test]
fn discarding_work_tree_changes() {
    let mut w = Work::new();
    w.add_commit("modified", "1\n");
    w.add_commit("deleted", "2\n");
    w.add_commit("staged", "3\n");
    w.add_commit("clean", "4\n");
    w.write("modified", "changed\n");
    std::fs::remove_file(w.path_of("deleted")).unwrap();
    w.write("staged", "index\n");
    w.repo.git(&["add", "staged"]);
    w.write("staged", "tree\n");
    w.write("untracked", "u\n");
    w.write("ita", "i\n");
    w.repo.git(&["add", "-N", "ita"]);
    w.write("nested/f", "n\n");
    w.repo.git(&["init", "-q", "nested"]);
    assert_eq!(
        w.unstaged("nested/"),
        FileDiff::default(),
        "a nested repository has no patch"
    );
    let all = [
        "modified",
        "deleted",
        "staged",
        "clean",
        "untracked",
        "ita",
        "nested/",
    ];

    let report = reset_paths_worktree(&w.runner, &all, false).unwrap();
    let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    assert_eq!(report.restored, paths(&["modified", "deleted", "staged"]));
    assert_eq!(report.deleted, paths(&[]));
    assert_eq!(report.skipped, paths(&["untracked", "ita", "nested/"]));
    assert_eq!(w.read("modified"), "1\n");
    assert_eq!(w.read("deleted"), "2\n");
    assert_eq!(w.read("staged"), "index\n");
    assert_eq!(w.index("staged"), "index\n");
    assert_eq!(w.read("ita"), "i\n", "not truncated");

    let report = reset_paths_worktree(&w.runner, &all, true).unwrap();
    assert_eq!(report.deleted, paths(&["untracked", "ita"]));
    assert_eq!(report.skipped, paths(&["nested/"]));
    assert!(!w.path_of("untracked").exists() && !w.path_of("ita").exists());
    assert!(!w.in_index("ita"));
    assert!(w.path_of("nested/f").exists());
}

#[test]
fn discarding_never_removes_what_was_not_selected() {
    let mut w = Work::new();
    w.add_commit("f", "1\n");
    w.add_commit("d/g", "2\n");
    std::fs::remove_file(w.path_of("f")).unwrap();
    w.write("f/keep", "mine\n");
    std::fs::remove_dir_all(w.path_of("d")).unwrap();
    w.write("d", "also mine\n");

    let report = reset_paths_worktree(&w.runner, &["f", "d/g"], true).unwrap();
    assert_eq!(report.restored, Vec::<PathBuf>::new());
    assert_eq!(report.skipped, [PathBuf::from("f"), PathBuf::from("d/g")]);
    assert_eq!(w.read("f/keep"), "mine\n");
    assert_eq!(w.read("d"), "also mine\n");

    // Selecting what is in the way clears it.
    let report = reset_paths_worktree(&w.runner, &["f", "d/g", "d", "f/keep"], true).unwrap();
    assert_eq!(report.restored, [PathBuf::from("f"), PathBuf::from("d/g")]);
    assert_eq!((w.read("f"), w.read("d/g")), ("1\n".into(), "2\n".into()));
}

#[test]
fn discarding_an_intent_to_add_rename() {
    let mut w = Work::new();
    w.add_commit("a", "1\n2\n3\n");
    std::fs::rename(w.path_of("a"), w.path_of("b")).unwrap();
    w.repo.git(&["add", "-N", "b"]);
    let entry = w.entry("b");
    assert!(matches!(entry.unstaged, Some(ChangeStatus::Renamed { .. })));
    let report = reset_paths_worktree(&w.runner, &["b"], false).unwrap();
    assert_eq!(report.skipped, [PathBuf::from("b")]);
    let report = reset_paths_worktree(&w.runner, &["b"], true).unwrap();
    assert_eq!(report.restored, [PathBuf::from("a")]);
    assert_eq!(report.deleted, [PathBuf::from("b")]);
    assert_eq!(w.status().entries, []);
}

#[test]
pub(super) fn conflicts_show_and_stage_as_resolved() {
    let mut w = Work::new();
    w.add_commit("f", "base\n");
    w.repo.git(&["checkout", "-q", "-b", "side"]);
    w.add_commit("f", "theirs\n");
    w.repo.git(&["checkout", "-q", "main"]);
    w.add_commit("f", "ours\n");
    let merge = git_cmd(w.repo.path())
        .args(["merge", "side"])
        .output()
        .unwrap();
    assert!(!merge.status.success());

    let s = w.status();
    assert!(s.has_conflicts());
    let entry = w.entry("f");
    let conflict = entry.conflict.unwrap();
    assert_eq!(conflict.kind, ConflictKind::BothModified);
    assert!(conflict.base.id.is_some() && conflict.ours.id != conflict.theirs.id);
    assert_eq!(
        (entry.staged, entry.unstaged),
        (None, Some(ChangeStatus::Unmerged))
    );
    let diff = w.unstaged("f");
    assert!(diff.files[0].is_combined);
    assert!(stage_lines(&w.runner, &diff, &[]).is_err());
    let report = reset_paths_worktree(&w.runner, &["f"], true).unwrap();
    assert_eq!(report.skipped, [PathBuf::from("f")]);

    w.write("f", "resolved\n");
    stage_paths(&w.runner, &["f"]).unwrap();
    assert!(!w.status().has_conflicts());
    assert_eq!(w.index("f"), "resolved\n");
}

#[test]
pub(super) fn submodule_state_and_staging() {
    let mut lib = Work::new();
    lib.add_commit("code", "v1\n");
    let mut w = Work::new();
    w.add_commit("seed", "seed\n");
    w.repo.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        lib.repo.path().to_str().unwrap(),
        "sub",
    ]);
    w.repo.commit("add submodule");
    w.write("sub/code", "dirty\n");
    w.write("sub/untracked", "u\n");
    let entry = w.entry("sub");
    let state = entry.submodule.unwrap();
    assert!(state.modified && state.untracked && !state.commit_changed);
    let diff = w.unstaged("sub");
    assert!(diff.files[0].is_submodule());
    assert!(stage_lines(&w.runner, &diff, &[(0, 0)]).is_err());

    super::git_in(&w.path_of("sub"), &["commit", "-qam", "v2"]);
    assert!(w.entry("sub").submodule.unwrap().commit_changed);
    stage_paths(&w.runner, &["sub"]).unwrap();
    assert_eq!(w.entry("sub").staged, Some(ChangeStatus::Modified));
    unstage_paths(&w.runner, &["sub"]).unwrap();
    assert_eq!(w.entry("sub").staged, None);
}

#[test]
fn runner_feeds_stdin() {
    let w = Work::new();
    let input = "line\n".repeat(1 << 20);
    let out = w
        .runner
        .run_ok_with_input(["stripspace"], input.as_bytes())
        .unwrap();
    assert_eq!(out.stdout.len(), input.len(), "no pipe deadlock");
    // git that fails without reading its input reports its own error.
    let error = w
        .runner
        .run_ok_with_input(["no-such-command"], input.as_bytes())
        .unwrap_err();
    assert!(matches!(error, GitError::Failed { .. }), "{error}");
}

// The staging cases of GE's `LinuxLineStagingTests`
// (tests/app/UnitTests/GitUI.Avalonia.Tests); its two "reset selected lines in the work tree"
// cases have no counterpart yet.

/// `Selected_lines_of_a_modified_file_should_stage_unstage_and_reset_in_the_real_repository`
#[test]
fn ge_selected_lines_of_a_modified_file() {
    let mut w = Work::new();
    w.add_commit("lines.txt", "one\ntwo\nthree\nfour\n");
    w.write("lines.txt", "ONE\ntwo\nTHREE\nfour\n");
    w.stage("lines.txt", &["-one", "+ONE"]);
    assert_eq!(w.index("lines.txt"), "ONE\ntwo\nthree\nfour\n");
    assert_eq!(w.read("lines.txt"), "ONE\ntwo\nTHREE\nfour\n");
    w.unstage("lines.txt", &["-one", "+ONE"]);
    assert_eq!(w.cached(), "");
    assert_eq!(w.read("lines.txt"), "ONE\ntwo\nTHREE\nfour\n");
}

/// `A_whole_hunk_should_stage_and_unstage_without_touching_the_other_hunks`
#[test]
fn ge_a_whole_hunk() {
    let (w, _, new) = two_hunks();
    w.stage("f", &["-line02", "+LINE02", "+extra"]);
    let cached = w.cached();
    assert_eq!(cached.matches("\n@@").count(), 1, "{cached}");
    w.unstage("f", &["-line02", "+LINE02", "+extra"]);
    assert_eq!(w.cached(), "");
    assert_eq!(w.read("f"), new);
}

/// `A_subset_of_the_lines_of_a_new_untracked_file_should_be_staged`
#[test]
fn ge_subset_of_a_new_untracked_file() {
    let mut w = Work::new();
    w.add_commit("existing.txt", "seed\n");
    w.write("fresh.txt", "alpha\nbeta\ngamma\ndelta\n");
    w.stage("fresh.txt", &["+beta", "+gamma"]);
    assert_eq!(w.index("fresh.txt"), "beta\ngamma\n");
    assert!(
        w.raw(&["status", "--porcelain", "--", "fresh.txt"])
            .starts_with("AM fresh.txt")
    );
    w.unstage("fresh.txt", &["+beta"]);
    assert_eq!(w.index("fresh.txt"), "gamma\n");
    assert_eq!(w.read("fresh.txt"), "alpha\nbeta\ngamma\ndelta\n");
}

/// `The_last_line_of_a_file_without_a_trailing_newline_should_stage_and_unstage`
#[test]
fn ge_last_line_without_a_trailing_newline() {
    let mut w = Work::new();
    w.add_commit("nonl.txt", "a\nb\nc");
    w.write("nonl.txt", "a\nb\nC");
    w.stage("nonl.txt", &["-c", "+C"]);
    assert!(w.cached().contains("\\ No newline at end of file"));
    assert_eq!(w.index("nonl.txt"), "a\nb\nC");
    assert_eq!(w.raw(&["diff"]), "");
    w.unstage("nonl.txt", &["-c", "+C"]);
    assert_eq!(w.cached(), "");
    assert_eq!(w.index("nonl.txt"), "a\nb\nc");
    assert_eq!(w.read("nonl.txt"), "a\nb\nC");
}

/// `Appending_lines_ending_without_newline_should_stage_only_the_selected_line_with_its_newline`
#[test]
fn ge_appending_lines_ending_without_newline() {
    let mut w = Work::new();
    w.add_commit("append.txt", "a\nb\n");
    w.write("append.txt", "a\nb\nc\nd");
    w.stage("append.txt", &["+c"]);
    assert_eq!(w.index("append.txt"), "a\nb\nc\n");
    assert_eq!(w.read("append.txt"), "a\nb\nc\nd");
}

/// Resets **every** subset of the changed lines in the work tree and compares the file; the
/// index, here with other staged changes, must not move.
fn every_reset(old: &str, new: &str, context_lines: u32) {
    let mut w = Work::new();
    w.add_commit("f", "committed\n");
    w.write("f", old);
    w.repo.git(&["add", "f"]);
    let options = PatchOptions {
        context_lines,
        ..PatchOptions::default()
    };
    w.write("f", new);
    let diff = unstaged_diff(&w.runner, &w.entry("f"), &options).unwrap();
    let changed: Vec<(usize, usize)> = diff.files[0]
        .hunks
        .iter()
        .enumerate()
        .flat_map(|(h, hunk)| {
            hunk.lines
                .iter()
                .enumerate()
                .filter(|(_, l)| matches!(l.kind, LineKind::Added | LineKind::Removed))
                .map(move |(l, _)| (h, l))
        })
        .collect();
    assert!(changed.len() <= 8, "too many lines: {}", changed.len());
    for bits in 1..1u32 << changed.len() {
        let selected: Vec<_> = changed
            .iter()
            .enumerate()
            .filter(|(i, _)| bits & (1 << i) != 0)
            .map(|(_, &line)| line)
            .collect();
        w.write("f", new);
        let what = format!("{old:?} -> {new:?}, {selected:?}");
        let done = reset_lines_worktree(&w.runner, &diff, &selected);
        assert!(done.unwrap_or_else(|e| panic!("{e}: {what}")), "{what}");
        assert_eq!(
            w.read("f"),
            expected(new, &diff, &selected, PartialMode::Unstage),
            "{what}"
        );
        assert_eq!(w.index("f"), old, "{what}");
    }
}

#[test]
fn every_reset_of_selected_lines_in_the_work_tree() {
    for (old, new) in [
        ("a\nb", "a\nB"),
        ("a\nb\n", "a\nB"),
        ("a\nb", "a\nb\nc\n"),
        ("a\nb\nc", "x\ny\nc"),
        ("a\r\nb", "a\r\nB\r\n"),
        ("x\ny\nz\n", "1\n2\n3\n"),
    ] {
        every_reset(old, new, 3);
    }
    every_reset("a\nb\nc\nd\ne\n", "b\nc\nX\nd\ne\nf\n", 0);
}

#[test]
fn reset_selected_lines_of_new_and_deleted_files() {
    let mut w = Work::new();
    w.add_commit("gone", "a\nb\nc\n");
    std::fs::remove_file(w.path_of("gone")).unwrap();
    let diff = w.unstaged("gone");
    assert!(reset_lines_worktree(&w.runner, &diff, &select(&diff, &["-b"])).unwrap());
    assert_eq!(w.read("gone"), "b\n");
    assert_eq!(w.index("gone"), "a\nb\nc\n");

    w.write("new", "1\n2\n3\n");
    let diff = w.unstaged("new");
    assert!(reset_lines_worktree(&w.runner, &diff, &select(&diff, &["+2"])).unwrap());
    assert_eq!(w.read("new"), "1\n3\n");
    assert!(!w.in_index("new"));

    // Nothing selected does nothing; a diff that no longer fits changes nothing.
    assert!(!reset_lines_worktree(&w.runner, &diff, &[]).unwrap());
    w.write("new", "other\n");
    let selected = select(&diff, &["+1"]);
    assert!(reset_lines_worktree(&w.runner, &diff, &selected).is_err());
    assert_eq!(w.read("new"), "other\n");
}

/// `InvalidInput`: the request was refused, git was not asked.
fn refused<T: std::fmt::Debug>(result: Result<T, GitError>) {
    match result {
        Err(GitError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{e}"),
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn symlinks_are_whole_files_only() {
    use std::os::unix::fs::symlink;

    let mut w = Work::new();
    w.add_commit("seed", "s\n");
    let link = w.path_of("l");
    let retarget = |target: &str| {
        let _ = std::fs::remove_file(&link);
        symlink(target, &link).unwrap();
    };
    retarget("target-a");
    w.repo.git(&["add", "l"]);
    w.repo.commit("link");
    retarget("target-b");

    let diff = w.unstaged("l");
    let added = select(&diff, &["+target-b"]);
    refused(build_partial_patch(&diff.raw, &added, PartialMode::Stage));
    refused(stage_lines(&w.runner, &diff, &added));
    refused(stage_hunk(&w.runner, &diff, 0));
    refused(reset_lines_worktree(&w.runner, &diff, &added));
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("target-b"));
    assert_eq!(w.index("l"), "target-a");

    stage_paths(&w.runner, &["l"]).unwrap();
    let diff = w.staged("l");
    refused(unstage_lines(
        &w.runner,
        &diff,
        &select(&diff, &["+target-b"]),
    ));
    assert_eq!(w.index("l"), "target-b");

    // A new link: only the added side has the mode.
    symlink("seed", w.path_of("new")).unwrap();
    let diff = w.unstaged("new");
    refused(stage_lines(&w.runner, &diff, &[(0, 0)]));
    assert!(!w.in_index("new"));
}

#[test]
fn unstaging_lines_of_a_staged_copy_keeps_the_copy() {
    let mut w = Work::new();
    w.repo.git(&["config", "diff.renames", "copies"]);
    let old = numbered(10);
    w.add_commit("src", &old);
    let changed = old
        .replace("line02\n", "LINE02\n")
        .replace("line09\n", "LINE09\n");
    w.write("copy", &changed);
    // git looks for copies of changed files only.
    let source = format!("{old}more\n");
    w.write("src", &source);
    w.repo.git(&["add", "-A"]);
    let entry = w.entry("copy");
    assert!(matches!(entry.staged, Some(ChangeStatus::Copied { .. })));
    assert!(w.staged("copy").files[0].is_copy);

    w.unstage("copy", &["-line02", "+LINE02"]);
    assert_eq!(w.index("copy"), old.replace("line09\n", "LINE09\n"));
    assert_eq!(w.index("src"), source);
}

#[test]
fn resetting_lines_keeps_a_changed_mode() {
    let mut w = Work::new();
    w.add_commit("f", "a\nb\n");
    w.write("f", "a\nB\nc\n");
    std::fs::set_permissions(w.path_of("f"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let executable = |w: &Work| {
        let mode = std::fs::metadata(w.path_of("f")).unwrap().permissions();
        mode.mode() & 0o111 != 0
    };

    let diff = w.unstaged("f");
    assert!(diff.files[0].mode_changed());
    assert!(reset_lines_worktree(&w.runner, &diff, &select(&diff, &["+c"])).unwrap());
    assert_eq!(w.read("f"), "a\nB\n");
    assert!(executable(&w));

    // Staging lines still takes the mode along, as GE does.
    w.stage("f", &["+B"]);
    assert!(w.raw(&["ls-files", "-s", "f"]).starts_with("100755 "));
}
