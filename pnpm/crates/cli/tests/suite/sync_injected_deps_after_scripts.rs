//! End-to-end coverage for `syncInjectedDepsAfterScripts`.
//!
//! An injected dependency is a tree of hardlinks into the virtual
//! store, so a build script that rewrites the source package leaves
//! every injected copy pointing at the old inodes. The setting names
//! the scripts after which those copies are refreshed.

use crate::_utils::{
    pnpm_in,
    wait_for_child_output,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::is_symlink_or_junction,
};
use std::{
    fs,
    path::Path,
};

/// The injected copies of `project-1` inside the virtual store: every
/// `project-1` directory under `node_modules/.pnpm`.
struct StopChild(Option<std::process::Child>);

impl Drop for StopChild {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn injected_copies(workspace: &Path) -> Vec<std::path::PathBuf> {
    let virtual_store = workspace.join("node_modules/.pnpm");
    let mut copies: Vec<_> = fs::read_dir(&virtual_store)
        .expect("read the virtual store")
        .filter_map(|entry| {
            let slot = entry.expect("read a virtual-store entry").path();
            let candidate = slot.join("node_modules/project-1");
            candidate.is_dir().then_some(candidate)
        })
        .collect();
    copies.sort();
    copies
}

fn write_workspace(workspace: &Path, sync_after: &str) {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "packages:\n  - 'project-*'\ninjectWorkspacePackages: true\ndedupeInjectedDeps: false\n{sync_after}",
        ),
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    fs::create_dir_all(workspace.join("project-1/distribution")).expect("mkdir project-1");
    fs::write(
        workspace.join("project-1/package.json"),
        serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "scripts": { "build": "node build.cjs" },
        })
        .to_string(),
    )
    .expect("write project-1 package.json");
    fs::write(
        workspace.join("project-1/build.cjs"),
        "require('fs').writeFileSync(__dirname + '/distribution/generated.js', 'generated')\n",
    )
    .expect("write project-1 build script");
    fs::write(workspace.join("project-1/distribution/index.js"), "original")
        .expect("write project-1 output");

    fs::create_dir_all(workspace.join("project-2")).expect("mkdir project-2");
    fs::write(
        workspace.join("project-2/package.json"),
        serde_json::json!({
            "name": "project-2",
            "version": "1.0.0",
            "dependencies": { "project-1": "workspace:1.0.0" },
        })
        .to_string(),
    )
    .expect("write project-2 package.json");
}

#[test]
fn a_listed_script_refreshes_every_injected_copy() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - build\n");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let copies = injected_copies(&workspace);
    assert!(!copies.is_empty(), "the install should have injected project-1 somewhere");

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    for copy in &copies {
        assert_eq!(
            fs::read_to_string(copy.join("distribution/generated.js"))
                .expect("read the refreshed injected copy"),
            "generated",
            "the injected copy at {copy:?} should have gained the generated file",
        );
    }

    drop((mock_instance, root));
}

#[test]
fn a_listed_script_recreates_a_missing_injected_copy() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - build\n");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let copies = injected_copies(&workspace);
    assert!(!copies.is_empty(), "the install should have injected project-1 somewhere");
    for copy in &copies {
        fs::remove_dir_all(copy).expect("remove the injected copy");
    }

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    for copy in &copies {
        for (path, content) in
            [("distribution/index.js", "original"), ("distribution/generated.js", "generated")]
        {
            assert_eq!(
                fs::read_to_string(copy.join(path)).expect("read the recreated injected copy"),
                content,
                "{path} in the injected copy at {copy:?}",
            );
        }
        assert!(copy.join("package.json").is_file(), "the manifest is at the root of {copy:?}");
    }

    drop((mock_instance, root));
}

/// The install copies only the files the manifest lists, so the sync after
/// the script adds none of the others.
#[test]
fn a_listed_script_refreshes_only_the_files_the_manifest_lists() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - build\n");
    fs::write(
        workspace.join("project-1/package.json"),
        serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "files": ["distribution"],
            "scripts": { "build": "node build.cjs" },
        })
        .to_string(),
    )
    .expect("write project-1 package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    let copies = injected_copies(&workspace);
    assert!(!copies.is_empty(), "the install should have injected project-1 somewhere");
    for copy in &copies {
        assert!(copy.join("distribution/generated.js").exists(), "{copy:?}");
        assert!(!copy.join("build.cjs").exists(), "{copy:?} holds a file `files` leaves out");
    }

    drop((root, mock_instance));
}

