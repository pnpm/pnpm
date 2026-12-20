use std::collections::BTreeMap;

use mockito::{
    Matcher,
    Server,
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
    ResolveOptions,
    Resolver,
    UpdateBehavior,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use text_block_macros::text_block_fnl;

use super::{
    calc_opts,
    serve_go_registry,
    tag_items,
    wanted_go,
};
use crate::{
    MissingReleaseTime,
    entry::Entry,
    resolver::tests::{
        resolver,
        serve_registry_page,
    },
    spec::ToolSpec,
};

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

    let mut strict_server = Server::new_async().await;
    strict_server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/v1.2")
        .with_body(r#"{"ref": "refs/tags/v1.2"}"#)
        .create_async()
        .await;
    strict_server
        .mock("GET", "/repos/acme/hybrid/git/ref/tags/1.2")
        .with_body(r#"{"ref": "refs/tags/1.2"}"#)
        .create_async()
        .await;
    let skipped_releases = strict_server
        .mock("GET", Matcher::Regex("^/repos/acme/hybrid/releases/".to_string()))
        .with_status(500)
        .expect(0)
        .create_async()
        .await;
    let cutoff = "2026-02-01T00:00:00Z".parse().unwrap();
    let strict_err = resolver(&strict_server)
        .with_missing_release_time(MissingReleaseTime::Reject)
        .release_matching(&spec, &entry, Some(cutoff), Some(locked))
        .await
        .unwrap_err();
    dbg!(&strict_err);
    assert_eq!(
        strict_err.to_string(),
        "acme/hybrid 1.2 matches 1.2 but has no publication time for minimumReleaseAge",
    );
    skipped_releases.assert_async().await;
}

#[tokio::test]
async fn excluded_or_non_installable_github_release_override_skips_release_lookup() {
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
        "      - goos: darwin"
        "        type: github_release"
        "        no_asset: true"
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
    let darwin = PlatformSelector { os: "darwin".into(), cpu: "arm64".into(), libc: None };
    let tool_resolver =
        resolver(&server).with_platforms(Some(vec![linux.clone(), darwin]), vec![linux]);
    let spec = ToolSpec::parse("aqua:acme/mixed@1.0.0").unwrap();
    let selected = tool_resolver.selected_version(&spec, None, None).await.unwrap();
    dbg!(&selected);
    assert_eq!(selected, "1.0.0");
    unused_release.assert_async().await;
}
