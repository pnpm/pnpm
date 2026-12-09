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
    sync::{
        Arc,
        Mutex,
    },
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

/// A Cargo index of `versions` whose `.crate` archives all pass the checks
/// but those of `broken`. A latest lookup skips the `young` ones, as
/// `minimumReleaseAge` does. Records the requirements it resolves.
struct FakeBuilder {
    versions: &'static [&'static str],
    broken: &'static [&'static str],
    young: &'static [&'static str],
    resolved: Mutex<Vec<String>>,
}

impl FakeBuilder {
    fn new(versions: &'static [&'static str], broken: &'static [&'static str]) -> Arc<Self> {
        Self::with_young(versions, broken, &[])
    }

    fn with_young(
        versions: &'static [&'static str],
        broken: &'static [&'static str],
        young: &'static [&'static str],
    ) -> Arc<Self> {
        Arc::new(FakeBuilder { versions, broken, young, resolved: Mutex::default() })
    }

    fn newest(&self, requirement: &str) -> Option<semver::Version> {
        let req = match semver::Version::parse(requirement) {
            Ok(version) => Some(semver::VersionReq::parse(&format!("={version}")).unwrap()),
            Err(_) if requirement.is_empty() => None,
            Err(_) => Some(semver::VersionReq::parse(requirement).unwrap()),
        };
        self.versions
            .iter()
            .map(|version| semver::Version::parse(version))
            .map(Result::unwrap)
            .filter(|version| match &req {
                Some(req) => req.matches(version),
                None => version.pre.is_empty(),
            })
            .max()
    }

    fn newest_mature(&self, requirement: &str) -> Option<semver::Version> {
        let req = semver::VersionReq::parse(if requirement.is_empty() { "*" } else { requirement });
        self.versions
            .iter()
            .filter(|version| !self.young.contains(version))
            .map(|version| semver::Version::parse(version))
            .map(Result::unwrap)
            .filter(|version| match &req {
                Ok(req) if !requirement.is_empty() => req.matches(version),
                _ => version.pre.is_empty(),
            })
            .max()
    }

    fn resolved(&self) -> Vec<String> {
        std::mem::take(&mut *self.resolved.lock().unwrap())
    }
}

impl CrateToolBuilder for FakeBuilder {
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        requirement: &'a str,
    ) -> BuilderFuture<'a, ResolvedCrateTool> {
        self.resolved
            .lock()
            .unwrap()
            .push(requirement.to_string());
        let version = self.newest(requirement);
        Box::pin(async move {
            let version = version.ok_or_else(|| miette::miette!("crate {name} has no version"))?;
            if self.broken.contains(&version.to_string().as_str()) {
                miette::bail!("crate {name}@{version} ships no Cargo.lock");
            }
            Ok(ResolvedCrateTool { version: version.to_string(), resolution: locked_resolution() })
        })
    }

    fn latest_versions<'a>(
        &'a self,
        _name: &'a str,
        requirements: &'a [&'a str],
    ) -> BuilderFuture<'a, Vec<Option<String>>> {
        let versions = requirements
            .iter()
            .map(|requirement| self.newest_mature(requirement).map(|version| version.to_string()))
            .collect();
        Box::pin(async move { Ok(versions) })
    }

    fn build<'a>(&'a self, _tool: LockedCrateTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(async { Ok(PathBuf::new()) })
    }

    fn build_inputs(&self) -> String {
        String::new()
    }
}

async fn latest(specifier: &str, compatible: bool) -> Option<String> {
    let info = CrateToolResolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: wanted(specifier),
                compatible,
                current_version: None,
            },
            &ResolveOptions::default(),
        )
        .await
        .unwrap()?;
    info.latest_manifest.map(|manifest| {
        manifest["version"]
            .as_str()
            .unwrap()
            .to_string()
    })
}

async fn update_latest(prev: &str) -> Result<(String, String), String> {
    let update_opts = ResolveOptions {
        refresh: ResolutionRefreshOptions { update: UpdateBehavior::Latest, ..Default::default() },
        specifier: ResolverSpecifierOptions { calc_specifier: true, ..Default::default() },
        ..Default::default()
    };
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
        .map_err(|error| error.to_string())?
        .unwrap();
    Ok((result.id.to_string(), result.normalized_bare_specifier.unwrap()))
}

