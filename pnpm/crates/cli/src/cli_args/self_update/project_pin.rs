use super::version_lt;
use crate::{
    cli_args::{
        package_manager::{
            PinRoots,
            WantedPackageManager,
            version_satisfies,
            wanted_package_manager,
        },
        pre_command::{
            Invocation,
            PinDecision,
            PinInput,
            SwitchProcessState,
            decide,
            read_pin_lockfile,
        },
    },
    config_deps,
};
use miette::Context;
use pnpm_config::Config;
use pnpm_lockfile::EnvLockfile;
use pnpm_package_manifest::PackageManifest;
use pnpm_resolving_npm_resolver::infer_range_spec_style;
use serde_json::Value;
use std::path::Path;

/// The message refusing an implicit-`latest` update that would downgrade a
/// project pinned to a newer pnpm than the registry's `latest`. `env_root`
/// holds the env lockfile that records the pinned version.
pub(super) async fn project_pin_refusal(
    config: &'static Config,
    env_root: &Path,
    pm: &super::super::package_manager::WantedPackageManager,
    target_version: &str,
    is_implicit_latest: bool,
) -> miette::Result<Option<String>> {
    if !is_implicit_latest || pm.version.as_deref() == Some(target_version) {
        return Ok(None);
    }
    let Some(current) = read_project_pinned_pnpm_version(env_root, pm.version.as_deref()) else {
        return Ok(None);
    };
    if !version_lt(target_version, &current) {
        return Ok(None);
    }
    let registry_latest = registry_latest_ignoring_maturity(config).await?;
    Ok(Some(implicit_latest_no_upgrade_message(
        NoUpgradeKind::Project,
        &current,
        target_version,
        registry_latest.as_deref(),
    )))
}

#[derive(Clone, Copy)]
pub(super) enum NoUpgradeKind {
    Active,
    Project,
}

/// The no-upgrade message for implicit `pnpm self-update`.
///
/// When `registry_latest` is at least `current`, the pick is older only
/// because `minimumReleaseAge` held the real `latest` tag back. Do not
/// suggest a downgrade (pnpm/pnpm#12006).
pub(super) fn implicit_latest_no_upgrade_message(
    kind: NoUpgradeKind,
    current: &str,
    target: &str,
    registry_latest: Option<&str>,
) -> String {
    match registry_latest {
        Some(registry_latest) if !version_lt(registry_latest, current) => {
            age_hold_message(kind, current, target, registry_latest)
        }
        Some(registry_latest) if registry_latest != target => {
            lagging_latest_behind_cutoff_message(kind, current, target, registry_latest)
        }
        _ => lagging_latest_message(kind, current, target),
    }
}

pub(super) async fn registry_latest_ignoring_maturity(
    config: &'static Config,
) -> miette::Result<Option<String>> {
    if config.resolved_minimum_release_age().is_none() {
        return Ok(None);
    }
    let resolved =
        Box::pin(config_deps::resolve_engine_version_ignoring_maturity(config, "pnpm", "latest"))
            .await?;
    Ok(resolved.map(|resolved| resolved.version))
}

fn age_hold_message(
    kind: NoUpgradeKind,
    current: &str,
    target: &str,
    registry_latest: &str,
) -> String {
    match kind {
        NoUpgradeKind::Active => format!(
            "The currently active pnpm v{current} is newer than the latest version that meets minimumReleaseAge (v{target}). v{registry_latest} on the registry is still within the cutoff. No update performed.",
        ),
        NoUpgradeKind::Project => format!(
            "The current project is set to use pnpm v{current}. The latest version that meets minimumReleaseAge is v{target}. v{registry_latest} on the registry is still within the cutoff. No update performed.",
        ),
    }
}

fn lagging_latest_behind_cutoff_message(
    kind: NoUpgradeKind,
    current: &str,
    target: &str,
    registry_latest: &str,
) -> String {
    match kind {
        NoUpgradeKind::Active => format!(
            r#"The currently active pnpm v{current} is newer than the "latest" version on the registry (v{registry_latest}). The latest version that meets minimumReleaseAge is v{target}. No update performed. Run "pnpm self-update latest" to downgrade."#,
        ),
        NoUpgradeKind::Project => format!(
            r#"The current project is set to use pnpm v{current}, which is newer than the "latest" version on the registry (v{registry_latest}). The latest version that meets minimumReleaseAge is v{target}. No update performed. Run "pnpm self-update latest" to downgrade."#,
        ),
    }
}

