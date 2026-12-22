//! The `pack` command.
//!
//! [`api`] packs a single project into a `.tgz`: it runs the
//! `prepack` / `prepare` lifecycle scripts, builds the publish manifest
//! (via [`pnpm_exportable_manifest`]), computes the file list (via
//! [`pnpm_fs_packlist`]), writes the reproducible gzipped tarball,
//! then runs `postpack`. [`to_pack_result_json`] and
//! [`format_pack_output`] render the result the way the CLI prints it.
//!
//! The recursive (`-r`) orchestration (selecting and topologically
//! sorting the workspace projects) lives in the CLI command alongside
//! pacquet's other recursive commands, and calls [`api`] per project.

pub use capabilities::{
    FsAtomicWrite,
    FsCreateDirAll,
    FsFileLen,
    FsIsExecutable,
    FsReadFile,
    Host,
};
pub use contents::sort_paths_en_locale;
pub use fetched::{
    FetchedPackOptions,
    pack_fetched_tarball,
};
pub use options::{
    PackManifestOptions,
    PackOptions,
    PackOutputLocks,
    PackOutputOptions,
    PackScripts,
};
pub use output::{
    format_pack_output,
    pack_output_parts,
    pack_output_path,
    to_pack_result_json,
};
pub use pnpm_exportable_manifest::WorkspacePackageManifest;
pub use source::{
    resolve_publish_directory,
    static_pack_sources,
};

mod capabilities;
mod collation;
mod fetched;
mod manifest_entry;
mod options;
mod source;
mod tarball;

#[cfg(test)]
mod tests;

