use super::{
    super::TarballStorage,
    AttachmentPaths,
};
use pnpr_error::RegistryError;
use tempfile::TempDir;

#[tokio::test]
async fn tar_registry_attachment_temp_matches_stale_sweep() {
    let dir = TempDir::new().unwrap();
    let base = dir.path().join("archive");
    let slot = pnpr_storage::unique_tmp_path(&base);

    let tgz_paths = AttachmentPaths::for_slot(&slot, TarballStorage::Tgz);
    assert_eq!(tgz_paths.attachment, slot);
    assert!(tgz_paths.tar.is_none());

    let paths = AttachmentPaths::for_slot(&slot, TarballStorage::Tar);
    assert_ne!(paths.attachment, slot);
    assert_eq!(paths.tar.as_deref(), Some(slot.as_path()));
    tokio::fs::write(&paths.attachment, b"partial-tgz").await.unwrap();
    tokio::fs::write(&slot, b"partial-tar").await.unwrap();

    let swept = pnpr_storage::sweep_stale_temps(&base, std::time::Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(swept.files, 2);
    assert!(!paths.attachment.exists());
    assert!(!slot.exists());
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, contents) in files {
        let mut header = tar::Header::new_gnu();
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, *contents).unwrap();
    }
    builder.into_inner().unwrap()
}

/// Larger than a pipe buffer, so the decode outlives a manifest reader that
/// stops early.
fn large_file() -> Vec<u8> {
    vec![b'x'; 1 << 20]
}

#[test]
fn one_decode_derives_the_integrity_manifest_and_encoded_tar() {
    let manifest = br#"{"name":"example","version":"1.0.0"}"#;
    let large = large_file();
    let tar = tar(&[("package/package.json", manifest), ("package/large.txt", &large)]);
    let dir = TempDir::new().unwrap();
    let tar_path = dir.path().join("stored.tar.zst");

    let decoded =
        super::tar_pass::decode_tgz(gzip(&tar).as_slice(), "example.tgz", Some(&tar_path)).unwrap();

    let expected = ssri::IntegrityOpts::new().algorithm(ssri::Algorithm::Sha512).chain(&tar);
    assert_eq!(decoded.integrity, expected.result());
    assert_eq!(decoded.inspection.file_count, Some(2));
    assert_eq!(decoded.archive.manifest, manifest);
    assert_eq!(decoded.archive.manifest_path, "package/package.json");
    let stored = zstd::stream::decode_all(std::fs::File::open(&tar_path).unwrap()).unwrap();
    assert_eq!(stored, tar);
}

#[test]
fn a_refused_archive_fails_after_the_decode_finishes() {
    let large = large_file();
    let tar = tar(&[("../escape.txt", b"x"), ("package/large.txt", &large)]);

    let Err(err) = super::tar_pass::decode_tgz(gzip(&tar).as_slice(), "example.tgz", None) else {
        panic!("an archive whose entry escapes the package root is refused");
    };

    assert!(
        matches!(&err, RegistryError::InvalidAttachment { reason, .. } if reason.contains("escapes")),
        "{err:?}",
    );
}

#[test]
fn a_tgz_that_is_not_gzip_has_no_tar() {
    let Err(err) = super::tar_pass::decode_tgz(b"not gzip".as_slice(), "example.tgz", None) else {
        panic!("a .tgz that is not gzip has no tar");
    };

    assert!(
        matches!(&err, RegistryError::InvalidAttachment { reason, .. } if reason.contains("decode")),
        "{err:?}",
    );
}

#[test]
fn an_undecodable_tgz_is_reported_before_a_tar_that_cannot_be_stored() {
    let dir = TempDir::new().unwrap();
    let unwritable = dir
        .path()
        .join("missing-dir")
        .join("stored.tar.zst");

    let Err(err) =
        super::tar_pass::decode_tgz(b"not gzip".as_slice(), "example.tgz", Some(&unwritable))
    else {
        panic!("a .tgz that is not gzip has no tar");
    };

    assert!(matches!(err, RegistryError::InvalidAttachment { .. }), "{err:?}");
}

#[test]
fn a_tar_that_cannot_be_stored_fails_a_valid_tgz() {
    let tar = tar(&[("package/package.json", br#"{"name":"example","version":"1.0.0"}"#)]);
    let dir = TempDir::new().unwrap();
    let unwritable = dir
        .path()
        .join("missing-dir")
        .join("stored.tar.zst");

    let Err(err) =
        super::tar_pass::decode_tgz(gzip(&tar).as_slice(), "example.tgz", Some(&unwritable))
    else {
        panic!("a tar that cannot be stored fails the publish");
    };

    assert!(matches!(err, RegistryError::Io(_)), "{err:?}");
}
