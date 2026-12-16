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

    assert!(check_tools(&lockfile, true).is_ok());
}

/// `cli@1.0.0` lists `react` as a peer. `own` is a tool whose own
/// dependency provides it.
const TOOL_PEER_TAIL: &str = concat!(
    "packages:\n",
    "  cli@1.0.0:\n",
    "    resolution: {integrity: sha512-AAAA}\n",
    "    peerDependencies:\n",
    "      react: '*'\n",
    "  react@18.0.0:\n",
    "    resolution: {integrity: sha512-BBBB}\n",
    "snapshots:\n",
    "  cli@1.0.0(react@18.0.0):\n",
    "    dependencies:\n",
    "      react: 18.0.0\n",
    "  react@18.0.0: {}\n",
);

#[test]
fn a_tool_that_takes_a_peer_from_the_project_fails() {
    let lockfile = lockfile(&format!(
        "{}{TOOL_PEER_TAIL}",
        concat!(
            "    dependencies:\n",
            "      react: {specifier: 18.0.0, version: 18.0.0}\n",
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0(react@18.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(
        matches!(error, ToolError::NeedsPeers { ref alias, ref peer, .. }
            if alias == "cli" && peer == "react"),
        "{error}",
    );
}

#[test]
fn a_tool_whose_own_dependency_provides_its_peer_passes() {
    let lockfile = lockfile(&format!(
        "{}{TOOL_PEER_TAIL}",
        concat!(
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0(react@18.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    assert!(check_tools(&lockfile, true).is_ok());
}

#[test]
fn a_tool_outside_dev_dependencies_fails() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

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

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(
        matches!(error, ToolError::IsPeer { ref alias, ref dependent, .. }
            if alias == "cli" && dependent == "plugin@1.0.0(cli@1.0.0)"),
        "{error}",
    );
}

/// A runtime is a tool by its protocol, so no `dependenciesMeta` entry can
/// be removed to install it as a regular dependency.
#[test]
fn a_tool_by_protocol_that_another_package_takes_as_a_peer_passes() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      plugin: {specifier: 1.0.0, version: 1.0.0(node@runtime:24.0.0)}\n",
        "    devDependencies:\n",
        "      node: {specifier: runtime:24.0.0, version: runtime:24.0.0}\n",
        "packages:\n",
        "  plugin@1.0.0:\n",
        "    resolution: {integrity: sha512-AAAA}\n",
        "    peerDependencies:\n",
        "      node: '*'\n",
        "snapshots:\n",
        "  plugin@1.0.0(node@runtime:24.0.0):\n",
        "    dependencies:\n",
        "      node: runtime:24.0.0\n",
        "  node@runtime:24.0.0: {}\n",
    ));

    assert!(check_tools(&lockfile, true).is_ok());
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

    assert!(check_tools(&lockfile, true).is_ok());
}

#[test]
fn a_linked_tool_fails() {
    let lockfile = lockfile(concat!(
        "    devDependencies:\n",
        "      cli: {specifier: link:../cli, version: link:../cli}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::Linked { ref alias, .. } if alias == "cli"), "{error}");
}

#[test]
fn a_root_tool_that_a_workspace_package_takes_as_a_peer_fails() {
    let yaml = format!(
        "lockfileVersion: '9.0'\nimporters:\n  .:\n{}  app:\n{}{PEER_LOCKFILE_TAIL}",
        concat!(
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
        concat!(
            "    dependencies:\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
        ),
    );
    let lockfile = Lockfile::parse(&yaml, Path::new("pnpm-lock.yaml")).unwrap().unwrap();

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::IsPeer { ref project, .. } if project == "app"), "{error}");
}

#[test]
fn a_tool_that_takes_a_peer_through_an_npm_alias_fails() {
    let lockfile = lockfile(&format!(
        "{}{TOOL_PEER_TAIL}",
        concat!(
            "    dependencies:\n",
            "      react-copy: {specifier: npm:react@18.0.0, version: react@18.0.0}\n",
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0(react@18.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::NeedsPeers { ref peer, .. } if peer == "react"), "{error}");
}

fn workspace_lockfile(root: &str, app: &str) -> Lockfile {
    let yaml = format!(
        "lockfileVersion: '9.0'\nimporters:\n  .:\n{root}  app:\n{app}{PEER_LOCKFILE_TAIL}",
    );
    Lockfile::parse(&yaml, Path::new("pnpm-lock.yaml")).unwrap().unwrap()
}

const ROOT_CLI_TOOL: &str = concat!(
    "    devDependencies:\n",
    "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
    "    dependenciesMeta:\n",
    "      cli: {tool: true}\n",
);

#[test]
fn a_project_dependency_shadows_a_root_tool() {
    let lockfile = workspace_lockfile(
        ROOT_CLI_TOOL,
        concat!(
            "    dependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
        ),
    );

    assert!(check_tools(&lockfile, true).is_ok());
}

#[test]
fn a_root_tool_provides_no_peers_without_resolve_peers_from_workspace_root() {
    let lockfile = workspace_lockfile(
        ROOT_CLI_TOOL,
        concat!(
            "    dependencies:\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
        ),
    );

    assert!(check_tools(&lockfile, false).is_ok());
    assert!(check_tools(&lockfile, true).is_err());
}

/// The project's `react@19` replaces the root's `react@18`. The tool
/// depends on `react@18` itself, and its plugin takes that as its peer, which
/// the project does not provide.
#[test]
fn a_root_provider_the_project_replaces_provides_no_peers() {
    let yaml = concat!(
        "lockfileVersion: '9.0'\n",
        "importers:\n",
        "  .:\n",
        "    dependencies:\n",
        "      react: {specifier: 18.0.0, version: 18.0.0}\n",
        "  app:\n",
        "    dependencies:\n",
        "      react: {specifier: 19.0.0, version: 19.0.0}\n",
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
        "packages:\n",
        "  cli@1.0.0:\n",
        "    resolution: {integrity: sha512-AAAA}\n",
        "  plugin@1.0.0:\n",
        "    resolution: {integrity: sha512-BBBB}\n",
        "    peerDependencies:\n",
        "      react: '*'\n",
        "  react@18.0.0:\n",
        "    resolution: {integrity: sha512-CCCC}\n",
        "  react@19.0.0:\n",
        "    resolution: {integrity: sha512-DDDD}\n",
        "snapshots:\n",
        "  cli@1.0.0:\n",
        "    dependencies:\n",
        "      plugin: 1.0.0(react@18.0.0)\n",
        "      react: 18.0.0\n",
        "  plugin@1.0.0(react@18.0.0):\n",
        "    dependencies:\n",
        "      react: 18.0.0\n",
        "  react@18.0.0: {}\n",
        "  react@19.0.0: {}\n",
    );
    let lockfile = Lockfile::parse(yaml, Path::new("pnpm-lock.yaml")).unwrap().unwrap();

    assert!(check_tools(&lockfile, true).is_ok());
}

/// A regular `npm:` alias of the tool's package reaches the same snapshot,
/// so the project provides the plugin's peer itself, whichever name the
/// resolver took it under.
#[test]
fn a_tool_whose_snapshot_the_project_depends_on_is_no_peer() {
    let lockfile = lockfile(&format!(
        "{}{PEER_LOCKFILE_TAIL}",
        concat!(
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
            "      cli-copy: {specifier: npm:cli@1.0.0, version: cli@1.0.0}\n",
            "      plugin: {specifier: 1.0.0, version: 1.0.0(cli@1.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    assert!(check_tools(&lockfile, true).is_ok());
}

#[test]
fn a_tool_that_takes_a_linked_peer_fails() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      react: {specifier: link:../react, version: link:../react}\n",
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0(react@link:../react)}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
        "packages:\n",
        "  cli@1.0.0:\n",
        "    resolution: {integrity: sha512-AAAA}\n",
        "    peerDependencies:\n",
        "      react: '*'\n",
        "snapshots:\n",
        "  cli@1.0.0(react@link:../react):\n",
        "    dependencies:\n",
        "      react: link:../react\n",
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::NeedsPeers { ref peer, .. } if peer == "react"), "{error}");
}

#[test]
fn the_newest_npm_alias_provides_its_package() {
    let lockfile = lockfile(&format!(
        "{}{TOOL_PEER_TAIL}  react@17.0.0: {{}}\n",
        concat!(
            "    dependencies:\n",
            "      react-old: {specifier: npm:react@17.0.0, version: react@17.0.0}\n",
            "      react-new: {specifier: npm:react@18.0.0, version: react@18.0.0}\n",
            "    devDependencies:\n",
            "      cli: {specifier: 1.0.0, version: 1.0.0(react@18.0.0)}\n",
            "    dependenciesMeta:\n",
            "      cli: {tool: true}\n",
        ),
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::NeedsPeers { ref peer, .. } if peer == "react"), "{error}");
}

/// `host` is the project's, and only a regular cycle through the peer
/// leads back to it, so the tool still takes it from the project.
#[test]
fn a_regular_cycle_through_a_peer_does_not_make_it_the_tools_own() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      host: {specifier: 1.0.0, version: 1.0.0}\n",
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0(host@1.0.0)}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
        "packages:\n",
        "  cli@1.0.0:\n",
        "    resolution: {integrity: sha512-AAAA}\n",
        "    peerDependencies:\n",
        "      host: '*'\n",
        "  host@1.0.0:\n",
        "    resolution: {integrity: sha512-BBBB}\n",
        "  bridge@1.0.0:\n",
        "    resolution: {integrity: sha512-CCCC}\n",
        "snapshots:\n",
        "  cli@1.0.0(host@1.0.0):\n",
        "    dependencies:\n",
        "      host: 1.0.0\n",
        "  host@1.0.0:\n",
        "    dependencies:\n",
        "      bridge: 1.0.0\n",
        "  bridge@1.0.0:\n",
        "    dependencies:\n",
        "      host: 1.0.0\n",
    ));

    let error = check_tools(&lockfile, true).unwrap_err();

    assert!(matches!(error, ToolError::NeedsPeers { ref peer, .. } if peer == "host"), "{error}");
}

/// `cli` declares `wrapper` as an optional peer that nothing binds, so it
/// keeps `wrapper` as an ordinary dependency. `wrapper`'s own `host@1` is
/// the one its plugin takes, which the tool provides itself.
#[test]
fn an_unbound_optional_peer_stays_an_ordinary_dependency_of_the_tool() {
    let lockfile = lockfile(concat!(
        "    dependencies:\n",
        "      host: {specifier: 1.0.0, version: 1.0.0}\n",
        "    devDependencies:\n",
        "      cli: {specifier: 1.0.0, version: 1.0.0}\n",
        "    dependenciesMeta:\n",
        "      cli: {tool: true}\n",
        "packages:\n",
        "  cli@1.0.0:\n",
        "    resolution: {integrity: sha512-AAAA}\n",
        "    peerDependencies:\n",
        "      wrapper: '*'\n",
        "    peerDependenciesMeta:\n",
        "      wrapper: {optional: true}\n",
        "  wrapper@1.0.0:\n",
        "    resolution: {integrity: sha512-BBBB}\n",
        "  plugin@1.0.0:\n",
        "    resolution: {integrity: sha512-CCCC}\n",
        "    peerDependencies:\n",
        "      host: '*'\n",
        "  host@1.0.0:\n",
        "    resolution: {integrity: sha512-DDDD}\n",
        "snapshots:\n",
        "  cli@1.0.0:\n",
        "    dependencies:\n",
        "      wrapper: 1.0.0\n",
        "  wrapper@1.0.0:\n",
        "    dependencies:\n",
        "      host: 1.0.0\n",
        "      plugin: 1.0.0(host@1.0.0)\n",
        "  plugin@1.0.0(host@1.0.0):\n",
        "    dependencies:\n",
        "      host: 1.0.0\n",
        "  host@1.0.0: {}\n",
    ));

    assert!(check_tools(&lockfile, true).is_ok());
}
