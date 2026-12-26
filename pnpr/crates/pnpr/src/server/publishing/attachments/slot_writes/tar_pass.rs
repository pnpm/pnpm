//! Deriving everything a published `.tgz` decodes to from one decode: the tar
//! integrity and inspection, the manifest an installer would select, and,
//! when the registry stores tars, the encoded tar.

use crate::server::{
    publishing::verification::read_archive,
    tar_responses::tar_integrity_of_each_chunk,
    tar_variants::tar_encoder,
};
use pnpm_tarball::{
    PublicationArchive,
    TarInspection,
};
use pnpr_error::RegistryError;
use ssri::Integrity;
use std::{
    fs::File,
    io::{
        self,
        BufReader,
        BufWriter,
        PipeWriter,
        Read,
        Write,
    },
    path::Path,
};

/// What a published `.tgz` decodes to.
pub(super) struct DecodedTgz {
    pub(super) integrity: Integrity,
    pub(super) inspection: TarInspection,
    pub(super) archive: PublicationArchive,
}

/// Decode `tgz` once, within the decode limit any `.tgz` has, and encode its
/// tar into `tar_path` when given. The manifest is read on a second thread
/// from a pipe that the decode feeds. A tar that does not decode or a refused
/// archive is reported before any failure to encode the tar.
pub(super) fn decode_tgz(
    tgz: impl Read,
    filename: &str,
    tar_path: Option<&Path>,
) -> Result<DecodedTgz, RegistryError> {
    let mut encoder = tar_path.map(open_encoder);
    let (pipe_reader, pipe_writer) = io::pipe()?;
    let (hashed, archive, written) = std::thread::scope(|scope| {
        let archive = scope.spawn(move || read_archive(BufReader::new(pipe_reader), filename));
        let mut sinks = TarSinks {
            archive: Some(BufWriter::new(pipe_writer)),
            encoder: encoder
                .as_mut()
                .map(Result::as_mut)
                .and_then(Result::ok),
            error: None,
        };
        let hashed = tar_integrity_of_each_chunk(tgz, |chunk| sinks.write(chunk));
        let written = sinks.finish();
        (hashed, archive.join(), written)
    });
    let (integrity, inspection) = hashed.ok_or_else(|| RegistryError::InvalidAttachment {
        filename: filename.to_string(),
        reason: "it does not decode to a tar within the decode limit".to_string(),
    })?;
    let archive = archive.map_err(|_| RegistryError::Internal {
        reason: format!("reading the manifest of {filename} panicked"),
    })??;
    written?;
    if let Some(encoder) = encoder.transpose()? {
        encoder
            .finish()?
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?
            .sync_all()?;
    }
    Ok(DecodedTgz { integrity, inspection, archive })
}

fn open_encoder(
    tar_path: &Path,
) -> io::Result<zstd::stream::write::Encoder<'static, BufWriter<File>>> {
    tar_encoder(BufWriter::new(File::create(tar_path)?))
}

/// Where the decoded tar goes besides the hash.
struct TarSinks<'encoder> {
    /// The manifest reader's pipe, until the reader stops reading.
    archive: Option<BufWriter<PipeWriter>>,
    encoder: Option<&'encoder mut zstd::stream::write::Encoder<'static, BufWriter<File>>>,
    /// The first error writing the encoded tar.
    error: Option<io::Error>,
}

impl TarSinks<'_> {
    fn write(&mut self, chunk: &[u8]) {
        // The reader stops early once it has refused the archive, or once it
        // has read what may follow the end-of-archive marker.
        if let Some(pipe) = self.archive.as_mut()
            && pipe.write_all(chunk).is_err()
        {
            self.archive = None;
        }
        if self.error.is_none()
            && let Some(encoder) = self.encoder.as_mut()
            && let Err(err) = encoder.write_all(chunk)
        {
            self.error = Some(err);
        }
    }

    /// Close the manifest reader's pipe, and return the first error writing
    /// the encoded tar.
    fn finish(mut self) -> io::Result<()> {
        if let Some(mut pipe) = self.archive.take() {
            // A failed flush leaves the reader at the end of what it read.
            let _ = pipe.flush();
        }
        match self.error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}
