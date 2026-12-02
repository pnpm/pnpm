//! Ingesting a download that is one program and not an archive.
//!
//! It shares the buffered request, integrity check, retry, progress and
//! store publication of a ZIP archive. Only what happens to the verified
//! bytes differs: they are stored as one executable file.

use super::{
    Arc,
    ArchiveStoreProjection,
    Cursor,
    ExtractedEntries,
    IgnoreEntryFilter,
    TarLimits,
    TarballError,
    checked_now,
    write_zip_entry_to_cas,
};
use pnpm_reporter::Reporter;
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
};

/// The mode a single-file download is stored with.
const EXECUTABLE_MODE: u32 = 0o755;

/// What the verified bytes of a buffered download are.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BufferedLayout<'a> {
    /// A ZIP archive, whose entries lose `prefix` when it is set.
    Zip { prefix: Option<&'a str> },
    /// One executable file, stored under `path`.
    File { path: &'a str },
}

/// [`BufferedLayout`] for the extraction task, which outlives its caller's
/// borrows.
#[derive(Debug, Clone)]
pub(crate) enum OwnedBufferedLayout {
    Zip { prefix: Option<String> },
    File { path: String },
}

impl From<BufferedLayout<'_>> for OwnedBufferedLayout {
    fn from(layout: BufferedLayout<'_>) -> Self {
        match layout {
            BufferedLayout::Zip { prefix } => Self::Zip { prefix: prefix.map(str::to_string) },
            BufferedLayout::File { path } => Self::File { path: path.to_string() },
        }
    }
}

/// Store `buffer` in the CAS as the executable file `path`.
pub(super) fn store_single_file(
    buffer: &[u8],
    package_url: &str,
    path: &str,
    store_dir: &StoreDir,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    let segments = crate::extract::archive_entry_segments(path)
        .map(|segments| {
            segments
                .into_iter()
                .filter(|segment| *segment != ".")
                .collect::<Vec<_>>()
        })
        .filter(|segments| !segments.is_empty());
    let Some(segments) = segments else {
        return Err(TarballError::PathTraversal {
            url: package_url.to_string(),
            entry_path: path.to_string(),
            reason: "the path of a single-file download is absolute or escapes the package",
        });
    };
    let path = segments.join("/");
    let size = buffer.len() as u64;
    crate::extract::TarBudget::new(limits).announce_file(size)?;
    let written = write_zip_entry_to_cas(
        &mut Cursor::new(buffer),
        size,
        package_url,
        &path,
        store_dir,
        true,
    )?;
    let info = written.index_entry(EXECUTABLE_MODE, checked_now());
    let mut extracted = ExtractedEntries::with_capacity(1);
    extracted.insert(path, (written.file, info));
    Ok((extracted.cas_paths, extracted.files_index))
}

/// Fetch a single-file download and store it as one executable.
#[must_use]
pub struct IngestFileToStore<'a> {
    pub fetching: crate::ArchiveFetchOptions<'a>,
    pub package: crate::ZipArchivePackage<'a>,
    pub store: crate::ArchiveStoreContext<'a>,
    pub requester: &'a str,
    /// The path the file is stored under, relative to the package.
    pub file_path: &'a str,
    pub store_projection: ArchiveStoreProjection<'a>,
}

impl IngestFileToStore<'_> {
    pub async fn run_without_mem_cache<Reporter: self::Reporter>(
        &self,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        self.ingestion().run::<Reporter>().await
    }

    /// Verify and publish an already downloaded file through the shared store lifecycle.
    pub async fn run_with_buffer<Reporter: self::Reporter>(
        &self,
        buffer: Vec<u8>,
    ) -> Result<pnpm_fs::CasPaths, TarballError> {
        let ingestion = self.ingestion();
        if let Some(cached) = ingestion.load_cache::<Reporter>().await? {
            return Ok(Arc::unwrap_or_clone(cached.files));
        }
        let paths = ingestion.ingest_zip_buffer(buffer).await?;
        crate::download::emit_progress_fetched::<Reporter>(self.package.id, self.requester, None);
        Ok(paths)
    }

    fn ingestion(&self) -> crate::ingestion::ArchiveIngestion<'_> {
        const NO_FILTER: &Option<Arc<IgnoreEntryFilter>> = &None;
        crate::ingestion::ArchiveIngestion {
            store: &self.store,
            fetching: self.fetching,
            package: crate::TarballPackage {
                integrity_kind: crate::IntegrityKind::Resource,
                integrity: Some(self.package.integrity),
                url: self.package.url,
                id: self.package.id,
                unpacked_size: None,
                file_count: None,
            },
            requester: self.requester,
            ignore_file_pattern: NO_FILTER,
            progress_reported: &None,
            store_projection: self.store_projection,
            format: crate::ingestion::ArchiveFormat::Zip {
                integrity: self.package.integrity,
                layout: BufferedLayout::File { path: self.file_path },
                max_bytes: self.package.max_bytes,
            },
        }
    }
}

#[cfg(test)]
mod tests;
