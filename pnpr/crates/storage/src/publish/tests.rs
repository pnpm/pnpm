use super::{
    extract_attachments,
    merge_manifest,
    now_iso,
    sha1_hex_from_integrity_opts,
    stream_decode_verify_and_write,
    verify_and_write,
};
use base64::{
    Engine,
    engine::general_purpose::STANDARD as BASE64,
};
use serde_json::{
    Value,
    json,
};
use ssri::{
    Algorithm,
    IntegrityOpts,
};
use std::path::PathBuf;
use tempfile::TempDir;

fn sri_sha512(bytes: &[u8]) -> String {
    let mut opts = IntegrityOpts::new().algorithm(Algorithm::Sha512);
    opts.input(bytes);
    opts.result().to_string()
}

fn sha1_hex(bytes: &[u8]) -> String {
    let mut opts = IntegrityOpts::new().algorithm(Algorithm::Sha1);
    opts.input(bytes);
    sha1_hex_from_integrity_opts(opts)
}

fn run_stream(
    bytes: &[u8],
    dist: Option<&Value>,
    declared_length: Option<u64>,
) -> (Result<u64, pnpr_error::RegistryError>, PathBuf, TempDir) {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("out.tgz");
    let b64 = BASE64.encode(bytes);
    let result =
        stream_decode_verify_and_write("foo-1.0.0.tgz", &b64, declared_length, dist, &dest);
    (result, dest, tmp)
}

#[test]
fn stream_writes_matching_tarball() {
    let bytes = b"hello-world";
    let dist = json!({ "integrity": sri_sha512(bytes), "shasum": sha1_hex(bytes) });
    let (result, dest, _tmp) = run_stream(bytes, Some(&dist), Some(bytes.len() as u64));
    let written = result.unwrap();
    assert_eq!(written, bytes.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
}

#[test]
fn stream_rejects_integrity_mismatch_and_removes_tmp() {
    let dist = json!({ "integrity": sri_sha512(b"other-bytes") });
    let (result, dest, _tmp) = run_stream(b"actual-bytes", Some(&dist), None);
    let err = result.unwrap_err();
    assert!(err.to_string().contains("EINTEGRITY"), "got: {err}");
    assert!(!dest.exists(), "tmp file must be removed on integrity mismatch");
}

#[test]
fn stream_rejects_missing_integrity() {
    let dist = json!({ "tarball": "http://example.com/foo-1.0.0.tgz" });
    let (result, _dest, _tmp) = run_stream(b"bytes", Some(&dist), None);
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("EINTEGRITY") && msg.contains("integrity"), "got: {msg}");
}

#[test]
fn stream_rejects_missing_dist_entry() {
    let (result, _dest, _tmp) = run_stream(b"bytes", None, None);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("EINTEGRITY"),
    );
}

#[test]
fn stream_rejects_shasum_mismatch() {
    let bytes = b"shasum-bytes";
    let dist = json!({
        "integrity": sri_sha512(bytes),
        "shasum": "ffffffffffffffffffffffffffffffffffffffff",
    });
    let (result, dest, _tmp) = run_stream(bytes, Some(&dist), None);
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("shasum") && msg.contains("EINTEGRITY"), "got: {msg}");
    assert!(!dest.exists());
}

#[test]
fn stream_rejects_declared_length_mismatch() {
    let bytes = b"len-check";
    let dist = json!({ "integrity": sri_sha512(bytes) });
    let (result, dest, _tmp) = run_stream(bytes, Some(&dist), Some(99));
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("EINTEGRITY") && msg.contains("length mismatch"), "got: {msg}");
    assert!(!dest.exists());
}

#[test]
fn stream_rejects_malformed_integrity_sri() {
    let bytes = b"sri-shape";
    let dist = json!({ "integrity": "not-a-valid-sri" });
    let (result, dest, _tmp) = run_stream(bytes, Some(&dist), None);
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("EINTEGRITY") && msg.contains("malformed"), "got: {msg}");
    assert!(!dest.exists());
}

#[test]
fn stream_rejects_integrity_without_hashes() {
    for declared in ["", " \t\n "] {
        let dist = json!({ "integrity": declared });
        let (result, dest, _tmp) = run_stream(b"bytes", Some(&dist), None);
        let msg = result.unwrap_err().to_string();
        assert!(msg.contains("EINTEGRITY") && msg.contains("hash"), "got: {msg}");
        assert!(!dest.exists());
    }
}

#[test]
fn stream_rejects_unsupported_integrity_algorithm() {
    let dist = json!({ "integrity": "md5-deadbeef" });
    let (result, dest, _tmp) = run_stream(b"bytes", Some(&dist), None);
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("EINTEGRITY") && msg.contains("malformed"), "got: {msg}");
    assert!(!dest.exists());
}

