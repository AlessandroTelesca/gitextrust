//! The plugins that look through a repository (large files, statistics, impact graph, release
//! notes) and Gource, with their numbers checked against plain git.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::{Desktop, Host, Launch};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

const LARGE: &str = "Find large files";
const STATISTICS: &str = "Statistics";
const IMPACT: &str = "Impact Graph";
const NOTES: &str = "Release Notes Generator";
const GOURCE: &str = "Gource";
const MIB: usize = 1 << 20;

fn pick(h: &mut Harness<'_, GitExtApp>, item: &str) {
    click(h, Role::Button, "Plugins");
    click(h, Role::MenuItem, item);
}

/// Bytes that do not compress away.
fn noise(length: usize, mut seed: u64) -> Vec<u8> {
    let mut all = Vec::with_capacity(length);
    while all.len() < length {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        all.extend_from_slice(&seed.to_le_bytes());
    }
    all.truncate(length);
    all
}

const APP_1: &str =
    "// The application.\nclass App\n{\n\n    /* a block\n       comment */\n    int x;\n}\n";
const APP_2: &str = "// The application.\nclass App\n{\n\n    /* a block\n       comment */\n    int x;\n    int y;\n    int z;\n}\n";
const TEST: &str = "class AppTest\n{\n    // checks\n}\n";
const DESIGNER: &str = "class Form\n{\n\n}\n";
const TOOL: &str = "# tool\nimport os\n\nprint(os)\n";

/// Two authors, two weeks, a merged branch and one that is not merged; large files that come
/// and go, one of them under two names, one with a name a shell would read.
fn make_repo(name: &str) -> PathBuf {
    // One level down: the backup of the copied commands lands beside it.
    let dir = temp_dir(name).join("repo");
    std::fs::create_dir(&dir).unwrap();
    let day = |d: u32| format!("2026-01-{d:02} 12:00:00 +0000");
    let write = |file: &str, content: &[u8]| {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    };
    let commit = |d: u32, author: &str, message: &str| {
        git(&dir, &day(d), &["add", "-A"]);
        let author = format!("--author={author} <{}@example.com>", author.to_lowercase());
        git(&dir, &day(d), &["commit", "-q", &author, "-m", message]);
    };
    git(&dir, &day(5), &["init", "-q", "-b", "main"]);
    write("src/app.cs", APP_1.as_bytes());
    write("tool.py", TOOL.as_bytes());
    write("lib/ignored.cs", b"not counted\n");
    write("readme.md", b"# no code\n");
    write("src/big.bin", &noise(2 * MIB, 1));
    write("odd/it's [1] $x.bin", &noise(MIB + 7, 2));
    write("odd/it's 1 $x.bin", b"small\n");
    commit(5, "Ann", "First <commit> & \"more\"");
    git(&dir, &day(5), &["branch", "side"]);
    write("tests/a_test.cs", TEST.as_bytes());
    write("src/Form.Designer.cs", DESIGNER.as_bytes());
    write("copy/big.bin", &noise(2 * MIB, 1));
    commit(7, "Bob", "Second");
    git(&dir, &day(7), &["tag", "-a", "v1", "-m", "one"]);
    std::fs::remove_file(dir.join("src/big.bin")).unwrap();
    write("src/app.cs", APP_2.as_bytes());
    commit(13, "Ann", "Third\n\nWith a body.");
    git(&dir, &day(13), &["checkout", "-q", "-b", "topic"]);
    write("topic.bin", &noise(3 * MIB / 2, 3));
    commit(14, "Bob", "Topic work");
    git(&dir, &day(14), &["checkout", "-q", "main"]);
    std::fs::remove_file(dir.join("copy/big.bin")).unwrap();
    commit(14, "Ann", "Drop the copy");
    let merge = ["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"];
    git(&dir, &day(15), &merge);
    std::fs::remove_file(dir.join("topic.bin")).unwrap();
    commit(15, "Ann", "Drop the topic file");
    git(&dir, &day(15), &["checkout", "-q", "side"]);
    write("side/huge.bin", &noise(3 * MIB, 4));
    commit(16, "Bob", "Only on the side");
    git(&dir, &day(16), &["checkout", "-q", "main"]);
    dir
}

