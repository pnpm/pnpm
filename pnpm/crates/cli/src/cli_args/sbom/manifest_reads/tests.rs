use super::confined_package_dir;

#[test]
fn package_directory_is_confined_to_node_modules() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let node_modules = slot_dir.join("node_modules");
    std::fs::create_dir(&node_modules).expect("create node_modules");
    std::fs::create_dir(node_modules.join("package")).expect("create package");

    assert!(confined_package_dir(&slot_dir, "package").is_some());
    assert!(confined_package_dir(&slot_dir, "../outside").is_none());
    assert!(confined_package_dir(&slot_dir, r"..\outside").is_none());
    assert!(confined_package_dir(&slot_dir, "/etc").is_none());
}

#[cfg(unix)]
#[test]
fn package_symlink_to_outside_directory_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let node_modules = slot_dir.join("node_modules");
    std::fs::create_dir(&node_modules).expect("create node_modules");
    std::os::unix::fs::symlink(outside.path(), node_modules.join("linked"))
        .expect("create package symlink");

    assert!(confined_package_dir(&slot_dir, "linked").is_none());
}

#[cfg(unix)]
#[test]
fn package_under_node_modules_linked_outside_the_slot_is_rejected() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let slot_dir = std::fs::canonicalize(tmp.path()).expect("canonicalize the slot");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    std::fs::create_dir(outside.path().join("package")).expect("create package");
    std::os::unix::fs::symlink(outside.path(), slot_dir.join("node_modules"))
        .expect("link node_modules");

    assert!(confined_package_dir(&slot_dir, "package").is_none());
}
