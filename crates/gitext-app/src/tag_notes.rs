//! The messages of the annotated tags of the selected commit, which GE's commit info shows below
//! the commit message (`CommitInfo.LoadAnnotatedTagInfoAsync`).

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};

use gitext_git::{GitRunner, ObjectId, RefKind, RefsSnapshot, tag_details};

/// A tag's name and message.
pub(crate) type TagNote = (String, String);

/// The messages of the annotated tags at one commit, read in the background.
#[derive(Default)]
pub(crate) struct TagNotes {
    /// The tags asked for: name and tag object, so a tag that moved is read again.
    key: Vec<(String, ObjectId)>,
    notes: Vec<TagNote>,
    rx: Option<Receiver<Vec<TagNote>>>,
}

impl TagNotes {
    /// The messages, in the order of the tag names; empty while they are read.
    pub(crate) fn notes(&self) -> &[TagNote] {
        &self.notes
    }

    /// Run every frame: read the messages if the annotated tags at `selected` changed, and take
    /// over a finished read. Returns whether something arrived.
    pub(crate) fn sync(
        &mut self,
        runner: &GitRunner,
        refs: Option<&RefsSnapshot>,
        selected: Option<ObjectId>,
        wake: &Arc<dyn Fn() + Send + Sync>,
    ) -> bool {
        // While the refs are read again the old messages stay.
        let Some(refs) = refs else { return false };
        let mut key: Vec<(String, ObjectId)> = selected
            .map(|id| refs.refs_at(&id))
            .unwrap_or_default()
            .iter()
            .filter(|r| r.kind == RefKind::Tag)
            .filter_map(|r| Some((r.short_name().to_owned(), r.tag_object?)))
            .collect();
        key.sort();
        if key != self.key {
            self.notes.clear();
            self.rx = None;
            self.key = key;
            if !self.key.is_empty() {
                let (tx, rx) = mpsc::channel();
                let names: Vec<String> = self.key.iter().map(|(name, _)| name.clone()).collect();
                let (runner, wake) = (runner.clone(), Arc::clone(wake));
                let spawned = std::thread::Builder::new()
                    .name("git-tag-notes".into())
                    .spawn(move || {
                        let notes = names
                            .iter()
                            .filter_map(|name| {
                                let note = tag_details(&runner, name).ok()?.annotation?;
                                Some((name.clone(), note.message))
                            })
                            .collect();
                        let _ = tx.send(notes);
                        wake();
                    });
                self.rx = spawned.is_ok().then_some(rx);
            }
        }
        let Some(notes) = self.rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return false;
        };
        self.rx = None;
        self.notes = notes;
        true
    }
}
