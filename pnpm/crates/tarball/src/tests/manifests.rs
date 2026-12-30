use super::{
    super::{
        ArchiveStoreProjection,
        FetchTarballForResolution,
        MAX_UNTRUSTED_PREALLOC_BYTES,
        MemCache,
        download::IngestTarballToStore,
        error::TarballError,
        extract::{
            STREAM_ENTRY_BUFFER_MAX,
            apply_append_manifest,
            apply_placeholder_manifest,
        },
        local_tarball::read_local_tarball_metadata,
    },
    checkable,
    extract_tarball_entries,
    fast_fail_client,
    fast_retry_opts,
    gzip_bomb_tarball,
    gzip_bytes,
    gzipped_archive,
    gzipped_tar,
    stream_extract_gzipped_tarball,
    tar_with_entries,
    tar_with_raw_entry_name,
    tempdir_with_leaked_path,
    test_retry_opts,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_reporter::SilentReporter;
use pnpm_store_dir::{
    CafsFileInfo,
    PackageFilesIndex,
    SharedVerifiedFilesCache,
    StoreIndex,
    StoreIndexWriter,
};
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    io::ErrorKind,
    sync::Arc,
};
use tempfile::tempdir;

#[test]
fn extract_tarball_records_requires_build_from_manifest() {
    let (tempdir, store_path) = tempdir_with_leaked_path();

    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let body = br#"{"scripts":{"install":"node-gyp rebuild"}}"#;
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder
            .append_data(&mut header, "package/package.json", &body[..])
            .expect("append manifest");
        builder.finish().expect("finalize tar");
    }

    let (_cas_paths, pkg_files_idx) =
        extract_tarball_entries(&tar_bytes, crate::TarLimits::default(), store_path, None)
            .expect("tarball extraction");

    assert_eq!(pkg_files_idx.requires_build, Some(true));
    drop(tempdir);
}

/// Published packages ship `package.json` files carrying a UTF-8 BOM.
/// The bundled manifest and the install-script detection derived from it
/// must survive one, or the package silently loses its build pass.
#[test]
fn extract_tarball_reads_a_manifest_that_starts_with_a_utf8_bom() {
    let (tempdir, store_path) = tempdir_with_leaked_path();

    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let body = b"\xEF\xBB\xBF{\"name\":\"bom\",\"scripts\":{\"install\":\"node-gyp rebuild\"}}";
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder
            .append_data(&mut header, "package/package.json", &body[..])
            .expect("append manifest");
        builder.finish().expect("finalize tar");
    }

    let (_cas_paths, pkg_files_idx) =
        extract_tarball_entries(&tar_bytes, crate::TarLimits::default(), store_path, None)
            .expect("tarball extraction");

    assert_eq!(pkg_files_idx.requires_build, Some(true));
    assert!(pkg_files_idx.manifest.is_some(), "the bundled manifest must be recorded");
    drop(tempdir);
}

/// A `package.json` above [`STREAM_ENTRY_BUFFER_MAX`] must still be
/// buffered and parsed on the streaming path, routing it through the
/// direct-to-store branch would silently record
/// `requires_build: Some(false)` and drop the bundled manifest.
#[test]
fn streaming_extract_parses_manifest_larger_than_entry_buffer() {
    let (tempdir, store_path) = tempdir_with_leaked_path();

    let padding = "p".repeat(usize::try_from(STREAM_ENTRY_BUFFER_MAX).unwrap() + 1);
    let manifest =
        format!(r#"{{"name":"pad","scripts":{{"install":"node-gyp rebuild"}},"x":"{padding}"}}"#);

    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        builder
            .append_data(&mut header, "package/package.json", manifest.as_bytes())
            .expect("append manifest");
        builder.finish().expect("finalize tar");
    }

    let (_cas_paths, pkg_files_idx) = stream_extract_gzipped_tarball(
        &gzip_bytes(&tar_bytes),
        crate::TarLimits::default(),
        store_path,
        None,
    )
    .expect("streaming extraction");

    assert_eq!(pkg_files_idx.requires_build, Some(true));
    assert!(pkg_files_idx.manifest.is_some(), "the bundled manifest must be recorded");
    drop(tempdir);
}

/// A `package.json` header claiming more than
/// [`MAX_UNTRUSTED_PREALLOC_BYTES`] must be rejected before its payload
/// is read, buffering it would defeat the streaming path's
/// bounded-memory guarantee, and skipping the parse would record wrong
/// build metadata. No payload follows the forged header below: the
/// guard has to fire on the header alone.
#[test]
fn streaming_extract_rejects_manifest_beyond_prealloc_cap() {
    let (tempdir, store_path) = tempdir_with_leaked_path();

    let mut header = tar::Header::new_gnu();
    header.set_path("package/package.json").expect("set tar entry path");
    header.set_size(MAX_UNTRUSTED_PREALLOC_BYTES as u64 + 1);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();

    let err = stream_extract_gzipped_tarball(
        &gzip_bytes(header.as_bytes()),
        crate::TarLimits::default(),
        store_path,
        None,
    )
    .expect_err("oversized manifest must be rejected, not buffered");

    assert!(!super::super::archive_retry::is_transient_error(&err));
    match err {
        TarballError::ReadTarballEntries(io_err) => {
            assert_eq!(io_err.kind(), ErrorKind::InvalidData);
        }
        other => panic!("expected ReadTarballEntries(InvalidData), got: {other:?}"),
    }

    drop(tempdir);
}

