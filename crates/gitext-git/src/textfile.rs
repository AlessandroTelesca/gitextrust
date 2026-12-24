//! The text files of git that are edited in the application: `.gitignore`,
//! `.git/info/exclude`, `.gitattributes` and `.mailmap`; the ignore patterns GE adds.
//!
//! Port of `FormGitIgnore`, `FormAddToGitIgnore`, `FormGitAttributes`, `FormMailMap` and
//! `GitModule.GetIgnoredFiles`.
//!
//! A file is read with [`read_text_file`] and saved with [`save_text_file`], which refuses to
//! overwrite what changed on disk since. The bytes are written as given: [`TextFile::text`] and
//! [`TextFormat::encode`] keep encoding, line endings and a missing final newline as found. The
//! write is atomic (a new file is renamed over the old one), a symlink stays one and the
//! permissions stay.
//!
//! What differs from GE: no newline is appended on save, and new patterns get the line ending
//! of the file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::atomic_write::{link_target, replace_file};
use crate::discover::require_work_tree;
use crate::error::{GitError, Result};
use crate::path;
use crate::remote::git_paths;
use crate::runner::GitRunner;
use crate::sequencer::invalid;

/// Which of git's text files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitTextFile {
    /// `.gitignore` at the root of the work tree.
    GitIgnore,
    /// `info/exclude` of the git directory ("local exclude").
    InfoExclude,
    /// `.gitattributes` at the root of the work tree.
    GitAttributes,
    /// `.mailmap` at the root of the work tree.
    MailMap,
}

/// Where the file is, whether it exists or not. The runner must be rooted at the work tree.
pub fn git_text_file_path(runner: &GitRunner, file: GitTextFile) -> Result<PathBuf> {
    if file != GitTextFile::InfoExclude {
        require_work_tree(runner)?;
    }
    let name = match file {
        GitTextFile::GitIgnore => ".gitignore",
        GitTextFile::GitAttributes => ".gitattributes",
        GitTextFile::MailMap => ".mailmap",
        GitTextFile::InfoExclude => {
            return Ok(git_paths(runner, &["info/exclude"])?
                .pop()
                .unwrap_or_default());
        }
    };
    Ok(runner.cwd().join(name))
}

/// How the bytes of a file are characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextEncoding {
    /// UTF-8 without byte order mark.
    #[default]
    Utf8,
    /// UTF-8 with a byte order mark.
    Utf8Bom,
    /// Not UTF-8: each byte is the character of that number, so nothing is lost.
    Latin1,
}

/// What [`TextFile::text`] took off, to be put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextFormat {
    /// Encoding.
    pub encoding: TextEncoding,
    /// Every line ends in CRLF; the text has `\n` only. With mixed line endings this is
    /// `false` and the `\r`s stay in the text.
    pub crlf: bool,
}

const BOM: &[u8] = b"\xef\xbb\xbf";

impl TextFormat {
    /// The line ending of new lines.
    pub fn eol(&self) -> &'static str {
        if self.crlf { "\r\n" } else { "\n" }
    }

    /// The bytes of an edited text. Refused if the file is [`TextEncoding::Latin1`] and the
    /// text has a character it cannot hold.
    pub fn encode(&self, text: &str) -> Result<Vec<u8>> {
        let text = if self.crlf {
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            text.to_owned()
        };
        Ok(match self.encoding {
            TextEncoding::Utf8 => text.into_bytes(),
            TextEncoding::Utf8Bom => [BOM, text.as_bytes()].concat(),
            TextEncoding::Latin1 => text
                .chars()
                .map(u8::try_from)
                .collect::<std::result::Result<_, _>>()
                .map_err(|_| {
                    invalid(
                        "the file is not UTF-8, and the text has characters that cannot be \
                         written in its encoding",
                    )
                })?,
        })
    }
}

