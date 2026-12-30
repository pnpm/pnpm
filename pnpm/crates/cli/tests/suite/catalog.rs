//! End-to-end `pnpm add` / `pnpm update` auto-cataloging tests.

use crate::_utils::pnpm_in;
use command_extra::CommandExtra;
use pnpm_lockfile::PkgName;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use pretty_assertions::assert_eq;
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::Command,
};
use tempfile::TempDir;

const FOO: &str = "@pnpm.e2e/foo";
const FOOBAR: &str = "@pnpm.e2e/foobar";

fn setup() -> (TempDir, std::path::PathBuf, AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    (root, workspace, npmrc_info)
}

fn pacquet(workspace: &Path, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Command {
    pnpm_in(workspace)
        .with_env("PNPM_CONFIG_HOME", workspace.join(".config"))
        .with_args(args)
}

fn write_manifest(workspace: &Path, dependencies: &str) {
    let manifest = format!(
        r#"{{ "name": "test-catalog", "version": "1.0.0", "dependencies": {dependencies} }}"#,
    );
    fs::write(workspace.join("package.json"), manifest).expect("write package.json");
}

/// Append a catalog configuration to the harness's `pnpm-workspace.yaml`.
fn append_workspace_yaml(workspace: &Path, extra: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str(extra);
    fs::write(&path, yaml).expect("write pnpm-workspace.yaml");
}

fn dep_spec(workspace: &Path, name: &str) -> Option<String> {
    let manifest = PackageManifest::from_path(workspace.join("package.json")).unwrap();
    manifest
        .dependencies([DependencyGroup::Prod])
        .find(|(key, _)| *key == name)
        .map(|(_, spec)| spec.to_string())
}

fn read(workspace: &Path, file: &str) -> String {
    fs::read_to_string(workspace.join(file)).unwrap_or_else(|_| panic!("read {file}"))
}

fn catalog_snapshot(workspace: &Path, name: &str) -> (String, String) {
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let entry = lockfile.catalogs
        .as_ref()
        .and_then(|catalogs| catalogs.get("default"))
        .and_then(|catalog| catalog.get(name))
        .unwrap_or_else(|| panic!("missing default catalog snapshot entry for {name}"));
    (entry.specifier.clone(), entry.version.clone())
}

fn edit_lockfile(workspace: &Path, edit: impl FnOnce(&mut pnpm_lockfile::Lockfile)) {
    let path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = crate::_utils::read_lockfile(&path);
    edit(&mut lockfile);
    lockfile
        .save_to_path(&path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save pnpm-lock.yaml");
}

fn lockfile_override(workspace: &Path, selector: &str) -> Option<String> {
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    lockfile.overrides
        .as_ref()
        .and_then(|overrides| overrides.get(selector))
        .cloned()
}

fn snapshot_dep_version(workspace: &Path, snapshot_key: &str, name: &str) -> String {
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let key: pnpm_lockfile::PkgNameVerPeer = snapshot_key.parse().expect("parse the snapshot key");
    lockfile.snapshots
        .as_ref()
        .and_then(|snapshots| snapshots.get(&key))
        .and_then(|snapshot| snapshot.dependencies.as_ref())
        .and_then(|dependencies| {
            dependencies.get(&PkgName::parse(name).expect("parse the package name"))
        })
        .map(ToString::to_string)
        .unwrap_or_else(|| panic!("{snapshot_key} has no resolved {name}"))
}

fn run_ok(workspace: &Path, args: &[&str]) {
    let output = pacquet(workspace, args).output().expect("run pacquet");
    assert!(
        output.status.success(),
        "command {args:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn workspace_catalog_switches_between_local_project_and_registry_package() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("packages:\n  - 'packages/*'\ncatalog:\n  '{FOO}': workspace:*\n"),
    );
    let app = workspace.join("packages/app");
    let local_dependency = workspace.join("packages/local-foo");
    fs::create_dir_all(&app).expect("create the app project");
    fs::create_dir_all(&local_dependency).expect("create the local dependency project");
    fs::write(
        app.join("package.json"),
        serde_json::json!({
            "name": "catalog-bridge-consumer",
            "version": "1.0.0",
            "dependencies": { FOO: "catalog:" },
        })
        .to_string(),
    )
    .expect("write the app manifest");
    fs::write(
        local_dependency.join("package.json"),
        serde_json::json!({ "name": FOO, "version": "9.0.0" }).to_string(),
    )
    .expect("write the local dependency manifest");

    run_ok(&workspace, &["install"]);

    let installed_manifest = app.join("node_modules/@pnpm.e2e/foo/package.json");
    let installed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&installed_manifest).expect("read local package"))
            .expect("parse local package");
    assert_eq!(installed["version"], "9.0.0");
    assert_eq!(importer_dep_version(&workspace, "packages/app", FOO), "link:../local-foo");

    fs::remove_dir_all(&local_dependency).expect("remove the local dependency project");
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml")
        .replace(&format!("'{FOO}': workspace:*"), &format!("'{FOO}': 1.0.0"));
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("switch the catalog to the registry package");

    run_ok(&workspace, &["install"]);

    let installed: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(&installed_manifest).expect("read registry package"),
    )
    .expect("parse registry package");
    assert_eq!(installed["version"], "1.0.0");
    assert_eq!(importer_dep_version(&workspace, "packages/app", FOO), "1.0.0");
    assert_eq!(dep_spec(&app, FOO).as_deref(), Some("catalog:"));

    drop((root, anchor));
}

/// `add <pkg>@<version>` under `catalogMode: strict` with no existing
/// catalog entry writes `catalog:` to the manifest, the specifier to
/// `pnpm-workspace.yaml`, and the resolved snapshot to `pnpm-lock.yaml`.
#[test]
fn add_strict_catalogs_a_new_dependency() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(&workspace, "catalogMode: strict\n");

    run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@1.0.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("catalog:") && workspace_yaml.contains(&format!("'{FOO}': 1.0.0")),
        "pnpm-workspace.yaml missing the catalog entry:\n{workspace_yaml}",
    );

    let lockfile = read(&workspace, "pnpm-lock.yaml");
    assert!(lockfile.contains(r#""catalogs":"#), "lockfile missing catalogs:\n{lockfile}");
    let parsed = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(
        parsed.importers["."].dependencies
            .as_ref()
            .and_then(|deps| deps.get(&FOO.parse().unwrap()))
            .map(|dep| dep.specifier.as_str()),
        Some("catalog:"),
        "importer specifier not catalog:\n{lockfile}",
    );
    let entry = &parsed.catalogs.as_ref().unwrap()["default"][FOO];
    assert_eq!(entry.specifier, "1.0.0");
    assert_eq!(entry.version, "1.0.0");

    drop((root, anchor));
}

/// Same as above but under `catalogMode: prefer`.
#[test]
fn add_prefer_catalogs_a_new_dependency() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(&workspace, "catalogMode: prefer\n");

    run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@1.0.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert!(read(&workspace, "pnpm-workspace.yaml").contains(&format!("'{FOO}': 1.0.0")));

    drop((root, anchor));
}

/// Re-adding a dependency already pinned to the catalog (no explicit
/// version) keeps the `catalog:` reference and leaves the catalog entry's
/// original specifier untouched. Regression test for pnpm#10176.
#[test]
fn readd_catalog_dependency_preserves_specifier() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': ^1.0.0\n"),
    );

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': ^1.0.0")),
        "catalog specifier should be preserved as ^1.0.0:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// `add <pkg>@<version>` whose version disagrees with the existing catalog
/// entry is rejected under `catalogMode: strict`.
#[test]
fn add_mismatched_version_strict_errors() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': 1.0.0\n"),
    );

    let output = pacquet(&workspace, ["add", "--lockfile-only", &format!("{FOO}@2.0.0")])
        .output()
        .expect("run pacquet add");
    assert!(!output.status.success(), "a strict catalog mismatch must fail the add");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_CATALOG_VERSION_MISMATCH"),
        "stderr did not carry the mismatch error code:\n{stderr}",
    );

    drop((root, anchor));
}

