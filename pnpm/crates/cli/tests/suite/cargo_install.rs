//! `pnpm install` against a Cargo workspace, resolving and downloading
//! through the Cargo registry `registries` selects.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_cargo_resolver::CRATES_IO_SOURCE;
use pnpm_testing_utils_registry::{
    diagnostics::assert_diagnostic_contains,
    git_repo::GitRepoFixture,
};
use sha2::{
    Digest,
    Sha256,
};
use std::{
    fs,
    path::Path,
    process::Command,
};
use tempfile::TempDir;

/// A `.crate` archive holding the one source file a dependent needs, laid
/// out under the `<name>-<version>` root `cargo` expects.
pub(crate) fn crate_archive(name: &str, version: &str) -> Vec<u8> {
    crate_archive_with_manifest(
        name,
        version,
        &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n"),
    )
}

fn crate_archive_with_manifest(name: &str, version: &str, manifest: &str) -> Vec<u8> {
    crate_archive_with_files(
        name,
        version,
        &[("Cargo.toml", manifest), ("src/lib.rs", "pub fn answer() -> u8 { 42 }\n")],
    )
}

/// A `.crate` archive holding `files` under its `<name>-<version>` root.
pub(crate) fn crate_archive_with_files(
    name: &str,
    version: &str,
    files: &[(&str, &str)],
) -> Vec<u8> {
    let root = format!("{name}-{version}");
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (path, contents) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{root}/{path}"), contents.as_bytes())
            .unwrap();
    }
    builder
        .into_inner()
        .unwrap()
        .finish()
        .unwrap()
}

pub(super) fn cargo_workspace(index_url: &str, dependencies: &str, source: &str) -> TempDir {
    let root = TempDir::new().expect("create Cargo workspace");
    std::fs::create_dir(root.path().join("src")).expect("create Cargo source directory");
    std::fs::write(root.path().join("src/lib.rs"), source).expect("write Cargo source");
    std::fs::write(
        root.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n{dependencies}",
        ),
    )
    .expect("write Cargo manifest");
    std::fs::write(
        root.path().join("pnpm-workspace.yaml"),
        format!("cargo:\n  enabled: true\nregistries:\n  {index_url}:\n    ecosystem: cargo\n"),
    )
    .expect("enable Cargo dependency management");
    root
}

pub(super) fn install_in(root: &TempDir, args: &[&str]) {
    let cargo_home = TempDir::new().expect("create isolated Cargo home");
    install_command(root, &cargo_home, args).assert().success();
}

fn install_command(root: &TempDir, cargo_home: &TempDir, args: &[&str]) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(root.path())
        .with_env("CARGO_HOME", cargo_home.path())
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
        .with_args(args)
}

