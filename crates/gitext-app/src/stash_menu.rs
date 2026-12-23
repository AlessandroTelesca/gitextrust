//! Where the stash actions are reached from in the main window: the toolbar's split button, the
//! Commands menu, the hotkeys and the menus of the side panel, and what runs them.

use std::sync::Arc;

use egui::{
    Context, InputState, Key, Modifiers, Popup, Rect, Role, Sense, Ui, ViewportId, WidgetInfo, vec2,
};
use gitext_git::{SaveStash, Stash};
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use crate::stash_ops::{Outcome, StashCommand, StashRequest, StashStart};
use crate::ui_chrome::{
    SPLIT_ARROW_WIDTH, menu_item, menu_separator, paint_split_button, popup_style,
};
use crate::{Action, Dialog, GitExtApp};

const STASH: &str = "Ctrl+Alt+Up";
const STASH_STAGED: &str = "Ctrl+Shift+Alt+Up";
const STASH_POP: &str = "Ctrl+Alt+Down";

fn entry(
    ui: &mut Ui,
    icon: Option<Icon>,
    text: &str,
    shortcut: Option<&str>,
    command: StashCommand,
    actions: &mut Vec<Action>,
) {
    if menu_item(ui, icon, text, shortcut, true).clicked() {
        actions.push(Action::Stash(command));
        ui.close();
    }
}

/// GE's stash split button: the button opens the Stash window, the arrow the quick actions.
/// `count`: the number of stashes, if it is to be shown.
pub(crate) fn toolbar_button(ui: &mut Ui, count: Option<usize>, actions: &mut Vec<Action>) {
    let enabled = ui.is_enabled();
    let galley = count.map(|n| {
        let font = egui::FontId::proportional(metrics::UI_FONT_SIZE);
        ui.painter()
            .layout_no_wrap(format!("({n})"), font, egui::Color32::PLACEHOLDER)
    });
    let width = match &galley {
        Some(g) => 3.0 + metrics::ICON_SIZE + 3.0 + g.size().x.ceil() + 4.0 + SPLIT_ARROW_WIDTH,
        None => metrics::TOOLBAR_SPLIT_BUTTON_WIDTH,
    };
    let (slot, _) = ui.allocate_exact_size(vec2(width, metrics::TOOLBAR_HEIGHT), Sense::hover());
    let rect = Rect::from_min_size(
        slot.min + vec2(0.0, 1.0),
        vec2(width, metrics::TOOLBAR_BUTTON_HEIGHT),
    );
    let (main_rect, arrow_rect) = rect.split_left_right_at_x(rect.right() - SPLIT_ARROW_WIDTH);
    let id = ui.scope_id().with("stash_button");
    let tooltip = "Manage stashes";
    let main = ui
        .interact(main_rect, id, Sense::click())
        .on_hover_text(tooltip);
    main.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tooltip));
    let arrow = ui
        .interact(arrow_rect, id.with("arrow"), Sense::click())
        .on_hover_text("Stash options");
    arrow.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, "Stash options"));
    let shown = if arrow.hovered() || arrow.is_pointer_button_down_on() {
        &arrow
    } else {
        &main
    };
    paint_split_button(ui, rect, Icon::Stash, galley, shown);
    if main.clicked() {
        actions.push(Action::Stash(StashCommand::Window(StashStart::Newest)));
    }
    Popup::menu(&arrow).style(popup_style).show(|ui| {
        let stash = Some(Icon::Stash);
        entry(
            ui,
            stash,
            "Stash",
            Some(STASH),
            StashCommand::Stash,
            actions,
        );
        let staged = StashCommand::StashStaged;
        entry(
            ui,
            None,
            "Stash staged",
            Some(STASH_STAGED),
            staged,
            actions,
        );
        let pop = StashCommand::PopLatest;
        entry(ui, None, "Stash pop", Some(STASH_POP), pop, actions);
        let apply = StashCommand::ApplyLatest;
        entry(ui, None, "Stash apply latest", None, apply, actions);
        menu_separator(ui);
        let manage = StashCommand::Window(StashStart::Newest);
        entry(ui, None, "Manage stashes...", None, manage, actions);
        let create = StashCommand::Window(StashStart::WorkTree);
        entry(ui, None, "Create a stash...", None, create, actions);
    });
}

/// "Manage stashes..." of the Commands menu.
pub(crate) fn commands_item(ui: &mut Ui, has_repo: bool, actions: &mut Vec<Action>) {
    if menu_item(ui, Some(Icon::Stash), "Manage stashes...", None, has_repo).clicked() {
        actions.push(Action::Stash(StashCommand::Window(StashStart::Newest)));
        ui.close();
    }
}

/// GE's hotkeys. They have to be taken before those of push and pull, whose Ctrl+Up and
/// Ctrl+Down also match with Alt.
pub(crate) fn hotkeys(i: &mut InputState, actions: &mut Vec<Action>) {
    let alt = Modifiers::COMMAND | Modifiers::ALT;
    for (modifiers, key, command) in [
        (
            alt | Modifiers::SHIFT,
            Key::ArrowUp,
            StashCommand::StashStaged,
        ),
        (alt, Key::ArrowUp, StashCommand::Stash),
        (alt, Key::ArrowDown, StashCommand::PopLatest),
    ] {
        if i.consume_key(modifiers, key) {
            actions.push(Action::Stash(command));
        }
    }
}

