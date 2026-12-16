mod global_store;
mod no_runtime;
mod resolve_platforms;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_graph_hasher::{
    host_arch,
    host_platform,
};
use serde_json::{
    Map,
    Value,
    json,
};
use sha2::{
    Digest,
    Sha256,
};
use std::{
    fs,
    io::{
        Cursor,
        Write,
    },
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};
use tempfile::TempDir;

pub(crate) struct RuntimeFixture {
    name: &'static str,
    version: &'static str,
    archive_mock: mockito::Mock,
    resolution: Value,
}

#[test]
fn installs_node_deno_and_bun_then_reinstalls_them_offline() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixtures = [
        runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch()),
        runtime_fixture(&mut server, "deno", "2.4.2", host_platform(), host_arch()),
        runtime_fixture(&mut server, "bun", "1.2.19", host_platform(), host_arch()),
    ];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_installed(&workspace, &fixtures);
    assert_runtimes_shared(&root, &workspace, &fixtures);
    let node_root = workspace.join("node_modules/.pnpm-tools/node");
    let node_extras = if host_platform() == "win32" {
        [
            "node_modules/npm/package.json",
            "node_modules/corepack/package.json",
            "npm.cmd",
            "npx.cmd",
            "corepack.cmd",
        ]
    } else {
        [
            "lib/node_modules/npm/package.json",
            "lib/node_modules/corepack/package.json",
            "bin/npm",
            "bin/npx",
            "bin/corepack",
        ]
    };
    for relative in node_extras {
        assert!(!node_root.join(relative).exists(), "Node extra was not stripped: {relative}");
    }

    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    let output = command(&workspace)
        .with_args(["licenses", "list", "--json"])
        .assert()
        .success();
    let report: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
    let packages = report["MIT"].as_array().expect("MIT license group");
    for fixture in &fixtures {
        assert!(
            packages
                .iter()
                .any(|package| package["name"] == fixture.name),
        );
    }
    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();
    assert_installed(&workspace, &fixtures);
    for fixture in &fixtures {
        fixture.archive_mock.assert();
    }
}

#[test]
fn frozen_install_accepts_tool_specifiers_against_a_runtime_lockfile() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixtures = [
        runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch()),
        runtime_fixture(&mut server, "deno", "2.4.2", host_platform(), host_arch()),
        runtime_fixture(&mut server, "bun", "1.2.19", host_platform(), host_arch()),
    ];
    let dependencies = fixtures
        .iter()
        .map(|fixture| {
            (fixture.name.to_string(), Value::String(format!("tool:{}", fixture.version)))
        })
        .collect::<Map<_, _>>();
    fs::write(workspace.join("package.json"), json!({ "dependencies": dependencies }).to_string())
        .unwrap();
    write_runtime_lockfile(&workspace, &fixtures);

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_installed(&workspace, &fixtures);
}

#[test]
fn node_runtime_fails_when_missing_offline() {
    assert_runtime_missing_offline("node", "22.0.0");
}

#[test]
fn deno_runtime_fails_when_missing_offline() {
    assert_runtime_missing_offline("deno", "2.4.2");
}

#[test]
fn bun_runtime_fails_when_missing_offline() {
    assert_runtime_missing_offline("bun", "1.2.19");
}

#[test]
fn node_runtime_fails_on_bad_integrity() {
    assert_runtime_bad_integrity("node", "22.0.0");
}

#[test]
fn deno_runtime_fails_on_bad_integrity() {
    assert_runtime_bad_integrity("deno", "2.4.2");
}

#[test]
fn bun_runtime_fails_on_bad_integrity() {
    assert_runtime_bad_integrity("bun", "1.2.19");
}

#[test]
fn installs_node_runtime_for_the_requested_target_architecture() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let target_os = if host_platform() == "win32" { "linux" } else { "win32" };
    let fixture = runtime_fixture(&mut server, "node", "22.0.0", target_os, "x64");
    write_runtime_manifest(&workspace, std::slice::from_ref(&fixture));
    write_runtime_lockfile(&workspace, std::slice::from_ref(&fixture));

    command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--os", target_os, "--cpu", "x64"])
        .assert()
        .success();
    let expected_bin = if target_os == "win32" { "node.exe" } else { "bin/node" };
    assert!(
        workspace
            .join("node_modules/.pnpm-tools/node")
            .join(expected_bin)
            .exists(),
    );
}

#[test]
fn relinks_the_runtime_when_the_selected_archive_changes() {
    assert_relinks_the_runtime_when_the_selected_archive_changes("project");
}

#[test]
fn relinks_the_runtime_when_the_selected_archive_changes_in_the_global_virtual_store() {
    assert_relinks_the_runtime_when_the_selected_archive_changes("global");
}

fn assert_relinks_the_runtime_when_the_selected_archive_changes(virtual_store_type: &str) {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let settings = fs::read_to_string(&workspace_yaml)
        .unwrap()
        .replace("virtualStoreType: project", &format!("virtualStoreType: {virtual_store_type}"));
    fs::write(&workspace_yaml, settings).unwrap();
    let mut server = mockito::Server::new();
    let mut linux = runtime_fixture(&mut server, "node", "22.0.0", "linux", "x64");
    let windows = runtime_fixture(&mut server, "node", "22.0.0", "win32", "x64");
    linux.resolution["variants"]
        .as_array_mut()
        .unwrap()
        .push(windows.resolution["variants"][0].clone());
    let fixtures = [linux];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);

    let runtime = workspace.join("node_modules/.pnpm-tools/node");
    for (os, expected, stale) in [
        ("linux", "bin/node", "node.exe"),
        ("win32", "node.exe", "bin/node"),
        ("linux", "bin/node", "node.exe"),
    ] {
        command(&workspace)
            .with_args(["install", "--frozen-lockfile", "--os", os, "--cpu", "x64"])
            .assert()
            .success();
        assert!(runtime.join(expected).is_file(), "missing {expected} for {os}");
        assert!(!runtime.join(stale).exists(), "stale {stale} for {os}");
    }
    fixtures[0].archive_mock.assert();
    windows.archive_mock.assert();
}

#[test]
fn installs_node_runtime_from_the_rc_channel() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": format!("runtime:{version}") } }).to_string(),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/.pnpm-tools/node/package.json").exists());
    assert!(fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap().contains(version));
}

#[test]
fn installs_node_from_a_tool_specifier() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": format!("tool:{version}") } }).to_string(),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/.pnpm-tools/node/package.json").exists());
    let parsed = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let recorded = &parsed.importers["."].dependencies.as_ref().unwrap()[&"node".parse().unwrap()];
    assert_eq!(recorded.specifier, format!("tool:{version}"));
    assert_eq!(recorded.version.to_string(), format!("runtime:{version}"));
    assert!(
        parsed.packages
            .as_ref()
            .unwrap()
            .contains_key(&format!("node@runtime:{version}").parse().unwrap()),
    );

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
}

#[test]
fn installs_node_runtime_from_an_authenticated_mirror() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release_with_auth(&mut server, version, Some("Bearer mirror-token"));
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    let server_url = server.url();
    let authority = server_url.trim_start_matches("http:");
    fs::write(workspace.join(".npmrc"), format!("{authority}/:_authToken=mirror-token\n")).unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": format!("runtime:{version}") } }).to_string(),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/.pnpm-tools/node/package.json").exists());
}

