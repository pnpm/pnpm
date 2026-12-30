use super::{
    IS_POSITIVE_PATCH,
    configure_pnpr_auth,
    pnpm_at,
    pnpr_done_frame,
    point_npmrc_registry_at,
    read_workspace_lockfile,
    start_pnpr,
    start_pnpr_for,
    workspace_importer_version,
};
use crate::_utils::{
    CONFLICTED_DEPENDENCY,
    assert_merged_conflicted_lockfile,
    write_conflicted_lockfile_fixture,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::{
        get_all_files,
        is_symlink_or_junction,
    },
};
use std::{
    fs,
    path::Path,
};

#[test]
fn install_via_pnpr_links_node_modules() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        npmrc_path,
        store_dir,
        mock_instance,
        ..
    } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();

    let symlink_path = workspace.join("node_modules/@foo/no-deps");
    assert!(is_symlink_or_junction(&symlink_path).unwrap(), "direct dep should be symlinked");
    let virtual_path = workspace.join("node_modules/.pnpm/@foo+no-deps@1.0.0");
    assert!(virtual_path.exists(), "virtual store should hold the package");
    assert!(workspace.join("pnpm-lock.yaml").exists(), "pnpr should write the lockfile");
    // The client store was populated by the frozen install fetching tarballs
    // directly from the registry after pnpr returned the lockfile.
    assert!(store_dir.join("v11/index.db").exists(), "client store index should exist");

    drop((root, mock_instance));
}

/// A project that only declares `peerDependencies` gets them auto-installed,
/// so the importer the server resolves has to carry them too
/// ([pnpm/pnpm#14833](https://github.com/pnpm/pnpm/issues/14833)).
#[test]
fn install_via_pnpr_auto_installs_the_peers_of_a_peer_only_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "peerDependencies": { "@foo/no-deps": "^1.0.0" } }).to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    assert!(is_symlink_or_junction(&workspace.join("node_modules/@foo/no-deps")).unwrap());
    assert_eq!(
        workspace_importer_version(&read_workspace_lockfile(&workspace), ".", "@foo/no-deps"),
        "1.0.0",
    );

    drop((root, mock_instance));
}

#[test]
fn install_via_pnpr_merges_a_conflicted_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let conflicted = write_conflicted_lockfile_fixture(&workspace);

    let frozen = pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--frozen-lockfile", "--pnpr-server", &pnpr_url])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&frozen.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_LOCKFILE_MERGE_CONFLICT"), "{stderr}");

    let install = pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();
    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&install.get_output().stdout),
    );
    assert!(
        is_symlink_or_junction(&workspace.join("node_modules").join(CONFLICTED_DEPENDENCY))
            .unwrap(),
    );

    fs::write(workspace.join("pnpm-lock.yaml"), &conflicted).expect("rewrite conflicted lockfile");
    let repair = pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--fix-lockfile", "--pnpr-server", &pnpr_url])
        .assert()
        .success();
    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&repair.get_output().stdout),
    );

    drop((root, mock_instance));
}

