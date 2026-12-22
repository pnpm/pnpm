use std::sync::Arc;

use mockito::{
    Matcher,
    Server,
    ServerGuard,
};
use pnpm_lockfile::{
    BinaryArchive,
    LockfileResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LatestQuery,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use text_block_macros::text_block_fnl;

use super::ToolRegistryResolver;

mod github_tag;

const DIGEST: &str = "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

const ENTRY: &str = text_block_fnl! {
    "packages:"
    "  - type: github_release"
    "    repo_owner: acme"
    "    repo_name: tool"
    "    asset: tool-{{.OS}}-{{.Arch}}"
    "    format: raw"
};

fn asset(server: &ServerGuard, name: &str, digest: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "browser_download_url": format!("{}/download/{name}", server.url()),
        "digest": digest,
    })
}

fn platform_assets(server: &ServerGuard, digest: Option<&str>) -> Vec<serde_json::Value> {
    ["linux-amd64", "linux-arm64", "darwin-amd64", "darwin-arm64", "windows-amd64.exe"]
        .iter()
        .map(|platform| asset(server, &format!("tool-{platform}"), digest))
        .collect()
}

/// Serve the registry at two revisions, the entry of `acme/tool` at both,
/// and `releases` as that repository's releases. Returns the mock of the
/// entry at the older revision.
async fn serve(
    server: &mut ServerGuard,
    entry: &str,
    releases: serde_json::Value,
) -> mockito::Mock {
    let registry = serde_json::json!([
        {"tag_name": "v4.2.0", "published_at": "2026-03-01T00:00:00Z"},
        {"tag_name": "v4.1.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    let page = Matcher::Regex("page=1$".to_string());
    server
        .mock("GET", "/repos/aquaproj/aqua-registry/releases")
        .match_query(page.clone())
        .with_body(registry.to_string())
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(page)
        .with_body(releases.to_string())
        .create_async()
        .await;
    server
        .mock("GET", "/registry/v4.2.0/pkgs/acme/tool/registry.yaml")
        .with_body(entry)
        .create_async()
        .await;
    server
        .mock("GET", "/registry/v4.1.0/pkgs/acme/tool/registry.yaml")
        .with_body(entry)
        .create_async()
        .await
}

fn resolver(server: &ServerGuard) -> ToolRegistryResolver {
    let registry = format!("{}/registry", server.url());
    ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::FromEnv,
    )
    .with_sources(&server.url(), &registry)
}

fn wanted(specifier: &str) -> WantedDependency {
    WantedDependency {
        alias: Some("tool".to_string()),
        bare_specifier: Some(specifier.to_string()),
        ..WantedDependency::default()
    }
}

async fn resolve(server: &ServerGuard, specifier: &str, opts: &ResolveOptions) -> ResolveResult {
    resolver(server)
        .resolve(&wanted(specifier), opts)
        .await
        .unwrap()
        .unwrap()
}

async fn failure(server: &ServerGuard, specifier: &str, opts: &ResolveOptions) -> String {
    resolver(server)
        .resolve(&wanted(specifier), opts)
        .await
        .unwrap_err()
        .to_string()
}

fn two_releases(server: &ServerGuard) -> serde_json::Value {
    serde_json::json!([
        {
            "tag_name": "v1.3.0",
            "published_at": "2026-02-15T00:00:00Z",
            "assets": platform_assets(server, Some(DIGEST)),
        },
        {
            "tag_name": "v1.2.0",
            "published_at": "2025-12-01T00:00:00Z",
            "assets": platform_assets(server, Some(DIGEST)),
        },
    ])
}

#[tokio::test]
async fn a_range_resolves_to_the_newest_release_with_a_hash_for_every_platform() {
    let mut server = Server::new_async().await;
    let releases = two_releases(&server);
    serve(&mut server, ENTRY, releases).await;
    let result = resolve(&server, "aqua:acme/tool@^1.0.0", &ResolveOptions::default()).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.3.0");
    assert_eq!(result.alias.as_deref(), Some("tool"));
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("aqua:acme/tool@^1.0.0"));
    assert_eq!(result.package.published_at.as_deref(), Some("2026-02-15T00:00:00Z"));
    let manifest = result.package.manifest.unwrap();
    assert_eq!(manifest["name"], "tool");
    assert_eq!(manifest["version"], "1.3.0");
    assert!(manifest["bin"]["tool"].is_string(), "{manifest}");
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    assert_eq!(variations.variants.len(), 5);
    for variant in &variations.variants {
        let LockfileResolution::Binary(binary) = &variant.resolution else {
            panic!("a variant is a binary resolution");
        };
        assert_eq!(binary.archive, BinaryArchive::File);
        assert!(binary.url.contains("/download/tool-"), "{}", binary.url);
        assert!(binary.integrity.to_string().starts_with("sha256-"));
    }
}

#[tokio::test]
async fn a_release_newer_than_the_cutoff_is_passed_over() {
    let mut server = Server::new_async().await;
    let releases = two_releases(&server);
    serve(&mut server, ENTRY, releases).await;
    let mut opts = ResolveOptions::default();
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    let result = resolve(&server, "aqua:acme/tool@^1.0.0", &opts).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2.0");
    let message = failure(&server, "aqua:acme/tool@^1.3.0", &opts).await;
    assert!(
        message.contains("acme/tool 1.3.0 matches ^1.3.0 but was released too recently"),
        "{message}",
    );
}

#[tokio::test]
async fn the_registry_is_read_at_a_revision_the_cutoff_allows() {
    let mut server = Server::new_async().await;
    let releases = two_releases(&server);
    let old = serve(&mut server, ENTRY, releases).await;
    let mut opts = ResolveOptions::default();
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    resolve(&server, "aqua:acme/tool@1.2.0", &opts).await;
    old.assert_async().await;
}

#[tokio::test]
async fn a_selector_no_release_matches_is_an_error() {
    let mut server = Server::new_async().await;
    let releases = two_releases(&server);
    serve(&mut server, ENTRY, releases).await;
    let message = failure(&server, "aqua:acme/tool@^2.0.0", &ResolveOptions::default()).await;
    assert_eq!(message, "No release of acme/tool matches ^2.0.0");
    let prereleases = serde_json::json!([{"tag_name": "v3.0.0-rc.1"}]);
    let mut server = Server::new_async().await;
    serve(&mut server, ENTRY, prereleases).await;
    let message = failure(&server, "aqua:acme/tool", &ResolveOptions::default()).await;
    assert_eq!(message, "No release of acme/tool matches latest");
}

#[tokio::test]
async fn every_platform_download_is_hashed_when_the_release_reports_no_digest() {
    let mut server = Server::new_async().await;
    let releases =
        serde_json::json!([{"tag_name": "v1.0.0", "assets": platform_assets(&server, None)}]);
    serve(&mut server, ENTRY, releases).await;
    let downloads = server
        .mock("GET", Matcher::Regex("^/download/tool-".to_string()))
        .with_body("test")
        .expect(5)
        .create_async()
        .await;
    let result = resolve(&server, "aqua:acme/tool", &ResolveOptions::default()).await;
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    downloads.assert_async().await;
    assert_eq!(variations.variants.len(), 5);
    assert_eq!(
        variations.variants[0].resolution
            .integrity()
            .unwrap()
            .to_string(),
        "sha256-n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=",
    );
}

#[tokio::test]
async fn resolution_targets_limit_hashing_and_required_targets_must_exist() {
    let mut server = Server::new_async().await;
    let releases =
        serde_json::json!([{"tag_name": "v1.0.0", "assets": platform_assets(&server, None)}]);
    serve(&mut server, ENTRY, releases).await;
    let archive = server
        .mock("GET", "/download/tool-darwin-arm64")
        .with_body("test")
        .expect(1)
        .create_async()
        .await;
    let target =
        pnpm_lockfile::PlatformSelector { os: "darwin".into(), cpu: "arm64".into(), libc: None };
    let selected = resolver(&server).with_platforms(Some(vec![target.clone()]), vec![target]);
    let result = selected
        .resolve(&wanted("aqua:acme/tool"), &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    let LockfileResolution::Variations(variants) = result.resolution else {
        panic!("expected tool variants")
    };
    assert_eq!(variants.variants.len(), 1);
    archive.assert_async().await;

    let missing =
        pnpm_lockfile::PlatformSelector { os: "freebsd".into(), cpu: "x64".into(), libc: None };
    let error = resolver(&server)
        .with_platforms(Some(vec![missing.clone()]), vec![missing.clone()])
        .resolve(&wanted("aqua:acme/tool"), &ResolveOptions::default())
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "acme/tool 1.0.0 has no download for required platform freebsd-x64",
    );

    let spec = pnpm_tool_protocol::RegistryToolRequest::parse("aqua:acme/tool").unwrap();
    let error = resolver(&server)
        .with_platforms(Some(vec![missing.clone()]), vec![missing])
        .selected_version(&spec, None, None)
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "acme/tool 1.0.0 has no download for required platform freebsd-x64",
    );
}

