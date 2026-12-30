use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};
#[cfg(unix)]
use std::{
    ffi::OsStr,
    os::unix::{
        ffi::OsStrExt,
        fs::symlink,
    },
};

use pnpm_config::{
    Config,
    NodeLinker,
};
use pnpm_lockfile::{
    IntegrityTarget,
    Lockfile,
    LockfileFormat,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    TarballResolution,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_workspace::Project;
use serde_json::json;

use super::{
    ProjectInfo,
    SelectedProject,
    cannot_deploy_error,
    index_projects,
    lockfile::{
        ConvertCtx,
        DeployFiles,
        create_deploy_files,
    },
    path_compare::ProjectPathKey,
    resolution::{
        convert_package_key,
        convert_package_metadata,
        create_file_url_key,
    },
    target::{
        apply_deploy_hook,
        write_deploy_files,
    },
    workspace_manifest::DeployWorkspaceSettings,
};
#[cfg(windows)]
use super::{
    path_compare::{
        is_ancestor_path,
        is_child_path,
        same_path,
    },
    target::validate_deploy_target,
};
use crate::cli_args::deploy::{
    install::create_deploy_install_config,
    resolution::split_local_payload,
};

#[test]
fn split_local_payload_preserves_parentheses_in_path_before_peer_suffix() {
    assert_eq!(
        split_local_payload("../local(foo)/pkg(peer@1.0.0)"),
        ("../local(foo)/pkg", "(peer@1.0.0)"),
    );
}

#[test]
fn split_local_payload_preserves_parentheses_in_path_before_patch_suffix() {
    assert_eq!(
        split_local_payload("../local(foo)/pkg(patch_hash=abc)(peer@1.0.0)"),
        ("../local(foo)/pkg", "(patch_hash=abc)(peer@1.0.0)"),
    );
}

#[test]
fn hoisted_deploy_install_config_preserves_lockfile_setting() {
    let deploy_dir = Path::new("deploy");
    let mut base_config = Config::new();
    base_config.lockfile = true;

    let deploy_config = create_deploy_install_config(&base_config, deploy_dir, NodeLinker::Hoisted);
    assert!(deploy_config.lockfile);
    assert_eq!(deploy_config.node_linker, NodeLinker::Hoisted);

    base_config.lockfile = false;
    let deploy_config = create_deploy_install_config(&base_config, deploy_dir, NodeLinker::Hoisted);
    assert!(!deploy_config.lockfile);
}

#[test]
fn convert_package_metadata_rebases_file_tarball_resolution_to_deploy_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lockfile_dir = tmp.path().join("workspace");
    let deploy_dir = lockfile_dir.join("deploy");
    let deployed_project_root = lockfile_dir.join("packages/app");
    let projects_by_path = HashMap::new();
    let metadata = PackageMetadata {
        specifiers: None,
        resolution: LockfileResolution::Tarball(TarballResolution {
            tarball: "file:vendor/pkg.tgz".to_string(),
            integrity: Some(
                "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                    .parse()
                    .expect("parse integrity"),
            ),
            revision: None,
            git_hosted: None,
            path: None,
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
    };
    let ctx = ConvertCtx {
        projects_by_path: &projects_by_path,
        deploy_dir: &deploy_dir,
        lockfile_dir: &lockfile_dir,
        deployed_project_root: &deployed_project_root,
        references: crate::cli_args::deploy::lockfile::ReferenceLocation::Workspace,
    };

    let converted = convert_package_metadata(&metadata, &ctx);

    match converted.resolution {
        LockfileResolution::Tarball(resolution) => {
            assert_eq!(resolution.tarball, "file:../vendor/pkg.tgz");
        }
        other => panic!("expected tarball resolution, got {other:?}"),
    }
}

#[test]
fn convert_package_key_preserves_local_tarball_name() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let lockfile_dir = tmp.path().join("workspace");
    let deploy_dir = lockfile_dir.join("deploy");
    let deployed_project_root = lockfile_dir.join("packages/app");
    let projects_by_path = HashMap::new();
    let ctx = ConvertCtx {
        projects_by_path: &projects_by_path,
        deploy_dir: &deploy_dir,
        lockfile_dir: &lockfile_dir,
        deployed_project_root: &deployed_project_root,
        references: crate::cli_args::deploy::lockfile::ReferenceLocation::Workspace,
    };
    let key: PackageKey =
        "tar-pkg@file:vendor/tar-pkg-1.0.0.tgz".parse().expect("parse package key");

    let converted = convert_package_key(&key, &ctx).expect("convert package key");

    assert_eq!(
        converted.name.to_string(),
        "tar-pkg",
        "the tarball's package name must be kept, not the tarball filename",
    );
}

#[test]
fn create_file_url_key_prefers_workspace_project_name() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let project_root = tmp.path().join("workspace/packages/local-pkg");
    let resolved_path = project_root.join("../local-pkg");
    let mut projects_by_path = HashMap::new();
    projects_by_path.insert(
        ProjectPathKey::new(&project_root),
        ProjectInfo {
            root_dir: project_root.clone(),
            linked_publish_dir: None,
            name: Some("workspace-name".to_string()),
            has_bin: false,
            peer_set: pnpm_resolving_deps_resolver::PeerSet::default(),
        },
    );
    let lockfile_name = "lockfile-name".parse().expect("parse package name");

    let key = create_file_url_key(&resolved_path, "", &projects_by_path, Some(&lockfile_name))
        .expect("create file URL key");

    assert_eq!(key.name.to_string(), "workspace-name");
}

