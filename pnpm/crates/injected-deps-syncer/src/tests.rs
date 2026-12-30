use crate::{
    BinLinkSettings,
    CopyFiles,
    InjectedManifests,
    PatchError,
    ProjectModulesDir,
    SyncInjectedDeps,
    SyncInjectedDepsError,
    injected_edit_sources,
    injected_source_dirs,
    publish_to_targets,
    sync_injected_deps,
    sync_injected_deps_of_modules_dir,
    watch_injected_edits,
};
use pnpm_cmd_shim::LinkBinsOptions;
use pnpm_workspace::FindWorkspaceProjectsOpts;
use pretty_assertions::assert_eq;
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs,
    path::Path,
    thread,
    time::{
        Duration,
        Instant,
        SystemTime,
    },
};
use tempfile::TempDir;

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().expect("file has a parent")).expect("create parent");
    fs::write(path, content).expect("write file");
}

/// A publish directory that `prepare` has not (re)built yet reads back empty
/// from `DirectoryFetcher`, which would otherwise diff as "the target holds
/// everything the source doesn't" and delete the already-injected copy.
#[test]
fn sync_leaves_an_injected_copy_alone_when_its_publish_directory_is_missing() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();

    write_file(
        &workspace.join("project-1/package.json"),
        &serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "publishConfig": { "directory": "dist" },
        })
        .to_string(),
    );
    // project-1/dist is intentionally never created here, standing in for a
    // publish directory that only a `prepare` script builds, which did not
    // run in this sync.

    let target = workspace.join("project-2/node_modules/project-1");
    write_file(&target.join("index.js"), "already built");

    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1/dist": ["project-2/node_modules/project-1"],
            },
        })
        .to_string(),
    );

    let manifest = serde_json::json!({
        "name": "project-1",
        "publishConfig": { "directory": "dist" },
    });
    sync_injected_deps(&SyncInjectedDeps {
        pkg_name: Some("project-1"),
        pkg_root_dir: Path::new("project-1"),
        workspace_dir: Some(workspace),
        workspace_modules_dir: &workspace.join("node_modules"),
        files: CopyFiles::AllFiles,
        manifest_before_scripts: Some(&manifest),
        project_modules_dirs: &[],
        bin_links: BinLinkSettings {
            modules_dir_name: OsStr::new("node_modules"),
            link_options: LinkBinsOptions::default(),
            projects: FindWorkspaceProjectsOpts::default(),
        },
    })
    .expect("sync should not fail when the publish directory is missing");

    assert_eq!(
        fs::read_to_string(target.join("index.js")).expect("read the injected copy"),
        "already built",
        "a missing publish directory must not wipe the already-injected copy",
    );
    assert!(!workspace.join("project-1/dist").exists(), "the publish directory stays missing");
}

/// Same scenario as
/// [`sync_leaves_an_injected_copy_alone_when_its_publish_directory_is_missing`],
/// through the dedicated-per-project-lockfile entry point instead.
#[test]
fn sync_of_modules_dir_leaves_an_injected_copy_alone_when_its_publish_directory_is_missing() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let project_1 = workspace.join("project-1");
    let project_2 = workspace.join("project-2");

    write_file(
        &project_1.join("package.json"),
        &serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "publishConfig": { "directory": "dist" },
        })
        .to_string(),
    );
    // project-1/dist is intentionally never created here, standing in for a
    // publish directory that only a `prepare` script builds, which did not
    // run in this sync.

    let target = project_2.join("node_modules/project-1");
    write_file(&target.join("index.js"), "already built");

    write_file(
        &project_2.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "../project-1/dist": ["node_modules/project-1"],
            },
        })
        .to_string(),
    );

    // The set the caller filters `injectedDeps` sources against, keyed the
    // same way `collect_injected_deps` resolves a `file:` snapshot's source:
    // publish-directory-inclusive, and lexically normalized.
    let source_dirs: HashSet<_> = [pnpm_fs::lexical_normalize(&project_1.join("dist"))].into();
    sync_injected_deps_of_modules_dir(
        &project_2,
        &project_2.join("node_modules"),
        &source_dirs,
        CopyFiles::PackageFiles,
    )
    .expect("sync should not fail when the publish directory is missing");

    assert_eq!(
        fs::read_to_string(target.join("index.js")).expect("read the injected copy"),
        "already built",
        "a missing publish directory must not wipe the already-injected copy",
    );
    assert!(!project_1.join("dist").exists(), "the publish directory stays missing");
}

