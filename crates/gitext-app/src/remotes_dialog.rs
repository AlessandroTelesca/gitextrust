//! "Remote repositories" (GE's `FormRemotes`, both tabs): what it shows and what is typed into
//! it. [`crate::remotes_ops`] reads and writes the repository.
//!
//! Unlike GE, "Default pull behaviour" is saved by its button only, and leaving unsaved edits
//! (another remote or branch, closing) is asked about first.

use egui::{
    Context, Key, Rect, Response, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    pos2, vec2,
};
use gitext_git::{BranchUpstream, RemoteConfig};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{combo_box, group, labeled};
use crate::dialogs::{self, FolderBrowser};

const WIDTH: f32 = 760.0;
const LIST_WIDTH: f32 = 220.0;
const LIST_HEIGHT: f32 = 190.0;
const LABEL_WIDTH: f32 = 80.0;
const BROWSE_WIDTH: f32 = 80.0;
const FOLDERS_HEIGHT: f32 = 120.0;
const ROW_HEIGHT: f32 = 20.0;

/// What the dialog shows of the repository.
#[derive(Default)]
pub(crate) struct RemotesData {
    pub(crate) remotes: Vec<RemoteConfig>,
    pub(crate) branches: Vec<BranchUpstream>,
    /// Remote-tracking branches, `origin/main`.
    pub(crate) remote_branches: Vec<String>,
}

/// The fields of one remote.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Fields {
    pub(crate) name: String,
    pub(crate) url: String,
    /// "Separate Push Url".
    pub(crate) separate: bool,
    pub(crate) push_url: String,
}

impl Fields {
    fn of(remote: &RemoteConfig) -> Self {
        Self {
            name: remote.name.clone(),
            url: remote.url.clone(),
            separate: remote.push_url.is_some(),
            push_url: remote.push_url.clone().unwrap_or_default(),
        }
    }

    /// The push URL to configure; `None` if pushes go to the fetch URL.
    pub(crate) fn push(&self) -> Option<&str> {
        let push = self.push_url.trim();
        (self.separate && !push.is_empty() && push != self.url.trim()).then_some(push)
    }
}

/// What the dialog asks of its owner.
pub(crate) enum RemotesRequest {
    Save {
        /// The remote that is edited and its fields as they were; `None`: a new one.
        original: Option<Fields>,
        fields: Fields,
    },
    Delete {
        name: String,
        disabled: bool,
    },
    SetEnabled {
        name: String,
        enabled: bool,
    },
    /// What `branch` pulls from: only what was changed, empty to unset.
    Upstream {
        branch: String,
        remote: Option<String>,
        merge: Option<String>,
    },
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Remotes,
    Pull,
}

/// A remote of the list: its name and whether it is disabled.
type Choice = (String, bool);

/// What to do once unsaved edits are given up.
enum Next {
    Select(Option<Choice>),
    Branch(String),
    Toggle(Choice),
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Browsing {
    Url,
    PushUrl,
}

/// The local branch being edited on the second tab.
#[derive(Default)]
struct Upstream {
    branch: String,
    remote: String,
    merge: String,
    /// `remote` and `merge` as configured.
    was: (String, String),
}

impl Upstream {
    fn of(branch: &BranchUpstream) -> Self {
        let remote = branch.remote.clone().unwrap_or_default();
        let merge = branch.merge.clone().unwrap_or_default();
        Self {
            branch: branch.branch.clone(),
            was: (remote.clone(), merge.clone()),
            remote,
            merge,
        }
    }

    fn dirty(&self) -> bool {
        (&self.remote, &self.merge) != (&self.was.0, &self.was.1)
    }
}

pub(crate) struct RemotesDialog {
    data: Option<RemotesData>,
    tab: Tab,
    /// The remote of the fields; `None`: a new one.
    selected: Option<Choice>,
    fields: Fields,
    original: Fields,
    upstream: Upstream,
    discard: Option<Next>,
    delete: Option<Choice>,
    browsing: Option<Browsing>,
    folders: FolderBrowser,
    /// The remote to show first.
    preselect: Option<String>,
    /// The name field has yet to take the keyboard.
    focus: bool,
}

impl RemotesDialog {
    pub(crate) fn new(preselect: Option<String>) -> Self {
        Self {
            data: None,
            tab: Tab::Remotes,
            selected: None,
            fields: Fields::default(),
            original: Fields::default(),
            upstream: Upstream::default(),
            discard: None,
            delete: None,
            browsing: None,
            folders: FolderBrowser::default(),
            preselect,
            focus: true,
        }
    }

