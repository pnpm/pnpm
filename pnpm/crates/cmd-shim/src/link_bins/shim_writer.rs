#[cfg(not(target_family = "wasm"))]
use crate::shim::generate_sh_shim;
#[cfg(target_family = "wasm")]
use crate::shim::generate_wasm_shim as generate_sh_shim;

use super::{
    LinkBinsError,
    LinkBinsOptions,
    ShimTargetCache,
    executable::{
        chmod_tolerating_removal,
        is_node_bin_name,
        link_node_bin,
        link_symlinked_executable,
        symlink_already_points_at,
        target_requires_shim,
    },
    linking_paths::LinkingPaths,
    windows_shim_policy::WindowsShimPolicy,
};
use crate::{
    capabilities::{
        DirCreation,
        FsEnsureExecutableBits,
        FsReadHead,
        FsReadToString,
        FsSetExecutable,
        FsWrite,
    },
    shim::{
        CmdShimBatch,
        ScriptRuntime,
        end_replaced_cmd_shim_batch,
        generate_cmd_shim_for_target,
        generate_pwsh_shim_for_target,
        is_sh_shim_basedir_anchor_current,
        is_sh_shim_exec_current,
        is_sh_shim_hardened,
        is_sh_shim_msys_cmd_switch_doubled,
        is_shim_pointing_at,
        shim_relative_target,
    },
};
use std::{
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// Write the canonical bin shim for `target_path` at `shim_path`,
/// plus the `.cmd` and `.ps1` Windows-style siblings *when the host
/// is Windows*. Idempotent on warm reinstalls via
/// [`is_shim_pointing_at`].
///
/// Without [`WindowsShimPolicy::powershell`] there is no `.ps1` sibling, and
/// one an earlier install left is deleted.
///
/// The chmod step (for the canonical shim and the target binary) is wired
/// through the
/// [`FsSetExecutable`] / [`FsEnsureExecutableBits`] capability traits.
/// On Unix the production impls run the actual `chmod`; on Windows
/// they are no-ops (Windows has no equivalent permission concept), so
/// the call sites stay portable and don't need their own
/// `#[cfg(unix)]` gating.
/// The per-bin inputs one [`write_shim`] call consumes.
#[derive(Clone, Copy)]
pub(super) struct ShimSpec<'a> {
    /// The bin file the shim executes. Relocatable linking resolves its
    /// parent directory while retaining the final dirent.
    pub(super) target_path: &'a Path,
    /// [`target_path`](Self::target_path) with the package symlink
    /// resolved, used for the per-target probes (script runtime,
    /// executable bits) and as their [`ShimTargetCache`] key.
    pub(super) probe_path: &'a Path,
    pub(super) shim_path: &'a Path,
    pub(super) node_path: &'a [String],
    pub(super) options: &'a LinkBinsOptions,
    pub(super) windows: WindowsShimPolicy,
    pub(super) paths: &'a LinkingPaths<'a>,
    /// Precalculated script runtime from archive inspection or
    /// `dist.pnpr.bins`, skipping the on-disk shebang probe when `Some`.
    pub(super) precalculated_runtime: Option<&'a Option<ScriptRuntime>>,
}

impl ShimSpec<'_> {
    fn installed_modules_dir(&self) -> Option<&Path> {
        self.options.custom_modules_dir.installed.as_deref()
    }

    fn relocatable_root(&self) -> Option<&Path> {
        self.paths.relocatable_root.as_deref()
    }

    fn resolve_runtime<Sys: FsReadHead>(
        &self,
        cache: &ShimTargetCache,
    ) -> Result<Option<ScriptRuntime>, LinkBinsError> {
        match self.precalculated_runtime {
            Some(runtime) => Ok(runtime.clone()),
            None => cache
                .runtime_for::<Sys>(self.probe_path)
                .map_err(|error| LinkBinsError::ProbeShimSource {
                    path: self.probe_path.to_path_buf(),
                    error,
                }),
        }
    }

    fn windows_target(&self) -> std::borrow::Cow<'_, Path> {
        windows_target(self.target_path, self.shim_path, self.options)
    }

    fn sh_body(&self, runtime: Option<&ScriptRuntime>) -> Result<String, LinkBinsError> {
        Ok(generate_sh_shim(
            self.target_path,
            &self.paths.sh_shim_path(self.target_path, self.shim_path)?,
            runtime,
            self.node_path,
            self.relocatable_root(),
        ))
    }
}

