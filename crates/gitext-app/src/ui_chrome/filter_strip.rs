//! GE's second toolbar, the filters (`UserControls/FilterToolBar.axaml`), and its `»` overflow
//! drop-down.

use egui::{
    Align2, Id, Key, Popup, PopupCloseBehavior, Rect, Response, Role, Sense, Stroke, StrokeKind,
    Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use gitext_git::{RefKind, RefsSnapshot};
use gitext_i18n::tr;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use super::menu_widgets::{menu_check, menu_item, menu_separator, popup_style, submenu};
use super::split_button::{SPLIT_ARROW_WIDTH, paint_split_button, split_button};
use super::ui_font;
use crate::Action;
use crate::branch_dialogs::{combo_arrow, combo_popup};
use crate::filter_ops::{BranchTypes, FilterBox, FilterCommand, FilterState};
use crate::revision_filter::BranchMode;

/// Height of the combo/text boxes of the filter strip (`ItemHeight="23"`, `FilterToolBar.axaml`).
const FILTER_BOX_HEIGHT: f32 = 23.0;
/// Width of the filter combo boxes (`Width="100"`, `FilterToolBar.axaml:79,114`).
const FILTER_BOX_WIDTH: f32 = 100.0;
/// Width of their drop-down lists.
const DROP_DOWN_WIDTH: f32 = 300.0;

/// GE's `TranslatedStrings.NoResultsFound`.
const NO_RESULTS: &str = "<No results found>";

/// The entries of the revision filter box that are there from the start (GE's presets).
const PRESETS: [&str; 3] = [
    "--invert-grep --grep=\"EXCLUDE_COMMIT_MESSAGE_REGEX_PATTERN\"",
    "--perl-regexp --author=\"^(?!.*EXCLUDE_AUTHOR_REGEX_PATTERN)\"",
    "--exclude=refs/remotes/EXCLUDE_REMOTE_REGEX_PATTERN",
];

/// A caption of the filter strip ("Branches:", "Filter:").
fn filter_label(ui: &mut Ui, text: &str, tooltip: &str) {
    ui.add_space(3.0);
    ui.label(text).on_hover_text(tooltip);
    ui.add_space(3.0);
}

/// A toolbar button that stays pressed while what it switches is on.
fn toggle(ui: &mut Ui, icon: Icon, tooltip: &str, on: bool) -> bool {
    let response = widgets::toolbar_toggle_button(ui, icon, None, tooltip, on);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, tooltip));
    response.clicked()
}

fn command(actions: &mut Vec<Action>, command: FilterCommand) {
    actions.push(Action::Filter(command));
}

/// An entry of a drop-down of the strip.
fn entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    (text, shortcut): (&str, &str),
    enabled: bool,
    wanted: FilterCommand,
    actions: &mut Vec<Action>,
) {
    if menu_item(ui, icon, text, Some(shortcut), enabled).clicked() {
        command(actions, wanted);
        ui.close();
    }
}

/// The drop-down of the advanced filter button.
fn advanced_menu(ui: &mut Ui, state: &FilterState, actions: &mut Vec<Action>) {
    let path = !state.filters.path.get().is_empty();
    let text = (tr("Reset path filter"), "Ctrl+Shift+H");
    entry(ui, None, text, path, FilterCommand::ResetPath, actions);
    let any = state.filters.has_filter();
    let text = (tr("Reset revision filters"), "Ctrl+Shift+I");
    entry(ui, None, text, any, FilterCommand::ResetAll, actions);
    menu_separator(ui);
    let text = (tr("Advanced filter"), "Ctrl+I");
    entry(ui, None, text, true, FilterCommand::Dialog, actions);
}

/// GE's split button: with a filter set, a click opens the menu instead of the dialog, and the
/// icon warns.
fn advanced_button(ui: &mut Ui, state: &FilterState, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let filtered = state.filters.has_filter();
    let icon = if filtered {
        Icon::FunnelExclamation
    } else {
        Icon::FunnelPencil
    };
    let width = metrics::TOOLBAR_SPLIT_BUTTON_WIDTH;
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("advanced_filter");
    let summary = state.filters.summary();
    let tooltip = if summary.is_empty() {
        tr("Advanced filter (Ctrl+I)")
    } else {
        &summary
    };
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Advanced filter")));
    let arrow = ui.interact(arrow_rect, id.with("arrow"), Sense::click());
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("Advanced filter options")));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, icon, None, shown);
    if main.clicked() {
        if filtered {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&arrow));
        } else {
            command(actions, FilterCommand::Dialog);
        }
    }
    Popup::menu(&arrow)
        .style(popup_style)
        .show(|ui| advanced_menu(ui, state, actions));
}

