//! Hashing the tar a `.tgz` decodes to, one gzip member or all of them.

use super::{
    super::{
        super::{
            IgnoreEntryFilter,
            TarballError,
        },
        TarLimits,
    },
    Extraction,
    HashingReader,
    drain_after_archive,
    extract_tarball_entries_streaming,
};
use crate::{
    BodyHasher,
    archive_integrity::{
        TarHash,
        TarHashing,
    },
};
use pnpm_store_dir::StoreDir;
use ssri::Integrity;
use std::io::{
    BufRead,
    Read,
};

/// Extract a `.tgz` for a resource pin, which installs its first gzip
/// member. The member is the archive's tar only when nothing follows it. It is
/// hashed when there is a `tar_hasher`.
///
/// A tar that runs past the end of the first member goes on into the
/// members after it, as node-tar reads it.
pub(super) fn extract_first_member(
    gz_data: impl Read,
    tar_hasher: Option<BodyHasher>,
    limits: TarLimits,
    store_dir: &StoreDir,
    ignore_file_pattern: Option<&IgnoreEntryFilter>,
    package_url: &str,
) -> (Extraction, TarHash) {
    let mut members = GzipMembers::new(std::io::BufReader::new(gz_data));
    let Some(tar_hasher) = tar_hasher else {
        let extracted =
            extract_tarball_entries_streaming(members, limits, store_dir, ignore_file_pattern);
        return (extracted, TarHash::Skipped);
    };
    let mut tar = HashingReader { inner: &mut members, hasher: tar_hasher, failure: None };
    let extracted =
        extract_tarball_entries_streaming(&mut tar, limits, store_dir, ignore_file_pattern);
    let data_follows = || TarballError::IncompleteTar {
        url: package_url.to_string(),
        reason: "data follows the first gzip member".to_string(),
    };
    // A tar that went on into later members has no first-member integrity,
    // so nothing more is decoded for it.
    if extracted.is_ok() && tar.inner.went_past_first() {
        return (extracted, TarHash::Computed(Err(data_follows())));
    }
    tar.inner.stay_in_current_member();
    let tar_integrity = finish_tar_of(&extracted, tar, limits, package_url)
        .and_then(|tar| match members.data_follows_first() {
            Ok(false) => Ok(tar),
            _ => Err(data_follows()),
        });
    (extracted, TarHash::Computed(tar_integrity))
}

/// The tar a `.tgz` decodes to, read the way extraction reads it: the first
/// gzip member, and the members after it only when the tar runs past the
/// first.
pub fn gzip_tar_reader<Compressed: Read>(
    gz_data: Compressed,
) -> GzipMembers<std::io::BufReader<Compressed>> {
    GzipMembers::new(std::io::BufReader::new(gz_data))
}

/// Decodes the first gzip member of a `.tgz`, and each member after it when
/// a read reaches the end of the one before.
pub struct GzipMembers<Compressed: BufRead> {
    member: Option<flate2::bufread::GzDecoder<Compressed>>,
    may_cross: bool,
    went_past_first: bool,
}

impl<Compressed: BufRead> GzipMembers<Compressed> {
    fn new(compressed: Compressed) -> Self {
        let first = flate2::bufread::GzDecoder::new(compressed);
        Self { member: Some(first), may_cross: true, went_past_first: false }
    }

    /// End the decoded stream at the end of the current member.
    pub fn stay_in_current_member(&mut self) {
        self.may_cross = false;
    }

    fn went_past_first(&self) -> bool {
        self.went_past_first
    }

    /// Whether data follows the first member: a read went past it, or the
    /// compressed input goes on after it.
    fn data_follows_first(&mut self) -> std::io::Result<bool> {
        if self.went_past_first {
            return Ok(true);
        }
        Ok(!self
            .current()
            .get_mut()
            .fill_buf()?
            .is_empty())
    }

    fn current(&mut self) -> &mut flate2::bufread::GzDecoder<Compressed> {
        self.member.as_mut().expect("the member is only taken to be replaced")
    }
}

impl<Compressed: BufRead> Read for GzipMembers<Compressed> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let may_cross = self.may_cross;
            let member = self.current();
            let read = member.read(buf)?;
            if read != 0 || buf.is_empty() || !may_cross || member.get_mut().fill_buf()?.is_empty()
            {
                return Ok(read);
            }
            let compressed = self.member
                .take()
                .expect("the member is only taken to be replaced")
                .into_inner();
            self.member = Some(flate2::bufread::GzDecoder::new(compressed));
            self.went_past_first = true;
        }
    }
}

/// [`finish_tar`] for a tar the extractor accepted. A tar it rejected has no
/// integrity, so the rest of it is not read.
pub(super) fn finish_tar_of(
    extracted: &Extraction,
    tar: HashingReader<impl Read>,
    limits: TarLimits,
    package_url: &str,
) -> Result<Integrity, TarballError> {
    match extracted {
        Ok(_) => finish_tar(tar, limits.max_non_payload, package_url),
        Err(error) => Err(TarballError::IncompleteTar {
            url: package_url.to_string(),
            reason: error.to_string(),
        }),
    }
}

/// Read what the decoded tar has left into its hash. Any decode failure,
/// even one the extractor tolerated past the end-of-archive marker, leaves
/// the tar without an integrity.
fn finish_tar(
    mut tar: HashingReader<impl Read>,
    max_non_payload: u64,
    package_url: &str,
) -> Result<Integrity, TarballError> {
    let drained = drain_after_archive(&mut tar, max_non_payload);
    if let Some(reason) = tar.failure.take() {
        return Err(TarballError::IncompleteTar { url: package_url.to_string(), reason });
    }
    drained.map_err(|error| TarballError::IncompleteTar {
        url: package_url.to_string(),
        reason: error.to_string(),
    })?;
    tar.hasher.finish(package_url)
}

/// The streaming gzip extractor, also hashing the tar the archive
/// decodes to when `tar_hashing` asks for it.
pub(crate) fn stream_extract_gzipped_tarball_with_tar(
    gz_data: &[u8],
    limits: TarLimits,
    store_dir: &StoreDir,
    ignore_file_pattern: Option<&IgnoreEntryFilter>,
    tar_hashing: TarHashing,
) -> Result<crate::extract::ArchiveExtraction, TarballError> {
    let (extracted, tar) = extract_first_member(
        gz_data,
        (tar_hashing == TarHashing::Compute).then(|| BodyHasher::new(None)),
        limits,
        store_dir,
        ignore_file_pattern,
        "",
    );
    let (files, index, bins) = extracted?;
    Ok((files, index, bins, tar))
}
