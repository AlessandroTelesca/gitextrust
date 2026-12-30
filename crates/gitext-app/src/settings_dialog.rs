//! The settings dialog (GE's `FormSettings`): the pages in a tree on the left, the chosen one on
//! the right, OK, Cancel and Apply below. Nothing changes before OK or Apply, as in GE.
//!
//! The dialog edits a copy of the program's settings ([`AppSettings`]), which the application
//! saves and takes over, and it reads and writes git's configuration itself ([`GitPage`]).

use gitext_i18n::{tr, tr_in, trf};
use std::collections::BTreeMap;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Context, EventFilter, FontId, Key, Layout, Response, Role, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use gitext_git::{
    ConfigLevel, GitConfig, GitRunner, LocalChanges, read_git_config, set_git_config,
};
use gitext_i18n::Language;
use gitext_ui::theme::{metrics, palette};
use gitext_ui::{Icon, widgets};

use crate::branch_dialogs::{DropDown, error_line, group, labeled};
use crate::build_server::page::BuildPage;
use crate::config::{
    CheckoutPrefs, ClonePrefs, CommitPrefs, GridPrefs, PullAction, RejectedAction, RemotePrefs,
    ShellPrefs, StashPrefs, ThemeChoice,
};
use crate::dialogs::{self, FolderBrowser, Picked};
use crate::language::{self, LanguageChoice};
use crate::op_prefs::OperationPrefs;
use crate::plugins::{PLUGINS, PluginId, PluginSettings};
use crate::submodule_ops::SubmodulePrefs;

/// Every setting of the program that the dialog shows, and what stands in the same files.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AppSettings {
    pub(crate) theme: ThemeChoice,
    pub(crate) language: LanguageChoice,
    pub(crate) checkout: CheckoutPrefs,
    pub(crate) stash: StashPrefs,
    pub(crate) grid: GridPrefs,
    pub(crate) remote: RemotePrefs,
    pub(crate) clone: ClonePrefs,
    pub(crate) operations: OperationPrefs,
    pub(crate) commit: CommitPrefs,
    pub(crate) shell: ShellPrefs,
    pub(crate) submodules: SubmodulePrefs,
    pub(crate) plugins: PluginSettings,
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Open,
    Cancel,
    /// Save, and `close` when that worked.
    Apply {
        close: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    General,
    Appearance,
    Confirmations,
    Detailed,
    BuildServer,
    GitConfig,
    Plugin(PluginId),
}

impl Page {
    /// The program's own pages and git's: the group each is listed under and its name.
    const OWN: [(Page, &'static str, &'static str); 6] = [
        (Page::General, "Git Extensions", "General"),
        (Page::Appearance, "Git Extensions", "Appearance"),
        (Page::Confirmations, "Git Extensions", "Confirmations"),
        (Page::Detailed, "Git Extensions", "Detailed"),
        (
            Page::BuildServer,
            "Git Extensions",
            "Build server integration",
        ),
        (Page::GitConfig, "Git", "Config"),
    ];

    /// The tree: those, then a page for each plugin.
    fn all() -> Vec<(Page, &'static str, &'static str)> {
        let plugins = PLUGINS
            .iter()
            .map(|p| (Page::Plugin(p.id), "Plugins", p.name));
        Self::OWN.into_iter().chain(plugins).collect()
    }

    fn at(self) -> usize {
        Self::all().iter().position(|p| p.0 == self).unwrap_or(0)
    }

    /// What the caption of the dialog says.
    fn title(self) -> String {
        match self {
            Page::Plugin(id) => {
                // GE has no whole title: its words for the two parts, and the plugin's name.
                let plugin = match tr("Plugins") {
                    "Plugins" => "Plugin",
                    translated => translated,
                };
                format!("{} - {plugin}: {}", tr("Settings"), tr(id.plugin().name))
            }
            _ => format!("{} - {}", tr("Settings"), tr(Self::all()[self.at()].2)),
        }
    }
}

