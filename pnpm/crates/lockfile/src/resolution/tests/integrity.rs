use super::{
    super::{
        GitResolution,
        LockfileFormError,
        LockfileResolution,
        RegistryResolution,
        TarballResolution,
        TarballRevision,
        is_on_revision_tarball_route,
        is_revision_registry_tarball_url,
        revision_registry_tarball_url,
    },
    REVISION_SHA512,
    integrity,
    render_resolution,
    undeclared_form,
};
use pretty_assertions::assert_eq;
use text_block_macros::text_block;

/// An `integrity: ''` entry (what an edited lockfile carries when the hash
/// is emptied instead of deleted) parses into an SRI with zero hashes. It
/// pins nothing, so `checkable_integrity` reports it as absent while the raw
/// accessor still shows what the lockfile said.
#[test]
fn empty_integrity_string_is_not_checkable() {
    let yaml = text_block! {
        "tarball: https://registry.example/p/-/p-1.0.0.tgz"
        "integrity: ''"
    };
    let received: LockfileResolution = serde_saphyr::from_str(yaml).unwrap();
    dbg!(&received);
    assert!(received.integrity().is_some());
    assert!(received.checkable_integrity().is_none());
}

#[test]
fn deserialize_git_resolution_with_integrity() {
    let yaml = text_block! {
        "type: git"
        "repo: https://github.com/ksxnodemodules/ts-pipe-compose.git"
        "commit: e63c09e460269b0c535e4c34debf69bb91d57b22"
        "integrity: sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg=="
    };
    let received: LockfileResolution = serde_saphyr::from_str(yaml).unwrap();
    dbg!(&received);
    let expected = LockfileResolution::Git(GitResolution {
        repo: "https://github.com/ksxnodemodules/ts-pipe-compose.git".to_string(),
        commit: "e63c09e460269b0c535e4c34debf69bb91d57b22".to_string(),
        integrity: None,
        path: None,
    });
    assert_eq!(received, expected);
    assert!(received.integrity().is_none());
}

/// The value is discarded, so a hash pnpm's own reader tolerates must not
/// become a parse error here.
#[test]
fn deserialize_git_resolution_with_a_malformed_integrity() {
    let yaml = text_block! {
        "type: git"
        "repo: https://github.com/ksxnodemodules/ts-pipe-compose.git"
        "commit: e63c09e460269b0c535e4c34debf69bb91d57b22"
        "integrity: not-a-real-hash"
    };
    let received: LockfileResolution = serde_saphyr::from_str(yaml).unwrap();
    dbg!(&received);
    let LockfileResolution::Git(git) = &received else { panic!("expected a git resolution") };
    assert_eq!(git.integrity, None, "the malformed hash must not survive the read");
}

/// Writing the hash back would keep advertising a check nothing performs,
/// so it leaves on the next write.
#[test]
fn serialize_git_resolution_drops_the_integrity() {
    let resolution = LockfileResolution::Git(GitResolution {
        repo: "https://github.com/ksxnodemodules/ts-pipe-compose.git".to_string(),
        commit: "e63c09e460269b0c535e4c34debf69bb91d57b22".to_string(),
        integrity: Some(
            "sha512-gf6ZldcfCDyNXPRiW3lQjEP1Z9rrUM/4Cn7BZbv3SdTA82zxWRP8OmLwvGR974uuENhGCFgFdN11z3n1Ofpprg=="
                .to_string(),
        ),
        path: None,
    });
    let received = render_resolution(&resolution);
    eprintln!("RECEIVED:\n{received}");
    let expected = "resolution: {commit: e63c09e460269b0c535e4c34debf69bb91d57b22, repo: https://github.com/ksxnodemodules/ts-pipe-compose.git, type: git}";
    assert_eq!(received, super::expected_resolution(expected));
}