#[tokio::test]
async fn a_tool_pnpm_cannot_install_is_an_error_that_names_the_reason() {
    let mut server = Server::new_async().await;
    let entry = "packages:\n  - type: go_install\n    repo_owner: acme\n    repo_name: tool\n";
    let releases = two_releases(&server);
    serve(&mut server, entry, releases).await;
    let message = failure(&server, "aqua:acme/tool", &ResolveOptions::default()).await;
    assert_eq!(
        message,
        "acme/tool 1.3.0 cannot be installed: tools of type go_install are not supported",
    );
}

#[tokio::test]
async fn a_release_without_the_files_the_entry_names_is_an_error() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([{"tag_name": "v1.0.0", "assets": []}]);
    serve(&mut server, ENTRY, releases).await;
    let message = failure(&server, "aqua:acme/tool", &ResolveOptions::default()).await;
    assert!(message.contains("has no download pnpm can verify"), "{message}");
}

#[tokio::test]
async fn a_specifier_that_names_no_registry_tool_is_left_to_other_resolvers() {
    let server = Server::new_async().await;
    for specifier in ["tool:24", "tool:acme/tool@1", "^1.0.0", "npm:acme@1"] {
        let result =
            resolver(&server).resolve(&wanted(specifier), &ResolveOptions::default()).await;
        assert!(result.unwrap().is_none(), "{specifier}");
    }
    // A Node.js release channel has a slash in it, as an aqua name does.
    let node = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("tool:rc/24.1.0".to_string()),
        ..WantedDependency::default()
    };
    let result = resolver(&server).resolve(&node, &ResolveOptions::default()).await;
    assert!(result.unwrap().is_none());
}

