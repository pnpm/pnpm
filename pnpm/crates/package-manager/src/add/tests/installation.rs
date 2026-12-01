use super::{
    super::{
        Add,
        AddError,
    },
    add_jsr_selector,
    add_npm_selector,
    add_npm_selector_with_ranges,
    package_body,
};
use crate::{
    ResolvedPackages,
    add::specifier::ProtocolSelector,
};
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::SilentReporter;
use std::{
    sync::{
        Arc,
        Mutex,
    },
    time::Duration,
};
use tempfile::tempdir;

#[test]
fn protocol_selector_keys_the_manifest_entry_by_the_name_inside_the_protocol() {
    for (input, expected_name, expected_spec) in [
        ("npm:foo@^1.0.0", "foo", Some("^1.0.0")),
        ("npm:@scope/foo", "@scope/foo", None),
        ("jsr:@scope/foo@^1.0.0", "@scope/foo", Some("jsr:@scope/foo@^1.0.0")),
        ("jsr:@scope/foo", "@scope/foo", Some("jsr:@scope/foo")),
        ("workspace:foo@*", "foo", Some("workspace:foo@*")),
        ("workspace:@scope/foo@^1.0.0", "@scope/foo", Some("workspace:@scope/foo@^1.0.0")),
    ] {
        let selector = ProtocolSelector::parse(input)
            .unwrap_or_else(|error| panic!("{input} should parse: {error}"))
            .unwrap_or_else(|| panic!("{input} should name a package"));
        assert_eq!(selector.package_name(), expected_name);
        assert_eq!(selector.explicit_spec(input), expected_spec);
    }
}
#[test]
fn selectors_that_name_no_package_are_left_to_the_registry_split() {
    for input in [
        // `catalog:` is followed by a catalog name, never a package name.
        "catalog:",
        "catalog:default",
        "catalog:@scope/foo",
        // Every `workspace:` form that is a range or a path rather than a
        // name, Windows drive letters and UNC shares included.
        "workspace:*",
        "workspace:^1.0.0",
        "workspace:./pkg",
        "workspace:../pkg",
        "workspace:/tmp/pkg",
        "workspace:~/pkg",
        r"workspace:C:\repo\pkg",
        "workspace:C:/repo/pkg",
        r"workspace:\\server\pkg",
        // Plain registry selectors.
        "foo",
        "@scope/foo@^1.0.0",
    ] {
        let parsed = ProtocolSelector::parse(input)
            .unwrap_or_else(|error| panic!("{input} should parse: {error}"));
        let names_no_package = parsed.is_none();
        assert!(names_no_package, "{input} should not be read as a protocol selector");
    }
}
#[test]
fn protocol_selector_rejects_a_name_no_dependency_can_be_declared_under() {
    for input in ["npm:", "npm:@", "npm:../evil"] {
        let error = ProtocolSelector::parse(input)
            .err()
            .unwrap_or_else(|| panic!("{input} should be rejected"));
        let rejected_the_name = matches!(error, AddError::InvalidPackageName { .. });
        assert!(
            rejected_the_name,
            "{input} should be rejected as an invalid package name, got {error:?}",
        );
    }
}
#[tokio::test]
async fn add_saves_a_jsr_selector_under_its_jsr_name_with_the_picked_version_pinned() {
    assert_eq!(add_jsr_selector("jsr:@pnpm-e2e/foo").await, Some("jsr:^1.0.0".to_string()));
}
#[tokio::test]
async fn add_saves_an_npm_selector_without_a_version_at_the_default_pin() {
    assert_eq!(add_npm_selector("npm:foo").await, Some("^1.0.0".to_string()));
}
#[tokio::test]
async fn add_saves_an_npm_alias_with_the_resolved_target_range() {
    assert_eq!(add_npm_selector("v2@npm:foo").await, Some("npm:foo@^1.0.0".to_string()));
}
#[tokio::test]
async fn add_keeps_the_range_operator_of_an_npm_alias() {
    assert_eq!(add_npm_selector("v2@npm:foo@~1.0.0").await, Some("npm:foo@~1.0.0".to_string()));
}
#[tokio::test]
async fn add_saves_an_npm_alias_partial_version_as_the_resolved_range() {
    assert_eq!(add_npm_selector("v2@npm:foo@1").await, Some("npm:foo@^1.0.0".to_string()));
}
#[tokio::test]
async fn add_uses_a_workspace_declared_range_before_the_default_tag() {
    assert_eq!(
        add_npm_selector_with_ranges("foo", Some("~1.0.0"), None).await,
        Some("~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_uses_the_range_of_a_workspace_it_discovers() {
    assert_eq!(
        super::add_npm_selector_in_workspace("foo", (Some("~1.0.0"), None), false).await,
        Some("~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_uses_a_workspace_declared_range_for_an_npm_protocol_selector() {
    assert_eq!(
        add_npm_selector_with_ranges("npm:foo", Some("~1.0.0"), None).await,
        Some("~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_uses_a_workspace_declared_range_for_an_npm_alias() {
    assert_eq!(
        add_npm_selector_with_ranges("alias@npm:foo", Some("~1.0.0"), None).await,
        Some("npm:foo@~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_prefers_a_workspace_declared_range_over_a_matching_override() {
    assert_eq!(
        add_npm_selector_with_ranges("foo", Some("~1.0.0"), Some("^1.0.0")).await,
        Some("~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_ignores_an_override_of_the_target_of_an_npm_alias() {
    assert_eq!(
        add_npm_selector_with_ranges("alias@npm:foo", None, Some("~1.0.0")).await,
        Some("npm:foo@^1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_rebases_a_relative_override_path_onto_the_project() {
    assert_eq!(
        add_npm_selector_with_ranges("foo", None, Some("link:./vendor/foo")).await,
        Some("link:../vendor/foo".to_string()),
    );
}
#[tokio::test]
async fn add_uses_a_matching_override_before_the_default_tag() {
    assert_eq!(
        add_npm_selector_with_ranges("foo", None, Some("~1.0.0")).await,
        Some("~1.0.0".to_string()),
    );
}
#[tokio::test]
async fn add_reuses_shared_packument_state_for_every_selector_path() {
    #[derive(Default)]
    struct PackumentRequestState {
        active: usize,
        max_active: usize,
        total: usize,
    }

    let dir = tempdir().unwrap();
    let project_root = dir.path().join("project");
    let modules_dir = project_root.join("node_modules");
    let virtual_store_dir = modules_dir.join(".pacquet");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest = PackageManifest::create_if_needed(project_root.join("package.json"))
        .expect("create manifest");

    let package_name = "shared-package";
    let mut server = mockito::Server::new_async().await;
    let registry_url = format!("{}/", server.url());
    let response_body = package_body(package_name, &registry_url);
    let request_state = Arc::new(Mutex::new(PackumentRequestState::default()));
    let state = Arc::clone(&request_state);
    let packument = server
        .mock("GET", "/shared-package")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_chunked_body(move |writer| {
            let mut requests = state.lock().unwrap();
            requests.active += 1;
            requests.max_active = requests.max_active.max(requests.active);
            requests.total += 1;
            drop(requests);
            std::thread::sleep(Duration::from_millis(100));
            let result = writer.write_all(response_body.as_bytes());
            state.lock().unwrap().active -= 1;
            result
        })
        .expect(1)
        .create_async()
        .await;

    let mut config = Config::new();
    config.store_dir = dir.path().join("pacquet-store").into();
    config.cache_dir = dir.path().join("cache");
    config.modules_dir = modules_dir;
    config.install_state_dir = virtual_store_dir;
    config.registry = registry_url;
    config.minimum_release_age = Some(24 * 60);
    config.minimum_release_age_exclude = Some(vec![package_name.to_string()]);
    let config = config.leak();

    let http_client = ThrottledClient::default();
    let resolved_packages = ResolvedPackages::default();
    let package_names = [
        "shared-package".to_string(),
        "shared-package@^1.0.0".to_string(),
        "shared-package@^1.0.0".to_string(),
    ];
    Add {
        manifest: &mut manifest,
        options: crate::AddOptions {
            resolved_packages: &resolved_packages,
            http_client: &http_client,
            config,
            lockfile: crate::CommandLockfile::loaded(None, None),
            package_names: &package_names,
            range_spec_style: RangeSpecStyle::Patch,
            lockfile_only: true,
            save_types: false,
        },
        resources: crate::AddResources {
            tarball_mem_cache: Arc::default(),
            http_client_arc: Arc::new(ThrottledClient::default()),
            dependency_groups: Some([DependencyGroup::Prod]),
            included_groups: None,
            save_catalog_name: None,
            supported_architectures: None,
        },
    }
    .run::<SilentReporter>()
    .await
    .expect("overlapping selectors should share their packument fetch");

    {
        let requests = request_state.lock().unwrap();
        // The name is exempt from `minimumReleaseAge`, so the install reuses
        // the mirror without an `ETag` that the selectors wrote moments ago
        // instead of fetching it again.
        assert_eq!(
            (requests.max_active, requests.total),
            (1, 1),
            "every selector path and the follow-up install should share one fetch",
        );
    }
    packument.assert_async().await;
}
#[tokio::test]
async fn add_does_not_wait_for_a_slower_later_resolution_after_an_error() {
    let dir = tempdir().unwrap();
    let project_root = dir.path().join("project");
    let modules_dir = project_root.join("node_modules");
    let virtual_store_dir = modules_dir.join(".pacquet");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest = PackageManifest::create_if_needed(project_root.join("package.json"))
        .expect("create manifest");

    // The gap between the two delays is what the deadline below reads:
    // the failing selector must return well inside it while the slower
    // peer is still sleeping, with enough slack that a loaded machine
    // cannot push the fast path past the deadline.
    let packages = [("first", "a", 100), ("second", "b", 20_000)];
    let mut config = Config::new();
    config.store_dir = dir.path().join("pacquet-store").into();
    config.modules_dir = modules_dir;
    config.install_state_dir = virtual_store_dir;
    config.minimum_release_age = None;
    let mut servers = Vec::new();
    let mut mocks = Vec::new();
    let mut package_names = Vec::new();

    for (scope, name, response_delay_ms) in packages {
        let package_name = format!("@{scope}/{name}");
        let mut server = mockito::Server::new_async().await;
        config.registries_by_scope.insert(format!("@{scope}"), format!("{}/", server.url()));
        let latest_path = format!("/@{scope}%2F{name}/latest");
        let latest = server
            .mock("GET", latest_path.as_str())
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_chunked_body(move |writer| {
                std::thread::sleep(Duration::from_millis(response_delay_ms));
                writer.write_all(b"not valid package metadata")
            })
            .create_async()
            .await;
        package_names.push(package_name);
        mocks.push(latest);
        servers.push(server);
    }

    let config = config.leak();
    let http_client = ThrottledClient::default();
    let resolved_packages = ResolvedPackages::default();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        Add {
            manifest: &mut manifest,
            options: crate::AddOptions {
                resolved_packages: &resolved_packages,
                http_client: &http_client,
                config,
                lockfile: crate::CommandLockfile::loaded(None, None),
                package_names: &package_names,
                range_spec_style: RangeSpecStyle::Patch,
                lockfile_only: true,
                save_types: false,
            },
            resources: crate::AddResources {
                tarball_mem_cache: Arc::default(),
                http_client_arc: Arc::new(ThrottledClient::default()),
                dependency_groups: Some([DependencyGroup::Prod]),
                included_groups: None,
                save_catalog_name: None,
                supported_architectures: None,
            },
        }
        .run::<SilentReporter>(),
    )
    .await
    .expect("the first selector error should not wait for a slower later selector")
    .expect_err("invalid package metadata should fail resolution");

    match result {
        AddError::ResolveLatest { name, .. } => assert_eq!(name, "@first/a"),
        error => panic!("expected latest-resolution error, got {error:?}"),
    }
    mocks[0].assert_async().await;
    drop(servers);
}
/// A signed tarball URL carries its token in the query string, which
/// `redact_and_sanitize` keeps, and `reqwest` echoes the request URL back
/// in its own message, so the cause has to be scrubbed as well as the
/// specifier.
#[test]
fn a_tarball_error_chain_drops_url_secrets() {
    for url in [
        "https://example.com/pkg.tgz?token=SIGNEDSECRET",
        "https://alice:hunter2@example.com/pkg.tgz",
        "https://alice:hunter2@example.com/pkg.tgz?token=SIGNEDSECRET#frag",
        // The archive request follows redirects, so the URL a failure names
        // need not be the one the command was given.
        "https://storage.example.net/blob?X-Amz-Signature=SIGNEDSECRET",
    ] {
        // The shape `reqwest` renders for a transport failure, whose leaf
        // frames carry the reason and whose first frame carries the URL.
        let rendered = crate::add::aliasless::redacted_error_chain(&std::io::Error::other(
            format!("error sending request for url ({url}): tcp connect error"),
        ));
        eprintln!("RENDERED: {rendered}");
        assert!(!rendered.contains("SIGNEDSECRET"), "query token must not survive: {rendered}");
        assert!(!rendered.contains("hunter2"), "password must not survive: {rendered}");
        assert!(
            rendered.contains("example") && rendered.contains("tcp connect error"),
            "the host and the reason must survive: {rendered}",
        );
    }
}
/// A password containing `?` or `#` defeats the userinfo scan; it reads the
/// `?` as the end of the authority and leaves `user:pa?ss@host` in place,
/// so cutting the URL there would publish the password's prefix. Such a
/// token fails closed rather than being shortened.
#[test]
fn a_url_whose_userinfo_survives_the_scan_is_hidden_entirely() {
    for url in [
        "https://alice:hunter2?x@example.com/pkg.tgz",
        "https://alice:hunter2#x@example.com/pkg.tgz",
    ] {
        let rendered = crate::add::aliasless::redacted_error_chain(&std::io::Error::other(
            format!("error sending request for url ({url}): tcp connect error"),
        ));
        eprintln!("RENDERED: {rendered}");
        assert!(!rendered.contains("hunter"), "no part of the password may survive: {rendered}");
        assert!(rendered.contains("[hidden]"), "the URL must fail closed: {rendered}");
        assert!(rendered.contains("tcp connect error"), "the reason must survive: {rendered}");
    }
}

#[cfg(not(feature = "runtime-provisioning"))]
#[tokio::test]
async fn add_runtime_request_reports_unavailable_when_runtime_provisioning_is_disabled() {
    let dir = tempdir().unwrap();
    let project_root = dir.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest = PackageManifest::create_if_needed(project_root.join("package.json"))
        .expect("create manifest");
    let config = Config::new().leak();
    let http_client = ThrottledClient::default();
    let resolved_packages = ResolvedPackages::default();
    let package_names = ["node@runtime:22".to_string()];

    let error = Add {
        manifest: &mut manifest,
        options: crate::AddOptions {
            resolved_packages: &resolved_packages,
            http_client: &http_client,
            config,
            lockfile: crate::CommandLockfile::loaded(None, None),
            package_names: &package_names,
            range_spec_style: RangeSpecStyle::Major,
            lockfile_only: true,
            save_types: false,
        },
        resources: crate::AddResources {
            tarball_mem_cache: Arc::default(),
            http_client_arc: Arc::new(ThrottledClient::default()),
            dependency_groups: Some([DependencyGroup::Prod]),
            included_groups: None,
            save_catalog_name: None,
            supported_architectures: None,
        },
    }
    .run::<SilentReporter>()
    .await
    .expect_err("a runtime request must fail when runtime provisioning is disabled");

    assert!(matches!(error, AddError::RuntimeProvisioningUnavailable));
    assert_eq!(error.to_string(), "Runtime provisioning is not enabled in this build");
}

#[cfg(feature = "runtime-provisioning")]
#[tokio::test]
async fn add_aqua_tool_reuses_resolver_and_download_across_add_and_install() {
    use crate::add::{
        AddResolution,
        AddResolveInputs,
        finish::finish_single_add,
        install::{
            add_install,
            single_add_seed,
        },
        manifest::SingleAddPreparation,
    };

    let mut server = mockito::Server::new_async().await;
    let reg_releases = serde_json::json!([
        { "tag_name": "v5.0.0", "published_at": "2026-01-01T00:00:00Z" }
    ]);
    let reg_mock = server
        .mock("GET", "/repos/aquaproj/aqua-registry/releases")
        .match_query(mockito::Matcher::Any)
        .with_body(reg_releases.to_string())
        .expect(1)
        .create_async()
        .await;
    let entry_yaml = "packages:\n  - type: github_release\n    repo_owner: acme\n    repo_name: tool\n    asset: tool-{{.OS}}-{{.Arch}}\n    format: raw\n";
    let entry_mock = server
        .mock("GET", "/registry/v5.0.0/pkgs/acme/tool/registry.yaml")
        .with_body(entry_yaml)
        .expect(1)
        .create_async()
        .await;
    let assets: Vec<_> =
        ["linux-amd64", "linux-arm64", "darwin-amd64", "darwin-arm64", "windows-amd64.exe"]
            .into_iter()
            .map(|platform| {
                serde_json::json!({
                    "name": format!("tool-{platform}"),
                    "browser_download_url": format!("{}/download/tool-{platform}", server.url()),
                })
            })
            .collect();
    let tool_releases = serde_json::json!([
        {
            "tag_name": "v1.3.0",
            "published_at": "2026-02-15T00:00:00Z",
            "assets": assets,
        }
    ]);
    let releases_mock = server
        .mock("GET", "/repos/acme/tool/releases")
        .match_query(mockito::Matcher::Any)
        .with_body(tool_releases.to_string())
        .expect(1)
        .create_async()
        .await;
    let payload = b"#!/bin/sh\necho ok\n";
    let download_mock = server
        .mock("GET", mockito::Matcher::Regex("^/download/tool-".to_string()))
        .with_body(payload.as_slice())
        .expect(5)
        .create_async()
        .await;

    let tmp = tempdir().unwrap();
    let project_root = tmp.path().join("project");
    let store_dir = tmp.path().join("store");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest =
        PackageManifest::create_if_needed(project_root.join("package.json")).unwrap();

    let mut config_val = Config::new();
    config_val.store_dir = pnpm_store_dir::StoreDir::new(&store_dir);
    config_val.cache_dir = cache_dir;
    config_val.modules_dir = project_root.join("node_modules");
    config_val.install_state_dir = config_val.modules_dir.join(".pnpm");
    config_val.lockfile_dir = Some(project_root.clone());
    let config: &'static Config = config_val.leak();

    let http_client = ThrottledClient::default();
    let resolved_packages = ResolvedPackages::default();
    let package_names = ["aqua:acme/tool".to_string()];
    let add = crate::AddOptions {
        resolved_packages: &resolved_packages,
        http_client: &http_client,
        config,
        lockfile: crate::CommandLockfile::loaded(None, None),
        package_names: &package_names,
        range_spec_style: RangeSpecStyle::Major,
        lockfile_only: false,
        save_types: false,
    };
    let owned = crate::add::AddOwned {
        tarball_mem_cache: Arc::default(),
        http_client_arc: Arc::new(ThrottledClient::default()),
        dependency_groups: None,
        included_groups: None,
        save_catalog_name: None,
        supported_architectures: None,
    };

    let resolution = AddResolution::new(config);
    let registry_url = format!("{}/registry", server.url());
    let cache = Arc::clone(&owned.tarball_mem_cache);
    let seeded_resolver = pnpm_tool_registry_resolver::ToolRegistryResolver::new(
        Arc::clone(&owned.http_client_arc),
        pnpm_tool_registry_resolver::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &registry_url)
    .with_download_cache(move |url, integrity, bytes| {
        cache.insert_binary_download(url, integrity, bytes);
    });
    let _ = resolution.tool_resolver.set(seeded_resolver);

    let git_source_cache = Arc::new(pnpm_git_fetcher::GitSourceCache::default());
    let catalog_ctx = crate::add::manifest::read_catalog_ctx(&manifest, config).unwrap();
    let prepared = crate::add::manifest::prepare_manifest::<SilentReporter>(
        &mut manifest,
        &AddResolveInputs {
            add,
            owned: &owned,
            git_source_cache: &git_source_cache,
            resolution: &resolution,
            preferred_versions: &std::sync::OnceLock::new(),
            catalogs: &catalog_ctx.catalogs,
            prefix: &catalog_ctx.prefix,
            workspace_packages: None,
        },
        None,
    )
    .await
    .unwrap();

    let preparation = SingleAddPreparation {
        catalog_ctx,
        prepared,
        workspace: None,
        tool_resolver: resolution.into_tool_resolver(),
    };
    let (seed, workspace_dir) = single_add_seed(add, &owned, &manifest, preparation);
    let (install, tool_resolver) = add_install(add, owned, &manifest, seed);
    let install_result =
        install.run_with_tool_resolver::<SilentReporter>(tool_resolver).await.map(|()| None);
    finish_single_add::<SilentReporter>(add, &mut manifest, &workspace_dir, install_result)
        .unwrap();

    reg_mock.assert_async().await;
    entry_mock.assert_async().await;
    releases_mock.assert_async().await;
    download_mock.assert_async().await;
    assert!(project_root.join("pnpm-lock.yaml").exists());

    // Reinstall offline from the saved store with a fresh MemCache.
    let mut offline_cfg = Config::new();
    offline_cfg.store_dir = pnpm_store_dir::StoreDir::new(&store_dir);
    offline_cfg.cache_dir = tmp.path().join("cache2");
    offline_cfg.modules_dir = project_root.join("node_modules");
    offline_cfg.install_state_dir = offline_cfg.modules_dir.join(".pnpm");
    offline_cfg.lockfile_dir = Some(project_root.clone());
    offline_cfg.offline = true;
    offline_cfg.frozen_lockfile = Some(true);
    let offline_cfg: &'static Config = offline_cfg.leak();

    std::fs::remove_dir_all(project_root.join("node_modules")).unwrap();
    let lockfile = pnpm_lockfile::Lockfile::load_wanted_from_dir(&project_root)
        .unwrap()
        .expect("lockfile written");
    crate::Install::new(
        Arc::default(),
        &resolved_packages,
        (&http_client, Arc::new(ThrottledClient::default())),
        offline_cfg,
        &manifest,
        pnpm_lockfile::MaybeLazyLockfile::Loaded(Some(&lockfile)),
        vec![DependencyGroup::Dev],
    )
    .run::<SilentReporter>()
    .await
    .expect("offline reinstall should succeed from saved store");
}

#[cfg(feature = "runtime-provisioning")]
#[tokio::test]
async fn add_aqua_tool_refreshes_existing_tool_variants_on_platform_drift() {
    use crate::add::{
        AddResolution,
        AddResolveInputs,
        finish::finish_single_add,
        install::{
            add_install,
            single_add_seed,
        },
        manifest::SingleAddPreparation,
    };

    let mut server = mockito::Server::new_async().await;
    let reg_releases = serde_json::json!([
        { "tag_name": "v5.0.0", "published_at": "2026-01-01T00:00:00Z" }
    ]);
    let _reg_mock = server
        .mock("GET", "/repos/aquaproj/aqua-registry/releases")
        .match_query(mockito::Matcher::Any)
        .with_body(reg_releases.to_string())
        .create_async()
        .await;
    for tool in ["tool-a", "tool-b"] {
        let entry_yaml = format!(
            "packages:\n  - type: github_release\n    repo_owner: acme\n    repo_name: {tool}\n    asset: {tool}-{{{{.OS}}}}-{{{{.Arch}}}}\n    format: raw\n",
        );
        let _entry_mock = server
            .mock("GET", format!("/registry/v5.0.0/pkgs/acme/{tool}/registry.yaml").as_str())
            .with_body(entry_yaml)
            .create_async()
            .await;
        let assets: Vec<_> = [
            "linux-amd64",
            "linux-arm64",
            "darwin-amd64",
            "darwin-arm64",
            "windows-amd64.exe",
        ]
        .into_iter()
        .map(|platform| {
            serde_json::json!({
                "name": format!("{tool}-{platform}"),
                "browser_download_url": format!("{}/download/{tool}-{platform}", server.url()),
            })
        })
        .collect();
        let tool_releases = serde_json::json!([
            {
                "tag_name": "v1.0.0",
                "published_at": "2026-02-15T00:00:00Z",
                "assets": assets,
            }
        ]);
        let _releases_mock = server
            .mock("GET", format!("/repos/acme/{tool}/releases").as_str())
            .match_query(mockito::Matcher::Any)
            .with_body(tool_releases.to_string())
            .create_async()
            .await;
    }
    let _download_mock = server
        .mock("GET", mockito::Matcher::Regex("^/download/tool-".to_string()))
        .with_body(b"#!/bin/sh\necho ok\n".as_slice())
        .create_async()
        .await;

    let tmp = tempdir().unwrap();
    let project_root = tmp.path().join("project");
    let store_dir = tmp.path().join("store");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest =
        PackageManifest::create_if_needed(project_root.join("package.json")).unwrap();

    let registry_url = format!("{}/registry", server.url());

    // First add `tool-a` with only `linux` required/resolved.
    let mut cfg1 = Config::new();
    cfg1.store_dir = pnpm_store_dir::StoreDir::new(&store_dir);
    cfg1.cache_dir = cache_dir.clone();
    cfg1.modules_dir = project_root.join("node_modules");
    cfg1.install_state_dir = cfg1.modules_dir.join(".pnpm");
    cfg1.lockfile_dir = Some(project_root.clone());
    cfg1.supported_architectures = Some(
        serde_json::from_value(serde_json::json!({
            "resolve": ["linux-x64"],
            "required": ["linux-x64"],
            "fetch": ["linux-x64"],
        }))
        .unwrap(),
    );
    let cfg1: &'static Config = cfg1.leak();

    async fn run_add(
        package_name: &str,
        config: &'static Config,
        lockfile: Option<&'static pnpm_lockfile::Lockfile>,
        manifest: &mut PackageManifest,
        server_url: &str,
        registry_url: &str,
    ) -> Result<(), AddError> {
        let http_client = ThrottledClient::default();
        let resolved_packages = ResolvedPackages::default();
        let package_names = [package_name.to_string()];
        let add = crate::AddOptions {
            resolved_packages: &resolved_packages,
            http_client: &http_client,
            config,
            lockfile: crate::CommandLockfile::loaded(lockfile, None),
            package_names: &package_names,
            range_spec_style: RangeSpecStyle::Major,
            lockfile_only: true,
            save_types: false,
        };
        let owned = crate::add::AddOwned {
            tarball_mem_cache: Arc::default(),
            http_client_arc: Arc::new(ThrottledClient::default()),
            dependency_groups: None,
            included_groups: None,
            save_catalog_name: None,
            supported_architectures: None,
        };
        let resolution = AddResolution::new(config);
        let (resolve, required) = config.tool_platforms();
        let seeded_resolver = pnpm_tool_registry_resolver::ToolRegistryResolver::new(
            Arc::clone(&owned.http_client_arc),
            pnpm_tool_registry_resolver::GitHubAuth::Anonymous,
        )
        .with_platforms(resolve, required)
        .with_sources(server_url, registry_url);
        let _ = resolution.tool_resolver.set(seeded_resolver);

        let git_source_cache = Arc::new(pnpm_git_fetcher::GitSourceCache::default());
        let catalog_ctx = crate::add::manifest::read_catalog_ctx(manifest, config).unwrap();
        let prepared = crate::add::manifest::prepare_manifest::<SilentReporter>(
            manifest,
            &AddResolveInputs {
                add,
                owned: &owned,
                git_source_cache: &git_source_cache,
                resolution: &resolution,
                preferred_versions: &std::sync::OnceLock::new(),
                catalogs: &catalog_ctx.catalogs,
                prefix: &catalog_ctx.prefix,
                workspace_packages: None,
            },
            None,
        )
        .await
        .unwrap();
        let preparation = SingleAddPreparation {
            catalog_ctx,
            prepared,
            workspace: None,
            tool_resolver: resolution.into_tool_resolver(),
        };
        let (seed, workspace_dir) = single_add_seed(add, &owned, manifest, preparation);
        let (install, tool_resolver) = add_install(add, owned, manifest, seed);
        let install_result =
            install.run_with_tool_resolver::<SilentReporter>(tool_resolver).await.map(|()| None);
        finish_single_add::<SilentReporter>(add, manifest, &workspace_dir, install_result)
    }

    fn tool_a_has_darwin(lockfile: &pnpm_lockfile::Lockfile) -> bool {
        let packages = lockfile.packages.as_ref().expect("packages in lockfile");
        let tool_a = packages
            .iter()
            .find(|(key, _)| key.to_string().contains("tool-a"))
            .map(|(_, pkg)| pkg)
            .expect("tool-a in lockfile");
        let pnpm_lockfile::LockfileResolution::Variations(variants) = &tool_a.resolution else {
            panic!("expected variations resolution for tool-a");
        };
        variants.variants
            .iter()
            .any(|variant| {
                variant.targets
                    .iter()
                    .any(|target| target.os == "darwin")
            })
    }

    run_add("aqua:acme/tool-a", cfg1, None, &mut manifest, &server.url(), &registry_url)
        .await
        .expect("initial add should succeed");
    let lockfile1 = Box::leak(Box::new(
        pnpm_lockfile::Lockfile::load_wanted_from_dir(&project_root)
            .unwrap()
            .expect("lockfile written"),
    ));
    assert!(
        !tool_a_has_darwin(lockfile1),
        "initial lockfile should exclude darwin when resolve is [linux-x64]",
    );

    // Expand `supported_architectures` to include `darwin` and add `tool-b`.
    let mut cfg2 = Config::new();
    cfg2.store_dir = pnpm_store_dir::StoreDir::new(&store_dir);
    cfg2.cache_dir = cache_dir;
    cfg2.modules_dir = project_root.join("node_modules");
    cfg2.install_state_dir = cfg2.modules_dir.join(".pnpm");
    cfg2.lockfile_dir = Some(project_root.clone());
    cfg2.supported_architectures = Some(
        serde_json::from_value(serde_json::json!({
            "resolve": ["linux-x64", "darwin-x64"],
            "required": ["linux-x64", "darwin-x64"],
            "fetch": ["linux-x64"],
        }))
        .unwrap(),
    );
    let cfg2: &'static Config = cfg2.leak();

    run_add("aqua:acme/tool-b", cfg2, Some(lockfile1), &mut manifest, &server.url(), &registry_url)
        .await
        .expect("add after platform expansion should refresh existing tool variants");

    let lockfile2 = pnpm_lockfile::Lockfile::load_wanted_from_dir(&project_root)
        .unwrap()
        .expect("updated lockfile written");
    assert!(tool_a_has_darwin(&lockfile2), "expected refreshed tool-a variants to include darwin");
}
