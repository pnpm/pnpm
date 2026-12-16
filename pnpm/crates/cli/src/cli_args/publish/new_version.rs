//! `--new-version`: set the package version before publishing, mirroring
//! `pnpm version <version> --no-git-tag-version` followed by
//! `pnpm publish`. Only an exact semver version is accepted; the bump
//! keywords stay exclusive to `pnpm version`.

use super::PublishArgs;
use crate::cli_args::{
    recursive::{
        AutoExcludeRoot,
        SelectedProjectDirs,
        check_workspace_requirements,
        discover_workspace_projects,
        select_recursive_projects,
    },
    version::set_manifest_version,
};
use derive_more::{
    Display,
    Error,
};
use miette::{
    Context,
    Diagnostic,
};
use pnpm_config::Config;
use pnpm_package_manifest::PackageManifest;
use pnpm_publish::is_tarball_path;
use pnpm_reporter::LogEvent;
use pnpm_semver_include_prerelease::parse_exact_version;
use pnpm_workspace::Project;
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

#[derive(Debug, Display, Error, Diagnostic)]
enum NewVersionError {
    #[display("Invalid version argument: {raw}. Must be a valid semver version (e.g. 1.2.3)")]
    #[diagnostic(code(ERR_PNPM_INVALID_VERSION_BUMP))]
    InvalidVersion { raw: String },

    #[display("--new-version cannot be used when publishing a tarball")]
    #[diagnostic(code(ERR_PNPM_NEW_VERSION_WITH_TARBALL))]
    Tarball,
}

/// The names of the workspace packages whose manifests `--new-version`
/// rewrote, for the exportable manifest's `prefer_workspace_for` lookup.
pub(super) type BumpedPackages = Arc<HashSet<String>>;

impl PublishArgs {
    /// Reject an invalid `--new-version` value and the tarball combination
    /// before anything is changed or uploaded.
    pub(super) fn validate_new_version(&self) -> miette::Result<()> {
        if self.flags.manifest.new_version.is_some()
            && self.package.as_deref().is_some_and(is_tarball_path)
        {
            return Err(NewVersionError::Tarball.into());
        }
        self.new_version()?;
        Ok(())
    }

    /// The normalized `--new-version` value, with a leading `v` stripped as
    /// `pnpm version` strips it.
    pub(super) fn new_version(&self) -> miette::Result<Option<String>> {
        let Some(raw) = &self.flags.manifest.new_version else { return Ok(None) };
        parse_exact_version(raw)
            .map(|(text, _)| Some(text.to_owned()))
            .ok_or_else(|| NewVersionError::InvalidVersion { raw: raw.to_owned() }.into())
    }

    /// Write the `--new-version` value into the manifest of the package
    /// published from `dir`. Runs after the git checks: like
    /// `pnpm version --no-git-tag-version`, the rewrite leaves the working
    /// tree dirty on purpose.
    pub(super) fn apply_new_version(
        &self,
        dir: &Path,
        workspace_dir: Option<&Path>,
    ) -> miette::Result<Option<BumpedPackages>> {
        let Some(new_version) = self.new_version()? else { return Ok(None) };
        let project_dir = self.package
            .as_deref()
            .map(|path| dir.join(path))
            .unwrap_or_else(|| dir.to_path_buf());
        let manifest_path = pnpm_workspace::project_manifest_path(&project_dir);
        let mut bumped = HashSet::new();
        if manifest_path.exists() {
            let mut manifest = PackageManifest::from_path(manifest_path.clone())
                .wrap_err_with(|| format!("reading {}", manifest_path.display()))?;
            let publish_dir = checked_publish_directory(&manifest, workspace_dir)?;
            if let Some(name) = write_package_version(&mut manifest, publish_dir, &new_version)? {
                bumped.insert(name);
            }
        }
        Ok(Some(Arc::new(bumped)))
    }