#[tokio::test]
async fn changed_coverage_refreshes_downloads_at_the_locked_version() {
    let mut server = Server::new_async().await;
    let patches: Vec<_> = (1..=pnpm_github_releases::PAGE_SIZE)
        .map(|patch| serde_json::json!({"tag_name": format!("v1.2.{patch}")}))
        .collect();
    serve(&mut server, ENTRY, serde_json::Value::Array(patches)).await;
    let locked = serde_json::json!([
        {"tag_name": "v1.2", "assets": platform_assets(&server, Some(DIGEST))},
    ]);
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Regex("page=2$".to_string()))
        .with_body(locked.to_string())
        .create_async()
        .await;
    assert_refreshes_locked_version(&server, "1.2", "^1.0.0").await;
}

#[tokio::test]
async fn coverage_refresh_uses_the_same_release_as_the_original_range() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v1.2.0", "assets": platform_assets(&server, Some(DIGEST))},
        {"tag_name": "1.2.0"},
    ]);
    serve(&mut server, ENTRY, releases).await;
    assert_refreshes_locked_version(&server, "1.2.0", "^1.0.0").await;
}

#[tokio::test]
async fn coverage_refresh_keeps_a_release_reclassified_as_prerelease() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v1.2", "prerelease": true, "assets": platform_assets(&server, Some(DIGEST))},
    ]);
    serve(&mut server, ENTRY, releases).await;
    assert_refreshes_locked_version(&server, "1.2", "latest").await;
}

#[tokio::test]
async fn coverage_refresh_compares_both_tags_beyond_the_page_limit() {
    let mut server = Server::new_async().await;
    serve_newer_pages(&mut server).await;
    for tag in ["v1.2", "1.2"] {
        let assets = if tag == "1.2" { platform_assets(&server, Some(DIGEST)) } else { Vec::new() };
        server
            .mock("GET", format!("/repos/acme/tool/releases/tags/{tag}").as_str())
            .with_body(serde_json::json!({"tag_name": tag, "assets": assets}).to_string())
            .create_async()
            .await;
    }
    assert_refreshes_locked_version(&server, "1.2", "^1.0.0").await;
}

#[tokio::test]
async fn a_fresh_pin_uses_either_available_tag_but_a_refresh_requires_both_lookups() {
    for (available, failed) in [("v1.2", "1.2"), ("1.2", "v1.2")] {
        let mut server = Server::new_async().await;
        serve_newer_pages(&mut server).await;
        let release = serde_json::json!({"tag_name": available, "assets": platform_assets(&server, Some(DIGEST))});
        let path = format!("/repos/acme/tool/releases/tags/{available}");
        server
            .mock("GET", path.as_str())
            .with_body(release.to_string())
            .create_async()
            .await;
        let path = format!("/repos/acme/tool/releases/tags/{failed}");
        server
            .mock("GET", path.as_str())
            .with_status(403)
            .create_async()
            .await;
        let result = resolve(&server, "aqua:acme/tool@=1.2", &ResolveOptions::default()).await;
        assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2");

        let error = resolver(&server)
            .with_variant_refresh(true)
            .resolve(&wanted("aqua:acme/tool@^1.0.0"), &locked_tool("1.2"))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("403"), "{error}");
    }
}

#[tokio::test]
async fn coverage_refresh_uses_the_locked_download_to_distinguish_duplicate_tags() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "1.2"},
        {"tag_name": "v1.2", "assets": platform_assets(&server, Some(DIGEST))},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let original = resolve(&server, "aqua:acme/tool@v1.2", &ResolveOptions::default()).await;
    let mut opts = locked_tool("1.2");
    opts.refresh.current_pkg.as_mut().unwrap().resolution = original.resolution.clone();
    let result = resolver(&server)
        .with_variant_refresh(true)
        .resolve(&wanted("aqua:acme/tool@1.x"), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.resolution, original.resolution);
}

