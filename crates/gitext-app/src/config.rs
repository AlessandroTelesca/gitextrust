//! Persistent user settings: the recent repositories list, the window geometry, the settings of
//! the revision grid, the theme and the answers of the checkout, pull, push and clone dialogs.
//!
//! Files live in `$XDG_CONFIG_HOME/gitextrust/` (default `~/.config/gitextrust/`). The directory
//! is injectable ([`ConfigDir::new`]) so tests never touch the real home.

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

use gitext_git::{LocalChanges, redact_passwords};

/// How many recent repositories are remembered.
pub const MAX_RECENT: usize = 20;

/// A directory that holds the settings files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigDir(PathBuf);

impl ConfigDir {
    /// Use `dir` as the settings directory (created on first save).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self(dir.into())
    }

    /// `$XDG_CONFIG_HOME/gitextrust`, or `~/.config/gitextrust`. `None` if neither variable is set.
    pub fn from_env() -> Option<Self> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(Self(base.join("gitextrust")))
    }

    /// The directory path.
    pub fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub(crate) fn write(&self, name: &str, text: &str) -> std::io::Result<()> {
        fs::create_dir_all(&self.0)?;
        fs::write(self.file(name), text)
    }
}

/// The most recently used repositories, newest first (`recent.txt`, one path per line).
#[derive(Clone, Debug, Default)]
pub struct RecentRepos {
    dir: Option<ConfigDir>,
    paths: Vec<PathBuf>,
}

impl RecentRepos {
    const FILE: &'static str = "recent.txt";

    /// Load the list from `dir` (missing file means empty). With `None` the list is memory only.
    pub fn load(dir: Option<ConfigDir>) -> Self {
        let paths = dir
            .as_ref()
            .and_then(|d| fs::read_to_string(d.file(Self::FILE)).ok())
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(PathBuf::from)
                    .take(MAX_RECENT)
                    .collect()
            })
            .unwrap_or_default();
        Self { dir, paths }
    }

    /// The paths, newest first.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Move (or add) `path` to the front and save.
    pub fn push(&mut self, path: &Path) {
        self.paths.retain(|p| p != path);
        self.paths.insert(0, path.to_owned());
        self.paths.truncate(MAX_RECENT);
        self.save();
    }

    /// Forget every entry and save.
    pub fn clear(&mut self) {
        self.paths.clear();
        self.save();
    }

    fn save(&self) {
        if let Some(dir) = &self.dir {
            let mut text = String::new();
            for p in &self.paths {
                // A path with a line break cannot be stored one per line.
                let s = p.to_string_lossy();
                if !s.contains('\n') {
                    text.push_str(&s);
                    text.push('\n');
                }
            }
            // Failing to save the history must never disturb the user.
            let _ = dir.write(Self::FILE, &text);
        }
    }
}

/// The remembered answers of the checkout branch dialog (`checkout.txt`), GE's
/// `CheckoutBranchAction` and `AutoPopStashAfterCheckoutBranch`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CheckoutPrefs {
    /// What "Local changes" is preset to ("Set as default"). Never [`LocalChanges::Reset`].
    pub local_changes: LocalChanges,
    /// Whether an automatic stash is popped after the checkout; `None` asks.
    pub pop_stash: Option<bool>,
}

impl CheckoutPrefs {
    const FILE: &'static str = "checkout.txt";

    /// Read the saved preferences; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            match line.trim() {
                "local_changes=merge" => prefs.local_changes = LocalChanges::Merge,
                "local_changes=stash" => prefs.local_changes = LocalChanges::Stash,
                "pop_stash=yes" => prefs.pop_stash = Some(true),
                "pop_stash=no" => prefs.pop_stash = Some(false),
                _ => {}
            }
        }
        prefs
    }

    /// Save the preferences (errors are ignored).
    pub fn save(&self, dir: &ConfigDir) {
        let mut text = String::new();
        match self.local_changes {
            LocalChanges::Merge => text.push_str("local_changes=merge\n"),
            LocalChanges::Stash => text.push_str("local_changes=stash\n"),
            LocalChanges::Keep | LocalChanges::Reset => {}
        }
        match self.pop_stash {
            Some(true) => text.push_str("pop_stash=yes\n"),
            Some(false) => text.push_str("pop_stash=no\n"),
            None => {}
        }
        let _ = dir.write(Self::FILE, &text);
    }
}

