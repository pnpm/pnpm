//! Reuse gate: decide whether the prior lockfile already satisfies a
//! wanted dependency, so the tree walker can reuse its recorded
//! resolution + subtree instead of re-resolving from the registry.
//! See `pnpm/plans/LOCKFILE_RESOLUTION_REUSE.md`.

pub use registry_range::locked_child_admits;
pub(crate) use registry_range::{
    any_locked_key_admits,
    locked_key_is_current,
};

mod locked_version;
mod registry_range;
mod synthesized_manifest;

use locked_version::{
    admits_locked_version,
    runtime_child_admits,
};
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
    LockfileEntries,
    LockfileResolution,
    PkgName,
    PkgNameVer,
    PkgNameVerPeer,
    ProjectSnapshot,
    RegistryContext,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
    TarballResolution,
    TarballUrlOptions,
    VersionPart,
    npm_tarball_url,
    pick_registry_for_package,
    registry_server_type,
    revision_registry_tarball_url,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_parse_wanted_dependency::git_specifiers_are_equivalent;
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    PkgResolutionId,
    ResolveResult,
    is_valid_semver_range,
};
use serde_json::Value;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    sync::Arc,
};
use synthesized_manifest::synthesize_manifest;

/// The `currentPkg` payload for re-resolving `key`'s edge: the prior
/// lockfile entry shaped into what the resolver expects.
pub(crate) fn current_pkg_from_lockfile(
    lockfile: &Lockfile,
    key: &PkgNameVerPeer,
    registry_context: &RegistryContext,
) -> Option<CurrentPkg> {
    let metadata_key = key.without_peer();
    let metadata = lockfile.packages.as_ref()?.get(&metadata_key)?;
    let name = metadata_key.name.to_string();
    let registry_qualified = metadata_key.suffix.registry_qualified();
    let version = metadata.version
        .clone()
        .or_else(|| metadata_key.suffix.version_semver().map(ToString::to_string))
        .or_else(|| metadata_key.suffix.crate_version().map(ToString::to_string))
        .or_else(|| registry_qualified.map(|(_, version)| version.to_string()));
    let resolution = current_resolution(metadata, &metadata_key, registry_context)?;
    let mut manifest_val = synthesize_manifest(&metadata_key.name, version.as_deref(), metadata);
    attach_locked_dependencies(&mut manifest_val, lockfile, key);
    let published_at = lockfile.time
        .as_ref()
        .and_then(|time| time.get(&metadata_key.to_string()))
        .cloned();
    Some(CurrentPkg {
        id: PkgResolutionId::from(metadata_key.to_string()),
        name: Some(name),
        version,
        resolution,
        published_at,
        manifest: Some(Arc::new(manifest_val)),
    })
}

/// The prior snapshot key recorded for child edge `alias` under
/// `snapshot`'s dependency maps, when the recorded version still
/// satisfies `bare_specifier` or the specifier names the exact locked Git
/// revision. A bare range names the package `alias` itself, so a ref recorded
/// as an `npm:` alias of another package never satisfies it.
/// [`locked_key_is_current`] checks whether the configuration still writes
/// this key before reusing a subtree.
pub(crate) fn prior_child_key(
    lockfile: Option<&Lockfile>,
    snapshot: &SnapshotEntry,
    alias: &str,
    bare_specifier: &str,
    registries: &RegistryContext,
) -> Option<PkgNameVerPeer> {
    let name: PkgName = alias.parse().ok()?;
    let dep_ref = snapshot.dependencies
        .as_ref()
        .and_then(|deps| deps.get(&name))
        .or_else(|| {
            snapshot.optional_dependencies
                .as_ref()
                .and_then(|deps| deps.get(&name))
        })?;
    let key = dep_ref.resolve(&name)?;
    if matches!(key.suffix.version(), VersionPart::NonSemver(locator) if locator == bare_specifier)
        && lockfile
            .and_then(|lockfile| {
                lockfile.packages
                    .as_ref()?
                    .get(&key.without_peer())
            })
            .is_some_and(|metadata| {
                matches!(reusable_resolution(&metadata.resolution), Some(ReusableResolution::Git))
            })
    {
        return Some(key);
    }
    runtime_child_admits(&key, bare_specifier)
        .or_else(|| locked_child_admits(&name, &key, bare_specifier, registries))?
        .then_some(key)
}

