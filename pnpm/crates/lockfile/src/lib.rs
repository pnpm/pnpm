#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use catalog_snapshots::*;
pub use comver::*;
pub use env_lockfile::*;
pub use filter_by_importers::*;
pub use freshness::*;
pub use injected_deps::*;
pub use integrity_target::*;
pub use json_document::{
    from_json_str,
    is_json_document,
};
pub use lazy_lockfile::*;
pub use load_lockfile::*;
pub use lockfile_version::*;
pub use merge_lockfile_changes::*;
pub use next_format::*;
pub use package_metadata::*;
pub use package_root_link::*;
pub use patched_dep_paths::*;
pub use peer_bindings::*;
pub use peer_edges::*;
pub use pkg_id_with_patch_hash::*;
pub use pkg_name::*;
pub use pkg_name_suffix::*;
pub use pkg_name_ver::*;
pub use pkg_name_ver_peer::*;
pub use pkg_ver_peer::*;
pub use pnpm_local_spec::{
    escapes_workspace_root,
    is_drive_letter_prefix,
    is_host_filesystem_specifier,
    is_non_local_filesystem_subdep_spec,
    is_tarball_filename,
    strip_package_name_from_local_spec,
};
pub use project_snapshot::*;
pub use prune_env_lockfile::*;
pub use prune_time::*;
pub use prune_undeclared_importer_deps::*;
pub use resolution::*;
pub use resolution_settings::*;
pub use resolved_dependency::*;
pub use restore_moved_links::*;
pub use save_lockfile::*;
pub use snapshot_dep_ref::*;
pub use snapshot_entry::*;
pub use yaml_documents::*;

mod catalog_snapshots;
mod comver;
mod env_lockfile;
mod filter_by_importers;
mod freshness;
mod git_branch_lockfile;
mod git_merge_file;
mod implied_version;
mod injected_deps;
mod integrity_target;
mod json_document;
mod lazy_lockfile;
mod load_lockfile;
mod lockfile_version;
mod merge_lockfile_changes;
mod next_format;
mod package_metadata;
mod package_root_link;
mod parallel_parse;
mod patched_dep_paths;
mod peer_bindings;
mod peer_edges;
mod pkg_id_with_patch_hash;
mod pkg_name;
mod pkg_name_suffix;
mod pkg_name_ver;
mod pkg_name_ver_peer;
mod pkg_ver_peer;
mod project_snapshot;
mod prune_env_lockfile;
mod prune_time;
mod prune_undeclared_importer_deps;
mod resolution;
mod resolution_settings;
mod resolved_dependency;
mod restore_moved_links;
mod save_lockfile;
mod serialize_yaml;
mod snapshot_dep_ref;
mod snapshot_entry;
mod yaml_documents;
mod yaml_emit;

use indexmap::IndexMap;
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
};
use std::collections::{
    BTreeMap,
    HashMap,
};

/// Package key used by the `packages:` and `snapshots:` maps.
///
/// Example: `react-dom@17.0.2(react@17.0.2)`.
pub type PackageKey = PkgNameVerPeer;

/// Default `peersSuffixMaxLength` an unset `settings.peersSuffixMaxLength`
/// in the lockfile decays to.
pub const DEFAULT_PEERS_SUFFIX_MAX_LENGTH: u64 = 1000;

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the `settings` block of pnpm-lock.yaml."
    )
)]
pub struct LockfileSettings {
    pub auto_install_peers: bool,
    /// Recorded as `Some(true)` when the install ran with
    /// `dedupePeers` on, omitted otherwise. The lockfile only carries
    /// the key when the setting is active, so a switch from the
    /// default off to on flags `settings.dedupePeers` as outdated on
    /// the next install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe_peers: Option<bool>,
    pub exclude_links_from_lockfile: bool,
    /// Recorded as `Some(true)` when the install ran with
    /// `addMissingPeerTypes` on, omitted otherwise, like
    /// [`Self::dedupe_peers`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_missing_peer_types: Option<bool>,
    /// `injectWorkspacePackages` recorded by the install that wrote
    /// this lockfile. `false` round-trips as a missing key, the key
    /// is stripped on save so historic v9 lockfiles (which never
    /// carried it) stay byte-identical after a re-save. The drift
    /// gate reads the value as a boolean, so a missing key and `false`
    /// are equivalent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inject_workspace_packages: bool,
    /// Cap that drove this lockfile's peer-suffix rendering. Omitted
    /// from the serialized file when it equals the default ([`DEFAULT_PEERS_SUFFIX_MAX_LENGTH`])
    /// so existing lockfiles round-trip byte-for-byte.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peers_suffix_max_length: Option<u64>,
    /// Recorded as `Some(Tar)` when the lockfile's package tarball
    /// entries pin tar hashes, omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity_target: Option<IntegrityTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolve_platforms: Option<Vec<String>>,
    /// The hash of each `ghReleaseTools` entry the lockfile's `gh-release:`
    /// tools were resolved with, by `<owner>/<repo>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gh_release_tools: Option<BTreeMap<String, String>>,
    #[serde(flatten)]
    pub resolution: ResolutionSettings,
}

