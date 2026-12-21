use std::io;

#[cfg(target_os = "wasi")]
use std::path::Path;

fn launcher_script(node: &str, runtime: &str, artifact: &str) -> io::Result<String> {
    let runtime = serde_json::to_string(runtime).map_err(io::Error::other)?;
    let artifact = serde_json::to_string(artifact).map_err(io::Error::other)?;
    Ok(format!(
        r"#!{node}
(async () => {{
  const {{ pathToFileURL }} = await import('node:url');
  const {{ runWasm }} = await import(pathToFileURL({runtime}).href);
  process.exitCode = await runWasm({artifact}, {{
    args: process.argv.slice(1), executable: process.argv[1]
  }});
}})().catch(error => {{ console.error(error); process.exitCode = 1; }});
"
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
mod tests {
    use super::launcher_script;

    #[test]
    fn launcher_uses_the_host_node_executable() {
        let script = launcher_script(
            "/opt/node/bin/node",
            "/opt/pnpm/wasm/run.mjs",
            "/opt/pnpm/wasm/pnpm.wasm",
        )
        .expect("generate launcher");

        assert!(script.starts_with("#!/opt/node/bin/node\n"));
        assert!(!script.starts_with("#!/usr/bin/env node\n"));
    }
}
