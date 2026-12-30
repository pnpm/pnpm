use super::{
    super::{
        SelectedProject,
        index_projects,
        lockfile::ConvertCtx,
        resolution::create_file_url_key,
        target::apply_deploy_hook,
    },
    LegacyDeploySource,
    relative_file_key,
};
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace::Project;
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
};

#[test]
fn relative_file_keys_decode_spaces_in_the_source_path() {
    let root = tempfile::tempdir().unwrap();
    let source_root = root.path().join("workspace (old)");
    let source = source_root.join("source with spaces");
    let deploy = source_root.join("out");
    let projects = HashMap::new();
    let ctx = ConvertCtx {
        projects_by_path: &projects,
        deploy_dir: &deploy,
        lockfile_dir: root.path(),
        deployed_project_root: &source,
        references: crate::cli_args::deploy::lockfile::ReferenceLocation::Workspace,
    };
    let name = "fixture".parse().unwrap();
    let key = create_file_url_key(&source, "", &projects, Some(&name)).unwrap();
    assert_eq!(
        relative_file_key(&key, &ctx).unwrap().to_string(),
        "fixture@file:../source with spaces",
    );
}

fn project(root_dir: std::path::PathBuf, manifest: serde_json::Value) -> Project {
    let manifest_path = root_dir.join("package.json");
    Project {
        root_dir,
        manifest: PackageManifest::from_value(manifest_path, manifest),
        dependency_manifest: None,
    }
}

fn select_first(projects: Vec<Project>) -> SelectedProject {
    let projects_by_path = index_projects(&projects);
    let project = projects
        .into_iter()
        .next()
        .expect("first project");
    SelectedProject {
        project,
        other_merge_projects: Vec::new(),
        projects_by_path,
        workspace_projects: Vec::new(),
        workspace_packages: std::collections::HashMap::new(),
    }
}

#[test]
fn rebase_ignores_escaping_publish_directory_absent_from_project_manifest() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let workspace = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    let app_dir = workspace.join("packages/app");
    let lib_dir = workspace.join("packages/lib");
    let deploy_dir = workspace.join("deploy");
    fs::create_dir_all(&outside).expect("create outside");
    fs::create_dir_all(&app_dir).expect("create app_dir");
    fs::create_dir_all(&lib_dir).expect("create lib_dir");

    let app = project(app_dir, json!({ "name": "app", "dependencies": { "lib": "workspace:*" } }));
    let lib = project(lib_dir, json!({ "name": "lib" }));
    let selected = select_first(vec![app, lib]);
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "importers": {
            "packages/app": {
                "dependencies": {
                    "lib": { "specifier": "workspace:*", "version": "link:../../../outside" },
                },
            },
            "packages/lib": {
                "publishDirectory": "../../../outside",
            },
        },
    }))
    .expect("parse lockfile");

    let mut source = LegacyDeploySource {
        lockfile,
        source_lockfile: None,
        path: Some(workspace.join("pnpm-lock.yaml")),
        source_lockfile_dir: workspace.clone(),
    };
    source.rebase(&selected, &deploy_dir, &workspace).expect("rebase");

    let packages = source.lockfile.packages.as_ref().expect("packages");
    assert!(
        !packages
            .keys()
            .map(std::string::ToString::to_string)
            .any(|text| text.contains("outside")),
        "a publishDirectory only the lockfile records must not synthesize a directory package: {packages:?}",
    );
    let lib_version = &source.lockfile.importers["."].dependencies
        .as_ref()
        .expect("app dependencies")[&"lib".parse().expect("pkg name")]
        .version;
    assert!(
        matches!(lib_version, ImporterDepVersion::Link(_)),
        "the link must remain a Link rather than becoming an Alias copy: {lib_version:?}",
    );
}

#[test]
fn rebase_keeps_manifest_declared_publish_directory_outside_the_project() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let workspace = tmp.path().join("workspace");
    let app_dir = workspace.join("packages/app");
    let lib_dir = workspace.join("packages/lib");
    let deploy_dir = workspace.join("deploy");
    fs::create_dir_all(&app_dir).expect("create app_dir");
    fs::create_dir_all(&lib_dir).expect("create lib_dir");

    let app = project(app_dir, json!({ "name": "app" }));
    let lib =
        project(lib_dir, json!({ "name": "lib", "publishConfig": { "directory": "../lib-dist" } }));
    let selected = select_first(vec![app, lib]);
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "importers": {
            "packages/app": {},
            "packages/lib": { "publishDirectory": "../lib-dist" },
        },
    }))
    .expect("parse lockfile");

    let mut source = LegacyDeploySource {
        lockfile,
        source_lockfile: None,
        path: Some(workspace.join("pnpm-lock.yaml")),
        source_lockfile_dir: workspace.clone(),
    };
    source.rebase(&selected, &deploy_dir, &workspace).expect("rebase");

    let keys: Vec<String> = source.lockfile.packages
        .as_ref()
        .expect("packages")
        .keys()
        .map(ToString::to_string)
        .collect();
    assert!(
        keys.iter()
            .any(|key| key == "lib@file:../packages/lib-dist"),
        "a publishDirectory the manifest declares must be kept: {keys:?}",
    );
}

