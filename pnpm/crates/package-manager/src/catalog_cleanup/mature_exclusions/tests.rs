use crate::catalog_cleanup::{
    MatureExclusions,
    post_install_prune,
};
use pnpm_config::Config;
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::{
    LogEvent,
    Reporter,
    SilentReporter,
};
use pretty_assertions::assert_eq;
use std::{
    path::Path,
    sync::Mutex,
};
use tempfile::{
    TempDir,
    tempdir,
};

const INTEGRITY: &str = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";
const OLD: &str = "2020-01-01T00:00:00.000Z";
const NEW: &str = "2020-01-09T12:00:00.000Z";

/// A workspace whose lockfile records `foo@1.0.0` and `foo@2.0.0`, checked on
/// 2020-01-10 with a one-week `minimumReleaseAge`.
struct Workspace {
    dir: TempDir,
    config: Config,
}

impl Workspace {
    fn new(registry: &str, excludes: &[&str]) -> Self {
        let yaml = format!("minimumReleaseAgeExclude:\n  - {}\n", excludes.join("\n  - "));
        Self::with_yaml(registry, excludes, &yaml)
    }

    fn with_yaml(registry: &str, excludes: &[&str], yaml: &str) -> Self {
        let dir = tempdir().expect("temp dir");
        std::fs::write(dir.path().join("pnpm-workspace.yaml"), yaml)
            .expect("write pnpm-workspace.yaml");
        std::fs::write(
            dir.path().join("pnpm-lock.yaml"),
            format!(
                "lockfileVersion: '9.0'\n\
                 packages:\n  \
                 foo@1.0.0:\n    resolution: {{integrity: {INTEGRITY}}}\n  \
                 foo@2.0.0:\n    resolution: {{integrity: {INTEGRITY}}}\n\
                 snapshots:\n  foo@1.0.0: {{}}\n  foo@2.0.0: {{}}\n",
            ),
        )
        .expect("write pnpm-lock.yaml");
        let config = Config {
            registry: format!("{registry}/"),
            cache_dir: dir.path().join("cache"),
            minimum_release_age: Some(7 * 24 * 60),
            minimum_release_age_exclude: Some(
                excludes
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            ),
            minimum_release_age_exclude_prune: true,
            reference_time: Some(
                pnpm_time::parse_rfc3339("2020-01-10T00:00:00Z").expect("valid timestamp"),
            ),
            ..Config::new()
        };
        Self { dir, config }
    }

    async fn prune<Sink: Reporter>(&self) -> String {
        let manifest = PackageManifest::from_value(
            self.path().join("package.json"),
            serde_json::json!({ "name": "project", "version": "1.0.0" }),
        );
        post_install_prune::<Sink>(
            &self.config,
            Some(self.path()),
            &manifest,
            MatureExclusions::Prune,
        )
        .await
        .expect("cleanup runs");
        std::fs::read_to_string(self.path().join("pnpm-workspace.yaml")).unwrap_or_default()
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }
}

async fn registry_with_times(time: serde_json::Value) -> mockito::ServerGuard {
    let mut server = mockito::Server::new_async().await;
    let version = |version: &str| {
        serde_json::json!({
            "name": "foo",
            "version": version,
            "dist": {
                "integrity": INTEGRITY,
                "tarball": format!("{}/foo/-/foo-{version}.tgz", server.url()),
            },
        })
    };
    let packument = serde_json::json!({
        "name": "foo",
        "dist-tags": { "latest": "2.0.0" },
        "versions": { "1.0.0": version("1.0.0"), "2.0.0": version("2.0.0") },
        "time": time,
    });
    server
        .mock("GET", "/foo")
        .with_header("content-type", "application/json")
        .with_body(packument.to_string())
        .create_async()
        .await;
    server
}

#[tokio::test]
async fn prunes_the_versions_that_are_old_enough() {
    let server = registry_with_times(serde_json::json!({ "1.0.0": OLD, "2.0.0": NEW })).await;
    let workspace = Workspace::new(&server.url(), &["foo", "foo@1.0.0 || 2.0.0"]);

    assert_eq!(
        workspace.prune::<SilentReporter>().await,
        "minimumReleaseAgeExclude:\n  - foo\n  - foo@2.0.0\n",
    );
}

#[tokio::test]
async fn keeps_mature_versions_when_pruning_is_off() {
    let server = registry_with_times(serde_json::json!({ "1.0.0": OLD, "2.0.0": OLD })).await;
    let mut workspace = Workspace::new(&server.url(), &["foo@1.0.0"]);
    workspace.config.minimum_release_age_exclude_prune = false;

    assert_eq!(
        workspace.prune::<SilentReporter>().await,
        "minimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    );
}

/// `minimumReleaseAgeIgnoreMissingTime` lets an install accept an undated
/// version. It does not prove that the version is old enough.
#[tokio::test]
async fn keeps_a_version_without_a_publication_time() {
    let server = registry_with_times(serde_json::json!({ "1.0.0": OLD })).await;
    let workspace = Workspace::new(&server.url(), &["foo@1.0.0", "foo@2.0.0"]);
    assert!(workspace.config.minimum_release_age_ignore_missing_time);

    assert_eq!(
        workspace.prune::<SilentReporter>().await,
        "minimumReleaseAgeExclude:\n  - foo@2.0.0\n",
    );
}

#[tokio::test]
async fn keeps_the_entries_when_the_registry_is_unavailable() {
    let mut server = mockito::Server::new_async().await;
    server
        .mock("GET", mockito::Matcher::Any)
        .with_status(500)
        .create_async()
        .await;
    let workspace = Workspace::new(&server.url(), &["foo@1.0.0"]);

    assert_eq!(
        workspace.prune::<SilentReporter>().await,
        "minimumReleaseAgeExclude:\n  - foo@1.0.0\n",
    );
}

/// A repository must not start failing on the day an entry becomes old enough.
#[tokio::test]
async fn warns_when_a_mature_version_cannot_be_removed() {
    static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            if let LogEvent::Global(log) = event {
                WARNINGS
                    .lock()
                    .unwrap()
                    .push(log.message.clone());
            }
        }
    }
    let server = registry_with_times(serde_json::json!({ "1.0.0": OLD, "2.0.0": NEW })).await;
    // pnpm does not edit an inline mapping that spans several lines.
    let yaml = "agePolicy: {min: 7d,\n  exclude: [foo@1.0.0, foo@2.0.0]}\n";
    let workspace = Workspace::with_yaml(&server.url(), &["foo@1.0.0", "foo@2.0.0"], yaml);

    assert_eq!(workspace.prune::<RecordingReporter>().await, yaml);
    let warnings = WARNINGS.lock().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("Could not remove the minimumReleaseAge exclusions"),
        "{warnings:?}",
    );
}
