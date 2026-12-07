use std::path::Path;

use pretty_assertions::assert_eq;
use serde_json::json;

use super::{
    local_id_path,
    named_local_dirs,
};

#[test]
fn local_id_path_reads_link_and_file_ids() {
    assert_eq!(local_id_path("link:../a"), Some("../a"));
    assert_eq!(local_id_path("file:../a"), Some("../a"));
    assert_eq!(local_id_path("a@file:../a"), Some("../a"));
    assert_eq!(local_id_path("@scope/a@file:../a"), Some("../a"));
    assert_eq!(local_id_path("a@1.0.0"), None);
    assert_eq!(local_id_path("@scope/a@1.0.0"), None);
}

#[test]
fn named_local_dirs_anchors_the_id_on_the_project_and_the_directory_on_the_lockfile() {
    let result = json!({
        "id": "link:../a",
        "resolution": { "type": "directory", "directory": "b" },
    });
    let dirs = named_local_dirs(&result, (Path::new("/ws/packages/p"), Path::new("/ws")));
    assert_eq!(dirs, [Path::new("/ws/packages/a"), Path::new("/ws/b")]);
}

#[test]
fn named_local_dirs_ignores_a_non_directory_resolution() {
    let result = json!({
        "id": "a@1.0.0",
        "resolution": { "tarball": "https://registry.example/a.tgz", "directory": "b" },
    });
    let dirs = named_local_dirs(&result, (Path::new("/ws"), Path::new("/ws")));
    assert!(dirs.is_empty());
}
