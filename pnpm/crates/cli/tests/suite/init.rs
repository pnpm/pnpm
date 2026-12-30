use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pipe_trait::Pipe;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::get_filenames_in_folder,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::{
    fs,
    path::Path,
};

/// The version the pinning fixture's registry serves as pnpm's `latest`.
/// Far ahead of any real release, so the no-downgrade guard never picks the
/// running version instead and hides what a test is asserting.
const LATEST_PNPM: &str = "99.0.0";

/// A fixture whose registry serves `served_pnpm_version` as pnpm's `latest`.
///
/// A `pnpm init` that pins looks that tag up, so every test that lets it pin
/// has to say what the answer is instead of reaching the real registry.
/// `PNPM_CONFIG_REGISTRY` is what redirects the lookup: the pin resolves
/// through the trusted package-manager registries, which the `.npmrc` the
/// mock writes into the workspace deliberately cannot reach.
fn pinning_fixture(served_pnpm_version: &str) -> CommandTempCwd<AddMockedRegistry> {
    let mut fixture =
        CommandTempCwd::init().add_mocked_registry_with_pnpm_version(served_pnpm_version);
    let registry = fixture.npmrc_info.mock_instance.url();
    fixture.pacquet = fixture.pacquet.with_env("PNPM_CONFIG_REGISTRY", registry);
    fixture.pacquet =
        fixture.pacquet.with_env("PNPM_CONFIG_CACHE_DIR", &fixture.npmrc_info.cache_dir);
    fixture
}

#[test]
fn should_create_package_json() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest_path = workspace.join("package.json");
    dbg!(&manifest_path);

    eprintln!("Content of package.json");
    let package_json_content = fs::read_to_string(&manifest_path).expect("read from package.json");
    // The pinned version is whatever the registry's `latest` tag points at,
    // so the snapshot records the shape of the pin rather than the number.
    insta::assert_snapshot!(package_json_content.replace(LATEST_PNPM, "<pnpm-version>"));

    eprintln!("Created files");
    // The `.npmrc` and `pnpm-workspace.yaml` are the fixture's, written
    // before the command ran; `package.json` is all `init` adds.
    assert_eq!(
        get_filenames_in_folder(&workspace),
        [".npmrc", "package.json", "pnpm-workspace.yaml"],
    );

    drop((root, npmrc_info));
}

#[test]
fn the_pin_follows_the_registry_latest_rather_than_the_running_pnpm() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");
    assert_eq!(manifest["packageManager"], json!(format!("pnpm@{LATEST_PNPM}")));
    assert_eq!(
        manifest["devEngines"]["packageManager"],
        json!({ "name": "pnpm", "version": LATEST_PNPM, "onFail": "download" }),
    );

    drop((root, npmrc_info));
}

/// `latest` can lag the running version when a new major has shipped without
/// being tagged; the pin must not move a fresh project backwards onto it.
#[test]
fn a_latest_older_than_the_running_pnpm_is_not_pinned() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture("1.0.0");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    assert_pinned_to_the_running_pnpm(&workspace);

    drop((root, npmrc_info));
}

/// Scaffolding a `package.json` is not allowed to fail on an unreachable
/// registry, so the lookup degrades to the running version.
#[test]
fn an_unreachable_registry_pins_the_running_pnpm() {
    let CommandTempCwd { mut pacquet, root, workspace, .. } = CommandTempCwd::init();
    // The connect to `0.0.0.0:1` fails at once on every OS rather than
    // waiting out the lookup's timeout.
    pacquet = pacquet.with_env("PNPM_CONFIG_REGISTRY", "http://0.0.0.0:1/");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    assert_pinned_to_the_running_pnpm(&workspace);

    drop(root);
}

