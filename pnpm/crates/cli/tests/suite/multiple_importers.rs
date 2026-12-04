//! Ports of the upstream multi-importer install suites, the
//! workspace-subset (`--filter`) and shared-lockfile scenarios from
//! `installing/deps-installer/test/install/multipleImporters.ts`, the
//! workspace cases of `installing/deps-restorer/test/index.ts`, and the
//! CLI-level `pnpm/test/monorepo/index.ts` items. See
//! `plans/TEST_PORTING.md`.
//!
//! Upstream drives subset installs through `mutateModules` /
//! `mutateModulesInSingleProject` with a shared lockfile dir; the CLI
//! equivalent is `pnpm --filter <project> install` in a
//! `pnpm-workspace.yaml` workspace.

pub use _utils::*;

use crate::_utils;

use serde_json::json;
use std::{
    fs,
    path::Path,
};

/// Where the lifecycle scripts of
/// [`recursive_install_builds_workspace_projects_in_correct_order`] record
/// the order they ran in, relative to each project directory.
const ORDER_LOG: &str = "../../order.txt";

const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";
const FOO: &str = "@pnpm.e2e/foo";
const FOOBAR: &str = "@pnpm.e2e/foobar";
const HAS_OPTIONAL_PEER: &str = "@pnpm.e2e/has-optional-peer";
const HELLO: &str = "@pnpm.e2e/hello-world-js-bin";
const NO_DEPS: &str = "@foo/no-deps";
const PARENT: &str = "@pnpm.e2e/pkg-with-1-dep";
const PEER_C: &str = "@pnpm.e2e/peer-c";
const PKG_WITH_GOOD_OPTIONAL: &str = "@pnpm.e2e/pkg-with-good-optional";
const QAR: &str = "@pnpm.e2e/qar";

/// TS: `dependencies of other importers are not pruned when (headless)
/// installing for a subset of importers` (`multipleImporters.ts:438`).
/// After bumping a selected project's dependency lockfile-only, the
/// frozen subset install must replace only the selected project's old
/// slot; the unselected project's materialization stays.
#[test]
fn deps_of_other_importers_are_not_pruned_when_headless_installing_a_subset() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("modulesCacheMaxAge: 0\n");
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    assert!(fixture.slot(FOO, "1.0.0").exists());

    fixture.run(["--filter", "project-1", "add", &format!("{FOO}@2.0.0"), "--lockfile-only"]);
    fixture.run(["--filter", "project-1", "install", "--frozen-lockfile"]);

    assert!(has_link(&project_1, FOO));
    assert!(has_link(&project_2, NO_DEPS));
    assert!(fixture.slot(FOO, "2.0.0").exists());
    assert!(!fixture.slot(FOO, "1.0.0").exists(), "the replaced slot must be pruned");
    assert!(
        fixture.slot(NO_DEPS, "1.0.0").exists(),
        "the unselected project's slot must survive the subset install",
    );
}

/// TS: `install only the dependencies of the specified importer. The
/// current lockfile has importers that do not exist anymore`
/// (`multipleImporters.ts:208`). A project leaves the workspace while
/// its materialization stays on disk; a later subset install must keep
/// the stale importer (and its packages) in the current lockfile.
#[test]
fn stale_current_lockfile_importers_are_retained_on_subset_install() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("hoistPattern:\n  - '*'\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    let project_3 = fixture.project(
        "project-3",
        "project-3",
        ManifestDeps { prod: &[(FOOBAR, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    let before = fixture.current();
    assert!(before.importers.contains_key("packages/project-3"));

    fs::remove_file(project_3.join("package.json")).expect("drop project-3 from the workspace");
    fixture.run(["install", "--lockfile-only", "--no-prefer-frozen-lockfile"]);
    assert!(
        !fixture.wanted().importers.contains_key("packages/project-3"),
        "the wanted lockfile must drop the removed importer",
    );

    fixture.run(["--filter", "project-1", "add", PARENT]);

    let current = fixture.current();
    assert!(
        current.importers.contains_key("packages/project-3"),
        "the still-materialized stale importer must stay in the current lockfile",
    );
    assert!(has_snapshot(&current, FOOBAR, "100.0.0"));
}

/// A filtered install keeps the importer of a project that is missing from
/// disk, as in a sparse checkout, with the packages and catalog entries
/// only that importer uses. Issue 16931.
#[test]
fn filtered_install_keeps_importers_of_projects_missing_from_disk() {
    assert_filtered_install_keeps_missing_project(&["project-1"]);
}

/// A `--filter` that selects every project on disk is still a filtered
/// install. Issue 16931.
#[test]
fn filter_selecting_every_project_on_disk_keeps_missing_importers() {
    assert_filtered_install_keeps_missing_project(&["project-1", "project-2"]);
}

fn assert_filtered_install_keeps_missing_project(filters: &[&str]) {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!("catalogs:\n  only-3:\n    '{FOOBAR}': 100.0.0\n"));
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    let project_3 = fixture.project(
        "project-3",
        "project-3",
        ManifestDeps { prod: &[(FOOBAR, "catalog:only-3")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);
    let before = fixture.wanted();
    assert!(before.importers.contains_key("packages/project-3"));

    fs::remove_dir_all(&project_3).expect("take project-3 off disk");
    write_project_manifest(
        &project_1,
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0"), (QAR, "100.0.0")], ..Default::default() },
    );
    let filter_args = filters
        .iter()
        .flat_map(|filter| ["--filter", filter]);
    fixture.run(filter_args.chain(["install", "--lockfile-only", "--no-prefer-frozen-lockfile"]));

    let wanted = fixture.wanted();
    assert!(has_snapshot(&wanted, QAR, "100.0.0"), "the selected project must be resolved");
    assert_eq!(
        wanted.importers.get("packages/project-3"),
        before.importers.get("packages/project-3"),
    );
    assert!(has_snapshot(&wanted, FOOBAR, "100.0.0"));
    assert_eq!(
        wanted.catalogs
            .as_ref()
            .and_then(|catalogs| catalogs.get("only-3")),
        before.catalogs
            .as_ref()
            .and_then(|catalogs| catalogs.get("only-3")),
    );
    assert!(!project_3.exists(), "the install must not recreate the missing project");
}

#[test]
fn filtered_install_refreshes_missing_project_catalogs_and_overrides() {
    for change_override in [false, true] {
        let fixture = WorkspaceFixture::new();
        fixture.append_workspace_yaml(&format!("catalog:\n  '{FOO}': 1.0.0\n"));
        fixture.project("active", "active", ManifestDeps::default());
        let missing = fixture.project(
            "missing",
            "missing",
            ManifestDeps {
                prod: &[(FOO, "catalog:"), ("active", "workspace:*")],
                ..Default::default()
            },
        );
        fs::write(
            fixture.workspace.join(".pnpmfile.mjs"),
            "export const hooks = { updateConfig: config => ({ ...config, filter: ['active'] }) }",
        )
        .unwrap();
        fixture.run(["install", "--lockfile-only"]);
        let hidden = fixture.workspace.join("hidden");
        fs::rename(&missing, &hidden).unwrap();
        if change_override {
            fixture.append_workspace_yaml(&format!("overrides:\n  '{FOO}': 2.0.0\n"));
        } else {
            let path = fixture.workspace.join("pnpm-workspace.yaml");
            let yaml = fs::read_to_string(&path).unwrap();
            fs::write(path, yaml.replace("1.0.0", "2.0.0")).unwrap();
        }
        fixture.run(["install", "--lockfile-only"]);
        let updated = fixture.wanted();
        assert_eq!(importer_version(&updated, "packages/missing", FOO), "2.0.0");
        assert_eq!(importer_version(&updated, "packages/missing", "active"), "link:../active");
        assert!(has_snapshot(&updated, FOO, "2.0.0"));
        fs::rename(hidden, missing).unwrap();
        fixture.run(["install", "--frozen-lockfile", "--lockfile-only"]);
    }
}

#[test]
fn missing_project_override_removal_preserves_lockfile_until_manifest_is_restored() {
    let fixture = WorkspaceFixture::new();
    let config = fixture.workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fixture.project("active", "active", ManifestDeps::default());
    let consumer = fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(FOO, "^1.0.0")], ..Default::default() },
    );
    fs::write(&config, format!("{base}\noverrides:\n  '{FOO}': 2.0.0\n")).unwrap();
    let install = ["--filter", "active", "install", "--lockfile-only"];
    fixture.run(install);
    let hidden = fixture.workspace.join("hidden");
    fs::rename(&consumer, &hidden).unwrap();
    fs::write(&config, format!("{base}\noverrides:\n  '{FOO}': 1.0.0\n")).unwrap();
    fixture.run(install);
    assert_eq!(importer_version(&fixture.wanted(), "packages/consumer", FOO), "1.0.0");
    let lockfile = fixture.workspace.join("pnpm-lock.yaml");
    let before = fs::read(&lockfile).unwrap();
    for settings in [base.clone(), format!("{base}\noverrides:\n  '{FOO}@2': 2.0.0\n")] {
        fs::write(&config, settings).unwrap();
        let result = fixture.command_at(&fixture.workspace, install);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success());
        for detail in
            ["ERR_PNPM_MISSING_PROJECT_OVERRIDE", "packages/consumer", FOO, "full checkout"]
        {
            assert!(stderr.contains(detail), "{stderr}");
        }
        assert_eq!(fs::read(&lockfile).unwrap(), before);
    }
    fs::rename(hidden, consumer).unwrap();
    fs::write(config, base).unwrap();
    fixture.run(install);
    assert_eq!(importer_specifier(&fixture.wanted(), "packages/consumer", FOO), "^1.0.0");
}

