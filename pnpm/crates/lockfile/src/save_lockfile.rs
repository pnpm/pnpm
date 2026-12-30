use crate::{
    EnvLockfile,
    Lockfile,
    git_merge_file::MERGE_CONFLICT_OURS,
    serialize_yaml,
    yaml_documents::{
        YAML_DOCUMENT_SEPARATOR,
        YAML_DOCUMENT_START,
        extract_env_document,
        normalize_lockfile_content,
    },
};
use derive_more::{
    Display,
    Error,
};
use pnpm_diagnostics::miette::{
    self,
    Diagnostic,
};
use std::{
    borrow::Cow,
    env,
    ffi::OsStr,
    fs::{
        self,
        OpenOptions,
    },
    io::{
        self,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::atomic::{
        AtomicU64,
        Ordering,
    },
};

/// Error when writing the lockfile to the filesystem.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum SaveLockfileError {
    #[display("Failed to get current_dir: {_0}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_CURRENT_DIR))]
    CurrentDir(io::Error),

    #[display("Failed to serialize lockfile to YAML: {_0}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_SERIALIZE_YAML))]
    SerializeYaml(serde_json::Error),

    #[display("Failed to write lockfile content: {_0}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_WRITE_FILE))]
    WriteFile(io::Error),

    #[diagnostic(transparent)]
    NextFormat(#[error(source)] crate::NextFormatError),

    #[display(
        "The lockfile at \"{}\" still has Git conflict markers in its leading document, which records the config dependencies. Its two sides cannot be merged.",
        path.display()
    )]
    #[diagnostic(
        code(ERR_PNPM_BROKEN_LOCKFILE),
        help(
            "Resolve the conflict in the first YAML document of the lockfile by hand, then run the command again."
        )
    )]
    UnmergeableEnvDocument { path: PathBuf },

    #[display("Failed to create virtual-store directory {dir:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_CREATE_DIR))]
    CreateDir {
        dir: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to remove existing current-lockfile at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_REMOVE_FILE))]
    RemoveFile {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to rename temp file {tmp:?} over {target:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_LOCKFILE_RENAME_FILE))]
    RenameFile {
        tmp: PathBuf,
        target: PathBuf,
        #[error(source)]
        error: io::Error,
    },
}

/// Write an arbitrary lockfile-shaped value to the *wanted* lockfile at
/// `path` as pnpm-formatted YAML.
///
/// Used by the `afterAllResolved` pnpmfile hook, whose JSON result may carry
/// arbitrary keys the typed [`Lockfile`] cannot represent. `serde_json`'s
/// `preserve_order` feature keeps the key order produced by serializing the
/// [`Lockfile`] and appended by the hook, so the output matches the typed write
/// for unmodified lockfiles.
///
/// The env lockfile document (the config-dependency snapshot that the
/// env-installer writes as the *first* YAML document of `pnpm-lock.yaml`)
/// is preserved: if `path` already begins with one, it is re-prepended
/// ahead of the freshly serialized main document, writing
/// `${YAML_DOCUMENT_START}${envDoc}${YAML_DOCUMENT_SEPARATOR}${mainDoc}`.
/// A lockfile with no env document round-trips byte-for-byte (no
/// leading `---`).
///
/// A write that changes bytes is atomic and treats a symlinked lockfile as
/// `symlinked` says. A missing parent directory is an error, not something to
/// create.
pub fn save_value_to_path<Document: serde::Serialize>(
    value: &Document,
    path: &Path,
    symlinked: SymlinkedLockfile<'_>,
) -> Result<(), SaveLockfileError> {
    let content = serialize_yaml::to_string(value).map_err(SaveLockfileError::SerializeYaml)?;
    save_content_to_path(content, path, symlinked).map(drop)
}

/// [`save_value_to_path`] for a main document already rendered, such as by
/// [`Lockfile::to_yaml_string`].
pub fn save_text_to_path(
    content: String,
    path: &Path,
    symlinked: SymlinkedLockfile<'_>,
) -> Result<(), SaveLockfileError> {
    save_content_to_path(content, path, symlinked).map(drop)
}

fn save_content_to_path(
    content: String,
    path: &Path,
    symlinked: SymlinkedLockfile<'_>,
) -> Result<Option<fs::Metadata>, SaveLockfileError> {
    let existing = read_existing_lockfile(path)?;
    let output =
        render_content_over(content, existing.as_ref().map(|file| file.text.as_str()), path)?;
    if let Some(existing) = existing
        && existing.text == output
    {
        return Ok(existing.metadata);
    }
    let target = lockfile_write_target(path, symlinked).map_err(SaveLockfileError::WriteFile)?;
    write_atomic(&target, output.as_bytes(), Durability::Synced)
}

