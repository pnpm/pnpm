use super::{
    append_workspace_yaml_key,
    is_absent,
    pnpm_in,
    read_wanted_lockfile,
    write_manifest,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
};
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    process::Command,
};

/// TS: `not installing optional dependencies when optional is false`
/// (`optionalDependencies.ts:391`). The root's own optional is dropped,
/// the regular dependency installs with its regular subdependency, and
/// its transitive optional is dropped too.
#[test]
fn not_installing_optional_dependencies_when_optional_is_false() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": { "@pnpm.e2e/pkg-with-good-optional": "*" },
            "optionalDependencies": { "is-positive": "1.0.0" },
        }),
    );

    pacquet
        .with_args(["install", "--no-optional"])
        .assert()
        .success();

    assert!(!workspace.join("node_modules/is-positive").exists());
    assert!(workspace.join("node_modules/@pnpm.e2e/pkg-with-good-optional/package.json").exists());
    let good_optional_modules = workspace.join(
        "node_modules/.pnpm/@pnpm.e2e+pkg-with-good-optional@1.0.0/node_modules/@pnpm.e2e",
    );
    assert!(
        good_optional_modules.join("dep-of-pkg-with-1-dep/package.json").exists(),
        "the regular subdependency must be installed",
    );
    assert!(
        !workspace
            .join(
                "node_modules/.pnpm/@pnpm.e2e+pkg-with-good-optional@1.0.0/node_modules/is-positive"
            )
            .exists(),
        "the transitive optional must not be linked",
    );

    drop((root, npmrc_info)); // cleanup
}

#[test]
fn optional_setting_excludes_optional_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": { "is-positive": "1.0.0" },
            "optionalDependencies": { "@pnpm.e2e/pkg-with-optional": "1.0.0" },
        }),
    );
    append_workspace_yaml_key(&workspace, "optional", "false");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(workspace.join("node_modules/is-positive/package.json").exists());
    assert!(is_absent(&workspace.join("node_modules/@pnpm.e2e/pkg-with-optional")));

    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--optional"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/@pnpm.e2e/pkg-with-optional/package.json").exists());

    drop((root, npmrc_info));
}

/// TS: `dependency that is both optional and non-optional is installed,
/// when optional dependencies should be skipped`
/// (`optionalDependencies.ts:712`, pnpm/pnpm issue 8066). Registry-mock
/// fixtures stand in for upstream's `@babel/cli` + `del` pair: the package
/// is a direct regular dependency *and* another dependency's optional.
#[test]
fn both_optional_and_non_optional_dependency_is_installed_when_optionals_are_skipped() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
                "@pnpm.e2e/pkg-with-good-optional": "*",
            },
        }),
    );

    pacquet
        .with_args(["install", "--no-optional"])
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/.pnpm/is-positive@1.0.0").exists(),
        "a package that is also a regular dependency must be materialized",
    );
    assert!(workspace.join("node_modules/is-positive/package.json").exists());

    drop((root, npmrc_info)); // cleanup
}

/// A peer the project declares is one of its own dependencies once
/// `autoInstallPeers` installs it, even when another dependency has it only
/// as an optional peer.
#[test]
fn auto_installed_peer_is_installed_when_optionals_are_skipped() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": { "@pnpm.e2e/optional-peer-c-host": "1.0.0" },
            "peerDependencies": { "@pnpm.e2e/peer-c": "^1.0.0" },
        }),
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = read_wanted_lockfile(&workspace);
    let peer_snapshots = lockfile.snapshots
        .as_ref()
        .expect("snapshots")
        .iter()
        .filter(|(key, _)| key.name.to_string() == "@pnpm.e2e/peer-c")
        .map(|(key, snapshot)| (key.to_string(), snapshot.optional))
        .collect::<Vec<_>>();
    assert_eq!(peer_snapshots, [("@pnpm.e2e/peer-c@1.0.1".to_string(), false)]);

    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile", "--no-optional"])
        .assert()
        .success();
    assert!(
        workspace.join("node_modules/@pnpm.e2e/peer-c/package.json").exists(),
        "the auto-installed peer must be installed",
    );

    drop((root, npmrc_info)); // cleanup
}

/// Every command that resolves from scratch removes the optional
/// dependencies an `:optional` override removes (pnpm/pnpm#14729).
#[test]
fn fresh_resolution_removes_optional_dependencies_an_override_removes() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "overrides", "\n  'is-positive:optional': '-'");
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-good-optional": "1.0.0",
                "is-positive": "1.0.0"
            },
            "optionalDependencies": {
                "is-positive": "1.0.0",
                "is-negative": "1.0.0"
            }
        }),
    );

    for args in [
        vec!["install", "--lockfile-only"],
        vec!["install", "--frozen-lockfile"],
        vec!["dedupe"],
        vec!["add", "is-odd@1.0.0", "--lockfile-only"],
    ] {
        Command::cargo_bin("pnpm")
            .unwrap()
            .with_current_dir(&workspace)
            .with_args(&args)
            .assert()
            .success();
        let text = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
        assert!(!text.contains("is-positive@"), "ignored package after {args:?}:\n{text}");
        let lockfile = read_wanted_lockfile(&workspace);
        let importer = &lockfile.importers["."];
        let ignored: PkgName = "is-positive".parse().unwrap();
        assert!(
            importer.dependencies
                .as_ref()
                .is_none_or(|deps| !deps.contains_key(&ignored)),
            "ignored duplicate regular dependency: {importer:?}",
        );
        assert!(
            importer.optional_dependencies
                .as_ref()
                .filter(|deps| !deps.contains_key(&ignored))
                .is_some_and(|deps| deps.contains_key(&"is-negative".parse().unwrap())),
            "retained optional dependencies: {importer:?}",
        );
        assert!(
            is_absent(&workspace.join("node_modules/is-positive")),
            "ignored direct dependency was linked after {args:?}",
        );
        assert!(
            is_absent(&workspace.join(
                "node_modules/@pnpm.e2e/pkg-with-good-optional/node_modules/is-positive"
            )),
            "ignored transitive dependency was linked after {args:?}",
        );
    }
    drop((root, npmrc_info));
}