fn branches_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    for (icon, text, keys, mode) in [
        (
            Icon::BranchLocal,
            tr("All branches"),
            "Ctrl+Shift+A",
            BranchMode::All,
        ),
        (
            Icon::BranchFilter,
            tr("Current branch only"),
            "Ctrl+Shift+U",
            BranchMode::Current,
        ),
        (
            Icon::BranchFilter,
            tr("Filtered branches"),
            "Ctrl+Shift+T",
            BranchMode::Filtered,
        ),
    ] {
        let wanted = FilterCommand::Branches(mode);
        entry(ui, Some(icon), (text, keys), true, wanted, actions);
    }
}

fn branch_type_menu(ui: &mut Ui, types: &mut BranchTypes) {
    for (text, on) in [
        (tr("Local"), &mut types.local),
        (tr("Remote"), &mut types.remote),
        (tr("Tag"), &mut types.tag),
    ] {
        if menu_check(ui, text, *on).clicked() {
            *on = !*on;
            ui.close();
        }
    }
}

fn filter_type_menu(ui: &mut Ui, state: &mut FilterState, actions: &mut Vec<Action>) {
    let apply = !state.revision_text.trim().is_empty();
    let types = &mut state.types;
    for (text, on) in [
        (tr("Commit message"), &mut types.message),
        (tr("Committer"), &mut types.committer),
        (tr("Author"), &mut types.author),
        (tr("Diff contains (SLOW)"), &mut types.diff_content),
    ] {
        if menu_check(ui, text, *on).clicked() {
            *on = !*on;
            // As GE, at once if there is something to search for.
            if apply {
                command(actions, FilterCommand::ApplyRevisionText);
            }
            ui.close();
        }
    }
}

/// The refs whose names hold what is typed, of the checked kinds (all if none is checked).
fn suggestions(refs: Option<&RefsSnapshot>, types: BranchTypes, typed: &str) -> Vec<String> {
    let any = !(types.local || types.remote || types.tag);
    let typed = typed.to_lowercase();
    let mut names: Vec<String> = refs
        .into_iter()
        .flat_map(|refs| &refs.refs)
        .filter(|r| {
            any || match r.kind {
                RefKind::LocalBranch => types.local,
                RefKind::RemoteBranch => types.remote,
                RefKind::Tag => types.tag,
                _ => false,
            }
        })
        .map(|r| r.short_name())
        .filter(|name| name.to_lowercase().contains(&typed))
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        names.push(tr(NO_RESULTS).to_owned());
    }
    names
}

fn box_text(state: &mut FilterState, which: FilterBox) -> &mut String {
    match which {
        FilterBox::Branch => &mut state.branch_text,
        FilterBox::Revision => &mut state.revision_text,
    }
}

/// The text field of a filter box, in `rect`: it takes the keyboard when a hotkey asks, and
/// reports Enter. The second field of the result tells whether Enter was pressed.
fn text_field(
    ui: &mut Ui,
    rect: Rect,
    state: &mut FilterState,
    which: FilterBox,
    actions: &mut Vec<Action>,
) -> (Response, bool) {
    let (name, tooltip, apply) = match which {
        FilterBox::Branch => (
            tr("Branch filter"),
            tr("Branch filter"),
            FilterCommand::ApplyBranchText,
        ),
        FilterBox::Revision => (
            tr("Revision filter"),
            tr("Text filter (Ctrl+E)"),
            FilterCommand::ApplyRevisionText,
        ),
    };
    // A child, which does not move the toolbar's cursor.
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    let edit = widgets::text_box_frameless(box_text(state, which))
        .id(Id::unique(("filter_box", name)))
        .desired_width(f32::INFINITY);
    let field = child.add_sized(rect.size(), edit);
    ui.ctx()
        .accesskit_node_builder(field.id, |node| node.set_label(name));
    let field = field.on_hover_text(tooltip);
    if state.focus == Some(which) {
        state.focus = None;
        field.request_focus();
    }
    if field.has_focus() {
        state.focused = Some(which);
    }
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if enter {
        command(actions, apply);
    }
    (field, enter)
}

