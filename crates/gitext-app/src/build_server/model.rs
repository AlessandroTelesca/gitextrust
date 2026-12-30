//! A build of a commit, as every build server's answers are turned into (GE's `BuildInfo`).

use gitext_i18n::tr;
use std::collections::HashMap;
use std::sync::Arc;

use gitext_git::ObjectId;

/// GE's `BuildStatus`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BuildStatus {
    #[default]
    Unknown,
    InProgress,
    Success,
    Failure,
    Unstable,
    Stopped,
}

impl BuildStatus {
    /// GE's `BuildInfo.StatusSymbol`, without the emoji variation selectors.
    pub(crate) fn symbol(self) -> &'static str {
        match self {
            Self::Success => "✔",
            Self::Failure => "❌",
            Self::InProgress => "▶",
            Self::Stopped => "⏹",
            Self::Unstable => "❗",
            Self::Unknown => "❓",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Success => tr("Success"),
            Self::Failure => tr("Failure"),
            Self::InProgress => tr("In progress"),
            Self::Stopped => tr("Stopped"),
            Self::Unstable => tr("Unstable"),
            Self::Unknown => tr("Unknown"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BuildInfo {
    /// The server's name for the build.
    pub(crate) id: String,
    /// Milliseconds since the unix epoch; 0 if the server does not say.
    pub(crate) start: i64,
    /// Milliseconds.
    pub(crate) duration: Option<i64>,
    pub(crate) status: BuildStatus,
    pub(crate) description: String,
    /// What the tooltip says instead of the description.
    pub(crate) tooltip: Option<String>,
    /// The commits it built.
    pub(crate) commits: Vec<ObjectId>,
    /// Its page; only ever a web address.
    pub(crate) url: Option<String>,
    pub(crate) pull_request_url: Option<String>,
}

impl BuildInfo {
    /// What the tooltip of the column says.
    pub(crate) fn tooltip_text(&self) -> String {
        let mut text = match &self.tooltip {
            Some(text) => text.clone(),
            None if self.description.trim().is_empty() => self.status.name().to_owned(),
            None => self.description.clone(),
        };
        let duration = format_duration(self.duration);
        if !duration.is_empty() && !text.contains(&duration) {
            text.push_str(tr("\nDuration: "));
            text.push_str(&duration);
        }
        text
    }
}

/// GE's `BuildDurationFormatter`, `mm:ss`, with the hours in front when there are any.
pub(crate) fn format_duration(millis: Option<i64>) -> String {
    let Some(millis) = millis.filter(|&m| m >= 0) else {
        return String::new();
    };
    let seconds = millis / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// The newest build known of each commit.
#[derive(Clone, Debug, Default)]
pub(crate) struct Builds(HashMap<ObjectId, Arc<BuildInfo>>);

impl Builds {
    /// Take `build` for every commit of it that has none that started later (GE's
    /// `OnBuildInfoUpdate`). Returns whether anything changed.
    pub(crate) fn add(&mut self, build: BuildInfo) -> bool {
        let build = Arc::new(build);
        let mut changed = false;
        for &id in &build.commits {
            match self.0.get(&id) {
                Some(old) if build.start < old.start || **old == *build => {}
                _ => {
                    self.0.insert(id, Arc::clone(&build));
                    changed = true;
                }
            }
        }
        changed
    }

    pub(crate) fn get(&self, id: &ObjectId) -> Option<&Arc<BuildInfo>> {
        self.0.get(id)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
pub(crate) fn commit(hex: &str) -> ObjectId {
    ObjectId::from_hex(hex.as_bytes()).expect("a commit id")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(start: i64, status: BuildStatus) -> BuildInfo {
        BuildInfo {
            start,
            status,
            commits: vec![commit("ea6e12b9fbf6da0a558f62e1dc6eaf9d52c22f74")],
            ..Default::default()
        }
    }

    #[test]
    fn an_older_build_does_not_replace_a_newer_one() {
        let mut builds = Builds::default();
        assert!(builds.add(build(10, BuildStatus::InProgress)));
        assert!(!builds.add(build(5, BuildStatus::Failure)));
        assert!(builds.add(build(10, BuildStatus::Success)));
        assert!(!builds.add(build(10, BuildStatus::Success)));
        let id = commit("ea6e12b9fbf6da0a558f62e1dc6eaf9d52c22f74");
        assert_eq!(builds.get(&id).unwrap().status, BuildStatus::Success);
    }

    #[test]
    fn durations_are_minutes_and_seconds() {
        assert_eq!(format_duration(None), "");
        assert_eq!(format_duration(Some(612_026)), "10:12");
        assert_eq!(format_duration(Some(3_900_000)), "1:05:00");
    }

    #[test]
    fn every_symbol_has_a_glyph() {
        let ctx = egui::Context::default();
        gitext_ui::theme::apply(&ctx, gitext_ui::theme::Theme::Light);
        let mut missing = Vec::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::proportional(12.0);
            for status in [
                BuildStatus::Success,
                BuildStatus::Failure,
                BuildStatus::InProgress,
                BuildStatus::Stopped,
                BuildStatus::Unstable,
                BuildStatus::Unknown,
            ] {
                for c in status.symbol().chars().chain("⏸⏱".chars()) {
                    if !ui.fonts_mut(|f| f.has_glyph(&font, c)) {
                        missing.push(c);
                    }
                }
            }
        });
        output.textures_delta.clear();
        assert_eq!(missing, Vec::<char>::new());
    }
}
