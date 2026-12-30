//! Dependency-type pseudo-selectors (`:prod`, `:optional`, `:peer`)
//! and `*` wildcard patterns in `overrides`.

use crate::_utils::{
    pnpm_in,
    read_lockfile,
    write_manifest_value,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PkgName,
    PkgNameVerPeer,
};
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};

const PARENT: &str = "@pnpm.e2e/abc-optional-peers-meta-only";
const PEER: &str = "@pnpm.e2e/peer-c";

fn extend_workspace_yaml(workspace: &Path, block: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).unwrap_or_default();
    if !yaml.is_empty() && !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str(block);
    fs::write(&path, yaml).expect("update pnpm-workspace.yaml");
}

#[test]
fn an_override_of_a_metadata_only_peer_is_independent_of_store_contents() {
    assert_meta_only_peer_override_ignores_store(&format!("{PARENT}@1>{PEER}"));
}

#[test]
fn a_convergence_override_of_a_metadata_only_peer_is_independent_of_store_contents() {
    assert_meta_only_peer_override_ignores_store(&format!("{PEER}@"));
}

fn assert_meta_only_peer_override_ignores_store(selector: &str) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    write_manifest_value(
        &workspace,
        &serde_json::json!({
            "dependencies": {
                PARENT: "1.0.0",
                "@pnpm.e2e/peer-a": "1.0.0",
                PEER: "1.0.0",
            },
        }),
    );
    extend_workspace_yaml(
        &workspace,
        &format!("minimumReleaseAge: 0\noverrides:\n  '{selector}': 2.0.0\n"),
    );
    pnpm_in(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    pnpm_in(&workspace)
        .with_args(["store", "add", &format!("{PARENT}@1.0.0"), "--store-dir", ".warm"])
        .assert()
        .success();

    let path = workspace.join(Lockfile::FILE_NAME);
    let seed = fs::read(&path).unwrap();
    for store in [".cold", ".warm"] {
        let flags = [
            "install",
            "--offline",
            "--lockfile-only",
            "--no-prefer-frozen-lockfile",
            "--store-dir",
            store,
        ];
        fs::write(&path, &seed).unwrap();
        let output = pnpm_in(&workspace)
            .with_args(flags)
            .with_arg("--strict-peer-dependencies")
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&output.get_output().stderr);
        assert!(stderr.contains("ERR_PNPM_PEER_DEP_ISSUES") && stderr.contains(PEER), "{stderr}");

        pnpm_in(&workspace)
            .with_args(flags)
            .assert()
            .success();
        let locked = read_lockfile(&path);
        let key: PackageKey = format!("{PARENT}@1.0.0").parse().unwrap();
        let package = &locked.packages.as_ref().unwrap()[&key];
        assert_eq!(package.peer_dependencies.as_ref().unwrap()[PEER], "2.0.0");
        assert!(package.peer_dependencies_meta.as_ref().unwrap()[PEER].optional);
    }
    drop((root, npmrc_info));
}

#[test]
fn peer_pseudo_selector_and_package_extensions_replace_peer_with_direct_dependency() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/wants-peer-c-1": "1.0.0",
                "@pnpm.e2e/peer-c": "2.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    extend_workspace_yaml(
        &workspace,
        "\
strictPeerDependencies: true
packageExtensions:
  \"@pnpm.e2e/wants-peer-c-1\":
    dependencies:
      \"@pnpm.e2e/peer-c\": \"1.0.0\"
overrides:
  \"@pnpm.e2e/wants-peer-c-1>@pnpm.e2e/peer-c:peer\": \"-\"
