use super::{
    super::super::package_responses::TarballDist,
    BoundTarballDists,
};
use pnpr_package_name::CanonicalPackageName;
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

fn dist(version: &str) -> TarballDist {
    TarballDist {
        version: version.to_owned(),
        route: pnpr_upstream::UpstreamTarballRoute::Archive,
        integrity: ssri::Integrity::from(version.as_bytes()),
        unpacked_size: None,
        published: crate::server::release_age::PublishTime::Unread,
    }
}

fn bound(stamp_size: u64) -> BoundTarballDists {
    let dists = BoundTarballDists::default();
    dists.put(
        "npmjs".to_owned(),
        &foo(),
        FILENAME.to_owned(),
        stamp(stamp_size),
        &dist("1.0.0"),
        dists.epoch("npmjs", &foo()),
    );
    dists
}

fn version(dist: TarballDist) -> String {
    dist.version
}

#[test]
fn a_binding_answers_while_its_packument_is_unchanged() {
    let dists = bound(1);
    let found = dists.get("npmjs", &foo(), FILENAME, stamp(1));
    assert_eq!(found.map(version).as_deref(), Some("1.0.0"));
}

#[test]
fn a_rewritten_packument_retires_the_binding() {
    let dists = bound(1);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(2))
            .is_none(),
    );
}

#[test]
fn invalidating_the_package_retires_the_binding_even_under_the_same_stamp() {
    let dists = bound(1);
    dists.invalidate("npmjs".to_owned(), &foo());
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_none(),
    );
}

#[test]
fn a_read_that_overlapped_an_invalidation_stores_nothing() {
    let dists = BoundTarballDists::default();
    let epoch = dists.epoch("npmjs", &foo());
    dists.invalidate("npmjs".to_owned(), &foo());
    dists.put("npmjs".to_owned(), &foo(), FILENAME.to_owned(), stamp(1), &dist("1.0.0"), epoch);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_none(),
    );
}

#[test]
fn an_invalidation_of_an_unrelated_package_does_not_reject_a_read() {
    let dists = BoundTarballDists::default();
    let unrelated = (0..64)
        .map(|index| {
            CanonicalPackageName::parse(&format!("bar{index}"), pnpr_package_name::Ecosystem::Npm)
                .unwrap()
        })
        .find(|bar| {
            let before = dists.epoch("npmjs", &foo());
            dists.invalidate("npmjs".to_owned(), bar);
            dists.epoch("npmjs", &foo()) == before
        })
        .expect("a package on another invalidation stripe");
    let epoch = dists.epoch("npmjs", &foo());
    dists.invalidate("npmjs".to_owned(), &unrelated);
    dists.put("npmjs".to_owned(), &foo(), FILENAME.to_owned(), stamp(1), &dist("1.0.0"), epoch);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_some(),
    );
}

#[test]
fn bindings_of_one_packument_accumulate() {
    let dists = bound(1);
    dists.put(
        "npmjs".to_owned(),
        &foo(),
        "foo-1.0.1.tgz".to_owned(),
        stamp(1),
        &dist("1.0.1"),
        dists.epoch("npmjs", &foo()),
    );
    let older = dists.get("npmjs", &foo(), FILENAME, stamp(1));
    assert_eq!(older.map(version).as_deref(), Some("1.0.0"));
    let newer = dists.get("npmjs", &foo(), "foo-1.0.1.tgz", stamp(1));
    assert_eq!(newer.map(version).as_deref(), Some("1.0.1"));
}

#[test]
fn a_binding_under_a_newer_stamp_replaces_the_older_bindings() {
    let dists = bound(1);
    dists.put(
        "npmjs".to_owned(),
        &foo(),
        "foo-1.0.1.tgz".to_owned(),
        stamp(2),
        &dist("1.0.1"),
        dists.epoch("npmjs", &foo()),
    );
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(2))
            .is_none(),
    );
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_none(),
    );
}

#[test]
fn a_binding_answers_only_its_namespace_and_filename() {
    let dists = bound(1);
    assert!(
        dists
            .get("private", &foo(), FILENAME, stamp(1))
            .is_none(),
    );
    assert!(
        dists
            .get("npmjs", &foo(), "foo-1.0.1.tgz", stamp(1))
            .is_none(),
    );
}

#[test]
fn a_binding_stored_during_a_rewrite_is_dropped_with_its_guard() {
    let dists = BoundTarballDists::default();
    let rewrite = dists.invalidate_until_dropped("npmjs".to_owned(), &foo());
    let epoch = dists.epoch("npmjs", &foo());
    dists.put("npmjs".to_owned(), &foo(), FILENAME.to_owned(), stamp(1), &dist("1.0.0"), epoch);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_some(),
    );
    drop(rewrite);
    assert!(
        dists
            .get("npmjs", &foo(), FILENAME, stamp(1))
            .is_none(),
    );
}