#[test]
fn install_resolves_and_downloads_through_the_configured_registry() {
    let mut registry = mockito::Server::new();
    let archive = crate_archive("demo", "1.0.0");
    let checksum = format!("{:x}", Sha256::digest(&archive));
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    let index_mock = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n",
            serde_json::json!({
                "name": "demo",
                "vers": "1.0.0",
                "deps": [],
                "cksum": checksum,
                "features": {},
                "yanked": false,
                "v": 1,
            }),
        ))
        .expect(1)
        .create();
    let download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&archive)
        .expect(1)
        .create();
    let root = cargo_workspace(&registry.url(), "demo = \"1\"\n", "pub use demo::answer;\n");

    install_in(&root, &["install"]);

    let lockfile =
        std::fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    // pnpm reaches the configured registry by replacing `[source.crates-io]`,
    // and a lockfile records the replaced source rather than its replacement.
    assert!(lockfile.contains(&format!(r#"source = "{CRATES_IO_SOURCE}""#)), "{lockfile}");
    assert!(
        root.path()
            .join(".pnpm/crates/crates-io/demo-1.0.0/src/lib.rs")
            .is_file(),
    );
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["check", "--locked", "--offline"])
        .assert()
        .success();
    assert_eq!(
        std::fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock"),
        lockfile,
    );

    index_mock.assert();
    download_mock.assert();
}

#[test]
fn install_resolves_past_a_candidate_whose_dependency_is_yanked() {
    let mut registry = mockito::Server::new();
    let demo = crate_archive("demo", "1.0.0");
    let helper = crate_archive("helper", "1.0.0");
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    // `demo` 1.0.0-beta.1 shares a compatibility line with the version the
    // workspace asks for, so the solver weighs it, and the `helper` it needs
    // is in the index only as a yanked release. The workspace depends on
    // `helper` itself, which is what fetches that index entry.
    let _demo_index_mock = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n{}\n",
            serde_json::json!({
                "name": "demo", "vers": "1.0.0-beta.1",
                "deps": [{
                    "name": "helper", "req": "^2", "features": [], "optional": false,
                    "default_features": true, "target": null, "kind": "normal",
                }],
                "cksum": format!("{:x}", Sha256::digest("demo 1.0.0-beta.1")),
                "features": {}, "yanked": false, "v": 1,
            }),
            serde_json::json!({
                "name": "demo", "vers": "1.0.0", "deps": [],
                "cksum": format!("{:x}", Sha256::digest(&demo)),
                "features": {}, "yanked": false, "v": 1,
            }),
        ))
        .create();
    let _helper_index_mock = registry
        .mock("GET", "/he/lp/helper")
        .with_body(format!(
            "{}\n{}\n",
            serde_json::json!({
                "name": "helper", "vers": "1.0.0", "deps": [],
                "cksum": format!("{:x}", Sha256::digest(&helper)),
                "features": {}, "yanked": false, "v": 1,
            }),
            serde_json::json!({
                "name": "helper", "vers": "2.0.0", "deps": [],
                "cksum": format!("{:x}", Sha256::digest("helper 2.0.0")),
                "features": {}, "yanked": true, "v": 1,
            }),
        ))
        .create();
    let _demo_download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&demo)
        .create();
    let _helper_download_mock = registry
        .mock("GET", "/dl/helper/1.0.0")
        .with_body(&helper)
        .create();
    let root = cargo_workspace(
        &registry.url(),
        "demo = \"1\"\nhelper = \"1\"\n",
        "pub use demo::answer;\n",
    );

    install_in(&root, &["install"]);

    let lockfile =
        std::fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    assert!(lockfile.contains(r#"name = "demo""#), "{lockfile}");
    assert!(lockfile.contains(r#"name = "helper""#), "{lockfile}");
    assert!(!lockfile.contains("beta"), "{lockfile}");
    // Offline, so the graph cargo reads is the one the install vendored.
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["metadata", "--locked", "--offline", "--format-version", "1"])
        .assert()
        .success();
}

/// A dependency that names the configured registry is locked against it,
/// not against the crates.io source that replacement serves it through.
#[test]
fn install_keeps_the_source_a_named_registry_dependency_declares() {
    let mut registry = mockito::Server::new();
    let demo = crate_archive("demo", "1.0.0");
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    let _index_mock = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n",
            serde_json::json!({
                "name": "demo", "vers": "1.0.0", "deps": [],
                "cksum": format!("{:x}", Sha256::digest(&demo)),
                "features": {}, "yanked": false, "v": 1,
            }),
        ))
        .create();
    let _download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&demo)
        .create();
    let root = cargo_workspace(&registry.url(), "", "");
    // The registry definition is the user's own; pnpm keeps it and appends
    // its managed block.
    fs::create_dir_all(root.path().join(".cargo")).unwrap();
    fs::write(
        root.path().join(".cargo/config.toml"),
        format!("[registries.mock]\nindex = \"sparse+{}/\"\n", registry.url()),
    )
    .unwrap();
    fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\ndemo = { version = \"1\", registry = \"mock\" }\n",
    )
    .unwrap();

    install_in(&root, &["install"]);

    let lockfile = fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    assert!(lockfile.contains(&format!(r#"source = "sparse+{}/""#, registry.url())), "{lockfile}");
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["metadata", "--locked", "--offline", "--format-version", "1"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(root.path().join("Cargo.lock")).unwrap(), lockfile);
}

/// A packager builds a checkout with Cargo alone, after `pnpm install` has
/// written `.cargo/config.toml` and without the `.pnpm` directory.
#[test]
fn cargo_builds_the_checkout_without_the_vendored_sources() {
    let mut registry = mockito::Server::new();
    let archive = crate_archive("demo", "1.0.0");
    let checksum = format!("{:x}", Sha256::digest(&archive));
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({ "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()) })
                .to_string(),
        )
        .create();
    let _index_mock = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n",
            serde_json::json!({
                "name": "demo",
                "vers": "1.0.0",
                "deps": [],
                "cksum": checksum,
                "features": {},
                "yanked": false,
                "v": 1,
            }),
        ))
        .create();
    let _download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&archive)
        .create();
    let root = cargo_workspace(&registry.url(), "demo = \"1\"\n", "pub use demo::answer;\n");
    install_in(&root, &["install"]);
    fs::remove_dir_all(root.path().join(".pnpm")).unwrap();
    let cargo_home = TempDir::new().unwrap();
    fs::write(
        cargo_home.path().join("config.toml"),
        format!(
            "[source.crates-io]\nreplace-with = \"mock\"\n\n[source.mock]\nregistry = \"sparse+{}/\"\n",
            registry.url(),
        ),
    )
    .unwrap();

    Command::new("cargo")
        .with_current_dir(root.path())
        .with_env("CARGO_HOME", cargo_home.path())
        .with_args(["check", "--locked"])
        .assert()
        .success();
}

