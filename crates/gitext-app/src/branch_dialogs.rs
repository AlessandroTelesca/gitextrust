//! The Create branch, Checkout branch, Checkout revision, Delete branch and Rename branch
//! dialogs: state and layout. The git commands are in [`crate::branch_ops`].
//!
//! Labels, sizes and defaults follow `CommandsDialogs/Form{CreateBranch,CheckoutBranch,
//! CheckoutRevision,DeleteBranch,RenameBranch}.axaml` of the C# port.

use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{
    Align, Context, EventFilter, FontId, Frame, Id, Key, Layout, Margin, Modifiers, Popup,
    PopupCloseBehavior, Rect, Response, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};
use gitext_git::{
    CheckoutTarget, GitRef, LocalChanges, ObjectId, Orphan, RefKind, RefsSnapshot,
    RemoteCheckoutNames, normalise_branch_name,
};
use gitext_i18n::{tr, tr_in, trf};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::artificial::is_artificial;
use crate::bare;
use crate::branch_ops::{BranchCommand, CheckoutRequest, Request};
use crate::dialogs::sentence;
use crate::fmt;
use crate::repo::RepoView;

/// `FormCreateBranch.axaml`: `Width="570"`.
const CREATE_WIDTH: f32 = 570.0;
/// `FormCheckoutBranch.axaml`: `Width="724"`.
const CHECKOUT_WIDTH: f32 = 724.0;
/// `FormCheckoutRevision.axaml`: `Width="481"`.
const REVISION_WIDTH: f32 = 481.0;
/// `FormDeleteBranch.axaml`: `Width="412"`.
const DELETE_WIDTH: f32 = 412.0;
/// `FormRenameBranch.axaml`: `Width="484"`.
const RENAME_WIDTH: f32 = 484.0;
pub(crate) const COMBO_ARROW_WIDTH: f32 = 18.0;
/// Height of the commit summary (GE's `CommitSummaryUserControl` is 150; five lines need less).
const SUMMARY_HEIGHT: f32 = 100.0;

/// What a dialog asks for after a frame.
pub(crate) enum DialogResult {
    Open,
    Close,
    /// A message box over the dialog.
    Refuse(&'static str, String),
    Submit(Request),
}

/// A text box for a new branch name: normalised when it loses the focus
/// (`AutoNormaliseBranchName`), then checked in the background.
struct NameField {
    text: String,
    /// The branch being renamed: its own name is fine.
    original: Option<String>,
    /// The last checked name and why it cannot be used.
    checked: Option<(String, Result<(), String>)>,
    checking: Option<String>,
    focus: bool,
}

impl NameField {
    fn new(text: String, original: Option<String>, focus: bool) -> Self {
        Self {
            text,
            original,
            checked: None,
            checking: None,
            focus,
        }
    }

    /// Returns whether Enter was pressed in the box.
    fn show(&mut self, ui: &mut Ui, id: &'static str, label: Id, width: f32) -> bool {
        let id = Id::unique(id);
        let mut output = widgets::text_box(&mut self.text)
            .id(id)
            .desired_width(width - 8.0)
            .min_size(vec2(width, metrics::TEXT_BOX_HEIGHT))
            .show(ui);
        let response = output.response.response.labelled_by(label);
        if std::mem::take(&mut self.focus) {
            response.request_focus();
            let all = CCursorRange::two(CCursor::new(0), CCursor::new(self.text.chars().count()));
            output.state.cursor.set_char_range(Some(all));
            output.state.store(ui.ctx(), id);
        }
        let enter = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if response.lost_focus() {
            self.normalise();
        }
        enter
    }

    fn normalise(&mut self) {
        if !self.text.trim().is_empty() {
            self.text = normalise_branch_name(&self.text, Some('_'));
        }
    }

    /// Why the typed name cannot be used, as far as that is known.
    fn error(&self) -> Option<&str> {
        if self.original.as_deref() == Some(self.text.as_str()) {
            return None;
        }
        if self.text.trim().is_empty() {
            return Some(tr("Enter branch name."));
        }
        match &self.checked {
            Some((name, Err(reason))) if *name == self.text => Some(reason),
            _ => None,
        }
    }

    /// The name to check now, if there is one and no check is running.
    fn to_check(&self) -> Option<String> {
        let known = self.checked.as_ref().is_some_and(|c| c.0 == self.text)
            || self.original.as_deref() == Some(self.text.as_str())
            || self.text.trim().is_empty();
        (!known && self.checking.is_none()).then(|| self.text.clone())
    }

    /// The branches changed: what is known about the name may not hold any more.
    fn recheck(&mut self) {
        self.checked = None;
    }

    fn checked(&mut self, name: String, result: Result<(), String>) {
        if self.checking.as_ref() == Some(&name) {
            self.checking = None;
        }
        self.checked = Some((name, result));
    }
}

pub(crate) struct CreateDialog {
    name: NameField,
    revision: String,
    /// The commit the dialog was opened on and the text shown for it.
    preset: Option<(String, ObjectId)>,
    checkout: bool,
    orphan: bool,
    clear: bool,
    /// The repository has no commits: only an orphan branch can be made.
    unborn: bool,
    /// The repository has no working directory: the branch cannot be checked out.
    bare: bool,
}

/// Which of the three options for a remote branch is selected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RemoteChoice {
    Reset,
    Custom,
    Detach,
}

pub(crate) struct CheckoutDialog {
    remote: bool,
    branch: String,
    locals: Vec<String>,
    remotes: Vec<String>,
    choice: RemoteChoice,
    names: Option<(String, RemoteCheckoutNames)>,
    /// The remote branch whose names were asked for last.
    asked: Option<String>,
    custom: NameField,
    dirty: bool,
    changes: LocalChanges,
    set_default: bool,
    error: Option<String>,
    /// Give the branch box the keyboard when the dialog opens (GE's `Branches.Focus()`).
    focus: bool,
}

