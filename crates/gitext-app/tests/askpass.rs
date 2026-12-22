//! The askpass round trip through the real `gitextrust` binary: git and OpenSSH start it to ask
//! for a user name, a password and a passphrase, and the running operation answers.
//!
//! No network and no display: the HTTP remote is a small server on the loopback interface, the
//! "ssh" remote a script that lets `ssh-keygen` ask for the passphrase of a key.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gitext_git::{
    FetchOptions, GitError, GitRunner, ProgressEvent, Prompt, RemoteContext, RemoteResult, fetch,
};

const BINARY: &str = env!("CARGO_BIN_EXE_gitextrust");
/// `alice:s3cret`.
const AUTHORIZATION: &str = "Basic YWxpY2U6czNjcmV0";

/// A directory with a bare `repo.git` holding one commit and an empty work repository `work`.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "gitextrust-askpass-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("seed")).unwrap();
        let fixture = Fixture { root };
        git(
            &fixture.root,
            &["init", "-q", "--bare", "-b", "main", "repo.git"],
        );
        git(&fixture.root, &["init", "-q", "-b", "main", "work"]);
        let seed = fixture.root.join("seed");
        git(&seed, &["init", "-q", "-b", "main"]);
        git(&seed, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&seed, &["push", "-q", "../repo.git", "main"]);
        // For HTTP without a git server behind it.
        git(&fixture.root.join("repo.git"), &["update-server-info"]);
        fixture
    }

    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// A runner that sees no askpass helper of the developer's own.
    fn runner(&self) -> GitRunner {
        self.plain_runner()
            .with_env("GIT_ASKPASS", "")
            .with_env("SSH_ASKPASS", "")
    }

    /// A runner that takes `GIT_ASKPASS` and `SSH_ASKPASS` from the environment.
    fn plain_runner(&self) -> GitRunner {
        GitRunner::new(self.work())
            .with_env("HOME", &self.root)
            .with_env("GIT_CONFIG_GLOBAL", "/dev/null")
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
            .with_env("LC_ALL", "C")
            .with_env("no_proxy", "127.0.0.1")
            // The helper must not want a window.
            .with_env("DISPLAY", "")
            .with_env("WAYLAND_DISPLAY", "")
    }

    fn fetched(&self) -> bool {
        !git(&self.work(), &["for-each-ref", "refs/remotes/origin"]).is_empty()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ada Author")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Carl Committer")
        .env("GIT_COMMITTER_EMAIL", "carl@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Serves the files of `root` over HTTP behind basic authentication ("dumb" git HTTP).
/// Returns the port.
fn serve(root: PathBuf) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let root = root.clone();
            std::thread::spawn(move || answer(stream, &root));
        }
    });
    port
}

fn answer(mut stream: TcpStream, root: &Path) -> Option<()> {
    let mut lines = BufReader::new(stream.try_clone().ok()?).lines();
    let request = lines.next()?.ok()?;
    let path = request.split(' ').nth(1)?.split('?').next()?.to_owned();
    let mut authorised = false;
    for line in lines {
        let line = line.ok()?;
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            authorised |=
                name.eq_ignore_ascii_case("authorization") && value.trim() == AUTHORIZATION;
        }
    }
    let file = std::fs::read(root.join(path.trim_start_matches('/')));
    let (status, body) = match file {
        _ if !authorised => (
            "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"",
            Vec::new(),
        ),
        Ok(body) => ("200 OK", body),
        Err(_) => ("404 Not Found", Vec::new()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(&body).ok()
}

/// Fetches with the application binary as askpass program. `on_prompt` gets every question.
fn fetch_asking(
    runner: &GitRunner,
    context: &RemoteContext,
    mut on_prompt: impl FnMut(Prompt),
) -> Result<RemoteResult, GitError> {
    // A broken helper must fail the test, not hang it.
    let watchdog = context.cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(60));
        watchdog.cancel();
    });
    fetch(runner, &FetchOptions::default(), context, |event| {
        if let ProgressEvent::Prompt(prompt) = event {
            on_prompt(prompt);
        }
    })
}

fn context() -> RemoteContext {
    RemoteContext {
        askpass: Some(BINARY.into()),
        ..RemoteContext::default()
    }
}

#[test]
fn user_name_and_password_for_an_http_remote() {
    let fixture = Fixture::new("http");
    let port = serve(fixture.root.clone());
    let url = format!("http://127.0.0.1:{port}/repo.git");
    git(&fixture.work(), &["remote", "add", "origin", &url]);
    let runner = fixture.runner();

    // Declined.
    let mut asked = 0;
    let result = fetch_asking(&runner, &context(), |prompt| {
        asked += 1;
        prompt.reply.cancel();
    })
    .unwrap();
    assert!(asked >= 1);
    assert!(!result.success());
    assert!(
        result.output_log.contains("could not read Username"),
        "{}",
        result.output_log
    );

    // Wrong password.
    let result = fetch_asking(&runner, &context(), |prompt| {
        let answer = if prompt.is_secret { "wrong" } else { "alice" };
        prompt.reply.answer(answer.into());
    })
    .unwrap();
    assert!(!result.success());
    assert!(
        result.output_log.contains("Authentication failed"),
        "{}",
        result.output_log
    );
    assert!(!fixture.fetched());

    let mut asked = Vec::new();
    let result = fetch_asking(&runner, &context(), |prompt| {
        asked.push((prompt.text.clone(), prompt.is_secret));
        let answer = if prompt.is_secret { "s3cret" } else { "alice" };
        prompt.reply.answer(answer.into());
    })
    .unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(
        asked,
        [
            (format!("Username for 'http://127.0.0.1:{port}': "), false),
            (
                format!("Password for 'http://alice@127.0.0.1:{port}': "),
                true
            ),
        ]
    );
    assert!(fixture.fetched());
    assert!(!result.output_log.contains("s3cret"));
}

