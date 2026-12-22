//! The generated workspace behind the workspace-heavy scenario: many
//! workspace projects that all resolve one registry package whose packument
//! is tens of megabytes, the shape of
//! [pnpm/pnpm#13077](https://github.com/pnpm/pnpm/issues/13077), where
//! concurrent importers each re-serialized the same packument and exhausted
//! the V8 heap. The timed offline resolve re-reads that packument once per
//! importer, so a regression that stops sharing it multiplies peak memory by
//! the importer count, which is what `--measure-memory` records.

use super::{
    peer_heavy,
    server_config::{
        mint_pnpr_token,
        serves_npm_under_base_path,
    },
};
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64,
};
use serde_json::{
    Map,
    Value,
    json,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

const PUBLISHED_AT: &str = "2020-01-01T00:00:00.000Z";

// This many projects, each resolving the one shared heavy packument.
pub(super) const WORKSPACE_HEAVY_PACKAGE: &str = "@pnpmtest/heavy-packument";
pub(super) const WORKSPACE_HEAVY_VERSION: &str = "1.0.0";
pub(super) const WORKSPACE_HEAVY_PROJECT_COUNT: usize = 25;
// 20,000 versions with a ~1.4 KB padded `directories` entry each land the
// packument at ~33 MB, like the ~31 MB packument of a popular package.
pub(super) const WORKSPACE_HEAVY_VERSION_COUNT: usize = 20_000;
pub(super) const WORKSPACE_HEAVY_PADDING_BYTES: usize = 1_400;

pub(super) fn root_manifest() -> String {
    serde_json::to_string_pretty(&json!({
        "name": "workspace-heavy-benchmark-root",
        "version": "0.0.0",
        "private": true,
        "dependencies": { WORKSPACE_HEAVY_PACKAGE: WORKSPACE_HEAVY_VERSION },
    }))
    .expect("serialize workspace-heavy root manifest")
}

/// Write the fixture's projects under `<dst_dir>/packages`, each depending on
/// the heavy package, so every importer resolves the same packument.
pub(super) fn create_projects(dst_dir: &Path) {
    let packages_dir = dst_dir.join("packages");
    if packages_dir.exists() {
        fs::remove_dir_all(&packages_dir).expect("clear the workspace-heavy projects");
    }
    for index in 0..WORKSPACE_HEAVY_PROJECT_COUNT {
        let dir = packages_dir.join(format!("project-{index:02}"));
        fs::create_dir_all(&dir).expect("create a workspace-heavy project directory");
        fs::write(dir.join("package.json"), project_manifest(index))
            .expect("write a workspace-heavy manifest");
    }
}

fn project_manifest(index: usize) -> String {
    serde_json::to_string_pretty(&json!({
        "name": format!("@pnpmtest/heavy-benchmark-project-{index:02}"),
        "version": "1.0.0",
        "private": true,
        "dependencies": { WORKSPACE_HEAVY_PACKAGE: WORKSPACE_HEAVY_VERSION },
    }))
    .expect("serialize a workspace-heavy project manifest")
}

/// Commit the heavy package's packument to the registry's database at
/// `database`. Its archive is never fetched (the scenario resolves
/// lockfile-only), so none is written.
pub(crate) fn seed_workspace_heavy_registry(database: PathBuf) {
    pnpr_fixtures::write_packuments_into(
        database,
        vec![(WORKSPACE_HEAVY_PACKAGE.to_string(), heavy_packument())],
    );
}

/// Publish the heavy package to the revision mock on `mock_port`, so its own
/// `pnpr` stores the packument in its own database.
pub(super) fn publish_workspace_heavy_to(mock_port: u16) {
    let origin = format!("http://127.0.0.1:{mock_port}");
    let registry = if serves_npm_under_base_path(mock_port) {
        pnpm_registry_mock::npm_registry_url(&origin)
    } else {
        format!("{origin}/")
    };
    eprintln!("Publishing the workspace-heavy package to the revision mock at {registry}...");
    peer_heavy::publish_documents_blocking(
        &registry,
        mint_pnpr_token(mock_port),
        vec![(WORKSPACE_HEAVY_PACKAGE.to_string(), heavy_publish_document())],
    );
}

/// The heavy package's packument: [`WORKSPACE_HEAVY_VERSION_COUNT`] versions,
/// each with a padded `directories` entry, sized like the ~31 MB packument of
/// a popular package.
pub(super) fn heavy_packument() -> Value {
    json!({
        "name": WORKSPACE_HEAVY_PACKAGE,
        "dist-tags": { "latest": WORKSPACE_HEAVY_VERSION },
        "versions": version_manifests(&version_archives()),
        "time": { "created": PUBLISHED_AT, "modified": PUBLISHED_AT },
    })
}

/// The npm publish document of the heavy package. The server requires a
/// tarball attachment per new version and checks each archive's
/// `package.json` version against its publication slot, so every attachment
/// carries the archive built from that same version's manifest.
fn heavy_publish_document() -> Value {
    let archives = version_archives();
    let attachments: Map<String, Value> = archives
        .iter()
        .map(|(version, archive)| {
            (
                archive_file_for_version(version),
                json!({
                    "content_type": "application/octet-stream",
                    "data": BASE64.encode(archive),
                    "length": archive.len(),
                }),
            )
        })
        .collect();
    json!({
        "_id": WORKSPACE_HEAVY_PACKAGE,
        "name": WORKSPACE_HEAVY_PACKAGE,
        "dist-tags": { "latest": WORKSPACE_HEAVY_VERSION },
        "versions": version_manifests(&archives),
        "_attachments": Value::Object(attachments),
    })
}

/// Every version id paired with the archive that publishes it.
fn version_archives() -> Vec<(String, Vec<u8>)> {
    version_ids()
        .map(|version| {
            let archive = version_archive(&version);
            (version, archive)
        })
        .collect()
}

/// Every version's manifest, `dist` included, each pointing at its own
/// attachment file with the integrity of that file's own archive.
fn version_manifests(archives: &[(String, Vec<u8>)]) -> Map<String, Value> {
    archives
        .iter()
        .map(|(version, archive)| {
            let integrity = ssri::IntegrityOpts::new()
                .algorithm(ssri::Algorithm::Sha512)
                .chain(archive)
                .result();
            let dist = json!({
                "tarball": format!(
                    "http://example.test/{WORKSPACE_HEAVY_PACKAGE}/-/{}",
                    archive_file_for_version(version),
                ),
                "integrity": integrity.to_string(),
            });
            let manifest = json!({
                "name": WORKSPACE_HEAVY_PACKAGE,
                "version": version,
                // `description` is stripped from the abbreviated install
                // metadata the client requests, so the padding lives in
                // `directories`, which survives abbreviation verbatim.
                "directories": { "lib": padding() },
                "dist": dist,
            });
            (version.clone(), manifest)
        })
        .collect()
}

/// The packument's version ids: the pinned [`WORKSPACE_HEAVY_VERSION`] plus
/// [`WORKSPACE_HEAVY_VERSION_COUNT`] padding versions.
fn version_ids() -> impl Iterator<Item = String> {
    (0..WORKSPACE_HEAVY_VERSION_COUNT).map(|index| {
        if index == 0 { WORKSPACE_HEAVY_VERSION.to_string() } else { format!("0.{index}.0") }
    })
}

/// The attachment file name that publishes `version`.
fn archive_file_for_version(version: &str) -> String {
    format!("heavy-packument-{version}.tgz")
}

/// The archive publishing `version`: built from that version's own manifest,
/// since the registry rejects an archive whose `package.json` version does
/// not match its publication slot.
fn version_archive(version: &str) -> Vec<u8> {
    peer_heavy::tarball(&heavy_package_json(version))
}

/// The `package.json` the heavy package's archive holds for `version`: its
/// manifest without its `dist`.
fn heavy_package_json(version: &str) -> Value {
    peer_heavy::package_json(&json!({
        "name": WORKSPACE_HEAVY_PACKAGE,
        "version": version,
        "directories": { "lib": padding() },
    }))
}

/// A deterministic filler string of exactly [`WORKSPACE_HEAVY_PADDING_BYTES`]
/// bytes, so the packument's size is pinned.
fn padding() -> String {
    const SENTENCE: &str = "The quick brown fox jumps over the lazy dog. ";
    let mut padding = SENTENCE.repeat(WORKSPACE_HEAVY_PADDING_BYTES / SENTENCE.len() + 1);
    padding.truncate(WORKSPACE_HEAVY_PADDING_BYTES);
    padding
}

#[cfg(test)]
mod tests;
