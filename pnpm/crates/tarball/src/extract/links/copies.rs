//! Following the links of an archive to the files they reach.

use super::{
    super::{
        super::{
            IgnoreEntryFilter,
            TarballError,
        },
        ArchiveLimit,
    },
    LinkTarget,
};
use pnpm_store_dir::CafsFileInfo;
use std::{
    collections::{
        BTreeSet,
        HashMap,
        VecDeque,
    },
    ops::Bound,
};

/// The most links one path may lead through, as `MAXSYMLINKS` is on Linux.
/// It also bounds how deep directory links nest.
const MAX_LINK_HOPS: usize = 40;

/// The steps following the links may take per entry of the archive and
/// per segment of a link's target. A step is one path segment read, or
/// one directory entry listed.
const STEPS_PER_ENTRY: usize = 64;

/// The links of an archive and the regular files they may reach, with what
/// following them may still spend.
pub(super) struct LinkCopies<'a> {
    links: LinkTrie<'a>,
    files: &'a HashMap<String, CafsFileInfo>,
    /// Every path of a file or a link, built when a link first reaches a
    /// directory.
    entries: Option<BTreeSet<&'a str>>,
    link_paths: Vec<&'a str>,
    budget: CopyBudget,
    /// The directories being listed, outermost first.
    listing: Vec<String>,
    ignore_file_pattern: Option<&'a IgnoreEntryFilter>,
    /// Each `(copy, source)` row the links add.
    rows: Vec<(String, String)>,
}

impl<'a> LinkCopies<'a> {
    pub(super) fn new(
        links: &'a HashMap<String, LinkTarget>,
        files: &'a HashMap<String, CafsFileInfo>,
        max_payload: u64,
    ) -> Self {
        let entries = files.len() + links.len();
        let target_segments: usize = links
            .values()
            .map(LinkTarget::segment_count)
            .sum();
        let mut link_paths: Vec<&str> = links
            .keys()
            .map(String::as_str)
            .collect();
        link_paths.sort_unstable();
        Self {
            links: LinkTrie::new(links),
            files,
            entries: None,
            link_paths,
            budget: CopyBudget {
                rows_left: entries,
                steps_left: (entries + target_segments).saturating_mul(STEPS_PER_ENTRY),
                payload: files
                    .values()
                    .map(|file| file.size)
                    .sum(),
                max_payload,
            },
            listing: Vec::new(),
            ignore_file_pattern: None,
            rows: Vec::new(),
        }
    }

    /// Each `(copy, source)` row the links add, `source` being a regular
    /// file of the archive.
    /// A copy whose path `ignore_file_pattern` matches is left out before
    /// it counts toward the limits.
    pub(super) fn collect(
        mut self,
        ignore_file_pattern: Option<&'a IgnoreEntryFilter>,
    ) -> Result<Vec<(String, String)>, TarballError> {
        self.ignore_file_pattern = ignore_file_pattern;
        for link in std::mem::take(&mut self.link_paths) {
            self.copy(link.to_string(), link)?;
        }
        Ok(self.rows)
    }

    /// Add the rows the link at `link` gives under `copy`.
    fn copy(&mut self, copy: String, link: &'a str) -> Result<(), TarballError> {
        let Some(target) = self.real_path(link)? else {
            tracing::debug!(%link, "leaving out a link that leaves the archive or loops");
            return Ok(());
        };
        if let Some(info) = self.files.get(target.as_str()) {
            return self.add_row(copy, target, info);
        }
        let nested_too_deep = self.listing.len() >= MAX_LINK_HOPS;
        if nested_too_deep || self.listing.iter().any(|listed| is_within(listed, &target)) {
            tracing::debug!(%link, "leaving out a link to a directory being listed");
            return Ok(());
        }
        self.list(&copy, target)
    }