/// The registry mock knows no package named "node", so resolving the alias
/// name there instead of leaving the dependency to the runtime resolver
/// fails the update.
#[test]
fn update_latest_keeps_runtime_dependency_on_the_runtime_resolver() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    fs::write(workspace.join(".npmrc"), format!("registry={}/npm/\n", server.url())).unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": format!("runtime:{version}") } }).to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    command(&workspace)
        .with_args(["update", "--latest"])
        .assert()
        .success();

    let manifest = fs::read_to_string(workspace.join("package.json")).unwrap();
    assert!(
        manifest.contains(&format!("runtime:{version}")),
        "the manifest keeps the runtime spec: {manifest}",
    );
}

/// The pick is stable, so it keeps the declared operator and the channel it
/// came from is not saved. The mirror is the rc one because only the `release`
/// channel verifies a detached signature, which no mock can produce.
#[test]
fn update_moves_a_devengines_runtime_range_onto_a_stable_pick() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let _mocks = mock_node_releases(&mut server, &["24.0.0", "24.1.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    write_devengines_manifest(&workspace, "rc/^24.0.0", Some("download"));

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    command(&workspace)
        .with_arg("update")
        .assert()
        .success();

    let manifest = fs::read_to_string(workspace.join("package.json")).unwrap();
    assert!(
        manifest.contains(r#""version":"^24.1.0""#),
        "the declared runtime range moved onto the resolved version: {manifest}",
    );
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(r#""specifier": "runtime:^24.1.0""#),
        "the lockfile specifier agrees with the manifest: {lockfile}",
    );
}

#[test]
fn devengines_node_release_age_applies_to_install_update_and_outdated() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let versions = ["24.2.0", "24.1.0", "24.0.0"];
    let _assets = mock_node_assets(&mut server, &versions, None);
    let _index = server
        .mock("GET", "/index.json")
        .with_body(
            r#"[
        {"version":"v24.2.0","date":"2025-03-10"},
        {"version":"v24.1.0","date":"2025-03-01"},
        {"version":"v24.0.0","date":"2025-02-01"}
    ]"#,
        )
        .create();
    let workspace = prepare_workspace(
        &root,
        &format!(
            "referenceTime: '2025-03-10T12:00:00Z'\nminimumReleaseAge: 1440\nnodeDownloadMirrors:\n  rc: '{}/'\n",
            server.url(),
        ),
    );
    write_devengines_manifest(&workspace, "rc/^24.0.0", Some("download"));
    command(&workspace)
        .with_env("PNPM_CONFIG_REFERENCE_TIME", "2025-02-20T12:00:00Z")
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let outdated = command(&workspace)
        .with_args(["outdated", "--format", "json"])
        .output()
        .unwrap();
    assert_eq!(outdated.status.code(), Some(1), "{outdated:?}");
    let report: Value = serde_json::from_slice(&outdated.stdout).unwrap();
    assert_eq!(report["node"]["current"], "24.0.0");
    assert_eq!(report["node"]["latest"], "24.1.0");

    fs::remove_file(workspace.join("pnpm-lock.yaml")).unwrap();
    for subcommand in ["install", "update"] {
        command(&workspace)
            .with_args([subcommand, "--lockfile-only"])
            .assert()
            .success();
        let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
        assert!(lockfile.contains(r#""version": "tool:24.1.0""#), "{lockfile}");
    }
    write_devengines_manifest(&workspace, "rc/24.2.0", Some("download"));
    let failure = command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&failure.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_NO_MATURE_MATCHING_VERSION"), "{failure}");

    let config_file = workspace.join("pnpm-workspace.yaml");
    let config = fs::read_to_string(&config_file).unwrap();
    fs::write(&config_file, format!("{config}minimumReleaseAgeStrict: false\n")).unwrap();
    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let config = fs::read_to_string(config_file).unwrap();
    assert!(config.contains("node@24.2.0"), "{config}");
}

#[test]
fn update_preserves_compound_node_ranges_in_engine_declarations() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let index = server
        .mock("GET", "/index.json")
        .with_body(r#"[{"version":"v22.11.0","lts":false},{"version":"v24.0.0","lts":false}]"#)
        .expect_at_least(1)
        .create();
    let workspace = prepare_workspace(
        &root,
        &format!("nodeDownloadMirrors:\n  release: '{}/'\n", server.url()),
    );
    let manifest = serde_json::json!({
        "name": "runtime-ranges",
        "version": "1.0.0",
        "engines": { "runtime": { "name": "node", "version": ">= 20 <23", "onFail": "warn" } },
        "devEngines": { "runtime": { "name": "node", "version": ">20 <24", "onFail": "warn" } },
    });
    let path = workspace.join("package.json");
    fs::write(&path, manifest.to_string()).unwrap();

    command(&workspace)
        .with_arg("update")
        .assert()
        .success();

    index.assert();
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap(), manifest);
}

/// The pick is a prerelease, which the runtime resolver pins exactly so the rc
/// channel survives in the version.
#[test]
fn update_moves_a_channel_qualified_devengines_runtime_range() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let _mocks = mock_node_releases(&mut server, &["24.0.0-rc.3", "24.0.0-rc.4"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    write_devengines_manifest(&workspace, "rc/^24.0.0-rc.3", Some("download"));

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    command(&workspace)
        .with_arg("update")
        .assert()
        .success();

    let manifest = fs::read_to_string(workspace.join("package.json")).unwrap();
    assert!(
        manifest.contains(r#""version":"24.0.0-rc.4""#),
        "the declared runtime range moved onto the resolved version: {manifest}",
    );
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let node_specifier = lockfile.importers["."].dev_dependencies
        .as_ref()
        .and_then(|deps| {
            deps.iter()
                .find(|(k, _)| k.to_string() == "node")
        })
        .map(|(_, dep)| dep.specifier.as_str());
    assert_eq!(
        node_specifier,
        Some("runtime:24.0.0-rc.4"),
        "the lockfile specifier agrees with the manifest: {lockfile:#?}",
    );
}

#[test]
fn update_latest_moves_a_devengines_runtime_to_the_newest_major_version() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let initial_mocks = mock_node_releases(&mut server, &["22.0.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    write_devengines_manifest(&workspace, "rc/^22.0.0", Some("download"));

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    drop(initial_mocks);
    let _mocks = mock_node_releases(&mut server, &["24.1.0", "22.5.0", "22.0.0"], None);

    let outdated = command(&workspace)
        .with_args(["outdated", "--format", "json"])
        .output()
        .expect("run outdated");
    assert_eq!(outdated.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&outdated.stdout).unwrap();
    assert_eq!(report["node"]["current"], "22.0.0");
    assert_eq!(report["node"]["latest"], "24.1.0");

    let compat_outdated = command(&workspace)
        .with_args(["outdated", "--compatible", "--format", "json"])
        .output()
        .expect("run outdated --compatible");
    assert_eq!(compat_outdated.status.code(), Some(1));
    let compat_report: Value = serde_json::from_slice(&compat_outdated.stdout).unwrap();
    assert_eq!(compat_report["node"]["current"], "22.0.0");
    assert_eq!(compat_report["node"]["latest"], "22.5.0");

    command(&workspace)
        .with_args(["update", "--latest"])
        .assert()
        .success();

    let manifest = fs::read_to_string(workspace.join("package.json")).unwrap();
    assert!(
        manifest.contains(r#""version":"^24.1.0""#),
        "the declared runtime range moved onto the latest major: {manifest}",
    );
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(r#""specifier": "runtime:^24.1.0""#)
            && lockfile.contains(r#""version": "tool:24.1.0""#),
        "the lockfile specifier and version agree with the manifest: {lockfile}",
    );
    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
}

/// `devEngines.runtime` stores no protocol, so its lockfile specifier stays
/// `runtime:` whichever spelling the command used.
#[test]
fn tool_requests_keep_runtime_specifier_for_devengines_runtime() {
    for subcommand in ["add", "update"] {
        let root = tempfile::tempdir().unwrap();
        let mut server = mockito::Server::new();
        let _mocks = mock_node_releases(&mut server, &["24.0.0", "24.1.0"], None);
        let workspace = prepare_workspace(
            &root,
            format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
        );
        write_devengines_manifest(&workspace, "rc/24.0.0", Some("download"));
        command(&workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();

        command(&workspace)
            .with_args([subcommand, "node@tool:rc/24.1.0", "--lockfile-only"])
            .assert()
            .success();

        let manifest = fs::read_to_string(workspace.join("package.json")).unwrap();
        let lockfile_text = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
        let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
        let node_version = lockfile.importers["."].dev_dependencies
            .as_ref()
            .and_then(|deps| {
                deps.iter()
                    .find(|(k, _)| k.to_string() == "node")
            })
            .map(|(_, dep)| dep.version.to_string());
        assert!(
            manifest.contains("devEngines")
                && !manifest.contains("tool:")
                && node_version.as_deref() == Some("runtime:24.1.0")
                && !lockfile_text.contains(r#""specifier": "tool:"#)
                && !lockfile_text.contains(r#""node": "tool:"#),
            "{subcommand}: {manifest}\n{lockfile_text}",
        );
    }
}

#[test]
fn add_keeps_the_locked_devengines_runtime_version() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let mocks = mock_node_releases(&mut server, &["24.0.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    write_devengines_manifest(&workspace, "rc/^24.0.0", Some("download"));
    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    drop(mocks);
    let _mocks = mock_node_releases(&mut server, &["24.0.0", "24.1.0"], None);
    let dep = root.path().join("dep");
    fs::create_dir(&dep).unwrap();
    fs::write(dep.join("package.json"), r#"{"name":"dep","version":"1.0.0"}"#).unwrap();

    command(&workspace)
        .with_args(["add", "../dep", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(r#""version": "tool:24.0.0""#) && !lockfile.contains("24.1.0"),
        "the runtime stays at its locked version: {lockfile}",
    );
}

#[test]
fn dedupe_keeps_the_locked_runtime_of_a_dependency_engine() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let mocks = mock_node_releases(&mut server, &["24.0.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({
            "name": "dependency",
            "version": "1.0.0",
            "engines": {
                "runtime": { "name": "node", "version": "rc/^24.0.0", "onFail": "download" },
            },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "dependency": "file:dependency" } }).to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    drop(mocks);
    let _mocks = mock_node_releases(&mut server, &["24.0.0", "24.1.0"], None);

    command(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains("node@tool:24.0.0") && !lockfile.contains("24.1.0"),
        "the runtime stays at its locked version: {lockfile}",
    );
}

#[test]
fn dedupe_keeps_the_locked_devengines_runtime_version() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let mocks = mock_node_releases(&mut server, &["24.0.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    write_devengines_manifest(&workspace, "rc/^24.0.0", Some("download"));
    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    drop(mocks);
    let _mocks = mock_node_releases(&mut server, &["24.0.0", "24.1.0"], None);

    command(&workspace)
        .with_args(["dedupe", "--check"])
        .assert()
        .success();
    command(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(r#""version": "tool:24.0.0""#) && !lockfile.contains("24.1.0"),
        "the runtime stays at its locked version: {lockfile}",
    );
}

/// pnpm/pnpm#14817: the registry mock knows no package named "node", so the
/// install fails if the npm resolver claims the union instead of leaving it
/// to the runtime resolver.
#[test]
fn installs_node_runtime_for_a_devengines_range_union() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let _mocks = mock_node_releases(&mut server, &["24.1.0"], None);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    fs::write(workspace.join(".npmrc"), format!("registry={}/npm/\n", server.url())).unwrap();
    write_devengines_manifest(&workspace, "rc/^23.0.0 || ^24.0.0", Some("download"));

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(r#""specifier": "runtime:rc/^23.0.0 || ^24.0.0""#)
            && lockfile.contains(r#""version": "tool:24.1.0""#)
            && lockfile.contains("node@tool:24.1.0"),
        "the runtime resolver resolved the union: {lockfile}",
    );
    assert!(workspace.join("node_modules/.pnpm-tools/node/package.json").exists());
}

#[test]
fn installs_node_runtime_declared_by_a_dependency_engine() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "22.19.0-rc.1";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url()).as_str(),
    );
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({
            "name": "dependency",
            "version": "1.0.0",
            "engines": {
                "runtime": {
                    "name": "node",
                    "version": version,
                    "onFail": "download",
                },
            },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "dependency": "file:dependency" } }).to_string(),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(format!("node@tool:{version}").as_str()),
        "lockfile was:\n{lockfile}",
    );
}

#[test]
fn runtime_on_fail_download_reifies_the_manifest_runtime() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "runtimeOnFail: download\n");
    let mut server = mockito::Server::new();
    let fixture = runtime_fixture(&mut server, "node", "24.0.0", host_platform(), host_arch());
    write_devengines_manifest(&workspace, fixture.version, None);
    write_runtime_lockfile_for_group(&workspace, std::slice::from_ref(&fixture), "devDependencies");

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_installed(&workspace, std::slice::from_ref(&fixture));
}

#[test]
fn devengines_runtime_with_download_is_installed() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixture = runtime_fixture(&mut server, "node", "24.0.0", host_platform(), host_arch());
    write_devengines_manifest(&workspace, fixture.version, Some("download"));
    write_runtime_lockfile_for_group(&workspace, std::slice::from_ref(&fixture), "devDependencies");

    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_installed(&workspace, std::slice::from_ref(&fixture));
}

#[cfg(unix)]
#[test]
fn downloaded_node_runtime_is_available_to_dependency_lifecycle_scripts() {
    assert_downloaded_node_runtime_reaches_dependency_lifecycle_scripts(false);
}

/// A slot in the global virtual store has no `node_modules` ancestor inside
/// the project, so the runtime's `node` cannot be found by walking up from it.
/// See <https://github.com/pnpm/pnpm/issues/15652>.
#[cfg(unix)]
#[test]
fn downloaded_node_runtime_is_available_to_dependency_lifecycle_scripts_in_the_global_virtual_store()
 {
    assert_downloaded_node_runtime_reaches_dependency_lifecycle_scripts(true);
}

#[cfg(unix)]
#[test]
fn loaded_linker_runs_scripts_with_the_downloaded_node_runtime() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!("nodeDownloadMirrors:\n  rc: '{}/'\nnodeLinker:\n  type: loaded\n", server.url())
            .as_str(),
    );
    fs::write(
        workspace.join("package.json"),
        json!({
            "scripts": { "test": "node && printf ran > runtime-ran" },
            "devEngines": {
                "runtime": { "name": "node", "version": version, "onFail": "download" },
            },
        })
        .to_string(),
    )
    .unwrap();
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_arg("install")
        .assert()
        .success();
    let manifest: Value = serde_json::from_slice(
        &fs::read(workspace.join("node_modules/.pnpm/.store-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["packages"][format!("node@runtime:{version}")]["resolution"], "node");
    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["run", "test"])
        .assert()
        .success();
    assert!(workspace.join("runtime-ran").exists());
}

/// A filtered install that leaves the root project out still builds
/// dependencies with the root project's runtime, the one that keys their
/// slots and side-effects cache entries.
#[cfg(unix)]
#[test]
fn filtered_install_builds_dependencies_with_the_root_runtime() {
    assert_filtered_install_builds_dependencies_with_the_root_runtime(false);
}

#[cfg(unix)]
#[test]
fn filtered_install_builds_dependencies_with_the_root_runtime_in_the_global_virtual_store() {
    assert_filtered_install_builds_dependencies_with_the_root_runtime(true);
}

#[cfg(unix)]
fn assert_filtered_install_builds_dependencies_with_the_root_runtime(global_virtual_store: bool) {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!(
            "packages:\n  - app\nnodeDownloadMirrors:\n  rc: '{}/'\nallowBuilds:\n  'dependency@file:dependency': true\n",
            server.url(),
        )
        .as_str(),
    );
    if global_virtual_store {
        let workspace_yaml = workspace.join("pnpm-workspace.yaml");
        let yaml = fs::read_to_string(&workspace_yaml)
            .unwrap()
            .replace("virtualStoreType: project", "virtualStoreType: global");
        fs::write(workspace_yaml, yaml).unwrap();
    }
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({
            "name": "dependency",
            "version": "1.0.0",
            "scripts": { "install": "node && printf ran > lifecycle-ran" },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "name": "root",
            "devEngines": {
                "runtime": { "name": "node", "version": version, "onFail": "download" },
            },
        })
        .to_string(),
    )
    .unwrap();
    let app = workspace.join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("package.json"),
        json!({ "name": "app", "dependencies": { "dependency": "file:../dependency" } }).to_string(
        ),
    )
    .unwrap();
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["install", "--frozen-lockfile", "--filter", "app"])
        .assert()
        .success();
    let lifecycle_marker = app.join("node_modules/dependency/lifecycle-ran");
    assert!(lifecycle_marker.exists(), "missing lifecycle marker: {lifecycle_marker:?}");
}

#[cfg(unix)]
fn assert_downloaded_node_runtime_reaches_dependency_lifecycle_scripts(global_virtual_store: bool) {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!(
            "nodeDownloadMirrors:\n  rc: '{}/'\nallowBuilds:\n  'dependency@file:dependency': true\n",
            server.url(),
        )
        .as_str(),
    );
    if global_virtual_store {
        let workspace_yaml = workspace.join("pnpm-workspace.yaml");
        let yaml = fs::read_to_string(&workspace_yaml)
            .unwrap()
            .replace("virtualStoreType: project", "virtualStoreType: global");
        fs::write(workspace_yaml, yaml).unwrap();
    }
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({
            "name": "dependency",
            "version": "1.0.0",
            "scripts": { "install": "node && printf ran > lifecycle-ran" },
        })
        .to_string(),
    )
    .unwrap();
    // A hoisted package that publishes a `node` bin must not shadow the
    // runtime whose version keys the slot.
    let fake_node = workspace.join("fake-node");
    fs::create_dir(&fake_node).unwrap();
    fs::write(
        fake_node.join("package.json"),
        json!({ "name": "fake-node", "version": "1.0.0", "bin": { "node": "node.sh" } }).to_string(
        ),
    )
    .unwrap();
    fs::write(fake_node.join("node.sh"), "#!/bin/sh\nprintf ran > fake-node-ran\n").unwrap();
    let wrapper = workspace.join("wrapper");
    fs::create_dir(&wrapper).unwrap();
    fs::write(
        wrapper.join("package.json"),
        json!({
            "name": "wrapper",
            "version": "1.0.0",
            "dependencies": { "fake-node": "file:../fake-node" },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "dependencies": { "dependency": "file:dependency", "wrapper": "file:wrapper" },
            "devEngines": {
                "runtime": { "name": "node", "version": version, "onFail": "download" },
            },
        })
        .to_string(),
    )
    .unwrap();
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_arg("install")
        .assert()
        .success();
    let lifecycle_marker = workspace.join("node_modules/dependency/lifecycle-ran");
    assert!(lifecycle_marker.exists(), "missing lifecycle marker: {lifecycle_marker:?}");
    // The hoisted bins are linked after the first build, so build again.
    fs::remove_file(&lifecycle_marker).unwrap();
    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["rebuild", "dependency"])
        .assert()
        .success();
    assert!(lifecycle_marker.exists(), "the rebuild did not run the install script");
    let fake_node_marker = workspace.join("node_modules/dependency/fake-node-ran");
    assert!(!fake_node_marker.exists(), "the hoisted `node` bin shadowed the runtime");

    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    command(&workspace)
        .with_env("PATH", empty_path)
        .with_args(["install", "--frozen-lockfile", "--offline"])
        .assert()
        .success();
    assert!(lifecycle_marker.exists(), "missing lifecycle marker: {lifecycle_marker:?}");
}