use derive_more::{
    Display,
    Error,
};
use manifest_entry::is_manifest_entry;
use miette::Diagnostic;
use pnpm_catalogs_types::Catalogs;
use pnpm_cmd_shim::get_bins_from_package_manifest;
use pnpm_config::NodeLinker;
use pnpm_executor::{
    LifecycleScriptError,
    RunPostinstallHooks,
    run_lifecycle_hook,
};
use pnpm_exportable_manifest::{
    CreateExportableManifestError,
    CreateExportableManifestOptions,
    PrivateWorkspaceDependencies,
    PrivateWorkspaceDependencyError,
    finalize_exportable_manifest,
    prepare_exportable_manifest,
    private_workspace_dependencies,
};
use pnpm_fs::{
    lexical_normalize,
    resolve_path_with_symlinks,
};
use pnpm_fs_packlist::{
    PacklistError,
    PacklistOptions,
    packlist_with_sources,
    root_bundle_dep_names,
};
use pnpm_hooks::{
    HookContext,
    HookLogFn,
    PnpmfileHooks,
};
use pnpm_package_manifest::{
    PackageManifestError,
    project_manifest_path,
};
use pnpm_reporter::{
    HookLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use serde_json::Value;
use source::{
    PackSource,
    check_packed_bins_for_crlf,
    prepare_source,
    with_registry_readme,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The published manifest basename used in identity validation errors.
const MANIFEST_FILE_NAME: &str = "package.json";

/// Resolve existing symlink segments in a pack destination directory before
/// applying `..`, falling back to lexical normalization on error.
#[must_use]
pub fn canonicalize_pack_dir(dir: &Path) -> PathBuf {
    canonicalize_output_key(dir)
}

fn canonicalize_output_key(path: &Path) -> PathBuf {
    resolve_path_with_symlinks(path).unwrap_or_else(|_| lexical_normalize(path))
}

/// Result of packing one project.
#[derive(Debug)]
pub struct PackResult {
    /// The manifest sent to the registry as package metadata. It always
    /// carries the readme, whatever `embed_readme` says.
    pub published_manifest: Value,
    /// The `package.json` written into the tarball.
    pub packed_manifest: Value,
    /// Sorted, de-duplicated list of the tarball's contents (paths
    /// relative to the package root, `package.json` for the manifest).
    pub contents: Vec<String>,
    /// Path to the written tarball, relative to `dir` when it landed
    /// there, otherwise the absolute destination path.
    pub tarball_path: String,
    /// Total uncompressed size of all files in the tarball, in bytes.
    pub unpacked_size: u64,
    /// The written tarball's integrity and size; `None` for a dry run,
    /// which writes none.
    pub archive: Option<ArchiveDigest>,
}

/// The SRI SHA-512 and the size in bytes of a written tarball.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveDigest {
    pub integrity: String,
    pub size: u64,
}

/// JSON-serializable projection of a [`PackResult`].
#[derive(serde::Serialize)]
pub struct PackResultJson {
    pub name: String,
    pub version: String,
    pub filename: String,
    /// The written archive's SRI SHA-512; absent for a dry run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
    /// The written archive's size in bytes; absent for a dry run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub files: Vec<PackFile>,
    pub manifest: Value,
}

/// One entry of [`PackResultJson::files`].
#[derive(serde::Serialize)]
pub struct PackFile {
    pub path: String,
}

/// Failures from [`api`]. Codes that pnpm defines are preserved
/// byte-for-byte so `pnpm.io/errors` references and log consumers keep
/// matching.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum PackError {
    #[display("No package.json found in {dir}")]
    #[diagnostic(code(ERR_PNPM_NO_IMPORTER_MANIFEST_FOUND))]
    ManifestNotFound { dir: String },

    #[diagnostic(transparent)]
    ReadManifest(#[error(source)] PackageManifestError),

    #[display("{field} does not work with \"nodeLinker: {node_linker}\"")]
    #[diagnostic(
        code(ERR_PNPM_BUNDLED_DEPENDENCIES_WITHOUT_HOISTED),
        help(
            "Set \"nodeLinker: isolated\" or \"nodeLinker: hoisted\" in pnpm-workspace.yaml or delete {field} from the root package.json to resolve this error"
        )
    )]
    BundledDependenciesWithPnp { field: &'static str, node_linker: &'static str },

    #[display("Package name is not defined in the {MANIFEST_FILE_NAME}.")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_NAME_NOT_FOUND))]
    PackageNameNotFound,

    #[display("Invalid package name \"{name}\".")]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_NAME))]
    InvalidPackageName { name: String },

    #[display("Package version is not defined in the {MANIFEST_FILE_NAME}.")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_VERSION_NOT_FOUND))]
    PackageVersionNotFound,

    #[display("Invalid package version \"{version}\".")]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_VERSION))]
    InvalidPackageVersion { version: String },

    #[display(
        "Invalid publishConfig.directory \"{dir}\": must be a relative path inside the {root} directory"
    )]
    #[diagnostic(code(ERR_PNPM_INVALID_PUBLISH_DIRECTORY))]
    InvalidPublishDirectory { dir: String, root: &'static str },

    #[display("Cannot use --pack-destination and --out together")]
    #[diagnostic(code(ERR_PNPM_INVALID_OPTION))]
    OutAndPackDestination,

    #[display("Invalid --out value \"{out}\": it does not resolve to a file name")]
    #[diagnostic(code(ERR_PNPM_INVALID_OPTION))]
    InvalidOut { out: String },

    #[diagnostic(transparent)]
    CreateManifest(#[error(source)] CreateExportableManifestError),

    #[diagnostic(transparent)]
    PrivateWorkspaceDependency(#[error(source)] PrivateWorkspaceDependencyError),

    #[diagnostic(transparent)]
    Packlist(#[error(source)] PacklistError),

    #[diagnostic(transparent)]
    Lifecycle(#[error(source)] LifecycleScriptError),

    #[display("The \"beforePacking\" hook from {pnpmfile} failed: {message}")]
    #[diagnostic(code(ERR_PNPM_PACK_BEFORE_PACKING))]
    BeforePacking { pnpmfile: String, message: String },

    #[display("Failed to read {path}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACK_READ_FILE))]
    ReadFile {
        path: String,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to create directory {path}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACK_CREATE_DIR))]
    CreateDir {
        path: String,
        #[error(source)]
        source: io::Error,
    },

    #[display("Failed to write tarball to {path}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACK_WRITE_TARBALL))]
    WriteTarball {
        path: String,
        #[error(source)]
        source: io::Error,
    },

    #[display("The bin file \"{path}\" has a shebang line ending with CRLF (\\r\\n).")]
    #[diagnostic(
        code(ERR_PNPM_BIN_CRLF),
        help(
            "CRLF line endings on the shebang line break execution on Unix systems (/usr/bin/env: 'node\\r': No such file or directory). Convert line endings of \"{path}\" to LF (\\n)."
        )
    )]
    BinCrlf { path: String },

    #[display("Failed to read the tarball from {source}: {message}")]
    #[diagnostic(code(ERR_PNPM_PACK_FETCHED_TARBALL))]
    FetchedTarballUnreadable {
        #[error(not(source))]
        source: String,
        #[error(not(source))]
        message: String,
    },

    #[display("Failed to parse package.json in the tarball from {source}: {message}")]
    #[diagnostic(code(ERR_PNPM_PACK_FETCHED_TARBALL))]
    FetchedManifestInvalid {
        #[error(not(source))]
        source: String,
        #[error(not(source))]
        message: String,
    },

    #[display(
        "Failed to verify the integrity of {source}: expected {expected} but the actual integrity is {actual}"
    )]
    #[diagnostic(code(ERR_PNPM_TARBALL_INTEGRITY))]
    FetchedIntegrityMismatch {
        #[error(not(source))]
        source: String,
        #[error(not(source))]
        expected: String,
        #[error(not(source))]
        actual: String,
    },

    #[display("The tarball from {source} exceeds the {limit}-byte unpacked size limit")]
    #[diagnostic(code(ERR_PNPM_TARBALL_TOO_LARGE))]
    FetchedTarballTooLarge {
        #[error(not(source))]
        source: String,
        #[error(not(source))]
        limit: u64,
    },
}

