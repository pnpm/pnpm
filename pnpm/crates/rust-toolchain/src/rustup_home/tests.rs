use super::{
    accumulated_request,
    lock_toolchain_name,
    name_toolchain,
    toolchain_name,
};
use crate::{
    Channel,
    InstalledToolchain,
    Profile,
    ToolchainRequest,
};
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use std::fs;

fn request(channel: &str, profile: Profile, components: &[&str]) -> ToolchainRequest {
    ToolchainRequest {
        channel: Channel::parse(channel).unwrap(),
        profile,
        components: components
            .iter()
            .map(|component| (*component).to_string())
            .collect(),
        targets: Vec::new(),
    }
}

#[test]
fn a_name_accumulates_what_is_asked_of_it() {
    let store = tempfile::tempdir().unwrap();
    let mut config = Config::new();
    config.store_dir = pnpm_store_dir::StoreDir::from(store.path().to_path_buf());
    let with_rustc_dev = request("nightly-2026-01-01", Profile::Minimal, &["rustc-dev"]);
    let lock = lock_toolchain_name(&config, &with_rustc_dev.channel).unwrap();
    assert_eq!(accumulated_request(&config, &with_rustc_dev, &lock), with_rustc_dev);

    let first = store.path().join("first");
    fs::create_dir_all(first.join("bin")).unwrap();
    let named =
        name_toolchain(&config, &with_rustc_dev, InstalledToolchain { dir: first.clone() }, &lock)
            .unwrap();
    assert_eq!(Some(&named.name), toolchain_name(&with_rustc_dev.channel).as_ref());
    assert_eq!(named.link(), named.rustup_home.join("toolchains").join(&named.name));
    assert_eq!(fs::canonicalize(named.link()).unwrap(), fs::canonicalize(&first).unwrap());

    let with_miri = request("nightly-2026-01-01", Profile::Default, &["miri"]);
    let both = request("nightly-2026-01-01", Profile::Default, &["miri", "rustc-dev"]);
    assert_eq!(accumulated_request(&config, &with_miri, &lock), both);
    // Another release has a name of its own.
    let other_release = request("nightly-2026-01-02", Profile::Minimal, &[]);
    let other_lock = lock_toolchain_name(&config, &other_release.channel).unwrap();
    assert_eq!(accumulated_request(&config, &other_release, &other_lock), other_release);
    let host = named.name.strip_prefix("nightly-2026-01-01-").unwrap();
    assert_eq!(
        fs::read_to_string(named.rustup_home.join("settings.toml")).unwrap(),
        format!("default_host_triple = \"{host}\"\n"),
    );

    let second = store.path().join("second");
    fs::create_dir_all(&second).unwrap();
    let renamed =
        name_toolchain(&config, &both, InstalledToolchain { dir: second.clone() }, &lock).unwrap();
    assert_eq!(fs::canonicalize(renamed.link()).unwrap(), fs::canonicalize(&second).unwrap());
    assert_eq!(accumulated_request(&config, &with_rustc_dev, &lock), both);
}
