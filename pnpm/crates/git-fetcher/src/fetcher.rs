//! Shell out to the system `git` binary, check out the pinned commit,
//! run [`crate::prepare_package()`], delete `.git`, run [`pnpm_fs_packlist::packlist_with_sources()`],
//! and import the resulting file set into the CAS.
//!
//! `git` operations are sync (no async git client lives in the workspace),
//! so the work runs under `tokio::task::block_in_place` to keep the
//! current thread off the async runtime's "no-blocking" hot path while
//! still allowing the existing `&StoreDir` / `&AllowBuildPolicy` borrows
//! to flow through without an extra owned-data copy.

#[cfg(test)]
pub(crate) mod tests;

pub use bundles::{
    cache_checkout_bundles,
    checkout_cached_bundles,
};
pub(crate) use remote::should_use_shallow;
pub use revision::{
    checkout_existing_revision,
    checkout_revision,
    checkout_submodules_offline,
};

mod bundles;
mod remote;
mod revision;

use remote::download_commit;

use crate::{
    GitSource,
    GitSourceCache,
    cas_io::{
        ImportedFiles,
        import_into_cas,
    },
    error::{
        GitFetcherError,
        PreparePackageError,
    },
    prepare_package::{
        AllowBuildRef,
        PreparePackageOptions,
        prepare_package,
        safe_join_path,
    },
    process::Command,
    protocols::{
        read_protocol_policies,
        submodule_protocols,
    },
};

use pnpm_fs_packlist::{
    PacklistOptions,
    packlist_with_sources,
};
use pnpm_git_utils::is_full_commit_hash;
use pnpm_network::{
    redact_and_sanitize,
    redact_and_sanitize_multiline,
};
use pnpm_package_manifest::{
    normalize_bundled_manifest,
    read_project_manifest_from_cas_paths,
    requires_build_from_files,
    safe_read_project_manifest_from_dir,
};
use pnpm_reporter::Reporter;
use pnpm_store_dir::{
    CafsFileInfo,
    PackageFilesIndex,
    StoreIndexWriter,
};
use serde_json::Value;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    env,
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        LazyLock,
    },
};

/// One-shot fetcher for a single git resolution. Holds borrows for the
/// duration of the call only.
pub struct GitFetcher<'a> {
    pub scripts: crate::PrepareScriptOptions<'a>,
    pub source: crate::GitSource<'a>,
    pub store: crate::GitStoreContext<'a>,
    /// Closure routes through [`crate::prepare_package()`]'s
    /// `allow_build`. The caller (typically the install dispatcher) is
    /// responsible for plumbing whatever policy structure it has into
    /// this closure shape.
    pub allow_build: AllowBuildRef<'a>,
    /// Used in log lines, and as the resolution id
    /// [`crate::prepare_package()`] synthesizes its gated dep path from.
    /// Matches the `package_id` the rest of the install dispatcher uses,
    /// for a git dep, the bare `git+…#<commit>` id.
    pub package_id: &'a str,
    /// Name of the package this resolution belongs to, used to say which
    /// dependency a transport failure came from. Unlike
    /// [`Self::package_id`], which for a git dep is the bare
    /// `git+…#<commit>` id and carries no name.
    pub package_name: &'a str,
    pub requester: &'a str,
}

/// Output of [`GitFetcher::run`]. Mirrors the shape of
/// `IngestTarballToStore::run_without_mem_cache`'s return so the
/// caller can hand it straight into `CreateVirtualDirBySnapshot`.
#[derive(Debug)]
pub struct GitFetchOutput {
    /// Relative-path → CAS-path map. Keys use forward slashes regardless
    /// of host platform.
    pub cas_paths: pnpm_fs::CasPaths,
    /// `shouldBeBuilt` from `prepare_package`. The caller routes this
    /// into the `built` dimension of [`pnpm_store_dir::pick_store_index_key`].
    pub built: bool,
}

