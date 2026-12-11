use super::{
    built_executables,
    installed_release,
    version_requirement,
};
use std::path::Path;

#[test]
fn the_executables_are_the_bin_artifacts_of_the_crate() {
    let messages = [
        r#"{"reason":"compiler-artifact","manifest_path":"/build/Cargo.toml","target":{"kind":["lib"],"name":"demo"},"executable":null}"#,
        r#"{"reason":"compiler-artifact","manifest_path":"/build/Cargo.toml","target":{"kind":["bin"],"name":"demo-cli"},"executable":"/build/target/x86_64-unknown-linux-gnu/release/demo-cli"}"#,
        r#"{"reason":"compiler-artifact","manifest_path":"/build/.pnpm/crates/crates-io/dep-1.0.0/Cargo.toml","target":{"kind":["bin"],"name":"dep-tool"},"executable":"/build/target/release/dep-tool"}"#,
        r#"{"reason":"build-finished","success":true}"#,
    ]
    .join("\n");
    assert_eq!(
        built_executables(&messages, Path::new("/build/Cargo.toml")),
        [Path::new("/build/target/x86_64-unknown-linux-gnu/release/demo-cli")],
    );
}

#[test]
fn a_complete_version_names_one_release() {
    let matches = |version_spec: &str, version: &str| {
        version_requirement(version_spec)
            .unwrap()
            .matches(&semver::Version::parse(version).unwrap())
    };
    assert!(matches("6.3.0", "6.3.0"));
    assert!(!matches("6.3.0", "6.4.0"));
    assert!(matches("6.3", "6.4.0"));
    assert!(matches("^6.3.0", "6.4.0"));
}

/// An update that has to keep an installed release the index no longer
/// lists fails, and its hint names the crate to exclude.
#[test]
fn an_unlisted_installed_release_names_the_crate_to_exclude() {
    let index_file = r#"{"name":"demo","vers":"1.1.0","deps":[],"cksum":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","features":{},"yanked":false}"#;
    let report = installed_release("demo", index_file, &semver::Version::new(1, 0, 0)).unwrap_err();
    assert!(report.to_string().contains("does not list crate demo 1.0.0"), "{report}");
    let help = report.help().map(|help| help.to_string());
    assert_eq!(
        help.as_deref(),
        Some("Wait until a newer release is older, or add crate:demo to minimumReleaseAgeExclude"),
    );
}
