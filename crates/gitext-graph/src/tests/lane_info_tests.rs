//! Port of `LaneInfoProviderTests.cs` (this includes the `BranchFinder` merge message parsing).

use std::collections::HashMap;

use crate::{
    GraphConfig, LaneInfoTexts, LaneNode, RefDetails, RevIdx, RevisionDetails, RevisionGraph,
    get_lane_info,
};

/// Triples of merge subject, merged branch and destination branch ("into") for testing the merge
/// message regex.
fn merge_subjects_with_decoding() -> Vec<(String, String, String)> {
    let by_pr = LaneInfoTexts::default()
        .by_pull_request
        .replace("{0}", "#1234");
    let t = |s: &str, with: &str, into: &str| (s.to_owned(), with.to_owned(), into.to_owned());
    vec![
        t("Merge Branch xxx", "xxx", "master"),  // case-insignificance
        t("merge branch xxx", "xxx", "master"),  // imperative
        t("merged branch xxx", "xxx", "master"), // past tense
        t(
            "merge pull request #1234 from xxx",
            &format!("xxx{by_pr}"),
            "master",
        ), // pull request
        t("merge tag yyy of remote/branch", "yyy", "master"), // tag with (ignored) remote branch
        t("merge tag yyy", "yyy", "master"),     // tag without ''
        t("merge tag 'yyy'", "yyy", "master"),   // tag in ''
        t("merge branch 'xxx'", "xxx", "master"), // branch in ''
        t("merge remote tracking branch xxx", "xxx", "master"), // any text before branch
        t("merge the branch xxx", "xxx", "master"), // any text before branch
        t("merge branch xxx into zzz", "xxx", "zzz"), // into
        t("Merged branch xxx.", "xxx", "master"), // sentence
        t("Merged branch xx.x.", "xx.x", "master"), // sentence with dot in branch
        t("Merged branch xxx into zzz.", "xxx", "zzz"), // sentence with into
        t("Merged branch xxx into zz.z.", "xxx", "zz.z"), // sentence with dot in into
        t("Merged tag yyy.", "yyy", "master"),   // sentence with tag
        t("Merged tag yy.y.", "yy.y", "master"), // sentence with dot in tag
        t("Merged tag yyy of remote/branch.", "yyy", "master"), // sentence with tag and remote
        t("Merged tag yyy of remote/branc.h.", "yyy", "master"), // sentence with tag and dot in remote
        t("Merged tag yyy of remote/branch into zzz.", "yyy", "zzz"), // sentence with tag, remote and into
        t("Merged tag yyy of remote/branch into zz.z.", "yyy", "zz.z"), // ... and dot in into
    ]
}

const ARTIFICIAL: u32 = 1;
const REAL: u32 = 2;
const MERGE: u32 = 3;
const UNDETECTED_MERGE: u32 = 4;
const INNER: u32 = 5;

struct Fixture {
    graph: RevisionGraph<u32>,
    details: HashMap<u32, RevisionDetails>,
    nodes: HashMap<u32, RevIdx>,
    texts: LaneInfoTexts,
}

fn details(guid: &str, subject: &str, body: Option<&str>, multi_line: bool) -> RevisionDetails {
    RevisionDetails {
        guid: guid.to_owned(),
        subject: subject.to_owned(),
        body: body.map(str::to_owned),
        has_multi_line_message: multi_line,
        ..RevisionDetails::default()
    }
}

