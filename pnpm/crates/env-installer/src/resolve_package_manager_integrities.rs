use crate::{
    ConfigDepError,
    manifest_lockfile::{
        package_metadata,
        read_dependency_map,
        runs_on_any,
    },
    options::ConfigDepsInstallOptions,
    prune_env_lockfile,
    resolve_optional_subdeps::resolution_has_integrity,
    verify_env_lockfile::{
        verify_env_lockfile,
        write_verified_env_lockfile,
    },
};
use pnpm_config::PNPM_VERSION;
use pnpm_lockfile::{
    EnvLockfile,
    LockfileResolution,
    PackageKey,
    PkgName,
    PkgVerPeer,
    RegistryResolution,
    SnapshotDepRef,
    SnapshotEntry,
    SpecifierAndResolution,
    TarballResolution,
};
use pnpm_package_is_installable::{
    SupportedArchitectures,
    SupportedPlatform,
};
use pnpm_resolving_resolver_base::{
    NoMatchingVersionError,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::PathBuf,
};

const PACKAGE_MANAGER_DEPS_WITH_EXE: [&str; 2] = ["pnpm", "@pnpm/exe"];
const PACKAGE_MANAGER_DEPS_PNPM_ONLY: [&str; 1] = ["pnpm"];
const PNPM_EXE_INTRODUCED: (u64, u64, u64) = (6, 17, 1);

/// Resolve the closure of `package_manager_deps` (the packages a package
/// manager is installed from) at `version`, record it in the env lockfile
/// at `opts.root_dir`, and return that lockfile.
///
/// `force_resync` skips the recorded-entries fast path, so entries that look
/// up to date but are invalid (e.g. resolutions carrying tarball URLs
/// written by an earlier pnpm) are discarded and re-resolved. Such entries
/// already record the version the manifest pins (only pnpm's own reading of
/// them is at stake) so under `opts.lockfile.frozen` the re-resolution
/// happens in memory and the lockfile is left untouched, rather than failing
/// a command the manifest and the lockfile agree on. Entries that do not
/// record the pinned version are the case `--frozen-lockfile` exists for and
/// still fail.
pub async fn resolve_package_manager_integrities(
    package_manager_deps: &[&str],
    wanted_specifier: &str,
    version: &str,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
    force_resync: bool,
) -> Result<EnvLockfile, ConfigDepError> {
    let mut env_lockfile = EnvLockfile::read(opts.root_dir)
        .map_err(ConfigDepError::ReadLockfile)?
        .unwrap_or_else(EnvLockfile::create);
    if !force_resync
        && is_package_manager_resolved_with_deps(
            &env_lockfile,
            wanted_specifier,
            version,
            package_manager_deps,
            opts.lockfile.resolve_platforms,
        )
    {
        return Ok(env_lockfile);
    }
    let repair_in_memory = force_resync && opts.lockfile.frozen;
    if opts.lockfile.frozen && !force_resync {
        return frozen_lockfile_result(env_lockfile, version, package_manager_deps, opts);
    }

    let (package_manager_dependencies, resolved) =
        resolve_direct_deps(package_manager_deps, wanted_specifier, version, resolver, opts).await?;
    env_lockfile.root_importer_mut().package_manager_dependencies =
        Some(package_manager_dependencies);
    env_lockfile.set_resolve_platforms(opts.lockfile.resolve_platforms.map(
        SupportedPlatform::sorted_names,
    ));
    record_closure(&mut env_lockfile, resolved, resolver, opts).await?;

    prune_env_lockfile(&mut env_lockfile);
    if repair_in_memory {
        verify_env_lockfile(&env_lockfile)?;
    } else {
        write_verified_env_lockfile(&env_lockfile, opts.root_dir, &opts.lockfile)?;
    }
    Ok(env_lockfile)
}

