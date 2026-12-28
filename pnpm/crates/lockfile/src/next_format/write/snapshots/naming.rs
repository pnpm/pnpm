//! Bounded peer descriptions that distinguish snapshots of the same package.

use super::{
    super::super::{
        NamedBindings,
        NextFormatError,
        NextRef,
        tarjan,
        without_groups,
    },
    Snapshot,
    Snapshots,
};
use crate::{
    PackageKey,
    PkgName,
    SnapshotDepRef,
    VersionPart,
};
use pnpm_fs::lexical_normalize;
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

const MAX_NESTED_REFERENCES: usize = 32;

impl Snapshots<'_> {
    /// Shorten peer references only when the retained bindings still
    /// distinguish every snapshot of the package.
    pub(super) fn select_distinguishing_peers(&mut self) {
        let mut pending: Vec<_> = self.varying
            .iter()
            .enumerate()
            .filter(|(_, group)| !group.distinguished && !group.unique_providers.is_empty())
            .map(|(index, _)| index)
            .collect();
        for _ in 1..MAX_NESTED_REFERENCES {
            let choices: Vec<_> = pending
                .iter()
                .filter_map(|&index| self.distinguishing_provider(index))
                .collect();
            if choices.is_empty() {
                break;
            }
            // Apply a complete round together so package order cannot decide a tie.
            for (index, name) in choices {
                let group = &mut self.varying[index];
                group.names.retain(|peer| *peer == name);
                group.distinguished = true;
            }
            pending.retain(|&index| !self.varying[index].distinguished);
        }
    }

    fn distinguishing_provider(&self, index: usize) -> Option<(usize, PkgName)> {
        let snapshots = &self.by_package[index].1;
        self.varying[index].unique_providers
            .iter()
            .find(|name| {
                snapshots
                    .iter()
                    .all(|entry| self.named_by_provider(entry, name))
            })
            .map(|name| (index, name.clone()))
    }

    fn named_by_provider(&self, snapshot: &Snapshot<'_>, name: &PkgName) -> bool {
        let Some((_, reference)) = snapshot
            .bindings()
            .find(|(peer, _)| *peer == name)
        else {
            return false;
        };
        let (source, _) = self.index[snapshot.key];
        if !self.varying[source].is_ambiguous(name, reference) {
            return true;
        }
        let Some(target) = reference.resolve(name) else { return false };
        let Some(&(package, _)) = self.index.get(&target) else { return false };
        self.varying[package].distinguished
            && self.binding_needs_nested(snapshot.key, name, reference)
    }

    pub(super) fn naming_bindings_in(
        &self,
        target: &PackageKey,
        budget: &mut NamingBudget,
    ) -> Result<Option<NamedBindings>, NextFormatError> {
        let Some(&(package, index)) = self.index.get(target) else { return Ok(None) };
        if self.varying[package].names.is_empty() || budget.visiting.contains(target) {
            return Ok(None);
        }
        budget.enter(target)?;
        let snapshot = &self.by_package[package].1[index];
        let varying = &self.varying[package].names;
        let peers: NamedBindings = snapshot
            .bindings()
            .filter(|(name, _)| varying.contains(*name))
            .map(|(name, reference)| {
                let version = without_groups(reference);
                budget.take_binding()?;
                let nested = self
                    .binding_needs_nested(target, name, reference)
                    .then(|| reference.resolve(name))
                    .flatten()
                    .map(|target| self.naming_bindings_in(&target, budget))
                    .transpose()?
                    .flatten();
                let reference = match nested {
                    Some(peers) => NextRef::Named { version, peers },
                    None => NextRef::Plain(version),
                };
                Ok((name.to_string(), reference))
            })
            .collect::<Result<_, NextFormatError>>()?;
        budget.visiting.remove(target);
        Ok(Some(peers))
    }

    fn binding_needs_nested(
        &self,
        source: &PackageKey,
        name: &PkgName,
        reference: &SnapshotDepRef,
    ) -> bool {
        let Some(target) = reference.resolve(name) else { return false };
        // Cycle edges have one version-only description, independent of the entry point.
        if self.components.get(source) == self.components.get(&target) {
            return false;
        }
        let (package, _) = self.index[source];
        self.varying[package].is_ambiguous(name, reference)
    }
}

