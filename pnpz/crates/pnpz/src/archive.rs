//! Packages that a publisher releases as an archive at a URL, for software
//! nixpkgs lacks or builds differently.
//!
//! The unpacked archive becomes a store path, named by its content the way
//! Nix names a file tree it is handed. Nothing in it is changed: it runs only
//! if it carries what it needs or finds it on the machine.

use crate::{
    body::{
        BodyReader,
        consume_body,
    },
    store::{
        Store,
        remove_tree,
    },
};
use derive_more::{
    Display,
    Error,
};
use flate2::bufread::MultiGzDecoder;
use lzma_rust2::XzReader;
use miette::Diagnostic;
use pnpm_network::ThrottledClient;
use pnpz_nix_store::{
    NarHash,
    ParseStorePathError,
    StorePath,
    nar::{
        HashingReader,
        pack,
        unpack,
    },
};
use reqwest::StatusCode;
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    fs::{
        self,
        File,
    },
    io::{
        self,
        BufRead as _,
        BufReader,
        BufWriter,
        Read,
        Write as _,
    },
    path::{
        Path,
        PathBuf,
    },
    thread,
};

const GZIP_MAGIC: &[u8] = &[0x1f, 0x8b];
const XZ_MAGIC: &[u8] = &[0xfd, b'7', b'z', b'X', b'Z', 0];
const ZSTD_MAGIC: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd];

/// Where one system's build of a package is downloaded from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Archive {
    /// A tar archive, plain or compressed with gzip, xz, or zstd.
    pub url: String,
    /// The hash of the file at `url`.
    pub sha256: Sha256Hex,
}

/// A SHA-256 as 64 lowercase hexadecimal digits, the form `sha256sum` prints.
#[derive(Debug, Display, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Hex(String);

#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
#[display("{text:?} is not a SHA-256 written as 64 hexadecimal digits")]
pub struct ParseSha256Error {
    text: String,
}

impl Sha256Hex {
    fn of(digest: [u8; 32]) -> Self {
        Self(NarHash::from_digest(digest).to_hex())
    }
}

impl TryFrom<String> for Sha256Hex {
    type Error = ParseSha256Error;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Ok(Self(text.to_ascii_lowercase()));
        }
        Err(ParseSha256Error { text })
    }
}

impl From<Sha256Hex> for String {
    fn from(hash: Sha256Hex) -> Self {
        hash.0
    }
}

#[derive(Debug, Display, Error, Diagnostic)]
pub enum ArchiveError {
    #[display("the request for {url} failed: {source}")]
    #[diagnostic(code(ERR_PNPZ_ARCHIVE_REQUEST))]
    Request { url: String, source: reqwest::Error },
    #[display("{url} answered {status}")]
    #[diagnostic(code(ERR_PNPZ_ARCHIVE_STATUS))]
    Status { url: String, status: StatusCode },
    #[display("failed to download {url}: {source}")]
    #[diagnostic(code(ERR_PNPZ_ARCHIVE_DOWNLOAD))]
    Download { url: String, source: io::Error },
    #[display("{url} has the SHA-256 {found}, and {expected} is expected")]
    #[diagnostic(
        code(ERR_PNPZ_ARCHIVE_HASH_MISMATCH),
        help("the file at the URL changed, or the hash is of another file")
    )]
    HashMismatch { url: String, expected: Sha256Hex, found: Sha256Hex },
    #[display("failed to unpack {url}: {source}")]
    #[diagnostic(
        code(ERR_PNPZ_ARCHIVE_UNPACK),
        help("pnpz unpacks a tar archive, plain or compressed with gzip, xz, or zstd")
    )]
    Unpack { url: String, source: io::Error },
    #[diagnostic(transparent)]
    Name(ParseStorePathError),
    #[display("failed to move {store_path} into the store: {source}")]
    #[diagnostic(code(ERR_PNPZ_STORE_COMMIT))]
    Commit { store_path: String, source: io::Error },
}

/// An archive as [`install`] left it in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unpacked {
    /// It depends on the name it was installed under and on the unpacked
    /// files, not on the URL or on how the archive was compressed.
    pub path: StorePath,
    /// The hash and size of the NAR of the unpacked files, which a lockfile
    /// records to recognize the same files again.
    pub nar_hash: NarHash,
    pub nar_size: u64,
}

/// Downloads `archive`, checks its hash, and puts what it holds in `store` as
/// a store path named `name`.
pub async fn install(
    client: &ThrottledClient,
    store: &Store,
    name: &str,
    archive: &Archive,
) -> Result<Unpacked, ArchiveError> {
    let response = get(client, &archive.url).await?;
    let staging = store.scratch_location();
    let (nar_hash, nar_size) = consume_body(response, {
        let (archive, scratch, staging) =
            (archive.clone(), store.scratch_location(), staging.clone());
        move |body| unpack_checked(body, &archive, &scratch, &staging)
    })
    .await?;
    let committed = StorePath::of_tree(name, nar_hash)
        .map_err(ArchiveError::Name)
        .and_then(|path| match store.commit(&staging, &path) {
            Ok(()) => Ok(path),
            Err(source) => Err(ArchiveError::Commit { store_path: path.to_string(), source }),
        });
    if committed.is_err() {
        // The failure above is the one to report.
        let _ = remove_tree(&staging);
    }
    Ok(Unpacked { path: committed?, nar_hash, nar_size })
}

