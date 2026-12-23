//! Tags: create, delete, push, delete on a remote, and read an annotated tag.
//!
//! Port of `FormCreateTag`, `FormDeleteTag`, `GitTagController`, `Commands.CreateTag/PushTag`
//! and `GitModule.DeleteTag`. The list of tags is in [`RefsSnapshot`](crate::RefsSnapshot).
//!
//! The local functions block until git is done. [`push_tag`], [`push_all_tags`] and
//! [`delete_remote_tag`] are [`push`](fn@crate::push): progress on the calling thread,
//! credentials and cancelling through [`RemoteContext`], and a rejected push is not an `Err`
//! (see [`PushResult`]). Mistakes this module finds itself are [`GitError::Io`] with
//! [`InvalidInput`](io::ErrorKind::InvalidInput); what git refuses is [`GitError::Failed`].
//!
//! What differs from GE:
//!
//! * The message goes to git's stdin (GE writes a `TAGMESSAGE` file) and is kept as typed:
//!   `--cleanup=whitespace`, where git would drop the lines starting with `#`.
//! * A lightweight tag passes `--no-sign`: with `tag.gpgSign` git would otherwise turn it into
//!   an annotated tag and open an editor for its message.

use std::io;

use crate::branch::DeleteReport;
use crate::commit::printed;
use crate::error::{GitError, Result};
use crate::object_id::ObjectId;
use crate::progress::ProgressEvent;
use crate::remote::{ForceMode, PushOptions, PushResult, RemoteContext, push};
use crate::runner::GitRunner;

/// The kind of tag to create (GE's `TagOperation`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TagKind {
    /// Just a ref to the commit.
    #[default]
    Lightweight,
    /// A tag object with a message; signed too if `tag.gpgSign` says so.
    Annotated,
    /// Signed, with `key` or else git's default (`user.signingkey`, `gpg.format`). gpg asks for
    /// a passphrase through its agent; without a graphical pinentry signing fails.
    Signed {
        /// Key id, or for SSH signing the key.
        key: Option<String>,
    },
}

/// Options of [`create_tag`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CreateTag {
    /// Without `refs/tags/`.
    pub name: String,
    /// A revision naming the commit to tag.
    pub target: String,
    /// Lightweight, annotated or signed.
    pub kind: TagKind,
    /// Ignored for a lightweight tag.
    pub message: String,
    /// `-f`: move an existing tag.
    pub force: bool,
}

/// Who made an annotated tag, when and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagAnnotation {
    /// Empty in very old tags.
    pub tagger_name: String,
    /// Without the angle brackets.
    pub tagger_email: String,
    /// Seconds since the epoch; 0 if unknown.
    pub time: i64,
    /// The whole message, without the signature.
    pub message: String,
    /// It carries a signature. **Not verified.**
    pub signed: bool,
}

/// What [`tag_details`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagDetails {
    /// Without `refs/tags/`.
    pub name: String,
    /// What the ref points to: the tag object, or the commit of a lightweight tag.
    pub object: ObjectId,
    /// What is tagged, through any chain of tag objects.
    pub target: ObjectId,
    /// `None` for a lightweight tag.
    pub annotation: Option<TagAnnotation>,
}

fn invalid(message: impl Into<String>) -> GitError {
    GitError::Io(io::Error::new(io::ErrorKind::InvalidInput, message.into()))
}

/// The trimmed name, if it can be a tag.
fn check_name(runner: &GitRunner, name: &str) -> Result<std::result::Result<String, String>> {
    let name = name.trim();
    if name.is_empty() {
        return Ok(Err("Enter tag name.".into()));
    }
    // git allows a tag `HEAD`, which then makes `HEAD` ambiguous.
    let bad = || Ok(Err(format!("“{name}” is not valid tag name.")));
    if name.starts_with('-') || name == "HEAD" || name.contains('\0') {
        return bad();
    }
    let full = format!("refs/tags/{name}");
    if !runner.run(["check-ref-format", &full])?.success() {
        return bad();
    }
    Ok(Ok(name.to_owned()))
}

fn name(runner: &GitRunner, name: &str) -> Result<String> {
    check_name(runner, name)?.map_err(invalid)
}

