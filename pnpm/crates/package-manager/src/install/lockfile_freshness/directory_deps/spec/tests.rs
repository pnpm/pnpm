use super::{
    super::{
        ProjectManifestsByDir,
        outside_publishers::OutsidePublishers,
    },
    SpecDirs,
};
use std::path::{
    Path,
    PathBuf,
};

/// No project manifest is loaded, so every target is read from disk.
fn dirs<'a>(workspace_root: &'a Path, lockfile_dir: &'a Path) -> SpecDirs<'a> {
    static NO_MANIFESTS: std::sync::LazyLock<ProjectManifestsByDir<'static>> =
        std::sync::LazyLock::new(ProjectManifestsByDir::new);
    SpecDirs {
        workspace_root,
        lockfile_dir,
        manifests_by_dir: &NO_MANIFESTS,
        outside_publishers: Box::leak(Box::default()),
        canonical_paths: Box::leak(Box::default()),
        registries: Box::leak(Box::default()),
    }
}

#[test]
fn workspace_range_validates_file_snapshot_target() {
    let temp = tempfile::tempdir().unwrap();
    let workspace_root = temp.path().to_path_buf();
    let lockfile_dir = workspace_root.clone();
    let local_dep_dir = workspace_root.join("packages/foo");

    let registry_dep: pnpm_lockfile::SnapshotDepRef = "1.0.0".parse().unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &registry_dep,
    ));

    let valid_pkg_dir = workspace_root.join("packages/pkg");
    std::fs::create_dir_all(&valid_pkg_dir).unwrap();
    std::fs::write(valid_pkg_dir.join("package.json"), r#"{"name":"pkg","version":"1.2.3"}"#)
        .unwrap();

    let file_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/pkg".parse().unwrap();
    assert!(local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &file_dep,
    ));

    std::fs::write(valid_pkg_dir.join("package.json"), r#"{"name":"other","version":"1.2.3"}"#)
        .unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &file_dep,
    ));

    std::fs::write(valid_pkg_dir.join("package.json"), r#"{"name":"pkg","version":"2.0.0"}"#)
        .unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &file_dep,
    ));

    let outside_temp = tempfile::tempdir().unwrap();
    let outside_pkg_dir = outside_temp.path().join("pkg");
    std::fs::create_dir_all(&outside_pkg_dir).unwrap();
    std::fs::write(outside_pkg_dir.join("package.json"), r#"{"name":"pkg","version":"1.2.3"}"#)
        .unwrap();

    let outside_dep: pnpm_lockfile::SnapshotDepRef = "file:../../outside/pkg".parse().unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &outside_dep,
    ));

    let symlink_pkg_dir = workspace_root.join("packages/symlink-pkg");
    std::fs::create_dir_all(&symlink_pkg_dir).unwrap();
    std::fs::write(valid_pkg_dir.join("package.json"), r#"{"name":"pkg","version":"1.2.3"}"#)
        .unwrap();
    let symlink_manifest = symlink_pkg_dir.join("package.json");
    #[cfg(unix)]
    std::os::unix::fs::symlink(valid_pkg_dir.join("package.json"), &symlink_manifest).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(valid_pkg_dir.join("package.json"), &symlink_manifest)
        .unwrap();
    let symlink_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/symlink-pkg".parse().unwrap();
    assert!(local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &symlink_dep,
    ));

    std::fs::remove_file(&symlink_manifest).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside_pkg_dir.join("package.json"), &symlink_manifest).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(outside_pkg_dir.join("package.json"), &symlink_manifest)
        .unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &symlink_dep,
    ));
}

#[test]
fn manifest_with_utf8_bom_satisfies_workspace_spec() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace_root = fixture.path().to_path_buf();
    let lockfile_dir = workspace_root.clone();
    let local_dep_dir = workspace_root.join("packages/consumer");
    let bom_pkg_dir = workspace_root.join("packages/bom-pkg");
    std::fs::create_dir_all(&bom_pkg_dir).unwrap();
    std::fs::write(
        bom_pkg_dir.join("package.json"),
        format!("\u{feff}{}", r#"{"name":"pkg","version":"1.2.3"}"#),
    )
    .unwrap();
    let bom_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/bom-pkg".parse().unwrap();
    assert!(local_spec_satisfies(
        &dirs(&workspace_root, &lockfile_dir),
        &local_dep_dir,
        "pkg",
        "workspace:^1.0.0",
        &bom_dep,
    ));
}