pub(crate) struct DeleteDialog {
    /// The names, separated by spaces (GE's `BranchComboBox`).
    text: String,
    branches: Vec<String>,
    current: Option<String>,
    error: Option<String>,
    focus: bool,
}

pub(crate) struct RenameDialog {
    old: String,
    name: NameField,
}

pub(crate) struct RevisionDialog {
    revision: String,
    preset: Option<(String, ObjectId)>,
    force: bool,
    focus: bool,
}

pub(crate) enum Dialog {
    Create(Box<CreateDialog>),
    Checkout(Box<CheckoutDialog>),
    Delete(DeleteDialog),
    Rename(RenameDialog),
    Revision(RevisionDialog),
}

/// The names of the refs of one kind, sorted without regard to case.
fn ref_names(refs: Option<&RefsSnapshot>, kind: RefKind) -> Vec<String> {
    let mut names: Vec<String> = refs
        .map(|s| {
            s.refs
                .iter()
                .filter(|r| r.kind == kind && !r.is_remote_head())
                .map(|r| r.short_name().to_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

fn current_branch(refs: Option<&RefsSnapshot>) -> Option<String> {
    let head = &refs?.head;
    head.branch_short_name().map(str::to_owned)
}

/// The names in the delete dialog's box. Only spaces separate them: git allows other white
/// space, such as U+00A0 or U+3000, inside a name.
fn typed_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(' ').filter(|n| !n.is_empty())
}

/// The name GE proposes for a branch at `id`: that of its first branch, else of its first tag,
/// without the remote.
fn proposed_name(refs: &RefsSnapshot, id: &ObjectId) -> Option<String> {
    let at = refs.refs_at(id);
    let found = at
        .iter()
        .find(|r| matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch))
        .or_else(|| at.iter().find(|r| r.kind == RefKind::Tag))?;
    let name = found.short_name();
    let name = match found.remote() {
        Some(remote) => name.strip_prefix(remote)?.strip_prefix('/')?,
        None => name,
    };
    Some(name.to_owned())
}

/// The text shown for a commit in a revision box.
fn preset(id: Option<ObjectId>) -> Option<(String, ObjectId)> {
    id.map(|id| (id.short(10), id))
}

/// What to hand to git for the typed revision.
fn revision_of(text: &str, preset: Option<&(String, ObjectId)>) -> String {
    match preset {
        Some((shown, id)) if shown == text => id.to_hex(),
        _ => text.trim().to_owned(),
    }
}

impl Dialog {
    /// The dialog of `command`; [`BranchCommand::Checkout`] is built by [`Dialog::checkout`].
    pub(crate) fn new(command: BranchCommand, refs: Option<&RefsSnapshot>) -> Option<Self> {
        let head = refs.and_then(|r| r.head.id);
        Some(match command {
            BranchCommand::Checkout { .. } => return None,
            BranchCommand::Create { start } => {
                let start = start.or(head);
                let unborn = refs.is_some() && start.is_none();
                let name = start
                    .zip(refs)
                    .and_then(|(id, refs)| proposed_name(refs, &id))
                    .unwrap_or_default();
                let preset = preset(start);
                Self::Create(Box::new(CreateDialog {
                    name: NameField::new(name, None, true),
                    revision: preset.as_ref().map(|p| p.0.clone()).unwrap_or_default(),
                    preset,
                    checkout: true,
                    orphan: unborn,
                    clear: !unborn,
                    unborn,
                    bare: false,
                }))
            }
            BranchCommand::CheckoutRevision { rev } => {
                let preset = preset(rev.or(head));
                Self::Revision(RevisionDialog {
                    revision: preset.as_ref().map(|p| p.0.clone()).unwrap_or_default(),
                    preset,
                    force: false,
                    focus: true,
                })
            }
            BranchCommand::Delete { names } => Self::Delete(DeleteDialog {
                text: names.join(" "),
                branches: ref_names(refs, RefKind::LocalBranch),
                current: current_branch(refs),
                error: None,
                focus: true,
            }),
            BranchCommand::Rename { name } => Self::Rename(RenameDialog {
                name: NameField::new(name.clone(), Some(name.clone()), true),
                old: name,
            }),
        })
    }

    pub(crate) fn checkout(
        refs: Option<&RefsSnapshot>,
        branch: Option<String>,
        remote: bool,
        dirty: bool,
        changes: LocalChanges,
    ) -> Self {
        Self::Checkout(Box::new(CheckoutDialog {
            remote,
            branch: branch.unwrap_or_default(),
            locals: ref_names(refs, RefKind::LocalBranch),
            remotes: ref_names(refs, RefKind::RemoteBranch),
            choice: RemoteChoice::Reset,
            names: None,
            asked: None,
            custom: NameField::new(String::new(), None, false),
            dirty,
            changes,
            set_default: false,
            error: None,
            focus: true,
        }))
    }

    /// The dialog of a bare repository: "Create branch" cannot check out or make an orphan.
    pub(crate) fn without_work_tree(&mut self) {
        if let Self::Create(d) = self {
            d.bare = true;
            d.checkout = false;
            d.orphan = false;
            d.clear = false;
        }
    }

    /// The "Local changes" choice and whether to remember it.
    pub(crate) fn default_changes(&self) -> Option<(LocalChanges, bool)> {
        match self {
            Self::Checkout(d) if d.dirty => Some((d.changes, d.set_default)),
            _ => None,
        }
    }

    fn name_field(&mut self) -> Option<&mut NameField> {
        match self {
            Self::Create(d) => Some(&mut d.name),
            Self::Rename(d) => Some(&mut d.name),
            Self::Checkout(d) if d.remote && d.choice == RemoteChoice::Custom => {
                Some(&mut d.custom)
            }
            _ => None,
        }
    }

    /// The typed name that should be checked now.
    pub(crate) fn name_to_check(&mut self) -> Option<String> {
        self.name_field()?.to_check()
    }

    pub(crate) fn checking(&mut self, name: String) {
        if let Some(field) = self.name_field() {
            field.checking = Some(name);
        }
    }

    pub(crate) fn name_checked(&mut self, name: String, result: Result<(), String>) {
        // Not `name_field`: the custom name's option may have been switched away while the
        // check ran, and the field must still learn that it is over.
        let field = match self {
            Self::Create(d) => &mut d.name,
            Self::Rename(d) => &mut d.name,
            Self::Checkout(d) => &mut d.custom,
            Self::Delete(_) | Self::Revision(_) => return,
        };
        field.checked(name, result);
    }

    /// The branch the typed name is to replace.
    pub(crate) fn renamed_branch(&self) -> Option<&str> {
        match self {
            Self::Rename(d) => Some(&d.old),
            _ => None,
        }
    }

    /// Take over the refs as they are after a failed command, which may have done a part of it.
    pub(crate) fn refresh(&mut self, refs: &RefsSnapshot) {
        match self {
            Self::Create(d) => d.name.recheck(),
            Self::Rename(d) => d.name.recheck(),
            Self::Checkout(d) => {
                d.locals = ref_names(Some(refs), RefKind::LocalBranch);
                d.remotes = ref_names(Some(refs), RefKind::RemoteBranch);
                d.custom.recheck();
                // Read the proposals for the selected remote branch again.
                d.asked = None;
            }
            Self::Delete(d) => {
                let branches = ref_names(Some(refs), RefKind::LocalBranch);
                let gone: Vec<&String> = d
                    .branches
                    .iter()
                    .filter(|b| !branches.contains(b))
                    .collect();
                let left: Vec<&str> = typed_names(&d.text)
                    .filter(|n| !gone.iter().any(|g| g == n))
                    .collect();
                d.text = left.join(" ");
                d.branches = branches;
                d.current = current_branch(Some(refs));
            }
            Self::Revision(_) => {}
        }
    }

    /// Draw the dialog. While a command runs (`progress` says which) it takes no input.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        repo: Option<&RepoView>,
        progress: Option<&str>,
    ) -> DialogResult {
        let busy = progress.is_some();
        let (id, title, width) = match self {
            Self::Create(_) => ("create_branch_dialog", tr("Create branch"), CREATE_WIDTH),
            Self::Checkout(_) => (
                "checkout_branch_dialog",
                tr("Checkout branch"),
                CHECKOUT_WIDTH,
            ),
            Self::Delete(_) => ("delete_branch_dialog", tr("Delete branch"), DELETE_WIDTH),
            Self::Rename(_) => ("rename_branch_dialog", tr("Rename branch"), RENAME_WIDTH),
            Self::Revision(_) => (
                "checkout_revision_dialog",
                tr("Checkout revision"),
                REVISION_WIDTH,
            ),
        };
        let (result, close) = crate::dialogs::dialog(ctx, id, title, width, |ui| {
            if busy {
                ui.disable();
            }
            // Enter is the default button, unless a focused widget takes it itself.
            let enter = !busy
                && crate::dialogs::nothing_focused(ui)
                && ui.input(|i| i.key_pressed(Key::Enter));
            let result = match self {
                Self::Create(d) => d.show(ui, repo, enter),
                Self::Checkout(d) => d.show(ui, enter),
                Self::Delete(d) => d.show(ui, enter),
                Self::Rename(d) => d.show(ui, enter),
                Self::Revision(d) => d.show(ui, enter),
            };
            if let Some(text) = progress {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text);
                });
            }
            result
        });
        if busy {
            DialogResult::Open
        } else if close && !matches!(result, DialogResult::Submit(_)) {
            DialogResult::Close
        } else {
            result
        }
    }
}

