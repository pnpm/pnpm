//! Fetching a [`pnpm_lockfile::BinaryArchive::File`] download.

use pnpm_lockfile::BinarySpec;
use pnpm_reporter::Reporter;

use super::{
    BinaryArchiveFetch,
    InstallPackageBySnapshotError,
};

impl BinaryArchiveFetch<'_> {
    /// A download that is the program itself is stored under the path its
    /// commands name.
    pub(super) async fn file<Reporter: self::Reporter>(
        self,
    ) -> Result<pnpm_fs::CasPaths, InstallPackageBySnapshotError> {
        let download = self.download;
        let file_path = match &self.binary.bin {
            BinarySpec::Single(path) => path.as_str(),
            BinarySpec::Map(commands) => commands
                .values()
                .next()
                .map(String::as_str)
                .unwrap_or_default(),
        };
        let ingest = pnpm_tarball::IngestFileToStore {
            fetching: download.fetching,
            package: pnpm_tarball::ZipArchivePackage {
                max_bytes: None,
                integrity: &self.binary.integrity,
                url: &self.binary.url,
                id: self.package_id,
            },
            store: download.store.clone(),
            requester: download.requester,
            file_path,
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
