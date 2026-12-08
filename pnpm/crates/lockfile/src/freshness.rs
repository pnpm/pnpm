//! Verify a `pnpm-lock.yaml` is still up-to-date with the project's
//! `package.json` before a `--frozen-lockfile` install proceeds.
//!
//! Pacquet's frozen-lockfile path materializes `node_modules` from
//! whatever the lockfile says, on the assumption that the lockfile is
//! the contract between the user's manifest and the install. If the
//! manifest has drifted (deps added/removed/bumped without re-running
//! the resolver), pacquet installs the wrong shape of `node_modules`
//! and the drift goes undiagnosed.
//!
//! This module runs a per-importer structural comparison that returns
//! the first mismatch (if any) as a typed [`StalenessReason`]. The
//! frozen-lockfile dispatcher surfaces this as
//! `ERR_PNPM_OUTDATED_LOCKFILE`, which is the CI-correctness contract.

pub(crate) use manifest::auto_installed_peer_deps;
pub use manifest::satisfies_package_manifest;
pub use recorded_settings::{
    auto_install_peers_changed,
    exclude_links_from_lockfile_changed,
    recorded_add_missing_peer_types,
    recorded_dedupe_peers,
    recorded_inject_workspace_packages,
    recorded_peers_suffix_max_length,
    recorded_project_scoped_optional_peers,
};
pub use spec_diff::SpecDiff;

use crate::{
    Lockfile,
    ProjectSnapshot,
    RegistryContext,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
};
use derive_more::{
    Display,
    Error,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_local_spec::LocalSpec;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_parse_wanted_dependency::git_specifiers_are_equivalent;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    path::Path,
};

#[derive(Clone, Copy)]
pub struct LockfileSettingsCheck<'a> {
    pub catalogs: &'a Catalogs,
    pub overrides: Option<&'a HashMap<String, String>>,
    pub package_extensions_checksum: Option<&'a str>,
    pub ignored_optional_dependencies: Option<&'a [String]>,
    pub patched_dependencies: Option<&'a BTreeMap<String, String>>,
    pub integrity_target: crate::IntegrityTarget,
    /// Whether `projectScopedOptionalPeers` takes effect, that is, whether
    /// it and `dedupePeerDependents` are both on.
    pub project_scoped_optional_peers: bool,
    pub resolution: ResolutionSettingsCheck<'a>,
}

#[derive(Clone, Copy)]
pub struct ResolutionSettingsCheck<'a> {
    pub auto_install_peers: bool,
    pub dedupe_peers: bool,
    pub exclude_links_from_lockfile: bool,
    pub add_missing_peer_types: bool,
    pub inject_workspace_packages: bool,
    pub peers_suffix_max_length: u64,
    pub pnpmfile_checksum: PnpmfileChecksumCheck<'a>,
    /// The values `lockfile.includeResolutionSettings` records, or `None`
    /// when that setting is off and they go uncompared.
    pub resolution_settings: Option<&'a crate::ResolutionSettings>,
}

/// What [`check_lockfile_settings`] compares the lockfile's
/// `pnpmfileChecksum` against.
///
/// The value is not a plain config read: pnpm records a checksum only
/// when a loaded pnpmfile exports a `hooks` object, so computing it can
/// mean evaluating the pnpmfile. Callers that already know the
/// pnpmfiles are unchanged (or that have no pnpmfile to speak of)
/// say so with [`PnpmfileChecksumCheck::Skip`] instead of inventing a
/// value, since passing `Current(None)` would fail every install in a
/// project whose lockfile legitimately records one.
#[derive(Clone, Copy)]
pub enum PnpmfileChecksumCheck<'a> {
    /// The checksum the current install would record: the hash of the
    /// pnpmfiles that export hooks, `None` when none do.
    Current(Option<&'a str>),

    /// Leave `pnpmfileChecksum` uncompared.
    Skip,
}

/// Why an importer's lockfile entry doesn't satisfy the on-disk
/// `package.json`. A typed enum so callers can match on the
/// discriminant without parsing format strings, and tests can assert
/// against the shape rather than the wording.
#[derive(Debug, Display, Error, PartialEq)]
#[non_exhaustive]
pub enum StalenessReason {
    #[display("supportedArchitectures.resolve has changed")]
    ResolvePlatformsChanged,
    #[display("{package} has no locked download for required platform {platform}")]
    MissingRequiredPlatform { package: String, platform: String },
    #[display("ghReleaseTools has changed for {}", repositories.join(", "))]
    GhReleaseToolsChanged {
        #[error(not(source))]
        repositories: Vec<String>,
    },

