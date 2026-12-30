//! Persistent user settings: the recent and favourite repositories, the window geometry, the
//! settings of the revision grid, the theme, the terminal and the answers of the checkout, pull,
//! push and clone dialogs.
//!
//! Files live in `$XDG_CONFIG_HOME/gitextrust/` (default `~/.config/gitextrust/`). The directory
//! is injectable ([`ConfigDir::new`]) so tests never touch the real home.
//!
//! A settings file is `key=value` lines. A save reads the file again and replaces only the lines
//! of the keys that changed ([`Prefs::save`]): lines this program does not know stay, and so does
//! what another process wrote meanwhile.

use std::borrow::Cow;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use gitext_git::{LocalChanges, RecurseSubmodules, SortOrder, redact_passwords};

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

    pub(crate) fn write(&self, name: &str, text: impl AsRef<[u8]>) -> io::Result<()> {
        fs::create_dir_all(&self.0)?;
        replace_file(&self.file(name), text.as_ref())
    }

    /// Make `name`, if it is not there yet, and let nobody but the user read it: what is
    /// written over it keeps that.
    fn keep_private(&self, name: &str) -> io::Result<()> {
        fs::create_dir_all(&self.0)?;
        let file = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(self.file(name))?;
        file.set_permissions(fs::Permissions::from_mode(0o600))
    }

    /// What is in `name`; nothing if there is no such file.
    pub(crate) fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        match fs::read(self.file(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            read => read,
        }
    }
}

/// The file `path` stands for: where its chain of symlinks ends, which need not exist yet.
fn link_target(path: &Path) -> PathBuf {
    let mut path = path.to_owned();
    // As many as the kernel follows; a loop then fails when it is opened.
    for _ in 0..40 {
        let Ok(next) = fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(next);
    }
    path
}

