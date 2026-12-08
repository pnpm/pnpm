mod cached_manifest;
mod download;

use super::InstallPackageBySnapshotError;
use pnpm_checkable_integrity::CheckableIntegrity;
use pnpm_graph_hasher::{
    host_arch,
    host_libc,
    host_platform,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    ByteOrder,
    LockfileResolution,
    PackageKey,
    PlatformSelector,
    Prefix,
    select_platform_variant,
    selector_cpu,
};
use pnpm_package_is_installable::{
    SupportedArchitectures,
    SupportedPlatform,
};
use pnpm_reporter::Reporter;
use pnpm_tarball::{
    ArchiveLinks,
    IgnoreEntryFilter,
    IngestTarballToStore,
    IngestZipArchiveToStore,
};
use std::sync::Arc;

/// The archive a `Variations` resolution offers for this host.
///
/// A platform asset resolution is always atomic (`BinaryResolution`);
/// pacquet's type widens to the full `LockfileResolution` for serde
/// uniformity but [`select_platform_variant`]'s docs spell out that
/// nested `Variations` would just route their picked variant's inner
/// shape back through the resolution dispatcher (no infinite recursion,
/// because this function does not call back into the variant selector).
/// Only `Binary` is recognised; anything else is either a corrupt
/// lockfile or a future shape pacquet hasn't learned about yet, so it is
/// rejected loudly rather than silently routed through.
pub(super) fn binary_variant_for_host<'a>(
    variations: &'a pnpm_lockfile::VariationsResolution,
    package_key: &PackageKey,
    runtime_platform_selector: &pnpm_lockfile::PlatformSelector,
) -> Result<&'a pnpm_lockfile::BinaryResolution, InstallPackageBySnapshotError> {
    let Some(variant) = select_platform_variant(&variations.variants, runtime_platform_selector)
    else {
        return Err(InstallPackageBySnapshotError::NoMatchingPlatformVariant {
            package_key: package_key.to_string(),
            selected_target: format!(
                "os = `{}`, cpu = `{}`, libc = `{:?}`",
                runtime_platform_selector.os,
                runtime_platform_selector.cpu,
                runtime_platform_selector.libc,
            ),
            available_targets: render_variant_targets(&variations.variants),
        });
    };
    let LockfileResolution::Binary(binary) = &variant.resolution else {
        return Err(InstallPackageBySnapshotError::VariantHasNonBinaryResolution {
            package_key: package_key.to_string(),
            inner_kind: match &variant.resolution {
                LockfileResolution::Tarball(_) => "tarball",
                LockfileResolution::Registry(_) => "registry",
                LockfileResolution::Directory(_) => "directory",
                LockfileResolution::Git(_) => "git",
                LockfileResolution::Variations(_) => "variations",
                LockfileResolution::Custom(_) => "custom",
                // Already matched above; reach is unreachable.
                LockfileResolution::Binary(_) => "binary",
            },
        });
    };
    Ok(binary)
}
/// Build the host's [`PlatformSelector`] for runtime-variant
/// matching, from the host's os, cpu, and libc (the latter only on
/// Linux).
///
/// Translating `host_libc()`'s `"unknown"` to `None` lets
/// [`select_platform_variant`]'s asymmetric libc rule apply
/// consistently: `None` and `Some("glibc")` both require the
/// variant to omit `libc`, and `Some("musl")` requires an exact
/// match.
#[must_use]
pub fn host_platform_selector() -> PlatformSelector {
    let libc = match host_libc() {
        "unknown" => None,
        other => Some(other.to_string()),
    };
    let byte_order = ByteOrder::of_target_arch(pnpm_detect_libc::host_target_arch());
    PlatformSelector {
        os: host_platform().to_string(),
        cpu: selector_cpu(host_platform(), host_arch(), byte_order).to_string(),
        libc,
    }
}
/// Resolve the runtime archive selector from `supportedArchitectures`.
///
/// Exactly one archive is installed per runtime, so the host's own
/// platform is preferred: an archive built for another platform cannot
/// run here.
///
/// <https://github.com/pnpm/pnpm/issues/13898>
#[must_use]
pub fn runtime_platform_selector(supported: Option<&SupportedArchitectures>) -> PlatformSelector {
    let host = host_platform_selector();
    match supported {
        Some(SupportedArchitectures::Platforms(platforms)) => runtime_platform_of(platforms, host),
        Some(SupportedArchitectures::Axes(axes)) => PlatformSelector {
            os: pick_supported(axes.os.as_deref(), Some(&host.os)).unwrap_or(&host.os).to_string(),
            cpu: pick_supported(axes.cpu.as_deref(), Some(&host.cpu))
                .unwrap_or(&host.cpu)
                .to_string(),
            libc: pick_supported(axes.libc.as_deref(), host.libc.as_deref()).map(str::to_string),
        },
        Some(SupportedArchitectures::Policy(_)) | None => host,
    }
}

