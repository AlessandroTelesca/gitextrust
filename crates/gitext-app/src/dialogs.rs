//! Modal dialogs: open repository (a minimal folder browser), about and message boxes.
//!
//! GE dialogs are separate OS windows with a caption bar, a 1 px frame and no dimming of the main
//! window. egui has no OS windows here, so [`dialog`] draws a modal with a caption strip (title and
//! close button), a 1 px `#808080` frame (the Windows window frame colour) and a soft shadow; the
//! backdrop is transparent (it only blocks input). The body is on the classic "Control" grey, which is the
//! `Window` background of `Styles/GitExtensionsVisualParity.axaml:771` (`GitExtensionsControlBackgroundBrush`).
//!
//! There is no native file dialog (no GTK, no portal). The open dialog follows
//! `CommandsDialogs/BrowseDialog/FormOpenDirectory.axaml` (a "Directory:" combo with the recent
//! folders, a go-up button, "Browse..." and "Open") and its "Browse..." button reveals an egui folder
//! browser: the sub-folders of the typed path (or of its parent, filtered by what is typed, which
//! doubles as path completion).

use gitext_i18n::{tr, trf};
use std::path::{Path, PathBuf};

use egui::{
    Align, Align2, Color32, Context, FontId, Frame, Id, Key, LayerId, Layout, Margin, Modal,
    Modifiers, Popup, PopupCloseBehavior, Rect, RichText, ScrollArea, Sense, Shadow, Stroke,
    StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use gitext_git::{RepoInfo, discover};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

/// Height of the caption strip.
const CAPTION_HEIGHT: f32 = 30.0;
/// Width of the caption close button.
const CLOSE_WIDTH: f32 = 46.0;
/// Padding between the dialog frame and its content.
const DIALOG_PADDING: i8 = 12;
/// In a window lower than this a dialog scrolls; its minimum height is 320.
const SMALL_HEIGHT: f32 = 400.0;
/// `FormOpenDirectory.axaml`: `Width="615"`, the go-up button is 26 wide and "Browse..." 135.
const OPEN_DIALOG_WIDTH: f32 = 615.0;
const UP_BUTTON_WIDTH: f32 = 26.0;
const BROWSE_BUTTON_WIDTH: f32 = 135.0;
const COMBO_ARROW_WIDTH: f32 = 18.0;
/// Height of a drop-down item (`ComboBoxItem`, `GitExtensionsVisualParity.axaml:952-961`).
const COMBO_ITEM_HEIGHT: f32 = 15.0;

/// Project home page, shown in the About dialog.
pub const REPOSITORY_URL: &str = "https://github.com/AlessandroTelesca/gitextrust";
/// Where problems are reported.
pub const ISSUES_URL: &str = "https://github.com/AlessandroTelesca/gitextrust/issues";
/// Git Extensions' own pages, of the Help menu and the start page.
pub(crate) const TRANSLATE_URL: &str =
    "https://github.com/gitextensions/gitextensions/wiki/Translations";
pub(crate) const DONATE_URL: &str = "https://opencollective.com/gitextensions";

/// A folder shown in the browser list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// Folder name.
    pub name: String,
    /// Whether it contains a `.git` or looks like a bare repository.
    pub is_repo: bool,
}

/// `HEAD`, `objects/` and `refs/`: what git itself looks for. Only for the icon of the list.
fn looks_bare(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir()
}

/// Sub-folders of `dir` whose names start with `prefix` (hidden folders only when the prefix
/// starts with a dot), sorted case-insensitively. At most 2000 entries.
pub fn list_dirs(dir: &Path, prefix: &str) -> Vec<DirEntry> {
    let show_hidden = prefix.starts_with('.');
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<DirEntry> = read
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(prefix) || (name.starts_with('.') && !show_hidden) {
                return None;
            }
            let path = e.path();
            path.is_dir().then(|| DirEntry {
                is_repo: path.join(".git").exists() || looks_bare(&path),
                name,
            })
        })
        .take(2000)
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Split what the user typed into the folder to list and the name prefix to filter by.
pub fn split_typed(text: &str) -> (PathBuf, String) {
    let path = Path::new(text);
    if text.is_empty() || text.ends_with('/') || path.is_dir() && !text.ends_with('.') {
        // Typed a folder: list it fully.
        return (
            PathBuf::from(if text.is_empty() { "/" } else { text }),
            String::new(),
        );
    }
    let parent = path
        .parent()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
    let prefix = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    (parent, prefix)
}

