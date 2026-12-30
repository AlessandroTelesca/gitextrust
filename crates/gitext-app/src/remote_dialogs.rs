//! The Pull, Push and Delete remote branch dialogs: state and layout. The questions and git
//! commands are in [`crate::remote_ops`].
//!
//! Labels, sizes and defaults follow `CommandsDialogs/Form{Pull,Push,DeleteRemoteBranch}` of GE.

use gitext_i18n::{tr, trf};
use std::sync::Arc;

use egui::{
    Context, Frame, Id, Key, Margin, Popup, PopupCloseBehavior, Rect, ScrollArea, Stroke, Ui, vec2,
};
use gitext_git::{ForceMode, RecurseSubmodules, TagMode};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, icons, widgets};

use crate::bare::{self, without_work_tree};
use crate::branch_dialogs::{
    COMBO_ARROW_WIDTH, combo_arrow, combo_box, default_button, error_line, group, labeled,
};
use crate::config::{PullAction, RemotePrefs};
use crate::dialogs;
use crate::push_multiple::{Listing, MultiPush};
use crate::remote_ops::{
    ALL_REFS, ALL_REMOTES, DeletePlan, HEAD, PullPlan, PushPlan, PushWhat, RemoteData,
};

/// `FormPull.axaml`: `Width="674"`.
const PULL_WIDTH: f32 = 674.0;
/// `FormPush.axaml`: `Width="584"`.
const PUSH_WIDTH: f32 = 584.0;
/// `FormDeleteRemoteBranch`: `ClientSize` 403.
const DELETE_WIDTH: f32 = 403.0;