#[test]
fn an_unlisted_script_leaves_the_injected_copies_alone() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let copies = injected_copies(&workspace);
    assert!(!copies.is_empty(), "the install should have injected project-1 somewhere");

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    for copy in &copies {
        assert!(
            !copy.join("distribution/generated.js").exists(),
            "the injected copy at {copy:?} should not have gained the generated file",
        );
    }

    drop((mock_instance, root));
}

/// A long-running script listed in `syncInjectedDepsAfterScripts` publishes
/// injected copies before it exits. The published file is its own inode, so
/// a watcher on the injected directory sees the write.
#[test]
fn a_listed_script_publishes_injected_edits_before_it_exits() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - dev\n");
    fs::write(
        workspace.join("project-1/package.json"),
        serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "scripts": {
                "dev": "node dev.cjs",
            },
        })
        .to_string(),
    )
    .expect("write the dev script manifest");
    fs::write(
        workspace.join("project-1/dev.cjs"),
        "require('fs').writeFileSync(__dirname + '/distribution/live.js', 'live')\nsetInterval(() => {}, 1000)\n",
    )
    .expect("write the dev script");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let copies = injected_copies(&workspace);
    assert!(!copies.is_empty(), "the install should have injected project-1 somewhere");

    let mut child = StopChild(Some(
        pnpm_in(&workspace.join("project-1"))
            .with_args(["run", "dev"])
            .spawn()
            .expect("spawn the dev script"),
    ));
    let live = copies[0].join("distribution/live.js");
    wait_for_child_output(child.0.as_mut().expect("child"), &live, "live");
    let source = workspace.join("project-1/distribution/live.js");
    for copy in &copies {
        let path = copy.join("distribution/live.js");
        assert_eq!(fs::read_to_string(&path).expect("read the injected copy"), "live");
        assert!(
            !same_file::is_same_file(&source, &path).unwrap(),
            "the injected file at {path:?} is its own inode, so a watcher on it sees the write",
        );
    }

    drop((mock_instance, root));
}

/// A lockfile can carry an injected copy no project reaches: pnpm 11
/// leaves the snapshot behind when `dedupeInjectedDeps` turns an
/// importer's copy back into a `link:`. A fresh install materializes
/// that copy and the virtual-store sweep removes it again, so
/// `.modules.yaml` must not record it, or the sync after the script
/// creates it again.
#[test]
fn a_copy_no_project_reaches_is_not_recorded_for_the_sync() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - build\n");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    // The shape of a fresh clone: the stale snapshot is in the lockfile
    // and nothing is installed yet, so the sweep runs.
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = fs::read_to_string(&lockfile_path).expect("read the lockfile");
    lockfile.push_str("  'project-1@file:project-1(is-positive@1.0.0)': {}\n");
    fs::write(&lockfile_path, lockfile).expect("write the lockfile");

    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect(".modules.yaml must exist after an install");
    let recorded: Vec<_> = modules.injected_deps
        .expect("the install injected project-1")
        .into_values()
        .flatten()
        .collect();
    assert_eq!(recorded.len(), 1, "only the copy project-2 depends on is recorded: {recorded:?}");
    for target in &recorded {
        assert!(workspace.join(target).is_dir(), "the recorded copy {target:?} should exist");
    }

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    for copy in &injected_copies(&workspace) {
        assert_eq!(
            fs::read_to_string(copy.join("distribution/generated.js"))
                .expect("read the refreshed injected copy"),
            "generated",
            "the injected copy at {copy:?} should have gained the generated file",
        );
    }

    drop((mock_instance, root));
}

/// The setting reaches a non-workspace project through `PNPM_CONFIG_*`,
/// which every schema key reads. A script that already succeeded must
/// not have the run fail behind it.
#[test]
fn a_project_outside_a_workspace_still_runs_the_script() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "solo",
            "version": "1.0.0",
            "scripts": { "build": "node --version" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_SYNC_INJECTED_DEPS_AFTER_SCRIPTS", r#"["build"]"#)
        .with_args(["run", "build"])
        .assert()
        .success();

    drop(root);
}

