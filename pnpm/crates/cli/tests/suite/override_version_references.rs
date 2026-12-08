//! `overrides` values end to end.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    diagnostics::assert_diagnostic_contains,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};

const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";

/// Append an `overrides` block to the `pnpm-workspace.yaml` the mocked
/// registry already wrote (it carries `storeDir`/`cacheDir`, so the
/// tests must extend it rather than overwrite it).
fn add_overrides(workspace: &Path, block: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).unwrap_or_default();
    if !yaml.is_empty() && !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str(block);
    fs::write(&path, yaml).expect("update pnpm-workspace.yaml");
}

fn write_manifest(workspace: &Path, dep_spec: &str) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "override-self-reference",
            "version": "1.0.0",
            "dependencies": { DEP: dep_spec },
        })
        .to_string(),
    )
    .expect("write package.json");
}

fn lockfile_overrides(workspace: &Path) -> Vec<(String, String)> {
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    lockfile.overrides
        .iter()
        .flatten()
        .map(|(selector, spec)| (selector.clone(), spec.clone()))
        .collect()
}

#[test]
fn install_rejects_a_dependency_reference_value() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, "^100.0.0");
    add_overrides(&workspace, &format!("overrides:\n  \"{DEP}\": ${DEP}\n"));

    let output = pacquet
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    eprintln!("STDERR:\n{stderr}\n");

    assert!(stderr.contains("ERR_PNPM_OVERRIDE_VERSION_REFERENCE"), "{stderr}");
    assert_diagnostic_contains(
        &stderr,
        &format!(
            r#"The value "${DEP}" of the "{DEP}" override references a dependency with "$", which is no longer supported"#,
        ),
    );
    assert!(!workspace.join("pnpm-lock.yaml").exists());

    drop((root, mock_instance));
}

#[test]
fn install_trims_whitespace_in_override_selector() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, "^100.0.0");
    add_overrides(&workspace, &format!("overrides:\n  \"  {DEP}  \": 100.0.0\n"));

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(lockfile.contains(&format!("{DEP}@100.0.0")), "{lockfile}");
    assert!(!lockfile.contains(&format!("{DEP}@100.1.0")), "{lockfile}");
    assert_eq!(lockfile_overrides(&workspace), vec![(DEP.to_string(), "100.0.0".to_string())]);

    drop((root, mock_instance));
}
