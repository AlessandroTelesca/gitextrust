//! `git config` for the settings dialog: what is set where, and changing it. The files are never
//! edited directly. The counterpart of GE's `GitConfigSettings`.
//!
//! The user's configuration may be two files: `~/.gitconfig` and `$XDG_CONFIG_HOME/git/config`.
//! git reads both and calls both "global", but while the first exists `git config --global` reads
//! and writes that one alone.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;

use crate::{GitRunner, Result};

/// The files a value can be written to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigLevel {
    /// The repository's own configuration (`--local`).
    Local,
    /// The user's configuration (`--global`).
    Global,
}

impl ConfigLevel {
    /// The name `git config --show-scope` gives it.
    fn scope(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Global => "global",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    scope: String,
    /// Where git read it: `file:<path>`.
    origin: Vec<u8>,
    key: String,
    value: String,
    /// A global value of the file beside the one of `--global`, which comes before that one.
    beside: bool,
}

/// The configuration as git reads it, included files too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitConfig {
    /// In the order git reads them: the last value of a key is the one that counts.
    entries: Vec<Entry>,
}

impl GitConfig {
    /// The value git uses for `key` (`section.name`).
    pub fn effective(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .rfind(|e| e.key.eq_ignore_ascii_case(key))
            .map(|e| e.value.as_str())
    }

    /// Every value of `key` at `level`: more than one makes it a list. Of the two global files
    /// the one of `--global` counts, the other where it has none.
    pub fn values(&self, level: ConfigLevel, key: &str) -> Vec<&str> {
        let all: Vec<&Entry> = self.at(level, key).collect();
        let any_own = all.iter().any(|e| !e.beside);
        all.iter()
            .filter(|e| !(any_own && e.beside))
            .map(|e| e.value.as_str())
            .collect()
    }

    fn at<'a, 'k>(
        &'a self,
        level: ConfigLevel,
        key: &'k str,
    ) -> impl Iterator<Item = &'a Entry> + use<'a, 'k> {
        self.entries
            .iter()
            .filter(move |e| e.scope == level.scope() && e.key.eq_ignore_ascii_case(key))
    }

    /// The file `git config --global` leaves alone, where it sets anything: its own entries come
    /// before those it includes, so before those of any other file too.
    fn beside_file(&self) -> Option<OsString> {
        let first = self.entries.iter().find(|e| e.beside)?;
        let path = first.origin.strip_prefix(b"file:")?;
        Some(OsString::from_vec(path.to_vec()))
    }

    /// The global entries that `--global`, which reads `own` entries, does not come to. git
    /// reads the other file first.
    fn mark_beside(&mut self, own: usize) {
        let global = |e: &&mut Entry| e.scope == ConfigLevel::Global.scope();
        let all = self.entries.iter_mut().filter(global).count();
        let beside = all.saturating_sub(own);
        for entry in self.entries.iter_mut().filter(global).take(beside) {
            entry.beside = true;
        }
    }

    /// The output of `git config -z --show-scope --show-origin --list`: the scope, the origin,
    /// then the key with its value after a line break. A key without one is a switch that is on.
    fn parse(output: &[u8]) -> Self {
        let mut fields = output.split(|&b| b == 0);
        let mut entries = Vec::new();
        while let (Some(scope), Some(origin), Some(entry)) =
            (fields.next(), fields.next(), fields.next())
        {
            let entry = String::from_utf8_lossy(entry);
            let (key, value) = entry.split_once('\n').unwrap_or((&entry, "true"));
            entries.push(Entry {
                scope: String::from_utf8_lossy(scope).into_owned(),
                origin: origin.to_vec(),
                key: key.to_owned(),
                value: value.to_owned(),
                beside: false,
            });
        }
        Self { entries }
    }
}

/// Read the configuration that applies where `runner` runs. Outside a repository that is the
/// system's and the user's.
pub fn read_git_config(runner: &GitRunner) -> Result<GitConfig> {
    let list = ["config", "-z", "--show-scope", "--show-origin", "--list"];
    let mut config = GitConfig::parse(&runner.run_ok(list)?.stdout);
    // git fails if there is no such file, and then lists nothing global either.
    let own = runner.run(["config", "--global", "--includes", "-z", "--list"])?;
    config.mark_beside(own.stdout.iter().filter(|&&b| b == 0).count());
    Ok(config)
}