    /// Add the rows for the entries of `directory` under `copy`.
    fn list(&mut self, copy: &str, directory: String) -> Result<(), TarballError> {
        let prefix = format!("{directory}/");
        let inside: Vec<&'a str> = self
            .entries()
            .range::<str, _>((Bound::Included(prefix.as_str()), Bound::Unbounded))
            .take_while(|entry| entry.starts_with(&prefix))
            .copied()
            .collect();
        self.listing.push(directory);
        // What lies under a link is where the link leads, not the entries
        // the archive also put under its path.
        let mut expanded_link: Option<&str> = None;
        for entry in inside {
            self.budget.take_step()?;
            if expanded_link.is_some_and(|link| is_within(entry, link)) {
                continue;
            }
            let entry_copy = format!("{copy}/{}", &entry[prefix.len()..]);
            if self.links.is_link(entry) {
                self.copy(entry_copy, entry)?;
                expanded_link = Some(entry);
            } else if let Some(info) = self.files.get(entry) {
                self.add_row(entry_copy, entry.to_string(), info)?;
            }
        }
        self.listing.pop();
        Ok(())
    }

    fn add_row(
        &mut self,
        copy: String,
        source: String,
        info: &CafsFileInfo,
    ) -> Result<(), TarballError> {
        if self.ignore_file_pattern.is_some_and(|filter| filter(&copy)) {
            return Ok(());
        }
        self.budget.take_row(info)?;
        self.rows.push((copy, source));
        Ok(())
    }

    fn entries(&mut self) -> &BTreeSet<&'a str> {
        let (files, links) = (self.files, &self.links);
        self.entries.get_or_insert_with(|| {
            files
                .keys()
                .map(String::as_str)
                .chain(links.paths())
                .collect()
        })
    }

    /// `link` with every link on its way followed, as `realpath` follows
    /// them: a `..` applies to the directory a link leads to. `None` when
    /// the way leaves the archive, ends at its root, or passes more than
    /// [`MAX_LINK_HOPS`] links.
    fn real_path(&mut self, link: &'a str) -> Result<Option<String>, TarballError> {
        let mut way = Way::root();
        let mut segments: VecDeque<&'a str> = VecDeque::new();
        match self.links.target(link) {
            // Walked from the root, the link's directory has its links
            // followed too.
            Some(LinkTarget::Symbolic(target)) => {
                Way::prepend(&mut segments, target);
                if let Some((directory, _)) = link.rsplit_once('/') {
                    Way::prepend(&mut segments, directory);
                }
            }
            Some(LinkTarget::Hard(target)) => Way::prepend(&mut segments, target),
            Some(LinkTarget::Outside) | None => return Ok(None),
        }
        for _ in 0..MAX_LINK_HOPS {
            let link = match way.walk(&self.links, &mut segments, &mut self.budget)? {
                Walked::Done => return Ok(way.into_path()),
                Walked::Outside => return Ok(None),
                Walked::AtLink(link) => link,
            };
            match self.links.target(link) {
                Some(LinkTarget::Symbolic(target)) => Way::prepend(&mut segments, target),
                Some(LinkTarget::Hard(target)) => {
                    way = Way::root();
                    Way::prepend(&mut segments, target);
                }
                Some(LinkTarget::Outside) | None => return Ok(None),
            }
        }
        Ok(None)
    }
}

/// The resolved segments of a path being followed, with the trie node each
/// leading part reaches.
struct Way<'a> {
    segments: Vec<&'a str>,
    /// `nodes[index]` is the node of the first `index` segments, or `None`
    /// once no link starts with them.
    nodes: Vec<Option<usize>>,
}

enum Walked<'a> {
    Done,
    Outside,
    /// The way reached the link at this path, which is popped off it.
    AtLink(&'a str),
}

impl<'a> Way<'a> {
    fn root() -> Self {
        Self { segments: Vec::new(), nodes: vec![Some(LinkTrie::ROOT)] }
    }

    fn push(&mut self, links: &LinkTrie<'a>, segment: &'a str) {
        let node = self.nodes
            .last()
            .copied()
            .flatten()
            .and_then(|node| links.child(node, segment));
        self.segments.push(segment);
        self.nodes.push(node);
    }

