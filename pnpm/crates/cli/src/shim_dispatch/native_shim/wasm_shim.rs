use std::io;

#[cfg(target_os = "wasi")]
use std::path::Path;

fn launcher_script(node: &str, runtime: &str, artifact: &str) -> io::Result<String> {
    if node
        .chars()
        .any(|character| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WASI host Node executable path contains a line terminator",
        ));
    }
    let node = pnpm_cmd_shim::sh_single_quote(node);
    let runtime = serde_json::to_string(runtime).map_err(io::Error::other)?;
    let artifact = serde_json::to_string(artifact).map_err(io::Error::other)?;
    Ok(format!(
        r#"#!/bin/sh
':' //; exec {node} "$0" "$@"
;(async () => {{
  const {{ pathToFileURL }} = await import('node:url');
  const {{ runWasm }} = await import(pathToFileURL({runtime}).href);
  process.exitCode = await runWasm({artifact}, {{
    args: process.argv.slice(1), executable: process.argv[1]
  }});
}})().catch(error => {{ console.error(error); process.exitCode = 1; }});
"#,
    ))
}

#[cfg(target_os = "wasi")]
pub(super) fn publish(_source: &Path, executable: &Path) -> io::Result<()> {
    pnpm_cmd_shim::replace_script(current_launcher_script()?.as_bytes(), executable)
}

/// Whether `executable` is the launcher [`publish`] would write, and can run.
#[cfg(target_os = "wasi")]
pub(super) fn is_published_from(_source: &Path, executable: &Path) -> io::Result<bool> {
    match std::fs::read(executable) {
        Ok(published) => Ok(published == current_launcher_script()?.as_bytes()
            && pnpm_fs::executable_access(executable).is_ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "wasi")]
fn current_launcher_script() -> io::Result<String> {
    let node = std::env::var("PNPM_WASM_NODE").map_err(io::Error::other)?;
    let runtime = std::env::var("PNPM_WASM_RUNTIME").map_err(io::Error::other)?;
    let artifact = std::env::var("PNPM_WASM_ARTIFACT").map_err(io::Error::other)?;
    launcher_script(&node, &runtime, &artifact)
}

#[cfg(test)]
mod tests;
