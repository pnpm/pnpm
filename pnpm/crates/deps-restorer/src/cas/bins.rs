use super::write_file;
use pnpm_cmd_shim::{
    FsWalkFiles,
    Host,
    PackageBinSource,
    get_bins_from_package_manifest_with_walk,
    link_bins_of_packages,
    read_package_manifest,
};
use pnpm_config::CAS_LOADER_FILENAME as LOADER_FILENAME;
use pnpm_package_manifest::PROJECT_MANIFEST_BASENAMES;
use pnpm_store_dir::StoreLoaderManifest as StoreManifest;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    collections::HashMap,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};
use url::Url;

pub(crate) struct BinInstall<'a> {
    pub config: &'a pnpm_config::Config,
    pub layout: &'a crate::VirtualStoreLayout,
    pub root: &'a Path,
    pub trusted_importer_ids: &'a std::collections::HashSet<String>,
    pub importers: &'a std::collections::HashMap<String, pnpm_lockfile::ProjectSnapshot>,
}

pub(super) fn write_bins(inputs: &BinInstall<'_>, manifest: &StoreManifest) -> io::Result<()> {
    validate_importers(inputs)?;
    let mut cached = HashMap::new();
    let modules_dirs = crate::ImporterModulesDirs::from_config(inputs.config, inputs.root);
    for (importer, snapshot) in inputs.importers {
        let Some(project) = manifest.packages.get(importer) else { continue };
        let mut sources = Vec::new();
        for id in project.dependencies
            .values()
            .cloned()
            .chain(tool_ids(snapshot))
        {
            if !cached.contains_key(&id) {
                let source = bin_source(inputs, manifest, &id)?;
                cached.insert(id.clone(), source);
            }
            if let Some(source) = cached.get(&id).and_then(Option::as_ref) {
                sources.push(source.clone());
            }
        }
        let directory = modules_dirs.of_importer_id(importer).join(".bin");
        link_bins_of_packages::<Host>(
            &sources,
            &directory,
            &crate::shim_link_options(inputs.config, pnpm_config::NodeLinker::Loaded),
        )
        .map_err(io::Error::other)?;
        super::bin_state::reconcile_bins(&sources, &directory)?;
    }
    Ok(())
}

/// The package ids of the importer's tools, which its entry of the package
/// map leaves out because the project cannot import them.
fn tool_ids(snapshot: &pnpm_lockfile::ProjectSnapshot) -> impl Iterator<Item = String> {
    snapshot
        .tools()
        .filter_map(|(alias, spec)| spec.version.resolved_key(alias))
        .map(|key| key.to_string())
}

fn validate_importers(inputs: &BinInstall<'_>) -> io::Result<()> {
    for importer in inputs.importers.keys() {
        if !inputs.trusted_importer_ids.contains(importer) {
            crate::validate_importer_id(importer).map_err(io::Error::other)?;
        }
    }
    Ok(())
}

fn bin_source(
    inputs: &BinInstall<'_>,
    manifest: &StoreManifest,
    id: &str,
) -> io::Result<Option<PackageBinSource>> {
    let Some(package) = manifest.packages.get(id) else { return Ok(None) };
    let hash = format!("{:x}", Sha256::digest(id.as_bytes()));
    let root = package.root
        .clone()
        .unwrap_or_else(|| {
            inputs.config
                .store_loader_dir(inputs.root)
                .join(".pnpm-loader")
                .join(&hash)
        });
    let metadata =
        read_manifest(package, &manifest.store_dir, || manifest_root(inputs, id, &root))?;
    if package.resolution.as_deref() == Some("node") {
        return Ok(Some(PackageBinSource::new(root, Arc::new(metadata))));
    }
    let commands = package_bins(package, &metadata, &root);
    if commands.is_empty() {
        return Ok(None);
    }
    let entry_dir = inputs.config.install_state_dir.join("cas-bins").join(hash);
    std::fs::create_dir_all(&entry_dir)?;
    let mut metadata = metadata;
    let mut bins = serde_json::Map::new();
    for (index, command) in commands.iter().enumerate() {
        let filename = format!("{index}.mjs");
        write_entry(
            &inputs.config.store_loader_dir(inputs.root),
            &entry_dir.join(&filename),
            &command.path,
        )?;
        bins.insert(command.name.clone(), filename.into());
    }
    metadata["bin"] = bins.into();
    Ok(Some(PackageBinSource::new(entry_dir, Arc::new(metadata))))
}

