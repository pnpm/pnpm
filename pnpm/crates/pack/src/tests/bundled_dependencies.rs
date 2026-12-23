use super::{
    super::Host,
    api,
    fixture,
    install_module,
    tarball_entry_content,
};
use pnpm_config::NodeLinker;
use pnpm_fs::symlink_dir;
use pnpm_reporter::SilentReporter;
use serde_json::json;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

/// `pack` bundles dependencies listed in `bundleDependencies`.
/// Covers the `fs-packlist` `bundleDependencies` recursion and the
/// `node_linker: hoisted` allow-path.
#[test]
fn bundles_dependencies_listed_in_bundle_dependencies() {
    let (dir, mut opts) = fixture(&json!({
        "name": "pkg-with-bundle-deps",
        "version": "0.0.0",
        "bundleDependencies": ["bundled-dep"],
    }));
    opts.manifest.node_linker = NodeLinker::Hoisted;
    install_module(dir.path(), "bundled-dep", "1.0.0", &[("index.js", "module.exports = 42")]);
    install_module(dir.path(), "not-bundled", "1.0.0", &[]);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"node_modules/bundled-dep/package.json".to_string()));
    assert!(result.contents.contains(&"node_modules/bundled-dep/index.js".to_string()));
    assert!(
        !result.contents
            .iter()
            .any(|path| path.contains("not-bundled")),
    );
}

/// `pack` bundles every dependency when `bundleDependencies` is true.
/// Covers `bundle_dep_names`' `bundleDependencies: true` branch, which
/// materializes the names from `dependencies`.
#[test]
fn bundles_every_dependency_when_bundle_dependencies_is_true() {
    let (dir, mut opts) = fixture(&json!({
        "name": "pkg-with-bundle-deps-true",
        "version": "0.0.0",
        "dependencies": { "bundled-dep": "1.0.0" },
        "bundleDependencies": true,
    }));
    opts.manifest.node_linker = NodeLinker::Hoisted;
    install_module(dir.path(), "bundled-dep", "1.0.0", &[("index.js", "module.exports = 42")]);
    install_module(dir.path(), "not-a-dep", "1.0.0", &[]);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"node_modules/bundled-dep/index.js".to_string()));
    assert!(result.contents.contains(&"node_modules/bundled-dep/package.json".to_string()));
    assert!(
        !result.contents
            .iter()
            .any(|path| path.contains("not-a-dep")),
    );
}

#[test]
fn bundles_workspace_dependency_with_the_isolated_linker() {
    let (dir, mut opts) = fixture(&json!({
        "name": "workspace-app",
        "version": "0.0.0",
        "bundleDependencies": ["workspace-dep"],
    }));
    let workspace_dep = dir.path().join("packages/workspace-dep");
    fs::create_dir_all(&workspace_dep).unwrap();
    fs::write(workspace_dep.join("package.json"), r#"{"name":"workspace-dep","version":"1.0.0"}"#)
        .unwrap();
    fs::write(workspace_dep.join("index.js"), "module.exports = 42").unwrap();
    fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    symlink_dir(&workspace_dep, &dir.path().join("node_modules/workspace-dep")).unwrap();

    opts.workspace_dir = Some(dir.path().to_path_buf());

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert!(result.contents.contains(&"node_modules/workspace-dep/index.js".to_string()));
}

#[test]
fn bundles_workspace_dependency_from_a_hoisted_workspace_root() {
    let (dir, mut opts) = fixture(&json!({ "name": "workspace", "version": "0.0.0" }));
    let app = dir.path().join("packages/app");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("package.json"),
        r#"{"name":"workspace-app","version":"0.0.0","bundleDependencies":["workspace-dep"]}"#,
    )
    .unwrap();
    install_module(dir.path(), "workspace-dep", "1.0.0", &[("index.js", "module.exports = 42")]);

    opts.dir = app;
    opts.workspace_dir = Some(dir.path().to_path_buf());
    opts.manifest.node_linker = NodeLinker::Hoisted;

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert!(result.contents.contains(&"node_modules/workspace-dep/index.js".to_string()));
}

