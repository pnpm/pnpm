use pnpm_checkable_integrity::CheckableIntegrity;
use pnpm_lockfile::{
    BinaryResolution,
    PackageKey,
};
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreIndex,
};
use pnpm_tarball::{
    ArchiveLinks,
    ArchiveStoreContext,
    TarballError,
};
use sha2::{
    Digest,
    Sha512,
};

/// Take over the row an earlier pnpm wrote for `binary`, while retaining it
/// for the pnpm that reads it. Such a row is under a key that names no
/// layout, with the manifest pnpm synthesizes now or the one it synthesized
/// before manifests had a license.
///
/// Those keys held the rows of every layout, so a row is taken only when
/// [`pnpm_tarball::row_fits_layout`] says its files can be this layout's.
pub(super) fn upgrade(
    store: &ArchiveStoreContext<'_>,
    key: &PackageKey,
    (binary, integrity): (&BinaryResolution, CheckableIntegrity<'_>),
    manifest: &[u8],
) -> Result<Option<pnpm_fs::CasPaths>, TarballError> {
    // No earlier pnpm stored the links of an archive.
    if crate::archive_links::archive_links(key, binary) == ArchiveLinks::Copy {
        return Ok(None);
    }
    let Some(index) = &store.index else { return Ok(None) };
    let package_id = key.pkg_id();
    let target = super::binary_manifest_index_key(manifest, binary, key);
    let row_at = |key: &str| {
        StoreIndex::get_shared(index, key)
            .inspect_err(|error| tracing::debug!(%error, "runtime cache row unavailable"))
            .ok()
            .flatten()
    };
    let mut current = row_at(&target);
    for (candidate, generated) in earlier_rows(manifest, binary, &package_id) {
        let Some(row) = row_at(&candidate).filter(|row| has_manifest(row, &generated)) else {
            continue;
        };
        if pnpm_store_dir::pkg_content_mismatch(row.manifest.as_ref(), &candidate).is_some() {
            continue;
        }
        // An earlier row is needed only when the row under the target key
        // cannot be used. The install reads that row itself.
        if current
            .take()
            .is_some_and(|current| verified_files(store, &current).is_some())
        {
            return Ok(None);
        }
        if let Some(paths) = upgrade_row(store, row, (binary, integrity, manifest), target.clone())?
        {
            return Ok(Some(paths));
        }
    }
    Ok(None)
}

/// Each key an earlier pnpm filed the row of `binary` under, with the
/// `package.json` that pnpm generated into the row.
fn earlier_rows(
    manifest: &[u8],
    binary: &BinaryResolution,
    package_id: &str,
) -> Vec<(String, Vec<u8>)> {
    let integrity = binary.integrity.to_string();
    let without_layout = |manifest: &[u8]| {
        pnpm_tarball::store_index_key_without_layout(manifest, &integrity, package_id)
    };
    let mut rows = vec![(without_layout(manifest), manifest.to_vec())];
    if let Some(previous) = manifest_without_license(manifest) {
        let plain_key = pnpm_store_dir::store_index_key(&integrity, package_id);
        rows.push((without_layout(&previous), previous.clone()));
        rows.push((plain_key, previous));
    }
    rows
}

/// Whether the `package.json` of `row` is the `generated` one.
fn has_manifest(row: &PackageFilesIndex, generated: &[u8]) -> bool {
    row.files
        .get("package.json")
        .is_some_and(|file| {
            file.mode == 0o644 && file.digest == format!("{:x}", Sha512::digest(generated))
        })
}

fn manifest_without_license(manifest: &[u8]) -> Option<Vec<u8>> {
    let mut value: serde_json::Value =
        serde_json::from_slice(manifest).expect("serialized runtime manifest");
    value.as_object_mut()?.remove("license")?;
    Some(serde_json::to_vec(&value).expect("serialize runtime manifest"))
}

fn upgrade_row(
    store: &ArchiveStoreContext<'_>,
    mut row: PackageFilesIndex,
    (binary, integrity, manifest): (&BinaryResolution, CheckableIntegrity<'_>, &[u8]),
    target: String,
) -> Result<Option<pnpm_fs::CasPaths>, TarballError> {
    let Some(mut files) = verified_files(store, &row)
        .filter(|files| pnpm_tarball::row_fits_layout(files, integrity, binary.archive))
    else {
        return Ok(None);
    };
    let Some(writer) = store.index_writer.as_ref().filter(|writer| writer.is_enabled()) else {
        return Ok(Some(files));
    };
    row.side_effects = None;
    row.remote_side_effects_quarantine = None;
    let parsed = serde_json::from_slice(manifest).expect("serialized runtime manifest");
    row.manifest = pnpm_package_manifest::normalize_bundled_manifest(&parsed);
    let written = store.dir.write_cas_file(manifest, false).map_err(TarballError::WriteCasFile)?;
    row.files.insert("package.json".into(), written.index_entry(0o644, None));
    files.insert("package.json".into(), written.file);
    writer.queue_blocking(target, row);
    Ok(Some(files))
}

/// The files of `row`, when the store holds them as the row says.
fn verified_files(
    store: &ArchiveStoreContext<'_>,
    row: &PackageFilesIndex,
) -> Option<pnpm_fs::CasPaths> {
    let files = PackageFilesIndex {
        algo: row.algo.clone(),
        files: row.files.clone(),
        ..Default::default()
    };
    let verified = if store.verify_integrity {
        pnpm_store_dir::check_pkg_files_integrity(&store.dir, files, &store.verified_files_cache)
    } else {
        pnpm_store_dir::build_file_maps_from_index(&store.dir, files)
    };
    verified.passed.then_some(verified.files_map)
}