/// The white field of a filter box with its 1 px border.
fn paint_box(ui: &Ui, rect: Rect) {
    let p = palette();
    // The disabled border cannot be seen on the dark window.
    let border = if ui.is_enabled() || p.dark {
        p.control_border
    } else {
        p.button_disabled_border
    };
    ui.painter().rect_filled(rect, 0.0, p.window_bg);
    ui.painter()
        .rect_stroke(rect, 0.0, Stroke::new(1.0, border), StrokeKind::Inside);
}

/// A combo box of the strip: a text field in GE's frame and the arrow of its list.
fn filter_box(
    ui: &mut Ui,
    state: &mut FilterState,
    which: FilterBox,
    refs: Option<&RefsSnapshot>,
    actions: &mut Vec<Action>,
) {
    let (slot, _) = ui.allocate_exact_size(
        vec2(FILTER_BOX_WIDTH, metrics::TOOLBAR_HEIGHT),
        Sense::hover(),
    );
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(FILTER_BOX_WIDTH, FILTER_BOX_HEIGHT),
    );
    paint_box(ui, rect);
    let (id, list_name) = match which {
        FilterBox::Branch => ("branch_filter_list", tr("Branch filter suggestions")),
        FilterBox::Revision => ("revision_filter_list", tr("Revision filter history")),
    };
    let arrow = combo_arrow(ui, rect, Id::unique(id), list_name);
    let text_rect = Rect::from_min_max(rect.min, pos2(arrow.rect.left(), rect.max.y)).shrink(1.0);
    let (field, enter) = text_field(ui, text_rect, state, which, actions);
    let popup_id = Popup::default_response_id(&arrow);
    // GE offers the branches while a name is typed.
    if which == FilterBox::Branch && field.changed() {
        Popup::open_id(ui.ctx(), popup_id);
    }
    if enter {
        Popup::close_id(ui.ctx(), popup_id);
    }
    if !Popup::is_id_open(ui.ctx(), popup_id) && !arrow.clicked() {
        return;
    }
    let items = match which {
        FilterBox::Branch => suggestions(refs, state.branch_types, &state.branch_text),
        FilterBox::Revision => {
            let history = state.prefs.revision_filters.iter().cloned();
            history.chain(PRESETS.map(str::to_owned)).collect()
        }
    };
    let anchor = Rect::from_min_size(rect.min, vec2(DROP_DOWN_WIDTH, rect.height()));
    let popup = Popup::from_toggle_button_response(&arrow);
    if let Some(picked) = combo_popup(popup, anchor, &items, None, false) {
        let picked = items[picked].clone();
        // Picking does not filter: Enter does, as in GE.
        let text = box_text(state, which);
        if picked == tr(NO_RESULTS) {
            text.clear();
        } else {
            *text = picked;
        }
        state.focus = Some(which);
    }
}

/// A filter box in the `»` drop-down, without a list: only one drop-down can be open.
fn overflow_box(
    ui: &mut Ui,
    state: &mut FilterState,
    which: FilterBox,
    label: &str,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        ui.add_space(28.0);
        ui.label(label);
        let size = vec2(160.0, FILTER_BOX_HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        paint_box(ui, rect);
        if text_field(ui, rect.shrink(1.0), state, which, actions).1 {
            ui.close();
        }
    });
}

/// The `»` drop-down: what does not fit in the window.
fn overflow(ui: &mut Ui, state: &mut FilterState, branch_fits: bool, actions: &mut Vec<Action>) {
    if !branch_fits {
        advanced_menu(ui, state, actions);
        if menu_check(ui, tr("Show reflog"), state.filters.reflog).clicked() {
            command(actions, FilterCommand::ToggleReflog);
            ui.close();
        }
        submenu(ui, Some(Icon::BranchLocal), tr("Show branches"), |ui| {
            branches_menu(ui, actions);
        });
        overflow_box(ui, state, FilterBox::Branch, tr("Branches:"), actions);
        submenu(ui, Some(Icon::EditFilter), tr("Branch type"), |ui| {
            branch_type_menu(ui, &mut state.branch_types);
        });
        menu_separator(ui);
    }
    overflow_box(ui, state, FilterBox::Revision, tr("Filter:"), actions);
    submenu(ui, Some(Icon::EditFilter), tr("Filter type"), |ui| {
        filter_type_menu(ui, state, actions);
    });
    let on = state.filters.first_parent;
    if menu_check(ui, tr("Show only first parent"), on).clicked() {
        command(actions, FilterCommand::ToggleFirstParent);
        ui.close();
    }
}

