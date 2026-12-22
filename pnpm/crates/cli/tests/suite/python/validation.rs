use super::{
    super::_utils::{
        flatten_report,
        pnpm_in,
    },
    assert_failure_contains,
    cargo_project,
    environments::{
        generations,
        project_directories,
    },
    project,
    python,
    serve,
    wheel,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use serde_json::json;
use std::{
    fs,
    io::{
        Cursor,
        Write,
    },
};
use zip::{
    ZipWriter,
    write::SimpleFileOptions,
};

#[test]
fn failed_python_preparation_does_not_publish_cargo_metadata() {
    let root = tempfile::tempdir().unwrap();
    project(root.path(), "https://unused.invalid", &[]);
    cargo_project(root.path(), "app");
    let workspace = fs::read_to_string(root.path().join("pnpm-workspace.yaml")).unwrap();
    fs::write(
        root.path().join("pnpm-workspace.yaml"),
        format!("{workspace}\ncargo:\n  enabled: true\n"),
    )
    .unwrap();
    fs::write(root.path().join("pyproject.toml"), "not valid TOML").unwrap();
    pnpm_in(root.path())
        .with_args(["install", "--offline"])
        .assert()
        .failure();
    for relative in ["Cargo.lock", ".cargo/config.toml", "pylock.toml", ".venv"] {
        let path = root.path().join(relative);
        assert!(!path.exists(), "failed preparation must not publish {path:?}");
    }
}

#[test]
fn failed_publication_restores_prior_cargo_workspaces_and_discards_python_generation() {
    let root = tempfile::tempdir().unwrap();
    project(root.path(), "https://unused.invalid", &[]);
    let workspace = fs::read_to_string(root.path().join("pnpm-workspace.yaml")).unwrap();
    fs::write(
        root.path().join("pnpm-workspace.yaml"),
        format!("{workspace}\ncargo:\n  enabled: true\n"),
    )
    .unwrap();
    for name in ["rust-a", "rust-b"] {
        let directory = root.path().join(name);
        cargo_project(&directory, name);
        fs::create_dir(directory.join(".cargo")).unwrap();
    }
    let first_config = root.path().join("rust-a/.cargo/config.toml");
    let second_config = root.path().join("rust-b/.cargo/config.toml");
    fs::write(&first_config, "# preserve user settings\n").unwrap();
    fs::write(&second_config, "# >>> pnpm-managed cargo sources >>>\n").unwrap();
    let output = pnpm_in(root.path())
        .with_args(["install", "--offline"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("{stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("incomplete pnpm-managed Cargo source block"));
    assert_eq!(fs::read_to_string(first_config).unwrap(), "# preserve user settings\n");
    assert_eq!(
        fs::read_to_string(second_config).unwrap(),
        "# >>> pnpm-managed cargo sources >>>\n",
    );
    for relative in ["rust-a/Cargo.lock", "rust-b/Cargo.lock", "pylock.toml", ".venv"] {
        let path = root.path().join(relative);
        assert!(!path.exists(), "failed publication must restore {path:?}");
    }
    assert_eq!(project_directories(root.path()).len(), 1, "Python prepared no generation");
    assert!(generations(root.path()).is_empty(), "failed publication kept a generation");
}

#[tokio::test]
async fn rejects_archive_integrity_failure_and_offline_store_misses() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let index = server.mock("GET", "/simple/alpha/").with_body(json!({"files": [{"filename": "alpha-1.0-py3-none-any.whl", "url": "/wheel", "hashes": {"sha256": "0".repeat(64)}}]}).to_string()).create_async().await;
    let artifact = server
        .mock("GET", "/wheel")
        .with_body(wheel("alpha", "1.0", "", &[]))
        .create_async()
        .await;
    project(root.path(), &server.url(), &["alpha"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .failure();
    index.assert_async().await;
    artifact.assert_async().await;
    assert!(!root.path().join(".venv").exists());
    drop(server);
    pnpm_in(root.path())
        .with_args(["install", "--offline"])
        .assert()
        .failure();
    assert!(!root.path().join("pylock.toml").exists());
}

#[tokio::test]
async fn rejects_conflicts_and_cyclic_dependency_groups_before_publication() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(
        &mut server,
        "alpha",
        &[("1.0", wheel("alpha", "1.0", "", &[])), ("2.0", wheel("alpha", "2.0", "", &[]))],
    )
    .await;
    project(root.path(), &server.url(), &["alpha<2", "alpha>=2"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .failure();
    assert!(!root.path().join("pylock.toml").exists());
    fs::write(root.path().join("pyproject.toml"), "[project]\nname = 'app'\nversion = '1.0'\n[dependency-groups]\ndev = [{include-group = 'test'}]\ntest = [{include-group = 'dev'}]\n").unwrap();
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .failure();
    assert!(!root.path().join(".venv").exists());
}

#[tokio::test]
async fn dependency_cycles_resolve_and_tampered_lockfile_closure_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(
        &mut server,
        "alpha",
        &[("1.0", wheel("alpha", "1.0", "Requires-Dist: beta>=1", &[]))],
    )
    .await;
    let _beta = serve(
        &mut server,
        "beta",
        &[("1.0", wheel("beta", "1.0", "Requires-Dist: alpha>=1", &[]))],
    )
    .await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let environment = pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap();
    let mut lock: toml::Value =
        toml::from_str(&fs::read_to_string(root.path().join("pylock.toml")).unwrap()).unwrap();
    lock["packages"]
        .as_array_mut()
        .unwrap()
        .retain(|package| package["name"].as_str() != Some("beta"));
    fs::write(root.path().join("pylock.toml"), toml::to_string(&lock).unwrap()).unwrap();
    pnpm_in(root.path())
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .failure();
    assert_eq!(environment, pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap());
}

#[tokio::test]
async fn backtracks_instead_of_rejecting_conflicting_latest_versions() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(
        &mut server,
        "alpha",
        &[
            ("1.0", wheel("alpha", "1.0", "Requires-Dist: beta<2", &[])),
            ("2.0", wheel("alpha", "2.0", "Requires-Dist: beta>=2", &[])),
        ],
    )
    .await;
    let _beta = serve(
        &mut server,
        "beta",
        &[("1.0", wheel("beta", "1.0", "", &[])), ("2.0", wheel("beta", "2.0", "", &[]))],
    )
    .await;
    project(root.path(), &server.url(), &["alpha>=1", "beta<2"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    python(root.path())
        .with_args(["-c", "import alpha, beta; assert alpha.VERSION == beta.VERSION == '1.0'"])
        .assert()
        .success();
}

#[tokio::test]
async fn rejects_oversized_python_index_without_caching_or_publication() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let request = server
        .mock("GET", "/simple/alpha/")
        .with_chunked_body(|writer| {
            for _ in 0..8193 {
                writer.write_all(&[b' '; 8192])?;
            }
            Ok(())
        })
        .expect(1)
        .create_async()
        .await;
    project(root.path(), &server.url(), &["alpha"]);
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_arg("install"),
        "Python index response for alpha exceeds",
    );
    request.assert_async().await;
    assert!(
        !root
            .path()
            .join("cache/python-index-v3")
            .exists(),
        "cached oversized response",
    );
    assert!(!root.path().join("pylock.toml").exists(), "published oversized response lockfile");
}

#[test]
fn rejects_oversized_python_index_cache_before_parsing() {
    let root = tempfile::tempdir().unwrap();
    let index = "https://unused.invalid";
    project(root.path(), index, &["alpha"]);
    let cache = root.path().join("cache/python-index-v3");
    fs::create_dir_all(&cache).unwrap();
    fs::File::create(cache.join(format!(
        "{}.json",
        pnpm_crypto_hash::create_hex_hash(&format!("{index}/simple/alpha/")),
    )))
    .unwrap()
    .set_len(64 * 1024 * 1024 + 64 * 1024 + 1)
    .unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline"]),
        "Python index cache for alpha exceeds",
    );
}

/// pnpm 12.4 published nothing through a symlinked `.pnpm`, so an
/// environment reached through one is not one it made.
#[cfg(unix)]
#[test]
fn refuses_to_replace_an_environment_behind_a_symlinked_pnpm_directory() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let project_root = dunce::canonicalize(root.path()).unwrap();
    project(&project_root, "https://unused.invalid", &[]);
    let environment = outside.path().join("python-envs/env-user");
    fs::create_dir_all(&environment).unwrap();
    fs::write(environment.join("owned-by-user"), "preserve").unwrap();
    std::os::unix::fs::symlink(outside.path(), project_root.join(".pnpm")).unwrap();
    let link = project_root.join(".venv");
    std::os::unix::fs::symlink(".pnpm/python-envs/env-user", &link).unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline"]),
        &format!("pnpm will not replace an unmanaged Python environment: {}", link.display()),
    );
    assert_eq!(fs::read_link(&link).unwrap(), std::path::Path::new(".pnpm/python-envs/env-user"));
    assert_eq!(fs::read_to_string(environment.join("owned-by-user")).unwrap(), "preserve");
    assert!(!root.path().join("pylock.toml").exists(), "published failed environment metadata");
}

#[test]
fn refuses_to_replace_a_link_to_an_environment_outside_the_store() {
    let root = tempfile::tempdir().unwrap();
    let project_root = dunce::canonicalize(root.path()).unwrap();
    project(&project_root, "https://unused.invalid", &[]);
    let target = project_root.join("unmanaged");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("owned-by-user"), "preserve").unwrap();
    pnpm_fs::force_symlink_dir(&target, &project_root.join(".venv")).unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline"]),
        &format!(
            "pnpm will not replace an unmanaged Python environment: {}",
            project_root.join(".venv").display(),
        ),
    );
    assert_eq!(fs::read_to_string(target.join("owned-by-user")).unwrap(), "preserve");
    assert!(!root.path().join("pylock.toml").exists(), "published failed environment metadata");
}

