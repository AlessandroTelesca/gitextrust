//! Commit message templates and checks: what a template of the commit window's menu puts into the
//! message, the "Conventional commit" entries, GE's commit validation and the "Commit message
//! settings" dialog (`CommitDialog/FormCommitTemplateSettings`).

use egui::{Align, Context, Id, Layout, TextEdit, Ui, vec2};
use gitext_git::format_commit_message;
use gitext_i18n::{tr, trf};
use gitext_ui::theme::metrics;
use gitext_ui::widgets;
use regex::Regex;

use crate::branch_dialogs::{DropDown, labeled};
use crate::config::{CommitTemplate, CommitValidation};
use crate::dialogs;

const ID: &str = "commit_settings";
const WIDTH: f32 = 560.0;
const CAPTION: f32 = 110.0;
/// `FormCommitTemplateSettings`: the longest name.
const NAME_LIMIT: usize = 80;

/// GE's `_headerCommitTypes`.
pub(crate) const COMMIT_TYPES: [&str; 10] = [
    "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "style", "test",
];
/// GE's `_footerKeywords`.
pub(crate) const FOOTERS: [&str; 3] = ["BREAKING CHANGE", "Co-authored-by", "Reviewed-by"];
pub(crate) const SKIP_CI: &str = "[skip ci]";
pub(crate) const CONVENTIONAL_COMMITS_URL: &str = "https://www.conventionalcommits.org";

/// The message `template` gives on `branch`: of a template with "Enable regex", every
/// `{{pattern}}` or `{{pattern}}[group]` is replaced by what the pattern finds in the branch
/// name (group 1 unless said).
pub(crate) fn apply_template(template: &CommitTemplate, branch: &str) -> String {
    if !template.regex {
        return template.text.clone();
    }
    let Ok(placeholder) = Regex::new(r"\{\{(?P<pattern>.*?)\}\}(?:\[(?P<index>\d+)\])?") else {
        return template.text.clone();
    };
    placeholder
        .replace_all(&template.text, |found: &regex::Captures| {
            // A pattern that is not a regular expression stays as it is, as in GE.
            let Ok(pattern) = Regex::new(&found["pattern"]) else {
                return found[0].to_owned();
            };
            let group = found.name("index").and_then(|i| i.as_str().parse().ok());
            pattern
                .captures(branch)
                .and_then(|c| c.get(group.unwrap_or(1)))
                .map_or_else(String::new, |m| m.as_str().to_owned())
        })
        .into_owned()
}

/// `message` with the type `kind` on its first line, in place of the type it has. Also returns
/// the number of characters up to the description.
pub(crate) fn with_type(message: &str, kind: &str) -> (String, usize) {
    let (title, rest) = match message.split_once('\n') {
        Some((title, rest)) => (title, Some(rest)),
        None => (message, None),
    };
    let after = COMMIT_TYPES.iter().find_map(|known| {
        let after = title.strip_prefix(known)?;
        (after.is_empty() || after.starts_with([':', '(', '!'])).then_some(after)
    });
    let new_title = match after {
        Some("") => format!("{kind}: "),
        Some(after) => format!("{kind}{after}"),
        None => format!("{kind}: {title}"),
    };
    let described = new_title
        .find(": ")
        .map_or(new_title.len(), |at| at + ": ".len());
    let cursor = new_title[..described].chars().count();
    let message = match rest {
        Some(rest) => format!("{new_title}\n{rest}"),
        None => new_title,
    };
    (message, cursor)
}

/// `message` with `footer` on a new last line, a blank line after the subject.
pub(crate) fn with_footer(message: &str, footer: &str) -> String {
    let body = message.trim_end_matches('\n');
    if body.is_empty() {
        return format!("\n\n{footer}");
    }
    // Below the subject a blank line, below other footers none.
    let gap = if body.contains('\n') { "\n" } else { "\n\n" };
    format!("{body}{gap}{footer}")
}

