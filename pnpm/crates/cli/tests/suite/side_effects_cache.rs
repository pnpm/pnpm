use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

/// Regression for <https://github.com/pnpm/pnpm/issues/12042#issuecomment-4682732058>:
/// a package approved via `allowBuilds` whose lifecycle script produces
/// files not in its tarball (e.g. `bun`'s postinstall downloading a
/// binary) loses that output on a warm frozen reinstall.
///
/// `sideEffectsCache` is on by default, so the first build seeds the
/// cache. On the second frozen install the `is_built` gate skips the
/// rebuild, the cached build output must still be materialized into the
/// freshly linked slot, mirroring pnpm's `getFlatMap` applying the
/// side-effects diff at import time. Without that, the slot is left with
/// only the pristine tarball files and the package is broken at runtime.
#[test]
fn side_effects_materialized_on_warm_frozen_reinstall() {
    assert_side_effects_materialized(false);
}

#[test]
fn side_effects_materialized_on_warm_frozen_reinstall_with_hoisted_linker() {
    assert_side_effects_materialized(true);
}

fn assert_side_effects_materialized(hoisted: bool) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // `allowBuilds` in `pnpm-workspace.yaml`, exactly like the report.
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str("allowBuilds:\n  '@pnpm.e2e/pre-and-postinstall-scripts-example': true\n");
    if hoisted {
        yaml.push_str("nodeLinker: hoisted\n");
    }
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/pre-and-postinstall-scripts-example": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    // `generated-by-postinstall.js` is written by the package's
    // postinstall and is not part of its tarball, so it only exists if
    // the build ran or its cached output was materialized.
    let postinstall_artifact = if hoisted {
        workspace.join(
            "node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js",
        )
    } else {
        workspace.join(
            "node_modules/.pnpm/@pnpm.e2e+pre-and-postinstall-scripts-example@1.0.0\
             /node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js",
        )
    };

    eprintln!("First install (non-frozen, writes lockfile + populates store)...");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    eprintln!("Wiping node_modules before the first frozen install...");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    eprintln!("Frozen install (builds, writes the side-effects cache)...");
    run_frozen_install(&workspace);
    assert!(postinstall_artifact.exists(), "postinstall must run on the first frozen install");

    eprintln!("Wiping node_modules (keep store + lockfile, like a fresh CI checkout)...");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    eprintln!("Frozen reinstall (warm store, hits the is_built gate)...");
    run_frozen_install(&workspace);
    assert!(
        postinstall_artifact.exists(),
        "the cached postinstall output must be materialized after a warm frozen reinstall",
    );

    drop((root, mock_instance));
}

/// The symlinks a build creates are restored as symlinks from the
/// side-effects cache, not as copies of their targets.
///
/// Regression for <https://github.com/pnpm/pnpm/issues/12859>.
#[cfg(unix)]
#[test]
fn symlinks_created_by_a_build_are_restored_from_the_side_effects_cache() {
    assert_symlinks_restored(false);
}

#[cfg(unix)]
#[test]
fn symlinks_created_by_a_build_are_restored_from_the_side_effects_cache_with_hoisted_linker() {
    assert_symlinks_restored(true);
}

#[cfg(unix)]
fn assert_symlinks_restored(hoisted: bool) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str("allowBuilds:\n  '@pnpm.e2e/postinstall-creates-symlinks': true\n");
    if hoisted {
        yaml.push_str("nodeLinker: hoisted\n");
    }
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/postinstall-creates-symlinks": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let pkg_dir = workspace.join("node_modules/@pnpm.e2e/postinstall-creates-symlinks");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    run_frozen_install(&workspace);
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    // The fixture's postinstall fails when this is set, so the install only
    // succeeds if the build comes from the side-effects cache.
    let output = frozen_install_command(&workspace)
        .with_env("PNPM_E2E_FAIL_POSTINSTALL", "1")
        .output()
        .expect("run the install");
    assert!(output.status.success(), "the build must come from the cache: {output:?}");

    for (link, target) in
        [("bin/tool-alias", "tool"), ("lib-link", "lib"), ("replaced.js", "lib/index.js")]
    {
        assert_eq!(
            fs::read_link(pkg_dir.join(link)).ok(),
            Some(Path::new(target).to_path_buf()),
            "{link} must be restored as a symlink to {target}",
        );
    }
    assert_eq!(
        fs::read_to_string(pkg_dir.join("lib-link/index.js")).expect("read through the link"),
        "module.exports = true\n",
    );

    // `store status` looks for packages in the virtual store only.
    if !hoisted {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .without_ambient_pnpm_config()
            .with_current_dir(&workspace)
            .with_args(["store", "status"])
            .output()
            .expect("run pnpm store status");
        assert!(output.status.success(), "the restored package is unmodified: {output:?}");
    }

    drop((root, mock_instance));
}

/// A build whose whole effect lands outside the package directory, such as
/// a git-hook installer, leaves the side-effects cache nothing to restore.
/// Such a row must not count as a cache hit: skipping the scripts would
/// put nothing in their place, so the effect would never happen.
///
/// Regression for <https://github.com/pnpm/pnpm/issues/14717>.
#[test]
fn a_build_with_nothing_to_restore_runs_on_every_install() {
    assert_build_runs_on_every_install("1.0.0");
}

/// The 1.1.0 fixture ships an executable file. Off Unix the rehash cannot
/// record that bit, which must not count as build output.
///
/// Regression for <https://github.com/pnpm/pnpm/issues/15667>.
#[test]
fn a_build_with_nothing_to_restore_runs_on_every_install_when_the_package_ships_an_executable() {
    assert_build_runs_on_every_install("1.1.0");
}

