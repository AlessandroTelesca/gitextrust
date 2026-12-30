//! The diff view of Git Extensions' file viewer (light theme), and the virtualised, selectable
//! line list it shares with [`crate::text_view`].
//!
//! Build a [`DiffDocument`] (on any thread), keep a [`DiffViewState`] next to it and show both
//! with [`DiffView`]:
//!
//! ```no_run
//! use gitext_ui::diff_view::{DiffDocument, DiffLineKind, DiffView, DiffViewLine, DiffViewState};
//!
//! # fn ui(ui: &mut egui::Ui, state: &mut DiffViewState) {
//! let doc = DiffDocument::new(vec![DiffViewLine {
//!     kind: DiffLineKind::Added,
//!     old_no: None,
//!     new_no: Some(1),
//!     text: "fn main() {}".into(),
//!     hunk_index: Some(0),
//! }]);
//! DiffView::new(&doc).show(ui, state);
//! # }
//! ```
//!
//! Lines are selected as a whole: click, shift-click or drag for a range, ctrl-click to toggle.
//! Ctrl+C copies the selected lines without their `+`/`-` prefixes, Ctrl+A selects everything and
//! Escape clears the selection.
//!
//! [`show_message`] is what takes the view's place when there is nothing to show.

use gitext_i18n::{tr, trf};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::{
    Align2, Color32, CursorIcon, Event, EventFilter, FontId, Id, IdSalt, Key, Layout, Modifiers,
    Painter, PointerButton, Pos2, Rect, Response, Role, ScrollArea, Sense, Stroke, TextStyle, Ui,
    UiBuilder, WidgetInfo, pos2,
    scroll_area::{DragScroll, ScrollSource},
    text::{CCursor, CharIndex, LayoutJob, TextFormat},
    vec2,
};

use crate::intraline;
use crate::text_view::Annotations;
use crate::theme::{BLAME_AGE_COUNT, metrics, palette};
use crate::widgets;

/// Columns between tab stops (`IndentationSize = 4`,
/// `externals/ICSharpCode.TextEditor/.../DefaultTextEditorProperties.cs:31-33`).
pub const TAB_WIDTH: usize = 4;

/// What git writes under a last line that has no line break.
const NO_NEWLINE: &str = "\\ No newline at end of file";

/// Lines kept above the target of [`DiffViewState::scroll_to_line`]: the context lines and the
/// hunk header (`FileViewerInternal.axaml.cs:626`, `line - contextLines - 1`).
const LINES_ABOVE_TARGET: usize = 4;

/// Space left of the numbers in the gutter (`DiffViewerLineNumberControl.cs:15`).
const GUTTER_MARGIN: f32 = 4.0;
/// Space between the gutter and the text, and right of the longest line.
const TEXT_PAD: f32 = 2.0;
/// Width of the age marker of an annotation (`BlameAuthorMargin.cs:21`).
const MARKER_WIDTH: f32 = 4.0;
/// Space around an annotation label (`BlameAuthorMargin.cs:22`).
const LABEL_PAD: f32 = 3.0;
/// Narrowest the annotation column can be dragged: the age marker and the padding around a label.
const MIN_ANNOTATIONS: f32 = MARKER_WIDTH + 2.0 * LABEL_PAD;
/// Room the splitter of the annotation column always leaves for the text.
const MIN_TEXT: f32 = 40.0;
/// Lines longer than this (in bytes) are only expanded and laid out where they are visible.
const LONG_LINE: usize = 4000;

/// What a line of a diff is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    /// Unchanged line inside a hunk.
    Context,
    /// Line only in the new version.
    Added,
    /// Line only in the old version.
    Removed,
    /// `@@ -a,b +c,d @@ ...`.
    HunkHeader,
    /// `diff --git`, `index`, `---`, `+++`, mode and rename lines.
    FileHeader,
    /// `\ No newline at end of file`.
    NoNewline,
    /// Any other message.
    Info,
}

impl DiffLineKind {
    /// The column git puts in front of the content.
    fn prefix(self) -> Option<char> {
        match self {
            Self::Context => Some(' '),
            Self::Added => Some('+'),
            Self::Removed => Some('-'),
            _ => None,
        }
    }
}

/// One line of a [`DiffDocument`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffViewLine {
    pub kind: DiffLineKind,
    /// Line number in the old version.
    pub old_no: Option<u32>,
    /// Line number in the new version.
    pub new_no: Option<u32>,
    /// For [`DiffLineKind::Context`], `Added` and `Removed` the content **without** the leading
    /// ` `, `+` or `-` (the view puts it back). Otherwise the whole line. No line break; an empty
    /// `NoNewline` line gets git's text.
    pub text: String,
    /// Which hunk of the file the line belongs to (header lines included).
    pub hunk_index: Option<usize>,
}

pub(crate) fn next_document_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The lines of one diff, with everything the view derives from them once: cheap to show, and
/// `Send`, so it can be built on a background thread.
#[derive(Debug)]
pub struct DiffDocument {
    id: u64,
    lines: Vec<DiffViewLine>,
    /// Per line, the chars it shares with its counterpart in a changed block.
    dim: HashMap<usize, Vec<Range<u32>>>,
    max_cols: usize,
    max_number: u32,
    numbered: bool,
    /// Of a combined diff: the columns of the parents, which the text of its lines starts with.
    /// 0 for any other.
    parents: usize,
}

impl DiffDocument {
    /// Take over the lines: strip trailing carriage returns, measure them and mark the changes
    /// within paired removed and added lines.
    pub fn new(mut lines: Vec<DiffViewLine>) -> Self {
        for line in &mut lines {
            while line.text.ends_with('\r') {
                line.text.pop();
            }
            if line.kind == DiffLineKind::NoNewline && line.text.is_empty() {
                line.text.push_str(NO_NEWLINE);
            }
        }
        let max_cols = lines
            .iter()
            .map(|l| columns(l.kind.prefix(), &l.text))
            .max()
            .unwrap_or(0);
        let max_number = lines
            .iter()
            .flat_map(|l| [l.old_no, l.new_no])
            .flatten()
            .max()
            .unwrap_or(0);
        let numbered = max_number > 0 || lines.iter().any(|l| l.kind == DiffLineKind::HunkHeader);
        let dim = mark_changes(&lines);
        Self {
            id: next_document_id(),
            lines,
            dim,
            max_cols,
            max_number,
            numbered,
            parents: 0,
        }
    }

    pub fn lines(&self) -> &[DiffViewLine] {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn is_change(&self, line: usize) -> bool {
        self.lines
            .get(line)
            .is_some_and(|l| matches!(l.kind, DiffLineKind::Added | DiffLineKind::Removed))
    }

    /// First line of the next block of changed lines after the one at `from` (`None`: from the
    /// top), like GE's "next change" (`FileViewerInternal.axaml.cs:598-638`).
    pub fn next_change(&self, from: Option<usize>) -> Option<usize> {
        let mut seen_other = from.is_none();
        for line in from.unwrap_or(0)..self.len() {
            if !self.is_change(line) {
                seen_other = true;
            } else if seen_other {
                return Some(line);
            }
        }
        None
    }

    /// First line of the block of changed lines before the one at `from` (`None`: from the end),
    /// `FileViewerInternal.axaml.cs:662-700`.
    pub fn previous_change(&self, from: Option<usize>) -> Option<usize> {
        let mut line = from.unwrap_or(self.len()).min(self.len());
        if self.is_change(line) {
            while line > 0 && self.is_change(line - 1) {
                line -= 1;
            }
        }
        while line > 0 && !self.is_change(line - 1) {
            line -= 1;
        }
        if line == 0 {
            return None;
        }
        while line > 0 && self.is_change(line - 1) {
            line -= 1;
        }
        Some(line)
    }

    /// The next hunk header after `from` (`None`: the first one).
    pub fn next_hunk(&self, from: Option<usize>) -> Option<usize> {
        (from.map_or(0, |l| l + 1)..self.len())
            .find(|&l| self.lines[l].kind == DiffLineKind::HunkHeader)
    }

    /// The hunk header before `from` (`None`: the last one).
    pub fn previous_hunk(&self, from: Option<usize>) -> Option<usize> {
        (0..from.unwrap_or(self.len()).min(self.len()))
            .rev()
            .find(|&l| self.lines[l].kind == DiffLineKind::HunkHeader)
    }

    /// The text Ctrl+C puts on the clipboard for these lines: their content without the diff
    /// prefixes, one per line (`FileViewer.axaml.cs:2047-2087`). Unknown indices are skipped.
    pub fn copy_text(&self, lines: &BTreeSet<usize>) -> String {
        let text: Vec<&str> = lines
            .iter()
            .filter_map(|&l| self.lines.get(l))
            .map(|l| match l.kind {
                DiffLineKind::Context | DiffLineKind::Added | DiffLineKind::Removed => {
                    l.text.get(self.parents..).unwrap_or_default()
                }
                _ => l.text.as_str(),
            })
            .collect();
        text.join("\n")
    }
}

/// Puts a [`DiffDocument`] together hunk by hunk, counting the line numbers the way the hunk
/// headers give them (`Editor/Diff/DiffLineNumAnalyzer.cs`).
///
/// ```
/// use gitext_ui::diff_view::DiffBuilder;
///
/// let mut diff = DiffBuilder::default();
/// diff.file_header("diff --git a/f b/f");
/// diff.hunk("@@ -3,2 +3,2 @@", 3, 3);
/// diff.context("fn f() {").removed("    old();").added("    new();");
/// let doc = diff.build();
/// assert_eq!(doc.lines()[4].new_no, Some(4));
/// ```
#[derive(Debug, Default)]
pub struct DiffBuilder {
    lines: Vec<DiffViewLine>,
    old_no: u32,
    new_no: u32,
    hunks: usize,
    parents: usize,
}

impl DiffBuilder {
    fn push(
        &mut self,
        kind: DiffLineKind,
        old_no: Option<u32>,
        new_no: Option<u32>,
        text: impl Into<String>,
    ) -> &mut Self {
        let in_hunk = !matches!(kind, DiffLineKind::FileHeader | DiffLineKind::Info);
        self.lines.push(DiffViewLine {
            kind,
            old_no,
            new_no,
            text: text.into(),
            hunk_index: self.hunks.checked_sub(1).filter(|_| in_hunk),
        });
        self
    }