/// Settings of the stash actions (`stash.txt`): GE's `IncludeUntrackedFilesInManualStash`,
/// `StashKeepIndex`, `DontConfirmStashDrop` and `ShowStashCount`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StashPrefs {
    /// "Include untracked files", also for the toolbar's "Stash".
    pub include_untracked: bool,
    /// "Keep index" of the Stash window.
    pub keep_index: bool,
    /// "Don't show again" of the question before a drop.
    pub drop_without_asking: bool,
    /// `show_count=yes`: the number of stashes beside the toolbar's stash button.
    pub show_count: bool,
}

impl StashPrefs {
    const FILE: &'static str = "stash.txt";

    /// Read the saved preferences; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            match line.trim() {
                "include_untracked=yes" => prefs.include_untracked = true,
                "keep_index=yes" => prefs.keep_index = true,
                "drop_without_asking=yes" => prefs.drop_without_asking = true,
                "show_count=yes" => prefs.show_count = true,
                _ => {}
            }
        }
        prefs
    }

    /// Save the preferences (errors are ignored).
    pub fn save(&self, dir: &ConfigDir) {
        let text: String = [
            (self.include_untracked, "include_untracked=yes\n"),
            (self.keep_index, "keep_index=yes\n"),
            (self.drop_without_asking, "drop_without_asking=yes\n"),
            (self.show_count, "show_count=yes\n"),
        ]
        .iter()
        .filter_map(|&(on, line)| on.then_some(line))
        .collect();
        let _ = dir.write(Self::FILE, &text);
    }
}

/// Settings of the revision grid (`grid.txt`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPrefs {
    /// GE's `RevisionGraphShowArtificialCommits`: the working directory and commit index rows.
    pub show_artificial_commits: bool,
    /// GE's `RevisionGraphDrawNonRelativesTextGray`: gray the text of the rows that are not
    /// ancestors of HEAD (their graph lanes are gray either way).
    pub draw_non_relatives_text_gray: bool,
}

impl Default for GridPrefs {
    fn default() -> Self {
        Self {
            show_artificial_commits: true,
            draw_non_relatives_text_gray: false,
        }
    }
}

impl GridPrefs {
    const FILE: &'static str = "grid.txt";

    /// Read the saved settings; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            match line.trim() {
                "show_artificial_commits=yes" => prefs.show_artificial_commits = true,
                "show_artificial_commits=no" => prefs.show_artificial_commits = false,
                "draw_non_relatives_text_gray=yes" => prefs.draw_non_relatives_text_gray = true,
                "draw_non_relatives_text_gray=no" => prefs.draw_non_relatives_text_gray = false,
                _ => {}
            }
        }
        prefs
    }
}

/// What the toolbar's Pull button or the pull dialog does (GE's `GitPullAction`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PullAction {
    /// Open the pull dialog (only as the button's default).
    OpenDialog,
    /// Fetch and merge.
    #[default]
    Merge,
    /// Fetch and rebase.
    Rebase,
    /// Fetch from the current branch's remote.
    Fetch,
    /// Fetch from every remote.
    FetchAll,
    /// Fetch from every remote and drop the branches that are gone.
    FetchPruneAll,
}

impl PullAction {
    const NAMES: [(PullAction, &'static str); 6] = [
        (PullAction::OpenDialog, "dialog"),
        (PullAction::Merge, "merge"),
        (PullAction::Rebase, "rebase"),
        (PullAction::Fetch, "fetch"),
        (PullAction::FetchAll, "fetch_all"),
        (PullAction::FetchPruneAll, "fetch_prune_all"),
    ];

    fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(a, _)| *a == self)
            .map_or("merge", |(_, n)| n)
    }

    fn parse(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(a, _)| *a)
    }
}

/// What to do about a rejected push without asking (GE's `AutoPullOnPushRejectedAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RejectedAction {
    /// Nothing: leave the failure as it is.
    Stop,
    /// Pull with the default pull action, then push again.
    DefaultPull,
    /// Pull with merge, then push again.
    Merge,
    /// Pull with rebase, then push again.
    Rebase,
}

impl RejectedAction {
    const NAMES: [(RejectedAction, &'static str); 4] = [
        (RejectedAction::Stop, "stop"),
        (RejectedAction::DefaultPull, "default"),
        (RejectedAction::Merge, "merge"),
        (RejectedAction::Rebase, "rebase"),
    ];
}

/// The settings of fetch, pull and push (`remote.txt`), under GE's names where it has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RemotePrefs {
    /// `DefaultPullAction`: what the toolbar's Pull button does.
    pub default_pull: PullAction,
    /// `FormPullAction`: the last choice made in the pull dialog (merge, rebase or fetch).
    pub form_pull: PullAction,
    /// `AutoStash` of the pull dialog.
    pub autostash: bool,
    /// "Keep dialog open" of the process dialog: GE's `CloseProcessDialog`, inverted, which is
    /// off by default. Saved under GE's name; the `keep_dialog_open` key of earlier builds is
    /// ignored, as they wrote `no` without the user having chosen it.
    pub keep_dialog_open: bool,
    /// Ask before pushing a branch that the remote does not have yet.
    pub confirm_new_branch: bool,
    /// Ask before making a pushed branch track the remote one.
    pub confirm_tracking: bool,
    /// Ask before "Fetch and prune all" from the toolbar.
    pub confirm_fetch_prune: bool,
    /// What a rejected push does; `None` asks.
    pub on_rejected: Option<RejectedAction>,
}

