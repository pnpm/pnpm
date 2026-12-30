//! `pnpm add -g crate:<name>`: the executables of a crate, installed
//! globally.

use crate::dlx_crate::{
    Release,
    now,
    published_at,
    registry,
    release,
    serve,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils::command_env::CommandTestExt;
use sha2::Digest as _;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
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
/// index and its `rust` path as the Rust distribution server. The toolchain is left to the `cargo` that runs the tests.
fn pnpm(root: &TempDir, index_url: &str, args: &[&str]) -> Output {
    let config_dir = root.path().join("config/pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.yaml"),
        format!(
            "registries:\n  {index_url}:\n    ecosystem: cargo\ntools:\n  rust:\n    mirror: '{index_url}/rust'\n",
        ),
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
    let exe = std::env::consts::EXE_SUFFIX;
    let output = Command::new(global_bin(root).join(format!("{name}{exe}")))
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

fn install_young_demo(root: &TempDir, url: &str) {
    succeed(&pnpm(
        root,
        url,
        &["add", "-g", "crate:demo@1.1.0", "--config.minimum-release-age-strict=false"],
    ));
}

#[test]
fn an_update_keeps_an_installed_release_newer_than_minimum_release_age_allows() {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let mature = demo("1.0.0");
    let young = demo("1.1.0");
    let downloads = [
        serve(&mut registry, "demo", "1.0.0", &mature, 0),
        serve(&mut registry, "demo", "1.1.0", &young, 1),
    ];
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n{}\n",
            published_at(&mature, "2020-01-01T00:00:00Z"),
            published_at(&young, &now()),
        ))
        .create();

    install_young_demo(&root, &url);
    assert_eq!(listed_version(&root, &url), "1.1.0");

    succeed(&pnpm(&root, &url, &["update", "-g", "--latest", "crate:demo"]));

    assert_eq!(listed_version(&root, &url), "1.1.0");
    assert!(run_global_bin(&root, "demo", &[]).contains("demo 1.1.0"));
    for mock in &downloads {
        mock.assert();
    }
}

#[test]
fn an_update_keeps_an_installed_release_that_was_yanked() {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let mature = demo("1.0.0");
    let installed = demo("1.1.0");
    let young = demo("1.2.0");
    serve(&mut registry, "demo", "1.0.0", &mature, 0);
    serve(&mut registry, "demo", "1.1.0", &installed, 1);
    serve(&mut registry, "demo", "1.2.0", &young, 0);
    let mature_line = published_at(&mature, "2020-01-01T00:00:00Z");
    let installed_line = published_at(&installed, &now());
    let young_line = published_at(&young, &now());
    let index = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{mature_line}\n{installed_line}\n"))
        .create();
    install_young_demo(&root, &url);

    index.remove();
    let mut yanked: serde_json::Value = serde_json::from_str(&installed_line).unwrap();
    yanked["yanked"] = true.into();
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{mature_line}\n{yanked}\n{young_line}\n"))
        .create();
    succeed(&pnpm(&root, &url, &["update", "-g", "--latest", "crate:demo"]));

    assert_eq!(listed_version(&root, &url), "1.1.0");
    assert!(run_global_bin(&root, "demo", &[]).contains("demo 1.1.0"));
}

/// `pnpm update -g --latest` output for `demo` installed at `1.1.0`, with
/// every listed release published just now.
fn update_among_young_releases(versions: &[&str], before_update: impl FnOnce(&TempDir)) -> String {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let mut index = Vec::new();
    for &version in versions {
        let release = demo(version);
        serve(&mut registry, "demo", version, &release, usize::from(version == "1.1.0"));
        index.push(published_at(&release, &now()));
    }
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{}\n", index.join("\n")))
        .create();
    install_young_demo(&root, &url);
    before_update(&root);

    let update = pnpm(
        &root,
        &url,
        &["update", "-g", "--latest", "crate:demo", "--config.minimum-release-age-strict=false"],
    );
    let stdout = succeed(&update);
    assert_eq!(listed_version(&root, &url), "1.1.0");
    format!("{stdout}{}", String::from_utf8_lossy(&update.stderr))
}

#[test]
fn an_update_that_keeps_an_installed_release_does_not_warn_about_another() {
    let output = update_among_young_releases(&["1.0.0", "1.1.0", "1.2.0"], |_| {});
    assert!(!output.contains("using 1.0.0"), "{output}");
}

