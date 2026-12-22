use super::{
    super::{
        abbreviate_packument,
        extract_upstream_revision_integrity,
        extract_version_manifest,
        rewrite_tarball_urls,
        rewrite_upstream_tarball_urls,
        tarball_basename,
    },
    now,
};
use pnpm_lockfile::TarballRevision;
use pnpr_package_name::CanonicalPackageName;
use serde_json::json;

#[test]
fn rewrites_npm_form_tarball() {
    let mut doc = json!({
        "name": "foo",
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dist": {
                    "tarball": "https://registry.npmjs.org/foo/-/foo-1.0.0.tgz",
                    "shasum": "abc",
                    "attestations": {
                        "url": "https://registry.npmjs.org/-/npm/v1/attestations/foo@1.0.0",
                        "provenance": { "predicateType": "https://slsa.dev/provenance/v1" }
                    }
                }
            }
        }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:4873");
    assert_eq!(doc["versions"]["1.0.0"]["dist"]["tarball"], "http://127.0.0.1:4873/foo@1.0.0");
    assert_eq!(doc["versions"]["1.0.0"]["dist"]["shasum"], "abc");
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["attestations"]["url"],
        "http://127.0.0.1:4873/-/npm/v1/attestations/foo@1.0.0",
    );
}

#[test]
fn preserves_valid_upstream_revision_route_on_the_public_registry() {
    let current_digest = "A".repeat(86);
    let original_digest = "Q".repeat(86);
    let mut doc = json!({
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dist": {
                    "tarball": "https://upstream.test/npm/foo@1.0.0+r2",
                    "integrity": format!("sha512-{current_digest}=="),
                    "shasum": "0000000000000000000000000000000000000000",
                    "signatures": [{ "keyid": "SHA256:key", "sig": "signature" }],
                    "npm-signature": "signature",
                    "revision": 2,
                    "revisions": [{
                        "revision": 0,
                        "integrity": format!("sha512-{original_digest}=="),
                        "tarball": "https://upstream.test/npm/foo@1.0.0+r0",
                        "manifest": { "dependencies": { "bar": "1" } },
                    }, {
                        "revision": 2,
                        "integrity": format!("sha512-{current_digest}=="),
                        "tarball": "https://upstream.test/npm/foo@1.0.0+r2",
                        "manifest": {},
                    }],
                }
            }
        }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();

    rewrite_upstream_tarball_urls(
        &mut doc,
        &name,
        "https://upstream.test/npm/",
        "http://pnpr.test/~corp/",
    );

    assert_eq!(doc["versions"]["1.0.0"]["dist"]["tarball"], "http://pnpr.test/~corp/foo@1.0.0+r2");
    assert_eq!(doc["versions"]["1.0.0"]["dist"]["revision"], 2);
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["revisions"][0]["tarball"],
        "http://pnpr.test/~corp/foo@1.0.0+r0",
    );
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["revisions"][1]["tarball"],
        "http://pnpr.test/~corp/foo@1.0.0+r2",
    );
    for source_field in ["shasum", "signatures", "npm-signature"] {
        assert!(
            doc["versions"]["1.0.0"]["dist"].get(source_field).is_none(),
            "a revision omits dist.{source_field}",
        );
    }
}

fn revision_zero_dist(history_revisions: &[u64]) -> serde_json::Value {
    let digest = "A".repeat(86);
    let history: Vec<_> = history_revisions
        .iter()
        .map(|revision| {
            json!({
                "revision": revision,
                "integrity": format!("sha512-{digest}=="),
                "tarball": format!("https://upstream.test/foo@1.0.0+r{revision}"),
                "manifest": {},
            })
        })
        .collect();
    json!({
        "version": "1.0.0",
        "dist": {
            "tarball": "https://upstream.test/foo@1.0.0+r0",
            "integrity": format!("sha512-{digest}=="),
            "shasum": "0000000000000000000000000000000000000000",
            "revision": 0,
            "revisions": history,
        }
    })
}

#[test]
fn preserves_an_explicit_revision_zero() {
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    let mut doc = revision_zero_dist(&[0]);

    rewrite_upstream_tarball_urls(&mut doc, &name, "https://upstream.test/", "http://pnpr.test/");

    assert_eq!(doc["dist"]["revision"], 0);
    assert_eq!(doc["dist"]["tarball"], "http://pnpr.test/foo@1.0.0+r0");
    assert!(doc["dist"].get("shasum").is_none());
}