/// `directories.bin` resolves its previous entries from the project root, not
/// the publish directory: by the time this runs, `prepare` has already
/// rebuilt the publish directory, so scanning it for the pre-script
/// manifest's bins would see the rebuilt (current) content, not what existed
/// before.
#[test]
fn sync_removes_a_stale_bin_shim_the_publish_directory_no_longer_declares() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();

    write_file(
        &workspace.join("project-1/bin/mycommand"),
        "old bin, no longer part of the rebuilt publish directory",
    );
    write_file(
        &workspace.join("project-1/dist/package.json"),
        &serde_json::json!({
            "name": "@example/project-1",
            "directories": { "bin": "bin" },
        })
        .to_string(),
    );
    write_file(&workspace.join("project-1/dist/index.js"), "new content");
    write_file(&workspace.join("project-1/dist/bin/current"), "#!/usr/bin/env node");
    write_file(&workspace.join("fixtures/broken/package.json"), "{");

    let target = workspace.join("project-2/node_modules/@example/project-1");
    write_file(&target.join("index.js"), "old content");
    let stale_shim = workspace.join("project-2/node_modules/.bin/mycommand");
    write_file(&stale_shim, "stale shim");

    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1/dist": ["project-2/node_modules/@example/project-1"],
            },
        })
        .to_string(),
    );

    let manifest = serde_json::json!({
        "name": "@example/project-1",
        "publishConfig": { "directory": "dist" },
        "directories": { "bin": "bin" },
    });
    sync_injected_deps(&SyncInjectedDeps {
        pkg_name: Some("@example/project-1"),
        pkg_root_dir: Path::new("project-1"),
        workspace_dir: Some(workspace),
        workspace_modules_dir: &workspace.join("node_modules"),
        files: CopyFiles::AllFiles,
        manifest_before_scripts: Some(&manifest),
        project_modules_dirs: &[],
        bin_links: BinLinkSettings {
            modules_dir_name: OsStr::new("node_modules"),
            link_options: LinkBinsOptions {
                extra_node_paths: vec![
                    workspace
                        .join("hoisted")
                        .display()
                        .to_string(),
                ],
                ..Default::default()
            },
            projects: FindWorkspaceProjectsOpts {
                patterns: Some(vec!["**".into(), "!fixtures/**".into()]),
                ..Default::default()
            },
        },
    })
    .expect("sync should not fail");

    assert_eq!(
        fs::read_to_string(target.join("index.js")).expect("read the injected copy"),
        "new content",
        "the injected copy follows the rebuilt publish directory",
    );
    assert!(
        !target
            .parent()
            .unwrap()
            .join(".bin")
            .exists(),
    );
    let shim = fs::read_to_string(stale_shim.with_file_name("current")).unwrap();
    eprintln!("Generated shim:\n{shim}");
    assert!(shim.contains("NODE_PATH"));
    assert!(shim.contains("hoisted"));
    assert!(!stale_shim.exists(), "the shim for the bin the rebuild dropped must be removed");
}

#[test]
fn injected_source_dirs_adds_the_publish_directory_of_each_manifest() {
    let publishes = serde_json::json!({ "publishConfig": { "directory": "dist" } });
    let opts_out = serde_json::json!({
        "publishConfig": { "directory": "dist", "linkDirectory": false },
    });
    let projects = [
        (Path::new("/ws/a"), Some(&publishes)),
        (Path::new("/ws/b"), Some(&opts_out)),
        (Path::new("/ws/c"), None),
    ];

    let expected: HashSet<_> = ["/ws/a", "/ws/a/dist", "/ws/b", "/ws/c"]
        .into_iter()
        .map(Path::new)
        .map(Path::to_path_buf)
        .collect();
    assert_eq!(injected_source_dirs(projects), expected);
}