#[test]
fn an_update_that_picks_the_installed_release_does_not_warn() {
    let output = update_among_young_releases(&["1.1.0", "1.2.0"], |_| {});
    assert!(!output.contains("minimumReleaseAge"), "{output}");
}

#[test]
fn an_update_that_links_the_installed_release_again_warns_about_its_age() {
    let output = update_among_young_releases(&["1.1.0", "1.2.0"], |root| {
        fs::remove_file(global_bin(root).join(format!("demo{}", std::env::consts::EXE_SUFFIX)))
            .unwrap();
    });
    assert!(output.contains("Linked crate:demo 1.1.0 again"), "{output}");
    assert!(output.contains("minimumReleaseAge); using 1.1.0"), "{output}");
}

#[test]
fn an_update_that_links_a_kept_young_release_again_warns_about_its_age() {
    let output = update_among_young_releases(&["1.0.0", "1.1.0", "1.2.0"], |root| {
        fs::remove_file(global_bin(root).join(format!("demo{}", std::env::consts::EXE_SUFFIX)))
            .unwrap();
    });
    assert!(output.contains("Linked crate:demo 1.1.0 again"), "{output}");
    assert!(output.contains("Crate demo 1.1.0 was published less than"), "{output}");
    assert!(!output.contains("using 1.0.0"), "{output}");
}

#[test]
fn an_update_fails_rather_than_roll_back_when_the_index_drops_the_installed_release() {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let mature = demo("1.0.0");
    let installed = demo("1.1.0");
    let young = demo("1.2.0");
    serve(&mut registry, "demo", "1.0.0", &mature, 0);
    serve(&mut registry, "demo", "1.1.0", &installed, 1);
    serve(&mut registry, "demo", "1.2.0", &young, 0);
    let mature_line = published_at(&mature, "2020-01-01T00:00:00Z");
    let index = registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{mature_line}\n{}\n", published_at(&installed, &now())))
        .create();
    install_young_demo(&root, &url);

    index.remove();
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!("{mature_line}\n{}\n", published_at(&young, &now())))
        .create();
    let update = pnpm(&root, &url, &["update", "-g", "--latest", "crate:demo"]);

    assert!(!update.status.success());
    assert!(
        String::from_utf8_lossy(&update.stderr).contains("does not list crate demo 1.1.0"),
        "{}",
        String::from_utf8_lossy(&update.stderr),
    );
    assert_eq!(listed_version(&root, &url), "1.1.0");
}

#[test]
fn an_update_moves_from_a_prerelease_to_the_newest_stable_release() {
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let stable = demo("1.0.0");
    let young_stable = demo("1.1.0");
    let prerelease = demo("2.0.0-alpha.1");
    serve(&mut registry, "demo", "1.0.0", &stable, 1);
    serve(&mut registry, "demo", "1.1.0", &young_stable, 0);
    serve(&mut registry, "demo", "2.0.0-alpha.1", &prerelease, 1);
    // The age check holds back 1.1.0, which is older than the installed
    // prerelease, so the update still takes the newest mature stable release.
    registry
        .mock("GET", "/de/mo/demo")
        .with_body(format!(
            "{}\n{}\n{}\n",
            published_at(&stable, "2020-01-01T00:00:00Z"),
            published_at(&prerelease, "2020-02-01T00:00:00Z"),
            published_at(&young_stable, &now()),
        ))
        .create();
    succeed(&pnpm(&root, &url, &["add", "-g", "crate:demo@2.0.0-alpha.1"]));

    succeed(&pnpm(&root, &url, &["update", "-g", "--latest", "crate:demo"]));

    assert_eq!(listed_version(&root, &url), "1.0.0");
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
    // A program starts the command by its name, as rustc starts a linker.
    let by_name = Command::new("demo")
        .with_env("PATH", global_bin(&root))
        .output()
        .unwrap();
    assert!(succeed(&by_name).contains("demo 1.0.0"));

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
    let exe = std::env::consts::EXE_SUFFIX;
    fs::remove_file(global_bin(&root).join(format!("demo-extra{exe}"))).unwrap();
    succeed(&pnpm(&root, &url, &["update", "-g", "crate:demo", "pkg:cargo/demo"]));
    assert!(run_global_bin(&root, "demo-extra", &[]).contains("extra"));

    // An update replaces the scripts a command was linked as with an
    // executable, which another program can start.
    let names: &[&str] = if cfg!(windows) { &["demo", "demo.cmd", "demo.ps1"] } else { &["demo"] };
    let scripts = names
        .iter()
        .map(|name| global_bin(&root).join(name));
    fs::remove_file(global_bin(&root).join(format!("demo{exe}"))).unwrap();
    fs::remove_file(global_bin(&root).join(".pnpm-shim-v1-demo-target")).unwrap();
    for script in scripts.clone() {
        fs::write(script, "").unwrap();
    }
    succeed(&pnpm(&root, &url, &["update", "-g", "crate:demo"]));
    assert!(run_global_bin(&root, "demo", &["hello"]).contains("demo 1.0.0 hello"));
    let left = scripts
        .filter(|script| script.extension().is_some())
        .filter(|script| script.exists())
        .count();
    assert_eq!(left, 0);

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

/// A crate whose executable prints what it runs with.
fn envtool() -> Release {
    release(
        "envtool",
        "1.0.0",
        &serde_json::json!([]),
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"envtool\"\nversion = \"1.0.0\"\nedition = \"2021\"\n",
            ),
            (
                "src/main.rs",
                r#"fn main() {
    let var = |name| std::env::var(name).unwrap_or_else(|_| "unset".to_string());
    let path = std::env::var_os("PATH").unwrap();
    let first = std::env::split_paths(&path).next().unwrap();
    println!("home={}", var("RUSTUP_HOME"));
    println!("toolchain={}", var("RUSTUP_TOOLCHAIN"));
    println!("cargo_on_path={}", first.join(format!("cargo{}", std::env::consts::EXE_SUFFIX)).is_file());
}
"#,
            ),
        ],
    )
}

