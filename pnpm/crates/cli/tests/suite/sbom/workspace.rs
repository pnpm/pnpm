use super::{
    assert_dev_component,
    copy_fixture,
    cyclonedx_component,
    dedicated_workspace_with_reachable_project,
    pacquet,
    run_sbom_json,
    split_root_names,
};
use assert_cmd::prelude::*;
use serde_json::json;
use std::{
    collections::HashSet,
    fs,
};

#[test]
fn split_sbom_keeps_a_project_named_unknown() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::write(tmp.path().join("package.json"), r#"{"private":true}"#).unwrap();
    fs::write(tmp.path().join("app-a/package.json"), r#"{"name":"unknown","version":"1.2.3"}"#)
        .unwrap();
    let filtered = run_sbom_json(tmp.path(), "cyclonedx", &["--filter", "unknown"]);
    let expected = &filtered["metadata"]["component"];
    assert_eq!(expected["purl"], "pkg:npm/unknown@1.2.3");

    let output = pacquet(
        tmp.path(),
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--lockfile-only",
            "--split",
            "--out",
            "out/%s-%v.json",
        ],
    )
    .output()
    .expect("run split sbom");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let file = tmp.path().join("out/unknown-1.2.3.json");
    let split: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    dbg!(&split, expected);
    assert_eq!(&split["metadata"]["component"], expected);
    assert!(
        !tmp.path()
            .join("out/unknown-0.0.0.json")
            .exists(),
    );
}

#[test]
fn split_sbom_skips_a_project_with_an_empty_name() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::write(tmp.path().join("package.json"), r#"{"name":"","private":true}"#).unwrap();

    let output =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run split sbom");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let root_names: Vec<String> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let sbom: serde_json::Value = serde_json::from_str(line).unwrap();
            sbom["metadata"]["component"]["name"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    dbg!(&root_names);
    assert!(!root_names.is_empty());
    assert!(
        !root_names
            .iter()
            .any(|name| name.is_empty() || name == "unknown"),
    );
}

#[test]
fn sbom_reads_json5_workspace_root_and_linked_metadata_from_a_member() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::remove_file(tmp.path().join("package.json")).unwrap();
    fs::write(
        tmp.path().join("package.json5"),
        "{name: 'json5-root', version: '4.0.0', license: 'MIT'}",
    )
    .unwrap();
    let shared = tmp.path().join("shared-lib");
    fs::remove_file(shared.join("package.json")).unwrap();
    fs::write(
        shared.join("package.json5"),
        "{name: 'shared-lib', version: '0.1.0', license: 'ISC', dependencies: {'is-odd': '3.0.1'}}",
    )
    .unwrap();
    let parsed = run_sbom_json(&tmp.path().join("app-a"), "cyclonedx", &[]);
    dbg!(&parsed);
    assert_eq!(parsed["metadata"]["component"]["name"], "json5-root");
    assert_eq!(parsed["metadata"]["component"]["version"], "4.0.0");
    let linked = parsed["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["name"] == "shared-lib")
        .unwrap();
    assert_eq!(linked["purl"], "pkg:npm/shared-lib@0.1.0");
    assert_eq!(linked["licenses"][0]["license"]["id"], "ISC");
    let filtered = run_sbom_json(tmp.path(), "cyclonedx", &["--filter", "shared-lib"]);
    dbg!(&filtered);
    assert_eq!(filtered["metadata"]["component"]["name"], "shared-lib");
    assert_eq!(filtered["metadata"]["component"]["version"], "0.1.0");
}

#[test]
fn sbom_excludes_peer_dependencies_declared_in_json5_importers() {
    let tmp = copy_fixture("with-peer-workspace");
    let project = tmp.path().join("packages/pkg-a");
    fs::remove_file(project.join("package.json")).unwrap();
    fs::write(
        project.join("package.json5"),
        "{name: 'pkg-a', version: '1.0.0', peerDependencies: {'is-odd': '3.0.1'}}",
    )
    .unwrap();
    let parsed = run_sbom_json(tmp.path(), "cyclonedx", &["--exclude-peers"]);
    dbg!(&parsed);
    let components = parsed["components"].as_array().unwrap();
    assert!(
        components
            .iter()
            .any(|component| component["name"] == "is-positive"),
    );
    assert!(
        !components
            .iter()
            .any(|component| component["name"] == "is-odd"),
    );
}

#[test]
fn split_and_filtered_sbom_read_per_project_workspace_lockfiles() {
    let tmp = copy_fixture("simple-sbom");
    let lockfile = fs::read(tmp.path().join("pnpm-lock.yaml")).expect("read fixture lockfile");
    for name in ["project-a", "project-b"] {
        let project_dir = tmp.path().join("packages").join(name);
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "is-positive": "3.1.0" },
            })
            .to_string(),
        )
        .expect("write project manifest");
        fs::write(project_dir.join("pnpm-lock.yaml"), &lockfile).expect("write project lockfile");
    }
    fs::remove_file(tmp.path().join("package.json")).expect("remove root manifest");
    fs::remove_file(tmp.path().join("pnpm-lock.yaml")).expect("remove shared lockfile");
    fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write workspace manifest");

    let split =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run split pacquet sbom");
    assert!(
        split.status.success(),
        "split SBOM failed: {}",
        String::from_utf8_lossy(&split.stderr),
    );
    let mut names = String::from_utf8(split.stdout)
        .expect("split stdout is UTF-8")
        .lines()
        .map(|line| {
            let sbom: serde_json::Value = serde_json::from_str(line).expect("parse NDJSON line");
            assert!(
                sbom["components"]
                    .as_array()
                    .expect("components array")
                    .iter()
                    .any(|component| component["name"] == "is-positive"),
                "split SBOM should include dependencies from its project lockfile",
            );
            sbom["metadata"]["component"]["name"]
                .as_str()
                .expect("root component name")
                .to_string()
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    assert_eq!(names, ["project-a", "project-b"]);

    let filtered = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--filter", "project-a"],
    )
    .output()
    .expect("run filtered pacquet sbom");
    assert!(
        filtered.status.success(),
        "filtered SBOM failed: {}",
        String::from_utf8_lossy(&filtered.stderr),
    );
    let sbom: serde_json::Value =
        serde_json::from_slice(&filtered.stdout).expect("parse filtered SBOM");
    assert_eq!(sbom["metadata"]["component"]["name"], "project-a");
    assert!(
        sbom["components"]
            .as_array()
            .expect("components array")
            .iter()
            .any(|component| component["name"] == "is-positive"),
        "filtered SBOM should include dependencies from the selected project's lockfile",
    );
}