/// A running script builds its `publishConfig.directory`, and the injected
/// copy is keyed by that directory. Until the directory exists, the copy is
/// left alone rather than emptied.
#[test]
fn watch_publishes_from_the_publish_directory_once_it_exists() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = serde_json::json!({
        "name": "project-1",
        "publishConfig": { "directory": "dist" },
    });
    write_file(&workspace.join("project-1/package.json"), &manifest.to_string());
    let target = workspace.join("project-2/node_modules/project-1");
    write_file(&target.join("index.js"), "already built");
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1/dist": ["project-2/node_modules/project-1"],
            },
        })
        .to_string(),
    );
    let sources = injected_edit_sources(&SyncInjectedDeps {
        pkg_name: Some("project-1"),
        pkg_root_dir: Path::new("project-1"),
        workspace_dir: Some(workspace),
        workspace_modules_dir: &workspace.join("node_modules"),
        files: CopyFiles::AllFiles,
        manifest_before_scripts: Some(&manifest),
        project_modules_dirs: &[],
        bin_links: BinLinkSettings {
            modules_dir_name: OsStr::new("node_modules"),
            link_options: LinkBinsOptions::default(),
            projects: FindWorkspaceProjectsOpts::default(),
        },
    });
    assert_eq!(
        sources
            .iter()
            .map(|source| source.source.clone())
            .collect::<Vec<_>>(),
        vec![workspace.join("project-1/dist")],
    );

    let mut watch = watch_injected_edits(sources);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(
        fs::read_to_string(target.join("index.js")).expect("read the injected copy"),
        "already built",
        "a missing publish directory must not wipe the injected copy",
    );

    write_file(&workspace.join("project-1/dist/index.js"), "rebuilt");
    let deadline = Instant::now() + Duration::from_secs(10);
    while fs::read_to_string(target.join("index.js")).ok().as_deref() != Some("rebuilt") {
        assert!(Instant::now() < deadline, "the watch never published the publish directory");
        thread::sleep(Duration::from_millis(50));
    }
    watch.stop();
}

/// Without a shared lockfile, the copies injected into a project are listed
/// in that project's own `.modules.yaml`, relative to the project.
#[test]
fn edit_sources_include_the_copies_a_project_with_its_own_lockfile_lists() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = serde_json::json!({ "name": "project-1", "version": "1.0.0" });
    write_file(&workspace.join("project-1/package.json"), &manifest.to_string());
    write_file(
        &workspace.join("project-2/package.json"),
        &serde_json::json!({ "name": "project-2", "version": "1.0.0" }).to_string(),
    );
    write_file(
        &workspace.join("project-2/node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "../project-1": ["node_modules/.pnpm/project-1@file+..+project-1/node_modules/project-1"],
            },
        })
        .to_string(),
    );
    let project_modules_dirs = [ProjectModulesDir {
        project_dir: workspace.join("project-2"),
        modules_dir: workspace.join("project-2/node_modules"),
    }];
    let edit_targets = |project_modules_dirs: &[ProjectModulesDir]| {
        injected_edit_sources(&SyncInjectedDeps {
            pkg_name: Some("project-1"),
            pkg_root_dir: Path::new("project-1"),
            workspace_dir: Some(workspace),
            workspace_modules_dir: &workspace.join("node_modules"),
            files: CopyFiles::PackageFiles,
            manifest_before_scripts: Some(&manifest),
            project_modules_dirs,
            bin_links: BinLinkSettings {
                modules_dir_name: OsStr::new("node_modules"),
                link_options: LinkBinsOptions::default(),
                projects: FindWorkspaceProjectsOpts::default(),
            },
        })
        .into_iter()
        .flat_map(|source| source.targets)
        .collect::<Vec<_>>()
    };
    assert_eq!(
        edit_targets(&project_modules_dirs),
        vec![workspace.join(
            "project-2/node_modules/.pnpm/project-1@file+..+project-1/node_modules/project-1"
        )],
    );
    assert_eq!(edit_targets(&[]), Vec::<std::path::PathBuf>::new());
}

