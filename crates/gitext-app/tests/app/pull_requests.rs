//! "View pull requests", "Create pull request" and "Add upstream remote", against a server of the
//! test on this computer and bare repositories on the disk that stand for GitHub's.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::desktop::Desktop;
use gitext_app::{AppOptions, GitExtApp};

use crate::external::Fake;
use crate::github::{
    Answer, App, PLANTED, Request, Server, Setup, assert_unsaved, assert_unseen, ok, refuse,
    repository,
};
use crate::support::*;

const VIEW: &str = "View pull requests...";
const CREATE: &str = "Create pull requests...";
const UPSTREAM: &str = "Add upstream remote";
const ROW_1: &str = "#1 Add feature";
const ROW_2: &str = "#2 Second change";

/// GitHub's repositories `up/tool`, its fork `octo/tool` (mine) and `dev/tool` with the branch
/// `feature`, and a clone of mine with `origin` and, if asked, `upstream`.
struct World {
    setup: Setup,
    local: PathBuf,
    /// `git diff` of the pull request.
    diff: String,
    /// The tip of `dev/tool`'s `feature`.
    feature: String,
}

impl World {
    fn new(name: &str, upstream: bool) -> Self {
        let setup = Setup::new(name, true, Some(PLANTED));
        let root = setup.root.clone();
        let bare = |owner: &str| root.join(format!("repos/{owner}/tool.git"));
        let up = root.join("work-up");
        std::fs::create_dir_all(&up).unwrap();
        run(&up, &["init", "-q", "-b", "main"]);
        std::fs::write(up.join("a.txt"), "one\ntwo\n").unwrap();
        run(&up, &["add", "a.txt"]);
        run(&up, &["commit", "-q", "-m", "First"]);
        let clone = |from: &PathBuf, to: &PathBuf, bare: bool| {
            let mut args = vec!["clone", "-q"];
            if bare {
                args.push("--bare");
            }
            args.extend([from.to_str().unwrap(), to.to_str().unwrap()]);
            run(&root, &args);
        };
        clone(&up, &bare("up"), true);
        clone(&up, &bare("octo"), true);
        let dev = root.join("work-dev");
        clone(&up, &dev, false);
        run(&dev, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(dev.join("a.txt"), "one\nthree\n").unwrap();
        std::fs::write(dev.join("b.txt"), "new file\n").unwrap();
        run(&dev, &["add", "-A"]);
        run(&dev, &["commit", "-q", "-m", "Add feature"]);
        clone(&dev, &bare("dev"), true);
        let diff = run(&dev, &["diff", "main..feature"]) + "\n";
        let feature = run(&dev, &["rev-parse", "HEAD"]);

        let local = root.join("local");
        clone(&bare("octo"), &local, false);
        let config = |key: &str, value: &str| run(&local, &["config", key, value]);
        config("remote.origin.url", "https://github.com/octo/tool.git");
        let at = format!("url.{}/repos/.insteadOf", root.display());
        config(&at, "https://github.com/");
        run(&local, &["config", "--add", &at, "git@github.com:"]);
        config("user.name", "T");
        config("user.email", "t@example.com");
        if upstream {
            let url = "https://github.com/up/tool.git";
            run(&local, &["remote", "add", "upstream", url]);
        }
        Self {
            setup,
            local,
            diff,
            feature,
        }
    }

    fn app(&self, api: &str, fake: &Fake) -> App {
        self.app_in(api, fake, Vec::new())
    }

    /// [`Self::app`] with more environment for git.
    fn app_in(&self, api: &str, fake: &Fake, env: Vec<(String, std::ffi::OsString)>) -> App {
        let global = self.setup.root.join("gitconfig");
        let mut git_env = vec![("GIT_CONFIG_GLOBAL".to_owned(), global.into())];
        git_env.extend(env);
        let mut app = GitExtApp::with_options(AppOptions {
            git_env,
            desktop: Desktop::of(fake.clone()),
            ..options(Some(&self.setup.conf), Some(&self.local))
        });
        app.set_github_api(api);
        let mut h = harness(app);
        h.set_size(egui::vec2(923.0, 700.0));
        wait_until(&mut h, "the history", loaded);
        h.run();
        h
    }

    /// No file but the credential helper's holds the token; nothing shown or logged does.
    fn assert_token_stayed(&self, h: App) {
        assert_unseen(&h, PLANTED);
        drop(h);
        assert_unsaved(&self.setup.root, PLANTED);
        assert_unsaved(test_home(), PLANTED);
        let _ = std::fs::remove_dir_all(&self.setup.root);
    }
}

fn disabled(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
}

/// Pick `item` from the GitHub menu, once the remotes are read and it can act.
fn pick(h: &mut App, item: &str) {
    click(h, Role::Button, "GitHub");
    wait_for(h, item, |h| {
        has(h, Role::MenuItem, item) && !disabled(h, Role::MenuItem, item)
    });
    click(h, Role::MenuItem, item);
}

fn pull_request(number: u64, title: &str, head: &str, body: &str) -> String {
    format!(
        r#"{{"number":{number},"title":"{title}","body":"{body}","user":{{"login":"dev"}},
"created_at":"2026-12-2{number}T10:00:00Z",
"head":{{"ref":"{head}","sha":"abc","repo":{}}},"base":{{"ref":"main","sha":"def"}}}}"#,
        repository("dev", "tool", true, None)
    )
}