#[test]
fn bundles_resolved_workspace_files_despite_local_shadow_paths() {
    for shadow_is_directory in [false, true] {
        let (dir, mut opts) = fixture(&json!({ "name": "workspace", "version": "0.0.0" }));
        let app = dir.path().join("packages/app");
        let shadow = app.join("node_modules/workspace-dep/index.js");
        fs::create_dir_all(shadow.parent().unwrap()).unwrap();
        if shadow_is_directory {
            fs::create_dir(&shadow).unwrap();
        } else {
            fs::write(&shadow, "wrong source").unwrap();
        }
        fs::write(
            app.join("package.json"),
            r#"{"name":"workspace-app","version":"0.0.0","bundleDependencies":["workspace-dep"]}"#,
        )
        .unwrap();
        install_module(
            dir.path(),
            "workspace-dep",
            "1.0.0",
            &[("index.js", "module.exports = 42")],
        );
        opts.dir = app;
        opts.workspace_dir = Some(dir.path().to_path_buf());
        opts.manifest.node_linker = NodeLinker::Hoisted;

        let result = api::<SilentReporter, Host>(&opts).unwrap();
        assert_eq!(
            tarball_entry_content(
                &opts.dir.join(result.tarball_path),
                "package/node_modules/workspace-dep/index.js"
            )
            .as_deref(),
            Some("module.exports = 42"),
        );
    }
}

