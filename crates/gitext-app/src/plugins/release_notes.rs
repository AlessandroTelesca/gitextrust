//! "Release Notes Generator" (GE's `ReleaseNotesGeneratorForm`): `git log` between two
//! revisions with arguments the user can change, and the result on the clipboard as it is, as a
//! text table or as HTML.
//!
//! GE puts the HTML on the clipboard twice, as text and as formatted HTML. egui's clipboard
//! takes text only, so what is copied is the HTML source.

use egui::{Context, ScrollArea, Ui, vec2};
use gitext_git::GitRunner;
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;

use super::job::{Job, Report};
use super::{Outcome, PluginId, PluginTarget, PluginWindow, arguments};
use crate::GitExtApp;
use crate::branch_dialogs::{error_line, labeled};
use crate::dialogs;

/// GE's `--pretty="format:%h@%s%b" --abbrev-commit {0}..{1}`.
const DEFAULT_ARGUMENTS: &str = "--pretty=\"format:%h@%s%b\" --abbrev-commit {0}..{1}";
const MOST_RECENT: &str = "most recent changes are listed on top";
const CAPTION: f32 = 250.0;

/// One commit of the output: what stands before the `@` of its first line, and its lines.
#[derive(Debug, PartialEq, Eq)]
struct LogLine {
    commit: String,
    message: Vec<String>,
}

