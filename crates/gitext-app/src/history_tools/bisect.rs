//! GE's `FormBisect`: five buttons. The grid's selection gives the range a new bisect starts with.

use egui::Context;
use gitext_git::{BisectMark, ObjectId};
use gitext_i18n::tr;
use gitext_ui::Icon;
use gitext_ui::theme::metrics;

use super::{Asked, Work};
use crate::dialogs;
use crate::repo::RepoView;

const WIDTH: f32 = 260.0;

pub(crate) struct BisectDialog {
    /// The revisions selected in the grid, at least two of them ask for a range.
    selected: Vec<ObjectId>,
    /// "Mark selected revisions as start bisect range?"
    asking: bool,
}

impl BisectDialog {
    pub(crate) fn new(selected: Vec<ObjectId>) -> Self {
        Self {
            selected,
            asking: false,
        }
    }

    /// The oldest and the newest selected revision: the good and the bad end.
    fn range(&self, repo: &RepoView) -> Option<(ObjectId, ObjectId)> {
        // The revisions are in log order: newest first.
        let mut at: Vec<(usize, ObjectId)> = self
            .selected
            .iter()
            .filter_map(|&id| Some((repo.index_of(&id)?, id)))
            .collect();
        at.sort_by_key(|&(row, _)| row);
        let (newest, oldest) = (at.first()?.1, at.last()?.1);
        (newest != oldest).then_some((oldest, newest))
    }

    pub(super) fn show(&mut self, ctx: &Context, repo: &RepoView, asked: &mut Asked) {
        let bisecting = repo.bisect().is_some();
        let asking = self.asking;
        let mut work = None;
        let ((), close) = dialogs::dialog(ctx, "bisect_dialog", tr("Bisect"), WIDTH, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let width = ui.available_width();
            let button = |ui: &mut egui::Ui, text: &str, enabled: bool| {
                let size = egui::vec2(width, metrics::DIALOG_BUTTON_HEIGHT);
                ui.add_enabled(enabled, egui::Button::new(text).min_size(size))
                    .clicked()
            };
            if button(ui, tr("Start bisect"), !bisecting) {
                work = Some(None);
            }
            for (text, mark) in [
                (tr("Mark current revision bad"), BisectMark::Bad),
                (tr("Mark current revision good"), BisectMark::Good),
                (tr("Skip current revision"), BisectMark::Skip),
            ] {
                if button(ui, text, bisecting) {
                    work = Some(Some(Work::BisectMark {
                        mark,
                        revision: None,
                    }));
                }
            }
            if button(ui, tr("Stop bisect"), bisecting) {
                work = Some(Some(Work::BisectStop));
            }
        });
        match work {
            Some(Some(work)) => asked.work = Some(work),
            // Start.
            Some(None) if self.range(repo).is_some() => self.asking = true,
            Some(None) => {
                asked.work = Some(Work::BisectStart {
                    good: None,
                    bad: None,
                });
            }
            None => asked.close = close && !asking,
        }
        if asking {
            let answer = dialogs::choose(
                ctx,
                tr("Bisect"),
                tr("Mark selected revisions as start bisect range?"),
                Icon::Information,
                None,
                &[(tr("Yes"), true), (tr("No"), true)],
                0,
            );
            if let Some(answer) = answer {
                self.asking = false;
                let range = self.range(repo);
                asked.work = match (answer, range) {
                    (Some(0), Some((good, bad))) => Some(Work::BisectStart {
                        good: Some(good),
                        bad: Some(bad),
                    }),
                    (Some(1), _) => Some(Work::BisectStart {
                        good: None,
                        bad: None,
                    }),
                    // Closed: nothing happens.
                    _ => None,
                };
                ctx.request_repaint();
            }
        }
    }
}