/// Widest the dialog gets, and the width of its tree.
const WIDTH: f32 = 780.0;
const TREE_WIDTH: f32 = 195.0;
const TREE_ROW: f32 = 20.0;
/// The column of the captions in front of fields.
const CAPTION: f32 = 190.0;

pub(crate) struct SettingsDialog {
    page: Page,
    /// The settings as they were read, or saved last.
    pub(crate) before: AppSettings,
    /// What the pages show and change.
    pub(crate) edit: AppSettings,
    pub(crate) git: GitPage,
    /// The build server of the repository shown.
    pub(crate) build: BuildPage,
    /// What could not be read or written: an error box lies over the dialog.
    pub(crate) error: Option<String>,
    /// The folder list below "Default clone destination".
    browsing: bool,
    folders: FolderBrowser,
    /// The tree takes the keyboard when the dialog opens, as in GE.
    focus: bool,
}

impl SettingsDialog {
    pub(crate) fn new(settings: AppSettings, git: GitPage, build: BuildPage) -> Self {
        Self {
            page: Page::General,
            before: settings.clone(),
            edit: settings,
            git,
            build,
            error: None,
            browsing: false,
            folders: FolderBrowser::default(),
            focus: true,
        }
    }

    /// "Repository settings": the part of git's configuration that is this repository's own.
    pub(crate) fn show_repository(&mut self) {
        self.page = Page::GitConfig;
        self.git.source = Source::At(ConfigLevel::Local);
    }

