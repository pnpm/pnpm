use super::{
    ScriptRuntime,
    WASM_SHIM_MARKER,
    WASM_SHIM_SHEBANG,
    relative_target,
    relocatable::is_within_root,
    shebang_env::runtime_env,
};
use serde_json::{
    Value,
    json,
};
use std::path::Path;

pub fn generate_wasm_shim(
    target: &Path,
    shim: &Path,
    runtime: Option<&ScriptRuntime>,
    node_path: &[String],
    root: Option<&Path>,
) -> String {
    let directory = shim.parent().unwrap_or_else(|| Path::new(""));
    let target_relative = relative_target(target, shim);
    let paths = launcher_node_paths(node_path, directory, root);
    let config = launcher_config(&target_relative, runtime, &paths);
    let set_env = if config.get("env").is_some() { SET_ENV } else { "" };
    let permission_helper = include_str!("../../../../wasm/host/executable-mode.mjs")
        .strip_prefix("export ")
        .expect("the standalone executable permission helper exports one function");
    let launcher = include_str!("wasm_shim.js")
        .replace("  // PNPM_SHIM_SET_ENV\n", set_env)
        .replace("PNPM_SHIM_CONFIG", &config.to_string());
    let body = format!("{permission_helper}\n{launcher}");
    let marker = if target_relative.contains(['\n', '\r']) || target_relative.contains("*/") {
        String::new()
    } else {
        format!("/*\n# cmd-shim-target={target_relative}\n*/\n")
    };
    format!("{WASM_SHIM_SHEBANG}{body}{WASM_SHIM_MARKER}{config}\n{marker}")
}

fn launcher_config(target: &str, runtime: Option<&ScriptRuntime>, node_path: &[String]) -> Value {
    let arguments = shell_words::split(runtime.map_or("", |runtime| runtime.args.as_str()))
        .map_err(|error| error.to_string());
    let mut config = json!({
        "target": target,
        "program": runtime.and_then(|runtime| runtime.prog.as_deref()),
        "arguments": arguments,
        "nodePath": node_path,
    });
    let env = runtime_env(runtime);
    if !env.is_empty() {
        config["env"] = env
            .iter()
            .map(|assignment| {
                json!([assignment.name, assignment.value, assignment.extends_callers_value()])
            })
            .collect();
    }
    config
}

/// The launcher statement that sets the shebang's variables. Only a launcher
/// that has some carries it, so every other one keeps its bytes and no install
/// rewrites it.
const SET_ENV: &str = "  for (const [name, value, extendsCallers] of config.env) {\n    process.env[name] = extendsCallers && process.env[name] ? `${process.env[name]} ${value}` : value\n  }\n";

fn launcher_node_paths(entries: &[String], directory: &Path, root: Option<&Path>) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            if is_within_root(root, directory, Path::new(entry)) {
                super::relative_path_from(directory, Path::new(entry))
                    .to_string_lossy()
                    .into_owned()
            } else {
                entry.clone()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