",
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let root_deps = lockfile.importers["."].dependencies.as_ref().expect("root dependencies");
    let wants_peer_c: PkgName = "@pnpm.e2e/wants-peer-c-1".parse().unwrap();
    let peer_c: PkgName = "@pnpm.e2e/peer-c".parse().unwrap();
    assert_eq!(
        root_deps[&wants_peer_c].version.to_string(),
        "1.0.0",
        "the peer dependency was removed, so the consumer has no peer suffix",
    );
    assert_eq!(
        root_deps[&peer_c].version.to_string(),
        "2.0.0",
        "the root project's direct dependency on @pnpm.e2e/peer-c@2.0.0 is unaffected",
    );

    let pkg_key: PackageKey = "@pnpm.e2e/wants-peer-c-1@1.0.0".parse().unwrap();
    assert!(
        !lockfile.packages.as_ref().unwrap()[&pkg_key].peer_dependencies
            .as_ref()
            .is_some_and(|peers| peers.contains_key("@pnpm.e2e/peer-c")),
        "peerDependencies were removed from @pnpm.e2e/wants-peer-c-1@1.0.0",
    );

    let snapshot_key: PkgNameVerPeer = "@pnpm.e2e/wants-peer-c-1@1.0.0".parse().unwrap();
    let snapshot_deps = lockfile.snapshots.as_ref().unwrap()[&snapshot_key]
        .dependencies
        .as_ref()
        .expect("consumer dependencies");
    assert_eq!(
        snapshot_deps[&peer_c].to_string(),
        "1.0.0",
        "@pnpm.e2e/wants-peer-c-1 resolves its own private @pnpm.e2e/peer-c@1.0.0",
    );

    drop((root, mock_instance));
}

#[test]
fn wildcard_peer_override_widens_peer_dependency_range() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/wants-peer-c-1": "1.0.0",
                "@pnpm.e2e/peer-c": "2.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    extend_workspace_yaml(
        &workspace,
        "\
strictPeerDependencies: true
overrides:
  \"@pnpm.e2e/*>@pnpm.e2e/peer-*:peer\": \"*\"
",
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let root_deps = lockfile.importers["."].dependencies.as_ref().expect("root dependencies");
    let wants_peer_c: PkgName = "@pnpm.e2e/wants-peer-c-1".parse().unwrap();
    assert_eq!(
        root_deps[&wants_peer_c].version.to_string(),
        "1.0.0(@pnpm.e2e/peer-c@2.0.0)",
        "the widened peer dependency resolves to the root's @pnpm.e2e/peer-c@2.0.0",
    );

    drop((root, mock_instance));
}

#[test]
fn optional_pseudo_selector_with_wildcard_removes_optional_and_duplicate_regular_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/pkg-with-good-optional": "1.0.0",
                "is-positive": "1.0.0",
                "is-negative": "1.0.0",
            },
            "optionalDependencies": {
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    extend_workspace_yaml(
        &workspace,
        "\
overrides:
  \"is-*:optional\": \"-\"
",
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let text = fs::read_to_string(workspace.join(Lockfile::FILE_NAME)).expect("read lockfile");
    assert!(
        !text.contains("is-positive@"),
        "optional is-positive (and its duplicate in dependencies) must be removed:\n{text}",
    );
    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let root_deps = lockfile.importers["."].dependencies.as_ref().expect("root dependencies");
    assert!(
        root_deps.contains_key(&"is-negative".parse().unwrap()),
        "non-optional is-negative must remain in dependencies",
    );

    drop((root, mock_instance));
}

#[test]
fn prod_pseudo_selector_overrides_only_production_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "^100.0.0",
            },
            "devDependencies": {
                "is-positive": "^3.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    extend_workspace_yaml(
        &workspace,
        "\
overrides:
  \"@pnpm.e2e/dep-of-pkg-with-1-dep:prod\": \"100.0.0\"
  \"is-positive:prod\": \"3.0.0\"
",
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let importer = &lockfile.importers["."];
    let prod_dep: PkgName = "@pnpm.e2e/dep-of-pkg-with-1-dep".parse().unwrap();
    let dev_dep: PkgName = "is-positive".parse().unwrap();
    assert_eq!(
        importer.dependencies.as_ref().unwrap()[&prod_dep].version.to_string(),
        "100.0.0",
        "the :prod override pins the production dependency to 100.0.0 instead of 100.1.0",
    );
    assert_eq!(
        importer.dev_dependencies.as_ref().unwrap()[&dev_dep].version.to_string(),
        "3.1.0",
        "the :prod override must not pin a devDependency",
    );

    drop((root, mock_instance));
}