#[test]
fn patched_dependencies_resolve_via_pnpr() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "is-positive": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/is-positive@1.0.0.patch"), IS_POSITIVE_PATCH)
        .expect("write patch file");
    crate::_utils::append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        "{ 'is-positive@1.0.0': patches/is-positive@1.0.0.patch }",
    );

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let installed = fs::read_to_string(workspace.join("node_modules/is-positive/index.js"))
        .expect("read installed package");
    eprintln!("INSTALLED SOURCE:\n{installed}\n");
    assert!(installed.contains("// patched"));
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    eprintln!("LOCKFILE:\n{lockfile}\n");
    assert!(lockfile.contains(r#""patchedDependencies":"#), "{lockfile}");
    let parsed = read_workspace_lockfile(&workspace);
    assert!(
        parsed.patched_dependencies
            .as_ref()
            .is_some_and(|patches| patches.contains_key("is-positive@1.0.0")),
        "missing patchedDependencies entry: {parsed:?}",
    );

    drop((root, mock_instance));
}

#[test]
fn package_extensions_resolve_via_pnpr() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "is-positive": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    crate::_utils::append_workspace_yaml_key(
        &workspace,
        "packageExtensions",
        "{ 'is-positive@1.0.0': { dependencies: { is-negative: 1.0.0 } } }",
    );

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    eprintln!("LOCKFILE:\n{lockfile}\n");
    assert!(lockfile.contains(r#""packageExtensionsChecksum":"#), "{lockfile}");
    assert!(lockfile.contains(r#""is-negative": "1.0.0""#), "{lockfile}");
    assert!(
        workspace.join("node_modules/.pnpm/is-positive@1.0.0/node_modules/is-negative").exists(),
    );

    drop((root, mock_instance));
}

/// The server applies `addMissingPeerTypes` and records it, so the client's
/// check that the server honoured the setting passes.
#[test]
fn add_missing_peer_types_resolves_via_pnpr() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/abc-optional-peers": "1.0.0",
            "@pnpm.e2e/peer-a": "1.0.0",
            "@types/pnpm.e2e__peer-a": "1.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    crate::_utils::append_workspace_yaml_key(&workspace, "addMissingPeerTypes", "true");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    eprintln!("LOCKFILE:\n{lockfile}\n");
    assert!(lockfile.contains(r#""addMissingPeerTypes": true"#), "{lockfile}");
    let parsed = read_workspace_lockfile(&workspace);
    assert!(
        parsed.snapshots
            .iter()
            .flatten()
            .any(|(key, _)| key.to_string().contains("(@types/pnpm.e2e__peer-a@1.0.0)")),
        "expected @types/pnpm.e2e__peer-a peer binding in {parsed:?}",
    );

    drop((root, mock_instance));
}

/// A server confirms `addMissingPeerTypes` but returns a lockfile resolved
/// without it. The client must not save the inconsistent lockfile.
#[test]
fn install_via_pnpr_rejects_a_lockfile_resolved_without_add_missing_peer_types() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let mut older_server = mockito::Server::new();
    let done = serde_json::json!({
        "type": "done",
        "lockfile": { "lockfileVersion": "9.0", "importers": { ".": {} } },
    });
    let resolve_mock = older_server
        .mock("POST", "/-/pnpr/v0/resolve")
        .with_header("content-type", "application/x-ndjson")
        .with_body_from_request(move |request| pnpr_done_frame(request, done.clone()))
        .expect(1)
        .create();

    fs::write(workspace.join("package.json"), "{}").expect("write package.json");
    crate::_utils::append_workspace_yaml_key(&workspace, "addMissingPeerTypes", "true");

    let output = pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &older_server.url()])
        .output()
        .expect("run pnpm install");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!output.status.success());
    assert!(format!("{stdout}{stderr}").contains(
        "ERR_PNPM_PNPR_SERVER_IGNORED_ADD_MISSING_PEER_TYPES"
    ));
    assert!(!workspace.join("pnpm-lock.yaml").exists());
    resolve_mock.assert();

    drop((root, mock_instance));
}

fn refusing_pnpr_server() -> (mockito::ServerGuard, mockito::Mock) {
    let mut server = mockito::Server::new();
    let resolve = server
        .mock("POST", "/-/pnpr/v0/resolve")
        .with_status(400)
        .with_header("content-type", "application/json")
        .with_body(
            serde_json::json!({
                "error": "pnpr does not support the request field `projects`",
                "code": "ERR_PNPR_UNSUPPORTED_REQUEST_FIELD",
            })
            .to_string(),
        )
        .expect(1)
        .create();
    (server, resolve)
}

fn assert_resolved_locally(output: &std::process::Output, workspace: &Path) {
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{combined}");
    assert!(combined.contains("Resolving dependencies locally"), "{combined}");
    assert!(workspace.join("node_modules/.pnpm/@foo+no-deps@1.0.0").exists());
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(lockfile.contains(r#""@foo/no-deps@1.0.0""#), "{lockfile}");
}

#[test]
fn install_resolves_locally_when_pnpr_refuses_the_request() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let (server, resolve_mock) = refusing_pnpr_server();
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    let output = pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &server.url()])
        .output()
        .expect("run pnpm install");

    assert_resolved_locally(&output, &workspace);
    resolve_mock.assert();
    drop((root, mock_instance));
}

