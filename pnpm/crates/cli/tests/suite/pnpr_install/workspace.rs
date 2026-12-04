use super::{
    AddMockedRegistry,
    CommandExtra,
    CommandTempCwd,
    Lockfile,
    MISSING_PEERS_PARENT,
    WORKSPACE_DEP,
    WORKSPACE_HELLO,
    WORKSPACE_PARENT,
    assert_filtered_workspace_pnpr,
    assert_standard_workspace_pnpr_from,
    configure_pnpr_auth,
    configure_workspace,
    fs,
    is_preserved_key,
    mock_filtered_repair_response,
    pacquet_at,
    pnpr_done_frame,
    read_workspace_lockfile,
    replace_workspace_dependency,
    seed_filtered_repair_workspace,
    selected_only_pnpr_lockfile,
    selected_only_pnpr_lockfile_for,
    start_pnpr,
    workspace_has_link,
    workspace_importer,
    workspace_importer_version,
    workspace_slot,
    workspace_snapshot_entries,
    write_workspace_project,
};
use crate::_utils::{
    append_workspace_yaml_key,
    bravo_dep_mature_up_to_1_0_1_minimum_release_age,
    set_minimum_release_age,
};
use assert_cmd::assert::OutputAssertExt;
use std::fmt::Write as _;

/// The workspace the server reconstructs from a resolve request has no
/// catalog sections of its own, so an unsent catalog leaves every
/// `catalog:` specifier unresolvable
/// ([pnpm/pnpm#13232](https://github.com/pnpm/pnpm/issues/13232)).
#[test]
fn workspace_install_via_pnpr_resolves_catalog_references() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    writeln!(yaml, "catalog:\n  '{WORKSPACE_HELLO}': 1.0.0").expect("append the catalog");
    fs::write(&path, yaml).expect("write pnpm-workspace.yaml");
    write_workspace_project(&workspace, "app", "app", (WORKSPACE_HELLO, "catalog:"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let wanted = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&wanted, "packages/app", WORKSPACE_HELLO), "1.0.0");
    assert!(workspace_has_link(&workspace, "app", WORKSPACE_HELLO));

    drop((root, mock_instance));
}

/// The importer ids the server request carries, and the ones the
/// filtered-lockfile merge keys on, are relative to the lockfile, which
/// `lockfileDir` can pin outside the workspace. Deriving them from the
/// workspace root instead leaves the two sides naming different projects.
#[test]
fn workspace_install_via_pnpr_names_importers_relative_to_a_pinned_lockfile_dir() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    crate::_utils::append_workspace_yaml_key(&workspace, "lockfileDir", "..");
    write_workspace_project(&workspace, "app", "app", (WORKSPACE_HELLO, "1.0.0"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let wanted = read_workspace_lockfile(root.path());
    assert_eq!(
        wanted.importers
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from(["workspace/packages/app".to_string()]),
    );
    assert!(workspace_has_link(&workspace, "app", WORKSPACE_HELLO));

    drop(mock_instance);
}

#[test]
fn workspace_install_via_pnpr_links_publish_directory() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    let app = workspace.join("packages/app");
    let lib = workspace.join("packages/lib");
    fs::create_dir_all(&app).expect("create app");
    fs::create_dir_all(lib.join("dist")).expect("create publish directory");
    fs::write(
        app.join("package.json"),
        r#"{"name":"app","version":"1.0.0","dependencies":{"lib":"workspace:*"}}"#,
    )
    .expect("write app manifest");
    fs::write(
        lib.join("package.json"),
        r#"{"name":"lib","version":"1.0.0","publishConfig":{"directory":"dist"}}"#,
    )
    .expect("write lib manifest");
    fs::write(lib.join("dist/package.json"), r#"{"name":"lib","version":"1.0.0"}"#)
        .expect("write published manifest");
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let lockfile = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&lockfile, "packages/app", "lib"), "link:../lib/dist");
    assert_eq!(
        workspace_importer(&lockfile, "packages/lib").publish_directory.as_deref(),
        Some("dist"),
    );
    assert_eq!(
        fs::canonicalize(app.join("node_modules/lib")).expect("resolve linked lib"),
        fs::canonicalize(lib.join("dist")).expect("resolve publish directory"),
    );
    drop((root, mock_instance));
}