impl GitFetcher<'_> {
    /// Run the fetcher. Blocks under
    /// [`tokio::task::block_in_place`] for the git CLI invocations and
    /// the lifecycle-script-running prepare step. Returns the CAS file
    /// map for the prepared sub-directory.
    #[expect(
        clippy::unused_async,
        reason = "`block_in_place` needs a runtime worker thread, which an awaiting caller is on"
    )]
    pub async fn run<Reporter: self::Reporter>(self) -> Result<GitFetchOutput, GitFetcherError> {
        tokio::task::block_in_place(|| self.run_sync::<Reporter>())
    }

    fn run_sync<Reporter: self::Reporter>(self) -> Result<GitFetchOutput, GitFetcherError> {
        let PreparedCheckout { checkout, prepared } = PrepareGitCheckout {
            scripts: self.scripts,
            source: self.source,
            allow_build: self.allow_build,
            package_id: self.package_id,
            package_name: self.package_name,
        }
        .run::<Reporter>()?;

        // Delete `.git` before computing CAS contents so the resulting
        // files-index is git-history-free. Ignore `NotFound` in case
        // `prepare_package` already wiped it on the rare manifests that
        // do so themselves.
        let dot_git = checkout.path().join(".git");
        if let Err(err) = fs::remove_dir_all(&dot_git)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(GitFetcherError::Io(err));
        }

        let files = packlist_of(&prepared.pkg_dir, checkout.path())?;
        let ImportedFiles { cas_paths, files_index } =
            import_into_cas(self.store.dir, &prepared.pkg_dir, &files)?;

        // Queue a `PackageFilesIndex` row so a future install's warm
        // prefetch finds the snapshot in `index.db` and skips the
        // clone+checkout+prepare+packlist re-run.
        let files_index_file = prepared.store_index_key(
            self.store.files_index_file,
            self.package_id,
            self.scripts.ignore,
        );
        queue_files_index(
            self.store.index_writer,
            &files_index_file,
            files_index,
            &cas_paths,
            prepared.should_be_built,
        );

        Ok(GitFetchOutput { cas_paths, built: prepared.should_be_built })
    }
}

/// Check out one git resolution into a temporary directory and run
/// [`crate::prepare_package()`] on it. [`GitFetcher`] imports the result
/// into the store; `pnpm pack <git spec>` packs it.
pub struct PrepareGitCheckout<'a> {
    pub scripts: crate::PrepareScriptOptions<'a>,
    pub source: crate::GitSource<'a>,
    /// See [`GitFetcher::allow_build`].
    pub allow_build: AllowBuildRef<'a>,
    /// See [`GitFetcher::package_id`].
    pub package_id: &'a str,
    /// See [`GitFetcher::package_name`].
    pub package_name: &'a str,
}

/// Output of [`PrepareGitCheckout::run`].
#[derive(Debug)]
pub struct PreparedCheckout {
    /// The checkout, `.git` included, so scripts the caller runs later can
    /// still read the repository. Dropping it deletes the files, so it has to
    /// outlive every use of [`Self::prepared`].
    pub checkout: tempfile::TempDir,
    pub prepared: crate::PreparedPackage,
}

