//! Turns a manifest into a lockfile.

use crate::{
    archive::{
        self,
        Archive,
        ArchiveError,
        Unpacked,
    },
    binary_cache::CacheError,
    catalog::{
        CatalogError,
        CatalogSystem,
    },
    closure::resolve_closure,
    lockfile::{
        Closure,
        LOCKFILE_VERSION,
        LockedPackage,
        LockedPath,
        LockedSystem,
        Lockfile,
        NixpkgsBuild,
        Scope,
        UnpackedArchive,
    },
    manifest::{
        Declaration,
        Manifest,
        Origin,
    },
    remotes::Remotes,
    store::Store,
};
use derive_more::{
    Display,
    Error,
};
use futures_util::future::try_join_all;
use miette::Diagnostic;
use pnpz_nix_store::StorePath;
use std::collections::BTreeMap;

#[derive(Debug, Display, Error, Diagnostic)]
pub enum LockError {
    #[diagnostic(transparent)]
    Catalog(CatalogError),
    #[diagnostic(transparent)]
    Cache(CacheError),
    #[diagnostic(transparent)]
    Archive(ArchiveError),
    #[display("{name}@{version} has no build for {system}")]
    #[diagnostic(code(ERR_PNPZ_NO_BUILD_FOR_SYSTEM))]
    NoBuildForSystem { name: String, version: String, system: String },
}

/// The closure entries of unpacked archives, each with its system. The
/// binary cache does not know these paths, so they are locked with their
/// package.
type UnpackedPaths = Vec<(String, StorePath, LockedPath)>;

/// A package as [`lock`] resolved it.
struct Resolved {
    package: LockedPackage,
    unpacked: UnpackedPaths,
}

/// The systems a manifest locks: the ones it lists, or `host_system` when it
/// lists none.
#[must_use]
pub fn wanted_systems(manifest: &Manifest, host_system: &str) -> Vec<String> {
    if manifest.systems.is_empty() {
        return vec![host_system.to_string()];
    }
    manifest.systems.clone()
}

/// Whether `lockfile` already answers `manifest` for every one of `systems`.
#[must_use]
pub fn is_up_to_date(manifest: &Manifest, lockfile: &Lockfile, systems: &[String]) -> bool {
    let wanted = manifest.packages();
    wanted.len() == lockfile.packages.len()
        && wanted
            .iter()
            .all(|(name, declaration)| {
                lockfile.packages
                    .get(name)
                    .is_some_and(|locked| is_current(locked, declaration, systems))
            })
        && systems
            .iter()
            .all(|system| lockfile.closures.contains_key(system))
}

fn is_current(locked: &LockedPackage, declaration: &Declaration, systems: &[String]) -> bool {
    locked.group == declaration.group && is_reusable(locked, declaration, systems)
}

/// Whether `locked` still resolves `declaration` on every one of `systems`,
/// whatever group the package is in now.
fn is_reusable(locked: &LockedPackage, declaration: &Declaration, systems: &[String]) -> bool {
    locked.specifier == declaration.specifier
        && systems
            .iter()
            .all(|system| {
                locked.systems
                    .get(system)
                    .is_some_and(|build| has_origin(build, &declaration.origin, system))
            })
}

/// Whether `build` is what `origin` gives `system`.
fn has_origin(build: &LockedSystem, origin: &Origin, system: &str) -> bool {
    match (build.archive(), origin) {
        (None, Origin::Nixpkgs) => true,
        (Some(locked), Origin::Archives(archives)) => archives.get(system) == Some(locked),
        (None, Origin::Archives(_)) | (Some(_), Origin::Nixpkgs) => false,
    }
}

/// Resolves `manifest` for `systems`.
///
/// A package whose entry in `previous` still matches the manifest keeps its
/// locked version. Every other package is resolved by the catalog, or has its
/// archives unpacked into `store`, and the closures are rebuilt from the
/// binary cache.
pub async fn lock(
    manifest: &Manifest,
    previous: Option<&Lockfile>,
    systems: &[String],
    remotes: &Remotes,
    store: &Store,
) -> Result<Lockfile, LockError> {
    let resolved = try_join_all(
        manifest
            .packages()
            .into_iter()
            .map(|(name, declaration)| async {
                let resolved = match reused(previous, &name, &declaration, systems) {
                    Some(resolved) => resolved,
                    None => resolve(&name, declaration, systems, (remotes, store)).await?,
                };
                Ok::<_, LockError>((name, resolved))
            }),
    )
    .await?;
    let mut packages = BTreeMap::new();
    let mut unpacked: BTreeMap<String, Closure> = BTreeMap::new();
    for (name, resolved) in resolved {
        packages.insert(name, resolved.package);
        for (system, path, locked) in resolved.unpacked {
            unpacked
                .entry(system)
                .or_default()
                .insert(path, locked);
        }
    }
    let mut lockfile =
        Lockfile { lockfile_version: LOCKFILE_VERSION, packages, closures: BTreeMap::new() };
    for system in systems {
        let mut closure = unpacked.remove(system).unwrap_or_default();
        let roots: Vec<StorePath> = lockfile
            .environment_paths(system, Scope::Everything)
            .into_iter()
            .filter(|path| !closure.contains_key(*path))
            .cloned()
            .collect();
        let mut downloadable =
            resolve_closure(&remotes.cache, &roots).await.map_err(LockError::Cache)?;
        closure.append(&mut downloadable);
        lockfile.closures.insert(system.clone(), closure);
    }
    Ok(lockfile)
}

