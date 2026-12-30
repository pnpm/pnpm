//! Adding tools that a resolver seeded with a mock GitHub resolves.

use super::super::AddError;
use crate::{
    ResolvedPackages,
    add::{
        AddResolution,
        AddResolveInputs,
        finish::finish_single_add,
        install::{
            add_install,
            single_add_seed,
        },
        manifest::SingleAddPreparation,
        range_style::SaveRangeStyle,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::SilentReporter;
use pretty_assertions::assert_eq;
use std::{
    path::Path,
    sync::Arc,
};
use tempfile::tempdir;

/// Add `package_name` to the lockfile of `config`'s project, resolving tools
/// from the GitHub API at `server_url` and the aqua registry at
/// `registry_url`.
pub(super) async fn add_tool(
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
        range_spec_style: SaveRangeStyle::Default(RangeSpecStyle::Major),
        lockfile_only: true,
        save_types: Some(false),
    };
    let owned = crate::add::AddOwned {
        tarball_mem_cache: Arc::default(),
        http_client_arc: Arc::new(ThrottledClient::default()),
        dependency_groups: None,
        included_groups: None,
        save_catalog_name: None,
        supported_architectures: None,
        save_tool: false,
    };
    let resolution = AddResolution::new(config);
    let (resolve, required) = config.tool_platforms();
    let seeded_resolver = pnpm_tool_registry_resolver::ToolRegistryResolver::new(
        Arc::clone(&owned.http_client_arc),
        pnpm_tool_registry_resolver::GitHubAuth::Anonymous,
    )
    .with_platforms(resolve, required)
    .with_release_tools(config.gh_release_tools.clone().unwrap_or_default())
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
    finish_single_add::<SilentReporter>(add, manifest, &workspace_dir, install_result).await
}

/// The file name of the download `lockfile` records for the tool `alias`.
fn locked_download(lockfile: &Lockfile, alias: &str) -> String {
    let packages = lockfile.packages.as_ref().expect("packages in lockfile");
    let (_, package) = packages
        .iter()
        .find(|(key, _)| {
            key.to_string()
                .starts_with(&format!("{alias}@gh-release:"))
        })
        .expect("the tool is locked");
    let LockfileResolution::Variations(variations) = &package.resolution else {
        panic!("a tool resolves to variations");
    };
    let LockfileResolution::Binary(binary) = &variations.variants[0].resolution else {
        panic!("a variant is a binary resolution");
    };
    binary.url
        .rsplit('/')
        .next()
        .unwrap()
        .to_string()
}

/// A project that locks tools for Linux only, where `ghReleaseTools` names
/// `kit_asset` as the asset of `acme/kit`.
fn linux_config(project_root: &Path, kit_asset: &str) -> &'static Config {
    let mut config = Config::new();
    config.store_dir = pnpm_store_dir::StoreDir::new(project_root.join("../store"));
    config.global_virtual_store_dir = config.store_dir.links();
    config.cache_dir = project_root.join("../cache");
    config.modules_dir = project_root.join("node_modules");
    config.install_state_dir = config.modules_dir.join(".pnpm");
    config.lockfile_dir = Some(project_root.to_path_buf());
    let platforms = serde_json::json!({
        "resolve": ["linux-x64"],
        "required": ["linux-x64"],
        "fetch": ["linux-x64"],
    });
    config.supported_architectures = Some(serde_json::from_value(platforms).unwrap());
    let tools = serde_json::json!({
        "acme/kit": {"asset": kit_asset},
        "acme/other": {"asset": "other-{{.OS}}-{{.Arch}}"},
    });
    config.gh_release_tools = Some(serde_json::from_value(tools).unwrap());
    config.leak()
}

/// Each repository releases its Linux build twice, so only an entry of
/// `ghReleaseTools` says which asset is the tool's.
#[tokio::test]
async fn add_resolves_the_downloads_of_a_locked_tool_again_when_its_entry_changes() {
    let mut server = mockito::Server::new_async().await;
    for tool in ["kit", "other"] {
        let assets: Vec<_> = ["linux-amd64", "linux-amd64-static"]
            .into_iter()
            .map(|platform| {
                serde_json::json!({
                    "name": format!("{tool}-{platform}"),
                    "browser_download_url": format!("{}/download/{tool}-{platform}", server.url()),
                })
            })
            .collect();
        let releases = serde_json::json!([
            {"tag_name": "v1.0.0", "published_at": "2026-02-15T00:00:00Z", "assets": assets},
        ]);
        server
            .mock("GET", format!("/repos/acme/{tool}/releases").as_str())
            .match_query(mockito::Matcher::Any)
            .with_body(releases.to_string())
            .create_async()
            .await;
    }
    server
        .mock("GET", mockito::Matcher::Regex("^/download/".to_string()))
        .with_body(b"#!/bin/sh\necho ok\n".as_slice())
        .create_async()
        .await;
    let tmp = tempdir().unwrap();
    let project_root = tmp.path().join("project");
    std::fs::create_dir_all(&project_root).unwrap();
    let mut manifest =
        PackageManifest::create_if_needed(project_root.join("package.json")).unwrap();
    let (server_url, registry_url) = (server.url(), format!("{}/registry", server.url()));
    let load = || Lockfile::load_wanted_from_dir(&project_root).unwrap().expect("lockfile written");

    let config = linux_config(&project_root, "kit-{{.OS}}-{{.Arch}}");
    add_tool("gh-release:acme/kit", config, None, &mut manifest, &server_url, &registry_url)
        .await
        .expect("the entry names the asset");
    let locked: &'static Lockfile = Box::leak(Box::new(load()));
    assert_eq!(locked_download(locked, "kit"), "kit-linux-amd64");

    let config = linux_config(&project_root, "kit-{{.OS}}-{{.Arch}}-static");
    let tool = "gh-release:acme/other";
    add_tool(tool, config, Some(locked), &mut manifest, &server_url, &registry_url)
        .await
        .expect("the locked tool is resolved with its new entry");
    let relocked = load();
    assert_eq!(locked_download(&relocked, "kit"), "kit-linux-amd64-static");
    assert_eq!(locked_download(&relocked, "other"), "other-linux-amd64");
    let recorded = relocked.settings.unwrap().gh_release_tools.unwrap();
    assert_eq!(recorded.keys().collect::<Vec<_>>(), ["acme/kit", "acme/other"]);
}