/// What a dialog asks for.
pub(crate) enum DialogOutcome {
    Open,
    Close,
    /// A message box over the dialog.
    Refuse(&'static str, String),
    /// The push dialog's "Pull" button.
    OpenPull,
    /// The pull dialog's "Stash changes" and "Solve conflicts".
    StashChanges,
    SolveConflicts,
    /// "Manage remotes" of the pull or (`push`) push dialog, showing `remote`.
    ManageRemotes {
        remote: String,
        push: bool,
    },
    Pull(PullPlan),
    Push(PushPlan),
    Delete(DeletePlan),
}

pub(crate) struct PullDialog {
    data: Arc<RemoteData>,
    from_url: bool,
    url: String,
    remote: String,
    branch: String,
    local_branch: String,
    action: PullAction,
    tags: TagMode,
    prune: bool,
    /// "Prune remote branches and tags", which goes with `prune` and all tags.
    prune_tags: bool,
    autostash: bool,
    /// What "action" and "autostash" showed when the dialog opened.
    shown: (PullAction, bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PushTab {
    Branch,
    Tag,
    Multiple,
}

pub(crate) struct PushDialog {
    data: Arc<RemoteData>,
    tab: PushTab,
    to_url: bool,
    url: String,
    remote: String,
    branch: String,
    remote_branch: String,
    /// Branch, remote and destination `remote_branch` was proposed for.
    proposed: (String, String, bool),
    show_options: bool,
    force_with_lease: bool,
    force: bool,
    replace_tracking: bool,
    /// "Create pull request after push".
    create_pull_request: bool,
    recurse_submodules: RecurseSubmodules,
    tag: String,
    force_tags: bool,
    /// The "Push multiple branches" page.
    multiple: MultiPush,
    /// The URL box has the keyboard: what it holds is not yet what is asked.
    typing_url: bool,
}

pub(crate) struct DeleteRemoteDialog {
    data: Arc<RemoteData>,
    /// The names, separated by spaces.
    text: String,
    delete_remote: bool,
    delete_local: bool,
    error: Option<String>,
}

pub(crate) enum RemoteDialog {
    Pull(Box<PullDialog>),
    Push(Box<PushDialog>),
    Delete(DeleteRemoteDialog),
}

impl RemoteDialog {
    /// `FormPull` as its constructor leaves it for `action`.
    pub(crate) fn pull(data: &Arc<RemoteData>, prefs: &RemotePrefs, action: PullAction) -> Self {
        Self::Pull(Box::new(PullDialog::new(data, prefs, action)))
    }

    pub(crate) fn push(data: &Arc<RemoteData>, prefs: &RemotePrefs) -> Self {
        let mut dialog = PushDialog::new(data);
        dialog.recurse_submodules = prefs.recurse_submodules;
        Self::Push(Box::new(dialog))
    }

    /// Tick "Force with lease" of a push dialog.
    pub(crate) fn force_with_lease(&mut self) {
        if let Self::Push(dialog) = self {
            dialog.force_with_lease = true;
        }
    }

    pub(crate) fn delete(data: &Arc<RemoteData>, name: String) -> Self {
        Self::Delete(DeleteRemoteDialog {
            data: Arc::clone(data),
            text: name,
            delete_remote: false,
            delete_local: false,
            error: None,
        })
    }

    /// Whether this is the push dialog (`push`) or the pull dialog.
    pub(crate) fn is_kind(&self, push: bool) -> bool {
        matches!((self, push), (Self::Pull(_), false) | (Self::Push(_), true))
    }

    /// The dialog again after the remotes were managed: the repository as it is read now, what
    /// was typed or chosen as it was. A remote that is gone gives way to the default one.
    pub(crate) fn reload(&mut self, data: &Arc<RemoteData>) {
        match self {
            Self::Pull(d) => d.reload(data),
            Self::Push(d) => d.reload(data),
            Self::Delete(_) => {}
        }
    }

    /// The remote or URL whose branches the push dialog waits for, and whether reading them
    /// has yet to start.
    pub(crate) fn heads_wanted(&mut self) -> Option<(String, bool)> {
        match self {
            Self::Push(d) => d.heads_wanted(),
            _ => None,
        }
    }

    pub(crate) fn heads_started(&mut self) {
        if let Self::Push(d) = self {
            d.multiple.started();
        }
    }

    pub(crate) fn heads_read(&mut self, destination: &str, listing: Result<Listing, String>) {
        if let Self::Push(d) = self {
            d.multiple.read(destination, listing);
        }
    }

    /// The remote's branches changed: what was read of them is old.
    pub(crate) fn heads_stale(&mut self) {
        if let Self::Push(d) = self {
            d.multiple.stale();
        }
    }

    /// What the default button does.
    pub(crate) fn submit(&mut self) -> DialogOutcome {
        match self {
            Self::Pull(d) => d.submit(),
            Self::Push(d) => d.submit(),
            Self::Delete(d) => d.submit(),
        }
    }

    /// Draw the dialog. A dialog that is `covered` by another window takes no input.
    pub(crate) fn show(&mut self, ctx: &Context, covered: bool) -> DialogOutcome {
        let (id, title, width) = match self {
            Self::Pull(d) => (
                "pull_dialog",
                format!(
                    "{} ({})",
                    if d.action == PullAction::Fetch {
                        tr("Fetch")
                    } else {
                        tr("Pull")
                    },
                    d.data.work_tree.display()
                ),
                PULL_WIDTH,
            ),
            Self::Push(d) => (
                "push_dialog",
                format!("{} ({})", tr("Push"), d.data.work_tree.display()),
                PUSH_WIDTH,
            ),
            Self::Delete(_) => (
                "delete_remote_branch_dialog",
                tr("Delete branch").to_owned(),
                DELETE_WIDTH,
            ),
        };
        // The pages of the push dialog are not equally high: it keeps its top edge.
        let steady = matches!(self, Self::Push(_));
        let contents = |ui: &mut Ui| {
            if covered {
                ui.disable();
            }
            // Enter is the default button, unless a focused widget takes it itself.
            let enter = !covered
                && crate::dialogs::nothing_focused(ui)
                && ui.input(|i| i.key_pressed(Key::Enter));
            match self {
                Self::Pull(d) => d.show(ui, enter),
                Self::Push(d) => d.show(ui, enter),
                Self::Delete(d) => d.show(ui, enter),
            }
        };
        let (outcome, close) = if steady {
            crate::dialogs::steady_dialog(ctx, id, &title, width, true, contents)
        } else {
            crate::dialogs::dialog(ctx, id, &title, width, contents)
        };
        if close && matches!(outcome, DialogOutcome::Open) {
            return DialogOutcome::Close;
        }
        outcome
    }
}

fn manage_button(ui: &mut Ui) -> bool {
    let image = icons::image(ui.ctx(), Icon::Remotes);
    let button = egui::Button::image_and_text(image, tr("Manage remotes"))
        .min_size(vec2(150.0, metrics::DIALOG_BUTTON_HEIGHT));
    ui.add(button).clicked()
}

impl PullDialog {
    fn new(data: &Arc<RemoteData>, prefs: &RemotePrefs, action: PullAction) -> Self {
        let action = match action {
            PullAction::OpenDialog => prefs.default_pull,
            action => action,
        };
        // A bare repository can only fetch (`bare`).
        let action = if data.bare {
            without_work_tree(action)
        } else {
            action
        };
        let mut remote = Self::default_remote(data);
        let (mode, prune) = match action {
            PullAction::Rebase => (PullAction::Rebase, false),
            PullAction::Fetch => (PullAction::Fetch, false),
            PullAction::FetchAll => {
                ALL_REMOTES.clone_into(&mut remote);
                (PullAction::Fetch, false)
            }
            PullAction::FetchPruneAll => {
                ALL_REMOTES.clone_into(&mut remote);
                (PullAction::Fetch, true)
            }
            PullAction::Merge | PullAction::OpenDialog => (PullAction::Merge, false),
        };
        // Also for "nothing to do" as the default action.
        let mode = if data.bare { PullAction::Fetch } else { mode };
        let local_branch = if mode == PullAction::Fetch {
            String::new()
        } else {
            data.current.clone().unwrap_or_default()
        };
        Self {
            data: Arc::clone(data),
            from_url: false,
            url: String::new(),
            remote,
            branch: String::new(),
            local_branch,
            action: mode,
            tags: TagMode::Default,
            prune,
            prune_tags: false,
            autostash: prefs.autostash,
            shown: (mode, prefs.autostash),
        }
    }

    fn default_remote(data: &RemoteData) -> String {
        data.current_remote()
            .filter(|r| data.has_remote(r))
            .map(str::to_owned)
            .or_else(|| data.remotes.first().map(|r| r.name.clone()))
            .unwrap_or_else(|| ALL_REMOTES.to_owned())
    }

    fn reload(&mut self, data: &Arc<RemoteData>) {
        // "[ All ]" was not a choice while there was no remote.
        let gone = if self.remote == ALL_REMOTES {
            self.data.remotes.is_empty()
        } else {
            !data.has_remote(&self.remote)
        };
        if gone {
            self.remote = Self::default_remote(data);
            self.branch.clear();
        }
        self.data = Arc::clone(data);
    }

    fn all(&self) -> bool {
        !self.from_url && self.remote == ALL_REMOTES
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogOutcome {
        const LABEL: f32 = 130.0;
        const FIELD: f32 = 320.0;
        let mut submit = enter;
        let mut clicked = None;
        let mut manage = false;
        ui.spacing_mut().item_spacing.y = 3.0;
        group(ui, tr("Pull from"), |ui| {
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(LABEL, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(LABEL);
                        widgets::radio_value(ui, &mut self.from_url, false, tr("Remote"))
                    })
                    .inner;
                let mut items = vec![ALL_REMOTES.to_owned()];
                items.extend(self.data.remotes.iter().map(|r| r.name.clone()));
                let before = self.remote.clone();
                ui.add_enabled_ui(!self.from_url, |ui| {
                    combo_box(
                        ui,
                        &mut self.remote,
                        "pull_remote",
                        tr("Remote list"),
                        radio.id,
                        FIELD,
                        &items,
                    );
                });
                if before != self.remote {
                    self.branch.clear();
                }
                manage |= manage_button(ui);
            });
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(LABEL, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(LABEL);
                        widgets::radio_value(ui, &mut self.from_url, true, tr("URL"))
                    })
                    .inner;
                ui.add_enabled_ui(self.from_url, |ui| {
                    let field = ui
                        .add_sized(
                            vec2(FIELD, metrics::TEXT_BOX_HEIGHT),
                            widgets::text_box(&mut self.url).id(Id::unique("pull_url")),
                        )
                        .labelled_by(radio.id);
                    submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                });
            });
        });
        if manage {
            let remote = self.remote.clone();
            return DialogOutcome::ManageRemotes {
                remote,
                push: false,
            };
        }
        // `IsPullAll`: every remote can only be fetched.
        if self.all() && self.action != PullAction::Fetch {
            self.set_action(PullAction::Fetch);
        }
        group(ui, tr("Branch"), |ui| {
            labeled(ui, tr("Local branch"), LABEL, |ui, label| {
                ui.add_enabled_ui(self.action == PullAction::Fetch, |ui| {
                    ui.add_sized(
                        vec2(FIELD, metrics::TEXT_BOX_HEIGHT),
                        widgets::text_box(&mut self.local_branch)
                            .id(Id::unique("pull_local_branch")),
                    )
                    .labelled_by(label);
                });
            });
            labeled(ui, tr("Remote branch"), LABEL, |ui, label| {
                let mut items = vec![String::new()];
                items.extend(self.data.branches_of(&self.remote).map(str::to_owned));
                let field = combo_box(
                    ui,
                    &mut self.branch,
                    "pull_remote_branch",
                    tr("Remote branch list"),
                    label,
                    FIELD,
                    &items,
                );
                submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
        });
        group(ui, tr("Merge options"), |ui| {
            let all = self.all();
            let mut action = self.action;
            let bare = self.data.bare;
            let merges =
                ui.add_enabled_ui(!all && !bare, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(icons::image(ui.ctx(), Icon::Merge));
                        widgets::radio_value(
                            ui,
                            &mut action,
                            PullAction::Merge,
                            tr("Merge remote branch into current branch"),
                        );
                    });
                    ui.horizontal(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::Rebase));
                    widgets::radio_value(
                        ui,
                        &mut action,
                        PullAction::Rebase,
                        tr("Rebase current branch on top of remote branch, creates linear history \
                         (use with caution)"),
                    );
                });
                });
            if bare {
                merges.response.on_hover_text(tr(bare::REASON));
            }
            widgets::radio_value(
                ui,
                &mut action,
                PullAction::Fetch,
                tr("Do not merge, only fetch remote changes"),
            );
            if action != self.action {
                self.set_action(action);
            }
        });
        let fetch = self.action == PullAction::Fetch;
        group(ui, tr("Tag options"), |ui| {
            widgets::radio_value(
                ui,
                &mut self.tags,
                TagMode::Default,
                tr("Follow tagopt, if not specified, fetch tags reachable from remote HEAD"),
            );
            widgets::radio_value(ui, &mut self.tags, TagMode::None, tr("Fetch no tag"));
            ui.add_enabled_ui(fetch, |ui| {
                widgets::radio_value(ui, &mut self.tags, TagMode::All, tr("Fetch all tags"));
            });
        });
        let prune = egui::Checkbox::new(&mut self.prune, tr("Prune remote branches"));
        if ui.add_enabled(fetch, prune).changed() && !self.prune {
            self.prune_tags = false;
        }
        let both = egui::Checkbox::new(&mut self.prune_tags, tr("Prune remote branches and tags"));
        let changed = ui
            .add_enabled(fetch, both)
            .on_hover_text(tr(
                "Before fetching, remove any local tags that no longer exist on the remote \
                 if --prune is enabled.",
            ))
            .changed();
        // `FormPull.PruneTags_CheckedChanged`.
        if changed && self.prune_tags {
            self.prune = true;
            self.tags = TagMode::All;
        }
        ui.add_space(8.0);
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let text = if fetch { tr("Fetch") } else { tr("Pull") };
                let button =
                    egui::Button::image_and_text(icons::image(ui.ctx(), Icon::ArrowDown), text)
                        .min_size(vec2(124.0, metrics::DIALOG_BUTTON_HEIGHT));
                submit |= ui.add(button).clicked();
                ui.add_space(8.0);
                let bare = self.data.bare;
                ui.add_enabled(
                    !bare,
                    egui::Checkbox::new(&mut self.autostash, tr("Auto stash")),
                )
                .on_disabled_hover_text(tr(bare::REASON));
                for (text, width, click) in [
                    (tr("Stash changes"), 132.0, DialogOutcome::StashChanges),
                    (tr("Solve conflicts"), 141.0, DialogOutcome::SolveConflicts),
                ] {
                    let button = egui::Button::new(text)
                        .min_size(vec2(width, metrics::DIALOG_BUTTON_HEIGHT));
                    let button = ui.add_enabled(!bare, button);
                    if button.on_disabled_hover_text(tr(bare::REASON)).clicked() {
                        clicked = Some(click);
                    }
                }
            },
        );
        match clicked {
            Some(clicked) => clicked,
            None if submit => self.submit(),
            None => DialogOutcome::Open,
        }
    }

    fn set_action(&mut self, action: PullAction) {
        self.action = action;
        if action == PullAction::Fetch {
            self.local_branch.clear();
        } else {
            self.local_branch = self.data.current.clone().unwrap_or_default();
            if self.tags == TagMode::All {
                self.tags = TagMode::Default;
            }
        }
    }

    /// `ShouldPullChanges`.
    fn submit(&mut self) -> DialogOutcome {
        let source = if self.from_url {
            self.url.trim()
        } else {
            self.remote.trim()
        };
        if self.from_url && source.is_empty() {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr("Please select a source directory").to_owned(),
            );
        }
        if source.is_empty() {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr("Please select a remote repository").to_owned(),
            );
        }
        let fetch = self.action == PullAction::Fetch;
        let branch = self.branch.trim();
        if !fetch && branch == "*" {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr(
                    "You can only fetch all remote branches (*) without merge or rebase.\nIf you \
                 want to fetch all remote branches, choose fetch.\nIf you want to fetch and \
                 merge a branch, choose a specific branch.",
                )
                .to_owned(),
            );
        }
        // git would take `theirs:mine` as a refspec, and move the local `mine` by force.
        if branch.contains(':') {
            return DialogOutcome::Refuse(
                tr("Error"),
                trf(
                    "\"{0}\" is not the name of a remote branch: \":\" is not allowed here.\n\
                     Enter only the name of the branch on the remote.",
                    &[&branch],
                ),
            );
        }
        let all = self.all();
        // Without any remote the box says "[ All ]", which only a fetch understands.
        if all && !fetch {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr("Please select a remote repository").to_owned(),
            );
        }
        DialogOutcome::Pull(PullPlan {
            source: source.to_owned(),
            is_url: self.from_url,
            all,
            branch: if all {
                String::new()
            } else {
                branch.to_owned()
            },
            local_branch: self.local_branch.trim().to_owned(),
            action: self.action,
            tags: self.tags,
            prune: fetch && self.prune,
            prune_tags: fetch && self.prune_tags,
            autostash: self.autostash,
            shown: self.shown,
            merge_commit_checked: false,
            detached_accepted: false,
        })
    }
}