/// A GE-like dialog window: a modal with a caption strip (`title`, close button), a frame and a
/// shadow around `add_contents`. Returns the contents' result and whether the user asked to close
/// (close button, Escape).
pub(crate) fn dialog<T>(
    ctx: &Context,
    id: &'static str,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    let modal = Modal::new(Id::unique(id));
    let (inner, close, _) = show_dialog(ctx, modal, id, title, width, add_contents);
    (inner, close)
}

/// [`dialog`] for content that changes its height under the pointer: it grows downwards, the top
/// edge stays where the dialog of `height_as_opened` was centred. `settled` is `false` while the
/// content is still to be read.
pub(crate) fn steady_dialog<T>(
    ctx: &Context,
    id: &'static str,
    title: &str,
    width: f32,
    settled: bool,
    add_contents: impl FnOnce(&mut Ui) -> T,
) -> (T, bool) {
    let key = Id::unique((id, "height_as_opened", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    // A height that was not used in the last passes is from an earlier opening.
    let height = ctx
        .data(|d| d.get_temp::<(f32, u64)>(key))
        .filter(|&(_, at)| pass.saturating_sub(at) <= 2)
        .map(|(height, _)| height);
    let mut modal = Modal::new(Id::unique(id));
    if let Some(height) = height {
        let top = ((ctx.content_rect().height() - height) / 2.0)
            .max(0.0)
            .round();
        let area = Modal::default_area(Id::unique(id)).anchor(Align2::CENTER_TOP, vec2(0.0, top));
        modal = modal.area(area);
    }
    let (inner, close, shown) = show_dialog(ctx, modal, id, title, width, add_contents);
    if settled {
        ctx.data_mut(|d| d.insert_temp(key, (height.unwrap_or(shown), pass)));
    }
    (inner, close)
}

/// What is remembered of an open dialog's width.
#[derive(Clone, Copy)]
struct Opened {
    /// How wide the content made it when it opened.
    width: f32,
    /// How wide the content was in the last pass.
    content: f32,
    /// How many passes the width was measured in.
    passes: u8,
    seen: u64,
}

/// The first pass of a new area only measures; the width is that of the second.
const MEASURED_PASSES: u8 = 2;

/// The dialog in `modal`; also how high it was.
fn show_dialog<T>(
    ctx: &Context,
    modal: Modal,
    id: &'static str,
    title: &str,
    width: f32,
    add_contents: impl FnOnce(&mut Ui) -> T,
) -> (T, bool, f32) {
    let frame = Frame::NONE
        .fill(palette().control_bg)
        .stroke(Stroke::new(1.0, palette().dialog_border))
        .shadow(Shadow {
            offset: [0, 4],
            blur: 18,
            spread: 0,
            color: palette().dialog_shadow,
        });
    let mut close_button = false;
    let screen = ctx.content_rect().size();
    // How wide the content made the dialog when it opened: a longer text of a translation does
    // that. Measured while the dialog is as wide as planned only, so that content which follows
    // the width cannot make it grow on and on.
    let key = Id::unique((id, "width_as_opened", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    // Not used in the last passes: from an earlier opening.
    let opened = ctx
        .data(|d| d.get_temp::<Opened>(key))
        .filter(|opened| pass.saturating_sub(opened.seen) <= 2);
    // A tooltip stays open while the pointer rests where its widget is, also with a dialog that
    // a key opened over that widget: forget where the pointer is until it moves. A click has
    // closed the tooltip already.
    if opened.is_none() && ctx.input(|i| i.pointer.time_since_last_click() > 1.0) {
        ctx.input_mut(|i| i.pointer = egui::PointerState::default());
    }
    let measuring = opened.is_none_or(|opened| opened.passes < MEASURED_PASSES);
    let natural = opened.map_or(width, |opened| opened.width).max(width);
    // A window too small for the dialog: it keeps the planned layout and scrolls.
    let narrow = screen.x < natural + 2.0;
    let wide = if measuring || narrow { width } else { natural };
    let scrolls = narrow || screen.y < SMALL_HEIGHT;
    // The caption follows what the content took in the last pass.
    let across = opened.map_or(wide, |opened| opened.content.max(wide));
    let mut used = wide;
    let modal = modal
        .frame(frame)
        .backdrop_color(Color32::TRANSPARENT)
        .show(ctx, |ui| {
            ui.set_width(wide.min(screen.x - 2.0));
            let size = vec2(across.min(screen.x - 2.0), CAPTION_HEIGHT);
            let (top, _) = ui.allocate_exact_size(size, Sense::hover());
            close_button = caption(ui, top, title, Id::unique((id, "close")));
            let content = |ui: &mut Ui| {
                let shown = Frame::NONE
                    .inner_margin(Margin::same(DIALOG_PADDING))
                    .show(ui, |ui| {
                        ui.set_width(wide - 2.0 * f32::from(DIALOG_PADDING));
                        add_contents(ui)
                    });
                (shown.inner, shown.response.rect.width())
            };
            let (inner, content_width) = if scrolls {
                let area = ScrollArea::both()
                    .id_salt((id, "small_window"))
                    .max_height(screen.y - CAPTION_HEIGHT - 2.0);
                widgets::scroll_area(ui, area, content).inner
            } else {
                content(ui)
            };
            used = content_width.max(width).round();
            inner
        });
    if (used.max(wide) - across).abs() > 0.5 {
        ctx.request_repaint();
    }
    let opened = match opened {
        Some(opened) if !measuring => Opened {
            seen: pass,
            content: used,
            ..opened
        },
        _ => Opened {
            width: used,
            content: used,
            passes: opened.map_or(0, |opened| opened.passes) + 1,
            seen: pass,
        },
    };
    ctx.data_mut(|d| d.insert_temp(key, opened));
    // Not `modal.should_close()`: a click beside the dialog would throw away what was typed.
    // Escape closes the top one only, and an open drop-down before it.
    let mut escape = modal.is_top_modal
        && !modal.any_popup_open
        && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    // An open folder list of this dialog goes first: it is told to close at the next frame.
    let layer = modal.response.layer_id;
    if escape
        && ctx.data(|d| d.get_temp::<u64>(list_shown(layer))) == Some(ctx.cumulative_pass_nr())
    {
        let pass = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| d.insert_temp(list_close(layer), pass));
        ctx.request_repaint();
        escape = false;
    }
    let close = close_button || escape || modal.response.should_close();
    let height = modal.response.rect.height();
    (modal.inner, close, height)
}

/// The width of a button of one line, with a 16 px icon or without, that is `least` wide: more
/// where a translation's word needs it. A row that gives the button less room than it takes pushes
/// every row below it further out.
pub(crate) fn button_width(ui: &Ui, text: &str, icon: bool, least: f32) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().text_color();
    let word = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let spacing = ui.spacing();
    let icon = if icon {
        16.0 + spacing.icon_spacing
    } else {
        0.0
    };
    least.max(word.size().x + icon + 2.0 * spacing.button_padding.x + 2.0)
}

/// `text` with a capital first letter: errors of gitext-git start in lower case. A command line
/// stays as it is typed.
pub(crate) fn sentence(text: &str) -> String {
    if text.starts_with("git ") {
        return text.to_owned();
    }
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The headers of the tab pages of a dialog, each with its value (`None`: not implemented), text
/// and tooltip. The one shown is joined to what is below: `line` draws the edge of the page beside
/// it, which a framed page has itself. `spinning`: something is being read or written. Returns
/// where the header of the shown page is.
pub(crate) fn tab_bar<T: Copy + PartialEq>(
    ui: &mut Ui,
    tabs: &[(Option<T>, &str, &str)],
    current: &mut T,
    spinning: bool,
    line: bool,
) -> Rect {
    let p = palette();
    let stroke = Stroke::new(1.0, p.tab_border);
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut selected_slot = Rect::NOTHING;
        for &(tab, text, tooltip) in tabs {
            let font = FontId::proportional(metrics::UI_FONT_SIZE);
            let color = if tab.is_some() && ui.is_enabled() {
                p.text
            } else {
                p.button_disabled_text
            };
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
            let size = vec2(galley.size().x + 16.0, metrics::DIALOG_BUTTON_HEIGHT);
            let sense = if tab.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (rect, response) = ui.allocate_exact_size(size, sense);
            if response.clicked()
                && let Some(tab) = tab
            {
                *current = tab;
            }
            let selected = tab == Some(*current);
            let enabled = tab.is_some() && ui.is_enabled();
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, text)
            });
            // The other tabs sit a little lower.
            let body = if selected {
                selected_slot = rect;
                rect
            } else {
                Rect::from_min_max(rect.min + vec2(0.0, 2.0), rect.max)
            };
            let fill = if selected {
                p.tab_selected_bg
            } else if enabled && response.hovered() {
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
                let inner = body.shrink(2.0);
                let stroke = Stroke::new(1.0, p.focus_border);
                painter.rect_stroke(inner, 0.0, stroke, StrokeKind::Inside);
            }
            let pos = pos2(rect.left() + 8.0, body.center().y - galley.size().y / 2.0);
            painter.galley(pos, galley, color);
            if !tooltip.is_empty() {
                response.on_hover_text(tooltip);
            }
        }
        if spinning {
            ui.add_space(6.0);
            ui.spinner();
        }
        selected_slot
    });
    let (slot, rect) = (row.inner, row.response.rect);
    if line {
        let y = rect.bottom() - 0.5;
        ui.painter().hline(rect.left()..=slot.left(), y, stroke);
        ui.painter()
            .hline(slot.right()..=ui.max_rect().right(), y, stroke);
    }
    slot
}

