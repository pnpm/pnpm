use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

use pnpr_fixtures::MockConfigPresets;

use pnpm_resolving_resolver_base::{
    PackageVersionGuard,
    PackageVersionGuardDecision,
};

use super::{
    OsvIndex,
    cvss_v4::cvss_v4_score,
    severity::{
        OsvSeverity,
        SeverityLevel,
        cvss_v2_score,
        cvss_v3_score,
    },
};

#[test]
fn loads_directory_and_matches_semver_ranges() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-test.json"),
        r#"{
          "id": "GHSA-test",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "acme" },
            "ranges": [{
              "type": "SEMVER",
              "events": [
                { "introduced": "1.0.0" },
                { "fixed": "1.2.0" }
              ]
            }]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert!(!index.is_vulnerable("acme", "0.9.0"));
    assert!(index.is_vulnerable("acme", "1.1.0"));
    assert!(!index.is_vulnerable("acme", "1.2.0"));
    assert_eq!(index.vulnerability_ids("acme", "0.9.0"), Vec::<String>::new());
    assert_eq!(index.vulnerability_ids("acme", "1.1.0"), vec!["GHSA-test"]);
    assert_eq!(index.vulnerability_ids("acme", "1.2.0"), Vec::<String>::new());
}

#[test]
fn fixed_versions_lists_each_range_fix_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    for (id, introduced, fixed) in [
        ("GHSA-one", "1.0.0", "1.2.0"),
        ("GHSA-two", "2.0.0", "2.0.1"),
        ("GHSA-dup", "1.1.0", "1.2.0"),
    ] {
        fs::write(
            dir.path().join(format!("{id}.json")),
            format!(
                r#"{{
                  "id": "{id}",
                  "affected": [{{
                    "package": {{ "ecosystem": "npm", "name": "acme" }},
                    "ranges": [{{
                      "type": "SEMVER",
                      "events": [{{ "introduced": "{introduced}" }}, {{ "fixed": "{fixed}" }}]
                    }}]
                  }}]
                }}"#,
            ),
        )
        .expect("write record");
    }

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    let mut fixed = index.fixed_versions("acme");
    fixed.sort();
    assert_eq!(fixed, ["1.2.0", "2.0.1"]);
    assert!(index.fixed_versions("other").is_empty());
}

#[test]
fn explicit_versions_match_even_without_semver() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-exact.json"),
        r#"{
          "id": "GHSA-exact",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "odd" },
            "versions": ["2026.06.18-custom"]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("odd", "2026.06.18-custom"), vec!["GHSA-exact"]);
}

#[test]
fn explicit_range_matches_without_osv_ranges() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-explicit.json"),
        r#"{
          "id": "GHSA-explicit",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "explicit-pkg" },
            "database_specific": {
              "last_known_affected_version_range": "<= 3.0.0"
            }
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("explicit-pkg", "2.0.0"), vec!["GHSA-explicit"]);
    assert_eq!(index.vulnerability_ids("explicit-pkg", "3.0.0"), vec!["GHSA-explicit"]);
    assert!(index.vulnerability_ids("explicit-pkg", "3.0.1").is_empty());
    assert_eq!(index.vulnerability_ids("explicit-pkg", "3.0.0-rc.1"), vec!["GHSA-explicit"]);
    assert_eq!(index.vulnerability_ids("explicit-pkg", "1.0.0-beta.2"), vec!["GHSA-explicit"]);
    assert!(index.vulnerability_ids("explicit-pkg", "3.0.1-beta.1").is_empty());
    let advisories = index.advisories_for_version("explicit-pkg", "2.0.0");
    assert_eq!(advisories.len(), 1);
    assert_eq!(advisories[0].vulnerable_versions, "<= 3.0.0");
}

#[test]
fn explicit_range_matches_beside_custom_versions() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-explicit-custom.json"),
        r#"{
          "id": "GHSA-explicit-custom",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "explicit-custom-pkg" },
            "database_specific": {
              "last_known_affected_version_range": "<= 3.0.0"
            },
            "versions": ["3.0.0-custom"]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(
        index.vulnerability_ids("explicit-custom-pkg", "2.0.0"),
        vec!["GHSA-explicit-custom"],
    );
    assert!(index.vulnerability_ids("explicit-custom-pkg", "4.0.0").is_empty());
}

