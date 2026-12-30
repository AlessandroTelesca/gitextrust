//! "Proxy Switcher" (GE's `ProxySwitcherPlugin` and `ProxySwitcherForm`): sets git's
//! `http.proxy` to the one of the plugin's settings, or unsets it, for this repository or for
//! all. A password is shown as `***` wherever the address is shown or logged.

use egui::{Context, Ui, vec2};
use gitext_git::{ConfigLevel, GitRunner, read_git_config, redact_proxy, set_git_config};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::{Outcome, PluginCommand, PluginId, PluginSettings, PluginWindow};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, group, labeled};
use crate::config::{Line, Prefs};
use crate::dialogs;

const KEY: &str = "http.proxy";

/// The plugin's settings, under GE's defaults. As in GE the password is stored as it is, in a
/// file only the user can read.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProxyPrefs {
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) host: String,
    pub(crate) port: String,
}

impl Default for ProxyPrefs {
    fn default() -> Self {
        Self {
            username: String::new(),
            password: String::new(),
            host: String::new(),
            port: "8080".to_owned(),
        }
    }
}

impl std::fmt::Debug for ProxyPrefs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyPrefs")
            .field("username", &self.username)
            .field("host", &redact_proxy(&self.host))
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Prefs for ProxyPrefs {
    const FILE: &'static str = "plugin_proxy.txt";
    const PRIVATE: bool = true;

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "username" => value.clone_into(&mut prefs.username),
                "password" => value.clone_into(&mut prefs.password),
                "proxy" => value.trim().clone_into(&mut prefs.host),
                "port" => value.trim().clone_into(&mut prefs.port),
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![
            ("username", vec![self.username.clone()]),
            ("password", vec![self.password.clone()]),
            ("proxy", vec![self.host.clone()]),
            ("port", vec![self.port.clone()]),
        ]
    }
}

/// `text` as a part of a URL: git and curl decode it again.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `[scheme://][user[:password]@]host[:port]`, GE's `BuildHttpProxy`. Unlike there, the user
/// goes after a scheme and special characters of name and password are percent-encoded.
fn proxy_value(prefs: &ProxyPrefs) -> String {
    let start = prefs.host.find("://").map_or(0, |at| at + 3);
    let (scheme, host) = prefs.host.split_at(start);
    let mut value = scheme.to_owned();
    if !prefs.username.is_empty() {
        value += &encoded(&prefs.username);
        if !prefs.password.is_empty() {
            value.push(':');
            value += &encoded(&prefs.password);
        }
        value.push('@');
    }
    value += host.trim_end_matches('/');
    if !prefs.port.is_empty() {
        value.push(':');
        value += &prefs.port;
    }
    value
}

