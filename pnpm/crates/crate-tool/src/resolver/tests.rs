use super::CrateToolResolver;
use crate::{
    BuilderFuture,
    CrateToolBuilder,
    LockedCrateTool,
    ResolvedCrateTool,
    set_builder,
};
use pnpm_lockfile::{
    CrateResolution,
    LockfileResolution,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LatestQuery,
    ResolutionRefreshOptions,
    ResolveOptions,
    Resolver,
    ResolverSpecifierOptions,
    UpdateBehavior,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use std::{
    path::PathBuf,
    sync::Arc,
};

fn wanted(bare_specifier: &str) -> WantedDependency {
    WantedDependency {
        alias: Some("nextest".to_string()),
        bare_specifier: Some(bare_specifier.to_string()),
        ..Default::default()
    }
}

fn locked_resolution() -> CrateResolution {
    CrateResolution {
        integrity: "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".parse().unwrap(),
    }
}

#[tokio::test]
async fn another_protocol_is_left_to_the_next_resolver() {
    let result = CrateToolResolver
        .resolve(&wanted("aqua:nextest-rs/nextest@1"), &ResolveOptions::default())
        .await
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn the_locked_release_is_kept_without_building() {
    let opts = ResolveOptions {
        refresh: ResolutionRefreshOptions {
            current_pkg: Some(CurrentPkg {
                id: "cargo-nextest@crate:0.9.100".to_string().into(),
                name: Some("cargo-nextest".to_string()),
                version: Some("0.9.100".to_string()),
                resolution: LockfileResolution::Crate(locked_resolution()),
                published_at: None,
                manifest: None,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = CrateToolResolver
        .resolve(&wanted("crate:cargo-nextest@0.9"), &opts)
        .await
        .unwrap()
        .expect("a crate is resolved");
    assert_eq!(result.id.to_string(), "cargo-nextest@crate:0.9.100");
    assert_eq!(result.resolution, LockfileResolution::Crate(locked_resolution()));
    assert_eq!(result.alias.as_deref(), Some("nextest"));
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(manifest["name"], "cargo-nextest");
    assert_eq!(manifest["version"], "0.9.100");
    assert_eq!(manifest["directories"]["bin"], "bin");
}

struct FakeBuilder;

impl CrateToolBuilder for FakeBuilder {
    fn resolve<'a>(
        &'a self,
        _name: &'a str,
        requirement: &'a str,
    ) -> BuilderFuture<'a, ResolvedCrateTool> {
        let version = if requirement.is_empty() { "2.1.0" } else { "1.2.0" };
        Box::pin(async move {
            Ok(ResolvedCrateTool { version: version.to_string(), resolution: locked_resolution() })
        })
    }

    fn latest_version<'a>(
        &'a self,
        _name: &'a str,
        requirement: &'a str,
    ) -> BuilderFuture<'a, Option<String>> {
        let version = if requirement.is_empty() { "2.1.0" } else { "1.2.0" };
        Box::pin(async move { Ok(Some(version.to_string())) })
    }

    fn build<'a>(&'a self, _tool: LockedCrateTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(async { Ok(PathBuf::new()) })
    }

    fn build_inputs(&self) -> String {
        String::new()
    }
}

#[tokio::test]
async fn resolve_latest_and_update_latest_use_builder() {
    let non_crate = CrateToolResolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted("aqua:nextest-rs/nextest@1"),
                compatible: false,
                current_version: None,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap();
    assert!(non_crate.is_none());

    set_builder(Arc::new(FakeBuilder));

    let latest = CrateToolResolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted("crate:cargo-nextest@^1.0.0"),
                compatible: false,
                current_version: None,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.latest_manifest.unwrap()["version"], "2.1.0");

    let compatible = CrateToolResolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted("crate:cargo-nextest@^1.0.0"),
                compatible: true,
                current_version: None,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(compatible.latest_manifest.unwrap()["version"], "1.2.0");

    let update_opts = ResolveOptions {
        refresh: ResolutionRefreshOptions { update: UpdateBehavior::Latest, ..Default::default() },
        specifier: ResolverSpecifierOptions { calc_specifier: true, ..Default::default() },
        ..Default::default()
    };
    for (prev, expected) in [
        ("crate:cargo-nextest@^1.0.0", "crate:cargo-nextest@^2.1.0"),
        ("crate:cargo-nextest@~1.0.0", "crate:cargo-nextest@~2.1.0"),
        ("crate:cargo-nextest@1.0.0", "crate:cargo-nextest@2.1.0"),
        ("crate:cargo-nextest@1", "crate:cargo-nextest@^2.1.0"),
    ] {
        let result = CrateToolResolver
            .resolve(
                &WantedDependency {
                    alias: Some("cargo-nextest".to_string()),
                    bare_specifier: Some(prev.to_string()),
                    prev_specifier: Some(prev.to_string()),
                    ..Default::default()
                },
                &update_opts,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.id.to_string(), "cargo-nextest@crate:2.1.0");
        assert_eq!(result.normalized_bare_specifier.as_deref(), Some(expected));
    }
}
