use super::{
    store_gzipped_file,
    store_single_file,
};
use crate::{
    ArchiveLimit,
    TarLimits,
    TarballError,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use tempfile::tempdir;

const URL: &str = "https://example.test/tool-linux-amd64";

#[test]
fn the_download_is_stored_as_one_executable_file() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let (paths, index) =
        store_single_file(b"#!/bin/sh\n", URL, "tool", &store_dir, TarLimits::default()).unwrap();
    assert_eq!(paths.keys().collect::<Vec<_>>(), ["tool"]);
    assert_eq!(std::fs::read(&paths["tool"].path).unwrap(), b"#!/bin/sh\n");
    assert_eq!(index.files["tool"].mode, 0o755);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&paths["tool"].path)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "the stored file is executable");
    }
}

#[test]
fn the_path_is_stored_in_its_clean_form() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let (paths, _) =
        store_single_file(b"x", URL, "./bin/tool.exe", &store_dir, TarLimits::default()).unwrap();
    assert_eq!(paths.keys().collect::<Vec<_>>(), ["bin/tool.exe"]);
}

#[test]
fn a_path_that_leaves_the_package_is_rejected() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    for path in ["../tool", "/tool", "bin/../../tool", ""] {
        let error = store_single_file(b"x", URL, path, &store_dir, TarLimits::default());
        assert!(matches!(error, Err(TarballError::PathTraversal { .. })), "{path:?}: {error:?}");
    }
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut encoder, bytes).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn a_gzipped_download_is_stored_decompressed() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let download = gzip(b"#!/bin/sh\n");
    let (paths, index) =
        store_gzipped_file(&download, (URL, "tool"), &store_dir, TarLimits::default()).unwrap();
    assert_eq!(std::fs::read(&paths["tool"].path).unwrap(), b"#!/bin/sh\n");
    assert_eq!(index.files["tool"].mode, 0o755);
}

#[test]
fn every_member_of_a_gzipped_download_is_stored() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let download = [gzip(b"#!/bin/sh\n"), gzip(b"echo ok\n")].concat();
    let (paths, _) =
        store_gzipped_file(&download, (URL, "tool"), &store_dir, TarLimits::default()).unwrap();
    assert_eq!(std::fs::read(&paths["tool"].path).unwrap(), b"#!/bin/sh\necho ok\n");
}

#[test]
fn a_gzipped_download_may_not_inflate_past_the_payload_limit() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let download = gzip(&[0; 1024]);
    let error = store_gzipped_file(&download, (URL, "tool"), &store_dir, TarLimits::new(100));
    assert!(
        matches!(error, Err(TarballError::ArchiveLimit(ArchiveLimit::Payload(100)))),
        "{error:?}",
    );
}

#[test]
fn a_download_that_is_not_gzip_is_rejected() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let error = store_gzipped_file(b"not gzip", (URL, "tool"), &store_dir, TarLimits::default());
    assert!(matches!(error, Err(TarballError::DecompressDownload { .. })), "{error:?}");
}