#[test]
fn standard_workspace_install_via_pnpr_from_root_resolves_every_real_importer() {
    assert_standard_workspace_pnpr_from(None);
}

#[test]
fn standard_workspace_install_via_pnpr_from_member_resolves_every_real_importer() {
    assert_standard_workspace_pnpr_from(Some("packages/app"));
}

#[test]
fn workspace_pnpr_install_uses_current_resolver_settings_and_frozen_replays_them_from_member() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "app", "app", (WORKSPACE_HELLO, "1.0.0"));
    write_workspace_project(&workspace, "lib", "lib", (WORKSPACE_PARENT, "100.0.0"));
    let resolver_settings = |lockfile: &Lockfile| {
        let settings = lockfile.settings.as_ref().expect("lockfile settings");
        (settings.auto_install_peers, settings.dedupe_peers, settings.exclude_links_from_lockfile)
    };
    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_env("PNPM_CONFIG_AUTO_INSTALL_PEERS", "true")
        .with_env("PNPM_CONFIG_DEDUPE_PEERS", "false")
        .with_env("PNPM_CONFIG_EXCLUDE_LINKS_FROM_LOCKFILE", "true")
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let stale = read_workspace_lockfile(&workspace);
    assert_eq!(resolver_settings(&stale), (true, None, true));
    replace_workspace_dependency(&workspace, "app", (MISSING_PEERS_PARENT, "1.0.0"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_env("PNPM_CONFIG_AUTO_INSTALL_PEERS", "false")
        .with_env("PNPM_CONFIG_DEDUPE_PEERS", "true")
        .with_env("PNPM_CONFIG_EXCLUDE_LINKS_FROM_LOCKFILE", "false")
        .with_args([
            "install",
            "--no-prefer-frozen-lockfile",
            "--lockfile-only",
            "--pnpr-server",
            &pnpr_url,
        ])
        .assert()
        .success();
    let updated = read_workspace_lockfile(&workspace);
    assert_eq!(resolver_settings(&updated), (false, Some(true), false));
    for peer in ["@pnpm.e2e/peer-a", "@pnpm.e2e/peer-b", "@pnpm.e2e/peer-c"] {
        let snapshots = workspace_snapshot_entries(&updated, peer);
        assert!(snapshots.is_empty(), "autoInstallPeers=false must omit {peer}, got {snapshots:?}");
    }
    assert_eq!(workspace_importer_version(&updated, "packages/app", MISSING_PEERS_PARENT), "1.0.0");
    let before_frozen = fs::read(workspace.join("pnpm-lock.yaml")).expect("read updated lockfile");

    pacquet_at(&workspace.join("packages/app"))
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_env("PNPM_CONFIG_AUTO_INSTALL_PEERS", "false")
        .with_env("PNPM_CONFIG_DEDUPE_PEERS", "true")
        .with_env("PNPM_CONFIG_EXCLUDE_LINKS_FROM_LOCKFILE", "false")
        .with_args(["install", "--frozen-lockfile", "--lockfile-only", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    assert_eq!(
        fs::read(workspace.join("pnpm-lock.yaml")).expect("read frozen lockfile"),
        before_frozen,
    );
    assert!(!workspace.join("node_modules").exists());
    assert!(!workspace.join("packages/app/node_modules").exists());
    assert!(!workspace.join("packages/lib/node_modules").exists());

    drop((root, mock_instance));
}

#[test]
fn filtered_workspace_install_via_pnpr_materializes_the_root_and_selected_closure() {
    assert_filtered_workspace_pnpr(false);
}

#[test]
fn filtered_workspace_pnpr_lockfile_only_merges_the_root_and_selected_importers() {
    assert_filtered_workspace_pnpr(true);
}

#[test]
fn filtered_pnpr_install_refuses_lost_missing_project_override() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "selected", "selected", (WORKSPACE_HELLO, "0.0.0"));
    write_workspace_project(&workspace, "unselected", "consumer", (WORKSPACE_PARENT, "^100"));
    let config = workspace.join("pnpm-workspace.yaml");
    let base = fs::read_to_string(&config).unwrap();
    fs::write(&config, format!("{base}\noverrides:\n  '{WORKSPACE_PARENT}': 100.0.0\n")).unwrap();
    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let path = workspace.join("pnpm-lock.yaml");
    let mut fresh = selected_only_pnpr_lockfile(read_workspace_lockfile(&workspace));
    fresh.overrides = None;
    let mut broken: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    broken["time"] = serde_json::json!("invalid");
    let before = serde_saphyr::to_string(&broken).unwrap();
    fs::write(&path, &before).unwrap();
    fs::remove_dir_all(workspace.join("packages/unselected")).unwrap();
    fs::write(config, base).unwrap();
    let mut server = mockito::Server::new();
    let (handshake, resolve) = mock_filtered_repair_response(&mut server, &fresh, &[]);
    let output = pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args([
            "--filter",
            "selected",
            "install",
            "--lockfile-only",
            "--fix-lockfile",
            "--pnpr-server",
            &server.url(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_MISSING_PROJECT_OVERRIDE"), "{stderr}");
    assert_eq!(fs::read_to_string(path).unwrap(), before);
    handshake.assert();
    resolve.assert();
    drop((root, mock_instance));
}

#[test]
fn filtered_pnpr_repair_preserves_unselected_metadata() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    seed_filtered_repair_workspace(&workspace, mock_instance.url());
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut previous = read_workspace_lockfile(&workspace);
    let previous_unselected = workspace_importer(&previous, "packages/unselected").clone();
    let mut preserved_package_count = 0;
    for (key, metadata) in previous.packages.as_mut().expect("packages") {
        if is_preserved_key(&key.to_string()) {
            metadata.has_bin = Some(true);
            preserved_package_count += 1;
        }
    }
    assert!(preserved_package_count > 0);
    let mut preserved_snapshot_count = 0;
    for (key, snapshot) in previous.snapshots.as_mut().expect("snapshots") {
        if is_preserved_key(&key.to_string()) {
            snapshot.optional = true;
            snapshot.transitive_peer_dependencies = Some(vec!["preserved-peer".to_string()]);
            preserved_snapshot_count += 1;
        }
    }
    assert!(preserved_snapshot_count > 0);
    let fresh = selected_only_pnpr_lockfile(previous.clone());
    previous
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save previous lockfile");
    let mut broken = crate::_utils::parse_lockfile_value(
        &fs::read_to_string(&lockfile_path).expect("read lockfile"),
    );
    broken["time"] = serde_json::json!("invalid");
    fs::write(
        &lockfile_path,
        serde_json::to_string_pretty(&broken).expect("serialize broken lockfile"),
    )
    .expect("write broken lockfile");
    let mut server = mockito::Server::new();
    let (handshake_mock, resolve_mock) = mock_filtered_repair_response(&mut server, &fresh, &[]);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args([
            "--filter",
            "selected",
            "install",
            "--fix-lockfile",
            "--lockfile-only",
            "--pnpr-server",
            &server.url(),
        ])
        .assert()
        .success();

    let repaired = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer(&repaired, "packages/unselected"), &previous_unselected);
    let preserved_packages = repaired.packages
        .as_ref()
        .expect("repaired packages")
        .iter()
        .filter(|(key, _)| is_preserved_key(&key.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(preserved_packages.len(), preserved_package_count);
    assert!(
        preserved_packages
            .iter()
            .all(|(_, metadata)| metadata.has_bin.unwrap_or(false)),
    );
    let preserved_snapshots = repaired.snapshots
        .as_ref()
        .expect("repaired snapshots")
        .iter()
        .filter(|(key, _)| is_preserved_key(&key.to_string()))
        .collect::<Vec<_>>();
    assert_eq!(preserved_snapshots.len(), preserved_snapshot_count);
    assert!(
        preserved_snapshots
            .iter()
            .all(|(_, snapshot)| {
                snapshot.optional
                    && snapshot.transitive_peer_dependencies
                        .as_ref()
                        .filter(|peers| peers.len() == 1)
                        .is_some_and(|peers| peers[0] == "preserved-peer")
            }),
    );
    handshake_mock.assert();
    resolve_mock.assert();

    drop((root, mock_instance));
}

#[test]
fn filtered_pnpr_repair_verifies_the_merged_lockfile_before_writing() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    seed_filtered_repair_workspace(&workspace, mock_instance.url());
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let previous = read_workspace_lockfile(&workspace);
    let fresh = selected_only_pnpr_lockfile(previous.clone());
    let mut broken: serde_json::Value =
        serde_saphyr::from_str(&serde_saphyr::to_string(&previous).expect("serialize lockfile"))
            .expect("parse lockfile value");
    broken["time"] = serde_json::json!("invalid");
    broken["importers"]["packages/unselected"]["dependencies"]["../../../escape"] =
        serde_json::json!({ "specifier": "link:local", "version": "link:local" });
    let before = serde_saphyr::to_string(&broken).expect("serialize lockfile");
    fs::write(&lockfile_path, &before).expect("write broken lockfile");
    let mut server = mockito::Server::new();
    let (handshake_mock, resolve_mock) = mock_filtered_repair_response(&mut server, &fresh, &[]);

    let output = pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args([
            "--filter",
            "selected",
            "install",
            "--fix-lockfile",
            "--lockfile-only",
            "--trust-lockfile",
            "--pnpr-server",
            &server.url(),
        ])
        .output()
        .expect("run filtered repair");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("ERR_PNPM_INVALID_DEPENDENCY_NAME"),
        "merged repair must reject the traversal alias; got:\n{stderr}",
    );
    assert_eq!(fs::read_to_string(&lockfile_path).expect("read lockfile after failure"), before);
    handshake_mock.assert();
    resolve_mock.assert();

    drop((root, mock_instance));
}

#[test]
fn filtered_pnpr_repair_verifies_server_allowed_release_age_picks() {
    const BRAVO_DEP: &str = "@pnpm.e2e/bravo-dep";
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "selected", "selected", (BRAVO_DEP, "^1.0.0"));
    write_workspace_project(&workspace, "unselected", "unselected", (WORKSPACE_PARENT, "100.0.0"));
    let minimum_release_age = bravo_dep_mature_up_to_1_0_1_minimum_release_age();
    set_minimum_release_age(&workspace, minimum_release_age);
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", false);
    append_workspace_yaml_key(&workspace, "trustLockfile", false);
    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let previous = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&previous, "packages/selected", BRAVO_DEP), "1.0.1");
    let original_workspace_yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace config");
    fs::remove_file(&lockfile_path).expect("remove lockfile to resolve the latest fallback");

    // Build a realistic immature fallback from the registry while preserving the
    // original mature lockfile as the repair input.
    replace_workspace_dependency(&workspace, "selected", (BRAVO_DEP, "1.1.0"));
    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let fresh = selected_only_pnpr_lockfile_for(read_workspace_lockfile(&workspace), BRAVO_DEP);
    replace_workspace_dependency(&workspace, "selected", (BRAVO_DEP, "^1.0.0"));
    fs::write(workspace.join("pnpm-workspace.yaml"), original_workspace_yaml)
        .expect("restore workspace config");
    let mut broken: serde_json::Value =
        serde_saphyr::from_str(&serde_saphyr::to_string(&previous).expect("serialize lockfile"))
            .expect("parse lockfile value");
    broken["time"] = serde_json::json!("invalid");
    fs::write(&lockfile_path, serde_saphyr::to_string(&broken).expect("serialize lockfile"))
        .expect("write broken lockfile");

    let mut server = mockito::Server::new();
    let allowed_picks = vec![format!("{BRAVO_DEP}@1.1.0")];
    let (handshake_mock, resolve_mock) =
        mock_filtered_repair_response(&mut server, &fresh, &allowed_picks);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args([
            "--filter",
            "selected",
            "install",
            "--fix-lockfile",
            "--lockfile-only",
            "--pnpr-server",
            &server.url(),
        ])
        .assert()
        .success();

    let workspace_yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace config");
    assert!(
        workspace_yaml.contains("@pnpm.e2e/bravo-dep@1.1.0"),
        "repair did not persist its allowed pick: {workspace_yaml}",
    );
    let repaired = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&repaired, "packages/selected", BRAVO_DEP), "1.1.0");
    handshake_mock.assert();
    resolve_mock.assert();

    drop((root, mock_instance));
}