/// The text [`save_value_to_path`] would leave in the lockfile at `path`,
/// without writing it: the env document `path` begins with is carried over,
/// and line endings are LF. Compare it with [`normalize_lockfile_content`] of
/// the file to tell whether a save would change it.
pub fn render_value_for_path<Document: serde::Serialize>(
    value: &Document,
    path: &Path,
) -> Result<String, SaveLockfileError> {
    let content = serialize_yaml::to_string(value).map_err(SaveLockfileError::SerializeYaml)?;
    render_text_for_path(content, path)
}

/// [`render_value_for_path`] for a main document already rendered.
pub fn render_text_for_path(content: String, path: &Path) -> Result<String, SaveLockfileError> {
    let existing = read_normalized_lockfile(path)?;
    render_content_over(content, existing.as_deref(), path)
}

/// The text of a lockfile a hook returned as a document. One whose
/// `lockfileVersion` names the next format is read as a [`Lockfile`] and
/// rendered through its writer, so the hook's result is written in that
/// format rather than as the document's own shape; any other document is
/// serialized as it is.
pub fn render_hook_lockfile(value: &serde_json::Value) -> Result<String, SaveLockfileError> {
    let next_format = value
        .get("lockfileVersion")
        .and_then(serde_json::Value::as_str)
        .map(str::parse::<crate::ComVer>)
        .and_then(Result::ok)
        .is_some_and(|version| version.major == crate::NEXT_LOCKFILE_MAJOR);
    if !next_format {
        return serialize_yaml::to_string(value).map_err(SaveLockfileError::SerializeYaml);
    }
    let lockfile: Lockfile =
        serde_json::from_value(value.clone()).map_err(SaveLockfileError::SerializeYaml)?;
    lockfile.to_yaml_string()
}

fn read_normalized_lockfile(path: &Path) -> Result<Option<String>, SaveLockfileError> {
    Ok(read_existing_lockfile(path)?.map(|file| file.text))
}

/// The normalized text of the lockfile at `path`, and the metadata of the
/// handle it was read through when no in-place change raced the read.
struct ExistingLockfile {
    text: String,
    metadata: Option<fs::Metadata>,
}

fn read_existing_lockfile(path: &Path) -> Result<Option<ExistingLockfile>, SaveLockfileError> {
    let existing = crate::load_lockfile::file_read::read_file_with_stable_metadata(path)
        .map_err(SaveLockfileError::WriteFile)?;
    Ok(existing.map(|(text, metadata)| ExistingLockfile {
        text: normalize_lockfile_content(&text).into_owned(),
        metadata,
    }))
}

fn render_content_over(
    content: String,
    existing: Option<&str>,
    path: &Path,
) -> Result<String, SaveLockfileError> {
    Ok(match existing.and_then(extract_env_document) {
        Some(env) => {
            let env = preserved_env_document(&env, path)?;
            format!("{YAML_DOCUMENT_START}{env}{YAML_DOCUMENT_SEPARATOR}{content}")
        }
        None => content,
    })
}

/// The env document to re-prepend, as text.
///
/// Normally the bytes that were already there: the document is the
/// env-installer's to write, and reserializing it here would mean every
/// main-lockfile write round-tripped a document it does not own.
///
/// A document Git left conflicted is the exception. Copying it forward
/// would carry the markers into a file the caller is writing precisely to
/// replace a conflicted one, and leave the next `EnvLockfile::read`
/// failing on a lockfile that looks repaired. Merge the two sides
/// instead.
///
/// A conflicted document whose sides do not merge is an error rather
/// than something to copy. The write would otherwise produce a file that
/// is still conflicted, after an install that has already reported the
/// merge it made in the main document.
fn preserved_env_document<'a>(
    env: &'a str,
    path: &Path,
) -> Result<Cow<'a, str>, SaveLockfileError> {
    // Skips the parse for the documents that plainly carry no marker,
    // which is all of them but the conflicted few. A false positive
    // (a marker inside a comment or a scalar) costs a parse that then
    // finds nothing to merge, and the document is written back as it is.
    if !env.contains(MERGE_CONFLICT_OURS) {
        return Ok(Cow::Borrowed(env));
    }
    let Ok(parsed) = EnvLockfile::parse_conflicted_document(env, path) else {
        return Err(SaveLockfileError::UnmergeableEnvDocument { path: path.to_path_buf() });
    };
    let merged_conflict_files = parsed.merged_conflict_files;
    let Some(merged) = parsed.value.filter(|_| merged_conflict_files > 0) else {
        // Nothing was merged, so the document parsed as it stands: the
        // markers are inside a comment or a scalar. Preserve its bytes.
        return Ok(Cow::Borrowed(env));
    };
    serialize_yaml::to_string(&merged).map(Cow::Owned).map_err(SaveLockfileError::SerializeYaml)
}

