use super::{
    CATALOG_FOO,
    DEP,
    HELLO,
    ManifestDeps,
    NO_DEPS,
    PARENT,
    WorkspaceFixture,
    has_link,
    has_snapshot,
    importer_version,
    importing_started_count,
    reports_up_to_date,
    set_dependency,
    set_version,
    snapshot_entries,
    write_project_manifest,
};
use pretty_assertions::assert_eq;
use std::fs;

#[test]
fn full_and_filtered_installs_agree_on_reachable_peer_snapshots() {
    for (dedupe_peers, runtimes) in [(true, 1), (false, 2)] {
        let fixture = plugin_with_two_hosts();
        if dedupe_peers {
            fixture.append_workspace_yaml("dedupePeers: true\n");
        }
        let install = ["install", "--offline", "--lockfile-only", "--no-prefer-frozen-lockfile"];
        fixture.run(install);
        let full = fixture.wanted();
        assert_eq!(snapshot_entries(&full, "compiler").len(), 2);
        assert_eq!(snapshot_entries(&full, "runtime").len(), runtimes);
        for host in ["host-a", "host-b"] {
            fixture.run(
                install
                    .into_iter()
                    .chain(["--filter", host]),
            );
            let filtered = fixture.wanted();
            dbg!(&filtered, &full);
            assert_eq!(filtered, full);
            fixture.run(install);
            let restored = fixture.wanted();
            dbg!(&restored, &full);
            assert_eq!(restored, full);
        }
    }
}

fn plugin_with_two_hosts() -> WorkspaceFixture {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("overrides:\n  runtime: file:./runtime\n");
    fixture.write_root_manifest("root", ManifestDeps::default());
    for (name, peer) in [("plugin", "runtime"), ("runtime", "compiler")] {
        write_project_manifest(
            &fixture.workspace.join(name),
            name,
            ManifestDeps { peer: &[(peer, "*")], ..Default::default() },
        );
    }
    for (host, major) in [("host-a", 5), ("host-b", 6)] {
        let compiler = format!("compiler-{major}");
        let dir = fixture.workspace.join(&compiler);
        write_project_manifest(&dir, "compiler", ManifestDeps::default());
        set_version(&dir, &format!("{major}.0.0"));
        let project = fixture.project(
            host,
            host,
            ManifestDeps {
                prod: &[
                    ("plugin", "file:../../plugin"),
                    ("compiler", &format!("file:../../{compiler}")),
                ],
                ..Default::default()
            },
        );
        if host == "host-a" {
            set_dependency(&project, "dependencies", "runtime", "file:../../runtime");
        }
    }

    fixture
}

#[test]
fn full_recursive_install_keeps_the_unfiltered_up_to_date_path() {
    let fixture = WorkspaceFixture::new();
    fixture.project("app", "app", ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() });
    fixture.project(
        "lib",
        "lib",
        ManifestDeps {
            prod: &[(PARENT, "100.0.0")],
            peer: &[(HELLO, "1.0.0")],
            ..Default::default()
        },
    );
    fixture.run(["install"]);
    let lockfile_path = fixture.workspace.join("pnpm-lock.yaml");
    let before = fs::read(&lockfile_path).expect("read lockfile");
    fs::write(&lockfile_path, &before).expect("rewrite lockfile without changing its contents");

    let records = fixture.run(["--recursive", "install"]);

    assert_eq!(fs::read(lockfile_path).expect("read lockfile"), before);
    assert_eq!(importing_started_count(&records), 0, "a full selection must not relink");
    assert!(reports_up_to_date(&records));
}

