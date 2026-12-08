use super::{
    CrateRelease,
    build_key,
    checksum_integrity,
    hex_checksum,
    locked_release,
};
use pnpm_crate_tool::{
    CrateResolution,
    LockedCrateTool,
};
use pretty_assertions::assert_eq;

const CHECKSUM: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn release(version: &str) -> CrateRelease {
    CrateRelease {
        name: "fake-tool".to_string(),
        version: version.parse().unwrap(),
        checksum: CHECKSUM.to_string(),
    }
}

fn resolution() -> CrateResolution {
    CrateResolution {
        integrity: checksum_integrity(CHECKSUM).unwrap(),
        bin: vec!["fake-tool".to_string()],
    }
}

#[test]
fn a_checksum_round_trips_through_its_integrity() {
    let integrity = checksum_integrity(CHECKSUM).unwrap();
    assert_eq!(integrity.to_string(), "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
    assert_eq!(hex_checksum("fake-tool", &integrity).unwrap(), CHECKSUM);
}

#[test]
fn a_locked_crate_is_the_release_the_lockfile_names() {
    let resolution = resolution();
    let tool = LockedCrateTool { name: "fake-tool", version: "1.2.3", resolution: &resolution };
    assert_eq!(locked_release(tool).unwrap(), release("1.2.3"));
}

#[test]
fn a_locked_crate_with_an_unsafe_identity_is_refused() {
    let resolution = resolution();
    for (name, version) in
        [("../fake", "1.2.3"), (r#"fake"tool"#, "1.2.3"), ("fake-tool", "latest")]
    {
        let tool = LockedCrateTool { name, version, resolution: &resolution };
        assert!(locked_release(tool).is_err(), "{name}@{version}");
    }
}

#[test]
fn a_build_is_keyed_by_its_release() {
    let index = "https://index.crates.io/";
    assert_eq!(build_key(index, &release("1.2.3")), build_key(index, &release("1.2.3")));
    assert_ne!(build_key(index, &release("1.2.3")), build_key(index, &release("1.2.4")));
    assert_ne!(
        build_key(index, &release("1.2.3")),
        build_key("https://other.example/", &release("1.2.3")),
    );
}