fn setup() -> Fixture {
    let mut graph = RevisionGraph::<u32>::new(GraphConfig::default());
    let mut nodes = HashMap::new();
    for (id, score) in [
        (ARTIFICIAL, 0),
        (REAL, 1),
        (MERGE, 0),
        (UNDETECTED_MERGE, 0),
        (INNER, 0),
    ] {
        nodes.insert(id, graph.test_new_node(id, score));
    }

    let mut d = HashMap::new();
    d.insert(
        ARTIFICIAL,
        RevisionDetails {
            is_artificial: true,
            ..details(
                "1111111111111111111111111111111111111111",
                "",
                Some("WIP: fixing bugs"),
                false,
            )
        },
    );
    d.insert(
        REAL,
        details(
            "a48da1aba59a65b2a7f0df7e3512817caf16819f",
            "fix: bugs",
            Some("fix: bugs\r\n\r\nall bugs fixed"),
            false,
        ),
    );
    d.insert(
        MERGE,
        details(
            "b48da1aba59a65b2a7f0df7e3512817caf16819f",
            "merge remote tracking branch upstream/branch",
            Some("merge commit's subject here will not be parsed\r\n\r\nmerge commit's body might list details and/or conflicts..."),
            true,
        ),
    );
    d.insert(
        UNDETECTED_MERGE,
        details(
            "c48da1aba59a65b2a7f0df7e3512817caf16819f",
            "special merge",
            Some("merge commit's subject here will not be parsed\r\n\r\nmerge commit's body might list details and/or conflicts..."),
            true,
        ),
    );
    d.insert(
        INNER,
        details(
            "d48da1aba59a65b2a7f0df7e3512817caf16819f",
            "fix: further bugs",
            Some("fix: further bugs"),
            false,
        ),
    );
    Fixture {
        graph,
        details: d,
        nodes,
        texts: LaneInfoTexts::default(),
    }
}

impl Fixture {
    fn node(&self, id: u32) -> RevIdx {
        self.nodes[&id]
    }

    /// `X.GetTestAccessor().AddParent(parent)`
    fn add_parent(&mut self, child: u32, parent: u32) {
        let (c, p) = (self.node(child), self.node(parent));
        self.graph.test_add_parent_ensuring_score(c, p);
    }

    fn lane_info(&self, node: LaneNode) -> String {
        // The summary builder of the tests returns its argument.
        get_lane_info(
            &self.graph,
            node,
            &self.details,
            &|body| body.to_owned(),
            &self.texts,
        )
    }

    fn at(&self, id: u32, is_at_node: bool, child: Option<u32>) -> LaneNode {
        LaneNode {
            revision: Some(self.node(id)),
            is_at_node,
            single_child: child.map(|c| self.node(c)),
        }
    }

    /// C# `GetLaneInfo_should_display`.
    #[track_caller]
    #[allow(clippy::too_many_arguments)]
    fn should_display(
        &self,
        node: LaneNode,
        shown: u32,
        branch: Option<&str>,
        merged_with: Option<&str>,
        prefix: &str,
        suffix: &str,
        child: Option<u32>,
    ) {
        let mut expected = String::new();
        if let Some(c) = child {
            let c = &self.details[&c];
            expected += &format!("{}: {}\n|\n", &c.guid[..8], c.subject);
        }
        let n = &self.details[&shown];
        let body = n.effective_body().unwrap_or("");
        let merged =
            merged_with.map_or(String::new(), |m| self.texts.merged_with.replace("{0}", m));
        match branch {
            None => expected += &format!("{prefix}{}\n\n{body}{suffix}", n.guid),
            Some(b) => {
                expected += &format!(
                    "{prefix}{}\n\n{}: {b}{merged}\n{body}{suffix}",
                    n.guid, self.texts.branch
                );
            }
        }
        assert_eq!(self.lane_info(node), expected);
    }

    fn display(&self, node: LaneNode, shown: u32, branch: Option<&str>, merged_with: Option<&str>) {
        self.should_display(node, shown, branch, merged_with, "", "", None);
    }
}

fn gitref(name: &str, is_head: bool, is_remote: bool, is_stash: bool) -> RefDetails {
    RefDetails {
        name: name.to_owned(),
        is_head,
        is_remote,
        is_stash,
    }
}

#[test]
fn get_lane_info_should_return_empty_if_node_null() {
    let f = setup();
    assert_eq!(f.lane_info(LaneNode::NOT_FOUND), "");
}

#[test]
fn get_lane_info_should_return_no_info_if_node_revision_null() {
    let mut f = setup();
    f.details.remove(&REAL);
    let node = f.at(REAL, false, None);
    assert_eq!(f.lane_info(node), f.texts.no_info);
}

