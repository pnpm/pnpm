use super::{
    TimeProjection,
    project_abbreviated_meta,
};
use crate::lookup_context::ProjectedArtifact;
use pnpm_registry::Package;
use pretty_assertions::assert_eq;

const INTEGRITY: &str = "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==";

fn package() -> Package {
    serde_json::from_value(serde_json::json!({
        "name": "acme",
        "dist-tags": { "latest": "10.0.0" },
        "modified": "2026-01-01T00:00:00.000Z",
        "versions": {
            "9.0.0": {
                "name": "acme",
                "version": "9.0.0",
                "dist": {
                    "tarball": "https://registry.example/acme/-/acme-9.0.0.tgz",
                    "integrity": INTEGRITY,
                    "unpackedSize": 123,
                },
            },
            "10.0.0": {
                "name": "acme",
                "version": "10.0.0",
                "dist": {
                    "tarball": "https://registry.example/acme/-/acme-10.0.0.tgz",
                    "integrity": INTEGRITY,
                    "revision": 0,
                    "revisions": [{
                        "revision": 0,
                        "tarball": "https://registry.example/acme/-/acme-10.0.0.tgz",
                        "integrity": INTEGRITY,
                    }],
                },
            },
        },
    }))
    .unwrap()
}

#[test]
fn finds_every_published_version_and_no_other() {
    let projection = project_abbreviated_meta(&package(), TimeProjection::Omit);

    assert!(projection.version("9.0.0").is_some(), "{projection:?}");
    assert!(projection.version("10.0.0").is_some(), "{projection:?}");
    assert!(projection.version("9.0.1").is_none(), "{projection:?}");
    assert_eq!(projection.version("9.0.0").unwrap().stats.unpacked_size, Some(123));
}

#[test]
fn keeps_integrities_only_for_versions_with_revisions() {
    let projection = project_abbreviated_meta(&package(), TimeProjection::Omit);

    let plain = &projection.version("9.0.0").unwrap().artifact;
    assert!(matches!(plain, ProjectedArtifact::Unrevisioned { .. }), "{plain:?}");
    assert_eq!(
        plain.to_history().current.tarball.as_deref(),
        Some("https://registry.example/acme/-/acme-9.0.0.tgz"),
    );

    let revisioned = projection
        .version("10.0.0")
        .unwrap()
        .artifact
        .to_history();
    let integrity = Some(INTEGRITY.parse().unwrap());
    assert_eq!(revisioned.current.integrity, integrity);
    assert_eq!(revisioned.revisions.len(), 1);
    assert_eq!(revisioned.revisions[0].integrity, integrity);
}
