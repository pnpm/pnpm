//! A command that edits a project's manifest gives the edited dependencies to
//! the injected copies the other projects hold.

use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    resolve_node_modules_package,
};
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

    /// Run `args` in `lib` after an install, and check the version `app` then
    /// reaches and that a frozen install accepts the lockfile the command wrote.
    fn assert_app_reaches(&self, args: &[&str], expected: Option<&str>) {
        self.workspace.run(["install"]);
        self.workspace.run_at(&self.lib, args);
        assert_eq!(self.dep_version_app_reaches().as_deref(), expected);

        let lockfile = self.workspace.wanted();
        self.workspace.run(["install", "--frozen-lockfile"]);
        assert_eq!(self.workspace.wanted(), lockfile);
        assert_eq!(self.dep_version_app_reaches().as_deref(), expected);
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