/// A file as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    /// The path it was read by.
    pub path: PathBuf,
    /// Where the symlink at [`path`](Self::path) leads, `None` if it is none. A repository can
    /// bring a link that leads out of it: show the target before the file is saved.
    pub symlink_target: Option<PathBuf>,
    /// Its bytes, `None` if there is no such file.
    pub contents: Option<Vec<u8>>,
}

impl TextFile {
    /// The bytes, empty if there is no file.
    pub fn bytes(&self) -> &[u8] {
        self.contents.as_deref().unwrap_or_default()
    }

    /// The text to edit, and how to turn it back into bytes.
    pub fn text(&self) -> (String, TextFormat) {
        let bytes = self.bytes();
        let (encoding, mut text) = match bytes.strip_prefix(BOM).map(std::str::from_utf8) {
            Some(Ok(text)) => (TextEncoding::Utf8Bom, text.to_owned()),
            _ => match std::str::from_utf8(bytes) {
                Ok(text) => (TextEncoding::Utf8, text.to_owned()),
                Err(_) => (
                    TextEncoding::Latin1,
                    bytes.iter().map(|&b| char::from(b)).collect(),
                ),
            },
        };
        let lines = text.matches('\n').count();
        let crlf = lines > 0 && text.matches("\r\n").count() == lines;
        if crlf {
            text = text.replace("\r\n", "\n");
        }
        (text, TextFormat { encoding, crlf })
    }
}

/// Reads the file at `path`; a missing one is not an error.
pub fn read_text_file(path: impl Into<PathBuf>) -> Result<TextFile> {
    let path = path.into();
    let target = link_target(&path);
    let contents = match fs::read(&target) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    Ok(TextFile {
        symlink_target: (target != path).then_some(target),
        path,
        contents,
    })
}

/// What [`save_text_file`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Written; the file as it is now, to save over next time.
    Saved(TextFile),
    /// Nothing was written: the file changed on disk since `base` was read. It is given as it
    /// is now; to overwrite it anyway, save again with this as the base.
    ChangedOnDisk(TextFile),
}

/// Writes `contents` over the file read as `base`. A missing directory is made. Fails for a
/// read-only file.
pub fn save_text_file(base: &TextFile, contents: &[u8]) -> Result<SaveOutcome> {
    let now = read_text_file(&base.path)?;
    if now.contents != base.contents || now.symlink_target != base.symlink_target {
        return Ok(SaveOutcome::ChangedOnDisk(now));
    }
    if let Some(dir) = link_target(&base.path).parent() {
        fs::create_dir_all(dir)?;
    }
    replace_file(&base.path, contents)?;
    Ok(SaveOutcome::Saved(TextFile {
        contents: Some(contents.to_vec()),
        ..now
    }))
}

/// The patterns "Add default ignores" adds (`FormGitIgnore.DefaultIgnorePatterns`). GE lets a
/// file in its settings directory replace them; that is the application's to do.
pub const DEFAULT_IGNORE_PATTERNS: [&str; 32] = [
    "#Ignore thumbnails created by Windows",
    "Thumbs.db",
    "#Ignore files built by Visual Studio",
    "*.obj",
    "*.exe",
    "*.pdb",
    "*.user",
    "*.aps",
    "*.pch",
    "*.vspscc",
    "*_i.c",
    "*_p.c",
    "*.ncb",
    "*.suo",
    "*.tlb",
    "*.tlh",
    "*.bak",
    "*.cache",
    "*.ilk",
    "*.log",
    "[Bb]in",
    "[Dd]ebug*/",
    "*.lib",
    "*.sbr",
    "obj/",
    "[Rr]elease*/",
    "_ReSharper*/",
    "[Tt]est[Rr]esult*",
    ".vs/",
    ".idea/",
    "#Nuget packages folder",
    "packages/",
];

/// Those of `patterns` that are not yet a line of `text`, in their order.
pub fn missing_patterns<'a>(text: &str, patterns: &[&'a str]) -> Vec<&'a str> {
    let have: std::collections::HashSet<&str> = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut missing = Vec::new();
    for &pattern in patterns {
        if !have.contains(pattern) && !missing.contains(&pattern) {
            missing.push(pattern);
        }
    }
    missing
}

