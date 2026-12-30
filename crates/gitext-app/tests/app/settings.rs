//! The settings dialog.

use std::path::{Path, PathBuf};
use std::process::Command;

use egui::{Key, Modifiers, Role, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

/// A repository, a settings directory and a global git configuration of its own: a test of the
/// dialog must not touch the user's.
struct Settings {
    repo: PathBuf,
    conf: PathBuf,
    global: PathBuf,
}

fn settings_fixture(name: &str) -> Settings {
    let repo = make_commit_repo(name);
    let conf = repo.join(".git/test-conf");
    std::fs::create_dir_all(&conf).unwrap();
    let global = repo.join(".git/test-global");
    Settings { repo, conf, global }
}

impl Settings {
    fn options(&self, repo: Option<&Path>) -> AppOptions {
        let env = [
            ("GIT_CONFIG_GLOBAL", self.global.clone().into_os_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ];
        AppOptions {
            git_env: env.map(|(key, value)| (key.to_owned(), value)).to_vec(),
            ..options(Some(&self.conf), repo)
        }
    }

    /// The app on the repository.
    fn app(&self) -> Harness<'static, GitExtApp> {
        open_with(self.options(Some(&self.repo)))
    }

    /// The app on the start page.
    fn start_page(&self) -> Harness<'static, GitExtApp> {
        let mut h = harness(GitExtApp::with_options(self.options(None)));
        h.run();
        h
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.conf.join(name)).unwrap_or_default()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.conf.join(name), text).unwrap();
    }

    /// Every settings file and both git configurations.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&self.conf)
            .unwrap()
            .map(|e| e.unwrap().path())
            // Geometry is state of the window, not a setting.
            .filter(|p| !p.ends_with("window.txt"))
            .collect();
        paths.extend([self.global.clone(), self.repo.join(".git/config")]);
        paths.sort();
        paths
            .into_iter()
            .map(|p| (p.clone(), std::fs::read(p).unwrap_or_default()))
            .collect()
    }

    /// The values of `key` in the global file, or in the repository's.
    fn git_values(&self, global: bool, key: &str) -> Vec<String> {
        let file = if global {
            self.global.clone()
        } else {
            self.repo.join(".git/config")
        };
        let out = Command::new("git")
            .args(["config", "--file"])
            .arg(file)
            .args(["--get-all", key])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn settings_open(h: &Harness<'_, GitExtApp>) -> bool {
    has(h, Role::Button, "Apply") && has(h, Role::Button, "Appearance")
}

fn open_settings(h: &mut Harness<'_, GitExtApp>) {
    press(h, Modifiers::COMMAND, Key::Comma);
    wait_for(h, "the settings dialog", settings_open);
    h.run();
}

fn settings_button(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::Button, label);
    h.run();
}

fn tick(h: &mut Harness<'_, GitExtApp>, role: Role, label: &str) {
    click(h, role, label);
    h.run();
}

/// Pick `item` in the drop-down list `name`.
fn pick_choice(h: &mut Harness<'_, GitExtApp>, name: &str, item: &str) {
    click(h, Role::ComboBox, name);
    h.run();
    click(h, Role::ListBoxOption, item);
    h.run();
}