/// Checks a name for a new tag: the trimmed name, or why it cannot be used (badly formed,
/// exists, or in the way of another tag as `a` and `a/b` are). [`create_tag`] with `force`
/// may still overwrite an existing tag.
pub fn validate_tag_name(runner: &GitRunner, name: &str) -> std::result::Result<String, String> {
    let name = check_name(runner, name).map_err(|e| e.to_string())??;
    let top = name.split_once('/').map_or(name.as_str(), |(top, _)| top);
    let pattern = format!("refs/tags/{top}");
    let out = runner
        .run_ok(["for-each-ref", "--format=%(refname)", &pattern])
        .map_err(|e| e.to_string())?;
    let under = |path: &str, dir: &str| {
        path.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    let text = out.stdout_lossy();
    for other in text.lines().filter_map(|l| l.strip_prefix("refs/tags/")) {
        if other == name {
            return Err(format!("a tag named '{name}' already exists"));
        }
        if under(other, &name) || under(&name, other) {
            return Err(format!(
                "a tag named '{other}' exists; cannot create '{name}'"
            ));
        }
    }
    Ok(name)
}

/// `Commands.CreateTag`.
fn create_args(options: &CreateTag, name: &str, commit: &str) -> Result<Vec<String>> {
    let mut args = vec!["tag".to_owned()];
    if options.force {
        args.push("-f".into());
    }
    match &options.kind {
        TagKind::Lightweight => args.push("--no-sign".into()),
        TagKind::Annotated => args.push("-a".into()),
        TagKind::Signed { key: None } => args.push("-s".into()),
        TagKind::Signed { key: Some(key) } => {
            let key = key.trim();
            if key.is_empty() {
                return Err(invalid("no signing key given"));
            }
            args.push(format!("--local-user={key}"));
        }
    }
    if options.kind != TagKind::Lightweight {
        args.extend(["--cleanup=whitespace", "--file=-"].map(str::to_owned));
    }
    args.extend(["--".to_owned(), name.to_owned(), commit.to_owned()]);
    Ok(args)
}

/// Creates a tag. Returns what git printed (`Updated tag ...` after a forced move).
pub fn create_tag(runner: &GitRunner, options: &CreateTag) -> Result<String> {
    let name = name(runner, &options.name)?;
    let spec = format!("{}^{{commit}}", options.target);
    let found = runner.run([
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &spec,
    ])?;
    let commit: ObjectId = found
        .stdout_lossy()
        .trim()
        .parse()
        .map_err(|_| invalid(format!("'{}' does not name a commit", options.target)))?;
    let args = create_args(options, &name, &commit.to_hex())?;
    let out = runner
        .clone()
        .with_read_only(false)
        .run_ok_with_input_detached(&args, options.message.as_bytes())?;
    Ok(printed(&out))
}

/// Deletes local tags, one by one; the report says which git kept and why.
pub fn delete_tags<S: AsRef<str>>(runner: &GitRunner, names: &[S]) -> Result<DeleteReport> {
    let writer = runner.clone().with_read_only(false);
    let mut report = DeleteReport::default();
    for tag in names {
        let tag = tag.as_ref();
        let out = writer.run(["tag", "-d", "--", tag])?;
        if out.success() {
            report.deleted.push(tag.to_owned());
        } else {
            report.refused.push((tag.to_owned(), out.stderr_lossy()));
        }
    }
    Ok(report)
}

/// Pushes one tag (`Commands.PushTag`). `force` moves a tag that exists on the remote.
pub fn push_tag(
    runner: &GitRunner,
    remote: &str,
    tag: &str,
    force: ForceMode,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    // A checked name cannot be a wildcard refspec.
    let full = format!("refs/tags/{}", name(runner, tag)?);
    let options = PushOptions {
        remote: remote.to_owned(),
        refspecs: vec![(full.clone(), full)],
        force,
        ..PushOptions::default()
    };
    push(runner, &options, context, on_event)
}

/// Pushes all tags (`push --tags`).
pub fn push_all_tags(
    runner: &GitRunner,
    remote: &str,
    force: ForceMode,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let options = PushOptions {
        remote: remote.to_owned(),
        tags: true,
        force,
        ..PushOptions::default()
    };
    push(runner, &options, context, on_event)
}

/// Deletes a tag on `remote`; the local one stays. git also succeeds if the remote has no such
/// tag.
pub fn delete_remote_tag(
    runner: &GitRunner,
    remote: &str,
    tag: &str,
    context: &RemoteContext,
    on_event: impl FnMut(ProgressEvent),
) -> Result<PushResult> {
    let options = PushOptions {
        remote: remote.to_owned(),
        delete: vec![format!("refs/tags/{}", name(runner, tag)?)],
        ..PushOptions::default()
    };
    push(runner, &options, context, on_event)
}

/// Reads a local tag: what it points to and, if annotated, the tagger, date and message.
pub fn tag_details(runner: &GitRunner, tag: &str) -> Result<TagDetails> {
    let name = name(runner, tag)?;
    let resolve = |spec: String| -> Result<ObjectId> {
        let out = runner.run([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ])?;
        out.stdout_lossy()
            .trim()
            .parse()
            .map_err(|_| invalid(format!("no tag named '{name}'")))
    };
    let object = resolve(format!("refs/tags/{name}"))?;
    let target = resolve(format!("refs/tags/{name}^{{}}"))?;
    let annotation = if object == target {
        None
    } else {
        let out = runner.run_ok(["cat-file", "tag", &object.to_hex()])?;
        Some(parse_tag(&out.stdout))
    };
    Ok(TagDetails {
        name,
        object,
        target,
        annotation,
    })
}

/// A raw tag object: headers, an empty line, the message and perhaps a signature.
fn parse_tag(raw: &[u8]) -> TagAnnotation {
    let text = String::from_utf8_lossy(raw);
    let (headers, body) = text.split_once("\n\n").unwrap_or((&text, ""));
    let tagger = headers
        .lines()
        .find_map(|l| l.strip_prefix("tagger "))
        .unwrap_or_default();
    // `Name <email> 1600000000 +0100`.
    let (name, rest) = tagger.split_once('<').unwrap_or((tagger, ""));
    let (email, date) = rest.rsplit_once('>').unwrap_or((rest, ""));
    let time = date
        .split_whitespace()
        .next()
        .and_then(|t| t.parse().ok())
        .unwrap_or(0);
    let signature = [
        "-----BEGIN PGP SIGNATURE-----",
        "-----BEGIN PGP MESSAGE-----",
        "-----BEGIN SSH SIGNATURE-----",
        "-----BEGIN SIGNED MESSAGE-----",
    ]
    .iter()
    .filter_map(|marker| {
        body.match_indices(marker)
            .map(|(at, _)| at)
            .filter(|&at| at == 0 || body.as_bytes()[at - 1] == b'\n')
            .last()
    })
    .max();
    TagAnnotation {
        tagger_name: name.trim().to_owned(),
        tagger_email: email.to_owned(),
        time,
        message: body[..signature.unwrap_or(body.len())]
            .trim_end()
            .to_owned(),
        signed: signature.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `CommandsTests.CreateTagCmd`, with the message on stdin.
    #[test]
    fn create_arguments() {
        let line = |kind, force| {
            let options = CreateTag {
                kind,
                force,
                ..CreateTag::default()
            };
            create_args(&options, "v1", "abc").map(|a| a.join(" "))
        };
        assert_eq!(
            line(TagKind::Lightweight, false).unwrap(),
            "tag --no-sign -- v1 abc"
        );
        assert_eq!(
            line(TagKind::Annotated, true).unwrap(),
            "tag -f -a --cleanup=whitespace --file=- -- v1 abc"
        );
        assert_eq!(
            line(TagKind::Signed { key: None }, false).unwrap(),
            "tag -s --cleanup=whitespace --file=- -- v1 abc"
        );
        let key = TagKind::Signed {
            key: Some(" A1B2 ".into()),
        };
        assert_eq!(
            line(key, false).unwrap(),
            "tag --local-user=A1B2 --cleanup=whitespace --file=- -- v1 abc"
        );
        let empty = TagKind::Signed {
            key: Some(" ".into()),
        };
        assert!(line(empty, false).is_err());
    }

    #[test]
    fn signed_tag_object() {
        let raw = b"object 1111111111111111111111111111111111111111\ntype commit\ntag v1\n\
            tagger A B <a@b.c> 1600000000 +0100\n\nRelease\n\n# notes\n\
            -----BEGIN PGP SIGNATURE-----\n\nxyz\n-----END PGP SIGNATURE-----\n";
        let tag = parse_tag(raw);
        assert_eq!(tag.tagger_name, "A B");
        assert_eq!(tag.tagger_email, "a@b.c");
        assert_eq!(tag.time, 1_600_000_000);
        assert_eq!(tag.message, "Release\n\n# notes");
        assert!(tag.signed);
    }
}
