use std::{
    collections::HashMap,
    sync::Arc,
};

use node_semver::Version;
use pretty_assertions::assert_eq;

use super::{
    DerivedPackuments,
    Package,
};
use crate::{
    package_distribution::PackageDistribution,
    package_version::PackageVersion,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};

#[test]
pub fn package_version_should_include_peers() {
    let mut dependencies = HashMap::<String, String>::new();
    dependencies.insert("fastify".to_string(), "1.0.0".to_string());
    let mut peer_dependencies = HashMap::<String, String>::new();
    peer_dependencies.insert("fast-querystring".to_string(), "1.0.0".to_string());
    let version = PackageVersion {
        name: String::new(),
        version: Version::parse("1.0.0").unwrap(),
        dist: PackageDistribution::default(),
        dependencies: Some(dependencies),
        dev_dependencies: None,
        peer_dependencies: Some(peer_dependencies),
        optional_dependencies: None,
        peer_dependencies_meta: None,
        other: HashMap::default(),
        npm_user: None,
        deprecated: None,
    };

    let dependencies = |peer| version.dependencies(peer).collect::<HashMap<_, _>>();
    assert!(dependencies(false).contains_key("fastify"));
    assert!(!dependencies(false).contains_key("fast-querystring"));
    assert!(dependencies(true).contains_key("fastify"));
    assert!(dependencies(true).contains_key("fast-querystring"));
    assert!(!dependencies(true).contains_key("hello-world"));
}

#[tokio::test]
async fn fetch_from_registry_attaches_authorization_header() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{"name":"acme","dist-tags":{"latest":"1.0.0"},"versions":{}}"#;
    let mock = server
        .mock("GET", "/acme")
        .match_header("authorization", "Bearer top-secret")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::from_creds_map([(
        pnpm_network::nerf_dart(&registry),
        "Bearer top-secret".to_owned(),
    )]);

    let pkg = Package::fetch_from_registry("acme", &client, &registry, &auth_headers)
        .await
        .expect("server should accept the request once the bearer header is attached");
    assert_eq!(pkg.name, "acme");
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_from_registry_normalizes_registry_url_without_trailing_slash() {
    let mut server = mockito::Server::new_async().await;
    let body = r#"{"name":"acme","dist-tags":{"latest":"1.0.0"},"versions":{}}"#;
    let mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;

    let client = ThrottledClient::default();
    let auth_headers = AuthHeaders::default();
    let pkg = Package::fetch_from_registry("acme", &client, &server.url(), &auth_headers)
        .await
        .expect("server should accept the request when registry url lacks trailing slash");
    assert_eq!(pkg.name, "acme");
    mock.assert_async().await;
}

