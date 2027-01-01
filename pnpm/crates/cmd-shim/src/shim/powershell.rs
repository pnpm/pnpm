use super::{
    NodePathEnvVar,
    ScriptRuntime,
    normalize_node_path_env_var,
    pwsh_quote,
    quoting::pwsh_escape_double_quoted,
    shebang_env::{
        runtime_env,
        write_pwsh_env_end,
        write_pwsh_env_start,
    },
    shim_relative_target,
};
use std::path::Path;

/// Generate the cross-shell PowerShell `.ps1` shim contents for
/// `target_path`, minus the `prependToPath`/`nodeExecPath`/`progArgs`
/// branches we don't use. `node_path` entries (empty for a plain shim)
/// become the cmd-shim `NODE_PATH` set/restore blocks. The shim
/// self-detects Windows vs. POSIX-ish pwsh and adjusts the executable
/// suffix (and `NODE_PATH` flavor) accordingly.
#[must_use]
pub fn generate_pwsh_shim(
    target_path: &Path,
    shim_path: &Path,
    runtime: Option<&ScriptRuntime>,
    node_path: &[String],
) -> String {
    generate_pwsh_shim_for_target(&shim_relative_target(target_path, shim_path), runtime, node_path)
}

pub(crate) fn generate_pwsh_shim_for_target(
    target: &Path,
    runtime: Option<&ScriptRuntime>,
    node_path: &[String],
) -> String {
    let quoted_target = quoted_pwsh_target(target);

    use std::fmt::Write;
    let node_path_header = pwsh_node_path_header(node_path);
    let restore_node_path = node_path_header.is_some().then_some("$env:NODE_PATH=$env_node_path");
    let mut pwsh = String::from(PWSH_SHIM_BASEDIR);
    write_pwsh_env_start(&mut pwsh, runtime_env(runtime));
    pwsh.push_str(node_path_header.as_deref().unwrap_or(PWSH_SHIM_HEADER));

    match runtime {
        Some(ScriptRuntime { prog: Some(prog), args, .. }) => {
            let suffix = if super::sh::strip_exe_suffix(prog).is_some() { "" } else { "$exe" };
            let prog = pwsh_escape_double_quoted(prog);
            let long_prog = format!(r#""$basedir/{prog}{suffix}""#);
            let prog_quoted = format!(r#""{prog}{suffix}""#);
            writeln!(pwsh).unwrap();
            writeln!(pwsh, "$ret=0").unwrap();
            writeln!(pwsh, "if (Test-Path {long_prog}) {{").unwrap();
            write_pwsh_invocation(
                &mut pwsh,
                &format!("{long_prog} {args} {quoted_target} $args"),
                "  ",
            );
            writeln!(pwsh, "  $ret=$LASTEXITCODE").unwrap();
            writeln!(pwsh, "}} else {{").unwrap();
            write_pwsh_invocation(
                &mut pwsh,
                &format!("{prog_quoted} {args} {quoted_target} $args"),
                "  ",
            );
            writeln!(pwsh, "  $ret=$LASTEXITCODE").unwrap();
            writeln!(pwsh, "}}").unwrap();
            write_pwsh_exit(&mut pwsh, restore_node_path, "$ret");
        }
        runtime_opt => {
            let args = runtime_opt.map_or("", |runtime| runtime.args.as_str());
            writeln!(pwsh).unwrap();
            write_pwsh_invocation(&mut pwsh, &format!("{quoted_target} {args} $args"), "");
            write_pwsh_exit(&mut pwsh, restore_node_path, "$LASTEXITCODE");
        }
    }
    write_pwsh_env_end(&mut pwsh, runtime_env(runtime), restore_node_path);

    with_utf8_bom(pwsh, cfg!(windows))
}

/// Windows PowerShell 5.1 decodes a script without a byte order mark using the
/// ANSI code page, so non-ASCII text in a shim generated on Windows
/// (`windows_host`) needs a UTF-8 BOM. Elsewhere the shebang has to stay at
/// the start of the file.
pub(super) fn with_utf8_bom(pwsh: String, windows_host: bool) -> String {
    if !windows_host || pwsh.is_ascii() { pwsh } else { format!("\u{FEFF}{pwsh}") }
}

fn write_pwsh_invocation(pwsh: &mut String, command: &str, indent: &str) {
    use std::fmt::Write;
    writeln!(pwsh, "{indent}# Support pipeline input").unwrap();
    writeln!(pwsh, "{indent}if ($MyInvocation.ExpectingInput) {{").unwrap();
    writeln!(pwsh, "{indent}  $input | & {command}").unwrap();
    writeln!(pwsh, "{indent}}} else {{").unwrap();
    writeln!(pwsh, "{indent}  & {command}").unwrap();
    writeln!(pwsh, "{indent}}}").unwrap();
}

fn write_pwsh_exit(pwsh: &mut String, restore_node_path: Option<&str>, exit_code: &str) {
    use std::fmt::Write;
    if let Some(restore) = restore_node_path {
        writeln!(pwsh, "{restore}").unwrap();
    }
    writeln!(pwsh, "exit {exit_code}").unwrap();
}

fn quoted_pwsh_target(target: &Path) -> String {
    let sh_target = target.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    if target.is_absolute() {
        pwsh_quote(&sh_target)
    } else {
        format!(r#""$basedir/{}""#, pwsh_escape_double_quoted(&sh_target))
    }
}

/// [`PWSH_SHIM_HEADER`] that also exports `NODE_PATH`, when there is one to
/// export.
fn pwsh_node_path_header(node_path: &[String]) -> Option<String> {
    let NodePathEnvVar {
        win32: win32_node_path,
        posix: posix_node_path,
    } = normalize_node_path_env_var(node_path, cfg!(windows));
    (!win32_node_path.is_empty()).then(|| {
        let win32_node_path = pwsh_escape_double_quoted(&win32_node_path);
        let posix_node_path = pwsh_escape_double_quoted(&posix_node_path);
        format!(
            "\n$exe=\"\"\n$pathsep=\":\"\n$env_node_path=$env:NODE_PATH\n$new_node_path=\"{win32_node_path}\"\nif ($PSVersionTable.PSVersion -lt \"6.0\" -or $IsWindows) {{\n  # Fix case when both the Windows and Linux builds of Node\n  # are installed in the same directory\n  $exe=\".exe\"\n  $pathsep=\";\"\n}} else {{\n  $new_node_path=\"{posix_node_path}\"\n}}\nif ([string]::IsNullOrEmpty($env_node_path)) {{\n  $env:NODE_PATH=$new_node_path\n}} else {{\n  $env:NODE_PATH=\"$new_node_path$pathsep$env_node_path\"\n}}",
        )
    })
}

/// The first lines of a `.ps1` shim.
const PWSH_SHIM_BASEDIR: &str = r"#!/usr/bin/env pwsh
$basedir=Split-Path $MyInvocation.MyCommand.Definition -Parent
";

/// Sets up `$exe`.
const PWSH_SHIM_HEADER: &str = r#"
$exe=""
if ($PSVersionTable.PSVersion -lt "6.0" -or $IsWindows) {
  # Fix case when both the Windows and Linux builds of Node
  # are installed in the same directory
  $exe=".exe"
}"#;