/// A lockfile that records `ignoredOptionalDependencies` left optional
/// dependencies out. A frozen install fails and names the `overrides`
/// replacement. An install that may resolve adds them back and drops the
/// recorded list.
#[test]
fn a_lockfile_that_records_ignored_optional_dependencies_is_outdated() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({ "dependencies": { "@pnpm.e2e/pkg-with-good-optional": "1.0.0" } }),
    );
    // Resolve without the optional dependency, as the old setting did, then
    // record the list in place of the override that left it out.
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    append_workspace_yaml_key(&workspace, "overrides", "\n  'is-positive:optional': '-'");
    pnpm_in(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    fs::write(&yaml_path, yaml).expect("drop the override");
    let lockfile_path = workspace.join(Lockfile::FILE_NAME);
    let mut lockfile = read_wanted_lockfile(&workspace);
    assert!(!locks_is_positive(&lockfile), "the optional dependency was left out");
    lockfile.overrides = None;
    lockfile.ignored_optional_dependencies = Some(vec!["is-positive".to_string()]);
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save the lockfile with an ignored list");

    let output = pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run pnpm install --frozen-lockfile");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "{stderr}");
    assert!(stderr.contains(r#""<name>:optional": "-""#), "{stderr}");

    pnpm_in(&workspace)
        .with_args(["install", "--no-frozen-lockfile"])
        .assert()
        .success();
    let lockfile = read_wanted_lockfile(&workspace);
    assert_eq!(lockfile.ignored_optional_dependencies, None);
    assert!(locks_is_positive(&lockfile), "the optional dependency is back");
    assert!(
        workspace
            .join(
                "node_modules/.pnpm/@pnpm.e2e+pkg-with-good-optional@1.0.0/node_modules/is-positive"
            )
            .exists(),
        "the optional dependency is installed again",
    );
    drop((root, npmrc_info));
}

fn locks_is_positive(lockfile: &Lockfile) -> bool {
    lockfile.packages
        .as_ref()
        .is_some_and(|packages| {
            packages
                .keys()
                .map(ToString::to_string)
                .any(|key| key.starts_with("is-positive@"))
        })
}

/// A package that is both a required dependency of the root and an optional
/// dependency an override removes from a dependency still installs. The
/// override drops optional declarations, not the package.
#[test]
fn optional_removal_overrides_preserve_required_occurrences() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "overrides", "\n  'is-positive:optional': '-'");
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-good-optional": "1.0.0",
                "is-positive": "1.0.0"
            }
        }),
    );
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile = read_wanted_lockfile(&workspace);
    let name: PkgName = "is-positive".parse().unwrap();
    assert_eq!(
        lockfile.importers["."].dependencies.as_ref().unwrap()[&name].version.to_string(),
        "1.0.0",
    );
    let parent = &lockfile.snapshots.as_ref().unwrap()
        [&"@pnpm.e2e/pkg-with-good-optional@1.0.0".parse().unwrap()];
    assert!(
        parent.optional_dependencies
            .as_ref()
            .is_none_or(|deps| !deps.contains_key(&name)),
        "ignored optional edge: {parent:?}",
    );
    assert!(
        workspace.join("node_modules/is-positive/package.json").exists(),
        "required occurrence must be installed",
    );
    drop((root, npmrc_info));
}

/// Overrides run after `packageExtensions` and the pnpmfile's `readPackage`,
/// so an `:optional` removal also removes the optional dependencies those
/// hooks introduced, not only the ones the package publishes.
#[test]
fn optional_removal_overrides_apply_after_manifest_hooks() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(
        &workspace,
        "overrides",
        "\n  'is-negative:optional': '-'\n  'is-odd:optional': '-'",
    );
    append_workspace_yaml_key(
        &workspace,
        "packageExtensions",
        "\n  '@pnpm.e2e/pkg-with-good-optional':\n    optionalDependencies:\n      is-negative: 1.0.0",
    );
    fs::write(
        workspace.join(".pnpmfile.mjs"),
        r"
export const hooks = {
  readPackage(pkg) {
    if (pkg.name === '@pnpm.e2e/pkg-with-good-optional') {
      return { ...pkg, optionalDependencies: { ...pkg.optionalDependencies, 'is-odd': '1.0.0' } }
    }
    return pkg
  }
}
",
    )
    .unwrap();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "dependencies": { "@pnpm.e2e/pkg-with-good-optional": "1.0.0" }
        }),
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let text = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).unwrap();
    assert!(!text.contains("is-negative@"), "packageExtensions optional was kept:\n{text}");
    assert!(!text.contains("is-odd@"), "readPackage optional was kept:\n{text}");
    assert!(
        text.contains("is-positive@"),
        "an optional dependency no pattern matches must survive:\n{text}",
    );
    drop((root, npmrc_info));
}