#[test]
fn filtered_workspace_pnpr_reports_a_missing_selected_importer_without_panicking() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "selected", "selected", (WORKSPACE_HELLO, "1.0.0"));
    write_workspace_project(&workspace, "unselected", "unselected", (WORKSPACE_PARENT, "1.0.0"));

    let mut server = mockito::Server::new();
    let response = serde_json::json!({
        "type": "done",
        "lockfile": {
            "lockfileVersion": "9.0",
            "settings": {
                "autoInstallPeers": true,
                "excludeLinksFromLockfile": false,
                "addMissingPeerTypes": true,
            },
        },
        "stats": { "totalPackages": 0 },
    });
    let resolve_mock = server
        .mock("POST", "/-/pnpr/v0/resolve")
        .with_status(200)
        .with_header("content-type", "application/x-ndjson")
        .with_body_from_request(move |request| pnpr_done_frame(request, response.clone()))
        .expect(1)
        .create();

    let output = pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--filter", "selected", "install", "--pnpr-server", &server.url()])
        .output()
        .expect("run filtered install against a malformed pnpr response");

    assert!(!output.status.success(), "a malformed pnpr lockfile must fail the install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("fresh lockfile is missing importer packages/selected"),
        "stderr must identify the missing selected importer; got:\n{stderr}",
    );
    assert!(
        !stderr.contains("panicked at"),
        "the malformed response must not panic; got:\n{stderr}",
    );
    resolve_mock.assert();
    drop((root, mock_instance));
}

