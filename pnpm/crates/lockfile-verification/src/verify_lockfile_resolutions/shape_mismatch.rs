use pnpm_lockfile::{
    LockfileResolution,
    PkgNameVerPeer,
    Prefix,
    VersionPart,
    is_tarball_filename,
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
///   `crate:` key;
/// - a local-filesystem resolution (`directory` or `file:` tarball) must have
///   a `file:` key whose workspace containment agrees with its target path;
/// - a `file:` key must have a local-filesystem or custom resolution, or an
///   integrity-only one if it names a tarball;
/// - a local-git resolution must have a matching `git+file:` key.
pub(super) fn shape_mismatch_reason(
    key: &PkgNameVerPeer,
    resolution: &LockfileResolution,
    shape_ctx: FileShapeContext<'_>,
) -> Option<&'static str> {
    if has_registry_shape_mismatch(key, resolution) {
        return Some("a registry-style dependency path is backed by a non-registry resolution");
    }
    let crate_key = key.suffix.prefix() == Prefix::Crate;
    let crate_resolution = matches!(resolution, LockfileResolution::Crate(_));
    if crate_key && !crate_resolution {
        return Some("a crate dependency path is backed by a non-crate resolution");
    }
    if crate_resolution && !crate_key {
        return Some("a crate resolution backs a non-crate dependency path");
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
        LockfileResolution::Variations(variations) => {
            variations.variants.is_empty()
                || variations.variants
                    .iter()
                    .any(|variant| {
                        file_key_mismatches_local_target(key_path, &variant.resolution, shape_ctx)
                    })
        }
        // A local tarball entry may record only its integrity.
        LockfileResolution::Registry(_) => !is_tarball_filename(key_path),
        // Only a fetcher from the project's own pnpmfile can fetch it.
        LockfileResolution::Custom(_) => false,
        LockfileResolution::Binary(_)
        | LockfileResolution::Crate(_)
        | LockfileResolution::Git(_) => true,
    }
}
