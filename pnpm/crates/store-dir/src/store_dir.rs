use dashmap::DashSet;
use serde::{
    Deserialize,
    Serialize,
};
use sha2::{
    Sha512,
    digest,
};
use std::{
    ffi::OsString,
    path::{
        self,
        MAIN_SEPARATOR_STR,
        PathBuf,
    },
    sync::{
        Arc,
        OnceLock,
    },
};

/// Content hash of a file.
pub type FileHash = digest::Output<Sha512>;

/// Store namespace recorded in each project's `.modules.yaml`.
/// Native clients share the pnpm store layout. WASI uses a separate namespace
/// because its host leases cannot coordinate native `SQLite` advisory locks.
#[cfg(not(target_os = "wasi"))]
pub const STORE_VERSION: &str = "v11";
#[cfg(target_os = "wasi")]
pub const STORE_VERSION: &str = "v11-wasm";

/// Represent a store directory.
///
/// * The store directory stores all files that were acquired by installing packages with pacquet or pnpm.
/// * The files in `node_modules` directories are hardlinks or reflinks to the files in the store directory.
/// * The store directory can and often act as a global shared cache of all installation of different workspaces.
/// * The location of the store directory can be customized by `store-dir` field.
/// * The on-disk layout matches pnpm v11 (`<root>/files/XX/…[-exec]` + `<root>/index.db`)
///   under the platform's [`STORE_VERSION`] namespace. WASI stores retain the
///   file and index formats but do not share live files with native clients.
//
// `#[serde(from = "PathBuf", into = "PathBuf")]` routes both
// directions through the `PathBuf` boundary so deserialization goes
// back through [`From<PathBuf>`] and the [`STORE_VERSION`] suffix
// invariant holds for persisted unsuffixed paths too.
#[derive(Debug, Serialize, Deserialize)]
#[serde(from = "PathBuf", into = "PathBuf")]
pub struct StoreDir {
    /// The [`STORE_VERSION`]-suffixed store path, equivalent to pnpm's
    /// `storeDir`. Consumers should reach for the purpose-built helpers
    /// ([`Self::files`][], [`Self::tmp`], [`Self::links`],
    /// [`Self::projects`]) rather than this raw path.
    root: Arc<PathBuf>,

    /// Runtime cache of shard bytes (`files/XX/`) this process has already
    /// ensured exist. The CAS layout has exactly 256 shards keyed by the
    /// first byte of the sha512 digest; `create_dir_all` is idempotent but
    /// does a `stat` syscall every call even when the directory already
    /// exists, and a cold install of ~10k files would otherwise pay that
    /// `stat` per file. After the first hit, the shard is cached and
    /// subsequent writes skip the syscall entirely. Populated lazily by
    /// [`StoreDir::write_cas_file`]; duplicate inserts across threads are
    /// harmless since `create_dir_all` is idempotent. Not part of the
    /// serialised wire shape, `#[serde(from/into)]` round-trips only
    /// through `PathBuf`, so the cache is regenerated empty on every
    /// deserialise.
    ensured_shards: Arc<DashSet<u8>>,

    /// Memoised `<root>/files` directory. Resolved lazily on the first
    /// CAS path lookup or handle clone and reused across every subsequent file write,
    /// saves one `Path::join` allocation per file on the hot path,
    /// ~170k on the alotta-files clean install. `OnceLock` so
    /// initialization across rayon threads stays race-free.
    #[serde(skip, default)]
    cached_files_dir: OnceLock<Arc<PathBuf>>,
}

impl Clone for StoreDir {
    fn clone(&self) -> Self {
        Self {
            root: Arc::clone(&self.root),
            ensured_shards: Arc::clone(&self.ensured_shards),
            cached_files_dir: OnceLock::from(Arc::clone(self.files_dir_handle())),
        }
    }
}

impl From<StoreDir> for PathBuf {
    fn from(store_dir: StoreDir) -> Self {
        Arc::unwrap_or_clone(store_dir.root)
    }
}

