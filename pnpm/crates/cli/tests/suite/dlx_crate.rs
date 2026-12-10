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

/// A registry that serves crates from the `dl` path of its own URL.
pub(crate) fn registry() -> mockito::ServerGuard {
    let mut registry = mockito::Server::new();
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
}

/// One release of a crate: its line in the index, and its archive.
pub(crate) struct Release {
    pub(crate) index_line: String,
    archive: Vec<u8>,
}

pub(crate) fn release(
    name: &str,
    version: &str,
    dependencies: &serde_json::Value,
    files: &[(&str, &str)],
) -> Release {
    let archive = crate_archive_with_files(name, version, files);
    let index_line = serde_json::json!({
        "name": name,
        "vers": version,
        "deps": dependencies,
        "cksum": format!("{:x}", Sha256::digest(&archive)),
        "features": {},
        "yanked": false,
        "v": 1,
    })
    .to_string();
    Release { index_line, archive }
}

/// The index line of `release`, dated `pubtime`.
pub(crate) fn published_at(release: &Release, pubtime: &str) -> String {
    let mut line: serde_json::Value = serde_json::from_str(&release.index_line).unwrap();
    line["pubtime"] = pubtime.into();
    line.to_string()
}

/// The publish time of a release made just now, as the index spells it.
pub(crate) fn now() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Serve the archive of `release` at most `downloads` times.
pub(crate) fn serve(
    registry: &mut mockito::ServerGuard,
    name: &str,
    version: &str,
    release: &Release,
    downloads: usize,
) -> mockito::Mock {
    registry
        .mock("GET", format!("/dl/{name}/{version}").as_str())
        .with_body(&release.archive)
        .expect(downloads)
        .create()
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

fn stdout_of(mut command: Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn dlx_builds_and_runs_the_executable_of_a_crate() {
    let mut registry = registry();
    let demo = release(
        "demo",
        "1.0.0",
        &serde_json::json!([]),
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
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{}\n", demo.index_line))
        .create();
    let download = serve(&mut registry, "demo", "1.0.0", &demo, 1);
    let root = TempDir::new().unwrap();
    let url = registry.url();

    // A build runs build scripts.
    dlx(&root, &url, &["--ignore-scripts", "crate:demo@1"]).assert().failure();
    let stdout = stdout_of(dlx(&root, &url, &["crate:demo@1", "hello", "world"]));
    assert!(stdout.contains("demo hello world"), "{stdout}");
    // The executables are kept, so the crate is neither downloaded nor
    // built again.
    let stdout = stdout_of(dlx(&root, &url, &["--package=crate:demo", "demo-extra"]));
    assert!(stdout.contains("extra"), "{stdout}");
    download.assert();
    let stdout =
        stdout_of(dlx(&root, &url, &["--package=crate:demo", "-c", "demo-extra && demo shell"]));
    assert!(stdout.contains("extra") && stdout.contains("demo shell"), "{stdout}");

    let stdout = stdout_of(dlx(&root, &url, &["pkg:cargo/demo@1.0.0", "purl"]));
    assert!(stdout.contains("demo purl"), "{stdout}");
    download.assert();

    dlx(&root, &url, &["--package=crate:demo", "missing"]).assert().failure();
    dlx(&root, &url, &["crate:demo@2"]).assert().failure();
}

#[test]
fn dlx_builds_a_crate_with_the_dependencies_its_lockfile_pins() {
    let mut registry = registry();
    let dep = |version: &str, says: &str| {
        release(
            "dep",
            version,
            &serde_json::json!([]),
            &[
                (
                    "Cargo.toml",
                    &format!(
                        "[package]\nname = \"dep\"\nversion = \"{version}\"\nedition = \"2021\"\n",
                    ),
                ),
                ("src/lib.rs", &format!("pub const SAYS: &str = \"{says}\";\n")),
            ],
        )
    };
    let pinned = dep("1.0.0", "pinned");
    let newer = dep("1.1.0", "newer");
    let pinned_checksum = format!("{:x}", Sha256::digest(&pinned.archive));
    let app = release(
        "app",
        "1.0.0",
        &serde_json::json!([{
            "name": "dep",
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
                "[package]\nname = \"app\"\nversion = \"1.0.0\"\nedition = \"2021\"\n\n[dependencies]\ndep = \"1\"\n",
            ),
            (
                "Cargo.lock",
                &format!(
                    "version = 4\n\n[[package]]\nname = \"app\"\nversion = \"1.0.0\"\ndependencies = [\n \"dep\",\n]\n\n[[package]]\nname = \"dep\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{pinned_checksum}\"\n",
                ),
            ),
            ("src/main.rs", "fn main() { println!(\"app says {}\", dep::SAYS); }\n"),
        ],
    );
    registry
        .mock("GET", "/3/a/app")
        .with_body(format!("{}\n", app.index_line))
        .create();
    registry
        .mock("GET", "/3/d/dep")
        .with_body(format!("{}\n{}\n", pinned.index_line, newer.index_line))
        .create();
    let downloads = [
        serve(&mut registry, "app", "1.0.0", &app, 1),
        serve(&mut registry, "dep", "1.0.0", &pinned, 1),
        serve(&mut registry, "dep", "1.1.0", &newer, 0),
    ];
    let root = TempDir::new().unwrap();

    let stdout = stdout_of(dlx(&root, &registry.url(), &["crate:app"]));

    assert!(stdout.contains("app says pinned"), "{stdout}");
    for download in &downloads {
        download.assert();
    }
}
