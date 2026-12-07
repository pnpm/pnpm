use crate::{
    ArtifactDigests,
    ChecksumAlgorithm,
    MavenDocument,
    MavenError,
    MavenFileKind,
    MavenPath,
    SnapshotMetadata,
    SnapshotVersion,
    compare_maven_versions,
    md5,
    parse_artifact_metadata,
    parse_checksum_text,
    parse_maven_path,
    parse_snapshot_metadata,
    parse_upstream_integrity,
    render_artifact_metadata,
    render_snapshot_metadata,
    validate_artifact_filename,
    verify_gradle_module_coordinates,
    verify_pom_coordinates,
};
use std::cmp::Ordering;

#[test]
fn md5_matches_rfc1321_vectors() {
    assert_eq!(md5::hex_digest(b""), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(md5::hex_digest(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(md5::hex_digest(b"message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
    assert_eq!(
        md5::hex_digest(b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"),
        "d174ab98d277d9f5a5611c2c9f419d9f",
    );
}

#[test]
fn parses_and_verifies_all_checksum_formats() {
    let payload = b"hello maven\n";
    let digests = ArtifactDigests::compute_all(payload);
    let sha1 = digests.get(ChecksumAlgorithm::Sha1).expect("sha1");
    let sha256 = digests.get(ChecksumAlgorithm::Sha256).expect("sha256");
    let sha512 = digests.get(ChecksumAlgorithm::Sha512).expect("sha512");
    let md5_hex = digests.get(ChecksumAlgorithm::Md5).expect("md5");

    assert!(digests.verify(ChecksumAlgorithm::Sha1, &format!("{sha1}\n")));
    assert!(digests.verify(
        ChecksumAlgorithm::Sha256,
        &format!("{}  lib-1.0.0.jar\n", sha256.to_ascii_uppercase())
    ));
    assert!(digests.verify(
        ChecksumAlgorithm::Sha512,
        &format!("SHA512 (lib-1.0.0.jar) = {sha512}\n")
    ));
    assert!(digests.verify(ChecksumAlgorithm::Md5, md5_hex));
    assert!(!digests.verify(ChecksumAlgorithm::Sha1, "0000"));
    assert_eq!(parse_checksum_text("zzzz", ChecksumAlgorithm::Md5), None);
    assert!(parse_upstream_integrity(sha256, ChecksumAlgorithm::Sha256).is_some());
    assert!(parse_upstream_integrity(md5_hex, ChecksumAlgorithm::Md5).is_none());
}

#[test]
fn parses_maven_paths_and_rejects_traversal() {
    assert_eq!(
        parse_maven_path("com/example/my-lib/maven-metadata.xml").unwrap(),
        MavenPath::ArtifactMetadata {
            group_id: "com.example".to_owned(),
            artifact_id: "my-lib".to_owned(),
            checksum: None,
        },
    );
    assert_eq!(
        parse_maven_path("/com/example/my-lib/maven-metadata.xml.sha256").unwrap(),
        MavenPath::ArtifactMetadata {
            group_id: "com.example".to_owned(),
            artifact_id: "my-lib".to_owned(),
            checksum: Some(ChecksumAlgorithm::Sha256),
        },
    );
    assert_eq!(
        parse_maven_path("com/example/my-lib/1.0-SNAPSHOT/maven-metadata.xml.sha1").unwrap(),
        MavenPath::SnapshotMetadata {
            group_id: "com.example".to_owned(),
            artifact_id: "my-lib".to_owned(),
            version: "1.0-SNAPSHOT".to_owned(),
            checksum: Some(ChecksumAlgorithm::Sha1),
        },
    );
    assert_eq!(
        parse_maven_path("com/example/my-lib/1.0.0/my-lib-1.0.0.jar.md5").unwrap(),
        MavenPath::ArtifactFile {
            group_id: "com.example".to_owned(),
            artifact_id: "my-lib".to_owned(),
            version: "1.0.0".to_owned(),
            filename: "my-lib-1.0.0.jar".to_owned(),
            checksum: Some(ChecksumAlgorithm::Md5),
        },
    );
    assert!(parse_maven_path("com.example/my-lib/maven-metadata.xml").is_err());
    assert!(parse_maven_path("com/example/../my-lib/1.0.0/a.jar").is_err());
    assert!(parse_maven_path("com/example/my-lib/").is_err());
}

#[test]
fn validates_release_and_snapshot_filenames() {
    assert_eq!(
        validate_artifact_filename("demo", "1.2.3", "demo-1.2.3.pom").unwrap(),
        MavenFileKind::Pom,
    );
    assert_eq!(
        validate_artifact_filename("demo", "1.2.3", "demo-1.2.3.module").unwrap(),
        MavenFileKind::GradleModule,
    );
    assert_eq!(
        validate_artifact_filename("demo", "1.2.3", "demo-1.2.3-sources.jar").unwrap(),
        MavenFileKind::Other,
    );
    assert_eq!(
        validate_artifact_filename("demo", "1.2.3-SNAPSHOT", "demo-1.2.3-20261207.120000-1.jar")
            .unwrap(),
        MavenFileKind::Other,
    );
    assert!(validate_artifact_filename("demo", "1.2.3", "other-1.2.3.jar").is_err());
    assert!(validate_artifact_filename("demo", "1.2.3", "demo-1.2.4.jar").is_err());
}

#[test]
fn verifies_pom_coordinates_including_parent_inheritance_and_rejects_xxe() {
    let pom = br#"<?xml version="1.0" encoding="UTF-8"?>
    <project xmlns="http://maven.apache.org/POM/4.0.0">
      <modelVersion>4.0.0</modelVersion>
      <parent>
        <groupId>com.example</groupId>
        <artifactId>parent</artifactId>
        <version>2.0.0</version>
      </parent>
      <artifactId>child</artifactId>
      <packaging>jar</packaging>
    </project>"#;
    let summary = verify_pom_coordinates(pom, "com.example", "child", "2.0.0").unwrap();
    assert_eq!(summary.packaging.as_deref(), Some("jar"));

    let mismatch = verify_pom_coordinates(pom, "org.other", "child", "2.0.0").unwrap_err();
    assert!(matches!(mismatch, MavenError::CoordinateMismatch { .. }));

    let xxe = br#"<?xml version="1.0"?>
    <!DOCTYPE foo [<!ENTITY secret SYSTEM "file:///etc/passwd">]>
    <project><groupId>a</groupId><artifactId>b</artifactId><version>1</version></project>"#;
    assert!(matches!(verify_pom_coordinates(xxe, "a", "b", "1"), Err(MavenError::InvalidXml(_))));
}

#[test]
fn verifies_gradle_module_coordinates() {
    let module_json = br#"{
      "formatVersion": "1.1",
      "component": { "group": "com.example", "module": "lib", "version": "1.0.0" }
    }"#;
    verify_gradle_module_coordinates(module_json, "com.example", "lib", "1.0.0").unwrap();
    assert!(
        verify_gradle_module_coordinates(module_json, "com.example", "other", "1.0.0").is_err(),
    );
}

#[test]
fn renders_and_roundtrips_metadata_and_version_ordering() {
    assert_eq!(compare_maven_versions("1.0.0-SNAPSHOT", "1.0.0"), Ordering::Less);
    assert_eq!(compare_maven_versions("1.0.0-alpha-1", "1.0.0-beta-1"), Ordering::Less);
    assert_eq!(compare_maven_versions("1.2.0", "1.10.0"), Ordering::Less);

    let xml = render_artifact_metadata(
        "com.example",
        "lib",
        vec!["1.0.0", "1.1.0-SNAPSHOT", "0.9.0"],
        Some("20261207120000"),
    );
    let parsed = parse_artifact_metadata(xml.as_bytes()).unwrap();
    assert_eq!(parsed.release.as_deref(), Some("1.0.0"));
    assert_eq!(parsed.latest.as_deref(), Some("1.1.0-SNAPSHOT"));
    assert_eq!(parsed.versions, vec!["0.9.0", "1.0.0", "1.1.0-SNAPSHOT"]);

    let snap = SnapshotMetadata {
        timestamp: Some("20261207.120000".to_owned()),
        build_number: Some(2),
        local_copy: false,
        last_updated: Some("20261207120000".to_owned()),
        snapshot_versions: vec![SnapshotVersion {
            classifier: None,
            extension: "jar".to_owned(),
            value: "1.1.0-20261207.120000-2".to_owned(),
            updated: "20261207120000".to_owned(),
        }],
    };
    let snap_xml = render_snapshot_metadata("com.example", "lib", "1.1.0-SNAPSHOT", &snap);
    let parsed_snap = parse_snapshot_metadata(snap_xml.as_bytes()).unwrap();
    assert_eq!(parsed_snap.version, "1.1.0-SNAPSHOT");
    assert_eq!(parsed_snap.snapshot, snap);
}

#[test]
fn merges_documents_preserving_releases_and_updating_snapshots() {
    let digests_v1 = ArtifactDigests::compute_all(b"v1");
    let digests_v2 = ArtifactDigests::compute_all(b"v2");
    let mut doc = MavenDocument::empty("com.example/lib");
    assert!(doc.merge(MavenDocument::single_file_addition(
        "com.example",
        "lib",
        "1.0.0",
        crate::MavenArtifactFile {
            filename: "lib-1.0.0.jar".to_owned(),
            size: 2,
            digests: digests_v1.clone(),
        },
        None,
    )));
    // Merging a different digest for an immutable release file is ignored.
    assert!(!doc.merge(MavenDocument::single_file_addition(
        "com.example",
        "lib",
        "1.0.0",
        crate::MavenArtifactFile {
            filename: "lib-1.0.0.jar".to_owned(),
            size: 2,
            digests: digests_v2.clone(),
        },
        None,
    )));
    // Merging a different digest for a -SNAPSHOT file updates it.
    assert!(doc.merge(MavenDocument::single_file_addition(
        "com.example",
        "lib",
        "1.1.0-SNAPSHOT",
        crate::MavenArtifactFile {
            filename: "lib-1.1.0-SNAPSHOT.jar".to_owned(),
            size: 2,
            digests: digests_v1,
        },
        None,
    )));
    assert!(doc.merge(MavenDocument::single_file_addition(
        "com.example",
        "lib",
        "1.1.0-SNAPSHOT",
        crate::MavenArtifactFile {
            filename: "lib-1.1.0-SNAPSHOT.jar".to_owned(),
            size: 2,
            digests: digests_v2.clone(),
        },
        None,
    )));
    assert_eq!(
        doc.find_file("1.1.0-SNAPSHOT", "lib-1.1.0-SNAPSHOT.jar").unwrap().digests,
        digests_v2,
    );
}
