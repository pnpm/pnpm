use super::{
    Sha256Hex,
    copy_as_store_path,
    package_root,
    untar,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    io::{
        self,
        Write as _,
    },
    os::unix::{
        fs::{
            MetadataExt as _,
            PermissionsExt as _,
            symlink,
        },
        net::UnixListener,
    },
    path::Path,
};
use tempfile::TempDir;

/// A tar archive that holds the file `tool/README`.
fn tarball() -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_mode(0o644);
    header.set_size(5);
    builder
        .append_data(&mut header, "tool/README", &b"text\n"[..])
        .unwrap();
    builder.into_inner().unwrap()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn xz(bytes: &[u8]) -> Vec<u8> {
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap()
}

#[test]
fn unpacks_a_tar_archive_whatever_compressed_it() {
    let plain = tarball();
    let archives = [
        ("plain", plain.clone()),
        ("gzip", gzip(&plain)),
        // Two members, as `pigz` and a concatenation of archives produce.
        ("gzip members", [gzip(&plain[..512]), gzip(&plain[512..])].concat()),
        ("xz", xz(&plain)),
        ("zstd", zstd::encode_all(plain.as_slice(), 3).unwrap()),
    ];
    for (name, bytes) in archives {
        let temp = TempDir::new().unwrap();
        let archive = temp.path().join("download");
        fs::write(&archive, bytes).unwrap();

        untar(&archive, &temp.path().join("tree")).unwrap();

        let unpacked = fs::read_to_string(temp.path().join("tree/tool/README"));
        assert_eq!(unpacked.unwrap(), "text\n", "{name}");
    }
}

#[test]
fn takes_the_only_directory_of_an_archive_as_the_package() {
    let temp = TempDir::new().unwrap();
    let tree = temp.path();
    package_root(tree).unwrap_err();

    fs::create_dir(tree.join("tool-1.2.3")).unwrap();
    assert_eq!(package_root(tree).unwrap(), tree.join("tool-1.2.3"));

    fs::write(tree.join("README"), "text\n").unwrap();
    assert_eq!(package_root(tree).unwrap(), tree);
}

#[test]
fn takes_an_archive_that_is_one_file_as_it_is() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join("tool"), "#!/bin/sh\n").unwrap();
    assert_eq!(package_root(temp.path()).unwrap(), temp.path());
}

fn release(root: &Path) {
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::write(root.join("bin/hello"), "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(root.join("bin/hello"), fs::Permissions::from_mode(0o775)).unwrap();
    fs::write(root.join("README"), "text\n").unwrap();
    fs::set_permissions(root.join("README"), fs::Permissions::from_mode(0o600)).unwrap();
    symlink("bin/hello", root.join("link")).unwrap();
}

#[test]
fn copies_a_tree_as_the_store_path_nix_would_make_of_it() {
    let temp = TempDir::new().unwrap();
    let (tree, copy) = (temp.path().join("tree"), temp.path().join("copy"));
    release(&tree);

    let (hash, size) = copy_as_store_path(&tree, &copy).unwrap();

    // `nix hash path --sri` of the same tree, with Nix 2.31.
    assert_eq!(hash.to_sri(), "sha256-mIhyJkXwdz5eltpNmsyuM+NRz63U1acYOLJkCE3I0ME=");
    assert!(size > 0);
    let metadata = |path: &str| fs::metadata(copy.join(path)).unwrap();
    let mode = |path: &str| metadata(path).permissions().mode() & 0o7777;
    assert_eq!(
        (mode("bin/hello"), mode("README"), mode("bin"), mode("")),
        (0o555, 0o444, 0o555, 0o555),
    );
    assert_eq!(metadata("bin/hello").mtime(), 1);
    assert_eq!(fs::read_link(copy.join("link")).unwrap(), Path::new("bin/hello"));
    assert_eq!(fs::read_to_string(copy.join("README")).unwrap(), "text\n");
    crate::store::remove_tree(&copy).unwrap();
}

#[test]
fn reports_a_tree_that_a_store_path_cannot_hold() {
    let temp = TempDir::new().unwrap();
    let (tree, copy) = (temp.path().join("tree"), temp.path().join("copy"));
    release(&tree);
    let _socket = UnixListener::bind(tree.join("socket")).unwrap();

    let error = copy_as_store_path(&tree, &copy).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
    let _ = crate::store::remove_tree(&copy);
}

#[test]
fn reads_a_hash_in_either_case_and_rejects_anything_else() {
    let hash = Sha256Hex::try_from("AB".repeat(32)).unwrap();
    assert_eq!(hash.to_string(), "ab".repeat(32));
    for text in ["ab".repeat(31), "zz".repeat(32), format!("sha256:{}", "ab".repeat(32))] {
        Sha256Hex::try_from(text).unwrap_err();
    }
}