#[test]
fn a_crate_grouped_with_rustup_runs_with_the_rustup_pnpm_installs() {
    const RUSTUP: &[u8] = b"rustup";
    let mut registry = registry();
    let url = registry.url();
    let root = TempDir::new().unwrap();
    let envtool = envtool();
    serve(&mut registry, "envtool", "1.0.0", &envtool, 1);
    registry
        .mock("GET", "/en/vt/envtool")
        .with_body(format!("{}\n", envtool.index_line))
        .create();
    registry
        .mock("GET", "/rust/rustup/release-stable.toml")
        .with_body("schema-version = '1'\nversion = '1.29.3'\n")
        .create();
    let rustup = r"^/rust/rustup/archive/1\.29\.3/[^/]+/rustup-init(\.exe)?";
    registry
        .mock("GET", mockito::Matcher::Regex(format!("{rustup}$")))
        .with_body(RUSTUP)
        .expect(1)
        .create();
    registry
        .mock("GET", mockito::Matcher::Regex(format!(r"{rustup}\.sha256$")))
        .with_body(format!("{:x}  rustup-init\n", sha2::Sha256::digest(RUSTUP)))
        .create();
    let run = || {
        let exe = std::env::consts::EXE_SUFFIX;
        let output = Command::new(global_bin(&root).join(format!("envtool{exe}")))
            .with_env("RUSTUP_TOOLCHAIN", "outer")
            .output()
            .unwrap();
        succeed(&output)
    };

    succeed(&pnpm(&root, &url, &["add", "-g", "crate:envtool,rustup"]));
    let stdout = run();
    let home = stdout
        .lines()
        .find_map(|line| line.strip_prefix("home="))
        .unwrap();
    assert!(Path::new(home).ends_with("rustup/home"), "{stdout}");
    let settings = fs::read_to_string(Path::new(home).join("settings.toml")).unwrap();
    assert!(settings.contains(r#"default_toolchain = "stable""#), "{settings}");
    assert!(stdout.contains("toolchain=unset"), "{stdout}");
    assert!(stdout.contains("cargo_on_path=true"), "{stdout}");

    // An update puts back a shim that lost the record of what it runs.
    fs::remove_file(global_bin(&root).join(".pnpm-shim-v1-envtool-target")).unwrap();
    succeed(&pnpm(&root, &url, &["update", "-g", "crate:envtool"]));
    assert!(run().contains("cargo_on_path=true"));

    // Without rustup, the command runs with the toolchain its caller names.
    succeed(&pnpm(&root, &url, &["add", "-g", "crate:envtool"]));
    let stdout = run();
    assert!(!stdout.contains(home), "{stdout}");
    assert!(stdout.contains("toolchain=outer"), "{stdout}");
}
