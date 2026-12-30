//! The strip above the commit message (GE's `toolbarCommit`): the "Commit message" menu of
//! earlier messages, "Options", "Commit templates" and "Create branch".

use egui::{Frame, Margin, Popup, PopupCloseBehavior, Ui};
use gitext_i18n::tr;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::commit_templates::{COMMIT_TYPES, CONVENTIONAL_COMMITS_URL, FOOTERS, SKIP_CI};
use crate::commit_window::{CommitWindow, Gpg, Side};
use crate::desktop::open_url;
use crate::ui_chrome::{menu_item, menu_separator, popup_style, submenu};

/// Longest label of an earlier message, as GE cuts them.
const LABEL_CHARS: usize = 72;
const OPTIONS_WIDTH: f32 = 290.0;
const MORE_WIDTH: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Messages,
    Options,
    Templates,
    CreateBranch,
}

impl Item {
    fn parts(self) -> (Icon, &'static str, f32) {
        match self {
            Self::Messages => (Icon::CommitSummary, tr("Commit message"), 120.0),
            Self::Options => (Icon::Settings, tr("Options"), 80.0),
            Self::Templates => (Icon::File, tr("Commit templates"), 130.0),
            Self::CreateBranch => (Icon::BranchCreate, tr("Create branch"), 110.0),
        }
    }
}

/// The entries of the strip. What does not fit goes into the menu of GE's `»`.
pub(crate) fn strip(ui: &mut Ui, w: &mut CommitWindow) {
    let items = [
        Item::Messages,
        Item::Options,
        Item::Templates,
        Item::CreateBranch,
    ];
    for (at, item) in items.into_iter().enumerate() {
        let (icon, text, width) = item.parts();
        // Room for the `»` too, unless this is the last.
        let more = if at + 1 < items.len() {
            MORE_WIDTH
        } else {
            0.0
        };
        if ui.available_width() < width + more {
            overflow(ui, w, &items[at..]);
            return;
        }
        let button = widgets::toolbar_button_text(ui, icon, text, text);
        match item {
            Item::CreateBranch => {
                if button.clicked() {
                    w.create_branch();
                }
            }
            Item::Messages => {
                if button.clicked() {
                    w.load_previous();
                }
                Popup::menu(&button)
                    .style(popup_style)
                    .show(|ui| messages(ui, w));
            }
            Item::Options => {
                // Boxes are ticked one after another.
                Popup::menu(&button)
                    .style(popup_style)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| options(ui, w));
            }
            Item::Templates => {
                Popup::menu(&button)
                    .style(popup_style)
                    .show(|ui| templates(ui, w));
            }
        }
    }
}

fn overflow(ui: &mut Ui, w: &mut CommitWindow, items: &[Item]) {
    let more = ui.add(egui::Button::new("»").frame(false));
    if more.clicked() && items.contains(&Item::Messages) {
        w.load_previous();
    }
    Popup::menu(&more)
        .style(popup_style)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            for &item in items {
                let (icon, text, _) = item.parts();
                match item {
                    Item::Messages => submenu(ui, Some(icon), text, |ui| messages(ui, w)),
                    Item::Options => submenu(ui, Some(icon), text, |ui| options(ui, w)),
                    Item::Templates => submenu(ui, Some(icon), text, |ui| templates(ui, w)),
                    Item::CreateBranch => {
                        if menu_item(ui, Some(icon), text, None, true).clicked() {
                            w.create_branch();
                            ui.close();
                        }
                    }
                }
            }
        });
}

/// The first line of `message`, cut short.
fn label(message: &str) -> String {
    let line = message.lines().next().unwrap_or_default();
    if line.chars().count() > LABEL_CHARS {
        let start: String = line.chars().take(LABEL_CHARS - 1).collect();
        format!("{start}…")
    } else {
        line.to_owned()
    }
}

fn messages(ui: &mut Ui, w: &mut CommitWindow) {
    match w.previous_entries() {
        None => {
            menu_item(ui, None, tr("Loading…"), None, false);
        }
        Some(entries) => {
            for message in entries {
                if menu_item(ui, None, &label(&message), None, true).clicked() {
                    w.offer_message(message.trim_end().to_owned());
                    ui.close();
                }
            }
        }
    }
    menu_separator(ui);
    let staged = !w.entries(Side::Staged).is_empty();
    let generate = tr("Generate a list of changes in submodules");
    if menu_item(ui, None, generate, None, staged).clicked() {
        w.generate_submodule_message();
        ui.close();
    }
    let mut mine = w.prefs.only_my_messages;
    Frame::NONE
        // In line with the texts of the entries above.
        .inner_margin(Margin::symmetric(11, 3))
        .show(ui, |ui| {
            if ui
                .checkbox(&mut mine, tr("Show only my messages"))
                .changed()
            {
                w.set_pref(|p| p.only_my_messages = mine);
                ui.close();
            }
        });
}