#[test]
fn sbom_rejects_conflicting_entries_from_dedicated_lockfiles() {
    let tmp = copy_fixture("simple-sbom");
    let lockfile =
        fs::read_to_string(tmp.path().join("pnpm-lock.yaml")).expect("read fixture lockfile");
    for name in ["project-a", "project-b"] {
        let project_dir = tmp.path().join("packages").join(name);
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "is-positive": "3.1.0" },
            })
            .to_string(),
        )
        .expect("write project manifest");
        let project_lockfile = if name == "project-b" {
            lockfile.replace(&["sha512-8N", "D1"].concat(), "sha512-different")
        } else {
            lockfile.clone()
        };
        fs::write(project_dir.join("pnpm-lock.yaml"), project_lockfile)
            .expect("write project lockfile");
    }
    fs::remove_file(tmp.path().join("package.json")).expect("remove root manifest");
    fs::remove_file(tmp.path().join("pnpm-lock.yaml")).expect("remove shared lockfile");
    fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write workspace manifest");

    let output =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run split pacquet sbom");

    assert!(!output.status.success(), "conflicting lockfile entries must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_SBOM_CONFLICTING_LOCKFILE_ENTRIES"), "stderr: {stderr}");
    let compact_stderr: String = stderr
        .replace('│', "")
        .split_whitespace()
        .collect();
    assert!(compact_stderr.contains("is-positive@3.1.0"), "stderr: {stderr}");
}

#[test]
fn sbom_merges_snapshot_optionality_from_dedicated_lockfiles() {
    let tmp = copy_fixture("simple-sbom");
    let lockfile =
        fs::read_to_string(tmp.path().join("pnpm-lock.yaml")).expect("read fixture lockfile");
    let lockfile = lockfile.replace(
        "    engines: {node: '>=0.10.0'}",
        "    engines: {node: '>=0.10.0'}\n    os: [unsupported-test-os]",
    );
    for name in ["project-a", "project-b"] {
        let project_dir = tmp.path().join("packages").join(name);
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "is-positive": "3.1.0" },
            })
            .to_string(),
        )
        .expect("write project manifest");
        let project_lockfile = if name == "project-b" {
            let project_lockfile = lockfile.replace(
                "  is-positive@3.1.0:\n    dev: false",
                "  is-positive@3.1.0:\n    optional: true\n    dev: false",
            );
            assert_ne!(project_lockfile, lockfile, "mark project-b's snapshot as optional");
            project_lockfile
        } else {
            lockfile.clone()
        };
        fs::write(project_dir.join("pnpm-lock.yaml"), project_lockfile)
            .expect("write project lockfile");
    }
    fs::remove_file(tmp.path().join("package.json")).expect("remove root manifest");
    fs::remove_file(tmp.path().join("pnpm-lock.yaml")).expect("remove shared lockfile");
    fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write workspace manifest");

    let output = pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--split"])
        .output()
        .expect("run split pacquet sbom");

    assert!(
        output.status.success(),
        "derived snapshot optionality should merge: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let sboms: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .expect("SBOM output is UTF-8")
        .lines()
        .map(serde_json::from_str)
        .map(|parsed| parsed.expect("parse split CycloneDX output"))
        .collect();
    assert_eq!(sboms.len(), 2);
    for sbom in sboms {
        let components = sbom["components"].as_array().expect("components array");
        assert!(
            components
                .iter()
                .any(|component| component["name"] == "is-positive"),
            "a required platform-incompatible snapshot must remain in the SBOM",
        );
    }
}