#[test]
fn removed_range_override_requires_the_missing_manifest_when_its_output_matches() {
    let mut lockfiles = Vec::new();
    for declared in ["100.1.0", "101.0.0"] {
        let fixture = WorkspaceFixture::new();
        let config = fixture.workspace.join("pnpm-workspace.yaml");
        let base = fs::read_to_string(&config).unwrap();
        fixture.project("active", "active", ManifestDeps::default());
        let missing = fixture.project(
            "consumer",
            "consumer",
            ManifestDeps { prod: &[(PARENT, "100.0.0"), (DEP, declared)], ..Default::default() },
        );
        fixture.append_workspace_yaml(&format!("overrides:\n  '{DEP}@100.1.0': 101.0.0\n"));
        fixture.run(["install", "--lockfile-only"]);
        let path = fixture.workspace.join("pnpm-lock.yaml");
        let before = fs::read(&path).unwrap();
        fs::remove_dir_all(missing).unwrap();
        fs::write(config, base).unwrap();
        let result = fixture.command_at(
            &fixture.workspace,
            ["--filter", "active", "install", "--lockfile-only"],
        );
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("ERR_PNPM_MISSING_PROJECT_OVERRIDE"),
        );
        assert_eq!(fs::read(path).unwrap(), before);
        lockfiles.push(before);
    }
    assert_eq!(lockfiles[0], lockfiles[1]);
}

#[test]
fn sparse_install_requires_manifest_for_ambiguous_override_changes() {
    for (selector, original, replacement, change) in [
        (format!("consumer>{FOO}"), "1.0.0", "2.0.0", None),
        (format!("{FOO}@"), "^1.0.0", "1.0.0", None),
        (format!("{FOO}@1"), "1.0.0", "2.0.0", Some("1.0.0")),
    ] {
        let fixture = WorkspaceFixture::new();
        let config = fixture.workspace.join("pnpm-workspace.yaml");
        let base = fs::read_to_string(&config).unwrap();
        fixture.project("active", "active", ManifestDeps::default());
        let missing = fixture.project(
            "consumer",
            "consumer",
            ManifestDeps { prod: &[(FOO, original)], ..Default::default() },
        );
        fixture.append_workspace_yaml(&format!("overrides:\n  '{selector}': {replacement}\n"));
        fixture.run(["install", "--lockfile-only"]);
        let lockfile = fixture.workspace.join("pnpm-lock.yaml");
        let before = fs::read(&lockfile).unwrap();
        assert_eq!(importer_specifier(&fixture.wanted(), "packages/consumer", FOO), replacement);
        fs::remove_dir_all(missing).unwrap();
        fs::write(&config, base).unwrap();
        if let Some(changed) = change {
            fixture.append_workspace_yaml(&format!("overrides:\n  '{selector}': {changed}\n"));
        }
        let result = fixture.command_at(
            &fixture.workspace,
            ["--filter", "active", "install", "--lockfile-only"],
        );
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("ERR_PNPM_MISSING_PROJECT_OVERRIDE"), "{selector}: {stderr}");
        assert_eq!(fs::read(lockfile).unwrap(), before);
    }
}

#[test]
fn missing_project_updates_local_override_to_registry() {
    let fixture = WorkspaceFixture::new();
    fixture.project("active", "active", ManifestDeps::default());
    let missing = fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    let config = fixture.workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fixture.append_workspace_yaml(&format!("overrides:\n  '{FOO}': link:packages/active\n"));
    fixture.run(["install", "--lockfile-only"]);
    assert!(importer_version(&fixture.wanted(), "packages/consumer", FOO).starts_with("link:"));
    fs::remove_dir_all(missing).unwrap();
    fs::write(config, format!("{base}\noverrides:\n  '{FOO}': 2.0.0\n")).unwrap();
    fixture.run(["--filter", "active", "install", "--lockfile-only"]);
    assert_eq!(importer_version(&fixture.wanted(), "packages/consumer", FOO), "2.0.0");
}

#[test]
fn sparse_install_requires_manifest_when_parent_changes_the_override_result() {
    for existing_parent in [true, false] {
        let fixture = WorkspaceFixture::new();
        fixture.project("active", "active", ManifestDeps::default());
        let project = fixture.project(
            "consumer",
            "consumer",
            ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
        );
        let config = fixture.workspace.join("pnpm-workspace.yaml");
        let base = fs::read_to_string(&config).unwrap();
        let parent = format!("  'consumer>{FOO}': link:packages/active\n");
        if existing_parent {
            fs::write(&config, format!("{base}\noverrides:\n{parent}")).unwrap();
        }
        fixture.run(["install", "--lockfile-only"]);
        let lockfile = fixture.workspace.join("pnpm-lock.yaml");
        let before = fs::read(&lockfile).unwrap();
        let hidden = fixture.workspace.join("hidden");
        fs::rename(&project, &hidden).unwrap();
        let rules = if existing_parent {
            format!("{parent}  '{FOO}': '-'\n")
        } else {
            format!("  'consumer>{FOO}': '-'\n")
        };
        fs::write(config, format!("{base}\noverrides:\n{rules}")).unwrap();
        let install = ["--filter", "active", "install", "--lockfile-only"];
        let result = fixture.command_at(&fixture.workspace, install);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success());
        assert!(stderr.contains("ERR_PNPM_MISSING_PROJECT_OVERRIDE"), "{stderr}");
        assert_eq!(fs::read(lockfile).unwrap(), before);
        fs::rename(hidden, project).unwrap();
        fixture.run(install);
        let wanted = fixture.wanted();
        if existing_parent {
            assert!(importer_version(&wanted, "packages/consumer", FOO).starts_with("link:"));
        } else {
            assert!(wanted.importers["packages/consumer"].dependencies.is_none());
        }
    }
}

#[test]
fn missing_project_drops_a_local_dependency_removed_by_override() {
    let fixture = WorkspaceFixture::new();
    fixture.project("active", "active", ManifestDeps::default());
    let consumer = fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(FOO, "1.0.0"), ("active", "workspace:*")], ..Default::default() },
    );
    let config = fixture.workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fixture.append_workspace_yaml(&format!("overrides:\n  '{FOO}': link:packages/active\n"));
    fixture.run(["install", "--lockfile-only"]);
    assert!(importer_version(&fixture.wanted(), "packages/consumer", FOO).starts_with("link:"));
    let hidden = fixture.workspace.join("hidden");
    fs::rename(&consumer, &hidden).unwrap();
    fs::write(config, format!("{base}\noverrides:\n  '{FOO}': '-'\n")).unwrap();
    fixture.run(["--filter", "active", "install", "--lockfile-only"]);
    let wanted = fixture.wanted();
    let deps = wanted.importers["packages/consumer"].dependencies.as_ref().unwrap();
    assert!(!deps.contains_key(&FOO.parse().unwrap()));
    assert_eq!(importer_version(&wanted, "packages/consumer", "active"), "link:../active");
    fs::rename(hidden, consumer).unwrap();
    fixture.run(["install", "--frozen-lockfile", "--lockfile-only"]);
}

#[test]
fn missing_project_requires_manifest_to_restore_a_deleted_dependency() {
    let fixture = WorkspaceFixture::new();
    fixture.project("active", "active", ManifestDeps::default());
    let project = fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    let config = fixture.workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fixture.append_workspace_yaml(&format!("overrides:\n  '{FOO}': '-'\n"));
    fixture.run(["install", "--lockfile-only"]);
    assert!(fixture.wanted().importers["packages/consumer"].dependencies.is_none());
    let lockfile = fixture.workspace.join("pnpm-lock.yaml");
    let before = fs::read(&lockfile).unwrap();
    let hidden = fixture.workspace.join("hidden");
    fs::rename(&project, &hidden).unwrap();
    let install = ["--filter", "active", "install", "--lockfile-only"];
    for settings in [base.clone(), format!("{base}\noverrides:\n  '{FOO}': 2.0.0\n")] {
        fs::write(&config, settings).unwrap();
        let result = fixture.command_at(&fixture.workspace, install);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success());
        for detail in ["ERR_PNPM_MISSING_PROJECT_OVERRIDE", "packages/consumer", FOO] {
            assert!(stderr.contains(detail), "{stderr}");
        }
        assert_eq!(fs::read(&lockfile).unwrap(), before);
    }
    fs::rename(hidden, project).unwrap();
    fs::write(config, base).unwrap();
    fixture.run(install);
    assert_eq!(importer_version(&fixture.wanted(), "packages/consumer", FOO), "1.0.0");
}