/// A catalog entry added for a dist-tag records the exact version the tag
/// points to, in every catalog mode. The manifest of a project that is not
/// cataloged keeps the range.
#[test]
fn add_pins_a_dist_tag_in_a_new_catalog_entry() {
    for (catalog_mode, args) in
        [("strict", &[][..]), ("prefer", &[][..]), ("manual", &["--save-catalog"][..])]
    {
        let CommandTempCwd {
            root, workspace, npmrc_info: anchor, ..
        } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
        anchor.set_dist_tag(FOO, "100.0.0", "legacy");
        write_manifest(&workspace, "{}");
        append_workspace_yaml(&workspace, &format!("catalogMode: {catalog_mode}\n"));

        let selector = format!("{FOO}@legacy");
        let mut add_args = vec!["add", "--lockfile-only"];
        add_args.extend(args);
        add_args.push(&selector);
        run_ok(&workspace, &add_args);

        assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"), "{catalog_mode}");
        let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
        assert!(workspace_yaml.contains(&format!("'{FOO}': 100.0.0")), "{workspace_yaml}");
        assert_eq!(
            catalog_snapshot(&workspace, FOO),
            ("100.0.0".to_string(), "100.0.0".to_string()),
            "{catalog_mode}",
        );

        drop((root, anchor));
    }
}

#[test]
fn add_keeps_a_catalog_entry_naming_the_dist_tag() {
    for catalog_mode in ["strict", "prefer"] {
        let CommandTempCwd {
            root, workspace, npmrc_info: anchor, ..
        } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
        anchor.set_dist_tag(FOO, "100.0.0", "legacy");
        write_manifest(&workspace, "{}");
        append_workspace_yaml(
            &workspace,
            &format!("catalogMode: {catalog_mode}\ncatalog:\n  '{FOO}': legacy\n"),
        );

        run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@legacy")]);

        assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"), "{catalog_mode}");
        let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
        assert!(workspace_yaml.contains(&format!("'{FOO}': legacy")), "{workspace_yaml}");
        assert_eq!(
            catalog_snapshot(&workspace, FOO),
            ("legacy".to_string(), "100.0.0".to_string()),
            "{catalog_mode}",
        );

        drop((root, anchor));
    }
}

#[test]
fn add_latest_keeps_a_latest_catalog_entry() {
    for catalog_mode in ["strict", "prefer"] {
        let CommandTempCwd {
            root, workspace, npmrc_info: anchor, ..
        } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
        anchor.set_dist_tag(FOO, "100.0.0", "latest");
        write_manifest(&workspace, "{}");
        append_workspace_yaml(
            &workspace,
            &format!("catalogMode: {catalog_mode}\ncatalog:\n  '{FOO}': latest\n"),
        );

        run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@latest")]);

        assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"), "{catalog_mode}");
        let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
        assert!(workspace_yaml.contains(&format!("'{FOO}': latest")), "{workspace_yaml}");
        assert_eq!(
            catalog_snapshot(&workspace, FOO),
            ("latest".to_string(), "100.0.0".to_string()),
            "{catalog_mode}",
        );

        drop((root, anchor));
    }
}

#[test]
fn add_pins_the_configured_tag_in_a_new_catalog_entry() {
    let CommandTempCwd {
        root, workspace, npmrc_info: anchor, ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    anchor.set_dist_tag(FOO, "100.0.0", "legacy");
    write_manifest(&workspace, "{}");
    append_workspace_yaml(&workspace, "catalogMode: prefer\ntag: legacy\n");

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(workspace_yaml.contains(&format!("'{FOO}': 100.0.0")), "{workspace_yaml}");
    assert_eq!(catalog_snapshot(&workspace, FOO), ("100.0.0".to_string(), "100.0.0".to_string()));

    drop((root, anchor));
}

#[test]
fn add_keeps_a_dist_tag_range_outside_the_catalog() {
    let CommandTempCwd {
        root, workspace, npmrc_info: anchor, ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    anchor.set_dist_tag(FOO, "100.0.0", "legacy");
    write_manifest(&workspace, "{}");

    run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@legacy")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("^100.0.0"));
    assert!(!read(&workspace, "pnpm-workspace.yaml").contains("catalog:"));

    drop((root, anchor));
}

#[test]
fn save_catalog_flag_writes_the_default_catalog() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");

    run_ok(&workspace, &["add", "--lockfile-only", "--save-catalog", &format!("{FOO}@1.0.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert!(read(&workspace, "pnpm-workspace.yaml").contains(&format!("'{FOO}': 1.0.0")));
    assert_eq!(catalog_snapshot(&workspace, FOO), ("1.0.0".to_string(), "1.0.0".to_string()));

    drop((root, anchor));
}

#[test]
fn save_catalog_fills_a_catalog_whose_last_entry_was_deleted() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(&workspace, "catalog:\n  unused: 1.0.0\n");

    run_ok(&workspace, &["config", "delete", "--location=project", "catalog.unused"]);
    run_ok(&workspace, &["add", "--lockfile-only", "--save-catalog", &format!("{FOO}@1.0.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert_eq!(catalog_snapshot(&workspace, FOO), ("1.0.0".to_string(), "1.0.0".to_string()));
    run_ok(&workspace, &["install", "--frozen-lockfile", "--lockfile-only"]);

    drop((root, anchor));
}

#[test]
fn save_catalog_name_preserves_the_dependency_group() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");

    run_ok(
        &workspace,
        &[
            "add",
            "--lockfile-only",
            "--save-dev",
            "--save-catalog-name",
            "tools",
            &format!("{FOO}@1.0.0"),
        ],
    );

    let manifest = PackageManifest::from_path(workspace.join("package.json")).unwrap();
    assert_eq!(
        manifest
            .dependencies([DependencyGroup::Dev])
            .collect::<Vec<_>>(),
        vec![(FOO, "catalog:tools")],
    );
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(workspace_yaml.contains("tools:"));
    assert!(workspace_yaml.contains(&format!("'{FOO}': 1.0.0")));

    drop((root, anchor));
}

/// A `saveCatalogName` carrying a newline would render as a YAML block
/// scalar and splice a corrupt `catalogs:` header into
/// `pnpm-workspace.yaml`. The whole chain (workspace yaml → `Config` →
/// catalog decision → manifest writer) must refuse it and leave the
/// file as it was.
#[test]
fn a_catalog_name_with_a_control_character_is_refused() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(&workspace, "saveCatalogName: \"tools\\n  injected: oops\"\n");
    let before = read(&workspace, "pnpm-workspace.yaml");

    let output = pacquet(&workspace, ["add", "--lockfile-only", &format!("{FOO}@1.0.0")])
        .output()
        .expect("run pacquet");

    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(!output.status.success(), "the control character must be refused");
    assert!(
        stderr.contains("ERR_PNPM_WORKSPACE_MANIFEST_WRITER_INVALID_CONTROL_CHARACTER"),
        "expected the control-character diagnostic; got:\n{stderr}",
    );
    assert_eq!(read(&workspace, "pnpm-workspace.yaml"), before, "the manifest must be untouched");

    drop((root, anchor));
}

#[test]
fn install_with_catalog_reference_writes_catalog_snapshot() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &format!("catalog:\n  '{FOO}': 1.0.0\n"));

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert_eq!(catalog_snapshot(&workspace, FOO), ("1.0.0".to_string(), "1.0.0".to_string()));

    drop((root, anchor));
}

/// `update --latest` on a dependency pinned to a *named* catalog keeps the
/// `catalog:<name>` reference in the manifest and bumps the catalog entry
/// (and the lockfile snapshot) to the freshly-resolved version.
#[test]
fn update_latest_named_catalog_bumps_the_entry() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:foo" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: prefer\ncatalogs:\n  foo:\n    '{FOO}': 1.0.0\n"),
    );

    run_ok(&workspace, &["install", "--lockfile-only"]);
    run_ok(&workspace, &["update", "--latest", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:foo"));

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains(&format!("'{FOO}': 1.0.0")),
        "the named catalog entry should have been bumped off 1.0.0:\n{workspace_yaml}",
    );

    let lockfile = read(&workspace, "pnpm-lock.yaml");
    let parsed = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert_eq!(
        parsed.importers["."].dependencies
            .as_ref()
            .and_then(|deps| deps.get(&FOO.parse().unwrap()))
            .map(|dep| dep.specifier.as_str()),
        Some("catalog:foo"),
        "lockfile should keep the named-catalog wiring:\n{lockfile}",
    );
    let entry = &parsed.catalogs.as_ref().expect("catalogs")["foo"][FOO];
    assert_ne!(
        entry.specifier, "1.0.0",
        "the lockfile catalog snapshot should have been bumped off 1.0.0:\n{lockfile}",
    );

    drop((root, anchor));
}

