//! One entry of the next format's `packages`: the package's metadata, its
//! resolved dependencies, and its peer bindings, with a `snapshots` list for a
//! package installed with several sets of peers.

pub use dependencies::{
    NextPackageDep,
    NextPackageDepMap,
    PackageDeps,
};
pub(super) use peers::{
    BindingOut,
    Bindings,
};
pub use peers::{
    PeerDetails,
    PeerEntry,
};
pub use resolution::{
    BinaryWithoutIntegrity,
    CrateWithoutIntegrity,
    NextResolution,
    NextTagged,
    NextVariant,
    NextVariations,
};

use super::{
    NextFormatError,
    NextSnapshotEntry,
};
use crate::{
    BundledDependencies,
    LockfileResolution,
    PackageMetadata,
    StringOrList,
    TarballRevision,
};
use dependencies::Declarations;
use hoist::hoist;
use peers::{
    merge_peer_dependencies,
    split_peer_dependencies,
};
use pnpm_package_manifest::DependencyGroup;
use resolution::{
    SplitResolution,
    WrittenResolution,
    join_resolution,
    split_resolution,
};
use serde::{
    Deserialize,
    Serialize,
};
use ssri::Integrity;
use std::collections::{
    BTreeMap,
    HashMap,
};

mod dependencies;
mod hoist;
mod peers;
mod resolution;

/// The metadata fields mirror [`PackageMetadata`], the graph fields
/// [`NextSnapshotEntry`]. The graph fields hold what every snapshot shares;
/// `snapshots` holds, per snapshot, what differs.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the pnpm-lock.yaml format."
    )
)]
pub struct NextPackage {
    /// The resolution without its integrity and revision, and absent where
    /// it follows from the entry: a registry package, the common case, and a
    /// crate tool, whose resolutions are the integrity and revision alone,
    /// and a directory package, whose directory is the `<path>` of its
    /// `name@file:<path>` key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<NextResolution<'static>>,
    /// The integrity of every resolution kind with a single integrity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<Integrity>,
    /// The registry revision of a registry or tarball resolution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<TarballRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub engines: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libc: Option<StringOrList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_bin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepare: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled_dependencies: Option<BundledDependencies>,
    /// The peers the package declares, with `peerDependenciesMeta` folded in,
    /// and the peer bindings every snapshot shares.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub peer_dependencies: Option<HashMap<String, PeerEntry>>,

    // The graph fields, as in [`NextSnapshotEntry`]. What every snapshot
    // shares, or the one snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// See [`PackageDeps`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dependencies: Option<PackageDeps>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub optional_dependencies: Option<PackageDeps>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unbound_peer_dependencies: Option<Vec<String>>,

    /// What each snapshot adds to the shared graph fields, when the package
    /// has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<Vec<NextSnapshotEntry>>,
}

/// [`NextPackage`] borrowed from the lockfile it is written from, so a write
/// clones no metadata. The serde attributes mirror [`NextPackage`]'s.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the pnpm-lock.yaml format."
    )
)]
pub struct NextPackageOut<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<NextResolution<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<&'a Integrity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<TarballRevision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<&'a String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engines: Option<SortedMap<'a, String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu: Option<&'a Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<&'a Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub libc: Option<&'a StringOrList>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_bin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepare: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bundled_dependencies: Option<&'a BundledDependencies>,
    /// The declared peers and the bindings every snapshot shares.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_dependencies: Option<BTreeMap<String, PeerEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dependencies: Option<PackageDeps>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub optional_dependencies: Option<PackageDeps>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unbound_peer_dependencies: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<Vec<NextSnapshotEntry>>,
}

/// A borrowed map written with its keys sorted.
pub struct SortedMap<'a, Key, Value>(pub &'a HashMap<Key, Value>);

impl<Key, Value> Serialize for SortedMap<'_, Key, Value>
where
    Key: Serialize + std::fmt::Display,
    Value: Serialize + Sync,
{
    fn serialize<Ser: serde::Serializer>(&self, serializer: Ser) -> Result<Ser::Ok, Ser::Error> {
        crate::serialize_yaml::sorted_map(self.0, serializer)
    }
}

impl<'a> NextPackageOut<'a> {
    /// The entry for `metadata` installed as `snapshots`, sorted. A map entry
    /// every snapshot has with the same value is written once, in `shared`.
    #[must_use]
    pub fn new(
        key: &crate::PackageKey,
        metadata: Option<&'a PackageMetadata>,
        snapshots: Vec<NextSnapshotEntry>,
    ) -> Self {
        let SplitResolution { resolution, integrity, revision } = match metadata {
            Some(metadata) => split_resolution(key, &metadata.resolution),
            None => SplitResolution { resolution: None, integrity: None, revision: None },
        };
        let (shared, snapshots) = hoist(snapshots);
        let declarations = Declarations::of(
            metadata.is_some_and(|metadata| {
                matches!(metadata.resolution, LockfileResolution::Directory(_))
            }),
            metadata.and_then(|metadata| metadata.specifiers.as_ref()),
        );
        NextPackageOut {
            resolution,
            integrity,
            revision,
            version: metadata.and_then(|metadata| metadata.version.as_ref()),
            engines: metadata.and_then(|metadata| metadata.engines.as_ref()).map(SortedMap),
            cpu: metadata.and_then(|metadata| metadata.cpu.as_ref()),
            os: metadata.and_then(|metadata| metadata.os.as_ref()),
            libc: metadata.and_then(|metadata| metadata.libc.as_ref()),
            has_bin: metadata.and_then(|metadata| metadata.has_bin),
            prepare: metadata.and_then(|metadata| metadata.prepare),
            bundled_dependencies: metadata.and_then(|metadata| {
                metadata.bundled_dependencies.as_ref()
            }),
            peer_dependencies: merge_peer_dependencies(
                metadata.and_then(|metadata| metadata.peer_dependencies.as_ref()),
                metadata.and_then(|metadata| metadata.peer_dependencies_meta.as_ref()),
                &shared,
            ),
            id: shared.id,
            dependencies: declarations.written(shared.dependencies, DependencyGroup::Prod),
            optional_dependencies: declarations.written(
                shared.optional_dependencies,
                DependencyGroup::Optional,
            ),
            optional: shared.optional,
            unbound_peer_dependencies: shared.unbound_peer_dependencies,
            snapshots,
        }
    }
}