async fn get(client: &ThrottledClient, url: &str) -> Result<reqwest::Response, ArchiveError> {
    let connection = client.acquire_for_url(url).await;
    let response = match connection.get(url).send().await {
        Ok(response) => response,
        Err(source) => return Err(ArchiveError::Request { url: url.to_string(), source }),
    };
    match response.status() {
        StatusCode::OK => Ok(response),
        status => Err(ArchiveError::Status { url: url.to_string(), status }),
    }
}

/// Leaves the files of the archive that `body` downloads at `staging`, with
/// the metadata of a store path, and returns the hash and size of their NAR.
///
/// `scratch` holds the download and the unpacked archive meanwhile. Nothing
/// is unpacked before the download's hash is known to be the expected one.
fn unpack_checked(
    body: BodyReader,
    archive: &Archive,
    scratch: &Path,
    staging: &Path,
) -> Result<(NarHash, u64), ArchiveError> {
    let outcome = download_and_unpack(body, archive, scratch, staging);
    // A failed cleanup would hide why the install failed, and nothing reads
    // a leftover directory.
    let _ = remove_tree(scratch);
    if outcome.is_err() {
        let _ = remove_tree(staging);
    }
    outcome
}

fn download_and_unpack(
    body: BodyReader,
    archive: &Archive,
    scratch: &Path,
    staging: &Path,
) -> Result<(NarHash, u64), ArchiveError> {
    let url = || archive.url.clone();
    let unpack_error = |source| ArchiveError::Unpack { url: url(), source };
    let download = scratch.join("download");
    let found = fs::create_dir(scratch)
        .and_then(|()| saved(body, &download))
        .map_err(|source| ArchiveError::Download { url: url(), source })?;
    if found != archive.sha256 {
        let expected = archive.sha256.clone();
        return Err(ArchiveError::HashMismatch { url: url(), expected, found });
    }
    let tree = scratch.join("tree");
    untar(&download, &tree).map_err(unpack_error)?;
    let root = package_root(&tree).map_err(unpack_error)?;
    copy_as_store_path(&root, staging).map_err(unpack_error)
}

/// Writes `body` to `path` and returns its hash.
fn saved(body: BodyReader, path: &Path) -> io::Result<Sha256Hex> {
    let mut body = HashingReader::new(body);
    io::copy(&mut body, &mut File::create(path)?)?;
    let (digest, _) = body.digest()?;
    Ok(Sha256Hex::of(digest))
}

/// Unpacks the tar archive at `archive` to `destination`, after undoing the
/// compression its first bytes name.
fn untar(archive: &Path, destination: &Path) -> io::Result<()> {
    let mut file = BufReader::new(File::open(archive)?);
    let start = file.fill_buf()?.to_vec();
    let decoded: Box<dyn Read> = if start.starts_with(GZIP_MAGIC) {
        Box::new(MultiGzDecoder::new(file))
    } else if start.starts_with(XZ_MAGIC) {
        Box::new(XzReader::new(file, true))
    } else if start.starts_with(ZSTD_MAGIC) {
        Box::new(zstd::stream::read::Decoder::with_buffer(file)?)
    } else {
        Box::new(file)
    };
    let mut entries = tar::Archive::new(decoded);
    entries.set_preserve_mtime(false);
    entries.unpack(destination)
}

/// The directory of `tree` that holds the package: the archive's only entry
/// when that is a directory, as a release archive wraps its files in one, and
/// the whole archive otherwise.
fn package_root(tree: &Path) -> io::Result<PathBuf> {
    let mut entries = fs::read_dir(tree)?;
    let Some(first) = entries.next().transpose()? else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the archive holds no files"));
    };
    let is_wrapper = entries.next().is_none() && first.file_type()?.is_dir();
    Ok(if is_wrapper { first.path() } else { tree.to_path_buf() })
}

/// Copies `tree` to `destination` through its NAR, which gives the copy the
/// permissions and dates of a store path and drops everything a store path
/// cannot hold. Returns the hash and size of the NAR.
fn copy_as_store_path(tree: &Path, destination: &Path) -> io::Result<(NarHash, u64)> {
    let (reader, writer) = io::pipe()?;
    thread::scope(|scope| {
        let packing = scope.spawn(move || {
            let mut writer = BufWriter::new(writer);
            pack(tree, &mut writer).and_then(|()| writer.flush())
        });
        // The reader is dropped before the join when unpacking fails, so the
        // packing thread fails on a closed pipe and does not wait forever.
        let unpacked = {
            let mut archive = HashingReader::new(BufReader::new(reader));
            unpack(&mut archive, destination)
                .map_err(io::Error::other)
                .and_then(|()| archive.finish())
        };
        let packed = packing.join().expect("the packing thread does not panic");
        match packed {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error),
            _ => unpacked,
        }
    })
}

#[cfg(test)]
mod tests;
