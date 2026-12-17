use super::{
    PypiToolResolver,
    resolved_environment,
};
use crate::{
    BuilderFuture,
    LockedPypiTool,
    PypiDistribution,
    PypiEnvironment,
    PypiToolBuilder,
    ResolvedPypiTool,
    set_builder,
};
use pnpm_lockfile::{
    LockfileResolution,
    PypiResolution,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    LatestQuery,
    ResolutionRefreshOptions,
    ResolveOptions,
    Resolver,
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
        alias: Some("lint".to_string()),
        bare_specifier: Some(bare_specifier.to_string()),
        ..Default::default()
    }
}

fn wheel(file_name: &str) -> PypiResolution {
    serde_json::from_value(serde_json::json!({
        "url": format!("https://files.example.test/{file_name}"),
        "integrity": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
    }))
    .expect("a wheel")
}

fn distribution(name: &str, version: &str) -> PypiDistribution {
    PypiDistribution {
        name: name.to_string(),
        version: version.to_string(),
        wheels: vec![wheel(&format!("{}-{version}-py3-none-any.whl", name.replace('-', "_")))],
    }
}

/// What [`FakeBuilder`] resolves every tool to.
fn resolved_tool() -> PypiEnvironment {
    PypiEnvironment {
        python: "3.13".to_string(),
        distributions: vec![distribution("fake-dep", "0.5"), distribution("fake-tool", "2.0")],
    }
}

fn locked_manifest() -> serde_json::Value {
    serde_json::json!({
        "name": "fake-tool",
        "version": "1.0",
        "engines": { "python": "3.12" },
        "dependencies": { "fake-dep": "pypi:0.4" },
    })
}

fn locked(update: UpdateBehavior) -> ResolveOptions {
    ResolveOptions {
        refresh: ResolutionRefreshOptions {
            update,
            current_pkg: Some(CurrentPkg {
                id: "fake-tool@pypi:1.0".to_string().into(),
                name: Some("fake-tool".to_string()),
                version: Some("1.0".to_string()),
                resolution: LockfileResolution::Pypi(wheel("fake_tool-1.0-py3-none-any.whl")),
                published_at: None,
                manifest: Some(Arc::new(locked_manifest())),
            }),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Resolves every request to 2.0 on Python 3.13 and records it.
#[derive(Default)]
struct FakeBuilder {
    resolved: Mutex<Vec<(String, String)>>,
}

impl PypiToolBuilder for FakeBuilder {
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        specifiers: &'a str,
    ) -> BuilderFuture<'a, ResolvedPypiTool> {
        self.resolved
            .lock()
            .unwrap()
            .push((name.to_string(), specifiers.to_string()));
        Box::pin(async {
            Ok(ResolvedPypiTool { version: "2.0".to_string(), environment: resolved_tool() })
        })
    }

    fn build<'a>(&'a self, _tool: LockedPypiTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(async { Ok(PathBuf::new()) })
    }

    fn build_inputs(&self) -> String {
        String::new()
    }
}

#[tokio::test]
async fn another_protocol_is_left_to_the_next_resolver() {
    let result = PypiToolResolver::default()
        .resolve(&wanted("crate:fake-tool@1"), &ResolveOptions::default())
        .await
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn the_locked_release_is_kept_without_resolving() {
    let result = PypiToolResolver::default()
        .resolve(&wanted("pypi:fake-tool@>=1"), &locked(UpdateBehavior::Off))
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:1.0");
    assert_eq!(
        result.resolution,
        LockfileResolution::Pypi(wheel("fake_tool-1.0-py3-none-any.whl")),
    );
    assert_eq!(result.alias.as_deref(), Some("lint"));
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(
        *manifest,
        serde_json::json!({
            "name": "fake-tool",
            "version": "1.0",
            "directories": { "bin": "bin" },
            "engines": { "python": "3.12" },
        }),
    );
    assert_eq!(resolved_environment(&manifest), None);
}

/// An entry without a Python version does not say what to install the
/// tool on.
#[tokio::test]
async fn a_locked_release_without_a_python_version_is_resolved_again() {
    set_builder(Arc::new(FakeBuilder::default()));
    let mut opts = locked(UpdateBehavior::Off);
    opts.refresh.current_pkg.as_mut().expect("a locked release").manifest = None;
    let result = PypiToolResolver::default()
        .resolve(&wanted("pypi:fake-tool@>=1"), &opts)
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:2.0");
}

#[tokio::test]
async fn a_distribution_is_resolved_under_its_normalized_name() {
    let builder = Arc::new(FakeBuilder::default());
    set_builder(Arc::clone(&builder) as Arc<dyn PypiToolBuilder>);
    let result = PypiToolResolver::default()
        .resolve(&wanted("pypi:Fake_Tool@>=1"), &ResolveOptions::default())
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:2.0");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("pypi:Fake_Tool@>=1"));
    assert_eq!(*builder.resolved.lock().unwrap(), [("fake-tool".to_string(), ">=1".to_string())]);
}

#[tokio::test]
async fn an_update_resolves_the_locked_release_again() {
    set_builder(Arc::new(FakeBuilder::default()));
    let result = PypiToolResolver::default()
        .resolve(&wanted("pypi:fake-tool@>=1"), &locked(UpdateBehavior::Compatible))
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:2.0");
    assert_eq!(
        result.resolution,
        LockfileResolution::Pypi(wheel("fake_tool-2.0-py3-none-any.whl")),
    );
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(manifest["engines"]["python"], "3.13");
    assert!(manifest.get("dependencies").is_none(), "{manifest}");
    assert_eq!(resolved_environment(&manifest), Some(resolved_tool()));
}

#[tokio::test]
async fn a_latest_lookup_claims_the_dependency_and_names_no_release() {
    let query = |specifier| LatestQuery {
        wanted_dependency: wanted(specifier),
        compatible: false,
        current_version: None,
    };
    let claimed = PypiToolResolver::default()
        .resolve_latest(&query("pypi:fake-tool"), &ResolveOptions::default())
        .await
        .unwrap()
        .expect("the dependency is claimed");
    assert!(claimed.latest_manifest.is_none());
    let other = PypiToolResolver::default()
        .resolve_latest(&query("crate:fake-tool"), &ResolveOptions::default())
        .await
        .unwrap();
    assert!(other.is_none());
}

#[tokio::test]
async fn a_locked_release_is_resolved_again_for_other_platforms() {
    let builder = Arc::new(FakeBuilder::default());
    set_builder(Arc::clone(&builder) as Arc<dyn PypiToolBuilder>);
    let result = PypiToolResolver { relock_environments: true }
        .resolve(&wanted("pypi:fake-tool@>=1"), &locked(UpdateBehavior::Off))
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(*builder.resolved.lock().unwrap(), [("fake-tool".to_string(), "==1.0".to_string())]);
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(resolved_environment(&manifest), Some(resolved_tool()));
}
