use crate::support::{
    RELEASE_STORE_PATH,
    Remote,
    SYSTEM,
    Served,
    release_archive,
};
use assert_cmd::Command;
use pnpz::{
    binary_cache::{
        CACHE_URL_ENV,
        TRUSTED_KEYS_ENV,
    },
    catalog::CATALOG_URL_ENV,
    store::STORE_ROOT_ENV,
    system::host_system,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    io::{
        self,
        Read as _,
        Write as _,
    },
    path::Path,
};
use tar::Archive;
use tempfile::TempDir;

fn pnpz(remote: &Remote, project: &Path) -> Command {
    let mut command = Command::cargo_bin("pnpz").unwrap();
    command
        .current_dir(project)
        .env(CATALOG_URL_ENV, remote.server.url())
        .env(CACHE_URL_ENV, remote.server.url())
        .env(TRUSTED_KEYS_ENV, remote.public_key())
        .env(STORE_ROOT_ENV, remote.store().root());
    command
}

fn stdout(command: &mut Command) -> String {
    String::from_utf8(
        command
            .assert()
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .unwrap()
}

fn stderr_of_failure(command: &mut Command) -> String {
    let failure = command.assert().failure();
    String::from_utf8_lossy(&failure.get_output().stderr).into_owned()
}

/// The entries of `directory` whose name contains `fragment`.
fn names_containing(directory: &Path, fragment: &str) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        let name = entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .into_owned();
        if name.contains(fragment) {
            names.push(name);
        }
    }
    names
}

fn tar_entries(archive: &[u8]) -> Vec<(String, Vec<u8>)> {
    Archive::new(archive)
        .entries()
        .unwrap()
        .map(|entry| {
            let mut entry = entry.unwrap();
            let mut contents = Vec::new();
            entry.read_to_end(&mut contents).unwrap();
            (
                entry
                    .path()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                contents,
            )
        })
        .collect()
}

/// A project with the runtime package `server`, which needs `library`, and
/// the development package `compiler`.
async fn project_with_a_development_package(remote: &mut Remote) -> TempDir {
    let (library, _) = remote.add_path("library", "library", &[], Served::Zstd).await;
    let (server, _) = remote.add_path("server", "serving", &[&library], Served::Zstd).await;
    let (compiler, _) = remote.add_path("compiler", "compiling", &[], Served::Zstd).await;
    remote.add_package("server", "1.0.0", &server).await;
    remote.add_package("compiler", "2.0.0", &compiler).await;
    let project = TempDir::new().unwrap();
    pnpz(remote, project.path())
        .args(["add", "server"])
        .assert()
        .success();
    pnpz(remote, project.path())
        .args(["add", "--dev", "compiler"])
        .assert()
        .success();
    let manifest = project.path().join("pnpz.yaml");
    let declared = fs::read_to_string(&manifest).unwrap();
    assert_eq!(declared, "packages:\n- server\ndevPackages:\n- compiler\n");
    let variables = "env:\n  COMPILER: ${compiler}/bin/compiler\n  SERVER_HOME: ${server}/share\n";
    fs::write(&manifest, format!("{declared}{variables}")).unwrap();
    project
}