    fn dirty(&self) -> bool {
        self.fields != self.original
    }

    /// Take what was read. `select`: the remote an action left to be shown. `saved`: what was
    /// typed on the second tab is configured now.
    pub(crate) fn set_data(&mut self, data: RemotesData, select: Option<String>, saved: bool) {
        if saved {
            self.upstream.was = (self.upstream.remote.clone(), self.upstream.merge.clone());
        }
        let first = self.data.is_none();
        let find = |name: &str| data.remotes.iter().find(|r| r.name == name);
        let shown = match select {
            Some(name) => find(&name),
            None if first => self
                .preselect
                .take()
                .and_then(|name| find(&name))
                .or_else(|| data.remotes.iter().find(|r| !r.disabled))
                .or_else(|| data.remotes.first()),
            None => {
                let at = self.selected.as_ref().and_then(|(name, disabled)| {
                    let mut same = data.remotes.iter().filter(|r| &r.name == name);
                    same.find(|r| r.disabled == *disabled)
                });
                if self.dirty() {
                    // What was typed stays; a remote that is gone makes it a new one.
                    if at.is_none() {
                        self.selected = None;
                    }
                    self.data = Some(data);
                    self.sync_upstream();
                    return;
                }
                // The one that was shown is gone: show another.
                let another = || data.remotes.iter().find(|r| !r.disabled);
                at.or_else(|| self.selected.as_ref().and_then(|_| another()))
            }
        };
        self.selected = shown.map(|r| (r.name.clone(), r.disabled));
        self.original = shown.map(Fields::of).unwrap_or_default();
        self.fields = self.original.clone();
        self.data = Some(data);
        self.sync_upstream();
    }

    /// Show the branch that was shown, keeping edits that are not saved.
    fn sync_upstream(&mut self) {
        let Some(data) = &self.data else { return };
        let found = data
            .branches
            .iter()
            .find(|b| b.branch == self.upstream.branch);
        match found.map(Upstream::of) {
            Some(now) if self.upstream.dirty() => self.upstream.was = now.was,
            Some(now) => self.upstream = now,
            None => {
                self.upstream = data.branches.first().map(Upstream::of).unwrap_or_default();
            }
        }
    }

    fn proceed(&mut self, next: Next) -> Option<RemotesRequest> {
        match next {
            Next::Select(choice) => {
                let fields = choice.as_ref().and_then(|(name, disabled)| {
                    let remotes = &self.data.as_ref()?.remotes;
                    let remote = remotes
                        .iter()
                        .find(|r| &r.name == name && r.disabled == *disabled)?;
                    Some(Fields::of(remote))
                });
                // After "New remote" its name is what to type.
                self.focus = choice.is_none();
                self.selected = choice;
                self.original = fields.unwrap_or_default();
                self.fields = self.original.clone();
                self.browsing = None;
                None
            }
            Next::Branch(name) => {
                let branches = &self.data.as_ref()?.branches;
                self.upstream = branches
                    .iter()
                    .find(|b| b.branch == name)
                    .map(Upstream::of)?;
                None
            }
            Next::Toggle((name, disabled)) => {
                self.fields = self.original.clone();
                Some(RemotesRequest::SetEnabled {
                    name,
                    enabled: disabled,
                })
            }
            Next::Close => Some(RemotesRequest::Close),
        }
    }

    /// Do `next`, after asking if it would throw edits away.
    fn leave(&mut self, dirty: bool, next: Next) -> Option<RemotesRequest> {
        if dirty {
            self.discard = Some(next);
            None
        } else {
            self.proceed(next)
        }
    }

