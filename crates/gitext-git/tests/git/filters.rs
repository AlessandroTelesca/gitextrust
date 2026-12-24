//! The filters of the commit list against `git log` with hand-written options, and the graph
//! parents against a search through `git rev-list --parents`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use super::history_random::{NAMES, build};
use super::ops::{Fx, runner};
use super::*;

use gitext_git::{
    Branches, DiffSearch, FilterDate, LogFilter, MergeCommits, parse_branch_filter,
    previous_commit_messages,
};

fn ids(revs: &[Revision]) -> Vec<String> {
    revs.iter().map(|r| r.id.to_hex()).collect()
}

fn read_with(runner: &GitRunner, options: &LogOptions) -> Vec<Revision> {
    let mut reader = LogReader::open(runner, options).unwrap();
    let revs = reader.by_ref().map(|r| r.unwrap()).collect();
    assert_eq!(reader.parse_errors(), 0);
    revs
}

fn options(filter: LogFilter) -> LogOptions {
    LogOptions {
        filter,
        ..LogOptions::default()
    }
}

/// `git log --format=%H` with the options a user would type.
fn plain(dir: &Path, args: &[&str]) -> Vec<String> {
    let mut all = vec!["log", "--format=%H"];
    all.extend(args);
    // A file may be called like a branch.
    if !args.contains(&"--") {
        all.push("--");
    }
    git_in(dir, &all).lines().map(str::to_owned).collect()
}

type Parents = HashMap<String, Vec<String>>;

/// The commits of a walk and their parents, as git prints them.
fn walked(dir: &Path, args: &[&str]) -> Parents {
    let mut all = vec!["log", "--format=%x01%H %P"];
    all.extend(args);
    git_in(dir, &all)
        .lines()
        .filter_map(|l| l.strip_prefix('\u{1}'))
        .filter_map(|l| {
            let mut ids = l.split_whitespace().map(str::to_owned);
            Some((ids.next()?, ids.collect()))
        })
        .collect()
}