#[test]
fn update_latest_keeps_catalog_reference_in_manual_mode() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &format!("catalog:\n  '{FOO}': 1.0.0\n"));

    run_ok(&workspace, &["install", "--lockfile-only"]);
    run_ok(&workspace, &["update", "--latest", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert_ne!(catalog_snapshot(&workspace, FOO).0, "1.0.0");

    drop((root, anchor));
}

/// `update --latest` bumping a catalog that an override resolves through
/// must keep `pnpm-lock.yaml`'s `overrides` in sync with the bumped
/// catalog. A scoped selector is used so the override does not shadow the
/// direct `catalog:` dependency. If the override is not re-resolved against
/// the bumped catalog, lockfile `overrides` lags `catalogs` and the
/// follow-up `--frozen-lockfile` install fails with an overrides/catalogs
/// mismatch.
#[test]
fn update_latest_keeps_catalog_referencing_override_in_sync() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    let override_selector = format!("@pnpm.e2e/foobar>{FOO}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "catalogMode: prefer\ncatalog:\n  '{FOO}': '^1.0.0'\noverrides:\n  '{override_selector}': 'catalog:'\n",
        ),
    );

    run_ok(&workspace, &["install", "--lockfile-only"]);

    // The override resolves through the catalog, so it records the catalog's
    // specifier rather than a literal version.
    let (initial_spec, _) = catalog_snapshot(&workspace, FOO);
    assert_eq!(
        lockfile_override(&workspace, &override_selector).as_deref(),
        Some(initial_spec.as_str()),
        "override should track the catalog specifier before the update",
    );

    run_ok(&workspace, &["update", "--latest", "--lockfile-only", FOO]);

    let (bumped_spec, _) = catalog_snapshot(&workspace, FOO);
    assert_ne!(bumped_spec, initial_spec, "update --latest should bump the catalog entry");
    assert_eq!(
        lockfile_override(&workspace, &override_selector).as_deref(),
        Some(bumped_spec.as_str()),
        "lockfile override must be re-resolved against the bumped catalog",
    );

    // The bumped catalog is written back to pnpm-workspace.yaml, so a
    // follow-up frozen install reads it and must not fail with an
    // overrides/catalogs mismatch.
    run_ok(&workspace, &["install", "--frozen-lockfile"]);

    drop((root, anchor));
}

/// `update --latest` bumping a catalog that an active override resolves
/// through must apply the bumped value to the graph too, so the package the
/// override targets depends on the version the lockfile records for it.
#[test]
fn update_latest_applies_a_catalog_referencing_override_to_the_graph() {
    let CommandTempCwd {
        root, workspace, npmrc_info: anchor, ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    anchor.set_dist_tag(FOO, "100.1.0", "latest");
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:", "{FOOBAR}": "100.0.0" }}"#));
    let override_selector = format!("{FOOBAR}>{FOO}");
    append_workspace_yaml(
        &workspace,
        &format!("catalog:\n  '{FOO}': 100.0.0\noverrides:\n  '{override_selector}': 'catalog:'\n"),
    );

    run_ok(&workspace, &["install", "--lockfile-only"]);
    assert_eq!(snapshot_dep_version(&workspace, &format!("{FOOBAR}@100.0.0"), FOO), "100.0.0");

    run_ok(&workspace, &["update", "--latest", "--lockfile-only", FOO]);

    assert_eq!(catalog_snapshot(&workspace, FOO), ("100.1.0".to_string(), "100.1.0".to_string()));
    assert_eq!(lockfile_override(&workspace, &override_selector).as_deref(), Some("100.1.0"));
    assert_eq!(snapshot_dep_version(&workspace, &format!("{FOOBAR}@100.0.0"), FOO), "100.1.0");

    drop((root, anchor));
}

/// `update --latest --no-save` must not persist catalog edits to
/// `pnpm-workspace.yaml`: the save step is skipped unless `--save` is in
/// effect.
#[test]
fn update_latest_no_save_leaves_the_catalog_untouched() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: prefer\ncatalog:\n  '{FOO}': 1.0.0\n"),
    );

    run_ok(&workspace, &["install", "--lockfile-only"]);
    run_ok(&workspace, &["update", "--latest", "--no-save", "--lockfile-only", FOO]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': 1.0.0")),
        "--no-save must not rewrite the catalog entry:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn install_reruns_when_catalog_entry_changes() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &format!("catalog:\n  '{FOO}': 1.0.0\n"));

    run_ok(&workspace, &["install"]);
    assert_eq!(catalog_snapshot(&workspace, FOO), ("1.0.0".to_string(), "1.0.0".to_string()));

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    fs::write(
        &workspace_yaml_path,
        workspace_yaml.replace(&format!("'{FOO}': 1.0.0"), &format!("'{FOO}': 2.0.0")),
    )
    .expect("rewrite pnpm-workspace.yaml catalog entry");

    run_ok(&workspace, &["install", "--no-frozen-lockfile"]);
    assert_eq!(catalog_snapshot(&workspace, FOO), ("2.0.0".to_string(), "2.0.0".to_string()));

    drop((root, anchor));
}

#[test]
fn removes_unused_entries_from_the_workspace_catalog() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!(
            "catalog:\n  unused: prune\n  entries:\n    '{FOO}': 1.0.0\n    '@pnpm.e2e/bar': 100.0.0\n",
        ),
    );

    run_ok(&workspace, &["add", "@pnpm.e2e/peer-a@1.0.0"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': 1.0.0")),
        "the referenced catalog entry must survive:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the unreferenced catalog entry must be removed:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// A default catalog with an unreferenced `@pnpm.e2e/bar` entry and the
/// `unused` policy `policy`.
fn catalog_with_policy(policy: &str) -> String {
    format!(
        "catalog:\n  unused: {policy}\n  entries:\n    '{FOO}': 1.0.0\n    '@pnpm.e2e/bar': 100.0.0\n",
    )
}

fn set_catalog_policy(workspace: &Path, policy: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    let updated = yaml.replace("unused: ignore", &format!("unused: {policy}"));
    assert_ne!(updated, yaml, "the catalog sets unused: ignore");
    fs::write(&path, updated).expect("write pnpm-workspace.yaml");
}

#[test]
fn install_removes_unused_entries_from_the_workspace_catalog() {
    let (root, workspace, anchor) = setup();
    write_manifest(
        &workspace,
        &format!(r#"{{ "{FOO}": "catalog:", "@pnpm.e2e/peer-a": "catalog:named" }}"#),
    );
    append_workspace_yaml(
        &workspace,
        &format!(
            "catalog:\n  \
               unused: prune\n  \
               entries:\n    \
                 '{FOO}': 1.0.0\n    \
                 '@pnpm.e2e/bar': 100.0.0\n\
             catalogs:\n  \
               named:\n    \
                 unused: prune\n    \
                 entries:\n      \
                   '@pnpm.e2e/peer-a': 1.0.0\n      \
                   '@pnpm.e2e/baz': 100.0.0\n",
        ),
    );

    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': 1.0.0")),
        "the referenced default catalog entry must survive:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("'@pnpm.e2e/peer-a': 1.0.0"),
        "the referenced named catalog entry must survive:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the unreferenced default catalog entry must be removed:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/baz"),
        "the unreferenced named catalog entry must be removed:\n{workspace_yaml}",
    );

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Already up to date"), "{stdout}");

    drop((root, anchor));
}

#[test]
fn install_prunes_only_the_catalogs_set_to_prune() {
    let (root, workspace, anchor) = setup();
    write_manifest(
        &workspace,
        &format!(r#"{{ "{FOO}": "catalog:", "@pnpm.e2e/peer-a": "catalog:named" }}"#),
    );
    append_workspace_yaml(
        &workspace,
        &format!(
            "catalog:\n  \
               '{FOO}': 1.0.0\n  \
               '@pnpm.e2e/bar': 100.0.0\n\
             catalogs:\n  \
               named:\n    \
                 unused: prune\n    \
                 entries:\n      \
                   '@pnpm.e2e/peer-a': 1.0.0\n      \
                   '@pnpm.e2e/baz': 100.0.0\n",
        ),
    );

    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "a catalog without the policy keeps its unused entries:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/baz"),
        "the catalog set to prune drops its unused entries:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn an_update_config_hook_that_changes_catalogs_keeps_pruning_on() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("prune"));
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        "module.exports = { hooks: { updateConfig (config) {\n  config.catalogs = { ...config.catalogs, extra: { '@pnpm.e2e/baz': '100.0.0' } };\n  return config;\n} } }",
    )
    .expect("write .pnpmfile.cjs");

    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the catalog set to prune drops its unused entry:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn install_dry_run_does_not_prune_workspace_catalogs() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("prune"));

    run_ok(&workspace, &["install", "--dry-run"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "dry-run must not modify pnpm-workspace.yaml:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn install_does_not_prune_workspace_catalogs_when_validation_fails() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("prune"));

    let output = pacquet(&workspace, ["install", "--lockfile-only", "--no-lockfile"])
        .output()
        .expect("run install");
    assert!(!output.status.success());

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "failed validation must not prune pnpm-workspace.yaml:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn warm_install_prunes_unused_catalog_entries_once_the_catalog_prunes() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("ignore"));

    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "initial install with unused: ignore must preserve unused entries:\n{workspace_yaml}",
    );

    set_catalog_policy(&workspace, "prune");
    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "warm install with unused: prune must prune unused entries:\n{workspace_yaml}",
    );

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Already up to date"), "{stdout}");

    drop((root, anchor));
}

