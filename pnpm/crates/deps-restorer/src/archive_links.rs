//! Which binaries keep the links in their archives.

use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    PackageKey,
    Prefix,
};
use pnpm_tarball::ArchiveLinks;

/// What the install of `package_key` does with the links in `binary`. The
/// archive of an `aqua:` or `gh-release:` tool keeps them. A runtime is
/// stored as earlier pnpm versions stored it.
pub(crate) fn archive_links(package_key: &PackageKey, binary: &BinaryResolution) -> ArchiveLinks {
    let is_tool =
        matches!(package_key.without_peer().suffix.prefix(), Prefix::Aqua | Prefix::GhRelease);
    let is_archive = matches!(
        binary.archive,
        BinaryArchive::Tarball | BinaryArchive::Zip | BinaryArchive::TarXz | BinaryArchive::TarZst,
    );
    if is_tool && is_archive { ArchiveLinks::Copy } else { ArchiveLinks::Skip }
}
