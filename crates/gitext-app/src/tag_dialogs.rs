//! The tag dialogs: GE's "Create tag" (`FormCreateTag`) and "Delete tag" (`FormDeleteTag`), the
//! question before pushing one tag and the details of a tag. [`crate::tag_ops`] runs what they
//! ask for.

use egui::{
    Context, Frame, Id, Key, Margin, Modifiers, Popup, PopupCloseBehavior, Rect, Response,
    ScrollArea, Stroke, TextEdit, Ui, vec2,
};
use gitext_git::{CreateTag, ForceMode, ObjectId, TagDetails, TagKind};
use gitext_i18n::{tr, tr_in, trf};
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{
    DropDown, combo_arrow, commit_summary, default_button, default_button_response, error_slot,
    focus_selected, labeled, summary_commit,
};
use crate::dialogs;
use crate::fmt;
use crate::repo::RepoView;

const WIDTH: f32 = 500.0;
const LABEL: f32 = 170.0;
/// The room the arrow of a combo box takes from its text.
const ARROW: f32 = 18.0;

/// What a dialog asks for.
pub(crate) enum TagResult {
    Open,
    Close,
    /// A message box over the dialog.
    Refuse(&'static str, String),
    Create {
        options: CreateTag,
        /// The remote to push the new tag to.
        push_to: Option<String>,
    },
    Delete {
        names: Vec<String>,
        /// The remote to delete the tags from as well.
        remote: Option<String>,
    },
    Push {
        tag: String,
        remote: String,
        force: ForceMode,
    },
}

/// What GE's "Create tag" combo box offers (`TagOperation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Lightweight,
    Annotated,
    SignDefault,
    SignWithKey,
}

impl Kind {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Lightweight, "Lightweight tag"),
        (Self::Annotated, "Annotated tag"),
        (Self::SignDefault, "Sign with default GPG"),
        (Self::SignWithKey, "Sign with specific GPG"),
    ];

    fn label(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(kind, _)| *kind == self)
            .map_or("", |(_, label)| label)
    }
}

/// The remotes of the repository and the one to offer first.
#[derive(Clone, Debug, Default)]
pub(crate) struct Remotes {
    pub(crate) names: Vec<String>,
    /// That of the checked-out branch, else "origin", else the first one.
    pub(crate) current: Option<String>,
}

pub(crate) struct CreateDialog {
    name: String,
    focus: bool,
    /// The last checked name and why it cannot be used.
    checked: Option<(String, Result<(), String>)>,
    checking: Option<String>,
    /// The tags there are: with "Force" one of them may be moved.
    tags: Vec<String>,
    revision: String,
    /// The commit the dialog was opened on and the text shown for it.
    preset: Option<(String, ObjectId)>,
    force: bool,
    push: bool,
    remote: Option<String>,
    kind: Kind,
    key: String,
    message: String,
}

impl CreateDialog {
    pub(crate) fn new(target: Option<ObjectId>, tags: Vec<String>, remotes: &Remotes) -> Self {
        let preset = target.map(|id| (id.short(10), id));
        Self {
            name: String::new(),
            focus: true,
            checked: None,
            checking: None,
            tags,
            revision: preset.as_ref().map(|(s, _)| s.clone()).unwrap_or_default(),
            preset,
            force: false,
            push: false,
            remote: remotes.current.clone(),
            kind: Kind::Lightweight,
            key: String::new(),
            message: String::new(),
        }
    }