#[tokio::test]
async fn fetch_from_registry_reports_the_status_of_an_unknown_package() {
    let mut server = mockito::Server::new_async().await;
    let mock = server
        .mock("GET", "/acme")
        .with_status(404)
        .with_header("content-type", "application/json")
        .with_body(r#"{"error":"Not found"}"#)
        .expect(1)
        .create_async()
        .await;

    let registry = format!("{}/", server.url());
    let error = Package::fetch_from_registry(
        "acme",
        &ThrottledClient::default(),
        &registry,
        &AuthHeaders::default(),
    )
    .await
    .expect_err("a 404 packument is not a package");

    let message = error.to_string();
    assert!(message.contains("404"), "{message}");
    mock.assert_async().await;
}

fn package_with_versions(name: &str, versions: &[&str], latest: &str) -> Package {
    let versions_map = versions
        .iter()
        .map(|version| {
            (
                version.to_string(),
                PackageVersion {
                    name: name.to_string(),
                    version: Version::parse(version).unwrap(),
                    dist: PackageDistribution::default(),
                    dependencies: None,
                    dev_dependencies: None,
                    peer_dependencies: None,
                    optional_dependencies: None,
                    peer_dependencies_meta: None,
                    other: HashMap::default(),
                    npm_user: None,
                    deprecated: None,
                },
            )
        })
        .collect();
    let mut dist_tags = HashMap::new();
    dist_tags.insert("latest".to_string(), latest.to_string());
    Package {
        name: name.to_string(),
        dist_tags,
        versions: versions_map,
        time: None,
        modified: None,
        etag: None,
        homepage: None,
        mutex: std::sync::Arc::default(),
        derived: DerivedPackuments::default(),
    }
}

#[test]
fn package_equality_compares_by_name_only() {
    let lhs = package_with_versions("acme", &["1.0.0"], "1.0.0");
    let rhs = package_with_versions("acme", &["2.0.0"], "2.0.0");
    assert_eq!(lhs, rhs);

    let other = package_with_versions("widget", &["1.0.0"], "1.0.0");
    assert_ne!(lhs, other);
}

#[test]
fn latest_returns_version_pointed_to_by_dist_tag() {
    let pkg = package_with_versions("acme", &["1.0.0", "2.0.0", "3.0.0"], "2.0.0");
    let latest = pkg.latest();
    assert_eq!(latest.expect("latest manifest decodes").version.to_string(), "2.0.0");
}

#[test]
fn pinned_version_picks_highest_matching() {
    let pkg = package_with_versions("acme", &["1.0.0", "1.2.0", "1.5.3", "2.0.0"], "2.0.0");
    let picked =
        pkg.pinned_version("^1.0.0").expect("at least one 1.x version satisfies the range");
    assert_eq!(picked.version.to_string(), "1.5.3");
}

#[test]
fn pinned_version_returns_none_when_no_match() {
    let pkg = package_with_versions("acme", &["1.0.0", "1.2.0"], "1.2.0");
    assert!(pkg.pinned_version("^2.0.0").is_none());
}

#[test]
fn pinned_version_returns_none_for_invalid_range() {
    let pkg = package_with_versions("acme", &["1.0.0", "1.2.0"], "1.2.0");
    assert!(pkg.pinned_version("not-a-range").is_none());
}

#[test]
fn package_deserializes_full_provenance_packument() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "modified": "2025-01-15T12:00:00.000Z",
        "etag": "\"abc123\"",
        "time": {
            "created": "2025-01-01T00:00:00.000Z",
            "modified": "2025-01-15T12:00:00.000Z",
            "1.0.0": "2025-01-10T08:30:00.000Z"
        },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "_npmUser": {
                    "name": "alice",
                    "email": "alice@example.com",
                    "trustedPublisher": {
                        "id": "github",
                        "oidcConfigId": "release-pipeline"
                    }
                },
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz",
                    "attestations": {
                        "provenance": { "predicateType": "https://slsa.dev/provenance/v1" },
                        "url": "https://registry/-/npm/v1/attestations/acme@1.0.0"
                    }
                }
            }
        }
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize full packument");
    assert_eq!(pkg.name, "acme");
    assert_eq!(pkg.modified.as_deref(), Some("2025-01-15T12:00:00.000Z"));
    assert_eq!(pkg.etag.as_deref(), Some(r#""abc123""#));
    assert_eq!(pkg.published_at("1.0.0"), Some("2025-01-10T08:30:00.000Z"));
    assert_eq!(pkg.published_at("9.9.9"), None);

    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    let user = version.npm_user.as_ref().expect("_npmUser present");
    let publisher = user.trusted_publisher.as_ref().expect("trustedPublisher present");
    assert_eq!(publisher.id.as_deref(), Some("github"));
    assert_eq!(publisher.oidc_config_id.as_deref(), Some("release-pipeline"));
    assert_eq!(pkg.latest_decode_error(), None, "a healthy latest reports no decode error");

    let attestations = version.dist.attestations.as_ref().expect("attestations present");
    let provenance = attestations.provenance.as_ref().expect("provenance present");
    assert_eq!(provenance.predicate_type.as_deref(), Some("https://slsa.dev/provenance/v1"));
}

#[test]
fn package_deserializes_approver_packument() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "time": { "1.0.0": "2025-01-10T08:30:00.000Z" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "_npmUser": {
                    "name": "alice",
                    "email": "alice@example.com",
                    "approver": {
                        "name": "bob",
                        "email": "bob@example.com"
                    }
                },
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize approver packument");
    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    let user = version.npm_user.as_ref().expect("_npmUser present");
    let approver = user.approver.as_ref().expect("approver present");
    assert_eq!(approver.name.as_deref(), Some("bob"));
    assert_eq!(approver.email.as_deref(), Some("bob@example.com"));
}

#[test]
fn package_deserializes_without_npm_user_or_attestations() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "time": { "1.0.0": "2025-01-10T08:30:00.000Z" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize minimal packument");
    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    assert!(version.npm_user.is_none(), "missing _npmUser stays None");
    assert!(version.dist.attestations.is_none(), "missing attestations stays None");
    assert!(pkg.modified.is_none(), "missing modified stays None");
    assert!(pkg.etag.is_none(), "missing etag stays None");
}

/// The npm registry sometimes serves `"deprecated": false` (a
/// boolean) on never-deprecated versions even though the upstream
/// type declares the field as a string. JavaScript silently stores
/// the boolean (and the upstream truthiness check happens to do the
/// right thing). This regression pinned the entire integrated-benchmark
/// workload, which fails to deserialize `react`, `react-dom`,
/// `scheduler`, and other real-world packages without the normalization.
#[test]
fn package_deserializes_deprecated_boolean_false() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "deprecated": false,
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let pkg: Package =
        serde_json::from_str(body).expect("deserialize packument with deprecated:false");
    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    assert!(version.deprecated.is_none(), "deprecated:false maps to None");
}

