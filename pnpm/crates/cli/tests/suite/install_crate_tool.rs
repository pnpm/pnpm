//! A `crate:` development dependency: a crate's executables, built from the
//! crates `pnpm-lock.yaml` locks and linked into `node_modules/.bin`.

use crate::dlx_crate::{
    Release,
    registry,
    release,
    serve,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use std::{
    fs,
    path::Path,
    process::{
        Command,
        Output,
    },
};
use tempfile::TempDir;

fn dep(version: &str, says: &str) -> Release {
    release(
        "fake-dep",
        version,
        &serde_json::json!([]),
        &[
            (
                "Cargo.toml",
                &format!(
                    "[package]\nname = \"fake-dep\"\nversion = \"{version}\"\nedition = \"2021\"\n",
                ),
            ),
            ("src/lib.rs", &format!("pub const SAYS: &str = \"{says}\";\n")),
        ],
    )
}

fn tool() -> Release {
    release(
        "fake-tool",
        "1.0.0",
        &serde_json::json!([{
            "name": "fake-dep",
            "req": "^1",
            "features": [],
            "optional": false,
            "default_features": true,
            "target": null,
            "kind": "normal",
        }]),
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"fake-tool\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\n[dependencies]\nfake-dep = \"1\"\n",
            ),
            ("src/main.rs", "fn main() { println!(\"fake-tool says {}\", fake_dep::SAYS); }\n"),
        ],
    )
}

/// A project whose `package.json` lists `dependencies` and whose workspace
/// names `index_url` as the Cargo index, with `settings` added.
fn project(index_url: &str, dependencies: &serde_json::Value, settings: &str) -> TempDir {
    let root = TempDir::new().unwrap();
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("package.json"), serde_json::to_string(dependencies).unwrap()).unwrap();
    fs::write(
        project.join("pnpm-workspace.yaml"),
        format!("registries:\n  {index_url}:\n    ecosystem: cargo\n{settings}"),
    )
    .unwrap();
    root
}

fn pnpm(root: &TempDir, args: &[&str]) -> Output {
    Command::cargo_bin("pnpm")
        .unwrap()
        .with_current_dir(root.path().join("project"))
        .with_env("CARGO_HOME", root.path().join("cargo-home"))
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
        .with_env("PNPM_CONFIG_RUNTIME_ON_FAIL", "ignore")
        .with_args(args)
        .output()
        .unwrap()
}

fn succeed(output: &Output) -> String {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn fail(output: &Output) -> String {
    assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

fn run_bin(root: &TempDir, name: &str) -> String {
    let bin = root.path().join("project/node_modules/.bin");
    let program = if cfg!(windows) { bin.join(format!("{name}.cmd")) } else { bin.join(name) };
    succeed(&Command::new(program).output().unwrap())
}

/// The directories of the store that hold builds of crate tools.
fn build_dirs(store: &Path) -> Vec<std::path::PathBuf> {
    fs::read_dir(store)
        .unwrap()
        .map(|entry| {
            entry
                .unwrap()
                .path()
                .join("crate-tools")
        })
        .filter(|builds| builds.exists())
        .collect()
}

#[test]
fn a_crate_tool_is_built_from_the_crates_the_lockfile_locks() {
    let mut registry = registry();
    let url = registry.url();
    let older = dep("1.0.0", "older");
    let newer = dep("1.1.0", "newer");
    let tool = tool();
    let index_files = [
        registry
            .mock("GET", "/fa/ke/fake-tool")
            .with_body(format!("{}\n", tool.index_line))
            .expect(1)
            .create(),
        registry
            .mock("GET", "/fa/ke/fake-dep")
            .with_body(format!("{}\n{}\n", older.index_line, newer.index_line))
            .expect(1)
            .create(),
    ];
    let downloads = [
        serve(&mut registry, "fake-tool", "1.0.0", &tool, 1),
        serve(&mut registry, "fake-dep", "1.1.0", &newer, 1),
        serve(&mut registry, "fake-dep", "1.0.0", &older, 0),
    ];
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake": "crate:fake-tool@1" } }),
        "allowBuilds:\n  fake-tool: true\n",
    );

    succeed(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(run_bin(&root, "fake-tool").contains("fake-tool says newer"));
    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    for expected in [
        "specifier: crate:fake-tool@1",
        "fake-tool@crate:fake-tool@1.0.0",
        "type: crate",
        "- fake-tool",
        "fake-dep@1.1.0: sha256-",
    ] {
        assert!(lockfile.contains(expected), "{expected} in {lockfile}");
    }
    assert!(!lockfile.contains("fake-dep@1.0.0"), "{lockfile}");

    // A repeat install keeps the locked crates.
    succeed(&pnpm(&root, &["install", "--no-frozen-lockfile"]));
    assert_eq!(fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap(), lockfile);

    // An install from the lockfile builds again without the index and
    // without the network: the crates are in the store.
    let store = root.path().join("store");
    let builds = build_dirs(&store);
    assert_eq!(builds.len(), 1);
    fs::remove_dir_all(root.path().join("project/node_modules")).unwrap();
    fs::remove_dir_all(&builds[0]).unwrap();
    succeed(&pnpm(&root, &["install", "--frozen-lockfile", "--offline"]));
    assert_eq!(build_dirs(&store), builds);
    assert!(run_bin(&root, "fake-tool").contains("fake-tool says newer"));
    for mock in index_files.iter().chain(&downloads) {
        mock.assert();
    }
}

#[test]
fn a_crate_tool_is_not_built_without_an_approval() {
    let mut registry = registry();
    let url = registry.url();
    let tool = release(
        "fake-tool",
        "1.0.0",
        &serde_json::json!([]),
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"fake-tool\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
            ),
            ("src/main.rs", "fn main() {}\n"),
        ],
    );
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        "",
    );

    let output = fail(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(output.contains("ERR_PNPM_CRATE_BUILD_NOT_APPROVED"), "{output}");
}

#[test]
fn a_crate_tool_is_only_a_development_dependency() {
    let root = project(
        "http://127.0.0.1:9/",
        &serde_json::json!({ "dependencies": { "fake-tool": "crate:fake-tool@1" } }),
        "",
    );

    let output = fail(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(output.contains("ERR_PNPM_TOOL_OUTSIDE_DEV_DEPENDENCIES"), "{output}");
}
