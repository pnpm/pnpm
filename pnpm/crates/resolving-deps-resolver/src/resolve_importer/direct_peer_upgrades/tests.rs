use super::package_key;
use pnpm_lockfile::PkgNameVerPeer;

fn key(text: &str) -> PkgNameVerPeer {
    text.parse().unwrap()
}

#[test]
fn a_patched_package_id_drops_its_patch_hash() {
    assert_eq!(package_key("child@1.0.0(patch_hash=abc)"), Some(key("child@1.0.0")));
}

#[test]
fn a_prefixed_registry_package_id_keeps_its_prefix() {
    assert_eq!(package_key("child@custom:1.0.0"), Some(key("child@custom:1.0.0")));
}

#[test]
fn a_tarball_package_id_keeps_its_manifest_name_and_url() {
    let id = "@scope/child@https://registry.example/@scope/child/-/child-1.0.0.tgz";
    let parsed = package_key(id).unwrap();
    assert_eq!(parsed.name.to_string(), "@scope/child");
    assert_eq!(parsed, key(id));
}