#[test]
fn narrower_version_override_wins_regardless_of_yaml_declaration_order() {
    for overrides_block in [
        "\
overrides:
  \"my-lib@^1.0.0\": \"file:./lib-broad\"
  \"my-lib@1.0.0\": \"file:./lib-exact\"
",
        "\
overrides:
  \"my-lib@1.0.0\": \"file:./lib-exact\"
  \"my-lib@^1.0.0\": \"file:./lib-broad\"
",
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        fs::create_dir_all(workspace.join("lib-broad")).expect("create lib-broad");
        fs::write(
            workspace.join("lib-broad/package.json"),
            serde_json::json!({ "name": "my-lib", "version": "1.0.0" }).to_string(),
        )
        .expect("write lib-broad/package.json");

        fs::create_dir_all(workspace.join("lib-exact")).expect("create lib-exact");
        fs::write(
            workspace.join("lib-exact/package.json"),
            serde_json::json!({ "name": "my-lib", "version": "1.0.1" }).to_string(),
        )
        .expect("write lib-exact/package.json");

        fs::write(
            workspace.join("package.json"),
            serde_json::json!({
                "name": "repro",
                "version": "1.0.0",
                "dependencies": { "my-lib": "1.0.0" },
            })
            .to_string(),
        )
        .expect("write package.json");

        extend_workspace_yaml(&workspace, overrides_block);

        pacquet
            .with_args(["install"])
            .assert()
            .success();

        let installed_manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(workspace.join("node_modules/my-lib/package.json"))
                .expect("read installed my-lib/package.json"),
        )
        .expect("parse installed my-lib/package.json");
        assert_eq!(
            installed_manifest["version"], "1.0.1",
            "exact override my-lib@1.0.0 must beat my-lib@^1.0.0 for:\n{overrides_block}",
        );

        drop(root);
    }
}

const ALIASED_DEP_OVERRIDE: &str = "\
overrides:
  \"@pnpm.e2e/dep-of-pkg-with-1-dep\": \"101.0.0\"
";

fn write_manifest_depending_on_aliased_dep(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/pkg-with-1-aliased-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
}

/// What the lockfile resolves the `dep` alias of
/// `@pnpm.e2e/pkg-with-1-aliased-dep` to.
fn locked_aliased_dep(workspace: &Path) -> String {
    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let snapshot_key: PkgNameVerPeer = "@pnpm.e2e/pkg-with-1-aliased-dep@100.0.0".parse().unwrap();
    let alias: PkgName = "dep".parse().unwrap();
    lockfile.snapshots.as_ref().unwrap()[&snapshot_key].dependencies
        .as_ref()
        .expect("consumer dependencies")[&alias]
        .to_string()
}

#[test]
fn override_replaces_a_package_a_dependency_installs_under_an_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest_depending_on_aliased_dep(&workspace);
    extend_workspace_yaml(&workspace, ALIASED_DEP_OVERRIDE);

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(locked_aliased_dep(&workspace), "@pnpm.e2e/dep-of-pkg-with-1-dep@101.0.0");

    drop((root, mock_instance));
}

#[test]
fn override_added_to_an_existing_lockfile_replaces_an_aliased_package() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest_depending_on_aliased_dep(&workspace);

    let install = || {
        std::process::Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .without_ambient_pnpm_config()
            .with_current_dir(&workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();
    };
    install();
    assert_ne!(locked_aliased_dep(&workspace), "@pnpm.e2e/dep-of-pkg-with-1-dep@101.0.0");

    extend_workspace_yaml(&workspace, ALIASED_DEP_OVERRIDE);
    install();

    assert_eq!(locked_aliased_dep(&workspace), "@pnpm.e2e/dep-of-pkg-with-1-dep@101.0.0");

    drop((root, mock_instance));
}

