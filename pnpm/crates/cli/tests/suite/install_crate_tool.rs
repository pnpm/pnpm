//! A `crate:` development dependency: a crate's executables, built with the
//! `Cargo.lock` it is published with and linked into `node_modules/.bin`.

use crate::{
    dlx_crate::{
        Release,
        now,
        published_at,
        registry,
        release,
        serve,
    },
    pnpr_install::{
        configure_pnpr_auth,
        start_pnpr,
    },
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

/// The `allowBuilds` setting that approves the build of `fake-tool` 1.0.0.
const APPROVAL: &str = "allowBuilds:\n  'fake-tool@crate:1.0.0': true\n";

/// The `allowBuilds` setting that approves the build of every version of
/// `fake-tool`.
const CRATE_NAME_APPROVAL: &str = "allowBuilds:\n  'crate:fake-tool': true\n";

/// Keeps the tool's files in `node_modules`, so removing it makes the next
/// install read the build from `crate-tools` again. A global virtual store
/// slot holds its own copy of the build.
const PROJECT_VIRTUAL_STORE: &str = "virtualStoreType: project\n";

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

/// The checksum the index lists for `release`.
fn checksum(release: &Release) -> String {
    let line: serde_json::Value = serde_json::from_str(&release.index_line).unwrap();
    line["cksum"]
        .as_str()
        .unwrap()
        .to_string()
}

/// `fake-tool` 1.0.0, which depends on `fake-dep` and ships the given
/// `Cargo.lock`.
fn tool(cargo_lock: Option<&str>) -> Release {
    tool_release("1.0.0", cargo_lock)
}

/// [`tool`] at `version`.
fn tool_release(version: &str, cargo_lock: Option<&str>) -> Release {
    let manifest = format!(
        "[package]\nname = \"fake-tool\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[dependencies]\nfake-dep = \"1\"\n",
    );
    let mut files = vec![
        ("Cargo.toml", manifest.as_str()),
        ("src/main.rs", "fn main() { println!(\"fake-tool says {}\", fake_dep::SAYS); }\n"),
    ];
    files.extend(cargo_lock.map(|cargo_lock| ("Cargo.lock", cargo_lock)));
    release(
        "fake-tool",
        version,
        &serde_json::json!([{
            "name": "fake-dep",
            "req": "^1",
            "features": [],
            "optional": false,
            "default_features": true,
            "target": null,
            "kind": "normal",
        }]),
        &files,
    )
}

/// The `Cargo.lock` of `fake-tool` at `version` that locks `fake-dep` to `pinned`.
fn cargo_lock_at(version: &str, pinned: &Release) -> String {
    format!(
        "version = 4\n\n[[package]]\nname = \"fake-tool\"\nversion = \"{version}\"\ndependencies = [\n \"fake-dep\",\n]\n\n[[package]]\nname = \"fake-dep\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{}\"\n",
        checksum(pinned),
    )
}

/// The `Cargo.lock` of `fake-tool` that locks `fake-dep` to `pinned`.
fn cargo_lock(pinned: &Release) -> String {
    cargo_lock_at("1.0.0", pinned)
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

/// Remove the global virtual store, which holds a crate tool's slot apart
/// from the build it was copied from.
fn remove_tool_slots(store: &Path) {
    for links in build_dirs(store).iter().filter_map(|builds| builds.parent()) {
        let links = links.join("links");
        if links.exists() {
            fs::remove_dir_all(links).unwrap();
        }
    }
}

#[test]
fn a_crate_tool_is_built_with_the_cargo_lock_it_is_published_with() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let newer = dep("1.1.0", "newer");
    let tool = tool(Some(&cargo_lock(&pinned)));
    let index_files = [
        registry
            .mock("GET", "/fa/ke/fake-tool")
            .with_body(format!("{}\n", tool.index_line))
            .expect(1)
            .create(),
        registry
            .mock("GET", "/fa/ke/fake-dep")
            .with_body(format!("{}\n{}\n", pinned.index_line, newer.index_line))
            .expect(0)
            .create(),
    ];
    let downloads = [
        serve(&mut registry, "fake-tool", "1.0.0", &tool, 1),
        serve(&mut registry, "fake-dep", "1.0.0", &pinned, 1),
        serve(&mut registry, "fake-dep", "1.1.0", &newer, 0),
    ];
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        &format!("{CRATE_NAME_APPROVAL}{PROJECT_VIRTUAL_STORE}"),
    );

    let stdout = succeed(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(!stdout.contains("matched no dependency"), "{stdout}");
    assert!(run_bin(&root, "fake-tool").contains("fake-tool says pinned"));
    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    for expected in [
        r#""specifier": "crate:fake-tool@1""#,
        r#""version": "crate:1.0.0""#,
        r#""fake-tool@crate:1.0.0": {"#,
        r#""integrity": "sha256-"#,
        r#""hasBin": true"#,
    ] {
        assert!(lockfile.contains(expected), "{expected} in {lockfile}");
    }
    assert!(!lockfile.contains("fake-dep"), "{lockfile}");
    assert!(!lockfile.contains(r#""version": "1.0.0""#), "{lockfile}");

    succeed(&pnpm(&root, &["install", "--no-frozen-lockfile"]));
    assert_eq!(fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap(), lockfile);

    // An install from the lockfile builds again without the index and
    // without the network: the crates are in the store.
    let store = root.path().join("store");
    let builds = build_dirs(&store);
    assert_eq!(builds.len(), 1);
    fs::remove_dir_all(root.path().join("project/node_modules")).unwrap();
    remove_tool_slots(&store);
    fs::remove_dir_all(&builds[0]).unwrap();
    succeed(&pnpm(&root, &["install", "--frozen-lockfile", "--offline"]));
    assert_eq!(build_dirs(&store), builds);
    assert!(run_bin(&root, "fake-tool").contains("fake-tool says pinned"));

    fs::remove_dir_all(root.path().join("project/node_modules")).unwrap();
    let output =
        fail(&pnpm(&root, &["install", "--frozen-lockfile", "--offline", "--ignore-scripts"]));
    assert!(output.contains("ignoreScripts forbids"), "{output}");

    // A read-only store has to hold the build.
    fs::remove_dir_all(&builds[0]).unwrap();
    let output =
        fail(&pnpm(&root, &["install", "--frozen-lockfile", "--offline", "--frozen-store"]));
    assert!(output.contains("ERR_PNPM_FROZEN_STORE_NEEDS_BUILD"), "{output}");
    assert!(!builds[0].exists());
    for mock in index_files.iter().chain(&downloads) {
        mock.assert();
    }
}

#[test]
fn a_crate_published_without_a_cargo_lock_is_refused() {
    let mut registry = registry();
    let url = registry.url();
    let tool = tool(None);
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        APPROVAL,
    );

    let output = fail(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(output.contains("is published without a Cargo.lock"), "{output}");
    let lockfile = root.path().join("project/pnpm-lock.yaml");
    assert!(!lockfile.exists(), "{}", lockfile.display());
}

#[test]
fn a_crate_tool_is_not_built_with_an_approval_of_its_name() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let tool = tool(Some(&cargo_lock(&pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        "allowBuilds:\n  fake-tool: true\n",
    );

    let output = fail(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(output.contains("ERR_PNPM_CRATE_BUILD_NOT_APPROVED"), "{output}");
    assert!(output.contains("fake-tool@crate:1.0.0"), "{output}");
    assert!(output.contains(r#""crate:fake-tool""#), "{output}");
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

fn manifest(root: &TempDir) -> serde_json::Value {
    let manifest = fs::read_to_string(root.path().join("project/package.json")).unwrap();
    serde_json::from_str(&manifest).unwrap()
}

/// A Cargo index that serves `fake-tool` 1.0.0, and the mock of its index
/// file.
fn tool_registry() -> (mockito::ServerGuard, mockito::Mock) {
    let mut registry = registry();
    let tool = tool(Some(&cargo_lock(&dep("1.0.0", "pinned"))));
    let index_file = registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    (registry, index_file)
}

#[test]
fn add_save_tool_saves_a_crate_tool() {
    let (registry, _) = tool_registry();
    let root = project(&registry.url(), &serde_json::json!({}), "savePeer: true\n");

    succeed(&pnpm(&root, &["add", "--save-tool", "crate:fake-tool", "--lockfile-only"]));

    let manifest = manifest(&root);
    assert_eq!(manifest["devDependencies"]["fake-tool"], "crate:fake-tool@^1.0.0");
    assert_eq!(manifest["dependenciesMeta"]["fake-tool"], serde_json::json!({ "tool": true }));
    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""fake-tool@crate:1.0.0": {"#), "{lockfile}");
    let cargo_manifest = root.path().join("project/Cargo.toml");
    assert!(!cargo_manifest.exists());
}

#[test]
fn add_save_tool_ignores_cargo_enabled_and_keeps_the_requirement_given() {
    let (registry, index_file) = tool_registry();
    let root = project(&registry.url(), &serde_json::json!({}), "cargo:\n  enabled: true\n");

    succeed(&pnpm(&root, &["add", "--save-tool", "faker@crate:fake-tool@~1.0", "--lockfile-only"]));

    let manifest = manifest(&root);
    assert_eq!(manifest["devDependencies"]["faker"], "crate:fake-tool@~1.0");
    assert_eq!(manifest["dependenciesMeta"]["faker"], serde_json::json!({ "tool": true }));
    // Only the install reads the index: add saves a given requirement as is.
    index_file.expect(1).assert();
}

#[test]
fn add_keeps_the_tool_flag_of_a_tool_its_catalog_names() {
    let (registry, _) = tool_registry();
    let root = project(
        &registry.url(),
        &serde_json::json!({
            "devDependencies": { "fake-tool": "catalog:" },
            "dependenciesMeta": { "fake-tool": { "tool": true } },
        }),
        "catalog:\n  fake-tool: crate:fake-tool@1\n",
    );

    succeed(&pnpm(&root, &["add", "fake-tool", "--lockfile-only"]));

    let manifest = manifest(&root);
    assert_eq!(manifest["devDependencies"]["fake-tool"], "catalog:");
    assert_eq!(manifest["dependenciesMeta"]["fake-tool"], serde_json::json!({ "tool": true }));
}

#[test]
fn add_keeps_a_pinned_crate_tool_that_minimum_release_age_would_refuse() {
    let mut registry = registry();
    let young = tool(Some(&cargo_lock(&dep("1.0.0", "pinned"))));
    let index_file = registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", published_at(&young, &now())))
        .expect(0)
        .create();
    let root = project(
        &registry.url(),
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^1.0.0" } }),
        "minimumReleaseAge: 1440\n",
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    succeed(&pnpm(&root, &["add", "--save-tool", "crate:fake-tool@^1.0.0", "--lockfile-only"]));

    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""fake-tool@crate:1.0.0": {"#), "{lockfile}");
    index_file.assert();
}

#[test]
fn add_clears_the_tool_flag_of_a_tool_it_replaces() {
    let root = project(
        "http://127.0.0.1:9/",
        &serde_json::json!({
            "devDependencies": { "fake-tool": "crate:fake-tool@1" },
            "dependenciesMeta": { "fake-tool": { "tool": true, "optional": true } },
        }),
        "",
    );
    let local = root.path().join("project/local-tool");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("package.json"), r#"{"name":"fake-tool","version":"1.0.0"}"#).unwrap();

    succeed(&pnpm(&root, &["add", "-D", "fake-tool@file:./local-tool", "--lockfile-only"]));

    let manifest = manifest(&root);
    assert_eq!(manifest["devDependencies"]["fake-tool"], "file:./local-tool");
    assert_eq!(manifest["dependenciesMeta"]["fake-tool"], serde_json::json!({ "optional": true }));
}

#[test]
fn add_without_save_tool_points_a_crate_to_save_tool() {
    let root = project("http://127.0.0.1:9/", &serde_json::json!({}), "");

    let plain = fail(&pnpm(&root, &["add", "-D", "crate:fake-tool"]));
    let aliased = fail(&pnpm(&root, &["add", "-D", "faker@crate:fake-tool"]));

    for output in [plain, aliased] {
        assert!(output.contains("--save-tool"), "{output}");
    }
}

#[test]
fn add_save_tool_refuses_what_is_not_a_tool() {
    let root = project("http://127.0.0.1:9/", &serde_json::json!({}), "");

    let prod = fail(&pnpm(&root, &["add", "--save-tool", "--save-prod", "crate:fake-tool"]));

    let malformed = fail(&pnpm(&root, &["add", "--save-tool", "crate:fake-tool@not-a-range"]));
    let aliased_malformed =
        fail(&pnpm(&root, &["add", "--save-tool", "faker@crate:fake-tool@not-a-range"]));
    let aliased_url = fail(&pnpm(
        &root,
        &["add", "--save-tool", "faker@crate:fake-tool@https://user:hunter2@example.com/x.tgz"],
    ));

    assert!(malformed.contains("invalid Cargo version requirement"), "{malformed}");
    assert!(
        aliased_malformed.contains("ERR_PNPM_INVALID_CRATE_REQUIREMENT"),
        "{aliased_malformed}",
    );
    assert!(aliased_url.contains("ERR_PNPM_INVALID_CRATE_REQUIREMENT"), "{aliased_url}");
    assert!(!aliased_url.contains("hunter2"), "{aliased_url}");
    assert!(prod.contains("cannot be used with"), "{prod}");
}

#[test]
fn a_crate_tool_is_resolved_locally_with_a_pnpr_server() {
    let mut registry = registry();
    let url = registry.url();
    let tool = tool(Some(&cargo_lock(&dep("1.0.0", "pinned"))));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        APPROVAL,
    );
    let (pnpr_url, token) = start_pnpr(&url);
    let npmrc = root.path().join("project/.npmrc");
    fs::write(&npmrc, "").unwrap();
    configure_pnpr_auth(&npmrc, &pnpr_url, &token);

    let output = pnpm(&root, &["install", "--lockfile-only", "--pnpr-server", &pnpr_url]);
    let stdout = succeed(&output);

    assert!(stdout.contains(r#"cannot resolve local dependency "crate:fake-tool@1""#), "{stdout}");
    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""fake-tool@crate:1.0.0": {"#), "{lockfile}");
}

#[test]
fn store_prune_removes_unused_crate_tool_builds_and_old_generations() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let tool = tool(Some(&cargo_lock(&pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", tool.index_line))
        .create();
    serve(&mut registry, "fake-tool", "1.0.0", &tool, 1);
    serve(&mut registry, "fake-dep", "1.0.0", &pinned, 1);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        &format!("{APPROVAL}{PROJECT_VIRTUAL_STORE}"),
    );

    succeed(&pnpm(&root, &["install", "--no-frozen-lockfile"]));
    succeed(&pnpm(&root, &["install", "--frozen-lockfile", "--offline", "--force"]));

    let store = root.path().join("store");
    let crate_tools_dir = build_dirs(&store).pop().unwrap();
    let mut key_dirs: Vec<_> = fs::read_dir(&crate_tools_dir)
        .unwrap()
        .map(Result::unwrap)
        .map(|entry| entry.path())
        .collect();
    assert_eq!(key_dirs.len(), 1);
    let key_dir = key_dirs.pop().unwrap();
    let generations_before: Vec<_> = fs::read_dir(&key_dir)
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            entry
                .file_type()
                .unwrap()
                .is_dir()
                .then(|| entry.path())
        })
        .collect();
    assert_eq!(generations_before.len(), 2);

    succeed(&pnpm(&root, &["store", "prune"]));
    let generations_after: Vec<_> = fs::read_dir(&key_dir)
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            entry
                .file_type()
                .unwrap()
                .is_dir()
                .then(|| entry.path())
        })
        .collect();
    assert_eq!(generations_after.len(), 1);

    fs::remove_dir_all(root.path().join("project/node_modules")).unwrap();
    remove_tool_slots(&store);
    succeed(&pnpm(&root, &["install", "--frozen-lockfile", "--offline"]));
    succeed(&pnpm(&root, &["store", "prune"]));
    assert!(generations_after[0].is_dir());

    succeed(&pnpm(&root, &["store", "prune"]));
    assert!(!key_dir.exists());
}

#[test]
fn rustup_tool_dependency_installs_and_sets_store_rustup_home() {
    use sha2::Digest as _;

    const RUSTUP_BODY: &[u8] = b"#!/bin/sh\necho rustup-ok\n";
    let mut server = registry();
    let url = server.url();
    server
        .mock("GET", "/rustup/release-stable.toml")
        .with_body("schema-version = '2'\nversion = '1.29.3'\n")
        .create();
    let rustup_pattern = r"^/rustup/archive/1\.29\.3/[^/]+/rustup-init(\.exe)?";
    server
        .mock("GET", mockito::Matcher::Regex(format!("{rustup_pattern}$")))
        .with_body(RUSTUP_BODY)
        .create();
    server
        .mock("GET", mockito::Matcher::Regex(format!(r"{rustup_pattern}\.sha256$")))
        .with_body(format!("{:x}  rustup-init\n", sha2::Sha256::digest(RUSTUP_BODY)))
        .create();

    let root = TempDir::new().unwrap();
    let project_dir = root.path().join("project");
    fs::create_dir_all(&project_dir).unwrap();
    fs::write(
        project_dir.join("package.json"),
        serde_json::json!({ "devDependencies": { "rustup": "tool:*" } }).to_string(),
    )
    .unwrap();
    fs::write(project_dir.join("pnpm-workspace.yaml"), "").unwrap();

    let tools_env = serde_json::json!({ "rust": { "mirror": url } }).to_string();
    let run_pnpm = |args: &[&str]| {
        Command::cargo_bin("pnpm")
            .unwrap()
            .with_current_dir(&project_dir)
            .with_env("CARGO_HOME", root.path().join("cargo-home"))
            .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
            .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
            .with_env("PNPM_CONFIG_RUNTIME_ON_FAIL", "ignore")
            .with_env("PNPM_CONFIG_TOOLS", &tools_env)
            .without_env("RUSTUP_HOME")
            .with_args(args)
            .output()
            .unwrap()
    };

    succeed(&run_pnpm(&["install", "--no-frozen-lockfile"]));

    let lockfile = fs::read_to_string(project_dir.join("pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""rustup@runtime:1.29.3": {"#), "{lockfile}");

    let bin_name = format!("rustup{}", std::env::consts::EXE_SUFFIX);
    assert!(
        project_dir
            .join("node_modules/.bin")
            .join(&bin_name)
            .exists(),
    );

    // `--no-runtime` skips JS runtimes, not `rustup@tool:*`.
    fs::remove_dir_all(project_dir.join("node_modules")).unwrap();
    succeed(&run_pnpm(&["install", "--frozen-lockfile", "--no-runtime"]));
    assert!(
        project_dir
            .join("node_modules/.bin")
            .join(&bin_name)
            .exists(),
    );

    let exec_out = if cfg!(windows) {
        succeed(&run_pnpm(&["exec", "cmd", "/c", "echo %RUSTUP_HOME%"]))
    } else {
        succeed(&run_pnpm(&["exec", "sh", "-c", r#"printf '%s' "$RUSTUP_HOME""#]))
    };
    let home = Path::new(exec_out.trim());
    assert!(home.ends_with("rustup/home"), "{exec_out}");
    let settings = fs::read_to_string(home.join("settings.toml")).unwrap();
    assert!(settings.contains(r#"default_toolchain = "stable""#), "{settings}");

    fs::write(project_dir.join("package.json"), "{}").unwrap();
    succeed(&run_pnpm(&["add", "-D", "rustup"]));
    let pkg_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project_dir.join("package.json")).unwrap())
            .unwrap();
    assert_eq!(pkg_json["devDependencies"]["rustup"], "runtime:latest");
}

#[test]
fn a_crate_tool_release_younger_than_minimum_release_age_is_skipped() {
    let mut registry = registry();
    let url = registry.url();
    let lock = cargo_lock(&dep("1.0.0", "pinned"));
    let mature = tool_release("1.0.0", Some(&lock));
    let young = tool_release("1.1.0", Some(&lock));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!(
            "{}\n{}\n",
            published_at(&mature, "2020-01-01T00:00:00Z"),
            published_at(&young, &now()),
        ))
        .create();
    let downloads = [
        serve(&mut registry, "fake-tool", "1.0.0", &mature, 1),
        serve(&mut registry, "fake-tool", "1.1.0", &young, 0),
    ];
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        "minimumReleaseAge: 1440\n",
    );

    succeed(&pnpm(&root, &["install", "--lockfile-only"]));

    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""fake-tool@crate:1.0.0": {"#), "{lockfile}");
    for mock in &downloads {
        mock.assert();
    }
}

#[test]
fn a_crate_tool_with_only_young_releases_is_refused_under_strict_minimum_release_age() {
    let mut registry = registry();
    let url = registry.url();
    let young = tool(Some(&cargo_lock(&dep("1.0.0", "pinned"))));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n", published_at(&young, &now())))
        .create();
    let download = serve(&mut registry, "fake-tool", "1.0.0", &young, 0);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@1" } }),
        "minimumReleaseAge: 1440\n",
    );

    let output = fail(&pnpm(&root, &["install", "--lockfile-only"]));

    assert!(output.contains("minimumReleaseAge forbids"), "{output}");
    download.assert();
}

#[test]
fn a_malformed_crate_tool_requirement_fails_without_fetching_the_index() {
    let mut registry = registry();
    let url = registry.url();
    let index = registry
        .mock("GET", "/fa/ke/fake-tool")
        .expect(0)
        .create();
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@not!a!range" } }),
        APPROVAL,
    );

    let output = fail(&pnpm(&root, &["install", "--no-frozen-lockfile"]));

    assert!(output.contains("not!a!range"), "{output}");
    index.assert();
}

const LOCKED_TOOL_V1: &str = "lockfileVersion: '9.0'\nsettings:\n  addMissingPeerTypes: true\n  autoDedupe: true\n  autoInstallPeers: true\n  dedupeInjectedDeps: true\n  excludeLinksFromLockfile: false\n  linkWorkspacePackages: false\nimporters:\n  .:\n    devDependencies:\n      fake-tool:\n        specifier: crate:fake-tool@^1.0.0\n        version: crate:1.0.0\npackages:\n  fake-tool@crate:1.0.0:\n    resolution: {integrity: sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==, type: crate}\n    version: 1.0.0\n    hasBin: true\nsnapshots:\n  fake-tool@crate:1.0.0: {}\n";

#[test]
fn outdated_reports_newer_crate_tool_releases() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let v1 = tool_release("1.0.0", Some(&cargo_lock_at("1.0.0", &pinned)));
    let v1_2 = tool_release("1.2.0", Some(&cargo_lock_at("1.2.0", &pinned)));
    let v2 = tool_release("2.0.0", Some(&cargo_lock_at("2.0.0", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n{}\n{}\n", v1.index_line, v1_2.index_line, v2.index_line))
        .create();
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^1.0.0" } }),
        APPROVAL,
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    let latest_out = pnpm(&root, &["outdated", "--json"]);
    assert_eq!(latest_out.status.code(), Some(1));
    let latest_json: serde_json::Value = serde_json::from_slice(&latest_out.stdout).unwrap();
    assert_eq!(latest_json["fake-tool"]["current"], "1.0.0");
    assert_eq!(latest_json["fake-tool"]["latest"], "2.0.0");

    let compat_out = pnpm(&root, &["outdated", "--compatible", "--json"]);
    assert_eq!(compat_out.status.code(), Some(1));
    let compat_json: serde_json::Value = serde_json::from_slice(&compat_out.stdout).unwrap();
    assert_eq!(compat_json["fake-tool"]["current"], "1.0.0");
    assert_eq!(compat_json["fake-tool"]["latest"], "1.2.0");
}

#[test]
fn update_latest_moves_crate_tool_requirement() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let v1 = tool_release("1.0.0", Some(&cargo_lock_at("1.0.0", &pinned)));
    let v2 = tool_release("2.0.0", Some(&cargo_lock_at("2.0.0", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n{}\n", v1.index_line, v2.index_line))
        .create();
    serve(&mut registry, "fake-tool", "2.0.0", &v2, 2);
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^1.0.0" } }),
        "allowBuilds:\n  'fake-tool@crate:1.0.0': true\n  'fake-tool@crate:2.0.0': true\n",
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    succeed(&pnpm(&root, &["update", "--latest", "--lockfile-only"]));

    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.path().join("project/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["devDependencies"]["fake-tool"], "crate:fake-tool@^2.0.0");
    let lockfile = fs::read_to_string(root.path().join("project/pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(r#""specifier": "crate:fake-tool@^2.0.0""#), "{lockfile}");
    assert!(lockfile.contains(r#""version": "crate:2.0.0""#), "{lockfile}");
    assert!(lockfile.contains(r#""fake-tool@crate:2.0.0": {"#), "{lockfile}");
}

#[test]
fn outdated_offers_no_prerelease_to_a_stable_crate_tool_requirement() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let v1 = tool_release("1.0.0", Some(&cargo_lock_at("1.0.0", &pinned)));
    let mut yanked_v1: serde_json::Value = serde_json::from_str(&v1.index_line).unwrap();
    yanked_v1["yanked"] = true.into();
    let rc = tool_release("2.0.0-rc.1", Some(&cargo_lock_at("2.0.0-rc.1", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{yanked_v1}\n{}\n", rc.index_line))
        .create();
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^1.0.0" } }),
        APPROVAL,
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    let output = pnpm(&root, &["outdated", "--json"]);
    let stdout = succeed(&output);
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(report.get("fake-tool").is_none(), "{report}");
}

#[test]
fn outdated_reports_a_crate_tool_that_is_not_installed() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let v1 = tool_release("1.0.0", Some(&cargo_lock_at("1.0.0", &pinned)));
    let v2 = tool_release("2.0.0", Some(&cargo_lock_at("2.0.0", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!("{}\n{}\n", v1.index_line, v2.index_line))
        .create();
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@>=1.0.0, <2.0.0" } }),
        APPROVAL,
    );

    let output = pnpm(&root, &["outdated", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", String::from_utf8_lossy(&output.stderr));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["fake-tool"]["current"], "1.0.0");
    assert_eq!(report["fake-tool"]["latest"], "2.0.0");
}

#[test]
fn outdated_and_update_latest_skip_a_crate_tool_release_younger_than_minimum_release_age() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let v1 = tool_release("1.0.0", Some(&cargo_lock_at("1.0.0", &pinned)));
    let v1_5 = tool_release("1.5.0", Some(&cargo_lock_at("1.5.0", &pinned)));
    let young = tool_release("2.0.0", Some(&cargo_lock_at("2.0.0", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!(
            "{}\n{}\n{}\n",
            published_at(&v1, "2020-01-01T00:00:00Z"),
            published_at(&v1_5, "2020-02-01T00:00:00Z"),
            published_at(&young, &now()),
        ))
        .create();
    let downloads = [
        serve(&mut registry, "fake-tool", "1.5.0", &v1_5, 1),
        serve(&mut registry, "fake-tool", "2.0.0", &young, 0),
    ];
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^1.0.0" } }),
        "minimumReleaseAge: 1440\n",
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    let outdated = pnpm(&root, &["outdated", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&outdated.stdout).unwrap();
    assert_eq!(report["fake-tool"]["latest"], "1.5.0", "{report}");

    succeed(&pnpm(&root, &["update", "--latest", "--lockfile-only"]));
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.path().join("project/package.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["devDependencies"]["fake-tool"], "crate:fake-tool@^1.5.0");
    for mock in &downloads {
        mock.assert();
    }
}

#[test]
fn outdated_offers_a_mature_declared_prerelease_when_every_stable_release_is_young() {
    let mut registry = registry();
    let url = registry.url();
    let pinned = dep("1.0.0", "pinned");
    let rc = tool_release("3.0.0-rc.1", Some(&cargo_lock_at("3.0.0-rc.1", &pinned)));
    let young = tool_release("3.0.0", Some(&cargo_lock_at("3.0.0", &pinned)));
    registry
        .mock("GET", "/fa/ke/fake-tool")
        .with_body(format!(
            "{}\n{}\n",
            published_at(&rc, "2020-01-01T00:00:00Z"),
            published_at(&young, &now()),
        ))
        .create();
    let root = project(
        &url,
        &serde_json::json!({ "devDependencies": { "fake-tool": "crate:fake-tool@^3.0.0-rc.0" } }),
        "minimumReleaseAge: 1440\n",
    );
    fs::write(root.path().join("project/pnpm-lock.yaml"), LOCKED_TOOL_V1).unwrap();

    let output = pnpm(&root, &["outdated", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(report["fake-tool"]["latest"], "3.0.0-rc.1", "{report}");
}