/// Give `path` the contents `text` so that a write that fails, on a full disk say, leaves what was
/// there: a new file beside it is renamed over it. A symlink stays one and the permissions stay.
/// Where no file can be made beside it, it is written in place.
/// No `fsync`, which can stall the window for seconds on a busy disk: ext4 and btrfs write a file
/// that replaces another one out before the rename counts.
fn replace_file(path: &Path, text: &[u8]) -> io::Result<()> {
    static TEMP: AtomicUsize = AtomicUsize::new(0);
    let target = link_target(path);
    // A rename would replace a read-only file too: ask as a plain write would, without one.
    let old = match fs::OpenOptions::new().write(true).open(&target) {
        Ok(file) => Some(file.metadata()?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    if old.as_ref().is_some_and(|old| !old.is_file()) {
        return fs::write(&target, text);
    }
    let mut temp = target.clone().into_os_string();
    temp.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = PathBuf::from(temp);
    let _ = fs::remove_file(&temp);
    let mut file = match fs::File::create_new(&temp) {
        Ok(file) => file,
        Err(e)
            if old.is_some()
                && matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            return fs::write(&target, text);
        }
        Err(e) => return Err(e),
    };
    let written = old
        .as_ref()
        .map_or(Ok(()), |old| file.set_permissions(old.permissions()))
        .and_then(|()| file.write_all(text))
        .and_then(|()| fs::rename(&temp, &target));
    match written {
        Ok(()) => Ok(()),
        // A file that is a mount point of its own cannot be renamed over.
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {
            let _ = fs::remove_file(&temp);
            fs::write(&target, text)
        }
        Err(e) => {
            let _ = fs::remove_file(&temp);
            Err(e)
        }
    }
}

/// The lines of one key: none, one, or one for each entry of a list.
pub type Line = (&'static str, Vec<String>);

/// `old` with the lines of the keys in `changes` replaced by theirs, where the first of them
/// stood, or appended. Every other line stays as it is.
fn edit_lines(old: &[u8], changes: &[Line]) -> Vec<u8> {
    let mut new = Vec::with_capacity(old.len());
    let mut done = vec![false; changes.len()];
    let add = |new: &mut Vec<u8>, (key, values): &Line| {
        // A value with a line break cannot be stored one per line.
        for value in values.iter().filter(|v| !v.contains(['\n', '\r'])) {
            if !new.is_empty() && !new.ends_with(b"\n") {
                new.push(b'\n');
            }
            new.extend_from_slice(format!("{key}={value}\n").as_bytes());
        }
    };
    for line in old.split_inclusive(|&b| b == b'\n') {
        let equals = line.iter().position(|&b| b == b'=');
        let key = equals.map(|at| line[..at].trim_ascii());
        match changes.iter().position(|c| Some(c.0.as_bytes()) == key) {
            Some(at) => {
                if !std::mem::replace(&mut done[at], true) {
                    add(&mut new, &changes[at]);
                }
            }
            None => new.extend_from_slice(line),
        }
    }
    for (change, done) in changes.iter().zip(done) {
        if !done {
            add(&mut new, change);
        }
    }
    new
}

/// Settings kept in a file of their own.
pub trait Prefs: Clone + Default + PartialEq {
    /// The name of the file.
    const FILE: &'static str;

    /// The file holds a password: it is made for the user's eyes only.
    const PRIVATE: bool = false;

    /// What the lines of the file say; anything absent or unknown keeps its default.
    fn parse(text: &str) -> Self;

    /// Every key this program writes, with its values. A default may have none.
    fn lines(&self) -> Vec<Line>;

    /// Read the saved settings. A file that cannot be read gives the defaults.
    fn load(dir: &ConfigDir) -> Self {
        Self::try_load(dir).unwrap_or_default()
    }

    /// [`Prefs::load`] that tells why a file cannot be read.
    fn try_load(dir: &ConfigDir) -> io::Result<Self> {
        let text = dir.read(Self::FILE)?;
        Ok(Self::parse(&String::from_utf8_lossy(&text)))
    }

    /// The lines that differ from those of `before`.
    fn changed(&self, before: &Self) -> Vec<Line> {
        let before = before.lines();
        let mut lines = self.lines();
        lines.retain(|line| !before.contains(line));
        lines
    }

    /// Write what changed since `before` into the file as it is now.
    fn save(&self, dir: &ConfigDir, before: &Self) -> io::Result<()> {
        let changes = self.changed(before);
        if changes.is_empty() {
            return Ok(());
        }
        let text = edit_lines(&dir.read(Self::FILE)?, &changes);
        if Self::PRIVATE {
            dir.keep_private(Self::FILE)?;
        }
        dir.write(Self::FILE, text)
    }

    /// Read the file, `change` it and save that. Returns what it says now.
    fn update(dir: &ConfigDir, change: impl FnOnce(&mut Self)) -> io::Result<Self> {
        let before = Self::try_load(dir)?;
        let mut after = before.clone();
        change(&mut after);
        after.save(dir, &before)?;
        Ok(after)
    }

    /// `self` with what changed from `before` to `after`, without a file.
    fn merged(&self, before: &Self, after: &Self) -> Self {
        let text = edit_lines(&edit_lines(&[], &self.lines()), &after.changed(before));
        Self::parse(&String::from_utf8_lossy(&text))
    }
}

/// Change the settings held in `prefs` and save the change. A dialog that remembers an answer
/// does not report a file it cannot write.
pub(crate) fn remember<T: Prefs>(prefs: &mut T, dir: Option<&ConfigDir>, change: impl Fn(&mut T)) {
    change(prefs);
    if let Some(saved) = dir.and_then(|dir| T::update(dir, &change).ok()) {
        *prefs = saved;
    }
}

/// Put `chosen` into `field` if it is not what the dialog showed. What the user left alone is not
/// saved: another instance of the program may have saved something else since.
pub(crate) fn keep_choice<T: PartialEq>(field: &mut T, chosen: T, shown: &T) {
    if chosen != *shown {
        *field = chosen;
    }
}

fn yes_no(on: bool) -> Vec<String> {
    vec![if on { "yes" } else { "no" }.to_owned()]
}

/// A line that is only there when the setting is on.
fn only_yes(on: bool) -> Vec<String> {
    on.then(|| "yes".to_owned()).into_iter().collect()
}

/// A list kept in a file of its own, one entry per line, which every running instance adds to.
trait Entry: Clone {
    const FILE: &'static str;
    /// The entry of a line, if it holds one.
    fn parse(line: &str) -> Option<Self>;
    /// The line of the entry, if it can be stored one per line.
    fn line(&self) -> Option<String>;
}

fn parse_list<T: Entry>(text: &[u8]) -> Vec<T> {
    String::from_utf8_lossy(text)
        .lines()
        .filter_map(T::parse)
        .collect()
}

fn load_list<T: Entry>(dir: Option<&ConfigDir>) -> Vec<T> {
    dir.and_then(|dir| dir.read(T::FILE).ok())
        .map_or_else(Vec::new, |text| parse_list(&text))
}

/// `change` the list as the file has it now, not as it was read before, and write that back: what
/// another instance saved meanwhile stays. `held` becomes the result. A file that cannot be read
/// is not written over.
fn change_list<T: Entry>(
    dir: Option<&ConfigDir>,
    held: &mut Vec<T>,
    change: impl FnOnce(&mut Vec<T>),
) {
    let read = dir.map(|dir| (dir, dir.read(T::FILE)));
    let Some((dir, Ok(text))) = read else {
        change(held);
        return;
    };
    *held = parse_list(&text);
    change(held);
    let text: String = held
        .iter()
        .filter_map(T::line)
        .flat_map(|line| [line, "\n".to_owned()])
        .collect();
    // Failing to save a list must never disturb the user.
    let _ = dir.write(T::FILE, &text);
}

/// A line of a list cannot hold a path with a line break.
fn storable(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().into_owned();
    (!text.contains(['\n', '\r'])).then_some(text)
}

impl Entry for PathBuf {
    const FILE: &'static str = "recent.txt";

    fn parse(line: &str) -> Option<Self> {
        let line = line.trim();
        (!line.is_empty()).then(|| PathBuf::from(line))
    }

    fn line(&self) -> Option<String> {
        storable(self)
    }
}

/// The most recently used repositories, newest first (`recent.txt`, one path per line).
#[derive(Clone, Debug, Default)]
pub struct RecentRepos {
    dir: Option<ConfigDir>,
    paths: Vec<PathBuf>,
}

impl RecentRepos {
    /// Load the list from `dir` (missing file means empty). With `None` the list is memory only.
    pub fn load(dir: Option<ConfigDir>) -> Self {
        let mut paths = load_list::<PathBuf>(dir.as_ref());
        paths.truncate(MAX_RECENT);
        Self { dir, paths }
    }

    /// The paths, newest first.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Read the file again: another instance may have written it.
    pub fn reload(&mut self) {
        if self.dir.is_some() {
            *self = Self::load(self.dir.take());
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut Vec<PathBuf>)) {
        change_list(self.dir.as_ref(), &mut self.paths, |paths| {
            change(paths);
            paths.truncate(MAX_RECENT);
        });
    }

    /// Move (or add) `path` to the front and save.
    pub fn push(&mut self, path: &Path) {
        self.change(|paths| {
            paths.retain(|p| p != path);
            paths.insert(0, path.to_owned());
        });
    }

    /// Keep the entries that `keep` accepts and save.
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.change(|paths| paths.retain(|p| keep(p)));
    }

    /// Forget every entry and save.
    pub fn clear(&mut self) {
        self.change(Vec::clear);
    }
}

/// A favourite repository: GE's `Repository` with a category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favourite {
    pub path: PathBuf,
    /// Never empty.
    pub category: String,
}