    /// A catalog entry recorded in the lockfile's `catalogs:` snapshot
    /// no longer matches the current workspace catalog config. This is
    /// the first drift branch checked, surfaced when
    /// the catalog check fails.
    #[display("`catalogs` in the lockfile don't match the current config")]
    CatalogsChanged { lockfile: Option<crate::CatalogSnapshots>, config: Catalogs },

    #[display(
        "importer {importer:?} records {alias}@{version}, but its catalog records {expected}"
    )]
    InconsistentCatalogVersion {
        importer: String,
        alias: String,
        version: String,
        expected: String,
    },

    /// The lockfile has no `importers["."]` (or whatever id) entry,
    /// so we can't even start the comparison.
    #[display(r#"the lockfile has no `importers["{importer_id}"]` entry"#)]
    NoImporter { importer_id: String },

    /// The lockfile records an importer for a workspace project that
    /// no longer exists. Only reported for an unfiltered install of the
    /// whole workspace, where the project list is the complete one.
    #[display(r#"the lockfile records `importers["{importer_id}"]`, but no such project exists"#)]
    RemovedImporter { importer_id: String },

    /// The lockfile records an importer whose project directory exists
    /// but holds no project manifest, so the project cannot be installed.
    /// An absent or empty directory is not reported: a build context may
    /// leave unneeded projects out, and git leaves an uninitialized
    /// submodule's directory empty.
    #[display(
        r#"the lockfile records `importers["{importer_id}"]`, but that project's directory has no package.json"#
    )]
    ImporterWithoutManifest { importer_id: String },

    /// The flat union of `dependencies ∪ devDependencies ∪
    /// optionalDependencies` from the manifest doesn't match the
    /// per-dep specifiers recorded in the importer entry: the
    /// specifiers in the lockfile don't match the specifiers in
    /// package.json.
    #[display("specifiers in the lockfile don't match specifiers in package.json:{_0}")]
    SpecifiersDiffer(#[error(not(source))] SpecDiff),

    /// `publishDirectory` on the importer entry doesn't match
    /// `publishConfig.directory` on the manifest.
    #[display(
        "`publishDirectory` in the lockfile ({lockfile:?}) doesn't match `publishConfig.directory` in package.json ({manifest:?})"
    )]
    PublishDirectoryMismatch { lockfile: Option<String>, manifest: Option<String> },

    /// Whether workspace links use `publishDirectory` differs from the
    /// manifest's effective `publishConfig.linkDirectory` value.
    #[display(
        r#""linkDirectory" in the lockfile ({lockfile}) doesn't match "publishConfig.linkDirectory" in package.json ({manifest})"#
    )]
    LinkDirectoryMismatch { lockfile: bool, manifest: bool },

    /// `dependenciesMeta` on the importer doesn't match
    /// `dependenciesMeta` on the manifest.
    #[display(
        "importer dependencies meta ({lockfile}) doesn't match package manifest dependencies meta ({manifest})"
    )]
    DependenciesMetaMismatch { lockfile: String, manifest: String },

    /// The recorded specifier for one dep diverges from the manifest's
    /// specifier for the same dep.
    #[display(
        "importer {field}.{name} specifier {lockfile:?} doesn't match package manifest specifier ({manifest:?})"
    )]
    DepSpecifierMismatch { field: &'static str, name: String, lockfile: String, manifest: String },

    /// A semver resolution recorded for a direct dependency no longer
    /// satisfies its unchanged manifest range. This catches a broken
    /// lockfile whose specifier map still agrees with `package.json`.
    #[display(
        "the importer resolution is broken at dependency {name:?}: version {version:?} doesn't satisfy range {range:?}"
    )]
    ResolutionDoesNotSatisfy { name: String, version: String, range: String },

    /// A `packages:` key is not the one the registry configuration writes
    /// for its package: the registry it resolved from declares a prefix the
    /// key does not carry. See [`RegistryContext::rekeyed`].
    #[display("the lockfile records `{key}`, which the registries setting now keys as `{current}`")]
    OutdatedRegistryKey { key: String, current: String },

    /// A plain `packages:` key resolved from a registry its scope no longer
    /// routes to. See [`RegistryContext::moved_registry`].
    #[display(
        "the lockfile records `{key}` from {from}, which the registries setting now routes to {to}"
    )]
    MovedRegistryRoute { key: String, from: String, to: String },

    /// The lockfile's `ignoredOptionalDependencies` (sorted) differs
    /// from the current install's `Config::ignored_optional_dependencies`
    /// (sorted). Both values are returned sorted so
    /// the error message reads stably in CI logs.
    #[display(
        "`ignoredOptionalDependencies` in the lockfile ({lockfile:?}) doesn't match the current config ({config:?})"
    )]
    IgnoredOptionalDependenciesChanged { lockfile: Vec<String>, config: Vec<String> },

    /// The lockfile's `overrides` map doesn't match the current
    /// install's `Config::overrides`. Both
    /// values are normalized into a `BTreeMap` so the comparison is
    /// order-insensitive (an absent map equals an empty one), and the
    /// rendered error reads stably.
    #[display(
        "`overrides` in the lockfile ({lockfile:?}) doesn't match the current config ({config:?})"
    )]
    OverridesChanged { lockfile: BTreeMap<String, String>, config: BTreeMap<String, String> },

    /// The lockfile's `settings.injectWorkspacePackages` differs from
    /// the current install's `Config::inject_workspace_packages`. The
    /// gate normalizes both sides to a boolean so an absent setting
    /// equals an explicit `false`.
    #[display(
        "`injectWorkspacePackages` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    InjectWorkspacePackagesChanged { lockfile: bool, config: bool },

    /// The hash the lockfile's package tarball entries pin, its
    /// `settings.integrityTarget`, differs from `lockfile.integrityTarget`.
    #[display(
        "`integrityTarget` in the lockfile ({lockfile:?}) doesn't match the current config ({config:?})"
    )]
    IntegrityTargetChanged { lockfile: crate::IntegrityTarget, config: crate::IntegrityTarget },

    /// `settings.peersSuffixMaxLength` in the lockfile differs from
    /// the value the current install would use. An unset field in the
    /// lockfile is treated as the default, so drift is "recorded
    /// value (or default) doesn't equal the current config's value".
    #[display(
        "`peersSuffixMaxLength` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    PeersSuffixMaxLengthChanged { lockfile: u64, config: u64 },

    /// The lockfile's `packageExtensionsChecksum` doesn't match the
    /// checksum derived from the current install's
    /// `Config::package_extensions`. Both values are
    /// the prefixed `sha256-…` strings the writer emits.
    #[display(
        "`packageExtensionsChecksum` in the lockfile ({lockfile:?}) doesn't match the current config ({config:?})"
    )]
    PackageExtensionsChecksumChanged { lockfile: Option<String>, config: Option<String> },

    /// The lockfile's `patchedDependencies` (key → patch-file hash)
    /// doesn't match the map the current install would write. A
    /// changed patch file changes its hash here, which is what catches an
    /// edited patch whose `(patch_hash=...)` depPath suffix would otherwise
    /// go stale. Both values are normalized into a `BTreeMap` so the
    /// comparison is order-insensitive.
    #[display(
        "`patchedDependencies` in the lockfile ({lockfile:?}) doesn't match the current config ({config:?})"
    )]
    PatchedDependenciesChanged {
        lockfile: BTreeMap<String, String>,
        config: BTreeMap<String, String>,
    },

    /// The lockfile's `(patch_hash=...)` depPath suffixes disagree with its
    /// own `patchedDependencies` map. Unlike every other reason here this
    /// one is not drift against the config; it is the lockfile
    /// contradicting itself, which only a hand edit or an incorrectly
    /// resolved merge conflict produces. See
    /// [`check_patched_dep_paths`](crate::check_patched_dep_paths).
    #[display(
        "`patchedDependencies` in the lockfile doesn't match its own `(patch_hash=...)` dependency paths"
    )]
    InconsistentPatchHashes,

    /// The lockfile's `(patch_hash=...)` segments could not be checked against
    /// its `patchedDependencies` at all, because the version or the patch set
    /// one of them needs is missing. Distinct from
    /// [`StalenessReason::InconsistentPatchHashes`]: nothing was shown to
    /// disagree, but nothing was shown to agree either, so the lockfile cannot
    /// be installed from unverified.
    #[display(
        "`patchedDependencies` in the lockfile cannot be checked against its own `(patch_hash=...)` dependency paths"
    )]
    UncheckablePatchHashes,

    /// The lockfile's `settings.autoInstallPeers` differs from the
    /// current install's `Config::auto_install_peers`. Only checked when
    /// the lockfile records a `settings` block, which is the only place
    /// the value it was written under is preserved.
    #[display(
        "`autoInstallPeers` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    AutoInstallPeersChanged { lockfile: bool, config: bool },

    /// The lockfile's `settings.dedupePeers` differs from the current
    /// install's `Config::dedupe_peers`. The key is written only while
    /// the setting is on, so both sides normalize to a boolean and an
    /// absent key equals `false`.
    #[display(
        "`dedupePeers` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    DedupePeersChanged { lockfile: bool, config: bool },

    /// The lockfile's `settings.addMissingPeerTypes` differs from the
    /// current install's `Config::add_missing_peer_types`. Normalized like
    /// [`Self::DedupePeersChanged`].
    #[display(
        "`addMissingPeerTypes` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    AddMissingPeerTypesChanged { lockfile: bool, config: bool },

    /// The lockfile's `settings.projectScopedOptionalPeers` differs from
    /// whether the setting takes effect in the current install. Normalized
    /// like [`Self::DedupePeersChanged`].
    #[display(
        "`projectScopedOptionalPeers` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    ProjectScopedOptionalPeersChanged { lockfile: bool, config: bool },

    /// The lockfile's `settings.excludeLinksFromLockfile` differs from
    /// the current install's `Config::exclude_links_from_lockfile`. The
    /// setting decides whether `link:` deps are recorded at all, so a
    /// flip invalidates every importer snapshot. Like
    /// [`Self::AutoInstallPeersChanged`], only checked when the lockfile
    /// records a `settings` block.
    #[display(
        "`excludeLinksFromLockfile` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    ExcludeLinksFromLockfileChanged { lockfile: bool, config: bool },

    /// The lockfile's `pnpmfileChecksum` doesn't match the checksum the
    /// current install would record: a pnpmfile was added, edited, or
    /// removed since the lockfile was written, so the manifests the
    /// recorded resolution was built from are no longer the ones this
    /// install would see. Both values are the prefixed `sha256-…`
    /// strings, absent when no pnpmfile exports hooks.
    #[display(
        "`pnpmfileChecksum` in the lockfile ({lockfile:?}) doesn't match the current pnpmfile ({config:?})"
    )]
    PnpmfileChecksumChanged { lockfile: Option<String>, config: Option<String> },

    /// A setting `lockfile.includeResolutionSettings` records differs from
    /// the current config. An unrecorded value counts as different, so
    /// turning that setting on re-resolves the lockfile once.
    #[display(
        "`{setting}` in the lockfile ({lockfile}) doesn't match the current config ({config})"
    )]
    ResolutionSettingChanged { setting: crate::ResolutionSetting, lockfile: String, config: String },

    /// A local directory or injected workspace dependency has changed
    /// on disk (its dependencies were added, removed, or updated).
    #[display("local dependency {name:?} at {path:?} is outdated")]
    LocalDependencyOutdated { name: String, path: String },
}

