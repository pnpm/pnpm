//! The Rust tool shims `pnpm shim add rust` writes: the toolchain a
//! project's `rust-toolchain.toml` or a rustup override names runs, and
//! outside such a project the next program of the same name on `PATH` does.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::command_env::CommandTestExt;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};
use tempfile::TempDir;

/// The command, isolated from the developer's pnpm and from the rustup
/// that may have started the test run: rustup sets `RUSTUP_TOOLCHAIN` and
/// `RUSTUP_HOME` for what it runs, and the shims look for it in
/// `CARGO_HOME`.
fn isolated(mut command: Command, root: &TempDir, cwd: &Path) -> Command {
    command = command.without_env("RUSTUP_TOOLCHAIN").without_env("RUSTUP_HOME");
    command
        .without_ambient_pnpm_config()
        .with_current_dir(cwd)
        .with_env("CARGO_HOME", cargo_home(root))
        .with_env("PNPM_HOME", root.path().join("pnpm-home"))
        .with_env("XDG_STATE_HOME", root.path().join("state"))
        .with_env("XDG_CONFIG_HOME", root.path().join("config"))
        .with_env("XDG_CACHE_HOME", root.path().join("cache-home"))
}

fn global_bin(root: &TempDir) -> PathBuf {
    root.path()
        .join("pnpm-home")
        .join("bin")
}

/// Add the Rust shims, with the store the dispatcher installs toolchains
/// into set in the global config.
fn add_rust_shims(root: &TempDir) {
    let config_dir = root.path().join("config/pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    // Nothing listens at the mirror, so a toolchain a test did not put in
    // the store fails the test rather than being downloaded.
    fs::write(
        config_dir.join("config.yaml"),
        format!(
            "storeDir: {}\ntools:\n  rust:\n    mirror: http://127.0.0.1:9\n",
            store_dir(root).display(),
        ),
    )
    .unwrap();
    let output = isolated(Command::cargo_bin("pnpm").unwrap(), root, root.path())
        .with_args(["shim", "add", "rust"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("cargo") && stdout.contains("rustc"), "{stdout}");
}

fn cargo_home(root: &TempDir) -> PathBuf {
    root.path().join("cargo-home")
}

fn store_dir(root: &TempDir) -> PathBuf {
    root.path().join("store")
}

#[test]
fn shim_add_rust_writes_a_shim_for_every_tool() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);

    let exe = std::env::consts::EXE_SUFFIX;
    for bin in [
        "cargo",
        "cargo-clippy",
        "cargo-fmt",
        "clippy-driver",
        "rustc",
        "rustdoc",
        "rustfmt",
        "rustup",
    ] {
        assert!(
            global_bin(&root)
                .join(format!("{bin}{exe}"))
                .exists(),
            "{bin}",
        );
    }
    let config = fs::read_to_string(root.path().join("config/pnpm/config.yaml")).unwrap();
    assert!(config.contains("rust: auto"), "{config}");
}

#[cfg(unix)]
fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn shim(root: &TempDir, cwd: &Path, name: &str, path: &[&Path]) -> Command {
    let path = std::env::join_paths(path).unwrap();
    isolated(Command::new(global_bin(root).join(name)), root, cwd).with_env("PATH", path)
}

/// A project that pins 1.95.0, whose toolchain is already in the store.
/// Its `cargo` reports its arguments, what the `rustc` on `PATH` says, and
/// the toolchain the rustup variables name.
#[cfg(unix)]
fn pinned_project(root: &TempDir) -> (PathBuf, PathBuf) {
    let project = root.path().join("project");
    fs::create_dir_all(project.join("crates/member")).unwrap();
    fs::write(project.join("rust-toolchain.toml"), "[toolchain]\nchannel = \"1.95.0\"\n").unwrap();
    let toolchain = seed_toolchain(root, "1.95.0", "pinned-cargo");
    write_script(
        &toolchain.join("bin/cargo"),
        r#"echo pinned-cargo "$@"; rustc; echo "$RUSTUP_TOOLCHAIN"; echo "$RUSTUP_HOME""#,
    );
    write_script(&toolchain.join("bin/rustc"), "echo pinned-rustc");
    (project, toolchain)
}