#[test]
fn get_lane_info_for_non_artificial_commit_should_contain_guid_and_mark_if_at_node() {
    let f = setup();
    f.should_display(f.at(REAL, true, None), REAL, None, None, "* ", "", None);
}

#[test]
fn get_lane_info_for_non_artificial_commit_should_contain_guid_and_no_mark_if_not_at_node() {
    let f = setup();
    f.display(f.at(REAL, false, None), REAL, None, None);
}

#[test]
fn get_lane_info_for_artificial_commit_should_not_add_guid_and_mark_if_at_node() {
    let f = setup();
    assert_eq!(
        f.lane_info(f.at(ARTIFICIAL, true, None)),
        "WIP: fixing bugs"
    );
}

#[test]
fn get_lane_info_for_artificial_commit_should_not_add_guid_and_mark_if_not_at_node() {
    let f = setup();
    assert_eq!(
        f.lane_info(f.at(ARTIFICIAL, false, None)),
        "WIP: fixing bugs"
    );
}

#[test]
fn get_lane_info_should_display_the_subject_if_singleline_body_null() {
    let mut f = setup();
    let real = f.details.get_mut(&REAL).unwrap();
    real.body = None;
    real.has_multi_line_message = false;
    f.display(f.at(REAL, false, None), REAL, None, None);
}

#[test]
fn get_lane_info_should_display_the_subject_and_hint_if_multiline_body_null() {
    let mut f = setup();
    let real = f.details.get_mut(&REAL).unwrap();
    real.body = None;
    real.has_multi_line_message = true;
    let suffix = format!("{}{}", real.subject, f.texts.body_not_loaded);
    f.should_display(f.at(REAL, false, None), REAL, None, None, "", &suffix, None);
}

#[test]
fn get_lane_info_should_display_branch_and_source_from_merge_node() {
    let mut f = setup();
    for (subject, merged_with, into) in merge_subjects_with_decoding() {
        f.details.get_mut(&MERGE).unwrap().subject = subject.clone();
        f.should_display(
            f.at(MERGE, false, None),
            MERGE,
            Some(&into),
            Some(&merged_with),
            "",
            "",
            None,
        );
    }
}

#[test]
fn get_lane_info_should_display_only_the_branch_from_next_merge_node() {
    let mut f = setup();
    f.add_parent(MERGE, REAL);
    for (subject, _merged_with, into) in merge_subjects_with_decoding() {
        f.details.get_mut(&MERGE).unwrap().subject = subject;
        f.display(f.at(REAL, false, None), REAL, Some(&into), None);
    }
}

#[test]
fn get_lane_info_should_display_only_the_branch_from_detected_merge_node_in_a_tree() {
    // Synthetic test tree which does not need the right junction of merges.
    //
    // merge
    // |     \
    // inner  (omitted)
    // |
    // undetected merge
    // |               \
    // real             (omitted)
    let mut f = setup();
    f.add_parent(MERGE, INNER);
    f.add_parent(INNER, UNDETECTED_MERGE);
    f.add_parent(UNDETECTED_MERGE, REAL);

    let (subject, _with, into) = merge_subjects_with_decoding().remove(0);
    f.details.get_mut(&MERGE).unwrap().subject = subject;
    f.display(f.at(REAL, false, None), REAL, Some(&into), None);
}

#[test]
fn get_lane_info_should_display_only_the_branch_from_inner_node_in_a_tree() {
    // Synthetic test tree which does not need the right junction of merges.
    //
    // merge
    // |    \
    // inner (omitted)
    // |
    // real
    let mut f = setup();
    f.add_parent(MERGE, INNER);
    f.add_parent(INNER, REAL);
    f.details.get_mut(&REAL).unwrap().refs =
        vec![gitref("tag_shall_be_ignored", false, false, false)];

    for git_ref in [
        gitref("local_branch", true, false, false),
        gitref("remote_branch", false, true, false),
        gitref("@0", false, false, true),
    ] {
        let name = git_ref.name.clone();
        f.details.get_mut(&INNER).unwrap().refs = vec![git_ref];
        f.display(f.at(REAL, false, None), REAL, Some(&name), None);
    }
}

