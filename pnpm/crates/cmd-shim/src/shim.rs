pub use pnpm_package_manifest::{
    EnvAssignment,
    ScriptRuntime,
    extension_program,
    parse_shebang,
    parse_shebang_from_bytes,
};
pub use pnpm_shell_quote::{
    cmd_escape,
    sh_single_quote,
};
pub use powershell::generate_pwsh_shim;
pub(crate) use powershell::generate_pwsh_shim_for_target;
pub use quoting::pwsh_quote;
pub(crate) use relocatable::{
    is_relocatable_shim,
    is_within_root,
};
pub(crate) use replaced_batch::JUMP_OVER;
pub use replaced_batch::end_replaced_cmd_shim_batch;
pub use sh::{
    generate_sh_shim,
    is_sh_shim_hardened,
    is_sh_shim_msys_cmd_switch_doubled,
    is_shim_pointing_at,
};
pub use sh_anchored_target::is_sh_shim_basedir_anchor_current;
pub use sh_exec_lines::is_sh_shim_exec_current;
#[cfg(any(all(test, unix), target_family = "wasm"))]
pub(crate) use wasm::generate_wasm_shim;
#[cfg(any(all(test, unix), target_family = "wasm"))]
mod wasm;

use crate::capabilities::FsReadHead;
use pnpm_package_manifest::infer_script_runtime_from_shebang;
use sh::with_exe_suffix;
use shebang_env::{
    for_windows_host,
    is_env_sh_exportable,
    names_interpreter,
    runtime_env,
    write_cmd_env,
};
use std::{
    fmt::Write as _,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The line a JavaScript launcher written by a WebAssembly build starts with.
pub(crate) const WASM_SHIM_SHEBANG: &str = "#!/usr/bin/env node\n";

/// Starts the line that holds the configuration of a JavaScript launcher.
pub(crate) const WASM_SHIM_MARKER: &str = "// pnpm-wasm-shim=";

/// Read up to 512 bytes of `path` and infer the runtime.
///
/// `NotFound` reading the file degrades to `Ok(None)` so a missing-bin race
/// doesn't fail the whole install. Other IO errors propagate, since pacquet
/// has already verified the bin path resolves under the package root by
/// this point and a real failure deserves to surface.
pub fn search_script_runtime<Sys: FsReadHead>(path: &Path) -> io::Result<Option<ScriptRuntime>> {
    let runtime_from_shebang = read_shebang::<Sys>(path)?;
    Ok(infer_script_runtime_from_shebang(path, runtime_from_shebang))
}

/// [`search_script_runtime`] for a runtime that a shim will embed. A shebang
/// that fails [`ScriptRuntime::is_shell_safe`], or that sets a variable the sh
/// shim cannot export, counts as absent, so the runtime comes from the
/// extension, or the file runs directly.
pub fn search_shim_script_runtime<Sys: FsReadHead>(
    path: &Path,
) -> io::Result<Option<ScriptRuntime>> {
    let runtime_from_shebang = read_shebang::<Sys>(path)?
        .filter(ScriptRuntime::is_shell_safe)
        .filter(|runtime| is_env_sh_exportable(&runtime.env));
    Ok(infer_script_runtime_from_shebang(path, runtime_from_shebang))
}

fn read_shebang<Sys: FsReadHead>(path: &Path) -> io::Result<Option<ScriptRuntime>> {
    let mut buffer = [0u8; 512];
    let read = match read_head_filled::<Sys>(path, &mut buffer) {
        Ok(read) => read,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let head = &buffer[..read];
    if read == buffer.len() && !head.contains(&b'\n') {
        // The end of the line is missing, and the last word may be cut short.
        return Ok(None);
    }
    let runtime = parse_shebang_from_bytes(head).filter(names_interpreter);
    Ok(if cfg!(windows) { runtime.map(for_windows_host) } else { runtime })
}

/// Read up to `buf.len()` bytes from `path` into `buf`, looping over
/// the [`FsReadHead`] capability until either the buffer is full or
/// the underlying read returns 0 (EOF). Returns the number of bytes
/// actually filled (which can be `< buf.len()` for a short file).
///
/// [`FsReadHead::read_head`] mirrors a single `read(2)` syscall, which
/// POSIX permits to return short. This loop collects short reads so
/// the shebang parser sees a complete view of the head of the file
/// even on pseudo-fs paths (`/proc`, `/sys`, FUSE, ...) where short
/// reads are common. On regular files at offset 0 the underlying
/// `read` returns the whole prefix in one syscall, so the loop adds
/// no extra syscalls in the hot path. The cost is one extra branch.
pub fn read_head_filled<Sys: FsReadHead>(path: &Path, buf: &mut [u8]) -> io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match Sys::read_head(path, total as u64, &mut buf[total..])? {
            0 => break, // EOF
            n => total += n,
        }
    }
    Ok(total)
}

