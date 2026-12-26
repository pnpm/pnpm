use super::{
    super::binary::CrateRelease,
    build_environment,
    build_key,
    checksum_integrity,
    current_build,
    hex_checksum,
    locked_release,
    publish_build,
};
use pnpm_crate_tool::{
    CrateResolution,
    LockedCrateTool,
};
use pretty_assertions::assert_eq;
use ssri::{
    Algorithm,
    Hash,
    Integrity,
};

const CHECKSUM: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn release(version: &str) -> CrateRelease {
    CrateRelease {
        name: "fake-tool".to_string(),
        version: version.parse().unwrap(),
        checksum: CHECKSUM.to_string(),
    }
}

fn resolution() -> CrateResolution {
    CrateResolution { integrity: checksum_integrity(CHECKSUM).unwrap() }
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
fn a_lockfile_integrity_without_a_sha256_checksum_is_refused() {
    let integrity = |hashes: &[(Algorithm, &str)]| Integrity {
        hashes: hashes
            .iter()
            .map(|(algorithm, digest)| Hash {
                algorithm: *algorithm,
                digest: (*digest).to_string(),
            })
            .collect(),
    };
    for refused in [
        integrity(&[]),
        integrity(&[(Algorithm::Sha512, "AAAA")]),
        integrity(&[(Algorithm::Sha256, "AAAA")]),
        integrity(&[(Algorithm::Sha256, "!!!!")]),
    ] {
        assert!(hex_checksum("fake-tool", &refused).is_err(), "{refused}");
    }
}

#[test]
fn a_build_is_keyed_by_its_release_and_platform() {
    let index = "https://index.crates.io/";
    let glibc = "linux\0x86_64\0glibc\0";
    let key = |platform, index, version| build_key(platform, index, &release(version));
    assert_eq!(key(glibc, index, "1.2.3"), key(glibc, index, "1.2.3"));
    assert_ne!(key(glibc, index, "1.2.3"), key(glibc, index, "1.2.4"));
    assert_ne!(key(glibc, index, "1.2.3"), key(glibc, "https://other.example/", "1.2.3"));
    assert_ne!(key(glibc, index, "1.2.3"), key("linux\0x86_64\0musl\0", index, "1.2.3"));
}

#[test]
fn the_build_environment_holds_the_variables_that_change_a_build() {
    let environment = [
        ("RUSTFLAGS", "-C target-cpu=native"),
        ("CARGO_BUILD_TARGET", "aarch64-unknown-linux-gnu"),
        ("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER", "cc"),
        ("CARGO_TARGET_DIR", "/tmp/target"),
        ("HOME", "/home/someone"),
    ]
    .map(|(name, value)| (name.into(), value.into()));
    assert_eq!(
        build_environment(environment.into_iter()),
        "CARGO_BUILD_TARGET=aarch64-unknown-linux-gnu\0CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=cc\0RUSTFLAGS=-C target-cpu=native",
    );
}

#[test]
fn a_published_build_stays_while_another_replaces_it() {
    let store = tempfile::tempdir().unwrap();
    let tool_dir = store.path().join("tool");
    let stage = |name: &str| {
        let staging_dir = store.path().join(name);
        std::fs::create_dir_all(&staging_dir).unwrap();
        std::fs::write(staging_dir.join(pnpm_crate_tool::MANIFEST_FILE), name).unwrap();
        staging_dir
    };
    assert_eq!(current_build(&tool_dir), None);

    let first = publish_build(&stage("first"), &tool_dir).unwrap();
    assert_eq!(current_build(&tool_dir), Some(first.clone()));
    let second = publish_build(&stage("second"), &tool_dir).unwrap();

    assert_eq!(current_build(&tool_dir), Some(second));
    assert!(first.join(pnpm_crate_tool::MANIFEST_FILE).is_file());
}