/// How the Windows shims at `shim_path` name `target_path`.
pub(super) fn windows_target<'target>(
    target_path: &'target Path,
    shim_path: &Path,
    options: &LinkBinsOptions,
) -> std::borrow::Cow<'target, Path> {
    // A slot bin sits at <package>/node_modules/.bin/<command>. Windows
    // resolves `..` before crossing the junction through which it ran.
    let package = shim_path.ancestors().nth(3);
    if options.shared_package_shims && package.is_some_and(|dir| !target_path.starts_with(dir)) {
        return std::borrow::Cow::Borrowed(target_path);
    }
    std::borrow::Cow::Owned(shim_relative_target(target_path, shim_path))
}

/// Write the canonical bin shim for `target_path` at `shim_path`,
/// plus the `.cmd` and `.ps1` Windows-style siblings *when the host
/// is Windows*. Idempotent on warm reinstalls via
/// [`is_shim_pointing_at`].
///
/// `make_powershell_shim` (see
/// [`wants_powershell_shim`](super::windows_shim_policy::wants_powershell_shim)) drops the
/// `.ps1` sibling, and deletes any that an earlier install left
/// behind.
pub(super) fn write_shim<Sys>(
    spec: ShimSpec<'_>,
    cache: &ShimTargetCache,
) -> Result<(), LinkBinsError>
where
    Sys: FsReadToString + FsReadHead + FsWrite + FsSetExecutable + FsEnsureExecutableBits,
{
    // Not writing a `.ps1` is not enough to keep one out of the bin
    // dir: an install that did want one leaves it there, and
    // PowerShell keeps preferring it over the `.cmd` sibling. Delete
    // it up front, above the short-circuits below; they all return
    // without touching the Windows siblings.
    if !spec.windows.powershell {
        remove_stale_bin(&with_extension_appended(spec.shim_path, "ps1"))?;
    }

    let existing_shim = match read_or_create_shim::<Sys>(&spec, cache)? {
        ExistingShim::Written => return Ok(()),
        ExistingShim::Present(existing) => Some(existing),
        ExistingShim::Absent => None,
    };

    // pnpm's warm-install short-circuit: an existing symlink that
    // already resolves to a directly executable target can
    // stay regardless of `preferSymlinkedExecutables`, so a relink pass that doesn't
    // carry the setting (the injected-deps syncer's workspace-wide
    // relink, for one) leaves symlinked bins alone instead of
    // rewriting them into shims.
    if symlink_already_points_at(spec.shim_path, spec.target_path, spec.relocatable_root())
        && prepare_direct_target::<Sys>(&spec, cache)?
    {
        return Ok(());
    }

    // The node runtime binary is special: never wrap it in a shell
    // shim. The binary is symlinked on Unix and `node.exe` is
    // hardlinked on Windows.
    //
    // Two reasons this matters:
    //
    // 1. Parity. pnpm install in the same workspace symlinks `.bin/node`
    //    to the runtime binary; pacquet must do the same so the
    //    `same_global_virtual_store_layout_*` checks see the same
    //    dirent shape.
    // 2. Robustness against accidental shim-wrapping. The node binary
    //    itself has no shebang, but a prior bad install may leave a
    //    cmd-shim text file with `#!/bin/sh` at `<pkg>/bin/node`. If
    //    pacquet then cmd-shims that file, `search_script_runtime`
    //    parses the shebang as `prog: "/bin/sh"` and emits a shim
    //    whose target resolves to a non-existent path
    //    (`$basedir/../node/bin/../node/bin/node`, the `node` segment
    //    appears twice). A direct symlink / hardlink bypasses the
    //    parser entirely.
    if is_node_bin_name(spec.shim_path)
        && link_node_bin(spec.target_path, spec.shim_path, spec.relocatable_root())?
    {
        return Ok(());
    }

    // pnpm's `preferSymlinkedExecutables`: link the bin file directly
    // instead of wrapping it in a shell shim. Unix only, the Windows
    // half returns `false` so bins keep their shims there, like pnpm.
    // Stays below the node-runtime special case, which links `node`
    // regardless of the setting.
    if spec.options.prefer_symlinked_executables
        && cfg!(any(unix, target_os = "wasi"))
        && prepare_direct_target::<Sys>(&spec, cache)?
        && link_symlinked_executable::<Sys>(spec.target_path, spec.shim_path)?
    {
        return Ok(());
    }

    let runtime = spec.resolve_runtime::<Sys>(cache)?;
    let sh_body = spec.sh_body(runtime.as_ref())?;
    let windows_shims = windows_shim_bodies::<Sys>(&spec, runtime.as_ref());

    let current = existing_shim_is_current(existing_shim.as_deref(), &sh_body, &spec)
        && windows_shims_match::<Sys>(windows_shims.as_ref());
    if !current {
        replace_shims::<Sys>(spec.shim_path, &sh_body, windows_shims.as_ref())?;
    }

    chmod_tolerating_removal(spec.shim_path, Sys::ensure_executable)?;
    cache.ensure_target_executable_once::<Sys>(spec.probe_path, spec.installed_modules_dir())
}

