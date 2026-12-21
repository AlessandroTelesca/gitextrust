//! The blame of one file as of one commit, like GE's `BlameControl`: the commit info above, the
//! file below it with the author margin (date and author once per block, an age strip), all lines
//! of the commit under the pointer lit up, a tooltip with the commit, and a context menu.
//!
//! The Blame window and the Blame tab of the File history window both use it; what "blame that
//! revision" means is up to them ([`BlameCommand`]).
//!
//! Dropping the view (closing its window) kills a running `git blame`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{CentralPanel, FontId, Panel, Ui};
use gitext_git::{
    Blame, BlameCommit, BlameOptions, BlameOrigin, CancelToken, CommandCache, GitRunner, ObjectId,
    Revision, blame_with, read_revision,
};
use gitext_ui::diff_view::{DiffViewState, ViewMessage, show_message};
use gitext_ui::text_view::{Annotation, TextDocument, TextView};
use gitext_ui::theme::{BLAME_AGE_COLORS, metrics};
use gitext_ui::widgets;

use crate::browse::{Loaded, Loader, Recent, SIZE_LIMIT, Slot, display, note};
use crate::commit_info::{self, SHORT_ID_LEN, full_message};
use crate::fmt;
use crate::ui_chrome::{context_menu, menu_item, menu_separator, submenu};

/// Initial height of the commit info (`BlameControl.axaml`: `RowDefinitions="160,5,*"`).
const INFO_HEIGHT: f32 = 160.0;
/// The splitter between it and the file.
const GAP: f32 = 5.0;
/// Widest share of the view the author margin takes; longer labels are cut.
const MARGIN_SHARE: f32 = 0.55;
/// GE's `ArtificialOldBoundary`: the age colours span at least the last three years.
const THREE_YEARS: i64 = 1096 * 86_400;

/// Which blame.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BlameKey {
    pub(crate) commit: ObjectId,
    pub(crate) path: PathBuf,
}

/// Where one line comes from.
pub(crate) struct LineSource {
    commit: ObjectId,
    /// Its line number in that commit (from 1).
    orig_lineno: u32,
    origin: Arc<BlameOrigin>,
}

/// A blame laid out for the view; built on the reading thread.
pub(crate) struct BlameDocument {
    text: TextDocument,
    lines: Vec<LineSource>,
    commits: HashMap<ObjectId, BlameCommit>,
    /// Characters of the longest label.
    label_chars: usize,
}

/// What the view shows for a [`BlameKey`].
pub(crate) enum BlameContent {
    Document(Box<BlameDocument>),
    Message(ViewMessage),
}

/// What the user asked for.
pub(crate) enum BlameCommand {
    /// "Blame this revision": the commit of a line, at its line number there (from 0).
    Blame { key: BlameKey, line: usize },
    /// "Blame previous revision": the state before `commit`.
    Previous {
        commit: ObjectId,
        key: BlameKey,
        line: usize,
    },
    /// A parent link of the commit info.
    GoTo(ObjectId),
}

/// The state of one blame view.
pub(crate) struct BlameView {
    contents: Recent<BlameKey, BlameContent>,
    /// Files above the size limit that the user asked to blame.
    forced: HashSet<BlameKey>,
    /// Stops the blame that is running.
    cancel: CancelToken,
    revisions: Recent<ObjectId, Result<Arc<Revision>, String>>,
    view: DiffViewState,
    shown: Option<BlameKey>,
    /// The commit in the info panel: the blamed one until a line is clicked.
    info: Option<ObjectId>,
    /// Line to scroll to once the blame is there.
    goto: Option<usize>,
    /// The line the context menu was opened on.
    menu_line: Option<usize>,
}

impl Default for BlameView {
    fn default() -> Self {
        Self {
            contents: Recent::new(8),
            forced: HashSet::new(),
            cancel: CancelToken::new(),
            revisions: Recent::new(32),
            view: DiffViewState::default(),
            shown: None,
            info: None,
            goto: None,
            menu_line: None,
        }
    }
}

