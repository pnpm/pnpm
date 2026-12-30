//! A project whose `publishConfig.directory` is outside the project. A frozen
//! install accepts the lockfile a plain install wrote for its dependents.

use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    assert_failure,
    read_manifest,
    write_manifest_value,
};
use serde_json::{
    Value,
    json,
};
use std::fs;

const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";

/// `app` depends on `publisher`, which publishes from `publish_dir`, a path
/// relative to the workspace. `built` is the manifest there.
fn fixture(settings: &str, publish_dir: &str, publisher: Value, built: &Value) -> WorkspaceFixture {
    let workspace = WorkspaceFixture::new();
    workspace.append_workspace_yaml(settings);
    workspace.write_root_manifest("root", ManifestDeps::default());
    let project = workspace.project("publisher", "publisher", ManifestDeps::default());
    let mut manifest = json!({
        "name": "publisher",
        "version": "1.0.0",
        "publishConfig": { "directory": format!("../../{publish_dir}") },
    });
    let Value::Object(fields) = publisher else { panic!("the fields are an object") };
    manifest
        .as_object_mut()
        .expect("a manifest object")
        .extend(fields);
    write_manifest_value(&project, &manifest);
    let dir = workspace.workspace.join(publish_dir);
    fs::create_dir_all(&dir).expect("create the publish directory");
    write_manifest_value(&dir, built);
    workspace.project(
        "app",
        "app",
        ManifestDeps { prod: &[("publisher", "workspace:^1.0.0")], ..Default::default() },
    );
    workspace
}

fn lockfile_text(workspace: &WorkspaceFixture) -> String {
    fs::read_to_string(workspace.workspace.join("pnpm-lock.yaml")).expect("read the lockfile")
}

fn assert_frozen_install_passes(workspace: &WorkspaceFixture) {
    let lockfile = lockfile_text(workspace);
    workspace.run(["install", "--frozen-lockfile"]);
    assert_eq!(lockfile_text(workspace), lockfile);
}

const COPIED: &str = "injectWorkspacePackages: true\ndedupeInjectedDeps: false\n";
const COPIED_V13: &str =
    "injectWorkspacePackages: true\ndedupeInjectedDeps: false\nlockfile:\n  format: v13\n";

#[test]
fn a_frozen_install_reads_the_publishing_project() {
    let sibling = json!({ "name": "lib", "version": "2.0.0" });
    let built = json!({ "name": "publisher", "version": "2.0.0" });
    for settings in ["", COPIED, COPIED_V13] {
        for (publish_dir, manifest) in [("packages/lib", &sibling), ("dist/publisher", &built)] {
            eprintln!("{publish_dir} {settings}");
            let publisher = json!({ "dependencies": { DEP: "^100.0.0" } });
            let workspace = fixture(settings, publish_dir, publisher, manifest);
            workspace.run(["install"]);
            assert_frozen_install_passes(&workspace);
        }
    }
}

/// The publishing project is among the projects these installs leave out.
#[test]
fn a_frozen_install_of_one_project_reads_the_publishing_project() {
    let sibling = json!({ "name": "lib", "version": "2.0.0" });
    for settings in ["", COPIED, COPIED_V13] {
        for shared in [true, false] {
            let settings = format!("{settings}sharedWorkspaceLockfile: {shared}\n");
            eprintln!("{settings}");
            let publisher = json!({ "dependencies": { DEP: "^100.0.0" } });
            let workspace = fixture(&settings, "packages/lib", publisher, &sibling);
            workspace.run(["install"]);
            workspace.run(["--filter", "app", "install", "--frozen-lockfile"]);
        }
    }
}

#[test]
fn a_frozen_install_reads_the_peers_of_the_publishing_project() {
    let publisher = json!({ "peerDependencies": { DEP: "^100.0.0" } });
    let sibling = json!({
        "name": "lib",
        "version": "1.0.0",
        "peerDependencies": { DEP: "100.1.0" },
    });
    let workspace = fixture(COPIED, "packages/lib", publisher, &sibling);
    workspace.run(["install"]);
    assert_frozen_install_passes(&workspace);
}