/// The large files of HEAD's history as GE finds them: the tree of every commit. By id: the
/// number of commits that hold it, and the newest date of those.
fn large_by_trees(dir: &Path, min: usize) -> BTreeMap<String, (usize, i64)> {
    let mut found: BTreeMap<String, (BTreeSet<String>, i64)> = BTreeMap::new();
    for commit in run(dir, &["rev-list", "HEAD"]).lines() {
        let date: i64 = run(dir, &["show", "-s", "--format=%ct", commit])
            .parse()
            .unwrap();
        for entry in run(dir, &["ls-tree", "-r", "-l", commit]).lines() {
            let fields: Vec<&str> = entry.split_whitespace().take(4).collect();
            if fields[1] == "blob" && fields[3].parse::<usize>().unwrap() >= min {
                let file = found.entry(fields[2].to_owned()).or_default();
                file.0.insert(commit.to_owned());
                file.1 = file.1.max(date);
            }
        }
    }
    found
        .into_iter()
        .map(|(id, (commits, date))| (id, (commits.len(), date)))
        .collect()
}

/// The texts of the table row that shows `path`, from the left.
fn table_row(h: &Harness<'_, GitExtApp>, path: &str) -> Vec<String> {
    let y = h.get_by_role_and_label(Role::Label, path).rect().center().y;
    let mut cells: Vec<(f32, String)> = h
        .query_all_by_role(Role::Label)
        .filter(|n| (n.rect().center().y - y).abs() < 4.0)
        .filter_map(|n| {
            let node = n.accesskit_node();
            let text = node.label().or_else(|| node.value())?;
            Some((n.rect().left(), text))
        })
        .collect();
    cells.sort_by(|a, b| a.0.total_cmp(&b.0));
    cells.into_iter().map(|(_, text)| text).collect()
}

/// Click `label` and return what that put on the clipboard.
fn copy(h: &mut Harness<'_, GitExtApp>, label: &str) -> String {
    wait_for_label(h, Role::Button, label);
    h.get_by_role_and_label(Role::Button, label).click();
    // The clipboard command is in the output of the frame that sees the click.
    h.step();
    h.output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("something copied")
}

fn idle(h: &mut Harness<'_, GitExtApp>, what: &str) {
    wait_until(h, what, |app| {
        !app.is_plugin_busy() && !app.is_plugin_counting()
    });
}