impl LockfileSettings {
    /// Which hash the lockfile's package tarball entries pin.
    #[must_use]
    pub fn integrity_target(&self) -> IntegrityTarget {
        self.integrity_target.unwrap_or_default()
    }
}

impl Lockfile {
    /// Which hash the lockfile's package tarball entries pin. A lockfile
    /// without a `settings` block pins the resource.
    #[must_use]
    pub fn integrity_target(&self) -> IntegrityTarget {
        self.settings
            .as_ref()
            .map(LockfileSettings::integrity_target)
            .unwrap_or_default()
    }
}

/// Top-level lockfile keys pnpm itself does not define, in the order they
/// were read. See [`Lockfile::extra`].
pub type LockfileExtra = IndexMap<String, serde_json::Value>;

/// A pnpm lockfile, with peer-suffixed keys.
pub type Lockfile = LockfileDocument;

/// A lockfile document. `Importer`, `Snapshot` and `Settings` are the shapes
/// of the parts the formats differ in. [`Lockfile`] holds the peer-suffixed ones,
/// and [`NextLockfile`] those of [the next format](crate::NEXT_LOCKFILE_MAJOR).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(bound(
    serialize = "Importer: Serialize + Sync, Snapshot: Serialize + Sync, Package: Serialize + Sync, \
                 Settings: Serialize",
    deserialize = "Importer: Deserialize<'de>, Snapshot: Deserialize<'de>, Package: Deserialize<'de>, \
                   Settings: Deserialize<'de>",
))]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the pnpm-lock.yaml format."
    )
)]
pub struct LockfileDocument<
    Importer = ProjectSnapshot,
    Snapshot = SnapshotEntry,
    Package = PackageMetadata,
    Settings = LockfileSettings,
