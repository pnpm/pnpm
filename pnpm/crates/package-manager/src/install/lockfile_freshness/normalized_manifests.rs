//! The importer manifests as the lockfile records their specifiers: with the
//! configured overrides applied.

use pnpm_package_manifest::PackageManifest;
use std::{
    borrow::Cow,
    path::Path,
};

/// `manifests` with `overrider` applied. A manifest no override rewrites is
/// borrowed as loaded, since it already reads as the lockfile records it.
pub(super) fn override_normalized_manifests<'manifest>(
    manifests: &[(String, &'manifest PackageManifest)],
    overrider: Option<&crate::VersionsOverrider>,
) -> Vec<(String, Cow<'manifest, PackageManifest>)> {
    manifests
        .iter()
        .map(|(importer_id, manifest)| {
            let normalized = match overrider {
                Some(overrider) if overrider.has_applicable_override(manifest.value()) => {
                    let mut normalized = (*manifest).clone();
                    let project_dir = manifest
                        .path()
                        .parent()
                        .unwrap_or_else(|| Path::new("."));
                    overrider.apply(&mut normalized, Some(project_dir));
                    Cow::Owned(normalized)
                }
                _ => Cow::Borrowed(*manifest),
            };
            (importer_id.clone(), normalized)
        })
        .collect()
}