/// Whether `target`, where a link in the work tree leads, is a file of the work tree. What lies
/// in a git directory is not (its hooks are run), nor is a `.git` file.
pub fn is_work_tree_file(runner: &GitRunner, target: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().ok();
    let (Some(target), Some(root)) = (real(target), real(runner.cwd())) else {
        return false;
    };
    let Ok(relative) = target.strip_prefix(&root) else {
        return false;
    };
    // This repository's, a submodule's or a linked work tree's.
    if relative.components().any(|c| c.as_os_str() == ".git") {
        return false;
    }
    // A git directory by another name (`--separate-git-dir`).
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    runner.run_ok(args).is_ok_and(|out| {
        !out.stdout
            .split(|&b| b == b'\n')
            .filter(|line| !line.is_empty())
            .filter_map(|line| real(&path::from_bytes(line)))
            .any(|dir| target.starts_with(dir))
    })
}

/// Appends `patterns` (empty ones are left out), a line each, as "Add to .gitignore" does.
/// Refused for a symlink that leads out of the work tree or into a git directory (and, for the
/// exclude file, out of its directory): edit that one with [`save_text_file`] after showing the
/// target.
pub fn add_ignore_patterns(
    runner: &GitRunner,
    file: GitTextFile,
    patterns: &[&str],
) -> Result<SaveOutcome> {
    if patterns.iter().any(|p| p.contains(['\n', '\r', '\0'])) {
        return Err(invalid("a pattern is one line"));
    }
    let path = git_text_file_path(runner, file)?;
    let base = read_text_file(&path)?;
    if let Some(target) = &base.symlink_target {
        let within = if file == GitTextFile::InfoExclude {
            let real = |p: &Path| p.canonicalize().ok();
            matches!(
                (real(target), path.parent().and_then(real)),
                (Some(target), Some(inside)) if target.starts_with(&inside)
            )
        } else {
            is_work_tree_file(runner, target)
        };
        if !within {
            return Err(invalid(format!(
                "{} is a link to {}",
                path.display(),
                target.display()
            )));
        }
    }
    // `encode` turns `\n` into the line ending of a CRLF file.
    let (text, format) = base.text();
    let mut added = String::new();
    for pattern in patterns.iter().filter(|p| !p.is_empty()) {
        added.push_str(pattern);
        added.push('\n');
    }
    if added.is_empty() {
        return Ok(SaveOutcome::Saved(base));
    }
    let mut new = text;
    if !new.is_empty() && !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(&added);
    let bytes = format.encode(&new)?;
    save_text_file(&base, &bytes)
}

/// The files, tracked or not, that `patterns` match: the preview of "Add to .gitignore"
/// (`GitModule.GetIgnoredFiles`). Sorted, relative to the work tree root.
pub fn preview_ignored(runner: &GitRunner, patterns: &[&str]) -> Result<Vec<PathBuf>> {
    let mut args = vec![
        "ls-files".to_owned(),
        "-z".to_owned(),
        "-o".to_owned(),
        "-m".to_owned(),
        "-c".to_owned(),
        "-i".to_owned(),
    ];
    let before = args.len();
    for pattern in patterns.iter().filter(|p| !p.trim().is_empty()) {
        if pattern.contains('\0') {
            return Err(GitError::Parse("a pattern has a NUL byte".into()));
        }
        args.push(format!("--exclude={pattern}"));
    }
    if args.len() == before {
        return Ok(Vec::new());
    }
    let out = runner.run_ok(&args)?;
    // `-c` and `-m` list a file twice.
    let mut names: Vec<&[u8]> = out.stdout.split(|&b| b == 0).collect();
    names.sort_unstable();
    names.dedup();
    Ok(names
        .into_iter()
        .filter(|n| !n.is_empty())
        .map(path::from_bytes)
        .collect())
}