/// `name` as a category is stored: without blanks around it and without tabs or line breaks.
pub fn category_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    name.trim().to_owned()
}

impl Entry for Favourite {
    const FILE: &'static str = "favourites.txt";

    /// `category<TAB>path`.
    fn parse(line: &str) -> Option<Self> {
        let (category, path) = line.split_once('\t')?;
        let category = category_name(category);
        (!category.is_empty() && !path.is_empty()).then(|| Favourite {
            path: PathBuf::from(path),
            category,
        })
    }

    fn line(&self) -> Option<String> {
        storable(&self.path).map(|path| format!("{}\t{path}", self.category))
    }
}

/// The favourite repositories in the order they were added (`favourites.txt`): GE's favourite
/// history. A repository is a favourite while it has a category.
#[derive(Clone, Debug, Default)]
pub struct Favourites {
    dir: Option<ConfigDir>,
    entries: Vec<Favourite>,
}

impl Favourites {
    /// Load the list from `dir` (missing file means empty). With `None` the list is memory only.
    pub fn load(dir: Option<ConfigDir>) -> Self {
        let entries = load_list(dir.as_ref());
        Self { dir, entries }
    }

    pub fn entries(&self) -> &[Favourite] {
        &self.entries
    }

    /// Read the file again: another instance may have written it.
    pub fn reload(&mut self) {
        if self.dir.is_some() {
            *self = Self::load(self.dir.take());
        }
    }

    /// The category of `path`, if it is a favourite.
    pub fn category_of(&self, path: &Path) -> Option<&str> {
        let found = self.entries.iter().find(|f| f.path == path);
        found.map(|f| f.category.as_str())
    }

    /// The categories in use, sorted.
    pub fn categories(&self) -> Vec<&str> {
        let mut all: Vec<&str> = self.entries.iter().map(|f| f.category.as_str()).collect();
        all.sort_by_cached_key(|c| (c.to_lowercase(), (*c).to_owned()));
        all.dedup();
        all
    }

    /// The favourites of `category`, in the order they were added.
    pub fn of<'a>(&'a self, category: &'a str) -> impl Iterator<Item = &'a Path> {
        let of = self.entries.iter().filter(move |f| f.category == category);
        of.map(|f| f.path.as_path())
    }

    fn change(&mut self, change: impl FnOnce(&mut Vec<Favourite>)) {
        change_list(self.dir.as_ref(), &mut self.entries, change);
    }

    /// Put `path` into `category`; with `None` (or a blank name) it is no favourite any more
    /// (GE's `AssignCategoryAsync`).
    pub fn assign(&mut self, path: &Path, category: Option<&str>) {
        let category = category.map(category_name).filter(|c| !c.is_empty());
        self.change(|entries| match category {
            None => entries.retain(|f| f.path != path),
            Some(category) => match entries.iter_mut().find(|f| f.path == path) {
                Some(favourite) => favourite.category = category,
                None => entries.push(Favourite {
                    path: path.to_owned(),
                    category,
                }),
            },
        });
    }

    /// Give every favourite of the category `old` the category `new`; with `None` they are no
    /// favourites any more.
    pub fn rename_category(&mut self, old: &str, new: Option<&str>) {
        let new = new.map(category_name).filter(|c| !c.is_empty());
        self.change(|entries| match new {
            None => entries.retain(|f| f.category != old),
            Some(new) => {
                for favourite in entries.iter_mut().filter(|f| f.category == old) {
                    favourite.category.clone_from(&new);
                }
            }
        });
    }

    /// Keep the entries that `keep` accepts and save.
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.change(|entries| entries.retain(|f| keep(&f.path)));
    }
}

/// What is remembered about other programs (`shell.txt`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellPrefs {
    /// The command that opens a terminal, as typed; empty finds one (see [`crate::terminal`]).
    pub terminal: String,
}

impl Prefs for ShellPrefs {
    const FILE: &'static str = "shell.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            if let Some(("terminal", value)) = line.split_once('=') {
                value.trim().clone_into(&mut prefs.terminal);
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let terminal = (!self.terminal.is_empty()).then(|| self.terminal.clone());
        vec![("terminal", terminal.into_iter().collect())]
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

impl Prefs for CheckoutPrefs {
    const FILE: &'static str = "checkout.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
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

