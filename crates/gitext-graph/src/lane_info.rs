//! Lane tooltip text (C# `LaneInfoProvider` and `BranchFinder`).
//!
//! The graph does not hold commit messages. The caller supplies them through
//! [`RevisionDetailsSource`] (usually a lookup in the revision store the grid already has).

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::OnceLock;

use regex::Regex;

use crate::graph::RevisionGraph;
use crate::locator::LaneNode;
use crate::model::RevIdx;

/// A ref pointing at a revision (the parts `BranchFinder` looks at).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RefDetails {
    /// Short name shown to the user (e.g. `main`, `origin/main`, `stash@{0}`).
    pub name: String,
    /// A local branch.
    pub is_head: bool,
    /// A remote tracking branch.
    pub is_remote: bool,
    /// A stash.
    pub is_stash: bool,
}

/// What the tooltip needs to know about a revision (the used parts of C# `GitRevision`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevisionDetails {
    /// The full 40 character id (C# `Guid`).
    pub guid: String,
    /// First line of the message.
    pub subject: String,
    /// The full message if loaded. If `None` and the message is not multi line, the subject
    /// is the body (C# `GitRevision.Body` getter), see [`RevisionDetails::effective_body`].
    pub body: Option<String>,
    /// The working tree / index pseudo revisions.
    pub is_artificial: bool,
    /// The message has more than a subject; used to hint that the body is not loaded.
    pub has_multi_line_message: bool,
    /// Refs of the revision.
    pub refs: Vec<RefDetails>,
}

impl RevisionDetails {
    /// C# `GitRevision.Body`: the stored body, or the subject if there is no body and the message
    /// is a single line, else `None` (older commits do not keep the body of multi line messages).
    pub fn effective_body(&self) -> Option<&str> {
        match &self.body {
            Some(b) => Some(b),
            None if !self.has_multi_line_message => Some(&self.subject),
            None => None,
        }
    }
}

/// Looks up [`RevisionDetails`] by id.
pub trait RevisionDetailsSource<Id> {
    /// The details of `id`, `None` if the revision is not loaded (yet).
    fn details(&self, id: &Id) -> Option<&RevisionDetails>;
}

impl<Id: Eq + Hash> RevisionDetailsSource<Id> for HashMap<Id, RevisionDetails> {
    fn details(&self, id: &Id) -> Option<&RevisionDetails> {
        self.get(id)
    }
}

/// The (translatable) texts of the tooltip. The defaults are the English GitExtensions texts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneInfoTexts {
    /// Shown if the revision's details are not loaded.
    pub no_info: String,
    /// Appended to the branch; `{0}` is the merged branch.
    pub merged_with: String,
    /// Appended to the merged branch for pull requests; `{0}` is the pull request.
    pub by_pull_request: String,
    /// Label before the branch name.
    pub branch: String,
    /// Appended when only the subject of a multi line message is known.
    pub body_not_loaded: String,
}

impl Default for LaneInfoTexts {
    fn default() -> Self {
        LaneInfoTexts {
            no_info: "Sorry, this commit seems to be not loaded.".into(),
            merged_with: " (merged with {0})".into(),
            by_pull_request: " by pull request {0}".into(),
            branch: "Branch".into(),
            body_not_loaded: "\n\nFull message text is not present in older commits.\nSelect this commit to populate the full message.".into(),
        }
    }
}

/// C# `BranchFinder`: the branch a revision was committed to and what was merged into it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchFinder {
    /// The branch (from a merge message or a local/remote/stash ref).
    pub committed_to: Option<String>,
    /// The merged branch if the revision's own message is a merge message; empty if it is not.
    pub merged_with: Option<String>,
}

fn merge_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)^merged? (?:pull request (?P<pr>.*) from )?(?:.*branch |tag )?'?(?P<with>[^ ']*[^ '.])'?(?: of [^ ]*[^ .])?(?: into (?P<into>.*[^.]))?\.?$",
        )
        .expect("the merge regex is valid")
    })
}

/// C# `BranchFinder.ParseMergeMessage`: `(into, with)`.
fn parse_merge_message(
    subject: &str,
    append_pull_request: bool,
    texts: &LaneInfoTexts,
) -> (Option<String>, Option<String>) {
    let Some(m) = merge_regex().captures(subject) else {
        return (None, None);
    };
    let into = m
        .name("into")
        .map_or_else(|| "master".to_owned(), |g| g.as_str().to_owned());
    let mut with = m
        .name("with")
        .map_or_else(|| "?".to_owned(), |g| g.as_str().to_owned());
    if append_pull_request && let Some(pr) = m.name("pr") {
        with.push_str(&texts.by_pull_request.replace("{0}", pr.as_str()));
    }
    (Some(into), Some(with))
}