impl Drop for BlameView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl BlameView {
    /// Keep a finished read.
    pub(crate) fn store(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Blame(key, content) => self.contents.insert(key, content),
            Loaded::Revision(id, revision) => self.revisions.insert(id, revision),
            _ => {}
        }
    }

    /// Forget what was read (F5).
    pub(crate) fn clear(&mut self) {
        self.contents.clear();
        self.revisions.clear();
    }

    /// Scroll to `line` (from 0) of the blame shown next.
    pub(crate) fn go_to(&mut self, line: usize) {
        self.goto = Some(line);
    }

    /// Show `commit` in the info panel.
    pub(crate) fn show_info(&mut self, commit: ObjectId) {
        self.info = Some(commit);
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        loader: &mut Loader,
        key: &BlameKey,
    ) -> Option<BlameCommand> {
        if self.shown.as_ref() != Some(key) {
            self.shown = Some(key.clone());
            self.info = Some(key.commit);
            self.menu_line = None;
        }
        let mut command = None;
        let height = ui.available_height();
        widgets::splitter_panel(
            ui,
            Panel::top("blame_commit_info")
                .default_size((INFO_HEIGHT + GAP).min(height / 2.0))
                .size_range(40.0..=(height - 60.0).max(40.0))
                .frame(widgets::section_frame().outer_margin(egui::Margin {
                    bottom: GAP as i8,
                    ..Default::default()
                })),
            |ui| {
                ui.take_available_space();
                command = self.info_panel(ui, loader, key.commit);
            },
        );
        CentralPanel::default()
            .frame(widgets::section_frame())
            .show(ui, |ui| {
                command = self.file(ui, loader, key).or(command.take());
            });
        command
    }

    fn info_panel(
        &mut self,
        ui: &mut Ui,
        loader: &mut Loader,
        blamed: ObjectId,
    ) -> Option<BlameCommand> {
        let id = self.info.unwrap_or(blamed);
        match self.revisions.get(&id) {
            Some(Ok(rev)) => {
                let message = full_message(rev);
                commit_info::show_revision(ui, rev, message, &[]).map(BlameCommand::GoTo)
            }
            Some(Err(e)) => {
                note(ui, e);
                None
            }
            None => {
                note(ui, "Loading commit…");
                loader.request(Slot::Revision, move |runner, cache| {
                    let revision = match read_revision(runner, cache, &id, true) {
                        Ok(Some(rev)) => Ok(Arc::new(rev)),
                        Ok(None) => Err("Commit not found".to_owned()),
                        Err(e) => Err(e.to_string()),
                    };
                    Loaded::Revision(id, revision)
                });
                None
            }
        }
    }

    fn file(&mut self, ui: &mut Ui, loader: &mut Loader, key: &BlameKey) -> Option<BlameCommand> {
        let doc = match self.contents.get(key) {
            Some(BlameContent::Document(doc)) => doc,
            Some(BlameContent::Message(message)) => {
                let show_anyway = show_message(ui, message).clicked()
                    && matches!(message, ViewMessage::TooLarge(_));
                if show_anyway {
                    self.contents.take(key);
                    self.forced.insert(key.clone());
                    ui.ctx().request_repaint();
                }
                return None;
            }
            None => {
                note(ui, "Loading blame…");
                let key = key.clone();
                let force = self.forced.contains(&key);
                let token = CancelToken::new();
                let job_token = token.clone();
                let started = loader.request(Slot::Blame, move |runner, cache| {
                    let content = load_blame(runner, cache, &key, force, job_token);
                    Loaded::Blame(key, content)
                });
                // A busy slot keeps the token of the blame it is running.
                if started {
                    self.cancel = token;
                }
                return None;
            }
        };
        if let Some(line) = self.goto.take() {
            self.view
                .go_to_line(line.min(doc.text.len().saturating_sub(1)));
        }
        let cell =
            ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(metrics::DIFF_FONT_SIZE), 'M'));
        // The age strip and the padding around the label (`BlameAuthorMargin`: 4 + 3 + 3).
        let fit = (10.0 + doc.label_chars as f32 * cell).ceil();
        let width = fit.min((ui.available_width() * MARGIN_SHARE).floor());
        let out = TextView::new(&doc.text)
            .id_salt("blame_view")
            .line_numbers(false)
            .annotation_width(width)
            .show(ui, &mut self.view);

        if let Some(source) = out
            .clicked_line
            .or(out.clicked_annotation)
            .and_then(|line| doc.lines.get(line))
        {
            self.info = Some(source.commit);
            ui.ctx().request_repaint();
        }
        if out.response.secondary_clicked() {
            self.menu_line = out.hovered_line;
        }
        let mut command = out
            .double_clicked_line
            .or(out.double_clicked_annotation)
            .and_then(|line| doc.lines.get(line))
            .and_then(previous);
        if let Some(source) = out.hovered_annotation.and_then(|line| doc.lines.get(line))
            && let Some(commit) = doc.commits.get(&source.commit)
        {
            out.response
                .clone()
                .on_hover_text_at_pointer(details(commit, &source.origin.path));
        }
        let source = self.menu_line.and_then(|line| doc.lines.get(line));
        context_menu(&out.response, |ui| {
            let this = menu_item(ui, None, "Blame this revision", None, source.is_some());
            if this.clicked()
                && let Some(s) = source
            {
                command = Some(BlameCommand::Blame {
                    key: BlameKey {
                        commit: s.commit,
                        path: s.origin.path.clone(),
                    },
                    line: s.orig_lineno.saturating_sub(1) as usize,
                });
            }
            let before = source.and_then(previous);
            let item = menu_item(ui, None, "Blame previous revision", None, before.is_some());
            if item.clicked() {
                command = before;
            }
            menu_separator(ui);
            submenu(ui, None, "Copy to clipboard", |ui| {
                let commit = source.and_then(|s| Some((s, doc.commits.get(&s.commit)?)));
                let enabled = commit.is_some();
                let hash = menu_item(ui, None, "Commit hash", None, enabled).clicked();
                let message = menu_item(ui, None, "Commit message", None, enabled).clicked();
                let all = menu_item(ui, None, "All commit info", None, enabled).clicked();
                if let Some((s, commit)) = commit {
                    if hash {
                        ui.ctx().copy_text(commit.id.to_hex());
                    } else if message {
                        ui.ctx().copy_text(commit.summary.clone());
                    } else if all {
                        ui.ctx().copy_text(details(commit, &s.origin.path));
                    }
                }
            });
        });
        command
    }
}