/// The peers that `snapshots`, of one package, bind differently or not all
/// bind.
pub(super) fn varying_bindings(snapshots: &[Snapshot<'_>]) -> BindingVariation {
    let mut values: HashMap<&PkgName, (HashSet<SnapshotDepRef>, usize)> = HashMap::new();
    for snapshot in snapshots {
        for (name, reference) in snapshot.bindings() {
            let (bound, count) = values.entry(name).or_default();
            bound.insert(reference.clone());
            *count += 1;
        }
    }
    let mut variation = BindingVariation::default();
    let plain = values
        .into_iter()
        .filter_map(|(name, (bound, count))| {
            variation.record_peer(name, bound, count, snapshots.len())
        })
        .collect();
    variation.distinguished = versions_distinguish(snapshots, &plain);
    if variation.distinguished && !variation.nested.is_empty() {
        variation.names = plain;
    }
    variation.unique_providers.sort_unstable_by(|left, right| {
        left.as_parts().cmp(&right.as_parts())
    });
    variation
}

fn versions_distinguish(snapshots: &[Snapshot<'_>], names: &HashSet<PkgName>) -> bool {
    if names.is_empty() {
        return false;
    }
    let mut seen = HashSet::new();
    snapshots
        .iter()
        .all(|snapshot| {
            let versions: BTreeMap<_, _> = snapshot
                .bindings()
                .filter(|(name, _)| names.contains(*name))
                .map(|(name, reference)| (name.as_parts(), without_groups(reference)))
                .collect();
            versions.len() == names.len() && seen.insert(versions)
        })
}

#[derive(Default)]
pub(super) struct BindingVariation {
    pub(super) names: HashSet<PkgName>,
    nested: HashSet<(PkgName, SnapshotDepRef)>,
    distinguished: bool,
    unique_providers: Vec<PkgName>,
}

impl BindingVariation {
    /// Whether several variants bind `name` to the version of `reference`
    /// but to different snapshots of it.
    fn is_ambiguous(&self, name: &PkgName, reference: &SnapshotDepRef) -> bool {
        self.nested.contains(&(name.clone(), without_groups(reference)))
    }

    /// Record the variants and return the peer if its plain version can
    /// identify its provider in every snapshot.
    fn record_peer(
        &mut self,
        name: &PkgName,
        bound: HashSet<SnapshotDepRef>,
        count: usize,
        total: usize,
    ) -> Option<PkgName> {
        let distinct = bound.len();
        if distinct == 1 && count >= total {
            return None;
        }
        self.names.insert(name.clone());
        let survives_deploy = !may_repeat_a_local_path(&bound);
        let mut ambiguous = ambiguous_versions(bound).peekable();
        if count == total && survives_deploy {
            if ambiguous.peek().is_none() {
                return Some(name.clone());
            }
            if distinct == count {
                self.unique_providers.push(name.clone());
            }
        }
        self.nested.extend(ambiguous.map(|version| (name.clone(), version)));
        None
    }
}

pub(super) struct NamingBudget {
    visiting: HashSet<PackageKey>,
    remaining: usize,
}

impl Default for NamingBudget {
    fn default() -> Self {
        Self { visiting: HashSet::new(), remaining: 4096 }
    }
}

impl NamingBudget {
    fn enter(&mut self, target: &PackageKey) -> Result<(), NextFormatError> {
        // Each level adds a reference and a `with` map; leave room for the document's containers.
        if self.visiting.len() >= MAX_NESTED_REFERENCES {
            return Err(NextFormatError::NotRepresentable {
                detail: format!("peer bindings exceed {MAX_NESTED_REFERENCES} nested references"),
            });
        }
        self.visiting.insert(target.clone());
        Ok(())
    }

    fn take_binding(&mut self) -> Result<(), NextFormatError> {
        self.remaining = self.remaining
            .checked_sub(1)
            .ok_or_else(|| NextFormatError::NotRepresentable {
                detail: "a peer reference expands to more than 4096 bindings".to_string(),
            })?;
        Ok(())
    }
}

pub(super) fn binding_components<'a>(
    groups: &[(PackageKey, Vec<Snapshot<'a>>)],
) -> HashMap<&'a PackageKey, usize> {
    let snapshots: Vec<_> = groups
        .iter()
        .flat_map(|(_, snapshots)| snapshots)
        .collect();
    let indices: HashMap<_, _> = snapshots
        .iter()
        .enumerate()
        .map(|(index, snapshot)| (snapshot.key, index))
        .collect();
    tarjan::components(
        snapshots.len(),
        |index| {
            snapshots[index]
                .bindings()
                .filter_map(|(name, reference)| {
                    reference
                        .resolve(name)
                        .and_then(|key| indices.get(&key).copied())
                })
                .collect()
        },
        |_| true,
    )
    .component_of
    .into_iter()
    .map(|(index, component)| (snapshots[index].key, component))
    .collect()
}

/// Whether two of the versions can name one local path, as `link:` and
/// `file:` do for a provider that is both linked and injected. Deploy
/// rewrites such versions to one reference before it reads the names back,
/// so they must not be what tells two snapshots apart.
///
/// The lockfile's directory is unknown here, so a relative path is taken to
/// name the same directory as any absolute one.
fn may_repeat_a_local_path(references: &HashSet<SnapshotDepRef>) -> bool {
    let locals: Vec<_> = references
        .iter()
        .filter_map(|reference| Some((local_path(reference)?, without_groups(reference))))
        .collect();
    let rooted = locals
        .iter()
        .filter(|(path, _)| path.has_root())
        .count();
    if rooted != 0 && rooted != locals.len() {
        return true;
    }
    let mut versions = HashMap::new();
    locals
        .iter()
        .any(|(path, version)| {
            versions
                .insert(path, version)
                .is_some_and(|other| other != version)
        })
}

/// The path a version names, lowercased because deploy compares paths
/// without case on Windows.
fn local_path(reference: &SnapshotDepRef) -> Option<PathBuf> {
    let path = match reference {
        SnapshotDepRef::Plain(version) => file_path(version.version())?,
        SnapshotDepRef::Alias(key) => file_path(key.suffix.version())?,
        SnapshotDepRef::Link(_) if reference.package_root_link_target().is_some() => return None,
        SnapshotDepRef::Link(path) => path,
    };
    Some(lexical_normalize(Path::new(&path.to_lowercase())))
}

fn file_path(version: &VersionPart) -> Option<&str> {
    match version {
        VersionPart::File(path) => Some(path),
        _ => None,
    }
}

fn ambiguous_versions(references: HashSet<SnapshotDepRef>) -> impl Iterator<Item = SnapshotDepRef> {
    let mut seen = HashSet::new();
    references
        .into_iter()
        .map(|reference| without_groups(&reference))
        .filter(move |version| !seen.insert(version.clone()))
}