    /// The page of one plugin.
    pub(crate) fn show_plugin(&mut self, id: PluginId) {
        self.page = Page::Plugin(id);
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Answer {
        let screen = ctx.content_rect();
        let width = (screen.width() - 40.0).min(WIDTH);
        // What the caption, the buttons and a margin leave of the window.
        let height = (screen.height() - 130.0).clamp(200.0, 500.0);
        let title = self.page.title();
        let mut answer = Answer::Open;
        let ((), close) = dialogs::dialog(ctx, "settings_dialog", &title, width, |ui| {
            // Grey while the error box or a dialog of a page lies over it.
            if self.error.is_some() || self.build.has_dialog() {
                ui.disable();
            }
            let mut submit = false;
            ui.horizontal_top(|ui| {
                submit |= self.tree(ui, height, width);
                let size = vec2(ui.available_width(), height);
                let layout = Layout::top_down(Align::Min);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    let area = ScrollArea::vertical()
                        .id_salt(("settings_page", self.page.at()))
                        .max_height(height)
                        .auto_shrink([false, false]);
                    widgets::scroll_area(ui, area, |ui| submit |= self.contents(ui));
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let buttons = [("OK", 84.0), ("Cancel", 88.0), ("Apply", 92.0)];
                let all: f32 = buttons
                    .iter()
                    .map(|b| b.1 + ui.spacing().item_spacing.x)
                    .sum();
                ui.add_space((ui.available_width() - all).max(0.0));
                for (text, width) in buttons {
                    let size = vec2(width, metrics::DIALOG_BUTTON_HEIGHT);
                    if ui.add(egui::Button::new(tr(text)).min_size(size)).clicked() {
                        answer = match text {
                            "OK" => Answer::Apply { close: true },
                            "Apply" => Answer::Apply { close: false },
                            _ => Answer::Cancel,
                        };
                    }
                }
            });
            if submit && answer == Answer::Open {
                answer = Answer::Apply { close: true };
            }
        });
        if close && !self.build.has_dialog() {
            answer = Answer::Cancel;
        }
        self.build.show_over(ctx);
        if let Some(error) = &self.error
            && dialogs::message(ctx, tr("Settings"), error, Icon::Warning)
        {
            self.error = None;
        }
        answer
    }

    /// The tree of the pages. Returns whether Enter was pressed on it.
    fn tree(&mut self, ui: &mut Ui, height: f32, dialog: f32) -> bool {
        let mut enter = false;
        let border = Stroke::new(1.0, palette().control_border);
        let width = tree_width(ui, dialog);
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, palette().window_bg);
        ui.painter()
            .rect_stroke(rect, 0.0, border, StrokeKind::Inside);
        let inside = egui::UiBuilder::new()
            .max_rect(rect.shrink(1.0))
            .layout(Layout::top_down(Align::Min));
        let mut ui = ui.new_child(inside);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut group = "";
        let mut chosen = None;
        let pages = Page::all();
        // More pages than a small window shows: the tree scrolls.
        let area = ScrollArea::vertical()
            .id_salt("settings_tree")
            .auto_shrink([false, false]);
        widgets::scroll_area(&mut ui, area, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for &(page, under, name) in &pages {
                if group != under {
                    group = under;
                    let font = FontId::new(metrics::UI_FONT_SIZE, gitext_ui::fonts::bold_family());
                    ui.add_sized(
                        vec2(ui.available_width(), TREE_ROW),
                        egui::Label::new(egui::RichText::new(tr(under)).font(font))
                            .halign(egui::Align::LEFT),
                    );
                }
                let selected = page == self.page;
                let response = tree_row(ui, tr(name), selected);
                if selected && self.focus && !ui.is_sizing_pass() {
                    response.request_focus();
                    response.scroll_to_me(None);
                    self.focus = false;
                }
                if response.clicked() {
                    response.request_focus();
                    chosen = Some(page);
                }
                if response.has_focus() {
                    let filter = EventFilter {
                        vertical_arrows: true,
                        ..Default::default()
                    };
                    ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));
                    let (up, down) = ui.input_mut(|i| {
                        let up = i.consume_key(egui::Modifiers::NONE, Key::ArrowUp);
                        (up, i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
                    });
                    let at = page.at();
                    let next = match (up, down) {
                        (true, _) => at.saturating_sub(1),
                        (_, true) => (at + 1).min(pages.len() - 1),
                        _ => at,
                    };
                    if next != at {
                        chosen = Some(pages[next].0);
                        // It takes the keyboard when it is drawn.
                        self.focus = true;
                    }
                    enter |= ui.input(|i| i.key_pressed(Key::Enter));
                }
            }
        });
        if let Some(page) = chosen
            && page != self.page
        {
            self.page = page;
            self.browsing = false;
            ui.ctx().request_repaint();
        }
        enter
    }

    /// The chosen page. Returns whether Enter was pressed in a field.
    fn contents(&mut self, ui: &mut Ui) -> bool {
        match self.page {
            Page::General => return self.general(ui),
            Page::Appearance => self.appearance(ui),
            Page::Confirmations => self.confirmations(ui),
            Page::Detailed => self.detailed(ui),
            Page::BuildServer => return self.build.show(ui),
            Page::GitConfig => return self.git.show(ui),
            Page::Plugin(id) => return (id.plugin().settings)(ui, &mut self.edit.plugins),
        }
        false
    }

    fn general(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        let edit = &mut self.edit;
        group(ui, tr("Performance"), |ui| {
            ui.checkbox(
                &mut edit.stash.show_count,
                tr("Show stash count on status bar in browse window"),
            );
        });
        group(ui, tr("Behaviour"), |ui| {
            let mut close = !edit.remote.keep_dialog_open;
            ui.checkbox(&mut close, tr("Close Process dialog when process succeeds"));
            ui.checkbox(
                &mut edit.commit.force_push_when_amend,
                tr("Push forced with lease when Commit & push is performed with Amend"),
            );
            edit.remote.keep_dialog_open = !close;
            ui.checkbox(
                &mut edit.stash.include_untracked,
                tr("Include untracked files in stash"),
            );
            ui.checkbox(&mut edit.stash.keep_index, tr("Keep index when stashing"));
            ui.checkbox(
                &mut edit.clone.submodules,
                tr("Initialize all submodules after cloning"),
            );
            let mut folder = edit.clone.destination.clone().unwrap_or_default();
            labeled(ui, tr("Default clone destination"), CAPTION, |ui, label| {
                // Not less than a few letters, in the narrowest window.
                let button = dialogs::button_width(ui, tr("Browse..."), false, 80.0);
                let width = (ui.available_width() - button - ui.spacing().item_spacing.x).max(40.0);
                let field = ui
                    .add_sized(
                        vec2(width, metrics::TEXT_BOX_HEIGHT),
                        widgets::text_box(&mut folder),
                    )
                    .labelled_by(label)
                    .on_hover_text(tr("Each successful clone puts its folder here"));
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let size = vec2(button, metrics::TEXT_BOX_HEIGHT);
                if ui
                    .add(egui::Button::new(tr("Browse...")).min_size(size))
                    .clicked()
                {
                    self.browsing = !self.browsing;
                }
            });
            if self.browsing {
                let start = if folder.starts_with('/') {
                    folder.clone()
                } else {
                    std::env::var("HOME").unwrap_or_else(|_| "/".to_owned())
                };
                let folders = &mut self.folders;
                match folders.show(ui, &start, "settings_folders", 140.0) {
                    Some(Picked::Folder(chosen)) => {
                        let trimmed = chosen.trim_end_matches('/');
                        folder = if trimmed.is_empty() {
                            chosen
                        } else {
                            trimmed.to_owned()
                        };
                    }
                    Some(Picked::Close) => self.browsing = false,
                    None => {}
                }
            }
            edit.clone.destination = Some(folder).filter(|f| !f.is_empty());
            const ACTIONS: [(PullAction, &str); 6] = [
                (PullAction::OpenDialog, "Open pull dialog"),
                (PullAction::Merge, "Pull - merge"),
                (PullAction::Rebase, "Pull - rebase"),
                (PullAction::Fetch, "Fetch"),
                (PullAction::FetchAll, "Fetch all"),
                (PullAction::FetchPruneAll, "Fetch and prune all"),
            ];
            choice(
                ui,
                tr("Default pull action"),
                &ACTIONS,
                &mut edit.remote.default_pull,
            );
        });
        group(ui, tr("Terminal"), |ui| {
            labeled(ui, tr("Terminal command"), CAPTION, |ui, label| {
                let width = ui.available_width();
                let field = ui
                    .add_sized(
                        vec2(width, metrics::TEXT_BOX_HEIGHT),
                        widgets::text_box(&mut edit.shell.terminal)
                            .hint_text(tr("found automatically")),
                    )
                    .labelled_by(label)
                    .on_hover_text(tr(
                        "What \"Git bash\" starts in the repository folder, for example \
                         \"konsole\" or \"foot -D {dir}\". Empty: $TERMINAL, \
                         xdg-terminal-exec or a terminal that is installed.",
                    ));
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
        });
        enter
    }

    fn appearance(&mut self, ui: &mut Ui) {
        let edit = &mut self.edit;
        group(ui, tr("Theme"), |ui| {
            for (choice, text) in [
                (ThemeChoice::System, tr("System theme")),
                (ThemeChoice::Light, tr("Light theme")),
                (ThemeChoice::Dark, tr("Dark theme")),
            ] {
                widgets::radio_value(ui, &mut edit.theme, choice, text);
            }
        });
        language_group(ui, &mut edit.language.0);
        group(ui, tr("Revision graph"), |ui| {
            ui.checkbox(
                &mut edit.grid.show_artificial_commits,
                tr("Show artificial commits"),
            );
            ui.checkbox(
                &mut edit.grid.draw_non_relatives_text_gray,
                tr("Draw non relatives text gray"),
            );
        });
    }

    fn confirmations(&mut self, ui: &mut Ui) {
        let edit = &mut self.edit;
        group(ui, tr("Confirm actions"), |ui| {
            ui.label(tr("Commits:"));
            inverted(
                ui,
                &mut edit.commit.undo_without_asking,
                tr("Undo last commit"),
            );
            inverted(
                ui,
                &mut edit.operations.rebase_no_confirm,
                tr("Rebase on top of selected commit"),
            );
            ui.label(tr("Branches:"));
            ui.checkbox(
                &mut edit.remote.confirm_fetch_prune,
                tr("Fetch and prune branches"),
            );
            ui.checkbox(
                &mut edit.remote.confirm_new_branch,
                tr("Push a new branch for the remote"),
            );
            ui.checkbox(
                &mut edit.remote.confirm_tracking,
                tr("Add a tracking reference for newly pushed branch"),
            );
            const REJECTED: [(Option<RejectedAction>, &str); 5] = [
                (None, "Ask"),
                (Some(RejectedAction::Stop), "Do nothing"),
                (
                    Some(RejectedAction::DefaultPull),
                    "Pull with the default pull action, then push",
                ),
                (Some(RejectedAction::Merge), "Pull with merge, then push"),
                (Some(RejectedAction::Rebase), "Pull with rebase, then push"),
            ];
            choice(
                ui,
                tr("When a push is rejected"),
                &REJECTED,
                &mut edit.remote.on_rejected,
            );
            ui.label(tr("Stash:"));
            inverted(ui, &mut edit.stash.drop_without_asking, tr("Drop stash"));
            const POP: [(Option<bool>, &str); 3] = [
                (None, "Ask whether to apply it"),
                (Some(true), "Apply it again"),
                (Some(false), "Leave it stashed"),
            ];
            choice(
                ui,
                tr("Changes stashed by a checkout"),
                &POP,
                &mut edit.checkout.pop_stash,
            );
            ui.label(tr("Submodules:"));
            const UPDATE: [(Option<bool>, &str); 3] = [
                (None, "Ask whether to update them"),
                (Some(true), "Update them"),
                (Some(false), "Leave them"),
            ];
            choice(
                ui,
                tr("Update submodules on checkout"),
                &UPDATE,
                &mut edit.submodules.update_on_checkout,
            );
        });
    }

    /// The choices the windows of the actions open with.
    fn detailed(&mut self, ui: &mut Ui) {
        let edit = &mut self.edit;
        group(ui, tr("Checkout branch window"), |ui| {
            labeled(ui, tr("Local changes"), CAPTION, |ui, _| {
                let local = &mut edit.checkout.local_changes;
                widgets::radio_value(ui, local, LocalChanges::Keep, tr("Don't change"));
                widgets::radio_value(
                    ui,
                    local,
                    LocalChanges::Merge,
                    tr_in("FormCheckoutBranch", "Merge"),
                );
                widgets::radio_value(
                    ui,
                    local,
                    LocalChanges::Stash,
                    tr_in("FormCheckoutBranch", "Stash"),
                );
            });
        });
        group(ui, tr("Pull window"), |ui| {
            const FORM: [(PullAction, &str); 3] = [
                (PullAction::Merge, "Merge"),
                (PullAction::Rebase, "Rebase"),
                (PullAction::Fetch, "Fetch only"),
            ];
            choice(ui, tr("Pull with"), &FORM, &mut edit.remote.form_pull);
            ui.checkbox(&mut edit.remote.autostash, tr("Auto stash before a pull"));
        });
        let operations = &mut edit.operations;
        group(ui, tr("Merge window"), |ui| {
            ui.checkbox(
                &mut operations.merge_no_ff,
                tr("Always create a new merge commit"),
            );
            ui.checkbox(&mut operations.merge_no_commit, tr("Do not commit"));
        });
        group(ui, tr("Cherry pick and revert windows"), |ui| {
            ui.checkbox(
                &mut operations.pick_commit,
                tr("Cherry pick: automatically create a commit"),
            );
            ui.checkbox(
                &mut operations.pick_reference,
                tr("Add commit reference to commit message"),
            );
            ui.checkbox(
                &mut operations.revert_commit,
                tr("Revert: automatically create a commit"),
            );
        });
        group(ui, tr("Rebase and reset windows"), |ui| {
            ui.checkbox(
                &mut operations.rebase_autostash,
                tr("Auto stash before a rebase"),
            );
            ui.checkbox(
                &mut operations.reset_checkout,
                tr("Checkout branch after reset"),
            );
        });
    }
}

/// GE's "Language" group: the languages by their own names, or by their English ones where no
/// installed font can draw them.
fn language_group(ui: &mut Ui, chosen: &mut Language) {
    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let languages: Vec<Language> = language::offered().collect();
    let readable = |text: &str| ui.fonts_mut(|f| f.has_glyphs(&font, text));
    let names: Vec<String> = languages
        .iter()
        .map(|l| {
            let name = l.name();
            let shown = if readable(name) {
                name
            } else {
                l.english_name()
            };
            shown.to_owned()
        })
        .collect();
    let drawable = *chosen == Language::ENGLISH || readable(&language::sample(*chosen));
    let current = languages.iter().position(|l| l == chosen);
    let mut picked = None;
    group(ui, tr("Language"), |ui| {
        labeled(ui, tr("Language"), CAPTION, |ui, label| {
            let (response, at) = DropDown {
                id: ui.make_persistent_id("settings_language"),
                size: vec2(ui.available_width().min(300.0), metrics::TEXT_BOX_HEIGHT),
                name: "",
                shown: current.map_or("", |at| &names[at]),
                current,
                focusable: true,
            }
            .show(ui, &names);
            response.labelled_by(label);
            picked = at;
        });
        ui.label(tr(
            "The translations are Git Extensions'. Texts that only gitextrust has stay English.",
        ));
        if !drawable {
            let text = trf(
                "No installed font has the characters of {0}: the texts stay English until one \
                 is installed, such as Noto Sans.",
                &[&chosen.english_name()],
            );
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(palette().ref_remote_branch))
                    .wrap(),
            );
        }
    });
    if let Some(at) = picked {
        *chosen = languages[at];
    }
}

