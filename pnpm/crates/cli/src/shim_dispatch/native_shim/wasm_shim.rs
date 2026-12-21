use std::io;

#[cfg(target_os = "wasi")]
use std::path::Path;

fn launcher_script(node: &str, runtime: &str, artifact: &str) -> io::Result<String> {
    if node.contains('\n') || node.contains('\r') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "WASI host Node executable path contains a line break",
        ));
    }
    let node = pnpm_cmd_shim::sh_single_quote(node);
    let runtime = serde_json::to_string(runtime).map_err(io::Error::other)?;
    let artifact = serde_json::to_string(artifact).map_err(io::Error::other)?;
    Ok(format!(
        r"#!/bin/sh
':' //; exec {node} "$0" "$@"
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
    fn launcher_quotes_the_host_node_executable_without_path_lookup() {
        let script = launcher_script(
            "/opt/Node Versions/it's/bin/node",
            "/opt/pnpm/wasm/run.mjs",
            "/opt/pnpm/wasm/pnpm.wasm",
        )
        .expect("generate launcher");

        assert!(script.starts_with(
            "#!/bin/sh\n':' //; exec '/opt/Node Versions/it'\\''s/bin/node' \"$0\" \"$@\"\n"
        ));
        assert!(!script.contains("/usr/bin/env node"));
    }

    #[test]
    fn launcher_rejects_a_node_path_with_a_line_break() {
        let error = launcher_script(
            "/opt/Node\nVersions/node",
            "/opt/pnpm/wasm/run.mjs",
            "/opt/pnpm/wasm/pnpm.wasm",
        )
        .expect_err("a line break cannot be represented in the launcher");

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