/// Two projects with dedicated lockfiles, `packages/app-a` and
/// `apps/app-b`, each depending on `file:../lib`. The key is the same in both
/// lockfiles, but it names a different directory in each: app-a's `lib` is
/// MIT, app-b's is ISC.
fn install_file_lib_workspace(extra_yaml: &str) -> tempfile::TempDir {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let workspace = tmp.path();
    for (project, lib_license) in [("packages/app-a", "MIT"), ("apps/app-b", "ISC")] {
        let project_dir = workspace.join(project);
        let lib_dir = project_dir.join("../lib");
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::create_dir_all(&lib_dir).expect("create lib dir");
        let name = project_dir
            .file_name()
            .expect("project name")
            .to_string_lossy()
            .into_owned();
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "lib": "file:../lib" },
            })
            .to_string(),
        )
        .expect("write project manifest");
        fs::write(
            lib_dir.join("package.json"),
            serde_json::json!({ "name": "lib", "version": "1.0.0", "license": lib_license })
                .to_string(),
        )
        .expect("write lib manifest");
    }
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "packages:\n  - packages/app-a\n  - apps/app-b\nsharedWorkspaceLockfile: false\nstoreDir: ./store\n{extra_yaml}",
        ),
    )
    .expect("write workspace manifest");
    let install = pacquet(workspace, ["install"]).output().expect("run pacquet install");
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr),
    );
    tmp
}

/// The `licenses` of the `lib` component in each project's split SBOM, by
/// project name.
fn split_lib_licenses(workspace: &std::path::Path) -> Vec<(String, serde_json::Value)> {
    let output = pacquet(workspace, ["sbom", "--sbom-format", "cyclonedx", "--split"])
        .output()
        .expect("run split pacquet sbom");
    assert!(
        output.status.success(),
        "split SBOM failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let mut lib_licenses: Vec<(String, serde_json::Value)> =
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| {
                serde_json::from_str::<serde_json::Value>(line)
                    .expect("parse split CycloneDX output")
            })
            .map(|sbom| {
                let root_name = sbom["metadata"]["component"]["name"]
                    .as_str()
                    .expect("root name")
                    .to_owned();
                let lib = cyclonedx_component(&sbom, "lib");
                (root_name, lib["licenses"].clone())
            })
            .collect();
    lib_licenses.sort_by(|left, right| left.0.cmp(&right.0));
    lib_licenses
}

fn mit_and_isc_lib_licenses() -> [(String, serde_json::Value); 2] {
    [
        ("app-a".to_owned(), serde_json::json!([{ "license": { "id": "MIT" } }])),
        ("app-b".to_owned(), serde_json::json!([{ "license": { "id": "ISC" } }])),
    ]
}

#[test]
fn split_sbom_reads_each_dependency_from_its_own_project_install() {
    let tmp = install_file_lib_workspace("");
    let lib_licenses = split_lib_licenses(tmp.path());
    dbg!(&lib_licenses);
    assert_eq!(lib_licenses, mit_and_isc_lib_licenses());
}

/// A `packageConfigs` entry moves app-a's modules directory, and its virtual
/// store with it.
#[test]
fn split_sbom_reads_a_project_install_moved_by_package_configs() {
    let tmp = install_file_lib_workspace("packageConfigs:\n  app-a:\n    modulesDir: deps\n");
    assert!(
        tmp.path()
            .join("packages/app-a/deps/.pnpm")
            .is_dir(),
        "app-a installs under deps",
    );
    let lib_licenses = split_lib_licenses(tmp.path());
    dbg!(&lib_licenses);
    assert_eq!(lib_licenses, mit_and_isc_lib_licenses());
}

const INTEGRITY: &str = "sha512-8ND1j3y9/HP94TOvGzr69/FgbkX2ruOldhLEsTWwcJVfo4oRjwemJmJxt7RJkKYH8tz7vYBP9JcKQY8CLuJ90Q==";

/// Plants the installed copy of `name@1.0.0` in a project-local virtual
/// store, with `license`.
fn plant_installed_package(project_dir: &std::path::Path, name: &str, license: &str) {
    let package_dir =
        project_dir.join(format!("node_modules/.pnpm/{name}@1.0.0/node_modules/{name}"));
    fs::create_dir_all(&package_dir).expect("create the installed package directory");
    fs::write(
        package_dir.join("package.json"),
        serde_json::json!({ "name": name, "version": "1.0.0", "license": license }).to_string(),
    )
    .expect("write the installed manifest");
}