#[tokio::test]
async fn frozen_lockfile_rejects_changed_manifest_without_mutation() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert!(!root.path().join(".venv").exists());
    let lock = fs::read(root.path().join("pylock.toml")).unwrap();
    project(root.path(), &server.url(), &["alpha>=2"]);
    pnpm_in(root.path())
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .failure();
    assert_eq!(fs::read(root.path().join("pylock.toml")).unwrap(), lock);
    assert!(!root.path().join(".venv").exists());
}

#[tokio::test]
async fn failed_mixed_add_restores_manifests_and_keeps_the_previous_environment() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &[]);
    pnpm_in(root.path())
        .with_args(["install"])
        .assert()
        .success();
    let previous_environment = pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap();
    let previous_lock = fs::read(root.path().join("pylock.toml")).unwrap();
    fs::write(root.path().join("package.json"), "{\"name\":\"app\",\"version\":\"1.0.0\"}\n")
        .unwrap();
    fs::write(root.path().join(".npmrc"), format!("registry={}\n", server.url())).unwrap();
    let manifest = fs::read(root.path().join("pyproject.toml")).unwrap();
    let node_manifest = fs::read(root.path().join("package.json")).unwrap();
    pnpm_in(root.path())
        .with_args(["add", "pypi:alpha@>=1", "nonexistent-node-package"])
        .assert()
        .failure();
    assert_eq!(manifest, fs::read(root.path().join("pyproject.toml")).unwrap());
    assert_eq!(node_manifest, fs::read(root.path().join("package.json")).unwrap());
    assert_eq!(previous_lock, fs::read(root.path().join("pylock.toml")).unwrap());
    assert_eq!(
        previous_environment,
        pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap(),
    );
}