#[test]
fn bundles_isolated_workspace_dependencies_from_the_project_when_publishing_a_subdirectory() {
    let (dir, mut opts) = fixture(&json!({ "name": "workspace", "version": "0.0.0" }));
    let app = dir.path().join("packages/app");
    let dist = app.join("dist");
    let dependency = dir.path().join("packages/workspace-dep");
    fs::create_dir_all(&dist).unwrap();
    fs::create_dir_all(&dependency).unwrap();
    fs::write(
        app.join("package.json"),
        r#"{"name":"workspace-app","version":"0.0.0","publishConfig":{"directory":"dist"}}"#,
    )
    .unwrap();
    fs::write(
        dist.join("package.json"),
        r#"{"name":"workspace-app","version":"0.0.0","dependencies":{"workspace-dep":"workspace:*"},"bundleDependencies":["workspace-dep"]}"#,
    ).unwrap();
    fs::write(dependency.join("package.json"), r#"{"name":"workspace-dep","version":"1.0.0"}"#)
        .unwrap();
    fs::write(dependency.join("index.js"), "module.exports = 42").unwrap();
    fs::create_dir_all(app.join("node_modules")).unwrap();
    symlink_dir(&dependency, &app.join("node_modules/workspace-dep")).unwrap();
    opts.dir = app;
    opts.workspace_dir = Some(dir.path().to_path_buf());

    let result = api::<SilentReporter, Host>(&opts).unwrap();
    assert_eq!(
        tarball_entry_content(
            &opts.dir.join(result.tarball_path),
            "package/node_modules/workspace-dep/index.js"
        )
        .as_deref(),
        Some("module.exports = 42"),
    );
    assert_eq!(result.published_manifest["dependencies"]["workspace-dep"], json!("1.0.0"));
}

/// Lay out `name@version` the way the isolated linker does: the package in
/// its own `.pnpm` slot with each dependency linked next to it. Returns the
/// package directory.
fn add_to_virtual_store(
    project: &Path,
    name: &str,
    version: &str,
    dependencies: &[(&str, &str)],
) -> PathBuf {
    let slot = project.join(format!("node_modules/.pnpm/{name}@{version}/node_modules"));
    let package = slot.join(name);
    fs::create_dir_all(&package).unwrap();
    let manifest = json!({
        "name": name,
        "version": version,
        "dependencies": dependencies
            .iter()
            .map(|(dependency, version)| (dependency.to_string(), json!(version)))
            .collect::<serde_json::Map<_, _>>(),
    });
    fs::write(package.join("package.json"), manifest.to_string()).unwrap();
    fs::write(package.join("index.js"), format!("{name}@{version}")).unwrap();
    for (dependency, version) in dependencies {
        let target = project
            .join(format!("node_modules/.pnpm/{dependency}@{version}/node_modules"))
            .join(dependency);
        symlink_dir(&target, &slot.join(dependency)).unwrap();
    }
    package
}

fn link_direct_dependency(project: &Path, name: &str, package: &Path) {
    symlink_dir(package, &project.join("node_modules").join(name)).unwrap();
}

#[test]
fn bundles_dependencies_of_an_isolated_bundled_dependency() {
    let (dir, opts) = fixture(&json!({
        "name": "app",
        "version": "0.0.0",
        "dependencies": { "top": "1.0.0" },
        "bundleDependencies": ["top"],
    }));
    add_to_virtual_store(dir.path(), "nested", "1.0.0", &[]);
    let top = add_to_virtual_store(dir.path(), "top", "1.0.0", &[("nested", "1.0.0")]);
    link_direct_dependency(dir.path(), "top", &top);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    let tarball = opts.dir.join(&result.tarball_path);
    assert_eq!(
        tarball_entry_content(&tarball, "package/node_modules/top/index.js").as_deref(),
        Some("top@1.0.0"),
    );
    assert_eq!(
        tarball_entry_content(&tarball, "package/node_modules/nested/index.js").as_deref(),
        Some("nested@1.0.0"),
    );
    assert!(
        !result.contents
            .iter()
            .any(|file| file.contains(".pnpm")),
        "{:?}",
        result.contents,
    );
}

#[test]
fn nests_an_isolated_transitive_bundle_under_a_conflicting_root_dependency() {
    let (dir, opts) = fixture(&json!({
        "name": "app",
        "version": "0.0.0",
        "dependencies": { "nested": "2.0.0", "top": "1.0.0" },
        "bundleDependencies": ["top"],
    }));
    add_to_virtual_store(dir.path(), "nested", "1.0.0", &[]);
    let nested = add_to_virtual_store(dir.path(), "nested", "2.0.0", &[]);
    link_direct_dependency(dir.path(), "nested", &nested);
    let top = add_to_virtual_store(dir.path(), "top", "1.0.0", &[("nested", "1.0.0")]);
    link_direct_dependency(dir.path(), "top", &top);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    let tarball = opts.dir.join(&result.tarball_path);
    assert_eq!(
        tarball_entry_content(&tarball, "package/node_modules/top/node_modules/nested/index.js")
            .as_deref(),
        Some("nested@1.0.0"),
    );
    assert_eq!(tarball_entry_content(&tarball, "package/node_modules/nested/index.js"), None);
}

#[test]
fn bundles_dependency_from_the_publish_directory_node_modules() {
    let (dir, opts) = fixture(&json!({
        "name": "app",
        "version": "0.0.0",
        "publishConfig": { "directory": "dist" },
    }));
    let dist = dir.path().join("dist");
    fs::create_dir_all(&dist).unwrap();
    fs::write(
        dist.join("package.json"),
        r#"{"name":"app","version":"0.0.0","bundleDependencies":["dep"]}"#,
    )
    .unwrap();
    install_module(&dist, "dep", "1.0.0", &[("index.js", "from dist")]);
    install_module(dir.path(), "dep", "1.0.0", &[("index.js", "from project")]);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert_eq!(
        tarball_entry_content(
            &opts.dir.join(result.tarball_path),
            "package/node_modules/dep/index.js"
        )
        .as_deref(),
        Some("from dist"),
    );
}

/// `pack` bundles transitive dependencies of bundled dependencies
/// (hoisted).
/// A bundled dep's own (hoisted) `dependencies` ship too: `top` is
/// bundled and depends on `nested`, which is hoisted to the root
/// `node_modules`, so `nested` must be bundled under its real path. The
/// transitive walk this exercises lives in `fs-packlist`.
#[test]
fn bundles_transitive_dependencies_of_bundled_dependencies() {
    let (dir, mut opts) = fixture(&json!({
        "name": "pkg-with-transitive-bundle-deps",
        "version": "0.0.0",
        "bundledDependencies": ["top"],
    }));
    opts.manifest.node_linker = NodeLinker::Hoisted;
    // `top` (directly bundled) depends on `nested`, hoisted to the root.
    let top = dir
        .path()
        .join("node_modules")
        .join("top");
    std::fs::create_dir_all(&top).unwrap();
    std::fs::write(
        top.join("package.json"),
        r#"{"name":"top","version":"1.0.0","dependencies":{"nested":"1.0.0"}}"#,
    )
    .unwrap();
    std::fs::write(top.join("index.js"), "top").unwrap();
    install_module(dir.path(), "nested", "1.0.0", &[("index.js", "nested")]);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert!(result.contents.contains(&"node_modules/top/index.js".to_string()));
    assert!(
        result.contents.contains(&"node_modules/nested/index.js".to_string()),
        "hoisted transitive dep `nested` must be bundled: {:?}",
        result.contents,
    );
}

/// `pack` reads from the correct `node_modules` when publishing from a
/// custom directory.
/// Covers the `publishConfig.directory` redirect: the manifest is read
/// from `dist/`, but `workspace:` deps still resolve against the project
/// root's `node_modules`.
#[test]
fn reads_node_modules_from_original_dir_when_publishing_from_custom_directory() {
    let (dir, opts) = fixture(&json!({
        "name": "custom-publish-dir",
        "version": "0.0.0",
        "publishConfig": { "directory": "dist" },
        "dependencies": { "local": "workspace:*" },
    }));
    let dist = dir.path().join("dist");
    std::fs::create_dir_all(&dist).unwrap();
    std::fs::copy(dir.path().join("package.json"), dist.join("package.json")).unwrap();
    install_module(dir.path(), "local", "1.0.0", &[]);

    let result = api::<SilentReporter, Host>(&opts).unwrap();

    // The `workspace:*` spec resolves to the installed version, read from
    // the project root's node_modules (not `dist/node_modules`).
    assert_eq!(result.published_manifest["dependencies"]["local"], json!("1.0.0"));
}

#[test]
fn bundles_dependency_from_the_project_when_publishing_from_a_shared_output_directory() {
    let workspace = tempfile::tempdir().unwrap();
    let pkg_dir = workspace.path().join("packages/app");
    let out_dir = workspace.path().join("dist/packages/app");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::create_dir_all(&out_dir).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"app","version":"0.0.0","publishConfig":{"directory":"../../dist/packages/app"}}"#,
    )
    .unwrap();
    fs::write(
        out_dir.join("package.json"),
        r#"{"name":"app","version":"0.0.0","bundleDependencies":["from-project","from-output"]}"#,
    )
    .unwrap();
    install_module(&pkg_dir, "from-project", "1.0.0", &[("index.js", "from project")]);
    install_module(workspace.path(), "from-project", "1.0.0", &[("index.js", "from workspace")]);
    install_module(&out_dir, "from-output", "1.0.0", &[("index.js", "from output")]);
    install_module(&pkg_dir, "from-output", "1.0.0", &[("index.js", "from project")]);

    let (_unused, mut opts) = fixture(&json!({ "name": "placeholder", "version": "0.0.0" }));
    opts.dir = pkg_dir;
    opts.workspace_dir = Some(workspace.path().to_path_buf());
    let result = api::<SilentReporter, Host>(&opts).unwrap();

    let tarball = opts.dir.join(result.tarball_path);
    assert_eq!(
        tarball_entry_content(&tarball, "package/node_modules/from-project/index.js").as_deref(),
        Some("from project"),
    );
    assert_eq!(
        tarball_entry_content(&tarball, "package/node_modules/from-output/index.js").as_deref(),
        Some("from output"),
    );
}

#[test]
fn bundles_dependency_from_a_publish_directory_that_contains_the_project() {
    let workspace = tempfile::tempdir().unwrap();
    let out_dir = workspace.path().join("packages");
    let pkg_dir = out_dir.join("app");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"app","version":"0.0.0","publishConfig":{"directory":".."}}"#,
    )
    .unwrap();
    fs::write(
        out_dir.join("package.json"),
        r#"{"name":"app","version":"0.0.0","bundleDependencies":["dep"]}"#,
    )
    .unwrap();
    install_module(&out_dir, "dep", "1.0.0", &[("index.js", "from output")]);
    install_module(&pkg_dir, "dep", "1.0.0", &[("index.js", "from project")]);

    let (_unused, mut opts) = fixture(&json!({ "name": "placeholder", "version": "0.0.0" }));
    opts.dir = pkg_dir;
    opts.workspace_dir = Some(workspace.path().to_path_buf());
    let result = api::<SilentReporter, Host>(&opts).unwrap();

    assert_eq!(
        tarball_entry_content(
            &opts.dir.join(result.tarball_path),
            "package/node_modules/dep/index.js"
        )
        .as_deref(),
        Some("from output"),
    );
}