/// The snapshot key the prior lockfile binds peer `alias` to, for a peer
/// hoisted to importer `importer_id` at `bare_specifier`. Only snapshots the
/// importer reaches count. `None` unless every one of them that binds
/// `alias` as its own peer, at a version admitting `bare_specifier`, binds
/// the same package. Variants of that package that differ only in their own
/// peers agree, and the least key is returned.
pub(crate) fn locked_peer_binding_key(
    lockfile: &Lockfile,
    importer_id: &str,
    (alias, bare_specifier): (&str, &str),
    registries: &RegistryContext,
) -> Option<PkgNameVerPeer> {
    let name: PkgName = alias.parse().ok()?;
    let snapshots = lockfile.snapshots.as_ref()?;
    let entries = LockfileEntries::from(lockfile);
    let mut bound: Option<PkgNameVerPeer> = None;
    for key in importer_closure(lockfile, importer_id)? {
        let Some(child) =
            prior_child_key(Some(lockfile), &snapshots[&key], alias, bare_specifier, registries)
        else {
            continue;
        };
        if !entries.own_peer_bindings(&key).binds(&name) {
            continue;
        }
        bound = match bound {
            None => Some(child),
            Some(existing) if !same_package(&existing, &child) => return None,
            Some(existing) => Some(std::cmp::min_by_key(existing, child, ToString::to_string)),
        };
    }
    bound
}

/// Whether two snapshot keys name the same package artifact: one version,
/// registry, and patch, whatever peers each variant binds.
fn same_package(left: &PkgNameVerPeer, right: &PkgNameVerPeer) -> bool {
    left.without_peer() == right.without_peer()
        && left.suffix.patch_group() == right.suffix.patch_group()
}

/// The snapshot keys importer `importer_id` reaches through its dependencies
/// and their snapshots' `dependencies` and `optionalDependencies`.
fn importer_closure(lockfile: &Lockfile, importer_id: &str) -> Option<HashSet<PkgNameVerPeer>> {
    let snapshots = lockfile.snapshots.as_ref()?;
    let importer = lockfile.importers.get(importer_id)?;
    let mut queue: Vec<PkgNameVerPeer> = importer
        .dependencies_by_groups([
            DependencyGroup::Prod,
            DependencyGroup::Optional,
            DependencyGroup::Dev,
        ])
        .filter_map(|(alias, spec)| spec.version.resolved_key(alias))
        .collect();
    let mut reached = HashSet::new();
    while let Some(key) = queue.pop() {
        let Some(snapshot) = snapshots.get(&key) else { continue };
        if !reached.insert(key) {
            continue;
        }
        queue.extend(
            [snapshot.dependencies.as_ref(), snapshot.optional_dependencies.as_ref()]
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|(child, reference)| reference.resolve(child)),
        );
    }
    Some(reached)
}

/// The snapshot key (`snapshots:` / `packages:` map key) the prior
/// lockfile resolved `alias` to in importer `importer_id`, when the
/// recorded resolution still satisfies the manifest's `bare_specifier`.
///
/// Registry entries use semver satisfaction. Git entries require the same
/// selector (allowing equivalent hosted-repository spellings) so moving refs
/// keep their locked commit during unrelated dependency changes. Local
/// directories and tarballs require an unchanged specifier.
pub(crate) fn reusable_importer_dep(
    lockfile: &Lockfile,
    importer_id: &str,
    alias: &str,
    bare_specifier: &str,
    registries: &RegistryContext,
) -> Option<PkgNameVerPeer> {
    let name: PkgName = alias.parse().ok()?;
    let spec = importer_dep(lockfile.importers.get(importer_id)?, &name)?;
    let key = spec.version.resolved_key(&name)?;
    let metadata = lockfile.packages
        .as_ref()?
        .get(&key.without_peer())?;
    if matches!(reusable_resolution(&metadata.resolution), Some(ReusableResolution::Git))
        && (spec.specifier == bare_specifier
            || git_specifiers_are_equivalent(&spec.specifier, bare_specifier))
    {
        return Some(key);
    }
    if (matches!(spec.version, ImporterDepVersion::File(_))
        || matches!(metadata.resolution, LockfileResolution::Directory(_)))
        && (spec.specifier == bare_specifier
            || pnpm_local_spec::normalize_specifier(&spec.specifier)
                == pnpm_local_spec::normalize_specifier(bare_specifier))
    {
        return Some(key);
    }
    admits_locked_version(spec, (&name, &key), bare_specifier, registries)?.then_some(key)
}

