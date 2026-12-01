use super::{
    BoundTarballDists,
    CanonicalPackageName,
    TarballDist,
};
use pnpr_storage::DocumentStamp;
use std::time::{
    Duration,
    SystemTime,
};

const FILENAME: &str = "foo-1.0.0.tgz";

fn foo() -> CanonicalPackageName {
    CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap()
}

fn stamp(size: u64) -> DocumentStamp {
    DocumentStamp { modified: SystemTime::UNIX_EPOCH + Duration::from_secs(1), size }
}

fn bound(stamp_size: u64, generation: u64) -> BoundTarballDists {
    let dists = BoundTarballDists::default();
    let dist = TarballDist {
        version: "1.0.0".to_owned(),
        route: pnpr_upstream::UpstreamTarballRoute::Archive,
        integrity: ssri::Integrity::from(b"foo"),
        unpacked_size: None,
    };
    dists.put(
        "npmjs".to_owned(),
        &foo(),
        FILENAME.to_owned(),
        stamp(stamp_size),
        generation,
        &dist,
    );
    dists
}

#[test]
fn a_binding_answers_while_its_packument_is_unchanged() {
    let dists = bound(1, 7);
    let dist = dists.get("npmjs", &foo(), FILENAME, stamp(1), 7);
    assert_eq!(dist.map(|dist| dist.version).as_deref(), Some("1.0.0"));
}

#[test]
fn a_rewritten_packument_or_invalidated_package_retires_the_binding() {
    let dists = bound(1, 7);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(2), 7)
            .is_none(),
    );
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1), 8)
            .is_none(),
    );
}

#[test]
fn a_binding_answers_only_its_namespace_and_filename() {
    let dists = bound(1, 7);
    assert!(
        dists
            .get("private", &foo(), FILENAME, stamp(1), 7)
            .is_none(),
    );
    assert!(
        dists
            .get("npmjs", &foo(), "foo-1.0.1.tgz", stamp(1), 7)
            .is_none(),
    );
}