#[test]
fn frozen_install_accepts_shared_catalog_with_parent_override() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!(
        "catalog:\n  '{FOO}': 1.0.0\noverrides:\n  'first>{FOO}': 2.0.0\n",
    ));
    for name in ["first", "second"] {
        fixture.project(
            name,
            name,
            ManifestDeps { prod: &[(FOO, "catalog:")], ..Default::default() },
        );
    }
    fixture.run(["install", "--lockfile-only"]);
    let wanted = fixture.wanted();
    assert_eq!(importer_version(&wanted, "packages/first", FOO), "2.0.0");
    assert_eq!(importer_version(&wanted, "packages/second", FOO), "1.0.0");
    assert_eq!(importer_specifier(&wanted, "packages/first", FOO), "2.0.0");
    assert_eq!(importer_specifier(&wanted, "packages/second", FOO), "catalog:");
    fixture.run(["install", "--lockfile-only", "--frozen-lockfile"]);
}

#[test]
fn frozen_install_accepts_shared_catalog_with_distinct_peer_contexts() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!("catalog:\n  '{HAS_OPTIONAL_PEER}': 1.0.0\n"));
    for (name, version) in [("first", "1.0.0"), ("second", "1.0.1")] {
        fixture.project(
            name,
            name,
            ManifestDeps {
                prod: &[(HAS_OPTIONAL_PEER, "catalog:"), (PEER_C, version)],
                ..Default::default()
            },
        );
    }
    fixture.run(["install", "--lockfile-only"]);
    let wanted = fixture.wanted();
    assert_ne!(
        importer_version(&wanted, "packages/first", HAS_OPTIONAL_PEER),
        importer_version(&wanted, "packages/second", HAS_OPTIONAL_PEER),
    );
    fixture.run(["install", "--lockfile-only", "--frozen-lockfile"]);
}

#[test]
fn missing_project_can_remove_transitive_only_override() {
    let fixture = WorkspaceFixture::new();
    let config = fixture.workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fixture.project("active", "active", ManifestDeps::default());
    let missing = fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.append_workspace_yaml(&format!("overrides:\n  '{DEP}': 101.0.0\n"));
    fixture.run(["install", "--lockfile-only"]);
    assert!(has_snapshot(&fixture.wanted(), DEP, "101.0.0"));
    fs::remove_dir_all(missing).unwrap();
    fs::write(config, base).unwrap();
    fixture.run(["--filter", "active", "install", "--lockfile-only"]);
    assert!(has_snapshot(&fixture.wanted(), DEP, "100.1.0"));
}

#[test]
fn frozen_install_rejects_stale_importer_catalog_version() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!("catalog:\n  '{FOO}': 2.0.0\n"));
    fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[(FOO, "catalog:")], ..Default::default() },
    );
    fixture.project(
        "sibling",
        "sibling",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);
    let mut stale = fixture.wanted();
    stale.importers
        .get_mut("packages/consumer")
        .unwrap()
        .dependencies
        .as_mut()
        .unwrap()
        .get_mut(&FOO.parse().unwrap())
        .unwrap()
        .version = "1.0.0".parse().unwrap();
    stale
        .save_to_path(
            &fixture.workspace.join("pnpm-lock.yaml"),
            pnpm_lockfile::SymlinkedLockfile::Refuse,
        )
        .unwrap();
    let frozen =
        fixture.command_at(&fixture.workspace, ["install", "--lockfile-only", "--frozen-lockfile"]);
    assert!(!frozen.status.success());
    assert!(String::from_utf8_lossy(&frozen.stderr).contains("ERR_PNPM_OUTDATED_LOCKFILE"));
    fixture.run(["install", "--lockfile-only"]);
    assert_eq!(importer_version(&fixture.wanted(), "packages/consumer", FOO), "2.0.0");
}

#[test]
fn single_project_mutations_keep_missing_importers() {
    assert_single_project_mutations_keep_missing_importers(&WorkspaceFixture::new(), None);
}

#[test]
fn hook_filtered_single_project_mutations_keep_missing_importers() {
    assert_single_project_mutations_keep_missing_importers(
        &WorkspaceFixture::new(),
        Some(
            "export const hooks = { updateConfig: config => ({ ...config, filter: ['active', 'sibling'] }) }",
        ),
    );
}

#[test]
fn single_project_mutations_keep_missing_importers_with_auto_dedupe() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("autoDedupe: true\n");
    assert_single_project_mutations_keep_missing_importers(&fixture, None);
}

fn assert_single_project_mutations_keep_missing_importers(
    fixture: &WorkspaceFixture,
    hook: Option<&str>,
) {
    fixture.append_workspace_yaml(&format!("catalogs:\n  sparse:\n    '{FOOBAR}': 100.0.0\n"));
    let deps = || ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() };
    let active = fixture.project("active", "active", deps());
    let sibling = fixture.project("sibling", "sibling", deps());
    let missing = fixture.project(
        "missing",
        "missing",
        ManifestDeps {
            prod: &[(FOOBAR, "catalog:sparse"), ("sibling", "link:../sibling")],
            ..Default::default()
        },
    );
    fixture.run(["install", "--lockfile-only"]);
    let before = fixture.wanted();
    let sibling_manifest = fs::read(sibling.join("package.json")).unwrap();
    fs::remove_dir_all(&missing).unwrap();
    if let Some(hook) = hook {
        fs::write(fixture.workspace.join(".pnpmfile.mjs"), hook).unwrap();
    }

    for (command, package, expected_name, expected_version) in [
        ("add", format!("{QAR}@100.0.0"), QAR, "100.0.0"),
        ("update", format!("{FOO}@2.0.0"), FOO, "2.0.0"),
    ] {
        fixture.run_at(&active, ["--no-recursive", command, &package, "--lockfile-only"]);
        let wanted = fixture.wanted();
        assert_eq!(importer_version(&wanted, "packages/active", expected_name), expected_version);
        assert_eq!(fs::read(sibling.join("package.json")).unwrap(), sibling_manifest);
        assert_eq!(wanted.importers["packages/missing"], before.importers["packages/missing"]);
        assert!(has_snapshot(&wanted, FOOBAR, "100.0.0"));
        assert_eq!(wanted.catalogs, before.catalogs);
        assert!(!missing.exists());
    }

    fixture.run_at(&active, ["--no-recursive", "update", "--lockfile-only"]);
    assert_eq!(
        fixture.wanted().importers["packages/missing"],
        before.importers["packages/missing"],
    );
    if hook.is_none() {
        fixture.run(["install", "--lockfile-only", "--no-prefer-frozen-lockfile"]);
        assert!(!fixture.wanted().importers.contains_key("packages/missing"));
    }
}

#[test]
fn remove_on_a_stale_lockfile_preserves_missing_projects() {
    for hook in [false, true] {
        let fixture = WorkspaceFixture::new();
        let active = fixture.project(
            "active",
            "active",
            ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
        );
        let missing = fixture.project(
            "missing",
            "missing",
            ManifestDeps { prod: &[(QAR, "100.0.0")], ..Default::default() },
        );
        fixture.run(["install", "--lockfile-only"]);
        let before = fixture.wanted();
        fs::remove_dir_all(missing).unwrap();
        fixture.write_root_manifest(
            "root",
            ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
        );
        if hook {
            fs::write(fixture.workspace.join(".pnpmfile.mjs"), "export const hooks = { updateConfig: config => ({ ...config, filter: ['active'] }) }").unwrap();
            fixture.run(["remove", FOO, "--lockfile-only"]);
        } else {
            fixture.run_at(&active, ["remove", FOO, "--lockfile-only"]);
        }
        let wanted = fixture.wanted();
        assert!(wanted.importers["packages/active"].dependencies.is_none());
        assert_eq!(wanted.importers["packages/missing"], before.importers["packages/missing"]);
        assert!(has_snapshot(&wanted, QAR, "100.0.0"));
    }
}