fn options(ui: &mut Ui, w: &mut CommitWindow) {
    Frame::NONE
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_width(OPTIONS_WIDTH);
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut close = w.prefs.close_after_commit;
            if ui
                .checkbox(&mut close, tr("Close dialog after each commit"))
                .changed()
            {
                w.set_pref(|p| p.close_after_commit = close);
            }
            let mut last = w.prefs.close_after_last_commit;
            if ui
                .checkbox(&mut last, tr("Close dialog when all changes are committed"))
                .changed()
            {
                w.set_pref(|p| p.close_after_last_commit = last);
            }
            let mut focus = w.prefs.refresh_on_focus;
            if ui
                .checkbox(&mut focus, tr("Refresh dialog on form focus"))
                .changed()
            {
                w.set_pref(|p| p.refresh_on_focus = focus);
            }
            let mut select = w.prefs.select_staged_on_message;
            if ui
                .checkbox(&mut select, tr("Select staged on entering message editor"))
                .changed()
            {
                w.set_pref(|p| p.select_staged_on_message = select);
            }
            ui.separator();
            ui.checkbox(&mut w.options.sign_off, tr("Sign-off commit"));
            let named = !w.options.author.trim().is_empty();
            let mut ticked = named;
            let author = egui::Checkbox::new(&mut ticked, tr("Author: (Format: \"name <mail>\")"));
            // A click only takes the author back.
            if ui.add_enabled(named, author).changed() {
                w.options.author.clear();
            }
            text_box(ui, &mut w.options.author, tr("Author"));
            ui.checkbox(&mut w.options.no_verify, tr("No verify"));
            ui.separator();
            for (gpg, text) in [
                (Gpg::Default, tr("Git default GPG signing")),
                (Gpg::NoSign, tr("Do not sign commit")),
                (Gpg::Sign, tr("Sign with default GPG")),
                (Gpg::SignWithKey, tr("Sign with specific GPG")),
            ] {
                widgets::radio_value(ui, &mut w.options.gpg, gpg, text);
            }
            if w.options.gpg == Gpg::SignWithKey {
                text_box(ui, &mut w.options.gpg_key, tr("GPG key"));
            }
        });
}

fn text_box(ui: &mut Ui, text: &mut String, name: &str) {
    // In line with the texts of the check boxes.
    let indent = ui.spacing().icon_width + ui.spacing().icon_spacing;
    let size = egui::vec2(OPTIONS_WIDTH - indent, metrics::TEXT_BOX_HEIGHT);
    let label = ui
        .horizontal(|ui| {
            ui.add_space(indent);
            ui.label(name).id
        })
        .inner;
    ui.horizontal(|ui| {
        ui.add_space(indent);
        let field = ui
            .add_sized(size, widgets::text_box(text))
            .labelled_by(label);
        // A menu draws no border around its widgets.
        let border = egui::Stroke::new(1.0, palette().control_border);
        ui.painter()
            .rect_stroke(field.rect, 0.0, border, egui::StrokeKind::Inside);
    });
}

fn templates(ui: &mut Ui, w: &mut CommitWindow) {
    let named: Vec<(usize, String)> = w
        .prefs
        .templates
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.name.is_empty())
        .map(|(slot, t)| (slot, t.name.clone()))
        .collect();
    for (slot, name) in &named {
        if menu_item(ui, None, name, None, true).clicked() {
            w.use_template(*slot);
            ui.close();
        }
    }
    if !named.is_empty() {
        menu_separator(ui);
    }
    submenu(ui, None, tr("Conventional commit"), |ui| {
        for kind in COMMIT_TYPES {
            if menu_item(ui, None, kind, None, true).clicked() {
                w.use_type(kind);
                ui.close();
            }
        }
        menu_separator(ui);
        for footer in FOOTERS {
            if menu_item(ui, None, footer, None, true).clicked() {
                w.add_footer(&format!("{footer}: "));
                ui.close();
            }
        }
        if menu_item(ui, None, SKIP_CI, None, true).clicked() {
            w.add_footer(SKIP_CI);
            ui.close();
        }
        menu_separator(ui);
        if menu_item(ui, None, tr("Documentation..."), None, true).clicked() {
            open_url(ui.ctx(), CONVENTIONAL_COMMITS_URL);
            ui.close();
        }
    });
    menu_separator(ui);
    let settings = tr("Commit message settings");
    if menu_item(ui, Some(Icon::Settings), settings, None, true).clicked() {
        w.open_template_settings();
        ui.close();
    }
}