    /// A line of the file header.
    pub fn file_header(&mut self, text: impl Into<String>) -> &mut Self {
        self.push(DiffLineKind::FileHeader, None, None, text)
    }

    /// A message.
    pub fn info(&mut self, text: impl Into<String>) -> &mut Self {
        self.push(DiffLineKind::Info, None, None, text)
    }

    /// Start a hunk whose first old and new lines have these numbers.
    pub fn hunk(&mut self, header: impl Into<String>, old_start: u32, new_start: u32) -> &mut Self {
        self.old_no = old_start;
        self.new_no = new_start;
        self.hunks += 1;
        self.push(DiffLineKind::HunkHeader, None, None, header)
    }

    pub fn context(&mut self, content: impl Into<String>) -> &mut Self {
        let (old, new) = (self.old_no, self.new_no);
        self.old_no += 1;
        self.new_no += 1;
        self.push(DiffLineKind::Context, Some(old), Some(new), content)
    }

    pub fn added(&mut self, content: impl Into<String>) -> &mut Self {
        let new = self.new_no;
        self.new_no += 1;
        self.push(DiffLineKind::Added, None, Some(new), content)
    }

    pub fn removed(&mut self, content: impl Into<String>) -> &mut Self {
        let old = self.old_no;
        self.old_no += 1;
        self.push(DiffLineKind::Removed, Some(old), None, content)
    }

    /// A line of a combined diff: `text` starts with a column for each of the `parents`. It has
    /// a number where it is in the result, and none in the old versions.
    pub fn combined(
        &mut self,
        parents: usize,
        kind: DiffLineKind,
        text: impl Into<String>,
    ) -> &mut Self {
        self.parents = parents;
        let new = (kind != DiffLineKind::Removed).then_some(self.new_no);
        self.new_no += u32::from(new.is_some());
        self.push(kind, None, new, text)
    }

    /// The `\ No newline at end of file` line.
    pub fn no_newline(&mut self) -> &mut Self {
        self.push(DiffLineKind::NoNewline, None, None, "")
    }

    /// The document of everything added so far; the builder is empty afterwards.
    pub fn build(&mut self) -> DiffDocument {
        let built = std::mem::take(self);
        let mut document = DiffDocument::new(built.lines);
        document.parents = built.parents;
        if built.parents > 0 {
            // The columns would count as part of the line.
            document.dim.clear();
        }
        document
    }
}

/// Intra-line marking of every block of removed lines followed by added ones
/// (`DiffHighlightService.AddInlineDifferenceMarkers`).
fn mark_changes(lines: &[DiffViewLine]) -> HashMap<usize, Vec<Range<u32>>> {
    let mut dim = HashMap::new();
    let mut index = 0;
    while index < lines.len() {
        let removed = next_block(lines, DiffLineKind::Removed, &mut index, false);
        if removed.is_empty() {
            continue;
        }
        let added = next_block(lines, DiffLineKind::Added, &mut index, true);
        if added.is_empty() {
            continue;
        }
        let texts = |block: &[usize]| -> Vec<&str> {
            block.iter().map(|&l| lines[l].text.as_str()).collect()
        };
        let (old, new) = (texts(&removed), texts(&added));
        for (r, a) in intraline::line_pairs(&old, &new) {
            let (in_old, in_new) = intraline::identical_ranges(old[r], new[a]);
            if !in_old.is_empty() {
                dim.insert(removed[r], in_old);
                dim.insert(added[a], in_new);
            }
        }
    }
    dim
}

/// The next lines of `kind` from `index` on, bridging up to five context lines
/// (`DiffHighlightService.GetBlockOfLines`).
fn next_block(
    lines: &[DiffViewLine],
    kind: DiffLineKind,
    index: &mut usize,
    mut found: bool,
) -> Vec<usize> {
    let mut block = Vec::new();
    let mut gap = 0;
    while let Some(line) = lines.get(*index) {
        if line.kind == kind {
            found = true;
            gap = 0;
            block.push(*index);
        } else if found {
            if line.kind != DiffLineKind::Context || gap >= 5 {
                break;
            }
            gap += 1;
        }
        *index += 1;
    }
    block
}

/// Columns a line takes up in a monospace font, tabs expanded.
pub(crate) fn columns(prefix: Option<char>, text: &str) -> usize {
    text.chars()
        .fold(usize::from(prefix.is_some()), |col, c| match c {
            '\t' => col + TAB_WIDTH - col % TAB_WIDTH,
            _ => col + 1,
        })
}

/// The line as painted (prefix, tabs expanded, no control characters), cut to the columns in
/// `window`, and `marks` (char ranges of `text`) moved to char ranges of the result. Costs no more
/// than the line up to the end of the window.
fn expand(
    prefix: Option<char>,
    text: &str,
    marks: &[Range<u32>],
    window: Range<usize>,
) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(window.len().min(text.len() + 1));
    let mut col = 0;
    let mut emit = |c: char, col: &mut usize| {
        if window.contains(col) {
            out.push(c);
        }
        *col += 1;
    };
    if let Some(prefix) = prefix {
        emit(prefix, &mut col);
    }
    // Columns of the char boundaries of `text` from the window on, only needed for marks.
    let mut skipped = 0;
    let mut starts = Vec::new();
    for c in text.chars() {
        if col >= window.end {
            break;
        }
        if col < window.start {
            skipped += 1;
        } else if !marks.is_empty() {
            starts.push(col);
        }
        match c {
            '\t' => {
                for _ in 0..TAB_WIDTH - col % TAB_WIDTH {
                    emit(' ', &mut col);
                }
            }
            c => emit(if c.is_control() { ' ' } else { c }, &mut col),
        }
    }
    starts.push(col);
    let at = |i: u32| {
        let col = match (i as usize).checked_sub(skipped) {
            Some(i) => starts[i.min(starts.len() - 1)],
            None => window.start,
        };
        col.clamp(window.start, window.end) - window.start
    };
    let moved = marks.iter().map(|m| at(m.start)..at(m.end)).collect();
    (out, moved)
}

/// Chars of a hunk header up to and including the closing `@@` (or `@@@`).
fn hunk_range_chars(text: &str) -> usize {
    let ats = text.len() - text.trim_start_matches('@').len();
    let close = &text[..ats];
    match text[ats..].find(close).filter(|_| ats > 1) {
        Some(end) => text[..2 * ats + end].chars().count(),
        None => text.chars().count(),
    }
}