#[test]
fn filtered_workspace_pnpr_resolves_workspace_protocol_from_project_identity() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "app", "app", ("lib", "workspace:*"));
    write_workspace_project(&workspace, "lib", "lib", (WORKSPACE_HELLO, "1.0.0"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--filter", "app", "install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let wanted = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&wanted, "packages/app", "lib"), "link:../lib");
    assert!(workspace_has_link(&workspace, "app", "lib"));
    assert!(!workspace_has_link(&workspace, "lib", WORKSPACE_HELLO));
    assert!(!workspace_slot(&workspace, WORKSPACE_HELLO, "1.0.0").exists());

    drop((root, mock_instance));
}

/// `autoDedupe` resolves `^100.0.0` to the latest version first and drops it
/// in a later round, after the server has already streamed it. The install
/// links only the deduplicated version, and the lockfile equals a local one.
#[test]
fn workspace_install_via_pnpr_deduplicates_like_a_local_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "pinned", "pinned", (WORKSPACE_DEP, "100.0.0"));
    write_workspace_project(&workspace, "open", "open", (WORKSPACE_DEP, "^100.0.0"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let via_pnpr = read_workspace_lockfile(&workspace);
    for project in ["packages/pinned", "packages/open"] {
        assert_eq!(workspace_importer_version(&via_pnpr, project, WORKSPACE_DEP), "100.0.0");
    }
    let linked: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            workspace
                .join("packages/open/node_modules")
                .join(WORKSPACE_DEP)
                .join("package.json"),
        )
        .expect("read the linked manifest"),
    )
    .expect("parse the linked manifest");
    assert_eq!(linked["version"], "100.0.0");

    fs::remove_file(workspace.join("pnpm-lock.yaml")).expect("remove pnpm-lock.yaml");
    pacquet_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert_eq!(read_workspace_lockfile(&workspace), via_pnpr);

    drop((root, mock_instance));
}

/// The shortcut that skips the server for a satisfied lockfile installs
/// frozen, which would leave a new project without dependencies out of the
/// lockfile.
#[test]
fn workspace_install_via_pnpr_records_a_new_project_without_dependencies() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    configure_workspace(&workspace);
    write_workspace_project(&workspace, "app", "app", (WORKSPACE_HELLO, "1.0.0"));
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    let install = || {
        pacquet_at(&workspace)
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(["install", "--pnpr-server", &pnpr_url])
            .assert()
            .success();
    };
    install();

    let empty = workspace.join("packages/empty");
    fs::create_dir_all(&empty).expect("create the empty project");
    fs::write(empty.join("package.json"), r#"{"name":"empty","version":"1.0.0"}"#)
        .expect("write the empty project's package.json");
    install();

    assert!(read_workspace_lockfile(&workspace).importers.contains_key("packages/empty"));
    drop((root, mock_instance));
}