#[cfg(unix)]
#[test]
fn index_projects_keeps_the_first_project_per_lossy_root() {
    // Both roots print as `a\u{FFFD}`, so they share a comparison key while
    // staying distinct paths.
    assert_first_project_wins(&[
        workspace_project("first", PathBuf::from(OsStr::from_bytes(b"/workspace/packages/a\xff"))),
        workspace_project("second", PathBuf::from(OsStr::from_bytes(b"/workspace/packages/a\xfe"))),
    ]);
}

#[cfg(windows)]
#[test]
fn index_projects_keeps_the_first_project_per_case_variant_root() {
    assert_first_project_wins(&[
        workspace_project("first", PathBuf::from(r"C:\Workspace\Packages\Lib")),
        workspace_project("second", PathBuf::from(r"c:\workspace\packages\lib")),
    ]);
}

fn workspace_project(name: &str, root_dir: PathBuf) -> Project {
    let manifest =
        PackageManifest::from_value(root_dir.join("package.json"), json!({ "name": name }));
    Project { root_dir, manifest, dependency_manifest: None }
}

/// The two projects must have distinct roots that share one comparison key.
fn assert_first_project_wins(projects: &[Project; 2]) {
    assert_ne!(projects[0].root_dir, projects[1].root_dir, "the roots must be distinct paths");

    let index = index_projects(projects);

    assert_eq!(index.len(), 1, "comparison-equal roots share one entry");
    let project = index
        .get(&ProjectPathKey::new(&projects[1].root_dir))
        .expect("indexed project");
    assert_eq!(project.name.as_deref(), Some("first"), "the first discovered project wins");
}

fn minimal_deploy_files() -> DeployFiles {
    DeployFiles {
        manifest: json!({ "name": "app" }),
        lockfile: serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse lockfile"),
        workspace_manifest: None,
        workspace_config: DeployWorkspaceSettings::from_config(&Config::default()),
    }
}

#[cfg(unix)]
#[test]
fn write_deploy_files_replaces_lockfile_symlink() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let deploy_dir = tmp.path().join("deploy");
    std::fs::create_dir(&deploy_dir).expect("create deploy dir");
    let outside = tmp.path().join("outside-lockfile-target");
    std::fs::write(&outside, "do not overwrite\n").expect("write outside target");
    let lockfile_path = deploy_dir.join(Lockfile::FILE_NAME);
    symlink(&outside, &lockfile_path).expect("seed lockfile symlink");

    write_deploy_files(&deploy_dir, &minimal_deploy_files()).expect("write deploy files");

    assert_eq!(
        std::fs::read_to_string(&outside).expect("read outside target"),
        "do not overwrite\n",
    );
    let metadata = std::fs::symlink_metadata(&lockfile_path).expect("read lockfile metadata");
    assert!(!metadata.file_type().is_symlink(), "lockfile symlink should be replaced");
    let deployed = std::fs::read_to_string(&lockfile_path).expect("read deployed lockfile");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&deployed).unwrap(),
        serde_json::json!({"lockfileVersion": "9.0"}),
    );
}