/// The default button, right-aligned at the bottom. `true` when clicked.
pub(crate) fn default_button(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    width: f32,
    enabled: bool,
) -> bool {
    default_button_response(ui, icon, text, width, enabled).clicked()
}

/// [`default_button`], handing out the button, to give it the keyboard.
pub(crate) fn default_button_response(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    width: f32,
    enabled: bool,
) -> Response {
    ui.add_space(8.0);
    // A row of its own height: a plain right-to-left layout would take all the height the dialog
    // had last frame, so every row under it (the spinner) would make the dialog grow for good.
    let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        let button = match icon {
            Some(icon) => egui::Button::image_and_text(icons::image(ui.ctx(), icon), text),
            None => egui::Button::new(text),
        };
        ui.add_enabled(
            enabled,
            button.min_size(vec2(width, metrics::DIALOG_BUTTON_HEIGHT)),
        )
    })
    .inner
}

/// A caption in a column of `width`, then what `add` puts next to it. `add` gets the caption's
/// id to label its widget with.
pub(crate) fn labeled<R>(
    ui: &mut Ui,
    caption: &str,
    width: f32,
    add: impl FnOnce(&mut Ui, Id) -> R,
) -> R {
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui_with_layout(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    // The fields stay in line: a longer caption takes a second line.
                    ui.set_min_width(width);
                    ui.set_max_width(width);
                    ui.add(egui::Label::new(caption).wrap())
                },
            )
            .inner;
        add(ui, label.id)
    })
    .inner
}