/// The caption strip. Returns `true` when the close button was clicked.
fn caption(ui: &mut Ui, rect: Rect, title: &str, close_id: Id) -> bool {
    let p = palette();
    ui.painter().rect_filled(rect, 0.0, p.dialog_caption_bg);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border),
    );
    // The title is a real label so that it shows up in the accessibility tree.
    let title_rect = Rect::from_min_max(
        pos2(rect.left() + 10.0, rect.top()),
        pos2(rect.right() - CLOSE_WIDTH, rect.bottom()),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(title_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            // A title with a long path must not make the dialog wider than planned.
            ui.add(egui::Label::new(RichText::new(title).color(p.text)).truncate());
        },
    );
    let close_rect = Rect::from_min_size(
        pos2(rect.right() - CLOSE_WIDTH, rect.top()),
        vec2(CLOSE_WIDTH, CAPTION_HEIGHT - 1.0),
    );
    let resp = ui.interact(close_rect, close_id, Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Close")));
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(close_rect, 0.0, p.close_hover_bg);
    }
    let color = if hovered { p.close_hover_fg } else { p.text };
    let c = close_rect.center();
    let stroke = Stroke::new(1.0, color);
    ui.painter()
        .line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
    ui.painter()
        .line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], stroke);
    resp.clicked()
}

