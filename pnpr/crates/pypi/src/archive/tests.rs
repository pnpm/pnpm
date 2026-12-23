use super::{
    metadata_from_sdist,
    metadata_from_zip,
};
use crate::DistributionKind;
use std::io::{
    Cursor,
    Write,
};

fn zip_metadata(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in entries {
        archive
            .start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(content.as_bytes()).unwrap();
    }
    archive.finish().unwrap().into_inner()
}

fn sdist(path: &str, content: &[u8]) -> Vec<u8> {
    tar_entries(&[(path, content)])
}

fn tar_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(encoder);
    for &(path, content) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, path, content).unwrap();
    }
    archive
        .into_inner()
        .unwrap()
        .finish()
        .unwrap()
}

#[test]
fn reads_sdist_metadata_from_zip_and_tar() {
    let metadata = "Name: demo\nVersion: 1.0\n";
    assert_eq!(
        metadata_from_zip(
            &zip_metadata(&[("demo-1.0/PKG-INFO", metadata)]),
            "demo-1.0.zip",
            DistributionKind::Sdist
        )
        .unwrap(),
        metadata.as_bytes(),
    );
    assert_eq!(
        metadata_from_sdist(&sdist("demo-1.0/PKG-INFO", metadata.as_bytes()), "demo-1.0.tar.gz")
            .unwrap(),
        metadata.as_bytes(),
    );
    assert!(
        metadata_from_sdist(
            &sdist("demo-1.0/nested/PKG-INFO", metadata.as_bytes()),
            "demo-1.0.tar.gz"
        )
        .is_err(),
    );
    assert!(metadata_from_sdist(b"random bytes", "demo-1.0.tar.gz").is_err());
}

#[test]
fn refuses_missing_duplicate_and_oversize_metadata() {
    let filename = "demo-1.0-py3-none-any.whl";
    assert!(metadata_from_zip(b"random bytes", filename, DistributionKind::Wheel).is_err());
    assert!(
        metadata_from_zip(
            &zip_metadata(&[("METADATA", "Name: demo")]),
            filename,
            DistributionKind::Wheel
        )
        .is_err(),
    );
    assert!(
        metadata_from_zip(
            &zip_metadata(&[
                ("demo-1.0.dist-info/METADATA", "Name: demo"),
                ("other-1.0.dist-info/METADATA", "Name: other")
            ]),
            filename,
            DistributionKind::Wheel
        )
        .is_err(),
    );
    let large = "x".repeat(8 * 1024 * 1024 + 1);
    assert!(
        metadata_from_zip(
            &zip_metadata(&[("demo-1.0.dist-info/METADATA", &large)]),
            filename,
            DistributionKind::Wheel
        )
        .unwrap_err()
        .contains("exceeds"),
    );
}

#[test]
fn refuses_a_wheel_with_another_distributions_metadata_directory() {
    let bytes = zip_metadata(&[("other-1.0.dist-info/METADATA", "Name: demo\nVersion: 1.0\n")]);
    assert!(
        metadata_from_zip(&bytes, "demo-1.0-py3-none-any.whl", DistributionKind::Wheel)
            .unwrap_err()
            .contains("does not match"),
    );
}

#[test]
fn refuses_a_wheel_metadata_directory_with_a_repeated_suffix() {
    let bytes =
        zip_metadata(&[("demo-1.0.dist-info.dist-info/METADATA", "Name: demo\nVersion: 1.0\n")]);
    assert!(
        metadata_from_zip(&bytes, "demo-1.0-py3-none-any.whl", DistributionKind::Wheel).is_err(),
    );
}

#[test]
fn refuses_source_distributions_with_another_releases_root_directory() {
    let metadata = "Name: demo\nVersion: 1.0\n";
    assert!(
        metadata_from_sdist(&sdist("other-2.0/PKG-INFO", metadata.as_bytes()), "demo-1.0.tar.gz")
            .is_err(),
    );
    assert!(
        metadata_from_zip(
            &zip_metadata(&[("other-2.0/PKG-INFO", metadata)]),
            "demo-1.0.zip",
            DistributionKind::Sdist
        )
        .is_err(),
    );
}

#[test]
fn zip_size_limit_includes_package_files() {
    let filename = "sample-1.0.zip";
    let zip = zip_metadata(&[("sample-1.0/PKG-INFO", "abc"), ("sample-1.0/module.py", "def")]);
    let read =
        |limit| super::validated_zip_metadata(&zip, filename, DistributionKind::Sdist, limit);
    assert_eq!(read(6).unwrap(), b"abc");
    assert!(read(5).unwrap_err().contains("exceeds"));
}

#[test]
fn sdist_paths_are_unique_after_reading_metadata() {
    let files = [
        ("sample-1.0/PKG-INFO", "Name: sample"),
        ("sample-1.0/readme", ""),
        ("sample-1.0/README", ""),
    ];
    let tar = tar_entries(&files.map(|(name, contents)| (name, contents.as_bytes())));
    assert!(metadata_from_sdist(&tar, "sample-1.0.tar.gz").unwrap_err().contains("duplicate"));
    assert!(
        metadata_from_zip(&zip_metadata(&files), "sample-1.0.zip", DistributionKind::Sdist)
            .unwrap_err()
            .contains("duplicate"),
    );
}

#[test]
fn resolving_an_upstream_wheel_only_reads_its_metadata() {
    let zip = zip_metadata(&[
        ("sample-1.0.dist-info/METADATA", "Name: sample"),
        ("README", ""),
        ("Readme", ""),
    ]);
    let filename = "sample-1.0-py3-none-any.whl";
    assert_eq!(super::metadata_from_wheel(&zip, filename).unwrap(), b"Name: sample");
    assert!(metadata_from_zip(&zip, filename, DistributionKind::Wheel).is_err());
}

#[test]
fn zip_paths_accept_regular_files_and_directories_with_optional_type_bits() {
    let mut paths = pnpr_package_name::ArchivePaths::default();
    for (name, mode) in [
        ("pkg/", Some(0o040_755)),
        ("a.py", Some(0o100_644)),
        ("b.py", Some(0o644)),
        ("c.py", None),
    ] {
        super::validate_zip_path(&mut paths, name, mode).unwrap();
    }
    for mode in [0o010_644, 0o020_600, 0o060_600, 0o120_777, 0o140_600] {
        assert!(super::validate_zip_path(&mut paths, "entry", Some(mode)).is_err());
    }
}