pub(crate) fn error_line(ui: &mut Ui, text: &str) {
    let text = sentence(text);
    ui.horizontal(|ui| {
        ui.add(icons::image(ui.ctx(), Icon::Warning));
        ui.add(
            egui::Label::new(egui::RichText::new(text).color(palette().ref_remote_branch)).wrap(),
        );
    });
}

/// A row kept for an error that comes and goes while typing: a modal is centred, so it would
/// move under the pointer if it grew.
pub(crate) fn error_slot(ui: &mut Ui, error: Option<&str>) {
    let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        if let Some(text) = error.map(sentence) {
            ui.add(icons::image(ui.ctx(), Icon::Warning));
            ui.add(
                egui::Label::new(egui::RichText::new(&text).color(palette().ref_remote_branch))
                    .truncate(),
            )
            .on_hover_text(&text);
        }
    });
}

/// A line of a commit summary: a caption with its colon, and what it names.
pub(crate) fn captioned(caption: &str, value: &str) -> String {
    format!("{caption}  {value}")
}

/// A GE group box: a header over a bordered area.
pub(crate) fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    ui.label(title);
    Frame::NONE
        .stroke(Stroke::new(1.0, palette().control_border))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Give the keyboard to a field and select what it was filled with, so that typing replaces it.
pub(crate) fn focus_selected(ui: &Ui, field: &Response, text: &str) {
    field.request_focus();
    let mut state = TextEditState::load(ui.ctx(), field.id).unwrap_or_default();
    let all = CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()));
    state.cursor.set_char_range(Some(all));
    state.store(ui.ctx(), field.id);
}

/// The arrow inside the right edge of a combo box.
pub(crate) fn combo_arrow(ui: &mut Ui, field: Rect, id: Id, label: &str) -> Response {
    let rect = Rect::from_min_max(
        pos2(field.right() - COMBO_ARROW_WIDTH, field.top() + 1.0),
        pos2(field.right() - 1.0, field.bottom() - 1.0),
    );
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let p = palette();
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.button_hover_bg);
    }
    paint_arrow(ui, rect);
    response
}

fn paint_arrow(ui: &Ui, rect: Rect) {
    let c = rect.center();
    ui.painter().add(Shape::convex_polygon(
        vec![
            c + vec2(-3.5, -1.5),
            c + vec2(3.5, -1.5),
            c + vec2(0.0, 2.0),
        ],
        palette().text,
        Stroke::NONE,
    ));
}

/// The list under a combo box, as wide as `anchor`, with the item `marked` highlighted (and
/// scrolled to if `reveal`). Returns the item that was clicked.
pub(crate) fn combo_popup(
    popup: Popup<'_>,
    anchor: Rect,
    items: &[String],
    marked: Option<usize>,
    reveal: bool,
) -> Option<usize> {
    let p = palette();
    let mut pick = None;
    popup
        .anchor(anchor)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .width(anchor.width())
        .frame(
            Frame::NONE
                .fill(p.window_bg)
                .stroke(Stroke::new(1.0, p.text)),
        )
        .show(|ui| {
            ui.set_width(anchor.width() - 2.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            widgets::scroll_area(ui, ScrollArea::vertical().max_height(240.0), |ui| {
                for (i, item) in items.iter().enumerate() {
                    let response = crate::dialogs::combo_item(ui, item, marked == Some(i));
                    if reveal && marked == Some(i) {
                        response.scroll_to_me(None);
                    }
                    if response.clicked() {
                        pick = Some(i);
                    }
                }
            });
        });
    pick
}

/// A combo box without a text field (GE's `DropDownList`), showing `shown`, which is
/// `items[current]`. It looks like [`combo_box`]. Up and Down choose the item before and after,
/// Enter or a click opens the list, where they move the highlight, Enter takes it and Escape
/// leaves things as they were.
///
/// Returns the box, to be labelled, and the item picked. `name` names a box without a label.
/// A box that is not `focusable` stays out of the Tab order and takes keys only while open.
pub(crate) struct DropDown<'a> {
    pub(crate) id: Id,
    pub(crate) size: Vec2,
    pub(crate) name: &'a str,
    pub(crate) shown: &'a str,
    pub(crate) current: Option<usize>,
    pub(crate) focusable: bool,
}