/// The text of the parent folder of the typed path (with a trailing slash), if it has one.
fn parent_text(text: &str) -> Option<String> {
    let trimmed = text.trim().trim_end_matches('/');
    Path::new(trimmed).parent().map(slash)
}

/// What the open dialog decided.
#[derive(Debug)]
pub enum OpenOutcome {
    /// Still open.
    Pending,
    /// Closed without choosing.
    Cancelled,
    /// A valid repository was chosen.
    Chosen(RepoInfo),
}

fn text_of(dir: &Path) -> String {
    slash(dir)
}

/// The "Open repository" dialog state.
pub struct OpenDialog {
    text: String,
    error: Option<String>,
    folders: FolderBrowser,
    focus_field: bool,
    /// Folders offered by the drop-down of the "Directory:" combo.
    recent: Vec<String>,
    /// Whether the folder browser below the combo is shown ("Browse..." toggles it).
    browsing: bool,
}

impl OpenDialog {
    /// A dialog starting in `start` (the folder is shown with a trailing slash).
    pub fn new(start: &Path) -> Self {
        let mut text = start.to_string_lossy().into_owned();
        if !text.ends_with('/') {
            text.push('/');
        }
        Self {
            text,
            error: None,
            folders: FolderBrowser::default(),
            focus_field: true,
            recent: vec![text_of(start)],
            browsing: false,
        }
    }

