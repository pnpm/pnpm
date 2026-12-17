use super::PypiToolResolver;
use crate::{
    BuilderFuture,
    LockedPypiTool,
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

fn resolution(python: &str) -> PypiResolution {
    PypiResolution { python: python.to_string(), environments: Vec::new(), packages: Vec::new() }
}

fn locked(update: UpdateBehavior) -> ResolveOptions {
    ResolveOptions {
        refresh: ResolutionRefreshOptions {
            update,
            current_pkg: Some(CurrentPkg {
                id: "fake-tool@pypi:1.0".to_string().into(),
                name: Some("fake-tool".to_string()),
                version: Some("1.0".to_string()),
                resolution: LockfileResolution::Pypi(resolution("3.12")),
                published_at: None,
                manifest: None,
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
            Ok(ResolvedPypiTool { version: "2.0".to_string(), resolution: resolution("3.13") })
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
    let result = PypiToolResolver
        .resolve(&wanted("crate:fake-tool@1"), &ResolveOptions::default())
        .await
        .unwrap();
    assert!(result.is_none());
}

#[tokio::test]
async fn the_locked_release_is_kept_without_resolving() {
    let result = PypiToolResolver
        .resolve(&wanted("pypi:fake-tool@>=1"), &locked(UpdateBehavior::Off))
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:1.0");
    assert_eq!(result.resolution, LockfileResolution::Pypi(resolution("3.12")));
    assert_eq!(result.alias.as_deref(), Some("lint"));
    let manifest = result.package.manifest.expect("a manifest");
    assert_eq!(manifest["name"], "fake-tool");
    assert_eq!(manifest["version"], "1.0");
    assert_eq!(manifest["directories"]["bin"], "bin");
}

#[tokio::test]
async fn a_distribution_is_resolved_under_its_normalized_name() {
    let builder = Arc::new(FakeBuilder::default());
    set_builder(Arc::clone(&builder) as Arc<dyn PypiToolBuilder>);
    let result = PypiToolResolver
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
    let result = PypiToolResolver
        .resolve(&wanted("pypi:fake-tool@>=1"), &locked(UpdateBehavior::Compatible))
        .await
        .unwrap()
        .expect("a distribution is resolved");
    assert_eq!(result.id.to_string(), "fake-tool@pypi:2.0");
    assert_eq!(result.resolution, LockfileResolution::Pypi(resolution("3.13")));
}

#[tokio::test]
async fn a_latest_lookup_claims_the_dependency_and_names_no_release() {
    let query = |specifier| LatestQuery {
        wanted_dependency: wanted(specifier),
        compatible: false,
        current_version: None,
    };
    let claimed = PypiToolResolver
        .resolve_latest(&query("pypi:fake-tool"), &ResolveOptions::default())
        .await
        .unwrap()
        .expect("the dependency is claimed");
    assert!(claimed.latest_manifest.is_none());
    let other = PypiToolResolver
        .resolve_latest(&query("crate:fake-tool"), &ResolveOptions::default())
        .await
        .unwrap();
    assert!(other.is_none());
}