fn package_bins(
    package: &pnpm_store_dir::StoreLoaderPackage,
    metadata: &serde_json::Value,
    root: &Path,
) -> Vec<pnpm_cmd_shim::Command> {
    get_bins_from_package_manifest_with_walk(metadata, root, |directory| {
        let Some(files) = &package.files else {
            return Host::walk_files(directory).map(Iterator::collect::<Vec<_>>);
        };
        let directory = pnpm_fs::lexical_normalize(directory);
        Ok(files
            .keys()
            .map(|name| root.join(name))
            .filter(|path| is_visible_bin_entry(&directory, path))
            .collect::<Vec<_>>())
    })
}

fn is_visible_bin_entry(directory: &Path, path: &Path) -> bool {
    pnpm_fs::lexical_normalize(path)
        .strip_prefix(directory)
        .is_ok_and(|relative| {
            !relative.as_os_str().is_empty()
                && relative
                    .iter()
                    .all(|part| !part.as_encoded_bytes().starts_with(b"."))
        })
}

fn write_entry(loader_dir: &Path, path: &Path, target: &Path) -> io::Result<()> {
    let loader = file_url(&loader_dir.join(LOADER_FILENAME))?;
    let target = serde_json::to_string(target)?;
    let loader = serde_json::to_string(&loader)?;
    let source = format!(
        "#!/usr/bin/env node\nimport {loader};\nimport {{ runMain }} from 'node:module';\nprocess.argv[1] = {target};\nconst option = '--import=' + {loader};\nconst previous = process.env.NODE_OPTIONS ?? '';\nif (!previous.split(/\\s+/).includes(option)) process.env.NODE_OPTIONS = (previous + ' ' + option).trim();\nrunMain({target});\n",
    );
    write_file(path, source.as_bytes())
}

fn file_url(path: &Path) -> io::Result<String> {
    Url::from_file_path(path)
        .map(String::from)
        .map_err(|()| io::Error::other(format!("Invalid file path: {}", path.display())))
}

/// Where the package's manifest is now: `root`, or the staging directory of a
/// package this install builds, which the build phase renames to `root` once
/// built.
fn manifest_root(inputs: &BinInstall<'_>, id: &str, root: &Path) -> PathBuf {
    if holds_manifest(root) {
        return root.to_path_buf();
    }
    id.parse::<pnpm_lockfile::PackageKey>()
        .ok()
        .map(|key| inputs.layout.staging_package_dir(&key))
        .filter(|staging| holds_manifest(staging))
        .unwrap_or_else(|| root.to_path_buf())
}

fn holds_manifest(dir: &Path) -> bool {
    PROJECT_MANIFEST_BASENAMES
        .iter()
        .any(|basename| dir.join(basename).exists())
}

/// `directory` locates a package the store holds no files for. It is called
/// only for such a package, because probing for it reads the disk.
fn read_manifest(
    package: &pnpm_store_dir::StoreLoaderPackage,
    store: &Path,
    directory: impl FnOnce() -> PathBuf,
) -> io::Result<serde_json::Value> {
    let Some(files) = &package.files else {
        return read_directory_manifest(&directory());
    };
    let Some((basename, hash)) = PROJECT_MANIFEST_BASENAMES
        .iter()
        .find_map(|basename| Some((*basename, files.get(*basename)?)))
    else {
        return Ok(serde_json::json!({}));
    };
    let path = pnpm_store_dir::loader_blob_path(&store.join("files"), hash)?;
    let contents = std::fs::read_to_string(&path)?;
    pnpm_package_manifest::parse_project_manifest(Path::new(basename), &contents)
        .map_err(io::Error::other)
}

/// A package the store holds no files for is a directory on disk, such as a
/// workspace project, so its manifest may be in any project format.
fn read_directory_manifest(root: &Path) -> io::Result<serde_json::Value> {
    read_package_manifest::<Host>(root)
        .map_err(io::Error::other)?
        .ok_or_else(|| {
            let message = format!("no package manifest in {}", root.display());
            io::Error::new(io::ErrorKind::NotFound, message)
        })
}

#[cfg(test)]
mod tests;
