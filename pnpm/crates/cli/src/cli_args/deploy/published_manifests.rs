use super::SelectedProject;
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::{
    Config,
    DeployedManifest,
    DeployedManifests,
};
use pnpm_exportable_manifest::{
    CreateExportableManifestOptions,
    prepare_exportable_manifest,
};
use pnpm_fs::write_atomic;
use pnpm_package_manifest::safe_read_package_json_from_dir;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The published manifests of the workspace packages, as `pnpm pack` writes
/// them, with the scripts kept. The deploy install uses the ones of the
/// packages it installs. The files live in a
/// directory inside the deploy target until this value is dropped, so drop
/// it only once the deploy install has imported them.
pub(super) struct PublishedManifests {
    _dir: tempfile::TempDir,
    manifests: Arc<DeployedManifests>,
}

impl PublishedManifests {
    /// Write the published manifest of every workspace package whose
    /// published form differs from its own `package.json`.
    pub(super) fn write(
        config: &Config,
        selected: &SelectedProject,
        deploy_dir: &Path,
    ) -> miette::Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".pnpm-deploy-manifests-")
            .tempdir_in(deploy_dir)
            .into_diagnostic()
            .wrap_err("create the directory of the deployed manifests")?;
        let catalogs = crate::cli_args::catalogs::configured_catalogs(config)?;
        let workspace_package_names = selected.workspace_packages
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        let opts = CreateExportableManifestOptions {
            catalogs: &catalogs,
            workspace_dir: config.workspace_dir.as_deref(),
            modules_dir: None,
            skip_manifest_obfuscation: true,
            embed_readme: false,
            workspace_packages: Some(&selected.workspace_packages),
            bumped_workspace_packages: Some(&workspace_package_names),
        };
        let mut manifests = HashMap::new();
        for package_dir in selected.all_package_dirs() {
            let Ok(source_dir) = dunce::canonicalize(&package_dir) else {
                continue;
            };
            if manifests.contains_key(&source_dir) {
                continue;
            }
            let file = dir
                .path()
                .join(manifests.len().to_string())
                .join("package.json");
            if let Some(deployed) = published_manifest(&package_dir, &file, &opts)? {
                manifests.insert(source_dir, deployed);
            }
        }
        Ok(Self { _dir: dir, manifests: Arc::new(manifests) })
    }

    pub(super) fn manifests(&self) -> Arc<DeployedManifests> {
        Arc::clone(&self.manifests)
    }
}

/// The manifest the package at `package_dir` is deployed with, written to
/// `file` when it is published. `None` when the package keeps its own.
fn published_manifest(
    package_dir: &Path,
    file: &Path,
    opts: &CreateExportableManifestOptions<'_>,
) -> miette::Result<Option<DeployedManifest>> {
    // Only a `package.json` is replaced. A `package.yaml` or `package.json5`
    // is installed as it is.
    let Some(original) = safe_read_package_json_from_dir(package_dir).map_err(miette::Report::new)?
    else {
        return Ok(None);
    };
    let published = match prepare_exportable_manifest(package_dir, &original, opts) {
        Ok(published) => published,
        Err(error) => {
            return Ok(Some(DeployedManifest::Unpublishable { reason: error.to_string() }));
        }
    };
    if published == original {
        return Ok(None);
    }
    let mut content = serde_json::to_string_pretty(&published).into_diagnostic()?;
    content.push('\n');
    fs::create_dir_all(file.parent().unwrap_or(file))
        .and_then(|()| write_atomic(file, content.as_bytes()))
        .into_diagnostic()
        .wrap_err_with(|| format!("write the deployed manifest of {}", package_dir.display()))?;
    Ok(Some(DeployedManifest::Published(PathBuf::from(file))))
}
