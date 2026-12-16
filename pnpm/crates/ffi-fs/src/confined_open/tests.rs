use super::{
    open_components,
    open_directory_beneath,
    open_file_beneath_without_blocking,
    open_file_via_components,
};
use std::{
    fs,
    io,
    path::Path,
};

/// Pins that a descendant reached through no symlink opens, whichever
/// resolution the running platform takes.
#[test]
fn a_plain_descendant_opens() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    fs::create_dir_all(fixture.path().join("real/child")).expect("create the tree");
    let root = fs::File::open(fixture.path()).expect("open the fixture root");

    let (directory, opens) =
        open_directory_beneath(&root, Path::new("real/child")).expect("open the descendant");
    assert!(
        directory
            .metadata()
            .expect("stat the descendant")
            .is_dir(),
    );
    assert!((1..=2).contains(&opens), "unexpected open count: {opens}");
}

/// A symlink anywhere on the path is refused, which is the confinement the
/// call promises and the reason it exists rather than a plain `open`.
#[test]
fn a_symlinked_component_is_refused() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    fs::create_dir_all(fixture.path().join("real/child")).expect("create the tree");
    std::os::unix::fs::symlink("real", fixture.path().join("link")).expect("create the symlink");
    let root = fs::File::open(fixture.path()).expect("open the fixture root");

    let result = open_directory_beneath(&root, Path::new("link/child"));
    assert!(result.is_err(), "{result:?}");
}

/// Escaping the root is rejected before any lookup, so confinement does not
/// rest on the kernel's resolve flags alone.
#[test]
fn a_path_that_leaves_the_root_is_rejected() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    let root = fs::File::open(fixture.path()).expect("open the fixture root");

    for path in ["..", "real/../..", "/etc", ""] {
        let error =
            open_directory_beneath(&root, Path::new(path)).expect_err("the path is rejected");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{path}: {error:?}");
    }
}

/// The component-at-a-time fallback refuses the same symlinks as the
/// whole-path resolution, so a platform without the latter is no weaker.
#[test]
fn the_fallback_refuses_a_symlinked_component() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    fs::create_dir_all(fixture.path().join("real/child")).expect("create the tree");
    std::os::unix::fs::symlink("real", fixture.path().join("link")).expect("create the symlink");
    let root = fs::File::open(fixture.path()).expect("open the fixture root");

    let (directory, opens) =
        open_components(&root, Path::new("real/child")).expect("open the descendant");
    assert!(
        directory
            .metadata()
            .expect("stat the descendant")
            .is_dir(),
    );
    assert_eq!(opens, 2);
    let result = open_components(&root, Path::new("link/child"));
    assert!(result.is_err(), "{result:?}");
}

#[test]
fn plain_descendant_file_opens_and_rejects_symlinks_and_escapes() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    fs::create_dir_all(fixture.path().join("real")).expect("create dir");
    fs::write(fixture.path().join("real/hello.txt"), b"hello").expect("write file");
    fs::write(fixture.path().join("top.txt"), b"top").expect("write top file");
    std::os::unix::fs::symlink("real", fixture.path().join("link_dir")).expect("symlink dir");
    std::os::unix::fs::symlink("real/hello.txt", fixture.path().join("link.txt"))
        .expect("symlink leaf");
    let root = fs::File::open(fixture.path()).expect("open root");

    let top = open_file_beneath_without_blocking(&root, Path::new("top.txt")).expect("open top");
    assert_eq!(io::read_to_string(top).expect("read top"), "top");

    let nested = open_file_beneath_without_blocking(&root, Path::new("real/hello.txt"))
        .expect("open nested");
    assert_eq!(io::read_to_string(nested).expect("read nested"), "hello");

    assert!(open_file_beneath_without_blocking(&root, Path::new("link_dir/hello.txt")).is_err());
    assert!(open_file_beneath_without_blocking(&root, Path::new("link.txt")).is_err());
    assert!(open_file_via_components(&root, Path::new("link_dir/hello.txt")).is_err());
    assert!(open_file_via_components(&root, Path::new("link.txt")).is_err());
    assert_eq!(
        open_file_beneath_without_blocking(&root, Path::new("../outside.txt"))
            .expect_err("escape rejected")
            .kind(),
        std::io::ErrorKind::InvalidInput,
    );
}

#[cfg(unix)]
#[test]
fn descendant_fifo_opens_without_blocking() {
    let fixture = tempfile::tempdir().expect("a temporary directory");
    let fifo_path = fixture.path().join("pipe");
    crate::create_fifo(&fifo_path, crate::FileMode::from_mode(0o644)).expect("create fifo");
    let root = fs::File::open(fixture.path()).expect("open root");

    let file = open_file_beneath_without_blocking(&root, Path::new("pipe"))
        .expect("FIFO open should not block");
    assert!(
        !file
            .metadata()
            .expect("stat fifo")
            .file_type()
            .is_file(),
    );
}