    /// Draw the dialog and its questions. `busy`: a command runs. A `covered` dialog takes no
    /// input.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        busy: bool,
        covered: bool,
    ) -> Option<RemotesRequest> {
        let mut request = None;
        let mut next = None;
        let asking = self.discard.is_some() || self.delete.is_some();
        // The tabs differ in height.
        let settled = self.data.is_some();
        let (id, title) = ("remotes_dialog", "Remote repositories");
        let ((), close) = dialogs::steady_dialog(ctx, id, title, WIDTH, settled, |ui| {
            if covered || asking || busy {
                ui.disable();
            }
            let tabs = [
                (Tab::Remotes, "Remote repositories"),
                (Tab::Pull, "Default pull behavior (fetch & merge)"),
            ];
            tab_bar(ui, &tabs, &mut self.tab, busy || self.data.is_none());
            ui.add_space(6.0);
            if self.data.is_none() {
                ui.label("Reading…");
                return;
            }
            // Enter is the default button, unless a focused widget takes it itself.
            let enter = dialogs::nothing_focused(ui) && ui.input(|i| i.key_pressed(Key::Enter));
            match self.tab {
                Tab::Remotes => self.remotes_tab(ui, enter, &mut request, &mut next),
                Tab::Pull => self.pull_tab(ui, enter, &mut request, &mut next),
            }
        });
        if let Some(next) = next {
            let dirty = match next {
                Next::Branch(_) => self.upstream.dirty(),
                _ => self.dirty(),
            };
            request = request.or(self.leave(dirty, next));
        }
        if close && !busy && !covered && !asking {
            let dirty = self.dirty() || self.upstream.dirty();
            request = self.leave(dirty, Next::Close);
        }
        if !covered {
            request = request.or(self.questions(ctx));
        }
        request
    }

    fn questions(&mut self, ctx: &Context) -> Option<RemotesRequest> {
        if self.discard.is_some() {
            let answer = dialogs::choose(
                ctx,
                "Unsaved changes",
                "The changes have not been saved. Discard them?",
                Icon::Warning,
                None,
                &[("Discard changes", true), ("Cancel", true)],
                1,
            )?;
            ctx.request_repaint();
            let next = self.discard.take()?;
            if answer != Some(0) {
                return None;
            }
            match next {
                Next::Branch(_) => self.upstream.remote.clone_from(&self.upstream.was.0),
                _ => self.fields = self.original.clone(),
            }
            return self.proceed(next);
        }
        let (name, disabled) = self.delete.as_ref()?;
        let text = format!(
            "Are you sure you want to delete the remote \"{name}\"?\n\nIts remote-tracking \
             branches are removed too, and the local branches that pull from it will have no \
             upstream any more."
        );
        let (name, disabled) = (name.clone(), *disabled);
        let answer = dialogs::choose(
            ctx,
            "Delete",
            &text,
            Icon::Warning,
            None,
            &[("Delete", true), ("Cancel", true)],
            1,
        )?;
        ctx.request_repaint();
        self.delete = None;
        (answer == Some(0)).then_some(RemotesRequest::Delete { name, disabled })
    }

