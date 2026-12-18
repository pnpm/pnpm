//! The config entry a config dependency declares in its `package.json`.

use super::{
    INCLUDE_KEY,
    IncludeError,
    SettingSlot,
    parse_mapping,
    selector::defined_slots,
};
use std::{
    fs,
    io::ErrorKind,
    path::{
        Path,
        PathBuf,
    },
};
use yaml_serde::Mapping;

/// Where config dependencies are installed, relative to the workspace root.
const CONFIG_DEPENDENCIES_DIR: [&str; 2] = ["node_modules", ".pnpm-config"];

/// Whether the config entry of an included config dependency was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageEntry {
    /// The entry file and its text.
    Loaded { path: PathBuf, text: String },
    /// The config dependency is not installed, so its settings are unknown.
    NotInstalled,
}

/// The installed directory of the config dependency `name`.
#[must_use]
pub fn config_dependency_dir(workspace_dir: &Path, name: &str) -> PathBuf {
    let [modules, config] = CONFIG_DEPENDENCIES_DIR;
    workspace_dir
        .join(modules)
        .join(config)
        .join(name)
}

/// Read the config entry `name`'s `package.json` names as `pnpm.config`.
/// Returns `None` if the package is missing, has no valid `pnpm.config`,
/// escapes the package, or exceeds 1 MiB.
#[must_use]
pub fn read_validated_config_entry(workspace_dir: &Path, name: &str) -> Option<(String, String)> {
    const MAX_HINT_ENTRY_BYTES: u64 = 1024 * 1024;
    let package_dir = config_dependency_dir(workspace_dir, name);
    let manifest = fs::read_to_string(package_dir.join("package.json")).ok()?;
    let entry = declared_entry(name, &manifest).ok()?;
    let path = resolve_entry(name, &package_dir, &entry).ok()?;
    let meta = fs::metadata(&path).ok()?;
    if meta.len() > MAX_HINT_ENTRY_BYTES {
        return None;
    }
    let text = fs::read_to_string(&path).ok()?;
    Some((entry, text))
}

/// Read the config entry `name`'s `package.json` names as `pnpm.config`.
pub(super) fn read_entry(workspace_dir: &Path, name: &str) -> Result<PackageEntry, IncludeError> {
    let package_dir = config_dependency_dir(workspace_dir, name);
    let manifest = match fs::read_to_string(package_dir.join("package.json")) {
        Ok(manifest) => manifest,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(PackageEntry::NotInstalled),
        Err(source) => return Err(IncludeError::ReadPackage { name: name.to_string(), source }),
    };
    let entry = declared_entry(name, &manifest)?;
    let path = resolve_entry(name, &package_dir, &entry)?;
    let text = fs::read_to_string(&path)
        .map_err(|source| IncludeError::ReadPackage { name: name.to_string(), source })?;
    Ok(PackageEntry::Loaded { path, text })
}

fn declared_entry(name: &str, manifest: &str) -> Result<String, IncludeError> {
    let manifest: serde_json::Value = serde_json::from_str(manifest)
        .map_err(|source| IncludeError::ParsePackageManifest { name: name.to_string(), source })?;
    manifest
        .pointer("/pnpm/config")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| IncludeError::MissingPackageEntry { name: name.to_string() })
}

/// The entry file, which must be a YAML file inside the installed package
/// after following symlinks.
fn resolve_entry(name: &str, package_dir: &Path, entry: &str) -> Result<PathBuf, IncludeError> {
    let invalid = |reason| IncludeError::InvalidPackageEntry {
        name: name.to_string(),
        entry: entry.to_string(),
        reason,
    };
    let relative = Path::new(entry);
    if relative.is_absolute() || entry.contains(':') {
        return Err(invalid("it must be a path relative to the package"));
    }
    let is_yaml = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| matches!(extension, "yaml" | "yml"));
    if !is_yaml {
        return Err(invalid("it must be a .yaml or .yml file"));
    }
    let read_error = |source| IncludeError::ReadPackage { name: name.to_string(), source };
    let package_root = fs::canonicalize(package_dir).map_err(read_error)?;
    let path = fs::canonicalize(package_dir.join(relative)).map_err(read_error)?;
    if !path.starts_with(&package_root) {
        return Err(invalid("it resolves outside the package"));
    }
    if !path.is_file() {
        return Err(invalid("it is not a file"));
    }
    Ok(path)
}