#[test]
fn update_patches_resolves_locally_when_pnpr_refuses_the_request() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .assert()
        .success();
    let (server, resolve_mock) = refusing_pnpr_server();

    let output = pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["update", "--patches", "--pnpr-server", &server.url()])
        .output()
        .expect("run pnpm update");

    assert_resolved_locally(&output, &workspace);
    resolve_mock.assert();
    drop((root, mock_instance));
}

/// A pnpr-resolved lockfile is rewritten wholesale from the server's
/// answer, so `time:` has to survive the round trip the same way a
/// locally resolved install preserves it.
#[test]
fn install_via_pnpr_preserves_the_lockfiles_time_section() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let write_manifest = |dependencies: serde_json::Value| {
        fs::write(&manifest_path, serde_json::json!({ "dependencies": dependencies }).to_string())
            .expect("write package.json");
    };
    let install_via_pnpr = || {
        pnpm_at(&workspace)
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_arg("install")
            .with_arg("--pnpr-server")
            .with_arg(&pnpr_url)
            .assert()
            .success();
    };

    write_manifest(serde_json::json!({ "@foo/has-dep-from-same-scope": "1.0.0" }));
    install_via_pnpr();

    // Appended as text: saving would prune the transitive entry before
    // the install under test ever sees it.
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut recorded = crate::_utils::parse_lockfile_value(
        &fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"),
    );
    recorded["time"] = serde_json::json!({
        "@foo/has-dep-from-same-scope@1.0.0": "2024-01-01T00:00:00.000Z",
        "@foo/no-deps@1.0.0": "2024-01-02T00:00:00.000Z",
    });
    fs::write(&lockfile_path, serde_json::to_string_pretty(&recorded).expect("serialize"))
        .expect("record publish dates in pnpm-lock.yaml");

    // A new dependency is what sends the second install back through the
    // server rather than short-circuiting on the lockfile it just wrote.
    write_manifest(
        serde_json::json!({ "@foo/has-dep-from-same-scope": "1.0.0", "is-positive": "1.0.0" }),
    );
    install_via_pnpr();

    let time = read_workspace_lockfile(&workspace).time.expect("`time:` survives a pnpr install");
    assert_eq!(
        time.into_iter().collect::<Vec<_>>(),
        [(
            "@foo/has-dep-from-same-scope@1.0.0".to_string(),
            "2024-01-01T00:00:00.000Z".to_string(),
        )],
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_via_pnpr_verifies_the_local_lockfile_without_resolving_or_redownloading() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        npmrc_path,
        cache_dir,
        mock_instance,
        ..
    } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    // The first install recorded its lockfile as verified; wipe that
    // cache so this test still exercises the server-delegated
    // verification path instead of the cache short-circuit.
    fs::remove_dir_all(&cache_dir).expect("wipe the client cache dir");

    let mut verifier = mockito::Server::new();
    let verify_mock = verifier
        .mock("POST", "/-/pnpr/v0/verify-lockfile")
        .with_status(200)
        .with_header("content-type", "application/x-ndjson")
        .with_body_from_request(|request| {
            pnpr_done_frame(request, serde_json::json!({ "type": "done" }))
        })
        .expect(1)
        .create();

    // The first install warmed the store, so the frozen restore must not
    // fetch a single tarball: point the registry at a server that rejects
    // every request.
    let mut silent_registry = mockito::Server::new();
    let no_downloads = silent_registry
        .mock("GET", mockito::Matcher::Any)
        .expect(0)
        .create();
    point_npmrc_registry_at(&npmrc_path, &silent_registry.url());

    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--frozen-lockfile")
        .with_arg("--pnpr-server")
        .with_arg(verifier.url())
        .assert()
        .success();

    verify_mock.assert();
    no_downloads.assert();
    let symlink_path = workspace.join("node_modules/@foo/no-deps");
    assert!(is_symlink_or_junction(&symlink_path).unwrap(), "direct dep should be symlinked");

    drop((root, mock_instance));
}