impl DropDown<'_> {
    pub(crate) fn show(self, ui: &mut Ui, items: &[String]) -> (Response, Option<usize>) {
        let Self { id, .. } = self;
        let popup = id.with("popup");
        let marked_id = id.with("marked");
        let (rect, _) = ui.allocate_exact_size(self.size, Sense::hover());
        let open = Popup::is_id_open(ui.ctx(), popup);
        let focused = self.focusable && ui.memory(|m| m.has_focus(id));
        let mut pick = None;
        let mut marked = ui
            .data(|d| d.get_temp::<usize>(marked_id))
            .filter(|_| open)
            .or(self.current);
        let mut reveal = false;
        // Before the box is added: an Enter it sees would open or close the list by itself.
        if ui.is_enabled() && (focused || open) && !items.is_empty() {
            let (up, down, enter, escape) = ui.input_mut(|i| {
                let mut key = |wanted: bool, key| wanted && i.consume_key(Modifiers::NONE, key);
                (
                    key(true, Key::ArrowUp),
                    key(true, Key::ArrowDown),
                    key(open, Key::Enter),
                    key(open, Key::Escape),
                )
            });
            if up || down {
                let next = match marked {
                    Some(at) if up => at.saturating_sub(1),
                    Some(at) => (at + 1).min(items.len() - 1),
                    None => 0,
                };
                if !open && marked != Some(next) {
                    pick = Some(next);
                }
                marked = Some(next);
                reveal = true;
            }
            if enter {
                pick = marked;
            }
            if enter || escape {
                Popup::close_id(ui.ctx(), popup);
            }
        }
        if let Some(marked) = marked {
            ui.data_mut(|d| d.insert_temp(marked_id, marked));
        }

        let sense = if self.focusable {
            Sense::click()
        } else {
            Sense::CLICK
        };
        let response = ui.interact(rect, id, sense);
        let enabled = ui.is_enabled();
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, enabled, self.name);
            info.current_text_value = Some(self.shown.to_owned());
            info
        });
        if response.clicked() {
            ui.data_mut(|d| d.remove::<usize>(marked_id));
            if self.focusable {
                response.request_focus();
            }
        }
        if focused {
            let filter = EventFilter {
                vertical_arrows: true,
                escape: open,
                ..Default::default()
            };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        }

        if ui.is_rect_visible(rect) {
            let p = palette();
            let visuals = ui.style().interact(&response);
            ui.painter()
                .rect(rect, 0.0, p.input_bg, visuals.bg_stroke, StrokeKind::Inside);
            let left = f32::from(widgets::TEXT_BOX_MARGIN.left) + 1.0;
            let mut job = LayoutJob::simple_singleline(
                self.shown.to_owned(),
                FontId::proportional(metrics::UI_FONT_SIZE),
                p.text,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(
                (rect.width() - left - COMBO_ARROW_WIDTH).max(0.0),
            );
            let galley = ui.painter().layout_job(job);
            let pos = pos2(rect.left() + left, rect.center().y - galley.size().y / 2.0);
            ui.painter().galley(pos, galley, p.text);
            let arrow = Rect::from_min_max(
                pos2(rect.right() - COMBO_ARROW_WIDTH, rect.top() + 1.0),
                pos2(rect.right() - 1.0, rect.bottom() - 1.0),
            );
            paint_arrow(ui, arrow);
        }

        let list = Popup::from_toggle_button_response(&response).id(popup);
        if let Some(clicked) = combo_popup(list, rect, items, marked, reveal) {
            pick = Some(clicked);
        }
        (response, pick)
    }
}

/// An editable combo box: a text box whose drop-down lists `items`.
pub(crate) fn combo_box(
    ui: &mut Ui,
    text: &mut String,
    id: &'static str,
    list: &str,
    label: Id,
    width: f32,
    items: &[String],
) -> Response {
    combo_box_with_arrow(ui, text, id, list, label, width, items).0
}

/// [`combo_box`] that also hands out the response of its arrow, to fill the list on demand.
/// Returns the field (marked changed when an item is picked) and the arrow.
pub(crate) fn combo_box_with_arrow(
    ui: &mut Ui,
    text: &mut String,
    id: &'static str,
    list: &str,
    label: Id,
    width: f32,
    items: &[String],
) -> (Response, Response) {
    let mut margin = widgets::TEXT_BOX_MARGIN;
    margin.right += COMBO_ARROW_WIDTH as i8;
    let mut field = ui
        .add_sized(
            vec2(width, metrics::TEXT_BOX_HEIGHT),
            widgets::text_box(text).margin(margin).id(Id::unique(id)),
        )
        .labelled_by(label);
    let arrow = combo_arrow(ui, field.rect, Id::unique((id, "arrow")), list);
    let list = Popup::from_toggle_button_response(&arrow);
    let marked = items.iter().position(|item| item == text);
    let pick = combo_popup(list, field.rect, items, marked, false).map(|i| items[i].clone());
    if let Some(item) = pick {
        if *text != item {
            field.mark_changed();
        }
        *text = item;
    }
    (field, arrow)
}

/// The commit a typed revision names, as far as the loaded history knows.
pub(crate) fn find_commit(
    repo: &RepoView,
    text: &str,
    preset: Option<&(String, ObjectId)>,
) -> Option<ObjectId> {
    if let Some((shown, id)) = preset
        && shown == text
    {
        return Some(*id);
    }
    let text = text.trim();
    let named = repo.refs.as_ref().and_then(|refs| {
        let found = |is: fn(&GitRef, &str) -> bool| refs.refs.iter().find(|r| is(r, text));
        // As git reads it: a name in full, then as the lists show it, then a tag before a
        // branch before a remote branch.
        found(|r, text| r.full_name == text)
            .or_else(|| found(|r, text| r.git_name() == text))
            .or_else(|| found(|r, text| r.kind == RefKind::Tag && r.short_name() == text))
            .or_else(|| found(|r, text| r.short_name() == text))
            .map(|r| r.target)
    });
    named.or_else(|| {
        if text.len() < 4 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let prefix = text.to_ascii_lowercase();
        // A full id of this repository's hash is taken as it is; 40 digits are only the start
        // of an id in a SHA-256 repository.
        let full = text.parse::<ObjectId>().ok();
        match full.filter(|id| id.format() == repo.info.object_format) {
            Some(id) => Some(id),
            None => repo
                .revisions
                .iter()
                .map(|r| r.id)
                .find(|&id| !is_artificial(id) && id.to_hex().starts_with(&prefix)),
        }
    })
}

/// The commit the summary below a revision box is about: [`find_commit`], or without a history
/// (the commit window) the one the dialog was opened on, while the box still shows it.
pub(crate) fn summary_commit(
    repo: Option<&RepoView>,
    text: &str,
    preset: Option<&(String, ObjectId)>,
) -> Option<ObjectId> {
    match repo {
        Some(repo) => find_commit(repo, text, preset),
        None => preset.filter(|(shown, _)| shown == text).map(|p| p.1),
    }
}

