//! The "Push multiple branches" page of the push dialog (`FormPush`'s grid): a row per local
//! branch and per branch only the remote has, and what to do with each.
//!
//! The rows are made from what the remote says it has (GE takes the remote-tracking branches
//! unless it is configured to ask). That also is what "Force" and "Delete" hold the remote to:
//! neither changes a branch that moved since the rows were read.

use gitext_i18n::{tr, trf};
use std::collections::{HashMap, HashSet};

use egui::{
    Align, EventFilter, Id, Key, Layout, Modifiers, Popup, Rect, Response, Role, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use gitext_git::{BranchPush, ObjectId, RemoteHead};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::widgets;

use crate::branch_dialogs::error_line;
use crate::remote_dialogs::remote_branch_refusal;
use crate::remote_ops::RemoteData;
use crate::repo::Tracking;
use crate::ui_chrome::{menu_item, popup_style};

/// The columns of fixed width: "Ahead/Behind", "Push", "Force" and "Delete Remote Branch".
const AHEAD: f32 = 58.0;
const PUSH: f32 = 44.0;
const FORCE: f32 = 44.0;
const DELETE: f32 = 92.0;
const GAP: f32 = 4.0;
const HEADER: f32 = 34.0;
const ROW: f32 = metrics::TEXT_BOX_HEIGHT;

/// A local branch of a row.
#[derive(Clone, Debug)]
struct Local {
    name: String,
    target: ObjectId,
    /// The branch on the destination that it tracks.
    tracked: Option<String>,
    /// Where the tracking branch stood, and how far apart the two were then.
    counts: Option<(ObjectId, (u32, u32))>,
}

#[derive(Clone, Debug)]
struct Row {
    /// `None`: only the remote has the branch.
    local: Option<Local>,
    /// "Remote Branch" as typed; empty means the local name.
    to: String,
    push: bool,
    force: bool,
    delete: bool,
}

impl Row {
    fn destination(&self) -> &str {
        match (&self.local, self.to.trim()) {
            (Some(local), "") => &local.name,
            (_, to) => to,
        }
    }

    /// What names the row.
    fn name(&self) -> &str {
        self.local.as_ref().map_or(&self.to, |l| &l.name)
    }

    fn chosen(&self) -> bool {
        self.push || self.force || self.delete
    }
}

/// The rows, and the branches of the destination they were made from.
#[derive(Clone, Debug)]
pub(crate) struct Listing {
    rows: Vec<Row>,
    heads: HashMap<String, ObjectId>,
}

impl Listing {
    /// `FormPush.LoadMultiBranchViewData`. `remote` is `None` for a URL, which no branch
    /// tracks.
    pub(crate) fn new(data: &RemoteData, remote: Option<&str>, heads: Vec<RemoteHead>) -> Self {
        let tracking: HashMap<&str, ObjectId> = data
            .branches
            .iter()
            .filter(|b| b.is_remote)
            .map(|b| (b.name.as_str(), b.target))
            .collect();
        let mut rows: Vec<Row> = data
            .locals()
            .map(|b| {
                let here = remote.filter(|remote| {
                    data.config(&format!("branch.{}.remote", b.name)) == Some(*remote)
                });
                let tracked = here.and_then(|_| {
                    let merge = data.config(&format!("branch.{}.merge", b.name))?;
                    Some(
                        merge
                            .strip_prefix("refs/heads/")
                            .unwrap_or(merge)
                            .to_owned(),
                    )
                });
                let counts = here.zip(tracked.as_deref()).and_then(|(remote, tracked)| {
                    let upstream = format!("{remote}/{tracked}");
                    if b.upstream.as_deref() != Some(upstream.as_str()) {
                        return None;
                    }
                    Some((*tracking.get(upstream.as_str())?, b.ahead_behind?))
                });
                Row {
                    to: tracked.clone().unwrap_or_default(),
                    local: Some(Local {
                        name: b.name.clone(),
                        target: b.target,
                        tracked,
                        counts,
                    }),
                    push: false,
                    force: false,
                    delete: false,
                }
            })
            .collect();
        // Offer to delete the branches that no local one is named after.
        let locals: HashSet<&str> = data.locals().map(|b| b.name.as_str()).collect();
        rows.extend(
            heads
                .iter()
                .filter(|h| !locals.contains(h.name.as_str()))
                .map(|h| Row {
                    local: None,
                    to: h.name.clone(),
                    push: false,
                    force: false,
                    delete: false,
                }),
        );
        Self {
            rows,
            heads: heads.into_iter().map(|h| (h.name, h.id)).collect(),
        }
    }

    /// The "Ahead/Behind" cell: the counts where they still hold, else `=` or `<>`, nothing for
    /// a branch that is new there.
    fn ahead(&self, row: &Row) -> String {
        let Some(local) = &row.local else {
            return String::new();
        };
        let to = row.destination();
        let tracked = local.tracked.as_deref() == Some(to);
        match self.heads.get(to) {
            None if tracked => "✖".to_owned(),
            None => String::new(),
            Some(&theirs) => match local.counts {
                Some((at, counts)) if tracked && at == theirs => Tracking {
                    branch: String::new(),
                    upstream: String::new(),
                    ahead_behind: Some(counts),
                }
                .display(false),
                _ if theirs == local.target => "=".to_owned(),
                _ => "<>".to_owned(),
            },
        }
    }

    /// What the checked boxes ask for, or why that cannot be asked.
    fn pushes(&self) -> Result<Vec<BranchPush>, String> {
        let mut seen = HashSet::new();
        let mut pushes = Vec::new();
        for row in self.rows.iter().filter(|r| r.chosen()) {
            let to = row.destination();
            if !seen.insert(to) {
                return Err(trf("Two rows push to the remote branch \"{0}\".", &[&to]));
            }
            if !row.delete
                && let Some(why) = remote_branch_refusal(to)
            {
                return Err(why);
            }
            let to = to.to_owned();
            let expected = self.heads.get(&to).copied();
            pushes.push(match (&row.local, row.delete, expected) {
                (_, true, Some(expected)) => BranchPush::Delete {
                    branch: to,
                    expected,
                },
                (Some(local), false, _) if row.force => BranchPush::Overwrite {
                    from: local.name.clone(),
                    to,
                    expected,
                },
                (Some(local), false, _) => BranchPush::Update {
                    from: local.name.clone(),
                    to,
                },
                // The boxes for these are disabled.
                _ => continue,
            });
        }
        Ok(pushes)
    }
}

#[derive(Default)]
enum State {
    /// There is no remote or URL to ask.
    #[default]
    Nowhere,
    /// To be read once nothing is in the way.
    Wanted,
    Reading,
    Cancelled,
    Failed(String),
    Listed(Listing),
}

/// The page: the destination it is for and what is known of it.
#[derive(Default)]
pub(crate) struct MultiPush {
    of: String,
    state: State,
}

impl MultiPush {
    /// The remote or URL that is chosen now; another one is read anew.
    pub(crate) fn set_destination(&mut self, destination: &str) {
        if self.of != destination {
            self.of = destination.to_owned();
            self.state = if destination.is_empty() {
                State::Nowhere
            } else {
                State::Wanted
            };
        }
    }

    /// The destination to be read, and whether reading it has yet to start.
    pub(crate) fn wanted(&self) -> Option<(String, bool)> {
        match self.state {
            State::Wanted => Some((self.of.clone(), true)),
            State::Reading => Some((self.of.clone(), false)),
            _ => None,
        }
    }

    pub(crate) fn started(&mut self) {
        self.state = State::Reading;
    }

    /// The reading of `destination` ended. Late answers for another one are dropped.
    pub(crate) fn read(&mut self, destination: &str, listing: Result<Listing, String>) {
        if self.of == destination && matches!(self.state, State::Wanted | State::Reading) {
            self.state = match listing {
                Ok(listing) => State::Listed(listing),
                Err(e) => State::Failed(e),
            };
        }
    }

    /// The remote has changed since the rows were read.
    pub(crate) fn stale(&mut self) {
        if matches!(self.state, State::Listed(_)) {
            self.state = State::Wanted;
        }
    }

    pub(crate) fn is_reading(&self) -> bool {
        matches!(self.state, State::Reading)
    }

    /// What is to be pushed to `destination`; empty if nothing is chosen or its rows are not
    /// shown.
    pub(crate) fn pushes(&self, destination: &str) -> Result<Vec<BranchPush>, String> {
        match &self.state {
            State::Listed(listing) if self.of == destination => listing.pushes(),
            _ => Ok(Vec::new()),
        }
    }

    /// Draw the page; its list is `height` high.
    pub(crate) fn show(&mut self, ui: &mut Ui, height: f32) {
        let size = vec2(
            ui.available_width(),
            HEADER + ui.spacing().item_spacing.y + height,
        );
        let layout = Layout::top_down(Align::Min);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.set_min_size(size);
            match &mut self.state {
                State::Listed(listing) => show_rows(ui, listing, height),
                State::Nowhere => {
                    ui.label(tr("Choose a remote to see its branches."));
                }
                State::Wanted | State::Reading => {
                    ui.label(trf(
                        "Reading the branches of {0}…",
                        &[&gitext_git::redact_passwords(&self.of)],
                    ));
                    if ui.button(tr("Cancel")).clicked() {
                        self.state = State::Cancelled;
                    }
                }
                State::Cancelled => {
                    ui.label(tr("The branches of the remote were not read."));
                    if ui.button(tr("Read again")).clicked() {
                        self.state = State::Wanted;
                    }
                }
                State::Failed(error) => {
                    let area = ScrollArea::vertical().max_height(height);
                    widgets::scroll_area(ui, area, |ui| error_line(ui, error));
                    if ui.button(tr("Read again")).clicked() {
                        self.state = State::Wanted;
                    }
                }
            }
        });
    }
}

