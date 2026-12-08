use super::cmd_shim;
use std::fs;

#[test]
fn the_cmd_sibling_ends_its_batch_and_runs_pnpx_as_dlx() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir
        .path()
        .join("engine")
        .join("pnpm.exe");

    let (path, pnpm) = cmd_shim(dir.path(), "pnpm", &engine);
    let (_, pnx) = cmd_shim(dir.path(), "pnx", &engine);

    assert_eq!(path, dir.path().join("pnpm.cmd"));
    assert!(pnpm.contains("@GOTO #_undefined_# 2>NUL || "), "{pnpm}");
    assert!(pnpm.contains(r#"pnpm.exe"  %*"#), "{pnpm}");
    assert!(pnx.contains(r#"pnpm.exe" dlx %*"#), "{pnx}");
}

/// A `pnpm.cmd` from pnpm 12.8 or older keeps its batch while pnpm runs, so
/// the sibling is laid out to end that batch where cmd.exe reads on.
#[test]
fn the_cmd_sibling_ends_the_batch_of_the_cmd_it_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let engine = dir
        .path()
        .join("engine")
        .join("pnpm.exe");
    fs::write(dir.path().join("pnpm.cmd"), "@SETLOCAL\r\n@\"%~dp0\\old\\pnpm.exe\"  %*\r\n")
        .unwrap();

    let (_, body) = cmd_shim(dir.path(), "pnpm", &engine);

    assert!(body.starts_with("@GOTO :pnpm\r\n"), "{body}");
    assert!(body.contains("@EXIT /B %ERRORLEVEL%\r\n:pnpm\r\n"), "{body}");
}
