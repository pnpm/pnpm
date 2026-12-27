use super::{
    UpdateWorkspaceManifestError,
    edit,
    has_control_char,
    model::Manifest,
    routing::read_owning_manifest,
    unsupported_inline_key,
    write_or_remove_manifest,
};
use indexmap::IndexMap;
use std::path::{
    Path,
    PathBuf,
};

/// Write `name → specifier` entries into `dir`'s `pnpm-workspace.yaml`
/// `configDependencies:` block (creating the file/block if absent),
/// preserving the rest of the document's formatting and reading, parsing,
/// and writing the file at most once. Used by `pnpm add --config`; the
/// resolved integrity is recorded separately in the env lockfile, so only
/// the clean specifier is written here.
pub fn set_config_dependencies<'a>(
    dir: &Path,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, mut manifest) = read_owning_manifest(dir, "configDependencies")?;
    let path = target.path.clone();

    let entries: Vec<(&str, &str)> = entries.into_iter().collect();
    if !entries.is_empty()
        && let Some(key) =
            unsupported_inline_key(manifest.document.text(), &[&["configDependencies"]])
    {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock { path, key });
    }

    if entries.is_empty() {
        return Ok(());
    }
    let changed = edit::add_config_dependencies(&mut manifest, entries)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path, source })?;
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

/// Upsert a single `selector → patch` entry into `dir`'s owning
/// `patchedDependencies:` block, preserving any existing structured sections,
/// detailed metadata, and config-dependency patches.
pub fn upsert_patched_dependency(
    dir: &Path,
    selector: &str,
    patch: &str,
) -> Result<(), UpdateWorkspaceManifestError> {
    commit_patched_dependency(dir, selector, patch, edit::PatchFixClaimMode::Keep)
}

/// Upsert a single `selector → patch` entry into `dir`'s owning
/// `patchedDependencies:` block, optionally clearing stale `fixes:` claims
/// on an existing detailed entry when patch content changed.
pub fn commit_patched_dependency(
    dir: &Path,
    selector: &str,
    patch: &str,
    fix_mode: edit::PatchFixClaimMode,
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, mut manifest) = read_owning_manifest(dir, "patchedDependencies")?;
    let path = target.path.clone();
    let patch = target.path_from(dir, patch);

    let section_path = manifest.document.sections.patched_dependencies();
    let affected_non_scalars = if matches!(fix_mode, edit::PatchFixClaimMode::Clear) {
        edit::matching_non_scalar_selectors(&manifest, Some(&target.base_dir), selector, &patch)
    } else if manifest.patched_dependencies.non_scalars.contains_key(selector) {
        vec![selector.to_string()]
    } else {
        Vec::new()
    };
    if let Some(key) =
        check_patched_entry_layouts(manifest.document.text(), section_path, &affected_non_scalars)
    {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock { path, key });
    }

    let changed = edit::upsert_patched_dependency(
        &mut manifest,
        Some(&target.base_dir),
        selector,
        &patch,
        fix_mode,
    )
    .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.clone(), source })?;
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

/// Merge `patched_dependencies` into `dir`'s `pnpm-workspace.yaml`
/// `patchedDependencies:` block, preserving the rest of the document's
/// formatting.
pub fn set_patched_dependencies(
    dir: &Path,
    patched_dependencies: &IndexMap<String, String>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, manifest) = read_owning_manifest(dir, "patchedDependencies")?;
    let patched_dependencies: IndexMap<String, String> = patched_dependencies
        .iter()
        .map(|(selector, patch)| (selector.clone(), target.path_from(dir, patch)))
        .collect();
    write_patched_dependencies(&target, manifest, &patched_dependencies)
}

/// Remove the `selectors` entries from the `patchedDependencies:` block of the
/// file that owns it in `dir`'s workspace.
pub fn remove_patched_dependencies(
    dir: &Path,
    selectors: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, manifest) = read_owning_manifest(dir, "patchedDependencies")?;
    let remaining: IndexMap<String, String> = declared_patches(&manifest)
        .filter(|(selector, _)| !selectors.contains(selector))
        .map(|(selector, patch)| (selector.clone(), patch.clone()))
        .collect();
    write_patched_dependencies(&target, manifest, &remaining)
}

/// Each `patchedDependencies` selector that [`remove_patched_dependencies`]
/// can remove, with the patch file its declaration names, as a path that is
/// not lexically normalized. A block that a config dependency owns has none.
pub fn removable_patched_dependencies(
    dir: &Path,
) -> Result<IndexMap<String, PathBuf>, UpdateWorkspaceManifestError> {
    let (target, manifest) = match read_owning_manifest(dir, "patchedDependencies") {
        Ok(owning) => owning,
        Err(UpdateWorkspaceManifestError::OwnedByConfigDependency { .. }) => {
            return Ok(IndexMap::new());
        }
        Err(error) => return Err(error),
    };
    Ok(declared_patches(&manifest)
        .map(|(selector, patch)| (selector.clone(), target.resolve(dir, patch)))
        .collect())
}

