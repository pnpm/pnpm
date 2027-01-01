use super::{
    advisories::filter_ignored_advisories,
    fix::{
        PackumentPublishInfo,
        PublishInfoLookup,
        VulnerabilityGuard,
        filter_advisories_for_fix,
        overrides::create_overrides,
    },
    paths::{
        AuditPathIndex,
        PathInfo,
    },
    render::{
        render_json_report,
        render_text_report,
    },
    report::{
        AdvisoryId,
        AuditAdvisory,
        AuditFinding,
        AuditMetadata,
        AuditReport,
        AuditVulnerabilityCounts,
        Cwe,
        RawBulkAdvisory,
        bulk_response_to_audit_report,
        normalize_ghsa_id,
        sanitize_control_chars,
    },
    request::{
        Include,
        lockfile_to_audit_request,
    },
    severity::AdvisorySeverity,
    version_ranges::{
        infer_patched_versions,
        satisfies_safe,
    },
};
use pnpm_config::{
    AuditLevel as ConfigAuditLevel,
    Config,
};
use pnpm_lockfile::{
    EnvLockfile,
    Lockfile,
    PeerEdgeOptions,
    SnapshotDepRef,
    SnapshotEntry,
    SpecifierAndResolution,
};
use pnpm_network::redact_url_credentials;
use pnpm_registry::RangeSpecStyle;
use pnpm_resolving_resolver_base::{
    GuardExhaustionPolicy,
    PackageVersionGuard,
    PackageVersionGuardDecision,
};
use pnpm_time::ReleaseCutoff;
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

fn parse_lockfile(yaml: &str) -> Lockfile {
    serde_saphyr::from_str(yaml).expect("parse lockfile fixture")
}

fn fixture_lockfile() -> Lockfile {
    parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      prod:
        specifier: '1.0.0'
        version: '1.0.0'
    devDependencies:
      dev-only:
        specifier: '1.0.0'
        version: '1.0.0'
    optionalDependencies:
      optional-only:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  prod@1.0.0:
    dependencies:
      transitive: '2.0.0'
    optionalDependencies:
      transitive-optional: '3.0.0'

  dev-only@1.0.0: {}

  optional-only@1.0.0: {}

  transitive@2.0.0: {}

  transitive-optional@3.0.0: {}
",
    )
}

fn fixture_env_lockfile() -> EnvLockfile {
    let mut env = EnvLockfile::create();
    env.root_importer_mut().config_dependencies
        .insert(
            "config-dep".to_string(),
            SpecifierAndResolution { specifier: "1.0.0".to_string(), version: "1.0.0".to_string() },
        );
    env.snapshots.insert("config-dep@1.0.0".parse().unwrap(), SnapshotEntry::default());
    env
}

fn all_dependencies() -> Include {
    Include {
        dependencies: true,
        dev_dependencies: true,
        optional_dependencies: true,
        peer_edges: PeerEdgeOptions::default(),
    }
}

fn prod_without_optional() -> Include {
    Include {
        dependencies: true,
        dev_dependencies: false,
        optional_dependencies: false,
        peer_edges: PeerEdgeOptions::default(),
    }
}

fn empty_lockfile() -> Lockfile {
    parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .: {}
",
    )
}

fn vulnerable_names(names: &[&str]) -> HashSet<String> {
    names
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

fn path_info<'a>(index: &'a AuditPathIndex, name: &str, version: &str) -> &'a PathInfo {
    index
        .get(name)
        .and_then(|by_version| by_version.get(version))
        .expect("path info")
}

fn snapshot(deps: &[(&str, &str)], optional_deps: &[(&str, &str)]) -> SnapshotEntry {
    SnapshotEntry {
        dependencies: (!deps.is_empty()).then(|| {
            deps.iter()
                .map(|(name, version)| {
                    ((*name).parse().unwrap(), (*version).parse::<SnapshotDepRef>().unwrap())
                })
                .collect()
        }),
        optional_dependencies: (!optional_deps.is_empty()).then(|| {
            optional_deps
                .iter()
                .map(|(name, version)| {
                    ((*name).parse().unwrap(), (*version).parse::<SnapshotDepRef>().unwrap())
                })
                .collect()
        }),
        ..SnapshotEntry::default()
    }
}

#[test]
fn bulk_response_to_audit_report_keeps_only_installed_vulnerable_versions() {
    let lockfile = fixture_lockfile();
    let env_lockfile = fixture_env_lockfile();
    let audit_request =
        lockfile_to_audit_request(&lockfile, Some(&env_lockfile), all_dependencies());
    let mut bulk = BTreeMap::new();
    bulk.insert(
        "transitive".to_string(),
        vec![
            RawBulkAdvisory {
                id: Some(serde_json::json!(101)),
                url: Some("https://github.com/advisories/GHSA-AbCd-1111-2222".to_string()),
                title: Some("transitive issue".to_string()),
                severity: Some("high".to_string()),
                vulnerable_versions: "<3.0.0".to_string(),
                cwe: Some(Cwe::Many(vec!["CWE-1".to_string(), "CWE-2".to_string()])),
                cvss: None,
            },
            RawBulkAdvisory {
                id: Some(serde_json::json!(102)),
                url: None,
                title: Some("not installed".to_string()),
                severity: Some("critical".to_string()),
                vulnerable_versions: "<2.0.0".to_string(),
                cwe: None,
                cvss: None,
            },
        ],
    );

    let report = bulk_response_to_audit_report(
        bulk,
        &audit_request,
        &lockfile,
        Some(&env_lockfile),
        all_dependencies(),
    );

    assert_eq!(report.advisories.len(), 1);
    let advisory = &report.advisories["101"];
    assert_eq!(advisory.github_advisory_id, "GHSA-abcd-1111-2222");
    assert_eq!(advisory.patched_versions.as_deref(), Some(">=3.0.0"));
    assert_eq!(advisory.cwe, "CWE-1, CWE-2");
    assert_eq!(advisory.findings.len(), 1);
    assert_eq!(advisory.findings[0].version, "2.0.0");
    assert_eq!(advisory.findings[0].paths, vec![".>prod>transitive"]);
    assert!(!advisory.findings[0].dev);
    assert!(!advisory.findings[0].optional);
    assert_eq!(report.metadata.vulnerabilities.high, 1);
    assert_eq!(report.metadata.vulnerabilities.critical, 0);
}