/// Everything a [`DiffView`] or [`crate::text_view::TextView`] remembers between frames. Owned by
/// the caller; showing another document clears the selection and scrolls back to the top.
#[derive(Debug, Default)]
pub struct DiffViewState {
    selection: BTreeSet<usize>,
    /// Selection that a drag adds its range to (ctrl).
    drag_base: BTreeSet<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    dragging: bool,
    /// Counts selection changes.
    revision: u64,
    document: Option<u64>,
    reset_scroll: bool,
    /// Line to put at the top at the next frame.
    pending_top: Option<usize>,
    first_visible: usize,
    /// Widest line laid out so far (wide characters beat the column estimate).
    text_width: f32,
}

impl DiffViewState {
    /// The selected line indices, in order.
    pub fn selected_lines(&self) -> &BTreeSet<usize> {
        &self.selection
    }

    pub fn is_selected(&self, line: usize) -> bool {
        self.selection.contains(&line)
    }

    /// The line last clicked or navigated to (GE's caret line).
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// The hunks that selected lines belong to, ascending.
    pub fn selected_hunks(&self, document: &DiffDocument) -> Vec<usize> {
        let hunks: BTreeSet<usize> = self
            .selection
            .iter()
            .filter_map(|&l| document.lines.get(l)?.hunk_index)
            .collect();
        hunks.into_iter().collect()
    }

    /// A click on `line` with the given modifiers.
    pub fn click(&mut self, line: usize, modifiers: Modifiers) {
        let add = modifiers.command || modifiers.ctrl;
        self.drag_base.clear();
        if modifiers.shift {
            let anchor = self.anchor.or(self.cursor).unwrap_or(line);
            if add {
                self.drag_base = self.selection.clone();
            } else {
                self.selection.clear();
            }
            self.selection.extend(anchor.min(line)..=anchor.max(line));
            self.anchor = Some(anchor);
        } else if add {
            if !self.selection.remove(&line) {
                self.selection.insert(line);
            }
            self.drag_base = self.selection.clone();
            self.anchor = Some(line);
        } else {
            self.selection = BTreeSet::from([line]);
            self.anchor = Some(line);
        }
        self.cursor = Some(line);
        self.revision += 1;
    }

    /// The pointer moved to `line` while the button of the last [`Self::click`] is held: select
    /// from the clicked line to there.
    pub fn drag_to(&mut self, line: usize) {
        if self.cursor == Some(line) {
            return;
        }
        let anchor = self.anchor.unwrap_or(line);
        self.selection = self.drag_base.clone();
        self.selection.extend(anchor.min(line)..=anchor.max(line));
        self.cursor = Some(line);
        self.revision += 1;
    }

    /// Replace the selection.
    pub fn select(&mut self, lines: impl IntoIterator<Item = usize>) {
        self.selection = lines.into_iter().collect();
        self.revision += 1;
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
        self.revision += 1;
    }

    /// Scroll so that `line` is visible, with a few lines above it.
    pub fn scroll_to_line(&mut self, line: usize) {
        self.pending_top = Some(line.saturating_sub(LINES_ABOVE_TARGET));
    }

    /// Scroll so that `line` is the first one shown; with [`Self::first_visible_line`] this keeps
    /// the position across a reload.
    pub fn scroll_to_top_line(&mut self, line: usize) {
        self.pending_top = Some(line);
    }

    /// The first (at least partly) visible line at the last frame.
    pub fn first_visible_line(&self) -> usize {
        self.first_visible
    }

    /// Make `line` the current one and scroll to it.
    pub fn go_to_line(&mut self, line: usize) {
        self.cursor = Some(line);
        self.anchor = Some(line);
        self.scroll_to_line(line);
    }

    /// Go to the next block of changes, see [`DiffDocument::next_change`].
    pub fn go_to_next_change(&mut self, document: &DiffDocument) -> Option<usize> {
        self.go_to(document, DiffDocument::next_change)
    }

    pub fn go_to_previous_change(&mut self, document: &DiffDocument) -> Option<usize> {
        self.go_to(document, DiffDocument::previous_change)
    }

    pub fn go_to_next_hunk(&mut self, document: &DiffDocument) -> Option<usize> {
        self.go_to(document, DiffDocument::next_hunk)
    }

    pub fn go_to_previous_hunk(&mut self, document: &DiffDocument) -> Option<usize> {
        self.go_to(document, DiffDocument::previous_hunk)
    }

    fn go_to(
        &mut self,
        document: &DiffDocument,
        find: impl FnOnce(&DiffDocument, Option<usize>) -> Option<usize>,
    ) -> Option<usize> {
        self.sync(document.id);
        let line = find(document, self.cursor)?;
        self.go_to_line(line);
        Some(line)
    }

    /// Forget what belonged to the previous document.
    fn sync(&mut self, document: u64) {
        if self
            .document
            .replace(document)
            .is_some_and(|d| d != document)
        {
            self.selection.clear();
            self.drag_base.clear();
            self.anchor = None;
            self.cursor = None;
            self.dragging = false;
            self.revision += 1;
            self.reset_scroll = true;
            self.first_visible = 0;
            self.text_width = 0.0;
        }
    }
}

/// What happened in a view during the last frame.
#[derive(Debug)]
pub struct ViewOutput {
    /// The whole visible area (without the scroll bars); hang a `context_menu` on it. A right
    /// click selects its line first, unless that line is selected already.
    pub response: Response,
    /// Line whose text or number was pressed with the primary button.
    pub clicked_line: Option<usize>,
    pub double_clicked_line: Option<usize>,
    /// Line under the pointer, annotation column included.
    pub hovered_line: Option<usize>,
    /// Line whose annotation was clicked (primary button). Does not change the selection.
    pub clicked_annotation: Option<usize>,
    pub double_clicked_annotation: Option<usize>,
    /// Line under the pointer while it is over the annotation column, for tooltips.
    pub hovered_annotation: Option<usize>,
    pub selection_changed: bool,
    /// The lines that were laid out.
    pub visible_lines: Range<usize>,
    /// The annotation column width the user dragged its splitter to, if it moved.
    pub dragged_annotation_width: Option<f32>,
}

/// The diff view widget. Takes all the available space.
#[derive(Debug)]
pub struct DiffView<'a> {
    document: &'a DiffDocument,
    id_salt: IdSalt,
}

impl<'a> DiffView<'a> {
    pub fn new(document: &'a DiffDocument) -> Self {
        Self {
            document,
            id_salt: IdSalt::new("gitext-diff-view"),
        }
    }

    /// Needed when one `Ui` holds several views.
    pub fn id_salt(mut self, salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        self.id_salt = IdSalt::new(salt);
        self
    }

    pub fn show(self, ui: &mut Ui, state: &mut DiffViewState) -> ViewOutput {
        let options = ViewOptions {
            id_salt: self.id_salt,
            line_numbers: true,
            annotation_width: None,
            annotation_splitter: false,
        };
        show_rows_view(ui, state, self.document, &options)
    }
}

/// One line as the shared view paints it.
pub(crate) struct Row<'a> {
    pub prefix: Option<char>,
    pub text: &'a str,
    pub bg: Option<Color32>,
    /// Background across the line-number gutter.
    pub gutter_bg: Option<Color32>,
    /// Line number colour on `gutter_bg`, if it is not the view's.
    pub number_fg: Option<Color32>,
    pub numbers: [Option<u32>; 2],
    /// Char ranges of `text` on another background.
    pub marks: (&'a [Range<u32>], Color32),
    /// Leading chars of the painted line in another colour.
    pub head: Option<(usize, Color32)>,
}

/// The document-wide facts of a [`Rows`] source.
pub(crate) struct RowsInfo {
    pub id: u64,
    pub len: usize,
    pub max_cols: usize,
    /// 0, 1 or 2.
    pub number_columns: u8,
    pub max_number: u32,
    pub gutter_bg: Color32,
    pub number_fg: Color32,
}

/// What [`show_rows_view`] can show.
pub(crate) trait Rows {
    fn info(&self) -> RowsInfo;
    fn row(&self, line: usize) -> Row<'_>;
    fn copy(&self, lines: &BTreeSet<usize>) -> String;
    fn annotations(&self) -> Option<&Annotations> {
        None
    }
}

impl Rows for DiffDocument {
    fn info(&self) -> RowsInfo {
        let p = palette();
        RowsInfo {
            id: self.id,
            len: self.len(),
            max_cols: self.max_cols,
            number_columns: if self.numbered { 2 } else { 0 },
            max_number: self.max_number,
            gutter_bg: p.gutter_bg,
            number_fg: p.line_number_fg,
        }
    }

