//! The plugin's settings and its page of the settings dialog: the GitHub Enterprise servers, and
//! how tokens are dealt with. No token is ever part of them.

use egui::{Ui, vec2};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::remotes::{GITHUB, normalize_host};
use crate::branch_dialogs::{group, labeled};
use crate::config::{Line, Prefs};
use crate::desktop::open_url;
use crate::plugins::PluginSettings;

/// What a token needs to be allowed.
pub(super) const SCOPES: &str = "Scopes of a classic token: public_repo for public repositories, \
    repo instead to include private ones. A fine-grained token only reaches your own \
    repositories and needs Contents (read, and write to push), and Administration (read and \
    write) to fork; it cannot fork the repositories of others.";

/// The buttons that open GitHub's page for a new token, and whether it is for private
/// repositories too.
pub(super) const TOKEN_PAGES: [(&str, bool); 2] = [
    ("New token (public repositories)...", false),
    ("New token (private too)...", true),
];

pub(super) fn token_page(host: &str, private: bool) -> String {
    let scope = if private { "repo" } else { "public_repo" };
    format!("https://{host}/settings/tokens/new?description=gitextrust&scopes={scope}")
}

/// How to get a credential helper.
pub(super) fn helper_help(ui: &mut Ui) {
    ui.add(
        egui::Label::new(tr(
            "To have tokens kept, set up a git credential helper, then press \"Try again\". \
             With the GitHub CLI: gh auth login, then gh auth setup-git. With the desktop's \
             keyring: git config --global credential.helper libsecret (needs \
             git-credential-libsecret).",
        ))
        .wrap(),
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GitHubPrefs {
    /// GitHub Enterprise servers, as typed: host names separated by commas or blanks.
    pub(crate) enterprise: String,
}

impl GitHubPrefs {
    /// The servers, github.com first.
    pub(crate) fn hosts(&self) -> Vec<String> {
        let mut hosts = vec![GITHUB.to_owned()];
        let typed = self.enterprise.split([',', ' ', ';']);
        for host in typed.filter_map(normalize_host) {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
        hosts
    }
}

impl Prefs for GitHubPrefs {
    const FILE: &'static str = "plugin_github.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=')
                && key.trim() == "enterprise_hosts"
            {
                value.trim().clone_into(&mut prefs.enterprise);
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        vec![("enterprise_hosts", vec![self.enterprise.clone()])]
    }
}

pub(crate) fn page(ui: &mut Ui, settings: &mut PluginSettings) -> bool {
    let prefs = &mut settings.github;
    let mut enter = false;
    group(ui, tr("GitHub"), |ui| {
        labeled(ui, tr("GitHub Enterprise hosts"), 150.0, |ui, label| {
            let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
            let field = ui
                .add_sized(size, widgets::text_box(&mut prefs.enterprise))
                .labelled_by(label);
            enter |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        ui.label(tr(
            "github.com is always included. Separate several hosts with commas.",
        ));
    });
    group(ui, tr("Access token"), |ui| {
        ui.add(
            egui::Label::new(tr(
                "This program keeps no token of its own: it asks git's credential helpers for \
                 one (git credential fill), and hands them a token you type in if you say so.",
            ))
            .wrap(),
        );
        helper_help(ui);
        ui.add_space(4.0);
        ui.add(egui::Label::new(tr(SCOPES)).wrap());
        let hosts = prefs.hosts();
        ui.horizontal(|ui| {
            for (name, private) in TOKEN_PAGES {
                let name = tr(name);
                if ui.button(name).clicked() {
                    open_url(ui.ctx(), &token_page(GITHUB, private));
                }
            }
        });
        for host in hosts.iter().skip(1) {
            if ui.button(trf("New token on {0}...", &[&host])).clicked() {
                open_url(ui.ctx(), &token_page(host, true));
            }
        }
    });
    enter
}