/// A `file:` tarball is read to learn the name and version its
/// specifier does not carry, so the eager decode ceiling must not turn
/// a large local archive into an unresolvable dependency: past the
/// ceiling the manifest is found by streaming instead.
#[tokio::test]
async fn read_local_tarball_metadata_reads_a_manifest_past_the_eager_ceiling() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tgz");

    let archive = gzip_bomb_tarball(
        &[("package/payload.bin", MAX_UNTRUSTED_PREALLOC_BYTES as u64 + 1)],
        &[("package/package.json", br#"{"name":"huge","version":"1.0.0"}"#)],
    );
    std::fs::write(&tarball_path, &archive).unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("an archive past the eager ceiling must still resolve");

    let manifest = metadata.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("huge"));
    assert_eq!(manifest.get("version").and_then(serde_json::Value::as_str), Some("1.0.0"));
    assert!(metadata.has_manifest_entry);
}

/// The manifest is the package's only source of identity here, so an
/// unparsable one fails the resolve rather than degrading to `None`,
/// matching how pnpm rejects the same tarball.
#[tokio::test]
async fn read_local_tarball_metadata_rejects_an_unparsable_manifest() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tgz");
    std::fs::write(&tarball_path, gzipped_tar(&[("package/package.json", b"{ BROKEN")])).unwrap();

    let err = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect_err("an unparsable bundled manifest must fail the read");
    match err {
        TarballError::ParseBundledManifest { tarball, .. } => {
            assert_eq!(tarball, tarball_path.display().to_string());
        }
        other => panic!("expected ParseBundledManifest, got {other:?}"),
    }
}

/// Duplicate `package.json` entries are last-entry-wins, matching
/// `extract_tarball_entries`, so only the surviving one is parsed, the
/// two reads must agree on which manifest describes the package.
#[tokio::test]
async fn read_local_tarball_metadata_lets_a_later_manifest_supersede_a_malformed_one() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tgz");
    std::fs::write(
        &tarball_path,
        gzipped_tar(&[
            ("package/package.json", b"{ BROKEN"),
            ("package/package.json", br#"{"name":"dup-pkg","version":"2.0.0"}"#),
        ]),
    )
    .unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("the surviving manifest parses, so the read succeeds");
    let manifest = metadata.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("dup-pkg"));
}

/// An archive with no `package.json` at all is a different shape from a
/// corrupt one: pnpm installs it, so the read degrades to `None` instead
/// of failing.
#[tokio::test]
async fn read_local_tarball_metadata_tolerates_an_archive_with_no_manifest() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tgz");
    std::fs::write(&tarball_path, gzipped_tar(&[("package/README.md", b"hi")])).unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("an archive without a manifest still reads");
    assert!(metadata.manifest.is_none(), "got {:?}", metadata.manifest);
}

#[tokio::test]
async fn read_local_tarball_metadata_reads_an_uncompressed_tar() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tar");
    std::fs::write(
        &tarball_path,
        tar_with_entries(&[("package/package.json", br#"{"name":"plain","version":"1.0.0"}"#)]),
    )
    .unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("a plain tar must resolve");
    let manifest = metadata.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("plain"));
    assert!(metadata.has_manifest_entry);
}

#[tokio::test]
async fn read_local_tarball_metadata_rejects_an_oversized_manifest_in_an_uncompressed_tar() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tar");
    let mut header = tar::Header::new_gnu();
    header.set_path("package/package.json").expect("set tar entry path");
    header.set_size(MAX_UNTRUSTED_PREALLOC_BYTES as u64 + 1);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    std::fs::write(&tarball_path, header.as_bytes()).unwrap();

    let err = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect_err("an oversized manifest must be rejected, not parsed");
    match err {
        TarballError::ReadTarballEntries(io_err) => {
            assert_eq!(io_err.kind(), ErrorKind::InvalidData);
        }
        other => panic!("expected ReadTarballEntries(InvalidData), got: {other:?}"),
    }
}

#[tokio::test]
async fn read_local_tarball_metadata_rejects_an_unrecognized_archive() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("pkg.tgz");
    std::fs::write(&tarball_path, b"not an archive").unwrap();

    let err = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect_err("bytes that are neither gzip nor tar must fail the read");
    assert!(matches!(err, TarballError::UnrecognizedArchive), "got {err:?}");
}