impl Default for RemotePrefs {
    fn default() -> Self {
        Self {
            default_pull: PullAction::Merge,
            form_pull: PullAction::Merge,
            autostash: false,
            keep_dialog_open: true,
            confirm_new_branch: true,
            confirm_tracking: true,
            confirm_fetch_prune: true,
            on_rejected: None,
        }
    }
}

impl RemotePrefs {
    const FILE: &'static str = "remote.txt";

    /// Read the saved preferences; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            let yes = value == "yes";
            match key {
                "default_pull" => {
                    prefs.default_pull = PullAction::parse(value).unwrap_or_default();
                }
                "form_pull" => prefs.form_pull = PullAction::parse(value).unwrap_or_default(),
                "autostash" => prefs.autostash = yes,
                "close_process_dialog" => prefs.keep_dialog_open = !yes,
                "confirm_new_branch" => prefs.confirm_new_branch = yes,
                "confirm_tracking" => prefs.confirm_tracking = yes,
                "confirm_fetch_prune" => prefs.confirm_fetch_prune = yes,
                "on_rejected" => {
                    prefs.on_rejected = RejectedAction::NAMES
                        .iter()
                        .find(|(_, n)| *n == value)
                        .map(|(a, _)| *a);
                }
                _ => {}
            }
        }
        prefs
    }

    /// Save the preferences (errors are ignored).
    pub fn save(&self, dir: &ConfigDir) {
        let yes = |b: bool| if b { "yes" } else { "no" };
        let mut text = format!(
            "default_pull={}\nform_pull={}\nautostash={}\nclose_process_dialog={}\n\
             confirm_new_branch={}\nconfirm_tracking={}\nconfirm_fetch_prune={}\n",
            self.default_pull.name(),
            self.form_pull.name(),
            yes(self.autostash),
            yes(!self.keep_dialog_open),
            yes(self.confirm_new_branch),
            yes(self.confirm_tracking),
            yes(self.confirm_fetch_prune),
        );
        if let Some((_, name)) = RejectedAction::NAMES
            .iter()
            .find(|(a, _)| Some(*a) == self.on_rejected)
        {
            text.push_str(&format!("on_rejected={name}\n"));
        }
        let _ = dir.write(Self::FILE, &text);
    }
}

/// How many cloned sources are remembered.
pub const MAX_CLONE_SOURCES: usize = 20;

/// What the clone dialog remembers (`clone.txt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClonePrefs {
    /// The sources of the successful clones, newest first: GE's history of remote repositories.
    /// Never with a password ([`ClonePrefs::add_source`] takes it out).
    pub sources: Vec<String>,
    /// The destination folder of the last successful clone (GE's `DefaultCloneDestinationPath`,
    /// which is a setting there).
    pub destination: Option<String>,
    /// `CloneInitializeAllSubmodules`.
    pub submodules: bool,
}

impl Default for ClonePrefs {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            destination: None,
            submodules: true,
        }
    }
}

/// `url` without the password of a `scheme://user:password@host` in it, and without the user
/// name of an `http(s)` URL that is an access token: what may be kept and shown. Other user
/// names stay. What counts as a secret is [`redact_passwords`]'s to say.
pub fn strip_password(url: &str) -> String {
    match redact_passwords(url) {
        Cow::Borrowed(url) => url.to_owned(),
        // First the password, then what is left of a hidden user.
        Cow::Owned(redacted) => redacted.replace(":***@", "@").replace("://***@", "://"),
    }
}

impl ClonePrefs {
    const FILE: &'static str = "clone.txt";

