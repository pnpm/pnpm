use crate::{
    ImporterDepVersion,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
};
use pnpm_fs::{
    lexical_normalize_posix,
    relative_path,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use std::{
    collections::HashMap,
    path::Path,
};

/// The lockfile-relative directory that `link:` references to the importer
/// at `importer_id` point at, following the `publishConfig.directory` and
/// `linkDirectory` rules of the workspace resolver.
#[must_use]
pub fn importer_link_target(importer_id: &str, importer: &ProjectSnapshot) -> String {
    match importer.linked_publish_directory() {
        Some(publish_directory) => normalize_dir(&format!("{importer_id}/{publish_directory}")),
        None => normalize_dir(importer_id),
    }
}

/// Normalize `dir` without a trailing slash, so `dist/` and `dist` compare equal.
fn normalize_dir(dir: &str) -> String {
    let normalized = lexical_normalize_posix(dir);
    match normalized.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => trimmed.to_owned(),
        _ => normalized,
    }
}

/// Reconciling `publishDirectory` or `linkDirectory` moves where links to an
/// importer point. A dependent's `link:` reference that the fold took from the
/// branch lockfile still points at the old target, so the `pre_merge`
/// reference is restored when it points at the reconciled one. A reference
/// the fold introduced whole, either in an importer the fold added or as a
/// new edge on an importer the fold kept, has no `pre_merge` reference to
/// restore, so its link is rewritten to the reconciled target instead.
/// Explicit `link:` references name a fixed directory, so they are left
/// alone even when they point at a moved target.
///
/// `merged_link_targets` holds the [`importer_link_target`] of every importer
/// in the lockfile before reconciliation, including importers a filtered
/// install did not select, so a target two importers share is not taken for
/// one importer's. Reports whether any reference was restored.
pub fn restore_moved_links(
    importers: &mut HashMap<String, ProjectSnapshot>,
    pre_merge_importers: &HashMap<String, ProjectSnapshot>,
    merged_link_targets: &HashMap<String, String>,
    manifests: &[(String, &PackageManifest)],
) -> bool {
    let mut reconciled_targets: HashMap<&str, Vec<String>> = HashMap::new();
    let mut any_moved = false;
    for (importer_id, merged_target) in merged_link_targets {
        let Some(importer) = importers.get(importer_id) else { continue };
        let reconciled_target = importer_link_target(importer_id, importer);
        any_moved |= reconciled_target != *merged_target;
        reconciled_targets
            .entry(merged_target.as_str())
            .or_default()
            .push(reconciled_target);
    }
    if !any_moved {
        return false;
    }
    let mut restored = false;
    for (importer_id, manifest) in manifests {
        let Some(importer) = importers.get_mut(importer_id) else { continue };
        let pre_merge = pre_merge_importers.get(importer_id);
        let target =
            MovedLinkContext { importer_id, manifest, reconciled_targets: &reconciled_targets };
        restored |= target.restore_importer(importer, pre_merge);
    }
    restored
}

struct MovedLinkContext<'ctx> {
    importer_id: &'ctx str,
    manifest: &'ctx PackageManifest,
    /// Each merged link target mapped to the reconciled targets of the
    /// importers that had it. Several importers can share one merged target.
    reconciled_targets: &'ctx HashMap<&'ctx str, Vec<String>>,
}

impl MovedLinkContext<'_> {
    fn restore_importer(
        &self,
        importer: &mut ProjectSnapshot,
        pre_merge: Option<&ProjectSnapshot>,
    ) -> bool {
        let mut restored_specifiers = Vec::new();
        for (group, field) in [
            (DependencyGroup::Prod, &mut importer.dependencies),
            (DependencyGroup::Dev, &mut importer.dev_dependencies),
            (DependencyGroup::Optional, &mut importer.optional_dependencies),
        ] {
            let Some(dependencies) = field.as_mut() else { continue };
            let pre_deps = pre_merge.and_then(|pre| pre.get_map_by_group(group));
            self.restore_group(group, dependencies, pre_deps, &mut restored_specifiers);
        }
        if restored_specifiers.is_empty() {
            return false;
        }
        if let Some(specifiers) = importer.specifiers.as_mut() {
            specifiers.extend(restored_specifiers);
        }
        true
    }

    fn restore_group(
        &self,
        group: DependencyGroup,
        dependencies: &mut ResolvedDependencyMap,
        pre_deps: Option<&ResolvedDependencyMap>,
        restored_specifiers: &mut Vec<(String, String)>,
    ) {
        let declared_specs: HashMap<&str, &str> = self.manifest
            .dependencies([group])
            .collect();
        for (dep_name, merged_spec) in dependencies.iter_mut() {
            let dep_key = dep_name.to_string();
            let declared_spec = declared_specs.get(dep_key.as_str()).copied();
            let restored = match pre_deps.and_then(|pre_deps| pre_deps.get(dep_name)) {
                Some(pre_spec) => self.restore_from_pre_merge(merged_spec, pre_spec, declared_spec),
                None => self.rewrite_fold_added(merged_spec, declared_spec),
            };
            if restored {
                restored_specifiers.push((dep_key, merged_spec.specifier.clone()));
            }
        }
    }

    fn restore_from_pre_merge(
        &self,
        merged_spec: &mut ResolvedDependencySpec,
        pre_spec: &ResolvedDependencySpec,
        declared_spec: Option<&str>,
    ) -> bool {
        let expected_spec = declared_spec.unwrap_or(&merged_spec.specifier);
        let restore = pre_spec.specifier == expected_spec
            && self.is_moved_link(&merged_spec.version, &pre_spec.version);
        if restore {
            *merged_spec = pre_spec.clone();
        }
        restore
    }

    fn rewrite_fold_added(
        &self,
        merged_spec: &mut ResolvedDependencySpec,
        declared_spec: Option<&str>,
    ) -> bool {
        let specifier = merged_spec.specifier.as_str();
        if declared_spec.is_some_and(|declared| declared != specifier)
            || specifier.starts_with("link:")
        {
            return false;
        }
        let Some(version) = self.moved_link_rewrite(&merged_spec.version) else { return false };
        merged_spec.version = version;
        true
    }

    /// The `link:` to the reconciled target, or `None` when `version` does
    /// not point at a moved target that a single importer owns.
    fn moved_link_rewrite(&self, version: &ImporterDepVersion) -> Option<ImporterDepVersion> {
        let link_path = version.as_link_target()?;
        let resolved = self.resolve_link(link_path);
        let [reconciled_target] = self.reconciled_targets.get(resolved.as_str())?.as_slice() else {
            return None;
        };
        if *reconciled_target == resolved {
            return None;
        }
        let relative = relative_path(Path::new(self.importer_id), Path::new(reconciled_target));
        let relative = relative.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
        let relative = if relative.is_empty() { ".".to_owned() } else { relative };
        Some(ImporterDepVersion::Link(relative))
    }

    fn is_moved_link(&self, merged: &ImporterDepVersion, pre: &ImporterDepVersion) -> bool {
        let (ImporterDepVersion::Link(merged_path), ImporterDepVersion::Link(pre_path)) =
            (merged, pre)
        else {
            return false;
        };
        merged_path != pre_path
            && self.reconciled_targets
                .get(self.resolve_link(merged_path).as_str())
                .is_some_and(|targets| targets.contains(&self.resolve_link(pre_path)))
    }

    fn resolve_link(&self, link_path: &str) -> String {
        normalize_dir(&format!("{}/{link_path}", self.importer_id))
    }
}

#[cfg(test)]
mod tests;