/// The widths of "Push" and "Force": a longer word of a translation widens its column.
fn box_columns(ui: &Ui) -> (f32, f32) {
    let fitting = |title: &str, least: f32| {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let galley = ui
            .painter()
            .layout_no_wrap(title.to_owned(), font, palette().text);
        (galley.size().x + 10.0).max(least)
    };
    (fitting(tr("Push"), PUSH), fitting(tr("Force"), FORCE))
}

/// The cells of a row from the left, in `row`: two names that share what the others leave.
fn cells(row: Rect, (push, force): (f32, f32)) -> [Rect; 6] {
    let fixed = AHEAD + push + force + DELETE + 5.0 * GAP;
    let name = ((row.width() - fixed) / 2.0).max(40.0);
    let mut x = row.left();
    [name, name, AHEAD, push, force, DELETE].map(|width| {
        let cell = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
        x += width + GAP;
        cell
    })
}

fn child(ui: &mut Ui, rect: Rect, id: impl egui::AsIdSalt) -> Ui {
    let builder = UiBuilder::new()
        .id_salt(id)
        .max_rect(rect)
        .layout(Layout::left_to_right(Align::Center));
    ui.new_child(builder)
}

/// The column titles; returns what the menu of "Push" was asked for.
fn header(ui: &mut Ui, width: f32) -> Option<Selection> {
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEADER), Sense::hover());
    let stroke = Stroke::new(1.0, palette().control_border);
    let cells = cells(rect, box_columns(ui));
    let titles = [
        tr("Local Branch"),
        tr("Remote Branch"),
        &tr("Ahead/Behind").replacen('/', "/\n", 1),
        "",
        tr("Force"),
        &two_lines(tr("Delete Remote Branch")),
    ];
    for (column, (cell, title)) in cells.into_iter().zip(titles).enumerate() {
        ui.painter().rect_stroke(
            cell.expand2(vec2(GAP / 2.0, 0.0)),
            0.0,
            stroke,
            StrokeKind::Inside,
        );
        if !title.is_empty() {
            let mut cell = child(ui, cell, ("push_header", column));
            // Not truncated, which would leave the first line only.
            cell.add(egui::Label::new(title).wrap_mode(egui::TextWrapMode::Extend));
        }
    }
    let mut picked = None;
    let mut cell = child(ui, cells[3], "push_header_menu");
    let text = egui::Button::new(tr("Push")).wrap_mode(egui::TextWrapMode::Extend);
    let button = cell.add_sized(vec2(cells[3].width(), ROW), text);
    // Not "Push", which the dialog's button is.
    let enabled = cell.is_enabled();
    button
        .widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Select branches to push")));
    let button = button.on_hover_text(tr("Select or unselect all branches"));
    Popup::menu(&button).style(popup_style).show(|ui| {
        for (selection, text) in [
            (Selection::None, tr("Unselect all")),
            (Selection::Tracked, tr("Select tracked")),
            (Selection::All, tr("Select all")),
        ] {
            if menu_item(ui, None, text, None, true).clicked() {
                picked = Some(selection);
                ui.close();
            }
        }
    });
    if button.secondary_clicked() {
        Popup::open_id(&cell.ctx().clone(), Popup::default_response_id(&button));
    }
    picked
}