fn shell_out(dir: &Path, script: &str) -> String {
    let out = Command::new("sh")
        .args(["-c", script])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Run a copied script in a shell, as a user would paste it.
fn shell(script: &str) -> (bool, String) {
    let out = Command::new("sh")
        .args(["-c", script])
        .env("FILTER_BRANCH_SQUELCH_WARNING", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_COMMITTER_NAME", "Ada")
        .env("GIT_COMMITTER_EMAIL", "ada@example.com")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    (out.status.success(), text)
}

fn large_window(dir: &Path) -> Harness<'static, GitExtApp> {
    let mut h = open_app(dir);
    pick(&mut h, LARGE);
    wait_for_label(&mut h, Role::Button, "Copy command");
    idle(&mut h, "the scan");
    h.run();
    h
}

#[test]
fn large_files_are_those_of_every_tree_and_the_copied_command_removes_them() {
    let dir = make_repo("plugin-large");
    let expected = large_by_trees(&dir, MIB);
    assert_eq!(expected.len(), 3, "{expected:?}");
    let mut h = large_window(&dir);
    wait_for_label(&mut h, Role::Label, "3 large files found.");
    // The row of each: id, newest path, size, size on disk, commits, date.
    for (path, size) in [
        ("copy/big.bin", "2.00 Mb"),
        ("odd/it's [1] $x.bin", "1.00 Mb"),
        ("topic.bin", "1.50 Mb"),
    ] {
        let id = run(&dir, &["log", "--all", "--format=%H", "-1", "--", path]);
        assert!(!id.is_empty());
        let cells = table_row(&h, path);
        let (full, (commits, date)) = expected
            .iter()
            .find(|(id, _)| id.starts_with(&cells[0]))
            .unwrap_or_else(|| panic!("{cells:?}"));
        let disk = shell_out(
            &dir,
            &format!("echo {full} | git cat-file --batch-check='%(objectsize:disk)'"),
        );
        let disk: f64 = disk.trim().parse().unwrap();
        assert_eq!(cells[1], path);
        assert_eq!(cells[2], size, "{full}");
        assert_eq!(cells[3], format!("{:.2} Mb", disk / MIB as f64), "{path}");
        assert_eq!(cells[4], commits.to_string(), "{path}");
        let shown = gitext_app::fmt::full_date(*date);
        assert_eq!(cells[5], shown, "{path}");
    }
    // Nothing is ticked, nothing to copy.
    assert!(disabled(&h, "Copy command"));
    check(&mut h, "Delete copy/big.bin");
    check(&mut h, "Delete odd/it's [1] $x.bin");
    let script = copy(&mut h, "Copy command");
    h.run();
    assert!(script.contains("git bundle create "), "{script}");
    assert!(h.state().plugin_report().unwrap().contains("3 paths"));
    drop(h);

    let refs = run(&dir, &["show-ref"]);
    // Changes, then a stash: it stops, and nothing was touched.
    std::fs::write(dir.join("tool.py"), "changed\n").unwrap();
    let (ok, said) = shell(&script);
    assert!(!ok && said.contains("Stopped: commit or reset"), "{said}");
    run(
        &dir,
        &["-c", "user.name=a", "-c", "user.email=a@b", "stash", "-q"],
    );
    let (ok, said) = shell(&script);
    assert!(!ok && said.contains("Stopped: apply or drop"), "{said}");
    run(&dir, &["stash", "drop", "-q"]);
    assert_eq!(run(&dir, &["show-ref"]), refs);

    let ids: Vec<String> = expected.keys().cloned().collect();
    let (ok, said) = shell(&script);
    assert!(ok, "{said}");
    let after = run(&dir, &["log", "--all", "--format=", "--name-only"]);
    for gone in ["src/big.bin", "copy/big.bin", "odd/it's [1] $x.bin"] {
        assert!(
            !after.lines().any(|l| l == gone),
            "{gone} is left:\n{after}"
        );
    }
    // The look-alike name and the files that were not ticked stay.
    for kept in ["odd/it's 1 $x.bin", "topic.bin", "side/huge.bin"] {
        assert!(after.lines().any(|l| l == kept), "{kept} is gone:\n{after}");
    }
    // The tag moved with its commit, and the unticked file is the only large one left.
    assert_ne!(run(&dir, &["show-ref"]), refs);
    assert_eq!(large_by_trees(&dir, MIB).len(), 1);
    let present = run(
        &dir,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ],
    );
    let gone = ids.iter().filter(|id| !present.contains(id.as_str()));
    assert_eq!(gone.count(), 2, "the removed blobs are pruned");

    // The backup has all refs as they were.
    let bundle = std::fs::read_dir(dir.parent().unwrap())
        .unwrap()
        .filter_map(|e| Some(e.ok()?.path()))
        .find(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("repo-before-rewrite-")
        })
        .expect("a backup");
    let restored = dir.parent().unwrap().join("restored.git");
    let (from, to) = (bundle.to_str().unwrap(), restored.to_str().unwrap());
    run(&dir, &["clone", "-q", "--mirror", from, to]);
    assert_eq!(run(&restored, &["show-ref"]), refs);
    // A second run would save the rewritten history over the backup.
    let (ok, said) = shell(&script);
    assert!(!ok && said.contains("Stopped: the backup exists"), "{said}");
}