/// `offline` keeps `pnpm init` off the network altogether. The fixture's
/// registry is reachable and serving a newer pnpm, so a pin of the running
/// version is only possible if the lookup never happened.
#[test]
fn offline_pins_the_running_pnpm_without_a_lookup() {
    let CommandTempCwd {
        mut pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet = pacquet.with_env("PNPM_CONFIG_OFFLINE", "true");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    assert_pinned_to_the_running_pnpm(&workspace);

    drop((root, npmrc_info));
}

fn assert_pinned_to_the_running_pnpm(dir: &Path) {
    let manifest = fs::read_to_string(dir.join("package.json")).expect("read from package.json");
    let pin = format!(r#""packageManager": "pnpm@{}""#, pnpm_config::PNPM_VERSION);
    assert!(manifest.contains(&pin), "{manifest}");
}

#[test]
fn should_throw_on_existing_file() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let manifest_path = workspace.join("package.json");
    dbg!(&manifest_path);

    eprintln!("Creating package.json...");
    fs::write(&manifest_path, "{}").expect("write to package.json");

    eprintln!("Executing pacquet init...");
    let output = pacquet
        .with_arg("init")
        .output()
        .expect("execute pacquet init");
    dbg!(&output);

    eprintln!("Exit status code");
    assert!(!output.status.success());

    eprintln!("Stderr");
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr).trim_end());

    drop(root);
}

#[test]
fn no_init_package_manager_leaves_the_manifest_unpinned() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    pacquet
        .with_arg("init")
        .with_arg("--no-init-package-manager")
        .assert()
        .success();

    assert_unpinned(&workspace);

    drop(root);
}

#[test]
fn init_package_manager_off_in_the_workspace_manifest_leaves_the_manifest_unpinned() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "initPackageManager: false\n")
        .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    assert_unpinned(&workspace);

    drop(root);
}

#[test]
fn a_workspace_root_is_pinned() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest =
        fs::read_to_string(workspace.join("package.json")).expect("read from package.json");
    assert!(manifest.contains(&format!(r#""packageManager": "pnpm@{LATEST_PNPM}""#)), "{manifest}");

    drop((root, npmrc_info));
}

/// A new package inside an existing workspace follows the pin at the
/// workspace root, so `pnpm init` doesn't give it one of its own.
#[test]
fn a_new_workspace_member_is_not_pinned() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write to pnpm-workspace.yaml");
    let member = workspace.join("packages/foo");
    fs::create_dir_all(&member).expect("create the workspace member directory");
    pacquet
        .with_current_dir(&member)
        .with_arg("init")
        .assert()
        .success();

    assert_unpinned(&member);

    drop(root);
}

/// Every other command run from a plain subdirectory of a project acts on
/// the project, but `init` scaffolds where the user stands; otherwise
/// there would be no way to start a package inside an existing one.
#[test]
fn init_scaffolds_in_the_cwd_inside_an_existing_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{ "name": "outer" }"#)
        .expect("write the outer package.json");
    let subdir = workspace.join("packages/inner");
    fs::create_dir_all(&subdir).expect("create the subdirectory");

    pacquet
        .with_current_dir(&subdir)
        .with_args(["init", "--no-init-package-manager"])
        .assert()
        .success();

    let manifest = fs::read_to_string(subdir.join("package.json")).expect("read package.json");
    assert!(manifest.contains(r#""name": "inner""#), "{manifest}");

    drop(root);
}

fn assert_unpinned(dir: &Path) {
    let manifest = fs::read_to_string(dir.join("package.json")).expect("read from package.json");
    assert!(!manifest.contains("devEngines"), "{manifest}");
    assert!(!manifest.contains("packageManager"), "{manifest}");
}

#[test]
fn init_type_commonjs_leaves_the_type_field_out() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet
        .with_arg("init")
        .with_arg("--init-type")
        .with_arg("commonjs")
        .assert()
        .success();

    let manifest =
        fs::read_to_string(workspace.join("package.json")).expect("read from package.json");
    assert!(!manifest.contains(r#""type""#), "{manifest}");

    drop((root, npmrc_info));
}

#[test]
fn init_type_from_the_workspace_manifest_is_honored() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    fs::write(workspace.join("pnpm-workspace.yaml"), "initType: commonjs\n")
        .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest =
        fs::read_to_string(workspace.join("package.json")).expect("read from package.json");
    assert!(!manifest.contains(r#""type""#), "{manifest}");

    drop((root, npmrc_info));
}

#[test]
fn the_author_license_and_version_settings_replace_the_scaffold_placeholders() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "initAuthorName: pnpm\n\
         initAuthorEmail: xxxxxx@pnpm.com\n\
         initAuthorUrl: https://www.github.com/pnpm\n\
         initLicense: MIT\n\
         initVersion: 2.0.0\n",
    )
    .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");
    assert_eq!(manifest["version"], json!("2.0.0"));
    assert_eq!(manifest["license"], json!("MIT"));
    assert_eq!(manifest["author"], json!("pnpm <xxxxxx@pnpm.com> (https://www.github.com/pnpm)"));

    drop((root, npmrc_info));
}

#[test]
fn the_init_section_replaces_the_scaffold_placeholders() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "init: {type: commonjs, packageManager: false, version: 2.0.0, license: MIT, \
         author: {name: pnpm, email: dev@example.com}}\n",
    )
    .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_args(["init", "--init-type", "module"])
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");
    assert_eq!(manifest["type"], json!("module"));
    assert_eq!(manifest["version"], json!("2.0.0"));
    assert_eq!(manifest["license"], json!("MIT"));
    assert_eq!(manifest["author"], json!("pnpm <dev@example.com>"));
    assert_eq!(manifest.get("packageManager"), None);
    assert_eq!(manifest.get("devEngines"), None);

    drop((root, npmrc_info));
}