#[test]
fn devengines_runtime_without_download_is_not_installed() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    write_devengines_manifest(&workspace, "24.0.0", None);

    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(!lockfile.contains("node@runtime:"), "lockfile was:\n{lockfile}");
}

#[test]
fn runtime_on_fail_ignore_removes_the_synthesized_runtime_dependency() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "runtimeOnFail: ignore\n");
    fs::write(
        workspace.join("package.json"),
        json!({
            "devEngines": {
                "runtime": {
                    "name": "node",
                    "version": "24.0.0",
                    "onFail": "download",
                },
            },
        })
        .to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(!lockfile.contains("node@runtime:"), "lockfile was:\n{lockfile}");
}

#[test]
fn dependency_edits_preserve_declared_runtime_policies() {
    assert_dependency_edits_preserve_runtime(&[]);
}

#[test]
fn filtered_dependency_edits_preserve_declared_runtime_policies() {
    assert_dependency_edits_preserve_runtime(&["--filter", "project"]);
}

fn assert_dependency_edits_preserve_runtime(selection: &[&str]) {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "packages: [member]\nruntimeOnFail: ignore\n");
    let project = if selection.is_empty() {
        workspace.clone()
    } else {
        let dir = workspace.join("member");
        fs::create_dir(&dir).unwrap();
        fs::write(workspace.join("package.json"), "{}").unwrap();
        dir
    };
    let manifest_path = project.join("package.json");
    let manifest = json!({
        "name": "project",
        "devEngines": { "runtime": { "name": "node", "version": "24" } },
        "engines": { "runtime": [{ "name": "bun", "version": "1", "onFail": "download" }] },
    });
    fs::write(&manifest_path, manifest.to_string()).unwrap();
    fs::create_dir(project.join("fixture")).unwrap();
    fs::write(project.join("fixture/package.json"), r#"{"name":"fixture","version":"1.0.0"}"#)
        .unwrap();

    for (args, expected_dependency) in [
        (vec!["add", "fixture@link:./fixture"], Some("link:./fixture")),
        (vec!["update"], Some("link:./fixture")),
        (vec!["update", "--latest", "--offline"], Some("link:./fixture")),
        (vec!["remove", "fixture"], None),
    ] {
        command(&project)
            .with_args(selection)
            .with_args(args)
            .assert()
            .success();
        let saved: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        assert_eq!(saved["dependencies"]["fixture"].as_str(), expected_dependency);
        assert_eq!(saved["devEngines"], manifest["devEngines"]);
        assert_eq!(saved["engines"], manifest["engines"]);
        let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
        assert!(!lockfile.contains("bun@runtime:"), "lockfile was:\n{lockfile}");
    }

    command(&project)
        .with_args(selection)
        .with_args(["--config.runtime-on-fail=download", "remove", "--offline", "node", "bun"])
        .assert()
        .success();
    let saved: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(saved["devEngines"].get("runtime"), None);
    assert_eq!(saved["engines"].get("runtime"), None);
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(!lockfile.contains("runtime:"), "lockfile was:\n{lockfile}");
}