#[test]
fn bulk_response_to_audit_report_computes_findings_and_counts_from_bare_bulk_response() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      foo:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  foo@1.0.0:
    dependencies:
      bar: '1.0.0'

  bar@1.0.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk = BTreeMap::from([(
        "bar".to_string(),
        vec![RawBulkAdvisory {
            id: Some(serde_json::json!(42)),
            url: Some("https://github.com/advisories/GHSA-xxxx-yyyy-zzzz".to_string()),
            title: Some("bar is bad".to_string()),
            severity: Some("high".to_string()),
            vulnerable_versions: "<2.0.0".to_string(),
            cwe: None,
            cvss: None,
        }],
    )]);

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    let advisory = &report.advisories["42"];
    assert_eq!(advisory.module_name, "bar");
    assert_eq!(advisory.github_advisory_id, "GHSA-xxxx-yyyy-zzzz");
    assert_eq!(advisory.patched_versions.as_deref(), Some(">=2.0.0"));
    assert_eq!(advisory.findings[0].version, "1.0.0");
    assert_eq!(advisory.findings[0].paths, vec![".>foo>bar"]);
    assert_eq!(report.metadata.vulnerabilities.high, 1);
    assert_eq!(report.metadata.total_dependencies, 2);
}

#[test]
fn render_json_report_keeps_registry_cvss_and_drops_malformed_cvss() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      foo:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  foo@1.0.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk: BTreeMap<String, Vec<RawBulkAdvisory>> = serde_json::from_value(serde_json::json!({
        "foo": [
            {
                "id": 1,
                "url": "https://github.com/advisories/GHSA-aaaa-bbbb-cccc",
                "title": "rated",
                "severity": "critical",
                "vulnerable_versions": "<2.0.0",
                "cvss": {
                    "score": 9.8,
                    "vectorString": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
                },
            },
            {
                "id": 2,
                "title": "malformed rating",
                "severity": "high",
                "vulnerable_versions": "<2.0.0",
                "cvss": { "score": "high" },
            },
            {
                "id": 4,
                "title": "empty rating",
                "severity": "high",
                "vulnerable_versions": "<2.0.0",
                "cvss": {},
            },
            {
                "id": 5,
                "title": "null score",
                "severity": "high",
                "vulnerable_versions": "<2.0.0",
                "cvss": { "score": null, "vectorString": null },
            },
            {
                "id": 6,
                "title": "positional rating",
                "severity": "high",
                "vulnerable_versions": "<2.0.0",
                "cvss": [9.8, null],
            },
            {
                "id": 7,
                "title": "zero score",
                "severity": "low",
                "vulnerable_versions": "<2.0.0",
                "cvss": { "score": 0, "vectorString": null },
            },
            {
                "id": 3,
                "title": "unrated",
                "severity": "low",
                "vulnerable_versions": "<2.0.0",
            },
        ],
    }))
    .unwrap();

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());
    let json: serde_json::Value =
        serde_json::from_str(&render_json_report(&report, ConfigAuditLevel::Info).unwrap())
            .unwrap();

    assert_eq!(
        json["advisories"]["1"]["cvss"],
        serde_json::json!({
            "score": 9.8,
            "vectorString": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H",
        }),
    );
    assert_eq!(json["advisories"]["2"]["title"], "malformed rating");
    assert!(json["advisories"]["2"].get("cvss").is_none());
    assert!(json["advisories"]["3"].get("cvss").is_none());
    assert_eq!(json["advisories"]["4"]["title"], "empty rating");
    assert!(json["advisories"]["4"].get("cvss").is_none());
    for id in ["5", "6"] {
        assert!(json["advisories"][id]["title"].is_string());
        assert!(json["advisories"][id].get("cvss").is_none());
    }
    assert_eq!(
        json["advisories"]["7"]["cvss"],
        serde_json::json!({ "score": 0.0, "vectorString": null }),
    );
}

#[test]
fn bulk_response_to_audit_report_handles_info_severity() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      info-pkg:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  info-pkg@1.0.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk = BTreeMap::from([(
        "info-pkg".to_string(),
        vec![RawBulkAdvisory {
            id: Some(serde_json::json!(100)),
            url: Some("https://github.com/advisories/GHSA-info-info-info".to_string()),
            title: Some("just some info".to_string()),
            severity: Some("info".to_string()),
            vulnerable_versions: "*".to_string(),
            cwe: None,
            cvss: None,
        }],
    )]);

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    assert_eq!(report.metadata.vulnerabilities.info, 1);
    assert_eq!(report.advisories["100"].severity, AdvisorySeverity::Info);
}

#[test]
fn bulk_response_to_audit_report_keeps_advisories_without_a_known_severity() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      foo:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  foo@1.0.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk = serde_json::from_value(serde_json::json!({
        "foo": [
            { "id": 1, "vulnerable_versions": "*" },
            { "id": 2, "vulnerable_versions": "*", "severity": null },
            { "id": 3, "vulnerable_versions": "*", "severity": "severe" },
            { "id": 4, "vulnerable_versions": "*", "severity": "HIGH" },
            { "id": 5, "vulnerable_versions": ">1.0.0", "severity": "severe" },
        ],
    }))
    .unwrap();

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    let severities = report.advisories
        .iter()
        .map(|(id, advisory)| (id.as_str(), advisory.severity))
        .collect::<Vec<_>>();
    assert_eq!(
        severities,
        [
            ("1", AdvisorySeverity::Unknown),
            ("2", AdvisorySeverity::Unknown),
            ("3", AdvisorySeverity::Unknown),
            ("4", AdvisorySeverity::High),
        ],
    );
    assert_eq!(report.metadata.vulnerabilities.unknown, 3);
    assert_eq!(report.metadata.vulnerabilities.high, 1);
    assert_eq!(
        filter_advisories_for_fix(&report, ConfigAuditLevel::Critical, &Config::default()).len(),
        3,
    );
}