    /// Add recently opened repositories to the drop-down of the "Directory:" combo
    /// (`FormOpenDirectory.GetDirectories`: the start folder first, then the history).
    #[must_use]
    pub fn with_recent<'a>(mut self, recent: impl IntoIterator<Item = &'a Path>) -> Self {
        for p in recent {
            let t = p.to_string_lossy().into_owned();
            if !self.recent.contains(&t) {
                self.recent.push(t);
            }
        }
        self
    }

    /// The current path text.
    pub fn text(&self) -> &str {
        &self.text
    }

    fn try_choose(&mut self) -> Option<RepoInfo> {
        let path = PathBuf::from(self.text.trim());
        match discover(&path) {
            Ok(info) => Some(info),
            Err(e) => {
                self.error = Some(crate::describe_open_error(&path, &e));
                None
            }
        }
    }

    /// Draw the dialog.
    pub fn show(&mut self, ctx: &Context) -> OpenOutcome {
        let mut outcome = OpenOutcome::Pending;
        let ((), close) = dialog(
            ctx,
            "open_repository_dialog",
            tr("Open repository"),
            OPEN_DIALOG_WIDTH,
            |ui| self.contents(ui, &mut outcome),
        );
        if close && matches!(outcome, OpenOutcome::Pending) {
            outcome = OpenOutcome::Cancelled;
        }
        outcome
    }

    fn contents(&mut self, ui: &mut Ui, outcome: &mut OpenOutcome) {
        let button_size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let mut enter = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let caption = ui
                .allocate_ui_with_layout(
                    vec2(70.0, metrics::DIALOG_BUTTON_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| ui.label(tr("Directory:")),
                )
                .inner;
            // One bordered control like GE's `ComboBox`: the arrow sits inside the field, at its
            // right edge, so the text keeps clear of it with a larger right margin.
            let field_w =
                (ui.available_width() - UP_BUTTON_WIDTH - BROWSE_BUTTON_WIDTH - 3.0 * 3.0)
                    .max(0.0)
                    .max(120.0 + COMBO_ARROW_WIDTH);
            let mut margin = widgets::TEXT_BOX_MARGIN;
            margin.right += COMBO_ARROW_WIDTH as i8;
            let field = ui
                .add_sized(
                    vec2(field_w, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.text)
                        .margin(margin)
                        .id(Id::unique("open_dialog_path")),
                )
                .labelled_by(caption.id);
            if std::mem::take(&mut self.focus_field) {
                crate::branch_dialogs::focus_selected(ui, &field, &self.text);
            }
            if field.changed() {
                self.error = None;
            }
            enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            self.combo_arrow(ui, field.rect);
            let up = ui.add_sized(
                vec2(UP_BUTTON_WIDTH, metrics::DIALOG_BUTTON_HEIGHT),
                egui::Button::image(icons::image(ui.ctx(), Icon::ArrowUp)),
            );
            let up = up.on_hover_text(tr("Go to parent directory..."));
            if up.clicked()
                && let Some(parent) = parent_text(&self.text)
            {
                self.text = parent;
                self.error = None;
            }
            let browse = ui.add_sized(
                vec2(BROWSE_BUTTON_WIDTH, metrics::DIALOG_BUTTON_HEIGHT),
                egui::Button::image_and_text(
                    icons::image(ui.ctx(), Icon::FileExplorer),
                    tr("Browse..."),
                ),
            );
            if browse.clicked() {
                self.browsing = !self.browsing;
            }
        });
        if self.browsing {
            ui.add_space(4.0);
            match self.folders.show(ui, &self.text, "open_dialog_list", 240.0) {
                Some(Picked::Folder(chosen)) => {
                    self.text = chosen;
                    self.error = None;
                }
                Some(Picked::Close) => self.browsing = false,
                None => {}
            }
        }
        if let Some(err) = &self.error {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(icons::image(ui.ctx(), Icon::Warning));
                ui.colored_label(palette().ref_remote_branch, err);
            });
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_sized(button_size, egui::Button::new(tr("Cancel")))
                .clicked()
            {
                *outcome = OpenOutcome::Cancelled;
            }
            let open = ui
                .add_sized(
                    vec2(button_size.x.max(100.0), button_size.y),
                    egui::Button::image_and_text(
                        icons::image(ui.ctx(), Icon::OpenRepo),
                        tr("Open"),
                    ),
                )
                .clicked()
                || enter;
            if open && let Some(info) = self.try_choose() {
                *outcome = OpenOutcome::Chosen(info);
            }
        });
    }

    /// The drop-down arrow of the combo box, listing the recent folders. It is drawn inside
    /// `field` (the text box), at its right edge, without a border of its own.
    fn combo_arrow(&mut self, ui: &mut Ui, field: Rect) {
        let popup_width = field.width();
        let rect = Rect::from_min_max(
            pos2(field.right() - COMBO_ARROW_WIDTH, field.top() + 1.0),
            pos2(field.right() - 1.0, field.bottom() - 1.0),
        );
        let resp = ui.interact(rect, Id::unique("open_dialog_combo_arrow"), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Recent folders"))
        });
        let p = palette();
        if resp.hovered() {
            ui.painter().rect_filled(rect, 0.0, p.button_hover_bg);
        }
        let c = rect.center();
        ui.painter().add(egui::Shape::convex_polygon(
            vec![
                c + vec2(-3.5, -1.5),
                c + vec2(3.5, -1.5),
                c + vec2(0.0, 2.0),
            ],
            p.text,
            Stroke::NONE,
        ));
        let mut pick = None;
        // The drop-down of GE's combo box (`GitExtensionsVisualParity.axaml:133-152`): as wide as
        // the control, white, a 1 px window-text border and no padding. `Popup::width` alone does
        // not do that: the popup shrinks to its contents, so they have to claim the width.
        Popup::from_toggle_button_response(&resp)
            .anchor(field)
            .close_behavior(PopupCloseBehavior::CloseOnClick)
            .width(popup_width)
            .frame(
                Frame::NONE
                    .fill(p.window_bg)
                    .stroke(Stroke::new(1.0, p.text)),
            )
            .show(|ui| {
                ui.set_width(popup_width - 2.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                for path in &self.recent {
                    if combo_item(ui, path, path == &self.text).clicked() {
                        pick = Some(path.clone());
                    }
                }
            });
        if let Some(path) = pick {
            self.text = path;
            self.error = None;
        }
    }
}

