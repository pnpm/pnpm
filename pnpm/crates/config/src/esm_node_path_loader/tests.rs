#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
use super::{
    add_esm_node_path_loader_option,
    esm_node_path_loader_import_flag,
    keep_esm_node_path_loader_option,
};
use command_extra::CommandExtra;
use pretty_assertions::assert_eq;
use std::{
    fs,
    process::Command,
};

/// `import-flag.txt` is a copy of the golden file pnpm v11 asserts its
/// derived flag against, so both CLIs inject the same `NODE_OPTIONS` value.
#[test]
fn flag_matches_the_golden_copy_of_the_typescript_cli() {
    assert_eq!(esm_node_path_loader_import_flag(), include_str!("import-flag.txt"));
}

#[test]
fn flag_never_contains_characters_the_node_options_tokenizer_splits_or_unquotes() {
    let flag = esm_node_path_loader_import_flag();
    assert!(flag.starts_with("--import=data:text/javascript,"));
    assert!(!flag.contains(|char: char| char.is_whitespace() || r#""'\"#.contains(char)));
}

/// `cmd.exe` accepts at most 8191 characters in a command line or an
/// expanded variable. The flag leaves room for the user's own options.
#[test]
fn flag_leaves_room_for_user_options_under_the_cmd_exe_limit() {
    const CMD_EXE_LIMIT: usize = 8191;
    const ROOM_FOR_USER_OPTIONS: usize = 1024;
    assert!(esm_node_path_loader_import_flag().len() <= CMD_EXE_LIMIT - ROOM_FOR_USER_OPTIONS);
}

#[test]
fn add_returns_just_the_flag_when_node_options_is_empty() {
    let flag = esm_node_path_loader_import_flag();
    assert_eq!(add_esm_node_path_loader_option(None), flag);
    assert_eq!(add_esm_node_path_loader_option(Some("")), flag);
}

#[test]
fn add_appends_the_flag_without_duplicating_it() {
    let flag = esm_node_path_loader_import_flag();
    let once = add_esm_node_path_loader_option(Some("--max-old-space-size=4096"));
    assert_eq!(once, format!("--max-old-space-size=4096 {flag}"));
    assert_eq!(add_esm_node_path_loader_option(Some(&once)), once);
}

#[test]
fn keep_reapplies_the_flag_only_when_the_previous_value_carried_it() {
    let flag = esm_node_path_loader_import_flag();
    let previous = add_esm_node_path_loader_option(None);
    assert_eq!(
        keep_esm_node_path_loader_option("--no-warnings", Some(&previous)),
        format!("--no-warnings {flag}"),
    );
    assert_eq!(keep_esm_node_path_loader_option("--no-warnings", None), "--no-warnings");
    assert_eq!(
        keep_esm_node_path_loader_option("--no-warnings", Some("--enable-source-maps")),
        "--no-warnings",
    );
}

/// Mirrors the TypeScript test `require() from a module compiled from a
/// string loads ...` in [`pnpm11/exec/esm-node-path-loader/test/index.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/exec/esm-node-path-loader/test/index.ts).
/// A module created with `new Module()` has no filename, so its `require()`
/// calls reach the resolve hook without a parent URL, like the entry point
/// does, and resolve relative specifiers from the working directory
/// (pnpm/pnpm#18261).
#[test]
fn require_from_a_module_compiled_from_a_string_keeps_require_extensions() {
    let ts_hook = r#"require.extensions['.ts'] = (module, filename) => module._compile('module.exports = "ts-hook"', filename)"#;
    for (file, contents, hook, expected) in [
        ("lib.ts", "not JavaScript", ts_hook, "ts-hook"),
        ("data.json", r#""json-loaded""#, "", "json-loaded"),
    ] {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        fs::write(
            root.join("runner.js"),
            format!(
                r#"const Module = require('node:module')
const path = require('node:path')
{hook}
const filename = path.join(__dirname, 'compiled.js')
const compiled = new Module(filename, module)
compiled.paths = Module._nodeModulePaths(__dirname)
compiled._compile('module.exports = require("./{file}")', filename)
console.log(compiled.exports)
"#,
            ),
        )
        .expect("write runner.js");
        fs::write(root.join(file), contents).expect("write the required file");

        let output = Command::new("node")
            .with_arg("runner.js")
            .with_current_dir(root)
            .with_env("NODE_OPTIONS", esm_node_path_loader_import_flag())
            .output()
            .expect("run node");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "requiring {file}");
        assert!(output.status.success(), "requiring {file}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
    }
}

/// Mirrors the TypeScript test of the same name in
/// [`pnpm11/exec/esm-node-path-loader/test/index.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/exec/esm-node-path-loader/test/index.ts). The alias hook stands in
/// for the tsconfig paths hook in pnpm/pnpm#16979. `NODE_OPTIONS` imports
/// register before command-line ones, so it runs first and reads
/// `context.parentURL` after the fallback fails.
#[test]
fn the_fallback_leaves_the_importer_as_parent_url_for_hooks_registered_after_it() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    let node_path = root.join("store/node_modules");
    fs::create_dir_all(&node_path).expect("create NODE_PATH entry");
    fs::create_dir_all(root.join("src/generated")).expect("create src/generated");
    fs::write(root.join("src/generated/index.mjs"), "export const x = 1").expect("write index.mjs");
    fs::write(
        root.join("main.mjs"),
        r"import { x } from '@/generated/index.mjs'
console.log(import.meta.url)
console.log('resolved', x)
",
    )
    .expect("write main.mjs");
    // Like the pnpm hook, the alias hook falls back to module.register() where
    // module.registerHooks() is missing, so both hooks are in the same chain.
    fs::write(
        root.join("alias-hook.mjs"),
        r"import module from 'node:module'
import { resolveSync } from './alias-resolve.mjs'
if (module.registerHooks) {
  module.registerHooks({ resolve: resolveSync })
} else {
  module.register('./alias-resolve.mjs', import.meta.url)
}
",
    )
    .expect("write alias-hook.mjs");
    fs::write(
        root.join("alias-resolve.mjs"),
        r"import { writeFileSync } from 'node:fs'
function resolveAlias (specifier, context, error) {
  if (error?.code !== 'ERR_MODULE_NOT_FOUND' || !specifier.startsWith('@/')) throw error
  writeFileSync('parent-url.txt', context.parentURL)
  return new URL('src/' + specifier.slice(2), context.parentURL).href
}
export function resolveSync (specifier, context, nextResolve) {
  try {
    return nextResolve(specifier, context)
  } catch (error) {
    return nextResolve(resolveAlias(specifier, context, error), context)
  }
}
export async function resolve (specifier, context, nextResolve) {
  try {
    return await nextResolve(specifier, context)
  } catch (error) {
    return nextResolve(resolveAlias(specifier, context, error), context)
  }
}
",
    )
    .expect("write alias-resolve.mjs");

    let output = Command::new("node")
        .with_args(["--import", "./alias-hook.mjs", "main.mjs"])
        .with_current_dir(root)
        .with_env("NODE_PATH", &node_path)
        .with_env("NODE_OPTIONS", esm_node_path_loader_import_flag())
        .output()
        .expect("run node");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let mut lines = stdout.lines();
    let main_url = lines.next().expect("main.mjs prints its URL");
    assert_eq!(
        fs::read_to_string(root.join("parent-url.txt")).expect("read parent-url.txt"),
        main_url,
    );
    assert_eq!(lines.next(), Some("resolved 1"));
}

/// An ESM loader such as `ts-node/esm` resolves a `.ts` entry point without
/// a format and loads it as ESM when the nearest `package.json` has
/// `"type": "module"`. The hook leaves the format of such an entry point
/// alone (pnpm/pnpm#18736). Node.js accepts a manifest with a byte order
/// mark, so the hook does too.
#[test]
fn an_entry_point_in_a_module_package_stays_with_the_esm_loader_that_resolved_it() {
    for manifest in [r#"{ "type": "module" }"#, "\u{feff}{ \"type\": \"module\" }"] {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("create src");
        fs::write(root.join("package.json"), manifest).expect("write package.json");
        fs::write(
            root.join("src/index.ts"),
            "import { greet } from './greet.ts'\nconsole.log(greet())\n",
        )
        .expect("write index.ts");
        fs::write(root.join("src/greet.ts"), "export const greet = () => 'hello'\n")
            .expect("write greet.ts");
        fs::write(
            root.join("ts-loader.mjs"),
            r"import { readFileSync } from 'node:fs'
export async function resolve (specifier, context, nextResolve) {
  if (!specifier.endsWith('.ts')) return nextResolve(specifier, context)
  return { url: new URL(specifier, context.parentURL ?? import.meta.url).href, shortCircuit: true }
}
export async function load (url, context, nextLoad) {
  if (!url.endsWith('.ts') || context.format != null) return nextLoad(url, context)
  return { format: 'module', source: readFileSync(new URL(url), 'utf8'), shortCircuit: true }
}
",
        )
        .expect("write ts-loader.mjs");

        let output = Command::new("node")
            .with_args(["--no-warnings", "--experimental-loader=./ts-loader.mjs", "./src/index.ts"])
            .with_current_dir(root)
            .with_env("NODE_OPTIONS", esm_node_path_loader_import_flag())
            .output()
            .expect("run node");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "manifest {manifest:?}");
        assert!(output.status.success(), "manifest {manifest:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "hello");
    }
}

/// Node.js stops its search for the package scope at a `node_modules`
/// directory, so an entry point under `node_modules` without a manifest of
/// its own is not in the outer `"type": "module"` package, and a
/// `require.extensions` hook still loads it.
#[test]
fn the_module_package_search_stops_at_node_modules() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    let entry_dir = root.join("node_modules/.cache");
    fs::create_dir_all(&entry_dir).expect("create node_modules/.cache");
    fs::write(root.join("package.json"), r#"{ "type": "module" }"#).expect("write package.json");
    fs::write(entry_dir.join("main.custom"), "not JavaScript").expect("write main.custom");
    fs::write(
        root.join("hook.cjs"),
        r#"require.extensions['.custom'] = (module, filename) => module._compile('console.log("custom")', filename)"#,
    )
    .expect("write hook.cjs");

    let output = Command::new("node")
        .with_args(["--require", "./hook.cjs", "./node_modules/.cache/main.custom"])
        .with_current_dir(root)
        .with_env("NODE_OPTIONS", esm_node_path_loader_import_flag())
        .output()
        .expect("run node");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "custom");
}