#[tokio::test]
async fn inconsistent_python_lockfile_reports_a_dependency_explanation() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _requests = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let environment = pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap();
    project(root.path(), &server.url(), &["alpha>=2"]);
    let mut lock: toml::Value =
        toml::from_str(&fs::read_to_string(root.path().join("pylock.toml")).unwrap()).unwrap();
    lock["tool"]["pnpm"]["requirements"][0] = toml::Value::String("alpha>=2".to_string());
    fs::write(root.path().join("pylock.toml"), toml::to_string(&lock).unwrap()).unwrap();
    let result = pnpm_in(root.path())
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr);
    eprintln!("stderr:\n{stderr}");
    assert!(
        flatten_report(&stderr)
            .contains(&flatten_report("Python lockfile does not satisfy the project:")),
    );
    assert!(stderr.contains("Python project"));
    assert!(!stderr.contains("NoSolution("));
    assert_eq!(environment, pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap());
}

#[test]
fn python_add_rejects_dynamic_metadata_without_mutating_the_manifest() {
    for development in [false, true] {
        let root = tempfile::tempdir().unwrap();
        project(root.path(), "https://unused.invalid", &[]);
        let manifest = "[project]\nname = 'dynamic-app'\ndynamic = ['dependencies']\n";
        fs::write(root.path().join("pyproject.toml"), manifest).unwrap();
        let mut command = pnpm_in(root.path()).with_args(["add", "pypi:alpha"]);
        if development {
            command = command.with_arg("--save-dev");
        }
        assert_failure_contains(&mut command, "requires static dependency metadata");
        let actual = fs::read_to_string(root.path().join("pyproject.toml")).unwrap();
        eprintln!("manifest after rejection:\n{actual}");
        assert_eq!(actual, manifest);
        assert!(!root.path().join("pylock.toml").exists());
    }
}