#[tokio::test]
async fn coverage_refresh_matches_an_http_template_against_the_locked_url() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "1.2"},
        {"tag_name": "v1.2", "assets": platform_assets(&server, Some(DIGEST))},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let original = resolve(&server, "aqua:acme/tool@v1.2", &ResolveOptions::default()).await;
    let mut resolution = original.resolution;
    let LockfileResolution::Variations(variants) = &mut resolution else {
        panic!("expected variants")
    };
    for variant in &mut variants.variants {
        let LockfileResolution::Binary(binary) = &mut variant.resolution else {
            panic!("expected binary")
        };
        binary.url = "https://example.com/v1.2/tool".to_string();
    }
    let entry = crate::entry::Entry::parse(
        r#"packages:
  - type: http
    repo_owner: acme
    repo_name: tool
    format: raw
    url: https://example.com/{{.Version}}/tool
    version_constraint: Version == "v1.2"
    version_overrides:
      - version_constraint: "true"
        url: invalid
"#,
    )
    .unwrap();
    assert_locked_tag(&server, &resolution, &entry).await;

    let LockfileResolution::Variations(variants) = &mut resolution else {
        panic!("expected variants")
    };
    variants.variants.retain(|variant| variant.targets[0].os == "darwin");
    assert_eq!(variants.variants.len(), 2);
    let arm = variants.variants
        .iter_mut()
        .find(|variant| variant.targets[0].cpu == "arm64")
        .unwrap();
    let LockfileResolution::Binary(binary) = &mut arm.resolution else { panic!("expected binary") };
    binary.url = "https://example.com/shared".to_string();
    let entry = crate::entry::Entry::parse(
        "packages:
  - type: http
    repo_owner: acme
    repo_name: tool
    format: raw
    url: https://example.com/{{.Version}}/tool
    overrides:
      - goos: linux
        type: cargo
      - goos: windows
        type: cargo
      - goarch: arm64
        url: https://example.com/shared
",
    )
    .unwrap();
    assert_locked_tag(&server, &resolution, &entry).await;
}

async fn assert_locked_tag(
    server: &ServerGuard,
    resolution: &LockfileResolution,
    entry: &crate::entry::Entry,
) {
    let spec = crate::spec::ToolSpec::parse("aqua:acme/tool@1.x").unwrap();
    let locked = super::releases::Locked::new(resolution, "1.2");
    let (release, _) = resolver(server)
        .release_matching(&spec, entry, None, Some(locked))
        .await
        .unwrap();
    assert_eq!(release.tag, "v1.2");
}

#[tokio::test]
async fn a_full_version_refresh_stops_after_the_first_eligible_tag() {
    let mut server = Server::new_async().await;
    serve_newer_pages(&mut server).await;
    let release =
        serde_json::json!({"tag_name": "v1.2.3", "assets": platform_assets(&server, Some(DIGEST))});
    server
        .mock("GET", "/repos/acme/tool/releases/tags/v1.2.3")
        .with_body(release.to_string())
        .create_async()
        .await;
    let alternate = server
        .mock("GET", "/repos/acme/tool/releases/tags/1.2.3")
        .with_status(403)
        .expect(0)
        .create_async()
        .await;
    assert_refreshes_locked_version(&server, "1.2.3", "^1.0.0").await;
    alternate.assert_async().await;
}

fn full_page_with(release: serde_json::Value) -> serde_json::Value {
    let mut page: Vec<_> = (1..pnpm_github_releases::PAGE_SIZE)
        .map(|patch| serde_json::json!({"tag_name": format!("v9.0.{patch}")}))
        .collect();
    page.push(release);
    serde_json::Value::Array(page)
}

#[tokio::test]
async fn a_range_prefers_a_stable_two_part_tag_beyond_a_full_page() {
    let mut server = Server::new_async().await;
    serve(
        &mut server,
        ENTRY,
        full_page_with(serde_json::json!({"tag_name": "v1.2.0", "prerelease": true})),
    )
    .await;
    let release =
        serde_json::json!({"tag_name": "v1.2", "assets": platform_assets(&server, Some(DIGEST))});
    server
        .mock("GET", "/repos/acme/tool/releases/tags/v1.2")
        .with_body(release.to_string())
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/tool/releases/tags/1.2")
        .with_status(404)
        .create_async()
        .await;
    let result = resolve(&server, "aqua:acme/tool@~1.2.0", &ResolveOptions::default()).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2");
}

#[tokio::test]
async fn fresh_and_locked_ranges_check_for_the_unprefixed_tag_beyond_a_full_page() {
    let mut server = Server::new_async().await;
    serve(&mut server, ENTRY, full_page_with(serde_json::json!({"tag_name": "v1.2"}))).await;
    let locked =
        serde_json::json!({"tag_name": "1.2", "assets": platform_assets(&server, Some(DIGEST))});
    server
        .mock("GET", "/repos/acme/tool/releases/tags/1.2")
        .with_body(locked.to_string())
        .create_async()
        .await;
    let result = resolve(&server, "aqua:acme/tool@^1.0.0", &ResolveOptions::default()).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2");
    assert_refreshes_locked_version(&server, "1.2", "^1.0.0").await;
}

fn locked_tool(version: &str) -> ResolveOptions {
    let mut opts = ResolveOptions::default();
    opts.refresh.current_pkg = Some(CurrentPkg {
        id: format!("tool@aqua:acme/tool@{version}").into(),
        name: Some("tool".to_string()),
        version: Some(version.to_string()),
        resolution: LockfileResolution::Variations(pnpm_lockfile::VariationsResolution {
            variants: Vec::new(),
        }),
        published_at: None,
        manifest: None,
    });
    opts
}

async fn assert_refreshes_locked_version(server: &ServerGuard, version: &str, selector: &str) {
    let opts = locked_tool(version);
    let result = resolver(server)
        .with_variant_refresh(true)
        .resolve(&wanted(&format!("aqua:acme/tool@{selector}")), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), format!("tool@aqua:acme/tool@{version}"));
    let LockfileResolution::Variations(variants) = result.resolution else {
        panic!("expected variants")
    };
    assert_eq!(variants.variants.len(), 5);
}