impl PushDialog {
    fn new(data: &Arc<RemoteData>) -> Self {
        let branch = data.current.clone().unwrap_or_else(|| HEAD.to_owned());
        let remote = Self::default_remote(data);
        let mut dialog = Self {
            data: Arc::clone(data),
            tab: PushTab::Branch,
            to_url: false,
            url: String::new(),
            remote,
            branch,
            remote_branch: String::new(),
            proposed: (String::new(), String::new(), false),
            show_options: false,
            force_with_lease: false,
            force: false,
            replace_tracking: false,
            create_pull_request: false,
            recurse_submodules: RecurseSubmodules::Check,
            tag: String::new(),
            force_tags: false,
            multiple: MultiPush::default(),
            typing_url: false,
        };
        dialog.propose();
        dialog
    }

    fn default_remote(data: &RemoteData) -> String {
        data.current_remote()
            .filter(|r| data.has_remote(r))
            .or_else(|| data.has_remote("origin").then_some("origin"))
            .map(str::to_owned)
            .or_else(|| data.remotes.first().map(|r| r.name.clone()))
            .unwrap_or_default()
    }

    fn reload(&mut self, data: &Arc<RemoteData>) {
        // A destination nobody typed follows what is configured now.
        let proposed =
            !self.to_url && self.remote_branch == self.data.push_target(&self.remote, &self.branch);
        if !data.has_remote(&self.remote) {
            self.remote = Self::default_remote(data);
        }
        self.data = Arc::clone(data);
        // A remote may lead elsewhere now.
        self.multiple = MultiPush::default();
        if proposed {
            self.proposed = Default::default();
        }
        self.propose();
    }