/// Nothing set leaves the scaffold's own placeholders in place, including
/// the empty `author` field npm's scaffold carries.
#[test]
fn the_scaffold_placeholders_stand_without_the_init_settings() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet
        .with_arg("init")
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");
    assert_eq!(manifest["version"], json!("1.0.0"));
    assert_eq!(manifest["license"], json!("ISC"));
    assert_eq!(manifest["author"], json!(""));

    drop((root, npmrc_info));
}

#[test]
fn init_fails_when_package_yaml_already_exists() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.yaml"), "name: test-pkg\nversion: 1.0.0\n")
        .expect("write to package.yaml");
    let output = pacquet
        .with_arg("init")
        .output()
        .expect("run pacquet init");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("package.yaml"), "stderr should mention package.yaml: {stderr}");
    assert!(!workspace.join("package.json").exists());
    drop(root);
}

#[test]
fn init_bare_creates_minimal_package_json() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    pacquet
        .with_args(["init", "--bare"])
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");

    assert_eq!(
        manifest,
        json!({
            "devEngines": {
                "packageManager": {
                    "name": "pnpm",
                    "version": LATEST_PNPM,
                    "onFail": "download",
                },
            },
            "packageManager": format!("pnpm@{LATEST_PNPM}"),
            "type": "module",
        }),
    );
    assert_eq!(manifest.get("name"), None);
    assert_eq!(manifest.get("version"), None);
    assert_eq!(manifest.get("description"), None);
    assert_eq!(manifest.get("main"), None);
    assert_eq!(manifest.get("scripts"), None);
    assert_eq!(manifest.get("keywords"), None);
    assert_eq!(manifest.get("author"), None);
    assert_eq!(manifest.get("license"), None);

    drop((root, npmrc_info));
}

#[test]
fn init_bare_without_package_manager_and_commonjs() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    pacquet
        .with_args(["init", "--bare", "--no-init-package-manager", "--init-type", "commonjs"])
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");

    assert_eq!(manifest, json!({}));

    drop(root);
}

#[test]
fn init_bare_honors_explicit_init_settings() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = pinning_fixture(LATEST_PNPM);
    fs::write(workspace.join("pnpm-workspace.yaml"), "initLicense: MIT\ninitVersion: 2.0.0\n")
        .expect("write to pnpm-workspace.yaml");
    pacquet
        .with_args(["init", "--bare"])
        .assert()
        .success();

    let manifest: serde_json::Value = fs::read_to_string(workspace.join("package.json"))
        .expect("read from package.json")
        .pipe_deref(serde_json::from_str)
        .expect("parse package.json");

    assert_eq!(manifest["version"], json!("2.0.0"));
    assert_eq!(manifest["license"], json!("MIT"));
    assert_eq!(manifest.get("name"), None);
    assert_eq!(manifest.get("description"), None);
    assert_eq!(manifest.get("main"), None);
    assert_eq!(manifest.get("scripts"), None);
    assert_eq!(manifest.get("keywords"), None);
    assert_eq!(manifest.get("author"), None);

    drop((root, npmrc_info));
}

#[test]
fn init_help_mentions_bare() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let output = pacquet
        .with_args(["init", "--help"])
        .output()
        .expect("run pnpm init --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("--bare"), "help should mention --bare: {stdout}");
    drop(root);
}