/// The description holds HTML and a remote image, which are only ever text.
const BODY: &str = "Please <script>alert(1)</script>\\r\\n![x](https://tracker.invalid/p.png)";

fn first() -> String {
    pull_request(1, "Add feature", "feature", BODY)
}

fn commits() -> String {
    r#"[{"sha":"0123abc","commit":{"author":{"name":"Dev Eloper","date":"2026-12-20T09:00:00Z"},
"message":"Add feature\n\nThe long story."}}]"#
        .to_owned()
}

fn comments(text: &str) -> String {
    format!(r#"[{{"user":{{"login":"rev"}},"created_at":"2026-12-22T12:00:00Z","body":"{text}"}}]"#)
}

/// `up/tool` has two open pull requests on two pages, the own repository none.
fn pulls(diff: String) -> impl Fn(&Request) -> Answer + Send + Sync + 'static {
    let closed = AtomicBool::new(false);
    let posted = Mutex::new(Vec::<String>::new());
    move |request: &Request| {
        if request.authorization != format!("Bearer {PLANTED}") {
            return refuse(401, "", r#"{"message":"Bad credentials"}"#);
        }
        match request.line.as_str() {
            "GET /user" => ok(r#"{"login":"octo"}"#),
            "GET /repos/octo/tool/pulls?state=open&per_page=100" => ok("[]"),
            "GET /repos/up/tool/pulls?state=open&per_page=100" => Answer {
                status: 200,
                headers: "link: <repos/up/tool/pulls?page=2>; rel=\"next\"\r\n",
                body: if closed.load(Ordering::SeqCst) {
                    "[]".to_owned()
                } else {
                    format!("[{}]", first())
                },
            },
            "GET /repos/up/tool/pulls?page=2" => ok(format!(
                "[{}]",
                pull_request(2, "Second change", "other", "Another")
            )),
            "GET /repos/up/tool/pulls/1/commits?per_page=100" => ok(commits()),
            "GET /repos/up/tool/pulls/2/commits?per_page=100" => ok("[]"),
            "GET /repos/up/tool/issues/1/comments?per_page=100" => {
                let mut all = vec!["Looks good.".to_owned()];
                all.extend(posted.lock().unwrap().iter().cloned());
                let all: Vec<String> = all
                    .iter()
                    .map(|c| comments(c).trim_matches(['[', ']']).to_owned())
                    .collect();
                ok(format!("[{}]", all.join(",")))
            }
            "GET /repos/up/tool/issues/2/comments?per_page=100" => ok(comments("About two.")),
            "GET /repos/up/tool/pulls/1" | "GET /repos/up/tool/pulls/2" => ok(diff.clone()),
            "POST /repos/up/tool/issues/1/comments" => {
                let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
                posted
                    .lock()
                    .unwrap()
                    .push(body["body"].as_str().unwrap().to_owned());
                refuse(201, "", "{}")
            }
            "PATCH /repos/up/tool/pulls/1" => {
                closed.store(true, Ordering::SeqCst);
                ok("{}")
            }
            _ => refuse(404, "", r#"{"message":"Not Found"}"#),
        }
    }
}

fn type_comment(h: &mut App, text: &str) {
    wait_for_label(h, Role::MultilineTextInput, "Comment:");
    h.run();
    h.get_by_role_and_label(Role::MultilineTextInput, "Comment:")
        .click();
    h.step();
    h.get_by_role_and_label(Role::MultilineTextInput, "Comment:")
        .type_text(text);
    h.run();
}

fn comment_box(h: &Harness<'_, GitExtApp>) -> String {
    h.get_by_role_and_label(Role::MultilineTextInput, "Comment:")
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

/// Where the label that contains `part` is drawn, from the top.
fn top_of(h: &App, part: &str) -> f32 {
    let node = h
        .query_all(egui_kittest::kittest::by().role(Role::Label))
        .find(|n| {
            let node = n.accesskit_node();
            node.value()
                .or(node.label())
                .is_some_and(|t| t.contains(part))
        })
        .unwrap_or_else(|| panic!("no {part}"));
    node.rect().top()
}

#[test]
fn the_menu_says_why_an_entry_cannot_act_and_asks_no_server() {
    let server = Server::new(|_: &Request| refuse(500, "", "{}"));
    // No repository.
    let setup = Setup::new("pr-menu", true, Some(PLANTED));
    let mut app = GitExtApp::with_options(options(Some(&setup.conf), None));
    app.set_github_api(&server.url);
    let mut h = harness(app);
    h.run();
    click(&mut h, Role::Button, "GitHub");
    for item in [VIEW, CREATE, UPSTREAM] {
        wait_for_label(&mut h, Role::MenuItem, item);
        assert!(disabled(&h, Role::MenuItem, item), "{item}");
    }
    h.get_by_role_and_label(Role::MenuItem, VIEW).hover();
    h.run();
    label_with(&mut h, "Open a repository first.");
    drop(h);

    // A repository without a remote on GitHub.
    let dir = make_commit_repo("pr-menu-repo");
    run(
        &dir,
        &["remote", "add", "origin", "https://example.com/a/b.git"],
    );
    let mut app = GitExtApp::with_options(options(Some(&setup.conf), Some(&dir)));
    app.set_github_api(&server.url);
    let mut h = harness(app);
    wait_until(&mut h, "the history", loaded);
    h.run();
    click(&mut h, Role::Button, "GitHub");
    wait_for_label(&mut h, Role::MenuItem, VIEW);
    for _ in 0..200 {
        h.step();
        std::thread::sleep(Duration::from_millis(2));
    }
    for item in [VIEW, CREATE, UPSTREAM] {
        assert!(disabled(&h, Role::MenuItem, item), "{item}");
    }
    h.get_by_role_and_label(Role::MenuItem, UPSTREAM).hover();
    h.run();
    label_with(&mut h, "No remote of this repository is on GitHub.");
    assert!(server.lines().is_empty(), "{:?}", server.lines());
    assert_eq!(setup.helper_log("get"), "");

    // Added while the program runs: the menu reads the remotes each time it is opened.
    press_settled(&mut h, Key::Escape);
    run(&dir, &["remote", "add", "hub", "git@github.com:a/b.git"]);
    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::Label, "View Pull Requests");
    let _ = std::fs::remove_dir_all(&setup.root);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pull_requests_are_listed_discussed_commented_and_closed() {
    let world = World::new("pr-view", true);
    let server = Server::new(pulls(world.diff.clone()));
    let fake = Fake::with(&["xdg-open"]);
    let mut h = world.app(&server.url, &fake);
    pick(&mut h, VIEW);
    // The own repository has none: the next remote is shown, with both pages.
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    wait_for_label(&mut h, Role::ListItem, ROW_2);
    wait_for_label(&mut h, Role::Label, "Signed in to github.com as octo.");

    // The diff of the first one and its files.
    wait_for_label(&mut h, Role::ListItem, "a.txt");
    wait_for_label(&mut h, Role::ListItem, "b.txt");
    wait_for(&mut h, "the diff", |h| diff_line(h, "+three").is_some());
    let asked = server.request("GET /repos/up/tool/pulls/1");
    assert_eq!(asked.accept, "application/vnd.github.diff");
    click(&mut h, Role::ListItem, "b.txt");
    wait_for(&mut h, "the new file", |h| {
        diff_line(h, "+new file").is_some()
    });

    // The discussion, in time order and as plain text.
    click(&mut h, Role::Button, "Comments");
    label_with(&mut h, "<script>alert(1)</script>");
    label_with(&mut h, "![x](https://tracker.invalid/p.png)");
    label_with(&mut h, "Looks good.");
    label_with(&mut h, "Commit:  0123abc");
    let order = [
        top_of(&h, "The long story."),
        top_of(&h, "<script>"),
        top_of(&h, "Looks good."),
    ];
    assert!(order[0] < order[1] && order[1] < order[2], "{order:?}");

    assert!(disabled(&h, Role::Button, "Post comment"));
    type_comment(&mut h, "Thanks <b>you</b>");
    click(&mut h, Role::Button, "Post comment");
    label_with(&mut h, "Thanks <b>you</b>");
    wait_for(&mut h, "the box to empty", |h| comment_box(h).is_empty());
    let posted = server.request("POST /repos/up/tool/issues/1/comments");
    assert_eq!(posted.body, r#"{"body":"Thanks <b>you</b>"}"#);

    click(&mut h, Role::Button, "Close pull request");
    wait_for(&mut h, "the pull request to go", |h| {
        !has(h, Role::ListItem, ROW_1) && has(h, Role::ListItem, ROW_2)
    });
    let closed = server.request("PATCH /repos/up/tool/pulls/1");
    assert_eq!(closed.body, r#"{"state":"closed"}"#);
    // Nothing but what was asked for: no image, no page.
    assert!(fake.take().is_empty());
    assert!(server.lines().iter().all(|l| !l.contains("tracker")));
    world.assert_token_stayed(h);
}

#[test]
fn a_pull_request_is_fetched_and_checked_out_from_its_authors_remote() {
    let world = World::new("pr-fetch", true);
    let server = Server::new(pulls(world.diff.clone()));
    let fake = Fake::default();
    // git speaks German: what it refuses is told apart all the same.
    let mut h = world.app_in(&server.url, &fake, german_git());
    let local = world.local.clone();
    let tip = |name: &str| run(&local, &["rev-parse", "--verify", name]);

    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    click(&mut h, Role::Button, "Fetch to pr/ branch");
    wait_for_label(&mut h, Role::Label, "Done");
    assert_eq!(tip("refs/heads/pr/n1_feature"), world.feature);
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::ListItem, ROW_1)
    });

    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    click(&mut h, Role::Button, "Add remote and fetch");
    wait_for_label(&mut h, Role::Label, "Done");
    assert_eq!(
        run(&local, &["config", "remote.dev.url"]),
        "https://github.com/dev/tool.git"
    );
    assert_eq!(tip("refs/heads/dev/feature"), world.feature);
    // By its full name: the tracking reference of the new remote is called alike.
    assert_eq!(
        run(&local, &["symbolic-ref", "HEAD"]),
        "refs/heads/dev/feature"
    );
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::ListItem, ROW_1)
    });

    // The remote of that name is another repository now.
    run(&local, &["checkout", "-q", "main"]);
    run(
        &local,
        &["remote", "set-url", "dev", "https://example.com/x/y.git"],
    );
    run(&local, &["branch", "-q", "-D", "dev/feature"]);
    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    click(&mut h, Role::Button, "Add remote and fetch");
    wait_until(&mut h, "git to end", |app| !app.is_github_busy());
    let log = h.state().process_log().unwrap();
    assert!(log.contains("already exists but it points to"), "{log}");
    assert!(!has_ref(&local, "refs/heads/dev/feature"));
    click(&mut h, Role::Button, "OK");

    // A local pr/ branch with a commit of its own is kept.
    run(&local, &["checkout", "-q", "pr/n1_feature"]);
    run(
        &local,
        &["commit", "-q", "--allow-empty", "--amend", "-m", "Mine"],
    );
    let mine = tip("HEAD");
    run(&local, &["checkout", "-q", "main"]);
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    click(&mut h, Role::Button, "Fetch to pr/ branch");
    wait_until(&mut h, "git to end", |app| !app.is_github_busy());
    let log = h.state().process_log().unwrap();
    assert!(log.contains("Rename or delete it"), "{log}");
    assert_eq!(tip("refs/heads/pr/n1_feature"), mine);
    click(&mut h, Role::Button, "OK");
    world.assert_token_stayed(h);
}

