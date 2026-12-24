//! The parents of a filtered commit list: for the graph, each listed commit is joined to its
//! nearest listed ancestors.
//!
//! git rewrites parents only where it simplifies the history (paths, `--simplify-by-decoration`);
//! commits hidden by author, message, date or `--no-merges` leave holes, which GE draws as lines
//! that lead nowhere. So a second `git log` with the same walk but without those filters tells
//! how the commits hang together. Its parents are the ones walked here.
//!
//! The list is streamed: a commit is handed on as soon as it is known which of its ancestors are
//! listed, that is once the filtered log has passed them in the order of the full walk.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::sync::Arc;

use crate::error::Result;
use crate::log::{LogOptions, Revision};
use crate::object_id::ObjectId;
use crate::runner::{CancelToken, GitRunner};

struct Node {
    /// Position in the order of the walk.
    at: u32,
    parents: Box<[ObjectId]>,
}

type Walked = HashMap<ObjectId, Node>;

/// `git log` over the walk of `options` without the filters that hide commits: with or without
/// the history simplification.
fn walk(
    runner: &GitRunner,
    options: &LogOptions,
    simplified: bool,
    token: &CancelToken,
) -> Result<Walked> {
    let filter = &options.filter;
    let mut args: Vec<OsString> = options.global_args(simplified);
    args.extend(["log", "--format=%H %P"].map(OsString::from));
    args.extend(options.sort_arg());
    filter.push_since(&mut args);
    if simplified {
        filter.push_simplification(&mut args);
    }
    options.push_walk(&mut args);
    if simplified {
        args.extend(filter.paths.iter().map(OsString::from));
    }
    let out = runner.run_ok_with(args, token.clone())?;
    let mut walked = Walked::new();
    for (at, line) in out.stdout.split(|&b| b == b'\n').enumerate() {
        let mut ids = line.split(|&b| b == b' ').filter_map(ObjectId::from_hex);
        if let Some(id) = ids.next() {
            let parents = ids.collect();
            walked.insert(
                id,
                Node {
                    at: at as u32,
                    parents,
                },
            );
        }
    }
    Ok(walked)
}

/// Fills [`Revision::parents`] and [`Revision::graph_parents`] of a filtered log.
pub(crate) struct Rewrite {
    /// The real parents, where git prints rewritten ones.
    real: Option<Arc<Walked>>,
    /// The order of the listed log and the parents to walk, where commits are hidden.
    walks: Option<(Arc<Walked>, Arc<Walked>)>,
    first_parent: bool,
    limit: Option<usize>,
    /// Commits read so far.
    listed: HashSet<ObjectId>,
    /// The position in the order up to which it is known what is listed.
    passed: u32,
    /// The nearest listed ancestors of hidden commits.
    known: HashMap<ObjectId, Box<[ObjectId]>>,
    /// Commits waiting for their ancestors, with the parents to start from.
    waiting: VecDeque<(Revision, Box<[ObjectId]>)>,
    /// The first of them can go on once this position is passed.
    blocked: Option<u32>,
    ready: VecDeque<Revision>,
    ended: bool,
}

impl Rewrite {
    /// `None` where git's parents are what the graph needs. `options` must be prepared.
    pub(crate) fn open(
        runner: &GitRunner,
        options: &LogOptions,
        token: &CancelToken,
    ) -> Result<Option<Rewrite>> {
        let filter = &options.filter;
        let (hides, simplifies) = (filter.hides_commits(), filter.simplifies());
        if !hides && !simplifies && !filter.first_parent {
            return Ok(None);
        }
        let plain = if simplifies || hides {
            Some(Arc::new(walk(runner, options, false, token)?))
        } else {
            None
        };
        let walks = match &plain {
            // git's own rewriting does not keep to the first parent.
            Some(plain) if hides || filter.first_parent => {
                let order = if simplifies {
                    Arc::new(walk(runner, options, true, token)?)
                } else {
                    Arc::clone(plain)
                };
                let edges = if filter.first_parent {
                    Arc::clone(plain)
                } else {
                    Arc::clone(&order)
                };
                Some((order, edges))
            }
            _ => None,
        };
        Ok(Some(Rewrite {
            real: plain.filter(|_| simplifies),
            walks,
            first_parent: filter.first_parent,
            limit: options.max_count,
            listed: HashSet::new(),
            passed: 0,
            known: HashMap::new(),
            waiting: VecDeque::new(),
            blocked: None,
            ready: VecDeque::new(),
            ended: false,
        }))
    }

