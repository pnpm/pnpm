use super::{
    AddMockedRegistry,
    CommandExtra,
    CommandTempCwd,
    ManifestDeps,
    WorkspaceFixture,
    fs,
    generate_lockfile,
    is_symlink_or_junction,
    pacquet_in,
    repin_snapshot_dependency,
    write_workspace_yaml,
};
use assert_cmd::assert::OutputAssertExt;

/// A publicly hoisted *workspace* package's bin must land in
/// `<root>/node_modules/.bin/`. Neither of the other two bin passes
/// can produce it (`SymlinkDirectDependencies` runs before hoisting,
/// and the post-build top-level pass resolves bins out of
/// virtual-store slots, which a workspace project doesn't have) so
/// the link phase shims the hoist plan's public workspace aliases
/// directly.
#[test]
fn publicly_hoisted_workspace_package_bin_lands_in_root_bin_dir() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(
        &workspace,
        "packages:\n  - 'packages/*'\npublicHoistPattern:\n  - '@local/*'\n",
    );

    let pkg_dir = workspace.join("packages/foo");
    fs::create_dir_all(&pkg_dir).expect("mkdir packages/foo");
    fs::write(
        pkg_dir.join("package.json"),
        serde_json::json!({
            "name": "@local/foo",
            "version": "1.0.0",
            "private": true,
            "bin": { "local-foo": "./cli.js" },
            "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/foo/package.json");
    fs::write(pkg_dir.join("cli.js"), "#!/usr/bin/env node\nconsole.log('local-foo')\n")
        .expect("write packages/foo/cli.js");

    generate_lockfile(pacquet_in(&workspace));
    pacquet
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let alias_link = workspace.join("node_modules/@local/foo");
    assert!(
        is_symlink_or_junction(&alias_link).unwrap(),
        "the workspace package must be publicly hoisted to {alias_link:?}",
    );
    let shim = workspace.join("node_modules/.bin/local-foo");
    assert!(shim.exists(), "the hoisted workspace package's bin must be shimmed at {shim:?}");

    drop((root, mock_instance));
}

/// Workspace install lands per-importer `node_modules` layouts; hoist
/// must walk every importer's direct deps, not just the root, so
/// transitives unique to a workspace project still reach the shared
/// `<vs>/node_modules` private hoist.
///
/// Pacquet-original, covers the multi-importer hoist case directly,
/// without relying on a single-project mutate-modules API pacquet
/// doesn't have.
#[test]
pub(super) fn workspace_hoist_walks_every_importer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // Root package.json, no deps; the dependency lives only in the
    // workspace package, so the transitive can only reach the hoist
    // pass via the per-importer walk.
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");

    // pnpm-workspace.yaml: enumerate `packages/*` (also keeps the
    // existing `storeDir`/`cacheDir` from `add_mocked_registry`).
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\n");

    let pkg_dir = workspace.join("packages/foo");
    fs::create_dir_all(&pkg_dir).expect("mkdir packages/foo");
    fs::write(
        pkg_dir.join("package.json"),
        serde_json::json!({
            "name": "@local/foo",
            "version": "1.0.0",
            "private": true,
            "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/foo/package.json");

    generate_lockfile(pacquet_in(&workspace));
    pacquet
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(
        is_symlink_or_junction(&pkg_dir.join("node_modules/@pnpm.e2e/hello-world-js-bin-parent"))
            .unwrap(),
        "workspace package should have its direct dep linked under its own node_modules",
    );

    let private_hoist =
        workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/hello-world-js-bin");
    assert!(
        is_symlink_or_junction(&private_hoist).unwrap(),
        "transitive of workspace package must be privately hoisted at {private_hoist:?}",
    );

    drop((root, mock_instance));
}

/// `hoistWorkspacePackages` (default on): every named workspace
/// project is linked by name into the private hoisted modules dir,
/// pointing at the project directory itself, so anything resolving
/// from the hoisted tree can `require` workspace packages by name.
/// With `hoistWorkspacePackages: false` the name-links are absent
/// while ordinary transitive hoisting is untouched. Covers the TS
/// tail of `hoist.ts:813` too: deleting the root `node_modules` and
/// replaying `--frozen-lockfile` reproduces the same layout.
#[test]
pub(super) fn hoist_workspace_packages_links_projects_by_name() {
    for enabled in [true, false] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "name": "root", "private": true }).to_string(),
        )
        .expect("write root package.json");

        let toggle =
            if enabled { String::new() } else { "hoistWorkspacePackages: false\n".to_string() };
        write_workspace_yaml(&workspace, &format!("packages:\n  - 'packages/*'\n{toggle}"));

        let pkg_dir = workspace.join("packages/foo");
        fs::create_dir_all(&pkg_dir).expect("mkdir packages/foo");
        fs::write(
            pkg_dir.join("package.json"),
            serde_json::json!({
                "name": "@local/foo",
                "version": "1.0.0",
                "private": true,
                "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
            })
            .to_string(),
        )
        .expect("write packages/foo/package.json");

        generate_lockfile(pacquet_in(&workspace));
        pacquet
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();

        let assert_hoist_layout = || {
            let name_link = workspace.join("node_modules/.pnpm/node_modules/@local/foo");
            if enabled {
                assert!(
                    is_symlink_or_junction(&name_link).unwrap(),
                    "workspace project must be linked by name at {name_link:?}",
                );
                assert_eq!(
                    fs::canonicalize(&name_link).unwrap(),
                    fs::canonicalize(&pkg_dir).unwrap(),
                    "the name-link must point at the project directory",
                );
            } else {
                assert!(
                    !name_link.exists(),
                    "hoistWorkspacePackages: false must not create {name_link:?}",
                );
            }
            // Ordinary transitive hoisting is independent of the knob.
            let private_hoist =
                workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/hello-world-js-bin");
            assert!(
                is_symlink_or_junction(&private_hoist).unwrap(),
                "transitive hoisting must be unaffected (enabled={enabled})",
            );
        };
        assert_hoist_layout();

        fs::remove_dir_all(workspace.join("node_modules")).expect("remove root node_modules");
        pacquet_in(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        assert_hoist_layout();

        drop((root, mock_instance));
    }
}

