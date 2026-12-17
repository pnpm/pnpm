//! A `pypi:` development dependency: a Python distribution installed into
//! an environment of its own, with its commands linked into
//! `node_modules/.bin`.

use super::{
    add_supported_architectures,
    declared_platforms,
    pnpm_in,
    running_platform,
    sdist,
    serve,
    serve_archives,
    serve_backends,
    serve_wheels,
    wheel,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use std::{
    fs,
    path::Path,
    process::Command,
};

/// A wheel of `faketool` at `version`, which requires `fakedep` and has
/// the command `faketool`. The command prints the versions of both.
fn tool_wheel(version: &str) -> Vec<u8> {
    let dist_info = format!("faketool-{version}.dist-info");
    wheel(
        "faketool",
        version,
        "Requires-Dist: fakedep",
        &[
            (
                &format!("{dist_info}/entry_points.txt"),
                "[console_scripts]\nfaketool = faketool.cli:main\n",
            ),
            (
                "faketool/cli.py",
                "import faketool, fakedep\ndef main():\n    print(faketool.VERSION, fakedep.VERSION)\n",
            ),
        ],
    )
}

/// A wheel of `fakedep` at `version`, with a command of its own.
fn dep_wheel(version: &str) -> Vec<u8> {
    wheel(
        "fakedep",
        version,
        "",
        &[(
            &format!("fakedep-{version}.dist-info/entry_points.txt"),
            "[console_scripts]\nfakedep-cli = fakedep:main\n",
        )],
    )
}

/// A project whose `package.json` lists `faketool` as `specifier` and whose
/// workspace names `index` as the Python index. Python dependencies are
/// not enabled.
fn project(root: &Path, index: &str, specifier: &str) {
    fs::write(
        root.join("pnpm-workspace.yaml"),
        format!(
            "registries:\n  '{index}/simple/':\n    ecosystem: pypi\nstoreDir: '{}'\ncacheDir: '{}'\nfetchRetries: 0\n",
            root.join("store").display(),
            root.join("cache").display(),
        ),
    )
    .unwrap();
    let manifest = serde_json::json!({ "devDependencies": { "faketool": specifier } });
    fs::write(root.join("package.json"), manifest.to_string()).unwrap();
}

fn run_bin(root: &Path, name: &str) -> String {
    let bin = root.join("node_modules/.bin");
    let program = if cfg!(windows) { bin.join(format!("{name}.cmd")) } else { bin.join(name) };
    let output = Command::new(program).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn lockfile(root: &Path) -> String {
    fs::read_to_string(root.join("pnpm-lock.yaml")).unwrap()
}

fn parsed(lockfile: &str) -> serde_json::Value {
    serde_saphyr::from_str(lockfile).expect("parse pnpm-lock.yaml")
}

fn add_settings(root: &Path, settings: &str) {
    let path = root.join("pnpm-workspace.yaml");
    let workspace = fs::read_to_string(&path).unwrap();
    fs::write(path, format!("{workspace}{settings}")).unwrap();
}

fn failure(mut command: Command) -> String {
    let output = command.output().unwrap();
    assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

/// Remove what an install of a tool leaves outside the project, except the
/// wheels: its directory in the store, its environment, and its slot in
/// the global virtual store.
fn remove_installed_tools(root: &Path) {
    for store in fs::read_dir(root.join("store")).unwrap() {
        let store = store.unwrap().path();
        for directory in ["pypi-tools", "python-envs", "links"] {
            let directory = store.join(directory);
            if directory.exists() {
                fs::remove_dir_all(directory).unwrap();
            }
        }
    }
}

/// A server of `faketool` at `versions` and of `fakedep` 2.0.
async fn serve_tool(server: &mut mockito::ServerGuard, versions: &[&str]) -> Vec<mockito::Mock> {
    let tools = versions
        .iter()
        .map(|version| (*version, tool_wheel(version)))
        .collect::<Vec<_>>();
    let mut mocks = serve(server, "faketool", &tools).await;
    mocks.extend(serve(server, "fakedep", &[("2.0", dep_wheel("2.0"))]).await);
    mocks
}

#[tokio::test]
async fn a_python_tool_is_installed_from_wheels_and_only_its_commands_are_linked() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _tool =
        serve(&mut server, "faketool", &[("1.0", tool_wheel("1.0")), ("1.1", tool_wheel("1.1"))])
            .await;
    let _dep = serve(&mut server, "fakedep", &[("2.0", dep_wheel("2.0"))]).await;
    project(root.path(), &server.url(), "pypi:faketool@>=1,<2");

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool"), "1.1 2.0\n");
    let bin = root.path().join("node_modules/.bin");
    assert!(!bin.join("fakedep-cli").exists(), "a command of a requirement was linked");
    assert!(
        !root
            .path()
            .join("node_modules/faketool")
            .exists(),
    );
    assert!(!root.path().join("pylock.toml").exists());
    assert!(!root.path().join(".venv").exists());
    let lock = lockfile(root.path());
    eprintln!("LOCKFILE:\n{lock}");
    assert!(lock.contains("specifier: pypi:faketool@>=1,<2"));
    assert!(lock.contains("version: pypi:1.1"));
    let locked = parsed(&lock);
    let tool = &locked["packages"]["faketool@pypi:1.1"];
    assert_eq!(tool["resolution"]["type"], "pypi", "{lock}");
    assert_eq!(tool["hasBin"], true, "{lock}");
    let python = tool["engines"]["python"].as_str().expect("the Python version of the tool");
    assert!(python.starts_with("3."), "{python}");
    let dep = &locked["packages"]["fakedep@pypi:2.0"];
    let url = dep["resolution"]["url"].as_str().expect("the wheel of fakedep");
    assert!(url.ends_with("/files/fakedep-2.0-py3-none-any.whl"), "{url}");
    let integrity = dep["resolution"]["integrity"].as_str().expect("the integrity of the wheel");
    assert!(integrity.starts_with("sha256-"), "{integrity}");
    assert!(dep.get("engines").is_none() && dep.get("hasBin").is_none(), "{lock}");
    let snapshots = &locked["snapshots"];
    assert_eq!(snapshots["faketool@pypi:1.1"]["dependencies"]["fakedep"], "pypi:2.0", "{lock}");
    assert_eq!(snapshots["fakedep@pypi:2.0"], serde_json::json!({}));
    assert!(lock.matches("faketool-1.1-py3-none-any.whl").count() == 1, "{lock}");

    let sbom = pnpm_in(root.path())
        .with_args(["sbom", "--sbom-format", "cyclonedx"])
        .output()
        .unwrap();
    let sbom = String::from_utf8_lossy(&sbom.stdout);
    assert!(sbom.contains(r#""purl": "pkg:pypi/faketool@1.1""#), "{sbom}");
    assert!(sbom.contains(r#""purl": "pkg:pypi/fakedep@2.0""#), "{sbom}");
    assert!(!sbom.contains("pkg:npm/fake"), "{sbom}");
}

#[tokio::test]
async fn a_locked_python_tool_is_installed_again_without_the_index() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let mocks = serve_tool(&mut server, &["1.0"]).await;
    project(root.path(), &server.url(), "pypi:faketool");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let locked = lockfile(root.path());
    drop(mocks);
    drop(server);

    fs::remove_dir_all(root.path().join("node_modules")).unwrap();
    remove_installed_tools(root.path());
    pnpm_in(root.path())
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool"), "1.0 2.0\n");
    assert_eq!(lockfile(root.path()), locked);
}

#[tokio::test]
async fn a_locked_python_tool_moves_only_when_asked_to() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let mocks = serve_tool(&mut server, &["1.0"]).await;
    project(root.path(), &server.url(), "pypi:faketool@>=1");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    for mock in mocks {
        mock.remove_async().await;
    }
    let _mocks = serve_tool(&mut server, &["1.0", "1.1", "2.0"]).await;

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(run_bin(root.path(), "faketool"), "1.0 2.0\n");

    pnpm_in(root.path())
        .with_arg("outdated")
        .assert()
        .success();

    pnpm_in(root.path())
        .with_arg("update")
        .assert()
        .success();
    assert_eq!(run_bin(root.path(), "faketool"), "2.0 2.0\n");
    assert!(lockfile(root.path()).contains("faketool@pypi:2.0:"));

    project(root.path(), &server.url(), "pypi:faketool@<2");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(run_bin(root.path(), "faketool"), "1.1 2.0\n");
    let lock = lockfile(root.path());
    assert!(lock.contains("faketool@pypi:1.1:"), "{lock}");
    assert!(!lock.contains("faketool@pypi:2.0:"), "{lock}");
}

#[tokio::test]
async fn the_python_settings_of_the_workspace_do_not_reach_a_tool() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _mocks = serve_tool(&mut server, &["1.0"]).await;
    let _older =
        serve(&mut server, "fakedep", &[("1.0", dep_wheel("1.0")), ("2.0", dep_wheel("2.0"))])
            .await;
    project(root.path(), &server.url(), "pypi:faketool");
    add_settings(
        root.path(),
        "python:\n  versions: ['3.2']\n  overrides: ['fakedep==1.0']\n  constraints: ['faketool<1']\n",
    );

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool"), "1.0 2.0\n");
}

#[tokio::test]
async fn a_python_tool_is_only_a_development_dependency() {
    let root = tempfile::tempdir().unwrap();
    let server = mockito::Server::new_async().await;
    project(root.path(), &server.url(), "pypi:faketool");
    let manifest = serde_json::json!({ "dependencies": { "faketool": "pypi:faketool" } });
    fs::write(root.path().join("package.json"), manifest.to_string()).unwrap();

    let output = failure(pnpm_in(root.path()).with_arg("install"));

    assert!(output.contains("ERR_PNPM_TOOL_OUTSIDE_DEV_DEPENDENCIES"), "{output}");
}

#[tokio::test]
async fn a_distribution_without_commands_is_no_tool() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _mocks =
        serve(&mut server, "faketool", &[("1.0", wheel("faketool", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), "pypi:faketool");

    let output = failure(pnpm_in(root.path()).with_arg("install"));

    assert!(output.contains("ERR_PNPM_PYPI_TOOL_INSTALL_FAILED"), "{output}");
    assert!(output.contains("faketool 1.0 has no commands"), "{output}");
}

#[tokio::test]
async fn a_tool_that_needs_a_source_build_is_refused_when_it_is_resolved() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _tool = serve(&mut server, "faketool", &[("1.0", tool_wheel("1.0"))]).await;
    let archive = ("fakedep-2.0.tar.gz".to_string(), sdist("fakedep", "2.0", &[]));
    let _dep = serve_archives(&mut server, "fakedep", &[archive]).await;
    let _backends = serve_backends(&mut server).await;
    project(root.path(), &server.url(), "pypi:faketool");
    add_settings(
        root.path(),
        "allowBuilds:\n  pkg:pypi/hatchling: true\n  pkg:pypi/setuptools: true\n  pkg:pypi/wheel: true\n  pkg:pypi/tinybackend: true\n  pkg:pypi/fakedep: true\n",
    );

    let output = failure(pnpm_in(root.path()).with_arg("install"));

    assert!(output.contains("needs fakedep 2.0 built from its source"), "{output}");
    assert!(
        !root
            .path()
            .join("pnpm-lock.yaml")
            .exists(),
    );
}

/// Windows runs a script by its extension, so a wheel ships a batch file
/// there.
#[tokio::test]
async fn a_script_a_wheel_ships_is_a_command() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let (file, contents) = if cfg!(windows) {
        ("faketool-1.0.data/scripts/faketool-script.bat", "@echo script 1.0\r\n")
    } else {
        (
            "faketool-1.0.data/scripts/faketool-script",
            "#!python\nimport faketool\nprint('script', faketool.VERSION)\n",
        )
    };
    let shipped = wheel("faketool", "1.0", "", &[(file, contents)]);
    let _mocks = serve(&mut server, "faketool", &[("1.0", shipped)]).await;
    project(root.path(), &server.url(), "pypi:faketool");

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool-script"), "script 1.0\n");
}

#[tokio::test]
async fn add_save_tool_writes_a_python_tool_to_dev_dependencies() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _mocks = serve_tool(&mut server, &["1.0", "1.1"]).await;
    project(root.path(), &server.url(), "pypi:faketool");
    fs::write(root.path().join("package.json"), "{}").unwrap();

    pnpm_in(root.path())
        .with_args(["add", "--save-tool", "pypi:Faketool"])
        .assert()
        .success();

    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.path().join("package.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["devDependencies"]["faketool"], "pypi:faketool@>=1.1");
    assert_eq!(run_bin(root.path(), "faketool"), "1.1 2.0\n");
    assert!(
        !root
            .path()
            .join("pyproject.toml")
            .exists(),
    );

    pnpm_in(root.path())
        .with_args(["add", "--save-tool", "lint@pypi:faketool@1.0"])
        .assert()
        .success();
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.path().join("package.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["devDependencies"]["lint"], "pypi:faketool@1.0");

    let output = failure(pnpm_in(root.path()).with_args(["add", "lint@pypi:faketool"]));
    assert!(output.contains("only --save-tool accepts"), "{output}");
}

/// `winonly` is a requirement on Windows alone, and its wheel runs
/// anywhere.
#[tokio::test]
async fn a_python_tool_is_locked_for_every_platform_the_workspace_supports() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let platforms = declared_platforms();
    let tool = wheel(
        "faketool",
        "1.0",
        "Requires-Dist: fakedep\nRequires-Dist: winonly; sys_platform == 'win32'",
        &[
            (
                "faketool-1.0.dist-info/entry_points.txt",
                "[console_scripts]\nfaketool = faketool.cli:main\n",
            ),
            (
                "faketool/cli.py",
                "import importlib.util\ndef main():\n    print(importlib.util.find_spec('winonly') is not None)\n",
            ),
        ],
    );
    let _tool = serve(&mut server, "faketool", &[("1.0", tool)]).await;
    let _winonly =
        serve(&mut server, "winonly", &[("1.0", wheel("winonly", "1.0", "", &[]))]).await;
    let tags = platforms
        .iter()
        .map(|(_, tag)| *tag)
        .collect::<Vec<_>>();
    let _dep = serve_wheels(&mut server, "fakedep", "2.0", &tags).await;
    project(root.path(), &server.url(), "pypi:faketool");
    let names = platforms
        .iter()
        .map(|(platform, _)| *platform)
        .collect::<Vec<_>>();
    add_supported_architectures(root.path(), &names);

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    let installs_winonly = if cfg!(windows) { "True\n" } else { "False\n" };
    assert_eq!(run_bin(root.path(), "faketool"), installs_winonly);
    let lock = lockfile(root.path());
    let locked = parsed(&lock);
    let variants = locked["packages"]["fakedep@pypi:2.0"]["resolution"]["variants"]
        .as_array()
        .expect("fakedep pins a wheel for each platform");
    let mut pinned = variants
        .iter()
        .map(|variant| {
            assert_eq!(variant["resolution"]["type"], "pypi", "{lock}");
            assert_eq!(variant["targets"].as_array().map(Vec::len), Some(1), "{lock}");
            let url = variant["resolution"]["url"].as_str().expect("the wheel of a variant");
            url.rsplit('/')
                .next()
                .unwrap()
                .to_string()
        })
        .collect::<Vec<_>>();
    pinned.sort();
    let mut served = tags
        .iter()
        .map(|tag| format!("fakedep-2.0-{tag}.whl"))
        .collect::<Vec<_>>();
    served.sort();
    assert_eq!(pinned, served, "{lock}");
    let dependencies = &locked["snapshots"]["faketool@pypi:1.0"]["dependencies"];
    assert_eq!(dependencies["fakedep"], "pypi:2.0", "{lock}");
    assert_eq!(dependencies["winonly"], "pypi:1.0", "{lock}");
    assert_eq!(locked["packages"]["winonly@pypi:1.0"]["resolution"]["type"], "pypi", "{lock}");

    fs::remove_dir_all(root.path().join("node_modules")).unwrap();
    remove_installed_tools(root.path());
    pnpm_in(root.path())
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(run_bin(root.path(), "faketool"), installs_winonly);
    assert_eq!(lockfile(root.path()), lock);
}

/// `fakedep` is a tool, and a distribution of the environment of
/// `faketool`.
#[tokio::test]
async fn a_python_tool_can_be_in_the_environment_of_another() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _mocks = serve_tool(&mut server, &["1.0"]).await;
    project(root.path(), &server.url(), "pypi:faketool");
    let both = serde_json::json!({
        "devDependencies": { "faketool": "pypi:faketool", "fakedep": "pypi:fakedep" },
    });
    fs::write(root.path().join("package.json"), both.to_string()).unwrap();

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool"), "1.0 2.0\n");
    assert_eq!(run_bin(root.path(), "fakedep-cli"), "2.0\n");
    let lock = lockfile(root.path());
    let locked = parsed(&lock);
    assert_eq!(locked["packages"]["fakedep@pypi:2.0"]["hasBin"], true, "{lock}");
    assert_eq!(
        locked["snapshots"]["faketool@pypi:1.0"]["dependencies"]["fakedep"], "pypi:2.0",
        "{lock}",
    );
    assert_eq!(lock.matches("fakedep-2.0-py3-none-any.whl").count(), 1, "{lock}");

    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(lockfile(root.path()), lock);

    project(root.path(), &server.url(), "pypi:faketool");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(run_bin(root.path(), "faketool"), "1.0 2.0\n");
    let bin = root.path().join("node_modules/.bin");
    assert!(!bin.join("fakedep-cli").exists(), "the command of a removed tool stayed linked");
    let lock = lockfile(root.path());
    let locked = parsed(&lock);
    let dep = &locked["packages"]["fakedep@pypi:2.0"];
    assert_eq!(dep["resolution"]["type"], "pypi", "{lock}");
    assert!(dep.get("hasBin").is_none() && dep.get("engines").is_none(), "{lock}");
}

#[tokio::test]
async fn a_locked_python_tool_is_locked_again_for_the_platforms_the_workspace_adds() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let platforms = declared_platforms();
    let tags = platforms
        .iter()
        .map(|(_, tag)| *tag)
        .collect::<Vec<_>>();
    let tool = serve(&mut server, "faketool", &[("1.0", tool_wheel("1.0"))]).await;
    let _dep = serve_wheels(&mut server, "fakedep", "2.0", &tags).await;
    project(root.path(), &server.url(), "pypi:faketool@>=1");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let lock = lockfile(root.path());
    assert_eq!(lock.matches("/files/fakedep-2.0-").count(), 1, "{lock}");
    for mock in tool {
        mock.remove_async().await;
    }
    let _tool =
        serve(&mut server, "faketool", &[("1.0", tool_wheel("1.0")), ("1.1", tool_wheel("1.1"))])
            .await;

    let resolve = platforms
        .iter()
        .map(|(platform, _)| *platform)
        .collect::<Vec<_>>()
        .join("\n    - ");
    add_settings(root.path(), &format!("supportedArchitectures:\n  resolve:\n    - {resolve}\n"));
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    let lock = lockfile(root.path());
    for tag in tags {
        assert!(lock.contains(&format!("/files/fakedep-2.0-{tag}.whl")), "{tag}: {lock}");
    }
    assert!(lock.contains("faketool@pypi:1.0:"), "{lock}");
    assert!(!lock.contains("faketool@pypi:1.1:"), "{lock}");
}