#[test]
fn link_preserves_missing_projects() {
    let fixture = WorkspaceFixture::new();
    let active = fixture.project("active", "active", ManifestDeps::default());
    let missing = fixture.project(
        "missing",
        "missing",
        ManifestDeps { prod: &[(QAR, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);
    let before = fixture.wanted();
    fs::remove_dir_all(missing).unwrap();
    write_project_manifest(&fixture.workspace.join("local"), "local", ManifestDeps::default());
    fixture.run_at(&active, ["--filter", ".", "link", "../../local"]);
    let wanted = fixture.wanted();
    assert_eq!(wanted.importers["packages/missing"], before.importers["packages/missing"]);
    assert!(has_snapshot(&wanted, QAR, "100.0.0"));
    assert!(has_link(&active, "local"));
}

/// The dependencies of a project missing from disk still take part in the
/// resolution of a filtered install, so it writes the lockfile a full
/// checkout writes. Here the missing project supplies the optional peer a
/// selected project resolves, depends directly on a package another project
/// reaches only as an optional dependency, and is the only project that
/// depends on a `file:` directory. Issue 17791.
#[test]
fn filtered_install_resolves_against_projects_missing_from_disk() {
    let full_checkout =
        filtered_install_after_bump(ProjectThree::OnDisk, InstallMode::LockfileOnly);
    let sparse_checkout =
        filtered_install_after_bump(ProjectThree::OffDisk, InstallMode::LockfileOnly);
    assert_eq!(sparse_checkout, full_checkout);
}

/// A filtered install that links `node_modules` writes the same lockfile
/// and puts nothing in the directory of a project missing from disk.
#[test]
fn filtered_install_links_nothing_into_projects_missing_from_disk() {
    for mode in [InstallMode::Link, InstallMode::Hoisted] {
        let full_checkout = filtered_install_after_bump(ProjectThree::OnDisk, mode);
        let sparse_checkout = filtered_install_after_bump(ProjectThree::OffDisk, mode);
        assert_eq!(sparse_checkout, full_checkout);
    }
}

#[derive(Clone, Copy)]
enum ProjectThree {
    OnDisk,
    OffDisk,
}

#[derive(Clone, Copy)]
enum InstallMode {
    LockfileOnly,
    Link,
    Hoisted,
}

fn filtered_install_after_bump(project_3_state: ProjectThree, mode: InstallMode) -> String {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[(HAS_OPTIONAL_PEER, "1.0.0"), (PKG_WITH_GOOD_OPTIONAL, "1.0.0")],
            ..Default::default()
        },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(PEER_C, "1.0.0")], ..Default::default() },
    );
    let project_3 = fixture.project(
        "project-3",
        "project-3",
        ManifestDeps {
            prod: &[
                (PEER_C, "1.0.1"),
                ("is-positive", "1.0.0"),
                ("local-pkg", "file:../../local-pkg"),
                ("project-2", "workspace:*"),
            ],
            ..Default::default()
        },
    );
    let local_pkg = fixture.workspace.join("local-pkg");
    fs::create_dir(&local_pkg).expect("create local-pkg");
    fs::write(
        local_pkg.join("package.json"),
        json!({ "name": "local-pkg", "version": "1.0.0", "dependencies": { "is-negative": "1.0.0" } })
            .to_string(),
    )
    .expect("write local-pkg/package.json");
    let mode_args: &[&str] = match mode {
        InstallMode::LockfileOnly => &["--lockfile-only"],
        InstallMode::Link => &[],
        InstallMode::Hoisted => &["--config.node-linker=hoisted"],
    };
    fixture.run(std::iter::once("install").chain(mode_args.iter().copied()));

    if matches!(project_3_state, ProjectThree::OffDisk) {
        fs::remove_dir_all(&project_3).expect("take project-3 off disk");
    }
    write_project_manifest(
        &project_1,
        "project-1",
        ManifestDeps {
            prod: &[
                (HAS_OPTIONAL_PEER, "1.0.0"),
                (PKG_WITH_GOOD_OPTIONAL, "1.0.0"),
                (QAR, "100.0.0"),
            ],
            ..Default::default()
        },
    );
    fixture.run(
        ["--filter", "project-1", "--filter", "project-2", "install"]
            .into_iter()
            .chain(mode_args.iter().copied()),
    );
    if matches!(project_3_state, ProjectThree::OffDisk) {
        assert!(!project_3.exists(), "the install must not recreate the missing project");
    }
    fs::read_to_string(fixture.workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml")
}

/// TS: `current lockfile contains only installed dependencies when
/// adding a new importer to workspace with shared lockfile`
/// (`multipleImporters.ts:730`).
#[test]
fn current_lockfile_contains_only_installed_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["--filter", "project-1", "install", "--lockfile-only"]);
    fixture.run(["--filter", "project-2", "install"]);

    let current = fixture.current();
    let package_keys: Vec<String> = current.packages
        .iter()
        .flatten()
        .map(|(key, _)| key.to_string())
        .collect();
    assert_eq!(package_keys, [format!("{NO_DEPS}@1.0.0")]);
}

/// TS: `headless install is used when package linked to another package
/// in the workspace` (`multipleImporters.ts:540`). The subset install
/// after a lockfile-only resolve must go headless (it announces
/// "Lockfile is up to date, resolution step is skipped") without
/// installing the unselected link target's own dependencies.
#[test]
fn headless_install_is_used_when_package_is_linked_to_another_workspace_package() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[(FOO, "1.0.0"), ("project-2", "link:../project-2")],
            ..Default::default()
        },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    let records = fixture.run(["--filter", "project-1", "install"]);

    assert!(has_up_to_date_log(&records), "the subset install must go headless: {records:#?}");
    assert!(has_link(&project_1, FOO));
    assert!(has_link(&project_1, "project-2"));
    assert!(!project_2.join("node_modules").exists());
    assert!(!fixture.slot(NO_DEPS, "1.0.0").exists());
}

/// TS: `headless install is used with an up-to-date lockfile when
/// package references another package via workspace: protocol`
/// (`multipleImporters.ts:598`).
#[test]
fn headless_install_is_used_with_workspace_protocol_references() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[(FOO, "1.0.0"), ("project-2", "workspace:1.0.0")],
            ..Default::default()
        },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    let records = fixture.run(["install"]);

    assert!(has_up_to_date_log(&records), "the install must go headless: {records:#?}");
    assert!(has_link(&project_1, FOO));
    assert!(has_link(&project_1, "project-2"));
    assert!(has_link(&project_2, NO_DEPS));
}

/// TS: `headless install is used when packages are not linked from the
/// workspace (unless workspace ranges are used)`
/// (`multipleImporters.ts:656`). With `linkWorkspacePackages: false`, a
/// `workspace:*` range still links while a plain semver range resolves
/// from the registry, and the resulting mixed lockfile still passes
/// the freshness gate, so the reinstall goes headless.
#[test]
fn headless_install_is_used_when_packages_are_not_linked_from_the_workspace() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("linkWorkspacePackages: false\n");
    let foo_project = fixture.project(
        "foo",
        FOO,
        ManifestDeps { prod: &[(QAR, "workspace:*")], ..Default::default() },
    );
    let bar_project = fixture.project(
        "bar",
        "@pnpm.e2e/bar",
        ManifestDeps { prod: &[(QAR, "100.0.0")], ..Default::default() },
    );
    let qar_project = fixture.project("qar", QAR, ManifestDeps::default());
    set_version(&qar_project, "100.0.0");
    fixture.run(["install", "--lockfile-only"]);

    let records = fixture.run(["install"]);

    assert!(has_up_to_date_log(&records), "the install must go headless: {records:#?}");
    let foo_qar = fs::canonicalize(foo_project.join("node_modules").join(QAR))
        .expect("foo's workspace-range dependency is linked");
    assert_eq!(foo_qar, fs::canonicalize(&qar_project).expect("canonicalize the qar project"));
    let bar_qar = fs::canonicalize(bar_project.join("node_modules").join(QAR))
        .expect("bar's registry dependency is materialized");
    assert!(
        bar_qar.starts_with(fs::canonicalize(fixture.slot(QAR, "100.0.0")).expect("qar slot")),
        "a plain semver range must resolve from the registry when linking is off, got {bar_qar:?}",
    );
}