#[tokio::test]
async fn a_locked_tool_is_kept_without_a_request() {
    let server = Server::new_async().await;
    let resolution = LockfileResolution::Variations(pnpm_lockfile::VariationsResolution {
        variants: Vec::new(),
    });
    let mut opts = ResolveOptions::default();
    opts.refresh.current_pkg = Some(CurrentPkg {
        id: "tool@aqua:acme/tool@1.2.0".to_string().into(),
        name: Some("tool".to_string()),
        version: Some("1.2.0".to_string()),
        resolution,
        published_at: None,
        manifest: None,
    });
    let result = resolve(&server, "aqua:acme/tool@^1.0.0", &opts).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2.0");
}

#[tokio::test]
async fn the_latest_version_ignores_the_range_unless_asked_to_keep_it() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([{"tag_name": "v2.0.0"}, {"tag_name": "v1.3.0"}]);
    serve(&mut server, ENTRY, releases).await;
    let latest = |compatible| LatestQuery {
        wanted_dependency: wanted("aqua:acme/tool@^1.0.0"),
        compatible,
        current_version: None,
    };
    let version = |info: pnpm_resolving_resolver_base::LatestInfo| {
        info.latest_manifest.unwrap()["version"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let resolver = resolver(&server);
    let opts = ResolveOptions::default();
    assert_eq!(
        version(
            resolver
                .resolve_latest(&latest(false), &opts)
                .await
                .unwrap()
                .unwrap()
        ),
        "2.0.0",
    );
    assert_eq!(
        version(
            resolver
                .resolve_latest(&latest(true), &opts)
                .await
                .unwrap()
                .unwrap()
        ),
        "1.3.0",
    );
}

#[tokio::test]
async fn the_selected_version_is_found_without_a_download() {
    let mut server = Server::new_async().await;
    let releases =
        serde_json::json!([{"tag_name": "v1.0.0", "assets": platform_assets(&server, None)}]);
    serve(&mut server, ENTRY, releases).await;
    let spec = pnpm_tool_protocol::RegistryToolRequest::parse("aqua:acme/tool").unwrap();
    assert_eq!(resolver(&server).selected_version(&spec, None, None).await.unwrap(), "1.0.0");
}

#[tokio::test]
async fn a_tool_is_named_after_the_end_of_its_registry_name_whatever_alias_asks_for_it() {
    let mut server = Server::new_async().await;
    let releases = two_releases(&server);
    serve(&mut server, ENTRY, releases).await;
    let aliased = WantedDependency {
        alias: Some("anything".to_string()),
        bare_specifier: Some("aqua:acme/tool@^1.0.0".to_string()),
        ..WantedDependency::default()
    };
    let result = resolver(&server)
        .resolve(&aliased, &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.3.0");
    assert_eq!(result.alias.as_deref(), Some("anything"));
    assert_eq!(result.package.manifest.unwrap()["name"], "tool");
}

async fn update_latest(server: &ServerGuard, specifier: &str) -> Result<ResolveResult, String> {
    let opts = ResolveOptions {
        refresh: pnpm_resolving_resolver_base::ResolutionRefreshOptions {
            update: pnpm_resolving_resolver_base::UpdateBehavior::Latest,
            ..Default::default()
        },
        specifier: pnpm_resolving_resolver_base::ResolverSpecifierOptions {
            calc_specifier: true,
            ..Default::default()
        },
        ..ResolveOptions::default()
    };
    let wanted = WantedDependency {
        alias: Some("tool".to_string()),
        bare_specifier: Some(specifier.to_string()),
        prev_specifier: Some(specifier.to_string()),
        ..WantedDependency::default()
    };
    resolver(server)
        .resolve(&wanted, &opts)
        .await
        .map(Option::unwrap)
        .map_err(|error| error.to_string())
}

#[tokio::test]
async fn update_latest_with_calc_specifier_moves_tool_requirement() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([{"tag_name": "v2.0.0"}, {"tag_name": "v1.3.0"}]);
    serve(&mut server, ENTRY, releases).await;
    let result = update_latest(&server, "aqua:acme/tool@^1.0.0").await.unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@2.0.0");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("aqua:acme/tool@^2.0.0"));
}

#[tokio::test]
async fn update_latest_keeps_the_range_operator_for_two_part_releases() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([{"tag_name": "v2.1"}, {"tag_name": "v2.0.0"}]);
    serve(&mut server, ENTRY, releases).await;
    for (previous, expected) in [
        ("^1.0.0", "^2.1.0"),
        ("~1.0.0", "~2.1.0"),
        ("1.0.0", "=2.1"),
        ("=1.0.0", "=2.1"),
        ("=1.0", "=2.1"),
        ("v1.0", "=2.1"),
        ("=v1.0", "=2.1"),
        ("= 1.0", "=2.1"),
    ] {
        let result = update_latest(&server, &format!("aqua:acme/tool@{previous}"))
            .await
            .unwrap();
        assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@2.1");
        assert_eq!(result.normalized_bare_specifier, Some(format!("aqua:acme/tool@{expected}")));
    }
}