/// One test, because the builder is process-wide.
#[tokio::test]
async fn resolve_latest_and_update_latest_use_builder() {
    assert_eq!(latest("aqua:nextest-rs/nextest@1", false).await, None);

    let builder = FakeBuilder::new(&["1.0.0", "1.2.0", "2.0.0", "2.1.0", "3.0.0-rc.1"], &[]);
    set_builder(Arc::clone(&builder) as Arc<dyn CrateToolBuilder>);

    assert_eq!(latest("crate:cargo-nextest@^1.0.0", false).await.as_deref(), Some("2.1.0"));
    assert_eq!(latest("crate:cargo-nextest@^1.0.0", true).await.as_deref(), Some("1.2.0"));
    assert_eq!(
        latest("crate:cargo-nextest@^3.0.0-rc.0", false).await.as_deref(),
        Some("3.0.0-rc.1"),
        "a declared prerelease ahead of the stable release is the latest",
    );
    assert_eq!(builder.resolved(), Vec::<String>::new(), "a latest query downloads nothing");

    for (prev, expected) in [
        ("crate:cargo-nextest@^1.0.0", "crate:cargo-nextest@^2.1.0"),
        ("crate:cargo-nextest@~1.0.0", "crate:cargo-nextest@~2.1.0"),
        ("crate:cargo-nextest@=1.0.0", "crate:cargo-nextest@=2.1.0"),
        ("crate:cargo-nextest@1.0.0", "crate:cargo-nextest@2.1.0"),
        ("crate:cargo-nextest@1", "crate:cargo-nextest@^2.1.0"),
        ("crate:cargo-nextest@1.2", "crate:cargo-nextest@^2.1.0"),
        ("crate:cargo-nextest@>=1.0.0, <3.0.0", "crate:cargo-nextest@>=1.0.0, <3.0.0"),
        ("crate:cargo-nextest@>=1.0.0, <2.0.0", "crate:cargo-nextest@^2.1.0"),
        ("crate:cargo-nextest", "crate:cargo-nextest"),
    ] {
        let (id, specifier) = update_latest(prev).await.unwrap();
        assert_eq!(id, "cargo-nextest@crate:2.1.0", "{prev}");
        assert_eq!(specifier, expected, "{prev}");
        assert_eq!(builder.resolved(), ["2.1.0"], "only the picked release is checked");
    }

    let (id, specifier) = update_latest("crate:cargo-nextest@^3.0.0-rc.0").await.unwrap();
    assert_eq!(id, "cargo-nextest@crate:3.0.0-rc.1");
    assert_eq!(specifier, "crate:cargo-nextest@^3.0.0-rc.1");
    assert_eq!(builder.resolved(), ["3.0.0-rc.1"]);

    set_builder(FakeBuilder::new(&["1.0.0", "2.0.0-rc.1"], &["1.0.0"]));
    let (id, _) = update_latest("crate:cargo-nextest@2.0.0-rc.1").await.unwrap();
    assert_eq!(
        id, "cargo-nextest@crate:2.0.0-rc.1",
        "an older stable release that fails its checks does not block the update",
    );

    set_builder(FakeBuilder::new(&["1.0.0", "2.0.0-rc.1"], &["2.0.0-rc.1"]));
    let error = update_latest("crate:cargo-nextest@^2.0.0-rc.0").await.unwrap_err();
    assert!(
        error.contains("2.0.0-rc.1"),
        "a picked release that fails its checks fails the update, not a downgrade: {error}",
    );

    set_builder(FakeBuilder::with_young(&["1.5.0", "2.0.0", "3.0.0"], &[], &["2.0.0", "3.0.0"]));
    let locked_opts = ResolveOptions {
        refresh: ResolutionRefreshOptions {
            update: UpdateBehavior::Latest,
            current_pkg: Some(CurrentPkg {
                id: "cargo-nextest@crate:2.0.0".to_string().into(),
                name: Some("cargo-nextest".to_string()),
                version: Some("2.0.0".to_string()),
                resolution: LockfileResolution::Crate(locked_resolution()),
                published_at: None,
                manifest: None,
            }),
            ..Default::default()
        },
        ..Default::default()
    };
    let result = CrateToolResolver
        .resolve(&wanted("crate:cargo-nextest@2.0.0"), &locked_opts)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result.id.to_string(),
        "cargo-nextest@crate:2.0.0",
        "an update keeps the locked release when minimumReleaseAge holds back every newer one",
    );

    set_builder(FakeBuilder::new(&["2.0.0-rc.1"], &[]));
    let (id, _) = update_latest("crate:cargo-nextest@2.0.0-rc.1").await.unwrap();
    assert_eq!(id, "cargo-nextest@crate:2.0.0-rc.1", "a crate with no stable release updates");
}