#[tokio::test]
async fn mem_cache_partitions_synthesized_package_manifests_by_content() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("artifact.tgz");
    std::fs::write(&tarball_path, gzipped_tar(&[("artifact/README.md", b"archive")])).unwrap();
    let package_url = format!("file:{}", tarball_path.display());
    let (store_dir, store_path) = tempdir_with_leaked_path();
    let client = fast_fail_client();
    let auth_headers = AuthHeaders::default();
    let mem_cache = MemCache::default();
    let ingest = |append_manifest| IngestTarballToStore {
        fetching: crate::ArchiveFetchOptions {
            http_client: &client,
            auth_headers: &auth_headers,
            retry_opts: test_retry_opts(),
            offline: true,
            tar_limits: crate::TarLimits::default(),
        },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &package_url,
            id: "artifact@1.0.0",
        },
        store: crate::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(store_path),
            index: None,
            index_writer: None,
            verify_integrity: true,
            strict_pkg_content_check: true,
            verified_files_cache: SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },

        requester: "",

        ignore_file_pattern: None,

        progress_reported: None,
        store_projection: ArchiveStoreProjection::Package {
            append_manifest: Some(super::tarball_manifest(append_manifest)),
        },
    };
    let first_manifest = br#"{"name":"first"}"#;
    let second_manifest = br#"{"name":"second"}"#;

    let first =
        ingest(first_manifest).run_with_mem_cache::<SilentReporter>(&mem_cache).await.unwrap();
    let second =
        ingest(second_manifest).run_with_mem_cache::<SilentReporter>(&mem_cache).await.unwrap();

    assert_eq!(std::fs::read(&first["package.json"]).unwrap(), first_manifest);
    assert_eq!(std::fs::read(&second["package.json"]).unwrap(), second_manifest);
    assert_eq!(mem_cache.len(), 2);
    drop((store_dir, local_dir));
}

/// Bins read from an archive's own `package.json` during extraction do not
/// apply once the synthesized manifest replaces it.
#[tokio::test]
async fn a_synthesized_manifest_discards_bins_of_the_archive_manifest() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("tool.tgz");
    std::fs::write(
        &tarball_path,
        gzipped_tar(&[
            ("tool", b"#!/bin/sh\n"),
            ("docs/package.json", br#"{"bin":{"docs-cli":"tool"}}"#),
        ]),
    )
    .unwrap();
    let package_url = format!("file:{}", tarball_path.display());
    let (store_dir, store_path) = tempdir_with_leaked_path();
    let client = fast_fail_client();
    let auth_headers = AuthHeaders::default();
    let manifest_bytes = br#"{"name":"tool","version":"1.0.0","bin":{"tool":"tool"}}"#;

    let fetched = IngestTarballToStore {
        fetching: crate::ArchiveFetchOptions {
            http_client: &client,
            auth_headers: &auth_headers,
            retry_opts: test_retry_opts(),
            offline: true,
            tar_limits: crate::TarLimits::default(),
        },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &package_url,
            id: "tool@1.0.0",
        },
        store: crate::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(store_path),
            index: None,
            index_writer: None,
            verify_integrity: true,
            strict_pkg_content_check: true,
            verified_files_cache: SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },
        requester: "",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: ArchiveStoreProjection::Package {
            append_manifest: Some(super::tarball_manifest(manifest_bytes)),
        },
    }
    .run_cached_without_mem_cache::<SilentReporter>(false)
    .await
    .unwrap();

    assert_eq!(std::fs::read(&fetched.files["package.json"]).unwrap(), manifest_bytes);
    assert!(fetched.bins.is_none(), "got {:?}", fetched.bins);
    let manifest = fetched.manifest.expect("the synthesized manifest is bundled");
    assert_eq!(manifest.get("bin"), Some(&serde_json::json!({ "tool": "tool" })));
    drop((store_dir, local_dir));
}

