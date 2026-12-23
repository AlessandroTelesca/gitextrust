//! What the merge, cherry-pick, revert, rebase and reset dialogs remember (`operations.txt`).

use crate::ConfigDir;

/// The last choices of the dialogs, under the names of GE's settings where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperationPrefs {
    /// `DontCommitMerge`.
    pub merge_no_commit: bool,
    /// `NoFastForwardMerge`.
    pub merge_no_ff: bool,
    /// `CommitAutomaticallyAfterCherryPick`.
    pub pick_commit: bool,
    /// `AddCommitReferenceToCherryPick`.
    pub pick_reference: bool,
    /// Whether a revert makes its commit.
    pub revert_commit: bool,
    /// "Checkout branch after reset".
    pub reset_checkout: bool,
    /// `RebaseAutostash`.
    pub rebase_autostash: bool,
    /// `DontConfirmRebase`, for "Selected commit" in the grid's menu.
    pub rebase_no_confirm: bool,
}

impl Default for OperationPrefs {
    fn default() -> Self {
        Self {
            merge_no_commit: false,
            merge_no_ff: false,
            pick_commit: true,
            pick_reference: false,
            revert_commit: true,
            reset_checkout: false,
            rebase_autostash: false,
            rebase_no_confirm: false,
        }
    }
}

impl OperationPrefs {
    const FILE: &'static str = "operations.txt";

    fn fields(&mut self) -> [(&'static str, &mut bool); 8] {
        [
            ("merge_no_commit", &mut self.merge_no_commit),
            ("merge_no_ff", &mut self.merge_no_ff),
            ("pick_commit", &mut self.pick_commit),
            ("pick_reference", &mut self.pick_reference),
            ("revert_commit", &mut self.revert_commit),
            ("reset_checkout", &mut self.reset_checkout),
            ("rebase_autostash", &mut self.rebase_autostash),
            ("rebase_no_confirm", &mut self.rebase_no_confirm),
        ]
    }

    /// Read the saved choices; anything absent or unknown keeps its default.
    pub fn load(dir: &ConfigDir) -> Self {
        let mut prefs = Self::default();
        let text = std::fs::read_to_string(dir.file(Self::FILE)).unwrap_or_default();
        for line in text.lines() {
            if let Some((key, value)) = line.trim().split_once('=')
                && let Some((_, field)) = prefs.fields().into_iter().find(|f| f.0 == key)
            {
                *field = value == "yes";
            }
        }
        prefs
    }

    /// Save the choices (errors are ignored).
    pub fn save(mut self, dir: &ConfigDir) {
        let text: String = self
            .fields()
            .into_iter()
            .map(|(key, value)| format!("{key}={}\n", if *value { "yes" } else { "no" }))
            .collect();
        let _ = dir.write(Self::FILE, &text);
    }
}