/// How a write that changes a symlinked lockfile behaves. Reads always follow
/// the link: sandboxes stage `pnpm-lock.yaml` as a symlink, and lockfile
/// content is untrusted either way
/// (<https://github.com/pnpm/pnpm/issues/13073>).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymlinkedLockfile<'dirs> {
    /// Fail the write, which would otherwise land on the link's target: any
    /// file the user can write.
    Refuse,
    /// Resolve the whole link chain and atomically replace the final target,
    /// leaving every link in place, if that target is inside one of
    /// `allowed_dirs`. Any other target is refused. The
    /// `symlinkedLockfileTargetDirs` setting.
    WriteThrough { allowed_dirs: &'dirs [PathBuf] },
}

impl<'dirs> SymlinkedLockfile<'dirs> {
    /// [`Self::WriteThrough`] into `allowed_dirs`, or [`Self::Refuse`] when
    /// there are none.
    #[must_use]
    pub fn allowing(allowed_dirs: &'dirs [PathBuf]) -> Self {
        if allowed_dirs.is_empty() { Self::Refuse } else { Self::WriteThrough { allowed_dirs } }
    }
}

/// The file a write to the lockfile at `path` replaces: `path` itself, unless
/// it is a symlink, which `symlinked` either refuses or resolves.
pub fn lockfile_write_target<'path>(
    path: &'path Path,
    symlinked: SymlinkedLockfile<'_>,
) -> io::Result<Cow<'path, Path>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => match symlinked {
            SymlinkedLockfile::Refuse => Err(refused_symlinked_lockfile(path)),
            SymlinkedLockfile::WriteThrough { allowed_dirs } => {
                allowed_link_target(path, allowed_dirs).map(Cow::Owned)
            }
        },
        Ok(_) => Ok(Cow::Borrowed(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Cow::Borrowed(path)),
        Err(error) => Err(error),
    }
}

/// The canonical target of the link at `path`, if it is inside one of
/// `allowed_dirs`. The directories are canonicalized too, so a link among
/// their ancestors neither widens nor defeats the check.
fn allowed_link_target(path: &Path, allowed_dirs: &[PathBuf]) -> io::Result<PathBuf> {
    let target = fs::canonicalize(path)?;
    let allowed = allowed_dirs
        .iter()
        .map(fs::canonicalize)
        .filter_map(Result::ok)
        .any(|dir| target.starts_with(dir));
    if allowed {
        Ok(target)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Refusing to write symlinked lockfile at {} because it links to {}, which is outside the directories listed in symlinkedLockfileTargetDirs.",
                path.display(),
                target.display(),
            ),
        ))
    }
}

fn refused_symlinked_lockfile(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        format!(
            "Refusing to write symlinked lockfile at {}. To write to the file it links to, list that file's directory in the symlinkedLockfileTargetDirs setting.",
            path.display(),
        ),
    )
}

impl Lockfile {
    /// Render lockfile as pnpm-formatted YAML, in the format its
    /// `lockfileVersion` names.
    pub fn to_yaml_string(&self) -> Result<String, SaveLockfileError> {
        if self.is_next_format() {
            return self.to_next_yaml_string();
        }
        serialize_yaml::to_string(self).map_err(SaveLockfileError::SerializeYaml)
    }

    /// The text [`Self::save_to_path`] would leave in the lockfile at `path`.
    /// See [`render_value_for_path`].
    pub fn render_for_path(&self, path: &Path) -> Result<String, SaveLockfileError> {
        let content = self.to_yaml_string()?;
        let existing = read_normalized_lockfile(path)?;
        render_content_over(content, existing.as_deref(), path)
    }