/// Each selector of `manifest`'s `patchedDependencies:` block with its patch
/// path as written.
fn declared_patches(manifest: &crate::model::Manifest) -> impl Iterator<Item = (&String, &String)> {
    manifest.patched_dependencies.scalars
        .iter()
        .flatten()
        .chain(&manifest.patched_dependencies.non_scalars)
}

/// Make `patched_dependencies`, whose paths are relative to `target`, the
/// entries of `manifest`'s `patchedDependencies:` block.
fn write_patched_dependencies(
    target: &crate::routing::ManifestTarget,
    mut manifest: crate::model::Manifest,
    patched_dependencies: &IndexMap<String, String>,
) -> Result<(), UpdateWorkspaceManifestError> {
    let path = target.path.clone();
    if let Some(err) = check_bulk_patch_layouts(&manifest, patched_dependencies, &path) {
        return Err(err);
    }

    let changed = edit::add_patched_dependencies(&mut manifest, patched_dependencies)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.clone(), source })?;
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(target, manifest)
}

fn check_bulk_patch_layouts(
    manifest: &crate::model::Manifest,
    patched_dependencies: &IndexMap<String, String>,
    path: &Path,
) -> Option<UpdateWorkspaceManifestError> {
    let section_path = manifest.document.sections.patched_dependencies();
    let edited_non_scalars: Vec<String> = manifest.patched_dependencies
        .non_scalars
        .iter()
        .filter(|(key, existing_path)| {
            patched_dependencies
                .get(*key)
                .is_none_or(|next_path| next_path != *existing_path)
        })
        .map(|(key, _)| key.clone())
        .collect();
    if patched_dependencies.is_empty() && edited_non_scalars.is_empty() && section_path.len() == 1 {
        return None;
    }
    check_patched_entry_layouts(manifest.document.text(), section_path, &edited_non_scalars)
        .map(|key| UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        })
}

fn check_patched_entry_layouts(
    text: &str,
    section_path: &[&str],
    selectors: &[String],
) -> Option<String> {
    let owned: Vec<Vec<&str>> = selectors
        .iter()
        .map(|selector| {
            let mut entry_path = section_path.to_vec();
            entry_path.push(selector.as_str());
            entry_path
        })
        .collect();
    let mut paths: Vec<&[&str]> = Vec::with_capacity(section_path.len() + owned.len());
    for len in 1..=section_path.len() {
        paths.push(&section_path[..len]);
    }
    for entry_path in &owned {
        paths.push(entry_path.as_slice());
    }
    unsupported_inline_key(text, &paths)
}

/// Upsert `selector → specifier` entries into `dir`'s `pnpm-workspace.yaml`
/// `overrides:` block (creating the file/block if absent), preserving the
/// rest of the document's formatting, and write the file back only when
/// something actually changed. Used by `pnpm link` to record `link:`
/// overrides and by `pnpm audit --fix` to force non-vulnerable versions.
/// A hand-written non-string (parent-scoped object) value is refused rather
/// than clobbered.
///
/// `entries` is iterated in its own order; pass an ordered map for a
/// deterministic result.
pub fn set_overrides<'a, Entries>(
    dir: &Path,
    entries: Entries,
) -> Result<(), UpdateWorkspaceManifestError>
where
    Entries: IntoIterator<Item = (&'a str, &'a str)>,
{
    let (target, mut manifest) = read_owning_manifest(dir, "overrides")?;
    let path = target.path.clone();

    let entries: Vec<(&str, &str)> = entries.into_iter().collect();
    if !entries.is_empty()
        && let Some(key) = unsupported_inline_key(
            manifest.document.text(),
            &[&["overrides"], manifest.document.sections.overrides()],
        )
    {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock { path, key });
    }

    if let Some(value) = first_control_char_override(&entries) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path,
            value: value.to_string(),
        });
    }
    // Refuse to overwrite a hand-written non-string (parent-scoped object)
    // override value with a scalar, that would corrupt config.
    if let Some((selector, _)) = entries
        .iter()
        .find(|(selector, _)| manifest.non_scalar_overrides.contains(*selector))
    {
        return Err(UpdateWorkspaceManifestError::OverrideConflict {
            key: (*selector).to_string(),
            path,
        });
    }

    if entries.is_empty() {
        return Ok(());
    }
    let rebased = entries
        .into_iter()
        .map(|(selector, specifier)| (selector, target.specifier_from(dir, specifier)));
    let changed = edit::add_overrides_batch(&mut manifest, rebased)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path, source })?;
    if !changed {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

/// The first selector or specifier holding a control character, if any.
fn first_control_char_override<'a>(entries: &[(&'a str, &'a str)]) -> Option<&'a str> {
    entries
        .iter()
        .flat_map(|(selector, specifier)| [*selector, *specifier])
        .find(|value| has_control_char(value))
}

/// Set `dir`'s `pnpm-workspace.yaml` audit ignore list to `ghsas` (the
/// complete desired list), targeting whichever spelling the manifest uses
/// (the canonical `audit.ignore` wins over the deprecated
/// `auditConfig.ignoreGhsas`, matching the reader's precedence, and the
/// shadowed deprecated list is removed when both are present) creating the
/// file plus an `auditConfig:` block when neither is present.
/// Preserves the rest of the document's formatting and writes the file back
/// only when something actually changed. Used by `pnpm audit --ignore` /
/// `--ignore-unfixable` and the `audit.ignorePrune` cleanup to persist
/// suppressed advisories.
pub fn set_audit_ignore_ghsas(
    dir: &Path,
    ghsas: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, mut manifest) = read_owning_manifest(dir, "audit")?;
    let path = target.path.clone();

    if let Some(bad) = ghsas.iter().find(|ghsa| has_control_char(ghsa)) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path,
            value: bad.clone(),
        });
    }

    if let Some(key) = unsupported_inline_key(
        manifest.document.text(),
        &[&["auditConfig"], &["auditConfig", "ignoreGhsas"], &["audit"], &["audit", "ignore"]],
    ) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock { path, key });
    }

    if !edit::set_audit_ignore_ghsas(&mut manifest, ghsas) {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

/// Replace the complete list of release age exclusions in its owning file.
pub fn set_minimum_release_age_excludes(
    dir: &Path,
    excludes: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, mut manifest) = read_owning_manifest(dir, "minimumReleaseAgeExclude")?;
    if !replace_age_excludes(&mut manifest, excludes, &target.path)? {
        return Ok(());
    }
    write_or_remove_manifest(&target, manifest)
}