fn prepare_direct_target<Sys>(
    spec: &ShimSpec<'_>,
    cache: &ShimTargetCache,
) -> Result<bool, LinkBinsError>
where
    Sys: FsReadHead + FsEnsureExecutableBits,
{
    cache.ensure_target_executable_once::<Sys>(spec.probe_path, spec.installed_modules_dir())?;
    // The node runtime is always a direct link on Unix, including a warm relink.
    Ok((cfg!(any(unix, target_os = "wasi")) && is_node_bin_name(spec.shim_path))
        || !target_requires_shim::<Sys>(spec.probe_path))
}

/// What occupies the shim path.
enum ExistingShim {
    /// Nothing did, and a fresh shim was written in place.
    Written,
    /// The shim path holds this content.
    Present(String),
    /// Nothing is there, and the fresh-write path did not apply.
    Absent,
}

/// Read whatever occupies the shim path, taking the fresh-write fast path when
/// nothing does.
///
/// One read feeds both paths: `NotFound` means nothing occupies the shim path,
/// so a fresh install skips every stale-entry probe; existing content feeds the
/// marker checks without a second read.
///
/// In a bin directory this run created, that read almost never finds
/// anything, so the write goes first and falls back to the read when it
/// fails; see [`FsCreateDirAll::create_dir_all_reporting`](crate::capabilities::FsCreateDirAll::create_dir_all_reporting) for what
/// makes it "almost". Trying the write first anywhere else would add a
/// failed create to every shim already in place, which is what an
/// ordinary reinstall is made of.
fn read_or_create_shim<Sys>(
    spec: &ShimSpec<'_>,
    cache: &ShimTargetCache,
) -> Result<ExistingShim, LinkBinsError>
where
    Sys: FsReadToString + FsReadHead + FsWrite + FsSetExecutable + FsEnsureExecutableBits,
{
    if spec.paths.bin_dir == DirCreation::Created
        && fresh_write_applies(spec)
        && write_shim_fresh::<Sys>(spec, cache)?
    {
        return Ok(ExistingShim::Written);
    }
    let error = match Sys::read_to_string(spec.shim_path) {
        Ok(existing) => return Ok(ExistingShim::Present(existing)),
        Err(error) => error,
    };
    let fresh = error.kind() == io::ErrorKind::NotFound
        && fresh_write_applies(spec)
        && write_shim_fresh::<Sys>(spec, cache)?;
    Ok(if fresh { ExistingShim::Written } else { ExistingShim::Absent })
}

/// Whether the shim is one [`write_shim_fresh`] can produce. The node
/// runtime is linked rather than shimmed, and
/// `preferSymlinkedExecutables` links every bin on Unix.
fn fresh_write_applies(spec: &ShimSpec<'_>) -> bool {
    !(is_node_bin_name(spec.shim_path)
        || (spec.options.prefer_symlinked_executables && cfg!(any(unix, target_os = "wasi"))))
}

