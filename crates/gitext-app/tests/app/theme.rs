//! Light and dark.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use gitext_app::appearance::SchemeReader;
use gitext_app::{AppOptions, GitExtApp};

use crate::support::*;

fn brightness(c: egui::Color32) -> f32 {
    (0.299 * f32::from(c.r()) + 0.587 * f32::from(c.g()) + 0.114 * f32::from(c.b())) / 255.0
}

/// In a dark window no area is filled light and no text is near black.
fn assert_dark_everywhere(h: &Harness<'_, GitExtApp>, what: &str) {
    for shape in painted(h) {
        match shape {
            // With a brush it is an image (an icon) and the fill its tint; small ones are graph
            // nodes and lines.
            egui::Shape::Rect(r)
                if r.brush.is_none()
                    && r.fill.a() == 255
                    && r.rect.width().min(r.rect.height()) > 12.0 =>
            {
                assert!(brightness(r.fill) < 0.5, "{what}: {r:?} is left light");
            }
            egui::Shape::Text(t) => {
                for section in &t.galley.job.sections {
                    let mut color = section.format.color;
                    if color == egui::Color32::PLACEHOLDER {
                        color = t.fallback_color;
                    }
                    let color = t.override_text_color.unwrap_or(color);
                    let text = t.galley.text();
                    assert!(
                        color.a() == 0 || brightness(color) > 0.3,
                        "{what}: {color:?} text {text:?} is unreadable"
                    );
                }
            }
            _ => {}
        }
    }
}

/// Whether something is filled with `color` inside `area`.
fn filled(h: &Harness<'_, GitExtApp>, area: egui::Rect, color: egui::Color32) -> bool {
    painted(h).iter().any(|shape| {
        matches!(shape, egui::Shape::Rect(r) if r.fill == color && area.contains_rect(r.rect))
    })
}

#[test]
fn dark_theme_switches_the_main_and_an_open_window_and_is_remembered() {
    let conf = temp_dir("theme-conf");
    let (history, dir) = open_history_fixture("theme");
    drop(history);
    let mut h = open_configured(&conf, &dir);
    let light = gitext_ui::theme::Palette::of(gitext_ui::theme::Theme::Light);
    let dark = gitext_ui::theme::Palette::of(gitext_ui::theme::Theme::Dark);
    assert!(!is_dark(&h));

    click(&mut h, Role::Tab, "File tree");
    click(&mut h, Role::Button, "Expand docs");
    pick_from_menu(&mut h, Role::TreeItem, JOURNAL, "Blame");
    wait_in_window(&mut h, Role::ListItem, "BRAVO");
    settle(&mut h);
    let window = h.get_by_role(Role::Window).rect();
    assert!(filled(&h, window, light.window_bg));
    let marked = |h: &Harness<'_, GitExtApp>, p: &gitext_ui::Palette| {
        p.blame_age.iter().any(|&age| filled(h, window, age))
    };
    assert!(marked(&h, light));

    pick_theme(&mut h, "Dark theme");
    settle(&mut h);
    assert!(is_dark(&h));
    assert_eq!(h.state().window_titles().len(), 1, "the window stayed open");
    assert!(filled(&h, window, dark.window_bg));
    assert!(marked(&h, dark) && !marked(&h, light));
    assert_dark_everywhere(&h, "the blame window over the main window");
    assert_eq!(
        std::fs::read_to_string(conf.join("theme.txt")).unwrap(),
        "theme=dark\n"
    );

    // The other pages and windows.
    h.key_press(Key::Escape);
    settle(&mut h);
    for tab in ["Diff", "Commit", "File tree"] {
        click(&mut h, Role::Tab, tab);
        settle(&mut h);
        assert_dark_everywhere(&h, tab);
    }
    h.key_press_modifiers(Modifiers::COMMAND, Key::Space);
    wait_for(&mut h, "the commit dialog", |h| {
        h.query_by_role_and_label(Role::MultilineTextInput, "Commit message")
            .is_some()
    });
    settle(&mut h);
    assert_dark_everywhere(&h, "the commit dialog");
    h.key_press(Key::Escape);
    settle(&mut h);
    h.key_press_modifiers(Modifiers::COMMAND, Key::B);
    settle(&mut h);
    settle(&mut h);
    assert_dark_everywhere(&h, "the create branch dialog");

    // The next start is dark too, the start page included.
    drop(h);
    let mut h = harness(GitExtApp::with_options(options(Some(&conf), None)));
    settle(&mut h);
    assert!(is_dark(&h));
    assert_dark_everywhere(&h, "the start page");

    pick_theme(&mut h, "Light theme");
    settle(&mut h);
    assert!(!is_dark(&h));
    assert!(filled(&h, h.ctx.content_rect(), light.window_bg));
    assert_eq!(
        std::fs::read_to_string(conf.join("theme.txt")).unwrap(),
        "theme=light\n"
    );
    let _ = std::fs::remove_dir_all(conf);
    let _ = std::fs::remove_dir_all(dir);
}

/// The window loses the focus and gets it back.
fn refocus(h: &mut Harness<'_, GitExtApp>) {
    h.input_mut().focused = false;
    h.step();
    h.input_mut().focused = true;
    h.step();
}

/// [`refocus`] until the theme is dark, or light: a focus change while the desktop is still being
/// asked does not ask again.
fn refocus_until_dark(h: &mut Harness<'_, GitExtApp>, what: &str, dark: bool) {
    let start = Instant::now();
    while is_dark(h) != dark {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out waiting for {what}"
        );
        refocus(h);
        std::thread::sleep(Duration::from_millis(20));
        h.step();
    }
}

#[test]
fn the_system_theme_follows_the_desktop_and_is_light_when_it_does_not_answer() {
    let conf = temp_dir("system-theme-conf");
    // Anything unknown in the file means "System".
    std::fs::write(conf.join("theme.txt"), "theme=purple\n").unwrap();
    let script = conf.join("desktop.sh");
    let desktop = |answer: &str| std::fs::write(&script, answer).unwrap();
    desktop("echo '(<<uint32 1>>,)'");
    let reader = vec!["sh".to_owned(), script.to_str().unwrap().to_owned()];
    let app = GitExtApp::with_options(AppOptions {
        scheme_reader: SchemeReader::new(vec![reader], Duration::from_millis(500)),
        ..options(Some(&conf), None)
    });
    let mut h = harness(app);
    wait_for(&mut h, "the dark desktop", is_dark);

    pick_theme(&mut h, "System theme");
    assert!(is_dark(&h));

    // Read again when the window gets the focus: light, then no answer of two kinds.
    for (answer, what) in [
        ("echo '(<<uint32 2>>,)'", "a light desktop"),
        ("exit 1", "a failed read"),
        ("exec sleep 30", "a desktop that does not answer"),
    ] {
        desktop(answer);
        refocus_until_dark(&mut h, what, false);
        desktop("echo '(<<uint32 1>>,)'");
        refocus_until_dark(&mut h, "the dark desktop again", true);
    }

    // A chosen theme does not follow the desktop.
    pick_theme(&mut h, "Light theme");
    refocus(&mut h);
    std::thread::sleep(Duration::from_millis(200));
    h.step();
    assert!(!is_dark(&h));
    pick_theme(&mut h, "System theme");
    wait_for(&mut h, "the desktop's theme at once", is_dark);
    let _ = std::fs::remove_dir_all(conf);
}