    /// Why the typed name cannot be used, as far as that is known.
    fn name_error(&self) -> Option<&str> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some(tr("Enter tag name."));
        }
        // "Force" moves a tag that is there.
        if self.force && self.tags.iter().any(|t| t == name) {
            return None;
        }
        match &self.checked {
            Some((checked, Err(reason))) if *checked == self.name => Some(reason),
            _ => None,
        }
    }

    /// The name to check now, if there is one and no check is running.
    pub(crate) fn name_to_check(&mut self) -> Option<String> {
        let known =
            self.checked.as_ref().is_some_and(|c| c.0 == self.name) || self.name.trim().is_empty();
        if known || self.checking.is_some() {
            return None;
        }
        self.checking = Some(self.name.clone());
        self.checking.clone()
    }

    pub(crate) fn name_checked(&mut self, name: String, result: Result<(), String>) {
        if self.checking.as_ref() == Some(&name) {
            self.checking = None;
        }
        self.checked = Some((name, result));
    }

    fn show(&mut self, ui: &mut Ui, repo: Option<&RepoView>, enter: bool) -> TagResult {
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = enter;
        let field = labeled(ui, tr("Tag name"), LABEL, |ui, label| {
            ui.add_sized(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.name).id(Id::unique("create_tag_name")),
            )
            .labelled_by(label)
        });
        if std::mem::take(&mut self.focus) {
            field.request_focus();
        }
        submit |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        labeled(ui, tr("Create tag at this revision"), LABEL, |ui, label| {
            ui.add_sized(
                vec2(width - 70.0, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.revision),
            )
            .labelled_by(label);
            ui.checkbox(&mut self.force, tr("Force"))
                .on_hover_text(tr("Move the tag if it exists"));
        });
        let commit = summary_commit(repo, &self.revision, self.preset.as_ref());
        commit_summary(ui, repo, commit);
        labeled(ui, "", LABEL, |ui, _| match &self.remote {
            Some(remote) => {
                ui.checkbox(&mut self.push, trf("Push tag to '{0}'", &[&remote]));
            }
            None => {
                ui.add_enabled(false, egui::Checkbox::new(&mut self.push, tr("Push tag")))
                    .on_disabled_hover_text(tr("The repository has no remote"));
            }
        });
        labeled(ui, tr("Type of tag"), LABEL, |ui, label| {
            let items = Kind::ALL.map(|(_, text)| tr(text).to_owned());
            let (response, picked) = DropDown {
                id: ui.make_persistent_id("create_tag_kind"),
                size: vec2(width, metrics::TEXT_BOX_HEIGHT),
                name: "",
                shown: tr(self.kind.label()),
                current: Kind::ALL.iter().position(|(kind, _)| *kind == self.kind),
                focusable: true,
            }
            .show(ui, &items);
            response.labelled_by(label);
            if let Some(i) = picked {
                self.kind = Kind::ALL[i].0;
            }
        });
        labeled(ui, tr("Specific Key Id"), LABEL, |ui, label| {
            ui.add_enabled_ui(self.kind == Kind::SignWithKey, |ui| {
                ui.add_sized(
                    vec2(width, metrics::TEXT_BOX_HEIGHT),
                    widgets::text_box(&mut self.key),
                )
                .labelled_by(label);
            });
        });
        let label = ui.label(tr("Message"));
        ui.add_enabled(
            self.kind != Kind::Lightweight,
            TextEdit::multiline(&mut self.message)
                .desired_rows(4)
                .desired_width(ui.available_width()),
        )
        .labelled_by(label.id);
        error_slot(ui, self.name_error());
        let enabled = self.name_error().is_none();
        submit |= default_button(ui, Some(Icon::TagCreate), tr("Create tag"), 100.0, enabled);
        if !(submit && enabled) {
            return TagResult::Open;
        }
        // What the loaded history does not know, such as `HEAD~2`, git resolves.
        let typed = self.revision.trim();
        let target = commit
            .map(|id| id.to_hex())
            .or_else(|| (!typed.is_empty()).then(|| typed.to_owned()));
        let Some(target) = target else {
            return TagResult::Refuse(
                tr("Tag"),
                tr("Select 1 revision to create the tag on.").to_owned(),
            );
        };
        let kind = match self.kind {
            Kind::Lightweight => TagKind::Lightweight,
            Kind::Annotated => TagKind::Annotated,
            Kind::SignDefault => TagKind::Signed { key: None },
            Kind::SignWithKey if self.key.trim().is_empty() => {
                return TagResult::Refuse(
                    tr("Tag"),
                    tr("Enter the id of the signing key.").to_owned(),
                );
            }
            Kind::SignWithKey => TagKind::Signed {
                key: Some(self.key.trim().to_owned()),
            },
        };
        TagResult::Create {
            options: CreateTag {
                name: self.name.trim().to_owned(),
                target,
                kind,
                message: self.message.clone(),
                force: self.force,
            },
            push_to: self.remote.clone().filter(|_| self.push),
        }
    }
}