#[test]
fn explicit_range_alternative_with_contradictory_comparators_matches_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-contradictory.json"),
        r#"{
          "id": "GHSA-contradictory",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "contradictory-pkg" },
            "database_specific": {
              "last_known_affected_version_range": ">=1.0.0 <1.0.0 || >=5.0.0 <6.0.0"
            }
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert!(index.vulnerability_ids("contradictory-pkg", "0.5.0").is_empty());
    assert!(index.vulnerability_ids("contradictory-pkg", "2.0.0").is_empty());
    assert_eq!(index.vulnerability_ids("contradictory-pkg", "5.1.0"), vec!["GHSA-contradictory"]);
}

#[test]
fn package_name_lookup_is_case_insensitive() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-case.json"),
        r#"{
          "id": "GHSA-case",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "JSONStream" },
            "versions": ["1.0.0"]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("jsonstream", "1.0.0"), vec!["GHSA-case"]);
    assert_eq!(index.vulnerability_ids("JSONStream", "1.0.0"), vec!["GHSA-case"]);
}

#[test]
fn duplicate_affected_blocks_yield_one_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    // One record listing the same package twice, the id must appear once.
    fs::write(
        dir.path().join("GHSA-dup.json"),
        r#"{
          "id": "GHSA-dup",
          "affected": [
            { "package": { "ecosystem": "npm", "name": "dup" }, "versions": ["1.0.0"] },
            { "package": { "ecosystem": "npm", "name": "dup" },
              "ranges": [{ "type": "SEMVER", "events": [{ "introduced": "1.0.0" }] }] }
          ]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("dup", "1.0.0"), vec!["GHSA-dup"]);
}

#[test]
fn introduced_zero_covers_prerelease_versions() {
    let dir = tempfile::tempdir().expect("tempdir");
    // `introduced: "0"` means "all versions"; a prerelease below 0.0.0 must
    // still be covered.
    fs::write(
        dir.path().join("GHSA-zero.json"),
        r#"{
          "id": "GHSA-zero",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "zero" },
            "ranges": [{ "type": "SEMVER", "events": [{ "introduced": "0" }, { "fixed": "2.0.0" }] }]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("zero", "0.0.0-alpha.1"), vec!["GHSA-zero"]);
    assert_eq!(index.vulnerability_ids("zero", "1.0.0"), vec!["GHSA-zero"]);
    assert_eq!(index.vulnerability_ids("zero", "2.0.0"), Vec::<String>::new());
}

#[test]
fn out_of_order_range_events_are_normalized() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Events are deliberately reversed (fixed before introduced). Without
    // sorting, a version above the fix would be walked as still-affected.
    fs::write(
        dir.path().join("GHSA-order.json"),
        r#"{
          "id": "GHSA-order",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "ord" },
            "ranges": [{
              "type": "SEMVER",
              "events": [ { "fixed": "1.2.0" }, { "introduced": "1.0.0" } ]
            }]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("ord", "0.9.0"), Vec::<String>::new());
    assert_eq!(index.vulnerability_ids("ord", "1.1.0"), vec!["GHSA-order"]);
    // Above the fix: must be safe; this is the case that fails without sorting.
    assert_eq!(index.vulnerability_ids("ord", "1.3.0"), Vec::<String>::new());
}

#[test]
fn range_with_an_unparsable_bound_is_not_enforced() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-partial.json"),
        r#"{
          "id": "GHSA-partial",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "partial" },
            "ranges": [
              {
                "type": "SEMVER",
                "events": [ { "introduced": "1.0.0" }, { "fixed": "not-a-version" } ]
              },
              {
                "type": "SEMVER",
                "events": [ { "introduced": "2.0.0" }, { "last_affected": "bad" } ]
              },
              {
                "type": "SEMVER",
                "events": [ { "introduced": "4.0.0" }, { "fixed": "4.1.0" } ]
              }
            ]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    for version in ["1.0.0", "2.5.0", "4.1.0", "5.0.0"] {
        assert!(!index.is_vulnerable("partial", version), "{version}");
    }
    assert!(index.is_vulnerable("partial", "4.0.0"));
    assert_eq!(index.fixed_versions("partial"), ["4.1.0"]);
}

