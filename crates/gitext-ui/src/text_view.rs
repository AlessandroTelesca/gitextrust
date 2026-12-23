//! Plain file contents in the look of Git Extensions' file viewer: line numbers, the same
//! selection and virtualisation as [`crate::diff_view`], and an optional annotation column on the
//! left, which is what a blame view puts its authors and dates in.
//!
//! ```no_run
//! use gitext_ui::diff_view::DiffViewState;
//! use gitext_ui::text_view::{Annotation, TextDocument, TextView};
//!
//! # fn ui(ui: &mut egui::Ui, state: &mut DiffViewState) {
//! let doc = TextDocument::new("fn main() {\n}\n").with_annotations(vec![
//!     Annotation {
//!         label: "2024-01-02 - Jane Doe".into(),
//!         group: 1,
//!         marker: None,
//!     };
//!     2
//! ]);
//! let output = TextView::new(&doc).show(ui, state);
//! if let Some(line) = output.hovered_annotation { /* tooltip for that line's commit */ }
//! # }
//! ```

use std::collections::BTreeSet;

use egui::{Color32, IdSalt, Ui};

use crate::diff_view::{
    DiffViewState, Row, Rows, RowsInfo, ViewOptions, ViewOutput, columns, next_document_id,
    show_rows_view,
};
use crate::theme::palette;

/// What the annotation column says about one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Annotation {
    /// Painted on the first line of each block, i.e. each run of lines with the same `group`.
    pub label: String,
    /// Lines of the same origin (commit) share a group. A label starts each block, and pointing
    /// at a line highlights every line of its group.
    pub group: u64,
    /// Age of the line for the strip at the left edge: an index into
    /// [`crate::theme::Palette::blame_age`]. An index, not a colour: the theme can change.
    pub marker: Option<usize>,
}

/// The annotations of a [`TextDocument`] with what the column needs to paint them.
#[derive(Debug)]
pub(crate) struct Annotations {
    items: Vec<Annotation>,
    max_chars: usize,
}

impl Annotations {
    fn new(items: Vec<Annotation>) -> Self {
        let max_chars = items
            .iter()
            .map(|a| a.label.chars().count())
            .max()
            .unwrap_or(0);
        Self { items, max_chars }
    }

    pub(crate) fn get(&self, line: usize) -> Option<&Annotation> {
        self.items.get(line)
    }

    pub(crate) fn starts_block(&self, line: usize) -> bool {
        line == 0 || self.get(line - 1).map(|a| a.group) != self.get(line).map(|a| a.group)
    }

    pub(crate) fn max_chars(&self) -> usize {
        self.max_chars
    }
}

/// The lines of a file. Like [`crate::diff_view::DiffDocument`] it can be built on any thread.
#[derive(Debug)]
pub struct TextDocument {
    id: u64,
    lines: Vec<String>,
    annotations: Option<Annotations>,
    max_cols: usize,
}

impl TextDocument {
    /// Split `text` into lines (LF or CRLF; a final line break adds no empty line).
    pub fn new(text: &str) -> Self {
        Self::from_lines(text.lines().map(str::to_owned).collect())
    }

    /// Use lines that are split already (without line breaks).
    pub fn from_lines(lines: Vec<String>) -> Self {
        let max_cols = lines.iter().map(|l| columns(None, l)).max().unwrap_or(0);
        Self {
            id: next_document_id(),
            lines,
            annotations: None,
            max_cols,
        }
    }

    /// Add the annotation column; `annotations[i]` belongs to line `i`.
    pub fn with_annotations(mut self, annotations: Vec<Annotation>) -> Self {
        self.annotations = Some(Annotations::new(annotations));
        self
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn annotation(&self, line: usize) -> Option<&Annotation> {
        self.annotations.as_ref()?.get(line)
    }

    /// The text Ctrl+C puts on the clipboard for these lines. Unknown indices are skipped.
    pub fn copy_text(&self, lines: &BTreeSet<usize>) -> String {
        let text: Vec<&str> = lines
            .iter()
            .filter_map(|&l| self.lines.get(l))
            .map(String::as_str)
            .collect();
        text.join("\n")
    }
}

impl Rows for TextDocument {
    fn info(&self) -> RowsInfo {
        let p = palette();
        RowsInfo {
            id: self.id,
            len: self.len(),
            max_cols: self.max_cols,
            number_columns: 1,
            max_number: u32::try_from(self.len()).unwrap_or(u32::MAX),
            // `GrayText` on a white gutter (`src/app/GitUI/Theming/ThemeModule.cs:31`,
            // `Themes/invariant.css:22,43`).
            gutter_bg: p.window_bg,
            number_fg: p.text_muted,
        }
    }

    fn row(&self, line: usize) -> Row<'_> {
        Row {
            prefix: None,
            text: &self.lines[line],
            bg: None,
            gutter_bg: None,
            number_fg: None,
            numbers: [u32::try_from(line + 1).ok(), None],
            marks: (&[], Color32::TRANSPARENT),
            head: None,
        }
    }

    fn copy(&self, lines: &BTreeSet<usize>) -> String {
        self.copy_text(lines)
    }

    fn annotations(&self) -> Option<&Annotations> {
        self.annotations.as_ref()
    }
}

/// The text view widget. Takes all the available space. It is driven by the same
/// [`DiffViewState`] as the diff view.
#[derive(Debug)]
pub struct TextView<'a> {
    document: &'a TextDocument,
    id_salt: IdSalt,
    line_numbers: bool,
    annotation_width: Option<f32>,
    splitter: Option<&'a mut f32>,
}