/// The settings of a config dependency's entry, which may define only the
/// settings delegated to it.
pub(super) fn check_entry(
    name: &str,
    delegated: &[SettingSlot],
    text: &str,
) -> Result<Mapping, IncludeError> {
    let settings = parse_mapping(text)
        .map_err(|source| IncludeError::ParseFragment { spec: name.to_string(), source })?
        .ok_or_else(|| IncludeError::FragmentNotAMapping { spec: name.to_string() })?;
    if settings.contains_key(INCLUDE_KEY) {
        return Err(IncludeError::NestedInclude { spec: name.to_string() });
    }
    for (key, value) in &settings {
        let Some(key) = key.as_str() else {
            continue;
        };
        let undelegated = defined_slots(key, value)
            .into_iter()
            .find(|slot| !is_delegated(delegated, slot));
        if let Some(slot) = undelegated {
            return Err(IncludeError::SettingNotDelegated {
                setting: slot.to_string(),
                spec: name.to_string(),
            });
        }
    }
    Ok(settings)
}

/// Whether a config dependency delegated `delegated` may define `slot`.
///
/// Delegating `patchedDependencies` also covers `patchedDependencies.unused`:
/// a package's policy applies only to its own patches
/// ([`super::merge::merge_packages`]).
fn is_delegated(delegated: &[SettingSlot], slot: &SettingSlot) -> bool {
    let is_patch_policy =
        matches!(slot, SettingSlot::Setting(name) if name == "patchedDependencies.unused");
    delegated
        .iter()
        .any(|listed| {
            listed.covers(slot)
                || is_patch_policy
                    && matches!(listed, SettingSlot::Setting(name) if name == "patchedDependencies")
        })
}

/// Validate that every patch path in `patchedDependencies` stays inside
/// `package_dir`, then rebase it from `entry_dir` to `workspace_dir`.
pub(super) fn check_and_rebase_patch_paths(
    name: &str,
    package_dir: &Path,
    entry_dir: &Path,
    workspace_dir: &Path,
    settings: &mut Mapping,
) -> Result<(), IncludeError> {
    let Some(patched) = settings.get_mut("patchedDependencies") else {
        return Ok(());
    };
    let read_error = |source| IncludeError::ReadPackage { name: name.to_string(), source };
    let package_root = fs::canonicalize(package_dir).map_err(read_error)?;
    let Some(patched_map) = patched.as_mapping_mut() else {
        return Ok(());
    };
    let entries = if super::merge::is_patched_dependencies_section(patched_map) {
        patched_map.get_mut("rules").and_then(yaml_serde::Value::as_mapping_mut)
    } else {
        Some(patched_map)
    };
    let Some(entries) = entries else {
        return Ok(());
    };
    let ctx = PatchValidationContext {
        name,
        package_dir,
        package_root: &package_root,
        entry_dir,
        workspace_dir,
    };
    for (_, value) in entries.iter_mut() {
        validate_and_rebase_patch_entry(&ctx, value)?;
    }
    Ok(())
}

struct PatchValidationContext<'a> {
    name: &'a str,
    package_dir: &'a Path,
    package_root: &'a Path,
    entry_dir: &'a Path,
    workspace_dir: &'a Path,
}

fn validate_and_rebase_patch_entry(
    ctx: &PatchValidationContext<'_>,
    value: &mut yaml_serde::Value,
) -> Result<(), IncludeError> {
    let path_slot = match value {
        yaml_serde::Value::String(_) => Some(value),
        yaml_serde::Value::Mapping(map) => map.get_mut("path"),
        _ => None,
    };
    let Some(raw_path) = path_slot.as_deref().and_then(yaml_serde::Value::as_str) else {
        return Ok(());
    };
    let raw_path = raw_path.to_string();
    let invalid = |reason| IncludeError::InvalidPackageEntry {
        name: ctx.name.to_string(),
        entry: raw_path.clone(),
        reason,
    };
    let relative = Path::new(&raw_path);
    if raw_path.is_empty()
        || relative.is_absolute()
        || raw_path.contains(':')
        || raw_path.starts_with(['~', '$'])
    {
        return Err(invalid("patch path must be relative to the package"));
    }
    let resolved = fs::canonicalize(ctx.entry_dir.join(relative))
        .map_err(|_| {
            invalid("patch file does not exist or cannot be resolved inside the package")
        })?;
    let Ok(in_package) = resolved.strip_prefix(ctx.package_root) else {
        return Err(invalid("patch path resolves outside the package"));
    };
    if !resolved.is_file() {
        return Err(invalid("patch path is not a file"));
    }
    rebase_validated_patch_path(in_package, ctx, path_slot);
    Ok(())
}

fn rebase_validated_patch_path(
    in_package: &Path,
    ctx: &PatchValidationContext<'_>,
    path_slot: Option<&mut yaml_serde::Value>,
) {
    let safe_path = in_package.to_string_lossy().replace('\\', "/");
    let rebased_input = safe_path
        .starts_with(['~', '$'])
        .then(|| format!("./{safe_path}"));
    let target = rebased_input.as_deref().unwrap_or(&safe_path);
    if let Some(rebased) = super::rebase::rebase_path(target, ctx.package_dir, ctx.workspace_dir)
        && let Some(slot) = path_slot
    {
        *slot = yaml_serde::Value::String(rebased);
    }
}