    fn row(&self, index: usize) -> Row<'_> {
        let p = palette();
        let line = &self.lines[index];
        let (bg, gutter_bg, mark_bg) = match line.kind {
            DiffLineKind::Added => (
                Some(p.diff_added_bg),
                Some(p.diff_added_bg),
                p.diff_added_dim_bg,
            ),
            DiffLineKind::Removed => (
                Some(p.diff_removed_bg),
                Some(p.diff_removed_bg),
                p.diff_removed_dim_bg,
            ),
            DiffLineKind::HunkHeader => (
                Some(p.diff_hunk_header_bg),
                Some(p.diff_section_bg),
                p.window_bg,
            ),
            // GE presents this line like a header in the gutter (`DiffLineNumAnalyzer.cs`).
            DiffLineKind::NoNewline => (None, Some(p.diff_section_bg), p.window_bg),
            _ => (None, None, p.window_bg),
        };
        Row {
            prefix: line.kind.prefix().filter(|_| self.parents == 0),
            text: &line.text,
            bg,
            gutter_bg,
            number_fg: matches!(line.kind, DiffLineKind::Added | DiffLineKind::Removed)
                .then_some(p.line_number_changed_fg),
            numbers: [line.old_no, line.new_no],
            marks: (self.dim.get(&index).map_or(&[][..], Vec::as_slice), mark_bg),
            head: (line.kind == DiffLineKind::HunkHeader)
                .then(|| (hunk_range_chars(&line.text), p.diff_hunk_header_fg)),
        }
    }

    fn copy(&self, lines: &BTreeSet<usize>) -> String {
        self.copy_text(lines)
    }
}

pub(crate) struct ViewOptions {
    pub id_salt: IdSalt,
    pub line_numbers: bool,
    pub annotation_width: Option<f32>,
    /// Put a draggable splitter between the annotation column and the text.
    pub annotation_splitter: bool,
}

/// Sizes that stay the same while the rows are painted.
struct Metrics {
    font: FontId,
    row: f32,
    /// Advance of one monospace column.
    cell: f32,
    annotations: f32,
    /// The splitter right of the annotation column.
    splitter: f32,
    /// Numbers part of the gutter.
    numbers: f32,
    /// Left of the first number within the numbers part, and from one number column to the next.
    number_x: f32,
    number_column: f32,
}

impl Metrics {
    fn gutter(&self) -> f32 {
        self.annotations + self.splitter + self.numbers
    }

    /// Whether `x`, measured from the left of the view, is on the annotation splitter.
    fn on_splitter(&self, x: f32) -> bool {
        x >= self.annotations && x < self.annotations + self.splitter
    }
}

fn measure(ui: &Ui, info: &RowsInfo, rows: &dyn Rows, options: &ViewOptions) -> Metrics {
    let font = FontId::monospace(metrics::DIFF_FONT_SIZE);
    let (row, cell) = ui.fonts_mut(|f| {
        let sample = f.layout_no_wrap("M".repeat(100), font.clone(), Color32::PLACEHOLDER);
        (f.row_height(&font).ceil(), sample.size().x / 100.0)
    });
    let annotations = rows.annotations().map_or(0.0, |a| {
        options.annotation_width.unwrap_or_else(|| {
            (MARKER_WIDTH + 2.0 * LABEL_PAD + a.max_chars() as f32 * cell).ceil()
        })
    });
    let splitter = if options.annotation_splitter && rows.annotations().is_some() {
        metrics::SPLITTER_WIDTH
    } else {
        0.0
    };
    let digits = info.max_number.checked_ilog10().map_or(1, |d| d + 1);
    let (numbers, number_x, number_column) = if !options.line_numbers {
        (0.0, 0.0, 0.0)
    } else {
        match info.number_columns {
            0 => (0.0, 0.0, 0.0),
            // A file without a diff, GE's `FileViewerLineNumberMargin` (`FileViewerTextEditor.cs`):
            // half of `2 * digits + 1` cells, the number at its left edge.
            1 => {
                let width = (cell.round() * (2 * digits + 1) as f32 / 2.0).floor();
                (width, 0.0, width)
            }
            // `DiffViewerLineNumberControl.MeasureOverride`: room for each number and a space.
            n => {
                let column = cell.round() * (digits + 1) as f32;
                (GUTTER_MARGIN + f32::from(n) * column, GUTTER_MARGIN, column)
            }
        }
    };
    Metrics {
        font,
        row,
        cell,
        annotations,
        splitter,
        numbers,
        number_x,
        number_column,
    }
}

/// The virtualised list of lines both views are made of.
pub(crate) fn show_rows_view(
    ui: &mut Ui,
    state: &mut DiffViewState,
    rows: &dyn Rows,
    options: &ViewOptions,
) -> ViewOutput {
    let info = rows.info();
    state.sync(info.id);
    let mut m = measure(ui, &info, rows, options);
    let id = ui.make_persistent_id(options.id_salt);

    let outer = ui.available_rect_before_wrap();
    if m.splitter > 0.0 {
        let room = outer.width() - metrics::SCROLL_BAR_WIDTH;
        m.annotations = fit_annotations(m.annotations, room);
    }
    ui.painter().rect_filled(outer, 0.0, palette().window_bg);
    let content_width = |state: &DiffViewState| {
        let text = (info.max_cols as f32 * m.cell).max(state.text_width);
        m.gutter() + 2.0 * TEXT_PAD + text
    };
    let width = content_width(state);
    let height = info.len as f32 * m.row;
    let bar = metrics::SCROLL_BAR_WIDTH;
    let view_width = outer.width() - if height > outer.height() { bar } else { 0.0 };
    let view_height = outer.height() - if width > view_width { bar } else { 0.0 };

    let mut area = ScrollArea::both()
        .id_salt(id)
        .auto_shrink([false, false])
        // Dragging selects lines, it must not scroll.
        .scroll_source(ScrollSource {
            scroll_bar: true,
            drag: DragScroll::Never,
            mouse_wheel: true,
        });
    if std::mem::take(&mut state.reset_scroll) {
        area = area
            .horizontal_scroll_offset(0.0)
            .vertical_scroll_offset(0.0);
    }
    if let Some(top) = state.pending_top.take() {
        let max = (height - view_height).max(0.0);
        area = area.vertical_scroll_offset((top as f32 * m.row).min(max));
    }

    let revision = state.revision;
    let output = ui
        .scope(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            widgets::scroll_area_rows(ui, area, m.row, info.len, |ui, range| {
                let top = ui.max_rect().top() - range.start as f32 * m.row;
                let left = ui.max_rect().left();
                ui.allocate_rect(
                    Rect::from_min_size(ui.max_rect().min, vec2(width, range.len() as f32 * m.row)),
                    Sense::hover(),
                );
                let view = ui.clip_rect();
                let mut output = interact(ui, state, rows, &info, &m, id, view, top);
                output.visible_lines = range.clone();
                state.first_visible = ((view.top() - top) / m.row).floor().max(0.0) as usize;
                let hovered = output.hovered_line;
                paint(
                    ui,
                    state,
                    rows,
                    &info,
                    &m,
                    id,
                    view,
                    pos2(left, top),
                    range,
                    hovered,
                );
                if m.splitter > 0.0 {
                    output.dragged_annotation_width = splitter(ui, &m, id, view);
                }
                output
            })
        })
        .inner;

    let mut output = output.inner;
    output.selection_changed = state.revision != revision;
    if content_width(state) > width + 0.5 {
        ui.ctx().request_repaint();
    }
    output
}

/// The annotation column width that leaves the text some room in a view `width` wide.
fn fit_annotations(annotations: f32, width: f32) -> f32 {
    let max = width - metrics::SPLITTER_WIDTH - MIN_TEXT;
    annotations.min(max).max(MIN_ANNOTATIONS)
}