fn prefer_the_branch_from_merge_to_a_git_ref(f: &mut Fixture) {
    let (subject, _with, into) = merge_subjects_with_decoding().remove(0);
    f.details.get_mut(&MERGE).unwrap().subject = subject;
    f.details.get_mut(&MERGE).unwrap().refs = vec![gitref("local_branch", true, false, false)];
    f.display(f.at(REAL, false, None), REAL, Some(&into), None);
}

#[test]
fn get_lane_info_should_prefer_the_branch_from_merge_to_a_git_ref_at_junction_node() {
    // merge
    // |    \
    // real  (omitted)
    let mut f = setup();
    f.add_parent(MERGE, REAL);
    prefer_the_branch_from_merge_to_a_git_ref(&mut f);
}

#[test]
fn get_lane_info_should_prefer_the_branch_from_merge_to_a_git_ref_at_inner_node() {
    // artificial
    // |
    // merge
    // |    \
    // real  (omitted or maybe even missing)
    let mut f = setup();
    f.add_parent(ARTIFICIAL, MERGE);
    f.add_parent(MERGE, REAL);
    prefer_the_branch_from_merge_to_a_git_ref(&mut f);
}

#[test]
fn get_lane_info_should_display_the_merged_branch() {
    // merge
    // |    \
    // inner real
    let mut f = setup();
    f.add_parent(MERGE, INNER);
    f.add_parent(MERGE, REAL);
    let (subject, merged_with, _into) = merge_subjects_with_decoding().remove(0);
    f.details.get_mut(&MERGE).unwrap().subject = subject;
    f.display(f.at(REAL, false, None), REAL, Some(&merged_with), None);
}

#[test]
fn get_lane_info_should_not_display_a_branch_if_none_to_detect() {
    // artificial
    // |
    // undetected merge
    // |   \
    // |    inner
    // |   /
    // real
    let mut f = setup();
    f.add_parent(ARTIFICIAL, UNDETECTED_MERGE);
    f.add_parent(UNDETECTED_MERGE, REAL);
    f.add_parent(UNDETECTED_MERGE, INNER);
    f.add_parent(INNER, REAL);
    f.display(f.at(REAL, false, None), REAL, None, None);
}

#[test]
fn get_lane_info_should_not_display_a_branch_if_none_at_first_children() {
    // Synthetic test tree which does not need the right junction of merges.
    //
    // artificial
    // |  merge
    // |  |     \
    // |  inner  (omitted)
    // | /
    // undetected merge
    // |               \
    // real             (omitted)
    let mut f = setup();
    f.add_parent(ARTIFICIAL, UNDETECTED_MERGE);
    f.add_parent(UNDETECTED_MERGE, REAL);
    f.add_parent(MERGE, INNER);
    f.add_parent(INNER, UNDETECTED_MERGE);

    let (subject, _with, _into) = merge_subjects_with_decoding().remove(0);
    f.details.get_mut(&MERGE).unwrap().subject = subject;
    f.display(f.at(REAL, false, None), REAL, None, None);
}

#[test]
fn get_lane_info_should_display_child_info() {
    // inner (child)
    // |
    // real (parent)
    let mut f = setup();
    let (inner, real) = (f.node(INNER), f.node(REAL));
    f.graph.test_add_parent(inner, real);
    f.details.get_mut(&REAL).unwrap().refs =
        vec![gitref("tag_shall_be_ignored", false, false, false)];

    for git_ref in [
        gitref("local_branch", true, false, false),
        gitref("remote_branch", false, true, false),
        gitref("@0", false, false, true),
    ] {
        let name = git_ref.name.clone();
        f.details.get_mut(&INNER).unwrap().refs = vec![git_ref];
        f.should_display(
            f.at(REAL, false, Some(INNER)),
            REAL,
            Some(&name),
            None,
            "",
            "",
            Some(INNER),
        );
    }
}