    /// The parents the graph may follow.
    fn followed(first_parent: bool, parents: &[ObjectId]) -> &[ObjectId] {
        let n = if first_parent { 1 } else { parents.len() };
        &parents[..n.min(parents.len())]
    }

    /// The next commit of the log, with the parents git printed.
    pub(crate) fn push(&mut self, mut rev: Revision) {
        let printed = rev.parents.clone();
        if let Some(node) = self.real.as_ref().and_then(|real| real.get(&rev.id)) {
            rev.parents = node.parents.to_vec();
        }
        let Some((order, edges)) = &self.walks else {
            let graph = if self.first_parent {
                Self::followed(true, &rev.parents).to_vec()
            } else {
                printed
            };
            set_graph_parents(&mut rev, graph);
            self.ready.push_back(rev);
            return;
        };
        if let Some(node) = order.get(&rev.id) {
            self.passed = self.passed.max(node.at);
        }
        self.listed.insert(rev.id);
        let from = edges
            .get(&rev.id)
            .map_or(&rev.parents[..], |node| &node.parents);
        let from = Self::followed(self.first_parent, from).into();
        self.waiting.push_back((rev, from));
        self.advance();
    }

    /// The log is over.
    pub(crate) fn finish(&mut self) {
        self.ended = true;
        self.blocked = None;
        self.advance();
    }

    /// The next commit whose graph parents are known.
    pub(crate) fn pop(&mut self) -> Option<Revision> {
        self.ready.pop_front()
    }

    fn advance(&mut self) {
        if self.blocked.is_some_and(|at| at > self.passed) {
            return;
        }
        self.blocked = None;
        while let Some((_, from)) = self.waiting.front() {
            let from = from.clone();
            match self.resolve(&from) {
                Ok(graph) => {
                    let Some((mut rev, _)) = self.waiting.pop_front() else {
                        return;
                    };
                    set_graph_parents(&mut rev, graph);
                    self.ready.push_back(rev);
                }
                Err(at) => {
                    self.blocked = Some(at);
                    return;
                }
            }
        }
    }

    /// The nearest listed commits at or behind `from`; `Err` with the position to pass before
    /// that is known.
    fn resolve(&mut self, from: &[ObjectId]) -> std::result::Result<Vec<ObjectId>, u32> {
        let Some((order, edges)) = self.walks.clone() else {
            return Ok(from.to_vec());
        };
        let truncated = self.limit.is_some_and(|n| self.listed.len() >= n);
        // Depth first without recursion: a history can be a very long line.
        let mut todo: Vec<ObjectId> = from.to_vec();
        while let Some(&id) = todo.last() {
            if self.listed.contains(&id) || self.known.contains_key(&id) {
                todo.pop();
                continue;
            }
            if let Some(node) = order.get(&id).filter(|node| node.at > self.passed) {
                if !self.ended {
                    return Err(node.at);
                }
                if truncated {
                    // Beyond the limit: the line leads on, as in a list that is not filtered.
                    self.known.insert(id, Box::new([id]));
                    todo.pop();
                    continue;
                }
            }
            let parents = edges.get(&id).map_or(&[][..], |node| &node.parents);
            let parents = Self::followed(self.first_parent, parents);
            let before = todo.len();
            todo.extend(
                parents
                    .iter()
                    .rev()
                    .filter(|p| !self.listed.contains(p) && !self.known.contains_key(p)),
            );
            if todo.len() == before {
                let found = self.among(parents);
                self.known.insert(id, found.into());
                todo.pop();
            }
        }
        Ok(self.among(from))
    }

    /// The listed commits that `parents` stand for, each once, in order.
    fn among(&self, parents: &[ObjectId]) -> Vec<ObjectId> {
        let mut found = Vec::new();
        for parent in parents {
            let stand_for = if self.listed.contains(parent) {
                std::slice::from_ref(parent)
            } else {
                self.known.get(parent).map_or(&[][..], |k| k)
            };
            for &id in stand_for {
                if !found.contains(&id) {
                    found.push(id);
                }
            }
        }
        found
    }
}

fn set_graph_parents(rev: &mut Revision, graph: Vec<ObjectId>) {
    rev.rewritten_parents = (graph != rev.parents).then(|| graph.into());
}