#[test]
fn workspace_range_reads_a_loaded_manifest_before_the_disk() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace_root = fixture.path().to_path_buf();
    let target_dir = workspace_root.join("packages/pkg");
    std::fs::create_dir_all(&target_dir).unwrap();
    let manifest = pnpm_package_manifest::PackageManifest::from_value(
        target_dir.join("package.json"),
        serde_json::json!({ "name": "pkg", "version": "1.2.3" }),
    );
    let manifests_by_dir = ProjectManifestsByDir::from([(target_dir, &manifest)]);
    let dirs = SpecDirs {
        workspace_root: &workspace_root,
        lockfile_dir: &workspace_root,
        manifests_by_dir: &manifests_by_dir,
        outside_publishers: Box::leak(Box::default()),
        canonical_paths: Box::leak(Box::default()),
        registries: Box::leak(Box::default()),
    };
    let local_dep_dir = workspace_root.join("packages/consumer");

    for (spec, lockfile_dep) in
        [("workspace:*", "file:packages/pkg"), ("workspace:^1.0.0", "link:packages/pkg")]
    {
        let lockfile_dep: pnpm_lockfile::SnapshotDepRef = lockfile_dep.parse().unwrap();
        assert!(
            local_spec_satisfies(&dirs, &local_dep_dir, "pkg", spec, &lockfile_dep),
            "{spec} against {lockfile_dep:?} with no package.json on disk",
        );
    }
    let file_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/pkg".parse().unwrap();
    assert!(!local_spec_satisfies(&dirs, &local_dep_dir, "pkg", "workspace:^2.0.0", &file_dep));
}

fn loaded_link_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let fixture = tempfile::tempdir().unwrap();
    let workspace_root = fixture.path().join("workspace");
    let outside = fixture.path().join("outside");
    std::fs::create_dir_all(workspace_root.join("packages")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("package.json"), r#"{"name":"pkg","version":"1.2.3"}"#).unwrap();
    (fixture, workspace_root, outside)
}

fn loaded_target_satisfies(workspace_root: &Path, target_dir: PathBuf) -> bool {
    let manifest = pnpm_package_manifest::PackageManifest::from_value(
        target_dir.join("package.json"),
        serde_json::json!({ "name": "pkg", "version": "1.2.3" }),
    );
    let manifests_by_dir = ProjectManifestsByDir::from([(target_dir, &manifest)]);
    let dirs = SpecDirs {
        workspace_root,
        lockfile_dir: workspace_root,
        manifests_by_dir: &manifests_by_dir,
        outside_publishers: Box::leak(Box::default()),
        canonical_paths: Box::leak(Box::default()),
        registries: Box::leak(Box::default()),
    };
    let file_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/pkg".parse().unwrap();
    local_spec_satisfies(
        &dirs,
        &workspace_root.join("packages/consumer"),
        "pkg",
        "workspace:*",
        &file_dep,
    )
}

#[test]
fn a_loaded_project_linking_outside_the_workspace_is_trusted() {
    let (_fixture, workspace_root, outside) = loaded_link_fixture();
    let target_dir = workspace_root.join("packages/pkg");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &target_dir).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside, &target_dir).unwrap();
    assert!(loaded_target_satisfies(&workspace_root, target_dir));
}

fn link_file(original: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(original, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(original, link).unwrap();
}

#[test]
fn a_loaded_project_whose_manifest_file_links_outside_the_workspace_is_not_trusted() {
    for basename in pnpm_package_manifest::PROJECT_MANIFEST_BASENAMES {
        let (_fixture, workspace_root, outside) = loaded_link_fixture();
        let target_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&target_dir).unwrap();
        assert!(loaded_target_satisfies(&workspace_root, target_dir.clone()), "no {basename}");
        link_file(&outside.join("package.json"), &target_dir.join(basename));
        assert!(!loaded_target_satisfies(&workspace_root, target_dir), "{basename}");
    }
}