/// GE's second toolbar: advanced filter, reflog, branch filter, text filter and first parent.
/// Groups that do not fit are listed by the `»` overflow button, like the C# `NativeToolStrip`
/// does.
pub(super) fn filter_strip(
    ui: &mut Ui,
    state: &mut FilterState,
    refs: Option<&RefsSnapshot>,
    actions: &mut Vec<Action>,
) {
    const GROUP_BRANCH: f32 = 32.0 + 23.0 + 32.0 + 60.0 + FILTER_BOX_WIDTH + 32.0;
    const GROUP_TEXT: f32 = 6.0 + 40.0 + FILTER_BOX_WIDTH + 32.0 + 23.0;
    const OVERFLOW_WIDTH: f32 = 20.0;
    state.focused = None;
    // Items past the edge widen `max_rect`, not what is visible.
    let edge = ui.max_rect().right().min(ui.clip_rect().right());
    // The `»` button takes its room from the groups once it is needed.
    let reserved = if ui.available_width() >= GROUP_BRANCH + GROUP_TEXT {
        0.0
    } else {
        OVERFLOW_WIDTH
    };
    let branch_fits = ui.available_width() >= GROUP_BRANCH + reserved;
    let enabled = ui.is_enabled();
    if branch_fits {
        advanced_button(ui, state, actions);
        let tooltip = tr("Show reflog (Ctrl+Shift+L)");
        if toggle(ui, Icon::Book, tooltip, state.filters.reflog) {
            command(actions, FilterCommand::ToggleReflog);
        }
        let mode = state.filters.branch_mode();
        let icon = match mode {
            BranchMode::All => Icon::BranchLocal,
            BranchMode::Current | BranchMode::Filtered => Icon::BranchFilter,
        };
        let button = split_button(ui, icon, None, mode.tooltip());
        Popup::menu(&button)
            .style(popup_style)
            .show(|ui| branches_menu(ui, actions));
        filter_label(ui, tr("Branches:"), tr("Branch filter"));
        filter_box(ui, state, FilterBox::Branch, refs, actions);
        let button = split_button(ui, Icon::EditFilter, None, tr("Branch type"));
        Popup::menu(&button)
            .style(popup_style)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| branch_type_menu(ui, &mut state.branch_types));
    }
    let text_fits = branch_fits && ui.available_width() >= GROUP_TEXT + reserved;
    if text_fits {
        widgets::toolbar_separator(ui);
        filter_label(ui, tr("Filter:"), tr("Text filter (Ctrl+E)"));
        filter_box(ui, state, FilterBox::Revision, refs, actions);
        let button = split_button(ui, Icon::EditFilter, None, tr("Filter type"));
        Popup::menu(&button)
            .style(popup_style)
            .show(|ui| filter_type_menu(ui, state, actions));
        let on = state.filters.first_parent;
        let tooltip = tr("Show only first parent (Ctrl+Shift+S)");
        if toggle(ui, Icon::ShowOnlyFirstParent, tooltip, on) {
            command(actions, FilterCommand::ToggleFirstParent);
        }
        return;
    }
    // At the right end. In a narrow window it takes the place of the button cut off there.
    let rect = Rect::from_min_size(
        pos2(
            edge - OVERFLOW_WIDTH,
            ui.max_rect().center().y - metrics::TOOLBAR_BUTTON_HEIGHT / 2.0,
        ),
        vec2(OVERFLOW_WIDTH, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let button = ui.interact(rect, ui.scope_id().with("overflow"), Sense::click());
    button.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tr("More toolbar items")));
    let p = palette();
    let hot = enabled && (button.hovered() || button.has_focus());
    let bg = if hot { p.toolbar_hover_bg } else { p.window_bg };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        "»",
        ui_font(),
        if enabled {
            p.text
        } else {
            p.button_disabled_text
        },
    );
    Popup::menu(&button)
        .style(popup_style)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| overflow(ui, state, branch_fits, actions));
}
