use std::collections::BTreeMap;

use mockito::{
    Matcher,
    Server,
    ServerGuard,
};
use pnpm_lockfile::PlatformSelector;
use pnpm_resolving_resolver_base::{
    LatestQuery,
    ResolveOptions,
    Resolver,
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

mod refresh_and_hybrid;
