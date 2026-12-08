use std::path::Path;

use pnpm_lockfile_verification::LocalDepSource;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::resolved_local_dir;

fn dirs() -> (&'static Path, &'static Path) {
    (Path::new("/ws/packages/p"), Path::new("/ws"))
}

#[test]
fn a_link_id_places_a_link_against_the_project() {
    let result = json!({
        "id": "link:../a",
        "resolution": { "type": "directory", "directory": "b" },
    });
    assert_eq!(
        resolved_local_dir(&result, LocalDepSource::Link, dirs()).as_deref(),
        Some(Path::new("/ws/packages/a")),
    );
    assert_eq!(resolved_local_dir(&result, LocalDepSource::Directory, dirs()), None);
}

#[test]
fn a_directory_resolution_places_a_package_against_the_lockfile() {
    let result = json!({
        "id": "a@file:../a",
        "resolution": { "type": "directory", "directory": "b" },
    });
    assert_eq!(
        resolved_local_dir(&result, LocalDepSource::Directory, dirs()).as_deref(),
        Some(Path::new("/ws/b")),
    );
    assert_eq!(resolved_local_dir(&result, LocalDepSource::Link, dirs()), None);
}

#[test]
fn a_non_directory_resolution_places_nothing() {
    let result = json!({
        "id": "a@1.0.0",
        "resolution": { "tarball": "https://registry.example/a.tgz", "directory": "b" },
    });
    assert_eq!(resolved_local_dir(&result, LocalDepSource::Directory, dirs()), None);
}
