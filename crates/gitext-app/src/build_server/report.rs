//! The "Build Report" tab: what is known of the commit's build, and the way to its page. GE
//! shows the page itself; there is no browser to put in here.

use egui::{RichText, Ui};
use gitext_i18n::{tr, trf};
use gitext_ui::theme::{Palette, palette};
use gitext_ui::widgets;

use super::model::{BuildInfo, BuildStatus, format_duration};
use crate::web::open_page;

/// The colour of the text of a status, on a row of the list or elsewhere. `plain` is what text
/// has there.
pub(crate) fn status_color(
    p: &Palette,
    status: BuildStatus,
    highlighted: bool,
    plain: egui::Color32,
) -> egui::Color32 {
    if highlighted {
        return plain;
    }
    match status {
        BuildStatus::Success => p.build_success,
        BuildStatus::Failure => p.build_failure,
        BuildStatus::InProgress => p.build_running,
        BuildStatus::Unstable => p.build_unstable,
        BuildStatus::Stopped => p.text_muted,
        BuildStatus::Unknown => plain,
    }
}

pub(crate) fn show(ui: &mut Ui, build: &BuildInfo) {
    let p = palette();
    let area = egui::ScrollArea::both()
        .id_salt("build_report")
        .auto_shrink([false, false]);
    widgets::scroll_area(ui, area, |ui| {
        egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
            let status = format!("{} {}", build.status.symbol(), build.status.name());
            let color = status_color(p, build.status, false, p.text);
            ui.label(RichText::new(status).color(color));
            if !build.description.trim().is_empty() {
                ui.label(&build.description);
            }
            if let Some(tooltip) = &build.tooltip {
                ui.label(tooltip);
            }
            if build.start > 0 {
                ui.label(trf(
                    "Started: {0}",
                    &[&crate::fmt::full_date(build.start.div_euclid(1000))],
                ));
            }
            let duration = format_duration(build.duration);
            if !duration.is_empty() {
                ui.label(trf("Duration: {0}", &[&duration]));
            }
            if !build.id.is_empty() {
                ui.label(trf("Build: {0}", &[&build.id]));
            }
            ui.add_space(8.0);
            if let Some(url) = &build.url
                && ui.link(tr("Open report")).on_hover_text(url).clicked()
            {
                open_page(ui.ctx(), url);
            }
            if let Some(url) = &build.pull_request_url
                && ui
                    .link(tr("Open pull request page"))
                    .on_hover_text(url)
                    .clicked()
            {
                open_page(ui.ctx(), url);
            }
        });
    });
}