#[test]
fn install_frozen_lockfile_with_missing_lockfile_does_not_prune_catalogs() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("prune"));

    let output =
        pacquet(&workspace, ["install", "--frozen-lockfile"]).output().expect("run install");
    assert!(!output.status.success());

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "frozen install without lockfile must not prune pnpm-workspace.yaml:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn install_frozen_lockfile_prunes_unused_catalogs_when_lockfile_is_up_to_date() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(&workspace, &catalog_with_policy("ignore"));

    run_ok(&workspace, &["install"]);

    set_catalog_policy(&workspace, "prune");

    let output =
        pacquet(&workspace, ["install", "--frozen-lockfile"]).output().expect("run install");
    assert!(output.status.success());

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(FOO),
        "referenced catalog entry must be preserved:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "unused catalog entry must be pruned on successful frozen install:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn filtered_frozen_install_keeps_catalog_entries_the_lockfile_records() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages:\n  - 'packages/*'\n\
             catalog:\n  unused: prune\n  entries:\n    '{FOO}': 1.0.0\n    '@pnpm.e2e/bar': 100.0.0\n",
        ),
    );
    for (name, dependency) in [("a", FOO), ("b", "@pnpm.e2e/bar")] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create the package dir");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { dependency: "catalog:" },
            })
            .to_string(),
        )
        .expect("write the package manifest");
    }
    run_ok(&workspace, &["install", "--lockfile-only"]);
    append_workspace_yaml(&workspace, &format!("    '{FOOBAR}': 100.0.0\n"));
    fs::remove_dir_all(workspace.join("packages/b")).expect("remove project b");

    run_ok(&workspace, &["--filter", "a", "install", "--frozen-lockfile", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "the entry the lockfile records must be preserved:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains(FOOBAR),
        "the entry the lockfile does not record must be pruned:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// Lock projects `a` (`FOO` from the catalog, `peer-a` pinned) and `b`
/// (`@pnpm.e2e/bar` from the catalog), add an unused `FOOBAR` catalog entry,
/// then delete `b` from disk.
fn lock_partial_catalog_workspace(workspace: &Path) {
    write_manifest(workspace, "{}");
    append_workspace_yaml(
        workspace,
        &format!(
            "packages:\n  - 'packages/*'\n\
             catalog:\n  unused: prune\n  entries:\n    '{FOO}': 1.0.0\n    '@pnpm.e2e/bar': 100.0.0\n",
        ),
    );
    let dependencies = [
        ("a", serde_json::json!({ FOO: "catalog:", "@pnpm.e2e/peer-a": "1.0.0" })),
        ("b", serde_json::json!({ "@pnpm.e2e/bar": "catalog:" })),
    ];
    for (name, dependencies) in dependencies {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create the package dir");
        fs::write(
            project.join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies })
                .to_string(),
        )
        .expect("write the package manifest");
    }
    run_ok(workspace, &["install", "--lockfile-only"]);
    append_workspace_yaml(workspace, &format!("    '{FOOBAR}': 100.0.0\n"));
    fs::remove_dir_all(workspace.join("packages/b")).expect("remove project b");
}

fn assert_remove_keeps_catalog_entries_the_lockfile_records(workspace: &Path) {
    let workspace_yaml = read(workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "the entry the lockfile records must be preserved:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains(FOOBAR),
        "the entry the lockfile does not record must be pruned:\n{workspace_yaml}",
    );
    run_ok(workspace, &["--filter", "a", "install", "--frozen-lockfile", "--lockfile-only"]);
}

#[test]
fn filtered_remove_keeps_catalog_entries_the_lockfile_records() {
    let (root, workspace, anchor) = setup();
    lock_partial_catalog_workspace(&workspace);

    run_ok(&workspace, &["--filter", "a", "remove", "@pnpm.e2e/peer-a", "--lockfile-only"]);

    assert_remove_keeps_catalog_entries_the_lockfile_records(&workspace);

    drop((root, anchor));
}

#[test]
fn remove_in_a_project_keeps_catalog_entries_the_lockfile_records() {
    let (root, workspace, anchor) = setup();
    lock_partial_catalog_workspace(&workspace);

    run_ok(&workspace.join("packages/a"), &["remove", "@pnpm.e2e/peer-a", "--lockfile-only"]);

    assert_remove_keeps_catalog_entries_the_lockfile_records(&workspace);

    drop((root, anchor));
}