/// A lockfile pnpm 12 wrote with [`ALIASED_DEP_OVERRIDE`] configured, when
/// the override did not reach the aliased dependency.
const LOCKFILE_RESOLVED_BEFORE_ALIAS_MATCHING: &str = "\
lockfileVersion: '9.0'

settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false

overrides:
  '@pnpm.e2e/dep-of-pkg-with-1-dep': 101.0.0

importers:

  .:
    dependencies:
      '@pnpm.e2e/pkg-with-1-aliased-dep':
        specifier: 100.0.0
        version: 100.0.0

packages:

  '@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0':
    resolution: {integrity: sha512-Sm2Nn4It8TF1O4+ZbNHWWDcLYeB6zVwYL1pM2OaVuVipMOfk9AkzPuCXolBCDWYsVnMPbMiSIVxUs5YBGWqoPQ==}

  '@pnpm.e2e/pkg-with-1-aliased-dep@100.0.0':
    resolution: {integrity: sha512-ETE/kPHqul8VV8ta4IO5STIo6XAUUhTBuSK7Te/Cbs1mhGNcnJnsumcY1uQFc7L6HyAWcKy8zZVdpO+h9fmgcg==}

snapshots:

  '@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0': {}

  '@pnpm.e2e/pkg-with-1-aliased-dep@100.0.0':
    dependencies:
      dep: '@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0'
";

#[test]
fn install_applies_an_unchanged_override_to_an_aliased_package_locked_by_pnpm_12() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_manifest_depending_on_aliased_dep(&workspace);
    extend_workspace_yaml(&workspace, ALIASED_DEP_OVERRIDE);
    fs::write(workspace.join(Lockfile::FILE_NAME), LOCKFILE_RESOLVED_BEFORE_ALIAS_MATCHING)
        .expect("write pnpm-lock.yaml");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(locked_aliased_dep(&workspace), "@pnpm.e2e/dep-of-pkg-with-1-dep@101.0.0");

    drop((root, mock_instance));
}

#[test]
fn wildcard_target_with_catalog_value_overrides_each_match_with_its_catalog_entry() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": {
                "is-positive": "1.0.0",
                "is-negative": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    extend_workspace_yaml(
        &workspace,
        "\
catalog:
  is-positive: 3.1.0
  is-negative: 2.1.0
  '@pnpm.e2e/foo': 100.0.0
overrides:
  \"is-*\": \"catalog:\"
",
    );

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join(Lockfile::FILE_NAME));
    let root_deps = lockfile.importers["."].dependencies.as_ref().expect("root dependencies");
    let version_of =
        |name: &str| root_deps[&name.parse::<PkgName>().unwrap()].version.to_string();
    assert_eq!(version_of("is-positive"), "3.1.0");
    assert_eq!(version_of("is-negative"), "2.1.0");
    let overrides: Vec<(&str, &str)> = lockfile.overrides
        .iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    dbg!(&overrides);
    assert_eq!(overrides, [("is-negative", "2.1.0"), ("is-positive", "3.1.0")]);

    pnpm_in(&workspace)
        .with_args(["install", "--lockfile-only", "--frozen-lockfile"])
        .assert()
        .success();

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    fs::write(&yaml_path, yaml.replace("is-negative: 2.1.0", "is-negative: 1.0.0"))
        .expect("update pnpm-workspace.yaml");
    let output = pnpm_in(&workspace)
        .with_args(["install", "--lockfile-only", "--frozen-lockfile"])
        .output()
        .expect("run pnpm install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains(r#"The current "overrides" configuration"#),
        "a changed catalog entry must make the lockfile's overrides outdated:\n{stderr}",
    );

    drop((root, mock_instance));
}