/// What "Commit validation" has against `message`, one text for each check it fails.
pub(crate) fn violations(
    message: &str,
    using_template: bool,
    checks: &CommitValidation,
) -> Vec<String> {
    // As it would be committed: without the `#` lines of git's template.
    let message = format_commit_message(message, using_template, false);
    let message = message.trim_end();
    let mut found = Vec::new();
    let lines: Vec<&str> = message.lines().collect();
    let longer = |line: &str, limit: usize| limit > 0 && line.chars().count() > limit;
    if lines
        .first()
        .is_some_and(|l| longer(l, checks.max_first_line))
    {
        found.push(tr("The first line of commit message contains too many characters.").to_owned());
    }
    if let Some(line) = lines.iter().find(|l| longer(l, checks.max_line)) {
        found.push(trf(
            "The following line of commit message contains too many characters:\n\n{0}",
            &[&line],
        ));
    }
    if checks.second_line_empty && lines.get(1).is_some_and(|l| !l.is_empty()) {
        found.push(tr("The second line of commit message is not empty.").to_owned());
    }
    if !checks.regex.is_empty() {
        match Regex::new(&checks.regex) {
            Ok(wanted) if wanted.is_match(message) => {}
            Ok(_) => found.push(tr("The commit message does not match RegEx.").to_owned()),
            Err(_) => found.push(trf(
                "The RegEx of the commit validation is not valid: {0}",
                &[&checks.regex],
            )),
        }
    }
    found
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Templates,
    Validation,
}

/// What OK saves.
pub(crate) struct Settings {
    pub(crate) templates: Vec<CommitTemplate>,
    pub(crate) validation: CommitValidation,
}

/// The "Commit message settings" dialog.
pub(crate) struct TemplateDialog {
    tab: Tab,
    selected: usize,
    templates: Vec<CommitTemplate>,
    max_first_line: String,
    max_line: String,
    second_line_empty: bool,
    regex: String,
}

fn number_text(value: usize) -> String {
    if value == 0 {
        String::new()
    } else {
        value.to_string()
    }
}

/// One entry of the template list, `N : name`.
fn entry(slot: usize, template: &CommitTemplate) -> String {
    let name = if template.name.is_empty() {
        "<empty>"
    } else {
        &template.name
    };
    format!("{} : {name}", slot + 1)
}

impl TemplateDialog {
    pub(crate) fn new(templates: &[CommitTemplate], validation: &CommitValidation) -> Self {
        Self {
            tab: Tab::Templates,
            selected: 0,
            templates: templates.to_vec(),
            max_first_line: number_text(validation.max_first_line),
            max_line: number_text(validation.max_line),
            second_line_empty: validation.second_line_empty,
            regex: validation.regex.clone(),
        }
    }

    fn settings(&self) -> Settings {
        let number = |text: &str| text.trim().parse().unwrap_or(0);
        Settings {
            templates: self.templates.clone(),
            validation: CommitValidation {
                max_first_line: number(&self.max_first_line),
                max_line: number(&self.max_line),
                second_line_empty: self.second_line_empty,
                regex: self.regex.clone(),
            },
        }
    }