/// The up-to-date verdict is decided purely locally
/// ([pnpm/pnpm#13904](https://github.com/pnpm/pnpm/issues/13904)).
#[test]
fn repeat_install_via_pnpr_short_circuits_without_contacting_the_server() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();

    let mut silent_pnpr = mockito::Server::new();
    let no_pnpr_requests = silent_pnpr
        .mock("POST", mockito::Matcher::Any)
        .expect(0)
        .create();

    let assert = pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(silent_pnpr.url())
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert!(
        stdout.contains("Already up to date"),
        "expected the up-to-date fast path's output; got:\n{stdout}",
    );
    no_pnpr_requests.assert();

    drop((root, mock_instance));
}

/// Zero exchanges, not one: the verification round trip is covered by
/// the record the previous install left in the local verification cache
/// ([pnpm/pnpm#13904](https://github.com/pnpm/pnpm/issues/13904)).
#[test]
fn install_via_pnpr_skips_the_server_when_the_lockfile_satisfies_the_manifest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_recording_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    let _ = mock_instance.take_requests();

    let mut silent_pnpr = mockito::Server::new();
    let no_pnpr_requests = silent_pnpr
        .mock("POST", mockito::Matcher::Any)
        .expect(0)
        .create();

    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(silent_pnpr.url())
        .assert()
        .success();

    no_pnpr_requests.assert();
    // The warm store and verification cache must serve without hitting the registry.
    let requests = mock_instance.take_requests();
    assert!(requests.is_empty(), "expected zero registry requests, got {requests:?}");
    let symlink_path = workspace.join("node_modules/@foo/no-deps");
    assert!(is_symlink_or_junction(&symlink_path).unwrap(), "direct dep should be symlinked");

    drop((root, mock_instance));
}

/// The satisfaction check skips only the *resolve* exchange on its own
/// ([pnpm/pnpm#13904](https://github.com/pnpm/pnpm/issues/13904)).
#[test]
fn satisfied_install_via_pnpr_delegates_verification_when_the_cache_is_cold() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        npmrc_path,
        cache_dir,
        mock_instance,
        ..
    } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    fs::remove_dir_all(&cache_dir).expect("wipe the client cache dir");

    let mut verifier = mockito::Server::new();
    let verify_mock = verifier
        .mock("POST", "/-/pnpr/v0/verify-lockfile")
        .with_status(200)
        .with_header("content-type", "application/x-ndjson")
        .with_body_from_request(|request| {
            pnpr_done_frame(request, serde_json::json!({ "type": "done" }))
        })
        .expect(1)
        .create();
    let no_resolve = verifier
        .mock("POST", "/-/pnpr/v0/resolve")
        .expect(0)
        .create();

    pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(verifier.url())
        .assert()
        .success();

    verify_mock.assert();
    no_resolve.assert();
    let symlink_path = workspace.join("node_modules/@foo/no-deps");
    assert!(is_symlink_or_junction(&symlink_path).unwrap(), "direct dep should be symlinked");

    drop((root, mock_instance));
}

#[test]
fn install_via_pnpr_lockfile_only_writes_lockfile_without_linking() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        npmrc_path,
        store_dir,
        mock_instance,
        ..
    } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");

    pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .with_arg("--lockfile-only")
        .assert()
        .success();

    assert!(workspace.join("pnpm-lock.yaml").exists(), "pnpr should write the lockfile");
    assert!(!workspace.join("node_modules").exists(), "lockfile-only must not link node_modules");
    assert!(
        !store_dir.join("v11/index.db").exists(),
        "lockfile-only must not populate the client store",
    );

    drop((root, mock_instance));
}

/// `pnpm import` has to control the version each dependency resolves to,
/// which the pnpr protocol cannot yet express, so it resolves locally and
/// says so rather than silently ignoring the server.
#[test]
fn import_ignores_the_pnpr_server_and_resolves_locally() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        npmrc_path,
        store_dir,
        mock_instance,
        ..
    } = npmrc_info;

    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": { "@foo/no-deps": "1.0.0" },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write package.json");
    fs::write(
        workspace.join("package-lock.json"),
        serde_json::json!({
            "lockfileVersion": 1,
            "dependencies": {
                "@foo/no-deps": { "version": "1.0.0" },
            },
        })
        .to_string(),
    )
    .expect("write package-lock.json");

    let output = pacquet
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_arg("import")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success()
        .get_output()
        .clone();

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("the pnpr server at {pnpr_url} is not used")),
        "import must say the pnpr server was skipped:\n{stdout}",
    );
    assert!(workspace.join("pnpm-lock.yaml").exists(), "import must write the lockfile");
    assert!(!workspace.join("node_modules").exists(), "import must not link node_modules");
    // The store writer task always creates an empty `v11/index.db`, so the
    // absence of fetched package content is what says nothing was downloaded.
    let cas_blobs: Vec<String> = get_all_files(&store_dir)
        .into_iter()
        .filter(|path| {
            Path::new(path)
                .components()
                .any(|component| component.as_os_str() == "files")
        })
        .collect();
    assert!(cas_blobs.is_empty(), "import must not fetch package content: {cas_blobs:?}");

    drop((root, mock_instance));
}

