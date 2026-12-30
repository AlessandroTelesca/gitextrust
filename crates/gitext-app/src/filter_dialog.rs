//! The advanced filter: the port of GE's `FormRevisionFilter`. Every filter has a check box
//! that switches it, and its field works only while that is checked.
//!
//! GE picks the two days in a calendar; here they are written as `YYYY-MM-DD`.

use egui::{Align, Context, Id, Key, Layout, ScrollArea, Ui, vec2};
use gitext_i18n::tr;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::dialogs;
use crate::fmt::{full_date, now_unix};
use crate::revision_filter::{DateFilter, RevisionFilters, TextFilter, date_text, parse_date};

const ID: &str = "revision_filter";
/// The width of the check boxes' column (GE's form is 430 wide).
const LABEL: f32 = 170.0;
/// GE's `MaxRevisionGraphCommits`: what "Limit" starts with.
const LIMIT: usize = 100_000;

/// The open dialog: a copy of the filters, and the fields that are not yet valid values.
pub(crate) struct FilterDialog {
    filters: RevisionFilters,
    since: String,
    until: String,
    limit: String,
}

pub(crate) enum Outcome {
    Pending,
    Cancelled,
    Accepted(Box<RevisionFilters>),
}

impl FilterDialog {
    pub(crate) fn new(filters: &RevisionFilters) -> Self {
        let today = full_date(now_unix())
            .get(..10)
            .unwrap_or_default()
            .to_owned();
        let day = |f: DateFilter| f.date.map_or_else(|| today.clone(), date_text);
        FilterDialog {
            since: day(filters.since),
            until: day(filters.until),
            limit: if filters.limit_on {
                filters.limit.to_string()
            } else {
                String::new()
            },
            filters: filters.clone(),
        }
    }

    /// The filters as the fields say; `None` while a checked field has no valid value.
    fn result(&self) -> Option<RevisionFilters> {
        let mut filters = self.filters.clone();
        for (date, text) in [
            (&mut filters.since, &self.since),
            (&mut filters.until, &self.until),
        ] {
            let parsed = parse_date(text);
            if date.on && parsed.is_none() {
                return None;
            }
            date.date = parsed.or(date.date);
        }
        if filters.limit_on {
            filters.limit = self.limit.trim().parse().ok()?;
        }
        for field in [
            &mut filters.author,
            &mut filters.committer,
            &mut filters.message,
            &mut filters.diff_content,
            &mut filters.path,
            &mut filters.branches,
        ] {
            field.text = field.text.trim().to_owned();
        }
        Some(filters)
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        let (accepted, close) =
            dialogs::dialog(ctx, ID, tr("Filter"), 430.0, |ui| self.contents(ui));
        match accepted {
            Some(filters) => Outcome::Accepted(Box::new(filters)),
            None if close => Outcome::Cancelled,
            None => Outcome::Pending,
        }
    }

