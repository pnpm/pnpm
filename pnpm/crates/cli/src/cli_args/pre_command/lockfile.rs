use super::{
    super::{
        package_manager::{
            PackageManagerToSync,
            PinRoots,
            package_manager_to_sync_for_version,
            version_satisfies,
        },
        self_update::install_pnpm::pnpm_package_to_install,
    },
    EnvLockfileSync,
    Invocation,
    PreCommandPlan,
    SwitchProcessState,
    SwitchSource,
};
use miette::Context;
use pnpm_config::{
    Config,
    PNPM_VERSION,
    PmOnFail,
};
use pnpm_env_installer::{
    RecordedEntries,
    is_package_manager_resolved,
};
use pnpm_lockfile::{
    EnvLockfile,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    SnapshotEntry,
    VersionPart,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
};

pub(super) fn env_lockfile_sync_plan(
    invocation: &Invocation,
    config: Config,
    env_root: PathBuf,
    package_manager: PackageManagerToSync,
) -> PreCommandPlan {
    PreCommandPlan::SyncEnvLockfile(EnvLockfileSync {
        frozen_lockfile: invocation.frozen_lockfile.or(config.frozen_lockfile).unwrap_or(false),
        config,
        env_root,
        package_manager,
    })
}

/// Pure calculation of the `packageManagerDependencies` entry to write, if any.
pub(super) fn env_lockfile_sync_from_loaded(
    config: &Config,
    root_manifest: &Value,
    on_fail: PmOnFail,
    env_lockfile: Option<&EnvLockfile>,
    running_version: &str,
    keep_locked_range_version: bool,
) -> Option<PackageManagerToSync> {
    if !config.lockfile {
        return None;
    }
    let mut package_manager =
        package_manager_to_sync_for_version(root_manifest, on_fail, running_version)?;
    if keep_locked_range_version
        && let Some(env_lockfile) = env_lockfile
        && let Some(version) =
            locked_package_manager_version(env_lockfile, &package_manager.specifier)
    {
        package_manager.version = version;
        package_manager.running_pnpm_for_range = false;
    }
    if env_lockfile.is_some_and(|env_lockfile| {
        is_package_manager_resolved(
            env_lockfile,
            &package_manager.specifier,
            &package_manager.version,
        )
    }) {
        return None;
    }
    Some(package_manager)
}

pub(super) fn read_env_lockfile(root_dir: &Path) -> miette::Result<Option<EnvLockfile>> {
    EnvLockfile::read(root_dir)
        .map_err(miette::Report::new)
        .wrap_err_with(|| {
            format!("read the package-manager env lockfile in {}", root_dir.display())
        })
}

/// Switch straight to the version the env lockfile records, unless its
/// entries don't satisfy the bootstrap rules (resolutions carrying
/// tarball URLs written by an earlier pnpm, say). Those are not an
/// error: they are discarded and re-resolved afresh through the trusted
/// bootstrap registries, which yields entries in the accepted shape.
pub(super) fn locked_switch_source(
    env: EnvLockfile,
    version: String,
    roots: &PinRoots,
    frozen_lockfile: bool,
) -> SwitchSource {
    if assert_package_manager_lockfile_uses_registry_resolutions(&env).is_ok() {
        return SwitchSource::LockedEnv { env, version };
    }
    SwitchSource::Resolve {
        env_root: roots.env.clone(),
        frozen_lockfile,
        recorded_entries: RecordedEntries::Resync,
        locked_version: Some(version),
    }
}

/// The pnpm version the env lockfile in `env_root` records, when a command
/// in this project would switch to it: it is not the running pnpm, version
/// switching is on, and the recorded entries are ones the switch installs
/// without resolving them again. Entries that fail the bootstrap rules are
/// left out: the switch re-resolves them from the registry, so installing
/// them ahead of time would not let it run offline.
pub(super) fn locked_package_manager_to_fetch(
    config: &Config,
    env_root: &Path,
    process_state: SwitchProcessState,
) -> miette::Result<Option<(EnvLockfile, String)>> {
    if process_state.package_manager_switch_disabled
        || process_state.executed_by_corepack
        || config.pm_on_fail.is_some_and(|on_fail| on_fail != PmOnFail::Download)
    {
        return Ok(None);
    }
    let Some(env) = read_env_lockfile(env_root)? else {
        return Ok(None);
    };
    let Some(version) = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
        .and_then(|dependencies| dependencies.get("pnpm"))
        .map(|dependency| dependency.version.clone())
    else {
        return Ok(None);
    };
    if version == PNPM_VERSION
        || !package_manager_dependencies_are_resolved(&env, &version)
        || assert_package_manager_lockfile_uses_registry_resolutions(&env).is_err()
    {
        return Ok(None);
    }
    Ok(Some((env, version)))
}

pub(super) fn locked_package_manager_version(
    env: &EnvLockfile,
    wanted_range: &str,
) -> Option<String> {
    let version = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
        .and_then(|dependencies| dependencies.get("pnpm"))
        .map(|dependency| dependency.version.clone())?;
    if !version_satisfies(&version, wanted_range) {
        return None;
    }
    if !package_manager_dependencies_are_resolved(env, &version) {
        return None;
    }
    Some(version)
}