#[test]
fn bulk_response_to_audit_report_keeps_string_advisory_ids() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      lodash:
        specifier: '4.17.20'
        version: '4.17.20'

snapshots:

  lodash@4.17.20: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk = BTreeMap::from([(
        "lodash".to_string(),
        vec![RawBulkAdvisory {
            id: Some(serde_json::json!("CUSTOM-ADVISORY-1")),
            url: Some("https://example.com/advisories/CUSTOM-ADVISORY-1".to_string()),
            title: Some("Test advisory".to_string()),
            severity: Some("high".to_string()),
            vulnerable_versions: "<4.17.21".to_string(),
            cwe: None,
            cvss: None,
        }],
    )]);

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    assert_eq!(report.metadata.vulnerabilities.high, 1);
    let advisory = &report.advisories["CUSTOM-ADVISORY-1"];
    assert_eq!(advisory.id, AdvisoryId::String("CUSTOM-ADVISORY-1".to_string()));
    assert_eq!(serde_json::to_value(advisory).unwrap()["id"], "CUSTOM-ADVISORY-1");
}

#[test]
fn bulk_response_to_audit_report_keeps_every_advisory_without_a_distinct_id() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      bar:
        specifier: '1.0.0'
        version: '1.0.0'
      foo:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  bar@1.0.0: {}

  foo@1.0.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let url = "https://github.com/advisories/GHSA-aaaa-bbbb-cccc";
    let bulk = serde_json::from_value(serde_json::json!({
        "bar": [
            { "id": "SHARED", "vulnerable_versions": "*" },
            { "id": "SHARED#2", "vulnerable_versions": "*" },
            { "url": url, "vulnerable_versions": "*" },
        ],
        "foo": [
            { "id": "SHARED", "vulnerable_versions": "*" },
            { "id": null, "url": url, "vulnerable_versions": "*" },
            { "id": "", "url": url, "vulnerable_versions": "<2.0.0" },
            { "id": -1, "vulnerable_versions": "<2.0.0" },
            { "id": {}, "vulnerable_versions": "<2.0.0" },
            { "id": 7, "vulnerable_versions": "*" },
            { "vulnerable_versions": ">1.0.0" },
        ],
    }))
    .unwrap();

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    let reported = report.advisories
        .iter()
        .map(|(id, advisory)| (id.as_str(), advisory.module_name.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        reported,
        [
            ("7", "foo"),
            ("GHSA-aaaa-bbbb-cccc", "bar"),
            ("GHSA-aaaa-bbbb-cccc#2", "foo"),
            ("GHSA-aaaa-bbbb-cccc#3", "foo"),
            ("SHARED", "bar"),
            ("SHARED#2", "bar"),
            ("SHARED#3", "foo"),
            ("foo@<2.0.0", "foo"),
            ("foo@<2.0.0#2", "foo"),
        ],
    );
    for (id, advisory) in &report.advisories {
        assert_eq!(id, &advisory.id.to_string());
    }
    assert_eq!(report.metadata.vulnerabilities.total(), report.advisories.len());
}

#[test]
fn render_json_filters_by_audit_level_after_ignores() {
    let mut report = AuditReport {
        advisories: BTreeMap::from([
            (
                "1".to_string(),
                advisory(1, "low issue", ConfigAuditLevel::Low, "GHSA-low1-1111-2222"),
            ),
            (
                "2".to_string(),
                advisory(2, "high issue", ConfigAuditLevel::High, "GHSA-high-3333-4444"),
            ),
        ]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 1,
                moderate: 0,
                high: 1,
                critical: 0,
                unknown: 0,
            },
            dependencies: 2,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 2,
        },
    };
    let mut config = Config::default();
    config.audit_config.ignore_ghsas = vec!["ghsa-HIGH-3333-4444".to_string()];

    let ignored = filter_ignored_advisories(&mut report, &config);
    assert_eq!(ignored.high, 1);
    assert!(report.advisories.contains_key("1"));
    assert!(!report.advisories.contains_key("2"));

    let rendered = render_json_report(&report, ConfigAuditLevel::Moderate).unwrap();
    let value: serde_json::Value = serde_json::from_str(&rendered).unwrap();
    assert_eq!(
        value["advisories"]
            .as_object()
            .unwrap()
            .len(),
        0,
    );
    assert_eq!(
        value["metadata"]["vulnerabilities"],
        serde_json::json!({ "info": 0, "low": 1, "moderate": 0, "high": 1, "critical": 0 }),
    );
}

#[test]
fn filter_ignored_advisories_does_not_match_blank_ghsa_ids() {
    let mut report = AuditReport {
        advisories: BTreeMap::from([
            ("1".to_string(), advisory(1, "missing ghsa", ConfigAuditLevel::High, "")),
            (
                "2".to_string(),
                advisory(2, "ignored ghsa", ConfigAuditLevel::High, "GHSA-high-3333-4444"),
            ),
        ]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 2,
                critical: 0,
                unknown: 0,
            },
            dependencies: 2,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 2,
        },
    };
    let mut config = Config::default();
    config.audit_config.ignore_ghsas =
        vec![String::new(), "  ".to_string(), "ghsa-HIGH-3333-4444".to_string()];

    let ignored = filter_ignored_advisories(&mut report, &config);

    assert_eq!(ignored.high, 1);
    assert!(report.advisories.contains_key("1"));
    assert!(!report.advisories.contains_key("2"));
}

#[test]
fn satisfies_safe_includes_prerelease_versions_for_audit_ranges() {
    assert!(satisfies_safe("1.2.3-rc.0", "<2.0.0"));
    assert!(satisfies_safe("2.0.0-rc.1", "<2.0.0"));
    assert!(satisfies_safe("1.2.3-beta.0", "^1.2.0"));
    assert!(!satisfies_safe("1.2.0-beta.0", "^1.2.0"));
}