/// The splitter right of the annotation column, in the look of GE's: a 6 px gap between the two
/// panes' borders. Returns the column width it was dragged to.
fn splitter(ui: &mut Ui, m: &Metrics, id: Id, view: Rect) -> Option<f32> {
    let left = view.left() + m.annotations;
    let gap = Rect::from_x_y_ranges(left..=left + m.splitter, view.y_range());
    let handle = ui.interact(gap, id.with("splitter"), Sense::click_and_drag());
    handle.widget_info(|| {
        WidgetInfo::labeled(Role::Splitter, true, tr("Resize the annotation column"))
    });
    if handle.hovered() || handle.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }

    let p = palette();
    let painter = ui.painter().with_clip_rect(view);
    let line = |x: f32, color: Color32| {
        painter.line_segment(
            [pos2(x, gap.top()), pos2(x, gap.bottom())],
            Stroke::new(1.0, color),
        );
    };
    painter.rect_filled(gap, 0.0, p.control_bg);
    line(gap.left() + 0.5, p.border);
    line(gap.right() - 0.5, p.border);
    if handle.dragged() {
        line(gap.center().x, p.accent);
    } else if handle.hovered() {
        line(gap.center().x, p.control_border);
    }

    let pos = handle.interact_pointer_pos().filter(|_| handle.dragged())?;
    let width = fit_annotations(pos.x - view.left() - m.splitter / 2.0, view.width());
    if width == m.annotations {
        return None;
    }
    ui.ctx().request_repaint();
    Some(width)
}

/// Pointer and keyboard handling; `top` is the y of line 0.
#[allow(clippy::too_many_arguments)]
fn interact(
    ui: &mut Ui,
    state: &mut DiffViewState,
    rows: &dyn Rows,
    info: &RowsInfo,
    m: &Metrics,
    id: Id,
    view: Rect,
    top: f32,
) -> ViewOutput {
    let response = ui.interact(view, id, Sense::click_and_drag());
    let line_at = |pos: Pos2| {
        let line = ((pos.y - top) / m.row).floor();
        (line >= 0.0 && line < info.len as f32).then_some(line as usize)
    };
    let in_annotations = |pos: Pos2| pos.x < view.left() + m.annotations;

    let pointer = ui.input(|i| i.pointer.interact_pos());
    let hover = pointer.filter(|p| {
        view.contains(*p) && response.contains_pointer() && !m.on_splitter(p.x - view.left())
    });
    let hovered_line = hover.and_then(line_at);
    let mut output = ViewOutput {
        clicked_line: None,
        double_clicked_line: None,
        hovered_line,
        clicked_annotation: None,
        double_clicked_annotation: None,
        hovered_annotation: hovered_line.filter(|_| hover.is_some_and(in_annotations)),
        selection_changed: false,
        visible_lines: 0..0,
        dragged_annotation_width: None,
        response,
    };
    if hovered_line.is_some() && hover.is_some_and(|p| !in_annotations(p)) {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }

    let (primary, secondary, down, modifiers) = ui.input(|i| {
        // The modifiers of the press itself: they may be released within the same frame.
        let pressed = i.events.iter().find_map(|e| match e {
            Event::PointerButton {
                pressed: true,
                modifiers,
                ..
            } => Some(*modifiers),
            _ => None,
        });
        (
            i.pointer.button_pressed(PointerButton::Primary),
            i.pointer.button_pressed(PointerButton::Secondary),
            i.pointer.primary_down(),
            pressed.unwrap_or(i.modifiers),
        )
    });
    if (primary || secondary)
        && let Some(pos) = hover
    {
        output.response.request_focus();
        if let Some(line) = line_at(pos) {
            if in_annotations(pos) {
                state.cursor = Some(line);
                output.clicked_annotation = primary.then_some(line);
            } else if primary {
                state.click(line, modifiers);
                state.dragging = true;
                output.clicked_line = Some(line);
            } else if !state.is_selected(line) {
                state.click(line, Modifiers::NONE);
            }
        }
    }
    if output.response.double_clicked()
        && let Some(pos) = hover
    {
        if in_annotations(pos) {
            output.double_clicked_annotation = line_at(pos);
        } else {
            output.double_clicked_line = line_at(pos);
        }
    }

    if state.dragging {
        if !down {
            state.dragging = false;
        } else if let Some(pos) = pointer
            && info.len > 0
            && !primary
        {
            let y = pos.y.clamp(view.top(), view.bottom() - 1.0);
            let line = ((y - top) / m.row).floor().max(0.0) as usize;
            state.drag_to(line.min(info.len - 1));
            // Dragging past an edge scrolls.
            if pos.y < view.top() {
                ui.scroll_with_delta(vec2(0.0, m.row));
                ui.ctx().request_repaint();
            } else if pos.y > view.bottom() {
                ui.scroll_with_delta(vec2(0.0, -m.row));
                ui.ctx().request_repaint();
            }
        }
    }

    if ui.memory(|mem| mem.has_focus(id)) {
        if !state.selection.is_empty() {
            // Keep Escape from dropping the focus before it cleared the selection.
            ui.memory_mut(|mem| {
                mem.set_focus_lock_filter(
                    id,
                    EventFilter {
                        escape: true,
                        ..Default::default()
                    },
                );
            });
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                state.clear_selection();
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            state.select(0..info.len);
        }
        let copy = ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)));
        if copy && !state.selection.is_empty() {
            ui.ctx().copy_text(rows.copy(&state.selection));
        }
    }
    output
}

/// Paint the lines in `range`; `origin` is the top left of line 0 in scrolled coordinates.
#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &mut Ui,
    state: &mut DiffViewState,
    rows: &dyn Rows,
    info: &RowsInfo,
    m: &Metrics,
    id: Id,
    view: Rect,
    origin: Pos2,
    range: Range<usize>,
    hovered: Option<usize>,
) {
    let p = palette();
    let gutter_right = view.left() + m.gutter();
    let gutter = Rect::from_min_max(view.min, pos2(gutter_right, view.bottom()));
    let text_area = Rect::from_min_max(pos2(gutter_right.min(view.right()), view.top()), view.max);
    let row_y = |line: usize| {
        let top = origin.y + line as f32 * m.row;
        top..=top + m.row
    };

    // All lines of the commit under the pointer light up, in the margin and in the text.
    let annotations = rows.annotations();
    let hovered_group = annotations
        .zip(hovered)
        .and_then(|(a, line)| a.get(line))
        .map(|a| a.group);
    let in_hovered_group = |line: usize| {
        hovered_group.is_some()
            && annotations.and_then(|a| a.get(line)).map(|a| a.group) == hovered_group
    };

    let text_painter = ui.painter().with_clip_rect(text_area.intersect(view));
    let text_left = origin.x + m.gutter() + TEXT_PAD;
    for line in range.clone() {
        let row = rows.row(line);
        let rect = Rect::from_x_y_ranges(text_area.x_range(), row_y(line));
        let selected = state.is_selected(line);
        if let Some(bg) = row.bg {
            text_painter.rect_filled(rect, 0.0, bg);
        }
        if in_hovered_group(line) {
            text_painter.rect_filled(rect, 0.0, p.blame_highlight_bg);
        }
        if selected {
            text_painter.rect_filled(rect, 0.0, p.text_selection_bg);
        }
        let width = paint_line(
            &text_painter,
            m,
            &row,
            rect,
            text_left,
            text_area,
            !selected,
        );
        state.text_width = state.text_width.max(width);

        let node = ui.interact(
            rect.intersect(view),
            id.with(("line", line)),
            Sense::hover(),
        );
        node.widget_info(|| {
            // A minified file's line can be megabytes; the label is its start.
            let label = expand(row.prefix, row.text, &[], 0..LONG_LINE).0;
            WidgetInfo::selected(Role::ListItem, true, selected, label)
        });
    }

    let painter = ui.painter().with_clip_rect(gutter.intersect(view));
    let gutter_bg = if m.numbers > 0.0 {
        info.gutter_bg
    } else {
        p.window_bg
    };
    painter.rect_filled(gutter, 0.0, gutter_bg);
    let numbers_left = view.left() + m.annotations + m.splitter;
    for line in range.clone() {
        let y = row_y(line);
        if m.numbers > 0.0 {
            let row = rows.row(line);
            let rect = Rect::from_x_y_ranges(numbers_left..=gutter_right, y.clone());
            if let Some(bg) = row.gutter_bg {
                painter.rect_filled(rect, 0.0, bg);
            }
            let color = if state.cursor == Some(line) || state.is_selected(line) {
                p.line_number_selected_fg
            } else {
                row.number_fg.unwrap_or(info.number_fg)
            };
            // Left-aligned at the margin and at the middle of the rest
            // (`DiffViewerLineNumberControl.GetTwoColumnGeometry`).
            let numbers = row.numbers.iter().take(usize::from(info.number_columns));
            for (i, number) in numbers.enumerate() {
                if let Some(number) = number {
                    painter.text(
                        pos2(
                            rect.left() + m.number_x + i as f32 * m.number_column,
                            rect.center().y,
                        ),
                        Align2::LEFT_CENTER,
                        number,
                        m.font.clone(),
                        color,
                    );
                }
            }
        }
        if let Some(annotations) = annotations {
            let rect = Rect::from_x_y_ranges(view.left()..=view.left() + m.annotations, y);
            paint_annotation(
                ui,
                &painter,
                m,
                annotations,
                line,
                rect,
                id,
                in_hovered_group(line),
            );
        }
    }
}