#[test]
fn large_files_of_a_bare_repository_and_one_without_commits() {
    let dir = make_repo("plugin-large-bare-source");
    let bare = temp_dir("plugin-large-bare").join("repo.git");
    let to = bare.to_str().unwrap();
    run(&dir, &["clone", "-q", "--bare", dir.to_str().unwrap(), to]);
    let mut h = large_window(&bare);
    wait_for_label(&mut h, Role::Label, "3 large files found.");
    check(&mut h, "Delete topic.bin");
    let script = copy(&mut h, "Copy command");
    drop(h);
    let (ok, said) = shell(&script);
    assert!(ok, "{said}");
    assert_eq!(large_by_trees(&bare, MIB).len(), 2);

    let empty = temp_dir("plugin-large-empty");
    run(&empty, &["init", "-q"]);
    let mut h = large_window(&empty);
    wait_for_label(&mut h, Role::Label, "0 large files found.");
}

fn disabled(h: &Harness<'_, GitExtApp>, button: &str) -> bool {
    h.get_by_role_and_label(Role::Button, button)
        .accesskit_node()
        .is_disabled()
}

fn check(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::CheckBox, label);
}

/// Wait until the window of a plugin shows `text`.
fn shows(h: &mut Harness<'_, GitExtApp>, text: &str) {
    wait_for_label(h, Role::Label, text);
}

/// Lines of `path` at HEAD, and of those the ones `keep` keeps: `git show` and `wc -l`.
fn lines(dir: &Path, path: &str, keep: impl Fn(&str) -> bool) -> usize {
    let out = Command::new("git")
        .args(["show", &format!("HEAD:{path}")])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .split_terminator('\n')
        .filter(|l| keep(l))
        .count()
}

#[test]
fn statistics_count_the_committed_files_and_the_commits_of_all_branches() {
    let dir = make_repo("plugin-statistics");
    // What lies in the work tree is not counted.
    std::fs::write(dir.join("src/app.cs"), "changed\n".repeat(50)).unwrap();
    std::fs::write(dir.join("new.cs"), "new\n").unwrap();
    let mut h = open_app(&dir);
    pick(&mut h, STATISTICS);
    wait_until(&mut h, "the window", |app| {
        app.window_titles().contains(&STATISTICS.to_owned())
    });
    idle(&mut h, "the counting");
    h.run();

    // Commits: `git shortlog` of all branches without merges.
    let shortlog = run(&dir, &["shortlog", "--all", "-s", "-n", "--no-merges"]);
    let total: usize = shortlog
        .lines()
        .map(|l| {
            l.split_whitespace()
                .next()
                .unwrap()
                .parse::<usize>()
                .unwrap()
        })
        .sum();
    shows(&mut h, &format!("{total} Commits"));
    let mut rows = Vec::new();
    for line in shortlog.lines() {
        let (count, author) = line.trim().split_once('\t').unwrap();
        let text = format!("{count} {author}");
        shows(&mut h, &text);
        rows.push(h.get_by_role_and_label(Role::Label, &text).rect());
    }
    // The legend lists them below one another.
    assert!(rows.len() > 1, "one author only: {shortlog}");
    rows.sort_by(|a, b| a.top().total_cmp(&b.top()));
    for pair in rows.windows(2) {
        assert!(pair[1].top() >= pair[0].bottom() - 0.5, "{rows:?}");
        assert_eq!(pair[1].left(), pair[0].left(), "{rows:?}");
    }

    let cs = ["src/app.cs", "tests/a_test.cs", "src/Form.Designer.cs"];
    let all = |_: &str| true;
    let blank = |l: &str| l.trim().is_empty();
    let comment = |l: &str| {
        let l = l.trim_start();
        l.starts_with("//") || l.starts_with("/*") || l.ends_with("*/") || l.starts_with('#')
    };
    let count = |path: &str| lines(&dir, path, all);
    let total: usize = cs.iter().map(|p| count(p)).sum::<usize>() + count("tool.py");
    let designer = count("src/Form.Designer.cs");
    let blanks = lines(&dir, "src/app.cs", blank) + lines(&dir, "tool.py", blank);
    let comments: usize = ["src/app.cs", "tests/a_test.cs", "tool.py"]
        .iter()
        .map(|p| lines(&dir, p, comment))
        .sum();
    let code = total - designer - blanks - comments;
    let share = |part: usize, of: usize| format!("{:.1}%", part as f64 * 100.0 / of as f64);

    click(&mut h, Role::Button, "Lines of code per type");
    shows(&mut h, &format!("{code} Lines of code"));
    for (value, what) in [
        (blanks, "Blank lines"),
        (comments, "Comment lines"),
        (code, "Lines of code"),
        (designer, "Lines in designer files"),
    ] {
        shows(&mut h, &format!("{value} {what} ({})", share(value, total)));
    }

    click(&mut h, Role::Button, "Lines of code per language");
    let py = count("tool.py") - lines(&dir, "tool.py", blank) - lines(&dir, "tool.py", comment);
    for (value, extension) in [(code - py, ".cs"), (py, ".py")] {
        let part = share(value, code);
        shows(
            &mut h,
            &format!("{value} Lines of code in {extension} files ({part})"),
        );
    }

    click(&mut h, Role::Button, "Lines of test code");
    let test = count("tests/a_test.cs") - lines(&dir, "tests/a_test.cs", comment);
    shows(&mut h, &format!("{test} Lines of test code"));
    let part = share(code - test, code);
    shows(
        &mut h,
        &format!("{} Lines of production code ({part})", code - test),
    );
    assert!(has(&h, Role::Image, "Pie chart"));

    // Escape closes the window; the menu opens a new one.
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());
}