/// GE's `CommitSummaryUserControl`: who, when and what the commit is.
pub(crate) fn commit_summary(ui: &mut Ui, repo: Option<&RepoView>, id: Option<ObjectId>) {
    let found = repo.zip(id).and_then(|(repo, id)| {
        let revision = &repo.revisions[repo.index_of(&id)?];
        let names: Vec<&str> = revision.refs.iter().map(|r| r.git_name()).collect();
        Some((revision, names.join(", ")))
    });
    Frame::NONE
        .fill(palette().panel_bg)
        .stroke(Stroke::new(1.0, palette().border))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(SUMMARY_HEIGHT);
            widgets::scroll_area(ui, ScrollArea::vertical(), |ui| {
                let Some((revision, names)) = found else {
                    // A commit that is not in the list, or no list: the commit window.
                    match id {
                        Some(id) => ui.label(crate::commit_info::labelled_hash(id)),
                        None => ui.label(
                            egui::RichText::new(tr("No revision")).color(palette().text_muted),
                        ),
                    };
                    return;
                };
                ui.label(captioned(tr("Author:"), &revision.author));
                let date = fmt::relative_date(fmt::now_unix(), revision.author_time);
                ui.label(captioned(tr("Date:"), &date));
                ui.label(captioned(tr("Commit hash:"), &revision.id.to_hex()));
                if !names.is_empty() {
                    ui.label(captioned(tr("Branches and tags:"), &names));
                }
                let message = captioned(tr("Message:"), &revision.subject);
                ui.add(egui::Label::new(message).truncate());
            });
        });
}

impl CreateDialog {
    fn show(&mut self, ui: &mut Ui, repo: Option<&RepoView>, enter: bool) -> DialogResult {
        const LABEL: f32 = 180.0;
        let field_w = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = enter;
        submit |= labeled(ui, tr("Branch name"), LABEL, |ui, label| {
            self.name.show(ui, "create_branch_name", label, field_w)
        });
        if self.unborn && self.bare {
            ui.label(tr(
                "The repository has no commits: there is nothing to create a branch on.",
            ));
        } else if self.unborn {
            ui.label(tr("Creating orphan branch (repository has no commits)"));
        } else {
            ui.add_enabled_ui(!self.orphan, |ui| {
                labeled(
                    ui,
                    tr("Create branch at this revision"),
                    LABEL,
                    |ui, label| {
                        ui.add_sized(
                            vec2(field_w, metrics::TEXT_BOX_HEIGHT),
                            widgets::text_box(&mut self.revision),
                        )
                        .labelled_by(label);
                    },
                );
            });
        }
        labeled(ui, "", LABEL, |ui, _| {
            ui.add_enabled(
                !self.orphan && !self.bare,
                egui::Checkbox::new(&mut self.checkout, tr("Checkout after create")),
            )
            .on_disabled_hover_text(if self.bare { tr(bare::REASON) } else { "" });
        });
        if !self.unborn {
            let id = summary_commit(repo, &self.revision, self.preset.as_ref());
            commit_summary(ui, repo, id);
        }
        group(ui, tr("Orphan"), |ui| {
            ui.horizontal(|ui| {
                let orphan = ui
                    .add_enabled(
                        !self.unborn && !self.bare,
                        egui::Checkbox::new(&mut self.orphan, tr("Create orphan")),
                    )
                    .on_hover_text(tr("New branch will have NO parents"))
                    .on_disabled_hover_text(if self.bare { tr(bare::REASON) } else { "" });
                // `chkCreateOrphan_CheckedChanged`: an orphan is always checked out.
                if orphan.changed() && self.orphan {
                    self.checkout = true;
                }
                ui.add_enabled(
                    self.orphan,
                    egui::Checkbox::new(&mut self.clear, tr("Clear working directory and index")),
                )
                .on_hover_text(tr(
                    "Remove files from the working directory and from the index",
                ));
            });
        });
        error_slot(ui, self.name.error());
        let enabled = self.name.error().is_none() && !(self.unborn && self.bare);
        submit |= default_button(
            ui,
            Some(Icon::BranchCreate),
            tr("Create branch"),
            107.0,
            enabled,
        );
        if !(submit && enabled) {
            return DialogResult::Open;
        }
        self.name.normalise();
        // GE's dialog starts an orphan branch from HEAD.
        let start = if self.orphan {
            String::new()
        } else {
            revision_of(&self.revision, self.preset.as_ref())
        };
        if !self.orphan && start.is_empty() {
            return DialogResult::Refuse(
                tr("Create branch"),
                tr("Select 1 revision to create the branch on.").to_owned(),
            );
        }
        DialogResult::Submit(Request::Create {
            name: self.name.text.trim().to_owned(),
            start,
            checkout: self.checkout || self.orphan,
            orphan: match (self.orphan, self.clear) {
                (false, _) => Orphan::No,
                (true, false) => Orphan::KeepFiles,
                (true, true) => Orphan::ClearFiles,
            },
        })
    }
}

impl CheckoutDialog {
    /// The remote branch whose local names are to be read.
    pub(crate) fn names_to_read(&self) -> Option<String> {
        (self.remote
            && self.asked.as_ref() != Some(&self.branch)
            && self.remotes.contains(&self.branch))
        .then(|| self.branch.clone())
    }

    pub(crate) fn reading_names(&mut self, branch: &str) {
        self.asked = Some(branch.to_owned());
    }

    pub(crate) fn names_read(
        &mut self,
        branch: String,
        names: Result<RemoteCheckoutNames, String>,
    ) {
        match names {
            Ok(names) if branch == self.branch => {
                // Reading them again keeps a custom name the user has typed.
                let typed = matches!(
                    &self.names,
                    Some((old, proposed)) if *old == branch && proposed.custom != self.custom.text
                );
                if !typed {
                    self.custom = NameField::new(names.custom.clone(), None, false);
                }
                self.names = Some((branch, names));
            }
            Ok(_) => {}
            Err(e) => self.error = Some(e),
        }
    }

