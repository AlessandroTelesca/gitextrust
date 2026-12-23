//! `git config` for the settings dialog: what is set where, and changing it. The files are never
//! edited directly. The counterpart of GE's `GitConfigSettings`.

use std::ffi::OsStr;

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
    key: String,
    value: String,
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

    /// Every value of `key` at `level`: more than one makes it a list.
    pub fn values(&self, level: ConfigLevel, key: &str) -> Vec<&str> {
        self.entries
            .iter()
            .filter(|e| e.scope == level.scope() && e.key.eq_ignore_ascii_case(key))
            .map(|e| e.value.as_str())
            .collect()
    }

    /// The output of `git config -z --show-scope --list`: the scope, then the key with its value
    /// after a line break. A key without one is a switch that is on.
    fn parse(output: &[u8]) -> Self {
        let mut fields = output.split(|&b| b == 0);
        let mut entries = Vec::new();
        while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
            let entry = String::from_utf8_lossy(entry);
            let (key, value) = entry.split_once('\n').unwrap_or((&entry, "true"));
            entries.push(Entry {
                scope: String::from_utf8_lossy(scope).into_owned(),
                key: key.to_owned(),
                value: value.to_owned(),
            });
        }
        Self { entries }
    }
}

/// Read the configuration that applies where `runner` runs. Outside a repository that is the
/// system's and the user's.
pub fn read_git_config(runner: &GitRunner) -> Result<GitConfig> {
    let out = runner.run_ok(["config", "-z", "--show-scope", "--list"])?;
    Ok(GitConfig::parse(&out.stdout))
}

/// Set `key` at `level`, or unset it with `None`. git refuses a key that has several values; one
/// that an included file sets is refused too, before anything is written.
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
    // Without its includes, to see what the file itself says: git would add a line to it, and
    // the included one might still count.
    let own = runner
        .run(["config", file, "--no-includes", "-z", "--get-all", key])
        .map_err(|e| format!("{what}:\n{e}"))?;
    let own = own.stdout.iter().filter(|&&b| b == 0).count();
    let before = read_git_config(runner).map_err(|e| format!("{what}:\n{e}"))?;
    if before.values(level, key).len() > own {
        return Err(format!(
            "{what}: it is set in an included file. Change it there."
        ));
    }
    let mut args: Vec<&OsStr> = vec!["config".as_ref(), file.as_ref()];
    match value {
        Some(value) => args.extend([OsStr::new(key), OsStr::new(value)]),
        None => args.extend([OsStr::new("--unset"), OsStr::new(key)]),
    }
    let written = runner
        .clone()
        .with_read_only(false)
        .run(&args)
        .map_err(|e| e.to_string())?;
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