impl PrepareGitCheckout<'_> {
    /// Blocking: runs the git CLI and the package's lifecycle scripts.
    pub fn run<Reporter: self::Reporter>(&self) -> Result<PreparedCheckout, GitFetcherError> {
        let checkout = tempfile::tempdir().map_err(GitFetcherError::Io)?;
        let temp_location = checkout.path();
        self.copy_source(temp_location)?;

        let prepared =
            prepare_package::<Reporter>(&self.prepare_options(), temp_location, self.source.path)
                .map_err(|err| wrap_prepare_error(self.source.repo, err))?;
        if prepared.ignored_build {
            let repo = redact_and_sanitize(self.source.repo);
            tracing::warn!(
                target: "pnpm::git_fetcher",
                repo = %repo,
                "the git-hosted package fetched from {repo} has to be built but the build scripts were ignored",
            );
        }

        Ok(PreparedCheckout { checkout, prepared })
    }

    fn copy_source(&self, temp_location: &Path) -> Result<(), GitFetcherError> {
        let source = self.source.cache
            .get(&self.source)
            .map_err(|err| {
                name_fetch_failure(
                    self.source.repo,
                    self.package_name,
                    GitFetcherError::SharedSource(err),
                )
            })?;
        source
            .ensure_submodules(self.source.git_bin)
            .map_err(|err| {
                name_fetch_failure(
                    self.source.repo,
                    self.package_name,
                    GitFetcherError::SharedSource(err),
                )
            })?;
        pnpm_fs::copy_dir_contents(source.path(), temp_location).map_err(GitFetcherError::Io)?;

        Ok(())
    }

    fn prepare_options(&self) -> PreparePackageOptions<'_> {
        let allow_build = self.allow_build;
        PreparePackageOptions {
            scripts: self.scripts,
            allow_build: Box::new(move |dep_path| allow_build(dep_path)),
            pkg_resolution_id: self.package_id,

            extra_bin_paths: &[],
            extra_env: &NO_EXTRA_ENV,
        }
    }
}

/// Git-hosted packages build with no extra environment.
pub(crate) static NO_EXTRA_ENV: LazyLock<HashMap<String, String>> = LazyLock::new(HashMap::new);

/// The files the package would publish, per its manifest (a missing
/// manifest counts as empty; an unreadable or invalid one is an error),
/// each mapped to the file it is read from.
///
/// The bundled dependencies come from the `node_modules` the prepare step
/// installed, anywhere under `root_dir`.
pub(crate) fn packlist_of(
    pkg_dir: &Path,
    root_dir: &Path,
) -> Result<BTreeMap<String, PathBuf>, GitFetcherError> {
    let manifest = safe_read_project_manifest_from_dir(pkg_dir)
        .map_err(GitFetcherError::ReadManifest)?
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let options = PacklistOptions {
        workspace_dir: None,
        bundled_dependencies_dir: Some(root_dir),
        ..Default::default()
    };
    packlist_with_sources(pkg_dir, &manifest, options).map_err(GitFetcherError::Packlist)
}

/// Queue a `PackageFilesIndex` row so a future install's warm prefetch
/// finds the snapshot in `index.db` and skips the fetch and prepare re-run.
///
/// The row bundles the package's normalized manifest, and `requiresBuild` is
/// read off it and the stored files, as for any other package, since every
/// virtual-store slot they are imported into runs that build.
/// `requires_prepare` is whether the package needs `prepare`.
pub(crate) fn queue_files_index(
    writer: Option<&Arc<StoreIndexWriter>>,
    files_index_file: &str,
    files: HashMap<String, CafsFileInfo>,
    cas_paths: &pnpm_fs::CasPaths,
    requires_prepare: bool,
) {
    if let Some(writer) = writer {
        let manifest = read_project_manifest_from_cas_paths(cas_paths);
        writer.queue_blocking(
            files_index_file.to_string(),
            PackageFilesIndex {
                requires_build: Some(requires_build_from_files(
                    manifest.as_ref(),
                    cas_paths.keys(),
                )),
                manifest: manifest.as_ref().and_then(normalize_bundled_manifest),
                requires_prepare: Some(requires_prepare),
                algo: "sha512".to_string(),
                files,
                side_effects: None,
                remote_side_effects_quarantine: None,
                tar_integrity: None,
            },
        );
    }
}