#[test]
fn repeat_install_acts_on_a_runtime_on_fail_change() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let mirrors = format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url());
    let workspace = prepare_workspace(&root, &format!("{mirrors}runtimeOnFail: ignore\n"));
    write_devengines_manifest(&workspace, version, None);
    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let workspace_manifest = workspace.join("pnpm-workspace.yaml");
    let settings = fs::read_to_string(&workspace_manifest).unwrap();
    fs::write(
        &workspace_manifest,
        settings.replace("runtimeOnFail: ignore", "runtimeOnFail: download"),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(
        lockfile.contains(format!("node@tool:{version}").as_str()),
        "lockfile was:\n{lockfile}",
    );
    assert!(workspace.join("node_modules/.pnpm-tools/node/package.json").exists());
}

#[test]
fn explicit_node_version_takes_priority_over_the_manifest_runtime() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "engineStrict: true\nnodeVersion: 20.0.0\n");
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({ "name": "dependency", "version": "1.0.0", "engines": { "node": "<21" } })
            .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "dependencies": { "dependency": "file:dependency" },
            "devEngines": {
                "runtime": { "name": "node", "version": "^22.0.0", "onFail": "ignore" },
            },
        })
        .to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
}

#[test]
fn devengines_runtime_range_does_not_replace_the_running_node_version() {
    let node_major = running_node_major();
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({
            "name": "dependency",
            "version": "1.0.0",
            "engines": { "node": format!(">={node_major}.0.0") },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "optionalDependencies": { "dependency": "file:dependency" },
            "devEngines": {
                "runtime": {
                    "name": "node",
                    "version": format!(">={}.0.0", node_major.saturating_sub(1)),
                    "onFail": "error",
                },
            },
        })
        .to_string(),
    )
    .unwrap();

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace.join("node_modules/dependency/package.json").exists(),
        "an optional dependency the running Node.js supports must be installed",
    );
}

