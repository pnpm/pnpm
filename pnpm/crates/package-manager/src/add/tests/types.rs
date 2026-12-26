use super::{
    package_body,
    test_add,
};
use crate::add::manifest::prepare_single_add;
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::SilentReporter;

#[tokio::test]
async fn type_discovery_shares_metadata_without_fetching_unused_formats() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = mockito::Server::new_async().await;
    let registry_url = format!("{}/", registry.url());
    let mut requests = Vec::new();
    for name in ["foo", "bar", "@types/foo", "@types/bar"] {
        for (full, accept) in [
            (false, "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*"),
            (true, "application/json; q=1.0, */*"),
        ] {
            let expected = usize::from(full != name.starts_with("@types/"));
            requests.push(
                registry
                    .mock(
                        "GET",
                        mockito::Matcher::Regex(format!("(?i)^/{}$", name.replace('/', "%2f"))),
                    )
                    .match_header("accept", accept)
                    .with_header("content-type", "application/json")
                    .with_body(package_body(name, &registry_url))
                    .expect(expected)
                    .create_async()
                    .await,
            );
        }
    }
    let mut config = Config::new();
    config.registry = registry_url;
    config.minimum_release_age = None;
    config.cache_dir = dir.path().join("cache");
    let config = config.leak();
    let http_client = ThrottledClient::default();
    let names = ["foo@^1".to_string(), "bar@^1".to_string()];
    let (mut options, resources) = test_add(config, &http_client, &names, None);
    options.save_types = Some(true);
    let mut manifest = PackageManifest::create_if_needed(dir.path().join("package.json")).unwrap();
    prepare_single_add::<SilentReporter>(options, &resources, &mut manifest)
        .await
        .unwrap();
    for request in requests {
        request.assert_async().await;
    }
}

#[test]
fn runtime_and_companion_policies_share_the_add_release_age_cutoff() {
    let mut config = Config::new();
    config.minimum_release_age = Some(60);
    let config = config.leak();
    let http_client = ThrottledClient::default();
    let names = [];
    let (mut add, owned) = test_add(config, &http_client, &names, None);
    add.save_types = Some(true);
    let started_at = pnpm_time::parse_rfc3339("2026-01-01T12:00:00Z").unwrap();
    let resolution =
        crate::add::AddResolution { started_at, ..crate::add::AddResolution::new(config) };
    let inputs = crate::add::AddResolveInputs {
        add,
        owned: &owned,
        git_source_cache: &std::sync::Arc::default(),
        resolution: &resolution,
        preferred_versions: &std::sync::OnceLock::new(),
        catalogs: &pnpm_catalogs_types::Catalogs::new(),
        prefix: "",
        workspace_packages: None,
    };
    let runtime = crate::add::registry::add_pick_policy(&inputs, "foo").unwrap();
    let companion = crate::add::registry::add_pick_policy(&inputs, "@types/foo").unwrap();
    let expected = Some(started_at - jiff::SignedDuration::from_mins(60));
    assert_eq!(runtime.published_by, expected);
    assert_eq!(companion.published_by, expected);
}

#[tokio::test]
async fn resolve_types_selector_skips_workspace_offline_and_local_catalog_targets() {
    use crate::add::{
        specifier::{
            SaveOrigin,
            SaveSpecifier,
        },
        types::{
            resolve_types_selector,
            should_resolve_types,
        },
    };
    use pnpm_catalogs_types::Catalogs;
    use pnpm_config::LinkWorkspacePackages;
    use pnpm_resolving_resolver_base::{
        WorkspacePackage,
        WorkspacePackages,
    };
    use std::{
        collections::BTreeMap,
        path::PathBuf,
    };

    let dir = tempfile::tempdir().unwrap();
    let manifest = PackageManifest::create_if_needed(dir.path().join("package.json")).unwrap();
    let http_client = ThrottledClient::default();
    let names = [];

    let mut config = Config::new();
    config.link_workspace_packages = LinkWorkspacePackages::DirectOnly;
    config.prefer_workspace_packages = true;
    let config = config.leak();
    let (mut add, owned) = test_add(config, &http_client, &names, None);
    add.save_types = Some(true);
    let resolution = crate::add::AddResolution::new(config);
    let mut catalogs = Catalogs::new();
    catalogs.insert(
        "default".to_string(),
        BTreeMap::from([("local-pkg".to_string(), "^1.0.0".to_string())]),
    );
    let mut workspace_packages = WorkspacePackages::new();
    workspace_packages.insert(
        "local-pkg".to_string(),
        BTreeMap::from([(
            "1.0.0".to_string(),
            WorkspacePackage {
                root_dir: PathBuf::from("/workspace/packages/local-pkg"),
                manifest: serde_json::json!({
                    "name": "local-pkg",
                    "version": "1.0.0",
                }),
                duplicates: Vec::new(),
            },
        )]),
    );
    let inputs = crate::add::AddResolveInputs {
        add,
        owned: &owned,
        git_source_cache: &std::sync::Arc::default(),
        resolution: &resolution,
        preferred_versions: &std::sync::OnceLock::new(),
        catalogs: &catalogs,
        prefix: "",
        workspace_packages: Some(&workspace_packages),
    };

    let registry_saved = SaveSpecifier::from("^1.0.0".to_string());
    let workspace_saved = SaveSpecifier {
        specifier: "^1.0.0".to_string(),
        picked: None,
        origin: SaveOrigin::Workspace,
    };
    assert!(should_resolve_types("example", &registry_saved, &inputs));
    assert!(!should_resolve_types("example", &workspace_saved, &inputs));
    assert!(!should_resolve_types("@types/example", &registry_saved, &inputs));
    assert_eq!(
        resolve_types_selector("example", &workspace_saved, &manifest, &inputs)
            .await
            .unwrap(),
        None,
    );

    let catalog_saved = SaveSpecifier::from("catalog:".to_string());
    assert_eq!(
        resolve_types_selector("local-pkg", &catalog_saved, &manifest, &inputs)
            .await
            .unwrap(),
        None,
    );

    let mut offline_config = Config::new();
    offline_config.offline = true;
    let offline_config = offline_config.leak();
    let (mut offline_add, offline_owned) = test_add(offline_config, &http_client, &names, None);
    offline_add.save_types = Some(true);
    let offline_resolution = crate::add::AddResolution::new(offline_config);
    let offline_inputs = crate::add::AddResolveInputs {
        add: offline_add,
        owned: &offline_owned,
        git_source_cache: &std::sync::Arc::default(),
        resolution: &offline_resolution,
        preferred_versions: &std::sync::OnceLock::new(),
        catalogs: &catalogs,
        prefix: "",
        workspace_packages: None,
    };
    assert!(!should_resolve_types("example", &registry_saved, &offline_inputs));
    assert_eq!(
        resolve_types_selector("example", &registry_saved, &manifest, &offline_inputs)
            .await
            .unwrap(),
        None,
    );
}