fn lagging_latest_message(kind: NoUpgradeKind, current: &str, target: &str) -> String {
    match kind {
        NoUpgradeKind::Active => format!(
            r#"The currently active pnpm v{current} is newer than the "latest" version on the registry (v{target}). No update performed. Run "pnpm self-update latest" to downgrade."#,
        ),
        NoUpgradeKind::Project => format!(
            r#"The current project is set to use pnpm v{current}, which is newer than the "latest" version on the registry (v{target}). No update performed. Run "pnpm self-update latest" to downgrade."#,
        ),
    }
}

/// Update `manifest`'s `packageManager` / `devEngines.packageManager` pin
/// to `target_version`. Callers check [`project_pin_refusal`] first.
pub(super) async fn update_project_pin(
    config: &'static Config,
    roots: &PinRoots,
    mut manifest: PackageManifest,
    pm: &WantedPackageManager,
    target_version: &str,
) -> miette::Result<String> {
    if pm.version.as_deref() == Some(target_version) {
        if write_engines_pnpm(manifest.value_mut(), target_version) {
            manifest
                .save()
                .map_err(miette::Report::new)
                .wrap_err("write the project manifest")?;
        }
        return Ok(format!("The current project is already set to use pnpm v{target_version}"));
    }

    if let PinDecision::Record { at, package_manager } =
        update_manifest_pin_and_decide(config, roots, &mut manifest, target_version)?
    {
        Box::pin(config_deps::sync_package_manager_dependencies(
            config,
            &at,
            &package_manager.specifier,
            &package_manager.version,
        ))
        .await?;
    }

    Ok(format!("The current project has been updated to use pnpm v{target_version}"))
}

pub(crate) fn update_manifest_pin_and_decide(
    config: &Config,
    roots: &PinRoots,
    manifest: &mut PackageManifest,
    target_version: &str,
) -> miette::Result<PinDecision> {
    write_updated_manifest_pin(manifest, target_version)?;
    let wanted = wanted_package_manager(manifest.value());
    let invocation = Invocation::for_self_update(roots.manifest.clone());
    let process_state = SwitchProcessState::current();
    let locked_env = read_pin_lockfile(
        wanted.as_ref(),
        config,
        &invocation,
        &roots.env,
        target_version,
        process_state,
    )?;
    let pin = PinInput {
        roots,
        manifest: Some(manifest.value()),
        wanted: wanted.as_ref(),
        locked_env,
        running_version: target_version,
        process_state,
    };
    decide(&pin, config, &invocation)
}

fn write_updated_manifest_pin(
    manifest: &mut PackageManifest,
    target_version: &str,
) -> miette::Result<()> {
    let has_dev_engines = manifest
        .value()
        .get("devEngines")
        .and_then(|dev_engines| dev_engines.get("packageManager"))
        .is_some();

    if has_dev_engines {
        write_dev_engines_pin(manifest, target_version)?;
    } else if let Some(object) = manifest.value_mut().as_object_mut() {
        object.insert(
            "packageManager".to_string(),
            Value::String(format!("pnpm@{target_version}")),
        );
        write_engines_pnpm(manifest.value_mut(), target_version);
        manifest
            .save()
            .map_err(miette::Report::new)
            .wrap_err("write the project manifest")?;
    }
    Ok(())
}

/// The `pnpm` entry of `devEngines.packageManager` (which can be a single
/// object or an array), as a mutable reference.
/// Point the manifest's `devEngines.packageManager` pin at
/// `target_version`, carrying the legacy `packageManager` field along when
/// it pins pnpm too. Returns the specifier the pin now carries.
fn write_dev_engines_pin(
    manifest: &mut PackageManifest,
    target_version: &str,
) -> miette::Result<String> {
    let legacy_pins_pnpm = manifest
        .value()
        .get("packageManager")
        .and_then(Value::as_str)
        .map(super::super::package_manager::parse_package_manager)
        .is_some_and(|(name, version)| name == "pnpm" && version.is_some());

    let mut changed = false;
    // Falls back to the resolved version when devEngines has no pnpm entry
    // to update; `package_manager_pin_specifier` supplies it otherwise.
    let mut pin_specifier = target_version.to_string();
    if let Some(entry) = dev_engines_pnpm_entry_mut(manifest.value_mut()) {
        let current = entry.get("version").and_then(Value::as_str);
        let updated = package_manager_pin_specifier(legacy_pins_pnpm, current, target_version);
        changed |= insert_string_if_changed(entry, "version", &updated);
        pin_specifier = updated;
    }
    if legacy_pins_pnpm {
        let new_legacy = format!("pnpm@{target_version}");
        changed |= insert_string_if_changed(manifest.value_mut(), "packageManager", &new_legacy);
    }
    changed |= write_engines_pnpm(manifest.value_mut(), target_version);
    if changed {
        manifest
            .save()
            .map_err(miette::Report::new)
            .wrap_err("write the project manifest")?;
    }
    Ok(pin_specifier)
}