/// A check box for a setting that is stored the other way round.
fn inverted(ui: &mut Ui, off: &mut bool, text: &str) {
    let mut on = !*off;
    ui.checkbox(&mut on, text);
    *off = !on;
}

/// A drop-down list with its caption.
fn choice<T: Copy + PartialEq>(ui: &mut Ui, caption: &str, items: &[(T, &str)], value: &mut T) {
    let names: Vec<String> = items.iter().map(|i| tr(i.1).to_owned()).collect();
    let current = items.iter().position(|i| i.0 == *value);
    // Not the caption, which is translated: an open list stays open when the language changes.
    let id = Vec::from_iter(items.iter().map(|i| i.1));
    labeled(ui, caption, CAPTION, |ui, label| {
        let (response, picked) = DropDown {
            id: ui.make_persistent_id(("settings_choice", &id)),
            size: vec2(ui.available_width().min(300.0), metrics::TEXT_BOX_HEIGHT),
            name: "",
            shown: current.map_or("", |at| tr(items[at].1)),
            current,
            focusable: true,
        }
        .show(ui, &names);
        response.labelled_by(label);
        if let Some(at) = picked {
            *value = items[at].0;
        }
    });
}

/// A page's row in the tree.
fn tree_row(ui: &mut Ui, name: &str, selected: bool) -> Response {
    // A name longer than the tree is wide takes a second line.
    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let width = ui.available_width();
    let mut job = LayoutJob::simple_singleline(name.to_owned(), font, palette().text);
    job.wrap = TextWrapping::wrap_at_width((width - 16.0).max(0.0));
    let galley = ui.painter().layout_job(job);
    let size = vec2(width, TREE_ROW.max(galley.size().y + 4.0));
    // One stop for Tab: the page shown. The arrow keys move on from it.
    let sense = if selected {
        Sense::click()
    } else {
        Sense::CLICK
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    let p = palette();
    let focused = response.has_focus();
    if selected {
        let fill = if focused {
            p.tree_selection_bg
        } else {
            p.tree_selection_inactive_bg
        };
        ui.painter().rect_filled(rect, 0.0, fill);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, p.toolbar_hover_bg);
    }
    if focused {
        let stroke = Stroke::new(1.0, p.focus_border);
        ui.painter()
            .rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
    }
    let at = pos2(rect.left() + 14.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.text);
    response
}