impl StalenessReason {
    /// The name of the drifted setting, or `None` when the drift is
    /// between the lockfile and `package.json` rather than between the
    /// lockfile and the configuration.
    ///
    /// pnpm reports the two classes differently: settings drift is an
    /// `ERR_PNPM_LOCKFILE_CONFIG_MISMATCH` naming the field, manifest
    /// drift an `ERR_PNPM_OUTDATED_LOCKFILE` spelling out the diff. The
    /// names returned here are the ones pnpm's
    /// `getOutdatedLockfileSetting` reports, so an error message quotes
    /// the same field either stack produced it.
    #[must_use]
    pub fn setting_name(&self) -> Option<&'static str> {
        match self {
            StalenessReason::ResolvePlatformsChanged => Some("supportedArchitectures.resolve"),
            StalenessReason::MissingRequiredPlatform { .. } => None,
            StalenessReason::CatalogsChanged { .. } => Some("catalogs"),
            StalenessReason::OverridesChanged { .. } => Some("overrides"),
            StalenessReason::PackageExtensionsChecksumChanged { .. }
            | StalenessReason::PnpmfileChecksumChanged { .. }
            | StalenessReason::GhReleaseToolsChanged { .. } => self.hashed_setting_name(),
            StalenessReason::IgnoredOptionalDependenciesChanged { .. } => {
                Some("ignoredOptionalDependencies")
            }
            StalenessReason::PatchedDependenciesChanged { .. } => Some("patchedDependencies"),
            StalenessReason::AutoInstallPeersChanged { .. }
            | StalenessReason::DedupePeersChanged { .. }
            | StalenessReason::AddMissingPeerTypesChanged { .. }
            | StalenessReason::ProjectScopedOptionalPeersChanged { .. }
            | StalenessReason::ExcludeLinksFromLockfileChanged { .. }
            | StalenessReason::PeersSuffixMaxLengthChanged { .. }
            | StalenessReason::InjectWorkspacePackagesChanged { .. }
            | StalenessReason::IntegrityTargetChanged { .. } => self.settings_block_key(),
            StalenessReason::ResolutionSettingChanged { setting, .. } => {
                Some(setting.lockfile_key())
            }
            // Not a setting: the lockfile disagrees with itself rather than
            // with any configured value, so it gets its own error rather
            // than the config-mismatch one.
            StalenessReason::InconsistentPatchHashes
            | StalenessReason::InconsistentCatalogVersion { .. }
            | StalenessReason::UncheckablePatchHashes
            | StalenessReason::NoImporter { .. }
            | StalenessReason::RemovedImporter { .. }
            | StalenessReason::ImporterWithoutManifest { .. }
            | StalenessReason::SpecifiersDiffer(_)
            | StalenessReason::PublishDirectoryMismatch { .. }
            | StalenessReason::LinkDirectoryMismatch { .. }
            | StalenessReason::DependenciesMetaMismatch { .. }
            | StalenessReason::DepSpecifierMismatch { .. }
            | StalenessReason::ResolutionDoesNotSatisfy { .. }
            | StalenessReason::OutdatedRegistryKey { .. }
            | StalenessReason::MovedRegistryRoute { .. }
            | StalenessReason::LocalDependencyOutdated { .. } => None,
        }
    }
}

