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

/// Whether `foo` reaches `baz` through a symlink to `baz`'s source, which the
/// gate must then hold to its modules directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Baz {
    Linked,
    Unlinked,
}

/// Installs `foo` alone and removes `baz`'s modules directory. The gate then
/// refuses a filtered command on `foo` exactly when `baz` is linked. With a
/// shared lockfile the same holds for a command run from `foo`'s directory.
/// Under dedicated lockfiles that command checks `foo`'s own install alone.
fn assert_gate_after_installing_foo(layout: &str, projects: [(&str, Value); 3], reach_of_baz: Baz) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        json!({ "name": "workspace-root", "version": "0.0.0" }).to_string(),
    )
    .expect("write root package.json");
    // A project virtual store keeps the injected copies, and the symlinks
    // `links_to` looks for, under the workspace.
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{layout}virtualStoreType: project\npackages:\n  - packages/*\n"),
    )
    .expect("write pnpm-workspace.yaml");
    for (name, fields) in projects {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create workspace project");
        let mut manifest = json!({ "name": name, "version": "1.0.0" });
        let Value::Object(fields) = fields else { panic!("the fields must be an object") };
        manifest
            .as_object_mut()
            .expect("a manifest object")
            .extend(fields);
        fs::write(project.join("package.json"), manifest.to_string()).expect("write package.json");
    }

    pnpm_in(&workspace)
        .with_args(["--filter", "foo", "install"])
        .assert()
        .success();
    let baz_dir = workspace.join("packages/baz");
    if reach_of_baz == Baz::Linked {
        assert!(
            links_to(&workspace, &baz_dir.canonicalize().expect("canonicalize baz")),
            "{layout:?}: the install must link baz's source",
        );
    }
    let baz_modules = baz_dir.join("node_modules");
    if baz_modules.exists() {
        fs::remove_dir_all(&baz_modules).expect("remove baz's node_modules");
    }

    let filtered = pnpm_in(&workspace)
        .with_args(["--config.verify-deps-before-run=error", "--filter", "foo", "exec", "node"])
        .with_args(["-e", "0"])
        .output()
        .expect("spawn pnpm exec");
    assert_gate(layout, "a filtered exec", &filtered, reach_of_baz);
    if layout == SHARED_LOCKFILE {
        let from_project = pnpm_in(&workspace.join("packages/foo"))
            .with_args(["--config.verify-deps-before-run=error", "exec", "node", "-e", "0"])
            .output()
            .expect("spawn pnpm exec");
        assert_gate(layout, "an exec from the project", &from_project, reach_of_baz);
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

fn assert_gate(layout: &str, command: &str, output: &Output, reach_of_baz: Baz) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    match reach_of_baz {
        Baz::Linked => assert!(
            !output.status.success() && stderr.contains("ERR_PNPM_VERIFY_DEPS_BEFORE_RUN"),
            "{layout:?}: {command} must refuse while baz, a symlinked project, has no modules directory:\n{stderr}",
        ),
        Baz::Unlinked => assert!(
            output.status.success(),
            "{layout:?}: {command} must run, since nothing links baz:\n{stderr}",
        ),
    }
}

/// An injected copy of `bar` keeps `bar`'s `link:` dependency a symlink to
/// `baz`'s source.
#[test]
fn a_link_dependency_of_an_injected_copy_is_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_after_installing_foo(
            layout,
            [
                ("foo", json!({ "dependencies": { "bar": "workspace:*" } })),
                ("bar", json!({ "dependencies": { "baz": "link:../baz" } })),
                ("baz", json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })),
            ],
            Baz::Linked,
        );
    }
}

/// An injected copy installs no dev dependencies.
#[test]
fn a_dev_link_dependency_of_an_injected_copy_is_not_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_after_installing_foo(
            layout,
            [
                ("foo", json!({ "dependencies": { "bar": "workspace:*" } })),
                ("bar", json!({ "devDependencies": { "baz": "link:../baz" } })),
                ("baz", json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })),
            ],
            Baz::Unlinked,
        );
    }
}

/// A bare directory path resolves to a `link:` dependency.
#[test]
fn a_bare_path_dependency_is_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_after_installing_foo(
            layout,
            [
                ("foo", json!({ "dependencies": { "baz": "../baz" } })),
                ("bar", json!({})),
                ("baz", json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })),
            ],
            Baz::Linked,
        );
    }
}

/// `dependenciesMeta` injects a bare directory path as a copy.
#[test]
fn an_injected_bare_path_dependency_is_not_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_after_installing_foo(
            layout,
            [
                (
                    "foo",
                    json!({
                        "dependencies": { "baz": "../baz" },
                        "dependenciesMeta": { "baz": { "injected": true } },
                    }),
                ),
                ("bar", json!({})),
                ("baz", json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })),
            ],
            Baz::Unlinked,
        );
    }
}

/// A dev `link:` alias of a copied project does not make the copy's
/// production edge to the same project a link.
#[test]
fn a_dev_link_alias_beside_a_copied_dependency_is_not_held() {
    for layout in [DEDICATED_LOCKFILES, SHARED_LOCKFILE] {
        assert_gate_after_installing_foo(
            layout,
            [
                ("foo", json!({ "dependencies": { "bar": "workspace:*" } })),
                (
                    "bar",
                    json!({
                        "dependencies": { "baz": "workspace:*" },
                        "devDependencies": { "baz-source": "link:../baz" },
                    }),
                ),
                ("baz", json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })),
            ],
            Baz::Unlinked,
        );
    }
}
