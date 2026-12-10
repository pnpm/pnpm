//! The `verify-deps-before-run` gate in the layouts where every injected
//! workspace dependency is a copy: dedicated lockfiles, or a shared lockfile
//! with `dedupeInjectedDeps: false`. A copy needs no install of its project,
//! but a symlink to a project's source still does.

use crate::_utils::pnpm_in;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
    process::Output,
};

const DEDICATED_LOCKFILES: &str = "sharedWorkspaceLockfile: false\ninjectWorkspacePackages: true\n";
const SHARED_LOCKFILE: &str = "injectWorkspacePackages: true\ndedupeInjectedDeps: false\n";

/// Installs `foo` alone, removes `baz`'s modules directory, and asserts that
/// the gate refuses a filtered command on `foo`. With a shared lockfile it
/// also refuses a command run from `foo`'s directory. Under dedicated
/// lockfiles that command checks `foo`'s own install alone.
fn assert_gate_holds_baz(layout: &str, projects: [(&str, Value); 3]) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "workspace-root", "version": "0.0.0" }).to_string(),
    )
    .expect("write root package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{layout}packages:\n  - packages/*\n"),
    )
    .expect("write pnpm-workspace.yaml");
    for (name, dependencies) in projects {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create workspace project");
        let manifest = json!({ "name": name, "version": "1.0.0", "dependencies": dependencies });
        fs::write(project.join("package.json"), manifest.to_string()).expect("write package.json");
    }

    pnpm_in(&workspace)
        .with_args(["--filter", "foo", "install"])
        .assert()
        .success();
    let linked_project = workspace.join("packages/baz");
    assert!(
        links_to(&workspace, &linked_project.canonicalize().expect("canonicalize baz")),
        "{layout:?}: the install must link baz's source",
    );
    let baz_modules = linked_project.join("node_modules");
    if baz_modules.exists() {
        fs::remove_dir_all(&baz_modules).expect("remove baz's node_modules");
    }

    let filtered = pnpm_in(&workspace)
        .with_args(["--config.verify-deps-before-run=error", "--filter", "foo", "exec", "node"])
        .with_args(["-e", "0"])
        .output()
        .expect("spawn pnpm exec");
    assert_refused(layout, "a filtered exec", &filtered);
    if layout == SHARED_LOCKFILE {
        let from_project = pnpm_in(&workspace.join("packages/foo"))
            .with_args(["--config.verify-deps-before-run=error", "exec", "node", "-e", "0"])
            .output()
            .expect("spawn pnpm exec");
        assert_refused(layout, "an exec from the project", &from_project);
    }

    drop((root, mock_instance));
}

/// Whether a symlink under `dir` points at `target`.
fn links_to(dir: &Path, target: &Path) -> bool {
    fs::read_dir(dir)
        .expect("read dir")
        .map(|entry| entry.expect("dir entry"))
        .map(|entry| entry.path())
        .any(|path| {
            let file_type = fs::symlink_metadata(&path).expect("stat").file_type();
            if file_type.is_symlink() {
                return path
                    .canonicalize()
                    .is_ok_and(|resolved| resolved == target);
            }
            file_type.is_dir() && links_to(&path, target)
        })
}

fn assert_refused(layout: &str, command: &str, output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("ERR_PNPM_VERIFY_DEPS_BEFORE_RUN"),
        "{layout:?}: {command} must refuse while baz, a symlinked project, has no modules directory:\n{stderr}",
    );
}

/// An injected copy of `bar` keeps `bar`'s `link:` dependency a symlink to
/// `baz`'s source.
#[test]
fn a_link_dependency_of_an_injected_copy_is_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_holds_baz(
            layout,
            [
                ("foo", json!({ "bar": "workspace:*" })),
                ("bar", json!({ "baz": "link:../baz" })),
                ("baz", json!({ "@pnpm.e2e/foo": "100.0.0" })),
            ],
        );
    }
}

/// A bare directory path resolves to a `link:` dependency.
#[test]
fn a_bare_path_dependency_is_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_holds_baz(
            layout,
            [
                ("foo", json!({ "baz": "../baz" })),
                ("bar", json!({})),
                ("baz", json!({ "@pnpm.e2e/foo": "100.0.0" })),
            ],
        );
    }
}
