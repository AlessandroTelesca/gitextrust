//! GE's "Enter credentials" dialog for a build server.

use egui::{Context, Id, Key, Ui};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::client::Login;
use super::login::Place;
use super::settings::ServerKind;
use crate::branch_dialogs::labeled;
use crate::dialogs;

const CAPTION: f32 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Guest,
    User,
    Token,
}

pub(super) enum Answer {
    Open,
    Cancel,
    Ok(Login),
}

pub(super) struct LoginDialog {
    pub(super) place: Place,
    choice: Choice,
    user: String,
    password: String,
    token: String,
}

/// A password box whose text egui does not keep for "undo".
pub(super) fn secret_field(
    ui: &mut Ui,
    text: &mut String,
    label: Id,
    width: f32,
) -> egui::Response {
    ui.add_sized(
        egui::vec2(width, metrics::TEXT_BOX_HEIGHT),
        widgets::text_box(text).password(true),
    )
    .labelled_by(label)
}

/// Drop what egui remembers of a text box that held a secret.
pub(super) fn forget_field(ctx: &Context, field: Id) {
    ctx.data_mut(|d| d.remove::<egui::text_edit::TextEditState>(field));
}

impl LoginDialog {
    pub(super) fn new(kind: ServerKind, place: Place) -> Self {
        let choice = match kind {
            ServerKind::Jenkins | ServerKind::TeamCity => Choice::User,
            _ => Choice::Token,
        };
        Self {
            place,
            choice,
            user: String::new(),
            password: String::new(),
            token: String::new(),
        }
    }

    /// The login typed; `None` while something is missing.
    fn login(&self) -> Option<Login> {
        match self.choice {
            Choice::Guest => Some(Login::Guest),
            Choice::User => {
                (!self.user.trim().is_empty() && !self.password.is_empty()).then(|| {
                    Login::Password {
                        user: self.user.trim().to_owned(),
                        password: self.password.clone(),
                    }
                })
            }
            Choice::Token => {
                (!self.token.trim().is_empty()).then(|| Login::Token(self.token.trim().to_owned()))
            }
        }
    }

    pub(super) fn show(&mut self, ctx: &Context) -> Answer {
        let width = (ctx.content_rect().width() - 40.0).min(420.0);
        let mut answer = Answer::Open;
        let mut fields = Vec::new();
        let ((), close) = dialogs::dialog(
            ctx,
            "build_server_login",
            tr("Enter credentials"),
            width,
            |ui| {
                ui.label(trf(
                    "Please enter the credentials for the build server at {0}.",
                    &[&self.place.server],
                ));
                widgets::radio_value(ui, &mut self.choice, Choice::Guest, tr("Guest access"));
                widgets::radio_value(ui, &mut self.choice, Choice::User, tr("Authenticated user"));
                widgets::radio_value(ui, &mut self.choice, Choice::Token, tr("Bearer token"));
                let mut enter = false;
                let entered = |ui: &Ui, field: &egui::Response| {
                    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
                };
                let user = self.choice == Choice::User;
                ui.add_enabled_ui(user, |ui| {
                    labeled(ui, tr("Username:"), CAPTION, |ui, label| {
                        let size = egui::vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                        let field = ui
                            .add_sized(size, widgets::text_box(&mut self.user))
                            .labelled_by(label);
                        enter |= entered(ui, &field);
                    });
                    labeled(ui, tr("Password:"), CAPTION, |ui, label| {
                        let width = ui.available_width();
                        let field = secret_field(ui, &mut self.password, label, width);
                        fields.push(field.id);
                        enter |= entered(ui, &field);
                    });
                });
                ui.add_enabled_ui(self.choice == Choice::Token, |ui| {
                    labeled(ui, tr("Bearer token:"), CAPTION, |ui, label| {
                        let width = ui.available_width();
                        let field = secret_field(ui, &mut self.token, label, width);
                        fields.push(field.id);
                        enter |= entered(ui, &field);
                    });
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let size = egui::vec2(
                        metrics::DIALOG_BUTTON_MIN_WIDTH,
                        metrics::DIALOG_BUTTON_HEIGHT,
                    );
                    let login = self.login();
                    let ok =
                        ui.add_enabled(login.is_some(), egui::Button::new(tr("OK")).min_size(size));
                    if ui
                        .add(egui::Button::new(tr("Cancel")).min_size(size))
                        .clicked()
                    {
                        answer = Answer::Cancel;
                    } else if (ok.clicked() || enter)
                        && let Some(login) = login
                    {
                        answer = Answer::Ok(login);
                    }
                });
            },
        );
        if close {
            answer = Answer::Cancel;
        }
        if !matches!(answer, Answer::Open) {
            for field in fields {
                forget_field(ctx, field);
            }
        }
        answer
    }
}