/// Rewrite the manifest's `engines.pnpm` with [`update_version_constraint`] and
/// report whether that changed the manifest. A range that already accepts
/// `target_version`, such as `*` or `^12.2`, stays as is unless it names a full
/// version, bare or after `^`, `~`, or `=`.
pub(crate) fn write_engines_pnpm(manifest: &mut Value, target_version: &str) -> bool {
    let Some(engines) = manifest.get_mut("engines") else {
        return false;
    };
    let Some(current) = engines.get("pnpm").and_then(Value::as_str) else {
        return false;
    };
    let names_full_version =
        node_semver::Version::parse(current.trim_start_matches(['^', '~', '='])).is_ok();
    if !names_full_version && version_satisfies(target_version, current) {
        return false;
    }
    let updated = update_version_constraint(Some(current), target_version);
    insert_string_if_changed(engines, "pnpm", &updated)
}

/// Set `key` to `value`, reporting whether that changed the object.
fn insert_string_if_changed(object: &mut Value, key: &str, value: &str) -> bool {
    let Some(object) = object.as_object_mut() else {
        return false;
    };
    if object.get(key).and_then(Value::as_str) == Some(value) {
        return false;
    }
    object.insert(key.to_string(), Value::String(value.to_string()));
    true
}

fn dev_engines_pnpm_entry_mut(manifest: &mut Value) -> Option<&mut Value> {
    let package_manager = manifest.get_mut("devEngines")?.get_mut("packageManager")?;
    if package_manager.is_array() {
        return package_manager
            .as_array_mut()?
            .iter_mut()
            .find(|item| item.get("name").and_then(Value::as_str) == Some("pnpm"));
    }
    if package_manager.get("name").and_then(Value::as_str) == Some("pnpm") {
        return Some(package_manager);
    }
    None
}

/// The specifier to record in `packageManagerDependencies` after
/// `self-update` rewrites the `devEngines.packageManager` pin. It must equal
/// the constraint a later install reads back from the manifest (see
/// [`super::super::package_manager::package_manager_to_sync_for_version`]) (the updated
/// devEngines constraint, never the CLI dist-tag or range passed to
/// `self-update`) so a subsequent `--frozen-lockfile` install does not
/// reject the lockfile as outdated. A legacy `packageManager` pin is always
/// exact, so it takes the resolved version directly.
pub(super) fn package_manager_pin_specifier(
    legacy_pins_pnpm: bool,
    current_dev_engine_version: Option<&str>,
    target_version: &str,
) -> String {
    if legacy_pins_pnpm {
        target_version.to_string()
    } else {
        update_version_constraint(current_dev_engine_version, target_version)
    }
}

/// Returns the updated `devEngines.packageManager` version constraint.
/// Exact pins and simple ranges (`^`, `~`) are rewritten to the new version
/// while keeping the operator, matching `pnpm update` / `pnpm runtime set`.
/// Complex ranges that still satisfy the new version are left as-is (the
/// lockfile pins the exact version); otherwise the new version is written
/// as a caret range.
pub(crate) fn update_version_constraint(current: Option<&str>, new_version: &str) -> String {
    let Some(current) = current else {
        return new_version.to_string();
    };
    match infer_range_spec_style(current) {
        Some(pinned) => format!("{}{new_version}", pinned.range_prefix()),
        None if version_satisfies(new_version, current) => current.to_string(),
        None => format!("^{new_version}"),
    }
}

/// The project's currently-pinned pnpm version, used to guard implicit
/// `latest` against downgrading. Prefers the env lockfile's resolved
/// version (accurate for range pins); falls back to the spec's exact
/// version.
pub(super) fn read_project_pinned_pnpm_version(
    lockfile_dir: &Path,
    spec: Option<&str>,
) -> Option<String> {
    let lockfile_pinned = EnvLockfile::read(lockfile_dir)
        .ok()
        .flatten()
        .and_then(|env| {
            env.importers
                .get(EnvLockfile::ROOT_IMPORTER_KEY)
                .and_then(|importer| importer.package_manager_dependencies.as_ref())
                .and_then(|deps| deps.get("pnpm"))
                .map(|dep| dep.version.clone())
        });
    let spec_min = spec.and_then(super::super::package_manager::exact_version);
    match (lockfile_pinned, spec_min) {
        (Some(lockfile), Some(spec)) => {
            Some(if version_lt(&spec, &lockfile) { lockfile } else { spec })
        }
        (lockfile, spec) => lockfile.or(spec),
    }
}