#[test]
fn late_answers_are_dropped_and_a_window_can_close_mid_request() {
    let world = World::new("pr-late", true);
    let hold = Arc::new(AtomicBool::new(true));
    let held = Arc::clone(&hold);
    let route = pulls(world.diff.clone());
    let server = Server::new(move |request: &Request| {
        if request.line.contains("/pulls/1/commits") {
            while held.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        route(request)
    });
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, ROW_2);
    click(&mut h, Role::Button, "Comments");
    wait_for(&mut h, "the slow request", |_| {
        server
            .lines()
            .iter()
            .any(|l| l.contains("/pulls/1/commits"))
    });
    click(&mut h, Role::ListItem, ROW_2);
    label_with(&mut h, "About two.");
    hold.store(false, Ordering::SeqCst);
    for _ in 0..100 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(label_containing(&h, "Looks good.").is_none());
    assert!(label_containing(&h, "About two.").is_some());

    hold.store(true, Ordering::SeqCst);
    click(&mut h, Role::ListItem, ROW_1);
    h.step();
    // The spinner keeps the frames coming: no waiting for rest here.
    h.key_press(Key::Escape);
    h.step();
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::ListItem, ROW_1)
    });
    hold.store(false, Ordering::SeqCst);
    for _ in 0..50 {
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!has(&h, Role::Label, "View Pull Requests"));
    world.assert_token_stayed(h);
}