fn running_node_major() -> u64 {
    let output = Command::new("node")
        .with_arg("--version")
        .output()
        .expect("run node --version");
    assert!(output.status.success(), "node --version must succeed");
    String::from_utf8(output.stdout)
        .expect("decode node --version")
        .trim()
        .trim_start_matches('v')
        .split('.')
        .next()
        .expect("node --version reports a major")
        .parse()
        .expect("node major parses")
}

#[test]
fn node_version_from_the_environment_takes_priority_over_the_manifest_runtime() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "engineStrict: true\n");
    let dependency = workspace.join("dependency");
    fs::create_dir(&dependency).unwrap();
    fs::write(
        dependency.join("package.json"),
        json!({ "name": "dependency", "version": "1.0.0", "engines": { "node": "<21" } })
            .to_string(),
    )
    .unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({
            "dependencies": { "dependency": "file:dependency" },
            "devEngines": {
                "runtime": { "name": "node", "version": "^22.0.0", "onFail": "ignore" },
            },
        })
        .to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_env("PNPM_CONFIG_NODE_VERSION", "20.0.0")
        .with_arg("install")
        .assert()
        .success();
}

fn assert_runtime_missing_offline(name: &'static str, version: &'static str) {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { name: format!("runtime:{version}") } }).to_string(),
    )
    .unwrap();
    let output = command(&workspace)
        .with_args(["install", "--offline"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(
        stderr.to_ascii_lowercase().contains(name),
        "stderr did not identify the missing {name} runtime:\n{stderr}",
    );
}

fn assert_runtime_bad_integrity(name: &'static str, version: &'static str) {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "fetchRetryMintimeout: 1\nfetchRetryMaxtimeout: 1\n");
    let mut server = mockito::Server::new();
    let mut fixture = runtime_fixture(&mut server, name, version, host_platform(), host_arch());
    let bad_integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(b"different runtime archive")
        .result()
        .to_string();
    fixture.resolution["variants"][0]["resolution"]["integrity"] = Value::String(bad_integrity);
    write_runtime_manifest(&workspace, std::slice::from_ref(&fixture));
    write_runtime_lockfile(&workspace, std::slice::from_ref(&fixture));
    let output = command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(stderr.contains("Integrity check failed"), "stderr was:\n{stderr}");
}

pub(crate) fn prepare_workspace(root: &TempDir, extra_yaml: &str) -> PathBuf {
    let workspace = root.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("storeDir: ../store\ncacheDir: ../cache\nvirtualStoreType: project\n{extra_yaml}"),
    )
    .unwrap();
    workspace
}

pub(crate) fn runtime_fixture(
    server: &mut mockito::Server,
    name: &'static str,
    version: &'static str,
    target_os: &str,
    target_cpu: &str,
) -> RuntimeFixture {
    let is_zip = name != "node" || target_os == "win32";
    let bin_path = runtime_bin_path(name, target_os);
    let prefix = (name == "bun" || (name == "node" && is_zip)).then(|| format!("{name}-fixture"));
    let bytes = if is_zip {
        build_zip(name, target_os, prefix.as_deref(), name == "node")
    } else {
        build_tarball(name, version, name == "node")
    };
    let archive_path = format!("/{name}-{target_os}-{target_cpu}.archive");
    let archive_mock = server
        .mock("GET", archive_path.as_str())
        .with_status(200)
        .with_body(bytes.clone())
        .expect(1)
        .create();
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&bytes)
        .result()
        .to_string();
    let mut resolution = json!({
        "type": "binary",
        "archive": if is_zip { "zip" } else { "tarball" },
        "url": format!("{}{archive_path}", server.url()),
        "integrity": integrity,
        "bin": if name == "node" { json!({ "node": bin_path }) } else { json!(bin_path) },
    });
    if let Some(prefix) = prefix {
        resolution["prefix"] = Value::String(prefix);
    }
    RuntimeFixture {
        name,
        version,
        archive_mock,
        resolution: json!({
            "type": "variations",
            "variants": [{
                "targets": [{ "os": target_os, "cpu": target_cpu }],
                "resolution": resolution,
            }],
        }),
    }
}