pub(super) fn replace_age_excludes(
    manifest: &mut Manifest,
    excludes: &[String],
    path: &Path,
) -> Result<bool, UpdateWorkspaceManifestError> {
    if let Some(bad) = excludes.iter().find(|exclude| has_control_char(exclude)) {
        return Err(UpdateWorkspaceManifestError::InvalidControlCharacter {
            path: path.to_path_buf(),
            value: bad.clone(),
        });
    }
    if (manifest.exceptions.nested_age || !excludes.is_empty())
        && manifest.exceptions.release_age.as_deref().unwrap_or_default() == excludes
    {
        return Ok(false);
    }
    if let Some(key) = unsupported_age_key(manifest) {
        return Err(UpdateWorkspaceManifestError::UnsupportedInlineBlock {
            path: path.to_path_buf(),
            key,
        });
    }
    Ok(edit::set_minimum_release_age_excludes(manifest, excludes))
}

fn unsupported_age_key(manifest: &Manifest) -> Option<String> {
    let paths: &[&[&str]] = if manifest.exceptions.nested_age {
        &[&["agePolicy"], &["agePolicy", "exclude"]]
    } else {
        &[&["minimumReleaseAgeExclude"]]
    };
    unsupported_inline_key(manifest.document.text(), paths)
}

/// Delete `selectors` from `dir`'s `pnpm-workspace.yaml` `overrides:` block,
/// dropping the block (and the file, once it has no other top-level keys)
/// when nothing remains, and writing back only when something actually
/// changed. A missing file is a no-op. The inverse of [`set_overrides`];
/// used by `pnpm unlink` to drop link: overrides.
pub fn remove_overrides(
    dir: &Path,
    selectors: &[String],
) -> Result<(), UpdateWorkspaceManifestError> {
    let (target, mut manifest) = read_owning_manifest(dir, "overrides")?;

    if !edit::remove_overrides(&mut manifest, selectors) {
        return Ok(());
    }

    write_or_remove_manifest(&target, manifest)
}

pub(super) fn unsupported_policy_prune(
    manifest: &Manifest,
    opts: &super::UpdateWorkspaceManifestOptions<'_>,
) -> Option<String> {
    let resolved = opts.resolved_package_versions?;
    let exceptions = &manifest.exceptions;
    let check = |current: &[String], key: String, nested: bool| {
        let pruned =
            pnpm_config::version_policy::drop_unresolved_package_version_specs(current, resolved);
        // A flat list can be removed as a whole without rewriting any of its items.
        (pruned != current && (nested || !pruned.is_empty())).then_some(key)
    };
    if opts.prune_minimum_release_age_excludes
        && let Some(current) = exceptions.release_age.as_deref()
        && let Some(key) = unsupported_age_key(manifest)
        && let Some(key) = check(current, key, exceptions.nested_age)
    {
        return Some(key);
    }
    if opts.prune_trust_policy_excludes && exceptions.nested_trust {
        let current = exceptions.trust_policy.as_deref()?;
        let key = unsupported_inline_key(
            manifest.document.text(),
            &[&["trustPolicy"], &["trustPolicy", "exclude"]],
        )?;
        return check(current, key, true);
    }
    None
}