    fn remotes_tab(
        &mut self,
        ui: &mut Ui,
        enter: bool,
        request: &mut Option<RemotesRequest>,
        next: &mut Option<Next>,
    ) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(LIST_WIDTH);
                self.remote_list(ui, next);
                ui.horizontal_wrapped(|ui| {
                    if button(ui, Icon::Remotes, "New remote", true) {
                        *next = Some(Next::Select(None));
                    }
                    let chosen = self.selected.clone();
                    if button(ui, Icon::BranchDelete, "Delete", chosen.is_some()) {
                        self.delete = chosen.clone();
                    }
                    let disabled = chosen.as_ref().is_some_and(|c| c.1);
                    let text = if disabled { "Activate" } else { "Deactivate" };
                    let hover = if disabled {
                        "Activate the selected remote"
                    } else {
                        "Deactivate the selected remote.\nInactive remote is completely invisible \
                         to git."
                    };
                    let toggle = ui
                        .add_enabled(chosen.is_some(), egui::Button::new(text))
                        .on_hover_text(hover);
                    if toggle.clicked()
                        && let Some(chosen) = chosen
                    {
                        *next = Some(Next::Toggle(chosen));
                    }
                });
            });
            ui.vertical(|ui| self.details(ui, enter, request));
        });
    }

    fn remote_list(&mut self, ui: &mut Ui, next: &mut Option<Next>) {
        let Some(data) = &self.data else { return };
        list_frame(ui, "remote_list", LIST_HEIGHT, |ui| {
            for disabled in [false, true] {
                let mut remotes = data
                    .remotes
                    .iter()
                    .filter(|r| r.disabled == disabled)
                    .peekable();
                if remotes.peek().is_some() {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        // Level with the names below.
                        ui.add_space(4.0);
                        ui.strong(if disabled { "Inactive" } else { "Active" });
                    });
                    ui.add_space(2.0);
                }
                for remote in remotes {
                    let selected = self
                        .selected
                        .as_ref()
                        .is_some_and(|c| c.0 == remote.name && c.1 == disabled);
                    let columns = [(remote.name.as_str(), 0.0)];
                    if list_row(ui, selected, &remote.name, &columns, disabled).clicked()
                        && !selected
                    {
                        *next = Some(Next::Select(Some((remote.name.clone(), disabled))));
                    }
                }
            }
        });
    }

    fn details(&mut self, ui: &mut Ui, mut enter: bool, request: &mut Option<RemotesRequest>) {
        let disabled = self.selected.as_ref().is_some_and(|c| c.1);
        let title = if self.selected.is_some() {
            "Edit Remote Details"
        } else {
            "Create New Remote"
        };
        group(ui, title, |ui| {
            // GE cannot edit an inactive remote either.
            ui.add_enabled_ui(!disabled, |ui| {
                labeled(ui, "Name", LABEL_WIDTH, |ui, label| {
                    let width = ui.available_width();
                    let field = ui
                        .add_sized(
                            vec2(width, metrics::TEXT_BOX_HEIGHT),
                            widgets::text_box(&mut self.fields.name)
                                .id(egui::Id::unique("remote_name")),
                        )
                        .labelled_by(label);
                    if self.focus && !ui.is_sizing_pass() && ui.is_enabled() {
                        field.request_focus();
                        self.focus = false;
                    }
                    enter |= entered(ui, &field);
                });
                let caption = if self.fields.separate {
                    "Fetch Url"
                } else {
                    "Url"
                };
                enter |= self.url_row(ui, caption, Browsing::Url);
                ui.checkbox(&mut self.fields.separate, "Separate Push Url");
                if self.fields.separate {
                    enter |= self.url_row(ui, "Push Url", Browsing::PushUrl);
                }
                ui.add_space(6.0);
                let named = !self.fields.name.trim().is_empty();
                if button(ui, Icon::Remotes, "Save changes", named) || (enter && named) {
                    *request = Some(RemotesRequest::Save {
                        original: self.selected.is_some().then(|| self.original.clone()),
                        fields: self.fields.clone(),
                    });
                }
            });
            if disabled {
                ui.label("Activate the remote to edit it.");
            }
        });
    }

    /// A URL field with its folder browser. `true` if Enter was pressed in the field.
    fn url_row(&mut self, ui: &mut Ui, caption: &str, which: Browsing) -> bool {
        let value = match which {
            Browsing::Url => &mut self.fields.url,
            Browsing::PushUrl => &mut self.fields.push_url,
        };
        let (enter, browse) = labeled(ui, caption, LABEL_WIDTH, |ui, label| {
            let width = ui.available_width() - BROWSE_WIDTH - ui.spacing().item_spacing.x;
            let id = match which {
                Browsing::Url => "remote_url",
                Browsing::PushUrl => "remote_push_url",
            };
            let field = ui
                .add_sized(
                    vec2(width, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(value).id(egui::Id::unique(id)),
                )
                .labelled_by(label);
            let enter = entered(ui, &field);
            let size = vec2(BROWSE_WIDTH, metrics::DIALOG_BUTTON_HEIGHT);
            let browse = ui.add_sized(size, egui::Button::new("Browse")).clicked();
            (enter, browse)
        });
        if browse {
            self.browsing = (self.browsing != Some(which)).then_some(which);
        }
        if self.browsing == Some(which) {
            // A URL is no place to start from.
            let start = if value.starts_with('/') {
                value.clone()
            } else {
                std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
            };
            if let Some(chosen) = self
                .folders
                .show(ui, &start, "remote_folders", FOLDERS_HEIGHT)
            {
                let trimmed = chosen.trim_end_matches('/');
                *value = if trimmed.is_empty() {
                    chosen
                } else {
                    trimmed.to_owned()
                };
            }
        }
        enter
    }

    fn pull_tab(
        &mut self,
        ui: &mut Ui,
        mut enter: bool,
        request: &mut Option<RemotesRequest>,
        next: &mut Option<Next>,
    ) {
        let Some(data) = &self.data else { return };
        if data.branches.is_empty() {
            ui.label("There is no local branch yet.");
            return;
        }
        ui.horizontal(|ui| {
            // Three of them and the gaps between must not widen the dialog.
            let width = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
            for title in [
                "Local branch name",
                "Remote repository",
                "Default merge with",
            ] {
                ui.allocate_ui(vec2(width, metrics::TEXT_BOX_HEIGHT), |ui| {
                    ui.set_min_width(width);
                    ui.strong(title);
                });
            }
        });
        list_frame(ui, "upstream_list", LIST_HEIGHT, |ui| {
            let width = ui.available_width() / 3.0;
            for branch in &data.branches {
                let selected = branch.branch == self.upstream.branch;
                let remote = branch.remote.as_deref().unwrap_or_default();
                let merge = branch.merge.as_deref().unwrap_or_default();
                let columns = [
                    (branch.branch.as_str(), 0.0),
                    (remote, width),
                    (merge, 2.0 * width),
                ];
                let label = format!("{}, {remote}, {merge}", branch.branch);
                if list_row(ui, selected, &label, &columns, false).clicked() && !selected {
                    *next = Some(Next::Branch(branch.branch.clone()));
                }
            }
        });
        ui.add_space(6.0);
        const CAPTION: f32 = 140.0;
        labeled(ui, "Local branch name", CAPTION, |ui, _| {
            ui.label(&self.upstream.branch);
        });
        let mut remotes = vec![String::new()];
        remotes.extend(
            data.remotes
                .iter()
                .filter(|r| !r.disabled)
                .map(|r| r.name.clone()),
        );
        let field = labeled(ui, "Remote repository", CAPTION, |ui, label| {
            combo_box(
                ui,
                &mut self.upstream.remote,
                "upstream_remote",
                "Remote repository list",
                label,
                320.0,
                &remotes,
            )
        });
        enter |= entered(ui, &field);
        let prefix = format!("{}/", self.upstream.remote);
        let mut merges = vec![String::new()];
        merges.extend(
            data.remote_branches
                .iter()
                .filter_map(|b| b.strip_prefix(&prefix))
                .map(str::to_owned),
        );
        let field = labeled(ui, "Default merge with", CAPTION, |ui, label| {
            combo_box(
                ui,
                &mut self.upstream.merge,
                "upstream_merge",
                "Remote branches",
                label,
                320.0,
                &merges,
            )
        });
        enter |= entered(ui, &field);
        ui.add_space(6.0);
        let dirty = self.upstream.dirty();
        if button(ui, Icon::Remotes, "Save", dirty) || (enter && dirty) {
            let (remote, merge) = (self.upstream.remote.trim(), self.upstream.merge.trim());
            *request = Some(RemotesRequest::Upstream {
                branch: self.upstream.branch.clone(),
                remote: (remote != self.upstream.was.0).then(|| remote.to_owned()),
                merge: (merge != self.upstream.was.1).then(|| merge.to_owned()),
            });
        }
    }
}