/// Verify that lockfile-level settings the install pipeline reads
/// from `pnpm-workspace.yaml` haven't drifted since the lockfile was
/// written: `catalogs`, `overrides`, `packageExtensionsChecksum`,
/// `ignoredOptionalDependencies`, `patchedDependencies`,
/// `pnpmfileChecksum`, and the relevant `settings.*` keys (umbrella
/// [#434] slice 7).
///
/// Drift in any of these settings would otherwise require a full
/// resolution; pacquet has no resolver, so the matching action is to
/// abort the frozen install with `OutdatedLockfile`. The fields are
/// compared in the order pnpm's `getOutdatedLockfileSetting` compares
/// them, because only the *first* drifted field is reported and both
/// stacks must name the same one.
///
/// [#434]: https://github.com/pnpm/pacquet/issues/434
pub fn check_lockfile_settings(
    lockfile: &Lockfile,
    check: LockfileSettingsCheck<'_>,
) -> Result<(), StalenessReason> {
    check_recorded_config(lockfile, &check)?;
    check_recorded_settings(lockfile, &check.resolution)?;
    check_integrity_target(lockfile, check.integrity_target)?;
    check_project_scoped_optional_peers(lockfile, check.project_scoped_optional_peers)?;
    if let Some(catalogs) = &lockfile.catalogs {
        for (importer, snapshot) in &lockfile.importers {
            if let Some((alias, version, entry)) =
                crate::catalog_snapshots::inconsistent_catalog_dependency(snapshot, Some(catalogs))
            {
                return Err(StalenessReason::InconsistentCatalogVersion {
                    importer: importer.clone(),
                    alias: alias.to_string(),
                    version,
                    expected: entry.version.clone(),
                });
            }
        }
    }

    check_patched_dep_paths(lockfile)
}