impl<'a> TextView<'a> {
    pub fn new(document: &'a TextDocument) -> Self {
        Self {
            document,
            id_salt: IdSalt::new("gitext-text-view"),
            line_numbers: true,
            annotation_width: None,
            splitter: None,
        }
    }

    /// Needed when one `Ui` holds several views.
    pub fn id_salt(mut self, salt: impl std::hash::Hash + std::fmt::Debug) -> Self {
        self.id_salt = IdSalt::new(salt);
        self
    }

    /// Show line numbers (default). GE's blame view hides them unless asked for.
    pub fn line_numbers(mut self, show: bool) -> Self {
        self.line_numbers = show;
        self
    }

    /// Width of the annotation column in points; by default it fits the longest label.
    pub fn annotation_width(mut self, width: f32) -> Self {
        self.annotation_width = Some(width);
        self
    }

    /// Make the annotation column `width` points wide, with a splitter like GE's between it and
    /// the text; dragging the splitter changes `width`. In a view too narrow for it the column is
    /// shown narrower and `width` is kept.
    pub fn annotation_splitter(mut self, width: &'a mut f32) -> Self {
        self.splitter = Some(width);
        self
    }

    pub fn show(self, ui: &mut Ui, state: &mut DiffViewState) -> ViewOutput {
        let options = ViewOptions {
            id_salt: self.id_salt,
            line_numbers: self.line_numbers,
            annotation_width: self.splitter.as_deref().copied().or(self.annotation_width),
            annotation_splitter: self.splitter.is_some(),
        };
        let output = show_rows_view(ui, state, self.document, &options);
        if let (Some(width), Some(dragged)) = (self.splitter, output.dragged_annotation_width) {
            *width = dragged;
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff_view::ViewOutput;
    use egui::{Shape, accesskit::Role, pos2, vec2};
    use egui_kittest::{Harness, kittest::Queryable};

    fn annotation(label: &str, group: u64) -> Annotation {
        Annotation {
            label: label.into(),
            group,
            marker: Some(3),
        }
    }

    fn blame() -> TextDocument {
        TextDocument::new("one\r\ntwo\n\tthree\nfour\n").with_annotations(vec![
            annotation("Ann", 7),
            annotation("Ann", 7),
            annotation("Bob", 8),
            annotation("Ann", 7),
        ])
    }

    #[test]
    fn lines_blocks_and_copy() {
        let doc = blame();
        assert_eq!(doc.lines(), ["one", "two", "\tthree", "four"]);
        assert_eq!(doc.copy_text(&BTreeSet::from([1, 2])), "two\n\tthree");
        let a = doc.annotations.as_ref().unwrap();
        let starts: Vec<_> = (0..4).map(|l| a.starts_block(l)).collect();
        assert_eq!(starts, [true, false, true, true]);
        assert_eq!(a.max_chars(), 3);
        assert_eq!(TextDocument::new("").len(), 0);
    }

    struct Shown {
        document: TextDocument,
        state: DiffViewState,
        last: Option<ViewOutput>,
        clicked_annotation: Option<usize>,
    }

    fn texts(harness: &Harness<'_, Shown>) -> Vec<String> {
        harness
            .output()
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn annotation_column_labels_blocks_and_reports_the_pointer() {
        let mut harness = Harness::builder()
            .with_size(vec2(600.0, 400.0))
            .build_ui_state(
                |ui, shown: &mut Shown| {
                    let out = TextView::new(&shown.document).show(ui, &mut shown.state);
                    shown.clicked_annotation = out.clicked_annotation.or(shown.clicked_annotation);
                    shown.last = Some(out);
                },
                Shown {
                    document: blame(),
                    state: DiffViewState::default(),
                    last: None,
                    clicked_annotation: None,
                },
            );
        harness.run();
        let shown = texts(&harness);
        let count = |text: &str| shown.iter().filter(|t| *t == text).count();
        assert_eq!(count("Ann"), 2, "once per block: {shown:?}");
        assert_eq!(count("Bob"), 1);
        assert_eq!(count("4"), 1, "line numbers");
        assert_eq!(count("    three"), 1);

        let bob = harness.get_by_role_and_label(Role::Label, "Bob").rect();
        harness.hover_at(bob.center());
        harness.run();
        let out = harness.state().last.as_ref().unwrap();
        assert_eq!(out.hovered_annotation, Some(2));
        assert_eq!(out.hovered_line, Some(2));
        harness.get_by_role_and_label(Role::Label, "Bob").click();
        harness.run();
        assert_eq!(harness.state().clicked_annotation, Some(2));
        assert_eq!(harness.state().state.cursor(), Some(2));
        assert!(harness.state().state.selected_lines().is_empty());

        // A right click on a line selects it for the context menu.
        let line = harness.get_by_role_and_label(Role::ListItem, "two").rect();
        harness
            .get_by_role_and_label(Role::ListItem, "two")
            .click_secondary();
        harness.run();
        assert!(harness.state().state.is_selected(1));

        // Pointing at a line lights up every line of its commit, in both columns.
        harness.hover_at(pos2(line.center().x, line.center().y));
        harness.run();
        let highlight = palette().blame_highlight_bg;
        let lit = harness
            .output()
            .shapes
            .iter()
            .filter(|c| matches!(&c.shape, Shape::Rect(r) if r.fill == highlight))
            .count();
        assert_eq!(lit, 2 * 3, "lines 0, 1 and 3");
    }
}
