//! `pnpm dlx crate:<name>`: an executable built from a crate's sources.

use crate::cargo_install::crate_archive_with_files;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use sha2::{
    Digest,
    Sha256,
};
use std::{
    fs,
    process::Command,
};
use tempfile::TempDir;

/// A registry that publishes `demo` 1.0.0, a crate with the executables
/// `demo` and `demo-extra`. The archive is expected to be downloaded once.
fn demo_registry() -> (mockito::ServerGuard, mockito::Mock) {
    let mut registry = mockito::Server::new();
    let archive = crate_archive_with_files(
        "demo",
        "1.0.0",
        &[
            ("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"1.0.0\"\nedition = \"2021\"\n"),
            (
                "src/main.rs",
                "fn main() { println!(\"demo {}\", std::env::args().skip(1).collect::<Vec<_>>().join(\" \")); }\n",
            ),
            ("src/bin/demo-extra.rs", "fn main() { println!(\"extra\"); }\n"),
            // What the crate ships for its own repository is not read.
            (".cargo/config.toml", "[build]\nrustc = \"/nonexistent/rustc\"\n"),
        ],
    );
    registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n",
            serde_json::json!({
                "name": "demo",
                "vers": "1.0.0",
                "deps": [],
                "cksum": format!("{:x}", Sha256::digest(&archive)),
                "features": {},
                "yanked": false,
                "v": 1,
            }),
        ))
        .create();
    let download = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&archive)
        .expect(1)
        .create();
    (registry, download)
}

/// `pnpm dlx`, in a directory whose workspace names `index_url` as the
/// Cargo index. The toolchain is left to the `cargo` that runs the tests.
fn dlx(root: &TempDir, index_url: &str, args: &[&str]) -> Command {
    fs::write(
        root.path().join("pnpm-workspace.yaml"),
        format!("registries:\n  {index_url}:\n    ecosystem: cargo\n"),
    )
    .unwrap();
    Command::cargo_bin("pnpm")
        .unwrap()
        .with_current_dir(root.path())
        .with_env("CARGO_HOME", root.path().join("cargo-home"))
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
        .with_env("PNPM_CONFIG_RUNTIME_ON_FAIL", "ignore")
        .with_arg("dlx")
        .with_args(args)
}

#[test]
fn dlx_builds_and_runs_the_executable_of_a_crate() {
    let (registry, download) = demo_registry();
    let root = TempDir::new().unwrap();
    let stdout = |args: &[&str]| {
        let output = dlx(&root, &registry.url(), args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    assert!(stdout(&["crate:demo@1", "hello", "world"]).contains("demo hello world"));
    // The executables are kept, so the crate is neither downloaded nor
    // built again.
    assert!(stdout(&["--package=crate:demo", "demo-extra"]).contains("extra"));
    download.assert();

    dlx(&root, &registry.url(), &["--package=crate:demo", "missing"]).assert().failure();
    dlx(&root, &registry.url(), &["crate:demo@2"]).assert().failure();
}