    /// Save lockfile to a specific path.
    pub fn save_to_path(
        &self,
        path: &Path,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<(), SaveLockfileError> {
        self.save_to_path_with_metadata(path, symlinked).map(drop)
    }

    /// [`Self::save_to_path`], returning the metadata of the file the save
    /// left at `path`. It is read from the handle that wrote the file, or
    /// that read the unchanged content the save then skipped writing, so a
    /// file another process puts at `path` afterwards cannot be mistaken
    /// for it. `None` when that handle could not report it.
    pub fn save_to_path_with_metadata(
        &self,
        path: &Path,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<Option<fs::Metadata>, SaveLockfileError> {
        save_content_to_path(self.to_yaml_string()?, path, symlinked)
    }

    /// Save a project lockfile in the current format, converting a v9 input if needed.
    pub fn save_wanted_to_path(
        &self,
        path: &Path,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<(), SaveLockfileError> {
        self.save_to_path_as(crate::LockfileFormat::V13, path, symlinked)
    }

    /// [`Self::save_to_path`] in `format`, whatever this lockfile's
    /// `lockfileVersion` says.
    pub fn save_to_path_as(
        &self,
        format: crate::LockfileFormat,
        path: &Path,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<(), SaveLockfileError> {
        if self.lockfile_version == format.version() {
            return self.save_to_path(path, symlinked);
        }
        let mut reformatted = self.clone();
        reformatted.lockfile_version = format.version();
        reformatted.save_to_path(path, symlinked)
    }

    /// Save lockfile to `pnpm-lock.yaml` in the current directory.
    pub fn save_to_current_dir(
        &self,
        symlinked: SymlinkedLockfile<'_>,
    ) -> Result<(), SaveLockfileError> {
        let file_path =
            env::current_dir().map_err(SaveLockfileError::CurrentDir)?.join(Lockfile::FILE_NAME);
        self.save_to_path(&file_path, symlinked)
    }

    /// Save the *current* lockfile under
    /// `<install_state_dir>/lock.yaml` at end-of-install:
    ///
    /// - When the lockfile is empty ([`Lockfile::is_empty`]) the
    ///   existing file is removed and no new content is written, so an
    ///   empty install doesn't leave stale state behind.
    /// - Otherwise the directory is created if missing and the file
    ///   is written atomically: serialize → write next-to + rename.
    ///   The rename is the only step an observer can race against,
    ///   so a partial install will never leave a torn lockfile.
    ///
    /// The file is not flushed to the device, like the `node_modules` it
    /// describes. A blank file, which a power loss can leave, loads as absent.
    pub fn save_current_to_install_state_dir(
        &self,
        install_state_dir: &Path,
    ) -> Result<(), SaveLockfileError> {
        let target = install_state_dir.join(Lockfile::CURRENT_FILE_NAME);

        if self.is_empty() {
            match fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(SaveLockfileError::RemoveFile { path: target, error }),
            }
        } else {
            fs::create_dir_all(install_state_dir)
                .map_err(|error| SaveLockfileError::CreateDir {
                    dir: install_state_dir.to_path_buf(),
                    error,
                })?;
            // pnpm reads this file on every install, so it stays
            // peer-suffixed, which needs no conversion. See
            // `Shape::Suffixed`.
            let time = self.direct_dependency_times();
            let mut current = self.with_version(self.lockfile_version);
            current.time = time.as_ref();
            let content =
                serde_json::to_string(&current).map_err(SaveLockfileError::SerializeYaml)?;
            write_atomic(&target, content.as_bytes(), Durability::Cached).map(drop)
        }
    }
}

/// Whether an atomic write survives a power loss.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Durability {
    /// Flushed before the rename, so the rename can't publish a directory entry
    /// whose data was lost. The flush waits for the filesystem to commit
    /// everything else the process wrote.
    Synced,
    /// Left to the operating system's write-back.
    Cached,
}

/// Makes the temp file a faithful stand-in for `target`: as durable as
/// `durability` asks, and carrying `target`'s mode, which the rename would
/// otherwise reset to the umask default.
fn fill_temp_file(
    file: &mut fs::File,
    content: &[u8],
    target: &Path,
    durability: Durability,
) -> io::Result<()> {
    file.write_all(content)?;
    if durability == Durability::Synced {
        pnpm_fs::sync_file(file)?;
    }
    carry_mode_across(file, target)
}

#[cfg(unix)]
fn carry_mode_across(file: &fs::File, target: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    // `symlink_metadata` so a symlinked target is never followed.
    let Ok(metadata) = fs::symlink_metadata(target) else { return Ok(()) };
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    file.set_permissions(fs::Permissions::from_mode(metadata.permissions().mode()))
}

#[cfg(not(unix))]
#[expect(clippy::unnecessary_wraps, reason = "the Unix twin sets the mode, which can fail")]
fn carry_mode_across(_file: &fs::File, _target: &Path) -> io::Result<()> {
    Ok(())
}

fn lockfile_file_name(target: &Path) -> String {
    target
        .file_name()
        .unwrap_or_else(|| OsStr::new("lock.yaml"))
        .to_string_lossy()
        .into_owned()
}

/// Write `content` to `target` via a temp file in the same directory
/// followed by `rename`. The rename is atomic on Unix and replaces
/// in-place on Windows, so an observer never sees a torn file, and a
/// crash mid-write leaves the previous `target` intact. A missing parent
/// directory surfaces as an error rather than being created.
///
/// The temp file is opened with `O_CREAT | O_EXCL` (`create_new(true)`)
/// rather than `create + truncate`, so we never follow a symlink or
/// truncate a file an attacker (or a crashed prior install) pre-seeded
/// at our predicted temp path. On `AlreadyExists` we advance the
/// counter and try again, up to `MAX_TEMP_ATTEMPTS` times, matching
/// the hardening already in `pnpm_fs::ensure_file::write_atomic`.
/// The metadata of the written file, read through a handle kept across the
/// rename where the platform allows renaming an open file.
fn write_atomic(
    target: &Path,
    content: &[u8],
    durability: Durability,
) -> Result<Option<fs::Metadata>, SaveLockfileError> {
    /// Sixteen fresh counter values is plenty, under benign
    /// conditions we never collide; under shared-store-across-
    /// containers the chance of 16 consecutive same-pid same-counter
    /// collisions is negligible.
    const MAX_TEMP_ATTEMPTS: usize = 16;

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = pnpm_fs::process_id();
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = lockfile_file_name(target);

    let mut last_already_exists: Option<io::Error> = None;
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".{file_name}.{pid}.{counter}.tmp"));
        // Tracked around the create so an interrupt cannot leave the fresh
        // temp file behind. A failed create means the path was never ours,
        // so its registration is released without unlinking anything.
        let (_pending_temp, mut file) = match pnpm_fs::track_temp_file(&tmp, || {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)
        }) {
            Ok(tracked) => tracked,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                // Stale temp file or adversarial / concurrent pre-seed
                // at the colliding path. Retry with a fresh counter.
                last_already_exists = Some(error);
                continue;
            }
            Err(error) => return Err(SaveLockfileError::WriteFile(error)),
        };

        if let Err(error) = fill_temp_file(&mut file, content, target, durability) {
            drop(file);
            let _ = fs::remove_file(&tmp);
            return Err(SaveLockfileError::WriteFile(error));
        }
        let written = WrittenFile::before_close(&file);
        // Close the handle before `rename`. Windows `MoveFileEx` over
        // an open source file can fail with sharing-violation.
        drop(file);

        commit_temp_file(tmp, target)?;
        return Ok(written.metadata_after_rename());
    }

    // Ran out of temp-name attempts. Surface the last `AlreadyExists`
    // so the operator can see what happened.
    Err(SaveLockfileError::WriteFile(last_already_exists.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "exhausted temp-path attempts for atomic lockfile write",
        )
    })))
}