    /// The fields, scrolling in a low window, and "OK" below them.
    fn contents(&mut self, ui: &mut Ui) -> Option<RevisionFilters> {
        // What the caption, the button and a margin leave of the window.
        let height = (ui.ctx().content_rect().height() - 130.0).max(100.0);
        let area = ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true]);
        let mut enter = false;
        widgets::scroll_area(ui, area, |ui| self.fields(ui, &mut enter));

        let result = self.result();
        if result.is_none() {
            let text = tr("A date is written as YYYY-MM-DD, the limit as a number.");
            ui.colored_label(palette().text_muted, text);
        }
        ui.add_space(8.0);
        let size = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let layout = Layout::right_to_left(Align::Center);
        let ok = ui.allocate_ui_with_layout(size, layout, |ui| {
            let size = vec2(
                metrics::DIALOG_BUTTON_MIN_WIDTH,
                metrics::DIALOG_BUTTON_HEIGHT,
            );
            let button = egui::Button::new(tr("OK")).min_size(size);
            let response = ui.add_enabled(result.is_some(), button);
            dialogs::default_focus(ui, &response, ID);
            response.clicked()
        });
        result.filter(|_| ok.inner || enter)
    }

    /// `enter`: Enter was pressed in one of the fields.
    fn fields(&mut self, ui: &mut Ui, enter: &mut bool) {
        let f = &mut self.filters;
        date_row(ui, tr("Since"), &mut f.since, &mut self.since, enter);
        date_row(ui, tr("Until"), &mut f.until, &mut self.until, enter);
        text_row(ui, tr("Author"), &mut f.author, true, enter);
        text_row(ui, tr("Committer"), &mut f.committer, true, enter);
        text_row(ui, tr("Message"), &mut f.message, true, enter);
        text_row(ui, tr("Diff contains"), &mut f.diff_content, true, enter)
            .on_hover_text(tr("SLOW"));
        let searched = f.author.on || f.committer.on || f.message.on || f.diff_content.on;
        ui.add_enabled(
            searched,
            egui::Checkbox::new(&mut f.ignore_case, tr("Ignore case")),
        );
        let limited = f.limit_on;
        row(
            ui,
            |ui| {
                ui.checkbox(&mut f.limit_on, tr("Limit"));
                f.limit_on
            },
            |ui, on, width| {
                // Checking fills in GE's default; unchecking forgets the number.
                if on != limited {
                    self.limit = if on { LIMIT.to_string() } else { String::new() };
                }
                field(ui, tr("Limit"), &mut self.limit, on, width, enter)
            },
        );
        text_row(ui, tr("Path filter"), &mut f.path, true, enter);
        let branches = !f.current_branch_only && !f.reflog;
        text_row(ui, tr("Branches"), &mut f.branches, branches, enter);
        let current =
            egui::Checkbox::new(&mut f.current_branch_only, tr("Show current branch only"));
        ui.add_enabled(!f.reflog, current);
        ui.checkbox(&mut f.reflog, tr("Show reflog"));
        ui.checkbox(&mut f.first_parent, tr("Show only first parent"));
        ui.checkbox(&mut f.hide_merge_commits, tr("Hide merge commits"));
        ui.checkbox(&mut f.simplify_by_decoration, tr("Simplify by decoration"));
        ui.checkbox(&mut f.full_history, tr("Full history"));
        let simplify = egui::Checkbox::new(&mut f.simplify_merges, tr("Simplify merges"));
        ui.add_enabled(f.full_history, simplify);
    }
}

/// A check box in its column and what belongs to it: `add` is told whether the box is checked
/// and how wide it may be.
fn row<T>(
    ui: &mut Ui,
    check: impl FnOnce(&mut Ui) -> bool,
    add: impl FnOnce(&mut Ui, bool, f32) -> T,
) -> T {
    ui.horizontal(|ui| {
        let size = vec2(LABEL, metrics::TEXT_BOX_HEIGHT);
        let layout = Layout::left_to_right(Align::Center);
        let on = ui
            .allocate_ui_with_layout(size, layout, |ui| {
                ui.set_min_width(LABEL);
                check(ui)
            })
            .inner;
        let width = ui.available_width();
        add(ui, on, width)
    })
    .inner
}

/// The text field of a row, named after its check box.
fn field(
    ui: &mut Ui,
    name: &'static str,
    text: &mut String,
    enabled: bool,
    width: f32,
    enter: &mut bool,
) -> egui::Response {
    let id = Id::unique((ID, name));
    let edit = widgets::text_box(text).id(id);
    let size = vec2(width, metrics::TEXT_BOX_HEIGHT);
    let response = ui
        .add_enabled_ui(enabled, |ui| ui.add_sized(size, edit))
        .inner;
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label(name));
    *enter |= response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    response
}

fn text_row(
    ui: &mut Ui,
    name: &'static str,
    filter: &mut TextFilter,
    enabled: bool,
    enter: &mut bool,
) -> egui::Response {
    let TextFilter { on, text } = filter;
    let response = row(
        ui,
        |ui| {
            ui.add_enabled(enabled, egui::Checkbox::new(on, name));
            *on
        },
        |ui, on, width| field(ui, name, text, on && enabled, width, enter),
    );
    if enabled {
        response
    } else {
        response.on_disabled_hover_text(tr(
            "Not with \"Show current branch only\" or \"Show reflog\"",
        ))
    }
}

fn date_row(
    ui: &mut Ui,
    name: &'static str,
    date: &mut DateFilter,
    text: &mut String,
    enter: &mut bool,
) {
    let on = &mut date.on;
    row(
        ui,
        |ui| {
            ui.checkbox(on, name);
            *on
        },
        |ui, on, width| field(ui, name, text, on, width, enter),
    );
}