#[test]
fn write_deploy_files_removes_copied_alternate_manifests() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let deploy_dir = tmp.path().join("deploy");
    std::fs::create_dir(&deploy_dir).expect("create deploy dir");
    for basename in ["package.yaml", "package.json5"] {
        std::fs::write(deploy_dir.join(basename), "stale\n").expect("write alternate manifest");
    }

    write_deploy_files(&deploy_dir, &minimal_deploy_files()).expect("write deploy files");

    assert_eq!(
        std::fs::read_to_string(deploy_dir.join("package.json")).expect("read deployed manifest"),
        "{\n  \"name\": \"app\"\n}\n",
    );
    for basename in ["package.yaml", "package.json5"] {
        assert!(!deploy_dir.join(basename).exists(), "{basename} should be removed");
    }
}

#[test]
fn write_deploy_files_keeps_directories_and_links_named_like_alternate_manifests() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let deploy_dir = tmp.path().join("deploy");
    let included = deploy_dir.join("package.yaml");
    std::fs::create_dir_all(&included).expect("create included directory");
    std::fs::write(included.join("keep.txt"), "keep\n").expect("write included file");
    let link = deploy_dir.join("package.json5");
    pnpm_fs::symlink_dir(&included, &link).expect("link to included directory");

    write_deploy_files(&deploy_dir, &minimal_deploy_files()).expect("write deploy files");

    for dir in [&included, &link] {
        let content = std::fs::read_to_string(dir.join("keep.txt")).expect("read included file");
        assert_eq!(content, "keep\n", "{} should be kept", dir.display());
    }
    assert!(deploy_dir.join("package.json").exists(), "deployed manifest should be written");
}

#[cfg(unix)]
#[test]
fn write_deploy_files_unlinks_an_alternate_manifest_symlink_without_following_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let deploy_dir = tmp.path().join("deploy");
    std::fs::create_dir(&deploy_dir).expect("create deploy dir");
    let outside = tmp.path().join("outside.json5");
    std::fs::write(&outside, "keep\n").expect("write outside file");
    let link = deploy_dir.join("package.json5");
    symlink(&outside, &link).expect("seed alternate manifest symlink");

    write_deploy_files(&deploy_dir, &minimal_deploy_files()).expect("write deploy files");

    assert!(link.symlink_metadata().is_err(), "alternate manifest symlink should be removed");
    assert_eq!(std::fs::read_to_string(&outside).expect("read outside file"), "keep\n");
}