/// The folder list under a path field (GE opens the desktop's folder picker here, which this
/// program does not have). Clicking a folder descends into it.
#[derive(Default)]
pub(crate) struct FolderBrowser {
    /// The folders of the last listed path.
    listing: Option<(String, Vec<DirEntry>)>,
}

impl FolderBrowser {
    fn entries(&mut self, text: &str) -> &[DirEntry] {
        let stale = self.listing.as_ref().is_none_or(|(t, _)| t != text);
        if stale {
            let (dir, prefix) = split_typed(text);
            self.listing = Some((text.to_owned(), list_dirs(&dir, &prefix)));
        }
        self.listing.as_ref().map_or(&[], |(_, e)| e.as_slice())
    }

    /// Draw the folders of the path typed so far (`text`).
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        text: &str,
        id: &'static str,
        height: f32,
    ) -> Option<Picked> {
        if list_escaped(ui) {
            return Some(Picked::Close);
        }
        let mut go_to: Option<String> = None;
        let (dir, _) = split_typed(text);
        let entries = self.entries(text).to_vec();
        Frame::NONE
            .fill(palette().panel_bg)
            .stroke(Stroke::new(1.0, palette().control_border))
            .show(ui, |ui| {
                let area = ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(height)
                    .auto_shrink([false, false]);
                gitext_ui::widgets::scroll_area(ui, area, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if let Some(parent) = dir.parent()
                        && folder_row(ui, "..", Icon::FolderOpen, false).clicked()
                    {
                        go_to = Some(slash(parent));
                    }
                    for e in &entries {
                        let icon = if e.is_repo {
                            Icon::OpenRepo
                        } else {
                            Icon::FolderClosed
                        };
                        if folder_row(ui, &e.name, icon, e.is_repo).clicked() {
                            go_to = Some(slash(&dir.join(&e.name)));
                        }
                    }
                });
            });
        go_to.map(Picked::Folder)
    }
}

/// What happened to a folder list.
pub(crate) enum Picked {
    /// A folder was clicked: its path, ending in `/`.
    Folder(String),
    /// Escape was pressed: the list closes, the dialog stays.
    Close,
}

/// Say that a list which Escape closes before its dialog is drawn now. `true`: Escape was just
/// pressed for it.
pub(crate) fn list_escaped(ui: &Ui) -> bool {
    let layer = ui.layer_id();
    let pass = ui.ctx().cumulative_pass_nr();
    let escaped = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<u64>(list_close(layer)));
    if escaped.is_some_and(|at| pass <= at + 2) {
        return true;
    }
    ui.ctx()
        .data_mut(|d| d.insert_temp(list_shown(layer), pass));
    false
}

/// The pass a folder list of the dialog on `layer` was last drawn in.
fn list_shown(layer: LayerId) -> Id {
    Id::unique(("folder_list_shown", layer))
}

/// The pass in which Escape was pressed for that list.
fn list_close(layer: LayerId) -> Id {
    Id::unique(("folder_list_close", layer))
}

fn slash(p: &Path) -> String {
    let mut s = p.to_string_lossy().into_owned();
    if !s.ends_with('/') {
        s.push('/');
    }
    s
}

/// One row of the combo box drop-down. Hovered and selected rows are filled across the whole
/// width in the system highlight colours (`GitExtensionsVisualParity.axaml:966-976`); the text is
/// inset like the text of the field, and clipped when it is too long.
pub(crate) fn combo_item(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        vec2(ui.available_width(), COMBO_ITEM_HEIGHT),
        Sense::click(),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, text)
    });
    let p = palette();
    let color = if selected || resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.accent);
        p.text_on_selection
    } else {
        p.text
    };
    // The popup's 1 px border is part of the field's left text inset.
    let inset = f32::from(widgets::TEXT_BOX_MARGIN.left) - 1.0;
    ui.painter().with_clip_rect(rect).text(
        pos2(rect.left() + inset, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        FontId::proportional(metrics::UI_FONT_SIZE),
        color,
    );
    resp
}

