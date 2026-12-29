//! What an install downloads for a version that `minimumReleaseAge` refuses.

use super::{
    append_workspace_yaml_key,
    set_minimum_release_age,
};
use crate::_utils::index_file_contents;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    diagnostics::assert_diagnostic_contains,
    fixtures::minimal_tarball,
};
use std::{
    fs,
    thread,
    time::{
        Duration,
        SystemTime,
        UNIX_EPOCH,
    },
};

/// 2022-05-15, between the publish times of the two fixture packages.
const CUTOFF_EPOCH_SECS: u64 = 1_652_572_800;

/// Resolution stays open this long after the immature version is picked, which
/// is ample time for a background download of it to reach the registry.
const SLOW_PACKUMENT_DELAY: Duration = Duration::from_millis(500);

/// <https://github.com/pnpm/pnpm/issues/19448>
#[test]
fn a_refused_version_is_neither_downloaded_nor_stored() {
    assert_refused_version_stays_off_disk(true);
}

#[test]
fn a_store_only_install_neither_downloads_nor_stores_a_refused_version() {
    assert_refused_version_stays_off_disk(false);
}

fn assert_refused_version_stays_off_disk(enable_modules_dir: bool) {
    let mut server = mockito::Server::new();
    let registry = server.url();
    let packument = |name: &str, published_at: &str, tarball: &[u8]| {
        serde_json::json!({
            "name": name,
            "dist-tags": { "latest": "1.0.0" },
            "time": { "1.0.0": published_at },
            "versions": {
                "1.0.0": {
                    "name": name,
                    "version": "1.0.0",
                    "dist": {
                        "tarball": format!("{registry}/{name}-1.0.0.tgz"),
                        "integrity": ssri::Integrity::from(tarball).to_string(),
                    },
                },
            },
        })
        .to_string()
    };
    let immature_tarball = minimal_tarball("immature", "1.0.0");
    let mature_tarball = minimal_tarball("mature", "1.0.0");
    let immature_packument = packument("immature", "2022-06-01T00:00:00Z", &immature_tarball);
    let mature_packument = packument("mature", "2022-04-01T00:00:00Z", &mature_tarball);
    let _immature_packument_mock = server
        .mock("GET", "/immature")
        .with_body(immature_packument)
        .create();
    let _mature_packument_mock = server
        .mock("GET", "/mature")
        .with_chunked_body(move |writer| {
            thread::sleep(SLOW_PACKUMENT_DELAY);
            writer.write_all(mature_packument.as_bytes())
        })
        .create();
    let immature_tarball_mock = server
        .mock("GET", "/immature-1.0.0.tgz")
        .with_body(immature_tarball)
        .expect(0)
        .create();
    let _mature_tarball_mock = server
        .mock("GET", "/mature-1.0.0.tgz")
        .with_body(mature_tarball)
        .create();

    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join(".npmrc"), format!("registry={registry}/\n")).expect("write registry");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "immature": "1.0.0", "mature": "1.0.0" } })
            .to_string(),
    )
    .expect("write manifest");
    fs::write(workspace.join("pnpm-workspace.yaml"), "storeDir: ../store\ncacheDir: ../cache\n")
        .expect("write workspace settings");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_secs();
    set_minimum_release_age(&workspace, (now - CUTOFF_EPOCH_SECS) / 60);
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", true);
    append_workspace_yaml_key(&workspace, "enableModulesDir", enable_modules_dir);

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("{stderr}");
    assert!(!output.status.success());
    assert_diagnostic_contains(&stderr, "ERR_PNPM_NO_MATURE_MATCHING_VERSION");
    immature_tarball_mock.assert();
    let index = index_file_contents(&root.path().join("store"));
    let stored: Vec<&String> = index.keys().collect();
    dbg!(&stored);
    assert!(
        !stored
            .iter()
            .any(|key| key.ends_with("immature@1.0.0")),
    );

    drop(root);
}