/// Both projects lock `parent`, which depends on `child`, but only project-b
/// has them installed. The walk reaches both from project-a first.
#[test]
fn merged_sbom_reads_dependencies_installed_in_a_later_project() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let lockfile = format!(
        "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      parent:\n        specifier: 1.0.0\n        version: 1.0.0\npackages:\n  parent@1.0.0:\n    resolution: {{integrity: {INTEGRITY}}}\n  child@1.0.0:\n    resolution: {{integrity: {INTEGRITY}}}\nsnapshots:\n  parent@1.0.0:\n    dependencies:\n      child: 1.0.0\n  child@1.0.0: {{}}\n",
    );
    for name in ["project-a", "project-b"] {
        let project_dir = tmp.path().join("packages").join(name);
        fs::create_dir_all(&project_dir).expect("create project dir");
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "parent": "1.0.0" },
            })
            .to_string(),
        )
        .expect("write project manifest");
        fs::write(project_dir.join("pnpm-lock.yaml"), &lockfile).expect("write project lockfile");
    }
    let project_b = tmp.path().join("packages/project-b");
    plant_installed_package(&project_b, "parent", "MIT");
    plant_installed_package(&project_b, "child", "ISC");
    fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\n",
    )
    .expect("write workspace manifest");

    let sbom = run_installed_sbom(tmp.path(), &["--recursive"]);
    dbg!(&sbom);
    assert_eq!(
        cyclonedx_component(&sbom, "parent")["licenses"],
        serde_json::json!([{ "license": { "id": "MIT" } }]),
    );
    assert_eq!(
        cyclonedx_component(&sbom, "child")["licenses"],
        serde_json::json!([{ "license": { "id": "ISC" } }]),
    );
}

/// The root links the workspace project `shared-lib`, and `app` depends on
/// the registry package of the same name and version. They share a purl, and
/// the component describes the project the walk reached first.
#[test]
fn sbom_keeps_a_linked_project_metadata_over_an_installed_package_of_its_purl() {
    let tmp = workspace_with_a_linked_and_an_installed_shared_lib(
        "  .:\n    dependencies:\n      shared-lib:\n        specifier: workspace:*\n        version: link:packages/shared-lib\n  packages/app:\n    dependencies:\n      shared-lib:\n        specifier: 1.0.0\n        version: 1.0.0\n",
    );

    let sbom = run_installed_sbom(tmp.path(), &["--recursive"]);
    dbg!(&sbom);
    assert_eq!(
        cyclonedx_component(&sbom, "shared-lib")["licenses"],
        serde_json::json!([{ "license": { "id": "MIT" } }]),
    );
}

#[test]
fn sbom_keeps_a_production_package_metadata_over_a_dev_linked_project_of_its_purl() {
    let tmp = workspace_with_a_linked_and_an_installed_shared_lib(
        "  .:\n    dependencies:\n      z-lib:\n        specifier: npm:shared-lib@1.0.0\n        version: shared-lib@1.0.0\n    devDependencies:\n      a-lib:\n        specifier: workspace:shared-lib@*\n        version: link:packages/shared-lib\n  packages/app: {}\n",
    );

    let sbom = run_installed_sbom(tmp.path(), &["--recursive"]);
    dbg!(&sbom);
    assert_eq!(
        cyclonedx_component(&sbom, "shared-lib")["licenses"],
        serde_json::json!([{ "license": { "id": "ISC" } }]),
    );
}

/// A workspace whose `shared-lib` project is licensed as MIT, next to an
/// installed registry package of the same name and version licensed as ISC.
/// `importers` holds the lockfile entries of the root and of `packages/app`.
fn workspace_with_a_linked_and_an_installed_shared_lib(importers: &str) -> tempfile::TempDir {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let workspace = tmp.path();
    for (dir, manifest) in [
        (".", serde_json::json!({ "name": "root", "version": "1.0.0", "private": true })),
        ("packages/app", serde_json::json!({ "name": "app", "version": "1.0.0" })),
        (
            "packages/shared-lib",
            serde_json::json!({ "name": "shared-lib", "version": "1.0.0", "license": "MIT" }),
        ),
    ] {
        fs::create_dir_all(workspace.join(dir)).expect("create project dir");
        fs::write(workspace.join(dir).join("package.json"), manifest.to_string())
            .expect("write project manifest");
    }
    fs::write(
        workspace.join("pnpm-lock.yaml"),
        format!(
            "lockfileVersion: '9.0'\nimporters:\n{importers}  packages/shared-lib: {{}}\npackages:\n  shared-lib@1.0.0:\n    resolution: {{integrity: {INTEGRITY}}}\nsnapshots:\n  shared-lib@1.0.0: {{}}\n",
        ),
    )
    .expect("write lockfile");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nvirtualStoreType: project\n",
    )
    .expect("write workspace manifest");
    plant_installed_package(workspace, "shared-lib", "ISC");
    tmp
}

