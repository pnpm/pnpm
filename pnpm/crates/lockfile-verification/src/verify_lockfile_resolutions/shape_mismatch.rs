use pnpm_lockfile::{
    LockfileResolution,
    PkgNameVerPeer,
    Prefix,
    VersionPart,
};

use super::{
    file_url_shape::{
        FileShapeContext,
        file_url_matches_target,
    },
    local_containment::roots::normalize_rel_dir,
    local_git_shape::{
        has_local_git_resolution,
        is_local_git_key,
        local_git_key_mismatches_target,
        local_git_key_raw_path,
    },
    offline_checks::{
        has_local_filesystem_resolution,
        is_registry_shaped_resolution,
        strip_file_url_prefix,
    },
};

/// Check offline invariants between a `packages:` key and its resolution:
/// - a registry-style key must have a registry-shaped resolution;
/// - a `crate:` key must have a crate resolution, and a crate resolution a
///   `crate:` key, and likewise for `pypi:`;
/// - a local-filesystem resolution (`directory` or `file:` tarball) must have
///   a `file:` key whose workspace containment agrees with its target path;
/// - a local-git resolution must have a matching `git+file:` key.
pub(super) fn shape_mismatch_reason(
    key: &PkgNameVerPeer,
    resolution: &LockfileResolution,
    shape_ctx: FileShapeContext<'_>,
) -> Option<&'static str> {
    if has_registry_shape_mismatch(key, resolution) {
        return Some("a registry-style dependency path is backed by a non-registry resolution");
    }
    if let Some(reason) = named_tool_shape_mismatch_reason(key, resolution) {
        return Some(reason);
    }
    if !matches!(key.suffix.version(), VersionPart::File(_))
        && has_local_filesystem_resolution(resolution)
    {
        return Some("a non-file dependency path is backed by a local filesystem resolution");
    }
    if let VersionPart::File(key_path) = key.suffix.version()
        && file_key_mismatches_local_target(key_path, resolution, shape_ctx)
    {
        return Some("a file dependency path does not match its local resolution target");
    }
    local_git_shape_mismatch_reason(key, resolution, shape_ctx)
}

/// A `crate:` or `pypi:` key without the resolution of its kind, or that
/// resolution under another key. A `pypi:` key is backed by one wheel or
/// by variants that are all wheels.
fn named_tool_shape_mismatch_reason(
    key: &PkgNameVerPeer,
    resolution: &LockfileResolution,
) -> Option<&'static str> {
    let is_crate = matches!(resolution, LockfileResolution::Crate(_));
    let kinds = [
        (
            Prefix::Crate,
            (is_crate, is_crate),
            "a crate dependency path is backed by a non-crate resolution",
            "a crate resolution backs a non-crate dependency path",
        ),
        (
            Prefix::Pypi,
            (resolution.pypi_wheels().is_some(), holds_wheel(resolution)),
            "a pypi dependency path is backed by a non-pypi resolution",
            "a pypi resolution backs a non-pypi dependency path",
        ),
    ];
    kinds
        .into_iter()
        .find_map(|(prefix, (backs_key, appears), key_alone, resolution_alone)| {
            match key.suffix.prefix() == prefix {
                true if !backs_key => Some(key_alone),
                false if appears => Some(resolution_alone),
                _ => None,
            }
        })
}

/// Whether `resolution` is a wheel or has one among its variants.
fn holds_wheel(resolution: &LockfileResolution) -> bool {
    match resolution {
        LockfileResolution::Pypi(_) => true,
        LockfileResolution::Variations(variations) => variations.variants
            .iter()
            .any(|variant| matches!(variant.resolution, LockfileResolution::Pypi(_))),
        _ => false,
    }
}

fn local_git_shape_mismatch_reason(
    key: &PkgNameVerPeer,
    resolution: &LockfileResolution,
    shape_ctx: FileShapeContext<'_>,
) -> Option<&'static str> {
    if !is_local_git_key(key) && has_local_git_resolution(resolution) {
        return Some("a non-local-git dependency path is backed by a local git resolution");
    }
    if let Some(key_path) = local_git_key_raw_path(key)
        && local_git_key_mismatches_target(key_path, resolution, shape_ctx)
    {
        return Some("a local git dependency path does not match its git repository target");
    }
    None
}

fn has_registry_shape_mismatch(key: &PkgNameVerPeer, resolution: &LockfileResolution) -> bool {
    key.suffix.prefix() == Prefix::None
        && matches!(
            key.suffix.version(),
            VersionPart::Semver(_) | VersionPart::RegistryQualified { .. },
        )
        && !is_registry_shaped_resolution(resolution)
}

pub(super) fn file_key_mismatches_local_target(
    key_path: &str,
    resolution: &LockfileResolution,
    shape_ctx: FileShapeContext<'_>,
) -> bool {
    match resolution {
        LockfileResolution::Directory(dir) => {
            if !key_path.starts_with("//") {
                return normalize_rel_dir(key_path) != normalize_rel_dir(&dir.directory);
            }
            !file_url_matches_target(key_path, &dir.directory, shape_ctx)
        }
        LockfileResolution::Tarball(tarball) => {
            // A remote tarball has its own URL key, so one behind a `file:`
            // key disguises its source.
            let Some(tar_path) = strip_file_url_prefix(&tarball.tarball) else {
                return true;
            };
            if !key_path.starts_with("//") {
                return normalize_rel_dir(key_path) != normalize_rel_dir(tar_path);
            }
            !file_url_matches_target(key_path, tar_path, shape_ctx)
        }
        LockfileResolution::Variations(variations) => variations.variants
            .iter()
            .any(|variant| {
                file_key_mismatches_local_target(key_path, &variant.resolution, shape_ctx)
            }),
        LockfileResolution::Git(_) => true,
        _ => false,
    }
}