    /// The proposals for the selected remote branch.
    fn proposals(&self) -> Option<&RemoteCheckoutNames> {
        match &self.names {
            Some((branch, names)) if *branch == self.branch => Some(names),
            _ => None,
        }
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogResult {
        const LABEL: f32 = 91.0;
        let mut submit = enter;
        ui.horizontal(|ui| {
            let was_remote = self.remote;
            widgets::radio_value(ui, &mut self.remote, false, tr("Local branch"));
            widgets::radio_value(ui, &mut self.remote, true, tr("Remote branch"));
            if was_remote != self.remote {
                self.branch.clear();
                self.asked = None;
                self.error = None;
            }
        });
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let items = if self.remote {
            &self.remotes
        } else {
            &self.locals
        };
        let field = labeled(ui, tr("Select branch"), LABEL, |ui, label| {
            combo_box(
                ui,
                &mut self.branch,
                "checkout_branch_name",
                tr("Branch list"),
                label,
                width,
                items,
            )
        });
        // The first pass of a new window only measures it, and takes no focus.
        if self.focus && !ui.is_sizing_pass() && ui.is_enabled() {
            focus_selected(ui, &field, &self.branch);
            self.focus = false;
        }
        if field.changed() {
            self.error = None;
        }
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.separator();
        if self.remote {
            submit |= self.remote_options(ui);
        }
        if self.dirty {
            group(ui, tr("Local changes"), |ui| {
                ui.horizontal(|ui| {
                    widgets::radio_value(
                        ui,
                        &mut self.changes,
                        LocalChanges::Keep,
                        tr("Don't change"),
                    );
                    widgets::radio_value(
                        ui,
                        &mut self.changes,
                        LocalChanges::Merge,
                        tr_in("FormCheckoutBranch", "Merge"),
                    );
                    widgets::radio_value(
                        ui,
                        &mut self.changes,
                        LocalChanges::Stash,
                        tr_in("FormCheckoutBranch", "Stash"),
                    );
                    widgets::radio_value(
                        ui,
                        &mut self.changes,
                        LocalChanges::Reset,
                        tr_in("FormCheckoutBranch", "Reset"),
                    );
                    ui.checkbox(&mut self.set_default, tr("Set as default"));
                });
            });
        }
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        // The proposals are needed to reset or create the local branch.
        let waiting = self.remote
            && self.choice != RemoteChoice::Detach
            && self.remotes.contains(&self.branch)
            && self.proposals().is_none();
        let custom_bad =
            self.remote && self.choice == RemoteChoice::Custom && self.custom.error().is_some();
        let enabled = !waiting && !custom_bad;
        submit |= default_button(ui, None, tr("Checkout"), 75.0, enabled);
        if !(submit && enabled) {
            return DialogResult::Open;
        }
        self.submit()
    }

    /// `tlpnlRemoteOptions`; returns whether Enter was pressed in the name box.
    fn remote_options(&mut self, ui: &mut Ui) -> bool {
        const COLUMN: f32 = 290.0;
        let proposals = self.proposals();
        let exists = proposals.is_none_or(|n| n.local_exists);
        let local = proposals.map(|n| n.local.clone()).unwrap_or_default();
        let reset_text = if exists {
            tr("Reset local branch with the name:")
        } else {
            tr("Create local branch with same name:")
        };
        let choice = &mut self.choice;
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                vec2(COLUMN, metrics::TEXT_BOX_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(COLUMN);
                    widgets::radio_value(ui, choice, RemoteChoice::Reset, reset_text);
                },
            );
            ui.label(format!("'{local}'"));
        });
        let mut enter = false;
        ui.horizontal(|ui| {
            let radio = ui
                .allocate_ui_with_layout(
                    vec2(COLUMN, metrics::TEXT_BOX_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(COLUMN);
                        widgets::radio_value(
                            ui,
                            &mut self.choice,
                            RemoteChoice::Custom,
                            tr("Create local branch with custom name:"),
                        )
                    },
                )
                .inner;
            let width = ui.available_width();
            ui.add_enabled_ui(self.choice == RemoteChoice::Custom, |ui| {
                enter = self
                    .custom
                    .show(ui, "checkout_custom_name", radio.id, width);
            });
        });
        widgets::radio_value(
            ui,
            &mut self.choice,
            RemoteChoice::Detach,
            tr("Checkout the commit (in detached head)"),
        );
        if self.choice == RemoteChoice::Custom
            && let Some(error) = self.custom.error()
        {
            error_line(ui, error);
        }
        enter
    }

    fn submit(&mut self) -> DialogResult {
        let items = if self.remote {
            &self.remotes
        } else {
            &self.locals
        };
        if !items.contains(&self.branch) {
            self.error = Some(tr("An existing branch must be selected.").to_owned());
            return DialogResult::Open;
        }
        let target = if self.remote {
            let (new_local, reset) = match self.choice {
                RemoteChoice::Detach => (None, false),
                RemoteChoice::Custom => {
                    self.custom.normalise();
                    (Some(self.custom.text.trim().to_owned()), false)
                }
                RemoteChoice::Reset => (self.proposals().map(|n| n.local.clone()), true),
            };
            CheckoutTarget::Remote {
                remote_branch: self.branch.clone(),
                new_local,
                reset,
                track: true,
            }
        } else {
            CheckoutTarget::Local(self.branch.clone())
        };
        DialogResult::Submit(Request::Checkout(CheckoutRequest {
            target,
            changes: if self.dirty {
                self.changes
            } else {
                LocalChanges::Keep
            },
            confirmed: false,
        }))
    }
}