/// TS: `partial installation in a monorepo does not remove dependencies
/// of other workspace projects when lockfile is frozen`
/// (`multipleImporters.ts:865`). The wanted lockfile is edited so the
/// unselected project's transitive pin points elsewhere; the frozen
/// subset install must still not remove the previously-materialized
/// slots of the unselected project.
#[test]
fn partial_frozen_install_does_not_remove_dependencies_of_other_workspace_projects() {
    let fixture = WorkspaceFixture::new();
    // Project-1 pins 101.0.0 directly, outside project-2's transitive
    // `^100.0.0` range, so the resolver cannot converge the transitive
    // onto it and both versions get locked and materialized.
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0"), (DEP, "101.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    assert!(fixture.slot(DEP, "100.1.0").exists());

    // Repin the unselected project's transitive from 100.1.0 (what the
    // resolver picked for `^100.0.0`) to the 101.0.0 entry that
    // project-1's direct dependency already locked, the upstream test
    // rewrites the lockfile to the same effect, leaving the 100.1.0
    // materialization orphaned.
    repin_snapshot_dependency(
        &fixture.workspace.join("pnpm-lock.yaml"),
        &format!("{PARENT}@100.0.0"),
        DEP,
        "101.0.0",
    );

    fixture.run(["--filter", "project-1", "install", "--frozen-lockfile"]);

    assert!(fixture.slot(FOO, "1.0.0").exists());
    assert!(
        fixture.slot(PARENT, "100.0.0").exists(),
        "the unselected project's direct dependency must not be removed",
    );
    assert!(
        fixture.slot(DEP, "100.1.0").exists(),
        "the unselected project's previously-materialized transitive must not be removed",
    );
}

#[test]
fn workspace_linking_respects_dependency_depth() {
    for (link_workspace_packages, direct, transitive) in [
        ("false", "100.1.0", "100.1.0"),
        ("true", "link:../dep", "100.1.0"),
        ("deep", "link:../dep", "link:packages/dep"),
    ] {
        for prefer_workspace_packages in [false, true] {
            let fixture = WorkspaceFixture::new();
            fixture.append_workspace_yaml(&format!(
                "linkWorkspacePackages: {link_workspace_packages}\npreferWorkspacePackages: {prefer_workspace_packages}\n",
            ));
            fixture.project(
                "project",
                "project",
                ManifestDeps {
                    prod: &[(DEP, "100.1.0"), (PARENT, "100.0.0")],
                    ..Default::default()
                },
            );
            let dep_project = fixture.project("dep", DEP, ManifestDeps::default());
            set_version(&dep_project, "100.1.0");
            fixture.run(["install"]);

            let wanted = fixture.wanted();
            assert_eq!(importer_version(&wanted, "packages/project", DEP), direct);
            let parent_snapshots = snapshot_entries(&wanted, PARENT);
            assert_eq!(parent_snapshots.len(), 1);
            let subdependency = parent_snapshots[0].1.dependencies
                .as_ref()
                .and_then(|dependencies| {
                    dependencies.get(&DEP.parse().expect("parse package name"))
                })
                .expect("parent snapshot records the subdependency")
                .to_string();
            assert_eq!(subdependency, transitive);

            fs::remove_dir_all(fixture.workspace.join("node_modules"))
                .expect("remove node_modules");
            fixture.run(["install", "--frozen-lockfile"]);
        }
    }
}

/// TS: `resolve a subdependency from the workspace`
/// (`multipleImporters.ts:1427`). With `linkWorkspacePackages: deep`, a
/// transitive resolves to the workspace project as a `link:`, and the
/// headless reinstall does not fail on links in subdeps.
#[test]
fn resolve_a_subdependency_from_the_workspace() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("linkWorkspacePackages: deep\n");
    fixture.project(
        "project",
        "project",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    let dep_project = fixture.project("dep", DEP, ManifestDeps::default());
    set_version(&dep_project, "100.1.0");
    fixture.run(["install"]);

    let wanted = fixture.wanted();
    let parent_snapshots = snapshot_entries(&wanted, PARENT);
    assert_eq!(parent_snapshots.len(), 1);
    let subdependency = parent_snapshots[0].1.dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&DEP.parse().expect("parse package name")))
        .expect("parent snapshot records the subdependency")
        .to_string();
    assert_eq!(subdependency, "link:packages/dep");

    fs::remove_dir_all(fixture.workspace.join("node_modules")).expect("remove node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
}

#[test]
fn resolve_transitive_falls_back_to_registry_when_workspace_prerelease_mismatches() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("linkWorkspacePackages: deep\n");
    fixture.project(
        "project",
        "project",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    let dep_project = fixture.project("dep", DEP, ManifestDeps::default());
    set_version(&dep_project, "100.1.0-next.0");
    fixture.run(["install"]);

    let wanted = fixture.wanted();
    let parent_snapshots = snapshot_entries(&wanted, PARENT);
    assert_eq!(parent_snapshots.len(), 1);
    let subdependency = parent_snapshots[0].1.dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&DEP.parse().expect("parse package name")))
        .expect("parent snapshot records the subdependency")
        .to_string();
    assert_eq!(subdependency, "100.1.0");
}

/// TS: `resolve a subdependency from the workspace, when it uses the
/// workspace protocol` (`multipleImporters.ts:1563`). The `workspace:*`
/// pin arrives through an override while `linkWorkspacePackages` is
/// off.
#[test]
fn resolve_a_subdependency_from_the_workspace_via_workspace_protocol_override() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!(
        "linkWorkspacePackages: false\noverrides:\n  '{DEP}': 'workspace:*'\n",
    ));
    fixture.project(
        "project",
        "project",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    let dep_project = fixture.project("dep", DEP, ManifestDeps::default());
    set_version(&dep_project, "100.1.0");
    fixture.run(["install"]);

    let wanted = fixture.wanted();
    let parent_snapshots = snapshot_entries(&wanted, PARENT);
    assert_eq!(parent_snapshots.len(), 1);
    let subdependency = parent_snapshots[0].1.dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&DEP.parse().expect("parse package name")))
        .expect("parent snapshot records the subdependency")
        .to_string();
    assert_eq!(subdependency, "link:packages/dep");

    fs::remove_dir_all(fixture.workspace.join("node_modules")).expect("remove node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
}