/// `hoistWorkspacePackages` (default on) under the isolated linker: a
/// filtered *first* install still links every workspace project by
/// name into the private hoisted modules dir, not only the selected
/// ones. The hoist plan is built from the package map, which holds
/// every importer, so filtering the install must not shrink it.
#[test]
fn isolated_linker_hoists_unselected_projects_on_a_filtered_first_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\n");

    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&app_dir).expect("mkdir packages/app");
    fs::write(
        app_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "lib": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write packages/app/package.json");

    let lib_dir = workspace.join("packages/lib");
    fs::create_dir_all(&lib_dir).expect("mkdir packages/lib");
    fs::write(
        lib_dir.join("package.json"),
        serde_json::json!({ "name": "lib", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/lib/package.json");

    let other_dir = workspace.join("packages/other");
    fs::create_dir_all(&other_dir).expect("mkdir packages/other");
    fs::write(
        other_dir.join("package.json"),
        serde_json::json!({ "name": "other", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/other/package.json");

    pacquet_in(&workspace)
        .with_args(["--filter", "app", "install"])
        .assert()
        .success();

    for (name, dir) in [("app", &app_dir), ("lib", &lib_dir), ("other", &other_dir)] {
        let name_link = workspace.join("node_modules/.pnpm/node_modules").join(name);
        assert!(
            is_symlink_or_junction(&name_link).unwrap(),
            "workspace project {name} must be hoisted at {name_link:?}",
        );
        assert_eq!(
            fs::canonicalize(&name_link).unwrap(),
            fs::canonicalize(dir).unwrap(),
            "the name-link for {name} must point at the project directory",
        );
    }

    drop((root, mock_instance));
}

/// TS: `hoist packages which is in the dependencies tree of the
/// selected projects` (`hoist.ts:587`): with `hoistPattern: '*'` and a
/// lockfile that pins a different `@pnpm.e2e/foo` per project, a subset
/// install of the root plus project-2 must hoist project-2's version,
/// not the unselected project-1's, which sorts first among importers.
#[test]
fn workspace_hoist_packages_in_selected_projects_tree() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("hoistPattern:\n  - '*'\n");
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("@pnpm.e2e/foo", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("@pnpm.e2e/foo", "2.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    fixture.run(["--filter", "root", "--filter", "project-2", "install"]);

    let hoisted = fixture.workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/foo");
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(hoisted.join("package.json")).expect("read the hoisted manifest"),
    )
    .expect("parse the hoisted manifest");
    assert_eq!(manifest["version"], "2.0.0", "the selected project's version must win the hoist");
}

/// TS: `only hoist packages which is in the dependencies tree of the
/// selected projects with sub dependencies` (`hoist.ts:682`): the
/// hoisted transitives must come from the selected project's tree too.
/// The upstream test hand-writes a lockfile whose two parent versions
/// pin different subdependency versions; the port gets the same shape
/// by locking a third `dep-of-pkg-with-1-dep` version through a direct
/// dependency and repinning the unselected parent's edge to it.
#[test]
fn workspace_hoist_only_in_selected_projects_with_subdeps() {
    const PARENT: &str = "@pnpm.e2e/pkg-with-1-dep";
    const DEP: &str = "@pnpm.e2e/dep-of-pkg-with-1-dep";
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("hoistPattern:\n  - '*'\n");
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(PARENT, "100.0.0"), (DEP, "101.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(PARENT, "100.1.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    repin_snapshot_dependency(
        &fixture.workspace.join("pnpm-lock.yaml"),
        &format!("{PARENT}@100.0.0"),
        DEP,
        "101.0.0",
    );

    fixture.run(["--filter", "root", "--filter", "project-2", "install"]);

    for (name, version) in [(PARENT, "100.1.0"), (DEP, "100.1.0")] {
        let hoisted = fixture.workspace.join("node_modules/.pnpm/node_modules").join(name);
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(hoisted.join("package.json")).expect("read the hoisted manifest"),
        )
        .expect("parse the hoisted manifest");
        assert_eq!(
            manifest["version"], version,
            "{name} must be hoisted from the selected project's tree",
        );
    }
}

/// TS: `hoist-pattern: hoist all dependencies to the virtual store
/// node_modules` (`hoist.ts:341`), the frozen-reinstall tail: deleting
/// every importer's `node_modules` and replaying `--frozen-lockfile`
/// reproduces the exact hoist layout. The fresh-install half is
/// [`workspace_hoist_walks_every_importer`].
#[test]
fn workspace_hoist_all_to_virtual_store_node_modules() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace_yaml(&workspace, "packages:\n  - package\n");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write root package.json");
    fs::create_dir_all(workspace.join("package")).expect("create member dir");
    fs::write(
        workspace.join("package/package.json"),
        serde_json::json!({
            "name": "package",
            "dependencies": { "@pnpm.e2e/foobar": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write member package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let assert_layout = || {
        assert!(workspace.join("node_modules/@pnpm.e2e/pkg-with-1-dep").exists());
        for name in ["dep-of-pkg-with-1-dep", "foobar", "foo", "bar"] {
            assert!(
                workspace
                    .join("node_modules/.pnpm/node_modules/@pnpm.e2e")
                    .join(name)
                    .exists(),
                "expected {name} in the private hoist dir",
            );
        }
        for name in ["foobar", "foo", "bar"] {
            assert!(
                !workspace
                    .join("node_modules/@pnpm.e2e")
                    .join(name)
                    .exists(),
                "{name} must not appear in root node_modules",
            );
        }
        assert!(workspace.join("package/node_modules/@pnpm.e2e/foobar").exists());
        for name in ["foo", "bar"] {
            assert!(
                !workspace
                    .join("package/node_modules/@pnpm.e2e")
                    .join(name)
                    .exists(),
                "{name} must not appear in the member's node_modules",
            );
        }
    };
    assert_layout();

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove root node_modules");
    fs::remove_dir_all(workspace.join("package/node_modules")).expect("remove member node_modules");
    pacquet_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_layout();

    drop((root, mock_instance));
}

/// TS: `hoist when updating in one of the workspace projects`
/// (`hoist.ts:423`): editing one member's manifest and re-installing
/// rehoists that member's subtree without disturbing the rest.
#[test]
fn workspace_hoist_when_updating_one_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_workspace_yaml(&workspace, "packages:\n  - package\n");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write root package.json");
    fs::create_dir_all(workspace.join("package")).expect("create member dir");
    let member_manifest = |deps: serde_json::Value| {
        serde_json::json!({ "name": "package", "dependencies": deps }).to_string()
    };
    fs::write(
        workspace.join("package/package.json"),
        member_manifest(serde_json::json!({ "@pnpm.e2e/foobar": "100.0.0" })),
    )
    .expect("write member package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/foo").exists());

    fs::write(
        workspace.join("package/package.json"),
        member_manifest(serde_json::json!({ "@pnpm.e2e/foobarqar": "1.0.1" })),
    )
    .expect("update member package.json");
    pacquet_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/qar").exists());
    assert!(
        fs::symlink_metadata(workspace.join("node_modules/.pnpm/node_modules/@pnpm.e2e/foobar"))
            .is_err(),
        "the dropped dep's hoist link must be removed",
    );
    assert!(workspace.join("package/node_modules/@pnpm.e2e/foobarqar").exists());

    drop((root, mock_instance));
}

/// A workspace package that is *publicly* hoisted lands in the root
/// `node_modules`, but it is recorded in the hoist result's
/// `hoisted_workspace_aliases` rather than
/// `publicly_hoisted_aliases_with_bins`. The post-build top-level bin
/// link only sees the latter, so a bin declared by such a package
/// reaches the root `.bin` solely through the link phase's re-walk of
/// `node_modules`.
#[test]
fn publicly_hoisted_workspace_package_bins_reach_the_root_bin_dir() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\npublicHoistPattern:\n  - '*'\n");

    // The root deliberately does not depend on this project, so its bin
    // can only arrive via hoisting.
    let pkg_dir = workspace.join("packages/foo");
    fs::create_dir_all(&pkg_dir).expect("mkdir packages/foo");
    fs::write(
        pkg_dir.join("package.json"),
        serde_json::json!({
            "name": "local-foo",
            "version": "1.0.0",
            "private": true,
            "bin": { "local-foo-cli": "index.js" },
            "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/foo/package.json");
    fs::write(pkg_dir.join("index.js"), "#!/usr/bin/env node\n").expect("write index.js");

    let shim = workspace.join("node_modules/.bin/local-foo-cli");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert!(shim.exists(), "fresh: the publicly hoisted workspace bin must be shimmed at {shim:?}");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pacquet_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        shim.exists(),
        "frozen: the publicly hoisted workspace bin must be shimmed at {shim:?}",
    );

    drop((root, mock_instance));
}

/// A direct dependency's bin must win over a publicly hoisted
/// *workspace* package declaring the same bin name. The post-build
/// top-level link resolves precedence by [`BinOrigin`] tier, but it
/// never sees workspace-hoisted aliases, so the link phase's re-walk is
/// the only thing that shims them, and that scan treats every
/// candidate as direct. This pins which one ends up in the root `.bin`.
#[test]
fn direct_dep_bin_wins_over_a_publicly_hoisted_workspace_package() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // The direct dependency ships a `hello-world-js-bin` bin.
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\npublicHoistPattern:\n  - '*'\n");

    // A workspace package claiming the same bin name.
    let pkg_dir = workspace.join("packages/collide");
    fs::create_dir_all(&pkg_dir).expect("mkdir packages/collide");
    fs::write(
        pkg_dir.join("package.json"),
        serde_json::json!({
            "name": "collide",
            "version": "1.0.0",
            "private": true,
            "bin": { "hello-world-js-bin": "index.js" },
            "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/collide/package.json");
    fs::write(pkg_dir.join("index.js"), "#!/usr/bin/env node\n").expect("write index.js");

    let assert_direct_wins = |stage: &str| {
        let shim = fs::read_to_string(workspace.join("node_modules/.bin/hello-world-js-bin"))
            .expect("read shim");
        assert!(
            !shim.contains("packages/collide") && !shim.contains(r"packages\\collide"),
            "{stage}: the direct dependency must win over the hoisted workspace package:\n{shim}",
        );
    };

    pacquet
        .with_arg("install")
        .assert()
        .success();
    // Guard the guard: the hoisted workspace package must actually be
    // present, or the collision below is not being exercised at all.
    assert!(
        workspace.join("node_modules/collide").exists(),
        "the workspace package must be publicly hoisted for this to test anything",
    );
    assert_direct_wins("fresh");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pacquet_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/collide").exists(), "hoisted after frozen replay too");
    assert_direct_wins("frozen");

    drop((root, mock_instance));
}

#[test]
fn a_workspace_project_added_by_a_later_install_is_hoisted() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(
        &workspace,
        "packages:\n  - 'packages/*'\npublicHoistPattern:\n  - '*eslint*'\n",
    );

    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&app_dir).expect("mkdir packages/app");
    fs::write(
        app_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "private": true,
            "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/app/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let plugin_link = workspace.join("node_modules/eslint-plugin-local");
    assert!(
        fs::symlink_metadata(&plugin_link).is_err(),
        "nothing should be hoisted at {plugin_link:?} before the project exists",
    );

    let plugin_dir = workspace.join("packages/eslint-plugin-local");
    fs::create_dir_all(&plugin_dir).expect("mkdir packages/eslint-plugin-local");
    fs::write(
        plugin_dir.join("package.json"),
        serde_json::json!({ "name": "eslint-plugin-local", "version": "1.0.0", "private": true })
            .to_string(),
    )
    .expect("write packages/eslint-plugin-local/package.json");

    pacquet_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(
        is_symlink_or_junction(&plugin_link).unwrap(),
        "the added workspace project must be publicly hoisted to {plugin_link:?}",
    );

    drop((root, mock_instance));
}

#[test]
fn workspace_projects_are_hoisted_without_any_registry_dependency() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(
        &workspace,
        "packages:\n  - 'packages/*'\npublicHoistPattern:\n  - '*eslint*'\n",
    );

    for (dir, name) in [("packages/app", "app"), ("packages/plugin", "eslint-plugin-local")] {
        let project_dir = workspace.join(dir);
        fs::create_dir_all(&project_dir).expect("mkdir project");
        fs::write(
            project_dir.join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "private": true }).to_string(),
        )
        .expect("write project package.json");
    }

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let plugin_link = workspace.join("node_modules/eslint-plugin-local");
    assert!(
        is_symlink_or_junction(&plugin_link).unwrap(),
        "the workspace project must be publicly hoisted to {plugin_link:?}",
    );
    let app_link = workspace.join("node_modules/.pnpm/node_modules/app");
    assert!(
        is_symlink_or_junction(&app_link).unwrap(),
        "the workspace project must be privately hoisted to {app_link:?}",
    );

    fs::write(
        workspace.join("packages/app/package.json"),
        serde_json::json!({ "name": "renamed-app", "version": "1.0.0", "private": true })
            .to_string(),
    )
    .expect("rename app package");
    fs::remove_dir_all(workspace.join("packages/plugin")).expect("remove plugin package");
    pacquet_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(
        fs::symlink_metadata(&plugin_link).unwrap_err().kind(),
        std::io::ErrorKind::NotFound,
        "a removed workspace project's public hoist must be pruned",
    );
    assert_eq!(
        fs::symlink_metadata(&app_link).unwrap_err().kind(),
        std::io::ErrorKind::NotFound,
        "a renamed workspace project's old private hoist must be pruned",
    );
    assert!(
        is_symlink_or_junction(&workspace.join("node_modules/.pnpm/node_modules/renamed-app"),)
            .unwrap(),
        "the renamed workspace project must be hoisted under its current name",
    );

    drop((root, mock_instance));
}

#[test]
fn workspace_hoist_rejects_a_name_that_escapes_node_modules() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\n");
    let project_dir = workspace.join("packages/project");
    fs::create_dir_all(&project_dir).expect("mkdir project");
    fs::write(
        project_dir.join("package.json"),
        serde_json::json!({ "name": "../outside/project", "version": "1.0.0" }).to_string(),
    )
    .expect("write project package.json");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run install");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("ERR_PNPM_INVALID_DEPENDENCY_NAME"));
    assert!(!workspace.join("node_modules/.pnpm/outside").exists());

    drop((root, mock_instance));
}

/// `hoistWorkspacePackages` under `nodeLinker: hoisted`: every package
/// already lives in the root `node_modules`, so each named workspace
/// project is linked there too, with its bins shimmed into the root
/// `.bin`. A project whose name a package of the hoisted tree holds
/// keeps the package. The frozen replay after deleting the root
/// `node_modules` reproduces the same layout.
#[test]
fn hoisted_node_linker_links_workspace_projects_into_root() {
    for enabled in [true, false] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "name": "root", "private": true }).to_string(),
        )
        .expect("write root package.json");
        let toggle = if enabled { "" } else { "hoistWorkspacePackages: false\n" };
        write_workspace_yaml(
            &workspace,
            &format!("packages:\n  - 'packages/*'\nnodeLinker: hoisted\n{toggle}"),
        );

        let foo_dir = workspace.join("packages/foo");
        fs::create_dir_all(&foo_dir).expect("mkdir packages/foo");
        fs::write(
            foo_dir.join("package.json"),
            serde_json::json!({
                "name": "@local/foo",
                "version": "1.0.0",
                "private": true,
                "bin": { "local-foo": "./cli.js", "hello-world-js-bin": "./cli.js" },
                "dependencies": { "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0" },
            })
            .to_string(),
        )
        .expect("write packages/foo/package.json");
        fs::write(foo_dir.join("cli.js"), "#!/usr/bin/env node\nconsole.log('local-foo')\n")
            .expect("write packages/foo/cli.js");
        let shadowed_dir = workspace.join("packages/shadowed");
        fs::create_dir_all(&shadowed_dir).expect("mkdir packages/shadowed");
        fs::write(
            shadowed_dir.join("package.json"),
            serde_json::json!({
                "name": "@pnpm.e2e/hello-world-js-bin",
                "version": "9.9.9",
                "private": true,
            })
            .to_string(),
        )
        .expect("write packages/shadowed/package.json");

        generate_lockfile(pacquet_in(&workspace));
        pacquet
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();

        let assert_layout = || {
            let foo_link = workspace.join("node_modules/@local/foo");
            let shim = workspace.join("node_modules/.bin/local-foo");
            if enabled {
                assert!(
                    is_symlink_or_junction(&foo_link).unwrap(),
                    "the workspace project must be linked at {foo_link:?}",
                );
                assert_eq!(
                    fs::canonicalize(&foo_link).unwrap(),
                    fs::canonicalize(&foo_dir).unwrap(),
                );
                assert!(shim.exists(), "the project's bin must be shimmed at {shim:?}");
            } else {
                assert!(
                    !foo_link.exists(),
                    "hoistWorkspacePackages: false must not create {foo_link:?}",
                );
                assert!(!shim.exists(), "hoistWorkspacePackages: false must not create {shim:?}");
            }
            let dependency_shim = workspace.join("node_modules/.bin/hello-world-js-bin");
            let shim_runs_foo = shim_runs_from(&dependency_shim, &foo_dir);
            assert!(!shim_runs_foo, "the hoisted package's bin must keep {dependency_shim:?}");
            let dependency = workspace.join("node_modules/@pnpm.e2e/hello-world-js-bin");
            assert!(
                !is_symlink_or_junction(&dependency).unwrap(),
                "the hoisted package must keep {dependency:?}",
            );
            let manifest: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(dependency.join("package.json")).unwrap())
                    .unwrap();
            assert_eq!(manifest["version"], "1.0.0");
        };
        assert_layout();

        fs::remove_dir_all(workspace.join("node_modules")).expect("remove root node_modules");
        pacquet_in(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        assert_layout();

        drop((root, mock_instance));
    }
}