/// "Blame previous revision" of a line, if its commit did not add the file.
fn previous(source: &LineSource) -> Option<BlameCommand> {
    let (commit, path) = source.origin.previous.clone()?;
    Some(BlameCommand::Previous {
        commit: source.commit,
        key: BlameKey { commit, path },
        line: source.orig_lineno.saturating_sub(1) as usize,
    })
}

/// The tooltip of a block (`GitBlameCommit.ToString`).
fn details(commit: &BlameCommit, path: &Path) -> String {
    let mut text = format!(
        "Author: {}\nAuthor date: {}\n",
        commit.author,
        fmt::full_date(commit.author_time)
    );
    if commit.author != commit.committer || commit.author_time != commit.committer_time {
        text.push_str(&format!(
            "Committer: {}\nCommit date: {}\n",
            commit.committer,
            fmt::full_date(commit.committer_time)
        ));
    }
    text.push_str(&format!(
        "Commit hash: {}\nSummary: {}\n\nFileName: {}",
        commit.id.short(SHORT_ID_LEN),
        commit.summary,
        display(path)
    ));
    text
}

/// The margin text of a block, GE's `BuildAuthorLine` with its default settings: date and time,
/// author, and the file's name there if it had another one.
fn label(commit: &BlameCommit, origin: &Path, blamed: &Path) -> String {
    let date = fmt::full_date(commit.author_time);
    let minutes = &date[..date.len().saturating_sub(3)];
    let mut label = format!("{minutes} - {}", commit.author);
    if origin != blamed {
        label.push_str(" - ");
        label.push_str(&display(origin));
    }
    label
}