#[tokio::test]
async fn saving_latest_replaces_a_prerelease_tag_with_its_stable_two_part_pin() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v1.2", "prerelease": true},
        {"tag_name": "1.2", "assets": platform_assets(&server, Some(DIGEST))},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let result = update_latest(&server, "aqua:acme/tool@v1.2").await.unwrap();
    let saved = result.normalized_bare_specifier.unwrap();
    assert_eq!(saved, "aqua:acme/tool@=1.2");
    let installed = resolve(&server, &saved, &ResolveOptions::default()).await;
    assert_eq!(installed.id, result.id);
}

#[tokio::test]
async fn updating_to_zero_zero_preserves_the_caret_upper_bound() {
    let mut server = Server::new_async().await;
    serve(&mut server, ENTRY, serde_json::json!([{"tag_name": "v0.0"}])).await;
    let result = update_latest(&server, "aqua:acme/tool@^0.0.0").await.unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@0.0");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("aqua:acme/tool@^0.0.0"));
}

#[tokio::test]
async fn update_latest_keeps_a_declared_prerelease_above_the_stable_release() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v3.0.0-rc.2"},
        {"tag_name": "v2.0.0"},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let result = update_latest(&server, "aqua:acme/tool@^3.0.0-rc.1").await.unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@3.0.0-rc.2");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("aqua:acme/tool@^3.0.0-rc.2"));
}

#[test]
fn a_prerelease_is_found_in_any_selector_that_names_one() {
    for selector in [
        "3.0.0-rc.1",
        "^3.0.0-rc.1",
        ">=1.0.0 <3.0.0-rc.1",
        "tool2-v3.0.0-rc.1",
        "^2.0.0||^3.0.0-beta",
    ] {
        assert!(super::pick::names_prerelease(selector), "{selector}");
    }
    for selector in ["3.0.0", "^3.0.0", "tool2-v3.0.0", "nightly", "v1.2.3", "1.2.3+foo2.3.4-rc.1"]
    {
        assert!(!super::pick::names_prerelease(selector), "{selector}");
    }
}

#[tokio::test]
async fn update_latest_reads_a_prerelease_in_a_union_written_without_spaces() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v3.0.0-rc.2"},
        {"tag_name": "v2.1"},
        {"tag_name": "v2.0.0"},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let result = update_latest(&server, "aqua:acme/tool@^3.0.0-rc.1||^2.0.0")
        .await
        .unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@3.0.0-rc.2");
}

#[tokio::test]
async fn update_latest_keeps_a_mature_declared_prerelease_when_the_stable_release_is_too_new() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {"tag_name": "v3.0.0", "published_at": "2026-06-01T00:00:00Z"},
        {"tag_name": "v3.0.0-rc.1", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve(&mut server, ENTRY, releases).await;
    let mut opts = ResolveOptions {
        refresh: pnpm_resolving_resolver_base::ResolutionRefreshOptions {
            update: pnpm_resolving_resolver_base::UpdateBehavior::Latest,
            ..Default::default()
        },
        specifier: pnpm_resolving_resolver_base::ResolverSpecifierOptions {
            calc_specifier: true,
            ..Default::default()
        },
        ..ResolveOptions::default()
    };
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    let result = resolve(&server, "aqua:acme/tool@3.0.0-rc.1", &opts).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@3.0.0-rc.1");
}

#[tokio::test]
async fn update_latest_keeps_the_declared_release_of_a_tool_without_a_stable_one() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([{"tag_name": "v3.0.0-rc.1"}]);
    serve(&mut server, ENTRY, releases).await;
    let result = update_latest(&server, "aqua:acme/tool@3.0.0-rc.1").await.unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@3.0.0-rc.1");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("aqua:acme/tool@3.0.0-rc.1"));
}

#[tokio::test]
async fn update_latest_keeps_the_version_of_a_tool_without_a_repository() {
    let mut server = Server::new_async().await;
    let entry = "packages:\n  - type: http\n    url: https://example.com/tool-{{.Version}}\n";
    serve(&mut server, entry, serde_json::json!([])).await;
    for version in ["1.2.3", "1.2", "v1.2"] {
        let specifier = format!("aqua:acme/tool@{version}");
        let result = update_latest(&server, &specifier).await.unwrap();
        assert_eq!(
            result.id.to_string(),
            format!("tool@aqua:acme/tool@{}", version.trim_start_matches('v')),
        );
        assert_eq!(result.normalized_bare_specifier, Some(specifier));
    }
}

/// `count` releases of the registry, all published after the cutoff the
/// tests use.
fn new_registry_releases(count: usize) -> String {
    let releases: Vec<_> = (0..count)
        .map(|index| {
            serde_json::json!({
                "tag_name": format!("v5.{index}.0"),
                "published_at": "2026-03-01T00:00:00Z",
            })
        })
        .collect();
    serde_json::Value::Array(releases).to_string()
}

async fn serve_registry_page(server: &mut ServerGuard, page: usize, body: String) {
    server
        .mock("GET", "/repos/aquaproj/aqua-registry/releases")
        .match_query(Matcher::Regex(format!("page={page}$")))
        .with_body(body)
        .create_async()
        .await;
}