/// The Windows sibling shims a write produces.
struct WindowsShims {
    cmd: CmdShim,
    powershell: Option<(PathBuf, String)>,
}

/// The `.cmd` sibling, together with the read of its path that laid its body
/// out, so that the byte comparison deciding on a rewrite needs no second read.
struct CmdShim {
    path: PathBuf,
    body: String,
    /// What `path` held when `body` was laid out, read for a shim that ends
    /// its batch before its target (see [`end_replaced_cmd_shim_batch`]).
    replaced: Option<String>,
}

/// Generate the Windows command and PowerShell siblings.
fn windows_shim_bodies<Sys: FsReadToString>(
    spec: &ShimSpec<'_>,
    runtime: Option<&ScriptRuntime>,
) -> Option<WindowsShims> {
    cfg!(windows).then(|| {
        let target = spec.windows_target();
        let cmd = cmd_shim::<Sys>(spec, &target, runtime);
        let powershell = spec.windows.powershell.then(|| {
            let ps1_path = with_extension_appended(spec.shim_path, "ps1");
            let ps1_body = generate_pwsh_shim_for_target(&target, runtime, spec.node_path);
            (ps1_path, ps1_body)
        });
        WindowsShims { cmd, powershell }
    })
}

/// The `.cmd` sibling of `spec`. A shim that ends its batch before its target
/// is laid out over what its path holds, so that cmd.exe, when it is still
/// running what was there, does not read on into the new shim. A `.cmd` that
/// cannot be read is replaced like a missing one.
fn cmd_shim<Sys: FsReadToString>(
    spec: &ShimSpec<'_>,
    target: &Path,
    runtime: Option<&ScriptRuntime>,
) -> CmdShim {
    let path = with_extension_appended(spec.shim_path, "cmd");
    let body =
        generate_cmd_shim_for_target(target, runtime, spec.node_path, spec.windows.cmd_batch);
    if spec.windows.cmd_batch == CmdShimBatch::Kept {
        return CmdShim { path, body, replaced: None };
    }
    match Sys::read_to_string(&path) {
        Ok(replaced) => {
            let body = end_replaced_cmd_shim_batch(&body, &replaced);
            CmdShim { path, body, replaced: Some(replaced) }
        }
        Err(_) => CmdShim { path, body, replaced: None },
    }
}

/// Whether the shim already on disk points at the right target.
///
/// The `.sh` flavor carries a `# cmd-shim-target=<path>` trailer that
/// [`is_shim_pointing_at`] reads. When a `NODE_PATH` block is expected the
/// marker alone cannot prove the shim carries the right (or any) block, so
/// byte equality is required. Relocatable shims also require equality so their
/// physical directory anchor is upgraded. The marker-only branch rejects a
/// stale `NODE_PATH` block when none is expected. The probe looks for the
/// exact export the block opens with, so a target path that merely mentions
/// `NODE_PATH` cannot force a rewrite.
///
/// The marker says nothing about the header, so the marker-only branch also
/// requires [`is_sh_shim_hardened`]. A shim an older version wrote still points
/// at the right target, and without that check an upgrade would leave a stale
/// header in place. [`is_sh_shim_basedir_anchor_current`] does the same for
/// the physical directory anchor, [`is_sh_shim_exec_current`] for the runtime,
/// and [`is_sh_shim_msys_cmd_switch_doubled`] for the `cmd` switch.
fn existing_shim_is_current(existing: Option<&str>, sh_body: &str, spec: &ShimSpec<'_>) -> bool {
    let Some(existing) = existing else {
        return false;
    };
    if spec.options.force
        || cfg!(target_family = "wasm")
        || !spec.node_path.is_empty()
        || spec.relocatable_root().is_some()
    {
        return existing == sh_body;
    }
    is_shim_pointing_at(existing, spec.shim_path, spec.target_path)
        && is_sh_shim_hardened(existing)
        && is_sh_shim_basedir_anchor_current(existing, sh_body)
        && is_sh_shim_exec_current(existing, sh_body)
        && !is_sh_shim_msys_cmd_switch_doubled(existing)
        && !existing.contains("export NODE_PATH=")
}

