use super::{
    DependencyGroup,
    OutdatedCandidate,
    OutdatedQuery,
    TargetVersion,
    current_versions_from_importer,
    outdated_target,
};
use pnpm_lockfile::Lockfile;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use text_block_macros::text_block;

#[test]
fn outdated_compares_registry_tool_versions_and_displays_the_published_tags() {
    let lockfile: Lockfile = serde_saphyr::from_str(text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    devDependencies:"
        "      tool:"
        "        specifier: aqua:acme/tool@26.x"
        "        version: aqua:acme/tool@26.2"
    })
    .unwrap();
    let query = OutdatedQuery {
        target_version: TargetVersion::Latest,
        include_direct: &[DependencyGroup::Dev],
        match_names: None,
        ignore_names: None,
        include_deprecated: false,
        full_metadata: false,
        apply_trust_policy: false,
        follow_prerelease_channels: false,
    };
    let versions = current_versions_from_importer(Some(&lockfile), ".", query.include_direct);
    let select = |target: &str| {
        let candidate = OutdatedCandidate {
            alias: "tool",
            group: DependencyGroup::Dev,
            bare_specifier: "aqua:acme/tool@26.x",
            current: versions["tool"].clone().unwrap(),
            is_engine: false,
        };
        let manifest = Arc::new(serde_json::json!({"version": target}));
        outdated_target(&query, ".", candidate, &manifest, ("tool", "aqua:acme/tool@26.x"))
    };
    assert!(select("26.2.0").is_none());
    let package = select("26.10").unwrap();
    assert_eq!(package.current_str(), "26.2");
    assert_eq!(package.target_str(), "26.10");
}
