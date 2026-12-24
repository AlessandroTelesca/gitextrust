//! What the patch dialogs remember (`patches.txt`).

use crate::config::{Line, Prefs};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PatchPrefs {
    /// `ApplyPatchIgnoreWhitespace`.
    pub(crate) ignore_whitespace: bool,
    /// `ApplyPatchSignOff`.
    pub(crate) sign_off: bool,
    /// `LastFormatPatchDir`.
    pub(crate) format_dir: String,
}

impl Prefs for PatchPrefs {
    const FILE: &'static str = "patches.txt";

    fn parse(text: &str) -> Self {
        let mut prefs = Self::default();
        for line in text.lines() {
            match line.split_once('=') {
                Some(("ignore_whitespace", value)) => prefs.ignore_whitespace = value == "yes",
                Some(("sign_off", value)) => prefs.sign_off = value == "yes",
                Some(("format_dir", value)) => value.clone_into(&mut prefs.format_dir),
                _ => {}
            }
        }
        prefs
    }

    fn lines(&self) -> Vec<Line> {
        let yes_no = |on: bool| vec![if on { "yes" } else { "no" }.to_owned()];
        vec![
            ("ignore_whitespace", yes_no(self.ignore_whitespace)),
            ("sign_off", yes_no(self.sign_off)),
            ("format_dir", vec![self.format_dir.clone()]),
        ]
    }
}