/// A combo box of the remotes.
/// Also `true` if Enter was pressed on the closed box, which is left to the dialog.
fn remote_combo(
    ui: &mut Ui,
    id: &'static str,
    remote: &mut String,
    names: &[String],
    width: f32,
) -> (Response, bool) {
    let id = ui.make_persistent_id(id);
    let enter = ui.is_enabled()
        && ui.memory(|m| m.has_focus(id))
        && !Popup::is_id_open(ui.ctx(), id.with("popup"))
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let (response, picked) = DropDown {
        id,
        size: vec2(width, metrics::TEXT_BOX_HEIGHT),
        name: tr("Remote"),
        shown: remote,
        current: names.iter().position(|name| name == remote),
        focusable: true,
    }
    .show(ui, names);
    if let Some(i) = picked {
        remote.clone_from(&names[i]);
    }
    (response, enter)
}

pub(crate) struct DeleteDialog {
    /// The names, separated by spaces: a tag name has none.
    text: String,
    pub(crate) tags: Vec<String>,
    from_remote: bool,
    remote: String,
    remotes: Vec<String>,
    error: Option<String>,
    focus: bool,
}

impl DeleteDialog {
    pub(crate) fn new(names: &[String], tags: Vec<String>, remotes: &Remotes) -> Self {
        Self {
            text: names.join(" "),
            tags,
            from_remote: false,
            remote: remotes.current.clone().unwrap_or_default(),
            remotes: remotes.names.clone(),
            error: None,
            focus: true,
        }
    }