#[tokio::test]
async fn store_index_partitions_synthesized_package_manifests_by_content() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("artifact.tgz");
    let archive = gzipped_tar(&[("artifact/README.md", b"archive")]);
    std::fs::write(&tarball_path, &archive).unwrap();
    let package_url = format!("file:{}", tarball_path.display());
    let mut integrity_opts = ssri::IntegrityOpts::new().algorithm(ssri::Algorithm::Sha512);
    integrity_opts.input(&archive);
    let package_integrity = integrity_opts.result();
    let package_id = "runtime:artifact@1.0.0";
    let (store_dir, store_path) = tempdir_with_leaked_path();
    let client = fast_fail_client();
    let auth_headers = AuthHeaders::default();
    let first_manifest = br#"{"name":"first"}"#;
    let second_manifest = br#"{"name":"second"}"#;

    for manifest in [first_manifest.as_slice(), second_manifest.as_slice()] {
        let (writer, writer_task) = StoreIndexWriter::spawn(store_path);
        IngestTarballToStore {
            fetching: crate::ArchiveFetchOptions {
                http_client: &client,
                auth_headers: &auth_headers,
                retry_opts: test_retry_opts(),
                offline: true,
                tar_limits: crate::TarLimits::default(),
            },
            package: crate::TarballPackage {
                integrity_kind: crate::IntegrityKind::Resource,
                integrity: Some(checkable(&package_integrity)),
                unpacked_size: None,
                file_count: None,
                url: &package_url,
                id: package_id,
            },
            store: crate::ArchiveStoreContext {
                dir: std::borrow::Cow::Borrowed(store_path),
                index: StoreIndex::shared_readonly_in(store_path),
                index_writer: Some(Arc::clone(&writer)),
                verify_integrity: true,
                strict_pkg_content_check: true,
                verified_files_cache: SharedVerifiedFilesCache::default(),
                prefetched_cas_paths: None,
            },

            requester: "",

            ignore_file_pattern: None,

            progress_reported: None,
            store_projection: ArchiveStoreProjection::Package {
                append_manifest: Some(super::tarball_manifest(manifest)),
            },
        }
        .run_without_mem_cache::<SilentReporter>()
        .await
        .expect("each synthesized manifest should be ingested independently");
        drop(writer);
        writer_task.await.expect("writer task").expect("writer flushed");
    }

    std::fs::remove_file(&tarball_path).unwrap();
    let store_index = StoreIndex::shared_readonly_in(store_path);
    for manifest in [first_manifest.as_slice(), second_manifest.as_slice()] {
        let files = IngestTarballToStore {
            fetching: crate::ArchiveFetchOptions {
                http_client: &client,
                auth_headers: &auth_headers,
                retry_opts: test_retry_opts(),
                offline: true,
                tar_limits: crate::TarLimits::default(),
            },
            package: crate::TarballPackage {
                integrity_kind: crate::IntegrityKind::Resource,
                integrity: Some(checkable(&package_integrity)),
                unpacked_size: None,
                file_count: None,
                url: &package_url,
                id: package_id,
            },
            store: crate::ArchiveStoreContext {
                dir: std::borrow::Cow::Borrowed(store_path),
                index: store_index.clone(),
                index_writer: None,
                verify_integrity: true,
                strict_pkg_content_check: true,
                verified_files_cache: SharedVerifiedFilesCache::default(),
                prefetched_cas_paths: None,
            },

            requester: "",

            ignore_file_pattern: None,

            progress_reported: None,
            store_projection: ArchiveStoreProjection::Package {
                append_manifest: Some(super::tarball_manifest(manifest)),
            },
        }
        .run_without_mem_cache::<SilentReporter>()
        .await
        .expect("the matching synthesized manifest should be read from the store");
        assert_eq!(std::fs::read(&files["package.json"]).unwrap(), manifest);
    }

    let index = StoreIndex::open_in(store_path).expect("open store index");
    assert_eq!(
        index
            .keys()
            .expect("read index keys")
            .len(),
        2,
    );
    drop((index, store_dir, local_dir));
}

#[tokio::test]
async fn raw_archive_projection_does_not_inject_an_npm_manifest() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("artifact.tgz");
    std::fs::write(&tarball_path, gzipped_tar(&[("artifact/README.md", b"raw")])).unwrap();
    let package_url = format!("file:{}", tarball_path.display());
    let (store_dir, store_path) = tempdir_with_leaked_path();

    let cas_paths = IngestTarballToStore {
        fetching: crate::ArchiveFetchOptions {
            http_client: &fast_fail_client(),
            auth_headers: &AuthHeaders::default(),
            retry_opts: test_retry_opts(),
            offline: true,
            tar_limits: crate::TarLimits::default(),
        },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &package_url,
            id: "artifact@1.0.0",
        },
        store: crate::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(store_path),
            index: None,
            index_writer: None,
            verify_integrity: true,
            strict_pkg_content_check: true,
            verified_files_cache: SharedVerifiedFilesCache::default(),
            prefetched_cas_paths: None,
        },

        requester: "",

        ignore_file_pattern: None,

        progress_reported: None,
        store_projection: ArchiveStoreProjection::RawArchive,
    }
    .run_without_mem_cache::<SilentReporter>()
    .await
    .expect("a local raw archive should be ingested");

    assert_eq!(cas_paths.keys().collect::<Vec<_>>(), ["README.md"]);
    drop((store_dir, local_dir));
}