/// Under `nodeLinker: hoisted`, a project's link must be gone before a
/// package that takes over its name is written in its place. Writing
/// through the link would replace the project's own `node_modules`.
#[test]
fn hoisted_node_linker_workspace_link_yields_to_a_new_dependency() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\nnodeLinker: hoisted\n");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&app_dir).expect("mkdir packages/app");
    let write_app_manifest = |dependencies: serde_json::Value| {
        fs::write(
            app_dir.join("package.json"),
            serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "private": true,
                "dependencies": dependencies,
            })
            .to_string(),
        )
        .expect("write packages/app/package.json");
    };
    write_app_manifest(serde_json::json!({}));
    let project_dir = workspace.join("packages/project");
    fs::create_dir_all(&project_dir).expect("mkdir packages/project");
    fs::write(
        project_dir.join("package.json"),
        serde_json::json!({ "name": "@pnpm.e2e/hello-world-js-bin", "version": "9.9.9" })
            .to_string(),
    )
    .expect("write packages/project/package.json");

    pacquet_in(&workspace)
        .with_args(["install"])
        .assert()
        .success();
    let root_entry = workspace.join("node_modules/@pnpm.e2e/hello-world-js-bin");
    assert_eq!(fs::canonicalize(&root_entry).unwrap(), fs::canonicalize(&project_dir).unwrap());

    let marker = project_dir.join("node_modules/marker/package.json");
    fs::create_dir_all(marker.parent().unwrap()).expect("mkdir marker");
    fs::write(&marker, "{}").expect("write marker");
    write_app_manifest(serde_json::json!({ "@pnpm.e2e/hello-world-js-bin": "1.0.0" }));
    pacquet_in(&workspace)
        .with_args(["install"])
        .assert()
        .success();

    assert!(!is_symlink_or_junction(&root_entry).unwrap(), "the package must replace the link");
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root_entry.join("package.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["version"], "1.0.0");
    assert!(marker.exists(), "the project's own node_modules must survive at {marker:?}");

    drop((root, mock_instance));
}