/// Restate a failure of the transport-touching part of
/// [`checkout_commit`] as [`GitFetcherError::Fetch`], or, when the
/// lockfile pins an SSH remote, [`GitFetcherError::FetchOverSsh`], which
/// carries the remediation help.
///
/// Only `init` / `remote` / `clone` / `fetch` are restated. A failing
/// `checkout` or `rev-parse` says nothing about reaching the remote, and
/// its own error already describes it.
fn name_fetch_failure(repo: &str, package: &str, err: GitFetcherError) -> GitFetcherError {
    let cause = match &err {
        GitFetcherError::SharedSource(source) => source.as_ref(),
        other => other,
    };
    let GitFetcherError::GitExec {
        operation: "init" | "remote" | "clone" | "fetch" | "submodule",
        stderr,
        ..
    } = cause
    else {
        return err;
    };
    // Every value is untrusted: a lockfile URL can carry `user:pass@`
    // credentials, and git echoes it back through stderr. Only the values are
    // sanitized, `redact_and_sanitize` strips control characters, which would
    // collapse the deliberately multi-line help.
    let host = ssh_repo_host(repo).map(redact_and_sanitize);
    let (package, repo, stderr) = (
        redact_and_sanitize(package),
        redact_and_sanitize(repo),
        redact_and_sanitize_multiline(stderr.trim()),
    );
    match host {
        Some(host) => GitFetcherError::FetchOverSsh { package, repo, host, stderr },
        None => GitFetcherError::Fetch { package, repo, stderr },
    }
}

/// The host an SSH git reference points at, or `None` if `repo` is not one.
///
/// Covers the URL form (`[git+]ssh://[user@]host[:port]/path`) and the
/// scp-style shorthand (`[user@]host:path`) that carries no scheme. The
/// `user@` is mandatory in the shorthand, which is what keeps a Windows
/// drive path (`C:\repo`) from being read as a host.
///
/// An IPv6 literal keeps its brackets, matching what `URL.hostname` hands
/// the TypeScript CLI for the same reference.
fn ssh_repo_host(repo: &str) -> Option<&str> {
    if let Some(rest) = repo
        .strip_prefix("ssh://")
        .or_else(|| repo.strip_prefix("git+ssh://"))
    {
        let authority = rest.split('/').next().unwrap_or(rest);
        let host = authority.rsplit_once('@').map_or(authority, |(_user, host)| host);
        // A bracketed IPv6 literal is full of colons, so the port has to be
        // looked for after the closing bracket rather than at the first colon.
        let host = match host.split_once(']') {
            Some((address, _port)) if host.starts_with('[') => &host[..=address.len()],
            _ => host.split_once(':').map_or(host, |(host, _port)| host),
        };
        return (!host.is_empty()).then_some(host);
    }
    if repo.contains("://") {
        return None;
    }
    let (authority, _path) = repo.split_once(':')?;
    let (_user, host) = authority.rsplit_once('@')?;
    (!host.is_empty()).then_some(host)
}

/// Wrap `PreparePackageError` to convey the "Failed to prepare
/// git-hosted package fetched from `<repo>`" context.
///
/// We do this via the source chain instead of mutating the message,
/// so the wrapped error shows up in `miette`'s rendered chain as
/// "Failed to prepare git-hosted package ... → Failed to prepare
/// package → `ERR_PNPM_PREPARE_PACKAGE`".
fn wrap_prepare_error(_repo: &str, err: PreparePackageError) -> GitFetcherError {
    // The install log line at the dispatcher level already includes the
    // repo URL via the `package_id` field.
    GitFetcherError::Prepare(err)
}

/// Inputs for [`checkout_commit`].
pub struct CheckoutOptions<'a> {
    pub repo: &'a str,
    pub commit: &'a str,
    /// See [`crate::GitSource::shallow_hosts`].
    pub git_shallow_hosts: &'a [String],
    /// See [`crate::GitSource::git_bin`].
    pub git_bin: Option<&'a Path>,
    /// Existing, empty directory to check the repo out into.
    pub dest: &'a Path,
    /// `git -c` settings for the commands that reach the remote.
    pub git_config: &'a [String],
}