#[test]
fn a_saved_manifest_replaces_only_the_copies_that_held_its_old_text() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = workspace.join("lib/package.json");
    write_file(&manifest, "old");
    write_file(&workspace.join("copies/same/package.json"), "old");
    write_file(&workspace.join("copies/patched/package.json"), "patched");
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": { "lib": ["copies/same", "copies/patched", "copies/missing"] },
        })
        .to_string(),
    );

    let manifests = InjectedManifests::before_save(
        workspace,
        &workspace.join("node_modules"),
        [manifest.as_path()],
    )
    .expect("read the manifests");
    write_file(&manifest, "new");
    manifests.refresh().expect("refresh the copies");

    let text = |copy: &str| {
        fs::read_to_string(
            workspace
                .join("copies")
                .join(copy)
                .join("package.json"),
        )
        .expect("read the copy")
    };
    assert_eq!(text("same"), "new");
    assert_eq!(text("patched"), "patched");
    assert!(!workspace.join("copies/missing").exists());
}

fn sync_opts<'a>(
    workspace: &'a Path,
    workspace_modules_dir: &'a Path,
    manifest: &'a serde_json::Value,
) -> SyncInjectedDeps<'a> {
    SyncInjectedDeps {
        pkg_name: Some("project-1"),
        pkg_root_dir: Path::new("project-1"),
        workspace_dir: Some(workspace),
        workspace_modules_dir,
        files: CopyFiles::PackageFiles,
        manifest_before_scripts: Some(manifest),
        project_modules_dirs: &[],
        bin_links: BinLinkSettings {
            modules_dir_name: OsStr::new("node_modules"),
            link_options: LinkBinsOptions::default(),
            projects: FindWorkspaceProjectsOpts::default(),
        },
    }
}

fn write_packlist_source(workspace: &Path) -> serde_json::Value {
    let manifest = serde_json::json!({
        "name": "project-1",
        "version": "1.0.0",
        "files": ["distribution"],
    });
    write_file(&workspace.join("project-1/package.json"), &manifest.to_string());
    write_file(&workspace.join("project-1/src/index.js"), "source");
    write_file(&workspace.join("project-1/distribution/index.js"), "built");
    manifest
}

fn symlink_dir(source: &Path, target: &Path) {
    fs::create_dir_all(target.parent().expect("symlink target has a parent"))
        .expect("create the symlink parent");
    pnpm_fs::symlink_dir(source, target).expect("symlink the recorded copy to the source");
}

#[test]
fn sync_leaves_the_source_alone_when_the_recorded_copy_is_a_workspace_symlink() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let target = workspace.join("project-2/node_modules/project-1");
    symlink_dir(&workspace.join("project-1"), &target);
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1": ["project-2/node_modules/project-1"],
            },
        })
        .to_string(),
    );

    let modules_dir = workspace.join("node_modules");
    sync_injected_deps(&sync_opts(workspace, &modules_dir, &manifest))
        .expect("sync should skip the source symlink");

    assert_eq!(
        fs::read_to_string(workspace.join("project-1/src/index.js")).expect("read the source file"),
        "source",
        "the source file that `files` leaves out must stay in the workspace package",
    );
    assert!(
        pnpm_fs::is_symlink_or_junction(&target).expect("stat the recorded path"),
        "the recorded path stays a workspace symlink",
    );
}