#[test]
fn infer_patched_versions_handles_hyphen_ranges() {
    assert_eq!(infer_patched_versions("1.0.0 - 2.0.0"), Some(">=2.0.1".to_string()));
    assert_eq!(infer_patched_versions("1.0.0 - 2.0.0-rc.1"), Some(">=2.0.0".to_string()));
    assert_eq!(infer_patched_versions("<=2.0.0-rc.1"), Some(">=2.0.0".to_string()));
    assert_eq!(infer_patched_versions(">=1.0.0 <2.0.0"), Some(">=2.0.0".to_string()));
    assert_eq!(infer_patched_versions("<=2.0.0"), Some(">=2.0.1".to_string()));
    assert_eq!(infer_patched_versions("1.0.0 - 2.0"), None);
    assert_eq!(infer_patched_versions(">2.0.0"), None);
}

#[test]
fn infer_patched_versions_excludes_every_vulnerable_branch() {
    assert_eq!(
        infer_patched_versions("3.0.0 - 4.0.0 || 1.0.0 - 2.0.0"),
        Some(">=4.0.1".to_string()),
    );
    assert_eq!(infer_patched_versions(">=2.0.0 <2.0.5 || <1.2.3"), Some(">=2.0.5".to_string()));
    assert_eq!(infer_patched_versions("<1.2.3 || >=2.0.0 <2.0.5"), Some(">=2.0.5".to_string()));
    assert_eq!(infer_patched_versions("1.0.0 - 2.0.0 || >=3.0.0"), None);
}

#[test]
fn infer_patched_versions_uses_the_tightest_upper_bound_of_a_branch() {
    assert_eq!(infer_patched_versions("<2.0.0 >=1.0.0"), Some(">=2.0.0".to_string()));
    assert_eq!(infer_patched_versions("<2.0.0 >=1.0.0 || <1.5.0"), Some(">=2.0.0".to_string()));
    assert_eq!(infer_patched_versions("<3.0.0 <=2.0.0"), Some(">=2.0.1".to_string()));
    assert_eq!(infer_patched_versions(">=1.0.0 < 2.0.0"), Some(">=2.0.0".to_string()));
}

#[test]
fn infer_patched_versions_declines_a_range_the_parser_reads_as_disjoint_alternatives() {
    assert!(satisfies_safe("2.0.0", "<1.0.0 >=2.0.0 <4.0.0"));
    assert_eq!(infer_patched_versions("<1.0.0 >=2.0.0 <4.0.0"), None);
}

#[test]
fn bulk_response_to_audit_report_infers_the_patched_version_of_a_hyphen_range() {
    let lockfile = parse_lockfile(
        "
lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      foo:
        specifier: '1.0.0'
        version: '1.0.0'

snapshots:

  foo@1.0.0:
    dependencies:
      bar: '1.5.0'

  bar@1.5.0: {}
",
    );
    let audit_request = lockfile_to_audit_request(&lockfile, None, all_dependencies());
    let bulk = BTreeMap::from([(
        "bar".to_string(),
        vec![RawBulkAdvisory {
            id: Some(serde_json::json!(42)),
            url: Some("https://github.com/advisories/GHSA-xxxx-yyyy-zzzz".to_string()),
            title: Some("bar is bad".to_string()),
            severity: Some("high".to_string()),
            vulnerable_versions: "1.0.0 - 2.0.0".to_string(),
            cwe: None,
            cvss: None,
        }],
    )]);

    let report =
        bulk_response_to_audit_report(bulk, &audit_request, &lockfile, None, all_dependencies());

    let advisory = &report.advisories["42"];
    assert_eq!(advisory.module_name, "bar");
    assert_eq!(advisory.patched_versions.as_deref(), Some(">=2.0.1"));
    assert_eq!(advisory.findings[0].version, "1.5.0");
    assert_eq!(report.metadata.vulnerabilities.high, 1);
}

#[test]
fn text_report_separates_advisory_table_from_summary() {
    let report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "high issue", ConfigAuditLevel::High, "GHSA-high-3333-4444"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 1,
                critical: 0,
                unknown: 0,
            },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &AuditVulnerabilityCounts::default(),
        &AuditVulnerabilityCounts::default(),
    );
    let summary_start = output.find("1 vulnerabilities found").unwrap();
    assert_eq!(output.as_bytes()[summary_start - 1], b'\n');
}

#[test]
fn text_report_summary_omits_advisories_fully_suppressed_by_ignore_ghsas() {
    let report = AuditReport {
        advisories: BTreeMap::new(),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 1,
                critical: 0,
                unknown: 0,
            },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    let ignored = AuditVulnerabilityCounts { high: 1, ..Default::default() };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &ignored,
        &AuditVulnerabilityCounts::default(),
    );

    eprintln!("REPORT:\n{output}\n");
    assert_eq!(
        output,
        "All found vulnerabilities were already reviewed and decided to be ignored\n\
         1 ignored: 1 high\n",
    );
}

#[test]
fn text_report_summary_counts_advisories_rather_than_registry_metadata() {
    // The registry repeated one advisory id under two packages, so the
    // metadata counts it twice while the report keeps a single entry.
    let report = AuditReport {
        advisories: BTreeMap::new(),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 2,
                critical: 0,
                unknown: 0,
            },
            dependencies: 2,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 2,
        },
    };
    let ignored = AuditVulnerabilityCounts { high: 1, ..Default::default() };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &ignored,
        &AuditVulnerabilityCounts::default(),
    );

    eprintln!("REPORT:\n{output}\n");
    assert_eq!(
        output,
        "All found vulnerabilities were already reviewed and decided to be ignored\n\
         1 ignored: 1 high\n",
    );
}