/// `registry` under another host name, which pnpm counts as another
/// registry: the default registry's packages keep plain keys whatever prefix
/// names it.
fn other_host(registry: &str) -> String {
    registry.replace("127.0.0.1", "localhost")
}

#[test]
fn delegated_install_resolves_a_secondary_registry_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) =
        start_pnpr_for(&[mock_instance.url(), &other_host(mock_instance.url())]);
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@foo/no-deps":"zeta:1.0.0"}}"#)
        .unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "registry: {default}\nregistries:\n  {registry}: {{ prefix: [zeta, work] }}\n",
            default = other_host(mock_instance.url()),
            registry = mock_instance.url(),
        ),
    )
    .unwrap();
    pacquet
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    let lockfile = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&lockfile, ".", "@foo/no-deps"), "work:1.0.0");
    assert_eq!(
        lockfile.packages
            .as_ref()
            .unwrap()
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["@foo/no-deps@work:1.0.0"],
    );
    assert_eq!(
        lockfile.snapshots
            .as_ref()
            .unwrap()
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["@foo/no-deps@work:1.0.0"],
    );
    assert!(workspace.join("node_modules/@foo/no-deps/package.json").exists());
    drop((root, mock_instance));
}

/// <https://github.com/pnpm/pnpm/issues/17575>
#[test]
fn delegated_install_keeps_plain_keys_for_a_prefix_of_the_default_registry() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(
        workspace.join("package.json"),
        r#"{"dependencies":{"@foo/no-deps":"zeta:1.0.0","@pnpm.e2e/foo":"100.0.0"}}"#,
    )
    .unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("registries:\n  {}: {{ prefix: zeta }}\n", mock_instance.url()),
    )
    .unwrap();
    pacquet
        .with_arg("install")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    let lockfile = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&lockfile, ".", "@foo/no-deps"), "1.0.0");
    let mut keys: Vec<String> = lockfile.packages
        .as_ref()
        .unwrap()
        .keys()
        .map(ToString::to_string)
        .collect();
    keys.sort();
    assert_eq!(keys, ["@foo/no-deps@1.0.0", "@pnpm.e2e/foo@100.0.0"]);
    drop((root, mock_instance));
}

#[test]
fn delegated_install_rekeys_an_existing_secondary_registry_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) =
        start_pnpr_for(&[mock_instance.url(), &other_host(mock_instance.url())]);
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@foo/no-deps":"zeta:1.0.0"}}"#)
        .unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "registry: {}\nregistries:\n  {}: {{ prefix: zeta }}\n",
            other_host(mock_instance.url()),
            mock_instance.url(),
        ),
    )
    .unwrap();
    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        workspace_importer_version(&read_workspace_lockfile(&workspace), ".", "@foo/no-deps"),
        "zeta:1.0.0",
    );
    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "registry: {default}\nregistries:\n  {registry}: {{ prefix: [zeta, work] }}\n",
            default = other_host(mock_instance.url()),
            registry = mock_instance.url(),
        ),
    )
    .unwrap();
    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--no-frozen-lockfile")
        .with_arg("--pnpr-server")
        .with_arg(&pnpr_url)
        .assert()
        .success();
    let lockfile = read_workspace_lockfile(&workspace);
    assert_eq!(workspace_importer_version(&lockfile, ".", "@foo/no-deps"), "work:1.0.0");
    assert_eq!(
        lockfile.packages
            .as_ref()
            .unwrap()
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["@foo/no-deps@work:1.0.0"],
    );
    assert_eq!(
        lockfile.snapshots
            .as_ref()
            .unwrap()
            .keys()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["@foo/no-deps@work:1.0.0"],
    );
    assert!(workspace.join("node_modules/@foo/no-deps/package.json").exists());
    drop((root, mock_instance));
}