#[test]
fn cannot_deploy_error_checks_alternate_manifests_for_deploy_script() {
    let tmp = tempfile::tempdir().expect("tempdir");
    for (basename, body) in [
        ("package.yaml", "scripts:\n  deploy: echo hi\n"),
        ("package.json5", "{scripts: {deploy: 'echo hi'}}"),
    ] {
        let dir = tmp.path().join(basename);
        std::fs::create_dir(&dir).expect("create project dir");
        std::fs::write(dir.join(basename), body).expect("write manifest");
        let report = cannot_deploy_error(&dir);
        assert_eq!(
            report
                .help()
                .map(|help| help.to_string())
                .as_deref(),
            Some(r#"Maybe you wanted to invoke "pnpm run deploy""#),
            "missing deploy script hint for {basename}",
        );
    }
}

#[cfg(windows)]
#[test]
fn windows_path_comparison_matches_case_variants() {
    assert!(same_path(Path::new(r"C:\Workspace"), Path::new(r"c:\workspace")));
    assert!(is_child_path(Path::new(r"c:\workspace\out"), Path::new(r"C:\Workspace"),));
    assert!(is_ancestor_path(Path::new(r"c:\workspace"), Path::new(r"C:\Workspace\packages\app"),));
}

#[cfg(windows)]
#[test]
fn windows_case_variant_workspace_root_is_rejected_as_deploy_target() {
    let err = validate_deploy_target(
        Path::new(r"c:\workspace"),
        Path::new(r"C:\Workspace"),
        Path::new(r"C:\Workspace\packages\app"),
        Path::new(r"C:\Workspace"),
        true,
    )
    .expect_err("case-variant workspace root must be rejected");
    assert!(err.to_string().contains("target is the workspace root"));
}

#[test]
fn deploy_normalizes_registry_specifiers_and_preserves_snapshot_references() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let references = json!({
        "plain": "1.0.0",
        "peer": "1.0.0(react-dom@19.0.0(react@19.0.0))(react@19.0.0)",
        "patched": "1.0.0(patch_hash=abc)(react@19.0.0)",
        "alias": "@scope/pkg@1.0.0(react@19.0.0)",
        "tarball": "https://example.com/pkg.tgz",
        "opaque": "https://example.com/pkg.tgz(peer@1.0.0)",
        "registry": "private:1.0.0(react@19.0.0)",
        "runtime": "runtime:24.0.0",
    });
    let specifiers = json!({
        "plain": "1.0.0",
        "peer": "1.0.0",
        "patched": "1.0.0",
        "alias": "npm:@scope/pkg@1.0.0",
        "tarball": "https://example.com/pkg.tgz",
        "opaque": "https://example.com/pkg.tgz(peer@1.0.0)",
        "registry": "private:1.0.0(react@19.0.0)",
        "runtime": "runtime:24.0.0",
    });
    for field in ["dependencies", "devDependencies", "optionalDependencies"] {
        let dependencies = references
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, version)| (name.clone(), json!({ "specifier": "*", "version": version })))
            .collect::<serde_json::Map<_, _>>();
        let lockfile: Lockfile = serde_json::from_value(json!({
            "lockfileVersion": "9.0",
            "importers": { ".": { field: dependencies } },
            "snapshots": { "peer@1.0.0(react-dom@19.0.0(react@19.0.0))(react@19.0.0)": {} },
        }))
        .unwrap();
        let selected = SelectedProject {
            other_merge_projects: Vec::new(),
            project: Project {
                root_dir: tmp.path().to_path_buf(),
                manifest: PackageManifest::from_value(
                    tmp.path().join("package.json"),
                    json!({ "name": "app", field: references }),
                ),
                dependency_manifest: None,
            },
            projects_by_path: HashMap::new(),
            workspace_projects: Vec::new(),
            workspace_packages: HashMap::new(),
        };
        let config = Config { lockfile_format: LockfileFormat::V9, ..Default::default() };
        let result = create_deploy_files(
            &lockfile,
            &selected,
            ".",
            tmp.path(),
            &tmp.path().join("out"),
            &config,
            &[DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional],
        )
        .unwrap();
        assert_eq!(result.manifest[field], specifiers);
        let importer = serde_json::to_value(&result.lockfile.importers["."]).unwrap();
        for (name, reference) in references.as_object().unwrap() {
            assert_eq!(importer[field][name]["version"], *reference);
            assert_eq!(importer[field][name]["specifier"], specifiers[name]);
        }
        assert_eq!(result.lockfile.snapshots, lockfile.snapshots);
    }
}

fn deploy_copied_dependency(
    dependencies: &serde_json::Value,
) -> (tempfile::TempDir, serde_json::Value) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let deploy_dir = tmp.path().join("deployed");
    std::fs::create_dir_all(deploy_dir.join("copied")).expect("create deployed copy");
    std::fs::write(
        deploy_dir.join("package.json"),
        json!({ "name": "app", "dependencies": dependencies }).to_string(),
    )
    .expect("write deployed manifest");

    apply_deploy_hook(&deploy_dir, &tmp.path().join("packages/app")).expect("apply deploy hook");

    let manifest = std::fs::read_to_string(deploy_dir.join("package.json")).expect("read manifest");
    (tmp, serde_json::from_str::<serde_json::Value>(&manifest).expect("parse manifest")["dependencies"].clone())
}

#[test]
fn legacy_deploy_hook_keeps_a_specifier_that_already_names_the_copy() {
    let (_tmp, dependencies) = deploy_copied_dependency(&json!({
        "kept": "file:./copied",
        "detour": "file:../app/copied",
        "outside": "file:../../local/dep",
    }));
    assert_eq!(
        dependencies,
        json!({ "kept": "file:./copied", "detour": "file:copied", "outside": "file:../local/dep" }),
    );
}

#[test]
fn legacy_deploy_hook_rebases_workspace_paths() {
    let (_tmp, dependencies) = deploy_copied_dependency(&json!({
        "kept": "workspace:./copied",
        "outside": "workspace:../lib",
        "range": "workspace:*",
    }));
    dbg!(&dependencies);
    assert_eq!(
        dependencies,
        json!({ "kept": "workspace:./copied", "outside": "workspace:../packages/lib", "range": "workspace:*" }),
    );
}