#[test]
fn stream_rejects_invalid_base64() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("out.tgz");
    // Pick an SRI for some real bytes so the integrity branch
    // parses cleanly; we want the failure to surface from the
    // base64 decoder, not the integrity parser.
    let dist = json!({ "integrity": sri_sha512(b"anything") });
    let result = stream_decode_verify_and_write(
        "foo-1.0.0.tgz",
        "!!!not-valid-base64@@@",
        None,
        Some(&dist),
        &dest,
    );
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("EINTEGRITY") && msg.contains("base64"), "got: {msg}");
    assert!(!dest.exists());
}

/// Push the streaming loop past its 64 KiB chunk buffer. A
/// regression where the loop accidentally returned after the
/// first `read` (or where the hasher only saw the first chunk)
/// would still pass every smaller-payload test in this module;
/// this is the one that catches it.
#[test]
fn stream_handles_payload_larger_than_chunk_buffer() {
    let bytes = vec![0xAB; 200 * 1024];
    let dist = json!({ "integrity": sri_sha512(&bytes), "shasum": sha1_hex(&bytes) });
    let (result, dest, _tmp) = run_stream(&bytes, Some(&dist), Some(bytes.len() as u64));
    let written = result.unwrap();
    assert_eq!(written, bytes.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
}

#[test]
fn extracts_and_strips_attachments() {
    let mut body = json!({
        "name": "foo",
        "_attachments": {
            "foo-1.0.0.tgz": {
                "content_type": "application/octet-stream",
                "data": "aGVsbG8=", // "hello"
                "length": 5,
            }
        }
    });
    let attachments = extract_attachments(&mut body).unwrap();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].filename, "foo-1.0.0.tgz");
    assert_eq!(attachments[0].inline_data(), Some("aGVsbG8="));
    assert_eq!(attachments[0].declared_length, Some(5));
    assert!(body.get("_attachments").is_none(), "_attachments should be stripped");
}

#[test]
fn an_attachment_references_a_staged_archive_by_integrity() {
    let mut body = json!({
        "_attachments": {
            "foo-1.0.0.tgz": { "integrity": "sha512-AAAA", "length": 5 },
        },
    });
    let attachments = extract_attachments(&mut body).unwrap();
    assert_eq!(attachments[0].staged_integrity(), Some("sha512-AAAA"));
    assert_eq!(attachments[0].inline_data(), None);
    assert_eq!(attachments[0].declared_length, Some(5));
}

#[test]
fn inline_bytes_may_declare_their_integrity() {
    let mut body = json!({
        "_attachments": {
            "foo-1.0.0.tgz": { "data": "aGVsbG8=", "integrity": "sha512-AAAA" },
        },
    });
    let attachments = extract_attachments(&mut body).unwrap();
    assert_eq!(attachments[0].inline_data(), Some("aGVsbG8="));
    assert_eq!(attachments[0].staged_integrity(), None);
    assert_eq!(attachments[0].declared_integrity.as_deref(), Some("sha512-AAAA"));
}

#[test]
fn an_attachment_carries_its_bytes_or_names_a_staged_archive() {
    for attachment in [
        json!({ "data": 5, "integrity": "sha512-AAAA" }),
        json!({ "length": 5 }),
        json!({ "integrity": 5 }),
    ] {
        let mut body = json!({ "_attachments": { "foo-1.0.0.tgz": attachment } });
        assert!(extract_attachments(&mut body).is_err(), "{attachment}");
    }
}

#[test]
fn verify_and_write_reports_a_failed_read_as_a_server_error() {
    struct FailingRead;
    impl std::io::Read for FailingRead {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("connection reset"))
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("foo-1.0.0.tgz");
    let dist = json!({ "integrity": sri_sha512(b"hello") });

    let failed = verify_and_write("foo-1.0.0.tgz", FailingRead, None, Some(&dist), &dest);

    assert!(matches!(failed, Err(pnpr_error::RegistryError::Io(_))), "got: {failed:?}");
    assert!(!dest.exists());
}

#[test]
fn verify_and_write_checks_raw_bytes_against_the_dist() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("foo-1.0.0.tgz");
    let mut opts = ssri::IntegrityOpts::new().algorithm(ssri::Algorithm::Sha512);
    opts.input(b"hello");
    let dist = json!({ "integrity": opts.result().to_string() });
    let written =
        verify_and_write("foo-1.0.0.tgz", b"hello".as_slice(), Some(5), Some(&dist), &dest);
    assert_eq!(written.unwrap(), 5);
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");

    let refused = verify_and_write("foo-1.0.0.tgz", b"other".as_slice(), None, Some(&dist), &dest);
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("EINTEGRITY"),
    );
    assert!(!dest.exists(), "a refused archive leaves nothing behind");
}