/// The age colour of a commit (`BlameControl.CalculateBlameGutterData`): seven equal spans from
/// the oldest commit of the file, or three years ago, to now; 0 is the oldest.
fn age_bucket(time: i64, oldest: i64, now: i64) -> usize {
    let interval = ((now - oldest + 1) / BLAME_AGE_COLORS.len() as i64).max(1);
    let bucket = (time - oldest).max(0) / interval;
    (bucket as usize).min(BLAME_AGE_COLORS.len() - 1)
}

/// Size of the blamed file; `None` leaves the error to `git blame`.
fn blob_size(runner: &GitRunner, cache: &CommandCache, key: &BlameKey) -> Option<u64> {
    let mut object = OsString::from(format!("{}:", key.commit.to_hex()));
    object.push(&key.path);
    let args = ["cat-file".into(), "-s".into(), object];
    let out = runner.run_cached(cache, args).ok()?;
    std::str::from_utf8(&out.stdout).ok()?.trim().parse().ok()
}

fn load_blame(
    runner: &GitRunner,
    cache: &CommandCache,
    key: &BlameKey,
    force: bool,
    token: CancelToken,
) -> BlameContent {
    if !force
        && let Some(size) = blob_size(runner, cache, key)
        && size > SIZE_LIMIT
    {
        return BlameContent::Message(ViewMessage::TooLarge(size));
    }
    let options = BlameOptions::default();
    let commit = Some(&key.commit);
    match blame_with(runner, cache, commit, &key.path, &options, token) {
        Err(e) => BlameContent::Message(ViewMessage::Text(e.to_string())),
        Ok(blame) if blame.lines.iter().any(|l| l.text.contains('\0')) => {
            BlameContent::Message(ViewMessage::Binary(display(&key.path)))
        }
        Ok(blame) => BlameContent::Document(Box::new(build_document(blame, &key.path))),
    }
}

fn build_document(blame: Blame, path: &Path) -> BlameDocument {
    let now = fmt::now_unix();
    let oldest = blame
        .commits
        .values()
        .map(|c| c.author_time)
        .fold(now - THREE_YEARS, i64::min);
    let mut groups: HashMap<ObjectId, u64> = HashMap::new();
    let mut texts = Vec::with_capacity(blame.lines.len());
    let mut annotations = Vec::with_capacity(blame.lines.len());
    let mut lines = Vec::with_capacity(blame.lines.len());
    let mut label_chars = 0;
    for line in blame.lines {
        let next = groups.len() as u64;
        let group = *groups.entry(line.commit).or_insert(next);
        let annotation = match blame.commits.get(&line.commit) {
            Some(commit) => Annotation {
                label: label(commit, &line.origin.path, path),
                group,
                marker: Some(BLAME_AGE_COLORS[age_bucket(commit.author_time, oldest, now)]),
            },
            None => Annotation {
                label: String::new(),
                group,
                marker: None,
            },
        };
        label_chars = label_chars.max(annotation.label.chars().count());
        annotations.push(annotation);
        let mut text = line.text;
        if text.ends_with('\r') {
            text.pop();
        }
        texts.push(text);
        lines.push(LineSource {
            commit: line.commit,
            orig_lineno: line.orig_lineno,
            origin: line.origin,
        });
    }
    BlameDocument {
        text: TextDocument::from_lines(texts).with_annotations(annotations),
        lines,
        commits: blame.commits,
        label_chars,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_buckets_span_the_history_and_at_least_three_years() {
        let now = 1_000_000_000;
        let oldest = now - 700;
        assert_eq!(age_bucket(oldest, oldest, now), 0);
        assert_eq!(age_bucket(oldest - 5, oldest, now), 0);
        assert_eq!(age_bucket(oldest + 99, oldest, now), 0);
        assert_eq!(age_bucket(oldest + 100, oldest, now), 1);
        assert_eq!(age_bucket(oldest + 350, oldest, now), 3);
        assert_eq!(age_bucket(now, oldest, now), 6);
        // A file changed yesterday is in the darkest bucket of the three-year span.
        assert_eq!(age_bucket(now - 86_400, now - THREE_YEARS, now), 6);
    }
}