#[test]
fn a_loaded_project_is_held_to_its_first_manifest_file_only() {
    let (_fixture, workspace_root, outside) = loaded_link_fixture();
    let target_dir = workspace_root.join("packages/pkg");
    std::fs::create_dir_all(&target_dir).unwrap();
    std::fs::write(target_dir.join("package.json"), r#"{"name":"pkg","version":"1.2.3"}"#).unwrap();
    link_file(&outside.join("package.json"), &target_dir.join("package.yaml"));
    assert!(loaded_target_satisfies(&workspace_root, target_dir));
}

fn yaml_and_json5_manifests(version: &str) -> [(&'static str, String); 2] {
    [
        ("package.yaml", format!("name: pkg\nversion: {version}\n")),
        ("package.json5", format!("{{name: 'pkg', version: '{version}'}}")),
    ]
}

#[test]
fn a_workspace_range_reads_a_yaml_or_json5_target_from_disk() {
    for (basename, text) in yaml_and_json5_manifests("1.2.3") {
        let fixture = tempfile::tempdir().unwrap();
        let workspace_root = fixture.path().to_path_buf();
        let project_dir = workspace_root.join("packages/app");
        let target_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join(basename), text).unwrap();
        let dirs = dirs(&workspace_root, &workspace_root);
        let satisfies =
            |spec| super::importer_link_satisfies(&dirs, &project_dir, "pkg", spec, "../pkg");

        assert!(satisfies("workspace:^1.0.0"), "{basename}");
        assert!(!satisfies("workspace:^2.0.0"), "{basename}");

        std::fs::write(target_dir.join("package.json"), r#"{"name":"pkg","version":"3.0.0"}"#)
            .unwrap();
        assert!(satisfies("workspace:^3.0.0"), "package.json beside {basename}");
    }
}

#[test]
fn a_manifest_link_that_leads_nowhere_is_passed_over() {
    for dangling in ["package.json", "package.json5"] {
        let fixture = tempfile::tempdir().unwrap();
        let workspace_root = fixture.path().to_path_buf();
        let project_dir = workspace_root.join("packages/app");
        let target_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        link_file(&workspace_root.join("missing"), &target_dir.join(dangling));
        std::fs::write(target_dir.join("package.yaml"), "name: pkg\nversion: 1.2.3\n").unwrap();

        assert!(
            super::importer_link_satisfies(
                &dirs(&workspace_root, &workspace_root),
                &project_dir,
                "pkg",
                "workspace:^1.0.0",
                "../pkg",
            ),
            "{dangling}",
        );
    }
}

/// A link loop is not passed over as a link that leads nowhere is: the check
/// cannot tell where it leads.
#[test]
fn a_manifest_link_that_cannot_be_resolved_fails_the_target() {
    let (_fixture, workspace_root, _outside) = loaded_link_fixture();
    let project_dir = workspace_root.join("packages/app");
    let target_dir = workspace_root.join("packages/pkg");
    std::fs::create_dir_all(&project_dir).unwrap();
    std::fs::create_dir_all(&target_dir).unwrap();
    link_file(&target_dir.join("package.json"), &target_dir.join("package.json"));
    std::fs::write(target_dir.join("package.yaml"), "name: pkg\nversion: 1.2.3\n").unwrap();

    assert!(
        !super::importer_link_satisfies(
            &dirs(&workspace_root, &workspace_root),
            &project_dir,
            "pkg",
            "workspace:^1.0.0",
            "../pkg",
        ),
        "read from disk",
    );
    assert!(!loaded_target_satisfies(&workspace_root, target_dir), "held in memory");
}

#[test]
fn a_yaml_or_json5_target_linking_outside_the_workspace_is_not_read() {
    for (basename, text) in yaml_and_json5_manifests("1.2.3") {
        let fixture = tempfile::tempdir().unwrap();
        let workspace_root = fixture.path().join("workspace");
        let outside = fixture.path().join("outside");
        let project_dir = workspace_root.join("packages/app");
        let target_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(basename), text).unwrap();
        // Each check gets its own `SpecDirs`, which remembers real paths.
        let satisfies = || {
            super::importer_link_satisfies(
                &dirs(&workspace_root, &workspace_root),
                &project_dir,
                "pkg",
                "workspace:^1.0.0",
                "../pkg",
            )
        };

        std::fs::copy(outside.join(basename), target_dir.join(basename)).unwrap();
        assert!(satisfies(), "{basename} as a regular file");
        std::fs::remove_file(target_dir.join(basename)).unwrap();
        link_file(&outside.join(basename), &target_dir.join(basename));
        assert!(!satisfies(), "{basename} linked outside");
    }
}

#[test]
fn a_loaded_project_above_the_workspace_root_is_trusted_even_when_linked_elsewhere() {
    for linked in [false, true] {
        let (fixture, workspace_root, outside) = loaded_link_fixture();
        let libs_pkg = fixture.path().join("libs/pkg");
        if linked {
            std::fs::create_dir_all(fixture.path().join("libs")).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&outside, &libs_pkg).unwrap();
            #[cfg(windows)]
            std::os::windows::fs::symlink_dir(&outside, &libs_pkg).unwrap();
        } else {
            std::fs::create_dir_all(&libs_pkg).unwrap();
        }
        let manifest = pnpm_package_manifest::PackageManifest::from_value(
            libs_pkg.join("package.json"),
            serde_json::json!({ "name": "pkg", "version": "1.2.3" }),
        );
        let manifests_by_dir = ProjectManifestsByDir::from([(libs_pkg, &manifest)]);
        let dirs = SpecDirs {
            workspace_root: &workspace_root,
            lockfile_dir: &workspace_root,
            manifests_by_dir: &manifests_by_dir,
            outside_publishers: Box::leak(Box::default()),
            canonical_paths: Box::leak(Box::default()),
            registries: Box::leak(Box::default()),
        };
        assert!(
            super::importer_link_satisfies(
                &dirs,
                &workspace_root,
                "pkg",
                "workspace:*",
                "../libs/pkg",
            ),
            "linked: {linked}",
        );
    }
}

