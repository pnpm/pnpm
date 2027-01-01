use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_package_manifest::PackageManifest;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

fn write_manifest(workspace: &Path, value: &Value) {
    fs::write(workspace.join("package.json"), value.to_string()).expect("write package.json");
}

fn scripts(workspace: &Path) -> Value {
    PackageManifest::from_path(workspace.join("package.json"))
        .expect("read package.json")
        .value()
        .get("scripts")
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn exposes_the_ss_alias() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    pacquet
        .with_args(["ss", "build", "tsc"])
        .assert()
        .success();

    assert_eq!(scripts(&workspace)["build"], json!("tsc"));
    drop(root);
}

#[test]
fn adds_a_script_when_none_exist() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    pacquet
        .with_args(["set-script", "build", "tsc -b"])
        .assert()
        .success();

    assert_eq!(scripts(&workspace), json!({ "build": "tsc -b" }));
    drop(root);
}

#[test]
fn overwrites_an_existing_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "scripts": { "build": "old" } }));

    pacquet
        .with_args(["set-script", "build", "tsc -b"])
        .assert()
        .success();

    assert_eq!(scripts(&workspace)["build"], json!("tsc -b"));
    drop(root);
}

#[test]
fn joins_remaining_params_into_the_command() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    pacquet
        .with_args(["set-script", "lint", "eslint", "--fix", "src"])
        .assert()
        .success();

    assert_eq!(scripts(&workspace)["lint"], json!("eslint --fix src"));
    drop(root);
}

#[test]
fn accepts_script_names_with_dots_hyphens_and_quotes() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    pacquet
        .with_args(["set-script", "my-build", "tsc -b"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["set-script", "pre.publish", "echo"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["set-script", r#"weird"name"#, "echo", "weird"])
        .assert()
        .success();

    let scripts = scripts(&workspace);
    assert_eq!(scripts["my-build"], json!("tsc -b"));
    assert_eq!(scripts["pre.publish"], json!("echo"));
    assert_eq!(scripts[r#"weird"name"#], json!("echo weird"));
    drop(root);
}

#[test]
fn accepts_script_names_containing_an_equals_sign() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    pacquet
        .with_args(["set-script", "with=eq", "echo", "with=eq"])
        .assert()
        .success();

    assert_eq!(scripts(&workspace)["with=eq"], json!("echo with=eq"));
    drop(root);
}

#[test]
fn fails_when_arguments_are_missing() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    let output = pacquet
        .with_args(["set-script", "build"])
        .output()
        .expect("spawn pacquet set-script");
    assert!(
        !output.status.success(),
        "a missing command must fail (stderr: {})",
        String::from_utf8_lossy(&output.stderr),
    );
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        stderr.contains("ERR_PNPM_SET_SCRIPT_MISSING_ARGS"),
        "stderr must name the missing-args diagnostic; got:\n{stderr}",
    );
    drop(root);
}

#[test]
fn fails_when_no_arguments_are_given() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    // No arguments at all exercises the missing-name branch, separate from the
    // missing-command branch covered above.
    let output = pacquet
        .with_args(["set-script"])
        .output()
        .expect("spawn pacquet set-script");
    assert!(
        !output.status.success(),
        "no arguments at all must fail (stderr: {})",
        String::from_utf8_lossy(&output.stderr),
    );
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        stderr.contains("ERR_PNPM_SET_SCRIPT_MISSING_ARGS"),
        "stderr must name the missing-args diagnostic; got:\n{stderr}",
    );
    drop(root);
}

#[test]
fn rejects_unsafe_script_names() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));

    let output = pacquet
        .with_args(["set-script", "__proto__", "echo"])
        .output()
        .expect("spawn pacquet");
    assert!(
        !output.status.success(),
        "an unsafe script name must fail (stderr: {})",
        String::from_utf8_lossy(&output.stderr),
    );
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        stderr.contains("ERR_PNPM_UNSAFE_PROPERTY_PATH_KEY"),
        "stderr must name the unsafe-key diagnostic; got:\n{stderr}",
    );
    drop(root);
}

/// `set-script` and `pkg` only ever write `package.json`, so from a
/// directory holding just a `Cargo.toml` or a `pyproject.toml` they edit
/// the enclosing npm project's manifest rather than creating one beside
/// the ecosystem manifest. See
/// [pnpm/pnpm#14664](https://github.com/pnpm/pnpm/issues/14664).
#[test]
fn manifest_commands_edit_the_enclosing_npm_project() {
    for (manifest, contents) in [
        ("Cargo.toml", "[package]\nname = \"member\"\nversion = \"0.1.0\"\n"),
        ("pyproject.toml", "[project]\nname = 'member'\nversion = '1.0'\n"),
    ] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        write_manifest(&workspace, &json!({ "name": "test-package", "version": "1.0.0" }));
        let member = workspace.join("member");
        fs::create_dir(&member).expect("create the member dir");
        fs::write(member.join(manifest), contents).expect("write the ecosystem manifest");

        pnpm_at(&member)
            .with_args(["set-script", "build", "tsc -b"])
            .assert()
            .success();
        pnpm_at(&member)
            .with_args(["pkg", "set", "description=set from the member"])
            .assert()
            .success();

        assert_eq!(scripts(&workspace)["build"], json!("tsc -b"), "manifest: {manifest}");
        let edited = PackageManifest::from_path(workspace.join("package.json"))
            .expect("read package.json")
            .value()
            .clone();
        assert_eq!(edited["description"], json!("set from the member"), "manifest: {manifest}");
        assert!(
            !member.join("package.json").exists(),
            "no package.json should be created beside the {manifest}",
        );

        drop(root);
    }
}

#[test]
fn setting_flags_in_the_saved_script_stay_in_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, &json!({}));
    pacquet
        .with_args([
            "--hoist-pattern=one",
            "set-script",
            "build",
            "echo",
            "--hoist-pattern=two",
            "--config.script-arg=value",
        ])
        .assert()
        .success();
    assert_eq!(
        scripts(&workspace)["build"],
        json!("echo --hoist-pattern=two --config.script-arg=value"),
    );
    drop(root);
}
