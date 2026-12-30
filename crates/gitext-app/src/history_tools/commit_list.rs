//! The commits of the revision grid as a list to pick from: GE's `FormChooseCommit` and the grid
//! of `FormFormatPatch`.

use gitext_i18n::{tr, tr_in};
use std::borrow::Cow;

use egui::{Align, Layout, Modifiers, Ui, vec2};
use gitext_git::{ObjectId, Revision};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::table::{self, Row, column, mono};
use crate::artificial::is_artificial;
use crate::browse::ListScroll;
use crate::fmt;
use crate::repo::RepoView;

pub(crate) struct CommitList {
    filter: String,
    /// The picked commits.
    pub(crate) selected: Vec<ObjectId>,
    /// Where a range starts.
    anchor: Option<ObjectId>,
    scroll: ListScroll,
    /// Indices into the revisions, and what they were made from.
    shown: Vec<usize>,
    made_from: Option<(usize, String)>,
    reveal: bool,
}

impl CommitList {
    pub(crate) fn new(selected: Vec<ObjectId>) -> Self {
        Self {
            filter: String::new(),
            anchor: selected.first().copied(),
            selected,
            scroll: ListScroll::default(),
            shown: Vec::new(),
            made_from: None,
            reveal: true,
        }
    }

    /// The picked commits, oldest first.
    pub(crate) fn oldest_first(&self, repo: &RepoView) -> Vec<ObjectId> {
        let mut ids = self.selected.clone();
        // The revisions are in log order: newest first.
        ids.sort_by_key(|id| std::cmp::Reverse(repo.index_of(id)));
        ids
    }

    fn update(&mut self, repo: &RepoView) {
        let key = (repo.revisions.len(), self.filter.to_lowercase());
        if self.made_from.as_ref() == Some(&key) {
            return;
        }
        let wanted = &key.1;
        let matches = |r: &Revision| {
            wanted.is_empty()
                || r.subject.to_lowercase().contains(wanted.as_str())
                || r.author.to_lowercase().contains(wanted.as_str())
                || r.id.to_hex().to_string().starts_with(wanted.as_str())
                || r.refs
                    .iter()
                    .any(|n| n.short_name().to_lowercase().contains(wanted.as_str()))
        };
        self.shown = (0..repo.revisions.len())
            .filter(|&i| {
                let r = &repo.revisions[i];
                !is_artificial(r.id) && matches(r)
            })
            .collect();
        self.made_from = Some(key);
    }

    /// The filter box and the list. With `multi`, Ctrl and Shift pick several. Returns whether a
    /// row was double-clicked.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        repo: &RepoView,
        id: &'static str,
        multi: bool,
        height: f32,
    ) -> bool {
        ui.horizontal(|ui| {
            let label = ui.label(tr("Filter:")).id;
            let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
            ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                ui.add_sized(size, widgets::text_box(&mut self.filter))
                    .labelled_by(label);
            });
        });
        self.update(repo);
        if std::mem::take(&mut self.reveal) {
            self.scroll.reveal = self
                .shown
                .iter()
                .position(|&i| self.selected.contains(&repo.revisions[i].id));
        }
        let columns = [
            column(tr("Message"), 0.0),
            column(tr("Author"), 120.0),
            column(tr("Date"), 100.0),
            mono(tr_in("FormSubmodules", "Commit"), 74.0),
        ];
        let at = |id: Option<ObjectId>| {
            id.and_then(|id| self.shown.iter().position(|&i| repo.revisions[i].id == id))
        };
        let cursor = at(self.selected.last().copied());
        let now = fmt::now_unix();
        let shown = &self.shown;
        let selected = &self.selected;
        let response = table::show(
            ui,
            id,
            &columns,
            shown.len(),
            height,
            cursor,
            &mut self.scroll,
            |at| {
                let r = &repo.revisions[shown[at]];
                let mut message = String::new();
                for name in r.refs.iter().filter(|n| !n.is_remote_head()) {
                    message.push('[');
                    message.push_str(name.short_name());
                    message.push_str("] ");
                }
                message.push_str(&r.subject);
                Row {
                    cells: vec![
                        Cow::Owned(message),
                        Cow::Borrowed(&*r.author),
                        Cow::Owned(fmt::relative_date(now, r.author_time)),
                        Cow::Owned(r.id.short(8)),
                    ],
                    label: r.subject.clone(),
                    selected: selected.contains(&r.id),
                    icon: None,
                }
            },
            None,
        );
        let id_at = |at: usize| repo.revisions[self.shown[at]].id;
        if let Some((row, modifiers)) = response.clicked {
            self.pick(row, modifiers, multi, repo);
        } else if let Some(row) = response.moved {
            let id = id_at(row);
            self.selected = vec![id];
            self.anchor = Some(id);
        }
        response.double_clicked.is_some()
    }

    fn pick(&mut self, row: usize, modifiers: Modifiers, multi: bool, repo: &RepoView) {
        let id_at = |at: usize| repo.revisions[self.shown[at]].id;
        let id = id_at(row);
        if multi && modifiers.command {
            match self.selected.iter().position(|&s| s == id) {
                Some(i) => {
                    self.selected.remove(i);
                }
                None => self.selected.push(id),
            }
            self.anchor = Some(id);
            return;
        }
        let anchor = self
            .anchor
            .and_then(|a| (0..self.shown.len()).find(|&at| id_at(at) == a));
        if multi
            && modifiers.shift
            && let Some(anchor) = anchor
        {
            let (from, to) = (anchor.min(row), anchor.max(row));
            self.selected = (from..=to).map(id_at).collect();
            return;
        }
        self.selected = vec![id];
        self.anchor = Some(id);
    }
}