/// Set `key` at `level`, or unset it with `None`. git refuses a key that has several values; one
/// that an included file sets is refused too, before anything is written.
///
/// A global value is set with `--global`, whose file git reads last. Unsetting it also takes it
/// out of the other global file, so that it does not come back from there.
pub fn set_git_config(
    runner: &GitRunner,
    level: ConfigLevel,
    key: &str,
    value: Option<&str>,
) -> std::result::Result<(), String> {
    let file = match level {
        ConfigLevel::Local => "--local",
        ConfigLevel::Global => "--global",
    };
    let what = format!("Cannot change {key} in the {} configuration", level.scope());
    let included = || format!("{what}: it is set in an included file. Change it there.");
    // Without its includes, to see what the file itself says: git would add a line to it, and
    // the included one might still count.
    let own = runner
        .run(["config", file, "--no-includes", "-z", "--get-all", key])
        .map_err(|e| format!("{what}:\n{e}"))?;
    let own = own.stdout.iter().filter(|&&b| b == 0).count();
    let before = read_git_config(runner).map_err(|e| format!("{what}:\n{e}"))?;
    if before.at(level, key).filter(|e| !e.beside).count() > own {
        return Err(included());
    }
    let beside: Vec<&Entry> = before.at(level, key).filter(|e| e.beside).collect();
    // The other file, if it is to be changed.
    let mut other = None;
    if !beside.is_empty() && (value.is_none() || own == 0) {
        let path = before.beside_file().unwrap_or_default();
        let several = || {
            let path = path.to_string_lossy();
            format!("{what}: it is set several times in {path}. Change it there.")
        };
        if value.is_none() {
            let origin = [b"file:".as_slice(), path.as_encoded_bytes()].concat();
            if beside.iter().any(|e| e.origin != origin) {
                return Err(included());
            }
            if beside.len() > 1 {
                return Err(several());
            }
            other = Some(path);
        } else if beside.len() > 1 {
            // A value of its own file would hide the list.
            return Err(several());
        }
    }

    let writer = runner.clone().with_read_only(false);
    let write = |args: &[&OsStr]| {
        let written = writer.run(args).map_err(|e| e.to_string())?;
        if written.success() {
            return Ok(());
        }
        // Another program may have unset the key already.
        let gone = value.is_none()
            && read_git_config(runner).is_ok_and(|config| config.values(level, key).is_empty());
        if gone {
            return Ok(());
        }
        Err(format!("{what}:\n{}", written.stderr_lossy()))
    };
    let (config, name) = (OsStr::new("config"), OsStr::new(key));
    let unset = OsStr::new("--unset");
    match value {
        Some(value) => write(&[config, file.as_ref(), name, OsStr::new(value)])?,
        // git refuses a list, and then the other file stays as it is too.
        None if own > 0 || other.is_none() => write(&[config, file.as_ref(), unset, name])?,
        None => {}
    }
    match &other {
        Some(path) => write(&[config, "--file".as_ref(), path, unset, name]),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    /// A repository and a global configuration of its own.
    fn setup(name: &str, global: &str) -> (PathBuf, GitRunner) {
        let dir = std::env::temp_dir().join(format!(
            "gitextrust-gitconfig-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo")).unwrap();
        std::fs::write(dir.join("global"), global).unwrap();
        let runner = runner(&dir, &dir.join("repo"));
        runner
            .clone()
            .with_read_only(false)
            .run_ok(["init", "-q"])
            .unwrap();
        (dir, runner)
    }

    fn runner(dir: &Path, cwd: &Path) -> GitRunner {
        GitRunner::new(cwd)
            .with_env("GIT_CONFIG_GLOBAL", dir.join("global"))
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
    }

    #[test]
    fn values_are_read_and_written_at_their_level() {
        let (dir, runner) = setup("levels", "[user]\n\tname = Global\n[core]\n\tflag\n");
        let (global, local) = (ConfigLevel::Global, ConfigLevel::Local);
        set_git_config(&runner, local, "user.name", Some("Local Name")).unwrap();
        // A value that looks like an option is a value.
        set_git_config(&runner, global, "core.editor", Some("--wait \"x y\"")).unwrap();
        let config = read_git_config(&runner).unwrap();
        assert_eq!(config.effective("user.name"), Some("Local Name"));
        assert_eq!(config.values(global, "user.name"), ["Global"]);
        assert_eq!(config.values(local, "user.name"), ["Local Name"]);
        assert_eq!(config.effective("core.editor"), Some("--wait \"x y\""));
        assert_eq!(config.effective("core.flag"), Some("true"));

        set_git_config(&runner, local, "user.name", None).unwrap();
        // Unset already.
        set_git_config(&runner, local, "user.name", None).unwrap();
        let config = read_git_config(&runner).unwrap();
        assert_eq!(config.effective("user.name"), Some("Global"));
        assert!(config.values(local, "user.name").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_list_and_an_included_value_are_not_overwritten() {
        let (dir, runner) = setup(
            "lists",
            "[merge]\n\ttool = a\n\ttool = b\n[include]\n\tpath = more\n",
        );
        std::fs::write(dir.join("more"), "[user]\n\temail = in@include\n").unwrap();
        let global = ConfigLevel::Global;
        let before = std::fs::read(dir.join("global")).unwrap();
        for value in [Some("c"), None] {
            let error = set_git_config(&runner, global, "merge.tool", value).unwrap_err();
            assert!(error.contains("merge.tool"), "{error}");
        }
        assert_eq!(std::fs::read(dir.join("global")).unwrap(), before);
        assert_eq!(
            read_git_config(&runner)
                .unwrap()
                .values(global, "merge.tool"),
            ["a", "b"]
        );
        for value in [Some("new@example.com"), None] {
            let error = set_git_config(&runner, global, "user.email", value).unwrap_err();
            assert!(error.contains("included file"), "{error}");
        }
        assert_eq!(std::fs::read(dir.join("global")).unwrap(), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A repository with a home of its own that has both global files.
    fn both(name: &str, gitconfig: &str, xdg: &str) -> (PathBuf, GitRunner) {
        let dir = std::env::temp_dir().join(format!(
            "gitextrust-gitconfig-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo")).unwrap();
        std::fs::create_dir_all(dir.join(".config/git")).unwrap();
        std::fs::write(dir.join(".gitconfig"), gitconfig).unwrap();
        std::fs::write(dir.join(".config/git/config"), xdg).unwrap();
        // Never the files of the user running the tests: GIT_CONFIG_GLOBAL would override HOME.
        assert!(std::env::var_os("GIT_CONFIG_GLOBAL").is_none());
        let runner = GitRunner::new(dir.join("repo"))
            .with_env("HOME", &dir)
            .with_env("XDG_CONFIG_HOME", dir.join(".config"))
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
        runner
            .clone()
            .with_read_only(false)
            .run_ok(["init", "-q"])
            .unwrap();
        (dir, runner)
    }

    #[test]
    fn a_key_of_the_other_global_file_is_shown_set_and_unset() {
        let xdg = "[core]\n\teditor = from-xdg\n[merge]\n\ttool = kdiff3\n[diff]\n\ttool = x\n\
                   \ttool = y\n[include]\n\tpath = more\n";
        let (dir, runner) = both("xdg", "[merge]\n\ttool = meld\n", xdg);
        std::fs::write(
            dir.join(".config/git/more"),
            "[user]\n\temail = in@include\n",
        )
        .unwrap();
        let global = ConfigLevel::Global;
        let file = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        let values = |key: &str| {
            let config = read_git_config(&runner).unwrap();
            let values: Vec<String> = config
                .values(global, key)
                .into_iter()
                .map(Into::into)
                .collect();
            values
        };
        assert_eq!(values("core.editor"), ["from-xdg"]);
        // In both files: the one git uses, not a list.
        assert_eq!(values("merge.tool"), ["meld"]);
        assert_eq!(values("diff.tool"), ["x", "y"]);

        // A set goes to the file that wins.
        set_git_config(&runner, global, "core.editor", Some("vim")).unwrap();
        assert!(file(".gitconfig").contains("editor = vim"));
        assert!(file(".config/git/config").contains("editor = from-xdg"));
        assert_eq!(values("core.editor"), ["vim"]);
        // An unset takes it out of both, and of the one that has it.
        set_git_config(&runner, global, "core.editor", None).unwrap();
        set_git_config(&runner, global, "merge.tool", None).unwrap();
        assert!(values("core.editor").is_empty() && values("merge.tool").is_empty());
        for name in [".gitconfig", ".config/git/config"] {
            assert!(
                !file(name).contains("editor") && !file(name).contains("meld"),
                "{name}"
            );
            assert!(!file(name).contains("kdiff3"), "{name}");
        }

        // A list and an included value of the other file stay.
        let before = (file(".gitconfig"), file(".config/git/config"));
        for value in [Some("z"), None] {
            let error = set_git_config(&runner, global, "diff.tool", value).unwrap_err();
            assert!(error.contains("several times"), "{error}");
        }
        let error = set_git_config(&runner, global, "user.email", None).unwrap_err();
        assert!(error.contains("included file"), "{error}");
        assert_eq!((file(".gitconfig"), file(".config/git/config")), before);
        // Its own file wins over that include, so a set is fine.
        set_git_config(&runner, global, "user.email", Some("own@x")).unwrap();
        assert_eq!(values("user.email"), ["own@x"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Without `~/.gitconfig`, `--global` is the other file.
    #[test]
    fn the_only_global_file_is_written_where_it_is() {
        let (dir, runner) = both("xdg-only", "", "[core]\n\teditor = from-xdg\n");
        std::fs::remove_file(dir.join(".gitconfig")).unwrap();
        let global = ConfigLevel::Global;
        set_git_config(&runner, global, "core.editor", Some("vim")).unwrap();
        let xdg = dir.join(".config/git/config");
        assert!(
            std::fs::read_to_string(&xdg)
                .unwrap()
                .contains("editor = vim")
        );
        set_git_config(&runner, global, "core.editor", None).unwrap();
        assert!(!std::fs::read_to_string(&xdg).unwrap().contains("editor"));
        assert!(!dir.join(".gitconfig").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_broken_or_unwritable_configuration_is_an_error() {
        let (dir, runner) = setup("broken", "");
        let nowhere = runner
            .clone()
            .with_env("GIT_CONFIG_GLOBAL", dir.join("missing/global"));
        // No file is no setting, but it cannot be written either.
        assert!(read_git_config(&nowhere).is_ok());
        let error =
            set_git_config(&nowhere, ConfigLevel::Global, "user.name", Some("x")).unwrap_err();
        assert!(error.contains("could not lock config file"), "{error}");
        std::fs::write(dir.join("global"), "[user\n").unwrap();
        assert!(read_git_config(&runner).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
