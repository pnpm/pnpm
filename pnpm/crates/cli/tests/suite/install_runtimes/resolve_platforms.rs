use super::{
    command,
    host_node_archive,
    node_archive_name,
    prepare_workspace,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_graph_hasher::host_platform;
use serde_json::{
    Value,
    json,
};
use sha2::{
    Digest,
    Sha256,
};
use std::fs;

const VERSION: &str = "24.0.0-rc.4";

/// A platform the host is not, with its `supportedArchitectures` name.
fn foreign_platform() -> (&'static str, &'static str, &'static str) {
    if host_platform() == "darwin" {
        ("linux", "x64", "linux-x64")
    } else {
        ("darwin", "arm64", "darwin-arm64")
    }
}

/// The Node.js release with archives for the host and for
/// [`foreign_platform`]. Only the host archive is served.
fn mock_release(server: &mut mockito::Server) -> Vec<mockito::Mock> {
    let (archive_name, archive) = host_node_archive(VERSION);
    let (os, cpu, _) = foreign_platform();
    let shasums = format!(
        "{:x}  {archive_name}\n{:x}  {}\n",
        Sha256::digest(&archive),
        Sha256::digest(b"foreign"),
        node_archive_name(VERSION, os, cpu),
    );
    vec![
        server
            .mock("GET", "/index.json")
            .with_body(format!(r#"[{{"version":"v{VERSION}","lts":false}}]"#))
            .create(),
        server
            .mock("GET", format!("/v{VERSION}/SHASUMS256.txt").as_str())
            .with_body(shasums)
            .create(),
        server
            .mock("GET", format!("/v{VERSION}/{archive_name}").as_str())
            .with_body(archive)
            .create(),
    ]
}

fn locked_node_platforms(workspace: &std::path::Path) -> Vec<String> {
    let lockfile: Value =
        serde_saphyr::from_str(&fs::read_to_string(workspace.join("pnpm-lock.yaml")).unwrap())
            .unwrap();
    let mut platforms: Vec<String> =
        lockfile["packages"][format!("node@runtime:{VERSION}")]["resolution"]["variants"]
            .as_array()
            .expect("node variants")
            .iter()
            .flat_map(|variant| variant["targets"].as_array().unwrap())
            .map(|target| {
                format!("{}-{}", target["os"].as_str().unwrap(), target["cpu"].as_str().unwrap())
            })
            .collect();
    platforms.sort();
    platforms
}

#[test]
fn the_lockfile_records_the_runtime_downloads_of_the_resolve_platforms() {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let _mocks = mock_release(&mut server);
    let mirrors = format!("nodeDownloadMirrors:\n  rc: '{}/'\n", server.url());
    let workspace = prepare_workspace(
        &root,
        &format!("{mirrors}supportedArchitectures:\n  resolve: [current]\n"),
    );
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": format!("runtime:{VERSION}") } }).to_string(),
    )
    .unwrap();
    let settings = workspace.join("pnpm-workspace.yaml");
    let (foreign_os, foreign_cpu, foreign_name) = foreign_platform();
    let foreign = format!("{foreign_os}-{foreign_cpu}");

    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let host_only = locked_node_platforms(&workspace);
    assert!(!host_only.contains(&foreign), "{host_only:?}");

    fs::write(
        &settings,
        fs::read_to_string(&settings)
            .unwrap()
            .replace("[current]", &format!("[current, {foreign_name}]")),
    )
    .unwrap();
    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let widened = locked_node_platforms(&workspace);
    assert!(widened.contains(&foreign), "{widened:?}");
    assert_eq!(widened.len(), host_only.len() + 1, "{widened:?}");
}