#[tokio::test]
async fn a_python_tool_locked_for_another_platform_is_not_installed() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let (_, running_tag) = running_platform();
    let _tool = serve(&mut server, "faketool", &[("1.0", tool_wheel("1.0"))]).await;
    let _dep = serve_wheels(&mut server, "fakedep", "2.0", &[running_tag]).await;
    project(root.path(), &server.url(), "pypi:faketool");
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();

    let other_tag = if running_tag.contains("win_") {
        "py3-none-macosx_11_0_arm64"
    } else {
        "py3-none-win_amd64"
    };
    let relocked = lockfile(root.path()).replace(running_tag, other_tag);
    fs::write(root.path().join("pnpm-lock.yaml"), relocked).unwrap();
    fs::remove_dir_all(root.path().join("node_modules")).unwrap();
    remove_installed_tools(root.path());

    let output = failure(pnpm_in(root.path()).with_args(["install", "--frozen-lockfile"]));

    assert!(output.contains("ERR_PNPM_PYPI_TOOL_INSTALL_FAILED"), "{output}");
    assert!(output.contains("name this one in supportedArchitectures"), "{output}");
}

#[tokio::test]
async fn pnx_runs_a_python_tool_without_a_project() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _mocks = serve_tool(&mut server, &["1.0"]).await;
    project(root.path(), &server.url(), "pypi:faketool");
    fs::remove_file(root.path().join("package.json")).unwrap();

    let output = pnpm_in(root.path())
        .with_args(["dlx", "pypi:faketool"])
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let stdout = String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n");
    assert!(stdout.contains("1.0 2.0\n"), "{stdout}");
    assert!(
        !root
            .path()
            .join("package.json")
            .exists(),
    );
}