fn assert_build_runs_on_every_install(version: &str) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str("allowBuilds:\n  '@pnpm.e2e/postinstall-writes-outside-package': true\n");
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/postinstall-writes-outside-package": version },
        })
        .to_string(),
    )
    .expect("write package.json");

    // The package's postinstall appends one byte here, so the file's length
    // is the number of installs that actually ran it. It lives outside the
    // workspace, which is the whole point: nothing the script does is
    // inside the package, so the recorded diff is empty.
    let log = root.path().join("outside-log");
    fs::write(&log, "").expect("create the log");
    let runs = || fs::read_to_string(&log).expect("read the log").len();

    pacquet
        .with_arg("install")
        .with_env("PNPM_E2E_OUTSIDE_LOG", log.to_string_lossy().as_ref())
        .assert()
        .success();
    assert_eq!(runs(), 1, "the first install runs the postinstall");

    for install in 2..=3 {
        fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
        let output = frozen_install_command(&workspace)
            .with_env("PNPM_E2E_OUTSIDE_LOG", log.to_string_lossy().as_ref())
            .output()
            .expect("run the install");
        assert!(output.status.success(), "install must succeed: {output:?}");
        assert_eq!(
            runs(),
            install,
            "install {install} must run the postinstall again, since the cache has nothing to \
             restore in its place:\n{}",
            String::from_utf8_lossy(&output.stdout),
        );
    }

    drop((root, mock_instance));
}

/// A fresh `pnpm install --frozen-lockfile` against an existing
/// workspace. The registry config lives in the workspace's `.npmrc` /
/// `pnpm-workspace.yaml` and the mock registry is a process-global
/// singleton kept alive by the caller, so this only needs its own
/// command, no extra `CommandTempCwd` / registry.
fn run_frozen_install(workspace: &Path) {
    frozen_install_command(workspace).assert().success();
}

fn frozen_install_command(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .without_ambient_pnpm_config()
        .with_current_dir(workspace)
        .with_args(["install", "--frozen-lockfile"])
}

/// A workspace whose only dependency is approved to build under the global
/// virtual store.
///
/// `@pnpm/postinstall-modifies-source` appends to a file that *is* in its
/// tarball, so a slot reverted to its pristine files is visible in the file's
/// contents. A package whose build only adds files would look correct, because
/// `slot_carries_overlay` tests only that each overlay path exists.
fn write_gvs_build_workspace(workspace: &Path) {
    crate::_utils::enable_gvs_in_workspace_yaml(
        workspace,
        "allowBuilds:\n  '@pnpm/postinstall-modifies-source': true\n",
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm/postinstall-modifies-source": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
}

const BUILT_PACKAGE_DIR: &str = "node_modules/@pnpm/postinstall-modifies-source";

/// A forced re-import must not revert a built package to its pristine
/// files and then skip the rebuild.
///
/// Under the global virtual store a forced import heals the shared slot
/// in place from the pristine base file map, because the side-effects
/// overlay is applied later by the build phase. The build phase then has
/// to be told the slot needs rebuilding, which is what
/// `.pnpm-needs-build` is for, per `slot_carries_overlay`. Without the
/// marker the cache hit reports the build as already on disk and the
/// package keeps whatever the re-import left.
#[test]
fn a_forced_install_does_not_revert_a_built_package_under_the_global_virtual_store() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_gvs_build_workspace(&workspace);

    let built_file = workspace.join(BUILT_PACKAGE_DIR).join("empty-file.txt");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(&built_file).expect("read the built file"),
        "hello",
        "the postinstall must run on the first install",
    );

    crate::_utils::pnpm_in(&workspace)
        .with_args(["install", "--force"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(&built_file).expect("read the built file after the forced install"),
        "hello",
        "the forced install must not leave the package reverted to its pristine files",
    );

    drop((root, mock_instance));
}

/// The marker a forced re-import writes must not outlive the install that
/// wrote it, or every later install would read it as an interrupted build:
/// re-importing the slot to its pristine files each time and keeping it out
/// of the warm skip set, repaired only for as long as the cache row lives.
///
/// Nothing clears it explicitly on this path, `build_one_snapshot` removes it
/// only from `build_candidate`, which the cache hit returns before reaching.
/// What settles it is that a cache overlay is the whole post-build file set,
/// imported with `force`, so materializing it replaces the directory's
/// contents and takes the marker with them. The third install is here to hold
/// that: it is a plain warm install, and it would re-import the slot if the
/// marker had survived.
#[test]
fn a_forced_install_leaves_no_build_marker_behind_under_the_global_virtual_store() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_gvs_build_workspace(&workspace);

    let package_dir = workspace.join(BUILT_PACKAGE_DIR);
    let marker = package_dir.join(".pnpm-needs-build");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert!(!marker.exists(), "a completed build must not leave the marker behind");

    crate::_utils::pnpm_in(&workspace)
        .with_args(["install", "--force"])
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(package_dir.join("empty-file.txt"))
            .expect("read the built file after the forced install"),
        "hello",
        "the forced install must restore the build",
    );
    assert!(!marker.exists(), "the restored build must not leave the forced import's marker");

    crate::_utils::pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(package_dir.join("empty-file.txt"))
            .expect("read the built file after the following install"),
        "hello",
        "the install after a forced one must leave the build in place",
    );
    assert!(!marker.exists(), "no later install may reintroduce the marker");

    drop((root, mock_instance));
}
