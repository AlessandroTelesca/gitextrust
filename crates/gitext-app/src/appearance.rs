//! Which theme the windows are drawn with: the user's choice (View menu) and, for "System", the
//! desktop's colour-scheme preference.
//!
//! winit reports no system theme on Linux (neither on Wayland nor on X11), so the preference is
//! the XDG desktop portal setting `org.freedesktop.appearance color-scheme`, read by a short-lived
//! `gdbus` (or `busctl`) off the UI thread: at start-up and whenever a window gets the focus.
//! Anything unknown (no portal, no preference, a failure, too long) means light.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use egui::{Context, Id, ViewportId};
use gitext_ui::theme::{self, Theme};

use crate::config::{ConfigDir, Prefs, ThemeChoice};

/// How long the desktop may take to answer.
const PORTAL_TIMEOUT: Duration = Duration::from_secs(2);

/// How the desktop's colour-scheme preference is read. The default reads nothing.
#[derive(Clone, Debug, Default)]
pub struct SchemeReader {
    /// Command lines; the first whose program can be started answers.
    commands: Vec<Vec<String>>,
    timeout: Duration,
}

impl SchemeReader {
    /// A reader that runs one of `commands` and takes the last number it prints: 1 is dark, 2 is
    /// light, as the portal setting.
    pub fn new(commands: Vec<Vec<String>>, timeout: Duration) -> Self {
        Self { commands, timeout }
    }

    /// The XDG desktop portal of the session.
    pub fn portal() -> Self {
        const GDBUS: &str = "gdbus call --session --dest org.freedesktop.portal.Desktop \
             --object-path /org/freedesktop/portal/desktop \
             --method org.freedesktop.portal.Settings.Read \
             org.freedesktop.appearance color-scheme";
        const BUSCTL: &str = "busctl --user call org.freedesktop.portal.Desktop \
             /org/freedesktop/portal/desktop org.freedesktop.portal.Settings Read ss \
             org.freedesktop.appearance color-scheme";
        let words = |line: &str| line.split_whitespace().map(str::to_owned).collect();
        Self::new(vec![words(GDBUS), words(BUSCTL)], PORTAL_TIMEOUT)
    }

    /// Ask, waiting no longer than the timeout. `None` if unknown.
    fn read(&self) -> Option<Theme> {
        let mut child = self.commands.iter().find_map(|line| {
            let (program, args) = line.split_first()?;
            Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()
        })?;
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        if !status.success() {
            return None;
        }
        let mut answer = String::new();
        child.stdout.take()?.read_to_string(&mut answer).ok()?;
        parse(&answer)
    }
}

/// `(<<uint32 1>>,)` of gdbus or `v v u 1` of busctl.
fn parse(answer: &str) -> Option<Theme> {
    let last = answer
        .split(|c: char| !c.is_ascii_alphanumeric())
        .rfind(|word| !word.is_empty())?;
    match last {
        "1" => Some(Theme::Dark),
        "2" => Some(Theme::Light),
        _ => None,
    }
}

#[derive(Default)]
struct State {
    choice: ThemeChoice,
    /// The desktop's preference at the last answer.
    system: Option<Theme>,
    asked: bool,
    reading: bool,
    /// Who to wake with the answer of the running read.
    wake: Option<Context>,
}

#[derive(Default)]
struct Shared {
    reader: SchemeReader,
    state: Mutex<State>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read the desktop's preference in the background, if it is followed. With `ctx` the main
    /// window is repainted when the answer is there.
    fn refresh(self: &Arc<Self>, ctx: Option<&Context>) {
        let mut state = self.state();
        if !state.reading {
            if state.choice != ThemeChoice::System || self.reader.commands.is_empty() {
                return;
            }
            state.asked = true;
            state.reading = true;
            let shared = Arc::clone(self);
            std::thread::spawn(move || {
                let system = shared.reader.read();
                let mut state = shared.state();
                state.system = system;
                state.reading = false;
                if let Some(ctx) = state.wake.take() {
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            });
        }
        if let Some(ctx) = ctx {
            state.wake = Some(ctx.clone());
        }
    }
}

/// The theme of the app's windows.
pub(crate) struct Appearance {
    config: Option<ConfigDir>,
    shared: Arc<Shared>,
    applied: Theme,
}

impl Appearance {
    pub(crate) fn new(config: Option<ConfigDir>, reader: SchemeReader) -> Self {
        let choice = config.as_ref().map(ThemeChoice::load).unwrap_or_default();
        let state = State {
            choice,
            ..State::default()
        };
        Self {
            config,
            shared: Arc::new(Shared {
                reader,
                state: Mutex::new(state),
            }),
            applied: Theme::Light,
        }
    }