/// The archive a platform list asks for: this machine's own platform
/// when the list names it, and the first platform it names otherwise.
///
/// A C library pnpm could not read leaves the host without one, so it
/// matches no Linux platform and the first named one is taken. That is
/// the right way to be wrong: which C library this machine has is
/// exactly what could not be determined, and a platform the list names
/// is at least one the workspace prepared for.
pub(super) fn runtime_platform_of(
    platforms: &[SupportedPlatform],
    host: PlatformSelector,
) -> PlatformSelector {
    let mut first = None;
    for platform in platforms {
        let SupportedPlatform::Named(named) = platform else { return host };
        let selector = pnpm_config::Config::platform_selector(named);
        if selector == host {
            return host;
        }
        first.get_or_insert(selector);
    }
    first.unwrap_or(host)
}
pub(super) fn pick_supported<'a>(
    requested: Option<&'a [String]>,
    host_value: Option<&'a str>,
) -> Option<&'a str> {
    let Some(requested) = requested.filter(|requested| !requested.is_empty()) else {
        return host_value;
    };
    if requested
        .iter()
        .any(|value| value == "current" || Some(value.as_str()) == host_value)
    {
        return host_value;
    }
    requested.first().map(String::as_str)
}
/// Hand-coded matcher for the
/// `^(?:(?:lib/)?node_modules/(?:npm|corepack)(?:/|$)|bin/(?:npm|npx|corepack)$|(?:npm|npx|corepack)(?:\.(?:cmd|ps1))?$)`
/// regex. Used as the archive-entry filter when extracting a Node.js
/// runtime archive: pnpm bundles `npm` + `corepack` in the tarball,
/// but pacquet (and pnpm) install pnpm itself as the package
/// manager, so the bundled tooling is dead weight and would also
/// shadow the user's pnpm via `node_modules/.bin/`. Stripping these
/// entries during the CAS write keeps the runtime artifact in the
/// store free of the bundled tooling without a post-hoc cleanup.
///
/// The hand-coded matcher avoids pulling a regex engine into
/// [`pnpm_tarball`].
pub(super) fn node_extras_filter(path: &str) -> bool {
    bundled_tooling_module(path) || bundled_tooling_bin(path) || bundled_tooling_root_entry(path)
}
/// `^(?:lib/)?node_modules/(?:npm|corepack)(?:/|$)`
pub(super) fn bundled_tooling_module(path: &str) -> bool {
    let after_lib = path.strip_prefix("lib/").unwrap_or(path);
    let Some(rest) = after_lib.strip_prefix("node_modules/") else {
        return false;
    };
    ["npm", "corepack"]
        .into_iter()
        .any(|name| {
            rest.strip_prefix(name)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
        })
}
/// `^bin/(?:npm|npx|corepack)$`
pub(super) fn bundled_tooling_bin(path: &str) -> bool {
    path.strip_prefix("bin/")
        .is_some_and(|rest| matches!(rest, "npm" | "npx" | "corepack"))
}
/// `^(?:npm|npx|corepack)(?:\.(?:cmd|ps1))?$`
///
/// These are *not* under `bin/`; they live at the runtime archive root
/// after the `node-vX.Y.Z-<platform>-<arch>/` prefix strip.
pub(super) fn bundled_tooling_root_entry(path: &str) -> bool {
    let stem = path
        .strip_suffix(".cmd")
        .or_else(|| path.strip_suffix(".ps1"))
        .unwrap_or(path);
    matches!(stem, "npm" | "npx" | "corepack")
}
/// Build the per-fetch [`IgnoreEntryFilter`] for the package being
/// installed.
///
/// The filter is cached in a [`std::sync::LazyLock`] so per-snapshot
/// `Arc::clone`s share one trait object. `IgnoreEntryFilter` is
/// a `dyn Fn`, so cheap to clone, and we don't want to allocate
/// the Arc once per runtime install.
pub(crate) fn archive_filter_for(package_key: &PackageKey) -> Option<Arc<IgnoreEntryFilter>> {
    if package_key.name.scope.is_some() || package_key.name.bare != "node" {
        return None;
    }
    static FILTER: std::sync::LazyLock<Arc<IgnoreEntryFilter>> = std::sync::LazyLock::new(|| {
        // `fn(&str) -> bool` implements `Fn(&str) -> bool + Send +
        // Sync`, so an `Arc<fn(...)>` unsizes to
        // `Arc<dyn Fn(...) + Send + Sync>` (the trait-object type
        // `IgnoreEntryFilter` aliases). The explicit type
        // annotation drives the unsizing coercion.
        let inner: Arc<IgnoreEntryFilter> = Arc::new(node_extras_filter);
        inner
    });
    Some(Arc::clone(&FILTER))
}
/// Fetch a [`BinaryResolution`] into the CAS, returning the
/// per-file `{relative_path → cas_path}` map the snapshot's virtual
/// directory needs. Dispatches on the archive type:
///
/// - [`BinaryArchive::Tarball`] uses [`IngestTarballToStore`]
///   with `package_unpacked_size: None` (binary archives don't
///   carry that hint).
/// - [`BinaryArchive::File`], [`BinaryArchive::Gz`], and
///   [`BinaryArchive::TarXz`] use [`pnpm_tarball::IngestDownloadToStore`].
/// - [`BinaryArchive::Zip`] uses [`IngestZipArchiveToStore`]
///   with `archive_prefix: binary.prefix.as_deref()` so the runtime
///   archive's top-level wrapper (e.g.
///   `node-v22.0.0-darwin-arm64/`) is stripped before the CAS keys
///   are written.
pub(crate) async fn fetch_binary_resolution_to_cas<Reporter: self::Reporter>(
    binary: &BinaryResolution,
    download: &IngestTarballToStore<'_>,
    package_key: &PackageKey,
    ignore_file_pattern: Option<Arc<IgnoreEntryFilter>>,
    mem_cache: Option<&pnpm_tarball::MemCache>,
) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
    let package_id = package_key.pkg_id();
    // A binary has no unverified fetch.
    let Some(integrity) = CheckableIntegrity::new(&binary.integrity) else {
        return Err(InstallPackageBySnapshotError::MissingTarballIntegrity {
            package_key: package_key.to_string(),
        });
    };

    // Synthesize the `package.json` runtime archives (Node.js / Bun /
    // Deno) don't ship, and hand it to the fetcher as `append_manifest`.
    // The fetcher folds it into both this install's `cas_paths` and the
    // persisted store-index row (its `files` map and bundled `manifest`),
    // so a later *warm* install (which materializes straight from the
    // row and never re-runs this function) still lands a `package.json`
    // slot and lets the bin linker find the runtime's bin. The object
    // carries `name`, `version`, and `bin`, the three fields pacquet's
    // bin linking and `dlx` look at.
    let manifest_bytes = synthesize_runtime_manifest_bytes(package_key, binary)?;
    let links = archive_links(package_key, binary);
    if links == ArchiveLinks::Skip
        && let Some(paths) = crate::block_in_place_if_multi_thread(|| {
            cached_manifest::upgrade(
                &download.store,
                package_key,
                (binary, integrity),
                &manifest_bytes,
            )
        })
        .map_err(InstallPackageBySnapshotError::DownloadTarball)?
    {
        return Ok(paths);
    }
    let cached_bytes =
        mem_cache.and_then(|cache| cache.take_binary_download(&binary.url, &binary.integrity));
    let fetch = BinaryArchiveFetch {
        binary,
        integrity,
        download,
        package_id: &package_id,
        ignore_file_pattern,
        manifest_bytes: &manifest_bytes,
        links,
        cached_bytes,
    };
    match binary.archive {
        BinaryArchive::Tarball => fetch.tarball::<Reporter>().await,
        BinaryArchive::Zip => fetch.zip::<Reporter>().await,
        BinaryArchive::File | BinaryArchive::Gz | BinaryArchive::TarXz => {
            let layout = download::layout(binary).expect("the archive is a buffered download");
            fetch.download::<Reporter>(layout).await
        }
    }
}
pub(super) struct BinaryArchiveFetch<'a> {
    binary: &'a BinaryResolution,
    integrity: CheckableIntegrity<'a>,
    download: &'a IngestTarballToStore<'a>,
    package_id: &'a str,
    ignore_file_pattern: Option<Arc<IgnoreEntryFilter>>,
    manifest_bytes: &'a [u8],
    links: ArchiveLinks,
    cached_bytes: Option<Vec<u8>>,
}
impl BinaryArchiveFetch<'_> {
    async fn tarball<Reporter: self::Reporter>(
        self,
    ) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
        let download = self.download;
        let ingest = IngestTarballToStore {
            fetching: download.fetching,
            package: pnpm_tarball::TarballPackage {
                integrity_kind: pnpm_tarball::IntegrityKind::Resource,
                integrity: Some(self.integrity),
                unpacked_size: None,
                file_count: None,
                url: &self.binary.url,
                id: self.package_id,
            },
            store: download.store.clone(),

            requester: download.requester,

            ignore_file_pattern: self.ignore_file_pattern,

            // Cold-batch self.binary tarball download: emits `fetched`
            // directly, so no network-fetched tracking is needed.
            progress_reported: None,
            store_projection: store_projection(self.manifest_bytes, self.binary, self.links),
        };
        match self.cached_bytes {
            Some(bytes) => ingest.run_with_buffer::<Reporter>(bytes).await,
            None => ingest.run_without_mem_cache::<Reporter>().await,
        }
        .map_err(InstallPackageBySnapshotError::DownloadTarball)
    }
    async fn zip<Reporter: self::Reporter>(
        self,
    ) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
        let download = self.download;
        let ingest = IngestZipArchiveToStore {
            fetching: download.fetching,
            package: pnpm_tarball::ZipArchivePackage {
                max_bytes: None,
                integrity: self.integrity,
                url: &self.binary.url,
                id: self.package_id,
            },
            store: download.store.clone(),

            requester: download.requester,

            archive_prefix: self.binary.prefix.as_deref(),
            ignore_file_pattern: self.ignore_file_pattern,

            store_projection: store_projection(self.manifest_bytes, self.binary, self.links),
        };
        match self.cached_bytes {
            Some(bytes) => ingest.run_with_buffer::<Reporter>(bytes).await,
            None => ingest.run_without_mem_cache::<Reporter>().await,
        }
        .map_err(InstallPackageBySnapshotError::DownloadTarball)
    }
}
/// The store index key of the row that a runtime install writes for
/// `binary`, which includes its synthesized manifest.
pub fn binary_store_index_key(
    package_key: &PackageKey,
    binary: &BinaryResolution,
) -> Result<String, InstallPackageBySnapshotError> {
    let manifest = synthesize_runtime_manifest_bytes(package_key, binary)?;
    Ok(binary_manifest_index_key(&manifest, binary, package_key))
}