/// Under `nodeLinker: hoisted`, installing only a non-root project still
/// links it and the bins no hoisted package provides into the root.
#[test]
fn hoisted_node_linker_links_a_filtered_project_into_root() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\nnodeLinker: hoisted\n");
    let app_dir = workspace.join("packages/app");
    fs::create_dir_all(&app_dir).expect("mkdir packages/app");
    fs::write(
        app_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "bin": { "app-cli": "./cli.js", "hello-world-js-bin": "./cli.js" },
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/app/package.json");
    fs::write(app_dir.join("cli.js"), "#!/usr/bin/env node\n").expect("write packages/app/cli.js");

    pacquet_in(&workspace)
        .with_args(["--filter", "app", "install"])
        .assert()
        .success();

    let app_link = workspace.join("node_modules/app");
    assert_eq!(fs::canonicalize(&app_link).unwrap(), fs::canonicalize(&app_dir).unwrap());
    assert!(workspace.join("node_modules/.bin/app-cli").exists());
    let dependency_shim = workspace.join("node_modules/.bin/hello-world-js-bin");
    assert!(
        !shim_runs_from(&dependency_shim, &app_dir),
        "the package must keep {dependency_shim:?}",
    );

    drop((root, mock_instance));
}

/// Under `nodeLinker: hoisted`, a filtered install keeps the root links
/// and bins of the projects it did not select, with or without an
/// earlier install.
#[test]
fn hoisted_node_linker_keeps_unselected_projects_linked_into_root() {
    for install_first in [true, false] {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "name": "root", "private": true }).to_string(),
        )
        .expect("write root package.json");
        write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\nnodeLinker: hoisted\n");
        let app_dir = workspace.join("packages/app");
        fs::create_dir_all(&app_dir).expect("mkdir packages/app");
        fs::write(
            app_dir.join("package.json"),
            serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
            })
            .to_string(),
        )
        .expect("write packages/app/package.json");
        let lib_dir = workspace.join("packages/lib");
        fs::create_dir_all(&lib_dir).expect("mkdir packages/lib");
        fs::write(
            lib_dir.join("package.json"),
            serde_json::json!({
                "name": "lib",
                "version": "1.0.0",
                "bin": { "lib-cli": "./cli.js" },
            })
            .to_string(),
        )
        .expect("write packages/lib/package.json");
        fs::write(lib_dir.join("cli.js"), "#!/usr/bin/env node\n")
            .expect("write packages/lib/cli.js");

        if install_first {
            pacquet_in(&workspace)
                .with_args(["install"])
                .assert()
                .success();
        }
        pacquet_in(&workspace)
            .with_args(["--filter", "app", "add", "@foo/no-deps@1.0.0"])
            .assert()
            .success();

        let lib_link = workspace.join("node_modules/lib");
        assert!(lib_link.exists(), "{lib_link:?} is missing (install_first: {install_first})");
        assert_eq!(fs::canonicalize(&lib_link).unwrap(), fs::canonicalize(&lib_dir).unwrap());
        assert!(
            workspace.join("node_modules/.bin/lib-cli").exists(),
            "the lib-cli bin is missing (install_first: {install_first})",
        );

        drop((root, mock_instance));
    }
}

