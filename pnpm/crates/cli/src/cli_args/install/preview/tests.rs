use super::{
    package_changes,
    redact_error,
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
    assert_eq!(updates[0]["id"], "example@https://example.invalid/pkg.tgz(peer@1.0.0)");
    assert_eq!(updates[1]["id"], "example@https://example.invalid/pkg.tgz(peer@2.0.0)");
    assert_eq!(updates[2]["id"], updates[1]["id"]);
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
    assert_eq!(
        redact_error(&format!("failed: example@{url}")),
        "failed: example@https://example.invalid/pkg.tgz",
    );
}