/// A git dep pointing at one directory of a repo (`#path:/packages/foo`)
/// gets an archive spanning the whole repo, so the root `package.json`
/// is the repo's, not the package's. Reading the root would name the
/// lockfile key after the wrong package.
#[tokio::test]
async fn fetch_for_resolution_reads_manifest_from_subdirectory() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let archive = gzipped_archive(&[
        ("package.json", r#"{"name":"the-monorepo","version":"0.0.0"}"#),
        ("packages/foo/package.json", r#"{"name":"foo","version":"1.2.3"}"#),
    ]);
    let mock = server
        .mock("GET", "/repo.tgz")
        .with_status(200)
        .with_body(archive)
        .create_async()
        .await;

    let url = format!("{}/repo.tgz", server.url());
    let client = ThrottledClient::default();

    let resolved = FetchTarballForResolution {
        http_client: &client,
        store: crate::ResolutionStore { dir: store_path, index_writer: None },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &url,
            id: &url,
        },
        auth_headers: &AuthHeaders::default(),
        retry_opts: fast_retry_opts(),
        tar_limits: crate::TarLimits::default(),
        // Leading slash, exactly as the resolution records it.
        manifest_subdir: Some("/packages/foo"),
        revision_addressed: false,
    }
    .run::<SilentReporter>(None)
    .await
    .expect("subdirectory manifest should be readable from the extracted archive");

    let manifest = dbg!(resolved.manifest).expect("subdirectory manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("foo"));
    assert_eq!(manifest.get("version").and_then(serde_json::Value::as_str), Some("1.2.3"));
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// A subdirectory without its own `package.json` degrades to `None`,
/// the same best-effort contract the archive root has, never the
/// root's manifest, which would name the key after the wrong package.
#[tokio::test]
async fn fetch_for_resolution_returns_no_manifest_for_subdirectory_without_one() {
    let (store_dir_keep, store_path) = tempdir_with_leaked_path();
    let mut server = mockito::Server::new_async().await;
    let archive = gzipped_archive(&[
        ("package.json", r#"{"name":"the-monorepo","version":"0.0.0"}"#),
        ("packages/foo/index.js", "module.exports = 1"),
    ]);
    let mock = server
        .mock("GET", "/repo.tgz")
        .with_status(200)
        .with_body(archive)
        .create_async()
        .await;

    let url = format!("{}/repo.tgz", server.url());
    let client = ThrottledClient::default();

    let resolved = FetchTarballForResolution {
        http_client: &client,
        store: crate::ResolutionStore { dir: store_path, index_writer: None },
        package: crate::TarballPackage {
            integrity_kind: crate::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: &url,
            id: &url,
        },
        auth_headers: &AuthHeaders::default(),
        retry_opts: fast_retry_opts(),
        tar_limits: crate::TarLimits::default(),
        manifest_subdir: Some("/packages/foo"),
        revision_addressed: false,
    }
    .run::<SilentReporter>(None)
    .await
    .expect("a subdirectory without a package.json is not a fetch failure");

    assert_eq!(dbg!(resolved.manifest), None);
    mock.assert_async().await;
    drop(store_dir_keep);
}

/// A runtime archive (Node.js / Bun / Deno) ships no `package.json`, so
/// `apply_append_manifest` must bake the synthesized manifest into the
/// persisted store-index row (both its `files` map and its bundled
/// `manifest`) and into this install's `cas_paths`. Without the row
/// entry, a later *warm* materialization reads a `package.json`-less row
/// and `pnpm dlx node@runtime:<v>` fails with `dlx_read_manifest`.
#[test]
fn apply_append_manifest_folds_the_synthesized_manifest_into_the_row() {
    let (_keep, store_path) = tempdir_with_leaked_path();
    let manifest_bytes =
        br#"{"name":"node","version":"26.4.0","bin":{"node":"bin/node"}}"#.to_vec();
    let mut cas_paths = HashMap::new();
    let mut idx = PackageFilesIndex { algo: "sha512".to_string(), ..Default::default() };

    apply_append_manifest(store_path, &manifest_bytes, &mut cas_paths, &mut idx)
        .expect("write the synthesized manifest into the CAS");

    // This install's slot materializes the manifest...
    assert!(cas_paths.contains_key("package.json"), "cas_paths gains package.json");
    // ...and so does the persisted row, so warm reinstalls get it too.
    let file = idx.files.get("package.json").expect("row records the package.json file");
    assert_eq!(file.size, manifest_bytes.len() as u64);
    assert!(!file.digest.is_empty(), "the synthesized file is content-addressed");
    // The bundled manifest carries the runtime's bin so the warm-batch
    // bin linker links it without stat-ing the slot's package.json.
    let manifest = idx.manifest.expect("row records the bundled manifest");
    assert_eq!(manifest.get("bin"), Some(&serde_json::json!({ "node": "bin/node" })));
}

/// A tool archive's own `package.json` is not the tool's manifest. A flat
/// tar archive's `docs/package.json`, for example, lands at the root once
/// extraction drops the first path segment, see
/// <https://github.com/pnpm/pnpm/issues/18810>. The synthesized manifest
/// replaces it, and the build requirement read from it no longer applies.
#[test]
fn apply_append_manifest_replaces_a_package_json_the_archive_ships() {
    let (_keep, store_path) = tempdir_with_leaked_path();
    let archive_file = |digest: &str| CafsFileInfo {
        digest: digest.to_string(),
        mode: 0o644,
        size: 3,
        checked_at: None,
    };
    let mut idx = PackageFilesIndex {
        algo: "sha512".to_string(),
        manifest: Some(serde_json::json!({ "scripts": { "postinstall": "build-docs" } })),
        requires_build: Some(true),
        ..Default::default()
    };
    idx.files.insert("package.json".to_string(), archive_file("docs"));
    idx.files.insert("tool".to_string(), archive_file("tool"));
    let mut cas_paths = HashMap::new();
    let manifest_bytes = br#"{"name":"tool","version":"1.0.0","bin":{"tool":"tool"}}"#;

    apply_append_manifest(store_path, manifest_bytes, &mut cas_paths, &mut idx)
        .expect("write the synthesized manifest into the CAS");

    let written = std::fs::read(&cas_paths["package.json"]).expect("read the synthesized manifest");
    assert_eq!(written, manifest_bytes);
    assert_ne!(idx.files["package.json"].digest, "docs");
    assert!(idx.files.contains_key("tool"));
    let manifest = idx.manifest.expect("row records the bundled manifest");
    assert_eq!(manifest.get("bin"), Some(&serde_json::json!({ "tool": "tool" })));
    assert_eq!(idx.requires_build, Some(false));
}

/// The placeholder is a completion marker, not the package's identity,
/// so it must not become the row's bundled `manifest` the way
/// `apply_append_manifest`'s real one does; see
/// <https://github.com/pnpm/pnpm/issues/13410>.
#[test]
fn apply_placeholder_manifest_marks_an_archive_that_ships_no_package_json() {
    let (_keep, store_path) = tempdir_with_leaked_path();
    let mut cas_paths = HashMap::new();
    let mut idx = PackageFilesIndex { algo: "sha512".to_string(), ..Default::default() };

    apply_placeholder_manifest(store_path, &mut cas_paths, &mut idx)
        .expect("write the placeholder into the CAS");

    assert!(cas_paths.contains_key("package.json"), "cas_paths gains package.json");
    let file = idx.files.get("package.json").expect("row records the placeholder file");
    assert!(!file.digest.is_empty(), "the placeholder is content-addressed");
    let written =
        std::fs::read_to_string(&cas_paths["package.json"]).expect("read the placeholder");
    assert!(written.contains("_pnpmPlaceholder"), "got {written}");
    assert!(idx.manifest.is_none(), "a placeholder is not the package's bundled manifest");
}

#[test]
fn apply_placeholder_manifest_is_a_noop_when_a_package_json_is_already_recorded() {
    let (_keep, store_path) = tempdir_with_leaked_path();
    let existing =
        CafsFileInfo { digest: "kept".to_string(), mode: 0o644, size: 3, checked_at: None };
    let mut idx = PackageFilesIndex { algo: "sha512".to_string(), ..Default::default() };
    idx.files.insert("package.json".to_string(), existing);
    let mut cas_paths = HashMap::new();

    apply_placeholder_manifest(store_path, &mut cas_paths, &mut idx)
        .expect("a no-op still returns Ok");

    assert!(cas_paths.is_empty(), "the real package.json is not overwritten in cas_paths");
    assert_eq!(idx.files["package.json"].digest, "kept", "the row's real file entry is kept");
}

/// A flat archive keys its `package.json` at the package root, so the
/// resolve-time metadata read has to recognize it as the manifest. When
/// it and extraction disagree, a `file:` dependency is named after the
/// consumer's alias at version `0.0.0` while the `package.json` beside
/// it names something else.
#[tokio::test]
async fn read_local_tarball_metadata_reads_a_manifest_at_the_archive_root() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("flat.tgz");

    let tar_bytes = tar_with_entries(&[
        ("package.json", br#"{"name":"real-name","version":"9.9.9"}"#),
        ("index.js", b"module.exports = 1\n"),
    ]);
    std::fs::write(&tarball_path, gzip_bytes(&tar_bytes)).unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("read the local tarball's metadata");

    assert!(metadata.has_manifest_entry);
    let manifest = metadata.manifest.expect("bundled manifest");
    assert_eq!(manifest.get("name").and_then(serde_json::Value::as_str), Some("real-name"));
    assert_eq!(manifest.get("version").and_then(serde_json::Value::as_str), Some("9.9.9"));

    // The extraction the resolve-time read has to agree with.
    let (tempdir, store_path) = tempdir_with_leaked_path();
    let (_, pkg_files_idx) =
        extract_tarball_entries(&tar_bytes, crate::TarLimits::default(), store_path, None)
            .expect("extract the tarball");
    assert_eq!(
        pkg_files_idx.manifest
            .as_ref()
            .and_then(|manifest| manifest["name"].as_str()),
        Some("real-name"),
    );
    drop(tempdir);
}

/// A `./`-prefixed entry loses only its `./`, so `./package/package.json`
/// keys as `package/package.json` and is a manifest in a subdirectory,
/// not the package's own. The resolve-time read has to say so too, or it
/// names the package after a manifest that extraction files one level
/// down.
#[tokio::test]
async fn read_local_tarball_metadata_ignores_a_manifest_below_the_package_root() {
    let local_dir = tempdir().unwrap();
    let tarball_path = local_dir.path().join("dot-prefixed.tgz");

    let tar_bytes = tar_with_raw_entry_name(
        b"./package/package.json",
        br#"{"name":"real-name","version":"9.9.9"}"#,
    );
    std::fs::write(&tarball_path, gzip_bytes(&tar_bytes)).unwrap();

    let metadata = read_local_tarball_metadata(&tarball_path, crate::IntegrityKind::Resource)
        .await
        .expect("read the local tarball's metadata");

    assert!(!metadata.has_manifest_entry);
    assert!(metadata.manifest.is_none(), "got {:?}", metadata.manifest);
}

#[test]
fn tar_metadata_limits_reject_extension_headers_before_payload() {
    for entry_type in [
        tar::EntryType::GNULongName,
        tar::EntryType::GNULongLink,
        tar::EntryType::XHeader,
        tar::EntryType::XGlobalHeader,
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_path("metadata").unwrap();
        header.set_size(crate::MAX_TARBALL_METADATA_BYTES + 1);
        header.set_mode(0o644);
        header.set_entry_type(entry_type);
        header.set_cksum();
        let (_directory, store_path) = tempdir_with_leaked_path();
        let error = extract_tarball_entries(
            header.as_bytes(),
            crate::TarLimits::default(),
            store_path,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("exceeds the"), "{error}");
        let error = stream_extract_gzipped_tarball(
            &gzip_bytes(header.as_bytes()),
            crate::TarLimits::default(),
            store_path,
            None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("exceeds the"), "{error}");
    }
}

#[tokio::test]
async fn local_tar_metadata_limits_reject_extension_headers_before_payload() {
    let directory = tempdir().unwrap();
    for entry_type in [
        tar::EntryType::GNULongName,
        tar::EntryType::GNULongLink,
        tar::EntryType::XHeader,
        tar::EntryType::XGlobalHeader,
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_path("metadata").unwrap();
        header.set_size(crate::MAX_TARBALL_METADATA_BYTES + 1);
        header.set_mode(0o644);
        header.set_entry_type(entry_type);
        header.set_cksum();
        let tarball = directory.path().join("metadata.tgz");
        std::fs::write(&tarball, gzip_bytes(header.as_bytes())).unwrap();
        let error = read_local_tarball_metadata(&tarball, crate::IntegrityKind::Resource)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("exceeds the"), "{error}");
    }
}

#[test]
fn tar_metadata_limits_preserve_long_names_and_pax_paths() {
    let long_path = format!("package/{}.js", "a".repeat(150));
    let pax_path = format!("package/{}.js", "b".repeat(150));
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(5);
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, &long_path, &b"hello"[..])
        .unwrap();
    let record = super::pax_record("path", &pax_path);
    let mut pax = tar::Header::new_ustar();
    pax.set_entry_type(tar::EntryType::XHeader);
    pax.set_size(record.len() as u64);
    builder.append_data(&mut pax, "PaxHeader/short.js", record.as_bytes()).unwrap();
    builder
        .append_data(&mut header, "package/short.js", &b"hello"[..])
        .unwrap();
    let tarball = builder.into_inner().unwrap();
    let (_directory, store_path) = tempdir_with_leaked_path();
    let (_, eager) =
        extract_tarball_entries(&tarball, crate::TarLimits::default(), store_path, None).unwrap();
    let (_, streamed) = stream_extract_gzipped_tarball(
        &gzip_bytes(&tarball),
        crate::TarLimits::default(),
        store_path,
        None,
    )
    .unwrap();
    for files in [&eager.files, &streamed.files] {
        assert!(files.contains_key(long_path.strip_prefix("package/").unwrap()));
        assert!(files.contains_key(pax_path.strip_prefix("package/").unwrap()));
    }
}

#[test]
fn tar_metadata_limits_preserve_gnu_sparse_reading() {
    use std::io::Read;

    let mut header = tar::Header::new_gnu();
    header.set_path("sparse.bin").unwrap();
    header.set_size(3);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::GNUSparse);
    let gnu = header.as_gnu_mut().unwrap();
    gnu.set_real_size(9);
    gnu.sparse[0].set_offset(3);
    gnu.sparse[0].set_length(3);
    gnu.sparse[1].set_offset(9);
    gnu.sparse[1].set_length(0);
    header.set_cksum();
    let mut builder = tar::Builder::new(Vec::new());
    builder
        .append(&header, &b"abc"[..])
        .unwrap();
    let tarball = builder.into_inner().unwrap();
    let mut archive = tar::Archive::new(tarball.as_slice());
    archive.set_max_metadata_size(Some(crate::MAX_TARBALL_METADATA_BYTES));
    let mut entries = archive.entries().unwrap();
    let mut entry = entries.next().unwrap().unwrap();
    let mut contents = Vec::new();
    entry.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"\0\0\0abc\0\0\0");
}