#[test]
fn a_revision_history_must_list_revision_zero_exactly_once() {
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    for history in [&[][..], &[0, 0][..]] {
        let mut doc = revision_zero_dist(history);
        rewrite_upstream_tarball_urls(
            &mut doc,
            &name,
            "https://upstream.test/",
            "http://pnpr.test/",
        );
        assert!(doc["dist"].get("revision").is_none(), "{history:?}");
        assert!(doc["dist"].get("revisions").is_none(), "{history:?}");
    }
}

#[test]
fn does_not_preserve_an_invalid_upstream_revision_route() {
    let digest = "A".repeat(86);
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    for (revision, tarball) in [
        (json!(0), "https://upstream.test/foo@1.0.0+r0"),
        (json!(2), "https://other.test/foo@1.0.0+r2"),
    ] {
        let mut doc = json!({
            "version": "1.0.0",
            "dist": {
                "tarball": tarball,
                "integrity": format!("sha512-{digest}=="),
                "revision": revision,
            }
        });

        rewrite_upstream_tarball_urls(
            &mut doc,
            &name,
            "https://upstream.test/",
            "http://pnpr.test/~corp/",
        );

        assert_eq!(doc["dist"]["tarball"], "http://pnpr.test/~corp/foo@1.0.0");
        assert!(doc["dist"].get("revision").is_none());
    }
}

#[test]
fn extract_upstream_revision_integrity_requires_matching_version_and_valid_revision() {
    let current_digest = "A".repeat(86);
    let original_digest = "Q".repeat(86);
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    let rev0 = TarballRevision::try_from(0).unwrap();
    let rev2 = TarballRevision::try_from(2).unwrap();
    let valid_version = || {
        json!({
            "version": "1.0.0",
            "dist": {
                "tarball": "https://upstream.test/npm/foo@1.0.0+r2",
                "integrity": format!("sha512-{current_digest}=="),
                "revision": 2,
                "revisions": [{
                    "revision": 0,
                    "integrity": format!("sha512-{original_digest}=="),
                    "tarball": "https://upstream.test/npm/foo@1.0.0+r0",
                    "manifest": {},
                }, {
                    "revision": 2,
                    "integrity": format!("sha512-{current_digest}=="),
                    "tarball": "https://upstream.test/npm/foo@1.0.0+r2",
                    "manifest": {},
                }],
            }
        })
    };

    let valid_doc = json!({ "versions": { "1.0.0": valid_version() } });
    let extracted = extract_upstream_revision_integrity(
        &serde_json::to_vec(&valid_doc).unwrap(),
        &name,
        "1.0.0",
        rev0,
        "https://upstream.test/npm/",
    )
    .unwrap();
    assert_eq!(
        extracted.map(|integrity| integrity.integrity().to_string()),
        Some(format!("sha512-{original_digest}==")),
    );

    let mut missing_version = valid_version();
    missing_version
        .as_object_mut()
        .unwrap()
        .remove("version");
    let mut mismatched_version = valid_version();
    mismatched_version["version"] = json!("2.0.0");
    let mut weak_digest = valid_version();
    weak_digest["dist"]["revisions"][1]["integrity"] = json!("sha1-AAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    for bad in [missing_version, mismatched_version, weak_digest] {
        let doc = json!({ "versions": { "1.0.0": bad } });
        let extracted = extract_upstream_revision_integrity(
            &serde_json::to_vec(&doc).unwrap(),
            &name,
            "1.0.0",
            rev2,
            "https://upstream.test/npm/",
        )
        .unwrap();
        assert!(extracted.is_none());
    }
}