/// The `CycloneDX` SBOM of the installed packages, not `--lockfile-only`.
fn run_installed_sbom(workspace: &std::path::Path, extra_args: &[&str]) -> serde_json::Value {
    let mut args = vec!["sbom", "--sbom-format", "cyclonedx"];
    args.extend_from_slice(extra_args);
    let output = pacquet(workspace, args).output().expect("run pacquet sbom");
    assert!(
        output.status.success(),
        "pacquet sbom failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    serde_json::from_slice(&output.stdout).expect("parse SBOM")
}

#[test]
fn filtered_sbom_reads_reachable_workspace_project_lockfiles() {
    let tmp = dedicated_workspace_with_reachable_project();

    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--filter", "project-a"],
    )
    .output()
    .expect("run filtered pacquet sbom");

    assert!(
        output.status.success(),
        "filtered SBOM failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let sbom: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse filtered SBOM");
    let component_names: HashSet<&str> = sbom["components"]
        .as_array()
        .expect("components array")
        .iter()
        .filter_map(|component| component["name"].as_str())
        .collect();
    assert!(component_names.contains("project-b"));
    assert!(component_names.contains("is-positive"));
}

#[test]
fn filtered_sbom_rejects_a_reachable_project_without_a_dedicated_lockfile() {
    let tmp = dedicated_workspace_with_reachable_project();
    fs::remove_file(tmp.path().join("packages/project-b/pnpm-lock.yaml"))
        .expect("remove reachable project lockfile");

    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--filter", "project-a"],
    )
    .output()
    .expect("run filtered pacquet sbom");

    assert!(!output.status.success(), "an incomplete workspace graph must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_SBOM_MISSING_IMPORTERS"), "stderr: {stderr}");
    assert!(stderr.contains("packages/project-b"), "stderr: {stderr}");
}

#[test]
fn sbom_exclude_peers_workspace_sub_packages() {
    let tmp = copy_fixture("with-peer-workspace");
    let parsed = run_sbom_json(tmp.path(), "cyclonedx", &["--exclude-peers"]);
    let components = parsed["components"].as_array().expect("components");
    assert!(
        components
            .iter()
            .any(|comp| comp["name"] == "is-positive"),
    );
    assert!(
        !components
            .iter()
            .any(|comp| comp["name"] == "is-odd"),
        "peer in sub-package should be excluded",
    );
}

#[test]
fn sbom_workspace_link_deps_as_components() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let parsed = run_sbom_json(tmp.path(), "cyclonedx", &[]);
    let components = parsed["components"].as_array().expect("components");
    let names: Vec<&str> = components
        .iter()
        .filter_map(|comp| comp["name"].as_str())
        .collect();
    assert!(names.contains(&"is-positive"), "registry dep should be included");
    assert!(names.contains(&"is-negative"), "registry dep from app-b should be included");
    assert!(names.contains(&"shared-lib"), "workspace link dep should be included as component");
    assert!(names.contains(&"is-odd"), "transitive dep of workspace link should be included");
}

#[test]
fn sbom_workspace_split_produces_multiple_lines() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let output =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run pacquet");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|line| !line.is_empty())
        .collect();
    assert!(
        lines.len() >= 3,
        "workspace with 4 importers should produce at least 3 NDJSON lines (root may be empty), got {}",
        lines.len(),
    );
    for line in &lines {
        let parsed: serde_json::Value = serde_json::from_str(line).expect("valid JSON");
        assert_eq!(parsed["bomFormat"], "CycloneDX");
    }
}

#[test]
fn sbom_workspace_split_out_writes_files() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let out_pattern = tmp.path().join("out/%s.cdx.json");
    let output = pacquet(
        tmp.path(),
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--lockfile-only",
            "--split",
            "--out",
            out_pattern.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run pacquet");
    assert!(output.status.success());
    let out_dir = tmp.path().join("out");
    let files: Vec<String> = fs::read_dir(&out_dir)
        .expect("read output dir")
        .filter_map(|entry| {
            entry
                .ok()
                .map(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .to_string()
                })
        })
        .collect();
    assert!(files.len() >= 3, "should write files for workspace packages, got {files:?}");
}

#[test]
fn sbom_workspace_split_out_percent_v() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let out_pattern = tmp.path().join("out/%s-%v.cdx.json");
    let output = pacquet(
        tmp.path(),
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--lockfile-only",
            "--split",
            "--out",
            out_pattern.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run pacquet");
    assert!(output.status.success());
    let out_dir = tmp.path().join("out");
    let files: Vec<String> = fs::read_dir(&out_dir)
        .expect("read output dir")
        .filter_map(|entry| {
            entry
                .ok()
                .map(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .to_string()
                })
        })
        .collect();
    assert!(
        files
            .iter()
            .any(|file| file.contains("1.0.0")),
        "filenames should contain version: {files:?}",
    );
}

#[test]
fn sbom_workspace_filter_selects_importer() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let output = pacquet(
        tmp.path(),
        ["-F", "app-a", "sbom", "--sbom-format", "cyclonedx", "--lockfile-only"],
    )
    .output()
    .expect("run pacquet");
    assert!(
        output.status.success(),
        "pacquet sbom with filter failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse JSON output");
    let components = parsed["components"].as_array().expect("components");
    let names: Vec<&str> = components
        .iter()
        .filter_map(|comp| comp["name"].as_str())
        .collect();
    assert!(names.contains(&"is-positive"), "app-a dep should be included");
    assert!(!names.contains(&"is-negative"), "app-b dep should be excluded by filter");
}