/// On a machine with rustup, the toolchain `rust-toolchain.toml` names
/// runs with its own `bin` first on `PATH`, and `RUSTUP_TOOLCHAIN` is its
/// directory, which a rustup proxy that Cargo runs takes.
#[cfg(unix)]
#[test]
fn with_rustup_a_bare_cargo_runs_the_toolchain_the_project_names() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let (project, toolchain) = pinned_project(&root);
    write_script(&cargo_home(&root).join("bin/rustup"), "exit 1");

    let output = shim(&root, &project.join("crates/member"), "cargo", &[&global_bin(&root)])
        .with_args(["build", "--release"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).lines().collect::<Vec<_>>(),
        ["pinned-cargo build --release", "pinned-rustc", toolchain.to_str().unwrap(), ""],
    );
}

/// Without rustup, the shims stand in for its proxies: the tools a tool
/// runs come back through them, and the rustup variables name the
/// toolchain where rustup would keep it.
#[cfg(unix)]
#[test]
fn without_rustup_a_bare_cargo_runs_the_toolchain_the_project_names() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let (project, toolchain) = pinned_project(&root);

    let output = shim(&root, &project.join("crates/member"), "cargo", &[&global_bin(&root)])
        .with_args(["build", "--release"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines = stdout.lines().collect::<Vec<_>>();
    let name = toolchain_name("1.95.0");
    assert_eq!(lines[..3], ["pinned-cargo build --release", "pinned-rustc", name.as_str()]);
    assert_eq!(
        fs::canonicalize(Path::new(lines[3]).join("toolchains").join(&name)).unwrap(),
        fs::canonicalize(&toolchain).unwrap(),
    );
}

#[cfg(unix)]
fn toolchain_name(channel: &str) -> String {
    pnpm_rust_toolchain::toolchain_name(&pnpm_rust_toolchain::Channel::parse(channel).unwrap())
        .unwrap()
}

/// The `rustup` shim says which toolchain applies and where its tools are,
/// as the tools that build against one toolchain ask.
#[cfg(unix)]
#[test]
fn without_rustup_the_rustup_shim_answers_from_the_store() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let (project, toolchain) = pinned_project(&root);
    let nightly = seed_toolchain(&root, "nightly-2026-01-01", "nightly-cargo");
    let global_bin = global_bin(&root);
    let rustup = |args: &[&str]| {
        let output = shim(&root, &project, "rustup", &[&global_bin])
            .with_args(args)
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let canonical = |path: &str| fs::canonicalize(path).unwrap();

    let (code, stdout, stderr) = rustup(&["show", "active-toolchain"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        stdout,
        format!(
            "{} (overridden by '{}')",
            toolchain_name("1.95.0"),
            // The shim reports the working directory with its links
            // resolved, which a temporary directory on macOS has.
            fs::canonicalize(project.join("rust-toolchain.toml")).unwrap().display(),
        ),
    );

    let (code, stdout, stderr) = rustup(&["which", "rustc"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert!(stdout.ends_with(&format!("toolchains/{}/bin/rustc", toolchain_name("1.95.0"))));
    assert_eq!(
        canonical(&stdout),
        canonical(
            toolchain
                .join("bin/rustc")
                .to_str()
                .unwrap()
        ),
    );

    let (code, stdout, stderr) = rustup(&["+nightly-2026-01-01", "which", "cargo"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        canonical(&stdout),
        canonical(
            nightly
                .join("bin/cargo")
                .to_str()
                .unwrap()
        ),
    );
    let (_, stdout, _) = rustup(&["+nightly-2026-01-01", "show", "active-toolchain"]);
    assert_eq!(
        stdout,
        format!(
            "{} (overridden by +toolchain on the command line)",
            toolchain_name("nightly-2026-01-01"),
        ),
    );

    let (code, stdout, stderr) =
        rustup(&["run", &toolchain_name("nightly-2026-01-01"), "cargo", "--version"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "nightly-cargo --version");

    let (code, _, stderr) = rustup(&["which", "miri"]);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("has no miri"), "{stderr}");
    let (code, _, stderr) = rustup(&["default", "stable"]);
    assert_eq!(code, Some(2));
    assert!(stderr.contains("Install rustup for the others"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_component_added_through_the_rustup_shim_stays() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let (project, _) = pinned_project(&root);
    seed_toolchain_file(
        &root,
        "[toolchain]\nchannel = \"1.95.0\"\ncomponents = [\"rustc-dev\"]\n",
        "with-rustc-dev-cargo",
    );
    let with_both = seed_toolchain_file(
        &root,
        "[toolchain]\nchannel = \"1.95.0\"\ncomponents = [\"rustc-dev\"]\ntargets = [\"wasm32-unknown-unknown\"]\n",
        "with-both-cargo",
    );
    let global_bin = global_bin(&root);
    let run = |name: &str, args: &[&str]| {
        let output = shim(&root, &project, name, &[&global_bin])
            .with_args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };

    run("rustup", &["component", "add", "rustc-dev"]);
    assert_eq!(run("cargo", &["build"]), "with-rustc-dev-cargo build");
    run("rustup", &["target", "add", "wasm32-unknown-unknown"]);
    let refused = shim(&root, &project, "rustup", &[&global_bin])
        .with_args(["target", "add", "./custom.json"])
        .output()
        .unwrap();
    assert!(!refused.status.success());

    assert_eq!(run("cargo", &["build"]), "with-both-cargo build");
    assert_eq!(
        fs::canonicalize(run("rustup", &["which", "cargo"])).unwrap(),
        fs::canonicalize(with_both.join("bin/cargo")).unwrap(),
    );
}

#[cfg(unix)]
#[test]
fn with_rustup_the_rustup_shim_runs_it() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let (project, _) = pinned_project(&root);
    let system = root.path().join("system-bin");
    write_script(&system.join("rustup"), r#"echo real-rustup "$@""#);
    let global_bin = global_bin(&root);

    let output = shim(&root, &project, "rustup", &[&global_bin, &system])
        .with_args(["+nightly", "which", "rustc"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "real-rustup +nightly which rustc");

    write_script(&cargo_home(&root).join("bin/rustup"), r#"echo cargo-home-rustup "$@""#);
    let output = shim(&root, &project, "rustup", &[&global_bin])
        .with_args(["show"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "cargo-home-rustup show");
}

/// Outside a project that names a toolchain, the shim steps aside for the
/// next `cargo` on `PATH`, such as rustup's.
#[cfg(unix)]
#[test]
fn without_a_toolchain_file_the_next_cargo_on_path_runs() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let rustup = root.path().join("rustup-bin");
    write_script(&rustup.join("cargo"), r#"echo rustup-cargo "$@""#);

    let output =
        shim(&root, &elsewhere, "cargo", &[&global_bin(&root), &rustup, Path::new("/bin")])
            .with_args(["--version"])
            .output()
            .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "rustup-cargo --version");

    let output = shim(&root, &elsewhere, "cargo", &[&global_bin(&root)]).output().unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_SHIM_NO_TARGET"), "{stderr}");
}

/// With a rustup proxy next on `PATH`, `cargo +nightly` and a
/// `RUSTUP_TOOLCHAIN` that names a release reach it, even in a project
/// whose toolchain file pnpm manages.
#[cfg(unix)]
#[test]
fn rustup_toolchain_overrides_reach_rustup() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    // A release that is not in the store: the overrides must not reach the
    // toolchain file at all.
    fs::write(project.join("rust-toolchain.toml"), "1.95.0").unwrap();
    let rustup = root.path().join("rustup-bin");
    write_script(&rustup.join("cargo"), r#"echo rustup-cargo "$@""#);
    write_script(&rustup.join("rustup"), "exit 1");
    let global_bin = global_bin(&root);
    let path = [global_bin.as_path(), rustup.as_path(), Path::new("/bin")];

    let output = shim(&root, &project, "cargo", &path)
        .with_args(["+nightly", "build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "rustup-cargo +nightly build");

    let output = shim(&root, &project, "cargo", &path)
        .with_env("RUSTUP_TOOLCHAIN", "nightly")
        .with_args(["build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "rustup-cargo build");

    // A shim switched off gives way the same way.
    let output = shim(&root, &project, "cargo", &path)
        .with_env("PNPM_SHIM_BYPASS", "1")
        .with_args(["build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "rustup-cargo build");
}

#[cfg(unix)]
#[test]
fn without_rustup_a_release_override_runs_from_the_store() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("rust-toolchain.toml"), "1.95.0").unwrap();
    seed_toolchain(&root, "nightly-2026-01-01", "nightly-cargo");
    let system = root.path().join("system-bin");
    write_script(&system.join("cargo"), r#"echo system-cargo "$@""#);
    let global_bin = global_bin(&root);
    let path = [global_bin.as_path(), system.as_path(), Path::new("/bin")];

    let output = shim(&root, &project, "cargo", &path)
        .with_args(["+nightly-2026-01-01", "build"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "nightly-cargo build");

    let output = shim(&root, &project, "cargo", &path)
        .with_env("RUSTUP_TOOLCHAIN", "nightly-2026-01-01")
        .with_args(["build"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "nightly-cargo build");

    // A name that is not a release is left to the next `cargo`.
    let output = shim(&root, &project, "cargo", &path)
        .with_args(["+my-linked-toolchain", "build"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "system-cargo +my-linked-toolchain build",
    );
}

#[cfg(unix)]
#[test]
fn a_toolchain_directory_override_runs_its_own_tool() {
    let root = tempfile::tempdir().unwrap();
    add_rust_shims(&root);
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("rust-toolchain.toml"), "1.95.0").unwrap();
    let toolchain = root.path().join("some-toolchain");
    write_script(&toolchain.join("bin/cargo"), r#"echo directory-cargo "$@"; command -v rustc"#);
    write_script(&toolchain.join("bin/rustc"), "echo directory-rustc");
    let global_bin = global_bin(&root);

    let output =
        shim(&root, &project, "cargo", &[&global_bin, Path::new("/usr/bin"), Path::new("/bin")])
            .with_env("RUSTUP_TOOLCHAIN", &toolchain)
            .with_args(["build"])
            .output()
            .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("directory-cargo build"));
    assert_eq!(lines.next().map(Path::new), Some(toolchain.join("bin/rustc").as_path()));

    // The directory that holds the shims is not a toolchain: the shim does
    // not run itself.
    let system = root.path().join("system-bin");
    write_script(&system.join("cargo"), r#"echo system-cargo "$@""#);
    let output = shim(&root, &project, "cargo", &[&global_bin, &system, Path::new("/bin")])
        .with_env("RUSTUP_TOOLCHAIN", global_bin.parent().unwrap())
        .with_args(["build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "system-cargo build");
}

/// Put a fake toolchain for `channel`, as a bare `channel` request asks for
/// it, where the shims install toolchains, so nothing is downloaded.
#[cfg(unix)]
fn seed_toolchain(root: &TempDir, channel: &str, cargo_says: &str) -> PathBuf {
    seed_toolchain_file(root, channel, cargo_says)
}

/// [`seed_toolchain`], for the pinned release the toolchain file
/// `contents` asks for.
#[cfg(unix)]
fn seed_toolchain_file(root: &TempDir, contents: &str, cargo_says: &str) -> PathBuf {
    let request_file = root.path().join("request");
    fs::write(&request_file, contents).unwrap();
    let request = pnpm_rust_toolchain::read_toolchain_file(&request_file).unwrap().unwrap();
    let mut config = pnpm_config::Config::new();
    config.store_dir = pnpm_store_dir::StoreDir::from(store_dir(root));
    let toolchain =
        pnpm_rust_toolchain::installation_dir(&config, &request.channel, &request).unwrap();
    write_script(&toolchain.join("bin/cargo"), &format!(r#"echo {cargo_says} "$@""#));
    toolchain
}

/// `pnpm add -g rust@<channel>` installs the toolchain the shims run
/// outside a project that names one, `pnpm ls -g` lists it, and
/// `pnpm remove -g rust` takes it and the shims away.
#[cfg(unix)]
#[test]
fn rust_installs_globally() {
    let root = tempfile::tempdir().unwrap();
    let config_dir = root.path().join("config/pnpm");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.yaml"),
        format!("storeDir: {}\n", store_dir(&root).display()),
    )
    .unwrap();
    let toolchain = seed_toolchain(&root, "1.95.0", "global-cargo");
    let elsewhere = root.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let pnpm = |args: &[&str]| {
        isolated(Command::cargo_bin("pnpm").unwrap(), &root, &elsewhere)
            .with_env(
                "PATH",
                std::env::join_paths([global_bin(&root), PathBuf::from("/bin")]).unwrap(),
            )
            .with_args(args)
            .output()
            .unwrap()
    };

    let output = pnpm(&["add", "-g", "rust@1.95.0"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    let output = shim(&root, &elsewhere, "cargo", &[&global_bin(&root)])
        .with_args(["build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "global-cargo build");

    let listed = pnpm(&["ls", "-g", "--json"]);
    let listed: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let rust = &listed[0]["dependencies"]["rust"];
    assert_eq!(rust["version"], "1.95.0");
    assert_eq!(Path::new(rust["path"].as_str().unwrap()), toolchain);

    // With several npm groups, a deep listing filtered to the toolchain
    // lists it rather than refusing to merge the groups' trees.
    let global_pkg_dir = root.path().join("pnpm-home/global/v11");
    fs::create_dir_all(&global_pkg_dir).unwrap();
    for name in ["is-positive", "is-negative"] {
        let group = root.path().join("groups").join(name);
        fs::create_dir_all(&group).unwrap();
        let manifest = format!(r#"{{"dependencies":{{"{name}":"1.0.0"}}}}"#);
        fs::write(group.join("package.json"), manifest).unwrap();
        std::os::unix::fs::symlink(&group, global_pkg_dir.join(name)).unwrap();
    }
    let listed = pnpm(&["ls", "-g", "--depth", "1", "rust"]);
    let stdout = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    assert!(stdout.contains("rust 1.95.0") || stdout.contains("rust@1.95.0"), "{stdout}");

    // Switched off, the shims give way to the next cargo on PATH even with
    // a global toolchain installed.
    let rustup = root.path().join("rustup-bin");
    write_script(&rustup.join("cargo"), r#"echo rustup-cargo "$@""#);
    let output = shim(&root, &elsewhere, "cargo", &[&global_bin(&root), &rustup])
        .with_env("PNPM_SHIM_BYPASS", "1")
        .with_args(["build"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "rustup-cargo build");

    // A package that is not installed fails the removal before Rust goes.
    let output = pnpm(&["remove", "-g", "rust", "not-installed"]);
    assert!(!output.status.success());
    assert!(global_bin(&root).join(".pnpm-rust-toolchain").exists());

    let output = pnpm(&["remove", "-g", "rust"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let exe = std::env::consts::EXE_SUFFIX;
    assert!(
        !global_bin(&root)
            .join(format!("cargo{exe}"))
            .exists(),
    );
    let output = pnpm(&["remove", "-g", "rust"]);
    assert!(!output.status.success());
}