#[tokio::test]
async fn a_registry_revision_the_cutoff_allows_is_looked_for_on_older_pages() {
    let mut server = Server::new_async().await;
    serve_registry_page(&mut server, 1, new_registry_releases(100)).await;
    let old = serde_json::json!([{"tag_name": "v4.1.0", "published_at": "2026-01-01T00:00:00Z"}]);
    serve_registry_page(&mut server, 2, old.to_string()).await;
    server
        .mock("GET", "/registry/v4.1.0/pkgs/acme/tool/registry.yaml")
        .with_body(ENTRY)
        .expect(1)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(two_releases(&server).to_string())
        .create_async()
        .await;
    let mut opts = ResolveOptions::default();
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    let result = resolve(&server, "aqua:acme/tool", &opts).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2.0");
}

#[tokio::test]
async fn no_registry_revision_newer_than_the_cutoff_allows_is_read() {
    let mut server = Server::new_async().await;
    serve_registry_page(&mut server, 1, new_registry_releases(3)).await;
    let mut opts = ResolveOptions::default();
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    let message = failure(&server, "aqua:acme/tool", &opts).await;
    assert_eq!(message, "The aqua registry has no release that pnpm may read");
}

#[tokio::test]
async fn a_failed_request_for_the_latest_version_is_an_error() {
    let mut server = Server::new_async().await;
    serve_registry_page(&mut server, 1, new_registry_releases(1)).await;
    server
        .mock("GET", "/registry/v5.0.0/pkgs/acme/tool/registry.yaml")
        .with_body(ENTRY)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Any)
        .with_status(403)
        .create_async()
        .await;
    let query = LatestQuery {
        wanted_dependency: wanted("aqua:acme/tool@^1.0.0"),
        compatible: false,
        current_version: None,
    };
    let failure = resolver(&server)
        .resolve_latest(&query, &ResolveOptions::default())
        .await
        .unwrap_err()
        .to_string();
    assert!(failure.contains("403"), "{failure}");
}

async fn serve_newer_pages(server: &mut ServerGuard) {
    serve_registry_page(server, 1, new_registry_releases(1)).await;
    server
        .mock("GET", "/registry/v5.0.0/pkgs/acme/tool/registry.yaml")
        .with_body(ENTRY)
        .create_async()
        .await;
    let newer: Vec<_> = (0..100)
        .map(|index| serde_json::json!({"tag_name": format!("v9.{index}.0")}))
        .collect();
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Regex("page=[1-5]$".to_string()))
        .with_body(serde_json::Value::Array(newer).to_string())
        .expect(5)
        .create_async()
        .await;
}

#[tokio::test]
async fn a_recent_tag_does_not_hide_a_mature_alternate_beyond_the_pages() {
    check_mature_alternate("1.2", ResolveOptions::default()).await;
    check_mature_alternate("1.2.3", locked_tool("1.2.3")).await;
}

async fn check_mature_alternate(version: &str, mut opts: ResolveOptions) {
    let mut server = Server::new_async().await;
    let recent = serde_json::json!({"tag_name": format!("v{version}"), "published_at": "2026-03-01T00:00:00Z"});
    serve(&mut server, ENTRY, full_page_with(recent.clone())).await;
    server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Regex("page=[2-5]$".to_string()))
        .with_body(new_registry_releases(pnpm_github_releases::PAGE_SIZE))
        .create_async()
        .await;
    let mature = serde_json::json!({
        "tag_name": version, "published_at": "2026-01-01T00:00:00Z",
        "assets": platform_assets(&server, Some(DIGEST)),
    });
    for release in [recent, mature] {
        let path =
            format!("/repos/acme/tool/releases/tags/{}", release["tag_name"].as_str().unwrap());
        server
            .mock("GET", path.as_str())
            .with_body(release.to_string())
            .create_async()
            .await;
    }
    opts.policy.published_by = "2026-02-01T00:00:00Z".parse().ok();
    let result = resolver(&server)
        .with_variant_refresh(true)
        .resolve(&wanted(&format!("aqua:acme/tool@={version}")), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), format!("tool@aqua:acme/tool@{version}"));
}

#[tokio::test]
async fn a_prefixed_pin_can_find_an_unprefixed_tag_beyond_the_pages() {
    let mut server = Server::new_async().await;
    serve_newer_pages(&mut server).await;
    let release =
        serde_json::json!({"tag_name": "1.2", "assets": platform_assets(&server, Some(DIGEST))});
    server
        .mock("GET", "/repos/acme/tool/releases/tags/v1.2")
        .with_status(404)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/tool/releases/tags/1.2")
        .with_body(release.to_string())
        .create_async()
        .await;
    let result = resolve(&server, "aqua:acme/tool@=v1.2", &ResolveOptions::default()).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2");
}

#[tokio::test]
async fn an_exact_version_older_than_the_pages_reach_is_asked_for_by_tag() {
    let mut server = Server::new_async().await;
    serve_newer_pages(&mut server).await;
    let old = serde_json::json!({
        "tag_name": "v1.0.0",
        "assets": platform_assets(&server, Some(DIGEST)),
    });
    server
        .mock("GET", "/repos/acme/tool/releases/tags/v1.0.0")
        .with_body(old.to_string())
        .create_async()
        .await;
    let result = resolve(&server, "aqua:acme/tool@1.0.0", &ResolveOptions::default()).await;
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.0.0");
    let message = failure(&server, "aqua:acme/tool@^1.0.0", &ResolveOptions::default()).await;
    assert_eq!(message, "No release of acme/tool matches ^1.0.0");
}