#[test]
fn statistics_count_submodules_if_asked_and_work_in_a_bare_repository() {
    let inner = temp_dir("plugin-statistics-inner");
    let at = "2026-01-05 12:00:00 +0000";
    git(&inner, at, &["init", "-q", "-b", "main"]);
    std::fs::write(inner.join("in.c"), "a\nb\nc\n").unwrap();
    git(&inner, at, &["add", "-A"]);
    git(&inner, at, &["commit", "-qm", "inner"]);
    let dir = temp_dir("plugin-statistics-outer");
    git(&dir, at, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("out.c"), "a\nb\n").unwrap();
    let url = inner.to_str().unwrap();
    let allow = "protocol.file.allow=always";
    git(
        &dir,
        at,
        &["-c", allow, "submodule", "add", "-q", url, "sub"],
    );
    git(&dir, at, &["add", "-A"]);
    git(&dir, at, &["commit", "-qm", "outer"]);

    let count = |dir: &Path, conf: &Path, expected: &str| {
        let mut h = open_configured(conf, dir);
        pick(&mut h, STATISTICS);
        wait_until(&mut h, "the window", |app| !app.window_titles().is_empty());
        idle(&mut h, "the counting");
        click(&mut h, Role::Button, "Lines of code per type");
        shows(&mut h, expected);
    };
    let conf = temp_dir("plugin-statistics-conf");
    count(&dir, &conf, "2 Lines of code");
    std::fs::write(conf.join("plugin_statistics.txt"), "ignore_submodules=no\n").unwrap();
    count(&dir, &conf, "5 Lines of code");

    let bare = temp_path("plugin-statistics-bare");
    let _ = std::fs::remove_dir_all(&bare);
    let to = bare.to_str().unwrap();
    run(&dir, &["clone", "-q", "--bare", dir.to_str().unwrap(), to]);
    // A bare repository has no submodules to read.
    count(&bare, &conf, "2 Lines of code");
}