/// Whether this machine lets an unprivileged process mount a store at `/nix`.
/// Containers and some distributions forbid the user namespace that needs.
fn can_mount_store(remote: &Remote, project: &Path) -> bool {
    let probe = pnpz(remote, project)
        .arg("__enter")
        .arg(remote.store().root())
        .arg("true")
        .ok();
    if let Err(error) = &probe {
        let notice = format!("skipping: this machine cannot mount a store at /nix: {error}\n");
        io::stderr().write_all(notice.as_bytes()).unwrap();
    }
    probe.is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn add_writes_the_manifest_and_lockfile_and_run_finds_the_package() {
    let mut remote = Remote::start().await;
    let (library, _) = remote.add_path("library", "library", &[], Served::Zstd).await;
    let (tool, _) = remote.add_path("tool", "ran from the store", &[&library], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let project = TempDir::new().unwrap();

    pnpz(&remote, project.path())
        .args(["add", "tool@1"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(project.path().join("pnpz.yaml")).unwrap(),
        "packages:\n- tool@1\n",
    );
    let lockfile = fs::read_to_string(project.path().join("pnpz-lock.yaml")).unwrap();
    assert!(lockfile.contains(&format!(r#""out": "{tool}""#)), "{lockfile}");
    assert!(lockfile.contains(&format!(r#""{library}": {{"#)), "{lockfile}");

    if !cfg!(target_os = "linux") || !can_mount_store(&remote, project.path()) {
        return;
    }
    assert_eq!(stdout(pnpz(&remote, project.path()).args(["run", "tool"])), "ran from the store\n");
    let resolved =
        stdout(pnpz(&remote, project.path()).args(["run", "sh", "-c", "command -v tool"]));
    assert_eq!(resolved, format!("{tool}/bin/tool\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_nested_directory_uses_the_project_above_it() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let project = TempDir::new().unwrap();
    pnpz(&remote, project.path())
        .args(["add", "tool"])
        .assert()
        .success();
    let nested = project.path().join("packages/app");
    fs::create_dir_all(&nested).unwrap();

    pnpz(&remote, &nested)
        .args(["install", "--frozen"])
        .assert()
        .success();

    assert!(!nested.join("pnpz-lock.yaml").exists());
    if !cfg!(target_os = "linux") || !can_mount_store(&remote, project.path()) {
        return;
    }
    let resolved =
        stdout(pnpz(&remote, &nested).args(["run", "sh", "-c", "command -v tool && pwd -P"]));
    let nested = fs::canonicalize(&nested).unwrap();
    assert_eq!(resolved, format!("{tool}/bin/tool\n{}\n", nested.display()));
}

#[tokio::test(flavor = "multi_thread")]
async fn run_installs_what_the_lockfile_names_but_the_store_lacks() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let project = TempDir::new().unwrap();
    pnpz(&remote, project.path())
        .args(["add", "tool"])
        .assert()
        .success();
    if !cfg!(target_os = "linux") || !can_mount_store(&remote, project.path()) {
        return;
    }
    let fresh_store = TempDir::new().unwrap();

    let mut run = pnpz(&remote, project.path());
    run.env(STORE_ROOT_ENV, fresh_store.path().join("nix"))
        .args(["run", "tool"]);

    assert_eq!(stdout(&mut run), "ran\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn frozen_install_fails_when_the_manifest_changed() {
    let mut remote = Remote::start().await;
    let (tool, _) = remote.add_path("tool", "ran", &[], Served::Zstd).await;
    remote.add_package("tool", "1.0.0", &tool).await;
    let project = TempDir::new().unwrap();
    pnpz(&remote, project.path())
        .args(["add", "tool"])
        .assert()
        .success();
    pnpz(&remote, project.path())
        .args(["install", "--frozen"])
        .assert()
        .success();

    fs::write(project.path().join("pnpz.yaml"), "packages:\n- tool@2\n").unwrap();

    let failure = pnpz(&remote, project.path())
        .args(["install", "--frozen"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&failure.get_output().stderr).into_owned();
    assert!(stderr.contains("ERR_PNPZ_OUTDATED_LOCKFILE"), "{stderr}");
}

#[tokio::test(flavor = "multi_thread")]
async fn add_leaves_the_manifest_alone_when_a_package_does_not_resolve() {
    let mut remote = Remote::start().await;
    remote.server
        .mock("GET", mockito::Matcher::Any)
        .with_status(404)
        .create_async()
        .await;
    let project = TempDir::new().unwrap();

    pnpz(&remote, project.path())
        .args(["add", "missing"])
        .assert()
        .failure();

    let manifest = project.path().join("pnpz.yaml");
    let lockfile = project.path().join("pnpz-lock.yaml");
    assert!(!manifest.exists());
    assert!(!lockfile.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn run_sets_the_variables_of_the_manifest() {
    let mut remote = Remote::start().await;
    let project = project_with_a_development_package(&mut remote).await;
    if !cfg!(target_os = "linux") || !can_mount_store(&remote, project.path()) {
        return;
    }

    let script = "echo $SERVER_HOME && echo $COMPILER && compiler";
    let printed = stdout(pnpz(&remote, project.path()).args(["run", "sh", "-c", script]));

    let (server, compiler) =
        (crate::support::store_path("server"), crate::support::store_path("compiler"));
    assert_eq!(printed, format!("{server}/share\n{compiler}/bin/compiler\ncompiling\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn run_finds_a_package_that_comes_from_an_archive() {
    let mut remote = Remote::start().await;
    let (url, sha256, download) =
        remote.add_archive("tool.tar.gz", release_archive("tool-1.2.3-linux")).await;
    let project = TempDir::new().unwrap();
    let system = host_system().unwrap();
    let manifest = format!(
        "packages:\n- name: tool\n  version: 1.2.3\n  archives:\n    {system}:\n      url: {url}\n      sha256: {sha256}\nenv:\n  TOOL_README: ${{tool}}/README\n",
    );
    fs::write(project.path().join("pnpz.yaml"), manifest).unwrap();

    pnpz(&remote, project.path())
        .arg("install")
        .assert()
        .success();

    let lockfile = fs::read_to_string(project.path().join("pnpz-lock.yaml")).unwrap();
    assert!(lockfile.contains(&format!(r#""out": "{RELEASE_STORE_PATH}""#)), "{lockfile}");
    pnpz(&remote, project.path())
        .args(["install", "--frozen"])
        .assert()
        .success();
    download.expect(1).assert_async().await;

    if !cfg!(target_os = "linux") || !can_mount_store(&remote, project.path()) {
        return;
    }
    assert_eq!(stdout(pnpz(&remote, project.path()).args(["run", "hello"])), "hi\n");
    let readme =
        stdout(pnpz(&remote, project.path()).args(["run", "sh", "-c", "cat $TOOL_README"]));
    assert_eq!(readme, "text\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn export_writes_an_image_of_the_runtime_packages() {
    if host_system().unwrap() != SYSTEM {
        return;
    }
    let mut remote = Remote::start().await;
    let project = project_with_a_development_package(&mut remote).await;
    fs::create_dir(project.path().join("dist")).unwrap();
    fs::write(project.path().join("dist/main.js"), "serve()").unwrap();
    let fresh_store = TempDir::new().unwrap();
    let export = |output: &[&str]| {
        let mut command = pnpz(&remote, project.path());
        command
            .env(STORE_ROOT_ENV, fresh_store.path().join("nix"))
            .args(["export", "-t", "example", "--copy", "dist:/app", "-w", "/app"])
            .args(["-e", "MODE=production"])
            .args(output)
            .args(["server", "--port", "80"]);
        command
    };

    let archive = export(&[])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let files = tar_entries(&archive);
    let file = |name: &str| {
        &files
            .iter()
            .find(|(path, _)| path == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .1
    };
    let index: Value = serde_json::from_slice(file("manifest.json")).unwrap();
    assert_eq!(index[0]["RepoTags"], json!(["example:latest"]));
    let description: Value =
        serde_json::from_slice(file(index[0]["Config"].as_str().unwrap())).unwrap();
    let server = crate::support::store_path("server");
    assert_eq!(description["architecture"], "amd64");
    assert_eq!(
        description["config"],
        json!({
            "Env": ["MODE=production", "PATH=/usr/bin", format!("SERVER_HOME={server}/share")],
            "Cmd": ["server", "--port", "80"],
            "WorkingDir": "/app",
        }),
    );
    let layers = index[0]["Layers"].as_array().unwrap();
    assert_eq!(layers.len(), 4);
    let in_image: Vec<String> = layers
        .iter()
        .flat_map(|layer| tar_entries(file(layer.as_str().unwrap())))
        .map(|(path, _)| path)
        .filter(|path| !path.ends_with("/bin"))
        .collect();
    let stored = |name: &str| format!("nix/store/{}", crate::support::store_path(name).base_name());
    assert_eq!(
        in_image,
        [
            &stored("library"),
            &format!("{}/bin/library", stored("library")),
            &stored("server"),
            &format!("{}/bin/server", stored("server")),
            "etc",
            "etc/group",
            "etc/passwd",
            "root",
            "tmp",
            "usr",
            "usr/bin/server",
            "bin",
            "app",
            "app/main.js",
        ],
    );

    let output = project.path().join("image.tar");
    export(&["-o", output.to_str().unwrap()]).assert().success();
    assert!(fs::read(&output).unwrap() == archive);
    assert_eq!(names_containing(project.path(), "partial"), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn export_rejects_what_it_cannot_put_in_an_image() {
    if host_system().unwrap() != SYSTEM {
        return;
    }
    let mut remote = Remote::start().await;
    let project = project_with_a_development_package(&mut remote).await;
    let export = |arguments: &[&str]| {
        let mut command = pnpz(&remote, project.path());
        command
            .args(["export", "--tag", "example"])
            .args(arguments);
        stderr_of_failure(&mut command)
    };

    for copy in ["dist", "dist:app", "dist:/app/../etc", ":/app", "dist:/"] {
        let stderr = export(&["--copy", copy]);
        assert!(stderr.contains("ERR_PNPZ_INVALID_COPY"), "{copy}: {stderr}");
    }
    let stderr = export(&["--env", "MODE"]);
    assert!(stderr.contains("ERR_PNPZ_INVALID_VARIABLE"), "{stderr}");
    let stderr = export(&["--system", "aarch64-darwin"]);
    assert!(stderr.contains("ERR_PNPZ_NO_IMAGE_FOR_SYSTEM"), "{stderr}");
    let stderr = export(&["--system", "aarch64-linux"]);
    assert!(stderr.contains("ERR_PNPZ_SYSTEM_NOT_LOCKED"), "{stderr}");
    let missing = project.path().join("missing");
    let stderr =
        export(&["--copy", &format!("{}:/app", missing.display()), "--output", "image.tar"]);
    assert!(stderr.contains("ERR_PNPZ_IMAGE_WRITE"), "{stderr}");
    assert_eq!(names_containing(project.path(), "image.tar"), Vec::<String>::new());
}
