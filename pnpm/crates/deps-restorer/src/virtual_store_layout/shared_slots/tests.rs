use super::runtime_in_global_virtual_store;
use pnpm_config::Config;
use pnpm_lockfile::PackageKey;

fn key(text: &str) -> PackageKey {
    text.parse().expect("parse package key")
}

fn project_local() -> Config {
    let mut config = Config::new();
    config.enable_global_virtual_store = false;
    config
}

#[test]
fn a_project_local_install_places_a_runtime_in_the_global_virtual_store() {
    let config = project_local();
    for runtime in ["node@runtime:22.0.0", "bun@runtime:1.2.0", "deno@runtime:2.4.0"] {
        assert!(runtime_in_global_virtual_store(&config, &key(runtime)), "{runtime}");
    }
    assert!(!runtime_in_global_virtual_store(&config, &key("node@22.0.0")));
}

#[test]
fn a_frozen_store_keeps_the_runtime_in_the_project() {
    let mut config = project_local();
    config.frozen_store = true;
    assert!(!runtime_in_global_virtual_store(&config, &key("node@runtime:22.0.0")));
}

#[test]
fn a_patched_runtime_stays_in_the_project() {
    let config = project_local();
    let patched = key("node@runtime:22.0.0(patch_hash=0123456789abcdef)");
    assert!(!runtime_in_global_virtual_store(&config, &patched));
}

#[test]
fn the_global_virtual_store_places_every_snapshot_itself() {
    let mut config = project_local();
    config.enable_global_virtual_store = true;
    assert!(!runtime_in_global_virtual_store(&config, &key("node@runtime:22.0.0")));
}

fn tool_lockfile(node: &str) -> pnpm_lockfile::Lockfile {
    let yaml = format!(
        "lockfileVersion: '9.0'\n\
         importers:\n  .:\n    devDependencies:\n      cli: {{specifier: 1.0.0, version: 1.0.0}}\n    \
         dependenciesMeta:\n      cli: {{tool: true}}\n\
         packages:\n  cli@1.0.0:\n    resolution: {{integrity: sha512-AAAA}}\n\
         snapshots:\n  cli@1.0.0:\n    dependencies:\n      node: {node}\n  node@{node}: {{}}\n",
    );
    pnpm_lockfile::Lockfile::parse(&yaml, std::path::Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("the lockfile has content")
}

#[test]
fn a_tool_is_shared_with_the_runtime_it_pins() {
    let lockfile = tool_lockfile("runtime:22.0.0");

    let shared = super::tools::tool_snapshots(
        &project_local(),
        lockfile.snapshots.as_ref().unwrap(),
        &lockfile.importers,
    );

    assert!(shared.contains_key(&key("cli@1.0.0")));
}

#[test]
fn a_tool_that_pins_a_patched_runtime_stays_in_the_project() {
    let lockfile = tool_lockfile("runtime:22.0.0(patch_hash=0123456789abcdef)");

    let shared = super::tools::tool_snapshots(
        &project_local(),
        lockfile.snapshots.as_ref().unwrap(),
        &lockfile.importers,
    );

    assert!(shared.is_empty(), "{shared:?}");
}
