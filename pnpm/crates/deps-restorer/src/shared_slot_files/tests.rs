use super::create_marker;
use std::fs;

#[test]
fn creating_a_marker_keeps_an_existing_one() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("marker");
    create_marker(&marker).unwrap();
    create_marker(&marker).unwrap();
    assert!(fs::symlink_metadata(&marker).unwrap().is_file());
}

#[cfg(unix)]
#[test]
fn a_planted_marker_link_leaves_its_target_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("unrelated");
    fs::write(&target, "kept").unwrap();
    let marker = dir.path().join("marker");
    std::os::unix::fs::symlink(&target, &marker).unwrap();
    create_marker(&marker).unwrap_err();
    assert_eq!(fs::read_to_string(&target).unwrap(), "kept");
}
