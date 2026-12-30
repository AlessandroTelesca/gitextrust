//! Headless tests of the browse window with `egui_kittest`: a real git fixture repository is
//! opened in the real app struct and the accessibility tree is queried.
//!
//! One test binary (a debug test binary is large), one module per area in `app/`: a new test goes
//! into the file of its area, and so do the helpers only that area uses. `app/support.rs` has the
//! fixtures and helpers that areas share.

#[path = "app/artificial.rs"]
mod artificial;
#[path = "app/bare.rs"]
mod bare;
#[path = "app/blame.rs"]
mod blame;
#[path = "app/branches.rs"]
mod branches;
#[path = "app/browse.rs"]
mod browse;
#[path = "app/build_server.rs"]
mod build_server;
#[path = "app/clone.rs"]
mod clone;
#[path = "app/commit.rs"]
mod commit;
#[path = "app/commit_actions.rs"]
mod commit_actions;
#[path = "app/conflicts.rs"]
mod conflicts;
#[path = "app/dialogs.rs"]
mod dialogs;
#[path = "app/diff_tree.rs"]
mod diff_tree;
#[path = "app/discard.rs"]
mod discard;
#[path = "app/escape.rs"]
mod escape;
#[path = "app/external.rs"]
mod external;
#[path = "app/fetch_pull.rs"]
mod fetch_pull;
#[path = "app/file_history.rs"]
mod file_history;
#[path = "app/filters.rs"]
mod filters;
#[path = "app/github.rs"]
mod github;
#[path = "app/grid.rs"]
mod grid;
#[path = "app/help.rs"]
mod help;
#[path = "app/history_tools.rs"]
mod history_tools;
#[path = "app/left_panel.rs"]
mod left_panel;
#[path = "app/menus.rs"]
mod menus;
#[path = "app/merge.rs"]
mod merge;
#[path = "app/plugin_analysis.rs"]
mod plugin_analysis;
#[path = "app/plugins.rs"]
mod plugins;
#[path = "app/process.rs"]
mod process;
#[path = "app/pull_requests.rs"]
mod pull_requests;
#[path = "app/push.rs"]
mod push;
#[path = "app/push_multiple.rs"]
mod push_multiple;
#[path = "app/quit.rs"]
mod quit;
#[path = "app/rebase.rs"]
mod rebase;
#[path = "app/rebase_interrupted.rs"]
mod rebase_interrupted;
#[path = "app/ref_names.rs"]
mod ref_names;
#[path = "app/remotes.rs"]
mod remotes;
#[path = "app/repositories.rs"]
mod repositories;
#[path = "app/reset.rs"]
mod reset;
#[path = "app/settings.rs"]
mod settings;
#[path = "app/sha256.rs"]
mod sha256;
#[path = "app/start_page.rs"]
mod start_page;
#[path = "app/stash.rs"]
mod stash;
#[path = "app/submodules.rs"]
mod submodules;
#[path = "app/support.rs"]
mod support;
#[path = "app/tags.rs"]
mod tags;
#[path = "app/theme.rs"]
mod theme;
#[path = "app/toolbar.rs"]
mod toolbar;
#[path = "app/upkeep.rs"]
mod upkeep;
#[path = "app/view_menu.rs"]
mod view_menu;
#[path = "app/worktrees.rs"]
mod worktrees;