/// How wide the tree of a dialog `dialog` wide is: room for its longest name, up to a share of
/// the dialog.
fn tree_width(ui: &Ui, dialog: f32) -> f32 {
    let font = FontId::proportional(metrics::UI_FONT_SIZE);
    let around = 14.0 + 4.0 + ui.spacing().scroll.allocated_width();
    Page::all()
        .iter()
        .map(|&(_, _, name)| {
            let text = tr(name).to_owned();
            let galley = ui
                .painter()
                .layout_no_wrap(text, font.clone(), palette().text);
            galley.size().x + around
        })
        .fold(TREE_WIDTH, f32::max)
        .min((dialog.min(ui.ctx().content_rect().width()) * 0.4).max(TREE_WIDTH))
}

/// Which configuration the git page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// What git uses, from all files; not to be changed.
    Effective,
    At(ConfigLevel),
}

/// The keys with a text field, in the order of GE's "Config" page.
const TEXT_KEYS: [(&str, &str); 6] = [
    ("user.name", "User name"),
    ("user.email", "User email"),
    ("core.editor", "Editor"),
    ("merge.tool", "Mergetool"),
    ("diff.tool", "Difftool"),
    ("commit.template", "Path to commit template"),
];
const AUTOCRLF: &str = "core.autocrlf";