pub(super) fn settings(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let prefs = &mut settings.proxy;
    let mut enter = false;
    group(ui, tr("Proxy Switcher"), |ui| {
        // A password typed into the address is not to be read off the screen either.
        let hidden_host = redact_proxy(&prefs.host) != prefs.host.as_str();
        for (caption, text, secret) in [
            (tr("Username"), &mut prefs.username, false),
            (tr("Password"), &mut prefs.password, true),
            (tr("HTTP proxy"), &mut prefs.host, hidden_host),
            (tr("HTTP proxy port"), &mut prefs.port, false),
        ] {
            labeled(ui, caption, 150.0, |ui, label| {
                let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                let field = ui
                    .add_sized(size, widgets::text_box(text).password(secret))
                    .labelled_by(label);
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        }
    });
    ui.label(tr(
        "The password is stored in plain text: here in the program's settings, and in git's \
         configuration once the proxy is set.",
    ));
    enter
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let mut window = ProxyWindow {
        runner: app.plugin_target(ctx).runner,
        in_repository: app.repo.is_some(),
        wanted: proxy_value(&app.plugins.settings.proxy),
        configured: !app.plugins.settings.proxy.host.is_empty(),
        local: String::new(),
        global: String::new(),
        globally: true,
        error: None,
    };
    window.refresh();
    // As GE: globally, unless the repository has its own. Unlike there it then stays as the
    // user ticks it: "Unset proxy" after setting one here must not take the global one away.
    window.globally = !window.in_repository || window.local == window.global;
    app.open_plugin_window(ctx, Box::new(window));
}

struct ProxyWindow {
    runner: GitRunner,
    in_repository: bool,
    /// What "Set proxy" writes.
    wanted: String,
    configured: bool,
    /// As shown: what git uses in the repository, and the user's own setting.
    local: String,
    global: String,
    /// "Apply globally".
    globally: bool,
    error: Option<String>,
}

impl ProxyWindow {
    fn refresh(&mut self) {
        match read_git_config(&self.runner) {
            Ok(config) => {
                let shown = |value: Option<&str>| redact_proxy(value.unwrap_or(""));
                self.local = if self.in_repository {
                    shown(config.effective(KEY))
                } else {
                    String::new()
                };
                self.global = shown(config.values(ConfigLevel::Global, KEY).last().copied());
            }
            Err(e) => self.error = Some(trf("Cannot read the git configuration:\n{0}", &[&e])),
        }
    }

    fn write(&mut self, set: bool) {
        let level = if self.globally {
            ConfigLevel::Global
        } else {
            ConfigLevel::Local
        };
        let value = set.then_some(self.wanted.as_str());
        self.error = set_git_config(&self.runner, level, KEY, value).err();
        self.refresh();
    }
}

impl PluginWindow for ProxyWindow {
    fn show(&mut self, ctx: &Context, _: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::ProxySwitcher.plugin().name);
        let mut write = None;
        let ((), close) = dialogs::dialog(ctx, "proxy_switcher", title, 420.0, |ui| {
            for (caption, value) in [
                (tr("Local http.proxy:"), &self.local),
                (tr("Global http.proxy:"), &self.global),
            ] {
                labeled(ui, caption, 130.0, |ui, label| {
                    let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                    let mut shown = value.as_str();
                    ui.add_sized(size, egui::TextEdit::singleline(&mut shown))
                        .labelled_by(label);
                });
            }
            ui.add_enabled(
                self.in_repository,
                egui::Checkbox::new(&mut self.globally, tr("Apply globally")),
            );
            if !self.configured {
                ui.label(tr(
                    "There is no proxy configured. Please set the proxy host in the plugin \
                     settings.",
                ));
            }
            ui.label(tr(
                "git stores the address, password included, in plain text.",
            ));
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let size = vec2(100.0, metrics::DIALOG_BUTTON_HEIGHT);
                if ui
                    .add(egui::Button::new(tr("Plugin settings...")).min_size(size))
                    .clicked()
                {
                    outcome.close = true;
                    outcome.then = Some(PluginCommand::Settings(Some(PluginId::ProxySwitcher)));
                }
                let set = egui::Button::new(tr("Set proxy")).min_size(size);
                if ui.add_enabled(self.configured, set).clicked() {
                    write = Some(true);
                }
                if ui
                    .add(egui::Button::new(tr("Unset proxy")).min_size(size))
                    .clicked()
                {
                    write = Some(false);
                }
            });
        });
        if let Some(set) = write {
            self.write(set);
            ctx.request_repaint();
        }
        outcome.close |= close;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_address_is_put_together_as_ge_does() {
        let prefs = |username: &str, password: &str, host: &str, port: &str| ProxyPrefs {
            username: username.to_owned(),
            password: password.to_owned(),
            host: host.to_owned(),
            port: port.to_owned(),
        };
        for (prefs, value) in [
            (prefs("", "", "proxy", "8080"), "proxy:8080"),
            (prefs("", "lost", "proxy", ""), "proxy"),
            (prefs("me", "", "proxy", "1"), "me@proxy:1"),
            (
                prefs("DOM\\me", "p@ss:/word", "http://proxy/", "8080"),
                "http://DOM%5Cme:p%40ss%3A%2Fword@proxy:8080",
            ),
        ] {
            assert_eq!(proxy_value(&prefs), value);
        }
        let secret = prefs("me", "s3cret", "proxy", "1");
        assert!(!format!("{secret:?}").contains("s3cret"));
        assert_eq!(redact_proxy(&proxy_value(&secret)), "me:***@proxy:1");
    }
}