    fn names(&self) -> impl Iterator<Item = &str> {
        self.text.split(' ').filter(|n| !n.is_empty())
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> TagResult {
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        let mut submit = enter;
        let field = labeled(ui, tr("Select tags"), LABEL, |ui, label| {
            let mut margin = widgets::TEXT_BOX_MARGIN;
            margin.right += ARROW as i8;
            ui.add_sized(
                vec2(width, metrics::TEXT_BOX_HEIGHT),
                widgets::text_box(&mut self.text)
                    .margin(margin)
                    .id(Id::unique("delete_tag_names")),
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
        ui.label(tr(
            "This will delete the selected tags from the (local) repository.",
        ));
        let has_remote = !self.remotes.is_empty();
        ui.add_enabled(
            has_remote,
            egui::Checkbox::new(
                &mut self.from_remote,
                tr("Delete tag also from the following remote:"),
            ),
        );
        labeled(ui, "", LABEL, |ui, _| {
            ui.add_enabled_ui(self.from_remote, |ui| {
                remote_combo(
                    ui,
                    "delete_tag_remote",
                    &mut self.remote,
                    &self.remotes,
                    width,
                );
            });
        });
        ui.label(
            egui::RichText::new(tr(
                "(includes information about deleting tags which are already pushed)",
            ))
            .color(palette().text_muted),
        );
        error_slot(ui, self.error.as_deref());
        let enabled = self.names().next().is_some();
        submit |= default_button(ui, Some(Icon::TagDelete), tr("Delete"), 75.0, enabled);
        if !(submit && enabled) {
            return TagResult::Open;
        }
        let names: Vec<String> = self.names().map(str::to_owned).collect();
        if let Some(unknown) = names.iter().find(|n| !self.tags.contains(n)) {
            self.error = Some(trf("“{0}” is not a tag.", &[&unknown]));
            return TagResult::Open;
        }
        TagResult::Delete {
            names,
            remote: (self.from_remote && has_remote).then(|| self.remote.clone()),
        }
    }

    /// The drop-down of the box: a check box per tag.
    fn check_list(&mut self, ui: &mut Ui, field: Rect) {
        let arrow = combo_arrow(ui, field, Id::unique("delete_tag_arrow"), tr("Tag list"));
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
                let area = ScrollArea::vertical().max_height(240.0);
                widgets::scroll_area(ui, area, |ui| {
                    let mut names: Vec<&str> =
                        self.text.split(' ').filter(|n| !n.is_empty()).collect();
                    let mut changed = false;
                    for tag in &self.tags {
                        let mut ticked = names.iter().any(|n| n == tag);
                        if ui.checkbox(&mut ticked, tag).changed() {
                            changed = true;
                            if ticked {
                                names.push(tag);
                            } else {
                                names.retain(|n| n != tag);
                            }
                        }
                    }
                    if changed {
                        self.text = names.join(" ");
                        self.error = None;
                    }
                });
            });
    }
}

pub(crate) struct PushDialog {
    tag: String,
    remote: String,
    remotes: Vec<String>,
    force: bool,
    /// The list of remotes has yet to take the keyboard.
    focus: bool,
}

impl PushDialog {
    pub(crate) fn new(tag: String, remotes: &Remotes) -> Self {
        Self {
            tag,
            remote: remotes.current.clone().unwrap_or_default(),
            remotes: remotes.names.clone(),
            force: false,
            focus: true,
        }
    }

    fn show(&mut self, ui: &mut Ui, enter: bool) -> TagResult {
        let width = ui.available_width() - LABEL - ui.spacing().item_spacing.x;
        ui.label(trf("Push the tag '{0}' to a remote.", &[&self.tag]));
        let (remote, entered) = labeled(ui, tr("Remote"), LABEL, |ui, _| {
            remote_combo(
                ui,
                "push_tag_remote",
                &mut self.remote,
                &self.remotes,
                width,
            )
        });
        if self.focus && !ui.is_sizing_pass() && ui.is_enabled() {
            remote.request_focus();
            self.focus = false;
        }
        labeled(ui, "", LABEL, |ui, _| {
            ui.checkbox(&mut self.force, tr("Force")).on_hover_text(tr(
                "Overwrite the tag if the remote has another one of this name",
            ));
        });
        if default_button(ui, Some(Icon::Push), tr("Push"), 75.0, true) || enter || entered {
            return TagResult::Push {
                tag: self.tag.clone(),
                remote: self.remote.clone(),
                force: if self.force {
                    ForceMode::Force
                } else {
                    ForceMode::None
                },
            };
        }
        TagResult::Open
    }
}

fn details(ui: &mut Ui, tag: &TagDetails, enter: bool) -> TagResult {
    let row = |ui: &mut Ui, caption: &str, value: String| {
        labeled(ui, caption, 80.0, |ui, _| {
            ui.add(egui::Label::new(value).wrap());
        });
    };
    row(ui, tr("Tag:"), tag.name.clone());
    row(ui, tr_in("FormSubmodules", "Commit:"), tag.target.to_hex());
    match &tag.annotation {
        None => {
            ui.label(tr(
                "A lightweight tag: it has no tagger, date or message of its own.",
            ));
        }
        Some(note) => {
            row(
                ui,
                tr("Tagger:"),
                format!("{} <{}>", note.tagger_name, note.tagger_email),
            );
            row(
                ui,
                tr("Date:"),
                fmt::relative_and_full(fmt::now_unix(), note.time),
            );
            if note.signed {
                ui.label(tr("The tag is signed; the signature was not verified."));
            }
            Frame::NONE
                .fill(palette().window_bg)
                .stroke(Stroke::new(1.0, palette().control_border))
                .inner_margin(Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let area = ScrollArea::vertical().max_height(200.0);
                    widgets::scroll_area(ui, area, |ui| {
                        ui.add(egui::Label::new(note.message.trim_end()).wrap());
                    });
                });
        }
    }
    let close = default_button_response(ui, None, tr("Close"), 75.0, true);
    dialogs::default_focus(ui, &close, "tag_details_dialog");
    if close.clicked() || enter {
        return TagResult::Close;
    }
    TagResult::Open
}

pub(crate) enum TagDialog {
    Create(Box<CreateDialog>),
    Delete(DeleteDialog),
    Push(PushDialog),
    Details(Box<TagDetails>),
}

impl TagDialog {
    /// Draw the dialog. While a command runs (`progress` says which) it takes no input.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        repo: Option<&RepoView>,
        progress: Option<&str>,
    ) -> TagResult {
        let busy = progress.is_some();
        let (id, title) = match self {
            Self::Create(_) => ("create_tag_dialog", tr("Create tag")),
            Self::Delete(_) => ("delete_tag_dialog", tr("Delete tag")),
            Self::Push(_) => ("push_tag_dialog", tr("Push tag")),
            Self::Details(_) => ("tag_details_dialog", tr("Tag details")),
        };
        let (result, close) = dialogs::dialog(ctx, id, title, WIDTH, |ui| {
            if busy {
                ui.disable();
            }
            // Enter is the default button, unless a focused widget takes it itself.
            let enter =
                !busy && dialogs::nothing_focused(ui) && ui.input(|i| i.key_pressed(Key::Enter));
            let result = match self {
                Self::Create(d) => d.show(ui, repo, enter),
                Self::Delete(d) => d.show(ui, enter),
                Self::Push(d) => d.show(ui, enter),
                Self::Details(d) => details(ui, d, enter),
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
            TagResult::Open
        } else if close && matches!(result, TagResult::Open) {
            TagResult::Close
        } else {
            result
        }
    }
}