#[derive(Clone, Copy)]
enum Selection {
    None,
    Tracked,
    All,
}

impl Listing {
    /// `SetBranchesPushCheckboxesState`: rows without a local branch cannot push.
    fn select(&mut self, selection: Selection) {
        for row in &mut self.rows {
            if row.local.is_none() {
                continue;
            }
            row.push = match selection {
                Selection::None => false,
                Selection::Tracked => !row.to.is_empty(),
                Selection::All => true,
            };
            if row.push {
                row.force = false;
                row.delete = false;
            }
        }
    }
}

/// The widgets of a row the arrow keys move between: "Remote Branch" and the three boxes.
type Focusable = [Option<(Id, Rect)>; 4];

fn show_rows(ui: &mut Ui, listing: &mut Listing, height: f32) {
    let width = ui.available_width() - ui.spacing().scroll.allocated_width();
    if let Some(selection) = header(ui, width) {
        listing.select(selection);
    }
    if listing.rows.is_empty() {
        ui.label(tr("There are no branches to push or delete."));
        return;
    }
    let mut focusable: Vec<Focusable> = Vec::new();
    let area = ScrollArea::vertical()
        .id_salt("push_multiple_rows")
        .max_height(height)
        .auto_shrink([false, false]);
    widgets::scroll_area(ui, area, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for at in 0..listing.rows.len() {
            let ahead = listing.ahead(&listing.rows[at]);
            let row = &mut listing.rows[at];
            let exists = listing.heads.contains_key(row.destination());
            row.delete &= exists;
            let (rect, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
            let line = Stroke::new(1.0, palette().control_border);
            ui.painter()
                .hline(rect.x_range(), rect.bottom() + 0.5, line);
            let cells = cells(rect, box_columns(ui));
            let mut ids: Focusable = [None; 4];
            let name = row.name().to_owned();

            if let Some(local) = &row.local {
                let mut cell = child(ui, cells[0], (at, "local"));
                cell.add(egui::Label::new(&local.name).truncate());
                let mut cell = child(ui, cells[1], (at, "to"));
                let edit = widgets::text_box(&mut row.to)
                    .id(Id::unique(("push_multiple_to", at)))
                    .hint_text(local.name.clone())
                    .desired_width(f32::INFINITY);
                let field = cell.add_sized(cells[1].size(), edit);
                let label = trf("Remote branch of {0}", &[&name]);
                cell.ctx()
                    .accesskit_node_builder(field.id, |node| node.set_label(label));
                keep_in_view(&field);
                ids[0] = Some((field.id, field.rect));
            } else {
                let mut cell = child(ui, cells[1], (at, "to"));
                cell.add(egui::Label::new(&row.to).truncate());
            }
            let mut cell = child(ui, cells[2], (at, "ahead"));
            cell.add(egui::Label::new(ahead).truncate());

            let has_local = row.local.is_some();
            let boxes = [
                (3, has_local, tr("Push")),
                (4, has_local, tr("Force")),
                (5, exists, tr("Delete")),
            ];
            for (column, enabled, verb) in boxes {
                let value = match column {
                    3 => &mut row.push,
                    4 => &mut row.force,
                    _ => &mut row.delete,
                };
                let mut cell = child(ui, cells[column], (at, column));
                if !enabled {
                    cell.disable();
                }
                cell.add_space((cells[column].width() / 2.0 - 8.0).max(0.0));
                let response = cell.add(egui::Checkbox::without_text(value));
                let (label, on) = (format!("{verb} {name}"), *value);
                response.widget_info(|| {
                    WidgetInfo::selected(Role::CheckBox, enabled, on, label.clone())
                });
                keep_in_view(&response);
                if enabled {
                    ids[column - 2] = Some((response.id, response.rect));
                }
                // The three exclude one another.
                if response.changed() && on {
                    row.push = column == 3;
                    row.force = column == 4;
                    row.delete = column == 5;
                }
            }
            focusable.push(ids);
        }
        move_focus(ui, &focusable);
    });
}