/// Materialize `repo` at `commit` into `dest`, verifying that the
/// checkout landed on exactly the requested commit.
///
/// Shared by the install pass's [`GitFetcher`] and the resolve pass's
/// [`read_git_manifest`], which need the same working tree for
/// different reasons.
pub fn checkout_commit(opts: &CheckoutOptions<'_>) -> Result<(), GitFetcherError> {
    let &CheckoutOptions { repo, commit, git_bin, dest, .. } = opts;
    if !is_full_commit_hash(commit) {
        return Err(GitFetcherError::InvalidCommit {
            commit: commit.to_string(),
            repo: repo.to_string(),
        });
    }
    if !is_safe_repo_arg(repo) {
        return Err(GitFetcherError::InvalidRepo { repo: repo.to_string() });
    }

    let git_bin = git_bin.unwrap_or_else(|| Path::new("git"));
    download_commit(opts, git_bin)?;
    exec_git_with(git_bin, &["checkout", commit], Some(dest))?;
    let received = exec_git_with(git_bin, &["rev-parse", "HEAD"], Some(dest))?;
    let received_trimmed = received.trim();
    if received_trimmed != commit {
        return Err(GitFetcherError::CheckoutMismatch {
            expected: commit.to_string(),
            received: received_trimmed.to_string(),
        });
    }
    Ok(())
}

/// Initialize recursive submodules at their committed gitlinks. Only supported
/// transports may run, including after Git URL rewrites.
pub fn checkout_submodules(dest: &Path) -> Result<(), GitFetcherError> {
    checkout_submodules_with(Path::new("git"), dest)
}

pub(crate) fn checkout_submodules_with(git_bin: &Path, dest: &Path) -> Result<(), GitFetcherError> {
    exec_git_with(
        git_bin,
        &["submodule", "update", "--init", "--recursive", "--checkout"],
        Some(dest),
    )?;
    Ok(())
}

/// Inputs for [`read_git_manifest`].
pub struct GitManifestQuery<'a> {
    pub source_cache: &'a GitSourceCache,
    pub repo: &'a str,
    pub commit: &'a str,
    /// `path` field from the resolution, the directory within the repo
    /// holding the package (`#path:/packages/foo`). `None` reads the
    /// repo root.
    pub path: Option<&'a str>,
    /// See [`crate::GitSource::shallow_hosts`].
    pub git_shallow_hosts: &'a [String],
    /// See [`crate::GitSource::git_bin`].
    pub git_bin: Option<&'a Path>,
    /// See [`CheckoutOptions::git_config`].
    pub git_config: &'a [String],
}

/// Read the manifest of the package a `Git` resolution points at.
///
/// A git dep's specifier names a repo, not a package, so its name is
/// only readable from a working tree. Unlike a git *host*, a plain repo
/// serves no archive endpoint. The install-scoped source cache supplies the
/// verified checkout without running package scripts.
///
/// `None` when the package directory has no manifest, the caller
/// degrades rather than failing.
///
/// Only the manifest is read: `prepare` / `prepublish` and the packlist
/// stay in the install pass, so no package script runs here.
pub async fn read_git_manifest(
    query: GitManifestQuery<'_>,
) -> Result<Option<Value>, GitFetcherError> {
    tokio::task::block_in_place(|| {
        let source = query.source_cache
            .get_with_config(
                &GitSource {
                    cache: query.source_cache,
                    path: query.path,
                    repo: query.repo,
                    commit: query.commit,
                    shallow_hosts: query.git_shallow_hosts,
                    git_bin: query.git_bin,
                },
                query.git_config,
            )
            .map_err(GitFetcherError::SharedSource)?;
        // Same guarded join the install pass uses: the sub-path is
        // repo-rooted, and a `path` that climbs out of the checkout
        // must not reach `safe_read_project_manifest_from_dir`, which would
        // happily read an arbitrary manifest off the host and
        // stamp its name onto this dep.
        let pkg_dir = safe_join_path(source.path(), query.path).map_err(GitFetcherError::Prepare)?;
        safe_read_project_manifest_from_dir(&pkg_dir).map_err(GitFetcherError::ReadManifest)
    })
}

/// The `git init` option that makes a new repository hold the object format
/// of `commit`, a [full commit hash](is_full_commit_hash).
///
/// `None` for a SHA-1 commit: git creates SHA-1 repositories by default, and a
/// git too old to know `--object-format` still runs a bare `git init`.
fn object_format_option(commit: &str) -> Option<&'static str> {
    (commit.len() == 64).then_some("--object-format=sha256")
}