    /// The remote's name, or the URL.
    fn destination(&self) -> &str {
        if self.to_url {
            self.url.trim()
        } else {
            self.remote.trim()
        }
    }

    fn heads_wanted(&mut self) -> Option<(String, bool)> {
        if self.tab != PushTab::Multiple {
            // As in GE, going to the page reads it anew.
            self.multiple = MultiPush::default();
            return None;
        }
        if !(self.to_url && self.typing_url) {
            // A remote's name that is half typed is nothing to ask.
            let known = self.to_url || self.data.has_remote(self.remote.trim());
            let destination = if known { self.destination() } else { "" };
            let destination = destination.to_owned();
            self.multiple.set_destination(&destination);
        }
        self.multiple.wanted()
    }

    /// `BranchSelectedValueChanged`: the remote branch name follows the branch and the remote.
    fn propose(&mut self) {
        let now = (self.branch.clone(), self.remote.clone(), self.to_url);
        if self.proposed == now {
            return;
        }
        self.proposed = now;
        if self.branch == ALL_REFS {
            self.remote_branch.clear();
        } else if self.branch != HEAD {
            self.remote_branch = if self.to_url {
                self.branch.clone()
            } else {
                self.data.push_target(&self.remote, &self.branch)
            };
        }
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogOutcome {
        const LABEL: f32 = 110.0;
        let mut submit = enter;
        let mut manage = false;
        group(ui, tr("Push to"), |ui| {
            let field = ui.available_width() - LABEL - 150.0 - 2.0 * ui.spacing().item_spacing.x;
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(LABEL, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(LABEL);
                        widgets::radio_value(ui, &mut self.to_url, false, tr("Remote"))
                    })
                    .inner;
                let items: Vec<String> = self.data.remotes.iter().map(|r| r.name.clone()).collect();
                ui.add_enabled_ui(!self.to_url, |ui| {
                    combo_box(
                        ui,
                        &mut self.remote,
                        "push_remote",
                        tr("Remote list"),
                        radio.id,
                        field,
                        &items,
                    );
                });
                manage |= manage_button(ui);
            });
            ui.horizontal(|ui| {
                let radio = ui
                    .allocate_ui(vec2(LABEL, metrics::TEXT_BOX_HEIGHT), |ui| {
                        ui.set_min_width(LABEL);
                        widgets::radio_value(ui, &mut self.to_url, true, tr("Url"))
                    })
                    .inner;
                ui.add_enabled_ui(self.to_url, |ui| {
                    let url = ui
                        .add_sized(
                            vec2(field, metrics::TEXT_BOX_HEIGHT),
                            widgets::text_box(&mut self.url).id(Id::unique("push_url")),
                        )
                        .labelled_by(radio.id);
                    submit |= url.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    self.typing_url = url.has_focus();
                });
            });
        });
        if manage {
            let remote = self.remote.clone();
            return DialogOutcome::ManageRemotes { remote, push: true };
        }
        ui.add_space(6.0);
        let tabs = [
            (
                Some(PushTab::Branch),
                tr("Push branches"),
                tr("Push branches and commits to remote repository."),
            ),
            (
                Some(PushTab::Tag),
                tr("Push tags"),
                tr("Push tags to remote repository"),
            ),
            (
                Some(PushTab::Multiple),
                tr("Push multiple branches"),
                tr("Push or delete several branches at once"),
            ),
        ];
        // The page starts where the headers end.
        let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        let reading = self.tab == PushTab::Multiple && self.multiple.is_reading();
        let slot = dialogs::tab_bar(ui, &tabs, &mut self.tab, reading, false);
        let page = Frame::NONE
            .stroke(Stroke::new(1.0, palette().control_border))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = spacing;
                ui.set_width(ui.available_width());
                ui.set_min_height(120.0);
                match self.tab {
                    PushTab::Branch => submit |= self.branch_tab(ui),
                    PushTab::Tag => submit |= self.tag_tab(ui),
                    PushTab::Multiple => {
                        // What the window leaves below: the list's header and the buttons come
                        // out of it too.
                        let below = ui.ctx().content_rect().bottom() - ui.cursor().top();
                        self.multiple.show(ui, (below - 108.0).clamp(90.0, 220.0));
                    }
                }
            });
        ui.spacing_mut().item_spacing.y = spacing;
        // The shown header is joined to its page.
        ui.painter().hline(
            slot.shrink2(vec2(1.0, 0.0)).x_range(),
            page.response.rect.top() + 0.5,
            Stroke::new(1.0, palette().tab_selected_bg),
        );
        self.propose();
        ui.add_space(8.0);
        let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
        let mut pull = false;
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let size = vec2(101.0, metrics::DIALOG_BUTTON_HEIGHT);
                pull = ui
                    .add(egui::Button::new(tr("Pull")).min_size(size))
                    .clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = egui::Button::image_and_text(
                        icons::image(ui.ctx(), Icon::ArrowUp),
                        tr("Push"),
                    )
                    .min_size(size);
                    // Rows that clash are chosen too: the push says what is wrong.
                    let nothing = self.tab == PushTab::Multiple
                        && self
                            .multiple
                            .pushes(self.destination())
                            .is_ok_and(|p| p.is_empty());
                    submit |= ui.add_enabled(!nothing, button).clicked();
                });
            },
        );
        if pull {
            DialogOutcome::OpenPull
        } else if submit {
            self.submit()
        } else {
            DialogOutcome::Open
        }
    }

    /// Returns whether Enter was pressed in a box.
    fn branch_tab(&mut self, ui: &mut Ui) -> bool {
        const LABEL: f32 = 110.0;
        const TO: f32 = 20.0;
        let mut entered = false;
        labeled(ui, tr("Branch to push"), LABEL, |ui, label| {
            let width = (ui.available_width() - TO - 2.0 * ui.spacing().item_spacing.x) / 2.0;
            let mut items = vec![ALL_REFS.to_owned(), HEAD.to_owned()];
            items.extend(self.data.locals().map(|b| b.name.clone()));
            let field = combo_box(
                ui,
                &mut self.branch,
                "push_branch",
                tr("Branch list"),
                label,
                width,
                &items,
            );
            entered |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            self.propose();
            let to = ui.add_sized(
                vec2(TO, metrics::TEXT_BOX_HEIGHT),
                egui::Label::new(tr("to")),
            );
            let mut items = Vec::new();
            if !self.branch.is_empty() && self.branch != HEAD && self.branch != ALL_REFS {
                items.push(self.branch.clone());
            }
            items.extend(
                self.data
                    .branches_of(&self.remote)
                    .filter(|b| *b != self.branch)
                    .map(str::to_owned),
            );
            let field = combo_box(
                ui,
                &mut self.remote_branch,
                "push_remote_branch",
                tr("Remote branch list"),
                to.id,
                width,
                &items,
            );
            entered |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        });
        if !self.show_options {
            if ui.link(tr("Show options")).clicked() {
                self.show_options = true;
            }
            return entered;
        }
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut self.force_with_lease, tr("Force with lease"))
                .on_hover_text(tr(
                    "Force with lease is a safer way to force push. It ensures you only \
                     overwrite work that you have seen in your local repository",
                ))
                .changed()
                && self.force_with_lease
            {
                self.force = false;
            }
            ui.add_space(6.0);
            if ui.checkbox(&mut self.force, tr("Force push")).changed() && self.force {
                self.force_with_lease = false;
            }
            ui.add_space(6.0);
            let label = ui.label(tr("Recursive submodules"));
            egui::ComboBox::from_id_salt("push_recurse_submodules")
                .selected_text(recurse_label(self.recurse_submodules))
                .show_ui(ui, |ui| {
                    for choice in [
                        RecurseSubmodules::None,
                        RecurseSubmodules::Check,
                        RecurseSubmodules::OnDemand,
                    ] {
                        let text = recurse_label(choice);
                        ui.selectable_value(&mut self.recurse_submodules, choice, text);
                    }
                })
                .response
                .labelled_by(label.id);
        });
        ui.checkbox(&mut self.replace_tracking, tr("Replace tracking reference"));
        if let Some(on_github) = self.data.on_github {
            ui.add_enabled_ui(on_github, |ui| {
                let text = tr("Create pull request after push");
                ui.checkbox(&mut self.create_pull_request, text)
                    .on_disabled_hover_text(tr("No remote of this repository is on GitHub."));
            });
        }
        entered
    }

    fn tag_tab(&mut self, ui: &mut Ui) -> bool {
        const LABEL: f32 = 110.0;
        let mut entered = false;
        labeled(ui, tr("Tag to push"), LABEL, |ui, label| {
            let mut items = vec![ALL_REFS.to_owned()];
            items.extend(self.data.tags.iter().cloned());
            let field = combo_box(
                ui,
                &mut self.tag,
                "push_tag",
                tr("Tag list"),
                label,
                280.0,
                &items,
            );
            entered |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        });
        labeled(ui, "", LABEL, |ui, _| {
            ui.checkbox(&mut self.force_tags, tr("Force push"));
        });
        entered
    }

    /// The checks of `PushChanges`.
    fn submit(&mut self) -> DialogOutcome {
        self.propose();
        if self.to_url && self.url.trim().is_empty() {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr("Please select a destination directory").to_owned(),
            );
        }
        if !self.to_url && self.data.remotes.is_empty() {
            return DialogOutcome::Refuse(
                tr("Push to remote"),
                tr("Please configure a remote repository first.\n\nAdd one with the \"Manage remotes\" \
                 button of this dialog.")
                    .to_owned(),
            );
        }
        let destination = if self.to_url {
            self.url.trim()
        } else {
            self.remote.trim()
        };
        if destination.is_empty() {
            return DialogOutcome::Refuse(
                tr("Error"),
                tr("Please select a remote repository").to_owned(),
            );
        }
        let (what, force) = match self.tab {
            PushTab::Branch => {
                let local = self.branch.trim();
                let remote_branch = self.remote_branch.trim();
                if local != ALL_REFS && (local.is_empty() || remote_branch.is_empty()) {
                    return DialogOutcome::Refuse(
                        tr("Error"),
                        tr("No branch is selected, cannot push.").to_owned(),
                    );
                }
                let force = if self.force {
                    ForceMode::Force
                } else if self.force_with_lease {
                    ForceMode::WithLease
                } else {
                    ForceMode::None
                };
                if local != ALL_REFS
                    && let Some(why) = remote_branch_refusal(remote_branch)
                {
                    return DialogOutcome::Refuse(tr("Push"), why);
                }
                let what = PushWhat::Branch {
                    local: local.to_owned(),
                    remote_branch: remote_branch.to_owned(),
                };
                (what, force)
            }
            PushTab::Tag => {
                let tag = self.tag.trim();
                if tag.is_empty() {
                    return DialogOutcome::Refuse(
                        tr("Error"),
                        tr("You need to select a tag to push or select \"Push all tags\".")
                            .to_owned(),
                    );
                }
                // Tags cannot be pushed with force-with-lease.
                let force = if self.force_tags {
                    ForceMode::Force
                } else {
                    ForceMode::None
                };
                let tag = (tag != ALL_REFS).then(|| tag.to_owned());
                (PushWhat::Tag(tag), force)
            }
            PushTab::Multiple => match self.multiple.pushes(destination) {
                Ok(branches) if branches.is_empty() => return DialogOutcome::Open,
                Ok(branches) => (PushWhat::Multiple(branches), ForceMode::None),
                Err(why) => return DialogOutcome::Refuse(tr("Push"), why),
            },
        };
        DialogOutcome::Push(PushPlan {
            destination: destination.to_owned(),
            is_url: self.to_url,
            what,
            force,
            lease: None,
            set_upstream: self.tab == PushTab::Branch && self.replace_tracking,
            new_branch_accepted: false,
            tracking_answered: false,
            force_answered: false,
            delete_answered: false,
            retried: false,
            recurse_submodules: self.recurse_submodules,
            create_pull_request: self.tab == PushTab::Branch
                && self.create_pull_request
                && self.data.on_github == Some(true),
        })
    }
}