/// The entry of `name` in `previous`, when it still resolves `declaration`.
fn reused(
    previous: Option<&Lockfile>,
    name: &str,
    declaration: &Declaration,
    systems: &[String],
) -> Option<Resolved> {
    let previous = previous?;
    let locked =
        previous.packages.get(name).filter(|locked| is_reusable(locked, declaration, systems))?;
    let unpacked = systems
        .iter()
        .filter_map(|system| Some((system, locked.systems.get(system)?)))
        .filter(|(_, build)| build.archive().is_some())
        .map(|(system, build)| {
            let path = build.primary_output()?;
            let entry = previous.closures.get(system)?.get(path)?;
            Some((system.clone(), path.clone(), entry.clone()))
        })
        .collect::<Option<UnpackedPaths>>()?;
    Some(Resolved {
        package: LockedPackage { group: declaration.group, ..locked.clone() },
        unpacked,
    })
}

async fn resolve(
    name: &str,
    declaration: Declaration,
    systems: &[String],
    (remotes, store): (&Remotes, &Store),
) -> Result<Resolved, LockError> {
    let Declaration { specifier, group, origin } = declaration;
    let (version, builds, unpacked) = match origin {
        Origin::Nixpkgs => {
            let found =
                remotes.catalog.resolve(name, &specifier).await.map_err(LockError::Catalog)?;
            let builds = nixpkgs_builds(name, &found.version, found.systems, systems)?;
            (found.version, builds, UnpackedPaths::new())
        }
        Origin::Archives(archives) => {
            let (builds, unpacked) =
                unpacked_archives((name, &specifier), &archives, systems, (remotes, store)).await?;
            (specifier.clone(), builds, unpacked)
        }
    };
    Ok(Resolved { package: LockedPackage { specifier, version, group, systems: builds }, unpacked })
}

fn nixpkgs_builds(
    name: &str,
    version: &str,
    mut available: BTreeMap<String, CatalogSystem>,
    systems: &[String],
) -> Result<BTreeMap<String, LockedSystem>, LockError> {
    systems
        .iter()
        .map(|system| match available.remove(system) {
            Some(found) => {
                let build = NixpkgsBuild {
                    nixpkgs: found.nixpkgs,
                    attr: found.attr,
                    outputs: found.outputs,
                };
                Ok((system.clone(), LockedSystem::Nixpkgs(build)))
            }
            None => Err(LockError::NoBuildForSystem {
                name: name.to_string(),
                version: version.to_string(),
                system: system.clone(),
            }),
        })
        .collect()
}

/// Unpacks the archive of each of `systems` into `store`, which is how its
/// store path gets known.
async fn unpacked_archives(
    (name, version): (&str, &str),
    archives: &BTreeMap<String, Archive>,
    systems: &[String],
    (remotes, store): (&Remotes, &Store),
) -> Result<(BTreeMap<String, LockedSystem>, UnpackedPaths), LockError> {
    let mut builds = BTreeMap::new();
    let mut unpacked = UnpackedPaths::new();
    for system in systems {
        let Some(archive) = archives.get(system) else {
            let (name, version) = (name.to_string(), version.to_string());
            return Err(LockError::NoBuildForSystem { name, version, system: system.clone() });
        };
        let installed =
            archive::install(&remotes.client, store, &format!("{name}-{version}"), archive)
                .await
                .map_err(LockError::Archive)?;
        let (build, entry) = locked_archive(system.clone(), archive.clone(), installed);
        builds.insert(system.clone(), build);
        unpacked.push(entry);
    }
    Ok((builds, unpacked))
}

/// What a lockfile records of `archive` once it is unpacked: the build of
/// `system`, and the closure entry of its store path.
fn locked_archive(
    system: String,
    archive: Archive,
    unpacked: Unpacked,
) -> (LockedSystem, (String, StorePath, LockedPath)) {
    let Unpacked { path, nar_hash, nar_size } = unpacked;
    let outputs = [("out".to_string(), path.clone())].into();
    let locked = LockedPath { nar_hash, nar_size, references: Vec::new() };
    (LockedSystem::Archive(UnpackedArchive { archive, outputs }), (system, path, locked))
}
