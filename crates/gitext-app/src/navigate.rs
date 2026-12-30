//! GE's Navigate menu: from the selected commit to another one. Back and forward through what was
//! selected, the parents and children, the common ancestor, "Go to commit" (`FormGoToCommit`) and
//! the hotkeys of the quick search.

use egui::{Context, InputState, Key, Modifiers, ViewportId};
use gitext_git::{ObjectId, resolve_commit};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::{Icon, widgets};

use crate::artificial::{Artificial, is_artificial};
use crate::desktop::open_url;
use crate::repo::RepoView;
use crate::{Action, Dialog, GitExtApp, dialogs};

/// What the examples of the "Go to commit" window link to.
const REVPARSE_URL: &str = "https://git-scm.com/docs/git-rev-parse#_specifying_revisions";
/// Width of the "Go to commit" window.
const GOTO_WIDTH: f32 = 460.0;

/// An entry of the Navigate menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavCommand {
    /// Between the artificial rows and the checked-out commit.
    ToggleHead,
    CurrentRevision,
    GotoDialog,
    Child,
    Parent,
    FirstParent,
    LastParent,
    CommonAncestor,
    Backward,
    Forward,
    QuickSearch,
    QuickNext,
    QuickPrevious,
}

/// What "Go to commit" holds.
#[derive(Debug, Default)]
struct GotoDialog {
    expression: String,
    /// The first frame gives the text box the keyboard.
    shown: bool,
}

/// What Navigate remembers.
#[derive(Debug, Default)]
pub(crate) struct Navigation {
    /// What was selected before, the latest last.
    back: Vec<ObjectId>,
    /// What "back" left.
    forward: Vec<ObjectId>,
    current: Option<ObjectId>,
    dialog: Option<GotoDialog>,
}

impl Navigation {
    /// Whether "Go to commit" is open.
    pub(crate) fn is_active(&self) -> bool {
        self.dialog.is_some()
    }