#[test]
fn text_report_summary_excludes_ignored_advisories_from_severity_counts() {
    let report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "high issue", ConfigAuditLevel::High, "GHSA-high-3333-4444"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 1,
                high: 2,
                critical: 0,
                unknown: 0,
            },
            dependencies: 3,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 3,
        },
    };
    let ignored = AuditVulnerabilityCounts { moderate: 1, high: 1, ..Default::default() };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &ignored,
        &AuditVulnerabilityCounts::default(),
    );

    eprintln!("REPORT:\n{output}\n");
    assert_eq!(
        output,
        "┌─────────────────────┬───────────────────────────────────────────────────┐\n\
         │ high                │ high issue                                        │\n\
         ├─────────────────────┼───────────────────────────────────────────────────┤\n\
         │ Package             │ pkg                                               │\n\
         ├─────────────────────┼───────────────────────────────────────────────────┤\n\
         │ Vulnerable versions │ <2.0.0                                            │\n\
         ├─────────────────────┼───────────────────────────────────────────────────┤\n\
         │ Patched versions    │ >=2.0.0                                           │\n\
         ├─────────────────────┼───────────────────────────────────────────────────┤\n\
         │ Paths               │ .>pkg                                             │\n\
         ├─────────────────────┼───────────────────────────────────────────────────┤\n\
         │ More info           │ https://github.com/advisories/GHSA-high-3333-4444 │\n\
         └─────────────────────┴───────────────────────────────────────────────────┘\n\
         1 vulnerabilities found\n\
         Severity: 1 high\n\
         2 ignored: 1 moderate | 1 high",
    );
}

#[test]
fn text_report_shows_none_when_patched_version_was_unpublished() {
    let mut adv = advisory(1, "high issue", ConfigAuditLevel::High, "GHSA-high-3333-4444");
    adv.patched_versions = None;
    adv.patched_versions_unpublished = Some(true);
    let report = AuditReport {
        advisories: BTreeMap::from([("1".to_string(), adv)]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 1,
                critical: 0,
                unknown: 0,
            },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &AuditVulnerabilityCounts::default(),
        &AuditVulnerabilityCounts::default(),
    );
    assert!(output.contains("Patched versions"), "row label should be present:\n{output}");
    assert!(
        output.contains("Patched versions    │ None"),
        "an unpublished patch renders as None:\n{output}",
    );
    assert!(
        !output.contains("(unknown)"),
        "unpublished must not render as the inference-failed fallback:\n{output}",
    );
}

#[test]
fn text_report_shows_unknown_when_patched_version_cannot_be_inferred() {
    let mut adv = advisory(1, "high issue", ConfigAuditLevel::High, "GHSA-high-3333-4444");
    adv.patched_versions = None;
    adv.patched_versions_unpublished = None;
    let report = AuditReport {
        advisories: BTreeMap::from([("1".to_string(), adv)]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 1,
                critical: 0,
                unknown: 0,
            },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };

    let output = render_text_report(
        &report,
        ConfigAuditLevel::Low,
        &AuditVulnerabilityCounts::default(),
        &AuditVulnerabilityCounts::default(),
    );
    assert!(
        output.contains("Patched versions    │ (unknown)"),
        "a non-inferable range renders as (unknown):\n{output}",
    );
}

#[test]
fn filter_patched_advisories_scopes_suppression_to_patched_versions() {
    use super::{
        advisories::patch_fixes::filter_patched_advisories,
        report::AuditFinding,
    };

    let mut adv_fully_patched =
        advisory(1, "patched issue", ConfigAuditLevel::High, "GHSA-1111-2222-3333");
    adv_fully_patched.module_name = "lodash".to_string();
    adv_fully_patched.findings = vec![AuditFinding {
        version: "4.17.20".to_string(),
        paths: vec![".>lodash".to_string()],
        dev: false,
        optional: false,
        bundled: false,
    }];

    let mut adv_partially_patched =
        advisory(2, "partially patched", ConfigAuditLevel::Critical, "GHSA-4444-5555-6666");
    adv_partially_patched.module_name = "express".to_string();
    adv_partially_patched.findings = vec![
        AuditFinding {
            version: "4.18.0".to_string(),
            paths: vec![".>express".to_string()],
            dev: false,
            optional: false,
            bundled: false,
        },
        AuditFinding {
            version: "4.17.1".to_string(),
            paths: vec![".>legacy>express".to_string()],
            dev: false,
            optional: false,
            bundled: false,
        },
    ];

    let mut report = AuditReport {
        advisories: BTreeMap::from([
            ("1".to_string(), adv_fully_patched),
            ("2".to_string(), adv_partially_patched),
        ]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts {
                info: 0,
                low: 0,
                moderate: 0,
                high: 1,
                critical: 1,
                unknown: 0,
            },
            dependencies: 3,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 3,
        },
    };

    let mut config = Config::default();
    config.patch_fixes.insert(
        "lodash@4.17.20".to_string(),
        vec!["ghsa-1111-2222-3333".to_string()],
    );
    config.patch_fixes.insert(
        "express@4.18.0".to_string(),
        vec!["GHSA-4444-5555-6666".to_string()],
    );

    let patched = filter_patched_advisories(&mut report, &config, None);
    assert_eq!(patched.high, 1);
    assert_eq!(patched.critical, 0);
    assert!(!report.advisories.contains_key("1"));
    let remaining = report.advisories.get("2").expect("unpatched version remains");
    assert_eq!(remaining.findings.len(), 1);
    assert_eq!(remaining.findings[0].version, "4.17.1");
}

fn verified_patches_for(
    top_level: &[(&str, &str)],
    entries: &[(&str, &str, Option<&str>)],
) -> super::advisories::patch_fixes::VerifiedLockfilePatches {
    let top_level_hashes = top_level
        .iter()
        .map(|(key, hash)| ((*key).to_string(), (*hash).to_string()))
        .collect();
    let mut instance_hashes: HashMap<(String, String), HashSet<Option<String>>> = HashMap::new();
    for (name, version, hash) in entries {
        instance_hashes
            .entry(((*name).to_string(), (*version).to_string()))
            .or_default()
            .insert(hash.map(str::to_string));
    }
    super::advisories::patch_fixes::VerifiedLockfilePatches { top_level_hashes, instance_hashes }
}

