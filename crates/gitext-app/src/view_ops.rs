//! What the View menu and the layout buttons change: what the revision grid shows (`grid.txt`)
//! and where the parts of the main window are (`layout.txt`).

use egui::{Context, InputState, Key, Modifiers};
use gitext_git::SortOrder;

use crate::browse::Tab;
use crate::config::{CommitInfoPosition, GridPrefs, LayoutPrefs, remember};
use crate::{Action, GitExtApp};

/// A setting of [`GridPrefs`] that is on or off.
pub(crate) type GridFlag = fn(&mut GridPrefs) -> &mut bool;

/// An entry of the View menu that is not a filter.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ViewCommand {
    Toggle(GridFlag),
    /// Choose this order, or git's own again if it is the chosen one.
    ToggleSort(SortOrder),
    HighlightSelectedBranch,
}

/// What a layout button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutCommand {
    ToggleLeftPanel,
    ToggleSplitView,
    CommitInfo(CommitInfoPosition),
    /// The button itself: below, left of, right of the graph.
    NextCommitInfo,
}

/// GE's hotkeys of the View menu. Before those of the other menus, which also match with Shift
/// and Alt.
pub(crate) fn hotkeys(i: &mut InputState, actions: &mut Vec<Action>) {
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let alt = Modifiers::COMMAND | Modifiers::ALT;
    for (modifiers, key, command) in [
        (
            shift,
            Key::R,
            ViewCommand::Toggle(|p| &mut p.show_remote_branches),
        ),
        (alt, Key::T, ViewCommand::Toggle(|p| &mut p.show_tags)),
        (shift, Key::B, ViewCommand::HighlightSelectedBranch),
    ] {
        if i.consume_key(modifiers, key) {
            actions.push(Action::View(command));
        }
    }
}

impl GitExtApp {
    pub(crate) fn view_command(&mut self, ctx: &Context, command: ViewCommand) {
        let dir = self.options.config_dir.as_ref();
        let mut prefs = self.grid_prefs;
        match command {
            ViewCommand::Toggle(flag) => {
                let on = !*flag(&mut prefs);
                remember(&mut prefs, dir, |p| *flag(p) = on);
            }
            ViewCommand::ToggleSort(sort) => {
                let sort = if prefs.sort == sort {
                    SortOrder::GitDefault
                } else {
                    sort
                };
                remember(&mut prefs, dir, |p| p.sort = sort);
            }
            ViewCommand::HighlightSelectedBranch => {
                if let Some(r) = &mut self.repo {
                    r.highlight_selected_branch();
                }
            }
        }
        self.take_grid_prefs(prefs);
        ctx.request_repaint();
    }

    pub(crate) fn layout_command(&mut self, ctx: &Context, command: LayoutCommand) {
        use CommitInfoPosition as P;
        use LayoutCommand as C;
        let mut prefs = self.layout;
        let command = match command {
            C::NextCommitInfo => C::CommitInfo(match prefs.commit_info {
                P::Below => P::Left,
                P::Left => P::Right,
                P::Right => P::Below,
            }),
            other => other,
        };
        let change: Box<dyn Fn(&mut LayoutPrefs)> = match command {
            C::ToggleLeftPanel => {
                let show = !prefs.show_left_panel;
                Box::new(move |p| p.show_left_panel = show)
            }
            C::ToggleSplitView => {
                let split = !prefs.split_view;
                Box::new(move |p| p.split_view = split)
            }
            C::CommitInfo(position) => Box::new(move |p| p.commit_info = position),
            C::NextCommitInfo => return,
        };
        remember(&mut prefs, self.options.config_dir.as_ref(), change);
        self.take_layout(prefs);
        // As GE: the tab that comes back is shown.
        if command == C::CommitInfo(P::Below) {
            self.tab = Tab::Commit;
        }
        ctx.request_repaint();
    }

    /// Lay the main window out as `prefs` say.
    pub(crate) fn take_layout(&mut self, prefs: LayoutPrefs) {
        self.layout = prefs;
        // Beside the grid, the commit info is no tab.
        if prefs.commit_info != CommitInfoPosition::Below && self.tab == Tab::Commit {
            self.tab = Tab::Diff;
        }
    }
}