#[test]
fn refuses_gnu_sparse_extension_chains() {
    let mut header = tar::Header::new_gnu();
    header.set_path("sparse.bin").unwrap();
    header.set_size(0);
    header.set_entry_type(tar::EntryType::GNUSparse);
    let gnu = header.as_gnu_mut().unwrap();
    gnu.set_real_size(1);
    gnu.set_is_extended(true);
    header.set_cksum();
    let mut extension = tar::GnuExtSparseHeader::new();
    extension.sparse[0].set_offset(1);
    extension.sparse[0].set_length(0);
    let mut tarball = header.as_bytes().to_vec();
    tarball.extend_from_slice(extension.as_bytes());
    let mut archive = tar::Archive::new(tarball.as_slice());
    let error = archive
        .entries()
        .unwrap()
        .next()
        .unwrap()
        .err()
        .unwrap();
    assert!(error.to_string().contains("GNU sparse entries with extension headers"));
}

#[test]
fn buffered_tar_entry_diagnostics_escape_terminal_controls() {
    let mut header = tar::Header::new_gnu();
    header.set_path("package/README.\x1b[31m\u{009b}31m.md").unwrap();
    header.set_size(crate::MAX_TARBALL_METADATA_BYTES + 1);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    let mut archive = tar::Archive::new(&header.as_bytes()[..]);
    let mut entries = archive.entries().unwrap();
    let mut entry = entries.next().unwrap().unwrap();
    let error = crate::read_buffered_tar_entry(&mut entry).unwrap_err();
    let message = error.to_string();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(message.contains(r"\u{1b}"));
    assert!(message.contains(r"\u{9b}"));
    assert!(!message.contains('\x1b'));
    assert!(!message.contains('\u{009b}'));
}

