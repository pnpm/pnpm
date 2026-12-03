//! Ingesting a release download that is not a ZIP archive.
//!
//! It shares the buffered request, integrity check, retry, progress and
//! store publication of a ZIP archive. Only what happens to the verified
//! bytes differs, by their [`DownloadLayout`].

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
    WriteCasFileFromReaderError,
    WrittenFile,
};

/// The mode a single-file download is stored with.
const EXECUTABLE_MODE: u32 = 0o755;

/// What a release download that pnpm buffers whole holds.
#[derive(Debug, Clone, Copy)]
pub enum DownloadLayout<'a> {
    /// The program, stored as one executable file under `path`.
    File { path: &'a str },
    /// The program compressed with gzip, stored as [`DownloadLayout::File`]
    /// is.
    GzFile { path: &'a str },
    /// A tar archive compressed with xz, whose entries lose their top-level
    /// directory.
    TarXz,
}

impl DownloadLayout<'_> {
    /// What the store index key of a download in this layout ends with.
    ///
    /// A download stored as it is, or only decompressed, is accepted
    /// whatever its bytes hold. Its row is therefore kept apart from the row
    /// of the same bytes unpacked as an archive, which a later install of
    /// the corrected layout must not be served.
    #[must_use]
    pub fn store_index_key_suffix(self) -> &'static str {
        match self {
            Self::File { .. } => "\tprogram",
            Self::GzFile { .. } => "\tgz-program",
            Self::TarXz => "",
        }
    }
}

/// What the verified bytes of a buffered download are.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BufferedLayout<'a> {
    /// A ZIP archive, whose entries lose `prefix` when it is set.
    Zip {
        prefix: Option<&'a str>,
    },
    Download(DownloadLayout<'a>),
}

/// [`BufferedLayout`] for the extraction task, which outlives its caller's
/// borrows.
#[derive(Debug, Clone)]
pub(crate) enum OwnedBufferedLayout {
    Zip { prefix: Option<String> },
    Download(OwnedDownloadLayout),
}

/// [`DownloadLayout`] for the extraction task.
#[derive(Debug, Clone)]
pub(crate) enum OwnedDownloadLayout {
    File { path: String },
    GzFile { path: String },
    TarXz,
}

impl From<BufferedLayout<'_>> for OwnedBufferedLayout {
    fn from(layout: BufferedLayout<'_>) -> Self {
        match layout {
            BufferedLayout::Zip { prefix } => Self::Zip { prefix: prefix.map(str::to_string) },
            BufferedLayout::Download(download) => Self::Download(download.into()),
        }
    }
}

impl From<DownloadLayout<'_>> for OwnedDownloadLayout {
    fn from(layout: DownloadLayout<'_>) -> Self {
        match layout {
            DownloadLayout::File { path } => Self::File { path: path.to_string() },
            DownloadLayout::GzFile { path } => Self::GzFile { path: path.to_string() },
            DownloadLayout::TarXz => Self::TarXz,
        }
    }
}

impl OwnedDownloadLayout {
    /// Store the verified `buffer` in the CAS by this layout.
    pub(super) fn store(
        &self,
        (buffer, package_url): (&[u8], &str),
        store_dir: &StoreDir,
        ignore_file_pattern: Option<&IgnoreEntryFilter>,
        limits: TarLimits,
    ) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
        match self {
            Self::File { path } => store_single_file(buffer, package_url, path, store_dir, limits),
            Self::GzFile { path } => {
                store_gzipped_file(buffer, (package_url, path), store_dir, limits)
            }
            Self::TarXz => {
                super::tar_xz::extract_tar_xz(buffer, store_dir, ignore_file_pattern, limits)
            }
        }
    }
}

/// Store the decompressed `buffer` in the CAS as the executable file `path`,
/// streaming every gzip member through without holding the program in
/// memory.
pub(super) fn store_gzipped_file(
    buffer: &[u8],
    (package_url, path): (&str, &str),
    store_dir: &StoreDir,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    let path = program_path(path)
        .ok_or_else(|| outside_package(package_url.to_string(), path.to_string()))?;
    let max_payload = limits.max_payload();
    let mut program =
        crate::BoundedReader::new(flate2::read::MultiGzDecoder::new(buffer), max_payload);
    let written = store_dir
        .write_cas_file_from_reader(&mut program, true, None)
        .map_err(|error| match error {
            WriteCasFileFromReaderError::Read(error)
                if error.kind() == std::io::ErrorKind::FileTooLarge =>
            {
                TarballError::ArchiveLimit(crate::ArchiveLimit::Payload(max_payload))
            }
            WriteCasFileFromReaderError::Read(source) => {
                TarballError::DecompressDownload { url: package_url.to_string(), source }
            }
            WriteCasFileFromReaderError::Write(error) => TarballError::WriteCasFile(error),
        })?;
    Ok(index_program(path, written))
}

/// Store `buffer` in the CAS as the executable file `path`.
pub(super) fn store_single_file(
    buffer: &[u8],
    package_url: &str,
    path: &str,
    store_dir: &StoreDir,
    limits: TarLimits,
) -> Result<(pnpm_fs::CasPaths, PackageFilesIndex), TarballError> {
    let path = program_path(path)
        .ok_or_else(|| outside_package(package_url.to_string(), path.to_string()))?;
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
    Ok(index_program(path, written))
}

/// `path` in its clean form, or `None` when it is absolute or leaves the
/// package.
fn program_path(path: &str) -> Option<String> {
    let segments = crate::extract::archive_entry_segments(path)?
        .into_iter()
        .filter(|segment| *segment != ".")
        .collect::<Vec<_>>();
    (!segments.is_empty()).then(|| segments.join("/"))
}

fn outside_package(url: String, entry_path: String) -> TarballError {
    TarballError::PathTraversal {
        url,
        entry_path,
        reason: "the path of a single-file download is absolute or escapes the package",
    }
}

fn index_program(path: String, written: WrittenFile) -> (pnpm_fs::CasPaths, PackageFilesIndex) {
    let info = written.index_entry(EXECUTABLE_MODE, checked_now());
    let mut extracted = ExtractedEntries::with_capacity(1);
    extracted.insert(path, (written.file, info));
    (extracted.cas_paths, extracted.files_index)
}

/// Fetch a release download and store it by its [`DownloadLayout`].
#[must_use]
pub struct IngestDownloadToStore<'a> {
    pub fetching: crate::ArchiveFetchOptions<'a>,
    pub package: crate::ZipArchivePackage<'a>,
    pub store: crate::ArchiveStoreContext<'a>,
    pub requester: &'a str,
    pub layout: DownloadLayout<'a>,
    /// Entries of an archive layout to leave out of the store.
    pub ignore_file_pattern: Option<Arc<IgnoreEntryFilter>>,
    pub store_projection: ArchiveStoreProjection<'a>,
}

impl IngestDownloadToStore<'_> {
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
            ignore_file_pattern: &self.ignore_file_pattern,
            progress_reported: &None,
            store_projection: self.store_projection,
            format: crate::ingestion::ArchiveFormat::Zip {
                integrity: self.package.integrity,
                layout: BufferedLayout::Download(self.layout),
                max_bytes: self.package.max_bytes,
            },
        }
    }
}

#[cfg(test)]
mod tests;