/// Each store index key the install of a project may have written the row
/// of `binary` under: [`binary_store_index_key`], and the key an earlier
/// pnpm used for the same manifest, which named no layout.
pub fn installed_binary_store_index_keys(
    package_key: &PackageKey,
    binary: &BinaryResolution,
) -> Result<[String; 2], InstallPackageBySnapshotError> {
    let manifest = synthesize_runtime_manifest_bytes(package_key, binary)?;
    let (integrity, package_id) = (binary.integrity.to_string(), package_key.pkg_id());
    Ok([
        binary_manifest_index_key(&manifest, binary, package_key),
        pnpm_tarball::store_index_key_without_layout(&manifest, &integrity, &package_id),
    ])
}

/// The store index key of the row that holds `binary` with `manifest` as
/// its `package.json`.
fn binary_manifest_index_key(
    manifest: &[u8],
    binary: &BinaryResolution,
    package_key: &PackageKey,
) -> String {
    store_projection(manifest, binary, archive_links(package_key, binary))
        .store_index_key(&binary.integrity.to_string(), &package_key.pkg_id())
}

/// How the download of `binary` is projected into the store: as a package
/// with `manifest` as its `package.json`, unpacked as the resolution says.
fn store_projection<'a>(
    manifest: &'a [u8],
    binary: &BinaryResolution,
    links: ArchiveLinks,
) -> pnpm_tarball::ArchiveStoreProjection<'a> {
    pnpm_tarball::ArchiveStoreProjection::Package {
        append_manifest: Some(pnpm_tarball::SynthesizedManifest {
            bytes: manifest,
            archive: binary.archive,
            links,
        }),
    }
}