/// What a save reads the written file's metadata from. Unix keeps a second
/// handle open across the rename, which changes the file's ctime. Windows
/// cannot rename an open file, so it reads the metadata before closing: the
/// rename keeps the last-write time, and the cache's Windows stat has no
/// ctime or inode.
struct WrittenFile(Option<WrittenFileSource>);

#[cfg(unix)]
type WrittenFileSource = fs::File;

#[cfg(not(unix))]
type WrittenFileSource = fs::Metadata;

impl WrittenFile {
    #[cfg(unix)]
    fn before_close(file: &fs::File) -> Self {
        WrittenFile(file.try_clone().ok())
    }

    #[cfg(not(unix))]
    fn before_close(file: &fs::File) -> Self {
        WrittenFile(file.metadata().ok())
    }

    #[cfg(unix)]
    fn metadata_after_rename(self) -> Option<fs::Metadata> {
        self.0?.metadata().ok()
    }

    #[cfg(not(unix))]
    fn metadata_after_rename(self) -> Option<fs::Metadata> {
        self.0
    }
}

/// Rename the temp file over `target`. On Windows, another process holding
/// `target` open without delete sharing (an editor, an indexer, antivirus)
/// fails the rename until it lets go, so transient lock errors are retried
/// with the policy of [`pnpm_fs::rename_with_retry`].
fn commit_temp_file(tmp: PathBuf, target: &Path) -> Result<(), SaveLockfileError> {
    pnpm_fs::rename_with_retry(&tmp, target)
        .map_err(|error| {
            // Best-effort cleanup so a failed rename doesn't leak temp
            // files in the virtual store.
            let _ = fs::remove_file(&tmp);
            SaveLockfileError::RenameFile { tmp, target: target.to_path_buf(), error }
        })
}

#[cfg(test)]
mod tests;
