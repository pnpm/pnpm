use super::failed_native_shim_publish;
use std::{
    fs,
    io,
};

#[test]
fn failed_target_restore_removes_the_previous_shim_executable() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("tool");
    fs::write(&executable, "previous shim").unwrap();

    let error = failed_native_shim_publish(
        io::Error::other("publishing the new shim failed"),
        Err(io::Error::other("restoring the previous target failed")),
        &executable,
    );

    assert!(!executable.exists());
    assert!(error.to_string().contains("publishing the new shim failed"));
    assert!(error.to_string().contains("restoring the previous target failed"));
}

#[test]
fn failed_shim_removal_is_reported_when_target_restore_fails() {
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("tool");
    fs::create_dir(&executable).unwrap();

    let error = failed_native_shim_publish(
        io::Error::other("publishing the new shim failed"),
        Err(io::Error::other("restoring the previous target failed")),
        &executable,
    );

    assert!(executable.is_dir());
    assert!(error.to_string().contains("could not remove the previous shim executable"));
}