/// (commits, changed lines) of every author by `git log --numstat`, as GE asks it.
fn impact_of(dir: &Path) -> BTreeMap<String, (usize, u64)> {
    let out = run(
        dir,
        &[
            "log",
            "--all",
            "--no-merges",
            "--numstat",
            "--find-copies",
            "--format=@%aN",
        ],
    );
    let mut all: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut author = String::new();
    for line in out.lines() {
        if let Some(name) = line.strip_prefix('@') {
            name.clone_into(&mut author);
            all.entry(author.clone()).or_default().0 += 1;
        } else {
            let lines: u64 = line
                .split('\t')
                .take(2)
                .filter_map(|n| n.parse::<u64>().ok())
                .sum();
            all.entry(author.clone()).or_default().1 += lines;
        }
    }
    all
}

#[test]
fn the_impact_graph_adds_up_the_lines_of_each_author() {
    let dir = make_repo("plugin-impact");
    let expected = impact_of(&dir);
    assert_eq!(expected.len(), 2);
    let mut h = open_app(&dir);
    pick(&mut h, IMPACT);
    wait_until(&mut h, "the window", |app| {
        app.window_titles() == ["Impact"]
    });
    idle(&mut h, "the history");
    h.run();
    let graph = "Impact graph: 2 authors, 2 weeks";
    wait_for_label(&mut h, Role::Image, graph);
    let rect = h.get_by_role_and_label(Role::Image, graph).rect();
    // Down both columns: every author is met, and says what git says.
    let mut seen = BTreeSet::new();
    for column in [30.0, 140.0] {
        let mut y = rect.top() + 1.0;
        while y < rect.bottom() {
            h.hover_at(pos2(rect.left() + column, y));
            h.step();
            h.step();
            for (author, (commits, changed)) in &expected {
                let text = format!("{author} ({commits} Commits, {changed} Changed Lines)");
                if has(&h, Role::Label, &text) {
                    seen.insert(author.clone());
                }
            }
            y += 6.0;
        }
    }
    assert_eq!(seen.len(), 2, "{seen:?} of {expected:?}");
    h.key_press(Key::Escape);
    h.run();
    assert!(h.state().window_titles().is_empty());
}

#[test]
fn release_notes_are_the_log_between_two_revisions() {
    let dir = make_repo("plugin-notes");
    let from = commit_hex(&dir, "Second");
    let mut h = open_app(&dir);
    pick(&mut h, NOTES);
    wait_for_label(&mut h, Role::Button, "Generate");
    shows(&mut h, "Revisions count = n/a");
    assert!(disabled(&h, "as HTML table"));
    click(&mut h, Role::Button, "Generate");
    shows(&mut h, "'From' commit must be specified");
    replace_text(&mut h, "Commit expression \"From\" (excluding):", &from);
    click(&mut h, Role::Button, "Generate");
    idle(&mut h, "git log");
    h.run();
    let count = run(&dir, &["rev-list", "--count", &format!("{from}..HEAD")]);
    shows(&mut h, &format!("Revisions count = {count}"));

    let log = run(
        &dir,
        &[
            "log",
            "--pretty=format:%h@%s%b",
            "--abbrev-commit",
            &format!("{from}..HEAD"),
        ],
    );
    assert_eq!(copy(&mut h, "original output").trim_end(), log);
    let tabs = copy(&mut h, "as text table (tabs)");
    let subjects = run(&dir, &["log", "--format=%h\t%s", &format!("{from}..HEAD")]);
    for line in subjects.lines() {
        assert!(tabs.lines().any(|l| l.starts_with(line)), "{line}: {tabs}");
    }
    assert!(copy(&mut h, "as text table (spaces)").contains(" Topic work\n"));

    // From before the first commit with markup in its subject.
    replace_text(&mut h, "Commit expression \"From\" (excluding):", "v1~1");
    replace_text(&mut h, "Commit expression \"To\" (including):", "v1");
    click(&mut h, Role::Button, "Generate");
    idle(&mut h, "git log");
    h.run();
    shows(&mut h, "Revisions count = 1");
    let table = copy(&mut h, "as HTML table");
    assert!(
        table.starts_with("<p>Commit log from 'v1~1' to 'v1' ("),
        "{table}"
    );
    assert!(table.contains("<td>Second</td>"), "{table}");

    replace_text(
        &mut h,
        "Commit expression \"From\" (excluding):",
        "nonsense",
    );
    click(&mut h, Role::Button, "Generate");
    idle(&mut h, "git log");
    h.run();
    shows(&mut h, "Revisions count = n/a");
    assert!(
        h.query_all_by_role(Role::Label).any(|n| {
            let node = n.accesskit_node();
            let text = node.label().or_else(|| node.value());
            text.is_some_and(|t| t.contains("bad revision 'nonsense..v1'"))
        }),
        "git's error is shown"
    );
}