/// Why `name` cannot be typed as the branch to push to: git would create a branch called
/// `HEAD`, and takes a full ref for what it says, a tag too.
pub(crate) fn remote_branch_refusal(name: &str) -> Option<String> {
    if name == "HEAD" {
        Some(
            tr("\"HEAD\" cannot be the name of the remote branch. Enter a branch name.").to_owned(),
        )
    } else if name.starts_with("refs/") {
        Some(trf(
            "\"{0}\" is a full ref name. Enter the name of the remote branch alone, \"main\" \
             rather than \"refs/heads/main\".",
            &[&name],
        ))
    } else {
        None
    }
}

/// The names in the delete dialog's box; only spaces separate them.
fn typed_names(text: &str) -> impl Iterator<Item = &str> {
    text.split(' ').filter(|n| !n.is_empty())
}

impl DeleteRemoteDialog {
    /// The local branches that track one of the selected remote branches.
    fn tracking(&self) -> Vec<String> {
        let names: Vec<&str> = typed_names(&self.text).collect();
        self.data
            .locals()
            .filter(|b| b.upstream.as_deref().is_some_and(|u| names.contains(&u)))
            .map(|b| b.name.clone())
            .collect()
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> DialogOutcome {
        const LABEL: f32 = 95.0;
        const MAX_SHOWN: usize = 8;
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let field = labeled(ui, tr("Select branches"), LABEL, |ui, label| {
            let mut margin = widgets::TEXT_BOX_MARGIN;
            margin.right += COMBO_ARROW_WIDTH as i8;
            ui.add_sized(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.text)
                    .margin(margin)
                    .id(Id::unique("delete_remote_names")),
            )
            .labelled_by(label)
        });
        if field.changed() {
            self.error = None;
        }
        self.check_list(ui, field.rect);
        if let Some(error) = &self.error {
            error_line(ui, error);
        }
        ui.checkbox(
            &mut self.delete_remote,
            tr("Delete branch(es) from remote repository"),
        );
        let tracking = self.tracking();
        ui.add_enabled(
            !tracking.is_empty(),
            egui::Checkbox::new(
                &mut self.delete_local,
                tr("Delete local tracking branch (if available)"),
            ),
        );
        if tracking.is_empty() {
            self.delete_local = false;
        } else {
            let mut text = tr("Local tracking branche(s) candidate to deletion:").to_owned();
            for name in tracking.iter().take(MAX_SHOWN) {
                text += &format!("\n - {name}");
            }
            if tracking.len() > MAX_SHOWN {
                text += &format!(
                    "
{}...",
                    trf("and {0} more", &[&(tracking.len() - MAX_SHOWN)])
                );
            }
            ui.label(text);
        }
        let clicked = default_button(ui, None, tr("Delete"), 75.0, self.delete_remote);
        if (clicked || enter) && self.delete_remote {
            self.submit()
        } else {
            DialogOutcome::Open
        }
    }