fn paint_line(
    painter: &Painter,
    m: &Metrics,
    row: &Row<'_>,
    rect: Rect,
    text_left: f32,
    text_area: Rect,
    with_marks: bool,
) -> f32 {
    let (marks, mark_bg) = row.marks;
    let marks = if with_marks { marks } else { &[] };

    // Only the visible columns of a very long line are expanded and laid out.
    let long = row.text.len() > LONG_LINE;
    let window = if long {
        let first = ((text_area.left() - text_left) / m.cell).floor().max(1.0) as usize - 1;
        first..first + (text_area.width() / m.cell).ceil() as usize + 4
    } else {
        0..usize::MAX
    };
    let first = window.start;
    let x = text_left + first as f32 * m.cell;
    let (text, marks) = expand(row.prefix, row.text, marks, window);
    let text = text.as_str();

    let color = palette().text;
    let galley = match row.head {
        Some((chars, head_color)) if first == 0 => {
            let split = text
                .char_indices()
                .nth(chars)
                .map_or(text.len(), |(i, _)| i);
            let mut job = LayoutJob::default();
            for (part, color) in [(&text[..split], head_color), (&text[split..], color)] {
                job.append(part, 0.0, TextFormat::simple(m.font.clone(), color));
            }
            painter.layout_job(job)
        }
        _ => painter.layout_no_wrap(text.to_owned(), m.font.clone(), color),
    };
    let at = |column: usize| {
        x + galley
            .pos_from_cursor(CCursor {
                index: CharIndex(column),
                prefer_next_row: false,
            })
            .min
            .x
    };
    for mark in marks.iter().filter(|m| m.start < m.end) {
        let rect = Rect::from_x_y_ranges(at(mark.start)..=at(mark.end), rect.y_range());
        painter.rect_filled(rect, 0.0, mark_bg);
    }
    let y = rect.center().y - galley.size().y / 2.0;
    // The whole of a long line is measured in columns (`max_cols`); this covers wider glyphs.
    let width = if text.is_empty() {
        0.0
    } else {
        x - text_left + galley.size().x
    };
    painter.galley(pos2(x, y), galley, color);
    width
}

#[allow(clippy::too_many_arguments)]
fn paint_annotation(
    ui: &mut Ui,
    painter: &Painter,
    m: &Metrics,
    annotations: &Annotations,
    line: usize,
    rect: Rect,
    id: Id,
    hovered: bool,
) {
    let p = palette();
    let Some(annotation) = annotations.get(line) else {
        return;
    };
    if hovered {
        painter.rect_filled(rect, 0.0, p.blame_highlight_bg);
    }
    if let Some(marker) = annotation.marker {
        let strip = Rect::from_x_y_ranges(rect.left()..=rect.left() + MARKER_WIDTH, rect.y_range());
        painter.rect_filled(strip, 0.0, p.blame_age[marker % BLAME_AGE_COUNT]);
    }
    if annotations.starts_block(line) && !annotation.label.is_empty() {
        let pos = pos2(rect.left() + MARKER_WIDTH + LABEL_PAD, rect.center().y);
        painter
            .with_clip_rect(rect.intersect(painter.clip_rect()))
            .text(
                pos,
                Align2::LEFT_CENTER,
                &annotation.label,
                m.font.clone(),
                p.blame_author_fg,
            );
        let node = ui.interact(
            rect.intersect(painter.clip_rect()),
            id.with(("annotation", line)),
            Sense::hover(),
        );
        node.widget_info(|| WidgetInfo::labeled(Role::Label, true, &annotation.label));
    }
}

/// Why there is no content to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewMessage {
    NoChanges,
    /// A binary file, with its name.
    Binary(String),
    /// A file of this many bytes, above the size limit; offers to show it anyway.
    TooLarge(u64),
    /// Anything else, e.g. an error text.
    Text(String),
}

impl ViewMessage {
    /// GE's wording (`TranslatedStrings.NoChanges`, `FileViewer.axaml.cs:73,77`).
    pub fn text(&self) -> String {
        match self {
            Self::NoChanges => tr("No changes").to_owned(),
            Self::Binary(name) => trf("Binary file: {0}", &[&name]),
            Self::TooLarge(bytes) => trf(
                "This file is {0} MB. Showing large files can be slow. Click to show anyway.",
                &[&format!("{:.1}", *bytes as f64 / (1024.0 * 1024.0))],
            ),
            Self::Text(text) => text.clone(),
        }
    }
}