    /// Read the saved settings; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("source", url)) if !url.is_empty() => {
                    if prefs.sources.len() < MAX_CLONE_SOURCES {
                        prefs.sources.push(strip_password(url));
                    }
                }
                Some(("destination", folder)) if !folder.is_empty() => {
                    prefs.destination = Some(folder.to_owned());
                }
                Some(("submodules", value)) => prefs.submodules = value != "no",
                _ => {}
            }
        }
        prefs
    }

    /// Move (or add) `url` to the front of the sources, without its password.
    pub fn add_source(&mut self, url: &str) {
        let url = strip_password(url);
        self.sources.retain(|s| *s != url);
        self.sources.insert(0, url);
        self.sources.truncate(MAX_CLONE_SOURCES);
    }

    /// Save the settings (errors are ignored).
    pub fn save(&self, dir: &ConfigDir) {
        // A value with a line break cannot be stored one per line.
        let one_line = |s: &&String| !s.contains(['\n', '\r']);
        let mut text = String::new();
        for url in self.sources.iter().filter(one_line) {
            text.push_str(&format!("source={url}\n"));
        }
        if let Some(folder) = self.destination.as_ref().filter(one_line) {
            text.push_str(&format!("destination={folder}\n"));
        }
        let yes = if self.submodules { "yes" } else { "no" };
        text.push_str(&format!("submodules={yes}\n"));
        let _ = dir.write(Self::FILE, &text);
    }
}

/// The theme chosen in the View menu (`theme.txt`: `theme=system|light|dark`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// The desktop's colour-scheme preference.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    const FILE: &'static str = "theme.txt";

    /// Read the saved choice; anything absent or unknown is [`ThemeChoice::System`].
    pub fn load(dir: &ConfigDir) -> Self {
        let text = fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        match text.trim() {
            "theme=light" => Self::Light,
            "theme=dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// Save the choice (errors are ignored).
    pub fn save(self, dir: &ConfigDir) {
        let name = match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        };
        let _ = dir.write(Self::FILE, &format!("theme={name}\n"));
    }
}

/// Window size and position, remembered between runs (`window.txt`: `w h [x y]`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowGeometry {
    /// Inner size in points.
    pub size: [f32; 2],
    /// Outer position in points, if known.
    pub pos: Option<[f32; 2]>,
}

impl WindowGeometry {
    const FILE: &'static str = "window.txt";

    /// Read the saved geometry; `None` if absent or invalid.
    pub fn load(dir: &ConfigDir) -> Option<Self> {
        let text = fs::read_to_string(dir.file(Self::FILE)).ok()?;
        let nums: Vec<f32> = text
            .split_whitespace()
            .filter_map(|t| t.parse().ok())
            .collect();
        if nums.len() < 2 || nums.iter().any(|n| !n.is_finite()) {
            return None;
        }
        let size = [nums[0].clamp(300.0, 8000.0), nums[1].clamp(200.0, 8000.0)];
        let pos = (nums.len() >= 4).then(|| [nums[2], nums[3]]);
        Some(Self { size, pos })
    }