    pub(crate) fn choice(&self) -> ThemeChoice {
        self.shared.state().choice
    }

    fn theme(&self) -> Theme {
        let state = self.shared.state();
        match state.choice {
            ThemeChoice::System => state.system.unwrap_or(Theme::Light),
            ThemeChoice::Light => Theme::Light,
            ThemeChoice::Dark => Theme::Dark,
        }
    }

    /// Start reading the desktop's preference before there is a window, so that the first frame
    /// most likely has it.
    pub(crate) fn read_ahead(&self) {
        self.shared.refresh(None);
    }

    /// Style `ctx` and watch its windows for the focus. Call once.
    pub(crate) fn install(&mut self, ctx: &Context) {
        let (asked, reading) = {
            let state = self.shared.state();
            (state.asked, state.reading)
        };
        if !asked || reading {
            self.shared.refresh(Some(ctx));
        }
        self.applied = self.theme();
        theme::apply(ctx, self.applied);
        let shared = Arc::clone(&self.shared);
        ctx.on_begin_pass(
            "colour_scheme",
            Arc::new(move |ui| {
                let ctx = ui.ctx();
                let focused = ui.input(|i| i.focused);
                let key = Id::unique(("colour_scheme_focus", ctx.viewport_id()));
                // A window starts out focused as far as this is concerned: the start-up read
                // covers it.
                let was = ctx.data_mut(|d| {
                    let was = d.get_temp_mut_or_insert_with(key, || true);
                    std::mem::replace(was, focused)
                });
                if focused && !was {
                    shared.refresh(Some(ctx));
                }
            }),
        );
    }

    /// The user chose in the View menu.
    pub(crate) fn choose(&mut self, ctx: &Context, choice: ThemeChoice) {
        if let Some(dir) = &self.config {
            // The menu reports no failure: the choice holds until the program ends.
            let _ = ThemeChoice::update(dir, |saved| *saved = choice);
        }
        self.set(ctx, choice);
    }

    /// Use `choice`, which is saved already.
    pub(crate) fn set(&mut self, ctx: &Context, choice: ThemeChoice) {
        self.shared.state().choice = choice;
        self.shared.refresh(Some(ctx));
        self.update(ctx);
    }

    /// Switch every window if the theme to use has changed. Run in the main window's frames.
    pub(crate) fn update(&mut self, ctx: &Context) {
        let theme = self.theme();
        if theme == self.applied {
            return;
        }
        self.applied = theme;
        theme::apply(ctx, theme);
        // Open windows are only drawn again when asked.
        let windows: Vec<ViewportId> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
        for id in windows {
            ctx.request_repaint_of(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reader(script: &str, timeout: Duration) -> SchemeReader {
        let line = ["sh", "-c", script].map(str::to_owned).to_vec();
        SchemeReader::new(vec![line], timeout)
    }

    #[test]
    fn the_answers_of_gdbus_and_busctl_are_understood() {
        assert_eq!(parse("(<<uint32 1>>,)\n"), Some(Theme::Dark));
        assert_eq!(parse("(<<uint32 2>>,)\n"), Some(Theme::Light));
        assert_eq!(parse("(<<uint32 0>>,)\n"), None);
        assert_eq!(parse("v v u 1\n"), Some(Theme::Dark));
        assert_eq!(parse(""), None);
    }

    #[test]
    fn a_failed_missing_or_slow_reader_is_unknown() {
        let long = Duration::from_secs(20);
        assert_eq!(
            reader("echo 'u 1'", long).read(),
            Some(Theme::Dark),
            "the answer"
        );
        assert_eq!(reader("echo 'u 1'; exit 1", long).read(), None);
        assert_eq!(SchemeReader::default().read(), None);
        let missing = vec!["/nonexistent/gdbus".to_owned()];
        assert_eq!(SchemeReader::new(vec![missing.clone()], long).read(), None);
        // The next command is tried when a program is not there.
        let second = ["echo", "u 2"].map(str::to_owned).to_vec();
        let both = SchemeReader::new(vec![missing, second], long);
        assert_eq!(both.read(), Some(Theme::Light));
        let start = Instant::now();
        let slow = reader("exec sleep 30", Duration::from_millis(100));
        assert_eq!(slow.read(), None);
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
