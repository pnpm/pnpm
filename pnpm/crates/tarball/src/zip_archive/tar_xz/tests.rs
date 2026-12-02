use super::{
    extract_tar_xz,
    unxz,
};
use crate::{
    ArchiveLimit,
    TarLimits,
    TarballError,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use std::io::Write;
use tempfile::tempdir;

const URL: &str = "https://example.test/tool-linux-amd64.tar.xz";

fn tar_xz(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        tar.append_data(&mut header, path, *data).unwrap();
    }
    let tar = tar.into_inner().unwrap();
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    writer.write_all(&tar).unwrap();
    writer.finish().unwrap()
}

#[test]
fn the_entries_are_stored_without_the_top_level_directory() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = tar_xz(&[
        ("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755),
        ("tool-1.0.0/README.md", b"readme", 0o644),
    ]);
    let (paths, index) =
        extract_tar_xz((&archive, URL), &store_dir, None, TarLimits::default()).unwrap();
    let mut keys = paths.keys().collect::<Vec<_>>();
    keys.sort();
    assert_eq!(keys, ["README.md", "bin/tool"]);
    assert_eq!(std::fs::read(&paths["bin/tool"].path).unwrap(), b"#!/bin/sh\n");
    assert_eq!(index.files["bin/tool"].mode & 0o111, 0o111);
}

#[test]
fn an_archive_may_not_decode_past_the_limit() {
    let archive = tar_xz(&[("tool/big", &vec![0; 64 * 1024], 0o644)]);
    let mut limits = TarLimits::new(1024);
    limits.max_non_payload = 1024;
    let error = unxz(&archive, URL, limits);
    assert!(
        matches!(error, Err(TarballError::ArchiveLimit(ArchiveLimit::Payload(2048)))),
        "{error:?}",
    );
}

#[test]
fn a_download_that_is_not_xz_is_rejected() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let error = extract_tar_xz((b"not xz", URL), &store_dir, None, TarLimits::default());
    assert!(matches!(error, Err(TarballError::DecodeXz { .. })), "{error:?}");
}