/// True iff `repo` is safe to pass to git as a repository positional.
///
/// A leading `-` makes git read the value as an option instead: `git
/// clone --upload-pack=<cmd>` runs `<cmd>` on a local or SSH transport,
/// so a malicious lockfile could otherwise execute arbitrary commands.
/// See [`GitFetcherError::InvalidRepo`].
fn is_safe_repo_arg(repo: &str) -> bool {
    !repo.is_empty() && !repo.starts_with('-') && !repo.contains('\0')
}

/// On Windows, prepend `-c core.longpaths=true` to every git
/// invocation so paths beyond 260 characters don't break checkout.
fn prefix_git_args() -> &'static [&'static str] {
    #[cfg(windows)]
    {
        &["-c", "core.longpaths=true"]
    }
    #[cfg(not(windows))]
    {
        &[]
    }
}

pub(crate) fn prepare_git_cmd(
    bin: &Path,
    config: &[String],
    args: &[&str],
    cwd: Option<&Path>,
) -> Result<Command, GitFetcherError> {
    let mut cmd = Command::new(bin);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        cmd.env_remove(name);
    }
    for arg in prefix_git_args() {
        cmd.arg(arg);
    }
    for setting in config {
        cmd.arg("-c").arg(setting);
    }
    cmd.args(args);
    if reaches_remote(args) {
        pnpm_git_utils::disable_git_prompts::<pnpm_git_utils::Host>(&mut cmd, cwd);
    }
    if args.first() == Some(&"clone") {
        let protocols = crate::protocols::read_allowed_git_protocols_with(
            bin,
            cwd.unwrap_or_else(|| Path::new(".")),
        )?;
        cmd.env("GIT_ALLOW_PROTOCOL", protocols);
    }
    if args.first() == Some(&"submodule") {
        let inherited = env::var_os("GIT_ALLOW_PROTOCOL");
        let policies = read_protocol_policies(bin, cwd)?;
        cmd.env("GIT_ALLOW_PROTOCOL", submodule_protocols(inherited.as_deref(), &policies));
    }
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    Ok(cmd)
}

/// `exec_git` with an explicit binary path. The fetcher uses this so
/// a test-injected shim (via [`crate::GitSource::git_bin`]) is resolved at
/// the call site instead of through `PATH`, keeping the shim's
/// observability scope to one fetcher instance rather than the whole
/// process env.
pub(crate) fn exec_git_with(
    bin: &Path,
    args: &[&str],
    cwd: Option<&Path>,
) -> Result<String, GitFetcherError> {
    exec_git_with_config(bin, &[], args, cwd)
}

/// [`exec_git_with`] with `git -c` settings ahead of the subcommand.
pub(crate) fn exec_git_with_config(
    bin: &Path,
    config: &[String],
    args: &[&str],
    cwd: Option<&Path>,
) -> Result<String, GitFetcherError> {
    let mut cmd = prepare_git_cmd(bin, config, args, cwd)?;
    let output = cmd
        .output()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                GitFetcherError::GitNotFound
            } else {
                GitFetcherError::Io(err)
            }
        })?;
    if !output.status.success() {
        let operation = static_operation_label(args);
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(GitFetcherError::GitExec { operation, stderr, status: output.status });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Whether the git invocation can contact a remote, and so may be asked for
/// credentials or an ssh passphrase.
fn reaches_remote(args: &[&str]) -> bool {
    matches!(args.first(), Some(&"clone" | &"fetch" | &"submodule"))
}

fn static_operation_label(args: &[&str]) -> &'static str {
    let first = args
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .copied()
        .unwrap_or("git");
    match first {
        "init" => "init",
        "clone" => "clone",
        "remote" => "remote",
        "fetch" => "fetch",
        "checkout" => "checkout",
        "rev-parse" => "rev-parse",
        "submodule" => "submodule",
        "config" => "config",
        _ => "git",
    }
}
