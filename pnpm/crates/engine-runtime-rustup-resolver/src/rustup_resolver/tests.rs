use super::RustupResolver;
use pnpm_lockfile::{
    BinaryArchive,
    BinarySpec,
    LockfileResolution,
    PlatformSelector,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    LatestQuery,
    ResolveOptions,
    Resolver,
    VariantPlatforms,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeMap,
    sync::Arc,
};

fn resolver_with_mirror(mirror: &str, platforms: Vec<PlatformSelector>) -> RustupResolver {
    RustupResolver::new(Arc::new(ThrottledClient::new_for_installs()))
        .with_mirror(Some(mirror))
        .with_platforms(VariantPlatforms {
            resolve: Some(platforms),
            refresh: false,
            offline: false,
        })
}

fn wanted(alias: &str, bare_specifier: &str) -> WantedDependency {
    WantedDependency {
        alias: Some(alias.to_string()),
        bare_specifier: Some(bare_specifier.to_string()),
        ..WantedDependency::default()
    }
}

#[tokio::test]
async fn ignores_other_aliases_and_protocols() {
    let resolver = RustupResolver::new(Arc::new(ThrottledClient::new_for_installs()));
    let opts = ResolveOptions::default();

    assert!(
        resolver
            .resolve(&wanted("node", "tool:22"), &opts)
            .await
            .unwrap()
            .is_none(),
    );
    assert!(
        resolver
            .resolve(&wanted("rustup", "^1.0.0"), &opts)
            .await
            .unwrap()
            .is_none(),
    );
}

#[tokio::test]
async fn resolves_exact_version_with_sha256() {
    let mut server = mockito::Server::new_async().await;
    let hex_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let sha_mock = server
        .mock("GET", "/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init.sha256")
        .with_status(200)
        .with_body(format!("{hex_sha}  rustup-init\n"))
        .create_async()
        .await;

    let resolver = resolver_with_mirror(
        &server.url(),
        vec![PlatformSelector { os: "linux".to_string(), cpu: "x64".to_string(), libc: None }],
    );

    let result = resolver
        .resolve(&wanted("rustup", "tool:1.29.3"), &ResolveOptions::default())
        .await
        .unwrap()
        .expect("resolved rustup");

    sha_mock.assert_async().await;
    assert_eq!(result.id.to_string(), "rustup@runtime:1.29.3");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("runtime:1.29.3"));

    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("expected Variations resolution");
    };
    assert_eq!(variations.variants.len(), 1);
    let LockfileResolution::Binary(binary) = &variations.variants[0].resolution else {
        panic!("expected Binary resolution");
    };
    assert_eq!(
        binary.url,
        format!("{}/rustup/archive/1.29.3/x86_64-unknown-linux-gnu/rustup-init", server.url()),
    );
    assert_eq!(binary.archive, BinaryArchive::File);
    assert_eq!(
        binary.bin,
        BinarySpec::Map(BTreeMap::from([("rustup".to_string(), "rustup".to_string())])),
    );
}

#[tokio::test]
async fn resolves_wildcard_and_range_from_release_stable_toml() {
    let mut server = mockito::Server::new_async().await;
    let stable_mock = server
        .mock("GET", "/rustup/release-stable.toml")
        .with_status(200)
        .with_body("schema-version = '2'\nversion = '1.29.3'\n")
        .expect(2)
        .create_async()
        .await;
    let hex_sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let sha_mock = server
        .mock("GET", "/rustup/archive/1.29.3/aarch64-apple-darwin/rustup-init.sha256")
        .with_status(200)
        .with_body(format!("{hex_sha}  rustup-init\n"))
        .expect(2)
        .create_async()
        .await;

    let resolver = resolver_with_mirror(
        &server.url(),
        vec![PlatformSelector { os: "darwin".to_string(), cpu: "arm64".to_string(), libc: None }],
    );

    for spec in ["tool:*", "tool:^1.29.0"] {
        let result = resolver
            .resolve(&wanted("rustup", spec), &ResolveOptions::default())
            .await
            .unwrap()
            .expect("resolved rustup");
        assert_eq!(result.id.to_string(), "rustup@runtime:1.29.3");
    }

    stable_mock.assert_async().await;
    sha_mock.assert_async().await;
}

#[tokio::test]
async fn rejects_unsatisfied_range_and_resolves_latest() {
    let mut server = mockito::Server::new_async().await;
    let stable_mock = server
        .mock("GET", "/rustup/release-stable.toml")
        .with_status(200)
        .with_body("version = '1.29.3'\n")
        .expect(2)
        .create_async()
        .await;

    let resolver = resolver_with_mirror(&server.url(), Vec::new());

    let err = resolver
        .resolve(&wanted("rustup", "tool:>=2.0.0"), &ResolveOptions::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains(">=2.0.0"));

    let latest = resolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted("rustup", "tool:^1.29.0"),
                current_version: None,
                compatible: false,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap()
        .expect("latest info");
    assert_eq!(latest.latest_manifest.unwrap()["version"], "1.29.3");
    stable_mock.assert_async().await;
}

#[tokio::test]
async fn skips_missing_404_platform_assets() {
    let mut server = mockito::Server::new_async().await;
    let hex_sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let linux_mock = server
        .mock("GET", "/rustup/archive/1.24.3/x86_64-unknown-linux-gnu/rustup-init.sha256")
        .with_status(200)
        .with_body(format!("{hex_sha}  rustup-init\n"))
        .create_async()
        .await;
    let win_arm_mock = server
        .mock("GET", "/rustup/archive/1.24.3/aarch64-pc-windows-msvc/rustup-init.exe.sha256")
        .with_status(404)
        .create_async()
        .await;

    let resolver = resolver_with_mirror(
        &server.url(),
        vec![
            PlatformSelector { os: "linux".to_string(), cpu: "x64".to_string(), libc: None },
            PlatformSelector { os: "win32".to_string(), cpu: "arm64".to_string(), libc: None },
        ],
    );

    let result = resolver
        .resolve(&wanted("rustup", "tool:1.24.3"), &ResolveOptions::default())
        .await
        .unwrap()
        .expect("resolved rustup");

    linux_mock.assert_async().await;
    win_arm_mock.assert_async().await;
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("expected Variations resolution");
    };
    assert_eq!(variations.variants.len(), 1);
    assert_eq!(variations.variants[0].targets[0].os, "linux");
}

#[tokio::test]
async fn rejects_fresh_resolution_while_offline() {
    let resolver = RustupResolver::new(Arc::new(ThrottledClient::new_for_installs()))
        .with_platforms(VariantPlatforms { resolve: None, refresh: false, offline: true });
    let err = resolver
        .resolve(&wanted("rustup", "tool:1.29.3"), &ResolveOptions::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("while offline"));
}

#[tokio::test]
async fn rejects_resolve_latest_while_offline() {
    let resolver = RustupResolver::new(Arc::new(ThrottledClient::new_for_installs()))
        .with_platforms(VariantPlatforms { resolve: None, refresh: false, offline: true });
    let err = resolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted("rustup", "tool:1.29.3"),
                compatible: false,
                current_version: None,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("while offline"), "{err}");
}