#[test]
fn package_deserializes_deprecated_boolean_true() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "deprecated": true,
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let pkg: Package =
        serde_json::from_str(body).expect("deserialize packument with deprecated:true");
    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    assert_eq!(
        version.deprecated.as_deref(),
        Some(""),
        r#"deprecated:true maps to Some(""), recorded as deprecated without a reason"#,
    );
}

#[test]
fn package_deserializes_deprecated_reason_string() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "deprecated": "use acme@2 instead",
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/acme-1.0.0.tgz"
                }
            }
        }
    }"#;
    let pkg: Package =
        serde_json::from_str(body).expect("deserialize packument with deprecation reason");
    let version = pkg.versions.get("1.0.0").expect("1.0.0 deserialized");
    assert_eq!(version.deprecated.as_deref(), Some("use acme@2 instead"));
}

/// A packument missing the `time` field entirely still
/// deserializes, abbreviated metadata responses omit it, and the
/// verifier falls through to the attestation / full-metadata
/// layers in that case rather than failing closed.
#[test]
fn package_deserializes_without_time_field() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "1.0.0" },
        "modified": "2025-01-15T12:00:00.000Z",
        "versions": {}
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize without time");
    assert!(pkg.time.is_none(), "missing time stays None");
    assert!(pkg.published_at("1.0.0").is_none(), "no per-version lookup possible");
}

#[test]
fn package_keeps_the_last_value_of_a_repeated_key() {
    let body = r#"{
        "name": "acme",
        "modified": "2025-01-01T00:00:00.000Z",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": { "name": "acme", "version": "1.0.0", "dist": { "tarball": "https://registry.example/acme/-/acme-1.0.0.tgz" } }
        },
        "time": { "1.0.0": "2025-01-01T00:00:00.000Z" },
        "modified": "2025-01-15T12:00:00.000Z"
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize a repeated key");
    assert_eq!(pkg.modified.as_deref(), Some("2025-01-15T12:00:00.000Z"));
    assert_eq!(pkg.latest().map(|version| version.version.to_string()), Some("1.0.0".to_string()));
}

#[test]
fn package_requires_the_versions_map() {
    let body = r#"{ "name": "acme", "dist-tags": {} }"#;
    let error = serde_json::from_str::<Package>(body).expect_err("versions is required");
    assert!(error.to_string().contains("missing field `versions`"), "{error}");
}

/// Some historical npm packages (e.g. `deep-diff@0.1.0`) ship
/// `devDependencies` whose values are objects rather than the
/// declared `Record<string, string>` shape. The full packument is
/// fetched by the verifier and includes every version's per-version
/// manifest, so a single malformed historical entry would otherwise
/// fail the whole deserialization and surface as
/// `ERR_PNPM_MINIMUM_RELEASE_AGE_VIOLATION` for an unrelated
/// version pinned in the lockfile (issue [#11829]). Non-string entries
/// must be silently dropped, matching pnpm's JS-side tolerance.
///
/// [#11829]: https://github.com/pnpm/pnpm/issues/11829
#[test]
fn package_tolerates_object_valued_dependency_entries() {
    let body = r#"{
        "name": "deep-diff",
        "dist-tags": { "latest": "0.3.8" },
        "versions": {
            "0.1.0": {
                "name": "deep-diff",
                "version": "0.1.0",
                "devDependencies": {
                    "vows": {
                        "version": "0.6.4",
                        "dependencies": {
                            "diff": { "version": "1.0.4" },
                            "eyes": { "version": "0.1.8" }
                        }
                    },
                    "should": "1.2.1"
                },
                "dist": {
                    "shasum": "0000000000000000000000000000000000000000",
                    "tarball": "https://registry/deep-diff-0.1.0.tgz"
                }
            },
            "0.3.8": {
                "name": "deep-diff",
                "version": "0.3.8",
                "dependencies": {},
                "devDependencies": { "mocha": "^2.0.0" },
                "dist": {
                    "shasum": "1111111111111111111111111111111111111111",
                    "tarball": "https://registry/deep-diff-0.3.8.tgz"
                }
            }
        }
    }"#;
    let pkg: Package = serde_json::from_str(body)
        .expect("deserialize packument with object-valued devDependencies entries");

    let old = pkg.versions.get("0.1.0").expect("0.1.0 deserialized");
    let old_dev = old.dev_dependencies.as_ref().expect("devDependencies present");
    assert_eq!(old_dev.get("should").map(String::as_str), Some("1.2.1"));
    assert!(!old_dev.contains_key("vows"), "object-valued entries are dropped");

    let current = pkg.versions.get("0.3.8").expect("0.3.8 deserialized");
    let current_dev = current.dev_dependencies.as_ref().expect("devDependencies present");
    assert_eq!(current_dev.get("mocha").map(String::as_str), Some("^2.0.0"));
}