/// Under `nodeLinker: hoisted`, a root `link:` dependency takes its name
/// after the workspace pass, so a project of that name is not linked or
/// recorded there, and its bins stay out of the root `.bin`.
#[test]
fn hoisted_node_linker_leaves_a_name_to_a_root_link_dependency() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "dependencies": { "foo": "link:packages/bar" },
        })
        .to_string(),
    )
    .expect("write root package.json");
    write_workspace_yaml(&workspace, "packages:\n  - 'packages/*'\nnodeLinker: hoisted\n");
    let foo_dir = workspace.join("packages/foo");
    let bar_dir = workspace.join("packages/bar");
    for dir in [&foo_dir, &bar_dir] {
        fs::create_dir_all(dir).expect("mkdir project");
    }
    fs::write(
        foo_dir.join("package.json"),
        serde_json::json!({ "name": "foo", "version": "1.0.0", "bin": { "foo-cli": "./cli.js" } })
            .to_string(),
    )
    .expect("write packages/foo/package.json");
    fs::write(foo_dir.join("cli.js"), "#!/usr/bin/env node\n").expect("write packages/foo/cli.js");
    fs::write(
        bar_dir.join("package.json"),
        serde_json::json!({ "name": "bar", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/bar/package.json");

    pacquet_in(&workspace)
        .with_args(["install"])
        .assert()
        .success();

    let foo_link = workspace.join("node_modules/foo");
    assert_eq!(fs::canonicalize(&foo_link).unwrap(), fs::canonicalize(&bar_dir).unwrap());
    assert!(!workspace.join("node_modules/.bin/foo-cli").exists());
    let modules_yaml = fs::read_to_string(workspace.join("node_modules/.modules.yaml")).unwrap();
    assert!(!modules_yaml.contains("packages/foo"), "{modules_yaml}");

    drop((root, mock_instance));
}

/// Whether the command shim at `shim` runs a file of the package at
/// `package_dir`, whether the shim is a symlink or a generated script.
fn shim_runs_from(shim: &std::path::Path, package_dir: &std::path::Path) -> bool {
    if fs::read_link(shim).is_ok() {
        return fs::canonicalize(shim)
            .unwrap()
            .starts_with(fs::canonicalize(package_dir).unwrap());
    }
    let dir_name = package_dir
        .file_name()
        .unwrap()
        .to_string_lossy();
    fs::read_to_string(shim)
        .unwrap()
        .contains(&format!("packages/{dir_name}"))
}
