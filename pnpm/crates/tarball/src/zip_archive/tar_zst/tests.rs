use super::extract_tar_zst;
use crate::{
    ArchiveLimit,
    TarLimits,
    TarballError,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use std::io::Write;
use tempfile::tempdir;

const URL: &str = "https://example.com/tool-1.0.0.tar.zst";

fn tar(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, data, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_cksum();
        tar.append_data(&mut header, path, *data).unwrap();
    }
    tar.into_inner().unwrap()
}

/// `tar` compressed with a window of `2^window_log` bytes, as
/// `zstd --long=<window_log>` writes it.
fn compress(tar: &[u8], window_log: u32) -> Vec<u8> {
    let mut encoder = zstd::stream::write::Encoder::new(Vec::new(), 1).unwrap();
    encoder.long_distance_matching(true).unwrap();
    encoder.window_log(window_log).unwrap();
    encoder.write_all(tar).unwrap();
    encoder.finish().unwrap()
}

fn tar_zst(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    zstd::encode_all(tar(entries).as_slice(), 1).unwrap()
}

#[test]
fn the_entries_are_stored_without_the_top_level_directory() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = tar_zst(&[
        ("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755),
        ("tool-1.0.0/README.md", b"readme", 0o644),
    ]);
    let (paths, index) =
        extract_tar_zst((&archive, URL), &store_dir, None, TarLimits::default()).unwrap();
    let mut keys = paths.keys().collect::<Vec<_>>();
    keys.sort();
    dbg!(&keys);
    assert_eq!(keys, ["README.md", "bin/tool"]);
    assert_eq!(std::fs::read(&paths["bin/tool"].path).unwrap(), b"#!/bin/sh\n");
    assert_eq!(index.files["bin/tool"].mode & 0o111, 0o111);
}

#[test]
fn an_archive_compressed_with_long_27_is_extracted() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = compress(&tar(&[("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755)]), 27);
    let (paths, _) =
        extract_tar_zst((&archive, URL), &store_dir, None, TarLimits::default()).unwrap();
    let keys = paths.keys().collect::<Vec<_>>();
    dbg!(&keys);
    assert_eq!(keys, ["bin/tool"]);
}

/// The frame header declares the window, so the decoder refuses it before
/// allocating it, however little the archive holds.
#[test]
fn an_archive_whose_window_is_over_the_limit_names_the_url() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = compress(&tar(&[("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755)]), 28);
    let error = extract_tar_zst((&archive, URL), &store_dir, None, TarLimits::default());
    let Err(error @ TarballError::DecompressDownload { .. }) = error else {
        panic!("{error:?}");
    };
    assert!(error.to_string().contains(URL), "{error}");
}

#[test]
fn an_archive_may_not_decode_past_the_limit() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = tar_zst(&[("tool/big", &vec![0; 64 * 1024], 0o644)]);
    let error = extract_tar_zst((&archive, URL), &store_dir, None, TarLimits::new(1024));
    assert!(
        matches!(error, Err(TarballError::ArchiveLimit(ArchiveLimit::Payload(1024)))),
        "{error:?}",
    );
}

#[test]
fn a_download_that_is_not_zstd_is_rejected() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let error = extract_tar_zst((b"not zstd", URL), &store_dir, None, TarLimits::default());
    assert!(matches!(error, Err(TarballError::DecompressDownload { .. })), "{error:?}");
}

#[test]
fn a_truncated_archive_is_rejected() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = tar_zst(&[("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755)]);
    let truncated = &archive[..archive.len() - 4];
    let error = extract_tar_zst((truncated, URL), &store_dir, None, TarLimits::default());
    assert!(matches!(error, Err(TarballError::DecompressDownload { .. })), "{error:?}");
}

#[test]
fn ignored_entries_are_left_out() {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let archive = tar_zst(&[
        ("tool-1.0.0/bin/tool", b"#!/bin/sh\n", 0o755),
        ("tool-1.0.0/README.md", b"readme", 0o644),
    ]);
    let ignore: &crate::IgnoreEntryFilter = &|path: &str| path.ends_with("README.md");
    let (paths, _) =
        extract_tar_zst((&archive, URL), &store_dir, Some(ignore), TarLimits::default()).unwrap();
    let keys = paths.keys().collect::<Vec<_>>();
    dbg!(&keys);
    assert_eq!(keys, ["bin/tool"]);
}