#[test]
fn revision_tarball_url_is_relative_to_the_declared_registry() {
    let registry = "https://registry.example.test/npm/private";
    let rev = TarballRevision::try_from(3).unwrap();
    let expected = format!("{registry}/foo@1.0.0+r3");
    assert_eq!(
        revision_registry_tarball_url("foo", "1.0.0", rev, registry),
        Some(expected.clone()),
    );
    assert!(is_revision_registry_tarball_url(&expected, "foo", "1.0.0", rev, registry));
    assert!(!is_revision_registry_tarball_url(
        &format!("{expected}?token=untrusted"),
        "foo",
        "1.0.0",
        rev,
        registry,
    ));
    assert!(!is_revision_registry_tarball_url(
        "https://registry.example.test/npm/private/foo/-/foo-1.0.0.tgz",
        "foo",
        "1.0.0",
        rev,
        registry,
    ));
    assert!(!is_revision_registry_tarball_url(
        "https://registry.example.test/npm/private/evil/../foo@1.0.0+r3",
        "foo",
        "1.0.0",
        rev,
        registry,
    ));
    assert!(is_on_revision_tarball_route(&expected, registry));
    assert!(!is_on_revision_tarball_route(
        "https://registry.example.test/npm/private/foo@1.0.0+20130313",
        registry,
    ));
}

#[test]
fn to_lockfile_form_always_compacts_a_revision_resolution() {
    let registry = "https://registry.example.test/npm/private/";
    let revision = TarballRevision::try_from(3).unwrap();
    let tarball = revision_registry_tarball_url("foo", "1.0.0", revision, registry)
        .expect("valid revision url");
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball,
        integrity: Some(integrity(REVISION_SHA512)),
        revision: Some(revision),
        git_hosted: None,
        path: None,
    });
    assert_eq!(
        resolution
            .to_lockfile_form("foo", "1.0.0", undeclared_form(registry, true))
            .unwrap(),
        LockfileResolution::Registry(RegistryResolution {
            integrity: integrity(REVISION_SHA512),
            revision: Some(revision),
        }),
    );
}

#[test]
fn to_lockfile_form_compacts_revision_zero() {
    let registry = "https://registry.example.test/npm/private/";
    let revision = TarballRevision::try_from(0).unwrap();
    let tarball = revision_registry_tarball_url("foo", "1.0.0", revision, registry)
        .expect("valid revision url");
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball,
        integrity: Some(integrity(REVISION_SHA512)),
        revision: Some(revision),
        git_hosted: None,
        path: None,
    });
    assert_eq!(
        resolution
            .to_lockfile_form("foo", "1.0.0", undeclared_form(registry, false))
            .unwrap(),
        LockfileResolution::Registry(RegistryResolution {
            integrity: integrity(REVISION_SHA512),
            revision: Some(revision),
        }),
    );
}

#[test]
fn to_lockfile_form_keeps_a_revision_url_without_a_revision() {
    let registry = "https://registry.example.test/npm/private/";
    let tarball = revision_registry_tarball_url(
        "foo",
        "1.0.0",
        TarballRevision::try_from(0).unwrap(),
        registry,
    )
    .expect("valid revision url");
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball,
        integrity: Some(integrity(REVISION_SHA512)),
        revision: None,
        git_hosted: None,
        path: None,
    });

    assert_eq!(
        resolution
            .to_lockfile_form("foo", "1.0.0", undeclared_form(registry, false))
            .unwrap(),
        resolution,
    );
}

#[test]
fn to_lockfile_form_rejects_a_revision_without_integrity() {
    let resolution = LockfileResolution::Tarball(TarballResolution {
        tarball: "https://registry.example.test/foo@1.0.0+r3".to_string(),
        integrity: None,
        revision: Some(TarballRevision::try_from(3).unwrap()),
        git_hosted: None,
        path: None,
    });

    assert!(matches!(
        resolution.to_lockfile_form(
            "foo",
            "1.0.0",
            undeclared_form("https://registry.example.test/", false),
        ),
        Err(LockfileFormError::RevisionWithoutIntegrity),
    ));
}