fn folder_row(ui: &mut Ui, name: &str, icon: Icon, bold: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::click());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("folder {name}"))
    });
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, palette().toolbar_hover_bg);
    }
    let icon_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 2.0, rect.center().y - 8.0),
        vec2(16.0, 16.0),
    );
    icons::image(ui.ctx(), icon).paint_at(ui, icon_rect);
    let family = if bold {
        gitext_ui::fonts::bold_family()
    } else {
        egui::FontFamily::Proportional
    };
    ui.painter().text(
        egui::pos2(icon_rect.right() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::new(metrics::UI_FONT_SIZE, family),
        palette().text,
    );
    resp
}

/// The About dialog. Returns `true` when closed.
pub fn about(ctx: &Context) -> bool {
    let (ok, close) = dialog(ctx, "about_dialog", tr("About GitExtRust"), 420.0, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new(crate::APP_TITLE)
                    .font(FontId::new(16.0, gitext_ui::fonts::bold_family()))
                    .color(palette().text),
            );
            ui.label(trf("Version {0}", &[&env!("CARGO_PKG_VERSION")]));
            ui.add_space(8.0);
            ui.label(tr("A Rust rewrite of the Git Extensions revision browser."));
            ui.add_space(8.0);
            ui.label(tr("License: GPL-3.0-only"));
            ui.label(trf("Source: {0}", &[&REPOSITORY_URL]));
            ui.add_space(8.0);
        });
        ui.label(tr("Based on Git Extensions (https://gitextensions.github.io), whose look, layout and behaviour this program follows."));
        ui.add_space(10.0);
        ok_button(ui, "about_dialog")
    });
    if ok || close {
        restore_focus(ctx, "about_dialog");
    }
    ok || close
}

/// Whether no widget of the dialog that `ui` draws has the keyboard. The focus may still be on a
/// widget of the window under it, which the dialog does not count.
pub(crate) fn nothing_focused(ui: &Ui) -> bool {
    !Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.focused()).is_none_or(|id| {
            ui.ctx()
                .read_response(id)
                .is_none_or(|r| r.layer_id != ui.layer_id())
        })
}

/// Where a box keeps what had the keyboard before it took it.
fn focus_before(ctx: &Context, dialog: &str) -> Id {
    Id::unique(("focus_before", ctx.viewport_id(), dialog))
}

/// Give the default button of the box `dialog` the keyboard, so that Enter presses it (and Tab
/// moves on from it).
pub(crate) fn default_focus(ui: &Ui, button: &egui::Response, dialog: &str) {
    // The first pass of a new window only measures it, and takes no focus.
    if ui.is_sizing_pass() || !button.enabled() || !nothing_focused(ui) {
        return;
    }
    if let Some(before) = ui.memory(|m| m.focused()) {
        let key = focus_before(ui.ctx(), dialog);
        ui.data_mut(|d| d.insert_temp(key, before));
    }
    button.request_focus();
}

/// The box `dialog` closes: hand the keyboard back.
fn restore_focus(ctx: &Context, dialog: &str) {
    let key = focus_before(ctx, dialog);
    let before = ctx.data_mut(|d| {
        let before = d.get_temp::<Id>(key);
        d.remove::<Id>(key);
        before
    });
    if let Some(before) = before {
        ctx.memory_mut(|m| m.request_focus(before));
    }
}

/// The right-aligned OK button of the dialog `dialog`, its default; `true` when clicked.
fn ok_button(ui: &mut Ui, dialog: &str) -> bool {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let size = vec2(
            metrics::DIALOG_BUTTON_MIN_WIDTH,
            metrics::DIALOG_BUTTON_HEIGHT,
        );
        let ok = ui.add_sized(size, egui::Button::new(tr("OK")));
        default_focus(ui, &ok, dialog);
        ok.clicked()
    })
    .inner
}

/// A message box with an OK button. Returns `true` when closed.
pub fn message(ctx: &Context, title: &str, text: &str, icon: Icon) -> bool {
    let (ok, close) = dialog(ctx, "message_dialog", title, 420.0, |ui| {
        ui.horizontal_top(|ui| {
            ui.add(icons::image(ui.ctx(), icon));
            ui.add_space(6.0);
            widgets::scroll_area(
                ui,
                ScrollArea::vertical()
                    .max_height(260.0)
                    .auto_shrink([false, true]),
                |ui| ui.add(egui::Label::new(text).wrap()),
            );
        });
        ui.add_space(10.0);
        ok_button(ui, "message_dialog")
    });
    if ok || close {
        restore_focus(ctx, "message_dialog");
    }
    ok || close
}