/// GE's `GitLogLineParser`: a line that starts with letters and digits and an `@` starts a
/// commit, any other belongs to the one before it.
fn parse(output: &str) -> Vec<LogLine> {
    let mut all: Vec<LogLine> = Vec::new();
    for line in output.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let start = line.split_once('@').filter(|(before, _)| {
            !before.is_empty() && before.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        match start {
            Some((commit, message)) => all.push(LogLine {
                commit: commit.to_owned(),
                message: vec![message.to_owned()],
            }),
            None => {
                if let Some(last) = all.last_mut() {
                    last.message.push(line.to_owned());
                }
            }
        }
    }
    all
}

fn header(from: &str, to: &str) -> String {
    trf(
        "Commit log from '{0}' to '{1}' ({2}):",
        &[&from, &to, &tr(MOST_RECENT)],
    )
}

/// The table as text, without empty lines: `first` between a commit and its first line, `rest`
/// before the others.
fn text_table(from: &str, to: &str, lines: &[LogLine], first: &str, rest: &str) -> String {
    let mut text = header(from, to) + "\n";
    for line in lines {
        let message: Vec<&str> = line
            .message
            .iter()
            .map(String::as_str)
            .filter(|l| !l.trim().is_empty())
            .collect();
        text += &line.commit;
        text += first;
        text += &message.join(&format!("\n{rest}"));
        text.push('\n');
    }
    text
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// GE's header and table. The names of the revisions are escaped too, which GE leaves out.
fn html(from: &str, to: &str, lines: &[LogLine]) -> String {
    let mut text = format!("<p>{}</p><table>\r\n", escaped_header(from, to));
    for line in lines {
        let message: Vec<String> = line.message.iter().map(|l| escaped(l)).collect();
        text += &format!(
            "<tr>\r\n  <td>{}</td>\r\n  <td>{}</td>\r\n</tr>\r\n",
            escaped(&line.commit),
            message.join("<br/>")
        );
    }
    text + "</table>"
}

/// The header of the HTML, which GE leaves in English.
fn escaped_header(from: &str, to: &str) -> String {
    let (from, to) = (escaped(from), escaped(to));
    format!("Commit log from '{from}' to '{to}' ({MOST_RECENT}):")
}

/// The arguments of `git log` for `line` with the revisions in the places of `{0}` and `{1}`.
fn log_arguments(line: &str, from: &str, to: &str) -> Vec<String> {
    let mut all = vec![
        "log".to_owned(),
        "--no-show-signature".to_owned(),
        "--no-color".to_owned(),
    ];
    // One pass each: a revision that holds `{1}` stays as it is.
    let fill = |argument: &str| {
        let parts: Vec<String> = argument
            .split("{0}")
            .map(|part| part.replace("{1}", to))
            .collect();
        parts.join(from)
    };
    all.extend(arguments(line).iter().map(|a| fill(a)));
    // A revision is not to be taken for a file of the same name.
    if !all.iter().any(|a| a == "--") {
        all.push("--".to_owned());
    }
    all
}

fn log(runner: &GitRunner, args: &[String], cancel: &gitext_git::CancelToken) -> Done {
    runner
        .run_ok_with(args, cancel.clone())
        .map(|out| out.stdout_lossy())
        .map_err(|e| e.to_string())
}

type Done = Result<String, String>;

/// What was generated, and for which revisions.
struct Generated {
    from: String,
    to: String,
    output: String,
    /// The lines of `output`, for the box.
    shown: Vec<String>,
    commits: Vec<LogLine>,
}

pub(super) fn run(app: &mut GitExtApp, ctx: &Context) {
    let window = ReleaseWindow {
        target: app.plugin_target(ctx),
        from: String::new(),
        to: "HEAD".to_owned(),
        arguments: DEFAULT_ARGUMENTS.to_owned(),
        job: None,
        asked: (String::new(), String::new()),
        generated: None,
        error: None,
    };
    app.open_plugin_window(ctx, Box::new(window));
}

struct ReleaseWindow {
    target: PluginTarget,
    from: String,
    to: String,
    arguments: String,
    job: Option<Job<Done>>,
    /// The revisions of the running command.
    asked: (String, String),
    generated: Option<Generated>,
    error: Option<String>,
}

impl ReleaseWindow {
    fn generate(&mut self) {
        self.generated = None;
        self.error = None;
        let (from, to) = (self.from.trim().to_owned(), self.to.trim().to_owned());
        for (value, name) in [(&from, tr("From")), (&to, tr("To"))] {
            if value.is_empty() {
                self.error = Some(trf("'{0}' commit must be specified", &[&name]));
                return;
            }
            // It would be an option of git log.
            if value.starts_with('-') {
                self.error = Some(trf("'{0}' is no revision: {1}", &[&name, &value]));
                return;
            }
        }
        let args = log_arguments(&self.arguments, &from, &to);
        let runner = self.target.runner.clone();
        let job = Job::start(
            "git-release-notes",
            self.target.wake.clone(),
            move |cancel, tell| tell(log(&runner, &args, cancel)),
        );
        match job {
            Ok(job) => {
                self.job = Some(job);
                self.asked = (from, to);
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// The box with the output, and the buttons that copy it.
    fn result(&self, ui: &mut Ui, height: f32) {
        let generated = self.generated.as_ref();
        let count = generated.map_or_else(
            || "n/a".to_owned(),
            |g| super::grouped(g.commits.len() as u64),
        );
        ui.horizontal(|ui| {
            ui.label(format!("{}{count}", tr("Revisions count = ")));
            ui.add_space(6.0);
            ui.label(tr("Sorting: Most recent revisions are listed on top."));
        });
        widgets::section_frame().show(ui, |ui| {
            let lines = generated.map_or(&[][..], |g| &g.shown);
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            let area = ScrollArea::both()
                .id_salt("release_notes_output")
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false]);
            widgets::scroll_area_rows(ui, area, row, lines.len(), |ui, range| {
                for line in &lines[range] {
                    let text = egui::RichText::new(line).monospace();
                    ui.add(egui::Label::new(text).extend());
                }
            });
        });
        ui.add_space(4.0);
        ui.label(tr("Copy to clipboard"));
        let any = generated.filter(|g| !g.commits.is_empty());
        let buttons = [
            (tr("original output"), tr("as is")),
            (tr("as text table (tabs)"), tr("separate columns with tabs")),
            (
                tr("as text table (spaces)"),
                tr("separate columns with spaces"),
            ),
            (tr("as HTML table"), tr("the HTML code, as plain text")),
        ];
        for (index, (text, meaning)) in buttons.into_iter().enumerate() {
            ui.horizontal(|ui| {
                let size = vec2(160.0, metrics::DIALOG_BUTTON_HEIGHT);
                let button = egui::Button::new(text).min_size(size);
                if ui.add_enabled(any.is_some(), button).clicked()
                    && let Some(g) = any
                {
                    let (from, to, lines) = (&g.from, &g.to, &g.commits);
                    ui.ctx().copy_text(match index {
                        0 => g.output.clone(),
                        1 => text_table(from, to, lines, "\t", "\t"),
                        2 => text_table(from, to, lines, " ", "        "),
                        _ => html(from, to, lines),
                    });
                }
                ui.label(meaning);
            });
        }
    }
}

/// A captioned text box; returns whether Enter was pressed in it.
fn field(ui: &mut Ui, caption: &str, value: &mut String, width: f32) -> bool {
    let mut enter = false;
    labeled(ui, caption, CAPTION, |ui, label| {
        let size = vec2(width, metrics::TEXT_BOX_HEIGHT);
        let field = ui
            .add_sized(size, widgets::text_box(value))
            .labelled_by(label);
        enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    });
    enter
}

impl PluginWindow for ReleaseWindow {
    fn poll(&mut self) -> Outcome {
        while let Some(job) = &mut self.job {
            match job.poll() {
                Report::News(Ok(output)) => {
                    let (from, to) = self.asked.clone();
                    self.generated = Some(Generated {
                        from,
                        to,
                        shown: output.lines().map(str::to_owned).collect(),
                        commits: parse(&output),
                        output,
                    });
                }
                Report::News(Err(error)) => self.error = Some(error),
                Report::Running => break,
                Report::Over => self.job = None,
            }
        }
        Outcome::default()
    }

    fn is_busy(&self) -> bool {
        self.job.as_ref().is_some_and(Job::is_running)
    }

    fn show(&mut self, ctx: &Context, _keep_open: bool) -> Outcome {
        let mut outcome = Outcome::default();
        let title = tr(PluginId::ReleaseNotes.plugin().name);
        let width = (ctx.content_rect().width() - 40.0).min(614.0);
        let height = (ctx.content_rect().height() - 395.0).clamp(60.0, 320.0);
        let busy = self.is_busy();
        let mut generate = false;
        let ((), close) = dialogs::dialog(ctx, "release_notes", title, width, |ui| {
            generate |= field(
                ui,
                tr("Commit expression \"From\" (excluding):"),
                &mut self.from,
                162.0,
            );
            generate |= field(
                ui,
                tr("Commit expression \"To\" (including):"),
                &mut self.to,
                162.0,
            );
            ui.label(tr(
                "(Commit expressions can be commit hashes,\nbranch names, tag names)",
            ));
            generate |= field(ui, tr("git log arguments:"), &mut self.arguments, 320.0);
            ui.horizontal(|ui| {
                let size = vec2(105.0, metrics::DIALOG_BUTTON_HEIGHT);
                let button = egui::Button::new(tr("Generate")).min_size(size);
                generate |= ui.add_enabled(!busy, button).clicked();
                if busy {
                    ui.spinner();
                }
                ui.label(tr("{0} = from; {1} = to"));
            });
            if let Some(error) = &self.error {
                error_line(ui, error);
            }
            ui.separator();
            self.result(ui, height);
        });
        if generate && !busy {
            self.generate();
            ctx.request_repaint();
        }
        outcome.close = close;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTPUT: &str = "abc1234@Second <b>\nbody line\n\ndef5678@First & last";

    #[test]
    fn a_commit_starts_at_its_hash_and_takes_the_lines_after_it() {
        let lines = parse(OUTPUT);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].commit, "abc1234");
        assert_eq!(lines[0].message, ["Second <b>", "body line", ""]);
        assert_eq!(lines[1].message, ["First & last"]);
        // Nothing before the first hash, and an address within a sentence starts nothing.
        assert!(parse("no hash here\nSigned-off-by: a@b").is_empty());
    }

    #[test]
    fn the_tables_are_those_of_ge() {
        let lines = parse(OUTPUT);
        let head = "Commit log from 'a' to 'b' (most recent changes are listed on top):";
        assert_eq!(
            text_table("a", "b", &lines, "\t", "\t"),
            format!("{head}\nabc1234\tSecond <b>\n\tbody line\ndef5678\tFirst & last\n")
        );
        assert_eq!(
            text_table("a", "b", &lines, " ", "        "),
            format!("{head}\nabc1234 Second <b>\n        body line\ndef5678 First & last\n")
        );
        let table = html("<a>", "b", &lines);
        assert!(table.starts_with("<p>Commit log from '&lt;a&gt;' to 'b' ("));
        assert!(table.contains("<td>Second &lt;b&gt;<br/>body line<br/></td>"));
        assert!(table.contains("<td>First &amp; last</td>"));
        assert!(table.ends_with("</tr>\r\n</table>"));
    }

    #[test]
    fn the_revisions_stay_one_argument_each() {
        let args = log_arguments(DEFAULT_ARGUMENTS, "v1 {1}", "HEAD");
        assert_eq!(
            args,
            [
                "log",
                "--no-show-signature",
                "--no-color",
                "--pretty=format:%h@%s%b",
                "--abbrev-commit",
                "v1 {1}..HEAD",
                "--"
            ]
        );
        assert_eq!(log_arguments("{1} -- x", "a", "b")[3..], ["b", "--", "x"]);
    }
}