> {
    pub lockfile_version: LockfileVersion<9>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,

    /// `catalogs:` snapshot, the resolved specifier + version for every
    /// catalog-referenced direct dependency. Sits between `settings` and
    /// `overrides` in the root-key order, so the field is declared here
    /// to serialize in the same position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalogs: Option<CatalogSnapshots>,

    /// `overrides` recorded by the install that wrote this lockfile.
    /// Kept in an [`IndexMap`] so the entries serialize in the order
    /// the user declared them; this map is **not** sorted (it is the
    /// one lockfile map left out of the root-key sort), so preserving
    /// insertion order is what keeps the lockfile byte-stable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<IndexMap<String, String>>,

    /// `packageExtensionsChecksum` recorded by the install that wrote
    /// this lockfile. Top-level in the v9 wire shape. On a subsequent
    /// install, drift between this value and the freshly-computed
    /// checksum of `Config::package_extensions` is what
    /// [`crate::check_lockfile_settings`] flags as outdated. `None`
    /// when no `packageExtensions` were configured at write time, the
    /// checksum short-circuits to nothing on empty input, so an empty
    /// `packageExtensions` round-trips identically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_extensions_checksum: Option<String>,

    /// `pnpmfileChecksum` recorded by the install that wrote this
    /// lockfile, the normalized-content hash of the project's
    /// `.pnpmfile.{cjs,mjs}` when it exports hooks. Top-level in the v9
    /// wire shape, serialized right after `packageExtensionsChecksum`
    /// in the root-key order. `None` when the project has no pnpmfile
    /// (or one without a `hooks` export), the key is omitted in that
    /// case.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pnpmfile_checksum: Option<String>,

    /// `ignoredOptionalDependencies`, which pnpm no longer reads or
    /// writes. Top-level in the v9 wire shape, **not** inside
    /// `settings`. A lockfile that records a non-empty list left out
    /// optional dependencies, so it is stale: see
    /// [`StalenessReason::RecordsIgnoredOptionalDependencies`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_optional_dependencies: Option<Vec<String>>,

    /// `patchedDependencies` recorded by the install that wrote this
    /// lockfile: each configured `patchedDependencies` key (e.g.
    /// `graceful-fs@4.2.11`) mapped to the SHA-256 hex digest of its
    /// patch file. Top-level in the v9 wire shape, sitting between
    /// `pnpmfileChecksum` and `importers` in the root-key order.
    /// A [`BTreeMap`] so the entries serialize sorted by key.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_patched_dependencies"
    )]
    pub patched_dependencies: Option<BTreeMap<String, String>>,

    #[serde(
        default,
        skip_serializing_if = "HashMap::is_empty",
        serialize_with = "crate::serialize_yaml::sorted_map"
    )]
    /// `importers` in today's format and `projects` in the next.
    #[serde(alias = "projects")]
    pub importers: HashMap<String, Importer>,

    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub packages: Option<HashMap<PackageKey, Package>>,

    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub snapshots: Option<HashMap<PackageKey, Snapshot>>,

    /// `time:`: the publish date of every direct dependency, recorded
    /// by a `resolutionMode: time-based` install. It is the fallback
    /// source of a package's publish date when the registry's
    /// abbreviated metadata carries none, so the cutoff a later
    /// time-based resolution derives stays the one this lockfile was
    /// written under. Sorted by key and pruned to the importers' direct
    /// dependencies on save (see [`crate::prune_time()`]), so it does not
    /// grow an entry per transitive package.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<BTreeMap<String, String>>,

    /// Top-level keys pnpm itself does not define, kept so a load/save
    /// round trip does not delete them.
    ///
    /// Tools that drive pnpm programmatically record their own state
    /// alongside the lockfile. Bit writes a `bit:` block listing the
    /// dependencies whose build scripts it has approved, and a lockfile
    /// rewrite that silently dropped it would lose that state on every
    /// install. Serialized last, after every key pnpm defines, which is
    /// where such a block already sits in the files pnpm's own consumers
    /// have written.
    #[serde(default, flatten, skip_serializing_if = "LockfileExtra::is_empty")]
    pub extra: LockfileExtra,
}

impl<Importer, Snapshot, Package, Settings>
    LockfileDocument<Importer, Snapshot, Package, Settings>
{
    /// Borrow the lockfile with `lockfileVersion` replaced for serialization,
    /// avoiding cloning the document maps.
    #[must_use]
    pub fn with_version(
        &self,
        lockfile_version: LockfileVersion<9>,
    ) -> LockfileWithVersion<'_, Importer, Snapshot, Package, Settings> {
        let LockfileDocument {
            lockfile_version: _,
            settings,
            catalogs,
            overrides,
            package_extensions_checksum,
            pnpmfile_checksum,
            ignored_optional_dependencies,
            patched_dependencies,
            importers,
            packages,
            snapshots,
            time,
            extra,
        } = self;
        LockfileWithVersion {
            lockfile_version,
            settings: settings.as_ref(),
            catalogs: catalogs.as_ref(),
            overrides: overrides.as_ref(),
            package_extensions_checksum: package_extensions_checksum.as_deref(),
            pnpmfile_checksum: pnpmfile_checksum.as_deref(),
            ignored_optional_dependencies: ignored_optional_dependencies.as_deref(),
            patched_dependencies: patched_dependencies.as_ref(),
            importers: crate::serialize_yaml::SortedMap(importers),
            packages: packages.as_ref().map(crate::serialize_yaml::SortedMap),
            snapshots: snapshots.as_ref().map(crate::serialize_yaml::SortedMap),
            time: time.as_ref(),
            extra,
        }
    }
}

/// Borrowed view of [`LockfileDocument`] that overrides `lockfileVersion` at serialization time.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[serde(bound(
    serialize = "Importer: Serialize + Sync, Snapshot: Serialize + Sync, Package: Serialize + Sync, \
                 Settings: Serialize",
))]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror the pnpm-lock.yaml format."
    )
)]
pub struct LockfileWithVersion<'a, Importer, Snapshot, Package, Settings> {
    lockfile_version: LockfileVersion<9>,
    #[serde(skip_serializing_if = "Option::is_none")]
    settings: Option<&'a Settings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    catalogs: Option<&'a CatalogSnapshots>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overrides: Option<&'a IndexMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    package_extensions_checksum: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pnpmfile_checksum: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ignored_optional_dependencies: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    patched_dependencies: Option<&'a BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "crate::serialize_yaml::SortedMap::is_empty")]
    importers: crate::serialize_yaml::SortedMap<'a, String, Importer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    packages: Option<crate::serialize_yaml::SortedMap<'a, PackageKey, Package>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshots: Option<crate::serialize_yaml::SortedMap<'a, PackageKey, Snapshot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<&'a BTreeMap<String, String>>,
    #[serde(flatten, skip_serializing_if = "LockfileExtra::is_empty")]
    extra: &'a LockfileExtra,
}