#[test]
fn offline_install_without_registry_crates_never_reads_the_registry_config() {
    let root = cargo_workspace("https://registry.example.test/index/", "", "");

    install_in(&root, &["install", "--offline"]);

    assert!(root.path().join("Cargo.lock").is_file());
    let config = std::fs::read_to_string(root.path().join(".pnpm/crates/config.toml"))
        .expect("read managed Cargo configuration");
    assert!(config.contains(r#"registry = "sparse+https://registry.example.test/index/""#));
}

#[test]
fn install_accepts_unversioned_path_dependency_on_prerelease_workspace_member() {
    let root = TempDir::new().expect("create Cargo workspace");
    fs::write(root.path().join("pnpm-workspace.yaml"), "cargo:\n  enabled: true\n")
        .expect("enable Cargo");
    fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n",
    )
    .expect("write workspace Cargo.toml");
    let shared = root.path().join("crates/shared");
    fs::create_dir_all(shared.join("src")).expect("create shared src");
    fs::write(shared.join("src/lib.rs"), "pub fn answer() -> u8 { 42 }\n")
        .expect("write shared lib.rs");
    fs::write(
        shared.join("Cargo.toml"),
        "[package]\nname = \"shared\"\nversion = \"0.1.0-alpha.1\"\nedition = \"2021\"\n",
    )
    .expect("write shared Cargo.toml");

    let app = root.path().join("crates/app");
    fs::create_dir_all(app.join("src")).expect("create app src");
    fs::write(app.join("src/main.rs"), "fn main() { let _ = shared::answer(); }\n")
        .expect("write app main.rs");
    fs::write(
        app.join("Cargo.toml"),
        concat!(
            "[package]\n",
            "name = \"app\"\n",
            "version = \"0.1.0\"\n",
            "edition = \"2021\"\n\n",
            "[dependencies]\n",
            "shared = { path = \"../shared\" }\n",
        ),
    )
    .expect("write app Cargo.toml");

    install_in(&root, &["install", "--offline"]);
    install_in(&root, &["install", "--frozen-lockfile", "--offline"]);

    let lockfile = fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    assert!(lockfile.contains(r#"version = "0.1.0-alpha.1""#), "{lockfile}");
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["check", "--locked", "--offline"])
        .assert()
        .success();
}

/// Write a library crate named `name` at `dir`, with `manifest_tail` after
/// its `[package]`.
fn write_library(dir: &Path, name: &str, manifest_tail: &str) {
    fs::create_dir_all(dir.join("src")).expect("create library source directory");
    fs::write(dir.join("src/lib.rs"), "").expect("write library source");
    fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n{manifest_tail}",
        ),
    )
    .expect("write library Cargo.toml");
}