pub async fn api<Reporter, Sys>(opts: &PackOptions) -> Result<PackResult, PackError>
where
    Reporter: self::Reporter,
    Sys: FsReadFile + FsFileLen + FsCreateDirAll + FsAtomicWrite + FsIsExecutable,
{
    let source = prepare_source::<Reporter>(opts).await?;
    pack_source::<Reporter, Sys>(opts, source).await
}

/// Pack `source`, prepared by [`prepare_source`], into an archive, then run
/// `postpack`.
async fn pack_source<Reporter, Sys>(
    opts: &PackOptions,
    source: PackSource,
) -> Result<PackResult, PackError>
where
    Reporter: self::Reporter,
    Sys: FsReadFile + FsFileLen + FsCreateDirAll + FsAtomicWrite + FsIsExecutable,
{
    let (tarball_name, pack_destination) =
        resolve_output(&opts.output, &source.normalized_name, &source.published_version)?;
    let dest_dir = resolve_dest_dir(&source.dir, &opts.output, pack_destination.as_deref());
    let dest_file = dest_dir.join(&tarball_name);
    let files_map = packed_files_map(opts, &source, &dest_file)?;
    warn_about_unlisted_dotenv_files::<Reporter>(&source.dir, &source.publish_manifest, &files_map);
    check_packed_bins_for_crlf(&files_map, &source.bins)?;
    let manifest_json = serde_json::to_string_pretty(&source.publish_manifest)
        .expect("publish manifest serializes to JSON")
        .into_bytes();

    if !opts.output.dry_run {
        create_dest_dir::<Sys>(&dest_dir)?;
    }

    // The size pass must run before `postpack`, which may delete
    // prepack-generated files that were packed. See pnpm/pnpm#12775.
    let unpacked_size =
        unpacked_size::<Sys>(&files_map, manifest_json.len() as u64, &opts.output.injected_files)?;
    let contents = packed_contents_with_injected(&files_map, &opts.output.injected_files);

    let mut archive = None;
    if !opts.output.dry_run {
        let packed =
            PackedTarball { dest_file, files_map: &files_map, manifest_json: &manifest_json };
        archive = Some(write_tarball::<Sys>(&opts.output, &packed, &source.bins).await?);
        if !opts.scripts.ignore {
            opts.scripts.run_if_present::<Reporter>(
                &opts.dir,
                &["postpack"],
                &source.entry_manifest,
            )?;
        }
    }

    let tarball_path = packed_tarball_path(&opts.dir, &source.dir, &dest_dir, &tarball_name);
    Ok(PackResult {
        published_manifest: with_registry_readme(source.publish_manifest.clone(), &source.dir)?,
        packed_manifest: source.publish_manifest,
        contents,
        tarball_path,
        unpacked_size,
        archive,
    })
}