/// Whether every Windows sibling that should be present is present and
/// byte-identical to what would be written.
///
/// The `.cmd` and `.ps1` flavors carry no target marker, so they are compared
/// byte for byte. That catches stale or corrupted siblings an existence-only
/// check would let slip through: a manually-edited `.cmd` pointing at a stale
/// target, or a pacquet write with a different relative path. Generated bodies
/// are stable across pacquet versions (only the `<target>` segment moves), so
/// byte equality is a sound equivalence check.
fn windows_shims_match<Sys>(windows_shims: Option<&WindowsShims>) -> bool
where
    Sys: FsReadToString,
{
    let Some(shims) = windows_shims else {
        return true;
    };
    let cmd_ok = match &shims.cmd.replaced {
        Some(replaced) => *replaced == shims.cmd.body,
        None => matches!(
            Sys::read_to_string(&shims.cmd.path),
            Ok(existing) if existing == shims.cmd.body,
        ),
    };
    // A suppressed `.ps1` is already gone, so there is nothing left to compare.
    let ps1_ok = shims.powershell.as_ref().is_none_or(|(ps1_path, ps1_body)| {
        matches!(Sys::read_to_string(ps1_path), Ok(existing) if &existing == ps1_body)
    });
    cmd_ok && ps1_ok
}

/// Write every shim flavor, replacing whatever is there.
fn replace_shims<Sys>(
    shim_path: &Path,
    sh_body: &str,
    windows_shims: Option<&WindowsShims>,
) -> Result<(), LinkBinsError>
where
    Sys: FsWrite,
{
    replace_shim::<Sys>(shim_path, sh_body.as_bytes())?;
    let Some(shims) = windows_shims else {
        return Ok(());
    };
    replace_shim::<Sys>(&shims.cmd.path, shims.cmd.body.as_bytes())?;
    if let Some((ps1_path, ps1_body)) = &shims.powershell {
        replace_shim::<Sys>(ps1_path, ps1_body.as_bytes())?;
    }
    Ok(())
}

/// Create the shims at a path nothing occupies. The exclusive create
/// refuses any pre-existing dirent (a dangling symlink included) so no
/// removal or content probe is needed first. `Ok(false)` sends the
/// caller to the general path: the create lost a race, found a dirent
/// after all, or `Sys` doesn't support exclusive creation.
fn write_shim_fresh<Sys>(
    spec: &ShimSpec<'_>,
    cache: &ShimTargetCache,
) -> Result<bool, LinkBinsError>
where
    Sys: FsReadToString + FsReadHead + FsWrite + FsSetExecutable + FsEnsureExecutableBits,
{
    let &ShimSpec { probe_path, shim_path, .. } = spec;
    let runtime = spec.resolve_runtime::<Sys>(cache)?;
    let sh_body = spec.sh_body(runtime.as_ref())?;
    // Any failure (a lost race, a dangling symlink squatting on the
    // path, a `Sys` without exclusive creation) goes to the general
    // path, whose replacement is atomic. No content is ever read back
    // through the path here: a read would follow a raced symlink.
    if Sys::write_new(shim_path, sh_body.as_bytes()).is_err() {
        return Ok(false);
    }
    // The Windows siblings keep the replace shape: a missing
    // canonical shim proves nothing about `.cmd`/`.ps1` leftovers.
    if let Some(shims) = windows_shim_bodies::<Sys>(spec, runtime.as_ref()) {
        replace_shim::<Sys>(&shims.cmd.path, shims.cmd.body.as_bytes())?;
        if let Some((ps1_path, ps1_body)) = &shims.powershell {
            replace_shim::<Sys>(ps1_path, ps1_body.as_bytes())?;
        }
    }
    chmod_tolerating_removal(shim_path, Sys::set_executable)?;
    cache.ensure_target_executable_once::<Sys>(probe_path, spec.installed_modules_dir())?;
    Ok(true)
}