#[test]
fn tar_requires_build_matches_tarball_extractor_rules() {
    let plain =
        tar_with_entries(&[("package/package.json", br#"{"name":"plain","version":"1.0.0"}"#)]);
    assert_eq!(crate::tar_requires_build(plain.as_slice()), Some(false));

    let script = tar_with_entries(&[(
        "package/package.json",
        br#"{"name":"script","version":"1.0.0","scripts":{"postinstall":"node build.js"}}"#,
    )]);
    assert_eq!(crate::tar_requires_build(script.as_slice()), Some(true));

    let gyp = tar_with_entries(&[
        ("package/package.json", br#"{"name":"gyp","version":"1.0.0"}"#),
        ("package/binding.gyp", b"{}"),
    ]);
    assert_eq!(crate::tar_requires_build(gyp.as_slice()), Some(true));

    let broken = tar_with_entries(&[("package/package.json", b"{ broken")]);
    assert_eq!(crate::tar_requires_build(broken.as_slice()), None);

    let complete = tar_with_entries(&[
        ("package/package.json", br#"{"name":"plain","version":"1.0.0"}"#),
        ("package/index.js", b"module.exports = 1;\n"),
    ]);
    assert_eq!(
        crate::inspect_tar(complete.as_slice()),
        crate::TarInspection {
            requires_build: Some(false),
            file_count: Some(2),
            unpacked_size: Some(54),
            bins: Some(std::collections::BTreeMap::new()),
        },
    );
    // Truncating at the first entry boundary (1024 bytes: 512-byte header +
    // 512-byte padded payload) omits the second file and the end-of-archive
    // zero blocks, so inspection must reject the partial archive.
    assert_eq!(crate::inspect_tar(&complete[..1024]), crate::TarInspection::default());

    let with_bins = tar_with_entries(&[
        (
            "package/package.json",
            br#"{"name":"@scope/cli-tool","version":"1.0.0","bin":"./bin/cli.js"}"#,
        ),
        ("package/bin/cli.js", b"#!/usr/bin/env -S node --no-warnings\nconsole.log('ok');\n"),
    ]);
    let expected_bins = std::collections::BTreeMap::from([(
        "cli-tool".to_string(),
        pnpm_package_manifest::PackageBin {
            path: "bin/cli.js".to_string(),
            prog: Some("node".to_string()),
            args: " --no-warnings".to_string(),
        },
    )]);
    assert_eq!(crate::inspect_tar(with_bins.as_slice()).bins, Some(expected_bins.clone()));

    let (_keep, store_path) = tempdir_with_leaked_path();
    let (_, _, eager_bins) = crate::extract::extract_tarball_entries_with_bins(
        &with_bins,
        crate::TarLimits::default(),
        store_path,
        None,
    )
    .expect("eager extraction with bins");
    let (_, _, streamed_bins, _) = crate::extract::stream_extract_gzipped_tarball_with_tar(
        &gzip_bytes(&with_bins),
        crate::TarLimits::default(),
        store_path,
        None,
        crate::archive_integrity::TarHashing::Compute,
    )
    .expect("streaming extraction with bins");
    assert_eq!(eager_bins, Some(expected_bins.clone()));
    assert_eq!(streamed_bins, Some(expected_bins));
}