/// The headers of the pages, the one shown joined to what is below. `spinning`: something is
/// being read or written.
fn tab_bar(ui: &mut Ui, tabs: &[(Tab, &str)], current: &mut Tab, spinning: bool) {
    let p = palette();
    let stroke = Stroke::new(1.0, p.tab_border);
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut selected_slot = Rect::NOTHING;
        for &(tab, text) in tabs {
            let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font, p.text);
            let size = vec2(galley.size().x + 16.0, metrics::DIALOG_BUTTON_HEIGHT);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            if response.clicked() {
                *current = tab;
            }
            let selected = *current == tab;
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, text));
            // The other tabs sit a little lower.
            let body = if selected {
                selected_slot = rect;
                rect
            } else {
                Rect::from_min_max(rect.min + vec2(0.0, 2.0), rect.max)
            };
            let fill = if selected {
                p.tab_selected_bg
            } else if response.hovered() {
                p.button_hover_bg
            } else {
                p.tab_unselected_bg
            };
            let painter = ui.painter();
            painter.rect_filled(body, 0.0, fill);
            painter.vline(body.left() + 0.5, body.y_range(), stroke);
            painter.vline(body.right() - 0.5, body.y_range(), stroke);
            painter.hline(body.x_range(), body.top() + 0.5, stroke);
            if response.has_focus() {
                painter.rect_stroke(
                    body.shrink(2.0),
                    0.0,
                    Stroke::new(1.0, p.focus_border),
                    StrokeKind::Inside,
                );
            }
            let pos = pos2(rect.left() + 8.0, body.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, p.text);
        }
        if spinning {
            ui.add_space(6.0);
            ui.spinner();
        }
        selected_slot
    });
    let (slot, rect) = (row.inner, row.response.rect);
    let y = rect.bottom() - 0.5;
    let left = rect.left()..=slot.left();
    let right = slot.right()..=ui.max_rect().right();
    ui.painter().hline(left, y, stroke);
    ui.painter().hline(right, y, stroke);
}