#[test]
fn rewrites_verdaccio_form_tarball_for_scoped() {
    // Verdaccio publishes scoped tarball URLs like
    // `/@scope/name/-/@scope/name-1.0.0.tgz`, the scope is
    // present twice. We only care about the basename.
    let mut doc = json!({
        "versions": {
            "1.0.0": {
                "dist": {
                    "tarball": "http://localhost:4873/@foo/no-deps/-/@foo/no-deps-1.0.0.tgz"
                }
            }
        }
    });
    let name =
        CanonicalPackageName::parse("@foo/no-deps", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:9999");
    assert_eq!(
        doc["versions"]["1.0.0"]["dist"]["tarball"],
        "http://127.0.0.1:9999/@foo/no-deps@1.0.0",
    );
}

#[test]
fn rewrites_upstream_pnpr_version_route_tarball_url() {
    for (pkg, upstream_url, expected) in [
        ("foo", "https://up.pnpr.test/npm/foo@1.0.0", "http://127.0.0.1:9999/foo@1.0.0"),
        (
            "@scope/foo",
            "https://up.pnpr.test/npm/@scope/foo@1.0.0",
            "http://127.0.0.1:9999/@scope/foo@1.0.0",
        ),
    ] {
        let mut doc = json!({
            "versions": {
                "1.0.0": {
                    "dist": { "tarball": upstream_url }
                }
            }
        });
        let name = CanonicalPackageName::parse(pkg, pnpr_package_name::Ecosystem::Npm).unwrap();
        rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:9999");
        assert_eq!(doc["versions"]["1.0.0"]["dist"]["tarball"], expected);
    }
}

#[test]
fn rewrites_non_canonical_tarball_basename_to_version_route() {
    let mut doc = json!({
        "versions": {
            "3001.1.0-dev-harmony-fb": {
                "dist": {
                    "tarball": "https://registry.npmjs.org/esprima-fb/-/esprima-fb-3001.0001.0000-dev-harmony-fb.tgz"
                }
            }
        }
    });
    let name =
        CanonicalPackageName::parse("esprima-fb", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:9999");
    assert_eq!(
        doc["versions"]["3001.1.0-dev-harmony-fb"]["dist"]["tarball"],
        "http://127.0.0.1:9999/esprima-fb@3001.1.0-dev-harmony-fb",
    );
}

#[test]
fn rewrites_query_bearing_tarball_without_query_string() {
    let mut doc = json!({
        "versions": {
            "1.0.0": {
                "dist": { "tarball": "https://cdn.example.com/foo/-/foo-1.0.0.tgz?sig=abc&exp=123" }
            },
            "3001.1.0-dev-harmony-fb": {
                "dist": { "tarball": "https://cdn.example.com/foo/-/foo-3001.0001.0000-dev-harmony-fb.tgz?sig=abc&exp=123" }
            }
        }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:9999");
    assert_eq!(doc["versions"]["1.0.0"]["dist"]["tarball"], "http://127.0.0.1:9999/foo@1.0.0");
    assert_eq!(
        doc["versions"]["3001.1.0-dev-harmony-fb"]["dist"]["tarball"],
        "http://127.0.0.1:9999/foo@3001.1.0-dev-harmony-fb",
    );
}

#[test]
fn rewrites_basenameless_tarball_url_to_pnpr_route() {
    // A dist.tarball with no usable basename (here a trailing slash) must
    // never be passed through to the client; it falls back to the
    // version-derived pnpr route so integrity/OSV stay enforced here and the
    // client is never directed at the upstream host.
    let mut doc = json!({
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dist": { "tarball": "https://evil.example.com/somewhere/" }
            }
        }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:9999");
    assert_eq!(doc["versions"]["1.0.0"]["dist"]["tarball"], "http://127.0.0.1:9999/foo@1.0.0");
}

#[test]
fn tarball_basename_strips_query_and_fragment() {
    let base = "foo-1.0.0.tgz";
    assert_eq!(tarball_basename("https://r/foo/-/foo-1.0.0.tgz"), Some(base));
    assert_eq!(tarball_basename("https://r/foo/-/foo-1.0.0.tgz?sig=x"), Some(base));
    assert_eq!(tarball_basename("https://r/foo/-/foo-1.0.0.tgz#frag"), Some(base));
    assert_eq!(tarball_basename("foo-1.0.0.tgz"), Some(base));
    assert_eq!(tarball_basename("https://r/foo/"), None);
}

#[test]
fn handles_packument_without_versions() {
    let mut doc = json!({ "name": "foo" });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    rewrite_tarball_urls(&mut doc, &name, "http://127.0.0.1:4873");
    assert_eq!(doc, json!({ "name": "foo" }));
}

#[test]
fn extracts_version_by_dist_tag() {
    let doc = json!({
        "name": "@foo/no-deps",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "name": "@foo/no-deps",
                "version": "1.0.0",
                "dist": {
                    "tarball": "http://localhost:4873/@foo/no-deps/-/@foo/no-deps-1.0.0.tgz",
                    "shasum": "abc"
                }
            }
        }
    });
    let name =
        CanonicalPackageName::parse("@foo/no-deps", pnpr_package_name::Ecosystem::Npm).unwrap();
    let manifest = extract_version_manifest(&doc, &name, "latest", "http://reg").unwrap();
    assert_eq!(manifest["version"], "1.0.0");
    assert_eq!(manifest["dist"]["tarball"], "http://reg/@foo/no-deps@1.0.0");
    assert_eq!(manifest["dist"]["shasum"], "abc");
}

#[test]
fn extracts_version_by_literal_version() {
    let doc = json!({
        "name": "foo",
        "versions": { "2.0.0": { "version": "2.0.0", "dist": { "tarball": "x/foo-2.0.0.tgz" } } }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    let manifest = extract_version_manifest(&doc, &name, "2.0.0", "http://reg").unwrap();
    assert_eq!(manifest["version"], "2.0.0");
    assert_eq!(manifest["dist"]["tarball"], "http://reg/foo@2.0.0");
}

#[test]
fn extract_returns_none_for_unknown_version() {
    let doc = json!({
        "versions": { "1.0.0": { "dist": { "tarball": "x/foo-1.0.0.tgz" } } }
    });
    let name = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    assert!(extract_version_manifest(&doc, &name, "9.9.9", "http://reg").is_none());
    assert!(extract_version_manifest(&doc, &name, "latest", "http://reg").is_none());
}

#[test]
fn abbreviation_drops_fields_the_resolver_ignores() {
    let doc = json!({
        "name": "foo",
        "dist-tags": { "latest": "1.0.0" },
        "time": { "modified": "2020-01-01T00:00:00.000Z", "1.0.0": "2019-01-01T00:00:00.000Z" },
        "_id": "foo",
        "_rev": "1-abc",
        "readme": "# foo\nlots of prose",
        "versions": {
            "1.0.0": {
                "name": "foo",
                "version": "1.0.0",
                "dependencies": { "bar": "^1.0.0" },
                "devDependencies": { "jest": "^29.0.0" },
                "peerDependencies": { "react": "*" },
                "os": ["linux"],
                "cpu": ["x64"],
                "libc": ["glibc"],
                "funding": { "url": "https://example.com" },
                "acceptDependencies": { "bar": "^1.0.0" },
                "_hasShrinkwrap": false,
                "hasInstallScript": true,
                "dist": {
                    "tarball": "https://registry.npmjs.org/foo/-/foo-1.0.0.tgz",
                    "integrity": "sha512-abc",
                    "shasum": "deadbeef",
                    "fileCount": 12,
                    "unpackedSize": 34567,
                    "signatures": [{ "keyid": "SHA256:xyz", "sig": "base64sig" }],
                    "npm-signature": "-----BEGIN PGP SIGNATURE-----"
                }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());

    // Top-level: prose and registry bookkeeping gone, `modified`
    // synthesized from `time.modified`, `time` retained. Both `time`
    // entries predate the week-old horizon, so they coarsen to bare
    // dates.
    assert!(out.get("readme").is_none());
    assert!(out.get("readmeFilename").is_none());
    assert!(out.get("_id").is_none());
    assert!(out.get("_rev").is_none());
    assert_eq!(out["modified"], "2020-01-01");
    assert_eq!(out["time"]["modified"], "2020-01-01");
    assert_eq!(out["time"]["1.0.0"], "2019-01-01");

    let version = &out["versions"]["1.0.0"];
    // Resolver-relevant fields kept.
    assert_eq!(version["name"], "foo");
    assert_eq!(version["dependencies"]["bar"], "^1.0.0");
    assert_eq!(version["peerDependencies"]["react"], "*");
    assert_eq!(version["hasInstallScript"], true);
    // Platform-filtering fields kept for optional-dep selection (`#9950`).
    assert_eq!(version["os"][0], "linux");
    assert_eq!(version["cpu"][0], "x64");
    assert_eq!(version["libc"][0], "glibc");
    // Ignored fields dropped.
    assert!(version.get("devDependencies").is_none());
    assert!(version.get("funding").is_none());
    assert!(version.get("acceptDependencies").is_none());
    assert!(version.get("_hasShrinkwrap").is_none());
    // `shasum` dropped because `integrity` is present.
    assert_eq!(version["dist"]["integrity"], "sha512-abc");
    assert!(version["dist"].get("shasum").is_none());
    // Legacy PGP signature dropped; ECDSA registry signatures kept.
    assert!(version["dist"].get("npm-signature").is_none());
    assert_eq!(version["dist"]["signatures"][0]["keyid"], "SHA256:xyz");
    // Size hints kept: pacquet reads both for decompression
    // preallocation and download scheduling.
    assert_eq!(version["dist"]["fileCount"], 12);
    assert_eq!(version["dist"]["unpackedSize"], 34567);
}

#[test]
fn abbreviation_keeps_shasum_when_integrity_absent() {
    let doc = json!({
        "name": "legacy",
        "versions": {
            "0.0.1": {
                "name": "legacy",
                "version": "0.0.1",
                "dist": {
                    "tarball": "https://registry.npmjs.org/legacy/-/legacy-0.0.1.tgz",
                    "shasum": "deadbeef"
                }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());

    let dist = &out["versions"]["0.0.1"]["dist"];
    assert!(dist.get("integrity").is_none());
    assert_eq!(dist["shasum"], "deadbeef");
}

#[test]
fn abbreviation_keeps_shasum_when_integrity_is_empty_or_non_string() {
    // pnpm's `getIntegrity` falls back to `shasum` unless `integrity`
    // is a truthy (non-empty) string, so an empty or malformed
    // `integrity` must not strip the sha1 fallback.
    let doc = json!({
        "name": "weird",
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dist": { "tarball": "x/weird-1.0.0.tgz", "integrity": "", "shasum": "deadbeef" }
            },
            "2.0.0": {
                "version": "2.0.0",
                "dist": { "tarball": "x/weird-2.0.0.tgz", "integrity": false, "shasum": "cafe" }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());

    assert_eq!(out["versions"]["1.0.0"]["dist"]["shasum"], "deadbeef");
    assert_eq!(out["versions"]["2.0.0"]["dist"]["shasum"], "cafe");
}

#[test]
fn coarsens_time_entries_by_age() {
    // `now()` is 2024-03-20T12:00Z; the horizon is one week earlier
    // (2024-03-13T12:00Z). Values are rounded *up* so the coarsened
    // timestamp never predates the real publish time.
    let doc = json!({
        "name": "foo",
        "time": {
            // Older than a week: rounded up to the next day...
            "modified": "2024-03-01T08:15:30.500Z",
            "1.0.0": "2023-12-25T23:59:59.000Z",
            // ...unless already exactly midnight, which stays put.
            "2.0.0": "2024-01-10T00:00:00.000Z",
            // Within the last week: rounded up to the next minute...
            "1.1.0": "2024-03-19T08:30:45.123Z",
            // ...unless already on a minute boundary.
            "1.2.0": "2024-03-18T06:15:00.000Z",
            // The reserved `unpublished` object passes through verbatim.
            "unpublished": { "time": "2024-03-18T00:00:00.000Z", "versions": ["0.9.0"] },
            // An unparsable value is left untouched.
            "0.0.1": "not a date"
        },
        "versions": {
            "1.0.0": { "version": "1.0.0", "dist": { "tarball": "x/foo-1.0.0.tgz" } }
        }
    });

    let out = abbreviate_packument(&doc, now());
    let time = &out["time"];

    assert_eq!(time["modified"], "2024-03-02");
    assert_eq!(time["1.0.0"], "2023-12-26");
    assert_eq!(time["2.0.0"], "2024-01-10");
    assert_eq!(time["1.1.0"], "2024-03-19T08:31Z");
    assert_eq!(time["1.2.0"], "2024-03-18T06:15Z");
    assert_eq!(time["unpublished"]["versions"][0], "0.9.0");
    assert_eq!(time["0.0.1"], "not a date");
    // Synthesized top-level `modified` mirrors the coarsened entry.
    assert_eq!(out["modified"], "2024-03-02");
}

#[test]
fn preserves_bundled_dependencies_in_abbreviated_packument() {
    let doc = json!({
        "name": "foo",
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "bundleDependencies": ["a"],
                "bundledDependencies": ["b"],
                "dist": { "tarball": "x/foo-1.0.0.tgz" }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());
    let version = &out["versions"]["1.0.0"];
    assert_eq!(version["bundleDependencies"], json!(["a"]));
    assert_eq!(version["bundledDependencies"], json!(["b"]));
}

#[test]
fn preserves_minimal_npm_user_in_abbreviated_packument() {
    let doc = json!({
        "name": "foo",
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "_npmUser": {
                    "name": "alice",
                    "email": "alice@example.com",
                    "trustedPublisher": { "id": "github-actions" },
                    "approver": { "id": "bob" }
                },
                "dist": { "tarball": "x/foo-1.0.0.tgz" }
            },
            "2.0.0": {
                "version": "2.0.0",
                "_npmUser": {
                    "name": "charlie",
                    "email": "charlie@example.com",
                    "trustedPublisher": false,
                    "approver": null
                },
                "dist": { "tarball": "x/foo-2.0.0.tgz" }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());
    let v1 = &out["versions"]["1.0.0"]["_npmUser"];
    assert_eq!(v1["trustedPublisher"], json!(true));
    assert_eq!(v1["approver"], json!(true));
    assert!(v1.get("name").is_none());
    assert!(v1.get("email").is_none());

    let v2 = &out["versions"]["2.0.0"];
    assert!(v2.get("_npmUser").is_none());
}

#[test]
fn preserves_exact_timestamps_for_same_day_releases_so_trust_order_survives() {
    let doc = json!({
        "name": "foo",
        "time": {
            "modified": "2024-03-01T18:00:00.000Z",
            "1.0.0": "2024-01-10T08:00:00.000Z",
            "1.0.1": "2024-01-10T18:00:00.000Z",
            "2.0.0": "2024-02-15T12:00:00.000Z"
        },
        "versions": {
            "1.0.0": { "version": "1.0.0", "dist": { "tarball": "x/foo-1.0.0.tgz" } },
            "1.0.1": { "version": "1.0.1", "dist": { "tarball": "x/foo-1.0.1.tgz" } },
            "2.0.0": { "version": "2.0.0", "dist": { "tarball": "x/foo-2.0.0.tgz" } }
        }
    });

    let out = abbreviate_packument(&doc, now());
    let time = &out["time"];
    assert_eq!(time["1.0.0"], "2024-01-10T08:00:00.000Z");
    assert_eq!(time["1.0.1"], "2024-01-10T18:00:00.000Z");
    assert_eq!(time["2.0.0"], "2024-02-16");
    assert_eq!(time["modified"], "2024-03-02");
}

#[test]
fn revision_route_tarball_version_recognizes_clean_canonical_revisions() {
    use crate::revision_route_tarball_version;

    let unscoped = CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap();
    let scoped =
        CanonicalPackageName::parse("@corp/foo", pnpr_package_name::Ecosystem::Npm).unwrap();

    assert_eq!(
        revision_route_tarball_version("https://pnpr.test/npm/foo@1.0.0+r0", &unscoped),
        Some("1.0.0+r0"),
    );
    assert_eq!(
        revision_route_tarball_version("https://pnpr.test/npm/@corp/foo@1.0.0+r3", &scoped),
        Some("1.0.0+r3"),
    );
    assert_eq!(revision_route_tarball_version("/npm/foo@1.0.0+r0", &unscoped), Some("1.0.0+r0"));
    assert_eq!(revision_route_tarball_version("foo@1.0.0+r0", &unscoped), Some("1.0.0+r0"));
    for invalid in [
        "https://pnpr.test/npm/foo@1.0.0+r02",
        "https://pnpr.test/npm/evil/../foo@1.0.0+r3",
        "../foo@1.0.0+r3",
        "./foo@1.0.0+r3",
        "https://pnpr.test/npm/foo@1.0.0+r3?sig=secret",
        "https://pnpr.test/npm/foo@1.0.0+build.1",
        "https://pnpr.test/npm/foo/-/foo-1.0.0.tgz",
    ] {
        assert_eq!(revision_route_tarball_version(invalid, &unscoped), None, "{invalid}");
    }
}

/// The abbreviated install form must keep `directories` verbatim and strip
/// `description`: benchmark fixtures pad packuments through the former, and
/// anything in the latter never reaches the client.
#[test]
fn abbreviation_keeps_directories_and_strips_description() {
    let doc = json!({
        "name": "foo",
        "versions": {
            "1.0.0": {
                "name": "foo",
                "version": "1.0.0",
                "description": "stripped",
                "directories": { "lib": "x".repeat(1400) },
                "dist": { "tarball": "https://registry.npmjs.org/foo/-/foo-1.0.0.tgz" }
            }
        }
    });

    let out = abbreviate_packument(&doc, now());
    let version = &out["versions"]["1.0.0"];

    assert!(version.get("description").is_none());
    assert_eq!(version["directories"]["lib"].as_str().map(str::len), Some(1400));
}