#[test]
fn sbom_dev_scope_follows_the_projects_in_each_report() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::write(
        tmp.path().join("pnpm-lock.yaml"),
        r"lockfileVersion: '9.0'
importers:
  .: {}
  app-a:
    devDependencies:
      shared: {specifier: 1.0.0, version: 1.0.0}
      shared-lib: {specifier: 'workspace:*', version: 'link:../shared-lib'}
  app-b:
    dependencies:
      shared: {specifier: 1.0.0, version: 1.0.0}
      shared-lib: {specifier: 'workspace:*', version: 'link:../shared-lib'}
  shared-lib:
    dependencies:
      leaf: {specifier: 1.0.0, version: 1.0.0}
snapshots:
  leaf@1.0.0: {}
  shared@1.0.0:
    dependencies:
      trans: 1.0.0
  trans@1.0.0: {}
",
    )
    .unwrap();
    let filtered = run_sbom_json(tmp.path(), "cyclonedx", &["--filter", "app-a"]);
    let prod = run_sbom_json(tmp.path(), "cyclonedx", &["--prod", "--filter", "app-a"]);
    assert_eq!(prod["components"], serde_json::json!([]), "{prod}");
    let merged =
        run_sbom_json(tmp.path(), "cyclonedx", &["--filter", "app-a", "--filter", "app-b"]);
    let linked = merged["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|dep| dep["ref"] == "pkg:npm/shared-lib@0.1.0")
        .unwrap_or_else(|| panic!("missing shared-lib dependencies in {merged}"));
    assert_eq!(linked["dependsOn"], serde_json::json!(["pkg:npm/leaf@1.0.0"]), "{merged}");
    let split =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .assert()
            .success();
    let reports: Vec<_> = serde_json::Deserializer::from_slice(&split.get_output().stdout)
        .into_iter::<serde_json::Value>()
        .collect::<Result<_, _>>()
        .unwrap();
    let report = |name: &str| {
        reports
            .iter()
            .find(|bom| bom["metadata"]["component"]["name"] == name)
            .unwrap()
    };
    for name in ["shared", "trans", "shared-lib", "leaf"] {
        assert_dev_component(&filtered, name);
        assert_dev_component(report("app-a"), name);
        for bom in [report("app-b"), &merged] {
            assert!(cyclonedx_component(bom, name).get("scope").is_none(), "{name} in {bom}");
        }
    }
}

#[test]
fn sbom_dev_scope_does_not_depend_on_the_included_groups() {
    let tmp = copy_fixture("workspace-sbom-populated");
    fs::write(tmp.path().join("app-a/package.json"), r#"{"peerDependencies":{"host":"1.0.0"}}"#)
        .unwrap();
    fs::write(
        tmp.path().join("pnpm-lock.yaml"),
        r"lockfileVersion: '9.0'
importers:
  .: {}
  app-a:
    dependencies:
      plugin: {specifier: 1.0.0, version: 1.0.0(host@1.0.0)}
    devDependencies:
      host: {specifier: 1.0.0, version: 1.0.0}
      tool: {specifier: 1.0.0, version: 1.0.0}
packages:
  host@1.0.0:
    resolution: {integrity: sha512-AAAA}
  plugin@1.0.0:
    resolution: {integrity: sha512-AAAA}
    peerDependencies: {host: '*'}
    peerDependenciesMeta: {host: {optional: true}}
  shared@1.0.0:
    resolution: {integrity: sha512-AAAA}
  tool@1.0.0:
    resolution: {integrity: sha512-AAAA}
snapshots:
  host@1.0.0: {}
  plugin@1.0.0(host@1.0.0):
    dependencies: {shared: 1.0.0}
    optionalDependencies: {host: 1.0.0}
  shared@1.0.0: {}
  tool@1.0.0:
    dependencies: {shared: 1.0.0}
",
    )
    .unwrap();
    for flags in [&[][..], &["--dev"], &["--exclude-peers"]] {
        let args = [&["--filter", "./app-a"], flags].concat();
        let bom = run_sbom_json(tmp.path(), "cyclonedx", &args);
        assert_dev_component(&bom, "host");
        assert_dev_component(&bom, "tool");
        assert!(cyclonedx_component(&bom, "shared").get("scope").is_none(), "{flags:?}: {bom}");
    }
}

#[test]
fn sbom_workspace_link_dep_has_metadata() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let parsed = run_sbom_json(tmp.path(), "cyclonedx", &[]);
    let components = parsed["components"].as_array().expect("components");
    let shared_lib = components
        .iter()
        .find(|comp| comp["name"] == "shared-lib");
    assert!(shared_lib.is_some(), "shared-lib should be a component");
    let shared_lib = shared_lib.unwrap();
    assert_eq!(shared_lib["version"], "0.1.0");
    assert_eq!(shared_lib["purl"], "pkg:npm/shared-lib@0.1.0");
}