#[tokio::test]
async fn installs_wheel_with_mismatched_record_hashes() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let archive = wheel("alpha", "1.0", "", &[]);
    let mut archive = zip::ZipArchive::new(Cursor::new(archive)).unwrap();
    let mut altered = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        altered
            .start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        if name == "alpha/__init__.py" {
            altered.write_all(b"TAMPERED = True\n").unwrap();
        } else {
            std::io::copy(&mut entry, &mut altered).unwrap();
        }
    }
    let _alpha =
        serve(&mut server, "alpha", &[("1.0", altered.finish().unwrap().into_inner())]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    python(root.path())
        .with_args(["-c", "import alpha; assert alpha.TAMPERED is True"])
        .assert()
        .success();
}

#[tokio::test]
async fn refuses_unmanaged_environment_and_rolls_back_add() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &[]);
    fs::create_dir(root.path().join(".venv")).unwrap();
    fs::write(root.path().join(".venv/owned-by-user"), "preserve").unwrap();
    let manifest = fs::read(root.path().join("pyproject.toml")).unwrap();
    pnpm_in(root.path())
        .with_args(["add", "pypi:alpha"])
        .assert()
        .failure();
    assert_eq!(manifest, fs::read(root.path().join("pyproject.toml")).unwrap());
    assert_eq!(fs::read_to_string(root.path().join(".venv/owned-by-user")).unwrap(), "preserve");
}

#[tokio::test]
async fn frozen_lockfile_rejects_wheels_the_target_cannot_install() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let environment = pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap();
    let mut lock: toml::Value =
        toml::from_str(&fs::read_to_string(root.path().join("pylock.toml")).unwrap()).unwrap();
    lock["packages"][0]["wheels"][0]["name"] =
        toml::Value::String("alpha-1.0-cp27-cp27m-win32.whl".to_string());
    let foreign = toml::to_string(&lock).unwrap();
    fs::write(root.path().join("pylock.toml"), &foreign).unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline", "--frozen-lockfile"]),
        "frozen Python lockfile is missing or out of date",
    );
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline", "--frozen-lockfile"]),
        "the Python lockfile pins no wheel of alpha==1.0 this interpreter can install",
    );
    assert_eq!(fs::read_to_string(root.path().join("pylock.toml")).unwrap(), foreign);
    assert_eq!(environment, pnpm_fs::read_symlink_dir(&root.path().join(".venv")).unwrap());
}