/// A desktop with or without a `gource`, which writes down what it was asked to start.
#[derive(Clone, Default)]
struct Fake {
    installed: bool,
    started: Arc<Mutex<Vec<Launch>>>,
}

impl Host for Fake {
    fn find(&self, program: &str) -> Option<PathBuf> {
        (self.installed && program == "gource").then(|| PathBuf::from("/fake/gource"))
    }

    fn var(&self, _: &str) -> Option<OsString> {
        None
    }

    fn start(&self, launch: &Launch, _: Box<dyn FnOnce(String) + Send>) -> io::Result<()> {
        self.started.lock().unwrap().push(launch.clone());
        Ok(())
    }
}

/// The window's "Start": the menu bar has a button of that name above it.
fn start<'a>(h: &'a Harness<'_, GitExtApp>) -> Option<egui_kittest::Node<'a>> {
    h.query_all_by_role_and_label(Role::Button, "Start")
        .find(|n| n.rect().top() > 60.0)
}

fn click_start(h: &mut Harness<'_, GitExtApp>) {
    wait_for(h, "Start", |h| start(h).is_some());
    start(h).unwrap().click();
    h.step();
    h.step();
}

fn start_disabled(h: &Harness<'_, GitExtApp>) -> bool {
    start(h).unwrap().accesskit_node().is_disabled()
}

fn open_gource(fake: &Fake, conf: &Path, dir: &Path) -> Harness<'static, GitExtApp> {
    let mut h = open_with(AppOptions {
        desktop: Desktop::of(fake.clone()),
        ..options(Some(conf), Some(dir))
    });
    pick(&mut h, GOURCE);
    wait_for(&mut h, "the window", |h| start(h).is_some());
    h
}

#[test]
fn gource_is_started_if_it_is_installed() {
    let dir = make_fixture("plugin-gource");
    let conf = dir.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let hint = |h: &Harness<'_, GitExtApp>, start: &str| {
        h.query_all_by_role(Role::Label).any(|n| {
            let node = n.accesskit_node();
            let text = node.label().or_else(|| node.value());
            text.is_some_and(|t| t.starts_with(start))
        })
    };
    let missing = Fake::default();
    let h = open_gource(&missing, &conf, &dir);
    assert!(hint(&h, "Gource is not installed."));
    assert!(start_disabled(&h));
    drop(h);

    // A path that is not there, as after an uninstall.
    std::fs::write(conf.join("plugin_gource.txt"), "path=/no/gource\n").unwrap();
    let fake = Fake {
        installed: true,
        ..Fake::default()
    };
    let mut h = open_gource(&fake, &conf, &dir);
    assert!(hint(
        &h,
        "Cannot find Gource in the configured path: /no/gource."
    ));
    assert!(start_disabled(&h));
    click(&mut h, Role::Button, "Reset path");
    click_start(&mut h);
    h.run();
    assert!(start(&h).is_none(), "the window closes");
    let started = fake.started.lock().unwrap().clone();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].program, Path::new("/fake/gource"));
    assert_eq!(started[0].args, ["--hide", "filenames"]);
    assert_eq!(started[0].dir, dir.canonicalize().unwrap());
    let saved = std::fs::read_to_string(conf.join("plugin_gource.txt")).unwrap();
    assert!(saved.contains("path=\n"), "{saved}");
    drop(h);

    // A folder of avatars takes the place of $(AVATARS).
    std::fs::write(conf.join("plugin_gource.txt"), "avatars=/my faces\n").unwrap();
    let mut h = open_gource(&fake, &conf, &dir);
    click_start(&mut h);
    let started = fake.started.lock().unwrap().clone();
    assert_eq!(
        started[1].args,
        ["--hide", "filenames", "--user-image-dir", "/my faces"]
    );
}

