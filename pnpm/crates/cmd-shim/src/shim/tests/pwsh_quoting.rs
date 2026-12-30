use super::super::{
    ScriptRuntime,
    generate_pwsh_shim,
    quoting::pwsh_escape_double_quoted,
};
use command_extra::CommandExtra;
use std::{
    fs,
    path::Path,
    process::Command,
};
use tempfile::tempdir;

#[test]
fn pwsh_escape_double_quoted_escapes_expansion_and_quotes() {
    assert_eq!(pwsh_escape_double_quoted("plain/cli.js"), "plain/cli.js");
    assert_eq!(pwsh_escape_double_quoted(r#"a$b`c"d"#), r#"a`$b``c`"d"#);
    assert_eq!(pwsh_escape_double_quoted("“x”„"), "`“x`”`„");
}

#[test]
fn pwsh_shim_escapes_relative_target_prog_and_node_path() {
    let runtime =
        ScriptRuntime { env: Vec::new(), prog: Some("bin$x/node".into()), args: String::new() };
    let body = generate_pwsh_shim(
        Path::new(r#"/proj/pkg/bin/cli$tool`a".js"#),
        Path::new("/proj/.bin/cli.ps1"),
        Some(&runtime),
        &["/proj/$dir/node_modules".to_string()],
    );
    eprintln!("SHIM:\n{body}\n");
    assert!(body.contains(r#""$basedir/../pkg/bin/cli`$tool``a`".js""#));
    assert!(body.contains(r#"Test-Path "$basedir/bin`$x/node$exe""#));
    assert!(body.contains(r#"& "bin`$x/node$exe" "#));
    assert!(body.contains("`$dir"));
    assert!(!body.contains("/$dir"));
}

#[test]
#[cfg_attr(not(windows), ignore = "requires Windows PowerShell 5.1")]
fn pwsh_shim_runs_target_with_expansion_characters_under_windows_powershell() {
    let root = tempdir().unwrap();
    let target_dir = root.path().join("pkg$dir`x");
    fs::create_dir(&target_dir).unwrap();
    let target = target_dir.join("cli$tool.js");
    fs::write(&target, "console.log(process.env.NODE_PATH.split(require('path').delimiter)[0])\n")
        .unwrap();
    let node_path = target_dir
        .join("node_modules")
        .to_string_lossy()
        .into_owned();
    let runtime = ScriptRuntime { env: Vec::new(), prog: Some("node".into()), args: String::new() };
    let shim = root.path().join("shim.ps1");
    fs::write(
        &shim,
        generate_pwsh_shim(&target, &shim, Some(&runtime), std::slice::from_ref(&node_path)),
    )
    .unwrap();

    let output = Command::new("powershell.exe")
        .with_args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .with_arg(&shim)
        .output()
        .unwrap();
    eprintln!("{output:?}");
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim_end(), node_path);
}