/// The values of `core.autocrlf` with their radio buttons; the empty one is "not set".
const LINE_ENDINGS: [(&str, &str); 4] = [
    (
        "true",
        "Checkout Windows-style, commit Unix-style line endings (\"core.autocrlf\"  is set to \"true\")",
    ),
    (
        "input",
        "Checkout as-is, commit Unix-style line endings (\"core.autocrlf\"  is set to \"input\")",
    ),
    (
        "false",
        "Checkout as-is, commit as-is (\"core.autocrlf\"  is set to \"false\")",
    ),
    ("", "Not set"),
];

/// git's words for on and off, as the one that is written.
fn line_ending(value: &str) -> String {
    match value.to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" => "true".to_owned(),
        "no" | "off" | "0" => "false".to_owned(),
        other => other.to_owned(),
    }
}

/// The "Config" page: git's configuration, per file.
pub(crate) struct GitPage {
    runner: GitRunner,
    in_repository: bool,
    /// `None`: git cannot read it.
    config: Option<GitConfig>,
    source: Source,
    /// What the user changed and is not written yet.
    edits: BTreeMap<(u8, &'static str), String>,
}

fn level_key(level: ConfigLevel, key: &'static str) -> (u8, &'static str) {
    (u8::from(level == ConfigLevel::Global), key)
}

impl GitPage {
    /// The page over the configuration `runner` sees, and why that cannot be read, if so.
    pub(crate) fn new(runner: GitRunner, in_repository: bool) -> (Self, Option<String>) {
        let mut page = Self {
            runner,
            in_repository,
            config: None,
            source: Source::Effective,
            edits: BTreeMap::new(),
        };
        let error = page.read().err();
        (page, error)
    }

