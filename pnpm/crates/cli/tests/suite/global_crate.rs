//! `pnpm add -g crate:<name>`: the executables of a crate, installed
//! globally.

use crate::dlx_crate::{
    Release,
    registry,
    release,
    serve,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils::command_env::CommandTestExt;
use std::{
    fs,
    path::PathBuf,
    process::{
        Command,
        Output,
    },
};
use tempfile::TempDir;

fn demo(version: &str) -> Release {
    release(
        "demo",
        version,
        &serde_json::json!([]),
        &[
            (
                "Cargo.toml",
                &format!(
                    "[package]\nname = \"demo\"\nversion = \"{version}\"\nedition = \"2021\"\n",
                ),
            ),
            (
                "src/main.rs",
                "fn main() { println!(\"demo {} {}\", env!(\"CARGO_PKG_VERSION\"), std::env::args().skip(1).collect::<Vec<_>>().join(\" \")); }\n",
            ),
            ("src/bin/demo-extra.rs", "fn main() { println!(\"extra\"); }\n"),
        ],
    )
}

fn global_bin(root: &TempDir) -> PathBuf {
    root.path()
        .join("pnpm-home")
        .join("bin")
}

/// `pnpm`, with a global configuration that names `index_url` as the Cargo
/// index. The toolchain is left to the `cargo` that runs the tests.
fn pnpm(root: &TempDir, index_url: &str, args: &[&str]) -> Output {
    let config_dir = root.path().join("config/pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.yaml"),
        format!("registries:\n  {index_url}:\n    ecosystem: cargo\n"),
    )
    .unwrap();
    let ambient_path = std::env::var_os("PATH").unwrap();
    let path = std::iter::once(global_bin(root)).chain(std::env::split_paths(&ambient_path));
    let path = std::env::join_paths(path).unwrap();
    Command::cargo_bin("pnpm")
        .unwrap()
        .without_ambient_pnpm_config()
        .with_current_dir(root.path())
        .with_env("PATH", path)
        .with_env("PNPM_HOME", root.path().join("pnpm-home"))
        .with_env("XDG_STATE_HOME", root.path().join("state"))
        .with_env("XDG_CONFIG_HOME", root.path().join("config"))
        .with_env("XDG_CACHE_HOME", root.path().join("cache-home"))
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

/// What the global bin `name` prints for `args`.
fn run_global_bin(root: &TempDir, name: &str, args: &[&str]) -> String {
    let file = if cfg!(windows) { format!("{name}.cmd") } else { name.to_string() };
    let output = Command::new(global_bin(root).join(file))
        .with_args(args)
        .output()
        .unwrap();
    succeed(&output)
}

fn listed_version(root: &TempDir, index_url: &str) -> serde_json::Value {
    let listed = succeed(&pnpm(root, index_url, &["ls", "-g", "--json"]));
    let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    listed[0]["dependencies"]["crate:demo"]["version"].clone()
}

#[test]
fn a_crate_is_added_updated_and_removed_globally() {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let first = demo("1.0.0");
    let second = demo("1.1.0");
    serve(&mut registry, "demo", "1.0.0", &first, 1);
    serve(&mut registry, "demo", "1.1.0", &second, 1);
    let index = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{}\n", first.index_line))
        .create();

    succeed(&pnpm(&root, &url, &["add", "-g", "crate:demo@1"]));
    assert!(run_global_bin(&root, "demo", &["hello"]).contains("demo 1.0.0 hello"));
    assert!(run_global_bin(&root, "demo-extra", &[]).contains("extra"));
    assert_eq!(listed_version(&root, &url), "1.0.0");

    succeed(&pnpm(&root, &url, &["update", "-g", "crate:demo"]));
    assert_eq!(listed_version(&root, &url), "1.0.0");

    // A record that cannot be read is reported, and adding the crate again
    // repairs it.
    let record = root.path().join("pnpm-home/global/v11/crate-demo/crate.json");
    fs::write(&record, "{").unwrap();
    assert!(!pnpm(&root, &url, &["ls", "-g"]).status.success());
    succeed(&pnpm(&root, &url, &["add", "-g", "crate:demo@1"]));
    assert_eq!(listed_version(&root, &url), "1.0.0");

    // An update puts back a command that is gone.
    fs::remove_file(global_bin(&root).join("demo-extra")).unwrap();
    succeed(&pnpm(&root, &url, &["update", "-g", "crate:demo", "pkg:cargo/demo"]));
    assert!(run_global_bin(&root, "demo-extra", &[]).contains("extra"));

    index.remove();
    let index = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{}\n{}\n", first.index_line, second.index_line))
        .create();
    succeed(&pnpm(&root, &url, &["update", "-g"]));
    assert!(run_global_bin(&root, "demo", &[]).contains("demo 1.1.0"));
    assert_eq!(listed_version(&root, &url), "1.1.0");

    // `--latest` leaves the requirement the crate was added with, and
    // records the one the next update stays inside.
    let third = demo("2.0.0");
    serve(&mut registry, "demo", "2.0.0", &third, 1);
    index.remove();
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{}\n{}\n", second.index_line, third.index_line))
        .create();
    succeed(&pnpm(&root, &url, &["update", "-g"]));
    assert_eq!(listed_version(&root, &url), "1.1.0");
    succeed(&pnpm(&root, &url, &["update", "-g", "--latest", "crate:demo"]));
    assert_eq!(listed_version(&root, &url), "2.0.0");
    let record = root.path().join("pnpm-home/global/v11/crate-demo/crate.json");
    let record: serde_json::Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(record["requirement"], "^2.0.0");

    succeed(&pnpm(&root, &url, &["remove", "-g", "crate:demo", "crate:demo"]));
    let bins: Vec<_> = fs::read_dir(global_bin(&root))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| name.to_string_lossy().starts_with("demo"))
        .collect();
    assert_eq!(bins, Vec::<std::ffi::OsString>::new());
    assert_eq!(listed_version(&root, &url), serde_json::Value::Null);
    assert!(!pnpm(&root, &url, &["remove", "-g", "crate:demo"]).status.success());
}