    /// Note what is selected now.
    pub(crate) fn note(&mut self, selected: Option<ObjectId>) {
        let Some(id) = selected else { return };
        if self.current != Some(id) {
            self.back.extend(self.current);
            self.current = Some(id);
            self.forward.clear();
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn step(&mut self, back: bool) -> Option<ObjectId> {
        let (from, to) = if back {
            (&mut self.back, &mut self.forward)
        } else {
            (&mut self.forward, &mut self.back)
        };
        let id = from.pop()?;
        to.extend(self.current);
        self.current = Some(id);
        Some(id)
    }
}

/// GE's hotkeys. Before those of the other menus: Ctrl+G and Ctrl+B also match with Shift, and
/// Ctrl+Up also with Alt. Not while a text is being typed.
pub(crate) fn hotkeys(i: &mut InputState, typing: bool, actions: &mut Vec<Action>) {
    use NavCommand as C;
    let ctrl = Modifiers::COMMAND;
    let shift = Modifiers::COMMAND | Modifiers::SHIFT;
    let alt = Modifiers::ALT;
    for (modifiers, key, command) in [
        (shift, Key::G, C::GotoDialog),
        (shift, Key::C, C::CurrentRevision),
        (ctrl, Key::Backslash, C::ToggleHead),
        (ctrl, Key::N, C::Child),
        (ctrl, Key::P, C::Parent),
        (ctrl, Key::ArrowLeft, C::FirstParent),
        (ctrl, Key::ArrowRight, C::LastParent),
        (alt, Key::ArrowLeft, C::Backward),
        (alt, Key::ArrowRight, C::Forward),
        (alt, Key::ArrowUp, C::QuickPrevious),
        (alt, Key::ArrowDown, C::QuickNext),
    ] {
        // With Shift they are other commands.
        if (modifiers == shift || !i.modifiers.shift)
            && !(typing && command != C::GotoDialog)
            && i.consume_key(modifiers, key)
        {
            actions.push(Action::Navigate(command));
        }
    }
}

/// The commit a parent or child command goes to.
fn relative_of(
    view: &mut RepoView,
    command: NavCommand,
    came_from: Option<ObjectId>,
) -> Vec<ObjectId> {
    let Some(selected) = view.selected else {
        return Vec::new();
    };
    if command == NavCommand::Child {
        let mut children = view.children_of(&selected);
        // Back down to where one came from; else the topmost child.
        if let Some(id) = came_from.filter(|id| children.contains(id)) {
            return vec![id];
        }
        children.sort_by_key(|id| view.graph.try_get_row_index(id));
        children.truncate(1);
        return children;
    }
    let Some(rev) = view.selected_revision() else {
        return Vec::new();
    };
    let parents = rev.graph_parents();
    let parent = if command == NavCommand::LastParent {
        parents.last()
    } else {
        parents.first()
    };
    parent.copied().into_iter().collect()
}

/// The next of the working directory, the commit index and HEAD that has something to show.
fn toggled(view: &RepoView) -> Option<ObjectId> {
    let head = view.refs.as_ref().and_then(|r| r.head.id);
    let dirty = |which: Artificial| {
        view.index_of(&which.id()).is_some()
            && view.change_counts(which).is_some_and(|c| !c.is_empty())
    };
    let cycle = [Some(Artificial::WorkTree), Some(Artificial::Index), None];
    let at = view.selected.and_then(Artificial::of);
    let from = cycle.iter().position(|&c| c == at).unwrap_or(2);
    (1..=cycle.len())
        .map(|step| cycle[(from + step) % cycle.len()])
        .find_map(|next| match next {
            Some(which) => dirty(which).then_some(which.id()),
            None => head,
        })
}

impl GitExtApp {
    fn error_box(&mut self, ctx: &Context, title: &str, text: String) {
        self.dialog = Some(Dialog::Message {
            title: title.to_owned(),
            text,
            icon: Icon::Warning,
        });
        ctx.request_repaint();
    }

    pub(crate) fn navigate(&mut self, ctx: &Context, command: NavCommand) {
        use NavCommand as C;
        let Some(view) = &mut self.repo else { return };
        let target = match command {
            C::GotoDialog => {
                self.nav.dialog = Some(GotoDialog::default());
                ctx.request_repaint();
                None
            }
            C::ToggleHead => toggled(view),
            C::CurrentRevision => view.refs.as_ref().and_then(|r| r.head.id),
            C::Child | C::Parent | C::FirstParent | C::LastParent => {
                let came_from = self.nav.back.last().copied();
                relative_of(view, command, came_from).first().copied()
            }
            C::CommonAncestor => return self.go_to_common_ancestor(ctx),
            C::Backward => self.nav.step(true),
            C::Forward => self.nav.step(false),
            C::QuickSearch => {
                self.grid.want_focus = true;
                self.dialog = Some(Dialog::Message {
                    title: tr("Quick search").to_owned(),
                    text: tr("Start typing in revision grid to start quick search.").to_owned(),
                    icon: Icon::Information,
                });
                ctx.request_repaint();
                None
            }
            C::QuickNext | C::QuickPrevious => {
                let now = ctx.input(|i| i.time);
                let wake_ctx = ctx.clone();
                self.grid
                    .search_again(view, command == C::QuickNext, now, move || {
                        wake_ctx.request_repaint_of(ViewportId::ROOT)
                    });
                ctx.request_repaint();
                None
            }
        };
        if let Some(id) = target {
            self.go_to(ctx, id);
        }
    }

    /// The best common ancestor of the selected commits, or of the selected one and HEAD.
    fn go_to_common_ancestor(&mut self, ctx: &Context) {
        let Some(view) = &self.repo else { return };
        let Some(head) = view.refs.as_ref().and_then(|r| r.head.id) else {
            return;
        };
        let mut ids = self.grid.selection(view.selected);
        if ids.is_empty() {
            return;
        }
        // The artificial rows stand for HEAD.
        for id in &mut ids {
            if is_artificial(*id) {
                *id = head;
            }
        }
        if ids.len() < 2 {
            ids.push(head);
        }
        let mut args = vec!["merge-base".to_owned()];
        if ids.len() > 2 {
            args.push("--octopus".to_owned());
        }
        args.extend(ids.iter().map(ObjectId::to_hex));
        let out = view.info.runner().run(&args);
        let title = tr("Cannot find a common ancestor");
        match out {
            Ok(out) if out.success() => {
                if let Ok(id) = out.stdout_lossy().trim().parse() {
                    self.go_to(ctx, id);
                }
            }
            Ok(out) if out.code == Some(1) => self.error_box(
                ctx,
                title,
                tr("There is no common ancestor for the selected commits.").to_owned(),
            ),
            Ok(out) => self.error_box(ctx, title, out.stderr_lossy().trim().to_owned()),
            Err(e) => self.error_box(ctx, title, e.to_string()),
        }
    }

    /// Go to what `expression` names, as git reads it.
    fn go_to_expression(&mut self, ctx: &Context, expression: &str) {
        let Some(view) = &self.repo else { return };
        let Ok(id) = resolve_commit(&view.info.runner(), expression) else {
            return self.error_box(ctx, tr("Error"), tr("Cannot find git revision").to_owned());
        };
        if !view.is_loading() && view.index_of(&id).is_none() {
            let remove = if view.is_filtered() {
                tr(" Remove the revision filter.")
            } else {
                ""
            };
            let text = trf(
                "Revision \"{0}\" is not visible in the revision grid.{1}",
                &[&id.short(8), &remove],
            );
            return self.error_box(ctx, tr("Cannot find revision"), text);
        }
        self.go_to(ctx, id);
    }

    /// Draw "Go to commit" while it is open.
    pub(crate) fn show_goto(&mut self, ctx: &Context) {
        let Some(mut state) = self.nav.dialog.take() else {
            return;
        };
        let Some(view) = &self.repo else { return };
        let mut tags = Vec::new();
        let mut branches = Vec::new();
        for r in view.refs.iter().flat_map(|refs| refs.refs.iter()) {
            match r.kind {
                gitext_git::RefKind::Tag => tags.push(r.short_name().to_owned()),
                gitext_git::RefKind::LocalBranch | gitext_git::RefKind::RemoteBranch => {
                    branches.push(r.short_name().to_owned());
                }
                _ => {}
            }
        }
        let mut go = None;
        let title = tr("Go to commit");
        let ((), close) = dialogs::dialog(ctx, "goto_commit_dialog", title, GOTO_WIDTH, |ui| {
            let label = ui.label(tr("Commit expression:"));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 90.0).max(0.0);
                let field = ui
                    .add_sized(
                        [width, metrics::TEXT_BOX_HEIGHT],
                        widgets::text_box(&mut state.expression),
                    )
                    .labelled_by(label.id);
                if !std::mem::replace(&mut state.shown, true) {
                    field.request_focus();
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let size = [80.0, metrics::DIALOG_BUTTON_HEIGHT];
                if ui.add_sized(size, egui::Button::new(tr("Go"))).clicked() || enter {
                    go = Some(state.expression.trim().to_owned());
                }
            });
            ui.add_space(6.0);
            for (name, caption, values) in [
                ("goto_tag", tr("Go to tag:"), &tags),
                ("goto_branch", tr("Go to branch:"), &branches),
            ] {
                ui.horizontal(|ui| {
                    let label = ui.label(caption);
                    let combo = egui::ComboBox::from_id_salt(name)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for value in values {
                                if ui.selectable_label(false, value).clicked() {
                                    go = Some(value.clone());
                                }
                            }
                        });
                    combo.response.labelled_by(label.id);
                });
            }
            ui.add_space(8.0);
            ui.label(tr("Commit expression examples:\n\
                 - complete commit hash: e. g.: 8eab51fcb9c4538eb74c4dcd4c31ffd693ad25c9\n\
                 - partial commit hash (if unique): e. g.: 8eab51fcb9c453\n\
                 - tag name\n\
                 - branch name"));
            if ui.link(tr("More see git-rev-parse")).clicked() {
                open_url(ui.ctx(), REVPARSE_URL);
            }
        });
        match go.filter(|text| !text.is_empty()) {
            Some(expression) => self.go_to_expression(ctx, &expression),
            None if close => ctx.request_repaint(),
            None => self.nav.dialog = Some(state),
        }
    }
}