    fn lines(&self) -> Vec<Line> {
        let local = match self.local_changes {
            LocalChanges::Merge => Some("merge"),
            LocalChanges::Stash => Some("stash"),
            LocalChanges::Keep | LocalChanges::Reset => None,
        };
        let pop = self.pop_stash.map(|pop| if pop { "yes" } else { "no" });
        vec![
            (
                "local_changes",
                local.map(str::to_owned).into_iter().collect(),
            ),
            ("pop_stash", pop.map(str::to_owned).into_iter().collect()),
        ]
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

impl Prefs for StashPrefs {
    const FILE: &'static str = "stash.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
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

    fn lines(&self) -> Vec<Line> {
        vec![
            ("include_untracked", only_yes(self.include_untracked)),
            ("keep_index", only_yes(self.keep_index)),
            ("drop_without_asking", only_yes(self.drop_without_asking)),
            ("show_count", only_yes(self.show_count)),
        ]
    }
}

/// Settings of the revision grid (`grid.txt`): what GE's View menu chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPrefs {
    /// GE's `RevisionGraphShowArtificialCommits`: the working directory and commit index rows.
    pub show_artificial_commits: bool,
    /// GE's `RevisionGraphDrawNonRelativesTextGray`: gray the text of the rows that are not
    /// ancestors of HEAD (their graph lanes are gray either way).
    pub draw_non_relatives_text_gray: bool,
    /// GE's `RevisionGraphDrawNonRelativesGray`: gray the graph lanes of those rows.
    pub draw_non_relatives_gray: bool,
    /// GE's `ShowStashes`: the stash entries are rows of their own.
    pub show_stashes: bool,
    /// GE's `ShowRemoteBranches`: the labels of remote branches.
    pub show_remote_branches: bool,
    /// GE's `ShowTags`: the labels of tags.
    pub show_tags: bool,
    /// GE's `ShowAuthorDate`: the date column has the author date, not the commit date.
    pub show_author_date: bool,
    /// GE's `RelativeDate`: "3 days ago" instead of the date.
    pub relative_date: bool,
    /// The revision graph column.
    pub show_graph_column: bool,
    /// The author name column.
    pub show_author_column: bool,
    /// The date column.
    pub show_date_column: bool,
    /// The commit id column.
    pub show_id_column: bool,
    /// GE's `ShowBuildStatusIconColumn` and `ShowBuildStatusTextColumn`: what the build status
    /// column shows, where there is build server integration.
    pub show_build_icon: bool,
    pub show_build_text: bool,
    /// GE's `RevisionSortOrder`.
    pub sort: SortOrder,
}

impl Default for GridPrefs {
    fn default() -> Self {
        Self {
            show_artificial_commits: true,
            draw_non_relatives_text_gray: false,
            draw_non_relatives_gray: true,
            show_stashes: true,
            show_remote_branches: true,
            show_tags: true,
            show_author_date: true,
            relative_date: true,
            show_graph_column: true,
            show_author_column: true,
            show_date_column: true,
            show_id_column: true,
            show_build_icon: true,
            show_build_text: true,
            sort: SortOrder::GitDefault,
        }
    }
}

/// The `yes`/`no` settings of [`GridPrefs`].
type GridFlag = (&'static str, fn(&mut GridPrefs) -> &mut bool);

const GRID_FLAGS: [GridFlag; 14] = [
    ("show_artificial_commits", |p| {
        &mut p.show_artificial_commits
    }),
    ("draw_non_relatives_text_gray", |p| {
        &mut p.draw_non_relatives_text_gray
    }),
    ("draw_non_relatives_gray", |p| {
        &mut p.draw_non_relatives_gray
    }),
    ("show_stashes", |p| &mut p.show_stashes),
    ("show_remote_branches", |p| &mut p.show_remote_branches),
    ("show_tags", |p| &mut p.show_tags),
    ("show_author_date", |p| &mut p.show_author_date),
    ("relative_date", |p| &mut p.relative_date),
    ("show_graph_column", |p| &mut p.show_graph_column),
    ("show_author_column", |p| &mut p.show_author_column),
    ("show_date_column", |p| &mut p.show_date_column),
    ("show_id_column", |p| &mut p.show_id_column),
    ("show_build_icon", |p| &mut p.show_build_icon),
    ("show_build_text", |p| &mut p.show_build_text),
];

fn sort_name(sort: SortOrder) -> &'static str {
    match sort {
        SortOrder::GitDefault => "git",
        SortOrder::AuthorDate => "author_date",
        SortOrder::Topology => "topology",
    }
}

impl Prefs for GridPrefs {
    const FILE: &'static str = "grid.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            if key == "sort" {
                for sort in [SortOrder::AuthorDate, SortOrder::Topology] {
                    if value == sort_name(sort) {
                        prefs.sort = sort;
                    }
                }
                if value == sort_name(SortOrder::GitDefault) {
                    prefs.sort = SortOrder::GitDefault;
                }
            } else if let Some((_, flag)) = GRID_FLAGS.iter().find(|(name, _)| *name == key) {
                match value {
                    "yes" => *flag(&mut prefs) = true,
                    "no" => *flag(&mut prefs) = false,
                    _ => {}
                }
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let mut prefs = *self;
        let mut lines: Vec<Line> = GRID_FLAGS
            .iter()
            .map(|(name, flag)| (*name, yes_no(*flag(&mut prefs))))
            .collect();
        lines.push(("sort", vec![sort_name(self.sort).to_owned()]));
        lines
    }
}

/// Where the commit info is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommitInfoPosition {
    /// In a tab below the revision grid.
    #[default]
    Below,
    /// Beside the grid, on its left.
    Left,
    /// Beside the grid, on its right.
    Right,
}

impl CommitInfoPosition {
    fn name(self) -> &'static str {
        match self {
            Self::Below => "below",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// The layout of the main window (`layout.txt`): the layout buttons of the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutPrefs {
    /// The repository tree on the left.
    pub show_left_panel: bool,
    /// GE's `ShowSplitViewLayout`: the tabs below the revision grid.
    pub split_view: bool,
    /// GE's `CommitInfoPosition`.
    pub commit_info: CommitInfoPosition,
}

impl Default for LayoutPrefs {
    fn default() -> Self {
        Self {
            show_left_panel: true,
            split_view: true,
            commit_info: CommitInfoPosition::Below,
        }
    }
}

impl Prefs for LayoutPrefs {
    const FILE: &'static str = "layout.txt";

