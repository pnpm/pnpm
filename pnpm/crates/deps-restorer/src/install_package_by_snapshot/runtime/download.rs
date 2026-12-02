//! Fetching a download that pnpm stores by its [`DownloadLayout`].

use pnpm_lockfile::{
    BinaryResolution,
    BinarySpec,
};
use pnpm_reporter::Reporter;
use pnpm_tarball::DownloadLayout;

use super::{
    BinaryArchiveFetch,
    InstallPackageBySnapshotError,
};

/// The path a download that is the program itself is stored under: the
/// path its commands name.
pub(super) fn program_path(binary: &BinaryResolution) -> &str {
    match &binary.bin {
        BinarySpec::Single(path) => path.as_str(),
        BinarySpec::Map(commands) => commands
            .values()
            .next()
            .map(String::as_str)
            .unwrap_or_default(),
    }
}

impl BinaryArchiveFetch<'_> {
    pub(super) async fn download<Reporter: self::Reporter>(
        self,
        layout: DownloadLayout<'_>,
    ) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
        let download = self.download;
        let ingest = pnpm_tarball::IngestDownloadToStore {
            fetching: download.fetching,
            package: pnpm_tarball::ZipArchivePackage {
                max_bytes: None,
                integrity: &self.binary.integrity,
                url: &self.binary.url,
                id: self.package_id,
            },
            store: download.store.clone(),
            requester: download.requester,
            layout,
            ignore_file_pattern: self.ignore_file_pattern,
            store_projection: pnpm_tarball::ArchiveStoreProjection::Package {
                append_manifest: Some(self.manifest_bytes),
            },
        };
        match self.cached_bytes {
            Some(bytes) => ingest.run_with_buffer::<Reporter>(bytes).await,
            None => ingest.run_without_mem_cache::<Reporter>().await,
        }
        .map_err(InstallPackageBySnapshotError::DownloadTarball)
    }
}