#[test]
fn published_at_skips_reserved_unpublished_object() {
    let body = r#"{
        "name": "acme",
        "dist-tags": {},
        "time": {
            "1.0.0": "2025-01-10T08:30:00.000Z",
            "unpublished": {
                "time": "2025-02-01T00:00:00.000Z",
                "versions": ["0.9.0"]
            }
        },
        "versions": {}
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize");
    assert_eq!(pkg.published_at("1.0.0"), Some("2025-01-10T08:30:00.000Z"));
    assert_eq!(pkg.published_at("unpublished"), None, "object value isn't a string");
}

/// npmmirror answers abbreviated requests with a `time` map covering only
/// the versions it has synced since it started recording publish times.
#[test]
fn dates_every_version_is_false_for_a_partial_map() {
    let mut pkg = package_with_versions("acme", &["1.0.0", "1.1.0"], "1.1.0");
    pkg.time = Some(Arc::new(HashMap::from([(
        "1.1.0".to_string(),
        serde_json::Value::String("2025-01-10T08:30:00.000Z".to_string()),
    )])));

    assert!(!pkg.dates_every_version(), "the map is missing 1.0.0");
    assert!(pkg.is_undated("1.0.0"));
    assert!(!pkg.is_undated("1.1.0"));
}

#[test]
fn dates_every_version_is_true_for_a_complete_map() {
    let mut pkg = package_with_versions("acme", &["1.0.0", "1.1.0"], "1.1.0");
    pkg.time = Some(Arc::new(HashMap::from([
        ("1.0.0".to_string(), serde_json::Value::String("2025-01-01T08:30:00.000Z".to_string())),
        ("1.1.0".to_string(), serde_json::Value::String("2025-01-10T08:30:00.000Z".to_string())),
        ("created".to_string(), serde_json::Value::String("2024-12-01T00:00:00.000Z".to_string())),
    ])));

    assert!(pkg.dates_every_version(), "reserved keys alongside every version are still complete");
}

#[test]
fn dates_every_version_is_false_without_a_map() {
    let pkg = package_with_versions("acme", &["1.0.0"], "1.0.0");

    assert!(!pkg.dates_every_version());
}

/// An empty timestamp is as unusable as an absent one.
#[test]
fn is_undated_counts_an_empty_timestamp_as_absent() {
    let mut pkg = package_with_versions("acme", &["1.0.0"], "1.0.0");
    pkg.time = Some(Arc::new(HashMap::from([(
        "1.0.0".to_string(),
        serde_json::Value::String(String::new()),
    )])));

    assert!(pkg.is_undated("1.0.0"));
    assert!(!pkg.dates_every_version());
}

/// A `latest` whose manifest can't be decoded must be distinguishable
/// from a `latest` pointing at nothing: the version is listed, so the
/// caller reports the parse failure instead of an empty dist-tag.
#[test]
fn latest_decode_error_names_the_version_and_the_parse_failure() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "2.0.0" },
        "versions": {
            "1.0.0": {
                "name": "acme",
                "version": "1.0.0",
                "dist": { "tarball": "https://registry/acme-1.0.0.tgz" }
            },
            "2.0.0": {
                "name": "acme",
                "version": "2.0.0",
                "dist": {
                    "tarball": "https://registry/acme-2.0.0.tgz",
                    "integrity": "not-an-integrity"
                }
            }
        }
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize packument");

    assert!(pkg.versions.contains_key("2.0.0"), "the packument lists the version");
    assert!(pkg.latest().is_none(), "but it cannot be hydrated");

    let (version, error) = pkg.latest_decode_error().expect("latest reports a decode error");
    assert_eq!(version, "2.0.0");
    assert!(error.contains("integrity"), "error names the offending field: {error}");

    assert_eq!(pkg.versions.decode_error("1.0.0"), None, "a decodable version reports nothing");
    assert_eq!(pkg.versions.decode_error("9.9.9"), None, "an absent version reports nothing");
}

/// A dangling tag is not a decode failure, so the caller keeps reporting
/// it as an empty `latest`.
#[test]
fn latest_decode_error_stays_silent_for_a_dangling_tag() {
    let body = r#"{
        "name": "acme",
        "dist-tags": { "latest": "9.9.9" },
        "versions": {}
    }"#;
    let pkg: Package = serde_json::from_str(body).expect("deserialize packument");

    assert!(pkg.latest().is_none());
    assert_eq!(pkg.latest_decode_error(), None);
}