#[test]
fn sync_of_modules_dir_leaves_the_source_alone_when_the_recorded_copy_is_a_workspace_symlink() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    write_packlist_source(workspace);
    let project_2 = workspace.join("project-2");
    let target = project_2.join("node_modules/project-1");
    symlink_dir(&workspace.join("project-1"), &target);
    write_file(
        &project_2.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "../project-1": ["node_modules/project-1"],
            },
        })
        .to_string(),
    );

    let source_dirs: HashSet<_> = [pnpm_fs::lexical_normalize(&workspace.join("project-1"))].into();
    sync_injected_deps_of_modules_dir(
        &project_2,
        &project_2.join("node_modules"),
        &source_dirs,
        CopyFiles::PackageFiles,
    )
    .expect("dedicated-lockfile sync should skip the source symlink");

    assert_eq!(
        fs::read_to_string(workspace.join("project-1/src/index.js")).expect("read the source file"),
        "source",
    );
}

#[test]
fn sync_still_refreshes_a_real_copy_when_another_recorded_path_is_a_source_symlink() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let symlink_target = workspace.join("project-2/node_modules/project-1");
    symlink_dir(&workspace.join("project-1"), &symlink_target);
    let real_copy = workspace.join("project-3/node_modules/project-1");
    write_file(&real_copy.join("package.json"), &manifest.to_string());
    write_file(&real_copy.join("distribution/index.js"), "stale");
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1": [
                    "project-2/node_modules/project-1",
                    "project-3/node_modules/project-1",
                ],
            },
        })
        .to_string(),
    );

    let modules_dir = workspace.join("node_modules");
    sync_injected_deps(&sync_opts(workspace, &modules_dir, &manifest))
        .expect("sync should refresh the real copy");

    assert_eq!(
        fs::read_to_string(workspace.join("project-1/src/index.js")).expect("read the source file"),
        "source",
    );
    assert_eq!(
        fs::read_to_string(real_copy.join("distribution/index.js")).expect("read the real copy"),
        "built",
        "the real injected copy still receives the source package files",
    );
}

#[test]
fn sync_refreshes_a_real_copy_that_lives_inside_its_source() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let nested_copy = workspace.join("project-1/example/node_modules/project-1");
    write_file(&nested_copy.join("package.json"), &manifest.to_string());
    write_file(&nested_copy.join("distribution/index.js"), "stale");
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1": ["project-1/example/node_modules/project-1"],
            },
        })
        .to_string(),
    );

    let modules_dir = workspace.join("node_modules");
    sync_injected_deps(&sync_opts(workspace, &modules_dir, &manifest))
        .expect("sync should refresh the nested copy");

    assert_eq!(
        fs::read_to_string(nested_copy.join("distribution/index.js"))
            .expect("read the nested copy"),
        "built",
        "a real injected copy under the source package still receives the package files",
    );
    assert_eq!(
        fs::read_to_string(workspace.join("project-1/src/index.js")).expect("read the source file"),
        "source",
    );
}

#[test]
fn a_poll_leaves_the_source_alone_when_a_link_replaced_the_copy() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let target = workspace.join("project-2/node_modules/project-1");
    write_file(&target.join("package.json"), &manifest.to_string());
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": { "project-1": ["project-2/node_modules/project-1"] },
        })
        .to_string(),
    );
    let modules_dir = workspace.join("node_modules");
    let sources = injected_edit_sources(&sync_opts(workspace, &modules_dir, &manifest));
    let [source] = sources.as_slice() else { panic!("project-1 is the only source") };

    publish_to_targets(source, SystemTime::UNIX_EPOCH);
    assert!(target.join("distribution/index.js").exists(), "a poll publishes into the copy");

    fs::remove_dir_all(&target).expect("remove the copy");
    symlink_dir(&workspace.join("project-1"), &target);
    publish_to_targets(source, SystemTime::UNIX_EPOCH);

    assert_eq!(
        fs::read_to_string(workspace.join("project-1/src/index.js")).expect("read the source file"),
        "source",
    );
}

