use super::{
    WORKSPACE_HEAVY_PACKAGE,
    WORKSPACE_HEAVY_PADDING_BYTES,
    WORKSPACE_HEAVY_PROJECT_COUNT,
    WORKSPACE_HEAVY_VERSION,
    WORKSPACE_HEAVY_VERSION_COUNT,
    heavy_packument,
    seed_workspace_heavy_registry,
};
use std::fs;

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
    let _ = fs::remove_dir_all(&dir);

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

/// The client requests abbreviated install metadata, which strips fields like
/// `description`. The padding must survive that abbreviation, or the measured
/// resolve reads a much smaller document than the fixture intends.
#[test]
fn abbreviated_packument_keeps_the_padding() {
    let abbreviated =
        pnpr_upstream::abbreviate_packument(&heavy_packument(), jiff::Timestamp::now());
    let serialized =
        serde_json::to_string(&abbreviated).expect("serialize the abbreviated packument");

    assert_eq!(
        abbreviated["versions"]
            .as_object()
            .expect("versions")
            .len(),
        WORKSPACE_HEAVY_VERSION_COUNT,
    );
    assert!(serialized.len() > TEN_MB, "abbreviated packument is only {} bytes", serialized.len());
}
