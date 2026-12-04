use super::shim_in;
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};

/// Lay out the published payload under `exe_dir` the way the npm
/// wrapper package ships it.
fn ship_payload(exe_dir: &Path) {
    let bin_dir = exe_dir.join("dist").join("node-gyp-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(bin_dir.join("node-gyp"), "#!/usr/bin/env sh\n").unwrap();
    fs::write(bin_dir.join("node-gyp.cmd"), "@echo off\n").unwrap();
}

#[test]
fn finds_the_wrapper_dir_shipped_beside_the_executable() {
    let exe_dir = tempfile::tempdir().unwrap();
    ship_payload(exe_dir.path());

    assert_eq!(
        shim_in(exe_dir.path()),
        Some(
            exe_dir
                .path()
                .join("dist")
                .join("node-gyp-bin")
        ),
    );
}

#[test]
fn absent_when_nothing_was_shipped() {
    let exe_dir = tempfile::tempdir().unwrap();

    assert_eq!(shim_in(exe_dir.path()), None);
}

#[test]
fn rejects_a_shim_directory_that_would_split_into_multiple_path_entries() {
    let root = tempfile::tempdir().unwrap();
    let dir = root
        .path()
        .join(if cfg!(windows) { "a;b" } else { "a:b" });
    ship_payload(&dir);

    assert_eq!(shim_in(&dir), None);
}

/// The probe must be the wrapper file itself. An empty `node-gyp-bin`
/// would otherwise be put on `PATH`, where it resolves nothing and
/// silently shadows a working node-gyp further down.
#[test]
fn absent_when_the_wrapper_dir_is_empty() {
    let exe_dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(
        exe_dir
            .path()
            .join("dist")
            .join("node-gyp-bin"),
    )
    .unwrap();

    assert_eq!(shim_in(exe_dir.path()), None);
}

/// Only the wrapper this platform's `PATH` resolution will actually
/// look for counts: a payload carrying just the other platform's twin
/// resolves nothing here.
#[test]
fn absent_when_only_the_other_platforms_wrapper_was_shipped() {
    let exe_dir = tempfile::tempdir().unwrap();
    let bin_dir = exe_dir
        .path()
        .join("dist")
        .join("node-gyp-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let other = if cfg!(windows) { "node-gyp" } else { "node-gyp.cmd" };
    fs::write(bin_dir.join(other), "").unwrap();

    assert_eq!(shim_in(exe_dir.path()), None);
}

/// A directory named `node-gyp` inside the wrapper dir is not a wrapper.
#[test]
fn absent_when_the_wrapper_is_a_directory() {
    let exe_dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(
        exe_dir
            .path()
            .join("dist")
            .join("node-gyp-bin")
            .join("node-gyp"),
    )
    .unwrap();

    assert_eq!(shim_in(exe_dir.path()), None);
}

/// `node_modules/.bin/pnpm` and `npm install -g`'s `<prefix>/bin/pnpm` are
/// symlinks to the executable inside the package.
#[cfg(unix)]
#[test]
fn finds_the_wrapper_dir_beside_the_symlink_target() {
    use super::shim_beside;

    let package_dir = tempfile::tempdir().unwrap();
    ship_payload(package_dir.path());
    let exe = package_dir.path().join("pnpm");
    fs::write(&exe, "").unwrap();
    let link_dir = tempfile::tempdir().unwrap();
    let link = link_dir.path().join("pnpm");
    std::os::unix::fs::symlink(&exe, &link).unwrap();

    assert_eq!(
        shim_beside(&link),
        Some(
            dunce::canonicalize(package_dir.path())
                .unwrap()
                .join("dist")
                .join("node-gyp-bin")
        ),
    );
}
