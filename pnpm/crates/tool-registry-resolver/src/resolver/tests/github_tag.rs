use std::collections::BTreeMap;

use mockito::{
    Matcher,
    Server,
    ServerGuard,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PlatformSelector,
    VariationsResolution,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LatestQuery,
    ResolveOptions,
    Resolver,
    UpdateBehavior,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use text_block_macros::text_block_fnl;

use super::{
    new_registry_releases,
    resolver,
    serve_registry_page,
};
use crate::{
    MissingReleaseTime,
    asset::Format,
    entry::Entry,
    resolver::releases::exact_tags,
    spec::ToolSpec,
    variants::downloads_for,
};

const GO_ENTRY: &str = text_block_fnl! {
    "packages:"
    "  - repo_owner: golang"
    "    repo_name: go"
    "    type: http"
    r#"    url: https://golang.org/dl/go{{trimPrefix "go" .Version}}.{{.OS}}-{{.Arch}}.{{.Format}}"#
    "    format: tar.gz"
    "    version_source: github_tag"
    r#"    version_filter: Version startsWith "go" and not (Version contains "rc" or Version contains "beta")"#
    "    files:"
    "      - name: go"
    "        src: go/bin/go"
    "      - name: gofmt"
    "        src: go/bin/gofmt"
    "    overrides:"
    "      - goos: windows"
    "        format: zip"
};

fn wanted_go(specifier: &str) -> WantedDependency {
    WantedDependency {
        alias: Some("go".to_string()),
        bare_specifier: Some(specifier.to_string()),
        ..WantedDependency::default()
    }
}

fn calc_opts(published_by: Option<&str>) -> ResolveOptions {
    let mut opts = ResolveOptions {
        specifier: pnpm_resolving_resolver_base::ResolverSpecifierOptions {
            calc_specifier: true,
            ..Default::default()
        },
        ..ResolveOptions::default()
    };
    opts.policy.published_by = published_by.map(str::parse).map(Result::unwrap);
    opts
}

async fn serve_go_registry(server: &mut ServerGuard) -> mockito::Mock {
    let registry = serde_json::json!([
        {"tag_name": "v4.607.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve_registry_page(server, 1, registry.to_string()).await;
    server
        .mock("GET", "/registry/v4.607.0/pkgs/golang/go/registry.yaml")
        .with_body(GO_ENTRY)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/golang/go/releases")
        .match_query(Matcher::Any)
        .with_body("[]")
        .expect(0)
        .create_async()
        .await
}

fn tag_items(names: &[&str]) -> String {
    let items: Vec<_> = names
        .iter()
        .map(|name| serde_json::json!({"name": name}))
        .collect();
    serde_json::Value::Array(items).to_string()
}

#[tokio::test]
async fn github_tag_resolves_exact_and_latest_with_empty_releases() {
    let mut server = Server::new_async().await;
    let empty_releases = serve_go_registry(&mut server).await;
    let tags_mock = server
        .mock("GET", "/repos/golang/go/tags")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(tag_items(&[
            "weekly.2012-03-27",
            "release.r60.3",
            "go1.25rc1",
            "go1.24.2",
            "go1.24beta1",
            "go1.23.12",
        ]))
        .expect(1)
        .create_async()
        .await;
    let exact_ref = server
        .mock("GET", "/repos/golang/go/git/ref/tags/go1.23.12")
        .with_body(r#"{"ref": "refs/tags/go1.23.12"}"#)
        .expect(1)
        .create_async()
        .await;
    server
        .mock("GET", Matcher::Regex("^/repos/golang/go/git/ref/tags/".to_string()))
        .with_status(404)
        .create_async()
        .await;

    let resolver = resolver(&server);
    let opts = calc_opts(None);

    let exact = resolver
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact.id.to_string(), "go@aqua:golang/go@go1.23.12");

    let spec = ToolSpec::parse("aqua:golang/go@go1.23.12").unwrap();
    assert_eq!(resolver.selected_version(&spec, None, None).await.unwrap(), "go1.23.12");

    let entry = Entry::parse(GO_ENTRY).unwrap();
    let (release, version) = resolver.release(&spec, &entry, None).await.unwrap();
    assert_eq!(version, "go1.23.12");
    let linux = PlatformSelector { os: "linux".into(), cpu: "x64".into(), libc: None };
    let versioned = entry.for_version(&release.tag).unwrap();
    let downloads =
        downloads_for(&versioned, &release, &linux, Some(std::slice::from_ref(&linux))).unwrap();
    dbg!(&downloads);
    assert_eq!(downloads.len(), 1);
    assert_eq!(downloads[0].url, "https://golang.org/dl/go1.23.12.linux-amd64.tar.gz");
    assert_eq!(downloads[0].asset.format, Format::TarGz);
    assert_eq!(
        downloads[0].asset.commands,
        BTreeMap::from([
            ("go".to_string(), "bin/go".to_string()),
            ("gofmt".to_string(), "bin/gofmt".to_string()),
        ]),
    );

    let omitted = resolver
        .resolve(&wanted_go("aqua:golang/go"), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(omitted.id.to_string(), "go@aqua:golang/go@go1.24.2");

    let latest = resolver
        .resolve(&wanted_go("aqua:golang/go@latest"), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.id.to_string(), "go@aqua:golang/go@go1.24.2");

    let filtered = resolver
        .resolve(&wanted_go("aqua:golang/go@go1.25rc1"), &opts)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(filtered, "No release of golang/go matches go1.25rc1");

    let non_go = resolver
        .resolve(&wanted_go("aqua:golang/go@weekly.2012-03-27"), &opts)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(non_go, "No release of golang/go matches weekly.2012-03-27");

    exact_ref.assert_async().await;
    tags_mock.assert_async().await;
    empty_releases.assert_async().await;
}

#[tokio::test]
async fn an_exact_github_tag_resolves_by_ref_without_paging_tags() {
    let mut server = Server::new_async().await;
    let empty_releases = serve_go_registry(&mut server).await;
    let tags_mock = server
        .mock("GET", "/repos/golang/go/tags")
        .match_query(Matcher::Any)
        .with_body("[]")
        .expect(0)
        .create_async()
        .await;
    let ref_mock = server
        .mock("GET", "/repos/golang/go/git/ref/tags/go1.23.12")
        .with_body(r#"{"ref": "refs/tags/go1.23.12"}"#)
        .expect(1)
        .create_async()
        .await;

    let resolver = resolver(&server);
    let exact = resolver
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &calc_opts(None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact.id.to_string(), "go@aqua:golang/go@go1.23.12");

    let spec = ToolSpec::parse("aqua:golang/go@go1.23.12").unwrap();
    assert_eq!(resolver.selected_version(&spec, None, None).await.unwrap(), "go1.23.12");

    tags_mock.assert_async().await;
    ref_mock.assert_async().await;
    empty_releases.assert_async().await;
}

#[tokio::test]
async fn a_filtered_exact_github_tag_is_rejected_even_when_its_ref_exists() {
    let mut server = Server::new_async().await;
    let empty_releases = serve_go_registry(&mut server).await;
    server
        .mock("GET", "/repos/golang/go/tags")
        .match_query(Matcher::Any)
        .with_body(tag_items(&["go1.23rc1"]))
        .create_async()
        .await;
    let rc_ref_mock = server
        .mock("GET", "/repos/golang/go/git/ref/tags/go1.23rc1")
        .with_body(r#"{"ref": "refs/tags/go1.23rc1"}"#)
        .expect(1)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/golang/go/git/ref/tags/vgo1.23rc1")
        .with_status(404)
        .create_async()
        .await;

    let filtered = resolver(&server)
        .resolve(&wanted_go("aqua:golang/go@go1.23rc1"), &calc_opts(None))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(filtered, "No release of golang/go matches go1.23rc1");

    rc_ref_mock.assert_async().await;
    empty_releases.assert_async().await;
}

#[tokio::test]
async fn minimum_release_age_honors_missing_release_time_policy_for_tags() {
    let mut server = Server::new_async().await;
    let empty_releases = serve_go_registry(&mut server).await;
    server
        .mock("GET", "/repos/golang/go/tags")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(tag_items(&["go1.24.2", "go1.23.12"]))
        .create_async()
        .await;
    server
        .mock("GET", "/repos/golang/go/git/ref/tags/go1.23.12")
        .with_body(r#"{"ref": "refs/tags/go1.23.12"}"#)
        .create_async()
        .await;

    let opts = calc_opts(Some("2026-02-01T00:00:00Z"));
    let allowed = resolver(&server)
        .with_missing_release_time(MissingReleaseTime::Allow)
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(allowed.id.to_string(), "go@aqua:golang/go@go1.23.12");

    let strict = resolver(&server).with_missing_release_time(MissingReleaseTime::Reject);
    let exact_error = strict
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &opts)
        .await
        .unwrap_err();
    assert_eq!(
        exact_error.to_string(),
        "golang/go go1.23.12 matches go1.23.12 but has no publication time for minimumReleaseAge",
    );

    let latest_error = strict
        .resolve(&wanted_go("aqua:golang/go"), &opts)
        .await
        .unwrap_err();
    assert_eq!(
        latest_error.to_string(),
        "golang/go go1.24.2 matches latest but has no publication time for minimumReleaseAge",
    );

    let latest_query = LatestQuery {
        wanted_dependency: wanted_go("aqua:golang/go"),
        compatible: false,
        current_version: None,
    };
    let latest_info = strict
        .resolve_latest(&latest_query, &opts)
        .await
        .unwrap()
        .unwrap();
    assert!(latest_info.latest_manifest.is_none());

    let unconstrained = strict
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &calc_opts(None))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unconstrained.id.to_string(), "go@aqua:golang/go@go1.23.12");
    empty_releases.assert_async().await;
}

#[tokio::test]
async fn strict_missing_release_time_rejects_unlisted_tool() {
    let mut unlisted_server = Server::new_async().await;
    serve_registry_page(&mut unlisted_server, 1, new_registry_releases(1)).await;
    unlisted_server
        .mock("GET", "/registry/v5.0.0/pkgs/acme/tool/registry.yaml")
        .with_body("packages:\n  - type: http\n    url: https://example.com/tool-{{.Version}}\n")
        .create_async()
        .await;
    let unlisted_error = resolver(&unlisted_server)
        .with_missing_release_time(MissingReleaseTime::Reject)
        .resolve(
            &WantedDependency {
                alias: Some("tool".to_string()),
                bare_specifier: Some("aqua:acme/tool@1.2.3".to_string()),
                ..WantedDependency::default()
            },
            &calc_opts(Some("2026-04-01T00:00:00Z")),
        )
        .await
        .unwrap_err();
    assert_eq!(
        unlisted_error.to_string(),
        "acme/tool 1.2.3 matches 1.2.3 but has no publication time for minimumReleaseAge",
    );
}

#[test]
fn exact_tags_rejects_path_traversal_and_orders_non_numeric_tags_first() {
    let entry = Entry::parse(GO_ENTRY).unwrap();
    let go_tags = exact_tags(&entry, "go1.23.12");
    dbg!(&go_tags);
    assert_eq!(go_tags, ["go1.23.12", "vgo1.23.12"]);
    let semver_tags = exact_tags(&entry, "1.23.12");
    dbg!(&semver_tags);
    assert_eq!(semver_tags, ["v1.23.12", "1.23.12"]);
    for unsafe_selector in ["../heads/main", "foo/../bar", "./v1", "/v1", "a//b"] {
        let rejected = exact_tags(&entry, unsafe_selector);
        dbg!(unsafe_selector, &rejected);
        assert!(rejected.is_empty(), "{unsafe_selector}");
    }
    let unsafe_prefix = Entry::parse(
        "packages:\n  - version_prefix: ../heads/\n    repo_owner: acme\n    repo_name: tool\n",
    )
    .unwrap();
    let filtered = exact_tags(&unsafe_prefix, "1.0.0");
    dbg!(&filtered);
    assert!(filtered.is_empty());

    let prefixed = Entry::parse(
        "packages:\n  - version_prefix: cli-\n    repo_owner: acme\n    repo_name: tool\n",
    )
    .unwrap();
    let literal_prefixed = exact_tags(&prefixed, "cli-1.2.3");
    dbg!(&literal_prefixed);
    assert_eq!(literal_prefixed[0], "cli-1.2.3");
    let version_only = exact_tags(&prefixed, "1.2.3");
    dbg!(&version_only);
    assert_eq!(version_only, ["cli-v1.2.3", "cli-1.2.3"]);
}

#[tokio::test]
async fn direct_github_tag_lookup_prefers_literal_tag_over_prefixed_match() {
    let mut server = Server::new_async().await;
    let entry = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: tool"
        "    type: http"
        "    url: https://example.com/{{.Version}}/tool-{{.OS}}-{{.Arch}}.tar.gz"
        "    format: tar.gz"
        "    version_source: github_tag"
        "    version_prefix: cli-"
    };
    let registry = serde_json::json!([
        {"tag_name": "v4.607.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve_registry_page(&mut server, 1, registry.to_string()).await;
    server
        .mock("GET", "/registry/v4.607.0/pkgs/acme/tool/registry.yaml")
        .with_body(entry)
        .create_async()
        .await;
    let literal_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/cli-1.2.3")
        .with_body(r#"{"ref": "refs/tags/cli-1.2.3"}"#)
        .expect(1)
        .create_async()
        .await;
    let doubled_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/cli-cli-1.2.3")
        .with_body(r#"{"ref": "refs/tags/cli-cli-1.2.3"}"#)
        .expect(0)
        .create_async()
        .await;

    let result = resolver(&server)
        .resolve(
            &WantedDependency {
                alias: Some("tool".to_string()),
                bare_specifier: Some("aqua:acme/tool@cli-1.2.3".to_string()),
                ..WantedDependency::default()
            },
            &calc_opts(None),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), "tool@aqua:acme/tool@1.2.3");
    literal_ref.assert_async().await;
    doubled_ref.assert_async().await;
}

#[tokio::test]
async fn direct_github_tag_lookup_prefers_literal_semver_tag_over_v_prefixed() {
    let mut server = Server::new_async().await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: tool"
        "    type: http"
        "    url: https://example.com/{{.Version}}/tool-{{.OS}}-{{.Arch}}.tar.gz"
        "    format: tar.gz"
        "    version_source: github_tag"
    };
    let entry = Entry::parse(entry_yaml).unwrap();
    let literal_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/1.2.3")
        .with_body(r#"{"ref": "refs/tags/1.2.3"}"#)
        .expect(1)
        .create_async()
        .await;
    let prefixed_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/v1.2.3")
        .with_body(r#"{"ref": "refs/tags/v1.2.3"}"#)
        .expect(0)
        .create_async()
        .await;
    let missing_literal = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/2.0.0")
        .with_status(404)
        .expect(1)
        .create_async()
        .await;
    let fallback_prefixed = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/v2.0.0")
        .with_body(r#"{"ref": "refs/tags/v2.0.0"}"#)
        .expect(1)
        .create_async()
        .await;

    let tool_resolver = resolver(&server);
    let exact_spec = ToolSpec::parse("aqua:acme/tool@1.2.3").unwrap();
    let (exact_release, exact_version) =
        tool_resolver.release(&exact_spec, &entry, None).await.unwrap();
    dbg!(&exact_release, &exact_version);
    assert_eq!(exact_release.tag, "1.2.3");
    assert_eq!(exact_version, "1.2.3");

    let fallback_spec = ToolSpec::parse("aqua:acme/tool@2.0.0").unwrap();
    let (fallback_release, fallback_version) =
        tool_resolver.release(&fallback_spec, &entry, None).await.unwrap();
    dbg!(&fallback_release, &fallback_version);
    assert_eq!(fallback_release.tag, "v2.0.0");
    assert_eq!(fallback_version, "2.0.0");

    let date_literal = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/2026-04-01")
        .with_body(r#"{"ref": "refs/tags/2026-04-01"}"#)
        .expect(1)
        .create_async()
        .await;
    let date_prefixed = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/v2026-04-01")
        .with_body(r#"{"ref": "refs/tags/v2026-04-01"}"#)
        .expect(0)
        .create_async()
        .await;
    let date_spec = ToolSpec::parse("aqua:acme/tool@2026-04-01").unwrap();
    let (date_release, date_version) =
        tool_resolver.release(&date_spec, &entry, None).await.unwrap();
    dbg!(&date_release, &date_version);
    assert_eq!(date_release.tag, "2026-04-01");
    assert_eq!(date_version, "2026-04-01");

    literal_ref.assert_async().await;
    prefixed_ref.assert_async().await;
    missing_literal.assert_async().await;
    fallback_prefixed.assert_async().await;
    date_literal.assert_async().await;
    date_prefixed.assert_async().await;
}

#[tokio::test]
async fn locked_github_tag_refresh_keeps_matching_tag_and_fails_on_alternate_error() {
    let mut server = Server::new_async().await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: tool"
        "    type: http"
        "    url: https://example.com/{{.Version}}/tool-{{.OS}}-{{.Arch}}.tar.gz"
        "    format: tar.gz"
        "    version_source: github_tag"
    };
    let entry = Entry::parse(entry_yaml).unwrap();
    let v_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/v1.2.3")
        .with_body(r#"{"ref": "refs/tags/v1.2.3"}"#)
        .expect(1)
        .create_async()
        .await;
    let plain_ref = server
        .mock("GET", "/repos/acme/tool/git/ref/tags/1.2.3")
        .with_body(r#"{"ref": "refs/tags/1.2.3"}"#)
        .expect(1)
        .create_async()
        .await;
    let locked_resolution = LockfileResolution::Variations(VariationsResolution {
        variants: vec![PlatformAssetResolution {
            targets: vec![PlatformAssetTarget {
                os: "linux".to_string(),
                cpu: "x64".to_string(),
                libc: None,
            }],
            resolution: LockfileResolution::Binary(BinaryResolution {
                url: "https://example.com/1.2.3/tool-linux-amd64.tar.gz".to_string(),
                integrity: "sha512-x".parse().unwrap(),
                bin: BinarySpec::Map(BTreeMap::from([("tool".to_string(), "tool".to_string())])),
                archive: BinaryArchive::Tarball,
                prefix: None,
            }),
        }],
    });
    let locked = crate::resolver::releases::Locked::new(&locked_resolution, "1.2.3");
    let spec = ToolSpec::parse("aqua:acme/tool@^1.0.0").unwrap();
    let (release, version) = resolver(&server)
        .release_matching(&spec, &entry, None, Some(locked))
        .await
        .unwrap();
    dbg!(&release, &version);
    assert_eq!(release.tag, "1.2.3");
    assert_eq!(version, "1.2.3");
    v_ref.assert_async().await;
    plain_ref.assert_async().await;

    let mut failing_server = Server::new_async().await;
    failing_server
        .mock("GET", "/repos/acme/tool/git/ref/tags/v1.2.3")
        .with_body(r#"{"ref": "refs/tags/v1.2.3"}"#)
        .create_async()
        .await;
    failing_server
        .mock("GET", "/repos/acme/tool/git/ref/tags/1.2.3")
        .with_status(500)
        .create_async()
        .await;
    let full_page: Vec<String> = (1..=pnpm_github_releases::PAGE_SIZE)
        .map(|patch| format!("v9.0.{patch}"))
        .collect();
    let full_refs: Vec<&str> = full_page
        .iter()
        .map(String::as_str)
        .collect();
    failing_server
        .mock("GET", "/repos/acme/tool/tags")
        .match_query(Matcher::Any)
        .with_body(tag_items(&full_refs))
        .create_async()
        .await;
    let err = resolver(&failing_server)
        .release_matching(&spec, &entry, None, Some(locked))
        .await
        .unwrap_err();
    dbg!(&err);
    assert!(err.to_string().contains("500"), "{err}");
}

#[tokio::test]
async fn direct_github_tag_ref_error_falls_back_to_tags_list() {
    let mut server = Server::new_async().await;
    let empty_releases = serve_go_registry(&mut server).await;
    let failing_ref = server
        .mock("GET", "/repos/golang/go/git/ref/tags/go1.23.12")
        .with_status(500)
        .expect(1)
        .create_async()
        .await;
    let tags_mock = server
        .mock("GET", "/repos/golang/go/tags")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(tag_items(&["go1.24.2", "go1.23.12"]))
        .expect(1)
        .create_async()
        .await;

    let result = resolver(&server)
        .resolve(&wanted_go("aqua:golang/go@go1.23.12"), &calc_opts(None))
        .await
        .unwrap()
        .unwrap();
    dbg!(&result.id);
    assert_eq!(result.id.to_string(), "go@aqua:golang/go@go1.23.12");
    failing_ref.assert_async().await;
    tags_mock.assert_async().await;
    empty_releases.assert_async().await;
}

#[tokio::test]
async fn hybrid_github_tag_entry_hydrates_github_release_assets() {
    let mut server = Server::new_async().await;
    let registry = serde_json::json!([
        {"tag_name": "v4.607.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve_registry_page(&mut server, 1, registry.to_string()).await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: hybrid"
        "    type: github_release"
        "    asset: hybrid-{{.OS}}-{{.Arch}}"
        "    format: raw"
        "    version_source: github_tag"
    };
    server
        .mock("GET", "/registry/v4.607.0/pkgs/acme/hybrid/registry.yaml")
        .with_body(entry_yaml)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/1.0.0")
        .with_status(404)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/v1.0.0")
        .with_body(r#"{"ref": "refs/tags/v1.0.0"}"#)
        .create_async()
        .await;
    let asset_url = format!("{}/downloads/hybrid-linux-amd64", server.url());
    server
        .mock("GET", "/repos/acme/hybrid/releases/tags/v1.0.0")
        .with_body(
            serde_json::json!({
                "tag_name": "v1.0.0",
                "published_at": "2025-01-01T00:00:00Z",
                "assets": [
                    {
                        "name": "hybrid-linux-amd64",
                        "browser_download_url": asset_url,
                        "digest": "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
                    }
                ]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let linux = PlatformSelector { os: "linux".into(), cpu: "x64".into(), libc: None };
    let tool_resolver = resolver(&server).with_platforms(Some(vec![linux.clone()]), vec![linux]);
    let wanted = WantedDependency {
        alias: Some("hybrid".to_string()),
        bare_specifier: Some("aqua:acme/hybrid@1.0.0".to_string()),
        ..WantedDependency::default()
    };
    let resolved = tool_resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    dbg!(&resolved.id, &resolved.resolution);
    assert_eq!(resolved.id.to_string(), "hybrid@aqua:acme/hybrid@1.0.0");
    let LockfileResolution::Variations(variations) = resolved.resolution else {
        panic!("expected variations resolution");
    };
    assert_eq!(variations.variants.len(), 1);

    let spec = ToolSpec::parse("aqua:acme/hybrid@1.0.0").unwrap();
    assert_eq!(tool_resolver.selected_version(&spec, None, None).await.unwrap(), "1.0.0");

    let strict_err = tool_resolver
        .with_missing_release_time(MissingReleaseTime::Reject)
        .resolve(&wanted, &calc_opts(Some("2026-02-01T00:00:00Z")))
        .await
        .unwrap_err();
    assert_eq!(
        strict_err.to_string(),
        "acme/hybrid 1.0.0 matches 1.0.0 but has no publication time for minimumReleaseAge",
    );
}

#[tokio::test]
async fn non_semver_prefixed_tag_round_trips_in_add_and_update_latest() {
    let mut server = Server::new_async().await;
    let registry = serde_json::json!([
        {"tag_name": "v4.607.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve_registry_page(&mut server, 1, registry.to_string()).await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: calver"
        "    type: http"
        "    url: https://example.com/{{.Version}}/calver-{{.OS}}-{{.Arch}}.tar.gz"
        "    format: tar.gz"
        "    version_source: github_tag"
    };
    server
        .mock("GET", "/registry/v4.607.0/pkgs/acme/calver/registry.yaml")
        .with_body(entry_yaml)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/calver/tags")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(tag_items(&["v2026-04-01", "2026-04-01"]))
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/calver/git/ref/tags/v2026-04-01")
        .with_body(r#"{"ref": "refs/tags/v2026-04-01"}"#)
        .create_async()
        .await;

    let linux = PlatformSelector { os: "linux".into(), cpu: "x64".into(), libc: None };
    let tool_resolver = resolver(&server).with_platforms(Some(vec![linux.clone()]), vec![linux]);
    let pin = ToolSpec::parse("aqua:acme/calver@v2026-04-01").unwrap();
    let added = tool_resolver.selected_version(&pin, None, None).await.unwrap();
    dbg!(&added);
    assert_eq!(added, "v2026-04-01");

    let mut update_opts = calc_opts(None);
    update_opts.refresh.update = UpdateBehavior::Latest;
    update_opts.refresh.current_pkg = Some(CurrentPkg {
        id: "calver@aqua:acme/calver@2025-01-01".into(),
        name: Some("calver".to_string()),
        version: Some("2025-01-01".to_string()),
        resolution: LockfileResolution::Variations(VariationsResolution { variants: Vec::new() }),
        published_at: None,
        manifest: None,
    });
    let updated = tool_resolver
        .resolve(
            &WantedDependency {
                alias: Some("calver".to_string()),
                bare_specifier: Some("aqua:acme/calver@v2025-01-01".to_string()),
                ..WantedDependency::default()
            },
            &update_opts,
        )
        .await
        .unwrap()
        .unwrap();
    dbg!(&updated.normalized_bare_specifier);
    assert_eq!(updated.normalized_bare_specifier.as_deref(), Some("aqua:acme/calver@v2026-04-01"));
}

#[tokio::test]
async fn locked_hybrid_github_tag_refresh_hydrates_assets_before_choosing_duplicate_tag() {
    let mut server = Server::new_async().await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: hybrid"
        "    type: github_release"
        "    asset: hybrid-{{.OS}}-{{.Arch}}"
        "    format: raw"
        "    version_source: github_tag"
    };
    let entry = Entry::parse(entry_yaml).unwrap();
    server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/v1.2")
        .with_body(r#"{"ref": "refs/tags/v1.2"}"#)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/1.2")
        .with_body(r#"{"ref": "refs/tags/1.2"}"#)
        .create_async()
        .await;
    let v_url = format!("{}/downloads/v1.2/hybrid-linux-amd64", server.url());
    let plain_url = format!("{}/downloads/1.2/hybrid-linux-amd64", server.url());
    server
        .mock("GET", "/repos/acme/hybrid/releases/tags/v1.2")
        .with_body(
            serde_json::json!({
                "tag_name": "v1.2",
                "assets": [{"name": "hybrid-linux-amd64", "browser_download_url": v_url}]
            })
            .to_string(),
        )
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/hybrid/releases/tags/1.2")
        .with_body(
            serde_json::json!({
                "tag_name": "1.2",
                "assets": [{"name": "hybrid-linux-amd64", "browser_download_url": plain_url}]
            })
            .to_string(),
        )
        .create_async()
        .await;

    let locked_resolution = LockfileResolution::Variations(VariationsResolution {
        variants: vec![PlatformAssetResolution {
            targets: vec![PlatformAssetTarget {
                os: "linux".to_string(),
                cpu: "x64".to_string(),
                libc: None,
            }],
            resolution: LockfileResolution::Binary(BinaryResolution {
                url: v_url,
                integrity: "sha512-x".parse().unwrap(),
                bin: BinarySpec::Map(BTreeMap::from([(
                    "hybrid".to_string(),
                    "hybrid".to_string(),
                )])),
                archive: BinaryArchive::File,
                prefix: None,
            }),
        }],
    });
    let locked = crate::resolver::releases::Locked::new(&locked_resolution, "1.2");
    let spec = ToolSpec::parse("aqua:acme/hybrid@^1.0.0").unwrap();
    let (release, version) = resolver(&server)
        .release_matching(&spec, &entry, None, Some(locked))
        .await
        .unwrap();
    dbg!(&release, &version);
    assert_eq!(release.tag, "v1.2");
    assert_eq!(version, "1.2");
}

#[tokio::test]
async fn excluded_platform_github_release_override_skips_release_lookup() {
    let mut server = Server::new_async().await;
    let registry = serde_json::json!([
        {"tag_name": "v4.607.0", "published_at": "2026-01-01T00:00:00Z"},
    ]);
    serve_registry_page(&mut server, 1, registry.to_string()).await;
    let entry_yaml = text_block_fnl! {
        "packages:"
        "  - repo_owner: acme"
        "    repo_name: mixed"
        "    type: http"
        "    url: https://example.com/{{.Version}}/mixed-{{.OS}}-{{.Arch}}.tar.gz"
        "    format: tar.gz"
        "    version_source: github_tag"
        "    overrides:"
        "      - goos: windows"
        "        type: github_release"
        "        asset: mixed-windows-{{.Arch}}.zip"
        "        format: zip"
    };
    server
        .mock("GET", "/registry/v4.607.0/pkgs/acme/mixed/registry.yaml")
        .with_body(entry_yaml)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/mixed/git/ref/tags/1.0.0")
        .with_status(404)
        .create_async()
        .await;
    server
        .mock("GET", "/repos/acme/mixed/git/ref/tags/v1.0.0")
        .with_body(r#"{"ref": "refs/tags/v1.0.0"}"#)
        .create_async()
        .await;
    let unused_release = server
        .mock("GET", "/repos/acme/mixed/releases/tags/v1.0.0")
        .with_status(500)
        .expect(0)
        .create_async()
        .await;

    let linux = PlatformSelector { os: "linux".into(), cpu: "x64".into(), libc: None };
    let tool_resolver = resolver(&server).with_platforms(Some(vec![linux.clone()]), vec![linux]);
    let spec = ToolSpec::parse("aqua:acme/mixed@1.0.0").unwrap();
    let selected = tool_resolver.selected_version(&spec, None, None).await.unwrap();
    dbg!(&selected);
    assert_eq!(selected, "1.0.0");
    unused_release.assert_async().await;
}