/// The box shown while a git command runs; it blocks everything else.
pub(crate) fn progress(ctx: &Context, text: &str) {
    // Nothing closes it but the end of the command.
    let _ = dialog(ctx, "progress_dialog", tr("Git Extensions"), 300.0, |ui| {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(text);
        });
    });
}

/// A question with its `buttons` (label, enabled) and optionally a check box. `None` while it is
/// open, then `Some` with the index of the clicked button, or `Some(None)` if it was closed.
/// Long texts scroll; long labels get a button per line. Enter presses the button `default`
/// (GE's `AcceptButton`), Escape closes.
#[allow(clippy::too_many_arguments)]
pub(crate) fn choose(
    ctx: &Context,
    title: &str,
    text: &str,
    icon: Icon,
    check: Option<(&str, &mut bool)>,
    buttons: &[(&str, bool)],
    default: usize,
) -> Option<Option<usize>> {
    let stacked = buttons
        .iter()
        .any(|(label, _)| tr(label).chars().count() > 16);
    let mut picked = None;
    let ((), close) = dialog(ctx, "choice_dialog", title, 420.0, |ui| {
        ui.horizontal_top(|ui| {
            ui.add(icons::image(ui.ctx(), icon));
            ui.add_space(6.0);
            widgets::scroll_area(
                ui,
                ScrollArea::vertical()
                    .max_height(260.0)
                    .auto_shrink([false, true]),
                |ui| ui.add(egui::Label::new(text).wrap()),
            );
        });
        if let Some((label, value)) = check {
            ui.add_space(6.0);
            ui.checkbox(value, label);
        }
        ui.add_space(10.0);
        let mut button = |ui: &mut Ui, index: usize, width: f32| {
            let (label, enabled) = buttons[index];
            let size = vec2(width, metrics::DIALOG_BUTTON_HEIGHT);
            let button = egui::Button::new(tr(label)).min_size(size);
            let response = ui.add_enabled(enabled, button);
            if index == default {
                default_focus(ui, &response, "choice_dialog");
            }
            if response.clicked() {
                picked = Some(index);
            }
        };
        if stacked {
            ui.spacing_mut().item_spacing.y = 6.0;
            for index in 0..buttons.len() {
                button(ui, index, ui.available_width());
            }
        } else {
            // A row of its own height: the label is centred in the button, and the dialog does
            // not grow.
            let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                for index in (0..buttons.len()).rev() {
                    button(ui, index, metrics::DIALOG_BUTTON_MIN_WIDTH);
                }
            });
        }
    });
    let answer = picked.map(Some).or_else(|| close.then_some(None));
    if answer.is_some() {
        restore_focus(ctx, "choice_dialog");
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_starts_with_a_capital_but_a_command_does_not() {
        assert_eq!(sentence("cannot do it"), "Cannot do it");
        assert_eq!(sentence("git push failed"), "git push failed");
        assert_eq!(sentence("gitk is missing"), "Gitk is missing");
        assert_eq!(sentence(""), "");
    }

    #[test]
    fn typed_path_splits_into_folder_and_prefix() {
        assert_eq!(split_typed(""), (PathBuf::from("/"), String::new()));
        assert_eq!(
            split_typed("/usr/"),
            (PathBuf::from("/usr/"), String::new())
        );
        assert_eq!(split_typed("/usr"), (PathBuf::from("/usr"), String::new()));
        assert_eq!(
            split_typed("/usr/li"),
            (PathBuf::from("/usr"), "li".to_owned())
        );
        assert_eq!(
            split_typed("/definitely/not/there"),
            (PathBuf::from("/definitely/not"), "there".to_owned())
        );
    }

    #[test]
    fn parent_text_goes_one_folder_up() {
        assert_eq!(parent_text("/home/a/b/").as_deref(), Some("/home/a/"));
        assert_eq!(parent_text("/home/a/b").as_deref(), Some("/home/a/"));
        assert_eq!(parent_text("/home").as_deref(), Some("/"));
        assert_eq!(parent_text("/"), None);
    }

    #[test]
    fn listing_filters_by_prefix_and_hides_dot_folders() {
        let dir = std::env::temp_dir().join(format!("gitextrust-dlg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["alpha/.git", "beta", ".hidden", "Alps"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("file.txt"), "x").unwrap();
        let all = list_dirs(&dir, "");
        let names: Vec<_> = all.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Alps", "beta"]);
        assert!(all.iter().find(|e| e.name == "alpha").unwrap().is_repo);
        assert_eq!(list_dirs(&dir, "al").len(), 1);
        assert_eq!(list_dirs(&dir, ".").len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