    fn parse(text: &str) -> Self {
        use CommitInfoPosition as P;
        let mut prefs = Self::default();
        for line in text.lines() {
            match line.trim() {
                "show_left_panel=yes" => prefs.show_left_panel = true,
                "show_left_panel=no" => prefs.show_left_panel = false,
                "split_view=yes" => prefs.split_view = true,
                "split_view=no" => prefs.split_view = false,
                "commit_info=below" => prefs.commit_info = P::Below,
                "commit_info=left" => prefs.commit_info = P::Left,
                "commit_info=right" => prefs.commit_info = P::Right,
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![
            ("show_left_panel", yes_no(self.show_left_panel)),
            ("split_view", yes_no(self.split_view)),
            ("commit_info", vec![self.commit_info.name().to_owned()]),
        ]
    }
}

/// How many texts of the filter box are remembered (GE's `MaxFilterItems`).
pub const MAX_REVISION_FILTERS: usize = 30;

/// What is remembered of the revision filters (`filter.txt`): the settings GE keeps in its
/// settings file. The other filters start afresh with the program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilterPrefs {
    /// GE's `ShowOnlyFirstParent`.
    pub first_parent: bool,
    /// GE's `HideMergeCommits`.
    pub hide_merge_commits: bool,
    /// GE's `ShowSimplifyByDecoration`.
    pub simplify_by_decoration: bool,
    /// GE's `FullHistoryInFileHistory`, of the File history window and the advanced filter.
    pub full_history: bool,
    /// GE's `SimplifyMergesInFileHistory`, likewise.
    pub simplify_merges: bool,
    /// GE's `RevisionFilterDropdowns`: the texts the filter box was applied with, newest first.
    pub revision_filters: Vec<String>,
}

impl Prefs for FilterPrefs {
    const FILE: &'static str = "filter.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let (key, value) = line.split_once('=').unwrap_or((line, ""));
            let on = value.trim() == "yes";
            match key.trim() {
                "first_parent" => prefs.first_parent = on,
                "hide_merge_commits" => prefs.hide_merge_commits = on,
                "simplify_by_decoration" => prefs.simplify_by_decoration = on,
                "full_history" => prefs.full_history = on,
                "simplify_merges" => prefs.simplify_merges = on,
                "revision_filter"
                    if !value.is_empty() && prefs.revision_filters.len() < MAX_REVISION_FILTERS =>
                {
                    prefs.revision_filters.push(value.to_owned());
                }
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![
            ("first_parent", yes_no(self.first_parent)),
            ("hide_merge_commits", yes_no(self.hide_merge_commits)),
            (
                "simplify_by_decoration",
                yes_no(self.simplify_by_decoration),
            ),
            ("full_history", yes_no(self.full_history)),
            ("simplify_merges", yes_no(self.simplify_merges)),
            ("revision_filter", self.revision_filters.clone()),
        ]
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
    /// "Recursive submodules" of the push dialog (GE's `RecursiveSubmodules`, "Check" by
    /// default).
    pub recurse_submodules: RecurseSubmodules,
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
            recurse_submodules: RecurseSubmodules::Check,
        }
    }
}

impl Prefs for RemotePrefs {
    const FILE: &'static str = "remote.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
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
                "recursive_submodules" => {
                    prefs.recurse_submodules = match value {
                        "none" => RecurseSubmodules::None,
                        "on-demand" => RecurseSubmodules::OnDemand,
                        _ => RecurseSubmodules::Check,
                    };
                }
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let rejected = RejectedAction::NAMES
            .iter()
            .find(|(a, _)| Some(*a) == self.on_rejected)
            .map(|(_, name)| (*name).to_owned());
        vec![
            ("default_pull", vec![self.default_pull.name().to_owned()]),
            ("form_pull", vec![self.form_pull.name().to_owned()]),
            ("autostash", yes_no(self.autostash)),
            ("close_process_dialog", yes_no(!self.keep_dialog_open)),
            ("confirm_new_branch", yes_no(self.confirm_new_branch)),
            ("confirm_tracking", yes_no(self.confirm_tracking)),
            ("confirm_fetch_prune", yes_no(self.confirm_fetch_prune)),
            ("on_rejected", rejected.into_iter().collect()),
            (
                "recursive_submodules",
                vec![recurse_name(self.recurse_submodules).to_owned()],
            ),
        ]
    }
}

fn recurse_name(recurse: RecurseSubmodules) -> &'static str {
    match recurse {
        RecurseSubmodules::None => "none",
        RecurseSubmodules::Check => "check",
        RecurseSubmodules::OnDemand => "on-demand",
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

impl Prefs for ClonePrefs {
    const FILE: &'static str = "clone.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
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

    fn lines(&self) -> Vec<Line> {
        vec![
            ("source", self.sources.clone()),
            ("destination", self.destination.iter().cloned().collect()),
            ("submodules", yes_no(self.submodules)),
        ]
    }
}

impl ClonePrefs {
    /// Move (or add) `url` to the front of the sources, without its password.
    pub fn add_source(&mut self, url: &str) {
        let url = strip_password(url);
        self.sources.retain(|s| *s != url);
        self.sources.insert(0, url);
        self.sources.truncate(MAX_CLONE_SOURCES);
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

impl Prefs for ThemeChoice {
    const FILE: &'static str = "theme.txt";

    fn parse(text: &str) -> Self {
        let mut choice = Self::System;
        for line in text.lines() {
            match line.trim() {
                "theme=system" => choice = Self::System,
                "theme=light" => choice = Self::Light,
                "theme=dark" => choice = Self::Dark,
                _ => {}
            }
        }
        choice
    }

    fn lines(&self) -> Vec<Line> {
        let name = match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        };
        vec![("theme", vec![name.to_owned()])]
    }
}

/// How many templates the commit window has (GE keeps a list of this length).
pub const COMMIT_TEMPLATES: usize = 10;

/// One commit message template of "Commit message settings" (GE's `CommitTemplateItem`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitTemplate {
    /// What the "Commit templates" menu shows; a template without one is not listed.
    pub name: String,
    pub text: String,
    /// `{{regex}}` in the text is replaced by what the regex finds in the branch name.
    pub regex: bool,
}

/// The checks of a message before it is committed (GE's "Commit validation"). Zero and blank
/// mean no check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitValidation {
    /// Most characters of the first line.
    pub max_first_line: usize,
    /// Most characters of any line.
    pub max_line: usize,
    pub second_line_empty: bool,
    /// The message must match it.
    pub regex: String,
}