#[test]
fn withdrawn_handling_respects_null_vs_timestamp() {
    let dir = tempfile::tempdir().expect("tempdir");
    // `withdrawn: null` is not a withdrawal, the advisory stays active.
    fs::write(
        dir.path().join("GHSA-active.json"),
        r#"{ "id": "GHSA-active", "withdrawn": null,
            "affected": [{ "package": { "ecosystem": "npm", "name": "pkg" }, "versions": ["1.0.0"] }] }"#,
    )
    .expect("write active record");
    // A real withdrawal timestamp drops the advisory.
    fs::write(
        dir.path().join("GHSA-gone.json"),
        r#"{ "id": "GHSA-gone", "withdrawn": "2024-01-01T00:00:00Z",
            "affected": [{ "package": { "ecosystem": "npm", "name": "pkg" }, "versions": ["1.0.0"] }] }"#,
    )
    .expect("write withdrawn record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    assert_eq!(index.vulnerability_ids("pkg", "1.0.0"), vec!["GHSA-active"]);
}

#[test]
fn loads_zip_archive_and_fingerprints_it() {
    use std::io::Write;

    let dir = tempfile::tempdir().expect("tempdir");
    let zip_path = dir.path().join("all.zip");
    let mut writer = zip::ZipWriter::new(fs::File::create(&zip_path).expect("create zip"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("GHSA-zip.json", options).expect("start file");
    writer
        .write_all(
            br#"{"id":"GHSA-zip","affected":[{"package":{"ecosystem":"npm","name":"zipped"},"versions":["1.0.0"]}]}"#,
        )
        .expect("write entry");
    writer.finish().expect("finish zip");

    let index = OsvIndex::load_from_path(&zip_path).expect("load zip index");
    assert_eq!(index.vulnerability_ids("zipped", "1.0.0"), vec!["GHSA-zip"]);
    assert!(index.can_trust_policy(&index.policy()));
    assert!(!index.can_trust_policy(&serde_json::Map::new()));
}

/// The fingerprint sorts per-record digests, so the same records in a
/// different archive order produce the same fingerprint and a cached verdict
/// stays trusted. A record's digest covers its *name* as well as its bytes,
/// so this holds for reordering only, moving a record to a different entry
/// name is a different database.
#[test]
fn fingerprint_ignores_the_order_records_appear_in() {
    fn zip_with(dir: &Path, file: &str, entries: [(&str, &str); 2]) -> PathBuf {
        use std::io::Write;

        let zip_path = dir.join(file);
        let mut writer = zip::ZipWriter::new(fs::File::create(&zip_path).expect("create zip"));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in entries {
            writer.start_file(name, options).expect("start file");
            writer.write_all(body.as_bytes()).expect("write entry");
        }
        writer.finish().expect("finish zip");
        zip_path
    }

    let record_a = r#"{"id":"GHSA-a","affected":[{"package":{"ecosystem":"npm","name":"a"},"versions":["1.0.0"]}]}"#;
    let record_b = r#"{"id":"GHSA-b","affected":[{"package":{"ecosystem":"npm","name":"b"},"versions":["1.0.0"]}]}"#;
    let entry_a = ("GHSA-a.json", record_a);
    let entry_b = ("GHSA-b.json", record_b);

    let dir = tempfile::tempdir().expect("tempdir");
    let forward = zip_with(dir.path(), "forward.zip", [entry_a, entry_b]);
    let reversed = zip_with(dir.path(), "reversed.zip", [entry_b, entry_a]);

    let forward = OsvIndex::load_from_path(&forward).expect("load forward");
    let reversed = OsvIndex::load_from_path(&reversed).expect("load reversed");
    assert!(forward.can_trust_policy(&reversed.policy()));

    // Renaming an entry changes what the database *is*, so the fingerprint
    // must move with it and invalidate the cached verdict.
    let renamed = zip_with(dir.path(), "renamed.zip", [("GHSA-c.json", record_a), entry_b]);
    let renamed = OsvIndex::load_from_path(&renamed).expect("load renamed");
    assert!(!forward.can_trust_policy(&renamed.policy()));
}

#[cfg(unix)]
#[test]
fn non_regular_file_path_is_rejected() {
    // A socket is neither a directory nor a regular file; loading it as a
    // zip would risk blocking on the read, so it must fail fast instead.
    let dir = tempfile::tempdir().expect("tempdir");
    let socket_path = dir.path().join("osv.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket_path).expect("bind socket");

    let err = OsvIndex::load_from_path(&socket_path).expect_err("a socket path must be rejected");
    assert!(format!("{err}").contains("neither a directory nor a regular file"), "{err}");
}

#[tokio::test]
async fn package_version_guard_rejects_vulnerable_versions() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("GHSA-guard.json"),
        r#"{
          "id": "GHSA-guard",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "guarded" },
            "versions": ["1.0.0"]
          }]
        }"#,
    )
    .expect("write record");

    let index = Arc::new(OsvIndex::load_from_path(dir.path()).expect("load index"));

    assert_eq!(index.check("guarded", "1.1.0").await.unwrap(), PackageVersionGuardDecision::Allow);
    match index.check("guarded", "1.0.0").await.unwrap() {
        PackageVersionGuardDecision::Reject { reason } => {
            assert!(reason.contains("GHSA-guard"));
        }
        PackageVersionGuardDecision::Allow => panic!("expected rejection, got allow"),
    }
}

