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