/// Manual `PartialEq` / `Eq`: the shard cache is runtime state, two stores
/// are equal iff they point at the same path.
impl PartialEq for StoreDir {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl Eq for StoreDir {}

impl From<PathBuf> for StoreDir {
    /// Wrap a raw path into a [`StoreDir`], appending [`STORE_VERSION`]
    /// when the path doesn't already end with that segment, the same
    /// rule used by pnpm's native clients. WASI appends its isolated namespace
    /// even when the supplied path ends in the native `v11` namespace.
    fn from(root: PathBuf) -> Self {
        let root = if root.file_name().and_then(|name| name.to_str()) == Some(STORE_VERSION) {
            root
        } else {
            root.join(STORE_VERSION)
        };
        StoreDir {
            root: Arc::new(root),
            ensured_shards: Arc::default(),
            cached_files_dir: OnceLock::new(),
        }
    }
}

impl StoreDir {
    /// Construct an instance of [`StoreDir`].
    pub fn new(root: impl Into<PathBuf>) -> Self {
        root.into().into()
    }

    /// Mark the shard keyed by the first byte of a sha512 digest as "parent
    /// directory already created this process". Used by
    /// [`StoreDir::write_cas_file`] to skip `create_dir_all` on subsequent
    /// writes into the same shard.
    pub(crate) fn mark_shard_ensured(&self, shard_byte: u8) {
        self.ensured_shards.insert(shard_byte);
    }

    /// Fast-path check: did this process already ensure the shard dir for
    /// this byte exists? Returns `true` once, per shard, per process.
    pub(crate) fn shard_already_ensured(&self, shard_byte: u8) -> bool {
        self.ensured_shards.contains(&shard_byte)
    }

    /// Create an object that [displays](std::fmt::Display) the root of the store directory.
    pub fn display(&self) -> path::Display<'_> {
        self.root.display()
    }

    /// The directory that contains all content-addressed files.
    fn files(&self) -> PathBuf {
        self.files_dir().clone()
    }

    /// Borrow the memoised `<root>/files` path.
    pub(crate) fn files_dir(&self) -> &PathBuf {
        self.files_dir_handle()
    }

    fn files_dir_handle(&self) -> &Arc<PathBuf> {
        self.cached_files_dir.get_or_init(|| Arc::new(self.root.join("files")))
    }

    /// Path to a file in the store directory.
    ///
    /// **Parameters:**
    /// * `head` is the first 2 hexadecimal digit of the file address.
    /// * `tail` is the rest of the address and an optional suffix.
    fn file_path_by_head_tail(&self, head: &str, tail: &str) -> PathBuf {
        let files = self.files_dir().as_os_str();
        let mut path = OsString::with_capacity(files.len() + head.len() + tail.len() + 2);
        for part in [
            files,
            MAIN_SEPARATOR_STR.as_ref(),
            head.as_ref(),
            MAIN_SEPARATOR_STR.as_ref(),
            tail.as_ref(),
        ] {
            path.push(part);
        }
        path.into()
    }

    /// Path to a content-addressed file. The hex digest is split into a
    /// two-char prefix directory and the remainder, plus an optional `-exec`
    /// suffix for executable files; this is pnpm v11's `files/XX/<rest>[-exec]`
    /// layout.
    pub(crate) fn file_path_by_hex_str(&self, hex: &str, suffix: &'static str) -> PathBuf {
        let head = &hex[..2];
        let middle = &hex[2..];
        let tail = format!("{middle}{suffix}");
        self.file_path_by_head_tail(head, &tail)
    }

    /// Path to the temporary directory inside the store.
    pub fn tmp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// A path under [`Self::tmp`] no other process names, for a
    /// directory labelled `label` (a single path component).
    pub fn unique_tmp_dir(&self, label: &str) -> PathBuf {
        self.tmp().join(unique_dir_name(label))
    }

    /// Path to the shared global-virtual-store directory inside the
    /// store, at `<store-dir>/links`.
    pub fn links(&self) -> PathBuf {
        self.root.join("links")
    }

    /// Disposable materialized packages used for directory-clone imports.
    pub fn dir_clone_cache(&self) -> PathBuf {
        self.root.join("dir-clone-cache")
    }

    /// Path to the per-store projects registry, a flat directory of
    /// symlinks (`<store>/projects/<short-hash>` → project dir) the
    /// global-virtual-store prune sweep walks when deciding which
    /// `<store>/links/...` slots are still referenced.
    pub fn projects(&self) -> PathBuf {
        self.root.join("projects")
    }