    fn read(&mut self) -> Result<(), String> {
        match read_git_config(&self.runner) {
            Ok(config) => {
                self.config = Some(config);
                Ok(())
            }
            Err(e) => {
                self.config = None;
                Err(trf("Cannot read the git configuration:\n{0}", &[&e]))
            }
        }
    }

    /// The values of `key` in the files of the chosen source.
    fn values(&self, key: &str) -> Vec<&str> {
        let Some(config) = &self.config else {
            return Vec::new();
        };
        match self.source {
            Source::Effective => config.effective(key).into_iter().collect(),
            Source::At(level) => config.values(level, key),
        }
    }

    /// What the field of `key` shows, and whether it can be changed.
    fn shown(&self, key: &'static str) -> (String, bool) {
        let values = self.values(key);
        let edited = match self.source {
            Source::At(level) => self.edits.get(&level_key(level, key)),
            Source::Effective => None,
        };
        let text = edited.cloned().unwrap_or_else(|| values.join(", "));
        let open = self.config.is_some() && self.source != Source::Effective && values.len() < 2;
        (text, open)
    }

    fn set(&mut self, key: &'static str, value: String) {
        if let Source::At(level) = self.source {
            self.edits.insert(level_key(level, key), value);
        }
    }

    /// Write what was changed. Returns whether anything was. On a failure the rest stays in the
    /// fields.
    pub(crate) fn save(&mut self) -> (bool, Result<(), String>) {
        let mut written = false;
        let mut result = Ok(());
        for ((global, key), value) in self.edits.clone() {
            let level = if global == 1 {
                ConfigLevel::Global
            } else {
                ConfigLevel::Local
            };
            let Some(config) = &self.config else {
                break;
            };
            let old = config.values(level, key);
            let unchanged = match old.as_slice() {
                [] => value.is_empty(),
                [old] if key == AUTOCRLF => line_ending(old) == value,
                [old] => *old == value,
                // A list is never overwritten.
                _ => true,
            };
            if !unchanged {
                let new = Some(value.as_str()).filter(|v| !v.is_empty());
                if let Err(e) = set_git_config(&self.runner, level, key, new) {
                    result = Err(e);
                    break;
                }
                written = true;
            }
            self.edits.remove(&(global, key));
        }
        if written && let Err(e) = self.read() {
            result = result.and(Err(e));
        }
        (written, result)
    }

