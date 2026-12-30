//! The submodules of the repository shown and of the projects above it: read in the background
//! when a repository is (re)loaded, for the toolbar's drop-down and the left panel.
//!
//! A repository without a `.gitmodules` here or above it starts no git for this.

use gitext_i18n::{tr, trf};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use gitext_git::{GitRunner, RepoInfo, SubmoduleNode, SubmoduleTree, submodule_tree};

/// What the left panel lists: the top project, folders and submodules.
#[derive(Debug, Default)]
pub(crate) struct PanelNode {
    /// The key segment, unique among its siblings.
    pub(crate) key: String,
    /// `name (branch)`, or the folder's path.
    pub(crate) label: String,
    /// The work tree of the project; `None` for a folder.
    pub(crate) work_tree: Option<PathBuf>,
    /// The project that is shown.
    pub(crate) current: bool,
    /// The superproject's work tree and the path in it (`None` for the top project).
    pub(crate) parent: Option<(PathBuf, PathBuf)>,
    pub(crate) children: Vec<PanelNode>,
}

/// The tree, and the same in the shape the left panel shows.
#[derive(Debug)]
pub(crate) struct Loaded {
    pub(crate) tree: SubmoduleTree,
    pub(crate) panel: PanelNode,
}

#[derive(Default)]
pub(crate) struct Submodules {
    loaded: Option<Result<Arc<Loaded>, String>>,
    rx: Option<Receiver<Result<Loaded, String>>>,
    /// Read again once the running read is done: it may be older than what happened.
    again: bool,
}

/// Whether the work tree at `dir` has submodules of its own.
pub(crate) fn has_gitmodules(dir: &Path) -> bool {
    dir.join(".gitmodules").is_file()
}

/// Whether the work tree at `dir` can be a submodule: a directory above it has a
/// `.gitmodules`.
pub(crate) fn may_be_submodule(dir: &Path) -> bool {
    dir.ancestors().skip(1).any(has_gitmodules)
}

impl Submodules {
    /// Read the tree, if the repository may have one.
    pub(crate) fn load(
        &mut self,
        info: &RepoInfo,
        runner: &GitRunner,
        wake: &Arc<dyn Fn() + Send + Sync>,
    ) {
        let wanted = info
            .work_tree
            .as_deref()
            .is_some_and(|dir| has_gitmodules(dir) || may_be_submodule(dir));
        if !wanted {
            (self.loaded, self.rx, self.again) = (None, None, false);
            return;
        }
        if self.rx.is_some() {
            self.again = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (runner, wake) = (runner.clone(), Arc::clone(wake));
        let spawned = std::thread::Builder::new()
            .name("git-submodules".into())
            .spawn(move || {
                let read = submodule_tree(&runner)
                    .map(|tree| Loaded {
                        panel: panel(&tree),
                        tree,
                    })
                    .map_err(|e| e.to_string());
                let _ = tx.send(read);
                wake();
            });
        match spawned {
            Ok(_) => self.rx = Some(rx),
            Err(e) => self.loaded = Some(Err(trf("Cannot start a thread: {0}", &[&e]))),
        }
    }

    /// Take over a finished read. `true` if anything changed.
    pub(crate) fn poll(
        &mut self,
        info: &RepoInfo,
        runner: &GitRunner,
        wake: &Arc<dyn Fn() + Send + Sync>,
    ) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let read = match rx.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(tr("Reading the submodules failed.").to_owned()),
        };
        self.rx = None;
        self.loaded = Some(read.map(Arc::new));
        if std::mem::take(&mut self.again) {
            self.load(info, runner, wake);
        }
        true
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.rx.is_some()
    }

    /// The last tree read; that of the previous load while the next one runs.
    pub(crate) fn get(&self) -> Option<&Result<Arc<Loaded>, String>> {
        self.loaded.as_ref()
    }

    pub(crate) fn loaded(&self) -> Option<&Arc<Loaded>> {
        self.loaded.as_ref()?.as_ref().ok()
    }
}

/// `name (branch)` of a project; `(no branch)` for a detached one, nothing for one that is not
/// cloned (GE's `SubmoduleNode.DisplayText`).
pub(crate) fn label(name: &str, initialised: bool, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("{name} ({branch})"),
        None if initialised => format!("{name} ({})", tr("no branch")),
        None => name.to_owned(),
    }
}

/// The last component of `path`.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The node of the project that is shown; `None` if that is the top project.
pub(crate) fn current_node(nodes: &[SubmoduleNode]) -> Option<&SubmoduleNode> {
    nodes.iter().find_map(|node| {
        if node.current {
            Some(node)
        } else {
            current_node(&node.children)
        }
    })
}

/// Every submodule below `nodes`, with its path from where they start (GE lists them by it).
pub(crate) fn flat<'a>(
    nodes: &'a [SubmoduleNode],
    prefix: &Path,
    out: &mut Vec<(PathBuf, &'a SubmoduleNode)>,
) {
    for node in nodes {
        let path = prefix.join(&node.path);
        out.push((path.clone(), node));
        flat(&node.children, &path, out);
    }
}

/// The submodules of one project, those in a folder under a node of that folder (GE's tree).
fn folders(nodes: &[SubmoduleNode], superproject: &Path) -> Vec<PanelNode> {
    let mut grouped: BTreeMap<PathBuf, Vec<PanelNode>> = BTreeMap::new();
    for node in nodes {
        let folder = node.path.parent().unwrap_or_else(|| Path::new(""));
        let name = file_name(&node.path);
        grouped
            .entry(folder.to_owned())
            .or_default()
            .push(PanelNode {
                key: name.clone(),
                label: label(&name, node.initialised, node.branch.as_deref()),
                work_tree: Some(node.work_tree.clone()),
                current: node.current,
                parent: Some((superproject.to_owned(), node.path.clone())),
                children: folders(&node.children, &node.work_tree),
            });
    }
    let mut out = Vec::new();
    for (folder, projects) in grouped {
        if folder.as_os_str().is_empty() {
            out.extend(projects);
        } else {
            let label = folder.display().to_string();
            out.push(PanelNode {
                // Keys are split at slashes.
                key: format!("\u{1}{}", label.replace('/', "\u{2}")),
                label,
                children: projects,
                ..PanelNode::default()
            });
        }
    }
    out
}

fn panel(tree: &SubmoduleTree) -> PanelNode {
    let name = file_name(&tree.top);
    PanelNode {
        key: name.clone(),
        label: label(&name, true, tree.top_branch.as_deref()),
        work_tree: Some(tree.top.clone()),
        current: tree.top_is_current,
        parent: None,
        children: folders(&tree.submodules, &tree.top),
    }
}