/// Fill the available space with `message`, centred. For [`ViewMessage::TooLarge`] the returned
/// response is that of a link: `clicked()` means "show it anyway".
pub fn show_message(ui: &mut Ui, message: &ViewMessage) -> Response {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    ui.painter().rect_filled(rect, 0.0, palette().window_bg);
    let text = message.text();
    let size = ui.painter().layout(
        text.clone(),
        TextStyle::Body.resolve(ui.style()),
        palette().text,
        rect.width(),
    );
    let at = Rect::from_center_size(rect.center(), size.size() + vec2(2.0, 0.0));
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(at)
            .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
        |ui| match message {
            ViewMessage::TooLarge(_) => ui.link(text),
            _ => ui.label(text),
        },
    )
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Shape, output::OutputCommand};
    use egui_kittest::{Harness, kittest::Queryable};

    /// Two hunks: lines 0-1 are the file header, 2 and 9 the hunk headers.
    fn fixture() -> DiffDocument {
        let mut diff = DiffBuilder::default();
        diff.file_header("diff --git a/src/a.rs b/src/a.rs")
            .file_header("+++ b/src/a.rs")
            .hunk("@@ -10,4 +10,5 @@ fn main() {", 10, 10)
            .context("let a = 1;")
            .removed("let width = 10;")
            .added("let height = 10;")
            .added("\tindented();")
            .context("done();")
            .context("}")
            .hunk("@@ -40,2 +41,2 @@", 40, 41)
            .removed("last\r")
            .added("last")
            .no_newline();
        diff.build()
    }

    #[test]
    fn builder_numbers_lines_from_the_hunk_headers() {
        let doc = fixture();
        let numbers: Vec<_> = doc.lines().iter().map(|l| (l.old_no, l.new_no)).collect();
        assert_eq!(
            numbers,
            [
                (None, None),
                (None, None),
                (None, None),
                (Some(10), Some(10)),
                (Some(11), None),
                (None, Some(11)),
                (None, Some(12)),
                (Some(12), Some(13)),
                (Some(13), Some(14)),
                (None, None),
                (Some(40), None),
                (None, Some(41)),
                (None, None),
            ]
        );
        let hunks: Vec<_> = doc.lines().iter().map(|l| l.hunk_index).collect();
        assert_eq!(hunks[..3], [None, None, Some(0)]);
        assert_eq!(hunks[8..10], [Some(0), Some(1)]);
        assert_eq!(doc.max_number, 41);
        assert_eq!(doc.lines()[10].text, "last", "carriage return stripped");
        assert_eq!(doc.lines()[12].text, NO_NEWLINE);
    }

    #[test]
    fn changed_words_are_left_undimmed() {
        let doc = fixture();
        // "let width = 10;" against "let height = 10;": everything but the name is shared.
        assert_eq!(doc.dim[&4], [0..4, 9..15]);
        assert_eq!(doc.dim[&5], [0..4, 10..16]);
        assert!(!doc.dim.contains_key(&3));
        assert!(!doc.dim.contains_key(&6), "no counterpart");
    }

    #[test]
    fn documents_can_come_from_a_background_thread() {
        fn sendable<T: Send + 'static>() {}
        sendable::<DiffDocument>();
        sendable::<crate::text_view::TextDocument>();
    }

    #[test]
    fn a_combined_diff_keeps_its_columns_and_numbers_the_result() {
        let mut diff = DiffBuilder::default();
        diff.hunk("@@@ -1,1 -1,1 +7,2 @@@ f", 1, 7);
        diff.combined(2, DiffLineKind::Removed, " -theirs")
            .combined(2, DiffLineKind::Added, "++both")
            .combined(2, DiffLineKind::Context, "  kept");
        let doc = diff.build();
        let numbers: Vec<_> = doc.lines().iter().map(|l| (l.old_no, l.new_no)).collect();
        assert_eq!(
            numbers,
            [(None, None), (None, None), (None, Some(7)), (None, Some(8))]
        );
        assert_eq!(doc.row(1).prefix, None);
        assert_eq!(doc.row(2).text, "++both");
        assert_eq!(
            doc.copy_text(&BTreeSet::from([1, 2, 3])),
            "theirs\nboth\nkept"
        );
        assert_eq!(hunk_range_chars("@@@ -1,1 -1,1 +7,2 @@@ f"), 22);
        assert_eq!(hunk_range_chars("@@ -1 +1 @@ f"), 11);
    }

    #[test]
    fn tabs_stop_every_four_columns_counted_with_the_prefix() {
        let (text, marks) = expand(Some('+'), "\tx\ty", &[1..2, 3..4], 0..usize::MAX);
        assert_eq!(text, "+   x   y");
        assert_eq!(marks, [4..5, 8..9]);
        assert_eq!(columns(Some('+'), "\tx\ty"), 9);
        assert_eq!(hunk_range_chars("@@ -1 +1 @@ fn x()"), 11);
    }

    #[test]
    fn a_window_cuts_the_line_and_the_marks() {
        // Columns: é 0, the tab 1 to 3, b 4, c 5, d 6.
        let marks = [0..3, 2..4, 4..5];
        let (text, moved) = expand(None, "é\tbcd", &marks, 3..6);
        assert_eq!(text, " bc");
        assert_eq!(moved, [0..2, 1..3, 3..3]);
        let (text, _) = expand(Some('+'), "ab", &[], 10..20);
        assert_eq!(text, "");
    }

    #[test]
    fn click_shift_ctrl_and_drag_select_lines() {
        let doc = fixture();
        let mut state = DiffViewState::default();
        let selected = |s: &DiffViewState| s.selected_lines().iter().copied().collect::<Vec<_>>();
        state.click(4, Modifiers::NONE);
        assert_eq!(selected(&state), [4]);
        state.click(6, Modifiers::SHIFT);
        assert_eq!(selected(&state), [4, 5, 6]);
        state.click(3, Modifiers::SHIFT);
        assert_eq!(selected(&state), [3, 4], "the anchor stays at line 4");
        state.click(10, Modifiers::COMMAND);
        assert_eq!(selected(&state), [3, 4, 10]);
        assert_eq!(state.selected_hunks(&doc), [0, 1]);
        state.click(3, Modifiers::COMMAND);
        assert_eq!(selected(&state), [4, 10]);
        state.click(7, Modifiers::NONE);
        state.drag_to(9);
        assert_eq!(selected(&state), [7, 8, 9]);
        state.drag_to(5);
        assert_eq!(selected(&state), [5, 6, 7]);
        assert_eq!(state.selected_hunks(&doc), [0]);
        state.click(0, Modifiers::NONE);
        assert!(state.selected_hunks(&doc).is_empty(), "file header");
    }

    #[test]
    fn copy_leaves_the_diff_prefixes_out() {
        let doc = fixture();
        let text = doc.copy_text(&BTreeSet::from([2, 4, 5, 6, 12, 999]));
        assert_eq!(
            text,
            "@@ -10,4 +10,5 @@ fn main() {\nlet width = 10;\nlet height = 10;\n\tindented();\n\
             \\ No newline at end of file"
        );
    }

    #[test]
    fn change_and_hunk_navigation() {
        let doc = fixture();
        assert_eq!(doc.next_change(None), Some(4));
        assert_eq!(doc.next_change(Some(4)), Some(10));
        assert_eq!(doc.next_change(Some(7)), Some(10));
        assert_eq!(doc.next_change(Some(10)), None);
        assert_eq!(doc.previous_change(None), Some(10));
        assert_eq!(doc.previous_change(Some(11)), Some(4));
        assert_eq!(doc.previous_change(Some(8)), Some(4));
        assert_eq!(doc.previous_change(Some(5)), None);
        assert_eq!(doc.next_hunk(None), Some(2));
        assert_eq!(doc.next_hunk(Some(2)), Some(9));
        assert_eq!(doc.previous_hunk(Some(9)), Some(2));
        assert_eq!(doc.previous_hunk(None), Some(9));

        let mut state = DiffViewState::default();
        assert_eq!(state.go_to_next_change(&doc), Some(4));
        assert_eq!(state.go_to_next_change(&doc), Some(10));
        assert_eq!(state.go_to_next_change(&doc), None);
        assert_eq!(state.cursor(), Some(10));
        assert_eq!(state.pending_top, Some(10 - LINES_ABOVE_TARGET));
        assert_eq!(state.go_to_previous_hunk(&doc), Some(9));
        // Another document: cursor and selection start over.
        state.click(3, Modifiers::NONE);
        assert_eq!(state.go_to_next_change(&doc), Some(4));
        assert_eq!(state.go_to_next_change(&fixture()), Some(4));
        assert!(state.selected_lines().is_empty());
    }

    struct Shown {
        document: DiffDocument,
        state: DiffViewState,
        visible: Range<usize>,
        clicked: Option<usize>,
    }

    fn harness(document: DiffDocument) -> Harness<'static, Shown> {
        let shown = Shown {
            document,
            state: DiffViewState::default(),
            visible: 0..0,
            clicked: None,
        };
        let mut installed = false;
        let mut harness = Harness::builder()
            .with_size(vec2(600.0, 400.0))
            .build_ui_state(
                move |ui, shown: &mut Shown| {
                    if !std::mem::replace(&mut installed, true) {
                        crate::fonts::install(ui.ctx());
                        crate::theme::apply(ui.ctx(), crate::theme::Theme::Light);
                        ui.ctx().request_repaint();
                        return;
                    }
                    let out = DiffView::new(&shown.document).show(ui, &mut shown.state);
                    shown.visible = out.visible_lines.clone();
                    shown.clicked = out.clicked_line.or(shown.clicked);
                },
                shown,
            );
        harness.run();
        harness
    }

    fn flatten<'a>(shape: &'a Shape, out: &mut Vec<&'a Shape>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| flatten(s, out)),
            shape => out.push(shape),
        }
    }

    fn shapes<'a, S>(harness: &'a Harness<'_, S>) -> Vec<&'a Shape> {
        let mut all = Vec::new();
        for clipped in &harness.output().shapes {
            flatten(&clipped.shape, &mut all);
        }
        all
    }

    fn texts<S>(harness: &Harness<'_, S>) -> Vec<String> {
        shapes(harness)
            .iter()
            .filter_map(|s| match s {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn fills<S>(harness: &Harness<'_, S>, color: Color32) -> Vec<Rect> {
        shapes(harness)
            .iter()
            .filter_map(|s| match s {
                Shape::Rect(r) if r.fill == color => Some(r.rect),
                _ => None,
            })
            .collect()
    }

    fn line_rect<S>(harness: &Harness<'_, S>, text: &str) -> Rect {
        harness.get_by_role_and_label(Role::ListItem, text).rect()
    }

    fn selected(shown: &Shown) -> Vec<usize> {
        shown.state.selected_lines().iter().copied().collect()
    }

    #[test]
    fn rows_are_painted_with_the_diff_colours() {
        let harness = harness(fixture());
        let p = palette();
        let row = line_rect(&harness, "+let height = 10;");
        let covers = |color| {
            fills(&harness, color)
                .iter()
                .any(|r| (r.top() - row.top()).abs() < 0.5 && r.width() >= row.width() - 0.5)
        };
        assert!(row.width() > 400.0, "the fill spans the view: {row:?}");
        assert!(covers(p.diff_added_bg));
        assert!(!covers(p.diff_removed_bg));
        // The unchanged parts are dimmed, the changed word is not.
        let dimmed: Vec<_> = fills(&harness, p.diff_added_dim_bg)
            .into_iter()
            .filter(|r| (r.top() - row.top()).abs() < 0.5)
            .collect();
        assert_eq!(dimmed.len(), 2, "{dimmed:?}");
        assert!(dimmed[0].right() < dimmed[1].left());
        // Gutter: base, hunk header section, numbers.
        assert!(!fills(&harness, p.gutter_bg).is_empty());
        let header = line_rect(&harness, "@@ -40,2 +41,2 @@");
        assert!(
            fills(&harness, p.diff_section_bg)
                .iter()
                .any(|r| (r.top() - header.top()).abs() < 0.5 && r.right() <= header.left() + 0.5)
        );
        let texts = texts(&harness);
        for expected in ["10", "41", "+   indented();", "-let width = 10;"] {
            assert!(texts.iter().any(|t| t == expected), "{expected}: {texts:?}");
        }
    }

    #[test]
    fn pointer_and_keys_select_and_copy() {
        let mut harness = harness(fixture());
        harness
            .get_by_role_and_label(Role::ListItem, "-let width = 10;")
            .click();
        harness.run();
        assert_eq!(selected(harness.state()), [4]);
        assert_eq!(harness.state().clicked, Some(4));
        harness
            .get_by_role_and_label(Role::ListItem, "+   indented();")
            .click_modifiers(Modifiers::SHIFT);
        harness.run();
        assert_eq!(selected(harness.state()), [4, 5, 6]);
        harness
            .get_by_role_and_label(Role::ListItem, " done();")
            .click_modifiers(Modifiers::COMMAND);
        harness.run();
        assert_eq!(selected(harness.state()), [4, 5, 6, 7]);

        harness.event(Event::Copy);
        harness.step();
        let copied = harness
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
        assert_eq!(
            copied.as_deref(),
            Some("let width = 10;\nlet height = 10;\n\tindented();\ndone();")
        );
        harness.run();
        assert!(!fills(&harness, palette().text_selection_bg).is_empty());

        harness.key_press(Key::Escape);
        harness.run();
        assert!(selected(harness.state()).is_empty());
        harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        harness.run();
        assert_eq!(selected(harness.state()).len(), 13);

        // Drag from one line to another.
        let from = line_rect(&harness, "+let height = 10;").center();
        let to = line_rect(&harness, " }").center();
        harness.drag_at(from);
        harness.step();
        harness.hover_at(to);
        harness.step();
        harness.drop_at(to);
        harness.run();
        assert_eq!(selected(harness.state()), [5, 6, 7, 8]);
    }

    fn big() -> DiffDocument {
        let mut diff = DiffBuilder::default();
        diff.hunk("@@ -1,20000 +1,20000 @@", 1, 1);
        for i in 1..20_000 {
            if i % 10 == 0 {
                diff.added(format!("added {i}"));
            } else {
                diff.context(format!("line {i}"));
            }
        }
        diff.build()
    }

    #[test]
    fn only_visible_rows_are_laid_out() {
        let mut harness = harness(big());
        let visible = harness.state().visible.clone();
        assert_eq!(visible.start, 0);
        assert!((10..40).contains(&visible.len()), "{visible:?}");
        assert!(texts(&harness).len() < 120, "{}", texts(&harness).len());
        assert!(harness.query_by_label(" line 101").is_none());
        // Numbers of different lengths start at the same x, in both columns.
        let mut number_x: Vec<f32> = shapes(&harness)
            .iter()
            .filter_map(|s| match s {
                Shape::Text(t) if ["2", "12"].contains(&t.galley.text()) => Some(t.pos.x),
                _ => None,
            })
            .collect();
        assert_eq!(number_x.len(), 4, "old and new: {number_x:?}");
        number_x.sort_by(f32::total_cmp);
        number_x.dedup();
        assert_eq!(number_x.len(), 2, "one x per column: {number_x:?}");
        let gutter = fills(&harness, palette().gutter_bg)[0];
        assert_eq!(number_x[0], gutter.left() + GUTTER_MARGIN);

        harness.state_mut().state.scroll_to_line(15_000);
        harness.run();
        let visible = harness.state().visible.clone();
        assert!(visible.contains(&15_000), "{visible:?}");
        assert!(visible.len() < 40);
        assert_eq!(
            harness.state().state.first_visible_line(),
            15_000 - LINES_ABOVE_TARGET
        );
        line_rect(&harness, "+added 15000");
        // Past the end clamps to the last page.
        harness.state_mut().state.scroll_to_top_line(usize::MAX / 2);
        harness.run();
        line_rect(&harness, " line 19999");

        // Dragging below the view scrolls and extends the selection.
        harness.state_mut().state.scroll_to_top_line(0);
        harness.run();
        let from = line_rect(&harness, " line 1").center();
        harness.drag_at(from);
        harness.step();
        harness.hover_at(pos2(from.x, 500.0));
        harness.run_steps(20);
        harness.drop_at(pos2(from.x, 500.0));
        harness.run();
        assert!(harness.state().visible.start > 5, "scrolled");
        let dragged = selected(harness.state());
        assert_eq!(dragged.first(), Some(&1));
        assert!(dragged.len() > 25, "{}", dragged.len());

        // A new document starts at the top.
        harness.state_mut().document = big();
        harness.run();
        assert_eq!(harness.state().visible.start, 0);
    }

    #[test]
    fn long_lines_scroll_sideways_under_a_fixed_gutter() {
        let mut diff = DiffBuilder::default();
        diff.hunk("@@ -1 +1 @@", 1, 1)
            .context("x".repeat(100_000))
            .context("short");
        let mut harness = harness(diff.build());
        let longest = texts(&harness).iter().map(String::len).max().unwrap();
        assert!(
            longest < 200,
            "only the visible part is laid out: {longest}"
        );
        let text_x = |harness: &Harness<'_, Shown>, text: &str| {
            shapes(harness)
                .iter()
                .find_map(|s| match s {
                    Shape::Text(t) if t.galley.text() == text => Some(t.pos.x),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{text:?} is not painted"))
        };
        // "2" is the number of the last line.
        let (number, short) = (text_x(&harness, "2"), text_x(&harness, " short"));
        let at = line_rect(&harness, " short").center();
        harness.hover_at(at);
        harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(-3000.0, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        // Wheel scrolling is smoothed over several frames.
        harness.run_steps(30);
        assert_eq!(text_x(&harness, "2"), number, "the gutter stays");
        assert!(
            (short - text_x(&harness, " short") - 3000.0).abs() < 2.0,
            "the text moved with the wheel"
        );
        // The visible part of the long line is laid out where it is visible.
        let visible = shapes(&harness)
            .iter()
            .find_map(|s| match s {
                Shape::Text(t) if t.galley.text().starts_with("xxx") => {
                    Some((t.pos.x, t.pos.x + t.galley.size().x))
                }
                _ => None,
            })
            .expect("part of the long line");
        assert!(visible.0 <= 80.0 && visible.1 >= 600.0, "{visible:?}");
    }

    #[test]
    fn a_huge_line_that_is_not_ascii_is_cut_to_what_is_visible() {
        let mut diff = DiffBuilder::default();
        diff.hunk("@@ -1 +1 @@", 1, 1)
            .context(format!("é{}ü", "x".repeat(2 * 1024 * 1024)))
            .context("short");
        let start = std::time::Instant::now();
        let mut harness = harness(diff.build());
        let longest = |harness: &Harness<'_, Shown>| {
            texts(harness)
                .iter()
                .map(|t| t.chars().count())
                .max()
                .unwrap()
        };
        assert!(longest(&harness) < 200, "{}", longest(&harness));
        // Scrolled to the far end, the end of the line is painted.
        harness.hover_at(line_rect(&harness, " short").center());
        harness.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(-1.0e9, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        harness.run_steps(30);
        assert!(texts(&harness).iter().any(|t| t.ends_with("xxxü")));
        assert!(longest(&harness) < 200, "{}", longest(&harness));
        let taken = start.elapsed();
        assert!(taken.as_secs() < 20, "{taken:?}");
    }

    #[test]
    fn messages_are_centred_and_the_large_file_one_is_a_link() {
        assert_eq!(ViewMessage::NoChanges.text(), "No changes");
        assert_eq!(
            ViewMessage::Binary("a.bin".into()).text(),
            "Binary file: a.bin"
        );
        let large = ViewMessage::TooLarge(6 * 1024 * 1024);
        let mut harness = Harness::builder()
            .with_size(vec2(600.0, 400.0))
            .build_ui_state(
                |ui, clicked: &mut bool| {
                    *clicked |= show_message(ui, &ViewMessage::TooLarge(6 * 1024 * 1024)).clicked();
                },
                false,
            );
        harness.run();
        let text = large.text();
        let node = harness.get_by_label(&text);
        let center = node.rect().center();
        assert!((center.x - 300.0).abs() < 10.0 && (center.y - 200.0).abs() < 10.0);
        node.click();
        harness.run();
        assert!(*harness.state());
    }
}