impl DeleteDialog {
    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogResult {
        const LABEL: f32 = 95.0;
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = enter;
        let field = labeled(ui, tr("Select branches"), LABEL, |ui, label| {
            let mut margin = widgets::TEXT_BOX_MARGIN;
            margin.right += COMBO_ARROW_WIDTH as i8;
            ui.add_sized(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.text)
                    .margin(margin)
                    .id(Id::unique("delete_branch_names")),
            )
            .labelled_by(label)
        });
        if std::mem::take(&mut self.focus) {
            focus_selected(ui, &field, &self.text);
        }
        if field.changed() {
            self.error = None;
        }
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        self.check_list(ui, field.rect);
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        submit |= default_button(ui, None, tr("Delete"), 75.0, true);
        if !submit {
            return DialogResult::Open;
        }
        let names: Vec<String> = typed_names(&self.text).map(str::to_owned).collect();
        if names.is_empty() {
            return DialogResult::Open;
        }
        if let Some(unknown) = names.iter().find(|n| !self.branches.contains(n)) {
            self.error = Some(trf("“{0}” is not a local branch.", &[&unknown]));
            return DialogResult::Open;
        }
        if let Some(current) = self.current.as_ref().filter(|c| names.contains(c)) {
            return DialogResult::Refuse(
                tr("Delete Branches"),
                trf(
                    "Cannot delete the branch “{0}” which you are currently on.",
                    &[&current],
                ),
            );
        }
        DialogResult::Submit(Request::Delete {
            names,
            confirmed: false,
        })
    }

    /// The drop-down of the box: a check box per local branch.
    fn check_list(&mut self, ui: &mut Ui, field: Rect) {
        let arrow = combo_arrow(
            ui,
            field,
            Id::unique("delete_branch_arrow"),
            tr("Branch list"),
        );
        let p = palette();
        Popup::from_toggle_button_response(&arrow)
            .anchor(field)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(field.width())
            .frame(
                Frame::NONE
                    .fill(p.window_bg)
                    .stroke(Stroke::new(1.0, p.text))
                    .inner_margin(Margin::same(4)),
            )
            .show(|ui| {
                ui.set_width(field.width() - 10.0);
                widgets::scroll_area(ui, ScrollArea::vertical().max_height(200.0), |ui| {
                    for branch in &self.branches {
                        let mut names: Vec<&str> = typed_names(&self.text).collect();
                        let mut checked = names.contains(&branch.as_str());
                        if ui.checkbox(&mut checked, branch).changed() {
                            if checked {
                                names.push(branch);
                            } else {
                                names.retain(|n| n != branch);
                            }
                            self.text = names.join(" ");
                            self.error = None;
                        }
                    }
                });
            });
    }
}

impl RenameDialog {
    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogResult {
        const LABEL: f32 = 66.0;
        const BUTTON: f32 = 59.0;
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width() - LABEL - BUTTON - 2.0 * gap;
        let mut submit = enter;
        labeled(ui, tr("New name"), LABEL, |ui, label| {
            submit |= self.name.show(ui, "rename_branch_name", label, width);
            let button = egui::Button::new(tr("Rename"))
                .min_size(vec2(BUTTON, metrics::DIALOG_BUTTON_HEIGHT));
            submit |= ui
                .add_enabled(self.name.error().is_none(), button)
                .clicked();
        });
        error_slot(ui, self.name.error());
        if !submit || self.name.error().is_some() {
            return DialogResult::Open;
        }
        self.name.normalise();
        if self.name.text == self.old {
            return DialogResult::Close;
        }
        DialogResult::Submit(Request::Rename {
            old: self.old.clone(),
            new: self.name.text.trim().to_owned(),
        })
    }
}

impl RevisionDialog {
    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogResult {
        const LABEL: f32 = 130.0;
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = enter;
        let field = labeled(ui, tr("Checkout this revision"), LABEL, |ui, label| {
            ui.add_sized(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.revision),
            )
            .labelled_by(label)
        });
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        labeled(ui, "", LABEL, |ui, _| {
            ui.checkbox(&mut self.force, tr("Force (reset local changes)"));
        });
        submit |= default_button(ui, Some(Icon::BranchCheckout), tr("Checkout"), 84.0, true);
        if !submit {
            return DialogResult::Open;
        }
        let revision = revision_of(&self.revision, self.preset.as_ref());
        if revision.is_empty() {
            return DialogResult::Refuse(
                tr("Checkout"),
                tr("Select 1 revision to checkout.").to_owned(),
            );
        }
        DialogResult::Submit(Request::Checkout(CheckoutRequest {
            target: CheckoutTarget::Detached(revision),
            changes: if self.force {
                LocalChanges::Reset
            } else {
                LocalChanges::Keep
            },
            confirmed: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_check_ends_even_if_its_option_was_switched_away() {
        let mut dialog = Dialog::checkout(None, None, true, false, LocalChanges::Keep);
        let choose = |dialog: &mut Dialog, choice: RemoteChoice, name: &str| {
            let Dialog::Checkout(d) = dialog else {
                unreachable!()
            };
            d.choice = choice;
            d.custom.text = name.to_owned();
        };
        choose(&mut dialog, RemoteChoice::Custom, "one");
        let name = dialog.name_to_check().expect("a name to check");
        dialog.checking(name.clone());
        choose(&mut dialog, RemoteChoice::Reset, "one");
        dialog.name_checked(name, Ok(()));
        choose(&mut dialog, RemoteChoice::Custom, "two");
        assert_eq!(dialog.name_to_check().as_deref(), Some("two"));
    }
}
