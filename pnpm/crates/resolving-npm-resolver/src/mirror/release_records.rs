//! The on-disk cache of release records
//! (`<registry><name>/<version>+r<revision>`), which never change, so they are
//! kept with no expiry.

use std::path::{
    Path,
    PathBuf,
};

use super::{
    EncodeRegistryError,
    encode_pkg_name,
    get_registry_name,
};

/// Mirror directory for release records, read from registries declared
/// `serverType: pnpr`.
pub const RELEASE_RECORDS_DIR: &str = "v12/metadata-pnpr-records";

/// Which copy of a record a path names: the shared one a registry served
/// publicly, or the caller-gated one it served `private, no-store`, whose
/// reads need a current access check before reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    Shared,
    Gated,
}

/// Where the record of `revision` of `pkg_name@version` from `registry` is
/// kept under the `meta_dir` root of `cache_dir`. A gated record's file name
/// says so, so a read can tell it needs a current access check before it is
/// reused.
pub fn release_record_path(
    cache_dir: &Path,
    meta_dir: &str,
    registry: &str,
    pkg_name: &str,
    (version, revision): (&str, u64),
    kind: RecordKind,
) -> Result<PathBuf, EncodeRegistryError> {
    let file = match kind {
        RecordKind::Shared => format!("{version}+r{revision}.json"),
        RecordKind::Gated => format!("{version}+r{revision}.gated.json"),
    };
    Ok(cache_dir
        .join(meta_dir)
        .join(get_registry_name(registry)?)
        .join(encode_pkg_name(pkg_name))
        .join(file))
}