#[test]
fn a_frozen_install_rejects_an_edited_publishing_project() {
    let sibling = json!({ "name": "lib", "version": "1.0.0" });
    for (settings, edited) in [
        ("", json!({ "version": "2.0.0" })),
        (COPIED, json!({ "peerDependencies": { DEP: "^100.0.0" } })),
    ] {
        let workspace = fixture(settings, "packages/lib", json!({}), &sibling);
        workspace.run(["install"]);
        let project = workspace.workspace.join("packages/publisher");
        let mut manifest = read_manifest(&project);
        let Value::Object(edited) = edited else { panic!("the fields are an object") };
        manifest
            .as_object_mut()
            .expect("a manifest object")
            .extend(edited);
        write_manifest_value(&project, &manifest);
        assert_failure(&workspace.command_at(
            &workspace.workspace,
            ["install", "--frozen-lockfile"],
        ));
    }
}

#[test]
fn an_update_moves_the_range_the_copy_of_the_publishing_project_records() {
    let sibling = json!({
        "name": "lib",
        "version": "1.0.0",
        "dependencies": { DEP: "100.0.0" },
    });
    let publisher = json!({ "dependencies": { DEP: "^100.0.0" } });
    let workspace = fixture(COPIED_V13, "packages/lib", publisher, &sibling);
    workspace.append_workspace_yaml("autoDedupe: false\n");
    workspace.run(["install"]);
    let project = workspace.workspace.join("packages/publisher");
    workspace.run_at(&project, ["--no-recursive", "update"]);
    assert_eq!(read_manifest(&project)["dependencies"][DEP], "^100.1.0");
    assert_frozen_install_passes(&workspace);
}

#[test]
fn a_frozen_install_finds_the_publishing_project_through_a_nested_path() {
    let sibling = json!({ "name": "lib", "version": "2.0.0" });
    let publisher = json!({
        "dependencies": { DEP: "^100.0.0" },
        "publishConfig": { "directory": "build/../../lib" },
    });
    for settings in ["", COPIED, COPIED_V13] {
        let workspace = fixture(settings, "packages/lib", publisher.clone(), &sibling);
        workspace.run(["install"]);
        assert_frozen_install_passes(&workspace);
    }
}

#[test]
fn a_frozen_install_reads_the_linked_version_of_two_that_share_a_directory() {
    let built = json!({ "name": "publisher", "version": "0.0.0" });
    let publisher = json!({ "version": "2.0.0" });
    let workspace = fixture("", "dist/publisher", publisher, &built);
    let other = workspace.project("other", "publisher", ManifestDeps::default());
    write_manifest_value(
        &other,
        &json!({
            "name": "publisher",
            "version": "1.0.0",
            "publishConfig": { "directory": "../../dist/publisher" },
        }),
    );
    for range in ["workspace:^1.0.0", "workspace:^2.0.0"] {
        workspace.project(
            "app",
            "app",
            ManifestDeps { prod: &[("publisher", range)], ..Default::default() },
        );
        workspace.run(["install"]);
        assert_frozen_install_passes(&workspace);
    }
}

/// The built manifest still has the version the range asks for, or is gone.
#[test]
fn a_frozen_install_rejects_a_link_to_a_publisher_that_left_the_range() {
    let built = json!({ "name": "publisher", "version": "1.0.0" });
    for keep_build in [true, false] {
        let workspace = fixture("", "dist/publisher", json!({}), &built);
        workspace.run(["install"]);
        let project = workspace.workspace.join("packages/publisher");
        let mut manifest = read_manifest(&project);
        manifest["version"] = json!("2.0.0");
        write_manifest_value(&project, &manifest);
        if !keep_build {
            fs::remove_dir_all(workspace.workspace.join("dist")).expect("remove the build");
        }
        assert_failure(&workspace.command_at(
            &workspace.workspace,
            ["install", "--frozen-lockfile"],
        ));
    }
}

#[test]
fn a_frozen_install_accepts_a_publisher_that_links_itself() {
    let sibling = json!({ "name": "lib", "version": "2.0.0" });
    for shared in [true, false] {
        let settings = format!("sharedWorkspaceLockfile: {shared}\n");
        let publisher = json!({ "dependencies": { "publisher": "workspace:^1.0.0" } });
        let workspace = fixture(&settings, "packages/lib", publisher, &sibling);
        workspace.run(["install"]);
        workspace.run(["install", "--frozen-lockfile"]);
    }
}