/// TS: `installing in a workspace` (`deps-restorer/test/index.ts:789`).
/// A subset headless install keeps the other project's packages in the
/// current lockfile.
#[test]
fn subset_headless_install_keeps_other_projects_packages_in_current_lockfile() {
    let fixture = WorkspaceFixture::new();
    let foo_project = fixture.project(
        "foo",
        "foo",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    let bar_project = fixture.project(
        "bar",
        "bar",
        ManifestDeps { prod: &[("foo", "workspace:*"), (NO_DEPS, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    assert!(has_link(&bar_project, "foo"));

    fixture.run(["--filter", "foo", "install", "--frozen-lockfile"]);

    assert!(has_link(&foo_project, HELLO));
    assert!(has_link(&bar_project, "foo"));
    let current = fixture.current();
    assert!(has_snapshot(&current, HELLO, "1.0.0"));
    assert!(
        has_snapshot(&current, NO_DEPS, "1.0.0"),
        "the other project's package must stay in the current lockfile",
    );
}

/// TS: `installing a package deeply installs all required dependencies`
/// (`deps-restorer/test/index.ts:897`). The selected project depends on
/// an external registry package whose own dependency resolves to a
/// workspace project (`link:packages/f` in its snapshot); the frozen
/// subset install must materialize that linked project's own
/// dependencies too.
#[test]
fn subset_headless_install_deeply_materializes_workspace_linked_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(
        "overrides:\n  '@pnpm.e2e/external-depend-on-internal-dep>@pnpm.e2e/internal-f': workspace:*\n",
    );
    let f_project = fixture.project(
        "f",
        "@pnpm.e2e/internal-f",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    let g_project = fixture.project(
        "g",
        "@pnpm.e2e/internal-g",
        ManifestDeps {
            prod: &[("@pnpm.e2e/external-depend-on-internal-dep", "1.0.0")],
            ..Default::default()
        },
    );
    fixture.run(["install", "--lockfile-only"]);

    fixture.run(["--filter", "@pnpm.e2e/internal-g", "install", "--frozen-lockfile"]);

    assert!(has_link(&g_project, "@pnpm.e2e/external-depend-on-internal-dep"));
    assert!(
        has_link(&f_project, HELLO),
        "the snapshot-linked workspace project's own dependencies must be materialized",
    );
    assert!(fixture.slot(HELLO, "1.0.0").exists());
}

/// TS: `linking the package's bin to another workspace package in a
/// monorepo` (`pnpm/test/monorepo/index.ts:1317`), including the frozen
/// reinstall after wiping every `node_modules`.
#[test]
fn links_workspace_package_bin_into_dependent_project() {
    let fixture = WorkspaceFixture::new();
    let hello_project = fixture.workspace.join("packages/hello");
    fs::create_dir_all(&hello_project).expect("create the hello project");
    fs::write(
        hello_project.join("package.json"),
        json!({ "name": "hello", "version": "1.0.0", "bin": "index.js" }).to_string(),
    )
    .expect("write hello's package.json");
    fs::write(hello_project.join("index.js"), "#!/usr/bin/env node\n").expect("write hello's bin");
    let main_project = fixture.project(
        "main",
        "main",
        ManifestDeps { prod: &[("hello", "workspace:*")], ..Default::default() },
    );

    fixture.run(["install"]);
    let bin_path = main_project.join("node_modules/.bin/hello");
    assert_bin_linked(&bin_path);

    fs::remove_dir_all(main_project.join("node_modules")).expect("remove main's node_modules");
    fs::remove_dir_all(fixture.workspace.join("node_modules")).expect("remove root node_modules");
    fixture.run(["install", "--frozen-lockfile"]);

    assert_bin_linked(&bin_path);
}

/// TS: `custom virtual store directory in a workspace with shared
/// lockfile` (`pnpm/test/monorepo/index.ts:1514`). `.modules.yaml`
/// records the resolved custom `virtualStoreDir`, on the fresh install
/// and again after a frozen reinstall from a wiped state.
#[test]
fn custom_virtual_store_directory_in_a_workspace_with_shared_lockfile() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("virtualStoreDir: virtual-store\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(FOO, "1.0.0")], ..Default::default() },
    );

    let expected = fixture.workspace.join("virtual-store");
    let assert_recorded_virtual_store = |phase: &str| {
        let modules = fixture.modules();
        assert_eq!(
            dunce::canonicalize(&modules.virtual_store_dir)
                .unwrap_or_else(|_| modules.virtual_store_dir.clone().into()),
            dunce::canonicalize(&expected).expect("canonicalize the custom virtual store"),
            "[{phase}] .modules.yaml must record the custom virtualStoreDir",
        );
    };

    fixture.run(["install"]);
    assert_recorded_virtual_store("fresh");

    fs::remove_dir_all(&expected).expect("remove the virtual store");
    fs::remove_dir_all(fixture.workspace.join("node_modules")).expect("remove node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
    assert_recorded_virtual_store("frozen");
}

/// TS: `relink local package when publishConfig.linkDirectory changes`
/// (`multipleImporters.ts:1766`).
#[test]
fn symlink_local_package_from_publish_config_directory() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project("project-1", "project-1", ManifestDeps::default());
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({
        "directory": "dist",
        "linkDirectory": true,
    });
    write_manifest_value(&project_1, &project_1_manifest);
    let publish_dir = project_1.join("dist");
    fs::create_dir_all(&publish_dir).expect("create publish directory");
    fs::write(
        publish_dir.join("package.json"),
        json!({ "name": "project-1-dist", "version": "1.0.0" }).to_string(),
    )
    .expect("write publish-directory manifest");

    let assert_publish_dir_is_linked = || {
        let linked = read_manifest(&project_2.join("node_modules/project-1"));
        assert_eq!(linked["name"], "project-1-dist");
    };

    fixture.run(["install"]);
    assert_publish_dir_is_linked();
    assert_eq!(
        fixture.wanted().importers["packages/project-1"].publish_directory.as_deref(),
        Some("dist"),
    );
    assert_eq!(fixture.wanted().importers["packages/project-1"].link_directory, None);

    fs::remove_dir_all(fixture.workspace.join("node_modules")).expect("remove root node_modules");
    fs::remove_dir_all(project_2.join("node_modules")).expect("remove project-2 node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
    assert_publish_dir_is_linked();

    project_1_manifest["publishConfig"]["linkDirectory"] = json!(false);
    write_manifest_value(&project_1, &project_1_manifest);

    let output = fixture.command_at(&fixture.workspace, ["install", "--frozen-lockfile"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "frozen install accepted linkDirectory drift\nstderr:\n{stderr}",
    );
    assert!(stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"), "got:\n{stderr}");

    fixture.run(["install"]);
    let linked = read_manifest(&project_2.join("node_modules/project-1"));
    assert_eq!(linked["name"], "project-1");
    assert_eq!(fixture.wanted().importers["packages/project-1"].link_directory, Some(false));
}

/// pnpm/pnpm#8338: dependents get the bins of a project linked through its
/// `publishConfig.directory`, and Node resolves the project's own dependencies
/// from the publish directory's real path. pnpm/pnpm#16226: pnpm writes nothing
/// into the publish directory and removes the `node_modules` link that 12.7.0
/// put there.
#[test]
fn transitive_dependencies_and_bins_with_publish_config_directory() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({
        "directory": "dist",
        "linkDirectory": true,
    });
    project_1_manifest["bin"] = json!({
        "project-1-bin": "./cli.js",
    });
    write_manifest_value(&project_1, &project_1_manifest);

    let publish_dir = project_1.join("dist");
    fs::create_dir_all(&publish_dir).expect("create publish directory");
    fs::write(publish_dir.join("cli.js"), "#!/usr/bin/env node\nconsole.log('hello');")
        .expect("write bin executable");
    fs::create_dir_all(project_1.join("node_modules")).expect("create project-1 node_modules");
    pnpm_fs::symlink_dir(&project_1.join("node_modules"), &publish_dir.join("node_modules"))
        .expect("plant the stale publish-directory link");

    let assert_linked = |stage: &str| {
        assert_publish_dir_resolves_dependency(&project_2, &publish_dir, &project_1, stage);
        assert!(
            project_2.join("node_modules/.bin/project-1-bin").exists(),
            "{stage}: project-1-bin should be linked into project-2/node_modules/.bin",
        );
    };

    fixture.run(["install"]);
    assert_linked("fresh install");

    fs::remove_dir_all(project_2.join("node_modules")).expect("remove project-2 node_modules");
    fs::remove_dir_all(project_1.join("node_modules")).expect("remove project-1 node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
    assert_linked("frozen install");
}

/// `project_2/node_modules/project-1` resolves to `publish_dir`, whose
/// ancestor `project_1/node_modules` holds `is-positive`, and `publish_dir`
/// has no `node_modules` of its own.
fn assert_publish_dir_resolves_dependency(
    project_2: &Path,
    publish_dir: &Path,
    project_1: &Path,
    stage: &str,
) {
    assert_eq!(
        fs::canonicalize(project_2.join("node_modules/project-1")).expect("resolve project-1 link"),
        fs::canonicalize(publish_dir).expect("resolve publish directory"),
        "{stage}: project-1 should be linked to its publish directory",
    );
    assert!(
        project_1.join("node_modules/is-positive").exists(),
        "{stage}: is-positive should exist under project-1/node_modules",
    );
    let publish_modules_dir = publish_dir.join("node_modules");
    assert!(
        fs::symlink_metadata(&publish_modules_dir).is_err(),
        "{stage}: pnpm should not create {publish_modules_dir:?}",
    );
}

/// pnpm/pnpm#8338: a project whose manifest is `package.yaml` still exposes its
/// bins through a manifest-less publish directory.
#[test]
fn bins_with_publish_config_directory_of_package_yaml_project() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project("project-1", "project-1", ManifestDeps::default());
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({ "directory": "dist" });
    project_1_manifest["bin"] = json!({ "project-1-bin": "./cli.js" });
    // JSON is valid YAML.
    fs::write(project_1.join("package.yaml"), project_1_manifest.to_string())
        .expect("write package.yaml");
    fs::remove_file(project_1.join("package.json")).expect("remove package.json");
    fs::create_dir_all(project_1.join("dist")).expect("create publish directory");
    fs::write(project_1.join("dist/cli.js"), "#!/usr/bin/env node\n").expect("write bin");

    fixture.run(["install"]);

    assert!(
        project_2.join("node_modules/.bin/project-1-bin").exists(),
        "project-1-bin should be linked into project-2/node_modules/.bin",
    );
}

/// pnpm/pnpm#8338: transitive dependencies and bins with nested publish directory and `./` prefix.
#[test]
fn transitive_dependencies_and_bins_with_nested_publish_config_directory() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({
        "directory": "./dist/nested",
        "linkDirectory": true,
    });
    project_1_manifest["bin"] = json!({
        "project-1-nested-bin": "./cli.js",
    });
    write_manifest_value(&project_1, &project_1_manifest);

    let publish_dir = project_1.join("dist/nested");
    fs::create_dir_all(&publish_dir).expect("create publish directory");
    fs::write(publish_dir.join("cli.js"), "#!/usr/bin/env node\nconsole.log('nested');")
        .expect("write bin executable");

    let assert_linked = |stage: &str| {
        assert_publish_dir_resolves_dependency(&project_2, &publish_dir, &project_1, stage);
        assert!(
            project_2.join("node_modules/.bin/project-1-nested-bin").exists(),
            "{stage}: project-1-nested-bin should be linked into project-2/node_modules/.bin",
        );
    };

    fixture.run(["install"]);
    assert_linked("fresh install");

    fs::remove_dir_all(project_2.join("node_modules")).expect("remove project-2 node_modules");
    fs::remove_dir_all(project_1.join("node_modules")).expect("remove project-1 node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
    assert_linked("frozen install");
}

/// pnpm/pnpm#16226: a real `node_modules` directory inside the publish
/// directory belongs to the build output, so pnpm leaves it in place.
#[test]
fn publish_config_directory_keeps_its_own_node_modules() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({
        "directory": "dist",
        "linkDirectory": true,
    });
    write_manifest_value(&project_1, &project_1_manifest);
    let bundled = project_1.join("dist/node_modules/bundled/index.js");
    fs::create_dir_all(bundled.parent().expect("bundled parent")).expect("create bundled dir");
    fs::write(&bundled, "").expect("write bundled file");

    fixture.run(["install"]);

    assert!(bundled.exists(), "pnpm should keep {bundled:?}");
}

/// pnpm/pnpm#16226: a publish directory that a lifecycle script builds does
/// not exist yet when pnpm links the dependents' bins.
#[test]
fn install_before_publish_config_directory_is_built() {
    let fixture = WorkspaceFixture::new();
    let project_1 = fixture.project("project-1", "project-1", ManifestDeps::default());
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut project_1_manifest = read_manifest(&project_1);
    project_1_manifest["publishConfig"] = json!({
        "directory": "dist",
        "linkDirectory": true,
    });
    project_1_manifest["bin"] = json!({ "project-1-bin": "./cli.js" });
    write_manifest_value(&project_1, &project_1_manifest);

    fixture.run(["install"]);

    let publish_dir = project_1.join("dist");
    assert!(
        fs::symlink_metadata(&publish_dir).is_err(),
        "pnpm should not create the publish directory {publish_dir:?}",
    );
    assert!(
        fs::symlink_metadata(project_2.join("node_modules/project-1")).is_ok(),
        "project-1 should be linked into project-2/node_modules",
    );
}

#[test]
fn publish_config_directory_dependency_builds_in_correct_order() {
    let fixture = WorkspaceFixture::new();
    let dependency = fixture.project("project-1", "project-1", ManifestDeps::default());
    let dependent = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { dev: &[("project-1", "workspace:*")], ..Default::default() },
    );
    let mut dep_manifest = read_manifest(&dependency);
    dep_manifest["publishConfig"] = json!({
        "directory": "dist",
        "linkDirectory": true,
    });
    dep_manifest["scripts"] = json!({
        "prepare": append_line_script("project-1-prepare", ORDER_LOG),
    });
    write_manifest_value(&dependency, &dep_manifest);

    let mut dependent_manifest = read_manifest(&dependent);
    dependent_manifest["scripts"] = json!({
        "prepare": append_line_script("project-2-prepare", ORDER_LOG),
    });
    write_manifest_value(&dependent, &dependent_manifest);

    let order_path = fixture.workspace.join("order.txt");
    let mut expected = ["project-1-prepare", "project-2-prepare"].join("\n");
    expected.push('\n');

    fixture.run(["install"]);
    assert_eq!(fs::read_to_string(&order_path).expect("read fresh lifecycle order"), expected);

    fs::remove_file(&order_path).expect("reset lifecycle order");
    for modules_dir in [
        fixture.workspace.join("node_modules"),
        dependency.join("node_modules"),
        dependent.join("node_modules"),
    ] {
        if modules_dir.exists() {
            fs::remove_dir_all(modules_dir).expect("remove node_modules");
        }
    }
    fixture.run(["install", "--frozen-lockfile"]);
    assert_eq!(fs::read_to_string(order_path).expect("read frozen lifecycle order"), expected);
}

/// TS: `recursive install with shared-workspace-lockfile builds
/// workspace projects in correct order` (`pnpm/test/monorepo/index.ts:734`).
#[test]
fn recursive_install_builds_workspace_projects_in_correct_order() {
    let fixture = WorkspaceFixture::new();
    let dependency = fixture.project("project-999", "project-999", ManifestDeps::default());
    let scriptless_intermediate = fixture.project(
        "project-500",
        "project-500",
        ManifestDeps { dev: &[("project-999", "workspace:*")], ..Default::default() },
    );
    let dependent = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { dev: &[("project-500", "workspace:*")], ..Default::default() },
    );
    for (project, name) in [(&dependency, "project-999"), (&dependent, "project-1")] {
        let mut manifest = read_manifest(project);
        manifest["scripts"] = json!({
            "install": append_line_script(&format!("{name}-install"), ORDER_LOG),
            "postinstall": append_line_script(&format!("{name}-postinstall"), ORDER_LOG),
            "prepare": append_line_script(&format!("{name}-prepare"), ORDER_LOG),
        });
        write_manifest_value(project, &manifest);
    }
    let order_path = fixture.workspace.join("order.txt");
    let mut expected = [
        "project-999-install",
        "project-999-postinstall",
        "project-999-prepare",
        "project-1-install",
        "project-1-postinstall",
        "project-1-prepare",
    ]
    .join("\n");
    expected.push('\n');

    fixture.run(["install"]);
    assert_eq!(fs::read_to_string(&order_path).expect("read fresh lifecycle order"), expected);

    fs::remove_file(&order_path).expect("reset lifecycle order");
    for modules_dir in [
        fixture.workspace.join("node_modules"),
        dependency.join("node_modules"),
        scriptless_intermediate.join("node_modules"),
        dependent.join("node_modules"),
    ] {
        if modules_dir.exists() {
            fs::remove_dir_all(modules_dir).expect("remove node_modules");
        }
    }
    fixture.run(["install", "--frozen-lockfile"]);
    assert_eq!(fs::read_to_string(order_path).expect("read frozen lifecycle order"), expected);
}

/// TS: `link the bin file of a workspace project that is created by a
/// lifecycle script` (`multipleImporters.ts:1900`).
#[test]
fn link_bin_of_workspace_project_created_by_lifecycle_script() {
    let fixture = WorkspaceFixture::new();
    let consumer = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("project-2", "link:../project-2")], ..Default::default() },
    );
    let provider = fixture.project("project-2", "project-2", ManifestDeps::default());
    let mut consumer_manifest = read_manifest(&consumer);
    consumer_manifest["scripts"] = json!({ "prepare": "bin" });
    write_manifest_value(&consumer, &consumer_manifest);
    let mut provider_manifest = read_manifest(&provider);
    provider_manifest["bin"] = json!({ "bin": "bin.js" });
    provider_manifest["scripts"] = json!({
        "prepare": r#"node -e "require('fs').renameSync('__bin.js', 'bin.js')""#,
    });
    write_manifest_value(&provider, &provider_manifest);
    fs::write(
        provider.join("__bin.js"),
        "#!/usr/bin/env node\nrequire('fs').writeFileSync('created-by-prepare', '')\n",
    )
    .expect("write deferred bin");

    fixture.run(["install"]);
    assert!(consumer.join("created-by-prepare").exists());

    fs::remove_file(consumer.join("created-by-prepare")).expect("remove lifecycle marker");
    fs::rename(provider.join("bin.js"), provider.join("__bin.js")).expect("reset deferred bin");
    for modules_dir in [
        fixture.workspace.join("node_modules"),
        consumer.join("node_modules"),
        provider.join("node_modules"),
    ] {
        if modules_dir.exists() {
            fs::remove_dir_all(modules_dir).expect("remove node_modules");
        }
    }
    fixture.run(["install", "--frozen-lockfile"]);
    assert!(consumer.join("created-by-prepare").exists());
}

