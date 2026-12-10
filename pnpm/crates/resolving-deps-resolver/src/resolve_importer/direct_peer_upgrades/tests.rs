use super::package_key;
use pnpm_lockfile::PkgNameVerPeer;

fn key(text: &str) -> PkgNameVerPeer {
    text.parse().unwrap()
}

#[test]
fn a_registry_package_id_is_its_own_key() {
    assert_eq!(package_key("child@1.0.0", "child"), Some(key("child@1.0.0")));
    assert_eq!(package_key("@scope/child@1.0.0", "@scope/child"), Some(key("@scope/child@1.0.0")));
}

#[test]
fn a_patched_package_id_drops_its_patch_hash() {
    assert_eq!(package_key("child@1.0.0(patch_hash=abc)", "child"), Some(key("child@1.0.0")));
}

#[test]
fn a_tarball_package_id_is_keyed_by_its_name_and_url() {
    let url = "https://registry.example/@scope/child/-/child-1.0.0.tgz";
    assert_eq!(package_key(url, "@scope/child"), Some(key(&format!("@scope/child@{url}"))));
}

#[test]
fn a_prefixed_registry_package_id_keeps_its_prefix() {
    assert_eq!(package_key("child@custom:1.0.0", "child"), Some(key("child@custom:1.0.0")));
}
