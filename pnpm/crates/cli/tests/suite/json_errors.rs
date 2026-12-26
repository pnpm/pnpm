use crate::_utils::pnpm_in;
use command_extra::CommandExtra;
use serde_json::Value;
use std::{
    fs,
    path::Path,
};

#[test]
fn broken_workspace_manifest_is_named() {
    let workspace = tempfile::tempdir().expect("create workspace");
    let project = workspace.path().join("packages/alpha");
    fs::create_dir_all(&project).expect("create project");
    fs::write(workspace.path().join("package.json"), r#"{"private":true}"#)
        .expect("write root manifest");
    fs::write(workspace.path().join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(project.join("package.json"), r#"{"name":"alpha", invalid }"#)
        .expect("write broken manifest");

    for args in [
        &["-r", "list", "--depth", "-1", "--json"][..],
        &["-r", "why", "foo", "--json"],
        &["-r", "outdated", "--json"],
        &["-r", "licenses", "list", "--json"],
        &["peers", "check", "--json"],
        &["-r", "pack", "--json"],
        &["-r", "publish", "--dry-run", "--json"],
    ] {
        let (code, message) = json_error(workspace.path(), args);
        assert_eq!(code, "ERR_PNPM_PACKAGE_MANIFEST_SERIALIZATION_ERROR", "{args:?}: {message}");
        assert!(message.contains("Failed to parse"), "{args:?}: {message}");
        assert!(
            message.contains(
                &Path::new("alpha")
                    .join("package.json")
                    .display()
                    .to_string()
            ),
            "{args:?}: {message}",
        );
        assert!(message.contains("key must be a string"), "{args:?}: {message}");
    }
}

#[test]
fn broken_lockfile_is_named() {
    let project = tempfile::tempdir().expect("create project");
    fs::write(project.path().join("package.json"), r#"{"dependencies":{"foo":"1.0.0"}}"#)
        .expect("write manifest");
    fs::write(project.path().join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\nimporters: [\n")
        .expect("write broken lockfile");

    for args in [
        &["list", "--json"][..],
        &["why", "foo", "--json"],
        &["outdated", "--json"],
        &["audit", "--json"],
    ] {
        let (code, message) = json_error(project.path(), args);
        assert_eq!(code, "ERR_PNPM_BROKEN_LOCKFILE", "{args:?}: {message}");
        assert!(message.contains("pnpm-lock.yaml"), "{args:?}: {message}");
        assert!(message.contains("is broken: "), "{args:?}: {message}");
    }
}

fn json_error(dir: &Path, args: &[&str]) -> (String, String) {
    let output = pnpm_in(dir)
        .with_args(args)
        .output()
        .expect("run pnpm");
    assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{args:?} prints a JSON error: {error}: {output:?}"));
    let field = |name: &str| {
        report["error"][name]
            .as_str()
            .expect("a string error field")
            .to_string()
    };
    (field("code"), field("message"))
}