    fn show(&mut self, ui: &mut Ui) -> bool {
        let mut enter = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Settings source:"));
            widgets::radio_value(ui, &mut self.source, Source::Effective, tr("Effective"));
            ui.add_enabled_ui(self.in_repository, |ui| {
                widgets::radio_value(
                    ui,
                    &mut self.source,
                    Source::At(ConfigLevel::Local),
                    tr("Local for current repository"),
                );
            });
            widgets::radio_value(
                ui,
                &mut self.source,
                Source::At(ConfigLevel::Global),
                tr("Global for all repositories"),
            );
        });
        ui.separator();
        if self.config.is_none() {
            error_line(ui, tr("The git configuration cannot be read."));
        }
        for (key, caption) in TEXT_KEYS {
            let caption = tr(caption);
            let (mut text, open) = self.shown(key);
            let changed = labeled(ui, caption, CAPTION, |ui, label| {
                let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
                let field = ui
                    .add_enabled_ui(open, |ui| {
                        ui.add_sized(size, widgets::text_box(&mut text).id_salt((key, "field")))
                    })
                    .inner
                    .labelled_by(label);
                enter |= field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                field.changed()
            });
            if changed {
                self.set(key, text);
            }
            self.several(ui, key);
        }
        group(ui, tr("Line endings"), |ui| {
            let (value, open) = self.shown(AUTOCRLF);
            let value = line_ending(&value);
            // No button is on for a value git does not know, or while git cannot read.
            let mut picked = None;
            ui.add_enabled_ui(open, |ui| {
                for (name, text) in LINE_ENDINGS {
                    if widgets::radio(
                        ui,
                        self.config.is_some() && value == name,
                        // GE's text has two spaces in a row.
                        tr(text).replace("  ", " "),
                    )
                    .clicked()
                    {
                        picked = Some(name);
                    }
                }
            });
            if let Some(name) = picked {
                self.set(AUTOCRLF, name.to_owned());
            }
            self.several(ui, AUTOCRLF);
        });
        enter
    }

    /// Say why the field of a key with several values cannot be changed.
    fn several(&self, ui: &mut Ui, key: &str) {
        let count = self.values(key).len();
        if count > 1 {
            ui.label(trf(
                "{0} has {1} values here: change them with git config.",
                &[&key, &count],
            ));
        }
    }
}
