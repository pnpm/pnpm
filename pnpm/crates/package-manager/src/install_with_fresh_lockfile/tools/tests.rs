use super::{
    ToolError,
    check_tools,
};
use pnpm_lockfile::Lockfile;
use std::path::Path;

fn lockfile(importer: &str) -> Lockfile {
    let yaml = format!("lockfileVersion: '9.0'\nimporters:\n  .:\n{importer}");
    Lockfile::parse(&yaml, Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("the lockfile has content")
}

#[test]
fn a_tool_without_peers_passes() {
    let lockfile = lockfile(concat!(
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0(patch_hash=abc)}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    assert!(check_tools(&lockfile).is_ok());
}

#[test]
fn a_tool_that_takes_peers_from_the_project_fails() {
    let lockfile = lockfile(concat!(
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0(react@18.0.0)}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    let error = check_tools(&lockfile).unwrap_err();

    assert!(matches!(error, ToolError::NeedsPeers { ref alias, .. } if alias == "cli"), "{error}");
}

#[test]
fn a_tool_outside_dev_dependencies_fails() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    let error = check_tools(&lockfile).unwrap_err();

    assert!(
        matches!(error, ToolError::OutsideDevDependencies { field: "dependencies", .. }),
        "{error}",
    );
}

const PEER_LOCKFILE_TAIL: &str = concat!(
    "packages:\n",
    "  cli@1.0.0:\n",
    "    resolution: {integrity: sha512-AAAA}\n",
    "  plugin@1.0.0:\n",
    "    resolution: {integrity: sha512-BBBB}\n",
    "    peerDependencies:\n",
    "      cli: ^1.0.0\n",
    "snapshots:\n",
    "  cli@1.0.0: {}\n",
    "  plugin@1.0.0(cli@1.0.0):\n",
    "    dependencies:\n",
    "      cli: 1.0.0\n",
);

#[test]
fn a_tool_that_another_package_takes_as_a_peer_fails() {
    let lockfile = lockfile(&format!(
        "{}{PEER_LOCKFILE_TAIL}",
        concat!(
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    let error = check_tools(&lockfile).unwrap_err();

    assert!(
        matches!(error, ToolError::IsPeer { ref alias, ref dependent, .. }
            if alias == "cli" && dependent == "plugin@1.0.0(cli@1.0.0)"),
        "{error}",
    );
}

#[test]
fn a_peer_on_a_regular_dependency_passes() {
    let lockfile = lockfile(&format!(
        "{}{PEER_LOCKFILE_TAIL}",
        concat!(
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
        ),
    ));

    assert!(check_tools(&lockfile).is_ok());
}

#[test]
fn a_linked_tool_fails() {
    let lockfile = lockfile(concat!(
        "    devDependencies:\n",
        "      cli: {specifier: link:../cli, version: link:../cli}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    let error = check_tools(&lockfile).unwrap_err();

    assert!(matches!(error, ToolError::Linked { ref alias, .. } if alias == "cli"), "{error}");
}