#[test]
fn filter_patched_advisories_verifies_lockfile_patch_hash() {
    use super::advisories::patch_fixes::filter_patched_advisories;

    let dir = tempfile::tempdir().expect("tempdir");
    let patch_path = dir.path().join("pkg.patch");
    std::fs::write(&patch_path, "diff --git a/a b/a\n").expect("write patch");

    let config = Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(indexmap::IndexMap::from([(
            "pkg@1.0.0".to_string(),
            patch_path.to_string_lossy().into_owned(),
        )])),
        patch_fixes: indexmap::IndexMap::from([(
            "pkg@1.0.0".to_string(),
            vec!["GHSA-1111-2222-3333".to_string()],
        )]),
        ..Config::default()
    };
    let expected = config
        .patched_dependency_hashes()
        .expect("hashes")
        .expect("some")
        .get("pkg@1.0.0")
        .expect("hash")
        .clone();

    let mut matching = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 1, ..Default::default() },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    let mut missing = matching.clone();
    let mut mismatch = matching.clone();

    assert_eq!(
        filter_patched_advisories(
            &mut matching,
            &config,
            Some(&verified_patches_for(
                &[("pkg@1.0.0", &expected)],
                &[("pkg", "1.0.0", Some(&expected))],
            )),
        )
        .high,
        1,
    );
    assert!(matching.advisories.is_empty());

    assert_eq!(
        filter_patched_advisories(&mut missing, &config, Some(&verified_patches_for(&[], &[])))
            .high,
        0,
    );
    assert_eq!(missing.advisories.len(), 1);

    assert_eq!(
        filter_patched_advisories(
            &mut mismatch,
            &config,
            Some(&verified_patches_for(
                &[("pkg@1.0.0", "stale")],
                &[("pkg", "1.0.0", Some("stale"))],
            )),
        )
        .high,
        0,
    );
    assert_eq!(mismatch.advisories.len(), 1);
}

#[test]
fn filter_patched_advisories_requires_snapshot_hash_to_match_selected_config_key() {
    use super::advisories::patch_fixes::filter_patched_advisories;

    let dir = tempfile::tempdir().expect("tempdir");
    let wild_patch = dir.path().join("wild.patch");
    std::fs::write(&wild_patch, "diff --git a/a b/a\n").expect("write patch");

    let config = Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(indexmap::IndexMap::from([(
            "pkg@*".to_string(),
            wild_patch.to_string_lossy().into_owned(),
        )])),
        patch_fixes: indexmap::IndexMap::from([(
            "pkg@*".to_string(),
            vec!["GHSA-1111-2222-3333".to_string()],
        )]),
        ..Config::default()
    };

    let mut report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 1, ..Default::default() },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    let wild_hash = config
        .patched_dependency_hashes()
        .expect("hashes")
        .expect("some")
        .get("pkg@*")
        .expect("hash")
        .clone();
    let lock_patches = verified_patches_for(
        &[("pkg@1.0.0", "exact-hash"), ("pkg@*", &wild_hash)],
        &[("pkg", "1.0.0", Some("exact-hash"))],
    );
    assert_eq!(filter_patched_advisories(&mut report, &config, Some(&lock_patches)).high, 0);
    assert_eq!(report.advisories.len(), 1);
}

#[test]
fn filter_patched_advisories_handles_config_order_override_with_distinct_patches() {
    use super::advisories::patch_fixes::filter_patched_advisories;

    let dir = tempfile::tempdir().expect("tempdir");
    let wild_patch = dir.path().join("wild.patch");
    let bare_patch = dir.path().join("bare.patch");
    std::fs::write(&wild_patch, "diff --git a/a b/a\n-1\n+2\n").expect("write wild");
    std::fs::write(&bare_patch, "diff --git a/a b/a\n-1\n+3\n").expect("write bare");

    let config = Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(indexmap::IndexMap::from([
            ("pkg@*".to_string(), wild_patch.to_string_lossy().into_owned()),
            ("pkg".to_string(), bare_patch.to_string_lossy().into_owned()),
        ])),
        patch_fixes: indexmap::IndexMap::from([(
            "pkg".to_string(),
            vec!["GHSA-1111-2222-3333".to_string()],
        )]),
        ..Config::default()
    };
    let hashes = config
        .patched_dependency_hashes()
        .expect("hashes")
        .expect("some");
    let wild_hash = hashes.get("pkg@*").expect("wild hash");
    let bare_hash = hashes.get("pkg").expect("bare hash");
    let lockfile = parse_lockfile(&format!(
        "lockfileVersion: '9.0'\npatchedDependencies:\n  pkg:\n    hash: {bare_hash}\n    path: bare.patch\n  'pkg@*':\n    hash: {wild_hash}\n    path: wild.patch\nimporters:\n  .:\n    dependencies:\n      pkg:\n        specifier: 1.0.0\n        version: 1.0.0(patch_hash={bare_hash})\npackages:\n  pkg@1.0.0:\n    resolution: {{integrity: sha512-x}}\nsnapshots:\n  pkg@1.0.0(patch_hash={bare_hash}): {{}}\n",
    ));

    let mut report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 1, ..Default::default() },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    let lock_patches = super::advisories::patch_fixes::verified_lockfile_patches(
        &lockfile,
        None,
        all_dependencies(),
    );
    assert_eq!(filter_patched_advisories(&mut report, &config, lock_patches.as_ref()).high, 1);
    assert!(report.advisories.is_empty());
}