#[tokio::test]
async fn an_install_resolves_again_when_the_lockfile_no_longer_satisfies_the_project() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(
        &mut server,
        "alpha",
        &[("1.0", wheel("alpha", "1.0", "Requires-Dist: beta>=1", &[]))],
    )
    .await;
    let _beta = serve(&mut server, "beta", &[("1.0", wheel("beta", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let complete = fs::read_to_string(root.path().join("pylock.toml")).unwrap();
    let mut lock: toml::Value = toml::from_str(&complete).unwrap();
    lock["packages"]
        .as_array_mut()
        .unwrap()
        .retain(|package| package["name"].as_str() != Some("beta"));
    fs::write(root.path().join("pylock.toml"), toml::to_string(&lock).unwrap()).unwrap();
    let output = pnpm_in(root.path())
        .with_arg("install")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("stdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    assert!(stdout.contains("[WARN] Ignoring Python lockfile"), "{stdout}");
    assert!(stdout.contains("does not satisfy the project"), "{stdout}");
    assert_eq!(fs::read_to_string(root.path().join("pylock.toml")).unwrap(), complete);
    python(root.path())
        .with_args(["-c", "import alpha, beta"])
        .assert()
        .success();
}

/// A lockfile resolved for another target may pin wheels the markers no
/// longer reach, so an install that may resolve again treats one it
/// cannot fetch as a lockfile to replace, not as a failure. A lockfile
/// resolved for this target pins only wheels the target needs.
#[tokio::test]
async fn an_unfetchable_wheel_fails_only_a_lockfile_resolved_for_this_target() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new_async().await;
    let _alpha = serve(&mut server, "alpha", &[("1.0", wheel("alpha", "1.0", "", &[]))]).await;
    project(root.path(), &server.url(), &["alpha>=1"]);
    pnpm_in(root.path())
        .with_arg("install")
        .assert()
        .success();
    let complete = fs::read_to_string(root.path().join("pylock.toml")).unwrap();
    let mut lock: toml::Value = toml::from_str(&complete).unwrap();
    lock["packages"].as_array_mut().unwrap().push(
        toml::toml! {
            name = "gamma"
            version = "1.0"
            [[wheels]]
            name = "gamma-1.0-py3-none-any.whl"
            url = "https://unused.invalid/gamma-1.0-py3-none-any.whl"
            hashes = { sha256 = "0000000000000000000000000000000000000000000000000000000000000000" }
        }
        .into(),
    );
    fs::write(root.path().join("pylock.toml"), toml::to_string(&lock).unwrap()).unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline"]),
        "gamma-1.0-py3-none-any.whl",
    );

    lock["tool"]["pnpm"]["environment"]["platform_release"] =
        toml::Value::String("0.0.0-elsewhere".to_string());
    let foreign = toml::to_string(&lock).unwrap();
    fs::write(root.path().join("pylock.toml"), &foreign).unwrap();
    assert_failure_contains(
        &mut pnpm_in(root.path()).with_args(["install", "--offline", "--frozen-lockfile"]),
        "gamma-1.0-py3-none-any.whl",
    );
    assert_eq!(fs::read_to_string(root.path().join("pylock.toml")).unwrap(), foreign);
    let output = pnpm_in(root.path())
        .with_args(["install", "--offline"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("stdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    assert!(stdout.contains("[WARN] Ignoring Python lockfile"), "{stdout}");
    assert_eq!(fs::read_to_string(root.path().join("pylock.toml")).unwrap(), complete);
    python(root.path())
        .with_args(["-c", "import alpha"])
        .assert()
        .success();
}