#[test]
fn handles_missing_attachments() {
    let mut body = json!({ "name": "foo" });
    let attachments = extract_attachments(&mut body).unwrap();
    assert!(attachments.is_empty());
}

#[test]
fn merge_handles_first_publish() {
    let now = "2025-01-02T03:04:05.678Z";
    let incoming = json!({
        "name": "foo",
        "versions": { "1.0.0": { "version": "1.0.0" } },
        "dist-tags": { "latest": "1.0.0" }
    });
    let merged = merge_manifest(None, &incoming, None, now);
    assert_eq!(merged["name"], "foo");
    assert_eq!(merged["versions"]["1.0.0"]["version"], "1.0.0");
    assert_eq!(merged["dist-tags"]["latest"], "1.0.0");
    assert_eq!(merged["time"]["modified"], now);
    assert_eq!(merged["time"]["1.0.0"], now);
}

#[test]
fn merge_preserves_existing_versions() {
    let now = "2025-01-02T03:04:05.678Z";
    let existing = json!({
        "name": "foo",
        "versions": {
            "1.0.0": { "version": "1.0.0", "dependencies": {} }
        },
        "dist-tags": { "latest": "1.0.0" },
        "time": { "1.0.0": "2024-01-01T00:00:00.000Z" }
    });
    let incoming = json!({
        "name": "foo",
        "versions": {
            "1.1.0": { "version": "1.1.0" }
        },
        "dist-tags": { "latest": "1.1.0" }
    });
    let merged = merge_manifest(Some(&existing), &incoming, Some(&existing), now);
    let versions = merged["versions"].as_object().unwrap();
    assert!(versions.contains_key("1.0.0"));
    assert!(versions.contains_key("1.1.0"));
    assert_eq!(merged["dist-tags"]["latest"], "1.1.0");
    assert_eq!(merged["time"]["1.0.0"], "2024-01-01T00:00:00.000Z"); // preserved
    assert_eq!(merged["time"]["1.1.0"], now); // synthesized
    assert_eq!(merged["time"]["modified"], now); // bumped
}

#[test]
fn merge_ignores_publisher_supplied_time() {
    let now = "2025-01-02T03:04:05.678Z";
    let existing = json!({
        "name": "foo",
        "versions": {
            "1.0.0": { "version": "1.0.0" }
        },
        "time": {
            "created": "2024-01-01T00:00:00.000Z",
            "1.0.0": "2024-01-01T00:00:00.000Z"
        }
    });
    let backdated = "2000-01-01T00:00:00.000Z";
    let incoming = json!({
        "name": "foo",
        "versions": {
            "1.1.0": { "version": "1.1.0" }
        },
        "time": {
            "created": backdated,
            "modified": backdated,
            "1.0.0": backdated,
            "1.1.0": backdated,
            "9.9.9": backdated
        }
    });
    let merged = merge_manifest(Some(&existing), &incoming, Some(&existing), now);
    assert_eq!(
        merged["time"],
        json!({
            "created": "2024-01-01T00:00:00.000Z",
            "1.0.0": "2024-01-01T00:00:00.000Z",
            "modified": now,
            "1.1.0": now
        }),
    );

    let first = merge_manifest(None, &incoming, None, now);
    assert_eq!(first["time"], json!({ "modified": now, "created": now, "1.1.0": now }));
}

#[test]
fn merge_stamps_a_first_publish_over_a_stored_entry() {
    let now = "2025-01-02T03:04:05.678Z";
    let existing = json!({
        "name": "foo",
        "versions": {
            "1.0.0": { "version": "1.0.0" }
        },
        "time": {
            "created": "2024-01-01T00:00:00.000Z",
            "1.0.0": "2024-01-01T00:00:00.000Z",
            "1.1.0": "2000-01-01T00:00:00.000Z"
        }
    });
    let incoming = json!({
        "name": "foo",
        "versions": {
            "1.1.0": { "version": "1.1.0" }
        }
    });
    let merged = merge_manifest(Some(&existing), &incoming, Some(&existing), now);
    assert_eq!(merged["time"]["1.1.0"], now);
    assert_eq!(merged["time"]["1.0.0"], "2024-01-01T00:00:00.000Z");
    assert_eq!(merged["time"]["created"], "2024-01-01T00:00:00.000Z");
}

#[test]
fn merge_keeps_a_hosted_version_immutable_except_deprecated() {
    let hosted = json!({
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dependencies": { "lodash": "^4.0.0" },
                "dist": { "integrity": "sha512-HOSTED" }
            }
        }
    });
    // A metadata re-PUT tries to change deps + integrity and add `deprecated`.
    let incoming = json!({
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "deprecated": "use 2.0.0",
                "dependencies": { "left-pad": "1.0.0" },
                "dist": { "integrity": "sha512-EVIL" }
            }
        }
    });
    let merged = merge_manifest(Some(&hosted), &incoming, Some(&hosted), "t");
    assert_eq!(merged["versions"]["1.0.0"]["dist"]["integrity"], "sha512-HOSTED");
    assert_eq!(merged["versions"]["1.0.0"]["dependencies"], json!({ "lodash": "^4.0.0" }));
    assert_eq!(merged["versions"]["1.0.0"]["deprecated"], "use 2.0.0");
}