#[test]
fn an_importer_link_to_a_missing_sparse_checkout_directory_is_satisfied() {
    let fixture = tempfile::tempdir().unwrap();
    let workspace_root = fixture.path().to_path_buf();
    let project_dir = workspace_root.join("packages/app");
    std::fs::create_dir_all(&project_dir).unwrap();
    let dirs = dirs(&workspace_root, &workspace_root);

    assert!(super::importer_link_satisfies(
        &dirs,
        &project_dir,
        "missing-pkg",
        "workspace:*",
        "../missing-pkg",
    ));
    assert!(super::importer_link_satisfies(
        &dirs,
        &project_dir,
        "missing-pkg",
        "workspace:^1.0.0",
        "../missing-pkg",
    ));
}

/// `work` names a registry of its own, apart from the default one.
fn registry_spec_satisfies(spec: &str, recorded: &str) -> Option<bool> {
    let registries = pnpm_lockfile::RegistryContext {
        registries: std::collections::HashMap::from([(
            "default".to_string(),
            "https://registry.example.test/".to_string(),
        )]),
        registries_by_prefix: std::collections::HashMap::from([(
            "work".to_string(),
            "https://npm.example.test/".to_string(),
        )]),
        ..Default::default()
    };
    let recorded =
        recorded.parse::<pnpm_lockfile::SnapshotDepRef>().expect("parse the recorded reference");
    super::npm_or_registry_spec_satisfies(&registries, "foo", spec, &recorded)
}

/// A named-registry specifier is judged as the resolver's reuse gate judges
/// it, against the version locked from that registry.
#[test]
fn a_named_registry_spec_is_compared_with_the_locked_version() {
    assert_eq!(registry_spec_satisfies("work:^1.0.0", "work:1.2.0"), Some(true));
    assert_eq!(registry_spec_satisfies("work:^2.0.0", "work:1.2.0"), Some(false));
}

/// The lockfile does not record the spec a child was resolved from, so a
/// tag or a tarball spec cannot be judged.
#[test]
fn a_tag_or_tarball_spec_is_not_judged() {
    assert_eq!(registry_spec_satisfies("latest", "1.2.0"), None);
    assert_eq!(registry_spec_satisfies("https://example.com/foo-2.0.0.tgz", "1.2.0"), None);
}

#[test]
fn a_range_is_compared_with_the_locked_version() {
    assert_eq!(registry_spec_satisfies("^1.0.0", "1.2.0"), Some(true));
    assert_eq!(registry_spec_satisfies("^2.0.0", "1.2.0"), Some(false));
}

