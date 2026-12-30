//! A command that edits a project's manifest gives the edited dependencies to
//! the injected copies the other projects hold.

use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    read_manifest,
    resolve_node_modules_package,
    write_manifest_value,
};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
};

const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";

/// How `app` holds `lib` while both agree on their dependencies.
#[derive(Debug, Clone, Copy)]
enum InjectedDeps {
    Deduped,
    Copied,
}

/// `app` injects `lib`, which declares [`DEP`] at 100.0.0.
struct InjectionFixture {
    workspace: WorkspaceFixture,
    lib: PathBuf,
    app: PathBuf,
}

impl InjectionFixture {
    fn new(injected_deps: InjectedDeps) -> Self {
        let dedupe_injected_deps = match injected_deps {
            InjectedDeps::Deduped => true,
            InjectedDeps::Copied => false,
        };
        let workspace = WorkspaceFixture::new();
        workspace.append_workspace_yaml(&format!(
            "injectWorkspacePackages: true\ndedupeInjectedDeps: {dedupe_injected_deps}\n",
        ));
        workspace.write_root_manifest("root", ManifestDeps::default());
        let lib = workspace.project(
            "lib",
            "lib",
            ManifestDeps { prod: &[(DEP, "100.0.0")], ..Default::default() },
        );
        let app = workspace.project(
            "app",
            "app",
            ManifestDeps { prod: &[("lib", "workspace:*")], ..Default::default() },
        );
        Self { workspace, lib, app }
    }

    fn write_lib(&self, fields: serde_json::Value) {
        let mut manifest = json!({ "name": "lib", "version": "1.0.0" });
        let serde_json::Value::Object(fields) = fields else { panic!("fields are an object") };
        manifest
            .as_object_mut()
            .expect("a manifest object")
            .extend(fields);
        write_manifest_value(&self.lib, &manifest);
    }

    /// Run `args` in `lib` after an install, and check the version `app` then
    /// reaches and that a frozen install accepts the lockfile the command wrote.
    fn assert_app_reaches(&self, args: &[&str], expected: Option<&str>) {
        self.workspace.run(["install"]);
        self.workspace.run_at(&self.lib, args);
        assert_eq!(self.dep_version_app_reaches().as_deref(), expected);
        self.assert_copy_holds_the_manifest();

        let lockfile = self.workspace.wanted();
        self.workspace.run(["install", "--frozen-lockfile"]);
        assert_eq!(self.workspace.wanted(), lockfile);
        assert_eq!(self.dep_version_app_reaches().as_deref(), expected);
    }

    fn assert_copy_holds_the_manifest(&self) {
        assert_eq!(read_manifest(&self.app.join("node_modules/lib")), read_manifest(&self.lib));
    }

    /// Run `args` in `lib` after an install, and check that `lib` declares
    /// `expected` under `group` and that a frozen install accepts the lockfile.
    fn assert_range_moves(&self, args: &[&str], group: &str, expected: &str) {
        self.workspace.run(["install"]);
        self.workspace.run_at(&self.lib, args);
        assert_eq!(read_manifest(&self.lib)[group][DEP], expected);

        let lockfile = self.lockfile_text();
        self.workspace.run(["install", "--frozen-lockfile"]);
        assert_eq!(self.lockfile_text(), lockfile);
    }

    fn lockfile_text(&self) -> String {
        fs::read_to_string(self.workspace.workspace.join("pnpm-lock.yaml"))
            .expect("read the lockfile")
    }

    /// The version of [`DEP`] that `app` reaches through `lib`.
    fn dep_version_app_reaches(&self) -> Option<String> {
        let lib = fs::canonicalize(self.app.join("node_modules/lib")).expect("lib is installed");
        let manifest = resolve_node_modules_package(&lib, DEP)?.join("package.json");
        let manifest: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(manifest).expect("read the manifest"))
                .expect("parse the manifest");
        Some(
            manifest["version"]
                .as_str()
                .expect("the version is a string")
                .to_string(),
        )
    }
}

fn assert_app_reaches(args: &[&str], expected: Option<&str>) {
    for injected_deps in [InjectedDeps::Deduped, InjectedDeps::Copied] {
        eprintln!("{injected_deps:?}");
        InjectionFixture::new(injected_deps).assert_app_reaches(args, expected);
    }
}

#[test]
fn add_of_a_version_reaches_the_injected_copy() {
    assert_app_reaches(&["add", &format!("{DEP}@100.1.0")], Some("100.1.0"));
}

#[test]
fn update_to_latest_reaches_the_injected_copy() {
    assert_app_reaches(&["update", "--latest"], Some("101.0.0"));
}

#[test]
fn remove_reaches_the_injected_copy() {
    assert_app_reaches(&["remove", DEP], None);
}

/// An update without selectors counts as a full install of the project, but
/// `--workspace` still edits the manifest first.
#[test]
fn update_to_workspace_projects_reaches_the_injected_copy() {
    for injected_deps in [InjectedDeps::Deduped, InjectedDeps::Copied] {
        eprintln!("{injected_deps:?}");
        let fixture = InjectionFixture::new(injected_deps);
        fixture.workspace.project("dep", DEP, ManifestDeps::default());
        fixture.assert_app_reaches(&["update", "--workspace"], Some("1.0.0"));
    }
}