#[test]
fn enabled_database_without_npm_advisories_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    // Only a non-npm advisory, so the npm index ends up empty.
    fs::write(
        dir.path().join("GHSA-pypi.json"),
        r#"{
          "id": "GHSA-pypi",
          "affected": [{
            "package": { "ecosystem": "PyPI", "name": "x" },
            "versions": ["1.0.0"]
          }]
        }"#,
    )
    .expect("write record");

    let listen = "127.0.0.1:4873".parse().expect("listen addr");
    let mut config = pnpr_config::Config::proxy(listen, dir.path().to_path_buf());
    config.osv.enabled = true;
    config.osv.path = Some(dir.path().to_path_buf());

    let err = super::load_osv_index(&config).expect_err("an empty npm index must be rejected");
    assert!(format!("{err}").contains("no npm advisories"));
}

#[test]
fn advisory_ids_are_capped_in_messages() {
    let few: Vec<String> = (0..3)
        .map(|i| format!("GHSA-{i}"))
        .collect();
    assert_eq!(super::format_advisory_ids(&few), "GHSA-0, GHSA-1, GHSA-2");

    let many: Vec<String> = (0..25)
        .map(|i| format!("GHSA-{i}"))
        .collect();
    let formatted = super::format_advisory_ids(&many);
    assert!(formatted.ends_with("and 5 more"), "{formatted}");
    assert_eq!(formatted.matches("GHSA-").count(), 20);
}

