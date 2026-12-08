use super::{
    CrateRelease,
    build_key,
    checksum_integrity,
    hex_checksum,
    pinned_cargo_lock,
};
use pnpm_lockfile::CrateResolution;
use pretty_assertions::assert_eq;

const CHECKSUM: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn release() -> CrateRelease {
    CrateRelease {
        name: "fake-tool".to_string(),
        version: "1.2.3".parse().unwrap(),
        checksum: CHECKSUM.to_string(),
    }
}

fn resolution(crates: &[(&str, &str)]) -> CrateResolution {
    CrateResolution {
        integrity: checksum_integrity(CHECKSUM).unwrap(),
        bin: vec!["fake-tool".to_string()],
        crates: crates
            .iter()
            .map(|(locked, checksum)| (locked.to_string(), checksum_integrity(checksum).unwrap()))
            .collect(),
    }
}

#[test]
fn a_checksum_round_trips_through_its_integrity() {
    let integrity = checksum_integrity(CHECKSUM).unwrap();
    assert_eq!(integrity.to_string(), "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
    assert_eq!(hex_checksum("fake-tool", &integrity).unwrap(), CHECKSUM);
}

#[test]
fn a_pinned_cargo_lock_lists_every_locked_crate_from_the_index() {
    let lock = pinned_cargo_lock(
        &release(),
        &resolution(&[("fake-dep@0.4.0", CHECKSUM)]),
        "https://index.crates.io/",
    )
    .unwrap();
    assert_eq!(
        lock,
        format!(
            "version = 4\n\n[[package]]\nname = \"fake-tool\"\nversion = \"1.2.3\"\n\n[[package]]\nname = \"fake-dep\"\nversion = \"0.4.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{CHECKSUM}\"\n",
        ),
    );
}

#[test]
fn a_crate_that_could_inject_toml_is_refused() {
    for locked in
        [r#"fake"dep@0.4.0"#, "fake-dep@0.4.0\"\nsource = \"git", "fake-dep", "fake-dep@latest"]
    {
        let error = pinned_cargo_lock(
            &release(),
            &resolution(&[(locked, CHECKSUM)]),
            "https://index.crates.io/",
        );
        assert!(error.is_err(), "{locked:?}");
    }
}

#[test]
fn a_build_is_keyed_by_every_crate_it_compiles() {
    let index = "https://index.crates.io/";
    let one = build_key(index, &release(), &resolution(&[("fake-dep@0.4.0", CHECKSUM)]));
    let other = build_key(index, &release(), &resolution(&[("fake-dep@0.4.1", CHECKSUM)]));
    assert_ne!(one, other);
    assert_eq!(one, build_key(index, &release(), &resolution(&[("fake-dep@0.4.0", CHECKSUM)])));
}