/// The menu of the side panel's "Stashes" node.
pub(crate) fn root_menu(ui: &mut Ui, actions: &mut Vec<Action>) {
    entry(
        ui,
        Some(Icon::Stash),
        "Stash",
        Some(STASH),
        StashCommand::Stash,
        actions,
    );
    let staged = StashCommand::StashStaged;
    entry(
        ui,
        None,
        "Stash staged",
        Some(STASH_STAGED),
        staged,
        actions,
    );
    let manage = StashCommand::Window(StashStart::Newest);
    entry(ui, None, "Manage stashes...", None, manage, actions);
}

/// The menu of one stash in the side panel.
pub(crate) fn node_menu(ui: &mut Ui, stash: &Stash, actions: &mut Vec<Action>) {
    let open = StashCommand::Window(StashStart::Stash(stash.id));
    entry(ui, Some(Icon::Stash), "Open stash", None, open, actions);
    let apply = StashCommand::Apply(stash.clone());
    entry(ui, None, "Apply stash", None, apply, actions);
    let pop = StashCommand::Pop(stash.clone());
    entry(ui, None, "Pop stash", None, pop, actions);
    let drop = StashCommand::Drop(stash.clone());
    entry(ui, None, "Drop stash...", None, drop, actions);
}

impl GitExtApp {
    /// Whether a stash command is running.
    pub fn is_stash_busy(&self) -> bool {
        self.stash.is_busy()
    }

    pub(crate) fn stash_command(&mut self, ctx: &Context, command: StashCommand) {
        let Some(r) = &self.repo else { return };
        if let StashCommand::Window(start) = command {
            let config_dir = self.options.config_dir.clone();
            self.windows.open_stash(ctx, &r.info, config_dir, start);
            return;
        }
        if self.branches.is_active()
            || self.remotes.is_active()
            || self.reset.is_active()
            || self.tags.is_active()
            || self.ops.is_active()
        {
            return;
        }
        let request = match command {
            StashCommand::Window(_) => return,
            StashCommand::Stash => StashRequest::Save(SaveStash {
                include_untracked: self.stash.reload_prefs().include_untracked,
                ..SaveStash::default()
            }),
            StashCommand::StashStaged => StashRequest::Save(SaveStash {
                staged: true,
                ..SaveStash::default()
            }),
            StashCommand::PopLatest => StashRequest::Pop(None),
            StashCommand::ApplyLatest => StashRequest::Apply(None),
            StashCommand::Apply(stash) => StashRequest::Apply(Some(stash)),
            StashCommand::Pop(stash) => StashRequest::Pop(Some(stash)),
            StashCommand::Drop(stash) => StashRequest::Drop(stash),
        };
        let wake = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint_of(ViewportId::ROOT))
        };
        let (runner, work_tree) = (r.info.runner(), r.info.work_tree.clone());
        let outcome = self.stash.run(runner, work_tree, wake, request);
        self.after_stash(ctx, outcome);
    }

    /// Ask whether to solve the conflicts a stash apply or pop ran into.
    pub(crate) fn offer_stash_resolve(&mut self, ctx: &Context, title: &'static str, text: String) {
        self.offer_resolve(
            ctx,
            title,
            format!("{text}\n\nSolve the merge conflicts now?"),
        );
    }

    /// Take over what the Stash window asks of the main one.
    pub(crate) fn take_stash_offers(&mut self, ctx: &Context) {
        for (work_tree, title, text) in self.windows.take_offers() {
            let here = self
                .repo
                .as_ref()
                .is_some_and(|r| r.info.work_tree == work_tree);
            let free = self.dialog.is_none()
                && !self.branches.is_active()
                && !self.remotes.is_active()
                && !self.reset.is_active()
                && !self.tags.is_active()
                && !self.ops.is_active();
            if here && free {
                // The question is asked here, so this window has to be seen.
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.offer_stash_resolve(ctx, title, text);
            } else {
                self.dialog = Some(Dialog::Message {
                    title: title.to_owned(),
                    text,
                    icon: Icon::Warning,
                });
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn after_stash(&mut self, ctx: &Context, outcome: Outcome) {
        if outcome.finished.is_some() {
            // Stashes move no branch or tag: the status and the stash list say it all.
            if let Some(r) = &mut self.repo {
                r.refresh_status();
            }
            self.windows.reload();
            ctx.request_repaint();
        }
        if let Some((title, text, icon)) = outcome.message {
            self.dialog = Some(Dialog::Message {
                title: title.to_owned(),
                text,
                icon,
            });
            ctx.request_repaint();
        }
        if let Some((title, text)) = outcome.resolve {
            self.offer_stash_resolve(ctx, title, text);
        }
    }
}
