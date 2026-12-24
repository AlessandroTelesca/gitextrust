//! Random histories with branches, merges, orphans, renames and deletions, from fixed seeds: the
//! rows of the File history graph and the joins between them against `git log --graph --parents`.

use std::collections::{HashMap, HashSet};

use super::*;

use gitext_git::HistoryGraph;

pub(crate) const NAMES: [&str; 3] = ["f", "d/g", "h"];

/// Xorshift: the same histories on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// Run git with the given date; many of the random steps cannot be done, which is fine.
pub(crate) fn attempt(r: &Repo, args: &[&str], clock: i64) -> bool {
    let date = format!("{clock} +0000");
    git_cmd(r.path())
        .env("GIT_AUTHOR_DATE", &date)
        .env("GIT_COMMITTER_DATE", &date)
        .args(args)
        .output()
        .unwrap()
        .status
        .success()
}

/// Twelve lines, or `old`, with one of them replaced.
fn body(rng: &mut Rng, old: Option<String>, tag: usize) -> String {
    let mut lines: Vec<String> = match old {
        Some(text) => text.lines().map(str::to_owned).collect(),
        None => (0..12).map(|n| format!("line {n}")).collect(),
    };
    let at = rng.below(lines.len());
    lines[at] = format!("edit {tag}");
    lines.join("\n") + "\n"
}

fn save(r: &Repo, name: &str, text: &str) {
    let path = r.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A history of some twenty steps. With `skew` some commits are dated before their parents.
pub(crate) fn build(seed: u64, skew: bool) -> Repo {
    let mut rng = Rng(seed * 2_654_435_761 + 12345);
    let r = Repo::new();
    let mut clock = 1_600_000_000i64;
    let mut branches = vec!["main".to_owned()];
    save(&r, "f", &body(&mut rng, None, 0));
    attempt(&r, &["add", "-A"], clock);
    attempt(&r, &["commit", "-qm", "c0"], clock);
    for step in 1..22 {
        clock += 100;
        let date = if skew && rng.below(6) == 0 {
            clock - 1000
        } else {
            clock
        };
        let read = |name: &str| std::fs::read_to_string(r.path().join(name)).ok();
        let (present, absent): (Vec<&str>, Vec<&str>) =
            NAMES.iter().partition(|name| r.path().join(name).exists());
        match rng.below(16) {
            // Change or create a file.
            0..=3 => {
                let name = NAMES[if rng.below(3) == 0 { rng.below(3) } else { 0 }];
                let name = if r.path().join(name).exists() || rng.below(2) == 0 {
                    name
                } else {
                    present.first().copied().unwrap_or(name)
                };
                save(&r, name, &body(&mut rng, read(name), step));
            }
            4 => {
                if !present.is_empty() && !absent.is_empty() {
                    let from = present[rng.below(present.len())];
                    let to = absent[rng.below(absent.len())];
                    std::fs::create_dir_all(r.path().join("d")).unwrap();
                    attempt(&r, &["mv", from, to], date);
                }
            }
            5 => {
                if !present.is_empty() {
                    let name = present[rng.below(present.len())];
                    attempt(&r, &["rm", "-qf", name], date);
                }
            }
            6 => save(&r, &format!("other{step}"), "o\n"),
            7 | 8 => {
                let name = format!("b{step}");
                let back = format!("HEAD~{}", rng.below(3));
                let at = if rng.below(2) == 0 {
                    back
                } else {
                    branches[rng.below(branches.len())].clone()
                };
                if attempt(&r, &["checkout", "-qb", &name, &at], date) {
                    branches.push(name);
                }
                continue;
            }
            9 => {
                let name = &branches[rng.below(branches.len())];
                attempt(&r, &["checkout", "-q", name], date);
                continue;
            }
            10 => {
                if rng.below(3) != 0 {
                    continue;
                }
                let name = format!("o{step}");
                attempt(&r, &["checkout", "-q", "--orphan", &name], date);
                attempt(&r, &["rm", "-rfq", "."], date);
                let file = NAMES[rng.below(3)];
                save(&r, file, &body(&mut rng, None, step));
                branches.push(name);
            }
            // A merge, now and then of two branches at once, each file taken from a side,
            // changed or left.
            _ => {
                let mut others = vec![branches[rng.below(branches.len())].clone()];
                if rng.below(5) == 0 {
                    others.push(branches[rng.below(branches.len())].clone());
                }
                let mut args = vec!["merge", "-q", "--no-ff", "--no-commit", "-s", "ours"];
                args.push("--allow-unrelated-histories");
                args.extend(others.iter().map(String::as_str));
                if !attempt(&r, &args, date) || !r.path().join(".git/MERGE_HEAD").exists() {
                    continue;
                }
                for name in NAMES {
                    match rng.below(10) {
                        0..=3 => {
                            let other = &others[rng.below(others.len())];
                            if !attempt(&r, &["checkout", "-q", other, "--", name], date) {
                                attempt(&r, &["rm", "-qf", name], date);
                            }
                        }
                        4 => save(&r, name, &body(&mut rng, read(name), step)),
                        _ => {}
                    }
                }
            }
        }
        attempt(&r, &["add", "-A"], date);
        attempt(&r, &["commit", "-qm", &format!("c{step}")], date);
    }
    r
}

/// Compare what the File history window shows of `file` with git. Returns how many rows it was.
fn compare(r: &Repo, file: &str, start: Option<ObjectId>, follow: bool, label: &str) -> usize {
    compare_in(r, file, start, follow, Mode::Simplified, label)
}

/// GE's "Show full history" and "Simplify merges".
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Simplified,
    Full,
    FullSimplifiedMerges,
}