/// The app with a `git` for its plugins that never ends the commands with the argument
/// `slow`, and the file the pid of such a command is written to.
fn open_slow(name: &str, slow: &str, dir: &Path) -> (Harness<'static, GitExtApp>, PathBuf) {
    let folder = temp_dir(&format!("{name}-slow-git"));
    let pid = folder.join("pid");
    let path = std::env::var_os("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|d| d.join("git"))
        .find(|g| g.is_file())
        .unwrap();
    let script = format!(
        "#!/bin/sh\nfor a; do\n  if [ \"$a\" = '{slow}' ]; then echo $$ > '{}'; exec sleep 60; fi\ndone\nexec '{}' \"$@\"\n",
        pid.display(),
        real.display()
    );
    let fake = folder.join("git");
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut joined = folder.clone().into_os_string();
    joined.push(":");
    joined.push(path);
    let h = open_with(AppOptions {
        git_env: vec![("PATH".to_owned(), joined)],
        ..options(None, Some(dir))
    });
    (h, pid)
}

/// Wait until the command that wrote `pid` runs, close the window with Escape and see that the
/// command is stopped.
fn close_while_reading(mut h: Harness<'_, GitExtApp>, pid: &Path) {
    let read = || {
        std::fs::read_to_string(pid)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
    };
    wait_for(&mut h, "the slow command", |_| read().is_some());
    assert!(h.state().is_plugin_busy() || h.state().is_plugin_counting());
    let process = PathBuf::from(format!("/proc/{}", read().unwrap()));
    assert!(process.exists());
    h.key_press_modifiers(Modifiers::NONE, Key::Escape);
    h.step();
    h.step();
    assert!(!h.state().is_plugin_busy() && !h.state().is_plugin_counting());
    assert!(h.state().window_titles().is_empty());
    let start = Instant::now();
    while process.exists() {
        h.step();
        assert!(start.elapsed() < Duration::from_secs(20), "git still runs");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn every_window_closes_while_it_still_reads_and_stops_git() {
    let dir = make_repo("plugin-closing");

    let (mut h, pid) = open_slow("closing-large", "--batch-all-objects", &dir);
    pick(&mut h, LARGE);
    wait_for_label(&mut h, Role::Button, "Stop");
    assert!(disabled(&h, "Copy command"));
    close_while_reading(h, &pid);

    let (mut h, pid) = open_slow("closing-statistics", "shortlog", &dir);
    pick(&mut h, STATISTICS);
    wait_for_label(&mut h, Role::Label, "Loading...");
    close_while_reading(h, &pid);

    let (mut h, pid) = open_slow("closing-impact", "--numstat", &dir);
    pick(&mut h, IMPACT);
    wait_for_label(&mut h, Role::Button, "Cancel");
    close_while_reading(h, &pid);

    let (mut h, pid) = open_slow("closing-notes", "--abbrev-commit", &dir);
    pick(&mut h, NOTES);
    replace_text(&mut h, "Commit expression \"From\" (excluding):", "v1");
    click(&mut h, Role::Button, "Generate");
    close_while_reading(h, &pid);
}

#[test]
fn counting_can_be_cancelled_and_the_window_stays() {
    let dir = make_repo("plugin-cancel");
    let (mut h, pid) = open_slow("cancel-statistics", "shortlog", &dir);
    pick(&mut h, STATISTICS);
    wait_for(&mut h, "the slow command", |_| pid.exists());
    click(&mut h, Role::Button, "Cancel");
    idle(&mut h, "git to be stopped");
    assert!(!has(&h, Role::Button, "Cancel"));
    shows(&mut h, "Cancelled: 0 of 0 files were counted.");
    assert_eq!(h.state().window_titles(), [STATISTICS]);
}
