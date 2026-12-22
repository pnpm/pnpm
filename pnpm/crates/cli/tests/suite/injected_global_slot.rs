//! The global virtual store slot of an injected workspace project whose
//! build script does not run.
//!
//! Regression tests for issue
//! [#19194](https://github.com/pnpm/pnpm/issues/19194): every install
//! replaced the slot directory, which other projects read through the same
//! path.

use crate::_utils::pnpm_in;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

const BUILD_OUTPUT: &str = "//built";

/// A workspace whose `app` injects `shared`, with scripts ignored. The build
/// script of `shared` appends [`BUILD_OUTPUT`] to its `index.js`.
fn write_workspace(workspace: &Path) {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "storeDir: ../pacquet-store\ncacheDir: ../pacquet-cache\nvirtualStoreType: global\n\
         packages:\n  - 'shared'\n  - 'app'\nsharedWorkspaceLockfile: false\n\
         ignoreScripts: true\ndangerouslyAllowAllBuilds: true\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::create_dir_all(workspace.join("shared")).expect("mkdir shared");
    fs::write(
        workspace.join("shared/package.json"),
        serde_json::json!({
            "name": "shared",
            "version": "1.0.0",
            "scripts": { "postinstall": "node build.cjs" },
        })
        .to_string(),
    )
    .expect("write shared package.json");
    fs::write(
        workspace.join("shared/build.cjs"),
        format!("require('fs').appendFileSync(__dirname + '/index.js', '{BUILD_OUTPUT}')\n"),
    )
    .expect("write build.cjs");
    fs::write(workspace.join("shared/index.js"), "module.exports = 1").expect("write index.js");
    fs::create_dir_all(workspace.join("app")).expect("mkdir app");
    fs::write(
        workspace.join("app/package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "shared": "workspace:*" },
            "dependenciesMeta": { "shared": { "injected": true } },
        })
        .to_string(),
    )
    .expect("write app package.json");
}

fn injected_slot(workspace: &Path) -> PathBuf {
    fs::canonicalize(workspace.join("app/node_modules/shared")).expect("resolve the injected copy")
}

/// A value that differs between a directory and its replacement at the same
/// path.
#[cfg(unix)]
fn directory_identity(directory: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(directory).expect("stat the directory").ino()
}

/// A value that differs between a directory and its replacement at the same
/// path.
#[cfg(windows)]
fn directory_identity(directory: &Path) -> std::time::SystemTime {
    fs::metadata(directory)
        .expect("stat the directory")
        .created()
        .expect("read the creation time")
}

#[test]
fn an_unchanged_project_with_an_ignored_build_script_keeps_its_slot() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace);

    let install_and_identify_slot = || {
        pnpm_in(&workspace)
            .with_arg("install")
            .assert()
            .success();
        let slot = injected_slot(&workspace);
        (directory_identity(&slot), slot)
    };
    let first = install_and_identify_slot();
    let second = install_and_identify_slot();
    assert_eq!(first, second, "the second install should reuse the slot directory");
    let store = fs::canonicalize(root.path().join("pacquet-store")).expect("resolve the store");
    assert!(first.1.starts_with(store), "{:?} should be in the global virtual store", first.1);

    drop((mock_instance, root));
}

#[test]
fn a_later_rebuild_does_not_write_to_the_workspace_project() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace(&workspace);
    let source = workspace.join("shared/index.js");
    let pristine = fs::read_to_string(&source).expect("read the source");

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(injected_slot(&workspace).join("index.js")).expect("read the copy"),
        pristine,
    );

    // Run from `app`, so only the injected copy is built and not `shared` itself.
    pnpm_in(&workspace.join("app"))
        .with_args(["rebuild", "--config.ignoreScripts=false"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(injected_slot(&workspace).join("index.js")).expect("read the copy"),
        format!("{pristine}{BUILD_OUTPUT}"),
    );
    assert_eq!(fs::read_to_string(&source).expect("read the source"), pristine);

    drop((mock_instance, root));
}