#[tokio::test]
async fn selected_version_and_resolve_share_registry_revision_entry_and_releases() {
    let mut server = Server::new_async().await;
    let reg_mock = server
        .mock("GET", "/repos/aquaproj/aqua-registry/releases")
        .match_query(Matcher::Any)
        .with_body(new_registry_releases(1))
        .expect(1)
        .create_async()
        .await;
    let entry_mock = server
        .mock("GET", "/registry/v5.0.0/pkgs/acme/tool/registry.yaml")
        .with_body(ENTRY)
        .expect(1)
        .create_async()
        .await;
    let releases_mock = server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(Matcher::Any)
        .with_body(two_releases(&server).to_string())
        .expect(1)
        .create_async()
        .await;

    let resolver = resolver(&server);
    let spec = crate::spec::ToolSpec::parse("aqua:acme/tool@^1.0.0").unwrap();
    let version = resolver.selected_version(&spec, None, None).await.unwrap();
    assert_eq!(version, "1.3.0");

    let cloned = resolver.clone();
    let result = cloned
        .resolve(&wanted("aqua:acme/tool@^1.0.0"), &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.3.0");

    reg_mock.assert_async().await;
    entry_mock.assert_async().await;
    releases_mock.assert_async().await;
}

#[tokio::test]
async fn hashing_stores_downloaded_bytes_in_mem_cache() {
    let mut server = Server::new_async().await;
    let releases = serde_json::json!([
        {
            "tag_name": "v1.3.0",
            "published_at": "2026-02-15T00:00:00Z",
            "assets": platform_assets(&server, None),
        },
    ]);
    serve(&mut server, ENTRY, releases).await;
    let payload = b"compiled-tool-binary";
    let download_mock = server
        .mock("GET", Matcher::Regex("^/download/tool-".to_string()))
        .with_body(payload.as_slice())
        .expect(5)
        .create_async()
        .await;

    let cached_downloads = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let sink = Arc::clone(&cached_downloads);
    let resolver = resolver(&server)
        .with_download_cache(move |url, integrity, bytes| {
            sink.lock()
                .unwrap()
                .insert((url.to_string(), integrity.to_string()), bytes);
        });
    let result = resolver
        .resolve(&wanted("aqua:acme/tool@^1.0.0"), &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    let host = crate::resolver::result::host();
    let host_variant = variations.variants
        .iter()
        .find_map(|variant| {
            let LockfileResolution::Binary(binary) = &variant.resolution else {
                return None;
            };
            let matches_host = variant.targets
                .iter()
                .any(|target| target.os == host.os && target.cpu == host.cpu);
            matches_host.then_some(binary)
        })
        .expect("host variant must be present");

    let cached = cached_downloads
        .lock()
        .unwrap()
        .remove(&(host_variant.url.clone(), host_variant.integrity.to_string()))
        .expect("downloaded bytes should be cached for store ingestion");
    assert_eq!(cached, payload);
    assert!(
        cached_downloads
            .lock()
            .unwrap()
            .is_empty(),
        "only host download should be buffered",
    );
    download_mock.assert_async().await;
}

#[tokio::test]
async fn hash_with_limit_drops_buffer_when_download_exceeds_limit() {
    let mut server = Server::new_async().await;
    let payload = b"0123456789abcdef";
    let download_mock = server
        .mock("GET", "/download/large-tool")
        .with_body(payload.as_slice())
        .expect(1)
        .create_async()
        .await;

    let cached_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&cached_count);
    let cache_fn = move |_: &str, _: &ssri::Integrity, _: Vec<u8>| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    };
    let client = ThrottledClient::new_for_installs();
    let url = format!("{}/download/large-tool", server.url());
    let integrity = crate::resolver::hashing::hash_with_limit(
        crate::resolver::hashing::Downloader { client: &client, mirror: None },
        Some(&cache_fn),
        &url,
        4,
    )
    .await
    .unwrap();

    let expected = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha256)
        .chain(payload)
        .result();
    assert_eq!(integrity, expected);
    assert_eq!(cached_count.load(std::sync::atomic::Ordering::SeqCst), 0);
    download_mock.assert_async().await;
}

#[tokio::test]
async fn an_archive_larger_than_the_limit_is_an_error() {
    let mut server = Server::new_async().await;
    server
        .mock("GET", "/download/large-archive")
        .with_body(b"0123456789abcdef".as_slice())
        .create_async()
        .await;
    let client = ThrottledClient::new_for_installs();
    let url = format!("{}/download/large-archive", server.url());
    let error = crate::resolver::hashing::download_with_hash(
        crate::resolver::hashing::Downloader { client: &client, mirror: None },
        &url,
        4,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, crate::error::ToolResolverError::ArchiveTooLarge { max_bytes: 4, .. }),
        "{error}",
    );
}