#[test]
fn sbom_workspace_spdx_link_deps() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let parsed = run_sbom_json(tmp.path(), "spdx", &[]);
    let packages = parsed["packages"].as_array().expect("packages");
    assert!(
        packages
            .iter()
            .any(|pkg| pkg["name"] == "shared-lib"),
        "shared-lib should be in SPDX packages",
    );
}

fn linked_workspace(projects: &[(&str, Option<&str>)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("pnpm-workspace.yaml"), "packages: ['p/*']").unwrap();
    for &(name, dependency) in projects {
        let dir =
            if name == "root" { tmp.path().to_path_buf() } else { tmp.path().join("p").join(name) };
        fs::create_dir_all(&dir).unwrap();
        let mut manifest = json!({"name": name, "version": "1.0.0"});
        if let Some(dependency) = dependency {
            manifest["dependencies"] = json!({dependency: "workspace:*"});
        }
        fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
    }
    let output =
        pacquet(tmp.path(), ["install", "--offline", "--ignore-scripts"]).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    tmp
}

#[test]
fn sbom_follows_links_to_the_unselected_workspace_root() {
    let tmp = linked_workspace(&[
        ("first", Some("root")),
        ("second", Some("root")),
        ("root", Some("leaf")),
        ("leaf", None),
    ]);
    let cdx = run_sbom_json(tmp.path(), "cyclonedx", &["--filter", "first", "--filter", "second"]);
    dbg!(&cdx);
    let components = cdx["components"].as_array().unwrap();
    assert_eq!(components.len(), 1);
    assert_eq!(components[0]["name"], "leaf");
    let root = "pkg:npm/root@1.0.0";
    let leaf = "pkg:npm/leaf@1.0.0";
    assert_eq!(
        cdx["dependencies"],
        json!([{"ref": leaf, "dependsOn": []}, {"ref": root, "dependsOn": [leaf]}]),
    );
}

