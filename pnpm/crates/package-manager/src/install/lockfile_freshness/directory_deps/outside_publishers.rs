//! The workspace projects that publish from a directory outside themselves.

use super::{
    injected_manifest::{
        manifest_escapes_project,
        publishing_project_manifest,
        target_dir_within_workspace,
        target_manifest,
    },
    spec::SpecDirs,
};
use crate::install::lockfile_freshness::DependencyManifestSources;
use pnpm_package_manifest::PackageManifest;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

/// The projects whose `publishConfig.directory` leaves them, by the directory
/// it names. The resolver describes a dependency on one with the project's
/// manifest, which no search from the directory finds.
#[derive(Default)]
pub(crate) struct OutsidePublishers<'a>(HashMap<PathBuf, PublishTarget<'a>>);

#[derive(Default)]
struct PublishTarget<'a> {
    holds_project: bool,
    publishers: Vec<OutsidePublisher<'a>>,
}

pub(in crate::install::lockfile_freshness) struct OutsidePublisher<'a> {
    pub(in crate::install::lockfile_freshness) project_dir: PathBuf,
    /// The manifest the project shows its dependents.
    manifest: &'a PackageManifest,
    /// The directory the lockfile records for an injected copy.
    recorded: String,
}

impl<'a> OutsidePublishers<'a> {
    /// Index the workspace projects of `sources` for the lockfile in
    /// `lockfile_dir`.
    pub(crate) fn index(
        sources: &DependencyManifestSources<'a, 'a>,
        lockfile_dir: &Path,
    ) -> OutsidePublishers<'a> {
        let projects = sources.workspace_projects.unwrap_or(sources.declared);
        let mut by_target: HashMap<PathBuf, PublishTarget<'a>> = HashMap::new();
        for (root_dir, manifest) in projects {
            let project_dir = pnpm_fs::lexical_normalize(root_dir);
            let manifest = sources.injected
                .and_then(|manifests| manifests.get(&project_dir))
                .unwrap_or(manifest);
            let Some((target, recorded)) =
                outside_publish_dir(root_dir, manifest.value(), lockfile_dir)
            else {
                continue;
            };
            by_target
                .entry(target)
                .or_default()
                .publishers
                .push(OutsidePublisher { project_dir, manifest, recorded });
        }
        if !by_target.is_empty() {
            for (root_dir, _) in projects {
                if let Some(target) = by_target.get_mut(&pnpm_fs::lexical_normalize(root_dir)) {
                    target.holds_project = true;
                }
            }
        }
        Self(by_target)
    }

    /// The project an injected copy of `dir`, recorded as `recorded`, was
    /// resolved to. When nested projects spell the path the same way, it is
    /// the outermost one, which is above the directory.
    pub(in crate::install::lockfile_freshness) fn of_copy(
        &self,
        dir: &Path,
        recorded: &str,
    ) -> Option<&OutsidePublisher<'a>> {
        self.0
            .get(dir)?
            .publishers
            .iter()
            .filter(|publisher| publisher.recorded == recorded)
            .min_by_key(|publisher| publisher.project_dir.components().count())
    }
}

impl<'a> OutsidePublisher<'a> {
    /// The project's manifest in `manifests_by_dir`, else the one it shows its
    /// dependents.
    pub(super) fn manifest_in(
        &self,
        manifests_by_dir: &super::ProjectManifestsByDir<'a>,
    ) -> &'a Value {
        manifests_by_dir
            .get(&self.project_dir)
            .copied()
            .unwrap_or(self.manifest)
            .value()
    }
}

/// The directory the project publishes from and how the lockfile records it.
/// `None` when the recorded path has no `..` to tell it from a dependency on
/// the directory itself.
fn outside_publish_dir(
    root_dir: &Path,
    manifest: &Value,
    lockfile_dir: &Path,
) -> Option<(PathBuf, String)> {
    pnpm_package_manifest::linked_publish_directory(manifest)?;
    let package_dir =
        pnpm_resolving_npm_resolver::resolve_workspace_package_dir(root_dir, manifest);
    let recorded =
        pnpm_resolving_npm_resolver::recorded_workspace_package_dir(lockfile_dir, &package_dir);
    let recorded_path = Path::new(&recorded);
    (pnpm_fs::lexical_normalize(recorded_path) != recorded_path).then(|| {
        (pnpm_fs::lexical_normalize(&package_dir), recorded)
    })
}

/// Whether a workspace project called `name` that a link to `target_dir` can
/// stand for satisfies `satisfies`. `None` when no project called `name`
/// publishes there from outside, so the directory alone decides.
pub(super) fn publisher_satisfies(
    dirs: &SpecDirs<'_>,
    target_dir: &Path,
    name: &str,
    satisfies: impl Fn(&Value) -> bool,
) -> Option<bool> {
    if dirs.outside_publishers.0.is_empty() {
        return None;
    }
    let normalized = pnpm_fs::lexical_normalize(target_dir);
    let target = dirs.outside_publishers.0.get(&normalized)?;
    let mut named = target.publishers
        .iter()
        .filter(|publisher| {
            publisher.manifest
                .value()
                .get("name")
                .and_then(Value::as_str)
                == Some(name)
        })
        .filter(|publisher| is_trusted(dirs, publisher, &normalized))
        .peekable();
    named.peek()?;
    if named.any(|publisher| satisfies(publisher.manifest.value())) {
        return Some(true);
    }
    let other_project = if target.holds_project {
        target_manifest(dirs, target_dir)
    } else {
        publishing_project_manifest(dirs, &normalized)
    };
    Some(other_project.is_some_and(|manifest| satisfies(&manifest)))
}

/// Whether the target stays inside the workspace and the project's manifest
/// file inside the project, with symlinks resolved.
fn is_trusted(dirs: &SpecDirs<'_>, publisher: &OutsidePublisher<'_>, target: &Path) -> bool {
    pnpm_fs::is_subdir(dirs.workspace_root, target)
        && (std::fs::symlink_metadata(target).is_err()
            || target_dir_within_workspace(dirs.canonical_paths, dirs.workspace_root, target)
                .is_ok())
        && !manifest_escapes_project(dirs, &publisher.project_dir)
}

#[cfg(test)]
mod tests;