#[test]
fn loose_minimum_release_age_picks_are_persisted_and_reused_via_pnpr() {
    let CommandTempCwd {
        pacquet: _,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@foo/no-deps":"1.0.0"}}"#)
        .expect("write package.json");
    let workspace_config = workspace.join("pnpm-workspace.yaml");
    let mut settings = fs::read_to_string(&workspace_config).expect("read workspace config");
    settings.push_str("\nminimumReleaseAge: 52560000\nminimumReleaseAgeStrict: false\n");
    fs::write(&workspace_config, settings).expect("write release-age settings");

    let install = || {
        let assert = pnpm_at(&workspace)
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(["install", "--pnpr-server", &pnpr_url])
            .assert()
            .success();
        String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
    };
    let stdout = install();
    assert!(
        stdout.contains(
            "Added 1 entry to minimumReleaseAgeExclude in pnpm-workspace.yaml (set minimumReleaseAgeStrict to true to gate these updates with a prompt):\n  @foo/no-deps@1.0.0"
        ),
        "loose pnpr resolution did not report the saved pick:\n{stdout}",
    );
    let workspace_yaml = fs::read_to_string(&workspace_config).expect("read collected excludes");
    assert!(
        workspace_yaml.contains("minimumReleaseAgeExclude:")
            && workspace_yaml.contains("@foo/no-deps@1.0.0"),
        "loose pnpr resolution did not persist the allowed pick: {workspace_yaml}",
    );
    install();

    drop((root, mock_instance));
}

#[test]
fn pnpr_patch_refresh_does_not_persist_release_age_picks_under_no_save() {
    let CommandTempCwd {
        pacquet: _,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@foo/no-deps":"1.0.0"}}"#)
        .expect("write package.json");

    pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let workspace_config = workspace.join("pnpm-workspace.yaml");
    let mut settings = fs::read_to_string(&workspace_config).expect("read workspace config");
    settings.push_str(
        "\nminimumReleaseAge: 52560000\nminimumReleaseAgeStrict: false\ntrustLockfile: true\n",
    );
    fs::write(&workspace_config, settings).expect("write release-age settings");

    pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["update", "--patches", "--no-save", "--pnpr-server", &pnpr_url])
        .assert()
        .success();

    let workspace_yaml = fs::read_to_string(&workspace_config).expect("read workspace config");
    assert!(
        !workspace_yaml.contains("minimumReleaseAgeExclude:"),
        "--no-save persisted release-age picks: {workspace_yaml}",
    );
    drop((root, mock_instance));
}

#[test]
fn strict_minimum_release_age_honors_versioned_scoped_exclusions_via_pnpr() {
    let CommandTempCwd {
        pacquet: _,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"@foo/no-deps":"1.0.0"}}"#)
        .expect("write package.json");
    let workspace_config = workspace.join("pnpm-workspace.yaml");
    let mut settings = fs::read_to_string(&workspace_config).expect("read workspace config");
    settings.push_str("\nminimumReleaseAge: 52560000\nminimumReleaseAgeStrict: true\n");
    let write_exclusion = |version| {
        let yaml = format!("{settings}minimumReleaseAgeExclude: ['@foo/no-*@{version}']\n");
        fs::write(&workspace_config, yaml).expect("write release-age exclusion");
    };
    write_exclusion("2.0.0");

    let output = pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "strict pnpr install unexpectedly succeeded");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("ERR_PNPR_NO_MATURE_MATCHING_VERSION"),
        "expected the stable maturity error code, got: {}",
        String::from_utf8_lossy(&output.stderr),
    );
    write_exclusion("1.0.0");
    pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["install", "--pnpr-server", &pnpr_url])
        .assert()
        .success();
    assert_eq!(
        workspace_importer_version(&read_workspace_lockfile(&workspace), ".", "@foo/no-deps"),
        "1.0.0",
    );
    drop((root, mock_instance));
}