fn packed_files_map(
    opts: &PackOptions,
    source: &PackSource,
    dest_file: &Path,
) -> Result<indexmap::IndexMap<String, PathBuf>, PackError> {
    let mut files_map = package_file_sources(
        &opts.dir,
        opts.workspace_dir.as_deref(),
        &source.dir,
        &source.publish_manifest,
    )?;
    let existing_output = if output::output_could_be_packed(&files_map, dest_file) {
        output::existing_output_entries(dest_file)?
    } else {
        Vec::new()
    };

    if let Some(output_dir) = existing_output.first().and_then(|entry| entry.parent()) {
        files_map.retain(|name, path| {
            is_manifest_entry(name)
                || !existing_output
                    .iter()
                    .any(|entry| path.file_name() == entry.file_name())
                || path
                    .parent()
                    .map(realpath_missing)
                    .as_deref()
                    != Some(output_dir)
        });
    }
    reject_unshipped_private_dependencies(source, &files_map)?;
    // A composed entry supersedes any same-named on-disk file (e.g. a stale
    // committed CHANGELOG.md), so drop it from the file map before packing.
    for (name, _) in &opts.output.injected_files {
        files_map.shift_remove(name);
    }
    Ok(files_map)
}

fn package_file_sources(
    project_dir: &Path,
    workspace_dir: Option<&Path>,
    source_dir: &Path,
    manifest: &Value,
) -> Result<indexmap::IndexMap<String, PathBuf>, PackError> {
    let project_dir = &source::anchor(project_dir)?;
    let workspace_dir = workspace_dir.map(source::anchor).transpose()?;
    let workspace_dir = workspace_dir.as_deref();
    let source_dir = &source::anchor(source_dir)?;
    let files = packlist_with_sources(
        source_dir,
        manifest,
        PacklistOptions { workspace_dir, bundled_dependencies_dir: Some(project_dir) },
    )
    .map_err(PackError::Packlist)?;
    let mut files_map = build_files_map(files);
    files_map.retain(|name, _| !is_manifest_entry(name));
    files_map.insert("package/package.json".to_string(), project_manifest_path(source_dir));
    inject_workspace_license(workspace_dir, source_dir, &mut files_map);
    Ok(files_map)
}

/// Fail when the published manifest still depends on a private workspace
/// package, unless the tarball ships that package as a bundled dependency.
/// Packlist decides what is bundled, so its file list is what is checked.
fn reject_unshipped_private_dependencies(
    source: &PackSource,
    files_map: &indexmap::IndexMap<String, PathBuf>,
) -> Result<(), PackError> {
    let shipped: Vec<String> = root_bundle_dep_names(&source.publish_manifest)
        .into_iter()
        .filter(|dep_name| {
            files_map.contains_key(&format!("package/node_modules/{dep_name}/package.json"))
        })
        .collect();
    source.private_workspace_dependencies
        .reject(&source.publish_manifest, &shipped)
        .map_err(PackError::PrivateWorkspaceDependency)
}

fn create_dest_dir<Sys: FsCreateDirAll>(dest_dir: &Path) -> Result<(), PackError> {
    Sys::create_dir_all(dest_dir)
        .map_err(|source| PackError::CreateDir { path: dest_dir.display().to_string(), source })
}