/// `--no-save` hands the install a manifest `readPackage` already rewrote. The
/// injected copy resolves from the manifest on disk, so the hook, which here
/// answers differently the second time, rewrites it once.
#[test]
fn unsaved_update_runs_read_package_once_on_the_injected_copy() {
    let fixture = InjectionFixture::new(InjectedDeps::Copied);
    fs::write(
        fixture.workspace.workspace.join(".pnpmfile.cjs"),
        format!(
            "module.exports = {{ hooks: {{ readPackage (pkg) {{
              if (pkg.name === 'lib') {{
                pkg.dependencies['{DEP}'] =
                  pkg.dependencies['{DEP}'] === '100.0.0' ? '^100.0.0' : '101.0.0'
              }}
              return pkg
            }} }} }}",
        ),
    )
    .expect("write .pnpmfile.cjs");

    fixture.assert_app_reaches(&["update", "--latest", "--no-save"], Some("100.1.0"));
}

/// A compatible update moves the range after the resolution. With this format
/// the lockfile records the ranges an injected copy declares.
#[test]
fn compatible_update_moves_the_range_the_injected_copy_records() {
    for args in [&["update"][..], &["update", "--recursive"], &["update", DEP]] {
        eprintln!("{args:?}");
        let fixture = InjectionFixture::new(InjectedDeps::Copied);
        fixture.workspace.append_workspace_yaml("lockfile:\n  format: v13\n");
        fixture.write_lib(json!({ "dependencies": { DEP: "^100.0.0" } }));
        fixture.assert_range_moves(args, "dependencies", "^100.1.0");
        fixture.assert_copy_holds_the_manifest();
    }
}

#[test]
fn compatible_update_moves_the_range_a_copied_publish_directory_records() {
    let fixture = InjectionFixture::new(InjectedDeps::Copied);
    fixture.workspace.append_workspace_yaml("lockfile:\n  format: v13\n");
    fixture.write_lib(json!({
        "dependencies": { DEP: "^100.0.0" },
        "publishConfig": { "directory": "dist" },
    }));
    let dist = fixture.lib.join("dist");
    fs::create_dir(&dist).expect("create the publish directory");
    let built = json!({ "name": "lib", "version": "1.0.0", "main": "built.js" });
    write_manifest_value(&dist, &built);

    fixture.assert_range_moves(&["update"], "dependencies", "^100.1.0");
    assert_eq!(read_manifest(&fixture.app.join("node_modules/lib")), built);
}

#[test]
fn compatible_update_moves_the_recorded_range_when_a_sibling_publishes_from_the_project() {
    let fixture = InjectionFixture::new(InjectedDeps::Copied);
    fixture.workspace.append_workspace_yaml("lockfile:\n  format: v13\n");
    fixture.write_lib(json!({ "dependencies": { DEP: "^100.0.0" } }));
    let sibling = fixture.workspace.project("sibling", "sibling", ManifestDeps::default());
    write_manifest_value(
        &sibling,
        &json!({
            "name": "sibling",
            "version": "1.0.0",
            "publishConfig": { "directory": "../lib" },
        }),
    );
    fixture.assert_range_moves(&["update"], "dependencies", "^100.1.0");
}

/// Every lockfile format records the peer ranges of an injected copy.
#[test]
fn peer_update_moves_the_peer_range_the_injected_copy_records() {
    for format in ["v9", "v13"] {
        eprintln!("{format}");
        let fixture = InjectionFixture::new(InjectedDeps::Copied);
        fixture.workspace.append_workspace_yaml(&format!("lockfile:\n  format: {format}\n"));
        fixture.write_lib(json!({ "peerDependencies": { DEP: "^100.0.0" } }));
        fixture.assert_range_moves(&["update", "--peer"], "peerDependencies", "^100.1.0");
        fixture.assert_copy_holds_the_manifest();
    }
}

#[test]
fn lockfile_only_leaves_the_manifest_of_the_injected_copy() {
    let fixture = InjectionFixture::new(InjectedDeps::Copied);
    fixture.workspace.run(["install"]);
    let copy = fixture.app.join("node_modules/lib");
    let installed = read_manifest(&copy);
    fixture.workspace.run_at(&fixture.lib, ["add", "--lockfile-only", &format!("{DEP}@100.1.0")]);
    assert_eq!(read_manifest(&fixture.lib)["dependencies"][DEP], "100.1.0");
    assert_eq!(read_manifest(&copy), installed);
}

/// `.modules.yaml` lists the copies relative to the lockfile directory. A
/// pinned directory is shared whatever `sharedWorkspaceLockfile` says.
#[test]
fn add_reaches_the_manifest_of_a_copy_with_a_pinned_lockfile_dir() {
    for shared_workspace_lockfile in [true, false] {
        eprintln!("{shared_workspace_lockfile}");
        let fixture = InjectionFixture::new(InjectedDeps::Copied);
        fixture.workspace.append_workspace_yaml(&format!(
            "lockfileDir: ..\nsharedWorkspaceLockfile: {shared_workspace_lockfile}\n",
        ));
        fixture.workspace.run(["install"]);
        fixture.workspace.run_at(&fixture.lib, ["add", &format!("{DEP}@100.1.0")]);
        assert_eq!(read_manifest(&fixture.lib)["dependencies"][DEP], "100.1.0");
        fixture.assert_copy_holds_the_manifest();
    }
}