    /// Discover the workspace, select the `--filter`ed projects, and write
    /// the `--new-version` value into the selected ones. The selection is
    /// made before the bump, which can change the graph edges.
    pub(super) fn select_and_bump_projects(
        &self,
        dir: &Path,
        workspace_root: &Path,
        config: &Config,
        emit: fn(&LogEvent),
    ) -> miette::Result<(Vec<Project>, SelectedProjectDirs, Option<BumpedPackages>)> {
        // `publish` is not in pnpm's root-auto-exclusion command set
        // (`run` / `exec` / `add` / `test`), so the workspace root stays in the
        // selection; its own name/version/private eligibility check drops it
        // from publishing.
        let (mut projects, _patterns) = discover_workspace_projects(workspace_root, config)?;
        let selection =
            select_recursive_projects(&projects, config, dir, AutoExcludeRoot::Disabled)?;
        check_workspace_requirements(&selection, config, workspace_root, emit)?;
        let selected_dirs = selection.selected_dirs();
        let bumped = self
            .new_version()?
            .map(|new_version| {
                set_projects_version(
                    &mut projects,
                    &selected_dirs,
                    config.workspace_dir.as_deref(),
                    &new_version,
                )
            })
            .transpose()?;
        Ok((projects, selected_dirs, bumped))
    }
}

/// Write `new_version` into every selected project, on disk and in
/// `projects`, as `pnpm version -r` does. Every selected publish directory is
/// checked before the first write. A name that several workspace
/// projects share is left out of the result unless all of them were bumped:
/// the workspace lookup is keyed by name and cannot tell the bumped one from
/// the others.
pub(super) fn set_projects_version(
    projects: &mut [Project],
    selected: &SelectedProjectDirs,
    workspace_dir: Option<&Path>,
    new_version: &str,
) -> miette::Result<BumpedPackages> {
    let publish_dirs = projects
        .iter()
        .map(|project| {
            selected
                .contains(&project.root_dir)
                .then(|| checked_publish_directory(&project.manifest, workspace_dir))
                .transpose()
                .map(Option::flatten)
        })
        .collect::<miette::Result<Vec<_>>>()?;
    let mut unbumped = HashSet::new();
    let mut bumped = HashSet::new();
    for (project, publish_dir) in projects.iter_mut().zip(publish_dirs) {
        if !selected.contains(&project.root_dir) {
            unbumped.extend(package_name(&project.manifest));
        } else if let Some(name) =
            write_package_version(&mut project.manifest, publish_dir, new_version)?
        {
            bumped.insert(name);
        }
    }
    bumped.retain(|name| !unbumped.contains(name));
    Ok(Arc::new(bumped))
}

/// The `publishConfig.directory` of `manifest`, checked by the rule the pack
/// applies, so an invalid one fails before any manifest is written. `None`
/// when the manifest publishes from its own directory, or is nameless and so
/// left unwritten.
fn checked_publish_directory(
    manifest: &PackageManifest,
    workspace_dir: Option<&Path>,
) -> miette::Result<Option<PathBuf>> {
    if package_name(manifest).is_none() {
        return Ok(None);
    }
    let Some(project_dir) = manifest.path().parent() else { return Ok(None) };
    let publish_dir =
        pnpm_pack::resolve_publish_directory(project_dir, workspace_dir, manifest.value())?;
    let has_own_directory = pnpm_package_manifest::publish_directory(manifest.value())
        .is_some_and(|dir| !dir.is_empty());
    Ok(has_own_directory.then_some(publish_dir))
}

/// Set and save `version` in a named `manifest`, and in the manifest of its
/// `publish_dir` when that directory already holds one, since the pack reads
/// the published version from there. Returns the package's name, or `None`
/// for a nameless manifest, which `pnpm version` skips too.
fn write_package_version(
    manifest: &mut PackageManifest,
    publish_dir: Option<PathBuf>,
    new_version: &str,
) -> miette::Result<Option<String>> {
    let Some(name) = package_name(manifest) else { return Ok(None) };
    set_manifest_version(manifest, new_version.to_owned());
    save_manifest(manifest)?;
    if let Some(publish_dir) = publish_dir {
        let manifest_path = pnpm_workspace::project_manifest_path(&publish_dir);
        if manifest_path.exists() {
            let mut published = PackageManifest::from_path(manifest_path.clone())
                .wrap_err_with(|| format!("reading {}", manifest_path.display()))?;
            set_manifest_version(&mut published, new_version.to_owned());
            save_manifest(&mut published)?;
        }
    }
    Ok(Some(name))
}

fn package_name(manifest: &PackageManifest) -> Option<String> {
    manifest
        .value()
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

fn save_manifest(manifest: &mut PackageManifest) -> miette::Result<()> {
    let path = manifest.path().to_path_buf();
    manifest
        .save()
        .wrap_err_with(|| format!("saving {}", path.display()))
}

#[cfg(test)]
mod tests;