fn compare_in(
    r: &Repo,
    file: &str,
    start: Option<ObjectId>,
    follow: bool,
    mode: Mode,
    label: &str,
) -> usize {
    let options = HistoryOptions {
        start,
        follow_renames: follow,
        all_bodies: true,
        full_history: mode != Mode::Simplified,
        simplify_merges: mode == Mode::FullSimplifiedMerges,
        ..HistoryOptions::default()
    };
    let path = Path::new(file);
    let listed = file_history(&r.runner(), path, &options).unwrap();
    if listed.is_empty() {
        return 0;
    }
    let mut names = vec![PathBuf::from(file)];
    if follow {
        names.extend(listed.iter().map(|h| h.path.clone()));
        names.extend(listed.iter().filter_map(|h| h.old_path.clone()));
    }
    names.sort();
    names.dedup();
    let runner = r.runner();
    let graph = HistoryGraph::read_with(&runner, &names, &options, CancelToken::new()).unwrap();
    let mut by_id: HashMap<ObjectId, FileRevision> =
        listed.into_iter().map(|h| (h.revision.id, h)).collect();
    let unlisted = graph
        .read_unlisted(
            &runner,
            &names,
            path,
            |id| by_id.contains_key(id),
            true,
            CancelToken::new(),
        )
        .unwrap();
    by_id.extend(unlisted.into_iter().map(|h| (h.revision.id, h)));
    let rows = graph.rows(|id| by_id.contains_key(id));

    let from = start.map_or("HEAD".to_owned(), |s| s.to_hex());
    let mut args = vec!["--literal-pathspecs", "log", "--graph", "--parents"];
    if options.full_history {
        args.push("--full-history");
    }
    if options.simplify_merges {
        args.push("--simplify-merges");
    }
    args.extend(["--format=%x01%H|%P", &from, "--"]);
    args.extend(names.iter().map(|p| p.to_str().unwrap()));
    let log = git_in(r.path(), &args);
    let git: HashMap<&str, Vec<&str>> = log
        .lines()
        .filter_map(|line| line.split_once('\u{1}')?.1.split_once('|'))
        .map(|(id, parents)| (id, parents.split_whitespace().collect()))
        .collect();

    let subject = |id: &str| git_in(r.path(), &["log", "-1", "--format=%s", id]);
    let shown: HashSet<ObjectId> = rows.iter().copied().collect();
    let hex: HashSet<String> = shown.iter().map(ObjectId::to_hex).collect();
    for id in git.keys() {
        assert!(hex.contains(*id), "{label}: no row for {}", subject(id));
    }
    assert_eq!(hex.len(), git.len(), "{label}: rows git does not list");
    let at: HashMap<ObjectId, usize> = rows.iter().copied().zip(0..).collect();
    for (row, id) in rows.iter().enumerate() {
        let parents = graph.parents_among(*id, |x| shown.contains(x));
        assert!(
            parents.iter().all(|p| at[p] > row),
            "{label}: {} is below a parent",
            subject(&id.to_hex())
        );
        let got: Vec<String> = parents.iter().map(ObjectId::to_hex).collect();
        let mut want = git[id.to_hex().as_str()].clone();
        want.retain(|p| git.contains_key(p));
        assert_eq!(got, want, "{label}: parents of {}", subject(&id.to_hex()));
    }
    rows.len()
}

#[test]
fn random_histories_are_joined_as_git_joins_them() {
    let mut rows = 0;
    for seed in 1..=8 {
        // Every fourth one with dates out of order.
        let r = build(seed, seed % 4 == 0);
        let mut rng = Rng(seed + 99);
        let all = git_in(r.path(), &["rev-list", "HEAD"]);
        let all: Vec<&str> = all.lines().collect();
        let older = ObjectId::from_hex(all[rng.below(all.len())].as_bytes()).unwrap();
        for file in NAMES {
            let label = format!("seed {seed}, {file}");
            rows += compare(&r, file, None, true, &label);
            rows += compare(&r, file, Some(older), true, &format!("{label}, older"));
        }
        rows += compare(&r, "d", None, false, &format!("seed {seed}, directory"));
        rows += compare(&r, "f", None, false, &format!("seed {seed}, not followed"));
    }
    // The generator still makes histories worth comparing.
    assert!(rows > 200, "{rows}");
}

#[test]
fn random_full_histories_are_joined_as_git_joins_them() {
    let mut rows = [0, 0, 0];
    let modes = [Mode::Simplified, Mode::Full, Mode::FullSimplifiedMerges];
    for seed in 1..=8 {
        let r = build(seed, seed % 4 == 0);
        for file in NAMES {
            for (n, &mode) in modes.iter().enumerate() {
                let label = format!("seed {seed}, {file}, mode {n}");
                rows[n] += compare_in(&r, file, None, true, mode, &label);
                let label = format!("{label}, not followed");
                rows[n] += compare_in(&r, file, None, false, mode, &label);
            }
        }
        for (n, &mode) in modes.iter().enumerate() {
            let label = format!("seed {seed}, directory, mode {n}");
            rows[n] += compare_in(&r, "d", None, false, mode, &label);
        }
    }
    // The full history is longer, and simplifying its merges shortens it again.
    assert!(
        rows[1] > rows[2] && rows[2] >= rows[0] && rows[0] > 200,
        "{rows:?}"
    );
}