    /// `None` while it is open, then what OK saves (`None`: cancelled).
    pub(crate) fn show(&mut self, ctx: &Context) -> Option<Option<Settings>> {
        let (answer, close) =
            dialogs::dialog(ctx, ID, tr("Commit message settings"), WIDTH, |ui| {
                let tabs = [
                    (Some(Tab::Templates), tr("Commit templates"), ""),
                    (Some(Tab::Validation), tr("Commit validation"), ""),
                ];
                dialogs::tab_bar(ui, &tabs, &mut self.tab, false, true);
                ui.add_space(8.0);
                match self.tab {
                    Tab::Templates => self.templates_page(ui),
                    Tab::Validation => self.validation_page(ui),
                }
                ui.add_space(10.0);
                let mut answer = None;
                let row = vec2(ui.available_width(), metrics::DIALOG_BUTTON_HEIGHT);
                ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                    let size = vec2(
                        metrics::DIALOG_BUTTON_MIN_WIDTH,
                        metrics::DIALOG_BUTTON_HEIGHT,
                    );
                    if ui
                        .add(egui::Button::new(tr("Cancel")).min_size(size))
                        .clicked()
                    {
                        answer = Some(false);
                    }
                    if ui.add(egui::Button::new(tr("OK")).min_size(size)).clicked() {
                        answer = Some(true);
                    }
                });
                answer
            });
        match answer {
            Some(true) => Some(Some(self.settings())),
            Some(false) => Some(None),
            None if close => Some(None),
            None => None,
        }
    }

    fn templates_page(&mut self, ui: &mut Ui) {
        let width = ui.available_width() - CAPTION - ui.spacing().item_spacing.x;
        let items: Vec<String> = self
            .templates
            .iter()
            .enumerate()
            .map(|(slot, t)| entry(slot, t))
            .collect();
        labeled(ui, tr("Template"), CAPTION, |ui, label| {
            let list = DropDown {
                id: Id::unique("commit_template_slot"),
                size: vec2(width, metrics::TEXT_BOX_HEIGHT),
                name: tr("Template"),
                shown: &items[self.selected],
                current: Some(self.selected),
                focusable: true,
            };
            let (response, pick) = list.show(ui, &items);
            response.labelled_by(label);
            if let Some(pick) = pick {
                self.selected = pick;
            }
        });
        let template = &mut self.templates[self.selected];
        labeled(ui, tr("Name:"), CAPTION, |ui, label| {
            let field = widgets::text_box(&mut template.name).char_limit(NAME_LIMIT);
            ui.add_sized(vec2(width, metrics::TEXT_BOX_HEIGHT), field)
                .labelled_by(label);
        });
        labeled(ui, tr("Commit template:"), CAPTION, |ui, label| {
            let field = TextEdit::multiline(&mut template.text)
                .font(egui::TextStyle::Monospace)
                .desired_rows(8)
                .desired_width(width);
            ui.add(field).labelled_by(label);
        });
        ui.checkbox(&mut template.regex, tr("Enable regex"))
            .on_hover_text(tr(
                "{{regex}} in the template is replaced by what the regex finds in the branch \
                 name: its first group, or group N with {{regex}}[N].",
            ));
    }

    fn validation_page(&mut self, ui: &mut Ui) {
        const WIDE: f32 = 330.0;
        for (caption, value) in [
            (
                tr("Maximum number of characters in the first line (0 = no limit)"),
                &mut self.max_first_line,
            ),
            (
                tr("Maximum number of characters per line (0 = no limit)"),
                &mut self.max_line,
            ),
        ] {
            labeled(ui, caption, WIDE, |ui, label| {
                let field = widgets::text_box(value).char_limit(4);
                ui.add_sized(vec2(60.0, metrics::TEXT_BOX_HEIGHT), field)
                    .labelled_by(label);
            });
        }
        ui.checkbox(&mut self.second_line_empty, tr("Second line must be empty"));
        let label = ui
            .label(tr(
                "Commit must match following RegEx (Empty = check disabled):",
            ))
            .id;
        let field = widgets::text_box(&mut self.regex);
        let size = vec2(ui.available_width(), metrics::TEXT_BOX_HEIGHT);
        ui.add_sized(size, field).labelled_by(label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(text: &str, regex: bool) -> CommitTemplate {
        CommitTemplate {
            name: "t".to_owned(),
            text: text.to_owned(),
            regex,
        }
    }

    #[test]
    fn templates_take_parts_of_the_branch_name() {
        let t = template(
            r"{{([A-Z]+-\d+)}}: {{(\w+)/(\w+)}}[2] {{no(pe)}}|{{(}}",
            true,
        );
        assert_eq!(apply_template(&t, "feature/ABC-12"), "ABC-12: ABC |{{(}}");
        let plain = template("{{(x)}}", false);
        assert_eq!(apply_template(&plain, "x"), "{{(x)}}");
    }

    #[test]
    fn a_type_replaces_the_one_there_is() {
        assert_eq!(with_type("", "fix"), ("fix: ".to_owned(), 5));
        assert_eq!(with_type("broken", "fix").0, "fix: broken");
        assert_eq!(
            with_type("feat(ui)!: x\nbody", "fix").0,
            "fix(ui)!: x\nbody"
        );
        assert_eq!(with_type("feat", "docs").0, "docs: ");
        // Not a type: only the first letters are those of one.
        assert_eq!(with_type("ciao", "fix").0, "fix: ciao");
    }

    #[test]
    fn footers_go_below_the_subject() {
        assert_eq!(with_footer("s\n", "[skip ci]"), "s\n\n[skip ci]");
        assert_eq!(with_footer("s\n\nbody", "A: "), "s\n\nbody\nA: ");
        assert_eq!(with_footer("", "A: "), "\n\nA: ");
    }

    #[test]
    fn validation_reports_each_check() {
        let checks = CommitValidation {
            max_first_line: 5,
            max_line: 8,
            second_line_empty: true,
            regex: "^x".to_owned(),
        };
        assert_eq!(violations("123456\nsecond line", false, &checks).len(), 4);
        assert!(violations("x\n\nbody\n", false, &checks).is_empty());
        // git's template comments are not part of the message.
        assert!(violations("# a very long comment\nx", true, &checks).is_empty());
        assert!(violations("anything at all", false, &CommitValidation::default()).is_empty());
    }
}