#[test]
fn oversized_advisory_id_is_truncated() {
    let dir = tempfile::tempdir().expect("tempdir");
    let big_id = format!("GHSA-{}", "x".repeat(5000));
    fs::write(
        dir.path().join("GHSA-big.json"),
        format!(
            r#"{{"id":"{big_id}","affected":[{{"package":{{"ecosystem":"npm","name":"big"}},"versions":["1.0.0"]}}]}}"#,
        ),
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");

    let ids = index.vulnerability_ids("big", "1.0.0");
    assert_eq!(ids.len(), 1);
    assert!(ids[0].len() < 300, "id not truncated: {} bytes", ids[0].len());
    assert!(ids[0].ends_with('…'), "truncated id should end with ellipsis");
}

#[test]
fn default_path_loads_from_storage_hidden_osv_directory() {
    use std::io::Write;

    let dir = tempfile::tempdir().expect("tempdir");
    let storage = dir.path().join("storage");
    let cache = dir.path().join("cache");
    let default_zip = storage.join(".osv/npm/all.zip");
    fs::create_dir_all(default_zip.parent().expect("parent")).expect("mkdir .osv/npm");
    let mut writer = zip::ZipWriter::new(fs::File::create(&default_zip).expect("create zip"));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("GHSA-default.json", options).expect("start file");
    writer
        .write_all(
            br#"{"id":"GHSA-default","affected":[{"package":{"ecosystem":"npm","name":"default-pkg"},"versions":["1.0.0"]}]}"#,
        )
        .expect("write entry");
    writer.finish().expect("finish zip");

    let listen = "127.0.0.1:4873".parse().expect("listen addr");
    let mut config = pnpr_config::Config::proxy(listen, storage);
    config.storage.cache_dir = cache.clone();
    config.osv.enabled = true;
    config.osv.path = None;

    let index =
        super::load_osv_index(&config).expect("load default osv index").expect("osv enabled");
    assert_eq!(index.vulnerability_ids("default-pkg", "1.0.0"), vec!["GHSA-default"]);
    assert!(!cache.join("osv").exists(), "default OSV path must not live inside cache_dir");
}

#[test]
fn cvss_v3_scores_match_first_specification_vectors() {
    let cases = [
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:C/C:H/I:H/A:H", Some(10.0)),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", Some(9.8)),
        ("CVSS:3.1/AV:N/AC:L/PR:L/UI:N/S:C/C:H/I:H/A:H", Some(9.9)),
        ("CVSS:3.1/AV:N/AC:L/PR:H/UI:N/S:C/C:H/I:H/A:N", Some(8.7)),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N", Some(7.5)),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:R/S:C/C:L/I:L/A:N", Some(6.1)),
        ("CVSS:3.0/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N", Some(1.8)),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:N/I:N/A:N", Some(0.0)),
        ("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N/E:P/RL:O/RC:C", Some(7.5)),
        ("CVSS:3.1/AV:Z/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H", None),
        ("CVSS:3.1/AV:N/AC:L", None),
    ];
    for (vector, expected) in cases {
        let actual = cvss_v3_score(vector);
        assert_eq!(actual, expected, "vector: {vector}");
    }
}

#[test]
fn cvss_v4_scores_match_first_specification_vectors() {
    let cases = [
        ("CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:H/SI:H/SA:H", Some(10.0)),
        ("CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N", Some(9.3)),
        ("CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:U", Some(9.3)),
        ("CVSS:4.0/AV:N/AC:L/AT:P/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N", Some(9.2)),
        ("CVSS:4.0/AV:N/AC:L/AT:N/PR:L/UI:N/VC:H/VI:L/VA:N/SC:N/SI:N/SA:N", Some(7.1)),
        ("CVSS:4.0/AV:N/AC:H/AT:P/PR:L/UI:P/VC:H/VI:N/VA:N/SC:N/SI:N/SA:N", Some(5.9)),
        ("CVSS:4.0/AV:L/AC:H/AT:P/PR:H/UI:A/VC:L/VI:N/VA:N/SC:N/SI:N/SA:N", Some(1.0)),
        ("CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:N/VI:N/VA:N/SC:N/SI:N/SA:N", Some(0.0)),
        ("CVSS:4.0/AV:L/AC:L/AT:N/PR:H/UI:N/VC:L/VI:L/VA:N/SC:N/SI:N/SA:N", Some(4.6)),
        ("CVSS:4.0/AV:L/AC:L/AT:N/PR:H/UI:N/VC:L/VI:L/VA:N/SC:N/SI:N/SA:N/MSI:S", Some(4.6)),
        ("CVSS:4.0/AV:Z/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N", None),
        ("CVSS:4.0/AV:Z/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/MAV:N", None),
    ];
    for (vector, expected) in cases {
        let actual = cvss_v4_score(vector);
        assert_eq!(actual, expected, "vector: {vector}");
    }

    for vector in [
        "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N",
        "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N/E:U",
    ] {
        let entry = OsvSeverity { kind: "CVSS_V4".to_string(), score: vector.to_string() };
        assert_eq!(SeverityLevel::from_osv_severity(&entry), Some(SeverityLevel::Critical));
    }
}