#[test]
fn rebase_ignores_publish_directory_absent_from_project_manifest_and_keeps_declared_one() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let workspace = tmp.path().join("workspace");
    let app_dir = workspace.join("packages/app");
    let stale_lib_dir = workspace.join("packages/stale-lib");
    let built_lib_dir = workspace.join("packages/built-lib");
    let deploy_dir = workspace.join("deploy");
    fs::create_dir_all(&app_dir).expect("create app_dir");
    fs::create_dir_all(stale_lib_dir.join("dist")).expect("create stale_lib_dir/dist");
    fs::create_dir_all(&built_lib_dir).expect("create built_lib_dir");

    let app = project(app_dir, json!({ "name": "app" }));
    let stale_lib = project(stale_lib_dir, json!({ "name": "stale-lib" }));
    let built_lib = project(
        built_lib_dir,
        json!({ "name": "built-lib", "publishConfig": { "directory": "dist" } }),
    );
    let selected = select_first(vec![app, stale_lib, built_lib]);
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "importers": {
            "packages/app": {},
            "packages/stale-lib": { "publishDirectory": "dist" },
            "packages/built-lib": { "publishDirectory": "dist" },
        },
    }))
    .expect("parse lockfile");

    let mut source = LegacyDeploySource {
        lockfile,
        source_lockfile: None,
        path: Some(workspace.join("pnpm-lock.yaml")),
        source_lockfile_dir: workspace.clone(),
    };
    source.rebase(&selected, &deploy_dir, &workspace).expect("rebase");

    let keys: Vec<String> = source.lockfile.packages
        .as_ref()
        .expect("packages")
        .keys()
        .map(ToString::to_string)
        .collect();
    assert!(
        !keys
            .iter()
            .filter(|key| key.contains("stale-lib"))
            .any(|key| key.contains("dist")),
        "stale lockfile publishDirectory absent from manifest must be ignored: {keys:?}",
    );
    assert!(
        keys.iter()
            .any(|key| key == "built-lib@file:../packages/built-lib/dist"),
        "manifest-declared publishDirectory must be kept: {keys:?}",
    );
}

#[test]
fn rebase_records_the_specifiers_of_the_deployed_manifest() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let app_dir = tmp.path().join("project/app");
    let deploy_dir = tmp.path().join("out");
    let dependencies = json!({
        "by-workspace": "workspace:../lib",
        "by-file": "file:../lib",
        "by-link": "link:../lib",
        "copied": "file:./vendor",
        "by-range": "workspace:*",
        "registry": "^1.0.0",
    });
    fs::create_dir_all(&app_dir).expect("create app_dir");
    fs::create_dir_all(deploy_dir.join("vendor")).expect("create the copied directory");
    let manifest = json!({ "name": "app", "dependencies": dependencies });
    fs::write(deploy_dir.join("package.json"), manifest.to_string()).expect("write manifest");

    let locked = dependencies
        .as_object()
        .expect("dependencies")
        .iter()
        .map(|(name, specifier)| {
            (name.clone(), json!({ "specifier": specifier, "version": "1.0.0" }))
        })
        .collect::<serde_json::Map<_, _>>();
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "importers": { ".": { "dependencies": locked } },
    }))
    .expect("parse lockfile");
    let mut source = LegacyDeploySource {
        lockfile,
        source_lockfile: None,
        path: None,
        source_lockfile_dir: app_dir.clone(),
    };

    let selected = select_first(vec![project(app_dir.clone(), manifest)]);
    source.rebase(&selected, &deploy_dir, &app_dir).expect("rebase");
    apply_deploy_hook(&deploy_dir, &app_dir).expect("apply the deploy hook");

    let recorded = source.lockfile.importers["."].dependencies
        .as_ref()
        .expect("app dependencies")
        .iter()
        .map(|(name, spec)| (name.to_string(), json!(spec.specifier)))
        .collect::<serde_json::Map<_, _>>();
    let deployed =
        PackageManifest::from_path(deploy_dir.join("package.json")).expect("read manifest");
    assert_eq!(serde_json::Value::Object(recorded.clone()), deployed.value()["dependencies"]);
    assert_eq!(recorded["by-workspace"], "workspace:../project/lib");
    assert_eq!(recorded["by-link"], "file:../project/lib");
}
