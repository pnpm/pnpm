use super::{
    WORKSPACE_HEAVY_PACKAGE,
    WORKSPACE_HEAVY_PADDING_BYTES,
    WORKSPACE_HEAVY_PROJECT_COUNT,
    WORKSPACE_HEAVY_VERSION,
    WORKSPACE_HEAVY_VERSION_COUNT,
    heavy_packument,
};
use std::fs;

/// The fixture's point is the fan-out: every workspace project resolving the
/// same heavy packument, so a per-importer re-serialization of it multiplies
/// peak memory by the project count (pnpm/pnpm#13077).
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

/// The packument must be tens of MB like the one in pnpm/pnpm#13077, or the
/// scenario stops reproducing the heap exhaustion it guards.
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
        packument["versions"][WORKSPACE_HEAVY_VERSION]["description"]
            .as_str()
            .expect("a description")
            .len(),
        WORKSPACE_HEAVY_PADDING_BYTES,
    );
    const TEN_MB: usize = 10 * 1024 * 1024;
    assert!(serialized.len() > TEN_MB, "packument is only {} bytes", serialized.len());
}