impl NextPackage {
    /// The metadata and the snapshots this entry was built from. Fails on a
    /// bound peer whose name is not a package name.
    pub fn split(
        mut self,
        key: &crate::PackageKey,
    ) -> Result<(PackageMetadata, Vec<NextSnapshotEntry>), NextFormatError> {
        let peers = split_peer_dependencies(key, self.peer_dependencies.take())?;
        let written = (self.dependencies.take(), self.optional_dependencies.take());
        let id = self.id.take();
        let unbound_peer_dependencies = self.unbound_peer_dependencies.take();
        let optional = self.optional;
        let snapshots = self.snapshots.take();
        let mut metadata = self.into_metadata(key, peers.ranges, peers.meta)?;
        let directory = matches!(metadata.resolution, LockfileResolution::Directory(_));
        let deps = dependencies::read(key, directory, written)?;
        metadata.specifiers = deps.specifiers;
        let shared = NextSnapshotEntry {
            id,
            dependencies: deps.dependencies,
            optional_dependencies: deps.optional_dependencies,
            peer_dependencies: peers.bindings.own,
            transitive_peer_dependencies: peers.bindings.below,
            unbound_peer_dependencies,
            optional,
        };
        let snapshots = match snapshots {
            Some(snapshots) if !snapshots.is_empty() => snapshots
                .into_iter()
                .map(|snapshot| snapshot.over(&shared))
                .collect(),
            _ => vec![shared],
        };
        Ok((metadata, snapshots))
    }

    /// Fails as [`join_resolution`] does.
    fn into_metadata(
        self,
        key: &crate::PackageKey,
        peer_dependencies: Option<HashMap<String, String>>,
        peer_dependencies_meta: Option<HashMap<String, crate::PeerDependencyMeta>>,
    ) -> Result<PackageMetadata, NextFormatError> {
        let resolution = join_resolution(
            key,
            WrittenResolution {
                resolution: self.resolution,
                integrity: self.integrity,
                revision: self.revision,
            },
        )?;
        Ok(PackageMetadata {
            specifiers: None,
            resolution,
            version: self.version,
            engines: self.engines,
            cpu: self.cpu,
            os: self.os,
            libc: self.libc,
            deprecated: None,
            has_bin: self.has_bin,
            prepare: self.prepare,
            bundled_dependencies: self.bundled_dependencies,
            peer_dependencies,
            peer_dependencies_meta,
        })
    }
}

/// The `<path>` of a `name@file:<path>` key.
fn key_directory(key: &crate::PackageKey) -> Option<&String> {
    match key.suffix.version() {
        crate::VersionPart::File(path) => Some(path),
        _ => None,
    }
}

impl NextSnapshotEntry {
    /// This snapshot without what `shared` already says.
    fn subtract(&mut self, shared: &NextSnapshotEntry) {
        for (map, shared_map) in [
            (&mut self.dependencies, &shared.dependencies),
            (&mut self.optional_dependencies, &shared.optional_dependencies),
            (&mut self.peer_dependencies, &shared.peer_dependencies),
            (&mut self.transitive_peer_dependencies, &shared.transitive_peer_dependencies),
        ] {
            if let (Some(own), Some(common)) = (map.as_mut(), shared_map) {
                own.retain(|name, _| !common.contains_key(name));
            }
            if map.as_ref().is_some_and(HashMap::is_empty) {
                *map = None;
            }
        }
        if shared.id.is_some() {
            self.id = None;
        }
        if shared.unbound_peer_dependencies.is_some() {
            self.unbound_peer_dependencies = None;
        }
        if shared.optional {
            self.optional = false;
        }
    }

    /// This snapshot with what `shared` says added back.
    fn over(mut self, shared: &NextSnapshotEntry) -> NextSnapshotEntry {
        for (map, shared_map) in [
            (&mut self.dependencies, &shared.dependencies),
            (&mut self.optional_dependencies, &shared.optional_dependencies),
            (&mut self.peer_dependencies, &shared.peer_dependencies),
            (&mut self.transitive_peer_dependencies, &shared.transitive_peer_dependencies),
        ] {
            if let Some(common) = shared_map {
                map.get_or_insert_default()
                    .extend(
                        common
                            .iter()
                            .map(|(name, reference)| (name.clone(), reference.clone())),
                    );
            }
        }
        self.id = self.id.or_else(|| shared.id.clone());
        self.unbound_peer_dependencies = self.unbound_peer_dependencies.or_else(|| {
            shared.unbound_peer_dependencies.clone()
        });
        self.optional |= shared.optional;
        self
    }
}