/// Every `.bin` directory under `dir` that holds a shim named `bin_name`,
/// counting the Windows shim set as one.
fn bin_dirs_holding(dir: &Path, bin_name: &str) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, bin_name: &str, found: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            if path
                .file_name()
                .is_some_and(|name| name == ".bin")
            {
                let holds =
                    [bin_name.to_string(), format!("{bin_name}.CMD"), format!("{bin_name}.ps1")]
                        .iter()
                        .any(|candidate| path.join(candidate).exists());
                if holds {
                    found.push(path.clone());
                }
            }
            walk(&path, bin_name, found);
        }
    }
    let mut found = Vec::new();
    walk(dir, bin_name, &mut found);
    found.sort();
    found
}

#[test]
fn a_listed_script_removes_the_link_of_a_bin_it_dropped() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace(&workspace, "syncInjectedDepsAfterScripts:\n  - build\n");

    // Give project-1 two bins and a build script that drops one of them the
    // way a step regenerating package.json would.
    fs::create_dir_all(workspace.join("project-1/bin")).expect("mkdir project-1/bin");
    fs::write(workspace.join("project-1/bin/kept.js"), "#!/usr/bin/env node\n")
        .expect("write kept bin");
    fs::write(workspace.join("project-1/bin/dropped.js"), "#!/usr/bin/env node\n")
        .expect("write dropped bin");
    fs::write(
        workspace.join("project-1/package.json"),
        serde_json::json!({
            "name": "project-1",
            "version": "1.0.0",
            "bin": { "kept-cli": "bin/kept.js", "dropped-cli": "bin/dropped.js" },
            "scripts": { "build": "node drop-bin.cjs" },
        })
        .to_string(),
    )
    .expect("write project-1 package.json");
    fs::write(
        workspace.join("project-1/drop-bin.cjs"),
        concat!(
            "const fs = require('fs')\n",
            "const p = __dirname + '/package.json'\n",
            "const m = JSON.parse(fs.readFileSync(p, 'utf8'))\n",
            "delete m.bin['dropped-cli']\n",
            "fs.writeFileSync(p, JSON.stringify(m, null, 2))\n",
        ),
    )
    .expect("write drop-bin.cjs");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(
        !bin_dirs_holding(&workspace, "dropped-cli").is_empty(),
        "the install should have linked the bin somewhere",
    );

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();

    assert_eq!(
        bin_dirs_holding(&workspace, "dropped-cli"),
        Vec::<std::path::PathBuf>::new(),
        "the shim of the dropped bin should be gone everywhere",
    );
    assert!(
        !bin_dirs_holding(&workspace, "kept-cli").is_empty(),
        "the bin the script kept should still be linked",
    );
    if cfg!(unix) {
        for bin_dir in bin_dirs_holding(&workspace, "kept-cli") {
            let shim =
                fs::read_to_string(bin_dir.join("kept-cli")).expect("read the relinked shim");
            let target = shim
                .lines()
                .find_map(|line| line.strip_prefix("# cmd-shim-target="))
                .expect("a target marker");
            assert!(
                Path::new(target).is_relative(),
                "the shim in {bin_dir:?} must name its target relative to itself:\n{shim}",
            );
        }
    }

    drop((mock_instance, root));
}

#[test]
fn a_listed_script_syncs_the_copies_of_a_package_that_publishes_from_a_directory() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // A `**` pattern would make the built `lib/dist` a workspace project too.
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - app\n  - lib\ndedupeInjectedDeps: false\nsyncInjectedDepsAfterScripts:\n  - build\n",
    )
    .expect("write pnpm-workspace.yaml");
    for (dir, manifest) in [
        (
            "app",
            serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "dependencies": { "lib": "workspace:*" },
                "dependenciesMeta": { "lib": { "injected": true } },
            }),
        ),
        (
            "lib",
            serde_json::json!({
                "name": "lib",
                "version": "1.0.0",
                "publishConfig": { "directory": "dist" },
                "scripts": { "prepare": "node build.cjs", "build": "node build.cjs" },
            }),
        ),
    ] {
        fs::create_dir_all(workspace.join(dir)).expect("create a project");
        fs::write(workspace.join(dir).join("package.json"), manifest.to_string())
            .expect("write a manifest");
    }
    // Replaces dist, so the new files share no inode with the injected copy.
    fs::write(
        workspace.join("lib/build.cjs"),
        "const fs = require('fs')\n\
         fs.rmSync(__dirname + '/dist', { recursive: true, force: true })\n\
         fs.mkdirSync(__dirname + '/dist')\n\
         fs.writeFileSync(__dirname + '/dist/package.json', JSON.stringify({ name: 'lib', version: '1.0.0' }))\n\
         fs.writeFileSync(__dirname + '/dist/index.js', fs.readFileSync(__dirname + '/src.js'))\n",
    )
    .expect("write the build script");
    fs::write(workspace.join("lib/src.js"), "v1").expect("write the source");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let copy = fs::canonicalize(workspace.join("app/node_modules/lib")).expect("find the copy");
    assert_eq!(fs::read_to_string(copy.join("index.js")).expect("read the copy"), "v1");

    fs::write(workspace.join("lib/src.js"), "v2").expect("edit the source");
    pnpm_in(&workspace.join("lib"))
        .with_args(["run", "build"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(copy.join("index.js")).expect("read the copy"), "v2");

    drop((root, mock_instance));
}