#[test]
fn verified_lockfile_patches_keeps_unpatched_env_lockfile_instances_and_rejects_stale() {
    use super::advisories::patch_fixes::{
        filter_patched_advisories,
        verified_lockfile_patches,
    };

    let dir = tempfile::tempdir().expect("tempdir");
    let patch_path = dir.path().join("pkg.patch");
    std::fs::write(&patch_path, "diff --git a/a b/a\n").expect("write patch");

    let config = Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(indexmap::IndexMap::from([(
            "pkg@1.0.0".to_string(),
            patch_path.to_string_lossy().into_owned(),
        )])),
        patch_fixes: indexmap::IndexMap::from([(
            "pkg@1.0.0".to_string(),
            vec!["GHSA-1111-2222-3333".to_string()],
        )]),
        ..Config::default()
    };
    let hash = config
        .patched_dependency_hashes()
        .expect("hashes")
        .expect("some")
        .get("pkg@1.0.0")
        .expect("hash")
        .clone();

    let stale_lockfile = parse_lockfile(&format!(
        "lockfileVersion: '9.0'\npatchedDependencies:\n  pkg@1.0.0:\n    hash: {hash}\n    path: pkg.patch\nimporters:\n  .:\n    dependencies:\n      pkg:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  pkg@1.0.0:\n    resolution: {{integrity: sha512-x}}\nsnapshots:\n  pkg@1.0.0: {{}}\n",
    ));
    let stale_patches = verified_lockfile_patches(&stale_lockfile, None, all_dependencies());
    let mut stale_report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 1, ..Default::default() },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    assert_eq!(
        filter_patched_advisories(&mut stale_report, &config, stale_patches.as_ref()).high,
        0,
    );
    assert_eq!(stale_report.advisories.len(), 1);

    let valid_lockfile = parse_lockfile(&format!(
        "lockfileVersion: '9.0'\npatchedDependencies:\n  pkg@1.0.0:\n    hash: {hash}\n    path: pkg.patch\nimporters:\n  .:\n    devDependencies:\n      pkg:\n        specifier: 1.0.0\n        version: 1.0.0(patch_hash={hash})\npackages:\n  pkg@1.0.0:\n    resolution: {{integrity: sha512-x}}\nsnapshots:\n  pkg@1.0.0(patch_hash={hash}): {{}}\n",
    ));
    let mut env = EnvLockfile::create();
    env.root_importer_mut().config_dependencies
        .insert(
            "pkg".to_string(),
            SpecifierAndResolution { specifier: "1.0.0".to_string(), version: "1.0.0".to_string() },
        );
    env.snapshots.insert("pkg@1.0.0".parse().unwrap(), SnapshotEntry::default());

    let mut report = AuditReport {
        advisories: BTreeMap::from([(
            "1".to_string(),
            advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333"),
        )]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 1, ..Default::default() },
            dependencies: 1,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 1,
        },
    };
    let mixed = verified_lockfile_patches(&valid_lockfile, Some(&env), all_dependencies());
    assert_eq!(filter_patched_advisories(&mut report, &config, mixed.as_ref()).high, 0);
    assert_eq!(report.advisories.len(), 1);

    let dev_only = Include {
        dependencies: false,
        dev_dependencies: true,
        optional_dependencies: false,
        peer_edges: PeerEdgeOptions::default(),
    };
    let dev_patches = verified_lockfile_patches(&valid_lockfile, Some(&env), dev_only);
    assert_eq!(filter_patched_advisories(&mut report, &config, dev_patches.as_ref()).high, 1);
    assert!(report.advisories.is_empty());
}

#[test]
fn filter_patched_advisories_ignores_non_regular_patch_files_without_blocking() {
    use super::advisories::patch_fixes::filter_patched_advisories;

    let dir = tempfile::tempdir().expect("tempdir");
    let regular_patch = dir.path().join("pkg.patch");
    std::fs::write(&regular_patch, "diff --git a/a b/a\n").expect("write patch");
    let regular_hash =
        pnpm_patching::create_hex_hash_from_file(&regular_patch).expect("hash regular patch");

    #[cfg(unix)]
    let special_path = "/dev/zero".to_string();
    #[cfg(not(unix))]
    let special_path = dir
        .path()
        .to_string_lossy()
        .into_owned();

    let config = Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(indexmap::IndexMap::from([
            ("pkg@1.0.0".to_string(), regular_patch.to_string_lossy().into_owned()),
            ("other@1.0.0".to_string(), special_path),
        ])),
        patch_fixes: indexmap::IndexMap::from([
            ("pkg@1.0.0".to_string(), vec!["GHSA-1111-2222-3333".to_string()]),
            ("other@1.0.0".to_string(), vec!["GHSA-4444-5555-6666".to_string()]),
        ]),
        ..Config::default()
    };

    let mut other_adv = advisory(2, "other", ConfigAuditLevel::High, "GHSA-4444-5555-6666");
    other_adv.module_name = "other".to_string();
    let mut report = AuditReport {
        advisories: BTreeMap::from([
            ("1".to_string(), advisory(1, "vuln", ConfigAuditLevel::High, "GHSA-1111-2222-3333")),
            ("2".to_string(), other_adv),
        ]),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts { high: 2, ..Default::default() },
            dependencies: 2,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 2,
        },
    };
    let lock_patches = verified_patches_for(
        &[("pkg@1.0.0", &regular_hash), ("other@1.0.0", "some-hash")],
        &[("pkg", "1.0.0", Some(&regular_hash)), ("other", "1.0.0", Some("some-hash"))],
    );
    assert_eq!(filter_patched_advisories(&mut report, &config, Some(&lock_patches)).high, 1);
    assert!(!report.advisories.contains_key("1"));
    assert!(report.advisories.contains_key("2"));
}

#[test]
fn redact_url_credentials_removes_credentials_from_audit_endpoint() {
    assert_eq!(
        redact_url_credentials(
            "https://user:secret@registry.example.com/npm/-/npm/v1/security/advisories/bulk"
        ),
        "https://registry.example.com/npm/-/npm/v1/security/advisories/bulk",
    );
    assert_eq!(
        redact_url_credentials(
            "https://user@registry.example.com/-/npm/v1/security/advisories/bulk"
        ),
        "https://registry.example.com/-/npm/v1/security/advisories/bulk",
    );
    assert_eq!(redact_url_credentials("not a url"), "not a url");
}