#[test]
fn remove_prunes_the_catalog_entry_of_the_removed_dependency() {
    let (root, workspace, anchor) = setup();
    lock_partial_catalog_workspace(&workspace);

    run_ok(&workspace, &["--filter", "a", "remove", FOO, "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains(&format!("'{FOO}'")),
        "the entry of the removed dependency must be pruned:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn remove_without_a_lockfile_ignores_the_stale_lockfile_catalogs() {
    let (root, workspace, anchor) = setup();
    write_manifest(
        &workspace,
        &format!(r#"{{ "{FOO}": "catalog:", "@pnpm.e2e/peer-a": "1.0.0" }}"#),
    );
    append_workspace_yaml(
        &workspace,
        &format!("catalog:\n  unused: prune\n  entries:\n    '{FOO}': 1.0.0\n"),
    );
    run_ok(&workspace, &["install"]);
    append_workspace_yaml(&workspace, "lockfile: false\n");

    run_ok(&workspace, &["remove", FOO]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains(&format!("'{FOO}'")),
        "the entry of the removed dependency must be pruned:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn failed_resolution_rolls_back_pruned_workspace_catalogs() {
    let (root, workspace, anchor) = setup();
    write_manifest(
        &workspace,
        &format!(r#"{{ "{FOO}": "catalog:", "nonexistent-pkg-xyz-12345": "1.0.0" }}"#),
    );
    append_workspace_yaml(&workspace, &catalog_with_policy("prune"));

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    assert!(!output.status.success());

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "install failure after validation must roll back pnpm-workspace.yaml:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn failed_resolution_rolls_back_deleted_workspace_manifest() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, r#"{ "nonexistent-pkg-xyz-12345": "1.0.0" }"#);
    let npmrc_path = workspace.join(".npmrc");
    let mut npmrc = fs::read_to_string(&npmrc_path).expect("read .npmrc");
    npmrc.push_str("catalog-prune=true\n");
    fs::write(&npmrc_path, npmrc).expect("write .npmrc");

    fs::write(workspace.join("pnpm-workspace.yaml"), format!("catalog:\n  '{FOO}': 1.0.0\n"))
        .expect("write pnpm-workspace.yaml");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    assert!(!output.status.success());

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    assert!(
        workspace_yaml_path.exists(),
        "deleted pnpm-workspace.yaml must be restored after install failure",
    );
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(FOO),
        "restored pnpm-workspace.yaml must contain the original catalog:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// With `minimumReleaseAgeExcludePrune: true`, a
/// manifest-persisting command (`pnpm add` here) prunes the
/// `minimumReleaseAgeExclude` entries the freshly resolved lockfile no
/// longer records: a version union is narrowed to the resolved version,
/// an entry whose package is absent is dropped, and a glob is kept.
#[test]
fn prunes_the_minimum_release_age_excludes() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "minimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\n\
             minimumReleaseAgeExclude:\n  \
             - '{FOO}@1.0.0 || 2.0.0'\n  \
             - '@pnpm.e2e/bar@100.0.0'\n  \
             - '@pnpm.e2e/*'\n",
        ),
    );

    run_ok(&workspace, &["add", &format!("{FOO}@2.0.0")]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("{FOO}@2.0.0")),
        "the narrowed exclude must keep the resolved version:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("1.0.0"),
        "the version no longer resolved must be pruned:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the exclude for an absent package must be dropped:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("@pnpm.e2e/*"),
        "a glob exclude must survive:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// With `permissions.unused: prune`, a manifest-persisting command
/// (`pnpm add` here) prunes the `allowBuilds` and `permissions` entries
/// whose package the freshly resolved lockfile no longer records; the
/// entries of a resolved package stay. The pruned decisions are patched
/// into the recorded workspace state, so a verified run does not report
/// a settings drift.
#[test]
fn prunes_stale_permission_entries() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "verifyDepsBeforeRun: error\n\
             allowBuilds:\n  \
             '{FOO}': true\n  \
             obsolete: false\n\
             permissions:\n  \
             unused: prune\n  \
             rules:\n    \
             stale-tool:\n      \
             build: true\n      \
             skills: [guide]\n",
        ),
    );

    run_ok(&workspace, &["add", &format!("{FOO}@2.0.0")]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': true")),
        "the decision of a resolved package must stay:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("obsolete"),
        "the decision for an absent package must be pruned:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("stale-tool"),
        "the permissions entry of an absent package must be pruned:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("unused: prune"),
        "the section keeps its unused policy:\n{workspace_yaml}",
    );

    run_ok(&workspace, &["exec", "node", "--version"]);

    drop((root, anchor));
}

/// Regression test for [pnpm/pnpm#14759](https://github.com/pnpm/pnpm/issues/14759):
/// `install` runs the same prune pass as `add`.
#[test]
fn install_prunes_the_minimum_release_age_excludes_after_resolution_changes() {
    let (root, workspace, anchor) = setup();
    lock_foo_with_stale_excludes(&workspace);
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "2.0.0" }}"#));

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_excludes_narrowed_to_foo_2(&workspace);
    drop((root, anchor));
}

#[test]
fn dedupe_prunes_the_minimum_release_age_excludes_after_resolution_changes() {
    let (root, workspace, anchor) = setup();
    lock_foo_with_stale_excludes(&workspace);
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "2.0.0" }}"#));

    run_ok(&workspace, &["dedupe", "--lockfile-only"]);

    assert_excludes_narrowed_to_foo_2(&workspace);
    drop((root, anchor));
}

#[test]
fn verify_deps_after_pruning_excludes() {
    for args in [&["install", "--frozen-lockfile"][..], &["dedupe"], &["install"]] {
        let (_root, workspace, _anchor) = setup();
        write_manifest(&workspace, &format!(r#"{{ "{FOO}": "2.0.0" }}"#));
        run_ok(&workspace, &["install", "--lockfile-only"]);
        append_workspace_yaml(
            &workspace,
            &format!(
                "minimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\ntrustPolicyExcludePrune: true\nverifyDepsBeforeRun: error\n\
                minimumReleaseAgeExclude: ['{FOO}@1.0.0 || 2.0.0', obsolete@1.0.0]\ntrustPolicyExclude: [obsolete@1.0.0]\n",
            ),
        );
        run_ok(&workspace, args);
        assert!(!read(&workspace, "pnpm-workspace.yaml").contains("obsolete"));
        run_ok(&workspace, &["exec", "node", "--version"]);
        let yaml = read(&workspace, "pnpm-workspace.yaml");
        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            yaml.replace(&format!("{FOO}@2.0.0"), "different@2.0.0"),
        )
        .unwrap();
        let output = pacquet(&workspace, ["exec", "node", "--version"]).output().unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains("minimumReleaseAgeExclude setting has changed"),
        );
    }
}

#[test]
fn verify_selected_project_after_filtered_install_prunes_excludes() {
    let (_root, workspace, _anchor) = setup();
    write_manifest(&workspace, "{}");
    write_exclude_workspace_projects(&workspace);
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages: ['packages/*']\nverifyDepsBeforeRun: error\nminimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\nminimumReleaseAgeExclude: ['{FOO}@1.0.0']\n",
        ),
    );
    run_ok(&workspace, &["install"]);
    let manifest = workspace.join("packages/a/package.json");
    let mut json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    json["dependencies"][FOO] = "2.0.0".into();
    fs::write(&manifest, json.to_string()).unwrap();
    run_ok(&workspace, &["--filter", "a", "install"]);
    assert!(!read(&workspace, "pnpm-workspace.yaml").contains(&format!("{FOO}@1.0.0")));
    run_ok(&workspace, &["--filter", "a", "exec", "node", "--version"]);
    let output =
        pacquet(&workspace, ["--filter", "b", "exec", "node", "--version"]).output().unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("minimumReleaseAgeExclude setting has changed"),
    );
}

#[test]
fn verify_deps_after_pruning_the_last_exclusion_in_an_empty_project() {
    let (_root, workspace, _anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        "include: {./policy.yaml: [trustPolicy]}\ntrustPolicyExclude: [obsolete]\nverifyDepsBeforeRun: error\n",
    );
    fs::write(workspace.join("policy.yaml"), "trustPolicy: {unused: prune}\n").unwrap();
    let config = workspace.join(".config");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("config.yaml"), "trustPolicyExclude: [inherited]\n").unwrap();
    run_ok(&workspace, &["install"]);
    let output = pacquet(&workspace, ["config", "get", "trustPolicyExclude"]).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");
    run_ok(&workspace, &["exec", "node", "--version"]);
}

/// Dropping a dependency is drift the install absorbs by rewriting the
/// loaded lockfile in place of a resolution, and `--lockfile-only` then
/// returns before materializing anything; the prune pass has to run on
/// that early return too.
#[test]
fn install_prunes_the_minimum_release_age_excludes_after_a_dependency_is_removed() {
    let (root, workspace, anchor) = setup();
    lock_foo_with_stale_excludes(&workspace);
    write_manifest(&workspace, "{}");

    run_ok(&workspace, &["install", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains("minimumReleaseAgeExclude:"),
        "a list left with no resolved entry must be dropped:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("minimumReleaseAgeExcludePrune: true"),
        "the prune setting itself must survive:\n{workspace_yaml}",
    );
    drop((root, anchor));
}

/// Lock `FOO@1.0.0`, then list it (alongside a package the workspace never
/// resolves) under `minimumReleaseAgeExcludePrune` so a later run that
/// drops it from the lockfile has something to prune.
fn lock_foo_with_stale_excludes(workspace: &Path) {
    write_manifest(workspace, &format!(r#"{{ "{FOO}": "1.0.0" }}"#));
    run_ok(workspace, &["install", "--lockfile-only"]);
    append_workspace_yaml(
        workspace,
        &format!(
            "minimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\n\
             minimumReleaseAgeExclude:\n  \
             - '{FOO}@1.0.0 || 2.0.0'\n  \
             - '@pnpm.e2e/bar@100.0.0'\n",
        ),
    );
}

fn assert_excludes_narrowed_to_foo_2(workspace: &Path) {
    let workspace_yaml = read(workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("{FOO}@2.0.0")),
        "the narrowed exclude must keep the newly resolved version:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("1.0.0"),
        "the previously resolved version must be pruned once it is unresolved:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the exclude for an absent package must be dropped:\n{workspace_yaml}",
    );
}

/// Regression test for [pnpm/pnpm#14612](https://github.com/pnpm/pnpm/issues/14612):
/// with a lockfile per project, the prune pass checks the entries against
/// every project's lockfile, so an entry only a sibling resolves survives
/// while one no project resolves is dropped.
#[test]
fn install_prunes_the_minimum_release_age_excludes_across_per_project_lockfiles() {
    let (root, workspace, anchor) = setup();
    per_project_lockfile_workspace_with_stale_exclude(&workspace);

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_excludes_pruned_across_projects(&workspace);
    drop((root, anchor));
}

#[test]
fn verify_deps_after_pruning_excludes_across_project_lockfiles() {
    let (_root, workspace, _anchor) = setup();
    per_project_lockfile_workspace_with_stale_exclude(&workspace);
    append_workspace_yaml(&workspace, "verifyDepsBeforeRun: error\n");
    run_ok(&workspace, &["install"]);
    assert_excludes_pruned_across_projects(&workspace);
    let sibling_lockfile = workspace.join("packages/b/pnpm-lock.yaml");
    let sibling_contents = fs::read(&sibling_lockfile).unwrap();
    fs::remove_file(&sibling_lockfile).unwrap();
    run_ok(&workspace.join("packages/a"), &["exec", "node", "--version"]);
    fs::write(sibling_lockfile, sibling_contents).unwrap();
    run_ok(&workspace, &["-r", "exec", "node", "--version"]);
    for dir in [workspace.clone(), workspace.join("packages/a"), workspace.join("packages/b")] {
        run_ok(&dir, &["exec", "node", "--version"]);
    }
}

#[test]
fn recursive_update_prunes_the_minimum_release_age_excludes_across_per_project_lockfiles() {
    let (root, workspace, anchor) = setup();
    per_project_lockfile_workspace_with_stale_exclude(&workspace);

    run_ok(&workspace, &["update", "--recursive", "--lockfile-only"]);

    assert_excludes_pruned_across_projects(&workspace);
    drop((root, anchor));
}

/// A filtered run leaves the unselected projects' lockfiles as they were,
/// possibly behind their manifests, so it prunes nothing even when every
/// project has a lockfile.
#[test]
fn filtered_install_keeps_the_excludes_under_per_project_lockfiles() {
    let (root, workspace, anchor) = setup();
    per_project_lockfile_workspace_with_stale_exclude(&workspace);
    run_ok(&workspace, &["install", "--lockfile-only"]);
    append_workspace_yaml(&workspace, "  - '@pnpm.e2e/foobar@100.0.0'\n");

    run_ok(&workspace, &["--filter", "a", "install", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/foobar@100.0.0"),
        "a filtered run must not prune:\n{workspace_yaml}",
    );
    drop((root, anchor));
}

#[test]
fn install_prunes_trust_policy_excludes_across_per_project_lockfiles() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages:\n  - 'packages/*'\n\
             sharedWorkspaceLockfile: false\n\
             trustPolicyExcludePrune: true\n\
             trustPolicyExclude:\n  \
             - '{FOO}@1.0.0'\n  \
             - '@pnpm.e2e/bar@100.0.0'\n  \
             - '@pnpm.e2e/foobar@100.0.0'\n",
        ),
    );
    for (name, dependency, version) in [("a", FOO, "1.0.0"), ("b", "@pnpm.e2e/bar", "100.0.0")] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create the package dir");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { dependency: version },
            })
            .to_string(),
        )
        .expect("write the package manifest");
    }

    run_ok(&workspace, &["install", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("{FOO}@1.0.0")),
        "the entry project a resolves must survive:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar@100.0.0"),
        "the entry project b resolves must survive:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/foobar"),
        "the entry no project resolves must be dropped:\n{workspace_yaml}",
    );
    drop((root, anchor));
}

#[test]
fn install_prunes_unused_permission_entries_across_per_project_lockfiles() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages:\n  - 'packages/*'\n\
             sharedWorkspaceLockfile: false\n\
             permissions:\n  \
             unused: prune\n  \
             rules: {{}}\n\
             allowBuilds:\n  \
             '{FOO}': set this to true or false\n  \
             '@pnpm.e2e/bar': set this to true or false\n  \
             '@pnpm.e2e/foobar': set this to true or false\n",
        ),
    );
    for (name, dependency, version) in [("a", FOO, "1.0.0"), ("b", "@pnpm.e2e/bar", "100.0.0")] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create the package dir");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { dependency: version },
            })
            .to_string(),
        )
        .expect("write the package manifest");
    }

    run_ok(&workspace, &["install", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(FOO),
        "the undecided allowBuilds entry for project a must survive:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar"),
        "the undecided allowBuilds entry for project b must survive:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/foobar"),
        "the undecided allowBuilds entry no project resolves must be dropped:\n{workspace_yaml}",
    );
    drop((root, anchor));
}

#[test]
fn install_filtered_to_packages_keeps_excludes_when_root_is_unselected() {
    let (root, workspace, anchor) = setup();
    per_project_lockfile_workspace_with_stale_exclude(&workspace);
    run_ok(&workspace, &["install", "--lockfile-only"]);
    append_workspace_yaml(&workspace, "  - '@pnpm.e2e/foobar@100.0.0'\n");

    run_ok(&workspace, &["--filter", "./packages/**", "install", "--lockfile-only"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/foobar@100.0.0"),
        "an uninstalled root project's exclude must not be pruned:\n{workspace_yaml}",
    );
    drop((root, anchor));
}

/// Projects `a` (on `FOO@1.0.0`) and `b` (on `@pnpm.e2e/bar@100.0.0`), each
/// with its own lockfile, and an exclude list naming both plus a package
/// nothing depends on.
fn per_project_lockfile_workspace_with_stale_exclude(workspace: &Path) {
    write_manifest(workspace, "{}");
    append_workspace_yaml(
        workspace,
        &format!(
            "packages:\n  - 'packages/*'\n\
             sharedWorkspaceLockfile: false\n\
             minimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\n\
             minimumReleaseAgeExclude:\n  \
             - '{FOO}@1.0.0'\n  \
             - '@pnpm.e2e/bar@100.0.0'\n  \
             - '@pnpm.e2e/foobar@100.0.0'\n",
        ),
    );
    write_exclude_workspace_projects(workspace);
}

fn write_exclude_workspace_projects(workspace: &Path) {
    for (name, dependency, version) in [("a", FOO, "1.0.0"), ("b", "@pnpm.e2e/bar", "100.0.0")] {
        let project = workspace.join("packages").join(name);
        fs::create_dir_all(&project).expect("create the package dir");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { dependency: version },
            })
            .to_string(),
        )
        .expect("write the package manifest");
    }
}

fn assert_excludes_pruned_across_projects(workspace: &Path) {
    let workspace_yaml = read(workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("{FOO}@1.0.0")),
        "the entry project a resolves must survive:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bar@100.0.0"),
        "the entry project b resolves must survive:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/foobar"),
        "the entry no project resolves must be dropped:\n{workspace_yaml}",
    );
}

/// The `trustPolicyExcludePrune` counterpart of
/// [`prunes_the_minimum_release_age_excludes`], over `trustPolicyExclude`.
#[test]
fn prunes_the_trust_policy_excludes() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "trustPolicyExcludePrune: true\n\
             trustPolicyExclude:\n  \
             - '{FOO}@1.0.0 || 2.0.0'\n  \
             - '@pnpm.e2e/bar@100.0.0'\n  \
             - '@pnpm.e2e/*' # forward-looking\n",
        ),
    );

    run_ok(&workspace, &["add", &format!("{FOO}@2.0.0")]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("{FOO}@2.0.0")),
        "the narrowed exclude must keep the resolved version:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("1.0.0"),
        "the version no longer resolved must be pruned:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the exclude for an absent package must be dropped:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("@pnpm.e2e/*"),
        "a glob exclude must survive:\n{workspace_yaml}",
    );
    assert!(
        workspace_yaml.contains("# forward-looking"),
        "a surviving entry must keep its comment:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// Regression test for [pnpm/pnpm#15571](https://github.com/pnpm/pnpm/issues/15571).
#[test]
fn install_prunes_minimum_release_age_excludes_with_zero_indentation() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "1.0.0" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!(
            "minimumReleaseAge: 0\nminimumReleaseAgeExcludePrune: true\n\
             minimumReleaseAgeExclude:\n\
             - '{FOO}@1.0.0'\n\
             - '@pnpm.e2e/bar@100.0.0'\n",
        ),
    );

    run_ok(&workspace, &["install"]);

    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("- '{FOO}@1.0.0'")),
        "surviving entry must be kept with zero indentation:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains(&format!("  - '{FOO}@1.0.0'")),
        "must not insert two-space indentation when zero indentation was used:\n{workspace_yaml}",
    );
    assert!(
        !workspace_yaml.contains("@pnpm.e2e/bar"),
        "the exclude for an absent package must be dropped:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

/// Regression test for [pnpm#13715](https://github.com/pnpm/pnpm/issues/13715).
#[test]
fn add_moves_a_catalog_locked_on_another_version() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': 1.0.0\n"),
    );
    run_ok(&workspace, &["install", "--lockfile-only"]);

    // Widen the entry to a range that keeps 1.0.0 resolved, so the wanted
    // version below is inside the range but is not what the entry resolves to.
    let widened = read(&workspace, "pnpm-workspace.yaml").replace("': 1.0.0", "': ^1.0.0");
    std::fs::write(workspace.join("pnpm-workspace.yaml"), widened).expect("widen the catalog");
    run_ok(&workspace, &["install", "--lockfile-only"]);
    assert_eq!(catalog_snapshot(&workspace, FOO), ("^1.0.0".to_string(), "1.0.0".to_string()));

    run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@1.1.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert_eq!(catalog_snapshot(&workspace, FOO), ("^1.1.0".to_string(), "1.1.0".to_string()));
    let workspace_yaml = read(&workspace, "pnpm-workspace.yaml");
    assert!(
        workspace_yaml.contains(&format!("'{FOO}': ^1.1.0")),
        "the catalog entry should move onto the added version:\n{workspace_yaml}",
    );

    drop((root, anchor));
}

#[test]
fn update_moves_a_catalog_to_an_older_in_range_version() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "catalog:" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': ^1.0.0\n"),
    );
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let (_, resolved) = catalog_snapshot(&workspace, FOO);
    assert_ne!(resolved, "1.0.0", "the entry has to start on a newer version than the request");

    run_ok(&workspace, &["update", "--lockfile-only", &format!("{FOO}@1.0.0")]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));
    assert_eq!(catalog_snapshot(&workspace, FOO).1, "1.0.0");

    drop((root, anchor));
}

/// A filtered add moves the entry for the project it targets. A project that
/// declares the same package directly, and wasn't targeted, keeps its own
/// resolution.
#[test]
fn add_moving_a_catalog_leaves_an_untargeted_project_alone() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages:\n  - 'packages/*'\ncatalogMode: strict\nautoDedupe: false\ncatalog:\n  '{FOO}': 1.0.0\n",
        ),
    );
    for (name, spec) in [("a", "catalog:"), ("b", "^1.0.0")] {
        let dir = workspace.join("packages").join(name);
        std::fs::create_dir_all(&dir).expect("create the package dir");
        std::fs::write(
            dir.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { FOO: spec },
            })
            .to_string(),
        )
        .expect("write the package manifest");
    }
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let widened = read(&workspace, "pnpm-workspace.yaml").replace("': 1.0.0", "': ^1.0.0");
    std::fs::write(workspace.join("pnpm-workspace.yaml"), widened).expect("widen the catalog");
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let untargeted_before = importer_dep_version(&workspace, "packages/b", FOO);

    run_ok(&workspace, &["--dir", "packages/a", "add", "--lockfile-only", &format!("{FOO}@1.1.0")]);

    assert_eq!(catalog_snapshot(&workspace, FOO), ("^1.1.0".to_string(), "1.1.0".to_string()));
    assert_eq!(importer_dep_version(&workspace, "packages/a", FOO), "1.1.0");
    assert_eq!(
        importer_dep_version(&workspace, "packages/b", FOO),
        untargeted_before,
        "the project the add didn't target keeps its resolution",
    );

    drop((root, anchor));
}

/// The version `importer` resolved `name` to, read back from the lockfile.
fn importer_dep_version(workspace: &Path, importer: &str, name: &str) -> String {
    let lockfile = crate::_utils::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    lockfile.importers
        .get(importer)
        .and_then(|snapshot| snapshot.dependencies.as_ref())
        .and_then(|dependencies| {
            dependencies.get(&PkgName::parse(name).expect("parse the package name"))
        })
        .map(|dependency| dependency.version.to_string())
        .unwrap_or_else(|| panic!("{importer} has no resolved {name}"))
}

/// The same move has to reach a project that keeps its own lockfile, where
/// importer ids are relative to the project rather than to the workspace.
#[test]
fn add_moves_a_catalog_with_a_per_project_lockfile() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages:\n  - 'packages/*'\nsharedWorkspaceLockfile: false\ncatalogMode: strict\ncatalog:\n  '{FOO}': 1.0.0\n",
        ),
    );
    let project = workspace.join("packages/a");
    std::fs::create_dir_all(&project).expect("create the package dir");
    std::fs::write(
        project.join("package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { FOO: "catalog:" },
        })
        .to_string(),
    )
    .expect("write the package manifest");
    run_ok(&workspace, &["--dir", "packages/a", "install", "--lockfile-only"]);
    let widened = read(&workspace, "pnpm-workspace.yaml").replace("': 1.0.0", "': ^1.0.0");
    std::fs::write(workspace.join("pnpm-workspace.yaml"), widened).expect("widen the catalog");
    run_ok(&workspace, &["--dir", "packages/a", "install", "--lockfile-only"]);
    assert_eq!(catalog_snapshot(&project, FOO), ("^1.0.0".to_string(), "1.0.0".to_string()));

    run_ok(&workspace, &["--dir", "packages/a", "add", "--lockfile-only", &format!("{FOO}@1.1.0")]);

    assert_eq!(catalog_snapshot(&project, FOO), ("^1.1.0".to_string(), "1.1.0".to_string()));

    drop((root, anchor));
}

/// Regression test for [pnpm/pnpm#14865](https://github.com/pnpm/pnpm/issues/14865):
/// naming no version asks for whatever the workspace agreed on, so the entry
/// stands even where it is not the range `latest` would have produced.
#[test]
fn strict_add_without_a_version_reuses_a_catalog_behind_the_latest_release() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': ^100.0.0\n"),
    );

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));

    drop((root, anchor));
}

/// A catalog entry stands even in `manual` mode, where nothing would have
/// moved the dependency into the catalog on its own.
#[test]
fn manual_add_without_a_version_reuses_the_catalog() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: manual\ncatalog:\n  '{FOO}': ^100.0.0\n"),
    );

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));

    drop((root, anchor));
}

#[test]
fn prefer_add_without_a_version_reuses_a_matching_catalog_range() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: prefer\ncatalog:\n  '{FOO}': ^100.0.0\n"),
    );

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));

    drop((root, anchor));
}

#[test]
fn strict_add_without_a_version_reuses_a_matching_catalog_range() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("catalogMode: strict\ncatalog:\n  '{FOO}': ^100.0.0\n"),
    );

    run_ok(&workspace, &["add", "--lockfile-only", FOO]);

    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:"));

    drop((root, anchor));
}

#[test]
fn add_saves_in_the_catalog_selected_by_the_nested_setting() {
    let (_root, workspace, _anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        "saveCatalogName: legacy\ncatalog: {entries: {}, defaultSaveTarget: tools}\n",
    );
    run_ok(&workspace, &["add", "--lockfile-only", &format!("{FOO}@1.0.0")]);
    assert_eq!(dep_spec(&workspace, FOO).as_deref(), Some("catalog:tools"));
    let yaml: serde_json::Value =
        serde_saphyr::from_str(&read(&workspace, "pnpm-workspace.yaml")).unwrap();
    assert_eq!(yaml["catalog"]["defaultSaveTarget"], "tools");
    assert_eq!(yaml["catalogs"]["tools"][FOO], "1.0.0");
}

fn write_project(workspace: &Path, name: &str, dependencies: &serde_json::Value) {
    let project = workspace.join("packages").join(name);
    fs::create_dir_all(&project).expect("create the package dir");
    fs::write(
        project.join("package.json"),
        serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies })
            .to_string(),
    )
    .expect("write the package manifest");
}

/// Lock `FOO` from a `^100.0.0` catalog entry at 100.0.0 for project `a`,
/// which also depends on a package pinning `FOO` 100.1.0, then add project
/// `b` referencing the same entry.
fn lock_catalog_range_below_a_newer_locked_version(workspace: &Path, registry_yaml: &str) {
    write_manifest(workspace, "{}");
    append_workspace_yaml(
        workspace,
        &format!(
            "{registry_yaml}autoDedupe: false\npackages:\n  - 'packages/*'\ncatalog:\n  '{FOO}': 100.0.0\n",
        ),
    );
    write_project(
        workspace,
        "a",
        &serde_json::json!({ FOO: "catalog:", "@pnpm.e2e/has-foo-100.1.0-dep-1": "1.0.0" }),
    );
    run_ok(workspace, &["install", "--lockfile-only"]);

    let workspace_yaml = read(workspace, "pnpm-workspace.yaml")
        .replace(&format!("'{FOO}': 100.0.0"), &format!("'{FOO}': ^100.0.0"));
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");
    run_ok(workspace, &["install", "--lockfile-only"]);
    let (specifier, version) = catalog_snapshot(workspace, FOO);
    assert_eq!(specifier, "^100.0.0");
    assert!(version.ends_with("100.0.0"), "the catalog snapshot locks {version}");

    write_project(workspace, "b", &serde_json::json!({ FOO: "catalog:" }));
}

fn assert_catalog_consumers_agree(workspace: &Path, version: &str) {
    assert_eq!(catalog_snapshot(workspace, FOO), ("^100.0.0".to_string(), version.to_string()));
    assert_eq!(importer_dep_version(workspace, "packages/a", FOO), version);
    assert_eq!(importer_dep_version(workspace, "packages/b", FOO), version);
    run_ok(workspace, &["install", "--frozen-lockfile", "--lockfile-only"]);
}

#[test]
fn new_project_resolves_catalog_entry_to_the_locked_catalog_version() {
    let (root, workspace, anchor) = setup();
    lock_catalog_range_below_a_newer_locked_version(&workspace, "");

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_catalog_consumers_agree(&workspace, "100.0.0");
    drop((root, anchor));
}

/// A scope route to a registry that declares a prefix locks prefixed keys.
#[test]
fn new_project_resolves_a_prefixed_catalog_key_to_the_locked_catalog_version() {
    let (root, workspace, anchor) = setup();
    let registry = anchor.mock_instance.url();
    let registry_yaml = format!(
        "registry: {}\nregistries:\n  '{registry}':\n    scopes: ['@pnpm.e2e']\n    prefix: work\n",
        registry.replace("127.0.0.1", "localhost"),
    );
    lock_catalog_range_below_a_newer_locked_version(&workspace, &registry_yaml);

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_catalog_consumers_agree(&workspace, "work:100.0.0");
    drop((root, anchor));
}

#[test]
fn install_reconciles_importers_that_disagree_on_a_catalog_version() {
    let (root, workspace, anchor) = setup();
    lock_catalog_range_below_a_newer_locked_version(&workspace, "");
    run_ok(&workspace, &["install", "--lockfile-only"]);
    edit_lockfile(&workspace, |lockfile| {
        lockfile.importers
            .get_mut("packages/b")
            .and_then(|snapshot| snapshot.dependencies.as_mut())
            .and_then(|dependencies| dependencies.get_mut(&PkgName::parse(FOO).unwrap()))
            .expect("the lockfile records packages/b")
            .version = "100.1.0".parse().unwrap();
    });
    assert_eq!(importer_dep_version(&workspace, "packages/b", FOO), "100.1.0");

    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_catalog_consumers_agree(&workspace, "100.0.0");
    drop((root, anchor));
}

/// A merged lockfile can pair a catalog snapshot's specifier with a version
/// outside its range. That version must not reach a project.
#[test]
fn catalog_snapshot_version_outside_its_range_is_not_reused() {
    let (root, workspace, anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        &format!("autoDedupe: false\npackages:\n  - 'packages/*'\ncatalog:\n  '{FOO}': ^1.0.0\n"),
    );
    write_project(
        &workspace,
        "a",
        &serde_json::json!({ FOO: "catalog:", "@pnpm.e2e/has-foo-100.1.0-dep-1": "1.0.0" }),
    );
    run_ok(&workspace, &["install", "--lockfile-only"]);
    let (specifier, locked) = catalog_snapshot(&workspace, FOO);
    assert_eq!(specifier, "^1.0.0");
    edit_lockfile(&workspace, |lockfile| {
        lockfile.catalogs
            .as_mut()
            .and_then(|catalogs| catalogs.get_mut("default"))
            .and_then(|catalog| catalog.get_mut(FOO))
            .expect("the default catalog snapshot records foo")
            .version = "100.1.0".to_string();
    });
    assert_eq!(catalog_snapshot(&workspace, FOO).1, "100.1.0");

    write_project(&workspace, "b", &serde_json::json!({ FOO: "catalog:" }));
    run_ok(&workspace, &["install", "--lockfile-only"]);

    assert_eq!(importer_dep_version(&workspace, "packages/a", FOO), locked);
    assert_eq!(importer_dep_version(&workspace, "packages/b", FOO), locked);
    assert_eq!(catalog_snapshot(&workspace, FOO), ("^1.0.0".to_string(), locked));
    drop((root, anchor));
}

#[test]
fn grouped_trust_policy_warns_without_pruning() {
    let (_root, workspace, _anchor) = setup();
    fs::write(
        workspace.join(".pnpmfile.cjs"),
        r#"exports.hooks = {
            updateConfig(config) {
                if (config.trustPolicyExcludePrune !== false) throw new Error("expected pruning to be disabled")
                return config
            }
        }"#,
    ).unwrap();
    write_manifest(&workspace, &format!(r#"{{ "{FOO}": "1.0.0" }}"#));
    append_workspace_yaml(
        &workspace,
        &format!(
            "trustPolicy:\n  exclude: ['{FOO}@1.0.0', obsolete, 'future-*']\n  unused: warn\ntrustPolicyExcludePrune: true\n",
        ),
    );
    let before = read(&workspace, "pnpm-workspace.yaml");
    let output = pacquet(&workspace, ["install", "--reporter=ndjson"]).output().unwrap();
    let logs = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{logs}");
    let warning = logs
        .lines()
        .find(|line| line.contains("trustPolicy exclusions are unused"))
        .unwrap_or_else(|| panic!("{logs}"));
    assert!(warning.contains("obsolete"), "{warning}");
    assert!(!warning.contains("future-") && !warning.contains(FOO), "{warning}");
    assert_eq!(read(&workspace, "pnpm-workspace.yaml"), before);
}

#[test]
fn grouped_trust_policy_keeps_empty_list_over_flat_exclusions() {
    let (_root, workspace, _anchor) = setup();
    write_manifest(&workspace, "{}");
    append_workspace_yaml(
        &workspace,
        "trustPolicy: {mode: off, unused: prune, exclude: [gone]}\ntrustPolicyExclude: [legacy]\nverifyDepsBeforeRun: error\n",
    );
    run_ok(&workspace, &["install"]);
    let text = read(&workspace, "pnpm-workspace.yaml");
    assert!(text.contains("trustPolicy: {mode: off, unused: prune, exclude: []}"), "{text}");
    assert!(text.contains("trustPolicyExclude: [legacy]"), "{text}");
    run_ok(&workspace, &["exec", "node", "--version"]);
}

#[test]
fn warm_install_warns_when_only_unused_trust_policy_changes() {
    for shared in [true, false] {
        check_unused_trust_warning(shared, "ignore");
        check_unused_trust_warning(shared, "warn");
    }
}

fn check_unused_trust_warning(shared: bool, initial: &str) {
    let (_root, workspace, _anchor) = setup();
    write_manifest(&workspace, r#"{"alias":"link:packages/member"}"#);
    let member = workspace.join("packages/member");
    fs::create_dir_all(&member).unwrap();
    fs::write(
        member.join("package.json"),
        serde_json::json!({
            "name": "member",
            "dependencies": { FOO: "1.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    append_workspace_yaml(
        &workspace,
        &format!(
            "packages: ['packages/*']\nsharedWorkspaceLockfile: {shared}\npermissions: {{unused: prune, rules: {{}}}}\nallowBuilds: {{member: true}}\ntrustPolicy: {{exclude: ['{FOO}', member, alias, obsolete], unused: {initial}}}\n",
        ),
    );
    let install = || {
        let output = pacquet(&workspace, ["install", "--reporter=ndjson"])
            .with_env("TRACE", "pnpm::install=debug")
            .output()
            .unwrap();
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(output.status.success(), "{logs}");
        logs
    };
    let warning = "trustPolicy exclusions are unused: member, alias, obsolete";
    let logs = install();
    assert_eq!(logs.matches(warning).count(), usize::from(initial == "warn"), "{logs}");
    let path = workspace.join("pnpm-workspace.yaml");
    let policy = read(&workspace, "pnpm-workspace.yaml").replace("unused: ignore", "unused: warn");
    assert!(policy.contains("member: true"), "{policy}");
    fs::write(&path, &policy).unwrap();
    let logs = install();
    assert!(logs.contains("Already up to date"), "{logs}");
    assert!(logs.contains("repeat-install fast path taken"), "{logs}");
    assert_eq!(logs.matches(warning).count(), 1, "{logs}");
    assert_eq!(fs::read_to_string(path).unwrap(), policy);
}

#[test]
fn trust_policy_pruning_ignores_workspace_members_and_link_aliases() {
    for shared in [true, false] {
        for dependencies in ["{}", r#"{"alias":"link:packages/member"}"#] {
            let (_root, workspace, _anchor) = setup();
            write_manifest(&workspace, dependencies);
            let member = workspace.join("packages/member");
            fs::create_dir_all(&member).unwrap();
            fs::write(member.join("package.json"), r#"{"name":"member"}"#).unwrap();
            append_workspace_yaml(
                &workspace,
                &format!(
                    "packages: ['packages/*']\nsharedWorkspaceLockfile: {shared}\npermissions: {{unused: prune, rules: {{}}}}\nallowBuilds: {{member: true}}\ntrustPolicy: {{exclude: [member, alias], unused: prune}}\nverifyDepsBeforeRun: error\n",
                ),
            );
            run_ok(&workspace, &["install"]);
            let text = read(&workspace, "pnpm-workspace.yaml");
            assert!(text.contains("exclude: []"), "{text}");
            assert!(text.contains("member: true"), "{text}");
            run_ok(&workspace, &["exec", "node", "--version"]);
        }
    }
}