/// The `packages:` key of the version the lockfile's `catalogs:` snapshot
/// records for `alias` in `catalog`. `None` unless the snapshot recorded
/// `bare_specifier`, a plain semver range the version satisfies, and the
/// lockfile holds that package.
pub(crate) fn locked_catalog_key(
    lockfile: &Lockfile,
    (catalog, alias): (&str, &str),
    bare_specifier: &str,
    registries: &RegistryContext,
) -> Option<PkgNameVerPeer> {
    let entry = lockfile.catalogs
        .as_ref()?
        .get(catalog)?
        .get(alias)?;
    if entry.specifier != bare_specifier || !is_valid_semver_range(bare_specifier) {
        return None;
    }
    let key: PkgNameVerPeer = format!("{alias}@{}", entry.version).parse().ok()?;
    key.suffix.registry_version()?;
    if !locked_child_admits(&key.name, &key, bare_specifier, registries).unwrap_or(false) {
        return None;
    }
    lockfile.packages
        .as_ref()?
        .contains_key(&key)
        .then_some(key)
}

/// The recorded resolution for `name` across the importer's prod /
/// optional / dev dependency maps.
pub(crate) fn importer_dep<'a>(
    importer: &'a ProjectSnapshot,
    name: &PkgName,
) -> Option<&'a ResolvedDependencySpec> {
    importer.dependencies
        .as_ref()
        .and_then(|deps| deps.get(name))
        .or_else(|| {
            importer.optional_dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
        })
        .or_else(|| {
            importer.dev_dependencies
                .as_ref()
                .and_then(|deps| deps.get(name))
        })
}

/// Synthesize the [`ResolveResult`] a fresh resolve of `key` would have
/// produced, reading the recorded resolution + manifest metadata out of
/// the prior lockfile instead of hitting the registry or git remote.
///
/// Registry tarballs, git resolutions, and git-hosted tarballs contain all
/// required resolution and manifest metadata in `lockfile.packages`.
/// Directory, binary, variations, custom, and arbitrary remote-tarball
/// resolutions fall through because the lockfile does not capture enough
/// resolver state to reproduce them safely.
///
/// The synthesized result reproduces the node shape a fresh resolve
/// yields:
///
/// * Registry `id` / `name_ver` use the peer-stripped `name@version`; git
///   results retain their URL-shaped lockfile key and have no `name_ver`.
/// * `resolution` is cloned from [`pnpm_lockfile::PackageMetadata`]
///   so the recorded integrity carries forward.
/// * `manifest` is reconstructed from the metadata's
///   `peerDependencies` / `peerDependenciesMeta` / `engines` / `cpu` /
///   `os` / `libc` / `hasBin` so `extract_peer_dependencies`
///   and the leaf classifier behave identically to a fresh resolve.
///   `dependencies` are deliberately omitted, the children come from
///   the snapshot graph, not this manifest.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "`alias` is copied only after the early returns for entries that cannot be reused, and the subtree check calls this with a borrowed name only to test reusability, so an owned parameter would allocate on every call."
    )
)]
pub(crate) fn synthesize_reused_result(
    lockfile: &Lockfile,
    key: &PkgNameVerPeer,
    alias: &str,
) -> Option<ResolveResult> {
    let metadata_key = key.without_peer();
    let metadata = lockfile.packages.as_ref()?.get(&metadata_key)?;
    let registry_version = metadata_key.suffix.version_semver().cloned();
    let (id, name_ver, resolved_via) = match reusable_resolution(&metadata.resolution)? {
        ReusableResolution::Git => (metadata_key.to_string(), None, "git-repository"),
        ReusableResolution::Registry => reused_registry_identity(&metadata_key, registry_version)?,
    };
    let manifest_version = metadata.version
        .clone()
        .or_else(|| name_ver.as_ref().map(|nv| nv.suffix.to_string()));
    let manifest = synthesize_manifest(&metadata_key.name, manifest_version.as_deref(), metadata);
    Some(ResolveResult {
        id: PkgResolutionId::from(id),
        resolution: metadata.resolution.clone(),
        resolved_via: resolved_via.to_string(),
        normalized_bare_specifier: None,
        alias: Some(alias.to_string()),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver,
            latest: None,
            published_at: None,
            manifest: Some(std::sync::Arc::new(manifest)),
            non_deprecated_alternative: None,
        },
    })
}