pub(crate) fn write_runtime_manifest(workspace: &Path, fixtures: &[RuntimeFixture]) {
    let dependencies = fixtures
        .iter()
        .map(|fixture| {
            (fixture.name.to_string(), Value::String(format!("runtime:{}", fixture.version)))
        })
        .collect::<Map<_, _>>();
    fs::write(workspace.join("package.json"), json!({ "dependencies": dependencies }).to_string())
        .unwrap();
}

pub(crate) fn write_runtime_lockfile(workspace: &Path, fixtures: &[RuntimeFixture]) {
    write_runtime_lockfile_for_group(workspace, fixtures, "dependencies");
}

fn write_runtime_lockfile_for_group(
    workspace: &Path,
    fixtures: &[RuntimeFixture],
    dependency_group: &str,
) {
    let mut importer_dependencies = Map::new();
    let mut packages = Map::new();
    let mut snapshots = Map::new();
    for fixture in fixtures {
        let version = format!("runtime:{}", fixture.version);
        let key = format!("{}@{version}", fixture.name);
        importer_dependencies.insert(
            fixture.name.to_string(),
            json!({ "specifier": version, "version": version }),
        );
        packages.insert(
            key.clone(),
            json!({
                "hasBin": true,
                "resolution": fixture.resolution,
                "version": fixture.version,
            }),
        );
        snapshots.insert(key, json!({}));
    }
    let mut importer = Map::new();
    importer.insert(dependency_group.to_string(), Value::Object(importer_dependencies));
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": { ".": importer },
        "packages": packages,
        "snapshots": snapshots,
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();
}

fn write_devengines_manifest(workspace: &Path, version: &str, on_fail: Option<&str>) {
    let mut runtime = json!({ "name": "node", "version": version });
    if let Some(on_fail) = on_fail {
        runtime["onFail"] = Value::String(on_fail.to_string());
    }
    fs::write(
        workspace.join("package.json"),
        json!({ "devEngines": { "runtime": runtime } }).to_string(),
    )
    .unwrap();
}

/// Where an install links the runtime `name`: under the tools directory, or
/// at its alias under the hoisted linker.
fn runtime_dir(workspace: &Path, name: &str) -> PathBuf {
    let settings = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap_or_default();
    let modules = workspace.join("node_modules");
    if settings.contains("nodeLinker: hoisted") {
        modules.join(name)
    } else {
        modules.join(".pnpm-tools").join(name)
    }
}

fn assert_installed(workspace: &Path, fixtures: &[RuntimeFixture]) {
    for fixture in fixtures {
        let manifest_path = runtime_dir(workspace, fixture.name).join("package.json");
        let manifest: Value = serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
        assert_eq!(manifest["license"], "MIT", "license for {}", fixture.name);
        let bin_dir = workspace.join("node_modules/.bin");
        assert!(
            [
                bin_dir.join(fixture.name),
                bin_dir.join(format!("{}.exe", fixture.name)),
                bin_dir.join(format!("{}.cmd", fixture.name)),
            ]
            .iter()
            .any(|path| path.exists()),
            "runtime bin was not linked for {}",
            fixture.name,
        );
    }
}

/// A project-local install still places each runtime in the global
/// virtual store, so projects share one copy.
fn assert_runtimes_shared(root: &TempDir, workspace: &Path, fixtures: &[RuntimeFixture]) {
    let links = root
        .path()
        .join("store")
        .canonicalize()
        .unwrap();
    for fixture in fixtures {
        let runtime = workspace
            .join("node_modules/.pnpm-tools")
            .join(fixture.name)
            .canonicalize()
            .unwrap();
        dbg!(&runtime, &links);
        assert!(runtime.starts_with(&links), "{} is not in the store", fixture.name);
        assert!(
            runtime
                .components()
                .any(|component| component.as_os_str() == "links"),
            "{} is not in the global virtual store",
            fixture.name,
        );
    }
}

fn runtime_bin_path(name: &str, target_os: &str) -> String {
    if target_os == "win32" {
        format!("{name}.exe")
    } else if name == "node" {
        "bin/node".to_string()
    } else {
        name.to_string()
    }
}

/// The argument that makes a runtime built by [`build_tarball`] print its
/// version. It prints nothing otherwise.
const PRINT_FIXTURE_VERSION: &str = "print-fixture-version";

fn build_tarball(name: &str, version: &str, node_extras: bool) -> Vec<u8> {
    let prefix = format!("{name}-v{version}-fixture");
    let mut tar = tar::Builder::new(Vec::new());
    append_tar(
        &mut tar,
        format!("{prefix}/{}", runtime_bin_path(name, "linux")).as_str(),
        format!("#!/bin/sh\nif [ \"$1\" = {PRINT_FIXTURE_VERSION} ]; then echo {version}; fi\n")
            .as_bytes(),
        0o755,
    );
    if node_extras {
        for path in [
            "lib/node_modules/npm/package.json",
            "lib/node_modules/corepack/package.json",
            "bin/npm",
            "bin/npx",
            "bin/corepack",
        ] {
            append_tar(&mut tar, format!("{prefix}/{path}").as_str(), b"extra", 0o755);
        }
    }
    let tar = tar.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar).unwrap();
    encoder.finish().unwrap()
}

fn append_tar(tar: &mut tar::Builder<Vec<u8>>, path: &str, body: &[u8], mode: u32) {
    let mut header = tar::Header::new_gnu();
    header.set_size(body.len() as u64);
    header.set_mode(mode);
    tar.append_data(&mut header, path, body).unwrap();
}

fn build_zip(name: &str, target_os: &str, prefix: Option<&str>, node_extras: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut bytes));
        #[expect(
            clippy::unreadable_literal,
            reason = "an octal file mode, conventionally written without separators"
        )]
        let options: zip::write::FileOptions<()> = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(0o100755);
        let path = |relative: &str| {
            prefix
                .map(|p| format!("{p}/{relative}"))
                .unwrap_or_else(|| relative.to_string())
        };
        writer
            .start_file(path(runtime_bin_path(name, target_os).as_str()), options)
            .unwrap();
        writer.write_all(b"runtime fixture").unwrap();
        if node_extras {
            for relative in [
                "node_modules/npm/package.json",
                "node_modules/corepack/package.json",
                "npm.cmd",
                "npx.cmd",
                "corepack.cmd",
            ] {
                writer
                    .start_file(path(relative), options)
                    .unwrap();
                writer.write_all(b"extra").unwrap();
            }
        }
        writer.finish().unwrap();
    }
    bytes
}

fn node_archive_name(version: &str, platform: &str, arch: &str) -> String {
    let platform = if platform == "win32" { "win" } else { platform };
    let extension = if platform == "win" { "zip" } else { "tar.gz" };
    format!("node-v{version}-{platform}-{arch}.{extension}")
}