/// TS: `dependencies of workspace projects are built during headless
/// installation` (`pnpm/test/monorepo/index.ts:1281`), the upstream
/// fixture turns off `sharedWorkspaceLockfile`, so every project gets
/// its own lockfile and the headless install still runs the
/// dependency's build scripts.
#[test]
fn workspace_project_dependencies_built_during_headless_install_with_dedicated_lockfiles() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(
        "sharedWorkspaceLockfile: false\nallowBuilds:\n  '@pnpm.e2e/pre-and-postinstall-scripts-example': true\n",
    );
    fixture.write_root_manifest("root", ManifestDeps::default());
    let project = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[("@pnpm.e2e/pre-and-postinstall-scripts-example", "1.0.0")],
            ..Default::default()
        },
    );

    fixture.run(["install", "--lockfile-only"]);
    assert!(
        project.join("pnpm-lock.yaml").exists(),
        "each project must get its own dedicated lockfile",
    );
    assert!(
        fixture.workspace.join("pnpm-lock.yaml").exists(),
        "the workspace root project must get its own dedicated lockfile",
    );

    fixture.run(["install", "--frozen-lockfile"]);

    for artifact in ["generated-by-preinstall.js", "generated-by-postinstall.js"] {
        let path = project
            .join("node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example")
            .join(artifact);
        assert!(
            path.exists(),
            "the dependency's lifecycle scripts must run during the headless install: {artifact}",
        );
    }
}