/// Enter was pressed in the field `field`.
fn entered(ui: &Ui, field: &Response) -> bool {
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn button(ui: &mut Ui, icon: Icon, text: &str, enabled: bool) -> bool {
    let image = gitext_ui::icons::image(ui.ctx(), icon);
    let button = egui::Button::image_and_text(image, text)
        .min_size(vec2(0.0, metrics::DIALOG_BUTTON_HEIGHT));
    ui.add_enabled(enabled, button).clicked()
}

/// A bordered list that scrolls, `height` high.
pub(crate) fn list_frame(ui: &mut Ui, id: &'static str, height: f32, add: impl FnOnce(&mut Ui)) {
    let p = palette();
    egui::Frame::NONE
        .fill(p.input_bg)
        .stroke((1.0, p.control_border))
        .show(ui, |ui| {
            let size = vec2(ui.available_width(), height);
            ui.allocate_ui(size, |ui| {
                ui.set_min_size(size);
                widgets::scroll_area(ui, ScrollArea::vertical().id_salt(id), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    add(ui);
                });
            });
        });
}

/// One row of such a list, named `label`: texts at their offsets, each cut off at the next.
pub(crate) fn list_row(
    ui: &mut Ui,
    selected: bool,
    label: &str,
    columns: &[(&str, f32)],
    weak: bool,
) -> Response {
    let p = palette();
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::ListItem, enabled, selected, label));
    if selected {
        ui.painter().rect_filled(rect, 0.0, p.tree_selection_bg);
    }
    let color = if weak { p.button_disabled_text } else { p.text };
    let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
    for (i, (text, at)) in columns.iter().enumerate() {
        let end = columns.get(i + 1).map_or(rect.width(), |next| next.1);
        let mut clip = rect;
        clip.min.x = rect.left() + at;
        clip.max.x = rect.left() + end;
        ui.painter()
            .with_clip_rect(clip.intersect(ui.clip_rect()))
            .text(
                clip.left_center() + vec2(4.0, 0.0),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
    }
    response
}