fn package_manager_dependencies_are_resolved(env: &EnvLockfile, version: &str) -> bool {
    let Some(dependencies) = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
    else {
        return false;
    };
    if dependencies
        .get("pnpm")
        .is_none_or(|dep| dep.version != version)
    {
        return false;
    }
    let wrapper_pkg_name = pnpm_package_to_install(version).name;
    wrapper_pkg_name == "pnpm"
        || dependencies
            .get(wrapper_pkg_name)
            .is_some_and(|dep| dep.version == version)
}

fn assert_package_manager_lockfile_uses_registry_resolutions(
    env: &EnvLockfile,
) -> miette::Result<()> {
    let mut visited = HashSet::new();
    let mut pending = package_manager_root_keys(env)?;
    while let Some(key) = pending.pop() {
        if !visited.insert(key.clone()) {
            continue;
        }

        let package_key = key.without_peer();
        let package_info =
            env.packages.get(&package_key).ok_or_else(|| invalid_package_manager_lockfile(&key))?;
        let snapshot =
            env.snapshots.get(&key).ok_or_else(|| invalid_package_manager_lockfile(&key))?;

        assert_registry_package_path(&key, package_info)?;
        assert_integrity_only_resolution(&key, &package_info.resolution)?;

        append_snapshot_dependencies(snapshot, &key, &mut pending)?;
    }
    Ok(())
}

fn append_snapshot_dependencies(
    snapshot: &SnapshotEntry,
    key: &PackageKey,
    pending: &mut Vec<PackageKey>,
) -> miette::Result<()> {
    for dependencies in
        [&snapshot.dependencies, &snapshot.optional_dependencies].into_iter().flatten()
    {
        for (name, reference) in dependencies {
            let next_key =
                reference.resolve(name).ok_or_else(|| invalid_package_manager_lockfile(key))?;
            pending.push(next_key);
        }
    }
    Ok(())
}

/// The lockfile keys of the root importer's `packageManager` dependencies.
fn package_manager_root_keys(env: &EnvLockfile) -> miette::Result<Vec<PackageKey>> {
    let Some(package_manager_dependencies) = env.importers
        .get(EnvLockfile::ROOT_IMPORTER_KEY)
        .and_then(|importer| importer.package_manager_dependencies.as_ref())
    else {
        return Err(miette::miette!(
            "The packageManager dependencies were not found in pnpm-lock.yaml"
        ));
    };
    let mut pending = Vec::with_capacity(package_manager_dependencies.len());
    for (name, dependency) in package_manager_dependencies {
        let key = format!("{name}@{}", dependency.version)
            .parse::<PackageKey>()
            .map_err(|_| invalid_package_manager_lockfile(name))?;
        pending.push(key);
    }
    Ok(pending)
}

fn assert_registry_package_path(
    key: &PackageKey,
    package_info: &PackageMetadata,
) -> miette::Result<()> {
    if key.suffix.prefix() != pnpm_lockfile::Prefix::None
        || !matches!(key.suffix.version(), VersionPart::Semver(_))
    {
        return Err(invalid_package_manager_lockfile(key));
    }
    if let Some(version) = &package_info.version
        && version != &key.suffix.without_peer().to_string()
    {
        return Err(invalid_package_manager_lockfile(key));
    }
    Ok(())
}

fn assert_integrity_only_resolution(
    key: &PackageKey,
    resolution: &LockfileResolution,
) -> miette::Result<()> {
    match resolution {
        LockfileResolution::Registry(resolution)
            if !resolution.integrity.to_string().is_empty() =>
        {
            Ok(())
        }
        LockfileResolution::Registry(_)
        | LockfileResolution::Tarball(_)
        | LockfileResolution::Directory(_)
        | LockfileResolution::Git(_)
        | LockfileResolution::Binary(_)
        | LockfileResolution::Variations(_)
        | LockfileResolution::Crate(_)
        | LockfileResolution::Custom(_) => Err(invalid_package_manager_lockfile(key)),
    }
}

fn invalid_package_manager_lockfile(dep_path: impl std::fmt::Display) -> miette::Report {
    miette::miette!(
        r#"The packageManager dependency "{}" in pnpm-lock.yaml must use a registry package path and an integrity-only resolution"#,
        dep_path,
    )
}

/// A nonpersisted pin uses pnpm's global state, outside the project's frozen lockfile.
pub(super) fn switch_env_root(
    config: &Config,
    roots: &PinRoots,
    frozen_lockfile: bool,
    persist_lockfile: bool,
) -> miette::Result<(PathBuf, bool)> {
    let (env_root, frozen_lockfile) = if persist_lockfile {
        (roots.env.clone(), frozen_lockfile)
    } else {
        let global_pkg_dir = config.global_pkg_dir.clone().ok_or_else(|| {
            miette::miette!(
                r#"Unable to find the global packages directory. Run "pnpm setup" to create it automatically, or set the global-bin-dir setting, or the PNPM_HOME env variable."#,
            )
        })?;
        (global_pkg_dir, false)
    };
    Ok((env_root, frozen_lockfile))
}
