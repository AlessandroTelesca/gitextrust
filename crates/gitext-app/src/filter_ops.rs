//! The revision filters of the main window: what the filter strip of the toolbar, its hotkeys and
//! the advanced filter ask for, and what is remembered of it (GE's `FilterToolBar`).

use egui::{Context, InputState, Key, Modifiers, Ui, ViewportId};
use gitext_git::{GitRef, GitRunner, LogOptions, parse_branch_filter};
use gitext_i18n::{tr, trf};
use gitext_ui::Icon;

use crate::config::{self, ConfigDir, FilterPrefs, MAX_REVISION_FILTERS, Prefs};
use crate::filter_dialog::{FilterDialog, Outcome};
use crate::revision_filter::{BranchMode, QuickTypes, RevisionFilters};
use crate::ui_chrome::{menu_item, menu_separator};
use crate::{Action, Dialog, GitExtApp};

/// One thing the filter strip or a hotkey asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterCommand {
    /// The advanced filter.
    Dialog,
    ResetAll,
    ResetPath,
    ToggleReflog,
    ToggleFirstParent,
    Branches(BranchMode),
    /// Enter in the branch filter box.
    ApplyBranchText,
    /// Enter in the revision filter box, or a change of what it searches.
    ApplyRevisionText,
    /// Escape: empty the revision filter box and apply that.
    ClearRevisionText,
    /// GE's `FocusFilter`: the revision filter box, or from there the branch filter box.
    Focus,
}

/// One of the two text boxes of the filter strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterBox {
    Branch,
    Revision,
}

/// Which refs the branch filter box suggests; none checked is all of them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BranchTypes {
    pub local: bool,
    pub remote: bool,
    pub tag: bool,
}

/// What the filter strip holds, and the filters that are set.
pub(crate) struct FilterState {
    pub filters: RevisionFilters,
    pub prefs: FilterPrefs,
    dir: Option<ConfigDir>,
    pub branch_text: String,
    pub revision_text: String,
    /// What the revision filter box searches.
    pub types: QuickTypes,
    pub branch_types: BranchTypes,
    /// A box that is to take the keyboard at the next frame.
    pub focus: Option<FilterBox>,
    /// The box that has it.
    pub focused: Option<FilterBox>,
    /// The open advanced filter.
    pub dialog: Option<FilterDialog>,
    /// Whether a repository has been shown since the program started.
    opened: bool,
}

impl FilterState {
    pub(crate) fn new(dir: Option<ConfigDir>) -> Self {
        let prefs = dir.as_ref().map(FilterPrefs::load).unwrap_or_default();
        FilterState {
            filters: RevisionFilters::default(),
            prefs,
            dir,
            branch_text: String::new(),
            revision_text: String::new(),
            types: QuickTypes::default(),
            branch_types: BranchTypes {
                local: true,
                remote: false,
                tag: false,
            },
            focus: None,
            focused: None,
            dialog: None,
            opened: false,
        }
    }

    /// The filters for a repository that is about to be shown, and what its log is to be read
    /// with. The first one gets the toggles remembered from the last run; with every other one
    /// GE starts afresh.
    pub(crate) fn repository_opened(&mut self) -> LogOptions {
        self.reload_prefs();
        self.dialog = None;
        if std::mem::replace(&mut self.opened, true) {
            self.filters.reset_all();
            self.branch_text.clear();
            self.revision_text.clear();
            self.remember_toggles();
        } else {
            self.filters.first_parent = self.prefs.first_parent;
            self.filters.hide_merge_commits = self.prefs.hide_merge_commits;
            self.filters.simplify_by_decoration = self.prefs.simplify_by_decoration;
        }
        self.filters.log_options()
    }

    /// Read what another window may have saved: the history settings it shares.
    fn reload_prefs(&mut self) {
        if let Some(dir) = &self.dir {
            self.prefs = FilterPrefs::load(dir);
        }
        self.filters.full_history = self.prefs.full_history;
        self.filters.simplify_merges = self.prefs.simplify_merges;
    }

    fn remember(&mut self, change: impl Fn(&mut FilterPrefs)) {
        config::remember(&mut self.prefs, self.dir.as_ref(), change);
    }

    fn remember_toggles(&mut self) {
        let first_parent = self.filters.first_parent;
        let hide_merge_commits = self.filters.hide_merge_commits;
        let simplify_by_decoration = self.filters.simplify_by_decoration;
        self.remember(|p| {
            p.first_parent = first_parent;
            p.hide_merge_commits = hide_merge_commits;
            p.simplify_by_decoration = simplify_by_decoration;
        });
    }

    /// GE's `revisionGridFilter_FilterChanged`: make the boxes tell what is filtered by, and
    /// keep the text of the revision filter box for later.
    fn show_in_boxes(&mut self) {
        let f = &self.filters;
        let texts = [
            f.message.get(),
            f.committer.get(),
            f.author.get(),
            f.diff_content.get(),
        ];
        // With no text filter the box empties and its checks stay.
        let text = texts
            .into_iter()
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        if !text.is_empty() {
            let is = |other: &str| other == text;
            self.types = QuickTypes {
                message: is(texts[0]),
                committer: is(texts[1]),
                author: is(texts[2]),
                diff_content: is(texts[3]),
            };
        }
        self.revision_text = text.to_owned();
        if f.branch_mode() == BranchMode::Filtered {
            self.branch_text = f.branches.get().to_owned();
        }
        let text = self.revision_text.clone();
        if !text.is_empty() {
            self.remember(|p| {
                p.revision_filters.retain(|t| *t != text);
                p.revision_filters.insert(0, text.clone());
                p.revision_filters.truncate(MAX_REVISION_FILTERS);
            });
        }
    }