#[test]
fn what_github_refuses_about_pull_requests_is_said() {
    let world = World::new("pr-errors", true);
    let lists = AtomicUsize::new(0);
    let route = pulls(world.diff.clone());
    let server = Server::new(move |request: &Request| match request.line.as_str() {
        "GET /repos/octo/tool/pulls?state=open&per_page=100" => {
            match lists.fetch_add(1, Ordering::SeqCst) {
                0 => refuse(404, "", r#"{"message":"Not Found"}"#),
                1 => refuse(
                    403,
                    "x-ratelimit-remaining: 0\r\nx-ratelimit-reset: 0\r\n",
                    r#"{"message":"API rate limit exceeded"}"#,
                ),
                _ => ok(format!("[{}]", first())),
            }
        }
        "GET /repos/octo/tool/pulls/1/commits?per_page=100" => {
            refuse(500, "", &format!(r#"{{"message":"{PLANTED}"}}"#))
        }
        "GET /repos/octo/tool/issues/1/comments?per_page=100" => ok("[]"),
        "GET /repos/octo/tool/pulls/1" => refuse(406, "", r#"{"message":"too big"}"#),
        "POST /repos/octo/tool/issues/1/comments" => refuse(
            422,
            "",
            r#"{"message":"Validation Failed","errors":[{"message":"body is too long"}]}"#,
        ),
        "PATCH /repos/octo/tool/pulls/1" => {
            refuse(403, "", r#"{"message":"Resource not accessible"}"#)
        }
        _ => route(request),
    });
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, VIEW);
    label_with(&mut h, "Failed to fetch pull data!");
    label_with(&mut h, "GitHub has nothing there");
    click(&mut h, Role::Button, "Try again");
    label_with(&mut h, "rate limit is reached");
    click(&mut h, Role::Button, "Try again");
    wait_for_label(&mut h, Role::ListItem, ROW_1);
    label_with(&mut h, "Failed to load diff data!");
    click(&mut h, Role::Button, "Comments");
    label_with(&mut h, "Could not load discussion!");
    label_with(&mut h, "status 500");
    type_comment(&mut h, "Kept text");
    click(&mut h, Role::Button, "Post comment");
    label_with(&mut h, "Failed to post discussion item!");
    label_with(&mut h, "body is too long");
    assert_eq!(comment_box(&h), "Kept text");
    click(&mut h, Role::Button, "Close pull request");
    label_with(&mut h, "Failed to close pull request!");
    label_with(&mut h, "check the scopes of the token");
    assert!(has(&h, Role::ListItem, ROW_1));
    assert_unseen(&h, PLANTED);
    press_settled(&mut h, Key::Escape);

    // A patch nobody can read, and nobody there at all.
    let silent = Server::new(|request: &Request| match request.line.as_str() {
        "GET /user" => ok(r#"{"login":"octo"}"#),
        "GET /repos/octo/tool/pulls?state=open&per_page=100" => ok(format!("[{}]", first())),
        "GET /repos/octo/tool/pulls/1" => ok("<html>"),
        _ => ok("[]"),
    });
    drop(h);
    let mut h = world.app(&silent.url, &Fake::default());
    pick(&mut h, VIEW);
    label_with(&mut h, "Unable to understand patch");
    drop(h);
    // Nothing listens there.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let offline = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let mut h = world.app(&offline, &Fake::default());
    pick(&mut h, VIEW);
    label_with(&mut h, "Could not reach GitHub");
    world.assert_token_stayed(h);
}

/// `up/tool` with the branch `main`, the own `octo/tool` with `feature` and `main`.
fn creating(request: &Request, tries: &AtomicUsize) -> Answer {
    match request.line.as_str() {
        "GET /user" => ok(r#"{"login":"octo"}"#),
        "GET /repos/up/tool/branches?per_page=100" => ok(r#"[{"name":"main"},{"name":"-x"}]"#),
        "GET /repos/octo/tool/branches?per_page=100" => {
            ok(r#"[{"name":"main"},{"name":"feature"}]"#)
        }
        "GET /repos/up/tool" | "GET /repos/octo/tool" => ok(r#"{"name":"tool",
"owner":{"login":"up"},"default_branch":"main"}"#),
        "POST /repos/up/tool/pulls" => {
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                refuse(
                    422,
                    "",
                    r#"{"message":"Validation Failed",
"errors":[{"message":"A pull request already exists for octo:feature."}]}"#,
                )
            } else {
                refuse(
                    201,
                    "",
                    r#"{"number":7,"html_url":"https://evil.invalid/"}"#,
                )
            }
        }
        _ => refuse(404, "", r#"{"message":"Not Found"}"#),
    }
}

/// The local branch `feature`, pushed to `origin`, with a template for pull requests.
fn with_feature(world: &World) {
    let local = &world.local;
    run(local, &["checkout", "-q", "-b", "feature"]);
    std::fs::create_dir_all(local.join(".github")).unwrap();
    std::fs::write(
        local.join(".github/PULL_REQUEST_TEMPLATE.md"),
        "## What\r\n\r\nTemplate text\r\n",
    )
    .unwrap();
    std::fs::write(local.join("c.txt"), "c\n").unwrap();
    run(local, &["add", "-A"]);
    run(local, &["commit", "-q", "-m", "Teach it to fly"]);
    run(local, &["push", "-q", "-u", "origin", "feature"]);
}

#[test]
fn a_pull_request_is_created_from_the_menu_with_the_fields_filled_in() {
    let world = World::new("pr-create", true);
    with_feature(&world);
    let tries = AtomicUsize::new(0);
    let server = Server::new(move |r: &Request| creating(r, &tries));
    let fake = Fake::with(&["xdg-open"]);
    let mut h = world.app(&server.url, &fake);
    pick(&mut h, CREATE);
    wait_for(&mut h, "the title", |h| {
        has(h, Role::TextInput, "Title:") && value_of(h, "Title:") == "Teach it to fly"
    });
    let combo = |h: &App, label: &str| {
        h.get_by_role_and_label(Role::ComboBox, label)
            .accesskit_node()
            .value()
            .unwrap_or_default()
    };
    assert_eq!(combo(&h, "Target repository:"), "up/tool");
    assert_eq!(combo(&h, "Your branch:"), "feature");
    assert_eq!(combo(&h, "Target branch:"), "main");
    let body = h
        .get_by_role_and_label(Role::MultilineTextInput, "Body:")
        .accesskit_node()
        .value()
        .unwrap_or_default();
    assert_eq!(body, "## What\n\nTemplate text\n");

    replace_text(&mut h, "Title:", "  ");
    click(&mut h, Role::Button, "Create");
    label_with(&mut h, "You must specify a title.");
    assert!(server.lines().iter().all(|l| !l.starts_with("POST")));
    replace_text(&mut h, "Title:", "Flying");
    click(&mut h, Role::Button, "Create");
    label_with(&mut h, "Failed to create pull request.");
    label_with(&mut h, "A pull request already exists");
    click(&mut h, Role::Button, "Create");
    wait_for_label(&mut h, Role::Label, "Done");
    label_with(&mut h, "Pull request #7 was created.");
    let sent: serde_json::Value =
        serde_json::from_str(&server.request("POST /repos/up/tool/pulls").body).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({
            "title": "Flying",
            "head": "octo:feature",
            "base": "main",
            "body": "## What\n\nTemplate text",
        })
    );
    // The address is made here: what the server claims is not opened.
    let url = "https://github.com/up/tool/pull/7";
    click(&mut h, Role::Link, url);
    let opened: Vec<String> = fake.take().into_iter().flat_map(|l| l.1).collect();
    assert_eq!(opened, [url]);
    assert!(!has(&h, Role::Button, "Create"));
    world.assert_token_stayed(h);
}

#[test]
fn creating_without_a_repository_of_somebody_else_says_so() {
    let world = World::new("pr-own-only", false);
    let tries = AtomicUsize::new(0);
    let server = Server::new(move |r: &Request| creating(r, &tries));
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, CREATE);
    wait_until(&mut h, "the message", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    assert!(text.contains("Please clone GitHub repository"), "{text}");
    world.assert_token_stayed(h);
}

#[test]
fn the_push_dialog_opens_create_pull_request_after_a_successful_push() {
    let world = World::new("pr-push", true);
    with_feature(&world);
    let local = world.local.clone();
    std::fs::write(local.join("c.txt"), "cc\n").unwrap();
    run(&local, &["commit", "-q", "-am", "Fly higher"]);
    let tries = AtomicUsize::new(0);
    let server = Server::new(move |r: &Request| creating(r, &tries));
    let mut h = world.app(&server.url, &Fake::default());
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Link, "Show options");
    let check = "Create pull request after push";
    click(&mut h, Role::CheckBox, check);
    assert!(server.lines().is_empty());
    click(&mut h, Role::Button, "Push");
    wait_for_label(&mut h, Role::Label, "Done");
    // Only once the process window is closed.
    assert!(server.lines().is_empty());
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the title", |h| {
        has(h, Role::TextInput, "Title:") && value_of(h, "Title:") == "Fly higher"
    });
    let origin = world.setup.root.join("repos/octo/tool.git");
    assert_eq!(
        run(&origin, &["log", "-1", "--format=%s", "feature"]),
        "Fly higher"
    );
    world.assert_token_stayed(h);

    // Without a remote on GitHub the box is greyed.
    let dir = make_commit_repo("pr-push-plain");
    run(
        &dir,
        &["remote", "add", "origin", "https://example.com/a/b.git"],
    );
    let mut h = open_app(&dir);
    press(&mut h, Modifiers::COMMAND, Key::ArrowUp);
    click(&mut h, Role::Link, "Show options");
    wait_for_label(&mut h, Role::CheckBox, check);
    assert!(disabled(&h, Role::CheckBox, check));
    let _ = std::fs::remove_dir_all(&dir);
}

/// What GitHub says of `octo/tool`: a fork of `up/tool`, or none.
fn forked(fork: bool) -> impl Fn(&Request) -> Answer + Send + Sync + 'static {
    move |request: &Request| match request.line.as_str() {
        "GET /user" => ok(r#"{"login":"octo"}"#),
        "GET /repos/octo/tool" => ok(repository("octo", "tool", fork, fork.then_some("up"))),
        _ => refuse(404, "", r#"{"message":"Not Found"}"#),
    }
}

fn message_of(h: &mut App) -> String {
    wait_until(h, "the message", |app| app.message_text().is_some());
    let text = h.state().message_text().unwrap().to_owned();
    click(h, Role::Button, "OK");
    text
}

#[test]
fn the_parent_of_the_fork_is_added_as_upstream_and_fetched() {
    let world = World::new("pr-upstream", false);
    let server = Server::new(forked(true));
    let mut h = world.app(&server.url, &Fake::default());
    let local = world.local.clone();
    pick(&mut h, UPSTREAM);
    wait_for_label(&mut h, Role::Label, "Done");
    assert_eq!(
        run(&local, &["config", "remote.upstream.url"]),
        "https://github.com/up/tool.git"
    );
    assert!(has_ref(&local, "refs/remotes/upstream/main"));
    click(&mut h, Role::Button, "OK");
    wait_for(&mut h, "the window to close", |h| {
        !has(h, Role::Label, "Done")
    });

    // Again: it is there, and no server is asked.
    let before = server.lines().len();
    pick(&mut h, UPSTREAM);
    let text = message_of(&mut h);
    assert!(text.contains("\"upstream\" already exists"), "{text}");
    assert_eq!(server.lines().len(), before);

    // Under another name too.
    run(&local, &["remote", "rename", "upstream", "parent"]);
    pick(&mut h, UPSTREAM);
    let text = message_of(&mut h);
    assert!(
        text.contains("\"parent\" already points at up/tool"),
        "{text}"
    );
    assert!(run(&local, &["remote"]).lines().all(|r| r != "upstream"));
    world.assert_token_stayed(h);
}

#[test]
fn a_repository_that_is_no_fork_and_errors_are_said() {
    let world = World::new("pr-upstream-none", false);
    let server = Server::new(forked(false));
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, UPSTREAM);
    let text = message_of(&mut h);
    assert!(text.contains("octo/tool is not a fork"), "{text}");
    drop(h);

    let server = Server::new(|request: &Request| match request.line.as_str() {
        "GET /user" => ok(r#"{"login":"octo"}"#),
        _ => refuse(404, "", r#"{"message":"Not Found"}"#),
    });
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, UPSTREAM);
    let text = message_of(&mut h);
    assert!(text.contains("GitHub has nothing there"), "{text}");
    assert_eq!(run(&world.local, &["remote"]), "origin");
    drop(h);

    // A refused token asks for another one, in the window.
    let server = Server::new(|_: &Request| refuse(401, "", r#"{"message":"Bad credentials"}"#));
    let mut h = world.app(&server.url, &Fake::default());
    pick(&mut h, UPSTREAM);
    label_with(&mut h, "GitHub refused the token");
    wait_for_label(&mut h, Role::PasswordInput, "Access token");
    click(&mut h, Role::Button, "Cancel");
    assert!(!has(&h, Role::PasswordInput, "Access token"));
    world.assert_token_stayed(h);
}

/// The dialog and the named controls lie between the sides of the window.
fn assert_fits(h: &Harness<'_, GitExtApp>, id: &'static str, controls: &[(Role, &str)]) {
    let width = f64::from(h.ctx.content_rect().width());
    let area = h
        .ctx
        .memory(|m| m.area_rect(egui::Id::unique(id)))
        .expect("the dialog");
    assert!(
        area.left() >= -0.5 && f64::from(area.right()) <= width + 0.5,
        "{area:?}"
    );
    for (role, label) in controls {
        // The dialog comes after the window behind it, which may have a control of the name.
        let rect = h
            .query_all_by_role_and_label(*role, label)
            .last()
            .unwrap_or_else(|| panic!("no {label}"))
            .accesskit_node()
            .bounding_box()
            .unwrap();
        assert!(
            rect.x0 >= -0.5 && rect.x1 <= width + 0.5,
            "{label}: {rect:?}"
        );
    }
}

#[test]
fn the_windows_fit_the_narrowest_window() {
    let world = World::new("pr-narrow", true);
    with_feature(&world);
    let route = pulls(world.diff.clone());
    let tries = AtomicUsize::new(0);
    let server = Server::new(move |r: &Request| {
        let pulls = r.line.starts_with("GET /repos/up/tool/pulls")
            || r.line.starts_with("GET /repos/up/tool/issues")
            || r.line.starts_with("GET /repos/octo/tool/pulls");
        if pulls { route(r) } else { creating(r, &tries) }
    });
    let mut h = world.app(&server.url, &Fake::default());
    // The smallest the program's window can be.
    h.set_size(egui::vec2(480.0, 320.0));
    h.run();
    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, ROW_2);
    wait_for_label(&mut h, Role::ListItem, "b.txt");
    h.run();
    let id = "github_pull_requests";
    assert_fits(
        &h,
        id,
        &[
            (Role::ComboBox, "Choose repository:"),
            (Role::Button, "Fetch to pr/ branch"),
            (Role::Button, "Add remote and fetch"),
            (Role::Button, "Close pull request"),
            (Role::ListItem, ROW_1),
            (Role::ListItem, "b.txt"),
            (Role::Button, "Comments"),
        ],
    );
    h.get_by_role_and_label(Role::Button, "Comments").click();
    label_with(&mut h, "Looks good.");
    h.run();
    assert_fits(
        &h,
        id,
        &[
            (Role::MultilineTextInput, "Comment:"),
            (Role::Button, "Post comment"),
            (Role::Button, "Refresh"),
        ],
    );
    press_settled(&mut h, Key::Escape);

    pick(&mut h, CREATE);
    wait_for(&mut h, "the title", |h| {
        has(h, Role::TextInput, "Title:") && value_of(h, "Title:") == "Teach it to fly"
    });
    h.run();
    assert_fits(
        &h,
        "github_create_pr",
        &[
            (Role::ComboBox, "Target repository:"),
            (Role::ComboBox, "Your branch:"),
            (Role::ComboBox, "Target branch:"),
            (Role::TextInput, "Title:"),
            (Role::MultilineTextInput, "Body:"),
            (Role::Button, "Create"),
        ],
    );
    world.assert_token_stayed(h);
}

#[test]
fn a_long_list_of_pull_requests_shows_them_below_one_another_and_scrolls() {
    let world = World::new("pr-long", true);
    let server = Server::new(|request: &Request| match request.line.as_str() {
        "GET /user" => ok(r#"{"login":"octo"}"#),
        "GET /repos/octo/tool/pulls?state=open&per_page=100" => ok("[]"),
        "GET /repos/up/tool/pulls?state=open&per_page=100" => {
            let all: Vec<String> = (1..=24)
                .map(|n| {
                    let one = pull_request(1, &format!("Change {n}"), "feature", "");
                    one.replacen("\"number\":1", &format!("\"number\":{n}"), 1)
                })
                .collect();
            ok(format!("[{}]", all.join(",")))
        }
        _ => refuse(404, "", r#"{"message":"Not Found"}"#),
    });
    let fake = Fake::default();
    let mut h = world.app(&server.url, &fake);
    pick(&mut h, VIEW);
    wait_for_label(&mut h, Role::ListItem, "#1 Change 1");
    h.run();
    let row = |h: &App, n: u32| {
        let label = format!("#{n} Change {n}");
        h.query_by_role_and_label(Role::ListItem, &label)
            .map(|node| node.rect())
    };
    let first = row(&h, 1).expect("the first row");
    let mut above = first;
    for n in 2..=4 {
        let rect = row(&h, n).unwrap_or_else(|| panic!("no row {n}"));
        assert!(rect.top() >= above.bottom() - 0.5, "row {n}: {rect:?}");
        assert_eq!(rect.left(), first.left(), "row {n}");
        above = rect;
    }
    // The wheel moves the list.
    h.event(egui::Event::PointerMoved(first.center()));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -2000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    for _ in 0..60 {
        h.step();
    }
    let last = row(&h, 24).expect("the last row after scrolling");
    assert!(
        last.top() < first.top() + 2000.0 && row(&h, 1).is_none(),
        "{last:?}"
    );
    world.assert_token_stayed(h);
}