/// TS: `built dependencies are restored from a populated store when the
/// workspace has separate lockfiles` (`pnpm/test/monorepo/index.ts`).
/// The package extension gives the built dependency a dependency of its
/// own, so its side-effects cache key includes the dependency graph hash.
/// A frozen reinstall into wiped `node_modules` restores the build
/// output, and `--ignore-scripts` still leaves it out.
#[test]
fn built_dependencies_restored_from_populated_store_with_dedicated_lockfiles() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(
        "sharedWorkspaceLockfile: false\n\
         allowBuilds:\n  '@pnpm.e2e/pre-and-postinstall-scripts-example': true\n\
         packageExtensions:\n  '@pnpm.e2e/pre-and-postinstall-scripts-example@1.0.0':\n    dependencies:\n      is-positive: 1.0.0\n",
    );
    fixture.write_root_manifest("root", ManifestDeps::default());
    let project = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[("@pnpm.e2e/pre-and-postinstall-scripts-example", "1.0.0")],
            ..Default::default()
        },
    );
    let artifact = project.join(
        "node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js",
    );
    let wipe_modules = || {
        fs::remove_dir_all(fixture.workspace.join("node_modules"))
            .expect("remove root node_modules");
        fs::remove_dir_all(project.join("node_modules")).expect("remove project-1 node_modules");
    };

    fixture.run(["install"]);
    assert!(artifact.exists(), "the first install must build the dependency");

    wipe_modules();
    fixture.run(["install", "--frozen-lockfile"]);
    assert!(artifact.exists(), "a frozen reinstall must restore the build output");

    wipe_modules();
    fixture.run(["install", "--frozen-lockfile", "--ignore-scripts"]);
    assert!(!artifact.exists(), "--ignore-scripts must not restore the build output");
}

/// TS: `custom virtual store directory in a workspace with not shared
/// lockfile` (`pnpm/test/monorepo/index.ts:1467`). The custom
/// `virtualStoreDir` anchors per project, `.modules.yaml` records it,
/// and a frozen reinstall from a wiped state preserves it.
#[test]
fn custom_virtual_store_directory_with_dedicated_lockfiles() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(
        "virtualStoreDir: virtual-store\nsharedWorkspaceLockfile: false\n",
    );
    let project = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );

    let expected = project.join("virtual-store");
    let assert_recorded_virtual_store = |phase: &str| {
        let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
            &project.join("node_modules"),
        )
        .expect("read project .modules.yaml")
        .expect("project .modules.yaml exists");
        assert_eq!(
            dunce::canonicalize(&modules.virtual_store_dir)
                .unwrap_or_else(|_| modules.virtual_store_dir.clone().into()),
            dunce::canonicalize(&expected).expect("canonicalize the custom virtual store"),
            "[{phase}] the project's .modules.yaml must record the per-project virtualStoreDir",
        );
    };

    fixture.run(["install"]);
    assert_recorded_virtual_store("fresh");

    fs::remove_dir_all(&expected).expect("remove the virtual store");
    fs::remove_dir_all(project.join("node_modules")).expect("remove the project's node_modules");
    fixture.run(["install", "--frozen-lockfile"]);
    assert_recorded_virtual_store("frozen");
}

#[test]
fn secondary_dependency_resolves_to_local_project_direct_dep_version_pnpm_7191() {
    let fixture = WorkspaceFixture::new();
    let _project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(DEP, "100.0.0"), (PARENT, "100.0.0")], ..Default::default() },
    );
    let _project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(DEP, "100.1.0")], ..Default::default() },
    );

    fixture.run(["install"]);

    let wanted = fixture.wanted();
    let p1 = wanted.importers.get("packages/project-1").expect("project-1 in lockfile");
    let p2 = wanted.importers.get("packages/project-2").expect("project-2 in lockfile");
    let dep_pkg_name = DEP.parse::<pnpm_lockfile::PkgName>().expect("parse package name");

    assert_eq!(
        p1.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.0.0",
    );
    assert_eq!(
        p2.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.1.0",
    );

    let parent_snapshots = snapshot_entries(&wanted, PARENT);
    assert_eq!(parent_snapshots.len(), 1);
    let subdependency = parent_snapshots[0].1.dependencies
        .as_ref()
        .and_then(|dependencies| dependencies.get(&dep_pkg_name))
        .expect("parent snapshot records the subdependency")
        .to_string();
    assert_eq!(
        subdependency, "100.0.0",
        "transitive dependency of pkg-with-1-dep under project-1 must reuse 100.0.0, NOT 100.1.0 from project-2",
    );
}

#[test]
fn adding_an_unrelated_dependency_does_not_reresolve_existing_dependency_to_sibling_version() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("autoDedupe: false\n");
    let dep_pkg_name = DEP.parse::<pnpm_lockfile::PkgName>().expect("parse package name");

    let project_1 = fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(DEP, "100.0.0")], ..Default::default() },
    );
    fixture.run(["--filter", "project-1", "install"]);

    let wanted = fixture.wanted();
    let p1 = wanted.importers.get("packages/project-1").expect("project-1 in lockfile");
    assert_eq!(
        p1.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.0.0",
    );

    fs::write(
        project_1.join("package.json"),
        serde_json::to_string_pretty(&json!({
            "name": "project-1",
            "dependencies": { DEP: "^100.0.0" }
        }))
        .unwrap(),
    )
    .unwrap();

    let _project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(DEP, "100.1.0")], ..Default::default() },
    );
    fixture.run(["--filter", "project-2", "install"]);

    let wanted = fixture.wanted();
    let p1 = wanted.importers.get("packages/project-1").expect("project-1 in lockfile");
    let p2 = wanted.importers.get("packages/project-2").expect("project-2 in lockfile");
    assert_eq!(
        p1.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.0.0",
    );
    assert_eq!(
        p2.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.1.0",
    );

    fixture.run(["--filter", "project-1", "add", "is-positive@1.0.0"]);

    let wanted = fixture.wanted();
    let p1 = wanted.importers.get("packages/project-1").expect("project-1 in lockfile");
    let p2 = wanted.importers.get("packages/project-2").expect("project-2 in lockfile");
    assert_eq!(
        p1.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.0.0",
    );
    assert_eq!(
        p2.dependencies
            .as_ref()
            .unwrap()
            .get(&dep_pkg_name)
            .unwrap()
            .version
            .to_string(),
        "100.1.0",
    );
}

/// TS: `frozenLockfile fails when a workspace package linked by a plain
/// range is bumped to a version outside the range`
/// (`multipleImporters.ts`). The link was written while the project's
/// version satisfied the range, and a prerelease no longer does.
#[test]
fn frozen_install_rejects_a_plain_range_link_the_linked_version_no_longer_satisfies() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("linkWorkspacePackages: true\n");
    fixture.project(
        "consumer",
        "consumer",
        ManifestDeps { prod: &[("linked", "^7.9.5")], ..Default::default() },
    );
    let linked_project = fixture.project("linked", "linked", ManifestDeps::default());
    set_version(&linked_project, "7.10.0");
    fixture.run(["install", "--lockfile-only"]);
    assert_eq!(
        importer_version(&fixture.wanted(), "packages/consumer", "linked"),
        "link:../linked",
    );

    set_version(&linked_project, "7.11.0-beta.1");
    let output = fixture.command_at(&fixture.workspace, ["install", "--frozen-lockfile"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
        "a frozen install must reject the outdated link:\n{stderr}",
    );
}

/// A project that publishes from a `publishConfig.directory` it has not built
/// yet is linked at that absent directory. The frozen install still judges
/// the project's version, rather than taking the absent directory for a
/// sparse checkout.
#[test]
fn frozen_install_rejects_an_unbuilt_publish_directory_link_outside_the_range() {
    for spec in ["^7.9.5", "workspace:^7.9.5"] {
        let fixture = WorkspaceFixture::new();
        fixture.append_workspace_yaml("linkWorkspacePackages: true\n");
        fixture.project(
            "consumer",
            "consumer",
            ManifestDeps { prod: &[("linked", spec)], ..Default::default() },
        );
        let linked_project = fixture.project("linked", "linked", ManifestDeps::default());
        let mut linked_manifest = read_manifest(&linked_project);
        linked_manifest["version"] = json!("7.10.0");
        linked_manifest["publishConfig"] = json!({ "directory": "dist", "linkDirectory": true });
        write_manifest_value(&linked_project, &linked_manifest);
        fixture.run(["install", "--lockfile-only"]);
        assert_eq!(
            importer_version(&fixture.wanted(), "packages/consumer", "linked"),
            "link:../linked/dist",
        );
        fixture.run(["install", "--frozen-lockfile"]);

        set_version(&linked_project, "7.11.0-beta.1");
        let output = fixture.command_at(&fixture.workspace, ["install", "--frozen-lockfile"]);

        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
            "a frozen install must reject the outdated {spec:?} link:\n{stderr}",
        );
    }
}
