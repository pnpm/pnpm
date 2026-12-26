use super::{
    configure_pnpr_auth,
    configure_workspace,
    pnpm_at,
    read_workspace_lockfile,
    start_pnpr,
    workspace_importer_version,
    write_workspace_project,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::fs;

const OPTIONAL_PEERS: &str = "@pnpm.e2e/abc-optional-peers";

/// `provider` depends on `@pnpm.e2e/peer-c`, an optional peer of the
/// `consumer`'s dependency.
fn write_scoped_workspace(workspace: &std::path::Path) {
    configure_workspace(workspace);
    write_workspace_project(workspace, "provider", "provider", ("@pnpm.e2e/peer-c", "1.0.0"));
    write_workspace_project(workspace, "consumer", "consumer", (OPTIONAL_PEERS, "1.0.0"));
}

/// The server keeps another project's optional peer out, and a frozen
/// request accepts the lockfile it wrote.
#[test]
fn optional_peers_stay_project_scoped_via_pnpr() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { npmrc_path, mock_instance, .. } = npmrc_info;
    write_scoped_workspace(&workspace);
    let (pnpr_url, token) = start_pnpr(mock_instance.url());
    configure_pnpr_auth(&npmrc_path, &pnpr_url, &token);
    let install = |args: &[&str]| {
        pnpm_at(&workspace)
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(args)
            .with_args(["--pnpr-server", &pnpr_url])
            .assert()
            .success();
    };

    install(&["install", "--lockfile-only"]);
    let lockfile = read_workspace_lockfile(&workspace);
    let version = workspace_importer_version(&lockfile, "packages/consumer", OPTIONAL_PEERS);
    assert!(!version.contains("peer-c@"), "{version}");

    let before = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    install(&["install", "--lockfile-only", "--frozen-lockfile"]);
    let after = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert_eq!(after, before);

    drop((root, mock_instance));
}