/// Settings of the commit window (`commit.txt`). Sign-off, author, "No verify" and the GPG
/// choice are not here: GE does not remember them either.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitPrefs {
    /// GE's `CloseCommitDialogAfterCommit`.
    pub close_after_commit: bool,
    /// GE's `CloseCommitDialogAfterLastCommit`.
    pub close_after_last_commit: bool,
    /// GE's `RefreshArtificialCommitOnApplicationActivated`. On unless switched off, unlike
    /// GE: the window has always read the work tree again when it got the focus.
    pub refresh_on_focus: bool,
    /// GE's `CommitDialogSelectStagedOnEnterMessage`.
    pub select_staged_on_message: bool,
    /// GE's `CommitDialogShowOnlyMyMessages`.
    pub only_my_messages: bool,
    /// GE's `CommitDialogNumberOfPreviousMessages`.
    pub previous_messages: usize,
    /// GE's `CommitAndPushForcedWhenAmend`: "Commit & force push" when amending.
    pub force_push_when_amend: bool,
    /// GE's `DontConfirmUndoLastCommit`.
    pub undo_without_asking: bool,
    /// GE's `LastCommitMessage`: the message of the last commit made here, in any repository.
    pub last_message: String,
    /// [`COMMIT_TEMPLATES`] slots.
    pub templates: Vec<CommitTemplate>,
    pub validation: CommitValidation,
}

impl Default for CommitPrefs {
    fn default() -> Self {
        Self {
            close_after_commit: true,
            close_after_last_commit: true,
            refresh_on_focus: true,
            select_staged_on_message: true,
            only_my_messages: false,
            previous_messages: 6,
            force_push_when_amend: false,
            undo_without_asking: false,
            last_message: String::new(),
            templates: vec![CommitTemplate::default(); COMMIT_TEMPLATES],
            validation: CommitValidation::default(),
        }
    }
}

/// A text as one line of a settings file, without tabs.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(c) => out.push(c),
            None => out.push('\\'),
        }
    }
    out
}