/// A named-registry spec that names no package names the alias, so a
/// different package recorded under the alias does not satisfy it.
#[test]
fn a_bare_named_registry_spec_needs_the_alias_package() {
    assert_eq!(registry_spec_satisfies("work:^1.0.0", "bar@work:1.2.0"), Some(false));
    assert_eq!(registry_spec_satisfies("work:bar@^1.0.0", "bar@work:1.2.0"), Some(true));
}

/// The local specs these tests check are always judged.
fn local_spec_satisfies(
    dirs: &SpecDirs<'_>,
    local_dep_dir: &Path,
    dep_name: &str,
    spec: &str,
    lockfile_dep: &pnpm_lockfile::SnapshotDepRef,
) -> bool {
    local_spec_satisfies_injected(
        dirs,
        local_dep_dir,
        dep_name,
        spec,
        lockfile_dep.as_link_target().is_none(),
        lockfile_dep,
    )
}

fn local_spec_satisfies_injected(
    dirs: &SpecDirs<'_>,
    local_dep_dir: &Path,
    dep_name: &str,
    spec: &str,
    injected: bool,
    lockfile_dep: &pnpm_lockfile::SnapshotDepRef,
) -> bool {
    super::spec_satisfies_snapshot_dep(dirs, local_dep_dir, dep_name, spec, injected, lockfile_dep)
        .expect("a local spec is judged")
}

#[test]
fn local_child_injection_setting_must_match_the_lockfile_reference_kind() {
    let workspace_root = PathBuf::from("/workspace");
    let local_dep_dir = workspace_root.join("packages/injected");
    let dirs = dirs(&workspace_root, &workspace_root);
    let linked: pnpm_lockfile::SnapshotDepRef = "link:packages/child".parse().unwrap();
    let injected: pnpm_lockfile::SnapshotDepRef = "file:packages/child".parse().unwrap();

    for spec in ["../child", "workspace:../child"] {
        assert!(local_spec_satisfies_injected(
            &dirs,
            &local_dep_dir,
            "child",
            spec,
            false,
            &linked
        ));
        assert!(!local_spec_satisfies_injected(
            &dirs,
            &local_dep_dir,
            "child",
            spec,
            true,
            &linked
        ));
        assert!(local_spec_satisfies_injected(
            &dirs,
            &local_dep_dir,
            "child",
            spec,
            true,
            &injected
        ));
        assert!(!local_spec_satisfies_injected(
            &dirs,
            &local_dep_dir,
            "child",
            spec,
            false,
            &injected
        ));
    }
}

#[test]
fn a_recorded_local_path_is_not_read_as_a_specifier() {
    let workspace_root = PathBuf::from("/workspace");
    let dirs = dirs(&workspace_root, &workspace_root);
    let lib = workspace_root.join("lib");
    let satisfies = |spec: &str, recorded: &str| {
        let lockfile_dep: pnpm_lockfile::SnapshotDepRef = recorded.parse().unwrap();
        local_spec_satisfies(&dirs, &lib, "vendored", spec, &lockfile_dep)
    };
    assert!(satisfies("file:../file:vendor", "file:file:vendor"));
    assert!(!satisfies("file:../vendor", "file:file:vendor"));
    assert!(!satisfies("link:../vendor", "link:file:vendor"));
}

#[test]
fn a_bare_tarball_path_matches_a_file_lockfile_entry() {
    let workspace_root = PathBuf::from("/workspace");
    let lockfile_dep: pnpm_lockfile::SnapshotDepRef = "file:packages/child.tgz".parse().unwrap();
    assert!(local_spec_satisfies(
        &dirs(&workspace_root, &workspace_root),
        &workspace_root.join("packages/injected"),
        "child",
        "../child.tgz",
        &lockfile_dep,
    ));
}

#[test]
fn a_bare_tarball_path_rejects_a_link_lockfile_entry() {
    let workspace_root = PathBuf::from("/workspace");
    let lockfile_dep: pnpm_lockfile::SnapshotDepRef = "link:packages/child.tgz".parse().unwrap();
    assert!(!local_spec_satisfies(
        &dirs(&workspace_root, &workspace_root),
        &workspace_root.join("packages/injected"),
        "child",
        "../child.tgz",
        &lockfile_dep,
    ));
}

