use std::sync::{
    Arc,
    Mutex,
};

use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    LatestInfo,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};

use super::BunResolver;

struct StubResolver;
impl Resolver for StubResolver {
    fn resolve<'a>(
        &'a self,
        _wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(async { Ok::<Option<ResolveResult>, ResolveError>(None) })
    }
    fn resolve_latest<'a>(
        &'a self,
        _query: &'a pnpm_resolving_resolver_base::LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok::<Option<LatestInfo>, ResolveError>(None) })
    }
}

#[derive(Default)]
struct CapturingResolver {
    seen: Mutex<Vec<Option<String>>>,
}

impl Resolver for CapturingResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        self.seen
            .lock()
            .unwrap()
            .push(wanted_dependency.bare_specifier.clone());
        Box::pin(async { Ok::<Option<ResolveResult>, ResolveError>(None) })
    }
    fn resolve_latest<'a>(
        &'a self,
        _query: &'a pnpm_resolving_resolver_base::LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok::<Option<LatestInfo>, ResolveError>(None) })
    }
}

fn resolver() -> BunResolver {
    BunResolver::new(Arc::new(ThrottledClient::new_for_installs()), Arc::new(StubResolver))
}

#[tokio::test]
async fn declines_non_bun_alias() {
    let wanted = WantedDependency {
        alias: Some("node".to_string()),
        bare_specifier: Some("runtime:1.0.0".to_string()),
        ..WantedDependency::default()
    };
    assert!(
        resolver()
            .resolve(&wanted, &ResolveOptions::default())
            .await
            .unwrap()
            .is_none(),
    );
}

#[tokio::test]
async fn declines_bun_without_runtime_prefix() {
    let wanted = WantedDependency {
        alias: Some("bun".to_string()),
        bare_specifier: Some("^1.0".to_string()),
        ..WantedDependency::default()
    };
    assert!(
        resolver()
            .resolve(&wanted, &ResolveOptions::default())
            .await
            .unwrap()
            .is_none(),
    );
}

#[tokio::test]
async fn empty_runtime_spec_delegates_latest_to_npm_resolver() {
    let npm_resolver = Arc::new(CapturingResolver::default());
    let resolver = BunResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        Arc::<CapturingResolver>::clone(&npm_resolver),
    );
    let wanted = WantedDependency {
        alias: Some("bun".to_string()),
        bare_specifier: Some("runtime:".to_string()),
        ..WantedDependency::default()
    };

    resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();

    assert_eq!(
        npm_resolver.seen
            .lock()
            .unwrap()
            .clone(),
        vec![Some("latest".to_string())],
    );
}

#[tokio::test]
async fn whitespace_runtime_spec_delegates_latest_to_npm_resolver() {
    let npm_resolver = Arc::new(CapturingResolver::default());
    let resolver = BunResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        Arc::<CapturingResolver>::clone(&npm_resolver),
    );
    let wanted = WantedDependency {
        alias: Some("bun".to_string()),
        bare_specifier: Some("runtime:  ".to_string()),
        ..WantedDependency::default()
    };

    resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();

    assert_eq!(
        npm_resolver.seen
            .lock()
            .unwrap()
            .clone(),
        vec![Some("latest".to_string())],
    );
}

const SHASUMS_FOR_THREE_PLATFORMS: &str = "\
ed52239294ad517fbe91a268146d5d2aa8a17d2d62d64873e43219078ba71c4e  bun-linux-x64.zip
a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1  bun-darwin-aarch64.zip
b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2  bun-windows-x64.zip
";

/// A locked runtime keeps its version and, when the lockfile was resolved
/// for other platforms, has its downloads read again for `resolve`.
#[tokio::test]
async fn a_locked_runtime_is_resolved_again_for_the_resolve_platforms() {
    use pnpm_lockfile::{
        LockfileResolution,
        PlatformSelector,
        VariationsResolution,
    };
    use pnpm_resolving_resolver_base::{
        CurrentPkg,
        ResolutionRefreshOptions,
        VariantPlatforms,
    };

    let mut server = mockito::Server::new_async().await;
    let _shasums = server
        .mock("GET", "/bun-v1.2.0/SHASUMS256.txt")
        .with_status(200)
        .with_body(SHASUMS_FOR_THREE_PLATFORMS)
        .create_async()
        .await;
    let platform = |os: &str, cpu: &str, libc: Option<&str>| PlatformSelector {
        os: os.to_string(),
        cpu: cpu.to_string(),
        libc: libc.map(ToString::to_string),
    };
    let resolver = resolver()
        .with_mirror(Some(&server.url()))
        .with_platforms(VariantPlatforms {
            resolve: Some(vec![
                platform("linux", "x64", Some("glibc")),
                platform("darwin", "arm64", None),
            ]),
            refresh: true,
        });
    let opts = ResolveOptions {
        refresh: ResolutionRefreshOptions {
            current_pkg: Some(CurrentPkg {
                id: "bun@runtime:1.2.0".into(),
                name: Some("bun".to_string()),
                version: Some("1.2.0".to_string()),
                resolution: LockfileResolution::Variations(VariationsResolution {
                    variants: Vec::new(),
                }),
                published_at: None,
                manifest: None,
            }),
            ..ResolutionRefreshOptions::default()
        },
        ..ResolveOptions::default()
    };
    let wanted = WantedDependency {
        alias: Some("bun".to_string()),
        bare_specifier: Some("runtime:^1.2.0".to_string()),
        ..WantedDependency::default()
    };

    let result = resolver
        .resolve(&wanted, &opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.as_str(), "bun@runtime:1.2.0");
    let LockfileResolution::Variations(variations) = &result.resolution else {
        panic!("a runtime resolves to variants, got {:?}", result.resolution);
    };
    let mut platforms: Vec<_> = variations.variants
        .iter()
        .flat_map(|variant| &variant.targets)
        .map(|target| format!("{}-{}", target.os, target.cpu))
        .collect();
    platforms.sort();
    assert_eq!(platforms, ["darwin-arm64", "linux-x64"]);
}