fn snapshot_dep_to_manifest_specifier(dep_ref: &SnapshotDepRef) -> String {
    match dep_ref {
        SnapshotDepRef::Plain(ver_peer) => ver_peer.without_peer().to_string(),
        SnapshotDepRef::Alias(key) => match key.suffix.version() {
            // A git, tarball, or `file:` child is named by its URL or path,
            // which the alias keeps without `npm:`.
            VersionPart::NonSemver(_) | VersionPart::File(_) => {
                key.suffix.without_peer().to_string()
            }
            VersionPart::Semver(_) | VersionPart::RegistryQualified { .. } => {
                format!("npm:{}@{}", key.name, key.suffix.without_peer())
            }
        },
        SnapshotDepRef::Link(target) => format!("link:{target}"),
    }
}

/// Adds the children `lockfile` records for snapshot `key` as the
/// manifest's dependency maps; see [`attach_snapshot_dependencies`].
fn attach_locked_dependencies(manifest: &mut Value, lockfile: &Lockfile, key: &PkgNameVerPeer) {
    let snapshot = lockfile.snapshots
        .as_ref()
        .and_then(|snaps| snaps.get(key));
    let own_peers = LockfileEntries::from(lockfile).own_peer_bindings(key);
    attach_snapshot_dependencies(manifest, snapshot, |alias| own_peers.binds(alias));
}

/// Adds the snapshot's children as the manifest's dependency maps.
///
/// An `optionalDependencies` child for which `binds_own_peer` holds is left
/// out: it is a resolved optional peer, and an optional dependency is never
/// shadowed by a peer of the same name, so it would stop being a peer. A
/// resolved required peer stays in `dependencies`, where the walk's peer
/// shadowing already handles it.
fn attach_snapshot_dependencies(
    manifest: &mut Value,
    snapshot: Option<&SnapshotEntry>,
    binds_own_peer: impl Fn(&PkgName) -> bool,
) {
    let (Value::Object(map), Some(snapshot)) = (manifest, snapshot) else {
        return;
    };
    if let Some(deps) = &snapshot.dependencies {
        map.insert("dependencies".to_string(), manifest_dependency_map(deps, |_| true));
    }
    if let Some(deps) = &snapshot.optional_dependencies {
        map.insert(
            "optionalDependencies".to_string(),
            manifest_dependency_map(deps, |alias| !binds_own_peer(alias)),
        );
    }
}

