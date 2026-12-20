//! Tests ported from the C# `GitUI.Tests/UserControls/RevisionGrid/Graph` unit tests, plus a few
//! Rust specific ones. Each Rust test is named after the C# test it comes from.

mod extra_tests;
mod graph_tests;
mod hover_tests;
mod lane_info_tests;
mod locator_tests;
mod row_tests;

use crate::{GraphConfig, RevisionGraph};

/// Configuration of the C# tests: `MergeGraphLanesHavingCommonParent` and
/// `StraightenGraphDiagonals` as set by the test, everything else default.
pub(super) fn config(merge: bool, straighten_diagonals: bool) -> GraphConfig {
    GraphConfig {
        merge_graph_lanes_having_common_parent: merge,
        straighten_graph_diagonals: straighten_diagonals,
        ..GraphConfig::default()
    }
}

/// Reads an expected layout (C# `*.verified.txt`).
macro_rules! snapshot {
    ($name:expr) => {
        include_str!(concat!("../../testdata/", $name, ".txt"))
    };
}
pub(super) use snapshot;

/// A history described like in the C# tests: `{id}:{parent1},{parent2}` specs, oldest first.
pub(super) struct Spec {
    /// Display name of each revision, by id.
    pub names: Vec<String>,
    /// `(id, parents)` oldest first.
    pub commits: Vec<(u32, Vec<u32>)>,
}

impl Spec {
    /// C# `CreateGraph` parsing: ids are the positions in the spec list.
    pub fn parse(commit_specs: &str) -> Spec {
        let mut names: Vec<String> = Vec::new();
        let mut commits = Vec::new();
        for spec in commit_specs.split_whitespace() {
            let mut parts = spec.split(':');
            let name = parts.next().unwrap();
            let id = names.len() as u32;
            let parents = parts
                .next()
                .map(|p| {
                    p.split(',')
                        .map(|pn| {
                            names.iter().position(|n| n == pn).expect("parent defined") as u32
                        })
                        .collect()
                })
                .unwrap_or_default();
            names.push(name.to_owned());
            commits.push((id, parents));
        }
        Spec { names, commits }
    }

    /// C# `CreateGraph`: adds newest first, completes loading and caches all rows.
    pub fn graph(&self, config: GraphConfig) -> RevisionGraph<u32> {
        let mut graph = RevisionGraph::new(config);
        for (id, parents) in self.commits.iter().rev() {
            graph.add(*id, parents, false);
        }
        graph.loading_completed();
        let last = graph.count() - 1;
        graph.cache_to(last, last);
        graph
    }

    /// C# `CreateGraphTopDown`: the specs are listed newest first.
    pub fn parse_top_down(commit_specs: &str) -> Spec {
        let reversed: Vec<&str> = commit_specs.split_whitespace().rev().collect();
        Spec::parse(&reversed.join(" "))
    }
}

type Action = Box<dyn FnOnce(&mut Vec<char>)>;

/// C# `AsciiGraphFor`: an ascii art of the layout.
pub(super) fn ascii_graph(graph: &mut RevisionGraph<u32>, names: &[String]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut row_index = 0;
    loop {
        let row = graph.row_info(row_index).expect("row is cached");
        let mut line = vec![' '; row.lane_count as usize * 2 + 1];

        // Show '|' in lanes passing through.
        for segment in &row.segments {
            line[segment.lane.index as usize * 2] = '|';
        }

        // Show the name in the lane of the actual commit.
        let name = &names[*graph.id(row.revision) as usize];
        line[row.revision_lane as usize * 2] = if name.chars().count() == 1 {
            name.chars().next().unwrap()
        } else {
            '*'
        };
        out.push(trim_end(&line));

        let Some(next_row) = graph.row_info(row_index + 1) else {
            break;
        };

        // Create a line between commits.
        let width = row.lane_count.max(next_row.lane_count) as usize * 2 + 1;
        let mut line = vec![' '; width];

        // These drawing actions are done last, to appear on top.
        let mut actions: Vec<Action> = Vec::new();

        for segment in &row.segments {
            let from_pos = segment.lane.index * 2;
            let to_pos = next_row
                .segments
                .iter()
                .find(|s| s.id == segment.id)
                .map_or(-1, |s| s.lane.index)
                * 2;
            if to_pos == -2 {
                // Segment does not continue to the next commit.
                continue;
            }

            if to_pos == from_pos {
                actions.push(Box::new(move |l| l[from_pos as usize] = '|'));
            } else if to_pos == from_pos + 2 {
                // Segment shifts one lane to the right.
                actions.push(Box::new(move |l| {
                    let p = (from_pos + 1) as usize;
                    l[p] = if l[p] == '/' { 'X' } else { '\\' };
                }));
            } else if to_pos == from_pos - 2 {
                // Segment shifts one lane to the left.
                actions.push(Box::new(move |l| {
                    let p = (from_pos - 1) as usize;
                    l[p] = if l[p] == '\\' { 'X' } else { '/' };
                }));
            } else if to_pos > from_pos {
                // Segment shifts multiple lanes to the right.
                line[(from_pos + 1) as usize] = '`';
                line[to_pos as usize] = 'ˎ';
                for pos in (from_pos + 2)..to_pos {
                    line[pos as usize] = '-';
                }
            } else {
                // Segment shifts multiple lanes to the left.
                line[(from_pos - 1) as usize] = '´';
                line[to_pos as usize] = ',';
                for pos in (to_pos + 1)..(from_pos - 1) {
                    line[pos as usize] = '-';
                }
            }
        }
        for action in actions {
            action(&mut line);
        }
        out.push(trim_end(&line));
        row_index += 1;
    }
    out.join("\n")
}

fn trim_end(line: &[char]) -> String {
    let s: String = line.iter().collect();
    s.trim_end().to_owned()
}

/// Compares with the expected text of a `.verified.txt` (trailing newline ignored).
#[track_caller]
pub(super) fn assert_layout(actual: &str, expected: &str, what: &str) {
    assert_eq!(
        actual,
        expected.trim_end_matches('\n'),
        "layout of {what} differs from the C# verified snapshot"
    );
}