/// The nearest ancestors of `id` among `shown`, first parent first.
fn nearest(
    id: &str,
    parents: &Parents,
    shown: &HashSet<String>,
    first_only: bool,
    limit: usize,
) -> Vec<String> {
    let of = |id: &str| -> Vec<String> {
        let all = parents.get(id).cloned().unwrap_or_default();
        all.into_iter().take(limit).collect()
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut left = of(id);
    if first_only {
        left.truncate(1);
    }
    left.reverse();
    while let Some(parent) = left.pop() {
        if !seen.insert(parent.clone()) {
            continue;
        }
        if shown.contains(&parent) {
            found.push(parent);
        } else {
            left.extend(of(&parent).into_iter().rev());
        }
    }
    found
}

/// Lists `filter` and checks the ids against git with `hand` options, the parents against the
/// real ones and the graph parents against a search through the walk of `skeleton`.
fn check(
    dir: &Path,
    filter: LogFilter,
    hand: &[&str],
    skeleton: &[&str],
    label: &str,
) -> Vec<Revision> {
    let first = filter.first_parent;
    let revs = read_with(&runner(dir), &options(filter));
    assert_eq!(
        ids(&revs),
        plain(dir, hand),
        "{label}: commits {:?}",
        subjects(&revs)
    );
    let real = walked(dir, &["--all"]);
    let walk = walked(dir, skeleton);
    let shown: HashSet<String> = ids(&revs).into_iter().collect();
    let limit = if first { 1 } else { usize::MAX };
    for rev in &revs {
        let id = rev.id.to_hex();
        let parents: Vec<String> = rev.parents.iter().map(ObjectId::to_hex).collect();
        assert_eq!(parents, real[&id], "{label}: parents of {}", rev.subject);
        let graph: Vec<String> = rev.graph_parents().iter().map(ObjectId::to_hex).collect();
        assert_eq!(
            graph,
            nearest(&id, &walk, &shown, false, limit),
            "{label}: graph parents of {}",
            rev.subject
        );
    }
    revs
}

/// `main` and `side`, joined by merges, with files, two authors and two committers.
fn merged() -> Repo {
    let r = Repo::new();
    let mut clock = 1_600_000_000_i64;
    let mut commit = |author: &str, committer: &str, message: &str, file: &str, text: &str| {
        // A day apart.
        clock += 86_400;
        if !file.is_empty() {
            let path = r.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        r.git(&["add", "-A"]);
        let date = format!("{clock} +0000");
        let out = git_cmd(r.path())
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", format!("{author}@example.com"))
            .env("GIT_COMMITTER_NAME", committer)
            .args(["commit", "-q", "--allow-empty", "-m", message])
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    commit("Ada", "Carl", "one: base", "base", "alpha\n");
    commit("Bob", "Carl", "two: more base", "base", "alpha\nbeta\n");
    r.git(&["checkout", "-q", "-b", "side"]);
    commit("Bob", "Dora", "three: Side work", "d/side", "gamma\n");
    commit(
        "Ada",
        "Dora",
        "four: side again",
        "d/side",
        "gamma\ndelta\n",
    );
    r.git(&["checkout", "-q", "main"]);
    commit("Ada", "Carl", "five: main work", "main", "epsilon\n");
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    commit("Carl", "Carl", "six: merge side", "", "");
    commit("Bob", "Carl", "seven: after [the] merge", "main", "zeta\n");
    r.git(&["checkout", "-q", "side"]);
    commit("Ada", "Dora", "eight: more side", "d/side", "gamma\neta\n");
    r.git(&["checkout", "-q", "main"]);
    commit("Ada", "Carl", "nine: top", "base", "alpha\nbeta\ntheta\n");
    r.git(&["tag", "v1", "HEAD~2"]);
    r
}

fn subjects(revs: &[Revision]) -> Vec<&str> {
    revs.iter()
        .map(|r| r.subject.split(':').next().unwrap())
        .collect()
}

#[test]
fn the_default_options_give_the_same_arguments_as_ever() {
    let args = LogOptions::default().git_args();
    let format = format!("--pretty=format:{}", gitext_git::LOG_FORMAT);
    assert_eq!(
        args,
        [
            "log",
            "-z",
            &format,
            "--exclude=refs/notes/*",
            "--exclude=refs/stash",
            "--exclude=refs/agents/**",
            "--exclude=refs/sessions/**",
            "--exclude=refs/*/checkpoints/**",
            "--exclude=refs/copilot/**",
            "--exclude=refs/jj/keep/**",
            "--all",
            "--"
        ]
        .map(OsStr::new)
    );
    assert!(!LogFilter::default().is_active());
}

#[test]
fn author_committer_and_message_are_all_to_hold() {
    let r = merged();
    let of = |filter: LogFilter, hand: &[&str]| {
        let mut args = vec!["--all", "-i"];
        args.extend(hand);
        check(r.path(), filter, &args, &["--all"], &format!("{hand:?}"))
    };
    let author = |a: &str| LogFilter {
        author: a.into(),
        ..LogFilter::default()
    };
    let found = of(author("bob"), &["--author=bob"]);
    assert_eq!(subjects(&found), ["seven", "three", "two"]);
    // seven is joined to three across six, five and four.
    assert_eq!(found[0].graph_parents(), [found[2].id, found[1].id]);
    assert_ne!(found[0].parents, found[0].graph_parents());

    let both = LogFilter {
        committer: " Dora ".into(),
        ..author("ada@")
    };
    let found = of(both, &["--author=ada@", "--committer=Dora"]);
    assert_eq!(subjects(&found), ["eight", "four"]);

    let message = LogFilter {
        message: "side".into(),
        ..LogFilter::default()
    };
    let found = of(message.clone(), &["--grep=side"]);
    assert_eq!(subjects(&found), ["eight", "six", "four", "three"]);
    let cased = LogFilter {
        match_case: true,
        ..message.clone()
    };
    let found = check(
        r.path(),
        cased,
        &["--all", "--grep=side"],
        &["--all"],
        "case",
    );
    assert_eq!(subjects(&found), ["eight", "six", "four"]);
    let inverted = LogFilter {
        invert_message: true,
        ..message
    };
    of(inverted, &["--grep=side", "--invert-grep"]);
    let regex = LogFilter {
        message: "^t[wh]".into(),
        ..LogFilter::default()
    };
    assert_eq!(subjects(&of(regex, &["--grep=^t[wh]"])), ["three", "two"]);
    let perl = LogFilter {
        author: "^(?!Ada)".into(),
        perl_regexp: true,
        ..LogFilter::default()
    };
    let found = of(perl, &["--perl-regexp", "--author=^(?!Ada)"]);
    assert_eq!(subjects(&found), ["seven", "six", "three", "two"]);
    // The user's grep.patternType does not change what the text means.
    r.git(&["config", "grep.patternType", "fixed"]);
    let dot = LogFilter {
        message: "tw.: more".into(),
        ..LogFilter::default()
    };
    assert_eq!(
        subjects(&read_with(&runner(r.path()), &options(dot))),
        ["two"]
    );
}

#[test]
fn diff_content_dates_merges_and_the_limit() {
    let r = merged();
    let content = |text: &str, search| LogFilter {
        diff_content: text.into(),
        diff_search: search,
        ..LogFilter::default()
    };
    let found = check(
        r.path(),
        content("GAMMA|theta", DiffSearch::ChangedLines),
        &["--all", "-i", "-GGAMMA|theta"],
        &["--all"],
        "-G",
    );
    // As an extended expression it matches "gamma" or "theta".
    assert_eq!(subjects(&found), ["nine", "three"]);
    let found = check(
        r.path(),
        content("gamma", DiffSearch::ChangedLines),
        &["--all", "-Ggamma"],
        &["--all"],
        "-G gamma",
    );
    assert_eq!(subjects(&found), ["three"]);
    let found = check(
        r.path(),
        content("beta", DiffSearch::Occurrences),
        &["--all", "-Sbeta"],
        &["--all"],
        "-S",
    );
    assert_eq!(subjects(&found), ["two"]);

    // The commits are a day apart, from 2020-09-14.
    let utc = runner(r.path()).with_env("TZ", "UTC");
    let range = LogFilter {
        since: Some(FilterDate::day(2020, 9, 16)),
        until: Some(FilterDate::day(2020, 9, 18)),
        ..LogFilter::default()
    };
    let found = read_with(&utc, &options(range));
    assert_eq!(subjects(&found), ["five", "four", "three"]);
    let noon = LogFilter {
        until: Some(FilterDate {
            time: Some((0, 0, 0)),
            ..FilterDate::day(2020, 9, 16)
        }),
        ..LogFilter::default()
    };
    assert_eq!(subjects(&read_with(&utc, &options(noon))), ["two", "one"]);

    let merges = |merges| LogFilter {
        merges,
        ..LogFilter::default()
    };
    let found = check(
        r.path(),
        merges(MergeCommits::Hide),
        &["--all", "--no-merges"],
        &["--all"],
        "no merges",
    );
    assert_eq!(found.len(), 8);
    let found = check(
        r.path(),
        merges(MergeCommits::Only),
        &["--all", "--merges"],
        &["--all"],
        "merges",
    );
    assert_eq!(subjects(&found), ["six"]);
    assert!(found[0].graph_parents().is_empty());

    let limited = LogOptions {
        max_count: Some(2),
        ..options(LogFilter {
            author: "Ada".into(),
            ..LogFilter::default()
        })
    };
    let found = read_with(&runner(r.path()), &limited);
    assert_eq!(subjects(&found), ["nine", "eight"]);
    // As in a list without filters, the lines of the last rows lead on.
    assert!(!found[1].graph_parents().is_empty());
}

#[test]
fn paths_and_history_simplification_as_git_has_them() {
    let r = merged();
    for (full, simplify) in [(false, false), (true, false), (true, true)] {
        let filter = LogFilter {
            paths: vec!["d/side".into()],
            full_history: full,
            simplify_merges: simplify,
            ..LogFilter::default()
        };
        let mut hand = vec!["--all", "--parents"];
        if full {
            hand.push("--full-history");
        }
        if simplify {
            hand.push("--simplify-merges");
        }
        let revs = read_with(&runner(r.path()), &options(filter));
        let mut args = hand.clone();
        args.extend(["--", "d/side"]);
        assert_eq!(ids(&revs), plain(r.path(), &args), "{full} {simplify}");
        let git = walked(r.path(), &args);
        let real = walked(r.path(), &["--all"]);
        for rev in revs {
            let id = rev.id.to_hex();
            let graph: Vec<String> = rev.graph_parents().iter().map(ObjectId::to_hex).collect();
            assert_eq!(graph, git[&id], "{full} {simplify}: {}", rev.subject);
            let parents: Vec<String> = rev.parents.iter().map(ObjectId::to_hex).collect();
            assert_eq!(parents, real[&id], "{full} {simplify}: {}", rev.subject);
        }
    }
    // With a filter on top, the path's graph is the one searched.
    let both = LogFilter {
        paths: vec!["base".into()],
        author: "Ada".into(),
        ..LogFilter::default()
    };
    let found = check(
        r.path(),
        both,
        &["--all", "--parents", "-i", "--author=Ada", "--", "base"],
        &["--all", "--parents", "--", "base"],
        "path and author",
    );
    assert_eq!(subjects(&found), ["nine", "one"]);
    assert_eq!(found[0].graph_parents(), [found[1].id]);

    let decorated = LogFilter {
        simplify_by_decoration: true,
        ..LogFilter::default()
    };
    let revs = read_with(&runner(r.path()), &options(decorated));
    assert_eq!(
        ids(&revs),
        plain(
            r.path(),
            &["--all", "--parents", "--simplify-by-decoration"]
        )
    );
    let git = walked(
        r.path(),
        &["--all", "--parents", "--simplify-by-decoration"],
    );
    for rev in revs {
        let graph: Vec<String> = rev.graph_parents().iter().map(ObjectId::to_hex).collect();
        assert_eq!(graph, git[&rev.id.to_hex()], "{}", rev.subject);
    }
}

#[test]
fn first_parent_branches_and_the_reflog() {
    let r = merged();
    let first = LogFilter {
        first_parent: true,
        branches: Branches::Current,
        ..LogFilter::default()
    };
    let found = read_with(&runner(r.path()), &options(first.clone()));
    assert_eq!(ids(&found), plain(r.path(), &["--first-parent", "HEAD"]));
    assert_eq!(
        subjects(&found),
        ["nine", "seven", "six", "five", "two", "one"]
    );
    for pair in found.windows(2) {
        assert_eq!(pair[0].graph_parents(), [pair[1].id]);
    }
    assert_eq!(found[2].parents.len(), 2);
    // Across the commits the filter hides, along the first parents.
    let author = LogFilter {
        author: "Bob".into(),
        ..first.clone()
    };
    let found = read_with(&runner(r.path()), &options(author));
    assert_eq!(subjects(&found), ["seven", "two"]);
    assert_eq!(found[0].graph_parents(), [found[1].id]);
    let path = LogFilter {
        paths: vec!["base".into()],
        ..first
    };
    let found = read_with(&runner(r.path()), &options(path));
    assert_eq!(subjects(&found), ["nine", "two", "one"]);
    assert_eq!(found[0].graph_parents(), [found[1].id]);

    let matching = |words: &[&str]| {
        let filter = LogFilter {
            branches: Branches::Matching(words.iter().map(|w| w.to_string()).collect()),
            ..LogFilter::default()
        };
        ids(&read_with(&runner(r.path()), &options(filter)))
    };
    assert_eq!(matching(&["sid*"]), plain(r.path(), &["side"]));
    assert_eq!(matching(&["side"]), plain(r.path(), &["side"]));
    assert_eq!(matching(&["side..main"]), plain(r.path(), &["side..main"]));
    assert_eq!(
        matching(&["main", "^side"]),
        plain(r.path(), &["main", "^side"])
    );
    let tagged = r.git(&["rev-parse", "v1"]);
    assert_eq!(matching(&[&tagged]), plain(r.path(), &[&tagged]));
    assert!(matching(&["zz*"]).is_empty());
    // Nothing usable is no filter, as in GE.
    assert_eq!(
        matching(&["gone", "--output=pwn"]),
        plain(r.path(), &["--all"])
    );
    assert!(!r.path().join("pwn").exists());

    let excluded = LogFilter {
        exclude_refs: vec!["refs/heads/side".into()],
        ..LogFilter::default()
    };
    assert_eq!(
        ids(&read_with(&runner(r.path()), &options(excluded))),
        plain(r.path(), &["--exclude=refs/heads/side", "--all"])
    );

    // A commit only the reflog knows.
    let top = r.git(&["rev-parse", "HEAD"]);
    r.git(&["reset", "-q", "--hard", "HEAD~1"]);
    let all = read_with(&runner(r.path()), &LogOptions::default());
    assert!(!ids(&all).contains(&top));
    let reflog = LogFilter {
        reflog: true,
        ..LogFilter::default()
    };
    let found = ids(&read_with(&runner(r.path()), &options(reflog)));
    assert!(found.contains(&top));
    assert_eq!(found, plain(r.path(), &["--reflog", "--all"]));
}

#[test]
fn branch_filter_words_are_checked() {
    let r = merged();
    let filter = parse_branch_filter(
        &runner(r.path()),
        "  main\tsid?  nothing ^side v1..main --all -n1 ",
    )
    .unwrap();
    assert_eq!(filter.words, ["main", "sid?", "^side", "v1..main"]);
    assert_eq!(filter.ignored, ["nothing", "--all", "-n1"]);
}

#[test]
fn the_current_branch_and_filters_on_an_unborn_branch() {
    let r = Repo::new();
    for filter in [
        LogFilter {
            branches: Branches::Current,
            ..LogFilter::default()
        },
        LogFilter {
            author: "a".into(),
            reflog: true,
            first_parent: true,
            ..LogFilter::default()
        },
        LogFilter {
            paths: vec!["f".into()],
            follow_renames: true,
            ..LogFilter::default()
        },
    ] {
        assert!(read_with(&runner(r.path()), &options(filter)).is_empty());
    }
}

#[test]
fn typed_text_is_never_an_option_and_never_breaks_git() {
    let mut r = Repo::new();
    r.commit("plain");
    r.commit("odd [ \\( (x *y -z --all é");
    let runner = runner(r.path());
    let found = |filter: LogFilter| read_with(&runner, &options(filter)).len();
    let message = |text: &str| LogFilter {
        message: text.into(),
        ..LogFilter::default()
    };
    // Not expressions: searched as typed.
    for text in ["[", "[ \\(", "*y -z", "--all", "-z", "é", "É"] {
        let expected = match text {
            // git folds other letters than ASCII only in a UTF-8 locale.
            "É" => continue,
            _ => 1,
        };
        assert_eq!(found(message(text)), expected, "{text:?}");
    }
    for text in ["--output=pwn", "[[", "-n0", "\\"] {
        let expected = usize::from(text == "\\");
        assert_eq!(found(message(text)), expected, "{text:?}");
        let filter = LogFilter {
            author: text.into(),
            committer: text.into(),
            diff_content: text.into(),
            ..LogFilter::default()
        };
        assert_eq!(found(filter.clone()), 0, "{text:?}");
        let occurrences = LogFilter {
            diff_search: DiffSearch::Occurrences,
            ..filter
        };
        assert_eq!(found(occurrences), 0, "{text:?}");
    }
    for text in ["(", "a(b", "x{", "!(", "-x|("] {
        let filter = LogFilter {
            diff_content: text.into(),
            ..LogFilter::default()
        };
        assert_eq!(found(filter), 0, "{text:?}");
        let perl = LogFilter {
            perl_regexp: true,
            ..message(text)
        };
        // One of them is in a message.
        assert_eq!(found(perl), usize::from(text == "("), "{text:?}");
    }
    let path = LogFilter {
        paths: vec!["--output=pwn".into()],
        ..LogFilter::default()
    };
    assert_eq!(found(path), 0);
    let exclude = LogFilter {
        exclude_refs: vec!["--output=pwn".into()],
        ..LogFilter::default()
    };
    assert_eq!(found(exclude), 2);
    assert!(!r.path().join("pwn").exists());
    let nul = LogOptions {
        filter: message("a\0b"),
        ..LogOptions::default()
    };
    assert!(LogReader::open(&runner, &nul).is_err());
}

#[test]
fn a_path_filter_follows_renames_and_takes_patterns() {
    let mut fx = Fx::new();
    let one = fx.change("old[1]", "a\nb\nc\nd\n", "one");
    fx.git(&["mv", "old[1]", "new.txt"]);
    fx.git(&["commit", "-qm", "two"]);
    fx.change("old1", "other\n", "three");
    let four = fx.change("new.txt", "a\nb\nc\nd\ne\n", "four");
    let of = |filter: LogFilter| {
        let revs = read_with(&fx.runner, &options(filter));
        subjects(&revs).join(" ")
    };
    let path = |name: &str| LogFilter {
        paths: vec![name.into()],
        ..LogFilter::default()
    };
    assert_eq!(of(path("new.txt")), "four two");
    let followed = LogFilter {
        follow_renames: true,
        ..path("new.txt")
    };
    let revs = read_with(&fx.runner, &options(followed));
    assert_eq!(subjects(&revs), ["four", "two", "one"]);
    assert_eq!(revs[0].id.to_hex(), four);
    assert_eq!(revs[2].id.to_hex(), one);
    // `*.txt` is a pattern, `old[1]` the pattern of "old1" unless taken literally.
    assert_eq!(of(path("*.txt")), "four two");
    let literal = LogFilter {
        literal_paths: true,
        ..path("old[1]")
    };
    assert_eq!(of(literal), "two one");
    let bytes = LogFilter {
        paths: vec![PathBuf::from(OsStr::from_bytes(b"\xff"))],
        ..LogFilter::default()
    };
    assert_eq!(of(bytes), "");
}

#[test]
fn random_histories_are_joined_across_what_the_filters_hide() {
    let mut joined = 0;
    for seed in 1..=10 {
        // Every third with dates out of order.
        let r = build(seed, seed % 3 == 0);
        let dir = r.path();
        for text in ["c1", "c[02468]$", "c\\(3\\|17\\)$"] {
            let grep = format!("--grep={text}");
            let message = LogFilter {
                message: text.into(),
                ..LogFilter::default()
            };
            let label = format!("seed {seed}, {text}");
            joined += check(
                dir,
                message.clone(),
                &["--all", "-i", &grep],
                &["--all"],
                &label,
            )
            .len();
            let topo = LogOptions {
                sort: SortOrder::Topology,
                ..options(message.clone())
            };
            let found = ids(&read_with(&runner(dir), &topo));
            assert_eq!(
                found,
                plain(dir, &["--all", "--topo-order", "-i", &grep]),
                "{label}"
            );

            // Along the first parents only.
            let first = LogFilter {
                first_parent: true,
                ..message.clone()
            };
            let revs = read_with(&runner(dir), &options(first));
            let shown: HashSet<String> = ids(&revs).into_iter().collect();
            assert_eq!(
                ids(&revs),
                plain(dir, &["--all", "--first-parent", "-i", &grep]),
                "{label}"
            );
            let real = walked(dir, &["--all"]);
            for rev in &revs {
                let graph: Vec<String> = rev.graph_parents().iter().map(ObjectId::to_hex).collect();
                let want = nearest(&rev.id.to_hex(), &real, &shown, false, 1);
                assert_eq!(graph, want, "{label}, first parent: {}", rev.subject);
            }

            for file in NAMES {
                if !dir.join(file).exists() {
                    continue;
                }
                let both = LogFilter {
                    paths: vec![file.into()],
                    ..message.clone()
                };
                check(
                    dir,
                    both,
                    &["--all", "--parents", "-i", &grep, "--", file],
                    &["--all", "--parents", "--", file],
                    &format!("{label}, {file}"),
                );
            }
        }
    }
    assert!(joined > 80, "{joined}");
}

#[test]
fn a_long_line_of_hidden_commits_is_crossed() {
    let r = big_repo(20_000);
    let filter = LogFilter {
        message: "number \\(1\\|7\\|20000\\)$".into(),
        ..LogFilter::default()
    };
    let found = read_with(&runner(r.path()), &options(filter));
    let numbers: Vec<&str> = found.iter().map(|r| r.subject.as_str()).collect();
    assert_eq!(
        numbers,
        ["commit number 20000", "commit number 7", "commit number 1"]
    );
    assert_eq!(found[0].graph_parents(), [found[1].id]);
    assert_eq!(found[1].graph_parents(), [found[2].id]);
    let filter = LogFilter {
        message: "number [0-9]*000$".into(),
        ..LogFilter::default()
    };
    let found = read_with(&runner(r.path()), &options(filter));
    assert_eq!(found.len(), 20);
    for pair in found.windows(2) {
        assert_eq!(pair[0].graph_parents(), [pair[1].id]);
    }
    assert!(found[19].graph_parents().is_empty());
}

#[test]
fn earlier_commit_messages() {
    let mut fx = Fx::new();
    fx.git(&["config", "user.name", "Me [x]"]);
    fx.git(&["config", "user.email", "me.you@example.com"]);
    let runner = fx.runner.clone();
    let messages = |mine| previous_commit_messages(&runner, 10, mine).unwrap();
    assert!(messages(false).is_empty());
    fx.change("f", "1\n", "theirs\n\nbody");
    fx.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--author=Me [x] <me.you@example.com>",
        "-m",
        "mine",
    ]);
    fx.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--allow-empty-message",
        "-m",
        "",
    ]);
    assert_eq!(messages(false), ["mine", "theirs\n\nbody"]);
    assert_eq!(messages(true), ["mine"]);
    assert_eq!(
        previous_commit_messages(&fx.runner, 2, false).unwrap(),
        ["mine"]
    );
}