fn keep_in_view(response: &Response) {
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// Up and down go to the same column of the next row that has it, left and right between the
/// boxes of a row (in "Remote Branch" they move the cursor).
fn move_focus(ui: &mut Ui, rows: &[Focusable]) {
    let ctx = ui.ctx().clone();
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let Some((row, column)) = rows.iter().enumerate().find_map(|(row, ids)| {
        let column = ids
            .iter()
            .position(|w| w.is_some_and(|(id, _)| id == focused))?;
        Some((row, column))
    }) else {
        return;
    };
    let filter = EventFilter {
        vertical_arrows: true,
        horizontal_arrows: true,
        ..Default::default()
    };
    ctx.memory_mut(|m| m.set_focus_lock_filter(focused, filter));
    let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    let in_column = |r: &Focusable| r[column];
    let mut next = None;
    if pressed(Key::ArrowUp) {
        next = rows[..row].iter().rev().find_map(in_column);
    } else if pressed(Key::ArrowDown) {
        next = rows[row + 1..].iter().find_map(in_column);
    } else if column > 0 {
        let ids = &rows[row];
        if pressed(Key::ArrowLeft) {
            next = ids[1..column].iter().rev().find_map(|&w| w);
        } else if pressed(Key::ArrowRight) {
            next = ids[column + 1..].iter().find_map(|&w| w);
        }
    }
    if let Some((next, rect)) = next {
        ctx.memory_mut(|m| m.request_focus(next));
        ui.scroll_to_rect(rect, None);
        ctx.request_repaint();
    }
}

/// `text` with its last space made a line break, for a narrow column.
fn two_lines(text: &str) -> String {
    match text.rsplit_once(' ') {
        Some((head, tail)) => format!("{head}\n{tail}"),
        None => text.to_owned(),
    }
}