#[test]
fn cancelling_while_a_question_is_open() {
    let fixture = Fixture::new("cancel");
    let port = serve(fixture.root.clone());
    let url = format!("http://127.0.0.1:{port}/repo.git");
    git(&fixture.work(), &["remote", "add", "origin", &url]);

    let context = context();
    let mut open = None;
    let result = fetch_asking(&fixture.runner(), &context, |prompt| {
        context.cancel.cancel();
        open = Some(prompt);
    });
    assert!(matches!(result, Err(GitError::Cancelled)), "{result:?}");
    // The dialog is answered after the fact: nothing happens.
    open.expect("a question").reply.answer("alice".into());
}

/// An `origin` over a script that stands in for ssh: unlock a key, then run the command git
/// wants on the "server". Returns the script.
fn fake_ssh(fixture: &Fixture) -> PathBuf {
    let key = fixture.root.join("key");
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "open sesame", "-f"])
        .arg(&key)
        .status()
        .expect("ssh-keygen");
    assert!(made.success());
    let ssh = fixture.root.join("ssh");
    let script = format!(
        "#!/bin/sh\nssh-keygen -y -f '{}' >/dev/null || exit 255\neval \"$2\"\n",
        key.display()
    );
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let url = format!("ssh://host{}/repo.git", fixture.root.display());
    git(&fixture.work(), &["remote", "add", "origin", &url]);
    ssh
}

#[test]
fn passphrase_asked_by_openssh() {
    let fixture = Fixture::new("ssh");
    let ssh = fake_ssh(&fixture);
    let runner = fixture
        .runner()
        .with_env("GIT_SSH_COMMAND", format!("'{}'", ssh.display()))
        .with_env("GIT_SSH_VARIANT", "simple");

    let mut asked = Vec::new();
    let result = fetch_asking(&runner, &context(), |prompt| {
        asked.push((prompt.text.clone(), prompt.is_secret));
        prompt.reply.answer("open sesame".into());
    })
    .unwrap();
    assert!(result.success(), "{}", result.output_log);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].0.starts_with("Enter passphrase"), "{asked:?}");
    assert!(asked[0].1);
    assert!(fixture.fetched());
}

/// A helper of the user's own that answers like `alice`.
fn own_helper(root: &Path) -> PathBuf {
    let path = root.join("own-askpass");
    let script = "#!/bin/sh\ncase \"$1\" in\nUsername*) echo alice ;;\n\
                  *passphrase*) echo open sesame ;;\n*) echo s3cret ;;\nesac\n";
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn a_helper_of_the_users_is_left_alone() {
    for way in ["GIT_ASKPASS", "SSH_ASKPASS", "core.askPass"] {
        let fixture = Fixture::new(way);
        let port = serve(fixture.root.clone());
        let url = format!("http://127.0.0.1:{port}/repo.git");
        git(&fixture.work(), &["remote", "add", "origin", &url]);
        let helper = own_helper(&fixture.root);
        let helper = helper.to_str().unwrap();
        // Not `runner()`: its empty `GIT_ASKPASS` would hide the other two from git.
        let mut runner = fixture.plain_runner();
        if way == "core.askPass" {
            git(&fixture.work(), &["config", way, helper]);
        } else {
            runner = runner.with_env(way, helper);
        }
        let mut asked = Vec::new();
        let result = fetch_asking(&runner, &context(), |prompt| {
            asked.push(prompt.text.clone());
            prompt.reply.cancel();
        })
        .unwrap();
        assert!(asked.is_empty(), "{way}: {asked:?}");
        assert!(result.success(), "{way}: {}", result.output_log);
        assert!(fixture.fetched(), "{way}");
    }
}

/// An HTTP remote does not ask ssh: `GIT_ASKPASS` alone leaves ssh's questions to the program,
/// and `SSH_ASKPASS` takes them away.
#[test]
fn ssh_asks_the_helper_in_ssh_askpass_only() {
    for (way, ours) in [("GIT_ASKPASS", true), ("SSH_ASKPASS", false)] {
        let fixture = Fixture::new(&format!("ssh-{way}"));
        let ssh = fake_ssh(&fixture);
        let helper = own_helper(&fixture.root);
        let runner = fixture
            .plain_runner()
            .with_env("SSH_ASKPASS", "")
            .with_env("GIT_SSH_COMMAND", format!("'{}'", ssh.display()))
            .with_env("GIT_SSH_VARIANT", "simple")
            .with_env(way, helper);
        let mut asked = 0;
        let result = fetch_asking(&runner, &context(), |prompt| {
            asked += 1;
            prompt.reply.answer("open sesame".into());
        })
        .unwrap();
        assert!(result.success(), "{way}: {}", result.output_log);
        assert_eq!(asked, usize::from(ours), "{way}");
    }
}

#[test]
fn an_option_is_not_a_question() {
    let out = Command::new(BINARY)
        .arg("--version")
        .env("GITEXTRUST_ASKPASS_SOCKET", "/nowhere")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("gitextrust "), "{text}");
}