#[cfg(windows)]
#[test]
fn legacy_deploy_hook_keeps_naming_the_copy_through_a_case_variant_project_dir() {
    let (_tmp, dependencies) = deploy_copied_dependency(&json!({ "detour": "file:../APP/copied" }));
    assert_eq!(dependencies, json!({ "detour": "file:copied" }));
}

#[test]
fn deploy_preserves_metadata_only_peers_in_an_excluded_group() {
    let tmp = tempfile::tempdir().unwrap();
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "importers": { ".": {
            "dependencies": { "peer": { "specifier": "1.0.0", "version": "1.0.0" } },
        } },
        "snapshots": { "peer@1.0.0": {} },
    }))
    .unwrap();
    let selected = SelectedProject {
        other_merge_projects: Vec::new(),
        project: Project {
            root_dir: tmp.path().to_path_buf(),
            manifest: PackageManifest::from_value(
                tmp.path().join("package.json"),
                json!({
                    "name": "app", "peerDependenciesMeta": { "peer": { "optional": true } },
                }),
            ),
            dependency_manifest: None,
        },
        projects_by_path: HashMap::new(),
        workspace_projects: Vec::new(),
        workspace_packages: HashMap::new(),
    };
    let result = create_deploy_files(
        &lockfile,
        &selected,
        ".",
        tmp.path(),
        &tmp.path().join("out"),
        &Config::default(),
        &[DependencyGroup::Dev],
    )
    .unwrap();
    assert_eq!(result.manifest["dependencies"], json!({"peer": "1.0.0"}));
    assert!(
        result.lockfile.snapshots
            .unwrap()
            .contains_key(&"peer@1.0.0".parse().unwrap()),
    );
}

#[test]
fn deploy_workspace_settings_omits_default_lockfile_format_and_tarball_url() {
    let settings = DeployWorkspaceSettings::from_config(&Config::default());
    let manifest = settings.to_workspace_manifest().expect("build workspace manifest");

    assert!(!manifest.contains_key("lockfile"));
    assert!(!manifest.contains_key("lockfileIncludeTarballUrl"));
    assert_eq!(manifest.get("addMissingPeerTypes"), Some(&json!(true)));
}

#[test]
fn deploy_workspace_settings_preserves_disabled_add_missing_peer_types() {
    let source_config = Config { add_missing_peer_types: false, ..Default::default() };

    let settings = DeployWorkspaceSettings::from_config(&source_config);
    let manifest = settings.to_workspace_manifest().expect("build workspace manifest");

    assert_eq!(manifest.get("addMissingPeerTypes"), Some(&json!(false)));

    let mut target_config = Config::default();
    settings.apply_to_config(&mut target_config, Path::new("deploy").to_path_buf());
    assert!(!target_config.add_missing_peer_types);
}

#[test]
fn deploy_workspace_settings_preserves_tarball_url_and_integrity_target() {
    let source_config = Config {
        lockfile_format: LockfileFormat::V13,
        lockfile_include_tarball_url: true,
        lockfile_integrity_target: IntegrityTarget::Tar,
        ..Default::default()
    };

    let settings = DeployWorkspaceSettings::from_config(&source_config);
    let manifest = settings.to_workspace_manifest().expect("build workspace manifest");

    assert_eq!(
        manifest.get("lockfile"),
        Some(&json!({
            "integrityTarget": "tar",
        })),
    );
    assert_eq!(manifest.get("lockfileIncludeTarballUrl"), Some(&json!(true)));
    // The v13 format records these, so the deployed workspace pins them.
    assert_eq!(manifest.get("autoDedupe"), Some(&json!(false)));
    assert_eq!(manifest.get("linkWorkspacePackages"), Some(&json!(false)));

    let mut target_config = Config::default();
    settings.apply_to_config(&mut target_config, Path::new("deploy").to_path_buf());
    assert_eq!(target_config.lockfile_format, LockfileFormat::V13);
    assert!(target_config.lockfile_include_tarball_url);
    assert_eq!(target_config.lockfile_integrity_target, IntegrityTarget::Tar);

    let mut deploy_lockfile: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse lockfile");
    settings.apply_to_lockfile(&mut deploy_lockfile);
    assert_eq!(deploy_lockfile.lockfile_version, LockfileFormat::V13.version());
}