impl BranchFinder {
    /// Searches from `node` up through its children (C# `new BranchFinder(node)`).
    pub fn new<Id: Copy + Eq + Hash>(
        graph: &RevisionGraph<Id>,
        node: RevIdx,
        details: &dyn RevisionDetailsSource<Id>,
        texts: &LaneInfoTexts,
    ) -> BranchFinder {
        let mut finder = BranchFinder::default();
        let mut node = node;
        let mut parent: Option<RevIdx> = None;
        while let Some(d) = details.details(graph.id(node)) {
            if finder.check_for_merge(graph, node, parent, d, texts) || finder.find_branch(d) {
                break;
            }
            // Try the first child and its children.
            let Some(&first_child) = graph.children_of(node).first() else {
                break;
            };
            parent = Some(node);
            node = first_child;
        }
        finder
    }

    fn find_branch(&mut self, d: &RevisionDetails) -> bool {
        for r in &d.refs {
            if r.is_head || r.is_remote || r.is_stash {
                self.committed_to = Some(r.name.clone());
                return true;
            }
        }
        false
    }

    /// Checks whether the commit message is a merge message and then sets `committed_to` and
    /// `merged_with`. `merged_with` is set on the first call (the current node), to the empty
    /// string if it is no merge.
    fn check_for_merge<Id: Copy + Eq + Hash>(
        &mut self,
        graph: &RevisionGraph<Id>,
        node: RevIdx,
        parent: Option<RevIdx>,
        d: &RevisionDetails,
        texts: &LaneInfoTexts,
    ) -> bool {
        let is_the_first_branch =
            parent.is_none() || graph.parents_of(node).first().copied() == parent;
        let (merged_into, merged_with) =
            parse_merge_message(&d.subject, is_the_first_branch, texts);
        if let Some(into) = merged_into {
            self.committed_to = if is_the_first_branch {
                Some(into)
            } else {
                merged_with.clone()
            };
        }
        if self.merged_with.is_none() {
            self.merged_with = Some(merged_with.unwrap_or_default());
        }
        self.committed_to.is_some()
    }
}

/// C# `LaneInfoProvider.GetLaneInfo`: the tooltip text for the lane `node` was found for (see
/// [`crate::LaneNodeLocator`]). Empty if no node was found.
///
/// `build_summary` turns a message body into the shown summary (C# `IGitRevisionSummaryBuilder`).
pub fn get_lane_info<Id: Copy + Eq + Hash>(
    graph: &RevisionGraph<Id>,
    node: LaneNode,
    details: &dyn RevisionDetailsSource<Id>,
    build_summary: &dyn Fn(&str) -> String,
    texts: &LaneInfoTexts,
) -> String {
    let Some(revision) = node.revision else {
        return String::new();
    };
    let Some(d) = details.details(graph.id(revision)) else {
        return texts.no_info.clone();
    };

    let mut out = String::new();
    if let Some(child) = node.single_child {
        let child_details = details.details(graph.id(child));
        let short: String = child_details
            .map(|c| c.guid.chars().take(8).collect())
            .unwrap_or_default();
        out.push_str(&short);
        out.push_str(": ");
        out.push_str(child_details.map_or("", |c| c.subject.as_str()));
        out.push_str("\n|\n");
    }

    if !d.is_artificial {
        if node.is_at_node {
            out.push_str("* ");
        }
        out.push_str(&d.guid);
        out.push('\n');

        let branch = BranchFinder::new(graph, revision, details, texts);
        if let Some(committed_to) = branch
            .committed_to
            .as_deref()
            .filter(|b| !b.trim().is_empty())
        {
            out.push_str(&format!("\n{}: {}", texts.branch, committed_to));
            if let Some(with) = branch
                .merged_with
                .as_deref()
                .filter(|w| !w.trim().is_empty())
            {
                out.push_str(&texts.merged_with.replace("{0}", with));
            }
        }
        out.push('\n');
    }

    if let Some(body) = d.effective_body() {
        out.push_str(&build_summary(body));
    } else {
        out.push_str(&d.subject);
        if d.has_multi_line_message {
            out.push_str(&texts.body_not_loaded);
        }
    }
    out
}

impl<Id: Copy + Eq + Hash> RevisionGraph<Id> {
    /// The tooltip text for lane `lane` in `row` (C# `LaneInfoProvider.GetLaneInfo(row, lane)`):
    /// locates the node, then formats it with [`get_lane_info`].
    pub fn lane_info_text(
        &mut self,
        row: usize,
        lane: i32,
        details: &dyn RevisionDetailsSource<Id>,
        build_summary: &dyn Fn(&str) -> String,
        texts: &LaneInfoTexts,
    ) -> String {
        let node = crate::locator::LaneNodeLocator::new(self).find_prev_node(row as i32, lane);
        get_lane_info(self, node, details, build_summary, texts)
    }
}