/// Every `packages:` key must be the one the registry configuration writes
/// for its package (see [`RegistryContext::rekeyed`]), so that a resolving
/// install merges the entries an older pnpm, or an older registry
/// configuration, keyed apart. A frozen install does not run this: it
/// installs what the lockfile records, keys included.
///
/// Reports the smallest outdated key, so the reason is stable across runs.
pub fn check_lockfile_registry_keys(
    lockfile: &Lockfile,
    registries: &RegistryContext,
) -> Result<(), StalenessReason> {
    let Some(packages) = lockfile.packages.as_ref() else {
        return Ok(());
    };
    let outdated = packages
        .keys()
        .filter_map(|key| {
            registries
                .rekeyed(key)
                .map(|current| (key.to_string(), current))
        })
        .min_by(|(left, _), (right, _)| left.cmp(right));
    match outdated {
        Some((key, current)) => {
            Err(StalenessReason::OutdatedRegistryKey { key, current: current.to_string() })
        }
        None => Ok(()),
    }
}

/// A plain `packages:` key names no registry, so the one its package
/// resolved from is what the workspace state recorded
/// ([`RegistryContext::locked_registries`]). When the key's scope routes
/// elsewhere now, the recorded integrity and the recorded children belong to
/// the old registry, so a resolving install resolves the package again from
/// the new one. A frozen install does not run this: it installs what the
/// lockfile records.
///
/// Reports the smallest moved key, so the reason is stable across runs.
pub fn check_lockfile_registry_routes(
    lockfile: &Lockfile,
    registries: &RegistryContext,
) -> Result<(), StalenessReason> {
    if registries.locked_registries.is_none() {
        return Ok(());
    }
    let Some(packages) = lockfile.packages.as_ref() else {
        return Ok(());
    };
    let moved = packages
        .keys()
        .filter_map(|key| {
            registries
                .moved_registry(key)
                .map(|(from, to)| (key.to_string(), from, to))
        })
        .min_by(|(left, _, _), (right, _, _)| left.cmp(right));
    match moved {
        Some((key, from, to)) => Err(StalenessReason::MovedRegistryRoute {
            key,
            from: from.to_string(),
            to: to.to_string(),
        }),
        None => Ok(()),
    }
}