fn choice_of(h: &Harness<'_, GitExtApp>, name: &str) -> String {
    h.get_by_role_and_label(Role::ComboBox, name)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

#[test]
fn both_entries_and_the_shortcut_open_the_settings() {
    let fx = settings_fixture("set-open");
    let mut h = fx.start_page();
    // Ctrl+comma, and Escape closes.
    open_settings(&mut h);
    assert!(has(&h, Role::Label, "Settings - General"));
    key(&mut h, Key::Escape);
    assert!(!settings_open(&h));
    // The gear of the toolbar; a click beside the dialog does not close it.
    click(&mut h, Role::Button, "Settings (Ctrl+,)");
    h.run();
    assert!(settings_open(&h));
    h.drag_at(egui::pos2(5.0, 300.0));
    h.drop_at(egui::pos2(5.0, 300.0));
    h.run();
    assert!(settings_open(&h));
    settings_button(&mut h, "Cancel");
    assert!(!settings_open(&h));
    // Tools > Settings...
    h.get_by_label("Tools").click_accesskit();
    h.run();
    h.get_by_label_contains("Settings...").click();
    h.run();
    assert!(settings_open(&h));
    // Without a repository there is no local configuration.
    settings_button(&mut h, "Config");
    assert!(button_disabled_of(
        &h,
        Role::RadioButton,
        "Local for current repository"
    ));
    assert!(!button_disabled_of(
        &h,
        Role::RadioButton,
        "Global for all repositories"
    ));
    // And the global one can be written.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    replace_text(&mut h, "User name", "Start Page");
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));
    assert_eq!(fx.git_values(true, "user.name"), ["Start Page"]);
    let _ = std::fs::remove_dir_all(fx.repo);
}

fn button_disabled_of(h: &Harness<'_, GitExtApp>, role: Role, label: &str) -> bool {
    h.get_by_role_and_label(role, label)
        .accesskit_node()
        .is_disabled()
}