impl Prefs for CommitPrefs {
    const FILE: &'static str = "commit.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            // Values are not trimmed: a template may end in a space.
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let on = value.trim() == "yes";
            let off = value.trim() == "no";
            let number = value.trim().parse::<usize>().ok();
            match key.trim() {
                "close_after_commit" if on || off => prefs.close_after_commit = on,
                "close_after_last_commit" if on || off => prefs.close_after_last_commit = on,
                "refresh_on_focus" if on || off => prefs.refresh_on_focus = on,
                "select_staged_on_message" if on || off => prefs.select_staged_on_message = on,
                "only_my_messages" => prefs.only_my_messages = on,
                "force_push_when_amend" => prefs.force_push_when_amend = on,
                "undo_without_asking" => prefs.undo_without_asking = on,
                "previous_messages" => {
                    prefs.previous_messages = number.unwrap_or(prefs.previous_messages).min(100);
                }
                "last_message" => prefs.last_message = unescape(value),
                "template" => {
                    let mut parts = value.splitn(4, '\t');
                    let slot = parts.next().and_then(|s| s.parse::<usize>().ok());
                    let regex = parts.next() == Some("1");
                    let (Some(name), Some(text)) = (parts.next(), parts.next()) else {
                        continue;
                    };
                    if let Some(template) = slot.and_then(|s| prefs.templates.get_mut(s)) {
                        *template = CommitTemplate {
                            name: unescape(name),
                            text: unescape(text),
                            regex,
                        };
                    }
                }
                "max_first_line" => prefs.validation.max_first_line = number.unwrap_or(0),
                "max_line" => prefs.validation.max_line = number.unwrap_or(0),
                "second_line_empty" => prefs.validation.second_line_empty = on,
                "message_regex" => prefs.validation.regex = unescape(value),
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let text = |value: &str| {
            let line = (!value.is_empty()).then(|| escape(value));
            line.into_iter().collect()
        };
        let number = |value: usize| vec![value.to_string()];
        let templates = self
            .templates
            .iter()
            .enumerate()
            .filter(|(_, t)| **t != CommitTemplate::default())
            .map(|(slot, t)| {
                let regex = u8::from(t.regex);
                format!("{slot}\t{regex}\t{}\t{}", escape(&t.name), escape(&t.text))
            })
            .collect();
        let validation = &self.validation;
        vec![
            ("close_after_commit", yes_no(self.close_after_commit)),
            (
                "close_after_last_commit",
                yes_no(self.close_after_last_commit),
            ),
            ("refresh_on_focus", yes_no(self.refresh_on_focus)),
            (
                "select_staged_on_message",
                yes_no(self.select_staged_on_message),
            ),
            ("only_my_messages", only_yes(self.only_my_messages)),
            (
                "force_push_when_amend",
                only_yes(self.force_push_when_amend),
            ),
            ("undo_without_asking", only_yes(self.undo_without_asking)),
            ("previous_messages", number(self.previous_messages)),
            ("last_message", text(&self.last_message)),
            ("template", templates),
            ("max_first_line", number(validation.max_first_line)),
            ("max_line", number(validation.max_line)),
            ("second_line_empty", only_yes(validation.second_line_empty)),
            ("message_regex", text(&validation.regex)),
        ]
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
            .lines()
            .next()?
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

    /// Save the geometry (errors are ignored). Lines after the first are not this program's.
    pub fn save(&self, dir: &ConfigDir) {
        let mut text = format!("{} {}", self.size[0].round(), self.size[1].round());
        if let Some([x, y]) = self.pos {
            text.push_str(&format!(" {} {}", x.round(), y.round()));
        }
        text.push('\n');
        let Ok(old) = dir.read(Self::FILE) else {
            return;
        };
        let mut text = text.into_bytes();
        text.extend(old.split_inclusive(|&b| b == b'\n').skip(1).flatten());
        let _ = dir.write(Self::FILE, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Save `prefs` over what the file says.
    fn store<T: Prefs>(prefs: &T, dir: &ConfigDir) {
        prefs.save(dir, &T::load(dir)).unwrap();
    }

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
    fn two_instances_keep_each_others_recent_entries() {
        let dir = temp("recent-two");
        let cfg = ConfigDir::new(&dir);
        let mut first = RecentRepos::load(Some(cfg.clone()));
        first.push(Path::new("/repo/old"));
        let mut second = RecentRepos::load(Some(cfg.clone()));
        // Each of them holds a list that does not know of the other's entry.
        first.push(Path::new("/repo/first"));
        second.push(Path::new("/repo/second"));
        let paths = |r: &RecentRepos| r.paths().to_vec();
        let expected = ["/repo/second", "/repo/first", "/repo/old"].map(PathBuf::from);
        assert_eq!(paths(&second), expected);
        assert_eq!(paths(&RecentRepos::load(Some(cfg.clone()))), expected);
        // Removing one does not bring back what the other removed meanwhile.
        second.retain(|p| p != Path::new("/repo/old"));
        first.retain(|p| p != Path::new("/repo/second"));
        assert_eq!(
            paths(&RecentRepos::load(Some(cfg.clone()))),
            [PathBuf::from("/repo/first")]
        );
        second.reload();
        assert_eq!(paths(&second), [PathBuf::from("/repo/first")]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn favourites_are_kept_by_category_and_merged_with_the_file() {
        let dir = temp("favourites");
        let cfg = ConfigDir::new(&dir);
        let mut first = Favourites::load(Some(cfg.clone()));
        let mut second = Favourites::load(Some(cfg.clone()));
        first.assign(Path::new("/a"), Some("Work"));
        second.assign(Path::new("/b\tc"), Some(" play\n "));
        second.assign(Path::new("/d"), Some("Work"));
        let loaded = Favourites::load(Some(cfg.clone()));
        assert_eq!(loaded.entries(), second.entries());
        assert_eq!(loaded.categories(), ["play", "Work"]);
        assert_eq!(loaded.category_of(Path::new("/b\tc")), Some("play"));
        assert_eq!(
            loaded.of("Work").collect::<Vec<_>>(),
            [Path::new("/a"), Path::new("/d")]
        );
        first.rename_category("Work", Some("Job"));
        assert_eq!(first.categories(), ["Job", "play"]);
        // A blank name makes it no favourite, like GE.
        first.assign(Path::new("/a"), Some("  "));
        assert_eq!(first.category_of(Path::new("/a")), None);
        first.rename_category("Job", None);
        assert_eq!(first.categories(), ["play"]);
        assert_eq!(
            fs::read_to_string(dir.join("favourites.txt")).unwrap(),
            "play\t/b\tc\n"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_terminal_is_remembered_as_typed() {
        let dir = temp("shell");
        let cfg = ConfigDir::new(&dir);
        let prefs = ShellPrefs {
            terminal: "foot -o a=b {dir}".to_owned(),
        };
        store(&prefs, &cfg);
        assert_eq!(ShellPrefs::load(&cfg), prefs);
        store(&ShellPrefs::default(), &cfg);
        assert_eq!(fs::read_to_string(dir.join("shell.txt")).unwrap(), "");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn commit_preferences_round_trip_with_line_breaks_in_texts() {
        let dir = temp("commit");
        let cfg = ConfigDir::new(&dir);
        assert_eq!(CommitPrefs::load(&cfg), CommitPrefs::default());
        let mut prefs = CommitPrefs {
            close_after_commit: false,
            refresh_on_focus: false,
            previous_messages: 3,
            last_message: "one\n\nback\\slash\ttab  ".to_owned(),
            validation: CommitValidation {
                max_first_line: 50,
                second_line_empty: true,
                regex: r"^\w+: =".to_owned(),
                ..CommitValidation::default()
            },
            ..CommitPrefs::default()
        };
        prefs.templates[3] = CommitTemplate {
            name: "fix = it".to_owned(),
            text: "fix: \r\n\n{{\\d+}} ".to_owned(),
            regex: true,
        };
        store(&prefs, &cfg);
        assert_eq!(CommitPrefs::load(&cfg), prefs);
        // Emptied again: the lines go.
        prefs.templates[3] = CommitTemplate::default();
        prefs.last_message.clear();
        store(&prefs, &cfg);
        assert_eq!(CommitPrefs::load(&cfg), prefs);
        let text = fs::read_to_string(dir.join("commit.txt")).unwrap();
        assert!(
            !text.contains("template=") && !text.contains("last_message"),
            "{text}"
        );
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
        store(&prefs, &cfg);
        assert_eq!(CheckoutPrefs::load(&cfg), prefs);
        let reset = CheckoutPrefs {
            local_changes: LocalChanges::Reset,
            pop_stash: None,
        };
        store(&reset, &cfg);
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
        store(&prefs, &cfg);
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
            recurse_submodules: RecurseSubmodules::OnDemand,
        };
        store(&prefs, &cfg);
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
        store(&prefs, &cfg);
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
            store(&choice, &cfg);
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

    #[test]
    fn a_save_keeps_the_lines_it_does_not_change() {
        let dir = temp("keep-lines");
        let cfg = ConfigDir::new(&dir);
        let file = "# mine\nkeep_index=yes\nfuture_key=7\n\nshow_count=no\nkeep_index=yes";
        cfg.write(StashPrefs::FILE, file).unwrap();
        let before = StashPrefs::load(&cfg);
        // Nothing changed: not a byte is written.
        before.save(&cfg, &before).unwrap();
        assert_eq!(fs::read_to_string(dir.join("stash.txt")).unwrap(), file);
        // Another process writes in between.
        cfg.write(StashPrefs::FILE, format!("{file}\nshow_count=yes\n"))
            .unwrap();
        let mut after = before;
        after.keep_index = false;
        after.include_untracked = true;
        after.save(&cfg, &before).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("stash.txt")).unwrap(),
            "# mine\nfuture_key=7\n\nshow_count=no\nshow_count=yes\ninclude_untracked=yes\n"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn every_settings_file_keeps_an_unknown_line() {
        fn check<T: Prefs>(cfg: &ConfigDir, change: impl FnOnce(&mut T)) {
            // Not UTF-8: it is not this program's to rewrite.
            cfg.write(T::FILE, b"unknown=\xff\n").unwrap();
            T::update(cfg, change).unwrap();
            let text = fs::read(cfg.file(T::FILE)).unwrap();
            assert!(text.starts_with(b"unknown=\xff\n"), "{}", T::FILE);
            assert!(text.len() > 10, "{}", T::FILE);
        }
        let dir = temp("unknown");
        let cfg = ConfigDir::new(&dir);
        check::<CheckoutPrefs>(&cfg, |p| p.pop_stash = Some(true));
        check::<StashPrefs>(&cfg, |p| p.show_count = true);
        check::<FilterPrefs>(&cfg, |p| p.full_history = true);
        check::<GridPrefs>(&cfg, |p| p.show_artificial_commits = false);
        check::<LayoutPrefs>(&cfg, |p| p.split_view = false);
        check::<RemotePrefs>(&cfg, |p| p.autostash = true);
        check::<ClonePrefs>(&cfg, |p| p.add_source("/a"));
        check::<ThemeChoice>(&cfg, |p| *p = ThemeChoice::Dark);
        check::<crate::op_prefs::OperationPrefs>(&cfg, |p| p.merge_no_ff = true);
        assert_eq!(ThemeChoice::load(&cfg), ThemeChoice::Dark);

        cfg.write(WindowGeometry::FILE, "10 10\nnote 5\n").unwrap();
        let geometry = WindowGeometry {
            size: [900.0, 600.0],
            pos: None,
        };
        geometry.save(&cfg);
        let text = fs::read_to_string(dir.join("window.txt")).unwrap();
        assert_eq!(text, "900 600\nnote 5\n");
        assert_eq!(WindowGeometry::load(&cfg), Some(geometry));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_written_over() {
        let dir = temp("unreadable");
        let cfg = ConfigDir::new(&dir);
        fs::create_dir_all(dir.join("stash.txt")).unwrap();
        assert!(StashPrefs::try_load(&cfg).is_err());
        assert!(StashPrefs::update(&cfg, |p| p.show_count = true).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    /// Every name in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_save_keeps_symlinks_and_permissions_and_refuses_a_read_only_file() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = temp("replace");
        let real = temp("replace-real");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&real).unwrap();
        let cfg = ConfigDir::new(&dir);
        let keep = |p: &mut StashPrefs| p.keep_index = !p.keep_index;
        let mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let mode_of = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

        // As chezmoi or stow leave it: a link, relative, to a file of another directory, which
        // need not exist yet.
        let target = real.join("stash");
        let link = dir.join(StashPrefs::FILE);
        let relative = Path::new("..")
            .join(real.file_name().unwrap())
            .join("stash");
        symlink(relative, &link).unwrap();
        StashPrefs::update(&cfg, keep).unwrap();
        assert!(link.is_symlink());
        assert!(
            fs::read_to_string(&target)
                .unwrap()
                .contains("keep_index=yes")
        );
        mode(&target, 0o600);
        StashPrefs::update(&cfg, keep).unwrap();
        assert!(link.is_symlink() && !target.is_symlink());
        assert!(!fs::read_to_string(&target).unwrap().contains("keep_index"));
        assert_eq!(mode_of(&target), 0o600);
        assert_eq!(names(&real), ["stash"]);
        assert_eq!(names(&dir), [StashPrefs::FILE]);

        mode(&target, 0o400);
        let before = fs::read(&target).unwrap();
        let error = StashPrefs::update(&cfg, keep).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&target).unwrap(), before);
        assert_eq!(mode_of(&target), 0o400);

        // A directory nothing can be made in still has its file written.
        mode(&target, 0o644);
        mode(&real, 0o500);
        let saved = StashPrefs::update(&cfg, keep);
        mode(&real, 0o700);
        saved.unwrap();
        assert!(
            fs::read_to_string(&target)
                .unwrap()
                .contains("keep_index=yes")
        );
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(real);
    }

    /// The child of the next test: its writes all fail.
    #[test]
    fn a_save_on_a_full_disk_child() {
        let Some(dir) = std::env::var_os("GITEXTRUST_TEST_FULL_DISK") else {
            return;
        };
        let saved = StashPrefs::update(&ConfigDir::new(dir), |p| p.keep_index = true);
        assert!(saved.is_err(), "{saved:?}");
    }

    #[test]
    fn a_save_on_a_full_disk_leaves_the_file_as_it_was() {
        let dir = temp("full");
        let cfg = ConfigDir::new(&dir);
        let before = "keep_index=no\nfuture=1\n";
        cfg.write(StashPrefs::FILE, before).unwrap();
        // No file may grow beyond nothing, which stands in for a disk without room.
        let child = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; ulimit -f 0; exec \"$0\" \"$@\""])
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", "config::tests::a_save_on_a_full_disk_child"])
            .env("GITEXTRUST_TEST_FULL_DISK", &dir)
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && out.contains("1 passed"), "{out}");
        assert_eq!(
            fs::read_to_string(cfg.file(StashPrefs::FILE)).unwrap(),
            before
        );
        assert_eq!(names(&dir), [StashPrefs::FILE]);
        let _ = fs::remove_dir_all(dir);
    }
}