/// One lockfile's `packages:` and `snapshots:` maps, borrowed together.
///
/// The two are read as a pair everywhere they are read at all: a
/// snapshot names the wiring, the matching `packages` entry carries the
/// metadata for the same key. Passing them as one value is what keeps a
/// caller from pairing one lockfile's snapshots with another's
/// metadata, and it lets a phase that must be handed *the same* maps
/// twice (`CasPrefetch` derives a cache key per snapshot that
/// `CreateVirtualStore` then consumes) take one argument instead of
/// two that must agree.
#[derive(Debug, Default, Clone, Copy)]
pub struct LockfileEntries<'a> {
    pub packages: Option<&'a HashMap<PackageKey, PackageMetadata>>,
    pub snapshots: Option<&'a HashMap<PackageKey, SnapshotEntry>>,
}

impl<'a> From<&'a Lockfile> for LockfileEntries<'a> {
    fn from(lockfile: &'a Lockfile) -> Self {
        LockfileEntries {
            packages: lockfile.packages.as_ref(),
            snapshots: lockfile.snapshots.as_ref(),
        }
    }
}

impl<'a> LockfileEntries<'a> {
    /// Entries recorded by the previous install, including under `--force`.
    /// Consumers decide whether to reuse packages; cleanup always needs the
    /// previous dependency records. Empty when no current lockfile exists.
    pub fn of_previous_install(lockfile: Option<&'a Lockfile>) -> Self {
        lockfile.map(LockfileEntries::from).unwrap_or_default()
    }
}

impl Lockfile {
    const UNTRACKED_PNPMFILE_READ_PACKAGE_HOOK: &'static str = "untrackedPnpmfileReadPackageHook";

    /// Whether the lockfile was resolved without some optional dependencies,
    /// by an `ignoredOptionalDependencies` list. See
    /// [`Self::ignored_optional_dependencies`].
    #[must_use]
    pub fn records_ignored_optional_dependencies(&self) -> bool {
        self.ignored_optional_dependencies
            .as_ref()
            .is_some_and(|list| !list.is_empty())
    }

    #[must_use]
    pub fn untracked_pnpmfile_read_package_hook(&self) -> Option<bool> {
        self.extra
            .get(Self::UNTRACKED_PNPMFILE_READ_PACKAGE_HOOK)
            .and_then(serde_json::Value::as_bool)
    }

    pub fn set_untracked_pnpmfile_read_package_hook(&mut self, value: Option<bool>) {
        match value {
            Some(value) => {
                self.extra.insert(
                    Self::UNTRACKED_PNPMFILE_READ_PACKAGE_HOOK.to_string(),
                    serde_json::Value::Bool(value),
                );
            }
            None => {
                self.extra.shift_remove(Self::UNTRACKED_PNPMFILE_READ_PACKAGE_HOOK);
            }
        }
    }

    /// Base file name of the lockfile.
    pub const FILE_NAME: &str = "pnpm-lock.yaml";

    /// Base file name of the *current* lockfile written under the
    /// virtual store: `lock.yaml` records what was actually
    /// materialized in `node_modules/.pnpm`, as opposed to what the
    /// wanted lockfile asks for.
    pub const CURRENT_FILE_NAME: &str = "lock.yaml";

    /// The key used to refer to the root project inside `importers`.
    pub const ROOT_IMPORTER_KEY: &str = ".";

    /// Keep only the lockfile fields that seed a repairing resolution.
    pub fn prepare_for_fix(&mut self) {
        if let Some(packages) = self.packages.as_mut() {
            for metadata in packages.values_mut() {
                metadata.version = None;
                metadata.engines = None;
                metadata.cpu = None;
                metadata.os = None;
                metadata.libc = None;
                metadata.prepare = None;
                metadata.bundled_dependencies = None;
                metadata.peer_dependencies = None;
                metadata.peer_dependencies_meta = None;
            }
        }
        if let Some(snapshots) = self.snapshots.as_mut() {
            for snapshot in snapshots.values_mut() {
                snapshot.id = None;
                snapshot.transitive_peer_dependencies = None;
                snapshot.patched = None;
                snapshot.optional = false;
            }
        }
    }