#[test]
fn sbom_workspace_cycle_links_back_to_the_filtered_root() {
    let tmp = linked_workspace(&[("first", Some("second")), ("second", Some("first"))]);
    let filter = ["--filter", "first"];
    let spdx = run_sbom_json(tmp.path(), "spdx", &filter);
    dbg!(&spdx);
    let packages = spdx["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 2);
    assert_eq!(packages[0]["name"], "first");
    assert_eq!(packages[1]["name"], "second");
    let first = &packages[0]["SPDXID"];
    let second = &packages[1]["SPDXID"];
    assert_eq!(
        spdx["relationships"],
        json!([
            {"spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": first},
            {"spdxElementId": first, "relationshipType": "DEPENDS_ON", "relatedSpdxElement": second},
            {"spdxElementId": second, "relationshipType": "DEPENDS_ON", "relatedSpdxElement": first},
        ]),
    );

    let cdx = run_sbom_json(tmp.path(), "cyclonedx", &filter);
    dbg!(&cdx);
    let first = "pkg:npm/first@1.0.0";
    let second = "pkg:npm/second@1.0.0";
    assert_eq!(cdx["metadata"]["component"]["bom-ref"], first);
    let components = cdx["components"].as_array().unwrap();
    assert_eq!(components.len(), 1);
    assert_eq!(components[0]["bom-ref"], second);
    assert_eq!(
        cdx["dependencies"],
        json!([{"ref": first, "dependsOn": [second]}, {"ref": second, "dependsOn": [first]}]),
    );
}

#[test]
fn split_sbom_uses_each_project_as_the_root_of_a_workspace_cycle() {
    let tmp = linked_workspace(&[
        ("first", Some("second")),
        ("second", Some("third")),
        ("third", Some("first")),
    ]);
    let output =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .unwrap();
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let names = ["first", "second", "third"];
    assert_eq!(stdout.lines().count(), names.len());
    for (line, root) in stdout.lines().zip(names) {
        let bom: serde_json::Value = serde_json::from_str(line).unwrap();
        dbg!(&bom);
        assert_eq!(bom["metadata"]["component"]["name"], root);
        let components: Vec<_> = bom["components"]
            .as_array()
            .unwrap()
            .iter()
            .map(|component| component["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            components,
            names
                .into_iter()
                .filter(|&name| name != root)
                .collect::<Vec<_>>(),
        );
    }
}

#[test]
fn sbom_workspace_split_each_line_has_correct_root() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let output =
        pacquet(tmp.path(), ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run pacquet");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let boms: Vec<serde_json::Value> = stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(serde_json::from_str)
        .map(|parsed| parsed.expect("valid JSON"))
        .collect();
    let root_names: Vec<&str> = boms
        .iter()
        .filter_map(|bom| bom["metadata"]["component"]["name"].as_str())
        .collect();
    assert!(root_names.contains(&"app-a"), "split should include app-a");
    assert!(root_names.contains(&"app-b"), "split should include app-b");
}

#[test]
fn sbom_workspace_split_from_member_anchors_importers_at_workspace_root() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let member = tmp.path().join("app-a");
    let output =
        pacquet(&member, ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split"])
            .output()
            .expect("run pacquet from workspace member");

    assert!(
        output.status.success(),
        "member sbom failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let boms = output.stdout
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(serde_json::from_slice::<serde_json::Value>)
        .map(|value| value.expect("valid JSON"))
        .collect::<Vec<_>>();
    let root_names = boms
        .iter()
        .filter_map(|bom| bom["metadata"]["component"]["name"].as_str())
        .collect::<Vec<_>>();

    assert!(root_names.contains(&"app-a"), "split should include app-a: {root_names:?}");
    assert!(root_names.contains(&"app-b"), "split should include app-b: {root_names:?}");
    assert!(root_names.contains(&"shared-lib"), "split should include shared-lib: {root_names:?}");
}

#[test]
fn sbom_workspace_from_member_uses_the_workspace_root_component() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let parsed = run_sbom_json(&tmp.path().join("app-a"), "cyclonedx", &[]);

    assert_eq!(parsed["metadata"]["component"]["name"], "workspace-sbom-root");
}

/// `--filter <pkg>...` walks every dependency edge, so a workspace
/// project reachable only through `devDependencies` is covered too.
#[test]
fn sbom_filter_selects_dev_dependency_projects() {
    let tmp = copy_fixture("workspace-sbom-filter-prod");
    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--split", "--filter", "app..."],
    )
    .output()
    .expect("run pacquet");
    assert!(
        output.status.success(),
        "pacquet sbom failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(split_root_names(&String::from_utf8_lossy(&output.stdout)), ["app", "dev-lib"]);
}

/// `--filter-prod <pkg>...` walks production dependencies only, so
/// `dev-lib` (a `devDependencies`-only workspace dependency of `app`)
/// is left out.
#[test]
fn sbom_filter_prod_follows_production_deps_only() {
    let tmp = copy_fixture("workspace-sbom-filter-prod");
    let output = pacquet(
        tmp.path(),
        [
            "sbom",
            "--sbom-format",
            "cyclonedx",
            "--lockfile-only",
            "--split",
            "--filter-prod",
            "app...",
        ],
    )
    .output()
    .expect("run pacquet");
    assert!(
        output.status.success(),
        "pacquet sbom failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(split_root_names(&String::from_utf8_lossy(&output.stdout)), ["app"]);
}

/// Selectors that match no workspace project skip the command entirely:
/// pnpm prints the notice and writes no SBOM, exiting zero.
#[test]
fn sbom_filter_matching_nothing_writes_no_sbom() {
    let tmp = copy_fixture("workspace-sbom-populated");
    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--filter", "no-such-package"],
    )
    .output()
    .expect("run pacquet");
    assert!(output.status.success(), "no match alone must not fail the run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with("No projects matched the filters in"), "stdout:\n{stdout}");
    assert!(!stdout.contains("bomFormat"), "no SBOM should be written:\n{stdout}");
}

/// `--workspace-root` narrows the SBOM to the root project, even though
/// the workspace package patterns don't name it, the root project is
/// always part of the workspace, so the `{<workspace-root>}` selector the
/// flag adds finds it.
#[test]
fn sbom_workspace_root_selects_only_the_root() {
    let tmp = copy_fixture("workspace-sbom-filter-prod");
    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--workspace-root"],
    )
    .output()
    .expect("run pacquet");
    assert!(
        output.status.success(),
        "pacquet sbom failed: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse JSON output");
    assert_eq!(parsed["metadata"]["component"]["name"], "workspace-sbom-filter-prod-root");
    assert!(
        parsed["components"]
            .as_array()
            .expect("components")
            .is_empty(),
        "the root project has no dependencies, so nothing from app / dev-lib may leak in: {}",
        parsed["components"],
    );
}

/// A lockfile with no importer for a selected project is out of date, and
/// walking what is left would under-report the selection's dependencies,
/// so the run fails instead of writing that SBOM.
#[test]
fn sbom_fails_when_the_lockfile_has_no_importer_for_a_selected_project() {
    let tmp = copy_fixture("workspace-sbom-filter-prod");
    let added = tmp.path().join("newpkg");
    fs::create_dir_all(&added).expect("create the added package dir");
    fs::write(added.join("package.json"), r#"{ "name": "newpkg", "version": "1.0.0" }"#)
        .expect("write the added package.json");
    fs::write(
        tmp.path().join("pnpm-workspace.yaml"),
        "packages:\n  - app\n  - dev-lib\n  - newpkg\n",
    )
    .expect("write pnpm-workspace.yaml");

    let output = pacquet(
        tmp.path(),
        ["sbom", "--sbom-format", "cyclonedx", "--lockfile-only", "--filter", "newpkg"],
    )
    .output()
    .expect("run pacquet");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "stdout:\n{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_SBOM_MISSING_IMPORTERS"), "stderr:\n{stderr}");
    assert!(stderr.contains("newpkg"), "the error should name the missing project:\n{stderr}");
    assert!(!stdout.contains("bomFormat"), "no SBOM may be written for an out-of-date lockfile");
}