    /// Borrow the raw store-root path.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// On a fresh store, eagerly create `<store>/files/` plus every
    /// `files/XX/` shard (00..ff) and seed the shard cache with the
    /// bytes we just created, so CAFS writes never pay a
    /// `create_dir_all` syscall in the hot path. On a warm store
    /// (`files/` already a directory) this is a single stat that
    /// returns `Ok(())` without seeding the cache, leaving the lazy
    /// mkdir fallback inside [`StoreDir::write_cas_file`] responsible
    /// for materializing each shard on first write, the same
    /// lazy-shard shape pnpm uses. Seeding the cache on
    /// a warm store would be incorrect: a store created by an older
    /// pacquet that only lazily materialized shards may be missing some
    /// `files/XX/` directories, and a pre-seeded cache would let a later
    /// `write_cas_file` skip `ensure_parent_dir` and then fail at `open`
    /// with `NotFound`.
    ///
    /// Other errors propagate; the caller degrades them to a warning
    /// and falls back to the per-write lazy mkdir.
    ///
    /// On Unix, `files/` and each shard this call creates receive the
    /// group-write and setgid bits of the nearest directory that already
    /// existed. A directory that already existed is not modified, so a
    /// shared store keeps the mode another user left on it.
    pub fn init(&self) -> std::io::Result<()> {
        let files = self.files();
        // `is_dir()` rather than `exists()`: if `files` is present but
        // isn't a directory (regular file, broken symlink, other
        // corruption), a permissive `exists()` check would make `init`
        // a silent noop and later `write_cas_file` calls would fail
        // with cryptic per-file `open` errors. Gating on `is_dir()`
        // lets the `create_dir_all` below surface a clear "not a
        // directory" error from the kernel, which the caller degrades
        // to a `warn!` at install bootstrap.
        if files.is_dir() {
            return Ok(());
        }
        pnpm_fs::file_mode::create_dir_all_inheriting_mode(&files)?;
        for shard in 0u8..=255 {
            // Two-char lowercase hex keyed off the first byte of the
            // sha512 digest, matching `StoreDir::file_path_by_hex_str`.
            create_shard_dir(&files, &files.join(format!("{shard:02x}")))?;
            self.mark_shard_ensured(shard);
        }
        Ok(())
    }
}

/// Create one CAFS shard under `files`. A shard this call creates takes
/// the group permission and setgid bits of `files`. One that already
/// existed keeps its mode.
fn create_shard_dir(
    #[cfg_attr(
        not(any(unix, target_os = "wasi")),
        allow(unused, reason = "POSIX mode bits are only applied on Unix and WASI")
    )]
    files: &path::Path,
    shard_dir: &path::Path,
) -> std::io::Result<()> {
    match std::fs::create_dir(shard_dir) {
        Ok(()) => {
            #[cfg(any(unix, target_os = "wasi"))]
            pnpm_fs::file_mode::grant_inherited_dir_mode(shard_dir, files)?;
            Ok(())
        }
        Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => Err(error),
        Err(_) => {
            // `AlreadyExists` is benign only when the existing
            // entry resolves to a directory, a parallel pnpm
            // or pacquet process racing the same layout is
            // fine, and a symlink pointing at a real directory
            // is too (ops folks occasionally spread a store
            // across disks that way). `Path::is_dir` follows
            // symlinks, which is the desired semantics here. A
            // regular file, a non-dir symlink, or a broken
            // symlink would make `mark_shard_ensured` a lie and
            // punt the failure to a much less actionable
            // `open` error inside the per-file CAFS write.
            // Reject upfront.
            if !shard_dir.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "CAFS shard path {} exists but does not resolve to a directory",
                        shard_dir.display(),
                    ),
                ));
            }
            Ok(())
        }
    }
}

/// A directory name no concurrent process produces, so installs that
/// share a parent directory never collide.
pub(crate) fn unique_dir_name(label: &str) -> String {
    use std::time::{
        SystemTime,
        UNIX_EPOCH,
    };
    let nanos =
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos());
    format!("{label}-{}-{nanos}", pnpm_fs::process_id())
}

#[cfg(test)]
mod tests;
