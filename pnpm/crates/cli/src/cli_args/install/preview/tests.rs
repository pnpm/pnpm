use super::{
    package_changes,
    redact_error,
    redact_reference,
    redact_urls,
};
use pnpm_package_manager::{
    InstallPreviewDiff,
    SnapshotDiff,
};

#[test]
fn redacted_updates_keep_peer_variants_and_duplicate_display_ids() {
    let mut preview = InstallPreviewDiff::default();
    for (token, peer) in [("first", "1.0.0"), ("first", "2.0.0"), ("second", "2.0.0")] {
        preview.lockfile.updated_packages.push(SnapshotDiff {
            id: format!("example@https://example.invalid/pkg.tgz?token={token}(peer@{peer})"),
            added: vec![("dep".to_string(), peer.to_string())],
            removed: Vec::new(),
            updated: Vec::new(),
        });
    }
    redact_urls(&mut preview);
    let report = serde_json::to_value(package_changes(&preview.lockfile)).unwrap();
    let updates = report["updated"].as_array().unwrap();
    assert_eq!(updates.len(), 3);
    for update in updates {
        assert_eq!(update["id"], "example@https://example.invalid/pkg.tgz");
    }
    assert_eq!(updates[0]["added"]["dep"], "1.0.0");
    assert_eq!(updates[1]["added"]["dep"], "2.0.0");
}

#[test]
fn parenthesized_url_secrets_are_not_peer_suffixes() {
    let mut preview = InstallPreviewDiff::default();
    let url = "example@https://example.invalid/pkg.tgz";
    let peer = "example@1.0.0(peer@2.0.0)";
    preview.lockfile.removed_packages = vec![
        format!("{url}?token=(0123456789abcdef0123456789abcdef)"),
        format!("{url}#(peer@1.0.0)"),
        format!("{url}?token=(patch_hash=secret)"),
        peer.to_string(),
    ];
    redact_urls(&mut preview);
    assert_eq!(preview.lockfile.removed_packages, [url, url, url, peer]);
}

#[test]
fn redacts_http_specifiers_without_authority_slashes() {
    let url = "https:user:password@example.invalid/pkg.tgz?token=secret";
    let mut preview = InstallPreviewDiff::default();
    preview.lockfile.importers.push(SnapshotDiff {
        added: vec![("example".to_string(), url.to_string())],
        id: ".".to_string(),
        removed: Vec::new(),
        updated: Vec::new(),
    });
    redact_urls(&mut preview);
    assert_eq!(preview.lockfile.importers[0].added[0].1, "https://example.invalid/pkg.tgz");
    assert_eq!(redact_error(&format!("failed: example@{url}")), "failed: example@[redacted URL]");
}

#[test]
fn http_in_a_local_path_is_not_a_url() {
    for path in [
        "file:./http:fixture",
        "link:vendor(peer@http:fixture)/lib",
        "file:vendor(peer@http:fixture?variant=local)/lib",
        "example@file:vendor(peer@http:fixture)",
        "example@file:vendor(peer@http:fixture)/lib(other@1.0.0)",
        "file:./vendor(test)/http:fixture",
        "example@file:./vendor(test)/http:fixture",
    ] {
        let mut specifier = path.to_string();
        redact_reference(&mut specifier);
        assert_eq!(specifier, path);
    }
}

#[test]
fn redacts_peer_urls_on_local_dependencies() {
    for specifier in
        ["file:packages/lib", "link:./vendor(test)/http:fixture", "example@file:packages/lib"]
    {
        let mut reference = format!(
            "{specifier}(peer@https://user:password@example.invalid/peer.tgz?token=secret)",
        );
        redact_reference(&mut reference);
        assert!(reference.starts_with(specifier));
        assert!(!reference.contains("password") && !reference.contains("secret"), "{reference}");
    }
}

#[test]
fn url_userinfo_is_not_a_package_name() {
    let mut url = "https://user:password@x:8080/pkg.tgz?token=secret".to_string();
    redact_reference(&mut url);
    assert_eq!(url, "https://x:8080/pkg.tgz");
}

#[test]
fn literal_parentheses_in_requested_paths_are_not_peer_bindings() {
    let path = "link:./lib(git://fixture?variant=local)";
    let peer = "file:./lib(peer@https://example.invalid/tarball?variant=local)";
    let mut preview = InstallPreviewDiff::default();
    preview.lockfile.importers.push(SnapshotDiff {
        id: ".".to_string(),
        added: vec![("lib".to_string(), path.to_string())],
        removed: Vec::new(),
        updated: vec![("other".to_string(), peer.to_string(), path.to_string())],
    });
    redact_urls(&mut preview);
    let importer = &preview.lockfile.importers[0];
    assert_eq!(importer.added[0].1, path);
    assert_eq!(importer.updated[0].1, peer);
    assert_eq!(importer.updated[0].2, path);
}

#[test]
fn unbalanced_parentheses_in_peer_urls_cannot_hide_credentials() {
    for tail in ["?token=secret(x", "?token=secret)x", "#secret(", "/(x?token=secret"] {
        let mut reference = format!(
            "example@file:vendor(test)/http:fixture(other@1.0.0(@scope/peer@https://user:password@example.invalid/peer.tgz{tail}))",
        );
        redact_reference(&mut reference);
        assert!(reference.starts_with("example@file:vendor(test)/http:fixture(other@1.0.0(@scope/peer@https://example.invalid/peer.tgz"), "{reference}");
        assert!(!reference.contains("secret"), "{reference}");
    }
}