/// Replace whatever occupies `path` with a fresh regular file holding
/// `bytes`, atomically where `Sys` supports it (see
/// [`FsWrite::write_replace`]): no reader observes a torn shim,
/// concurrent installers writing the equivalent shim converge on
/// last-writer-wins, and a symlink planted at the path (the classic
/// unlink/symlink race in a shared or writable bin dir) is replaced as
/// a dirent, never followed. A `Sys` without atomic replacement (the DI
/// fakes' default) keeps the remove-then-write.
fn replace_shim<Sys: FsWrite>(path: &Path, bytes: &[u8]) -> Result<(), LinkBinsError> {
    match Sys::write_replace(path, bytes) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            remove_stale_bin(path)?;
            Sys::write(path, bytes)
                .map_err(|error| LinkBinsError::WriteShim { path: path.to_path_buf(), error })
        }
        Err(error) => Err(LinkBinsError::WriteShim { path: path.to_path_buf(), error }),
    }
}

/// Remove an existing dirent at `path`, swallowing `NotFound`. Used by
/// [`link_node_bin`] to clear any prior shim / symlink / hardlink
/// before laying down the new one. Any other IO error (`PermissionDenied`,
/// EROFS, `AppArmor` deny, ...) surfaces as [`LinkBinsError::RemoveStaleBin`]
/// so a real failure isn't hidden behind a silent skip.
pub(super) fn remove_stale_bin(path: &Path) -> Result<(), LinkBinsError> {
    remove_if_exists(path)
        .map_err(|error| LinkBinsError::RemoveStaleBin { path: path.to_path_buf(), error })
}

/// Append `<ext>` to `path` as a *new* extension segment (`foo` becomes
/// `foo.cmd`), regardless of any existing extension. `Path::with_extension`
/// would *replace* the existing extension, which is wrong for our case.
/// The bin name `tsc` keeps its own `tsc` and gains a sibling `tsc.cmd`,
/// rather than turning into `tsc.cmd` and losing the original `.sh` flavor.
pub(super) fn with_extension_appended(path: &Path, ext: &str) -> PathBuf {
    let mut result = path.as_os_str().to_owned();
    result.push(".");
    result.push(ext);
    result.into()
}

/// Remove a bin shim previously written by [`link_bins_of_packages`](super::link_bins_of_packages).
///
/// Deletes `<name>`, plus the `<name>.ps1`, `<name>.cmd`, and `<name>.exe`
/// flavors on Windows, and what records a `<name>.exe`; just
/// `<name>` elsewhere. The `<name>.exe` flavor
/// matters because the `node` runtime bin is linked as `<name>.exe` by the
/// linker's node special-case, so without this a `node.exe` would survive
/// `remove -g` / `update -g` and stay reachable on `PATH`. A missing file is
/// not an error (rimraf-style).
pub fn remove_bin(bin_path: &Path) -> io::Result<()> {
    remove_if_exists(bin_path)?;
    if cfg!(windows) {
        remove_if_exists(&with_extension_appended(bin_path, "ps1"))?;
        remove_if_exists(&with_extension_appended(bin_path, "cmd"))?;
        remove_executable(bin_path)?;
    }
    Ok(())
}

/// Remove `<name>.exe` and what records it. A recorded one that is in use
/// stays, with its record, and is not an error.
fn remove_executable(bin_path: &Path) -> io::Result<()> {
    use super::native_executable::{
        has_record,
        record_file_names,
        remove_unless_in_use,
    };
    let executable = with_extension_appended(bin_path, "exe");
    let Some((bin_dir, name)) = bin_path
        .parent()
        .zip(bin_path.file_name().and_then(|name| name.to_str()))
    else {
        return remove_if_exists(&executable);
    };
    if !has_record(bin_dir, name) {
        return remove_if_exists(&executable);
    }
    if remove_unless_in_use(&executable) {
        for record in record_file_names(name) {
            remove_if_exists(&bin_dir.join(record))?;
        }
    }
    Ok(())
}

pub(super) fn remove_if_exists(path: &Path) -> io::Result<()> {
    match pnpm_fs::remove_file_with_retry(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