    /// Convenience accessor for the root project's snapshot.
    #[must_use]
    pub fn root_project(&self) -> Option<&'_ ProjectSnapshot> {
        self.importers.get(Lockfile::ROOT_IMPORTER_KEY)
    }

    /// `true` when no importer in this lockfile records any dependency
    /// in any group. The result suppresses writing
    /// `node_modules/.pnpm/lock.yaml` for an install that resolved to
    /// zero packages. Upstream's `isEmptyLockfile` checks `specifiers`
    /// and `dependencies` only, but its in-memory `specifiers` map
    /// spans every dependency group; pacquet's v9-inline model leaves
    /// `specifiers` unpopulated, so the equivalent check here inspects
    /// all three group maps; otherwise a dev-only install would
    /// misread as empty and delete its current lockfile.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.importers
            .values()
            .all(|importer| {
                importer.specifiers.as_ref().is_none_or(HashMap::is_empty)
                    && importer.dependencies.as_ref().is_none_or(HashMap::is_empty)
                    && importer.dev_dependencies.as_ref().is_none_or(HashMap::is_empty)
                    && importer.optional_dependencies.as_ref().is_none_or(HashMap::is_empty)
            })
    }

    /// Defense-in-depth for pruned lockfiles (older `turbo prune --docker`,
    /// pre vercel/turborepo#12825): a peer-variant injected workspace
    /// snapshot whose base `packages:` entry was dropped is missing its
    /// inherited `resolution`. Reconstruct a directory resolution from
    /// the `file:` depPath so [`crate::PackageMetadata::resolution`]
    /// stays non-optional for downstream callers.
    pub fn reconstruct_missing_directory_resolutions(&mut self) {
        let Some(snapshots) = self.snapshots.as_ref() else { return };
        let to_insert: Vec<(PackageKey, DirectoryResolution)> = snapshots
            .keys()
            .filter_map(|snapshot_key| {
                let metadata_key = snapshot_key.without_peer();
                let packages = self.packages.as_ref();
                if packages.is_some_and(|p| p.contains_key(&metadata_key)) {
                    return None;
                }
                let VersionPart::File(path) = metadata_key.suffix.version() else { return None };
                if pnpm_local_spec::is_tarball_filename(path) {
                    return None;
                }
                let directory = path.clone();
                Some((metadata_key, DirectoryResolution { directory }))
            })
            .collect();
        if to_insert.is_empty() {
            return;
        }
        let packages = self.packages.get_or_insert_with(HashMap::new);
        for (key, directory_resolution) in to_insert {
            packages
                .entry(key)
                .or_insert_with(|| PackageMetadata {
                    specifiers: None,
                    resolution: LockfileResolution::Directory(directory_resolution),
                    version: None,
                    engines: None,
                    cpu: None,
                    os: None,
                    libc: None,
                    deprecated: None,
                    has_bin: None,
                    prepare: None,
                    bundled_dependencies: None,
                    peer_dependencies: None,
                    peer_dependencies_meta: None,
                });
        }
    }
}

/// Accepts both shapes a lockfile can carry for a `patchedDependencies`
/// entry: the bare patch-file hash pnpm writes today, and the
/// `{hash, path}` mapping pnpm 10 wrote. The mapping collapses to its
/// hash (the path is redundant, since patch paths come from the
/// project's `patchedDependencies` config) so a lockfile committed by
/// pnpm 10 installs unchanged and normalizes the next time it is saved.
pub(crate) fn deserialize_patched_dependencies<'de, Deser>(
    deserializer: Deser,
) -> Result<Option<BTreeMap<String, String>>, Deser::Error>
where
    Deser: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum PatchEntry {
        Hash(String),
        HashAndPath { hash: String },
    }

    let entries = Option::<BTreeMap<String, PatchEntry>>::deserialize(deserializer)?;
    Ok(entries.map(|entries| {
        entries
            .into_iter()
            .map(|(key, entry)| match entry {
                PatchEntry::Hash(hash) | PatchEntry::HashAndPath { hash } => (key, hash),
            })
            .collect()
    }))
}