struct PackedTarball<'a> {
    dest_file: PathBuf,
    files_map: &'a indexmap::IndexMap<String, PathBuf>,
    manifest_json: &'a [u8],
}

/// Write `packed`'s tarball, and give the integrity and size of the bytes
/// written, digested as they are written.
async fn write_tarball<Sys: FsReadFile + FsIsExecutable + FsAtomicWrite>(
    opts: &PackOutputOptions,
    packed: &PackedTarball<'_>,
    bins: &[PathBuf],
) -> Result<ArchiveDigest, PackError> {
    let _output_guard = match &opts.locks {
        Some(locks) => Some(locks.lock(&packed.dest_file).await),
        None => None,
    };
    let mut digest = None;
    Sys::atomic_write(&packed.dest_file, &mut |writer| {
        let mut digesting = DigestingWriter::new(writer);
        tarball::build_tarball::<Sys>(
            &mut digesting,
            packed.files_map,
            packed.manifest_json,
            bins,
            opts.gzip_level,
            &opts.injected_files,
        )?;
        digest = Some(digesting.finish());
        Ok(())
    })
    .map_err(|error| PackError::WriteTarball {
        path: packed.dest_file.display().to_string(),
        source: error,
    })?;
    Ok(digest.expect("a written tarball has a digest"))
}

/// A writer that hashes and counts the bytes it passes on.
struct DigestingWriter<'w> {
    inner: &'w mut dyn std::io::Write,
    hasher: ssri::IntegrityOpts,
    size: u64,
}

impl<'w> DigestingWriter<'w> {
    fn new(inner: &'w mut dyn std::io::Write) -> Self {
        let hasher = ssri::IntegrityOpts::new().algorithm(ssri::Algorithm::Sha512);
        DigestingWriter { inner, hasher, size: 0 }
    }

    fn finish(self) -> ArchiveDigest {
        ArchiveDigest { integrity: self.hasher.result().to_string(), size: self.size }
    }
}

impl std::io::Write for DigestingWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.hasher.input(&buf[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

mod output;

use output::{
    packed_tarball_path,
    realpath_missing,
    resolve_dest_dir,
    resolve_output,
};

mod contents;
use contents::{
    build_files_map,
    inject_workspace_license,
    packed_contents_with_injected,
    unpacked_size,
};

mod dotenv;
use dotenv::warn_about_unlisted_dotenv_files;

mod lifecycle;
use lifecycle::apply_before_packing;

mod node_linker;
use node_linker::prevent_bundled_dependencies_with_pnp;

impl PackManifestOptions {
    pub(crate) async fn export<Reporter: self::Reporter>(
        &self,
        project_dir: &Path,
        dir: &Path,
        manifest: &Value,
    ) -> Result<(Value, PrivateWorkspaceDependencies), PackError> {
        let modules_dir = project_dir.join("node_modules");
        let options = CreateExportableManifestOptions {
            catalogs: &self.catalogs,
            workspace_dir: self.catalogs_dir.as_deref(),
            modules_dir: Some(&modules_dir),
            skip_manifest_obfuscation: self.skip_obfuscation,
            embed_readme: self.embed_readme,
            workspace_packages: self.workspace_packages.as_deref(),
            bumped_workspace_packages: self.bumped_workspace_packages.as_deref(),
        };
        let mut private_dependencies = private_workspace_dependencies(dir, manifest, &options)
            .map_err(PackError::CreateManifest)?;
        let publish_manifest = prepare_exportable_manifest(dir, manifest, &options)
            .map_err(PackError::CreateManifest)?;
        private_dependencies.record_exported(&publish_manifest);

        let publish_manifest = apply_before_packing::<Reporter>(
            project_dir,
            dir,
            publish_manifest,
            &self.before_packing_hooks,
        )
        .await?;

        let publish_manifest =
            finalize_exportable_manifest(publish_manifest).map_err(PackError::CreateManifest)?;
        Ok((publish_manifest, private_dependencies))
    }
}
