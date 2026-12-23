use crate::parse_project_selector::DependencyTraversal;
use indexmap::IndexSet;
use pnpm_workspace_projects_graph::ProjectGraph;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

/// Accumulates the projects the selectors of one [`filter_graph`](crate::filter::filter_graph) run
/// pick, in the buckets whose union (dependencies, dependents,
/// dependents' dependencies, then cherry-picks) fixes the selection
/// order.
#[derive(Default)]
pub(super) struct WalkState<'graph> {
    pub(super) cherry_picked: Vec<Cow<'graph, Path>>,
    pub(super) walked_dependencies: IndexSet<Cow<'graph, Path>>,
    pub(super) walked_dependents: IndexSet<Cow<'graph, Path>>,
    pub(super) walked_dependents_dependencies: IndexSet<Cow<'graph, Path>>,
}

pub(super) trait BorrowGraphPath<'graph> {
    fn borrow_graph_path(self) -> &'graph Path;
}

impl<'graph> BorrowGraphPath<'graph> for &'graph PathBuf {
    fn borrow_graph_path(self) -> &'graph Path {
        self.as_path()
    }
}

impl<'graph> BorrowGraphPath<'graph> for &&'graph Path {
    fn borrow_graph_path(self) -> &'graph Path {
        self
    }
}

impl<'graph> WalkState<'graph> {
    pub(super) fn select_entries<'adj, Forward, Reverse>(
        &mut self,
        flags: DependencyTraversal,
        entry_projects: &[Cow<'graph, Path>],
        forward: &Forward,
        reverse: &Reverse,
    ) where
        'graph: 'adj,
        Forward: Fn(&Path) -> Option<&'graph [PathBuf]>,
        Reverse: Fn(&Path) -> Option<&'adj [&'graph Path]>,
    {
        let include_root = !flags.exclude_self;
        if flags.include_dependencies {
            pick_subgraph(
                forward,
                entry_projects.iter().cloned(),
                &mut self.walked_dependencies,
                include_root,
            );
        }
        if flags.include_dependents && flags.include_dependencies {
            // Only this selector's dependents seed the walk of their dependencies.
            let mut selector_dependents: IndexSet<Cow<'graph, Path>> = IndexSet::new();
            pick_subgraph(
                reverse,
                entry_projects.iter().cloned(),
                &mut selector_dependents,
                include_root,
            );
            pick_subgraph(
                forward,
                selector_dependents.iter().cloned(),
                &mut self.walked_dependents_dependencies,
                false,
            );
            self.walked_dependents.extend(selector_dependents);
        } else if flags.include_dependents {
            pick_subgraph(
                reverse,
                entry_projects.iter().cloned(),
                &mut self.walked_dependents,
                include_root,
            );
        }
        if !flags.include_dependencies && !flags.include_dependents {
            self.cherry_picked.extend(entry_projects.iter().cloned());
        }
    }

    pub(super) fn into_selected(self) -> Vec<PathBuf> {
        let mut walked: IndexSet<Cow<'graph, Path>> = IndexSet::new();
        walked.extend(self.walked_dependencies);
        walked.extend(self.walked_dependents);
        walked.extend(self.walked_dependents_dependencies);
        walked.extend(self.cherry_picked);
        walked
            .into_iter()
            .map(Cow::into_owned)
            .collect()
    }
}

/// Walk the subgraph reachable from `next_node_ids` depth first, adding
/// to `walked` each node below them the first time the walk meets it, and
/// each of `next_node_ids` too when `include_root` is set.
///
/// `adj` returns the adjacency list (forward dependencies or reversed
/// dependents) for a node.
fn pick_subgraph<'adj, 'graph, Adjacency, Child>(
    adj: &Adjacency,
    next_node_ids: impl IntoIterator<Item = Cow<'graph, Path>>,
    walked: &mut IndexSet<Cow<'graph, Path>>,
    include_root: bool,
) where
    'graph: 'adj,
    Child: 'adj,
    Adjacency: Fn(&Path) -> Option<&'adj [Child]>,
    &'adj Child: BorrowGraphPath<'graph>,
{
    for next_node_id in next_node_ids {
        if walked.contains(next_node_id.as_ref()) {
            continue;
        }
        let children = adj(next_node_id.as_ref());
        if include_root {
            walked.insert(next_node_id);
        }
        if let Some(children) = children {
            pick_descendants(adj, children, walked);
        }
    }
}

/// Add each node `children` reach, themselves included, that `walked`
/// does not hold yet, depth first, however long the path to it.
fn pick_descendants<'adj, 'graph, Adjacency, Child>(
    adj: &Adjacency,
    children: &'adj [Child],
    walked: &mut IndexSet<Cow<'graph, Path>>,
) where
    'graph: 'adj,
    Child: 'adj,
    Adjacency: Fn(&Path) -> Option<&'adj [Child]>,
    &'adj Child: BorrowGraphPath<'graph>,
{
    let mut frames: Vec<std::slice::Iter<'adj, Child>> = vec![children.iter()];
    while let Some(iter) = frames.last_mut() {
        let Some(child) = iter.next() else {
            frames.pop();
            continue;
        };
        let child = child.borrow_graph_path();
        if walked.insert(Cow::Borrowed(child))
            && let Some(grandchildren) = adj(child)
        {
            frames.push(grandchildren.iter());
        }
    }
}

/// Invert edges so a node maps to the projects that depend on it.
pub(super) fn reverse_graph<Pkg>(projects_graph: &ProjectGraph<Pkg>) -> HashMap<&Path, Vec<&Path>> {
    let mut reversed: HashMap<&Path, Vec<&Path>> = HashMap::new();
    for (dependent, node) in projects_graph {
        for dependency in &node.dependencies {
            reversed
                .entry(dependency.as_path())
                .or_default()
                .push(dependent.as_path());
        }
    }
    reversed
}

#[cfg(test)]
mod tests;
