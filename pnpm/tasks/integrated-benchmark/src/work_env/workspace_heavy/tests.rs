use super::{
    WORKSPACE_HEAVY_PACKAGE,
    WORKSPACE_HEAVY_PADDING_BYTES,
    WORKSPACE_HEAVY_PROJECT_COUNT,
    WORKSPACE_HEAVY_VERSION,
    WORKSPACE_HEAVY_VERSION_COUNT,
    archive_file_for_version,
    heavy_packument,
    heavy_publish_document,
    seed_workspace_heavy_registry,
    version_ids,
};
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64,
};
use std::{
    fs,
    io::Read as _,
};

const TEN_MB: usize = 10 * 1024 * 1024;

/// The fixture's point is the fan-out: every workspace project resolving the
/// same heavy packument, so a per-importer re-serialization of it multiplies
/// peak memory by the project count.
#[test]
fn every_project_depends_on_the_heavy_package() {
    let dir = std::env::temp_dir()
        .join(format!(
            "pacquet-integrated-benchmark-workspace-heavy-projects-{}",
            std::process::id(),
        ));
    fs::create_dir_all(&dir).expect("create workspace-heavy test dir");

    super::create_projects(&dir);
    let project_count = fs::read_dir(dir.join("packages")).expect("read projects").count();
    let first: serde_json::Value = serde_json::from_slice(
        &fs::read(dir.join("packages/project-00/package.json")).expect("read first project"),
    )
    .expect("parse first project");

    assert_eq!(project_count, WORKSPACE_HEAVY_PROJECT_COUNT);
    assert_eq!(first["dependencies"][WORKSPACE_HEAVY_PACKAGE], WORKSPACE_HEAVY_VERSION);
}

/// The packument must be tens of MB like the one behind the heap exhaustion
/// the scenario guards, or the fixture stops reproducing it.
#[test]
fn heavy_packument_is_tens_of_megabytes_with_many_versions() {
    let packument = heavy_packument();
    let serialized = serde_json::to_string(&packument).expect("serialize the packument");

    assert_eq!(
        packument["versions"]
            .as_object()
            .expect("versions")
            .len(),
        WORKSPACE_HEAVY_VERSION_COUNT,
    );
    assert_eq!(packument["dist-tags"]["latest"], WORKSPACE_HEAVY_VERSION);
    assert_eq!(
        packument["versions"][WORKSPACE_HEAVY_VERSION]["directories"]["lib"]
            .as_str()
            .expect("a directories entry")
            .len(),
        WORKSPACE_HEAVY_PADDING_BYTES,
    );
    assert!(serialized.len() > TEN_MB, "packument is only {} bytes", serialized.len());
}

/// The seeded document the registry stores must carry the same size, so the
/// mock actually serves a heavy packument rather than a trimmed one.
#[test]
fn seeded_packument_is_tens_of_megabytes() {
    let storage = std::env::temp_dir()
        .join(format!(
            "pacquet-integrated-benchmark-workspace-heavy-registry-{}",
            std::process::id(),
        ));
    fs::create_dir_all(&storage).expect("create registry storage");
    seed_workspace_heavy_registry(pnpr_fixtures::database_path(&storage));
    let stored = pnpr_fixtures::read_packument(&storage, WORKSPACE_HEAVY_PACKAGE);
    let serialized = serde_json::to_string(&stored).expect("serialize the stored packument");
    let _ = fs::remove_dir_all(&storage);

    assert_eq!(stored["name"], WORKSPACE_HEAVY_PACKAGE);
    assert!(serialized.len() > TEN_MB, "stored packument is only {} bytes", serialized.len());
}

/// The registry checks each archive's `package.json` version against its
/// publication slot, so every attachment must carry the archive built from
/// its own version's manifest, and every manifest's `dist.integrity` must
/// hash that same archive's bytes.
#[test]
fn every_attachment_matches_its_version_slot() {
    let document = heavy_publish_document();
    let attachments = document["_attachments"].as_object().expect("attachments");
    assert_eq!(attachments.len(), WORKSPACE_HEAVY_VERSION_COUNT);

    for version in version_ids() {
        let file = archive_file_for_version(&version);
        let attachment = &attachments[&file];
        let archive = BASE64
            .decode(attachment["data"].as_str().expect("base64 data"))
            .expect("decode the attachment");
        assert_eq!(attachment["length"], serde_json::json!(archive.len()));

        let decoder = flate2::read::GzDecoder::new(&archive[..]);
        let mut tar = tar::Archive::new(decoder);
        let mut entries = tar.entries().expect("read the archive entries");
        let mut entry = entries
            .next()
            .expect("the archive has an entry")
            .expect("read the entry");
        assert_eq!(
            entry
                .path()
                .expect("an entry path")
                .to_str(),
            Some("package/package.json"),
        );
        let mut manifest = Vec::new();
        entry.read_to_end(&mut manifest).expect("read the entry");
        let manifest: serde_json::Value =
            serde_json::from_slice(&manifest).expect("parse the archive manifest");
        assert_eq!(manifest["name"], WORKSPACE_HEAVY_PACKAGE);
        assert_eq!(manifest["version"], version);

        let integrity = ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha512)
            .chain(&archive)
            .result();
        assert_eq!(document["versions"][&version]["dist"]["integrity"], integrity.to_string());
    }
}

/// The client requests abbreviated install metadata, and pnpr strips fields
/// like `description` from it (`ABBREVIATED_VERSION_FIELDS` in pnpr-upstream,
/// pinned by that crate's own tests). The padding must therefore live in a
/// field that survives abbreviation: `directories`.
#[test]
fn padding_lives_in_a_field_the_abbreviated_form_keeps() {
    let packument = heavy_packument();
    let version = &packument["versions"][WORKSPACE_HEAVY_VERSION];

    assert!(version.get("description").is_none());
    assert_eq!(
        version["directories"]["lib"].as_str().map(str::len),
        Some(WORKSPACE_HEAVY_PADDING_BYTES),
    );
}