/// A `--filter`ed install with nothing to do short-circuits like the
/// unfiltered one: the fast path validates the whole workspace, and the
/// full install that preceded it materialized every project.
#[test]
fn filtered_install_takes_the_up_to_date_path_after_a_full_install() {
    let fixture = WorkspaceFixture::new();
    fixture.project(
        "selected",
        "selected",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "unselected",
        "unselected",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    let lockfile_path = fixture.workspace.join("pnpm-lock.yaml");
    let before = fs::read(&lockfile_path).expect("read lockfile");

    let records = fixture.run(["--filter", "selected", "install"]);

    assert!(reports_up_to_date(&records));
    assert_eq!(importing_started_count(&records), 0, "a no-op selection must not relink");
    assert_eq!(fs::read(&lockfile_path).expect("read lockfile"), before);
    assert!(!fixture.state().filtered_install, "the short-circuit narrowed nothing");
}

#[test]
fn filtered_hoisted_prod_install_preserves_unselected_dev_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "selected",
        "selected",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0")],
            dev: &[(NO_DEPS, "1.0.0")],
            ..Default::default()
        },
    );
    fixture.project(
        "unselected",
        "unselected",
        ManifestDeps { dev: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(HELLO)
            .is_dir(),
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(NO_DEPS)
            .is_dir(),
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(PARENT)
            .is_dir(),
    );

    fixture.run(["--filter", "selected", "install", "--prod"]);

    assert!(
        fixture.workspace
            .join("node_modules")
            .join(HELLO)
            .is_dir(),
        "selected prod dependency must remain hoisted",
    );
    assert!(
        !fixture.workspace
            .join("node_modules")
            .join(NO_DEPS)
            .exists(),
        "selected devDependency must be pruned under --prod",
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(PARENT)
            .is_dir(),
        "unselected prior devDependency must remain hoisted",
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(DEP)
            .is_dir(),
        "unselected prior transitive devDependency must remain hoisted",
    );
    let current = fixture.current();
    assert!(
        current.importers["packages/selected"].dev_dependencies.is_none(),
        "current lockfile must strip devDependencies from selected importer",
    );
    assert!(
        current.importers["packages/unselected"].dev_dependencies.is_some(),
        "current lockfile must retain devDependencies on unselected importer",
    );
    assert!(has_snapshot(&current, PARENT, "100.0.0"));
    assert!(!has_snapshot(&current, NO_DEPS, "1.0.0"));
}

#[test]
fn filtered_hoisted_dev_install_preserves_unselected_prod_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "selected",
        "selected",
        ManifestDeps {
            prod: &[(NO_DEPS, "1.0.0")],
            dev: &[(HELLO, "1.0.0")],
            ..Default::default()
        },
    );
    fixture.project(
        "unselected",
        "unselected",
        ManifestDeps { prod: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);

    fixture.run(["--filter", "selected", "install", "--dev"]);

    assert!(
        fixture.workspace
            .join("node_modules")
            .join(HELLO)
            .is_dir(),
        "selected devDependency must remain hoisted",
    );
    assert!(
        !fixture.workspace
            .join("node_modules")
            .join(NO_DEPS)
            .exists(),
        "selected prod dependency must be pruned under --dev",
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(PARENT)
            .is_dir(),
        "unselected prior prod dependency must remain hoisted",
    );
    let current = fixture.current();
    assert!(
        current.importers["packages/selected"].dependencies.is_none(),
        "current lockfile must strip dependencies from selected importer under --dev",
    );
    assert!(
        current.importers["packages/unselected"].dependencies.is_some(),
        "current lockfile must retain dependencies on unselected importer",
    );
}