/// The part of [`check_lockfile_settings`] that decides what a build of the
/// locked packages produces: the patches. A run that builds the locked
/// packages without resolving or linking them, like pnpm's `rebuild`, needs
/// nothing else to match.
pub fn check_lockfile_patches(
    lockfile: &Lockfile,
    patched_dependencies: Option<&BTreeMap<String, String>>,
) -> Result<(), StalenessReason> {
    check_recorded_patches(lockfile, patched_dependencies)?;
    check_patched_dep_paths(lockfile)
}

/// Settings that govern the content fetched from an already resolved lockfile.
pub fn check_fetch_settings(
    lockfile: &Lockfile,
    patched_dependencies: Option<&BTreeMap<String, String>>,
    integrity_target: crate::IntegrityTarget,
) -> Result<(), StalenessReason> {
    check_lockfile_patches(lockfile, patched_dependencies)?;
    check_integrity_target(lockfile, integrity_target)
}

fn check_patched_dep_paths(lockfile: &Lockfile) -> Result<(), StalenessReason> {
    match crate::check_patched_dep_paths(lockfile) {
        crate::PatchedDepPathsStatus::Stale => Err(StalenessReason::InconsistentPatchHashes),
        crate::PatchedDepPathsStatus::Indeterminate => Err(StalenessReason::UncheckablePatchHashes),
        crate::PatchedDepPathsStatus::UpToDate => Ok(()),
    }
}