pub(crate) fn mock_node_release(server: &mut mockito::Server, version: &str) -> [mockito::Mock; 3] {
    mock_node_release_with_auth(server, version, None)
}

fn mock_node_release_with_auth(
    server: &mut mockito::Server,
    version: &str,
    authorization: Option<&str>,
) -> [mockito::Mock; 3] {
    mock_node_releases(server, &[version], authorization)
        .try_into()
        .expect("one version serves an index, its sums and its archive")
}

pub(crate) fn mock_node_releases(
    server: &mut mockito::Server,
    versions: &[&str],
    authorization: Option<&str>,
) -> Vec<mockito::Mock> {
    let entries = versions
        .iter()
        .map(|version| format!(r#"{{"version":"v{version}","lts":false}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let mut index = server
        .mock("GET", "/index.json")
        .with_status(200)
        .with_body(format!("[{entries}]"));
    if let Some(authorization) = authorization {
        index = index.match_header("authorization", authorization);
    }
    let mut mocks = vec![index.create()];
    mocks.extend(mock_node_assets(server, versions, authorization));
    mocks
}

fn mock_node_assets(
    server: &mut mockito::Server,
    versions: &[&str],
    authorization: Option<&str>,
) -> Vec<mockito::Mock> {
    let mut mocks = Vec::new();
    for version in versions {
        let (archive_name, archive) = host_node_archive(version);
        let digest = format!("{:x}", Sha256::digest(&archive));
        let mut shasums = server
            .mock("GET", format!("/v{version}/SHASUMS256.txt").as_str())
            .with_status(200)
            .with_body(format!("{digest}  {archive_name}\n"));
        if let Some(authorization) = authorization {
            shasums = shasums.match_header("authorization", authorization);
        }
        mocks.push(shasums.create());
        let mut archive_mock = server
            .mock("GET", format!("/v{version}/{archive_name}").as_str())
            .with_status(200)
            .with_body(archive);
        if let Some(authorization) = authorization {
            archive_mock = archive_mock.match_header("authorization", authorization);
        }
        mocks.push(archive_mock.create());
    }
    mocks
}

/// The name and bytes of the Node.js `version` archive for this host.
fn host_node_archive(version: &str) -> (String, Vec<u8>) {
    let archive_name = node_archive_name(version, host_platform(), host_arch());
    let archive = if host_platform() == "win32" {
        let prefix = archive_name.strip_suffix(".zip").unwrap();
        build_zip("node", "win32", Some(prefix), true)
    } else {
        build_tarball("node", version, true)
    };
    (archive_name, archive)
}

fn command(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").unwrap().with_current_dir(workspace)
}

/// A package that takes the runtime as a peer runs its build scripts with
/// that runtime. The workspace root pins none and `PATH` holds none, so
/// `node` can only come from the peer.
#[cfg(unix)]
#[test]
fn a_package_builds_with_the_runtime_it_takes_as_a_peer() {
    for (dedupe_peers, virtual_store_type) in
        [(false, "project"), (true, "project"), (false, "global")]
    {
        let root = tempfile::tempdir().unwrap();
        let mut server = mockito::Server::new();
        let version = "24.0.0-rc.4";
        let _mocks = mock_node_release(&mut server, version);
        let workspace = prepare_workspace(
            &root,
            format!(
                "packages:\n  - app\nnodeDownloadMirrors:\n  rc: '{}/'\ndedupePeers: {dedupe_peers}\nallowBuilds:\n  'dep@file:dep': true\n",
                server.url(),
            )
            .as_str(),
        );
        let workspace_yaml = workspace.join("pnpm-workspace.yaml");
        let yaml = fs::read_to_string(&workspace_yaml)
            .unwrap()
            .replace(
                "virtualStoreType: project",
                &format!("virtualStoreType: {virtual_store_type}"),
            );
        fs::write(workspace_yaml, yaml).unwrap();
        fs::create_dir_all(workspace.join("dep")).unwrap();
        fs::write(
            workspace.join("dep/package.json"),
            json!({
                "name": "dep",
                "version": "1.0.0",
                "peerDependencies": { "node": "*" },
                "scripts": { "install": "node && printf ran > lifecycle-ran" },
            })
            .to_string(),
        )
        .unwrap();
        fs::write(workspace.join("package.json"), json!({ "name": "root" }).to_string()).unwrap();
        let app = workspace.join("app");
        fs::create_dir(&app).unwrap();
        fs::write(
            app.join("package.json"),
            json!({
                "name": "app",
                "dependencies": { "dep": "file:../dep" },
                "devDependencies": { "node": format!("runtime:{version}") },
            })
            .to_string(),
        )
        .unwrap();
        let empty_path = root.path().join("empty-path");
        fs::create_dir(&empty_path).unwrap();
        std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

        command(&workspace)
            .with_env("PATH", &empty_path)
            .with_arg("install")
            .assert()
            .success();

        let case = format!("dedupePeers: {dedupe_peers}, virtualStoreType: {virtual_store_type}");
        let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
        assert!(
            lockfile.contains(&format!(r#""version": "tool:{version}""#)),
            "{case}\n{lockfile}",
        );
        let lifecycle_marker = app.join("node_modules/dep/lifecycle-ran");
        assert!(lifecycle_marker.exists(), "{case}: missing {lifecycle_marker:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_runtime_taken_as_a_peer_stays_off_the_path_of_other_builds() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        format!(
            "packages:\n  - app\nnodeDownloadMirrors:\n  rc: '{}/'\nallowBuilds:\n  'dep@file:dep': true\n  'other@file:other': true\n",
            server.url(),
        )
        .as_str(),
    );
    for (name, manifest) in [
        ("dep", json!({ "name": "dep", "version": "1.0.0", "peerDependencies": { "node": "*" } })),
        (
            "other",
            json!({
                "name": "other",
                "version": "1.0.0",
                "scripts": { "install": "command -v node > found-node || true" },
            }),
        ),
    ] {
        fs::create_dir_all(workspace.join(name)).unwrap();
        fs::write(workspace.join(name).join("package.json"), manifest.to_string()).unwrap();
    }
    fs::write(workspace.join("package.json"), json!({ "name": "root" }).to_string()).unwrap();
    let app = workspace.join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("package.json"),
        json!({
            "name": "app",
            "dependencies": { "dep": "file:../dep", "other": "file:../other" },
            "devDependencies": { "node": format!("runtime:{version}") },
        })
        .to_string(),
    )
    .unwrap();
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_arg("install")
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    assert!(lockfile.contains(&format!(r#""version": "tool:{version}""#)), "{lockfile}");
    let found_node = fs::read_to_string(app.join("node_modules/other/found-node")).unwrap();
    assert_eq!(found_node, "");
}

/// A workspace of `app-a` and `app-b`, which depend on a `dep` that ships a
/// `binding.gyp` and whose approved build records the Node.js it ran with.
/// `app-b` and the root pin the given runtimes. Installed with no scripts
/// run, so `dep` is known to ship the `binding.gyp`. Returns the workspace
/// and a `PATH` that holds no `node`.
#[cfg(unix)]
fn install_gyp_dep_workspace(
    root: &tempfile::TempDir,
    mirror: &str,
    root_runtime: Option<&str>,
    app_b_runtime: Option<&str>,
) -> (PathBuf, PathBuf) {
    let workspace = prepare_workspace(
        root,
        format!(
            "packages:\n  - app-*\nnodeDownloadMirrors:\n  rc: '{mirror}/'\nallowBuilds:\n  'dep@file:dep': true\n",
        )
        .as_str(),
    );
    fs::create_dir_all(workspace.join("dep")).unwrap();
    fs::write(
        workspace.join("dep/package.json"),
        json!({
            "name": "dep",
            "version": "1.0.0",
            "scripts": { "install": format!("node {PRINT_FIXTURE_VERSION} > built-with") },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(workspace.join("dep/binding.gyp"), "{}").unwrap();
    let runtime = |version: Option<&str>| match version {
        Some(version) => json!({ "node": format!("runtime:{version}") }),
        None => json!({}),
    };
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "root", "devDependencies": runtime(root_runtime) }).to_string(),
    )
    .unwrap();
    for (name, version) in [("app-a", None), ("app-b", app_b_runtime)] {
        fs::create_dir(workspace.join(name)).unwrap();
        fs::write(
            workspace.join(name).join("package.json"),
            json!({
                "name": name,
                "dependencies": { "dep": "file:../dep" },
                "devDependencies": runtime(version),
            })
            .to_string(),
        )
        .unwrap();
    }
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();
    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    (workspace, empty_path)
}

#[cfg(unix)]
fn dep_built_with(workspace: &Path, app: &str, version: &str) -> PathBuf {
    let dep = fs::canonicalize(workspace.join(app).join("node_modules/dep")).unwrap();
    assert_eq!(fs::read_to_string(dep.join("built-with")).unwrap().trim(), version);
    dep
}

/// A project that switches to another Node.js gives every approved build
/// an optional `node` peer in `packageExtensions`, so each project builds the
/// package with its own Node.js. `PATH` holds no `node`, so a build with no
/// `node` peer fails.
#[cfg(unix)]
#[test]
fn adding_a_runtime_to_a_project_gives_approved_builds_a_node_peer() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let versions = ["24.0.0-rc.3", "24.0.0-rc.4"];
    let _mocks = mock_node_releases(&mut server, &versions, None);
    let (workspace, empty_path) =
        install_gyp_dep_workspace(&root, &server.url(), None, Some(versions[1]));

    command(&workspace.join("app-a"))
        .with_env("PATH", &empty_path)
        .with_args(["add", "--save-dev", &format!("node@runtime:{}", versions[0])])
        .assert()
        .success();

    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    assert!(workspace_yaml.contains("packageExtensions:"), "{workspace_yaml}");
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    for version in versions {
        assert!(lockfile.contains(&format!(r#""version": "tool:{version}""#)), "{lockfile}");
    }
    assert_ne!(
        dep_built_with(&workspace, "app-a", versions[0]),
        dep_built_with(&workspace, "app-b", versions[1]),
    );
}

/// A project that pins no Node.js builds the package with the one the
/// workspace root pins.
#[cfg(unix)]
#[test]
fn a_project_without_a_runtime_builds_an_approved_build_with_the_root_runtime() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let versions = ["24.0.0-rc.3", "24.0.0-rc.4"];
    let _mocks = mock_node_releases(&mut server, &versions, None);
    let (workspace, empty_path) =
        install_gyp_dep_workspace(&root, &server.url(), Some(versions[1]), None);
    let workspace_yaml = || fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    assert!(!workspace_yaml().contains("packageExtensions:"), "{}", workspace_yaml());

    command(&workspace.join("app-a"))
        .with_env("PATH", &empty_path)
        .with_args(["add", "--save-dev", &format!("node@{}", versions[0])])
        .assert()
        .success();

    assert!(workspace_yaml().contains("packageExtensions:"), "{}", workspace_yaml());
    assert_ne!(
        dep_built_with(&workspace, "app-a", versions[0]),
        dep_built_with(&workspace, "app-b", versions[1]),
    );
}

/// `pnpm approve-builds` writes the peer, and the install it asks for builds
/// each project's copy with that project's Node.js.
#[cfg(unix)]
#[test]
fn approving_a_build_gives_it_a_node_peer() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let versions = ["24.0.0-rc.3", "24.0.0-rc.4"];
    let _mocks = mock_node_releases(&mut server, &versions, None);
    let (workspace, empty_path) =
        install_gyp_dep_workspace(&root, &server.url(), Some(versions[0]), Some(versions[1]));

    let output = command(&workspace)
        .with_env("PATH", &empty_path)
        .with_args(["approve-builds", "dep@file:dep"])
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&output.get_output().stdout).into_owned();
    assert!(stdout.contains(r#"Run "pnpm install" to apply the change."#), "{stdout}");
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    assert!(workspace_yaml.contains("packageExtensions:"), "{workspace_yaml}");

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_arg("install")
        .assert()
        .success();

    assert_ne!(
        dep_built_with(&workspace, "app-a", versions[0]),
        dep_built_with(&workspace, "app-b", versions[1]),
    );
}

#[cfg(unix)]
#[test]
fn projects_with_different_runtimes_build_their_own_copy_of_a_package() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let versions = ["24.0.0-rc.3", "24.0.0-rc.4"];
    let _mocks = mock_node_releases(&mut server, &versions, None);
    let workspace = prepare_workspace(
        &root,
        format!(
            "packages:\n  - app-*\nnodeDownloadMirrors:\n  rc: '{}/'\nallowBuilds:\n  'dep@file:dep': true\n",
            server.url(),
        )
        .as_str(),
    );
    fs::create_dir_all(workspace.join("dep")).unwrap();
    fs::write(
        workspace.join("dep/package.json"),
        json!({
            "name": "dep",
            "version": "1.0.0",
            "peerDependencies": { "node": "*" },
            "scripts": { "install": format!("node {PRINT_FIXTURE_VERSION} > built-with") },
        })
        .to_string(),
    )
    .unwrap();
    fs::write(workspace.join("package.json"), json!({ "name": "root" }).to_string()).unwrap();
    let apps = versions.map(|version| {
        let app = workspace.join(format!("app-{version}"));
        fs::create_dir(&app).unwrap();
        fs::write(
            app.join("package.json"),
            json!({
                "name": format!("app-{version}"),
                "dependencies": { "dep": "file:../dep" },
                "devDependencies": { "node": format!("runtime:{version}") },
            })
            .to_string(),
        )
        .unwrap();
        app
    });
    let empty_path = root.path().join("empty-path");
    fs::create_dir(&empty_path).unwrap();
    std::os::unix::fs::symlink("/bin/sh", empty_path.join("sh")).unwrap();

    command(&workspace)
        .with_env("PATH", &empty_path)
        .with_arg("install")
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap();
    for version in versions {
        assert!(lockfile.contains(&format!(r#""version": "tool:{version}""#)), "{lockfile}");
    }
    let [first, second] = std::array::from_fn(|index| {
        let dep = fs::canonicalize(apps[index].join("node_modules/dep")).unwrap();
        let built_with = fs::read_to_string(dep.join("built-with")).unwrap();
        assert_eq!(built_with.trim(), versions[index]);
        dep
    });
    assert_ne!(first, second);
}