#[test]
fn filtered_hoisted_no_optional_install_preserves_unselected_optional_dependencies() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "selected",
        "selected",
        ManifestDeps {
            prod: &[(HELLO, "1.0.0")],
            optional: &[(NO_DEPS, "1.0.0")],
            ..Default::default()
        },
    );
    fixture.project(
        "unselected",
        "unselected",
        ManifestDeps { optional: &[(PARENT, "100.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);

    fixture.run(["--filter", "selected", "install", "--no-optional"]);

    assert!(
        !fixture.workspace
            .join("node_modules")
            .join(NO_DEPS)
            .exists(),
        "selected optionalDependency must be pruned under --no-optional",
    );
    assert!(
        fixture.workspace
            .join("node_modules")
            .join(PARENT)
            .is_dir(),
        "unselected prior optionalDependency must remain hoisted",
    );
    let current = fixture.current();
    assert!(
        current.importers["packages/selected"].optional_dependencies.is_none(),
        "current lockfile must strip optionalDependencies from selected importer",
    );
    assert!(
        current.importers["packages/unselected"].optional_dependencies.is_some(),
        "current lockfile must retain optionalDependencies on unselected importer",
    );
    let parent_key: pnpm_lockfile::PackageKey = format!("{PARENT}@100.0.0").parse().unwrap();
    let parent_snapshot = current.snapshots
        .as_ref()
        .and_then(|snapshots| snapshots.get(&parent_key))
        .expect("retained optional snapshot");
    assert!(parent_snapshot.optional, "retained optional snapshot must keep optional: true");
}

#[test]
fn filtered_install_succeeds_under_sparse_checkout_when_unselected_catalog_importer_is_missing_from_disk()
 {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!(
        "catalog:\n  '{CATALOG_FOO}': 1.0.0\n  '{HELLO}': 1.0.0\n",
    ));
    let selected = fixture.project(
        "selected",
        "selected",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    let missing = fixture.project(
        "missing",
        "missing",
        ManifestDeps { prod: &[(CATALOG_FOO, "catalog:")], ..Default::default() },
    );
    let local = missing.join("local");
    fs::create_dir(&local).unwrap();
    fs::write(local.join("package.json"), serde_json::json!({"name": "local", "version": "1.0.0", "peerDependencies": {HELLO: "catalog:"}}).to_string()).unwrap();
    set_dependency(&missing, "dependencies", "local", "file:./local");
    set_dependency(&missing, "dependencies", HELLO, "1.0.0");
    fixture.run(["install", "--lockfile-only"]);

    fs::remove_dir_all(&missing).expect("simulate sparse checkout omitting packages/missing");
    set_dependency(&selected, "dependencies", NO_DEPS, "1.0.0");
    fixture.run(["--filter", "selected", "install"]);

    assert!(has_link(&selected, HELLO), "selected project must be materialized");
    let wanted = fixture.wanted();
    assert_eq!(
        importer_version(&wanted, "packages/missing", CATALOG_FOO),
        "1.0.0",
        "sparse-checkout missing project must remain preserved in wanted lockfile",
    );
    let catalog = &wanted.catalogs.expect("catalog snapshots")["default"];
    for alias in [CATALOG_FOO, HELLO] {
        assert_eq!(catalog[alias].specifier, "1.0.0", "catalog entry for {alias}");
    }
}

#[test]
fn filtered_hoisted_install_drops_projects_missing_from_disk() {
    for frozen in [false, true] {
        let fixture = WorkspaceFixture::new();
        fixture.append_workspace_yaml("nodeLinker: hoisted\n");
        let project_1 = fixture.project(
            "project-1",
            "project-1",
            ManifestDeps { prod: &[(DEP, "100.0.0")], ..Default::default() },
        );
        fixture.project(
            "project-2",
            "project-2",
            ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
        );
        let project_3 = fixture.project(
            "project-3",
            "project-3",
            ManifestDeps {
                prod: &[
                    (DEP, "100.1.0"),
                    (PARENT, "100.0.0"),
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
            serde_json::json!({
                "name": "local-pkg",
                "version": "1.0.0",
                "dependencies": { NO_DEPS: "1.0.0" },
            })
            .to_string(),
        )
        .expect("write local-pkg/package.json");

        fixture.run(["install"]);
        assert!(project_3.join("node_modules").exists());
        assert!(
            fixture.workspace
                .join("node_modules")
                .join(PARENT)
                .is_dir(),
        );
        assert!(fixture.workspace.join("node_modules/local-pkg").is_dir());
        assert!(
            fixture.workspace
                .join("node_modules")
                .join(NO_DEPS)
                .is_dir(),
        );

        fs::remove_dir_all(&project_3).expect("take project-3 off disk");
        if frozen {
            fixture.run([
                "--filter",
                "project-1",
                "--filter",
                "project-2",
                "install",
                "--frozen-lockfile",
            ]);
        } else {
            set_dependency(&project_1, "dependencies", CATALOG_FOO, "1.0.0");
            fixture.run(["--filter", "project-1", "--filter", "project-2", "install"]);
        }

        assert!(
            !project_3.exists(),
            "filtered hoisted install (frozen={frozen}) must not recreate missing project directory",
        );
        for removed in [PARENT, "local-pkg", NO_DEPS] {
            assert!(
                !fixture.workspace
                    .join("node_modules")
                    .join(removed)
                    .exists(),
                "exclusive package {removed} of missing project must be pruned from root node_modules (frozen={frozen})",
            );
        }
        assert!(
            fixture.workspace
                .join("node_modules")
                .join(HELLO)
                .is_dir(),
            "selected project dependency must remain hoisted (frozen={frozen})",
        );
        let current = fixture.current();
        assert!(
            !current.importers.contains_key("packages/project-3"),
            "current lockfile must drop missing importer (frozen={frozen})",
        );
        assert!(!has_snapshot(&current, PARENT, "100.0.0"));
        assert!(!has_snapshot(&current, NO_DEPS, "1.0.0"));
        let wanted = fixture.wanted();
        assert!(
            wanted.importers.contains_key("packages/project-3"),
            "wanted lockfile must preserve missing importer (frozen={frozen})",
        );
        assert!(has_snapshot(&wanted, PARENT, "100.0.0"));
        assert!(has_snapshot(&wanted, NO_DEPS, "1.0.0"));
    }
}

#[test]
fn filtered_repeat_install_re_resolves_when_transitive_injected_dependency_changes() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("injectWorkspacePackages: true\ndedupeInjectedDeps: false\n");
    let pkg_a = fixture.project(
        "pkg-a",
        "pkg-a",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "pkg-b",
        "pkg-b",
        ManifestDeps { prod: &[("pkg-a", "workspace:*")], ..Default::default() },
    );
    fixture.project(
        "pkg-c",
        "pkg-c",
        ManifestDeps { prod: &[("pkg-b", "workspace:*")], ..Default::default() },
    );
    fixture.run(["install"]);
    assert!(!has_snapshot(&fixture.wanted(), NO_DEPS, "1.0.0"));

    set_dependency(&pkg_a, "dependencies", NO_DEPS, "1.0.0");
    let records = fixture.run(["--filter", "pkg-c", "install"]);

    assert!(
        !reports_up_to_date(&records),
        "transitive injected dependency change must invalidate repeat-install fast path",
    );
    assert!(
        has_snapshot(&fixture.wanted(), NO_DEPS, "1.0.0"),
        "re-resolved lockfile must include new transitive dependency of pkg-a",
    );
}

#[test]
fn filtered_repeat_install_fails_when_linked_dependency_version_breaks_range() {
    let fixture = WorkspaceFixture::new();
    let pkg_a = fixture.project(
        "pkg-a",
        "pkg-a",
        ManifestDeps { prod: &[(HELLO, "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "pkg-b",
        "pkg-b",
        ManifestDeps { prod: &[("pkg-a", "workspace:^1.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);

    set_version(&pkg_a, "2.0.0");
    let output = fixture.command_at(&fixture.workspace, ["--filter", "pkg-b", "install"]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !output.status.success(),
        "breaking workspace:^1.0.0 on linked pkg-a must invalidate fast path and fail resolution",
    );
    assert!(
        stderr.contains(
            "No matching version found for pkg-a@workspace:^1.0.0 inside the workspace"
        ),
        "failure must come from the unsatisfied workspace range: {stderr}",
    );
}
