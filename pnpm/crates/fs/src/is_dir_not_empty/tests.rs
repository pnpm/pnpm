use std::{
    fs,
    io,
};

use super::is_dir_not_empty;

#[test]
fn removing_a_directory_with_entries_is_not_empty() {
    let dir = tempfile::tempdir().expect("create a temporary directory");
    fs::write(dir.path().join("entry"), "").expect("write an entry");
    let err = fs::remove_dir(dir.path()).expect_err("the directory holds an entry");
    assert!(is_dir_not_empty(&err), "{err:?}");
}

#[test]
fn already_exists_is_not_empty() {
    assert!(is_dir_not_empty(&io::Error::from(io::ErrorKind::AlreadyExists)));
}

#[test]
fn other_kinds_are_not_matched() {
    assert!(!is_dir_not_empty(&io::Error::from(io::ErrorKind::NotFound)));
    assert!(!is_dir_not_empty(&io::Error::from(io::ErrorKind::PermissionDenied)));
}