#[test]
fn merge_takes_incoming_for_an_upstream_only_version() {
    // The seed is the upstream packument (the package isn't hosted), so its
    // versions are NOT immutable: a first local publish of an upstream version
    // must take the incoming manifest so the packument matches the uploaded
    // tarball, rather than keeping the upstream `dist`.
    let upstream = json!({ "versions": { "1.0.0": { "version": "1.0.0", "dist": { "integrity": "sha512-UPSTREAM" } } } });
    let incoming = json!({ "versions": { "1.0.0": { "version": "1.0.0", "dist": { "integrity": "sha512-LOCAL" } } } });
    let merged = merge_manifest(Some(&upstream), &incoming, None, "t");
    assert_eq!(merged["versions"]["1.0.0"]["dist"]["integrity"], "sha512-LOCAL");
}

#[test]
fn merge_hoists_readme_from_the_latest_version_to_the_top_level() {
    // Publish clients send the readme only inside the version manifest; the
    // packument's top-level `readme` is what full-packument consumers render.
    let incoming = json!({
        "name": "foo",
        "versions": {
            "1.0.0": { "version": "1.0.0", "readme": "# Foo", "readmeFilename": "README.md" }
        },
        "dist-tags": { "latest": "1.0.0" }
    });
    let merged = merge_manifest(None, &incoming, None, "now");
    assert_eq!(merged["readme"], "# Foo");
    assert_eq!(merged["readmeFilename"], "README.md");
}

#[test]
fn merge_keeps_the_top_level_readme_when_the_latest_version_has_none() {
    // A metadata-only re-publish of a version without a readme must not blank
    // the packument's existing top-level readme.
    let existing = json!({
        "name": "foo",
        "readme": "# Foo",
        "versions": { "1.0.0": { "version": "1.0.0" } },
        "dist-tags": { "latest": "1.0.0" }
    });
    let incoming = json!({
        "name": "foo",
        "versions": { "1.0.0": { "version": "1.0.0" } },
        "dist-tags": { "latest": "1.0.0" }
    });
    let merged = merge_manifest(Some(&existing), &incoming, Some(&existing), "now");
    assert_eq!(merged["readme"], "# Foo");
}

#[test]
fn merge_does_not_hoist_a_null_readme_over_an_existing_top_level_one() {
    // Attacker-controlled metadata could set `"readme": null` on the version;
    // hoisting it would blank the packument's existing top-level readme.
    let existing = json!({
        "name": "foo",
        "readme": "# Foo",
        "readmeFilename": "README.md",
        "versions": { "1.0.0": { "version": "1.0.0" } },
        "dist-tags": { "latest": "1.0.0" }
    });
    let incoming = json!({
        "name": "foo",
        "versions": { "1.1.0": { "version": "1.1.0", "readme": null, "readmeFilename": null } },
        "dist-tags": { "latest": "1.1.0" }
    });
    let merged = merge_manifest(Some(&existing), &incoming, Some(&existing), "now");
    assert_eq!(merged["readme"], "# Foo");
    assert_eq!(merged["readmeFilename"], "README.md");
}

#[test]
fn now_iso_has_expected_shape() {
    let now = now_iso();
    let bytes = now.as_bytes();
    assert_eq!(bytes.len(), 24);
    assert_eq!(bytes[4], b'-');
    assert_eq!(bytes[7], b'-');
    assert_eq!(bytes[10], b'T');
    assert_eq!(bytes[13], b':');
    assert_eq!(bytes[16], b':');
    assert_eq!(bytes[19], b'.');
    assert_eq!(bytes[23], b'Z');
}

#[test]
fn merge_drops_attachments_if_present() {
    let incoming = json!({
        "name": "foo",
        "_attachments": { "f.tgz": { "data": "..." } }
    });
    let merged: Value = merge_manifest(None, &incoming, None, "now");
    assert!(merged.get("_attachments").is_none());
}

#[test]
fn merge_manifest_stamps_format_version() {
    let incoming = json!({
        "name": "pkg",
        "versions": {
            "1.0.0": { "version": "1.0.0" }
        }
    });
    let merged = merge_manifest(None, &incoming, None, "2026-01-01T00:00:00.000Z");
    assert_eq!(merged["formatVersion"], super::PACKUMENT_FORMAT_VERSION);
}
