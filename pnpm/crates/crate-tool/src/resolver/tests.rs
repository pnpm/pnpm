use super::CrateToolResolver;
use pnpm_lockfile::{
    CrateResolution,
    LockfileResolution,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    ResolutionRefreshOptions,
    ResolveOptions,
    Resolver,
    WantedDependency,
};
use pretty_assertions::assert_eq;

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
        bin: vec!["cargo-nextest".to_string()],
        crates: std::collections::BTreeMap::new(),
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
                id: "cargo-nextest@crate:cargo-nextest@0.9.100".to_string().into(),
                name: Some("cargo-nextest".to_string()),
                version: Some("cargo-nextest@0.9.100".to_string()),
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
    assert_eq!(result.id.to_string(), "cargo-nextest@crate:cargo-nextest@0.9.100");
    assert_eq!(result.resolution, LockfileResolution::Crate(locked_resolution()));
    assert_eq!(result.alias.as_deref(), Some("nextest"));
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(manifest["name"], "cargo-nextest");
    assert_eq!(manifest["version"], "0.9.100");
    assert_eq!(
        manifest["bin"]["cargo-nextest"],
        format!("bin/cargo-nextest{}", std::env::consts::EXE_SUFFIX),
    );
}