#[test]
fn install_locks_a_path_dependency_outside_the_workspace() {
    let outside = TempDir::new().expect("create a directory outside the workspace");
    let path_of = |name: &str| {
        outside
            .path()
            .join(name)
            .display()
            .to_string()
    };
    write_library(&outside.path().join("opt"), "opt", "");
    write_library(&outside.path().join("devonly"), "devonly", "");
    write_library(
        &outside.path().join("libfoo"),
        "libfoo",
        &format!(
            "[dependencies]\nopt = {{ path = '{}', optional = true }}\n\n[dev-dependencies]\ndevonly = {{ path = '{}' }}\n\n[features]\nx = [\"dep:opt\"]\n",
            path_of("opt"),
            path_of("devonly"),
        ),
    );
    let root = TempDir::new().expect("create Cargo workspace");
    fs::write(root.path().join("pnpm-workspace.yaml"), "cargo:\n  enabled: true\n")
        .expect("enable Cargo");
    write_library(
        root.path(),
        "app",
        &format!(
            "[dependencies]\nlibfoo = {{ path = '{}', features = [\"x\"] }}\n",
            path_of("libfoo"),
        ),
    );

    install_in(&root, &["install", "--offline"]);
    install_in(&root, &["install", "--frozen-lockfile", "--offline"]);

    let lockfile = fs::read_to_string(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    assert!(lockfile.contains(r#"name = "libfoo""#), "{lockfile}");
    assert!(lockfile.contains(r#"name = "opt""#), "{lockfile}");
    assert!(!lockfile.contains("devonly"), "{lockfile}");
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["check", "--locked", "--offline"])
        .assert()
        .success();

    let libfoo_manifest = outside.path().join("libfoo/Cargo.toml");
    fs::write(
        &libfoo_manifest,
        fs::read_to_string(&libfoo_manifest)
            .expect("read libfoo Cargo.toml")
            .replace(r#"version = "0.1.0""#, r#"version = "0.2.0""#),
    )
    .expect("write libfoo Cargo.toml");
    let cargo_home = TempDir::new().expect("create isolated Cargo home");
    let output =
        install_command(&root, &cargo_home, &["install", "--frozen-lockfile", "--offline"])
            .output()
            .expect("run pnpm install");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert_diagnostic_contains(
        &stderr,
        "app depends on libfoo =0.2.0, but Cargo.lock locks libfoo 0.1.0",
    );
}

#[test]
fn frozen_install_rejects_a_lockfile_that_does_not_satisfy_the_manifest() {
    let mut registry = mockito::Server::new();
    let archive = crate_archive("demo", "1.0.0");
    let checksum = format!("{:x}", Sha256::digest(&archive));
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    let _index_mock = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n",
            serde_json::json!({
                "name": "demo",
                "vers": "1.0.0",
                "deps": [],
                "cksum": checksum,
                "features": {},
                "yanked": false,
                "v": 1,
            }),
        ))
        .create();
    let _download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&archive)
        .create();
    let root = cargo_workspace(&registry.url(), "demo = \"1\"\n", "pub use demo::answer;\n");
    install_in(&root, &["install"]);
    install_in(&root, &["install", "--frozen-lockfile"]);
    let lockfile = fs::read(root.path().join("Cargo.lock")).expect("read Cargo.lock");
    let manifest = root.path().join("Cargo.toml");
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .expect("read Cargo manifest")
            .replace(r#"demo = "1""#, r#"demo = "=1.0.1""#),
    )
    .expect("write Cargo manifest");

    let cargo_home = TempDir::new().expect("create isolated Cargo home");
    let output = install_command(&root, &cargo_home, &["install", "--frozen-lockfile"])
        .output()
        .expect("run pnpm install");

    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("A frozen install must fail on a stale Cargo.lock: {output:?}");
    assert!(!output.status.success());
    assert_diagnostic_contains(
        &stderr,
        "app depends on demo =1.0.1, but Cargo.lock locks demo 1.0.0",
    );
    assert_diagnostic_contains(&stderr, "ERR_PNPM_OUTDATED_LOCKFILE");
    assert_eq!(fs::read(root.path().join("Cargo.lock")).expect("read Cargo.lock"), lockfile);
}

fn append_manifest_section(manifest: &Path, section: &str) {
    let mut contents = fs::read_to_string(manifest).expect("read Cargo manifest");
    contents.push_str(section);
    fs::write(manifest, contents).expect("write Cargo manifest");
}

/// A repository holding a Cargo workspace of two crates, `patched` and
/// the `sibling` it depends on by path. Both take their version from the
/// workspace, which the vendored copies must carry on their own.
fn patched_repository(root: &Path) -> GitRepoFixture {
    let repository = GitRepoFixture::init(root, "patched");
    repository.write_file(
        "Cargo.toml",
        "[workspace]\nmembers = [\"patched\", \"sibling\"]\n\n[workspace.package]\nversion = \"1.0.0\"\nedition = \"2024\"\n",
    );
    repository.write_file(
        "patched/Cargo.toml",
        "[package]\nname = \"patched\"\nversion.workspace = true\nedition.workspace = true\n\n[dependencies]\nsibling = { path = \"../sibling\", version = \"1.0.0\" }\n",
    );
    repository.write_file("patched/src/lib.rs", "pub fn patched() -> u8 { sibling::seven() }\n");
    repository.write_file(
        "sibling/Cargo.toml",
        "[package]\nname = \"sibling\"\nversion.workspace = true\nedition.workspace = true\n",
    );
    repository.write_file("sibling/src/lib.rs", "pub fn seven() -> u8 { 7 }\n");
    repository
}

#[test]
fn install_vendors_a_git_patched_crate_beside_the_registry_crates() {
    let mut registry = mockito::Server::new();
    let archive = crate_archive("demo", "1.0.0");
    let checksum = format!("{:x}", Sha256::digest(&archive));
    let _config_mock = registry
        .mock("GET", "/config.json")
        .with_body(
            serde_json::json!({
                "dl": format!("{}/dl/{{crate}}/{{version}}", registry.url()),
                "api": registry.url(),
            })
            .to_string(),
        )
        .create();
    let _download_mock = registry
        .mock("GET", "/dl/demo/1.0.0")
        .with_body(&archive)
        .create();
    let root = cargo_workspace(
        &registry.url(),
        "demo = \"1\"\npatched = \"1\"\n",
        "pub use demo::answer;\npub use patched::patched;\n",
    );
    // Outside the workspace: a manifest under it would be discovered as a
    // Cargo workspace of its own.
    let outside = TempDir::new().expect("create a repository directory");
    let repository = patched_repository(outside.path());
    let repository_url = repository.file_url();
    let commit = repository.commit("init");
    append_manifest_section(
        &root.path().join("Cargo.toml"),
        &format!(
            "\n[patch.crates-io]\npatched = {{ git = \"{repository_url}\", rev = \"{commit}\" }}\n",
        ),
    );
    let lockfile = format!(
        concat!(
            "version = 4\n\n",
            "[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n",
            "dependencies = [\n \"demo\",\n \"patched\",\n]\n\n",
            "[[package]]\nname = \"demo\"\nversion = \"1.0.0\"\n",
            "source = \"{crates_io}\"\nchecksum = \"{checksum}\"\n\n",
            "[[package]]\nname = \"patched\"\nversion = \"1.0.0\"\n",
            "source = \"git+{repository_url}?rev={commit}#{commit}\"\n",
            "dependencies = [\n \"sibling\",\n]\n\n",
            "[[package]]\nname = \"sibling\"\nversion = \"1.0.0\"\n",
            "source = \"git+{repository_url}?rev={commit}#{commit}\"\n",
        ),
        crates_io = CRATES_IO_SOURCE,
        checksum = checksum,
        repository_url = repository_url,
        commit = commit,
    );
    std::fs::write(root.path().join("Cargo.lock"), &lockfile).unwrap();

    install_in(&root, &["install", "--frozen-lockfile"]);

    assert_eq!(fs::read_to_string(root.path().join("Cargo.lock")).unwrap(), lockfile);
    assert!(
        root.path()
            .join(".pnpm/crates/crates-io/demo-1.0.0/src/lib.rs")
            .is_file(),
    );
    assert!(
        root.path()
            .join(".pnpm/crates/git/patched-1.0.0/src/lib.rs")
            .is_file(),
    );
    assert!(
        root.path()
            .join(".pnpm/crates/git/sibling-1.0.0/src/lib.rs")
            .is_file(),
    );
    let config = fs::read_to_string(root.path().join(".pnpm/crates/config.toml")).unwrap();
    assert!(
        config.contains(&format!(r#"[source."git+{repository_url}?rev={commit}"]"#)),
        "{config}",
    );
    assert!(config.contains(r#"replace-with = "pnpm-git""#), "{config}");
    // Offline, so the revision has to come from what the install vendored.
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["check", "--locked", "--offline"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(root.path().join("Cargo.lock")).unwrap(), lockfile);
}

#[test]
fn a_workspace_with_a_cargo_patch_is_not_resolved_from_the_registry() {
    let root = cargo_workspace("https://registry.example.test/index/", "demo = \"1\"\n", "");
    append_manifest_section(
        &root.path().join("Cargo.toml"),
        "\n[patch.crates-io]\ndemo = { git = \"https://example.test/demo\" }\n",
    );

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(root.path())
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
        .with_args(["install", "--offline"])
        .output()
        .expect("run pnpm install");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    // One word: a diagnostic wraps at a width the path length decides.
    assert!(stderr.contains("registries"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn reuses_workspace_metadata_with_aliased_paths_and_nested_workspaces() {
    use std::os::unix::fs::PermissionsExt;

    let repository = TempDir::new().unwrap();
    let root = repository.path().join("workspace");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("pnpm-workspace.yaml"), "packages: []\ncargo:\n  enabled: true\n").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    for (name, workspace) in [("a", ""), ("b", ""), ("c", ""), ("a/nested", "[workspace]\n")] {
        let project = root.join(name);
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("src/lib.rs"), "").unwrap();
        let package = name.replace('/', "-");
        fs::write(project.join("Cargo.toml"), format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{workspace}")).unwrap();
    }
    for project in [&root, &root.join("a/nested")] {
        Command::new("cargo")
            .with_args(["generate-lockfile", "--offline"])
            .with_current_dir(project)
            .assert()
            .success();
    }
    let original_path = std::env::var_os("PATH").unwrap();
    let cargo = std::env::split_paths(&original_path)
        .map(|directory| directory.join("cargo"))
        .find(|path| path.is_file())
        .expect("cargo on PATH");
    let bin = repository.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let wrapper = bin.join("cargo");
    fs::write(
        &wrapper,
        "#!/bin/sh\nprintf '%s\\n' \"$1\" >> \"$CARGO_CALL_LOG\"\nexec \"$REAL_CARGO\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&original_path)))
            .unwrap();
    let log = repository.path().join("cargo-calls");
    for alias in [root.clone(), root.join("../workspace"), std::path::PathBuf::from(".")] {
        fs::write(&log, "").unwrap();
        Command::cargo_bin("pnpm")
            .unwrap()
            .with_current_dir(&root)
            .with_args(["install", "--frozen-lockfile"])
            .with_env("PATH", &path)
            .with_env("REAL_CARGO", &cargo)
            .with_env("CARGO_CALL_LOG", &log)
            .with_env("NPM_CONFIG_WORKSPACE_DIR", &alias)
            .with_env("PNPM_CONFIG_CACHE_DIR", repository.path().join("cache"))
            .with_env("PNPM_CONFIG_STORE_DIR", repository.path().join("store"))
            .assert()
            .success();
        assert_eq!(fs::read_to_string(&log).unwrap(), "metadata\nmetadata\n", "{alias:?}");
    }
}

#[test]
fn install_does_not_parse_or_modify_excluded_cargo_workspaces() {
    let root = TempDir::new().unwrap();
    fs::write(
        root.path().join("pnpm-workspace.yaml"),
        "packages:\n  - 'crates/*'\n  - '!fixtures/**'\ncargo:\n  enabled: true\n",
    )
    .unwrap();
    fs::write(
        root.path().join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"crates/selected\"]\nexclude = [\"fixtures/excluded\"]\n",
    )
    .unwrap();
    let selected = root.path().join("crates/selected");
    fs::create_dir_all(selected.join("src")).unwrap();
    fs::write(selected.join("src/lib.rs"), "").unwrap();
    fs::write(
        selected.join("Cargo.toml"),
        "[package]\nname = \"selected\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let excluded = root.path().join("fixtures/excluded");
    fs::create_dir_all(&excluded).unwrap();
    fs::write(excluded.join("Cargo.toml"), "not valid TOML\n").unwrap();
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["generate-lockfile", "--offline"])
        .assert()
        .success();

    let args = ["install", "--frozen-lockfile", "--ignore-scripts", "--offline"];
    install_in(&root, &args);
    eprintln!("The selected Cargo workspace must receive source configuration");
    assert!(
        root.path()
            .join(".cargo/config.toml")
            .is_file(),
    );

    fs::create_dir_all(excluded.join("src")).unwrap();
    fs::write(excluded.join("src/lib.rs"), "").unwrap();
    fs::write(
        excluded.join("Cargo.toml"),
        "[package]\nname = \"excluded\"\nversion = \"0.0.0\"\nedition = \"2021\"\n[workspace]\n",
    )
    .unwrap();
    Command::new("cargo")
        .with_current_dir(&excluded)
        .with_args(["generate-lockfile", "--offline"])
        .assert()
        .success();
    let excluded_lock = fs::read(excluded.join("Cargo.lock")).unwrap();

    install_in(&root, &args);
    assert_eq!(fs::read(excluded.join("Cargo.lock")).unwrap(), excluded_lock);
    eprintln!("The excluded workspace must not receive pnpm files");
    assert!(!excluded.join(".cargo").exists());
    assert!(!excluded.join(".pnpm").exists());
}

mod lockfile_features;
mod store_prune;

#[test]
fn remove_aliased_crates_by_name_and_package_url() {
    for selector in ["crate:example-crate", "pkg:cargo/example-crate"] {
        let root = cargo_workspace(
            "https://registry.example.test/index/",
            r#"local = { package = "example-crate", version = "1" }"#,
            "",
        );
        install_in(&root, &["remove", "--lockfile-only", selector]);
        let manifest = std::fs::read_to_string(root.path().join("Cargo.toml")).unwrap();
        assert!(!manifest.contains("local"), "{manifest}");
        let lock = std::fs::read_to_string(root.path().join("Cargo.lock")).unwrap();
        assert!(!lock.contains("example-crate"), "{lock}");
        assert!(
            !root
                .path()
                .join("package.json")
                .exists(),
        );
    }
}

#[test]
fn remove_crate_prunes_existing_lock_and_preserves_other_locked_packages() {
    let root = cargo_workspace(
        "https://registry.example.test/index/",
        "obsolete = { path = 'obsolete' }\nkept = { path = 'kept' }\n[workspace]\nmembers=['kept']",
        "",
    );
    for name in ["obsolete", "kept"] {
        let dir = root.path().join(name);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname='{name}'\nversion='1.2.3'\nedition='2021'\n"),
        )
        .unwrap();
    }
    Command::new("cargo")
        .with_current_dir(root.path())
        .with_args(["generate-lockfile", "--offline"])
        .assert()
        .success();
    let lock_path = root.path().join("Cargo.lock");
    assert!(std::fs::read_to_string(&lock_path).unwrap().contains(r#"name = "obsolete""#));
    install_in(&root, &["remove", "--lockfile-only", "crate:obsolete"]);
    let lock = std::fs::read_to_string(lock_path).unwrap();
    assert!(!lock.contains("obsolete"), "{lock}");
    assert!(lock.contains("name = \"kept\"\nversion = \"1.2.3\""), "{lock}");
}