/// `project-2` depends on `project-1` directly and through the injected
/// `vendor-tool`. The hoisted linker records a copy of `project-1` in
/// `project-2/node_modules`, and the direct dependency then puts a symlink to
/// the source there.
fn write_workspace_with_a_symlink_at_a_recorded_copy(workspace: &Path) {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - 'project-*'\nnodeLinker: hoisted\nhoistingLimits: workspaces\ninjectWorkspacePackages: true\nsyncInjectedDepsAfterScripts:\n  - build\n",
    )
    .expect("write pnpm-workspace.yaml");
    let manifests = [
        (".", serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true })),
        (
            "project-1",
            serde_json::json!({
                "name": "project-1",
                "version": "1.0.0",
                "files": ["distribution"],
                "scripts": { "build": "node build.cjs" },
            }),
        ),
        (
            "project-2",
            serde_json::json!({
                "name": "project-2",
                "version": "1.0.0",
                "dependencies": {
                    "project-1": "workspace:1.0.0",
                    "vendor-tool": "file:../vendor-tool",
                },
            }),
        ),
        (
            "vendor-tool",
            serde_json::json!({
                "name": "vendor-tool",
                "version": "1.0.0",
                "dependencies": { "project-1": "workspace:*" },
            }),
        ),
    ];
    for (dir, manifest) in manifests {
        fs::create_dir_all(workspace.join(dir)).expect("create the package directory");
        fs::write(workspace.join(dir).join("package.json"), manifest.to_string())
            .expect("write package.json");
    }
    fs::create_dir_all(workspace.join("project-1/src")).expect("mkdir project-1/src");
    fs::write(workspace.join("project-1/src/index.js"), "source").expect("write project-1 source");
    fs::write(
        workspace.join("project-1/build.cjs"),
        "require('fs').mkdirSync(__dirname + '/distribution', { recursive: true })\nrequire('fs').writeFileSync(__dirname + '/distribution/generated.js', 'generated')\n",
    )
    .expect("write project-1 build script");
}

fn assert_project_1_is_built_and_intact(workspace: &Path) {
    let project = workspace.join("project-1");
    assert!(project.join("distribution/generated.js").exists(), "the script ran");
    assert!(project.join("src/index.js").exists(), "the source file must stay");
    assert!(project.join("build.cjs").exists(), "the build script must stay");
}

#[test]
fn a_listed_script_does_not_rewrite_the_source_through_a_recorded_symlink() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_with_a_symlink_at_a_recorded_copy(&workspace);

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let recorded = "project-2/node_modules/project-1";
    assert!(
        is_symlink_or_junction(&workspace.join(recorded)).expect("stat the direct dependency"),
        "the direct dependency is a symlink to the source",
    );
    let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect(".modules.yaml must exist after an install");
    assert_eq!(
        modules.injected_deps.expect("the install records injected copies")["project-1"],
        [recorded],
    );

    pnpm_in(&workspace.join("project-1"))
        .with_args(["run", "build"])
        .assert()
        .success();
    assert_project_1_is_built_and_intact(&workspace);

    drop((root, mock_instance));
}

/// The install syncs after the projects' own lifecycle scripts, whichever
/// scripts `syncInjectedDepsAfterScripts` lists.
#[test]
fn an_install_does_not_rewrite_the_source_through_a_recorded_symlink() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_with_a_symlink_at_a_recorded_copy(&workspace);
    let manifest_path = workspace.join("project-1/package.json");
    let manifest = fs::read_to_string(&manifest_path).expect("read project-1 package.json");
    fs::write(&manifest_path, manifest.replace(r#""build":"#, r#""prepare":"#))
        .expect("rename the script to prepare");

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_project_1_is_built_and_intact(&workspace);

    drop((root, mock_instance));
}