    /// Save the geometry (errors are ignored).
    pub fn save(&self, dir: &ConfigDir) {
        let mut text = format!("{} {}", self.size[0].round(), self.size[1].round());
        if let Some([x, y]) = self.pos {
            text.push_str(&format!(" {} {}", x.round(), y.round()));
        }
        text.push('\n');
        let _ = dir.write(Self::FILE, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gitextrust-cfg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn recent_list_is_mru_unique_capped_and_persisted() {
        let dir = temp("recent");
        let cfg = ConfigDir::new(&dir);
        let mut recent = RecentRepos::load(Some(cfg.clone()));
        assert!(recent.paths().is_empty());
        for i in 0..25 {
            recent.push(Path::new(&format!("/repo/{i}")));
        }
        recent.push(Path::new("/repo/20"));
        assert_eq!(recent.paths().len(), MAX_RECENT);
        assert_eq!(recent.paths()[0], Path::new("/repo/20"));
        assert_eq!(recent.paths()[1], Path::new("/repo/24"));
        let reloaded = RecentRepos::load(Some(cfg.clone()));
        assert_eq!(reloaded.paths(), recent.paths());
        let text = fs::read_to_string(dir.join("recent.txt")).unwrap();
        assert!(text.starts_with("/repo/20\n/repo/24\n"));
        let mut reloaded = reloaded;
        reloaded.clear();
        assert!(RecentRepos::load(Some(cfg)).paths().is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn checkout_preferences_round_trip_and_never_keep_reset() {
        let dir = temp("checkout");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(CheckoutPrefs::load(&cfg), CheckoutPrefs::default());
        let prefs = CheckoutPrefs {
            local_changes: LocalChanges::Stash,
            pop_stash: Some(false),
        };
        prefs.save(&cfg);
        assert_eq!(CheckoutPrefs::load(&cfg), prefs);
        let reset = CheckoutPrefs {
            local_changes: LocalChanges::Reset,
            pop_stash: None,
        };
        reset.save(&cfg);
        assert_eq!(CheckoutPrefs::load(&cfg), CheckoutPrefs::default());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stash_preferences_round_trip() {
        let dir = temp("stash");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(StashPrefs::load(&cfg), StashPrefs::default());
        let prefs = StashPrefs {
            include_untracked: true,
            keep_index: false,
            drop_without_asking: true,
            show_count: true,
        };
        prefs.save(&cfg);
        assert_eq!(StashPrefs::load(&cfg), prefs);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn remote_preferences_round_trip() {
        let dir = temp("remote");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(RemotePrefs::load(&cfg), RemotePrefs::default());
        let prefs = RemotePrefs {
            default_pull: PullAction::FetchPruneAll,
            form_pull: PullAction::Rebase,
            autostash: true,
            keep_dialog_open: false,
            confirm_new_branch: false,
            confirm_tracking: false,
            confirm_fetch_prune: false,
            on_rejected: Some(RejectedAction::DefaultPull),
        };
        prefs.save(&cfg);
        assert_eq!(RemotePrefs::load(&cfg), prefs);
        // A `no` of an earlier build is not a choice.
        cfg.write(RemotePrefs::FILE, "keep_dialog_open=no\n")
            .unwrap();
        assert!(RemotePrefs::load(&cfg).keep_dialog_open);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn clone_preferences_never_keep_a_password() {
        let dir = temp("clone");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(ClonePrefs::load(&cfg), ClonePrefs::default());
        let mut prefs = ClonePrefs::default();
        for i in 0..25 {
            prefs.add_source(&format!("/repo/{i}"));
        }
        prefs.add_source("https://ada:s3cr@t@example.com/a.git");
        prefs.add_source("/repo/24");
        prefs.add_source("https://ada:other@example.com/a.git");
        prefs.destination = Some("/home/ada/src".to_owned());
        prefs.submodules = false;
        assert_eq!(prefs.sources.len(), MAX_CLONE_SOURCES);
        assert_eq!(prefs.sources[0], "https://ada@example.com/a.git");
        assert_eq!(prefs.sources[1], "/repo/24");
        prefs.save(&cfg);
        let text = fs::read_to_string(dir.join("clone.txt")).unwrap();
        assert!(!text.contains("s3cr") && !text.contains("other"), "{text}");
        assert_eq!(ClonePrefs::load(&cfg), prefs);
        assert_eq!(strip_password("git@host:a.git"), "git@host:a.git");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn clone_preferences_never_keep_an_access_token() {
        let dir = temp("clone-token");
        let cfg = ConfigDir::new(&dir);
        let mut prefs = ClonePrefs::default();
        for url in [
            "https://ghp_abc123@github.com/o/a.git",
            "https://glpat-abc123:x-oauth-basic@example.com/o/b.git",
        ] {
            prefs.add_source(url);
        }
        assert_eq!(
            prefs.sources,
            ["https://example.com/o/b.git", "https://github.com/o/a.git"]
        );
        assert_eq!(strip_password("https://ada@host/r"), "https://ada@host/r");
        // Also one an earlier build saved.
        cfg.write(ClonePrefs::FILE, "source=https://ghp_old@host/r\n")
            .unwrap();
        assert_eq!(ClonePrefs::load(&cfg).sources, ["https://host/r"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn grid_preferences_gray_non_relative_text_only_when_asked() {
        let dir = temp("grid");
        let cfg = ConfigDir::new(&dir);
        assert!(!GridPrefs::load(&cfg).draw_non_relatives_text_gray);
        cfg.write(GridPrefs::FILE, "draw_non_relatives_text_gray=yes\n")
            .unwrap();
        let prefs = GridPrefs::load(&cfg);
        assert!(prefs.draw_non_relatives_text_gray);
        assert!(prefs.show_artificial_commits);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn theme_choice_round_trips_and_defaults_to_system() {
        let dir = temp("theme");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(ThemeChoice::load(&cfg), ThemeChoice::System);
        for choice in [ThemeChoice::Light, ThemeChoice::Dark, ThemeChoice::System] {
            choice.save(&cfg);
            assert_eq!(ThemeChoice::load(&cfg), choice);
        }
        cfg.write(ThemeChoice::FILE, "theme=solarized\n").unwrap();
        assert_eq!(ThemeChoice::load(&cfg), ThemeChoice::System);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn window_geometry_round_trips() {
        let dir = temp("window");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(WindowGeometry::load(&cfg), None);
        let g = WindowGeometry {
            size: [1000.0, 700.0],
            pos: Some([10.0, 20.0]),
        };
        g.save(&cfg);
        assert_eq!(WindowGeometry::load(&cfg), Some(g));
        let _ = fs::remove_dir_all(dir);
    }
}