    /// Change the filters by `command`. `Err` is what to tell the user.
    fn run(&mut self, runner: &GitRunner, command: FilterCommand) -> Result<(), String> {
        let f = &mut self.filters;
        match command {
            FilterCommand::Dialog | FilterCommand::Focus => {}
            FilterCommand::ResetAll => f.reset_all(),
            FilterCommand::ResetPath => f.path.on = false,
            FilterCommand::ToggleReflog => f.reflog = !f.reflog,
            FilterCommand::ToggleFirstParent => f.first_parent = !f.first_parent,
            FilterCommand::Branches(mode) => f.set_branch_mode(mode),
            FilterCommand::ApplyRevisionText => f.apply_quick(&self.revision_text, self.types),
            FilterCommand::ClearRevisionText => f.apply_quick("", self.types),
            FilterCommand::ApplyBranchText => {
                let parsed =
                    parse_branch_filter(runner, &self.branch_text).map_err(|e| e.to_string())?;
                f.set_branch_filter(&parsed.words.join(" "));
                if !parsed.ignored.is_empty() {
                    let lines: Vec<String> = parsed
                        .ignored
                        .iter()
                        .map(|w| trf("\"{0}\" is not a Git revision and will be ignored.", &[&w]))
                        .collect();
                    return Err(lines.join("\n"));
                }
            }
        }
        Ok(())
    }
}

/// "Filter for selected", the first entry of a branch or tag of the side panel, and a
/// separator.
pub(crate) fn filter_for_item(ui: &mut Ui, r: &GitRef, actions: &mut Vec<Action>) {
    let text = tr("Filter for selected");
    if menu_item(ui, Some(Icon::ShowThisBranchOnly), text, None, true).clicked() {
        actions.push(Action::FilterForRef(r.short_name().to_owned()));
        ui.close();
    }
    menu_separator(ui);
}

/// GE's hotkeys of the filters. To be asked before the other hotkeys of the repository: a plain
/// Ctrl pattern also matches Ctrl+Shift (Ctrl+T would take Ctrl+Shift+T).
pub(crate) fn hotkeys(
    i: &mut InputState,
    state: &FilterState,
    escape_is_free: bool,
    actions: &mut Vec<Action>,
) {
    use FilterCommand as C;
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let ctrl = Modifiers::COMMAND;
    for (modifiers, key, command) in [
        (shift, Key::I, C::ResetAll),
        (shift, Key::H, C::ResetPath),
        (shift, Key::A, C::Branches(BranchMode::All)),
        (shift, Key::U, C::Branches(BranchMode::Current)),
        (shift, Key::T, C::Branches(BranchMode::Filtered)),
        (shift, Key::S, C::ToggleFirstParent),
        (shift, Key::L, C::ToggleReflog),
        (ctrl, Key::I, C::Dialog),
        (ctrl, Key::E, C::Focus),
    ] {
        // Ctrl+Shift+E is the rebase dialog, not the filter boxes.
        if (modifiers == shift || !i.modifiers.shift) && i.consume_key(modifiers, key) {
            actions.push(Action::Filter(command));
        }
    }
    if escape_is_free
        && state.filters.has_filter()
        && !state.revision_text.is_empty()
        && i.consume_key(Modifiers::NONE, Key::Escape)
    {
        actions.push(Action::Filter(C::ClearRevisionText));
    }
}

impl GitExtApp {
    pub(crate) fn filter_command(&mut self, ctx: &Context, command: FilterCommand) {
        let Some(repo) = &self.repo else { return };
        match command {
            FilterCommand::Dialog => {
                self.filter.reload_prefs();
                self.filter.dialog = Some(FilterDialog::new(&self.filter.filters));
            }
            FilterCommand::Focus => {
                self.filter.focus = Some(match self.filter.focused {
                    Some(FilterBox::Revision) => FilterBox::Branch,
                    _ => FilterBox::Revision,
                });
            }
            _ => {
                // The File history window may have changed the history settings.
                self.filter.reload_prefs();
                if let Err(text) = self.filter.run(&repo.info.runner(), command) {
                    self.dialog = Some(Dialog::Message {
                        title: tr("Git revision does not exist").to_owned(),
                        text,
                        icon: Icon::Warning,
                    });
                }
                self.apply_filters(ctx);
            }
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// GE's "Filter for selected" of the side panel: list the history of `name` alone.
    pub(crate) fn filter_for_ref(&mut self, ctx: &Context, name: &str) {
        self.filter.filters.set_branch_filter(name);
        self.apply_filters(ctx);
    }

    /// Read the list again with the filters as they are now.
    fn apply_filters(&mut self, ctx: &Context) {
        self.filter.show_in_boxes();
        self.filter.remember_toggles();
        if let Some(repo) = &mut self.repo {
            repo.set_log_options(self.filter.filters.log_options());
            ctx.request_repaint();
        }
    }

    pub(crate) fn show_filter_dialog(&mut self, ctx: &Context) {
        let Some(dialog) = &mut self.filter.dialog else {
            return;
        };
        match dialog.show(ctx) {
            Outcome::Pending => {}
            Outcome::Cancelled => self.filter.dialog = None,
            Outcome::Accepted(filters) => {
                self.filter.dialog = None;
                let history = (filters.full_history, filters.simplify_merges);
                let shown = &self.filter.filters;
                if history != (shown.full_history, shown.simplify_merges) {
                    self.filter.remember(|p| {
                        (p.full_history, p.simplify_merges) = history;
                    });
                }
                self.filter.filters = *filters;
                self.apply_filters(ctx);
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
    }
}