/// Deploying turns `link:packages/lib` and `file:packages/lib` into the same
/// reference, so `lib` cannot tell the two `consumer` snapshots apart.
#[test]
fn deploy_keeps_the_peer_context_when_a_linked_and_an_injected_provider_merge() {
    let tmp = tempfile::tempdir().unwrap();
    let absolute_path = tmp.path().join("packages/lib");
    let absolute_path = absolute_path
        .to_str()
        .unwrap()
        .replace('\\', "/");
    for injected_path in ["packages/lib", "./packages/lib", &absolute_path] {
        assert_deploy_keeps_peer_contexts(tmp.path(), injected_path);
    }
}

fn assert_deploy_keeps_peer_contexts(workspace_dir: &Path, injected_path: &str) {
    let lib = format!("file:{injected_path}");
    let registry = |peers: serde_json::Value| json!({ "resolution": { "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==" }, "peerDependencies": peers });
    let importer = |consumer: &str| json!({ "dependencies": { "consumer": { "specifier": "1.0.0", "version": consumer } } });
    let linked = "1.0.0(adapter@1.0.0(base@1.0.0))(lib@packages+lib)";
    let injected = &format!("1.0.0(adapter@1.0.0(base@2.0.0))(lib@{lib})");
    let lockfile: Lockfile = serde_json::from_value(json!({
        "lockfileVersion": "13.0",
        "importers": {
            "packages/linked": importer(linked),
            "packages/injected": importer(injected),
            "packages/lib": {},
        },
        "packages": {
            "adapter@1.0.0": registry(json!({ "base": "*" })),
            "base@1.0.0": registry(json!({})),
            "base@2.0.0": registry(json!({})),
            "consumer@1.0.0": registry(json!({ "adapter": "*", "lib": "*" })),
            (format!("lib@{lib}")): { "resolution": { "type": "directory", "directory": injected_path } },
        },
        "snapshots": {
            "adapter@1.0.0(base@1.0.0)": { "dependencies": { "base": "1.0.0" } },
            "adapter@1.0.0(base@2.0.0)": { "dependencies": { "base": "2.0.0" } },
            "base@1.0.0": {},
            "base@2.0.0": {},
            (format!("consumer@{linked}")): { "dependencies": {
                "adapter": "1.0.0(base@1.0.0)", "lib": "link:packages/lib",
            } },
            (format!("consumer@{injected}")): { "dependencies": {
                "adapter": "1.0.0(base@2.0.0)", "lib": lib,
            } },
            (format!("lib@{lib}")): {},
        },
    }))
    .unwrap();

    for (project, base) in [("linked", "base@1.0.0"), ("injected", "base@2.0.0")] {
        let root_dir = workspace_dir.join("packages").join(project);
        let manifest = json!({ "name": project, "dependencies": { "consumer": "1.0.0" } });
        let selected = SelectedProject {
            other_merge_projects: Vec::new(),
            project: Project {
                manifest: PackageManifest::from_value(root_dir.join("package.json"), manifest),
                root_dir,
                dependency_manifest: None,
            },
            projects_by_path: HashMap::new(),
            workspace_projects: Vec::new(),
            workspace_packages: HashMap::new(),
        };
        let deployed = create_deploy_files(
            &lockfile,
            &selected,
            &format!("packages/{project}"),
            workspace_dir,
            &workspace_dir.join("out"),
            &Config::default(),
            &[DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional],
        )
        .unwrap();
        let bases: Vec<_> = deployed.lockfile.snapshots
            .unwrap()
            .into_keys()
            .map(|key| key.to_string())
            .filter(|key| key.starts_with("base@"))
            .collect();
        assert_eq!(bases, [base], "{project} with {lib}");
    }
}

#[test]
fn cannot_deploy_error_recognizes_a_deploy_script_in_any_manifest_format() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(basename),
            r#"{"name":"app","scripts":{"deploy":"echo deploy"}}"#,
        )
        .unwrap();
        let report = super::cannot_deploy_error(dir.path());
        assert_eq!(
            report
                .help()
                .map(|help| help.to_string())
                .as_deref(),
            Some(r#"Maybe you wanted to invoke "pnpm run deploy""#),
            "{basename}",
        );
    }
}