#[test]
fn settings_apply_at_once_survive_a_restart_and_keep_unknown_lines() {
    let fx = settings_fixture("set-apply");
    fx.write("stash.txt", "future_stash=1\n");
    fx.write("remote.txt", "close_process_dialog=yes\nfuture_remote=2\n");
    fx.write("theme.txt", "future_theme=3\n");
    fx.write("grid.txt", "future_grid=4\n");
    fx.write("checkout.txt", "future_checkout=5\n");
    fx.write("operations.txt", "future_operations=6\n");
    fx.write("clone.txt", "future_clone=7\nsource=/kept\n");
    let mut h = fx.app();
    // The row that the dialog is going to hide is the selected one.
    click(&mut h, Role::ListItem, "Working directory");
    h.run();
    open_settings(&mut h);

    tick(
        &mut h,
        Role::CheckBox,
        "Show stash count on status bar in browse window",
    );
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Close Process dialog when process succeeds"
    ));
    tick(
        &mut h,
        Role::CheckBox,
        "Close Process dialog when process succeeds",
    );
    tick(
        &mut h,
        Role::CheckBox,
        "Initialize all submodules after cloning",
    );
    pick_choice(&mut h, "Default pull action", "Pull - rebase");
    replace_text(&mut h, "Default clone destination", "/somewhere/else");
    settings_button(&mut h, "Appearance");
    tick(&mut h, Role::RadioButton, "Dark theme");
    tick(&mut h, Role::CheckBox, "Show artificial commits");
    tick(&mut h, Role::CheckBox, "Draw non relatives text gray");
    settings_button(&mut h, "Confirmations");
    tick(&mut h, Role::CheckBox, "Drop stash");
    pick_choice(&mut h, "Changes stashed by a checkout", "Apply it again");
    settings_button(&mut h, "Detailed");
    tick(&mut h, Role::RadioButton, "Stash");
    tick(&mut h, Role::CheckBox, "Always create a new merge commit");
    // Nothing is in effect before Apply.
    assert!(!is_dark(&h));
    assert_eq!(fx.file("theme.txt"), "future_theme=3\n");
    assert!(has(&h, Role::ListItem, "Working directory"));

    // Another instance writes in between.
    fx.write("stash.txt", "future_stash=1\nkeep_index=yes\n");
    settings_button(&mut h, "Apply");
    assert!(settings_open(&h), "Apply leaves it open");
    assert!(is_dark(&h));
    wait_for(&mut h, "no artificial rows", |h| {
        loaded(h.state()) && !has(h, Role::ListItem, "Working directory")
    });
    assert_eq!(
        fx.file("stash.txt"),
        "future_stash=1\nkeep_index=yes\ndrop_without_asking=yes\nshow_count=yes\n"
    );
    assert_eq!(
        fx.file("remote.txt"),
        "close_process_dialog=no\nfuture_remote=2\ndefault_pull=rebase\n"
    );
    assert_eq!(fx.file("theme.txt"), "future_theme=3\ntheme=dark\n");
    assert_eq!(
        fx.file("grid.txt"),
        "future_grid=4\nshow_artificial_commits=no\ndraw_non_relatives_text_gray=yes\n"
    );
    assert_eq!(
        fx.file("checkout.txt"),
        "future_checkout=5\nlocal_changes=stash\npop_stash=yes\n"
    );
    assert_eq!(
        fx.file("operations.txt"),
        "future_operations=6\nmerge_no_ff=yes\n"
    );
    assert_eq!(
        fx.file("clone.txt"),
        "future_clone=7\nsource=/kept\ndestination=/somewhere/else\nsubmodules=no\n"
    );
    // What the other instance wrote is shown now.
    settings_button(&mut h, "General");
    assert!(is_checked(&h, Role::CheckBox, "Keep index when stashing"));
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));

    // The merge dialog opens with the choice.
    press(&mut h, Modifiers::COMMAND, Key::M);
    wait_for_label(
        &mut h,
        Role::RadioButton,
        "Always create a new merge commit",
    );
    assert!(is_checked(
        &h,
        Role::RadioButton,
        "Always create a new merge commit"
    ));
    key(&mut h, Key::Escape);

    // A new start from the same files.
    drop(h);
    let mut h = fx.app();
    assert!(is_dark(&h));
    assert!(!has(&h, Role::ListItem, "Working directory"));
    open_settings(&mut h);
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Show stash count on status bar in browse window"
    ));
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Close Process dialog when process succeeds"
    ));
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Initialize all submodules after cloning"
    ));
    assert_eq!(choice_of(&h, "Default pull action"), "Pull - rebase");
    assert_eq!(value_of(&h, "Default clone destination"), "/somewhere/else");
    settings_button(&mut h, "Appearance");
    assert!(is_checked(&h, Role::RadioButton, "Dark theme"));
    assert!(!is_checked(&h, Role::CheckBox, "Show artificial commits"));
    settings_button(&mut h, "Confirmations");
    assert!(!is_checked(&h, Role::CheckBox, "Drop stash"));
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Rebase on top of selected commit"
    ));
    assert_eq!(
        choice_of(&h, "Changes stashed by a checkout"),
        "Apply it again"
    );
    assert_eq!(choice_of(&h, "When a push is rejected"), "Ask");
    // "Don't ask again" answers can be turned back on, and defaults taken back.
    tick(&mut h, Role::CheckBox, "Drop stash");
    pick_choice(
        &mut h,
        "Changes stashed by a checkout",
        "Ask whether to apply it",
    );
    settings_button(&mut h, "Appearance");
    tick(&mut h, Role::CheckBox, "Show artificial commits");
    settings_button(&mut h, "OK");
    assert_eq!(
        fx.file("checkout.txt"),
        "future_checkout=5\nlocal_changes=stash\n"
    );
    assert_eq!(
        fx.file("stash.txt"),
        "future_stash=1\nkeep_index=yes\nshow_count=yes\n"
    );
    wait_for_label(&mut h, Role::ListItem, "Working directory");
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn cancel_leaves_every_file_and_the_theme_as_they_were() {
    let fx = settings_fixture("set-cancel");
    fx.write("remote.txt", "close_process_dialog=yes\nfuture=1\n");
    fx.write("theme.txt", "theme=light\n");
    std::fs::write(&fx.global, "[user]\n\tname = Keep Me\n").unwrap();
    let mut h = fx.app();
    for escape in [false, true] {
        let before = fx.files();
        open_settings(&mut h);
        tick(&mut h, Role::CheckBox, "Include untracked files in stash");
        pick_choice(&mut h, "Default pull action", "Fetch all");
        settings_button(&mut h, "Appearance");
        tick(&mut h, Role::RadioButton, "Dark theme");
        tick(&mut h, Role::CheckBox, "Show artificial commits");
        assert!(!is_dark(&h), "no preview, as in GE");
        settings_button(&mut h, "Config");
        tick(&mut h, Role::RadioButton, "Global for all repositories");
        replace_text(&mut h, "User name", "Changed");
        if escape {
            key(&mut h, Key::Escape);
        } else {
            settings_button(&mut h, "Cancel");
        }
        assert!(!settings_open(&h));
        assert_eq!(fx.files(), before);
        assert!(!is_dark(&h));
    }
    open_settings(&mut h);
    assert!(!is_checked(
        &h,
        Role::CheckBox,
        "Include untracked files in stash"
    ));
    assert_eq!(choice_of(&h, "Default pull action"), "Pull - merge");
    // OK without a change writes nothing either.
    let before = fx.files();
    settings_button(&mut h, "OK");
    assert_eq!(fx.files(), before);
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn the_view_menu_and_the_dialog_agree_on_the_theme() {
    let fx = settings_fixture("set-theme");
    let mut h = fx.app();
    pick_theme(&mut h, "Dark theme");
    open_settings(&mut h);
    settings_button(&mut h, "Appearance");
    assert!(is_checked(&h, Role::RadioButton, "Dark theme"));
    tick(&mut h, Role::RadioButton, "Light theme");
    settings_button(&mut h, "OK");
    assert!(!is_dark(&h));
    h.get_by_label("View").click_accesskit();
    h.run();
    assert!(is_checked(&h, Role::RadioButton, "Light theme"));
    key(&mut h, Key::Escape);
    let _ = std::fs::remove_dir_all(fx.repo);
}

/// Select all of the field and delete it.
fn empty_field(h: &mut Harness<'_, GitExtApp>, label: &str) {
    click(h, Role::TextInput, label);
    press(h, Modifiers::COMMAND, Key::A);
    key(h, Key::Delete);
    assert_eq!(value_of(h, label), "");
}

#[test]
fn git_configuration_is_shown_and_written_by_level() {
    let fx = settings_fixture("set-git");
    std::fs::write(
        &fx.global,
        "[user]\n\tname = Global Name\n\temail = global@example.com\n[core]\n\tautocrlf = yes\n\
         [merge]\n\ttool = one\n\ttool = two\n[other]\n\tkey = stays\n",
    )
    .unwrap();
    run(&fx.repo, &["config", "user.email", "local@example.com"]);
    run(&fx.repo, &["config", "--unset", "user.name"]);
    let mut h = fx.app();
    open_settings(&mut h);
    settings_button(&mut h, "Config");
    // Effective: what git uses, and nothing to change.
    assert!(is_checked(&h, Role::RadioButton, "Effective"));
    assert_eq!(value_of(&h, "User name"), "Global Name");
    assert_eq!(value_of(&h, "User email"), "local@example.com");
    assert!(button_disabled_of(&h, Role::TextInput, "User name"));

    tick(&mut h, Role::RadioButton, "Global for all repositories");
    assert_eq!(value_of(&h, "User email"), "global@example.com");
    assert_eq!(value_of(&h, "Mergetool"), "one, two");
    assert!(button_disabled_of(&h, Role::TextInput, "Mergetool"));
    label_with(&mut h, "merge.tool has 2 values here");
    let crlf = |word: &str| format!("(\"core.autocrlf\" is set to \"{word}\")");
    let radio = |h: &Harness<'_, GitExtApp>, word: &str| {
        h.get_by_label_contains(&crlf(word))
            .accesskit_node()
            .toggled()
            == Some(egui::accesskit::Toggled::True)
    };
    assert!(radio(&h, "true"), "\"yes\" is true");
    h.get_by_label_contains(&crlf("input")).click();
    h.run();
    replace_text(&mut h, "User name", "New Name");
    replace_text(&mut h, "Editor", "vim --nofork");
    replace_text(&mut h, "Path to commit template", "~/template");

    tick(&mut h, Role::RadioButton, "Local for current repository");
    assert_eq!(value_of(&h, "User name"), "");
    assert_eq!(value_of(&h, "User email"), "local@example.com");
    empty_field(&mut h, "User email");
    replace_text(&mut h, "Difftool", "meld");
    // The other level keeps what was typed there.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    assert_eq!(value_of(&h, "User name"), "New Name");

    settings_button(&mut h, "Apply");
    assert!(!has(&h, Role::Label, "Settings"), "no error box");
    assert_eq!(fx.git_values(true, "user.name"), ["New Name"]);
    assert_eq!(fx.git_values(true, "user.email"), ["global@example.com"]);
    assert_eq!(fx.git_values(true, "core.editor"), ["vim --nofork"]);
    assert_eq!(fx.git_values(true, "core.autocrlf"), ["input"]);
    assert_eq!(fx.git_values(true, "commit.template"), ["~/template"]);
    assert_eq!(fx.git_values(true, "merge.tool"), ["one", "two"]);
    assert_eq!(fx.git_values(true, "other.key"), ["stays"]);
    assert!(fx.git_values(false, "user.email").is_empty());
    assert_eq!(fx.git_values(false, "diff.tool"), ["meld"]);
    assert!(fx.git_values(false, "user.name").is_empty());
    tick(&mut h, Role::RadioButton, "Effective");
    assert_eq!(value_of(&h, "User email"), "global@example.com");

    // Emptied, a value is unset. What another program changed meanwhile is left alone.
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    empty_field(&mut h, "Editor");
    run(
        &fx.repo,
        &["config", "--file", ".git/test-global", "user.name", "Other"],
    );
    settings_button(&mut h, "OK");
    assert!(fx.git_values(true, "core.editor").is_empty());
    assert_eq!(fx.git_values(true, "user.name"), ["Other"]);
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn what_cannot_be_saved_is_told_and_the_dialog_keeps_the_input() {
    let fx = settings_fixture("set-fail");
    // A file that cannot be read: said when the dialog opens.
    std::fs::create_dir(fx.conf.join("grid.txt")).unwrap();
    let mut h = fx.app();
    open_settings(&mut h);
    label_with(&mut h, "Cannot read");
    key(&mut h, Key::Escape);
    assert!(settings_open(&h), "Escape closes the error box only");
    assert!(label_containing(&h, "Cannot read").is_none());
    std::fs::remove_dir(fx.conf.join("grid.txt")).unwrap();

    // A file that cannot be written.
    fx.write("stash.txt", "");
    let mode = |mode| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            fx.conf.join("stash.txt"),
            std::fs::Permissions::from_mode(mode),
        )
        .unwrap();
    };
    mode(0o444);
    tick(
        &mut h,
        Role::CheckBox,
        "Show stash count on status bar in browse window",
    );
    settings_button(&mut h, "OK");
    label_with(&mut h, "Cannot save");
    h.run();
    assert!(disabled(&h, Role::Button, "Apply"), "grey behind the box");
    // Enter closes the box and does not reach the dialog under it, which would try again.
    key(&mut h, Key::Enter);
    h.run();
    assert!(settings_open(&h));
    assert!(!disabled(&h, Role::Button, "Apply"));
    assert!(label_containing(&h, "Cannot save").is_none());
    assert!(is_checked(
        &h,
        Role::CheckBox,
        "Show stash count on status bar in browse window"
    ));
    mode(0o644);
    settings_button(&mut h, "OK");
    assert!(!settings_open(&h));
    assert_eq!(fx.file("stash.txt"), "show_count=yes\n");

    // git cannot write its file.
    let fx2 = Settings {
        global: fx.repo.join(".git/no-such-folder/config"),
        repo: fx.repo.clone(),
        conf: fx.conf.clone(),
    };
    drop(h);
    let mut h = fx2.app();
    open_settings(&mut h);
    settings_button(&mut h, "Config");
    tick(&mut h, Role::RadioButton, "Global for all repositories");
    replace_text(&mut h, "User name", "Nowhere");
    settings_button(&mut h, "OK");
    label_with(&mut h, "could not lock config file");
    key(&mut h, Key::Escape);
    assert_eq!(value_of(&h, "User name"), "Nowhere");
    settings_button(&mut h, "Cancel");

    // git cannot read its file.
    std::fs::write(&fx.global, "[user\n").unwrap();
    drop(h);
    let mut h = fx.app();
    open_settings(&mut h);
    label_with(&mut h, "Cannot read the git configuration");
    key(&mut h, Key::Escape);
    settings_button(&mut h, "Config");
    label_with(&mut h, "cannot be read");
    assert!(button_disabled_of(&h, Role::TextInput, "User name"));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn an_open_stash_window_takes_the_settings() {
    let fx = settings_fixture("set-stash-window");
    let mut h = fx.app();
    command_menu(&mut h, "Manage stashes...");
    wait_for_label(&mut h, Role::CheckBox, "Include untracked files");
    assert!(!is_checked(&h, Role::CheckBox, "Include untracked files"));
    // Through accesskit and the keyboard: the embedded window may lie over the menu bar.
    open_settings(&mut h);
    tick(&mut h, Role::CheckBox, "Include untracked files in stash");
    settings_button(&mut h, "OK");
    assert!(is_checked(&h, Role::CheckBox, "Include untracked files"));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn the_settings_fit_the_smallest_window_and_the_tree_takes_the_arrow_keys() {
    let fx = settings_fixture("set-small");
    let mut h = fx.app();
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    open_settings(&mut h);
    assert!(focused(&h, Role::Button, "General"));
    let pages = [
        "General",
        "Appearance",
        "Confirmations",
        "Detailed",
        "Build server integration",
        "Config",
    ];
    let inside = |h: &Harness<'_, GitExtApp>, role, label: &str| {
        let bounds = h
            .get_by_role_and_label(role, label)
            .accesskit_node()
            .bounding_box()
            .unwrap();
        assert!(
            bounds.y0 >= 0.0 && bounds.y1 <= 573.0,
            "{label}: {bounds:?}"
        );
    };
    for (at, page) in pages.into_iter().enumerate() {
        if at > 0 {
            key(&mut h, Key::ArrowDown);
        }
        assert!(
            has(&h, Role::Label, &format!("Settings - {page}")),
            "{page}"
        );
        assert!(focused(&h, Role::Button, page), "{page}");
        for button in ["OK", "Cancel", "Apply"] {
            inside(&h, Role::Button, button);
        }
        inside(&h, Role::Label, &format!("Settings - {page}"));
    }
    key(&mut h, Key::ArrowUp);
    key(&mut h, Key::ArrowUp);
    assert!(focused(&h, Role::Button, "Detailed"));
    // The tree is one stop: Tab goes into the page, and back.
    key(&mut h, Key::Tab);
    assert!(focused(&h, Role::RadioButton, "Don't change"));
    press(&mut h, Modifiers::SHIFT, Key::Tab);
    h.run();
    assert!(focused(&h, Role::Button, "Detailed"));
    // A click in the tree takes the keyboard there.
    settings_button(&mut h, "General");
    assert!(focused(&h, Role::Button, "General"));
    // Enter is OK.
    key(&mut h, Key::Enter);
    assert!(!settings_open(&h));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn an_older_instance_saves_only_what_was_chosen_in_it() {
    let fx = settings_fixture("older-instance");
    run(&fx.repo, &["checkout", "-q", "-b", "side"]);
    commit_file(&fx.repo, "s.txt", "s\n", "Side work");
    run(&fx.repo, &["checkout", "-q", "main"]);
    run(&fx.repo, &["config", "user.name", "A"]);
    run(&fx.repo, &["config", "user.email", "a@example.com"]);
    let mut old = fx.app();
    let mut new = fx.app();
    open_settings(&mut new);
    tick(&mut new, Role::CheckBox, "Include untracked files in stash");
    settings_button(&mut new, "Detailed");
    tick(&mut new, Role::CheckBox, "Always create a new merge commit");
    tick(&mut new, Role::CheckBox, "Do not commit");
    settings_button(&mut new, "OK");
    drop(new);
    let saved = fx.file("operations.txt");
    assert!(!saved.is_empty());

    // The older one cherry picks, and ticks one box of the Stash window.
    old.get_by_role_and_label(Role::ListItem, "Side work")
        .click_secondary();
    old.step();
    old.step();
    click(&mut old, Role::MenuItem, "Cherry pick this commit...");
    click(&mut old, Role::Button, "Cherry pick");
    wait_for(&mut old, "the pick", |_| {
        run(&fx.repo, &["log", "-1", "--format=%s"]).trim() == "Side work"
    });
    old.run();
    assert_eq!(fx.file("operations.txt"), saved);

    let untracked = fx.file("stash.txt");
    assert!(untracked.contains("include_untracked=yes"), "{untracked}");
    old.run();
    click(&mut old, Role::Button, "OK");
    old.run();
    click(&mut old, Role::Button, "Manage stashes");
    wait_for_label(&mut old, Role::CheckBox, "Keep index");
    click(&mut old, Role::CheckBox, "Keep index");
    old.run();
    let stash = fx.file("stash.txt");
    assert!(stash.contains("include_untracked=yes"), "{stash}");
    assert!(stash.contains("keep_index=yes"), "{stash}");
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn escape_closes_the_folder_list_of_the_settings_before_the_dialog() {
    let fx = settings_fixture("settings-browse-escape");
    let mut h = fx.app();
    open_settings(&mut h);
    replace_text(&mut h, "Default clone destination", "/nowhere/typed");
    click(&mut h, Role::Button, "Browse...");
    h.run();
    assert!(has(&h, Role::Button, "folder .."));
    key(&mut h, Key::Escape);
    assert!(settings_open(&h));
    assert!(!has(&h, Role::Button, "folder .."));
    assert_eq!(value_of(&h, "Default clone destination"), "/nowhere/typed");
    key(&mut h, Key::Escape);
    assert!(!settings_open(&h));
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn the_settings_pages_need_no_scroll_bar_in_a_small_window() {
    let fx = settings_fixture("settings-height");
    let mut h = fx.app();
    h.set_size(Vec2::new(923.0, 573.0));
    h.run();
    open_settings(&mut h);
    for page in ["Detailed", "Appearance", "Confirmations", "General"] {
        settings_button(&mut h, page);
        h.run();
        assert_eq!(h.query_all_by_role(Role::ScrollBar).count(), 0, "{page}");
    }
    let _ = std::fs::remove_dir_all(fx.repo);
}

#[test]
fn no_settings_page_is_wider_than_the_dialog_in_a_narrow_window() {
    let fx = settings_fixture("settings-width");
    let mut h = fx.app();
    h.set_size(Vec2::new(708.0, 573.0));
    h.run();
    open_settings(&mut h);
    let area = |h: &Harness<'_, GitExtApp>| {
        let id = egui::Id::unique("settings_dialog");
        h.ctx.memory(|m| m.area_rect(id)).expect("the dialog")
    };
    let general = area(&h);
    assert!(general.width() < 690.0, "{general:?}");
    let mut seen = Vec::new();
    let mut wider = Vec::new();
    loop {
        h.run();
        let title = h
            .query_all_by_role(Role::Label)
            .filter_map(|n| n.accesskit_node().value())
            .find(|t| t.starts_with("Settings - "))
            .expect("the caption");
        // The arrow keys stop at the last page.
        if seen.contains(&title) {
            break;
        }
        let now = area(&h);
        if now.width() > general.width() + 0.5 {
            wider.push((title.clone(), now.width()));
        }
        seen.push(title);
        key(&mut h, Key::ArrowDown);
    }
    assert!(seen.len() >= 15, "{seen:?}");
    assert!(wider.is_empty(), "{wider:?}");
    // With the warning that a ticked box adds.
    settings_button(&mut h, "Delete obsolete branches");
    tick(&mut h, Role::CheckBox, "Include unmerged branches");
    let now = area(&h);
    assert!(now.width() <= general.width() + 0.5, "{now:?}");
    let _ = std::fs::remove_dir_all(fx.repo);
}