#[test]
fn sanitize_control_chars_escapes_registry_control_characters() {
    assert_eq!(sanitize_control_chars("ok\u{1b}[31m\n\u{7f}"), r"ok\u{1b}[31m\u{a}\u{7f}");
}

fn advisory(id: u64, title: &str, severity: ConfigAuditLevel, ghsa: &str) -> AuditAdvisory {
    AuditAdvisory {
        findings: vec![AuditFinding {
            version: "1.0.0".to_string(),
            paths: vec![".>pkg".to_string()],
            dev: false,
            optional: false,
            bundled: false,
        }],
        id: AdvisoryId::Number(id),
        title: title.to_string(),
        module_name: "pkg".to_string(),
        vulnerable_versions: "<2.0.0".to_string(),
        patched_versions: Some(">=2.0.0".to_string()),
        patched_versions_unpublished: None,
        severity: severity.into(),
        cwe: String::new(),
        cvss: None,
        github_advisory_id: normalize_ghsa_id(ghsa),
        url: format!("https://github.com/advisories/{ghsa}"),
    }
}

fn fix_advisory(
    id: u64,
    module_name: &str,
    vulnerable: &str,
    patched: Option<&str>,
    severity: ConfigAuditLevel,
    ghsa: &str,
) -> AuditAdvisory {
    let mut advisory = advisory(id, "title", severity, ghsa);
    advisory.module_name = module_name.to_string();
    advisory.vulnerable_versions = vulnerable.to_string();
    advisory.patched_versions = patched.map(ToString::to_string);
    advisory
}

fn report_of(advisories: Vec<AuditAdvisory>) -> AuditReport {
    AuditReport {
        advisories: advisories
            .into_iter()
            .map(|advisory| (advisory.id.to_string(), advisory))
            .collect(),
        metadata: AuditMetadata {
            vulnerabilities: AuditVulnerabilityCounts::default(),
            dependencies: 0,
            dev_dependencies: 0,
            optional_dependencies: 0,
            total_dependencies: 0,
        },
    }
}

#[test]
fn create_overrides_respects_save_style() {
    let advisories = BTreeMap::from([(
        "1".to_string(),
        fix_advisory(1, "axios", "<=0.18.0", Some(">=0.18.1"), ConfigAuditLevel::High, "GHSA-a"),
    )]);

    let exact = create_overrides(&advisories, RangeSpecStyle::from_save_options(true, None));
    assert_eq!(exact["axios@<=0.18.0"], "0.18.1");

    let tilde = create_overrides(&advisories, RangeSpecStyle::from_save_options(false, Some("~")));
    assert_eq!(tilde["axios@<=0.18.0"], "~0.18.1");

    let equals = create_overrides(&advisories, RangeSpecStyle::from_save_options(false, Some("=")));
    assert_eq!(equals["axios@<=0.18.0"], "=0.18.1");

    let bare = create_overrides(&advisories, RangeSpecStyle::from_save_options(false, Some("")));
    assert_eq!(bare["axios@<=0.18.0"], "0.18.1");
}

#[tokio::test]
async fn vulnerability_guard_rejects_only_vulnerable_versions() {
    let guard = VulnerabilityGuard {
        ranges_by_name: HashMap::from([(
            "vulnerable".to_string(),
            vec!["<2.0.0".parse().expect("range")],
        )]),
    };

    let rejected = guard.check("vulnerable", "1.5.0").await.expect("guard check");
    assert!(matches!(rejected, PackageVersionGuardDecision::Reject { .. }));

    let allowed_safe = guard.check("vulnerable", "2.0.0").await.expect("guard check");
    assert_eq!(allowed_safe, PackageVersionGuardDecision::Allow);

    let allowed_other = guard.check("unrelated", "1.0.0").await.expect("guard check");
    assert_eq!(allowed_other, PackageVersionGuardDecision::Allow);

    // A package with no safe version in range keeps resolving; `--fix update`
    // reports it as remaining rather than failing the run.
    assert_eq!(guard.exhaustion_policy(), GuardExhaustionPolicy::AcceptRejected);
}

fn age_cutoff() -> ReleaseCutoff {
    pnpm_time::parse_rfc3339("2026-01-01T00:00:00Z").map(ReleaseCutoff::At).expect("valid cutoff")
}

fn publish_times(package: &str, entries: &[(&str, &str)]) -> HashMap<String, PublishInfoLookup> {
    HashMap::from([(
        package.to_string(),
        PublishInfoLookup::Resolved(PackumentPublishInfo {
            time: entries
                .iter()
                .map(|(version, time)| (version.to_string(), time.to_string()))
                .collect(),
            deprecated: HashSet::new(),
        }),
    )])
}

fn deprecate(publish_infos: &mut HashMap<String, PublishInfoLookup>, package: &str, version: &str) {
    let Some(PublishInfoLookup::Resolved(info)) = publish_infos.get_mut(package) else {
        panic!("publish info for the package");
    };
    info.deprecated.insert(version.parse().expect("valid deprecated version"));
}

#[test]
fn streaming_patch_hash_matches_reference_across_chunk_boundaries() {
    use sha2::Digest;

    let dir = tempfile::tempdir().expect("temp dir");
    let patch_path = dir.path().join("large.patch");
    // Cross the 64 KiB read boundary mid-character ('é' at 65,535..65,537)
    // and again mid-CRLF ('\r' at 131,070, '\n' at 131,071).
    let mut content = "a".repeat(65_535);
    content.push('é');
    content.push_str(&"b".repeat(65_533));
    content.push_str("\r\n");
    content.push_str(&"c".repeat(100));
    std::fs::write(&patch_path, content.as_bytes()).expect("write patch");

    let normalized = content.replace("\r\n", "\n");
    let expected = format!("{:x}", sha2::Sha256::digest(normalized.as_bytes()));
    let actual = super::advisories::patch_fixes::hash_regular_patch_file(&patch_path)
        .expect("streaming hash");
    assert_eq!(actual, expected);
}

mod dependency_paths;

mod dependency_sources;

mod remediation;

mod peer_satisfaction;