/// The config inputs the lockfile records verbatim: catalogs, overrides,
/// package extensions, ignored optional dependencies and patches.
fn check_recorded_config(
    lockfile: &Lockfile,
    check: &LockfileSettingsCheck<'_>,
) -> Result<(), StalenessReason> {
    if !all_catalogs_are_up_to_date(check.catalogs, lockfile.catalogs.as_ref()) {
        return Err(StalenessReason::CatalogsChanged {
            lockfile: lockfile.catalogs.clone(),
            config: check.catalogs.clone(),
        });
    }

    check_overrides(lockfile, check.overrides)?;

    if lockfile.package_extensions_checksum.as_deref() != check.package_extensions_checksum {
        return Err(StalenessReason::PackageExtensionsChecksumChanged {
            lockfile: lockfile.package_extensions_checksum.clone(),
            config: check.package_extensions_checksum.map(str::to_string),
        });
    }

    let mut lockfile_set: Vec<String> =
        lockfile.ignored_optional_dependencies.clone().unwrap_or_default();
    let mut config_set: Vec<String> = check.ignored_optional_dependencies
        .unwrap_or(&[])
        .to_vec();
    lockfile_set.sort();
    config_set.sort();
    if lockfile_set != config_set {
        return Err(StalenessReason::IgnoredOptionalDependenciesChanged {
            lockfile: lockfile_set,
            config: config_set,
        });
    }

    check_recorded_patches(lockfile, check.patched_dependencies)
}

fn check_recorded_patches(
    lockfile: &Lockfile,
    patched_dependencies: Option<&BTreeMap<String, String>>,
) -> Result<(), StalenessReason> {
    let empty_patches: BTreeMap<String, String> = BTreeMap::new();
    let lockfile_patches = lockfile.patched_dependencies.as_ref().unwrap_or(&empty_patches);
    let config_patches = patched_dependencies.unwrap_or(&empty_patches);
    if lockfile_patches != config_patches {
        return Err(StalenessReason::PatchedDependenciesChanged {
            lockfile: lockfile_patches.clone(),
            config: config_patches.clone(),
        });
    }
    Ok(())
}

fn check_overrides(
    lockfile: &Lockfile,
    config_overrides: Option<&HashMap<String, String>>,
) -> Result<(), StalenessReason> {
    let lockfile_overrides: BTreeMap<String, String> = lockfile.overrides
        .as_ref()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    let config_overrides: BTreeMap<String, String> = config_overrides
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !overrides_are_equivalent(&lockfile_overrides, &config_overrides) {
        return Err(StalenessReason::OverridesChanged {
            lockfile: lockfile_overrides,
            config: config_overrides,
        });
    }
    Ok(())
}

fn overrides_are_equivalent(
    lockfile_overrides: &BTreeMap<String, String>,
    config_overrides: &BTreeMap<String, String>,
) -> bool {
    lockfile_overrides.len() == config_overrides.len()
        && lockfile_overrides
            .iter()
            .zip(config_overrides)
            .all(|((lockfile_selector, lockfile_value), (config_selector, config_value))| {
                lockfile_selector == config_selector
                    && override_values_are_equivalent(lockfile_value, config_value)
            })
}

/// Two spellings of a local path override are equivalent when they name
/// the same location once lexically normalized, as the install resolves
/// them. Both are written relative to the same directory, so they are
/// anchored at an empty base, which keeps a relative path relative.
fn override_values_are_equivalent(lockfile_value: &str, config_value: &str) -> bool {
    lockfile_value == config_value
        || local_override_target(lockfile_value)
            .is_some_and(|target| local_override_target(config_value) == Some(target))
}

fn local_override_target(value: &str) -> Option<LocalSpec> {
    let base_dir = Path::new("");
    LocalSpec::parse_filesystem(value, base_dir)
        .or_else(|| LocalSpec::parse_workspace_path(value, base_dir))
}

fn all_catalogs_are_up_to_date(
    catalogs_config: &Catalogs,
    snapshot: Option<&crate::CatalogSnapshots>,
) -> bool {
    snapshot
        .iter()
        .flat_map(|catalogs| catalogs.iter())
        .all(|(catalog_name, catalog)| {
            catalog
                .iter()
                .all(|(alias, entry)| {
                    catalogs_config
                        .get(catalog_name)
                        .and_then(|catalog| catalog.get(alias))
                        .is_some_and(|specifier| {
                            dependency_specifiers_equal(&entry.specifier, specifier)
                        })
                })
        })
}

#[cfg(test)]
mod tests;

mod manifest;
mod recorded_settings;
mod spec_diff;

use manifest::dependency_specifiers_equal;
use recorded_settings::{
    check_integrity_target,
    check_project_scoped_optional_peers,
    check_recorded_settings,
};