#[test]
#[cfg_attr(windows, ignore = "Windows reads `a:` as a drive and forbids it in a directory name")]
fn a_recorded_local_path_is_not_read_as_a_drive() {
    let workspace_root = PathBuf::from("/workspace");
    let lockfile_dep: pnpm_lockfile::SnapshotDepRef = "file:a:vendor".parse().unwrap();
    assert!(local_spec_satisfies(
        &dirs(&workspace_root, &workspace_root),
        &workspace_root.join("lib"),
        "vendored",
        "file:../a:vendor",
        &lockfile_dep,
    ));
}

#[test]
fn a_publish_directory_is_trusted_inside_the_workspace_or_its_loaded_project() {
    for (layout, trusted) in [("real", true), ("linked inside", true), ("linked outside", false)] {
        let (_fixture, workspace_root, outside) = loaded_link_fixture();
        let project_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&project_dir).unwrap();
        let publish_dir = project_dir.join("dist");
        let link_target = match layout {
            "real" => None,
            "linked inside" => {
                let build_dir = workspace_root.join("build/pkg");
                std::fs::create_dir_all(&build_dir).unwrap();
                Some(build_dir)
            }
            _ => Some(outside),
        };
        match link_target {
            None => std::fs::create_dir(&publish_dir).unwrap(),
            #[cfg(unix)]
            Some(target) => std::os::unix::fs::symlink(target, &publish_dir).unwrap(),
            #[cfg(windows)]
            Some(target) => std::os::windows::fs::symlink_dir(target, &publish_dir).unwrap(),
        }
        let manifest = pnpm_package_manifest::PackageManifest::from_value(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": "pkg",
                "version": "1.2.3",
                "publishConfig": { "directory": "dist" },
            }),
        );
        let manifests_by_dir = ProjectManifestsByDir::from([(project_dir, &manifest)]);
        let dirs = SpecDirs {
            workspace_root: &workspace_root,
            lockfile_dir: &workspace_root,
            manifests_by_dir: &manifests_by_dir,
            outside_publishers: Box::leak(Box::default()),
            canonical_paths: Box::leak(Box::default()),
            registries: Box::leak(Box::default()),
        };
        assert_eq!(
            super::importer_link_satisfies(
                &dirs,
                &workspace_root,
                "pkg",
                "workspace:*",
                "packages/pkg/dist",
            ),
            trusted,
            "{layout}",
        );
    }
}

/// The publish directory does not exist, so its nearest existing ancestor
/// decides whether it is inside the workspace.
#[test]
fn a_missing_outside_publish_directory_is_trusted_inside_the_workspace_only() {
    for (links_outside, trusted) in [(false, true), (true, false)] {
        let (_fixture, workspace_root, outside) = loaded_link_fixture();
        let output = workspace_root.join("output");
        if links_outside {
            link_dir(&outside, &output);
        } else {
            std::fs::create_dir(&output).unwrap();
        }
        let project_dir = workspace_root.join("packages/pkg");
        std::fs::create_dir_all(&project_dir).unwrap();
        let manifest = pnpm_package_manifest::PackageManifest::from_value(
            project_dir.join("package.json"),
            serde_json::json!({
                "name": "pkg",
                "version": "1.2.3",
                "publishConfig": { "directory": "../../output/missing" },
            }),
        );
        let declared = [(project_dir, &manifest)];
        let sources = crate::install::DependencyManifestSources {
            declared: &declared,
            injected: None,
            workspace_projects: None,
        };
        let dirs = SpecDirs {
            outside_publishers: &OutsidePublishers::index(&sources, &workspace_root),
            ..dirs(&workspace_root, &workspace_root)
        };
        for spec in ["^1.2.3", "workspace:^1.2.3"] {
            let satisfies = if spec.starts_with("workspace:") {
                super::importer_link_satisfies
            } else {
                super::importer_range_link_satisfies
            };
            assert_eq!(
                satisfies(&dirs, &workspace_root, "pkg", spec, "output/missing"),
                trusted,
                "{spec} links outside: {links_outside}",
            );
        }
    }
}

fn link_dir(original: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(original, link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(original, link).unwrap();
}