/// Render `node_path` entries into the platform variants cmd-shim's
/// `normalizePathEnvVar` produces: `win32` joins with `;` and
/// backslashes, `posix` joins with `:` and forward slashes. When the shim
/// is generated on Windows (`windows_host`), the posix form additionally
/// maps a drive prefix to WSL's mount (`C:` → `/mnt/c`). Shells under
/// Cygwin and MSYS read the `win32` form instead, which the shim picks at
/// run time, so the rendering doesn't depend on the installing shell. On
/// Unix the entries pass through unchanged.
struct NodePathEnvVar {
    win32: String,
    posix: String,
}

fn normalize_node_path_env_var(node_path: &[String], windows_host: bool) -> NodePathEnvVar {
    let mut win32 = String::new();
    let mut posix = String::new();
    for entry in node_path {
        let entry_win32 = entry.replace('/', r"\");
        let entry_posix = if windows_host { windows_entry_to_posix(entry) } else { entry.clone() };
        if !win32.is_empty() {
            win32.push(';');
        }
        win32.push_str(&entry_win32);
        if !posix.is_empty() {
            posix.push(':');
        }
        posix.push_str(&entry_posix);
    }
    NodePathEnvVar { win32, posix }
}

/// cmd-shim's Windows-host posix rendering: flip backslashes and map a
/// leading drive letter under WSL's `/mnt`.
fn windows_entry_to_posix(entry: &str) -> String {
    let flipped = entry.replace('\\', "/");
    let Some((drive, rest)) = flipped.split_once(':') else {
        return flipped;
    };
    if drive.is_empty() || drive.contains('/') {
        return flipped;
    }
    format!("/mnt/{}{rest}", drive.to_lowercase())
}

/// Generate the Windows `.cmd` shim contents for `target_path`. Pacquet
/// skips the `prependToPath`/`nodeExecPath`/`progArgs` features; only
/// `nodePath` (the `NODE_PATH` block) is supported beyond the "plain"
/// cmd shim.
///
/// CRLF line endings are part of the on-disk contract for `.cmd` files
/// on Windows, so the template uses literal `\r\n`.
#[must_use]
pub fn generate_cmd_shim(
    target_path: &Path,
    shim_path: &Path,
    runtime: Option<&ScriptRuntime>,
    node_path: &[String],
    batch: CmdShimBatch,
) -> String {
    generate_cmd_shim_for_target(
        &shim_relative_target(target_path, shim_path),
        runtime,
        node_path,
        batch,
    )
}

pub(crate) fn generate_cmd_shim_for_target(
    target: &Path,
    runtime: Option<&ScriptRuntime>,
    node_path: &[String],
    batch: CmdShimBatch,
) -> String {
    let cmd_target = cmd_escape(&target.to_string_lossy().replace('/', r"\"));
    let quoted_target = if target.is_absolute() {
        format!(r#""{cmd_target}""#)
    } else {
        format!(r#""%~dp0\{cmd_target}""#)
    };

    let runs_target_directly = runtime.is_none_or(|runtime| runtime.prog.is_none());
    if batch == CmdShimBatch::EndedBeforeTarget && runs_target_directly {
        let args = runtime.map_or_default(|runtime| cmd_escape(&runtime.args));
        return generate_batchless_cmd_shim(&quoted_target, &args);
    }

    let mut cmd = String::from("@SETLOCAL\r\n");
    if cmd_target.contains('!') {
        cmd.push_str("@SETLOCAL DisableDelayedExpansion\r\n");
    }

    write_cmd_env(&mut cmd, runtime_env(runtime));
    write_cmd_node_path(&mut cmd, node_path);

    match runtime {
        Some(ScriptRuntime { prog: Some(prog), args, .. }) => {
            let prog = cmd_escape(prog);
            let args = cmd_escape(args);
            let long_prog = format!(r#""%~dp0\{}""#, with_exe_suffix(&prog, ".exe"));
            writeln!(
                cmd,
                "@IF EXIST {long_prog} (\r\n  {long_prog} {args} {quoted_target} %*\r\n) ELSE (\r\n  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n  {prog} {args} {quoted_target} %*\r\n)\r",
            )
            .unwrap();
        }
        runtime_opt => {
            let args = runtime_opt.map_or_default(|runtime| cmd_escape(&runtime.args));
            writeln!(cmd, "@{quoted_target} {args} %*\r").unwrap();
        }
    }

    with_utf8_codepage(cmd)
}

fn write_cmd_node_path(cmd: &mut String, node_path: &[String]) {
    let cmd_node_path = cmd_escape(&normalize_node_path_env_var(node_path, cfg!(windows)).win32);
    if !cmd_node_path.is_empty() {
        write!(
            cmd,
            "@IF NOT DEFINED NODE_PATH (\r\n  @SET \"NODE_PATH={cmd_node_path}\"\r\n) ELSE (\r\n  @SET \"NODE_PATH={cmd_node_path};%NODE_PATH%\"\r\n)\r\n",
        )
        .unwrap();
    }
}

/// Whether a `.cmd` shim's batch context is still active while its target
/// runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdShimBatch {
    /// The target runs as a command of the batch file, as in cmd-shim.
    Kept,
    /// The shim ends its batch context before the target starts, so when
    /// Ctrl+C stops the target, cmd.exe has no batch job left to ask
    /// `Terminate batch job (Y/N)?` about.
    ///
    /// The `SETLOCAL` scope ends with the batch context, so such a shim sets no
    /// `NODE_PATH`. A target run through an interpreter keeps
    /// [`Kept`](Self::Kept), because its interpreter lookup sets `PATHEXT`,
    /// which would then leak into an interactive cmd.exe session.
    EndedBeforeTarget,
}

/// The [`CmdShimBatch::EndedBeforeTarget`] form of a shim that runs
/// `quoted_target` directly.
///
/// A `GOTO` to a missing label ends the batch context, yet cmd.exe still runs
/// the rest of the line it has already parsed, in command-line context. Percent
/// expansion happened during that parse, so the target path and `%*` are in
/// place.
///
/// An interactive cmd.exe adds the batch command to the window title and
/// restores the title when the batch ends. This exit skips the restore, so the
/// title would grow with every call. The shim resets it to `%COMSPEC%` when
/// cmd.exe is interactive, that is, when its command line has no `/c`. Under
/// `/c`, as when PowerShell runs a `.cmd`, cmd.exe leaves the title alone, and
/// so does the shim. `=` ends an `IF` operand, so the substitution goes through
/// a variable before the comparison.
///
/// A non-ASCII target needs the UTF-8 code page while cmd.exe reads the line,
/// and the line restores the caller's code page itself, since nothing after it
/// runs.
fn generate_batchless_cmd_shim(quoted_target: &str, args: &str) -> String {
    // The target runs after GOTO restores the caller's delayed-expansion mode.
    // Percent expansion supplies the caret only when that mode will consume it.
    let (escape_setup, target_command) = if quoted_target.contains('!') {
        let target = quoted_target.replace('^', "%_PNPM_ESC%^").replace('!', "%_PNPM_ESC%!");
        (
            "@IF \"!\"==\"\" (SET \"_PNPM_ESC=^\") ELSE SET \"_PNPM_ESC=\"\r\n@SETLOCAL DisableDelayedExpansion\r\n",
            format!("{target} {args} %*"),
        )
    } else {
        ("", format!("{quoted_target} {args} %*"))
    };
    let restore_codepage = if target_command.is_ascii() {
        ""
    } else {
        r#"(IF NOT "%_PNPM_CODEPAGE%"=="" "%SystemRoot%\System32\mode.com" con cp select=%_PNPM_CODEPAGE: =% >NUL) & "#
    };
    let mut cmd = format!(
        "@SETLOCAL\r\n\
         {escape_setup}@SET \"_PNPM_RESTORE_TITLE=\"\r\n\
         @SETLOCAL EnableDelayedExpansion\r\n\
         @SET \"_PNPM_CMDLINE=!CMDCMDLINE:/c=!\"\r\n\
         @IF \"!_PNPM_CMDLINE!\"==\"!CMDCMDLINE!\" (ENDLOCAL & SET \"_PNPM_RESTORE_TITLE=1\") ELSE ENDLOCAL\r\n\
         {BATCH_END}(IF \"%_PNPM_RESTORE_TITLE%\"==\"1\" TITLE %COMSPEC%) & {restore_codepage}{target_command}\r\n",
    );
    if !cmd.is_ascii() {
        insert_utf8_codepage_switch(&mut cmd);
    }
    cmd
}

/// The start of the line that ends a [`CmdShimBatch::EndedBeforeTarget`]
/// shim's batch and runs its target.
const BATCH_END: &str = "@GOTO #_undefined_# 2>NUL || ";

/// What a [`CmdShimBatch::Kept`] shim runs after its target when it switched
/// the code page: the restore, with the target's exit code carried past it.
const CODEPAGE_RESTORE_TRAILER: &str = "@SET \"_PNPM_EXIT_CODE=%ERRORLEVEL%\"\r\n\
    @IF DEFINED _PNPM_CODEPAGE @\"%SystemRoot%\\System32\\mode.com\" con cp select=%_PNPM_CODEPAGE: =% >NUL\r\n\
    @EXIT /B %_PNPM_EXIT_CODE%\r\n";

fn with_utf8_codepage(mut cmd: String) -> String {
    if !cmd.is_ascii() {
        insert_utf8_codepage_switch(&mut cmd);
        cmd.push_str(CODEPAGE_RESTORE_TRAILER);
    }
    cmd
}

/// Save the caller's code page and switch to UTF-8, right after the shim's
/// leading `@SETLOCAL`, so cmd.exe reads the non-ASCII lines that follow
/// correctly.
fn insert_utf8_codepage_switch(cmd: &mut String) {
    cmd.insert_str(
        "@SETLOCAL\r\n".len(),
        "@SET \"_PNPM_CODEPAGE=\"\r\n\
         @FOR /F \"tokens=2 delims=:\" %%a IN ('\"%SystemRoot%\\System32\\mode.com\" con cp') DO @SET \"_PNPM_CODEPAGE=%%a\"\r\n\
         @\"%SystemRoot%\\System32\\mode.com\" con cp select=65001 >NUL\r\n\
         @SET \"ERRORLEVEL=\"\r\n",
    );
}

pub(crate) fn shim_relative_target(target_path: &Path, shim_path: &Path) -> PathBuf {
    let shim_dir = shim_path.parent().unwrap_or_else(|| Path::new(""));
    relative_path_from(shim_dir, target_path)
}

/// [`shim_relative_target`] with `/` separators. A target on another drive
/// or UNC share stays absolute, which the sh-shim generator handles via its
/// `is_absolute` guard on the result.
fn relative_target(target_path: &Path, shim_path: &Path) -> String {
    let rel = shim_relative_target(target_path, shim_path);
    let rel = rel.to_string_lossy();
    if cfg!(windows) { rel.replace('\\', "/") } else { rel.into_owned() }
}

/// [`pnpm_fs::relative_path`], spelled `.` when `from` and `to` are the same
/// directory so a generator can join it to the shim's directory.
fn relative_path_from(from: &Path, to: &Path) -> PathBuf {
    let relative = pnpm_fs::relative_path(from, to);
    if relative.as_os_str().is_empty() { PathBuf::from(".") } else { relative }
}

#[cfg(test)]
mod tests;

mod powershell;

mod quoting;

mod relocatable;

mod replaced_batch;

mod sh_anchored_target;

mod sh_exec_lines;

mod sh;

mod shebang_env;