    fn check_list(&mut self, ui: &mut Ui, field: Rect) {
        let arrow = combo_arrow(
            ui,
            field,
            Id::unique("delete_remote_arrow"),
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
                    for branch in self.data.branches.iter().filter(|b| b.is_remote) {
                        let mut names: Vec<&str> = typed_names(&self.text).collect();
                        let mut checked = names.contains(&branch.name.as_str());
                        if ui.checkbox(&mut checked, &branch.name).changed() {
                            if checked {
                                names.push(&branch.name);
                            } else {
                                names.retain(|n| *n != branch.name);
                            }
                            self.text = names.join(" ");
                            self.error = None;
                        }
                    }
                });
            });
    }

    fn submit(&mut self) -> DialogOutcome {
        if !self.delete_remote {
            return DialogOutcome::Open;
        }
        let mut plan = DeletePlan::default();
        for name in typed_names(&self.text) {
            let known = self
                .data
                .branches
                .iter()
                .find(|b| b.is_remote && b.name == name);
            let split = known.and_then(|b| Some((b, self.data.split_remote(name)?)));
            let Some((branch, (remote, short))) = split else {
                self.error = Some(trf("“{0}” is not a remote branch.", &[&name]));
                return DialogOutcome::Open;
            };
            plan.unmerged |= !self.data.merged_remotes.contains(&branch.full_ref);
            match plan.groups.iter_mut().find(|(r, _)| *r == remote) {
                Some((_, names)) => names.push(short),
                None => plan.groups.push_back((remote, vec![short])),
            }
        }
        if plan.groups.is_empty() {
            return DialogOutcome::Open;
        }
        if self.delete_local {
            plan.locals = self.tracking();
        }
        DialogOutcome::Delete(plan)
    }
}

/// GE's entries of "Recursive submodules".
fn recurse_label(recurse: RecurseSubmodules) -> &'static str {
    match recurse {
        RecurseSubmodules::None => tr("None"),
        RecurseSubmodules::Check => tr("Check"),
        RecurseSubmodules::OnDemand => tr("On-demand"),
    }
}