/// A lockfile that already pins the wanted package manager is accepted as
/// is; anything else is the case `--frozen-lockfile` exists for.
fn frozen_lockfile_result(
    env_lockfile: EnvLockfile,
    version: &str,
    package_manager_deps: &[&str],
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<EnvLockfile, ConfigDepError> {
    if pins_wanted_package_manager(&env_lockfile, version, package_manager_deps)
        && covers_resolve_platforms(&env_lockfile, opts.lockfile.resolve_platforms)
    {
        return Ok(env_lockfile);
    }
    Err(ConfigDepError::FrozenLockfileOutdated {
        message: r#"Cannot update packageManagerDependencies with "frozen-lockfile" because the lockfile is not up to date"#.to_string(),
    })
}

/// Resolve every package-manager dependency at `version`, returning the
/// importer entries to record and the packages whose own dependencies still
/// have to be walked.
async fn resolve_direct_deps(
    package_manager_deps: &[&str],
    wanted_specifier: &str,
    version: &str,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<(BTreeMap<String, SpecifierAndResolution>, Vec<EnvPackage>), ConfigDepError> {
    let mut package_manager_dependencies = BTreeMap::new();
    let mut resolved = Vec::new();
    for name in package_manager_deps {
        let package = resolve_dep(name, version, false, resolver, opts).await?;
        package_manager_dependencies.insert(
            (*name).to_string(),
            SpecifierAndResolution {
                specifier: wanted_specifier.to_string(),
                version: package.version.clone(),
            },
        );
        resolved.push(package);
    }
    Ok((package_manager_dependencies, resolved))
}

/// Record `resolved` and every package it reaches.
async fn record_closure(
    env_lockfile: &mut EnvLockfile,
    mut resolved: Vec<EnvPackage>,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<(), ConfigDepError> {
    let mut seen = std::collections::HashSet::new();
    while let Some(package) = resolved.pop() {
        if !seen.insert(package.key.clone()) {
            clear_optional(env_lockfile, &package);
            continue;
        }
        let children = record_package(env_lockfile, package, resolver, opts).await?;
        resolved.extend(children);
    }
    Ok(())
}

/// A package reached again as a non-optional dependency is not optional,
/// whichever edge recorded it first.
fn clear_optional(env_lockfile: &mut EnvLockfile, package: &EnvPackage) {
    if !package.optional
        && let Some(snapshot) = env_lockfile.snapshots.get_mut(&package.key)
    {
        snapshot.optional = false;
    }
}

/// Record `package` and its dependency edges, returning the dependencies
/// still to be walked.
async fn record_package(
    env_lockfile: &mut EnvLockfile,
    package: EnvPackage,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<Vec<EnvPackage>, ConfigDepError> {
    let mut metadata = package_metadata(
        &package.name,
        &package.version,
        &package.result,
        opts.verification.tarball_url_options(&package.name),
        false,
    )
    .map_err(ConfigDepError::LockfileForm)?;
    metadata.resolution = strip_registry_tarball_url(metadata.resolution);
    env_lockfile.packages.insert(package.key.clone(), metadata);

    let manifest = package.result.package.manifest.as_deref();
    let (dependencies, mut children) = resolve_edges(manifest, false, resolver, opts).await?;
    let (optional_dependencies, optional_children) =
        resolve_edges(manifest, true, resolver, opts).await?;
    children.extend(optional_children);

    env_lockfile.snapshots.insert(
        package.key,
        SnapshotEntry {
            dependencies: (!dependencies.is_empty()).then_some(dependencies),
            optional_dependencies: (!optional_dependencies.is_empty()).then_some(
                optional_dependencies,
            ),
            optional: package.optional,
            ..SnapshotEntry::default()
        },
    );
    Ok(children)
}

/// Resolve the `dependencies`, or the `optionalDependencies`, of
/// `manifest`. Returns their snapshot edges and the packages they reach.
/// An optional dependency for none of the `resolve` platforms is left out.
async fn resolve_edges(
    manifest: Option<&serde_json::Value>,
    optional: bool,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<(HashMap<PkgName, SnapshotDepRef>, Vec<EnvPackage>), ConfigDepError> {
    let field = if optional { "optionalDependencies" } else { "dependencies" };
    let platforms = opts.lockfile.resolve_platforms
        .filter(|_| optional)
        .map(<[_]>::to_vec)
        .map(SupportedArchitectures::Platforms);
    let mut edges = HashMap::new();
    let mut children = Vec::new();
    for (alias, specifier) in read_dependency_map(manifest, field) {
        let child = resolve_dep(&alias, &specifier, optional, resolver, opts).await?;
        let manifest = child.result.package.manifest.as_deref();
        if platforms
            .as_ref()
            .is_some_and(|platforms| !runs_on_any(&child.name, manifest, platforms, &opts.platform))
        {
            continue;
        }
        edges.insert(snapshot_dep_name(&alias)?, child.snapshot_ref(&alias)?);
        children.push(child);
    }
    Ok((edges, children))
}

/// Rewrite a registry tarball resolution to integrity-only form, dropping
/// tarball URLs a registry advertises on a host other than its own,
/// load-balanced proxies and Artifactory-style mirrors do this, see
/// <https://github.com/pnpm/pnpm/issues/13619>. The package-manager
/// bootstrap never fetches a URL recorded in the lockfile: the download URL
/// is always derived from the trusted bootstrap registries at install time,
/// so a repository-provided entry cannot steer the download. Dropping the
/// URL here keeps freshly resolved entries in exactly the integrity-only
/// shape the bootstrap validation accepts.
fn strip_registry_tarball_url(resolution: LockfileResolution) -> LockfileResolution {
    match resolution {
        LockfileResolution::Tarball(TarballResolution {
            tarball,
            integrity: Some(integrity),
            revision: None,
            git_hosted: None | Some(false),
            path: None,
        }) if !tarball.starts_with("file:") => {
            LockfileResolution::Registry(RegistryResolution { integrity, revision: None })
        }
        other => other,
    }
}

/// Whether `error` is the registry answering that `version`, the pnpm now
/// running, is not among the versions it publishes.
///
/// Such a pin asks for no download, so this is no integrity left to record
/// rather than a pin that cannot be satisfied: a mirror mid-sync, or a build
/// that is never published.
#[must_use]
pub fn running_version_unpublished(error: &ConfigDepError, version: &str) -> bool {
    version == PNPM_VERSION
        && matches!(error, ConfigDepError::Resolve { error, .. } if error.is::<NoMatchingVersionError>())
}

#[must_use]
pub fn is_package_manager_resolved(
    env_lockfile: &EnvLockfile,
    wanted_specifier: &str,
    pnpm_version: &str,
    resolve_platforms: Option<&[SupportedPlatform]>,
) -> bool {
    is_package_manager_resolved_with_deps(
        env_lockfile,
        wanted_specifier,
        pnpm_version,
        pnpm_engine_packages(pnpm_version),
        resolve_platforms,
    )
}

/// Whether the env lockfile already pins `pnpm_version` under
/// `wanted_specifier` for `resolve_platforms`, so there is nothing for this
/// run to write.
fn is_package_manager_resolved_with_deps(
    env_lockfile: &EnvLockfile,
    wanted_specifier: &str,
    pnpm_version: &str,
    package_manager_deps: &[&str],
    resolve_platforms: Option<&[SupportedPlatform]>,
) -> bool {
    recorded_package_manager_deps(env_lockfile)
        .is_some_and(|pm_deps| {
            pm_deps
                .values()
                .all(|dep| dep.specifier == wanted_specifier)
        })
        && pins_wanted_package_manager(env_lockfile, pnpm_version, package_manager_deps)
        && covers_resolve_platforms(env_lockfile, resolve_platforms)
}

/// Whether the env lockfile pins the package manager the manifest asks for,
/// even when it records more packages than this pnpm installs it from.
///
/// Every entry must pin the wanted version and have package and snapshot
/// records. Compatible additional entries are retained to keep commands
/// from repeatedly rewriting `pnpm-lock.yaml`.
fn pins_wanted_package_manager(
    env_lockfile: &EnvLockfile,
    pnpm_version: &str,
    package_manager_deps: &[&str],
) -> bool {
    let Some(pm_deps) = recorded_package_manager_deps(env_lockfile) else {
        return false;
    };
    package_manager_deps
        .iter()
        .all(|name| pm_deps.contains_key(*name))
        && pm_deps
            .iter()
            .all(|(name, dep)| {
                dep.version == pnpm_version
                    && package_manager_entry_exists(env_lockfile, name, &dep.version)
            })
}

/// Whether `env_lockfile` was resolved for the platforms `resolve_platforms`
/// names, or for every platform when it is `None`.
fn covers_resolve_platforms(
    env_lockfile: &EnvLockfile,
    resolve_platforms: Option<&[SupportedPlatform]>,
) -> bool {
    env_lockfile.resolve_platforms()
        == resolve_platforms.map(SupportedPlatform::sorted_names).as_deref()
}

fn recorded_package_manager_deps(
    env_lockfile: &EnvLockfile,
) -> Option<&std::collections::BTreeMap<String, SpecifierAndResolution>> {
    env_lockfile.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
}

/// The packages the env lockfile pins for `pnpm_version`.
///
/// `>=6.17.1 <12` publishes the JS `pnpm` and the native `@pnpm/exe` as two
/// packages, and both are pinned, because the pin is shared and teammates
/// may run either one. Every other version publishes `pnpm` alone: as the JS
/// CLI below 6.17.1, and as the native executable itself from 12.
#[must_use]
pub fn pnpm_engine_packages(pnpm_version: &str) -> &'static [&'static str] {
    let Some(version) = node_semver::Version::parse(pnpm_version).ok() else {
        return &PACKAGE_MANAGER_DEPS_WITH_EXE;
    };
    if version.major >= 12 {
        return &PACKAGE_MANAGER_DEPS_PNPM_ONLY;
    }
    if (version.major, version.minor, version.patch) >= PNPM_EXE_INTRODUCED {
        &PACKAGE_MANAGER_DEPS_WITH_EXE
    } else {
        &PACKAGE_MANAGER_DEPS_PNPM_ONLY
    }
}

fn package_manager_entry_exists(env_lockfile: &EnvLockfile, name: &str, version: &str) -> bool {
    let Ok(key) = format!("{name}@{version}").parse::<PackageKey>() else {
        return false;
    };
    env_lockfile.packages.contains_key(&key) && env_lockfile.snapshots.contains_key(&key)
}

struct EnvPackage {
    name: String,
    version: String,
    key: PackageKey,
    optional: bool,
    result: ResolveResult,
}

impl EnvPackage {
    fn snapshot_ref(&self, alias: &str) -> Result<SnapshotDepRef, ConfigDepError> {
        if alias == self.name {
            let ver_peer = self.version
                .parse::<PkgVerPeer>()
                .map_err(|_| ConfigDepError::BadConfigDep {
                    message: format!(
                        "Resolved package manager dependency version {} is not valid",
                        self.version,
                    ),
                })?;
            Ok(SnapshotDepRef::Plain(ver_peer))
        } else {
            format!("{}@{}", self.name, self.version).parse().map(SnapshotDepRef::Alias).map_err(
                |_| ConfigDepError::BadConfigDep {
                    message: format!(
                        "Resolved package manager dependency {}@{} has an unparsable alias reference",
                        self.name, self.version,
                    ),
                },
            )
        }
    }
}

async fn resolve_dep(
    alias: &str,
    specifier: &str,
    optional: bool,
    resolver: &dyn Resolver,
    opts: &ConfigDepsInstallOptions<'_>,
) -> Result<EnvPackage, ConfigDepError> {
    let wanted = WantedDependency {
        alias: Some(alias.to_string()),
        bare_specifier: Some(specifier.to_string()),
        optional: optional.then_some(true),
        ..WantedDependency::default()
    };
    let resolve_opts = ResolveOptions {
        project: pnpm_resolving_resolver_base::ResolverProjectOptions {
            project_dir: PathBuf::from(opts.root_dir),
            lockfile_dir: PathBuf::from(opts.root_dir),
            ..Default::default()
        },
        ..ResolveOptions::default()
    };
    let result = resolver
        .resolve(&wanted, &resolve_opts)
        .await
        .map_err(|error| ConfigDepError::Resolve { spec: format!("{alias}@{specifier}"), error })?
        .ok_or_else(|| no_integrity(alias, specifier))?;
    if !resolution_has_integrity(&result.resolution) {
        return Err(no_integrity(alias, specifier));
    }
    let name_ver =
        result.package.name_ver.as_ref().ok_or_else(|| no_integrity(alias, specifier))?;
    let name = name_ver.name.to_string();
    let version = name_ver.suffix.to_string();
    let key = format!("{name}@{version}").parse::<PackageKey>().map_err(|_| {
        ConfigDepError::BadConfigDep {
            message: format!(
                "Resolved package manager dependency {name}@{version} has an unparsable lockfile key",
            ),
        }
    })?;
    Ok(EnvPackage { name, version, key, optional, result })
}

fn no_integrity(alias: &str, specifier: &str) -> ConfigDepError {
    ConfigDepError::BadConfigDep {
        message: format!(
            "Cannot resolve {alias}@{specifier} as a package manager dependency because it has no integrity",
        ),
    }
}

fn snapshot_dep_name(alias: &str) -> Result<PkgName, ConfigDepError> {
    alias
        .parse()
        .map_err(|_| ConfigDepError::BadConfigDep {
            message: format!("Resolved package manager dependency name {alias} is invalid"),
        })
}