fn manifest_dependency_map(
    deps: &HashMap<PkgName, SnapshotDepRef>,
    keep: impl Fn(&PkgName) -> bool,
) -> Value {
    Value::Object(
        deps.iter()
            .filter(|(dep_name, _)| keep(dep_name))
            .map(|(dep_name, dep_ref)| {
                (dep_name.to_string(), Value::String(snapshot_dep_to_manifest_specifier(dep_ref)))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests;

/// Reconstruct registry-qualified tarballs from their named registry. Missing
/// aliases withhold the current package so normal resolution can run.
fn current_resolution(
    metadata: &pnpm_lockfile::PackageMetadata,
    metadata_key: &PkgNameVerPeer,
    registry_context: &RegistryContext,
) -> Option<LockfileResolution> {
    let name = metadata_key.name.to_string();
    let resolution = match &metadata.resolution {
        LockfileResolution::Registry(registry_resolution) => {
            // A registry-qualified key reconstructs its tarball from its
            // named registry; everything else routes by scope. An
            // unknown alias (or an unthreaded registry map) withholds
            // `currentPkg` so the dep re-resolves normally.
            let (registry, tarball_version) =
                current_registry_version(metadata_key, registry_context)?;
            let tarball = match registry_resolution.revision {
                Some(revision) => {
                    revision_registry_tarball_url(&name, &tarball_version, revision, &registry)?
                }
                None => npm_tarball_url(
                    &name,
                    &tarball_version,
                    TarballUrlOptions {
                        registry: &registry,
                        server_type: registry_server_type(
                            &registry_context.registry_options_by_url,
                            &registry,
                        ),
                    },
                ),
            };
            LockfileResolution::Tarball(TarballResolution {
                tarball,
                integrity: Some(registry_resolution.integrity.clone()),
                revision: registry_resolution.revision,
                git_hosted: None,
                path: None,
            })
        }
        recorded => recorded.clone(),
    };
    Some(resolution)
}

/// The id, name and version, and [`ResolveResult::resolved_via`] of a
/// reused registry entry. A registry-qualified entry keeps its qualified id so the rebuilt
/// graph re-emits the same lockfile key.
fn reused_registry_identity(
    metadata_key: &PkgNameVerPeer,
    registry_version: Option<node_semver::Version>,
) -> Option<(String, Option<PkgNameVer>, &'static str)> {
    if let Some((_, version)) = metadata_key.suffix.registry_qualified() {
        let name_ver = PkgNameVer::new(metadata_key.name.clone(), version.clone());
        return Some((metadata_key.to_string(), Some(name_ver), "named-registry"));
    }
    let name_ver = PkgNameVer::new(metadata_key.name.clone(), registry_version?);
    Some((name_ver.to_string(), Some(name_ver), "npm-registry"))
}

/// The lockfile resolutions the walk reuses without the resolver that
/// produced them.
#[derive(Debug, Clone, Copy)]
enum ReusableResolution {
    Registry,
    Git,
}

/// Reuse only resolutions whose normal resolver can be skipped. Custom and
/// incomplete resolutions must pass through their owning resolver.
fn reusable_resolution(resolution: &LockfileResolution) -> Option<ReusableResolution> {
    let reusable = match resolution {
        LockfileResolution::Registry(_) => ReusableResolution::Registry,
        LockfileResolution::Tarball(tarball)
            if tarball.integrity.is_some() && !tarball.git_hosted.unwrap_or(false) =>
        {
            ReusableResolution::Registry
        }
        LockfileResolution::Tarball(tarball) if tarball.git_hosted.unwrap_or(false) => {
            ReusableResolution::Git
        }
        LockfileResolution::Git(_) => ReusableResolution::Git,
        // Custom resolutions fall through with the rest: reuse would
        // bypass the pnpmfile custom resolver that owns them.
        LockfileResolution::Tarball(_)
        | LockfileResolution::Directory(_)
        | LockfileResolution::Binary(_)
        | LockfileResolution::Variations(_)
        | LockfileResolution::Crate(_)
        | LockfileResolution::Custom(_) => return None,
    };
    Some(reusable)
}

fn current_registry_version(
    metadata_key: &PkgNameVerPeer,
    registry_context: &RegistryContext,
) -> Option<(String, String)> {
    let name = metadata_key.name.to_string();
    let registry_qualified = metadata_key.suffix.registry_qualified();
    let (registry, tarball_version) = match registry_qualified {
        Some((registry_name, version)) => {
            (registry_context.registries_by_prefix.get(registry_name)?.clone(), version.to_string())
        }
        None => (
            pick_registry_for_package(&registry_context.registries, &name, None),
            metadata_key.suffix.version().to_string(),
        ),
    };
    if registry.is_empty() {
        return None;
    }
    Some((registry, tarball_version))
}
