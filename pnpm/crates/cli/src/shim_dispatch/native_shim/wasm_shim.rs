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
    let node = std::env::var("PNPM_WASM_NODE").map_err(io::Error::other)?;
    let runtime = std::env::var("PNPM_WASM_RUNTIME").map_err(io::Error::other)?;
    let artifact = std::env::var("PNPM_WASM_ARTIFACT").map_err(io::Error::other)?;
    let script = launcher_script(&node, &runtime, &artifact)?;
    pnpm_cmd_shim::replace_script(script.as_bytes(), executable)
}

#[cfg(test)]
mod tests;