#[test]
fn cvss_v2_and_osv_severity_mapping_cover_fallbacks() {
    let v2_high = cvss_v2_score("AV:N/AC:L/Au:N/C:P/I:P/A:P");
    assert_eq!(v2_high, Some(7.5));
    let v2_parens = cvss_v2_score("(AV:N/AC:L/Au:N/C:C/I:C/A:C)");
    assert_eq!(v2_parens, Some(10.0));

    let numeric_entry = OsvSeverity { kind: "CVSS_V3".to_string(), score: "9.1".to_string() };
    let numeric_level = SeverityLevel::from_osv_severity(&numeric_entry);
    assert_eq!(numeric_level, Some(SeverityLevel::Critical));

    let label_entry = OsvSeverity { kind: "Ubuntu".to_string(), score: "Medium".to_string() };
    let label_level = SeverityLevel::from_osv_severity(&label_entry);
    assert_eq!(label_level, Some(SeverityLevel::Moderate));
}

#[test]
fn rejects_record_exceeding_version_range_comparison_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let versions: Vec<String> = (0..1000)
        .map(|idx| format!("1.0.{idx}"))
        .collect();
    let ranges: Vec<serde_json::Value> = (0..600)
        .map(|idx| {
            serde_json::json!({
                "type": "SEMVER",
                "events": [
                    { "introduced": format!("2.{idx}.0") },
                    { "fixed": format!("2.{idx}.1") }
                ]
            })
        })
        .collect();
    let record = serde_json::json!({
        "id": "GHSA-quadratic",
        "affected": [{
            "package": { "ecosystem": "npm", "name": "quad-pkg" },
            "ranges": ranges,
            "versions": versions
        }]
    });
    fs::write(dir.path().join("GHSA-quadratic.json"), record.to_string()).expect("write record");

    let err = OsvIndex::load_from_path(dir.path()).expect_err("must reject quadratic work");
    let message = format!("{err}");
    assert!(message.contains("version-range comparison limit"), "{message}");
}

#[test]
fn rejects_single_explicit_range_with_excessive_union_alternatives() {
    let dir = tempfile::tempdir().expect("tempdir");
    let versions: Vec<String> = (0..1000)
        .map(|idx| format!("1.0.{idx}"))
        .collect();
    let explicit_range = (0..600)
        .map(|idx| format!("2.{idx}.0"))
        .collect::<Vec<_>>()
        .join(" || ");
    let record = serde_json::json!({
        "id": "GHSA-union-budget",
        "affected": [{
            "package": { "ecosystem": "npm", "name": "union-pkg" },
            "database_specific": {
                "last_known_affected_version_range": explicit_range
            },
            "versions": versions
        }]
    });
    fs::write(dir.path().join("GHSA-union-budget.json"), record.to_string()).expect("write record");

    let err = OsvIndex::load_from_path(dir.path()).expect_err("must reject excessive alternatives");
    let message = format!("{err}");
    assert!(message.contains("version-range comparison limit"), "{message}");
}

#[test]
fn ignores_non_string_severity_values_in_specific_objects() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("OSV-non-string-sev.json"),
        r#"{
          "id": "OSV-non-string-sev",
          "database_specific": { "severity": { "level": 8 } },
          "affected": [{
            "package": { "ecosystem": "npm", "name": "numeric-sev-pkg" },
            "database_specific": { "severity": ["HIGH"] },
            "ecosystem_specific": { "severity": 8 },
            "versions": ["1.0.0"]
          }]
        }"#,
    )
    .expect("write record");

    let index = OsvIndex::load_from_path(dir.path()).expect("load index");
    assert!(index.is_vulnerable("numeric-sev-pkg", "1.0.0"));
}
