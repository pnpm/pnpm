//! `list` describes a project or a local directory the same way whichever
//! manifest file it holds.

use super::{
    canonical,
    run_ok,
};
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::TempDir;

const BASENAMES: [&str; 3] = ["package.json", "package.json5", "package.yaml"];

/// A workspace whose `app` links the project `lib` and installs the directory
/// `local`. JSON is valid JSON5 and valid YAML, so only the basename differs.
fn installed_workspace(basename: &str) -> (TempDir, PathBuf) {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { finders: { mit: (ctx) => ctx.readManifest().license === 'MIT' } }\n",
    )
    .expect("write .pnpmfile.cjs");
    for (dir, manifest) in [
        ("", json!({ "name": "root", "version": "0.1.0", "private": true })),
        (
            "local",
            json!({ "name": "local", "version": "3.0.0", "license": "MIT", "description": "local description" }),
        ),
        (
            "packages/lib",
            json!({ "name": "lib", "version": "1.0.0", "description": "lib description" }),
        ),
        (
            "packages/app",
            json!({
                "name": "app",
                "version": "2.0.0",
                "private": true,
                "dependencies": { "lib": "workspace:*", "local": "file:../../local" },
            }),
        ),
    ] {
        write_manifest(&workspace.join(dir), basename, &manifest);
    }
    run_ok(&workspace, &["install"]);
    (root, workspace)
}

fn write_manifest(dir: &Path, basename: &str, manifest: &Value) {
    fs::create_dir_all(dir).expect("create the directory");
    fs::write(dir.join(basename), manifest.to_string()).expect("write the manifest");
}

#[test]
fn list_reports_the_name_version_and_privacy_of_each_project() {
    for basename in BASENAMES {
        let (_root, workspace) = installed_workspace(basename);

        let output = run_ok(&workspace, &["list", "-r", "--json", "--depth", "-1"]);
        let mut projects: Vec<Value> = serde_json::from_str(&output).expect("parse list --json");
        projects.sort_by_key(|project| project["name"].to_string());
        dbg!(basename, &projects);
        assert_eq!(
            projects,
            vec![
                json!({ "name": "app", "version": "2.0.0", "path": canonical(&workspace.join("packages/app")), "private": true }),
                json!({ "name": "lib", "version": "1.0.0", "path": canonical(&workspace.join("packages/lib")), "private": false }),
                json!({ "name": "root", "version": "0.1.0", "path": canonical(&workspace), "private": true }),
            ],
        );
    }
}

#[test]
fn list_long_describes_linked_projects_and_local_directories() {
    for basename in BASENAMES {
        let (_root, workspace) = installed_workspace(basename);

        let output = run_ok(&workspace.join("packages/app"), &["list", "--long", "--json"]);
        let projects: Value = serde_json::from_str(&output).expect("parse list --json");
        let dependencies = &projects[0]["dependencies"];
        dbg!(basename, dependencies);
        assert_eq!(dependencies["lib"]["description"], "lib description");
        assert_eq!(dependencies["local"]["description"], "local description");
    }
}

#[test]
fn a_finder_reads_the_manifest_of_a_local_directory() {
    for basename in BASENAMES {
        let (_root, workspace) = installed_workspace(basename);

        let output =
            run_ok(&workspace.join("packages/app"), &["list", "--find-by", "mit", "--json"]);
        let projects: Value = serde_json::from_str(&output).expect("parse list --json");
        dbg!(basename, &projects);
        let found: Vec<&String> = projects[0]["dependencies"]
            .as_object()
            .expect("dependencies")
            .keys()
            .collect();
        assert_eq!(found, ["local"]);
    }
}