/// What the install of `package_key` does with the links in `binary`. The
/// archive of a tool from its publisher keeps them. A runtime is stored as
/// earlier pnpm versions stored it.
fn archive_links(package_key: &PackageKey, binary: &BinaryResolution) -> ArchiveLinks {
    let is_tool =
        matches!(package_key.without_peer().suffix.prefix(), Prefix::Aqua | Prefix::GhRelease);
    let is_archive = matches!(
        binary.archive,
        BinaryArchive::Tarball | BinaryArchive::Zip | BinaryArchive::TarXz
    );
    if is_tool && is_archive { ArchiveLinks::Copy } else { ArchiveLinks::Skip }
}
/// Serialize the synthesized runtime `package.json` to bytes.
pub(super) fn synthesize_runtime_manifest_bytes(
    package_key: &PackageKey,
    binary: &BinaryResolution,
) -> Result<Vec<u8>, InstallPackageBySnapshotError> {
    let stripped = package_key.without_peer();
    let name = stripped.name.to_string();
    // A registry tool's version part names the tool before its version.
    let version = match stripped.suffix.registry_tool() {
        Some((_, version)) => version.to_string(),
        None => stripped.suffix.version().to_string(),
    };
    let mut manifest = serde_json::json!({
        "name": name,
        "version": version,
        "bin": binary.bin,
    });
    if stripped.suffix.prefix() == Prefix::Runtime
        && matches!(name.as_str(), "node" | "deno" | "bun")
    {
        manifest["license"] = serde_json::json!("MIT");
    }
    serde_json::to_vec(&manifest)
        .map_err(|error| InstallPackageBySnapshotError::SynthesizeRuntimeManifest {
            package_key: package_key.to_string(),
            error,
        })
}
/// Render a variant's target list as a human-readable string for
/// inclusion in the [`InstallPackageBySnapshotError::NoMatchingPlatformVariant`]
/// error.
pub(super) fn render_variant_targets(
    variants: &[pnpm_lockfile::PlatformAssetResolution],
) -> String {
    let mut entries: Vec<String> = Vec::new();
    for variant in variants {
        for target in &variant.targets {
            match &target.libc {
                Some(libc) => entries.push(format!("{}/{}+{libc}", target.os, target.cpu)),
                None => entries.push(format!("{}/{}", target.os, target.cpu)),
            }
        }
    }
    entries.join(", ")
}