#[test]
fn sync_relinks_consumer_bins_when_every_recorded_copy_is_a_source_symlink() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    write_file(
        &workspace.join("package.json"),
        &serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    );
    write_file(&workspace.join("pnpm-workspace.yaml"), "packages:\n  - 'project-*'\n");
    let manifest_before = serde_json::json!({
        "name": "project-1",
        "version": "1.0.0",
    });
    let manifest_after = serde_json::json!({
        "name": "project-1",
        "version": "1.0.0",
        "bin": { "current": "bin/current" },
    });
    write_file(&workspace.join("project-1/package.json"), &manifest_after.to_string());
    write_file(&workspace.join("project-1/bin/current"), "#!/usr/bin/env node\n");
    write_file(
        &workspace.join("project-2/package.json"),
        &serde_json::json!({
            "name": "project-2",
            "version": "1.0.0",
            "dependencies": { "project-1": "workspace:*" },
        })
        .to_string(),
    );
    let target = workspace.join("project-2/node_modules/project-1");
    symlink_dir(&workspace.join("project-1"), &target);
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": {
                "project-1": ["project-2/node_modules/project-1"],
            },
        })
        .to_string(),
    );

    let modules_dir = workspace.join("node_modules");
    sync_injected_deps(&SyncInjectedDeps {
        manifest_before_scripts: Some(&manifest_before),
        ..sync_opts(workspace, &modules_dir, &manifest_before)
    })
    .expect("sync should relink consumer bins");

    assert!(
        workspace.join("project-2/node_modules/.bin/current").exists(),
        "the consumer still receives a shim for a bin the script added",
    );
}

#[test]
fn sync_leaves_a_directory_outside_the_source_alone_when_the_recorded_copy_links_to_it() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let other_checkout = workspace.join("other-checkout");
    write_file(&other_checkout.join("src/index.js"), "other");
    symlink_dir(&other_checkout, &workspace.join("project-2/node_modules/project-1"));
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": { "project-1": ["project-2/node_modules/project-1"] },
        })
        .to_string(),
    );

    let modules_dir = workspace.join("node_modules");
    sync_injected_deps(&sync_opts(workspace, &modules_dir, &manifest))
        .expect("sync should skip the symlink");

    assert_eq!(
        fs::read_to_string(other_checkout.join("src/index.js")).expect("read the linked file"),
        "other",
    );
    assert!(!other_checkout.join("distribution").exists());
}

#[test]
fn a_saved_manifest_is_not_replaced_through_a_symlink_to_its_project() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = workspace.join("lib/package.json");
    write_file(&manifest, "old");
    symlink_dir(&workspace.join("lib"), &workspace.join("app/node_modules/lib"));
    write_file(
        &workspace.join("node_modules/.modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": { "lib": ["app/node_modules/lib"] },
        })
        .to_string(),
    );

    let manifests = InjectedManifests::before_save(
        workspace,
        &workspace.join("node_modules"),
        [manifest.as_path()],
    )
    .expect("read the manifests");
    write_file(&manifest, "new");
    let hardlink = workspace.join("hardlink.json");
    fs::hard_link(&manifest, &hardlink).expect("hardlink the manifest");
    manifests.refresh().expect("refresh the copies");

    write_file(&manifest, "newer");
    assert_eq!(
        fs::read_to_string(&hardlink).expect("read the hardlink"),
        "newer",
        "the refresh keeps the project's manifest the same file",
    );
}

#[cfg(unix)]
#[test]
fn sync_fails_when_a_recorded_path_cannot_be_checked_for_a_link() {
    let dir = TempDir::new().expect("temp dir");
    let workspace = dir.path();
    let manifest = write_packlist_source(workspace);
    let modules_dir = workspace.join("node_modules");
    write_file(
        &modules_dir.join(".modules.yaml"),
        &serde_json::json!({
            "virtualStoreDir": "node_modules/.pnpm",
            "injectedDeps": { "project-1": ["loop/project-1"] },
        })
        .to_string(),
    );
    std::os::unix::fs::symlink("loop", workspace.join("loop")).expect("link loop to itself");

    let error = sync_injected_deps(&sync_opts(workspace, &modules_dir, &manifest))
        .expect_err("the check of the recorded path fails");

    eprintln!("{error}");
    assert!(matches!(
        error,
        SyncInjectedDepsError::Patch(PatchError::Stat { path, .. })
            if path == workspace.join("loop/project-1")
    ));
}