    fn prepend(segments: &mut VecDeque<&'a str>, target: &'a str) {
        for segment in target.rsplit('/') {
            segments.push_front(segment);
        }
    }

    /// Apply `segments` until they run out or reach a link.
    fn walk(
        &mut self,
        links: &LinkTrie<'a>,
        segments: &mut VecDeque<&'a str>,
        budget: &mut CopyBudget,
    ) -> Result<Walked<'a>, TarballError> {
        while let Some(segment) = segments.pop_front() {
            budget.take_step()?;
            match segment {
                "" | "." => {}
                ".." => {
                    if self.segments.pop().is_none() {
                        return Ok(Walked::Outside);
                    }
                    self.nodes.pop();
                }
                _ => {
                    self.push(links, segment);
                    if let Some(link) = self.nodes
                        .last()
                        .copied()
                        .flatten()
                        .and_then(|node| links.link_at(node))
                    {
                        self.segments.pop();
                        self.nodes.pop();
                        return Ok(Walked::AtLink(link));
                    }
                }
            }
        }
        Ok(Walked::Done)
    }

    fn into_path(self) -> Option<String> {
        (!self.segments.is_empty()).then(|| self.segments.join("/"))
    }
}

/// The paths of an archive's links by segment, so following a path reads
/// each of its segments once.
struct LinkTrie<'a> {
    children: Vec<HashMap<&'a str, usize>>,
    /// The path and target of the link each node is, if it is one.
    links: Vec<Option<(&'a str, &'a LinkTarget)>>,
}

impl<'a> LinkTrie<'a> {
    const ROOT: usize = 0;

    fn new(links: &'a HashMap<String, LinkTarget>) -> Self {
        let mut trie = Self { children: vec![HashMap::new()], links: vec![None] };
        for (path, target) in links {
            let node = path
                .split('/')
                .fold(Self::ROOT, |node, segment| trie.child_or_new(node, segment));
            trie.links[node] = Some((path.as_str(), target));
        }
        trie
    }

    fn child_or_new(&mut self, node: usize, segment: &'a str) -> usize {
        if let Some(child) = self.child(node, segment) {
            return child;
        }
        let child = self.children.len();
        self.children.push(HashMap::new());
        self.links.push(None);
        self.children[node].insert(segment, child);
        child
    }

    fn child(&self, node: usize, segment: &str) -> Option<usize> {
        self.children[node].get(segment).copied()
    }

    fn link_at(&self, node: usize) -> Option<&'a str> {
        self.links[node].map(|(path, _)| path)
    }

    fn target(&self, path: &str) -> Option<&'a LinkTarget> {
        let node = path
            .split('/')
            .try_fold(Self::ROOT, |node, segment| self.child(node, segment))?;
        self.links[node].map(|(_, target)| target)
    }

    fn is_link(&self, path: &str) -> bool {
        self.target(path).is_some()
    }

    fn paths(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.links
            .iter()
            .flatten()
            .map(|(path, _)| *path)
    }
}

/// What following an archive's links may still add and spend.
struct CopyBudget {
    rows_left: usize,
    steps_left: usize,
    payload: u64,
    max_payload: u64,
}

impl CopyBudget {
    fn take_row(&mut self, file: &CafsFileInfo) -> Result<(), TarballError> {
        self.rows_left = self.rows_left
            .checked_sub(1)
            .ok_or(TarballError::ArchiveLimit(ArchiveLimit::LinkCopies))?;
        self.payload = self.payload.saturating_add(file.size);
        if self.payload > self.max_payload {
            return Err(TarballError::ArchiveLimit(ArchiveLimit::Payload(self.max_payload)));
        }
        Ok(())
    }

    fn take_step(&mut self) -> Result<(), TarballError> {
        self.steps_left = self.steps_left
            .checked_sub(1)
            .ok_or(TarballError::ArchiveLimit(ArchiveLimit::LinkSteps))?;
        Ok(())
    }
}

/// Whether `path` is `directory` or lies inside it.
fn is_within(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
