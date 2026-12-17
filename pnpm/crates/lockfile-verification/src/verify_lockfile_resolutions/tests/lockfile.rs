use super::{
    Arc,
    CapturingVerifier,
    Mutex,
    ResolutionVerifier,
    SINGLE_PKG_LOCKFILE,
    SilentReporter,
    TWO_PKG_LOCKFILE,
    VerifyError,
    VerifyLockfileResolutionsOptions,
    parse,
    verify_lockfile_resolutions,
};

#[tokio::test]
async fn same_name_and_version_with_different_resolutions_are_both_verified() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

packages:

  react@17.0.2(peer@1.0.0):
    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}

  react@17.0.2(peer@2.0.0):
    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}
",
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let verifier: Arc<dyn ResolutionVerifier> =
        Arc::new(CapturingVerifier { seen: Arc::clone(&seen), policy: serde_json::Map::new() });

    verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[verifier],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect("both resolutions verify");

    let resolutions = seen.lock().expect("seen lock");
    assert_eq!(resolutions.len(), 2);
    assert_ne!(resolutions[0], resolutions[1]);
}

#[tokio::test]
async fn verifier_receives_the_lockfile_resolution_verbatim() {
    let lockfile = parse(SINGLE_PKG_LOCKFILE);
    let expected = lockfile.packages
        .as_ref()
        .expect("packages")
        .values()
        .next()
        .expect("package")
        .resolution
        .clone();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let verifier: Arc<dyn ResolutionVerifier> =
        Arc::new(CapturingVerifier { seen: Arc::clone(&seen), policy: serde_json::Map::new() });

    verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[verifier],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect("resolution verifies");

    assert_eq!(*seen.lock().expect("seen lock"), vec![expected]);
}

#[tokio::test]
async fn rejects_registry_style_key_backed_by_git_resolution_even_with_no_verifiers() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      acme:
        specifier: ^1.0.0
        version: 1.0.0

packages:

  acme@1.0.0:
    resolution: {type: git, repo: https://example.com/acme.git, commit: 0123456789abcdef0123456789abcdef01234567}

snapshots:

  acme@1.0.0: {}
",
    );
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("registry-style key with a git resolution must be rejected");
    let VerifyError::ResolutionShapeMismatch { count, breakdown } = err else {
        panic!("expected ResolutionShapeMismatch, got {err:?}");
    };
    assert_eq!(count, 1);
    assert!(breakdown.contains("acme@1.0.0"), "breakdown: {breakdown}");
}

#[tokio::test]
async fn rejects_registry_style_key_with_empty_variations_resolution() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      acme:
        specifier: ^1.0.0
        version: 1.0.0

packages:

  acme@1.0.0:
    resolution: {type: variations, variants: []}

snapshots:

  acme@1.0.0: {}
",
    );
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("registry-style key with an empty variations resolution must be rejected");
    let VerifyError::ResolutionShapeMismatch { count, breakdown } = err else {
        panic!("expected ResolutionShapeMismatch, got {err:?}");
    };
    assert_eq!(count, 1);
    assert!(breakdown.contains("acme@1.0.0"), "breakdown: {breakdown}");
}

#[tokio::test]
async fn rejects_crate_key_with_git_hosted_tarball_resolution() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    devDependencies:
      acme:
        specifier: crate:acme@1
        version: crate:1.0.0

packages:

  acme@crate:1.0.0:
    resolution: {tarball: https://codeload.github.com/acme/acme/tar.gz/0123456789abcdef0123456789abcdef01234567}

snapshots:

  acme@crate:1.0.0: {}
",
    );
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("a crate key with a tarball resolution must be rejected");
    let VerifyError::ResolutionShapeMismatch { count, breakdown } = err else {
        panic!("expected ResolutionShapeMismatch, got {err:?}");
    };
    assert_eq!(count, 1);
    assert!(breakdown.contains("a crate dependency path"), "breakdown: {breakdown}");
}

#[tokio::test]
async fn rejects_crate_resolution_under_a_non_crate_key() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

packages:

  acme@https://example.com/acme.tgz:
    resolution: {integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: crate}

snapshots:

  acme@https://example.com/acme.tgz: {}
",
    );
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("a crate resolution under a URL key must be rejected");
    let VerifyError::ResolutionShapeMismatch { breakdown, .. } = err else {
        panic!("expected ResolutionShapeMismatch, got {err:?}");
    };
    assert!(breakdown.contains("a crate resolution backs"), "breakdown: {breakdown}");
}

#[tokio::test]
async fn rejects_pypi_key_and_pypi_resolution_that_do_not_come_together() {
    let key_alone = "lockfileVersion: '9.0'

importers:

  .:
    devDependencies:
      acme:
        specifier: pypi:acme
        version: pypi:1.0

packages:

  acme@pypi:1.0:
    resolution: {tarball: https://codeload.github.com/acme/acme/tar.gz/0123456789abcdef0123456789abcdef01234567}

snapshots:

  acme@pypi:1.0: {}
";
    let wheel = "{integrity: sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=, type: pypi, url: https://files.example.test/acme-1.0-py3-none-any.whl}";
    let resolution_alone = format!(
        "lockfileVersion: '9.0'

packages:

  acme@https://example.com/acme.tgz:
    resolution: {wheel}

snapshots:

  acme@https://example.com/acme.tgz: {{}}
",
    );
    let variant_alone = format!(
        "lockfileVersion: '9.0'

packages:

  acme@https://example.com/acme.tgz:
    resolution:
      type: variations
      variants:
        - resolution: {wheel}
          targets: []

snapshots:

  acme@https://example.com/acme.tgz: {{}}
",
    );
    for (lockfile, reason) in [
        (key_alone, "a pypi dependency path is backed by a non-pypi resolution"),
        (resolution_alone.as_str(), "a pypi resolution backs a non-pypi dependency path"),
        (variant_alone.as_str(), "a pypi resolution backs a non-pypi dependency path"),
    ] {
        let err = verify_lockfile_resolutions::<SilentReporter>(
            &parse(lockfile),
            &[],
            &VerifyLockfileResolutionsOptions::default(),
        )
        .await
        .expect_err("a pypi key and a pypi resolution only come together");
        let VerifyError::ResolutionShapeMismatch { breakdown, .. } = err else {
            panic!("expected ResolutionShapeMismatch, got {err:?}");
        };
        assert!(breakdown.contains(reason), "breakdown: {breakdown}");
    }
}

#[tokio::test]
async fn accepts_artifact_keys_with_non_registry_resolutions() {
    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      acme:
        specifier: github:org/acme
        version: git+https://example.com/acme.git#0123456789abcdef0123456789abcdef01234567

packages:

  acme@git+https://example.com/acme.git#0123456789abcdef0123456789abcdef01234567:
    resolution: {type: git, repo: https://example.com/acme.git, commit: 0123456789abcdef0123456789abcdef01234567}
    version: 1.0.0

snapshots:

  acme@git+https://example.com/acme.git#0123456789abcdef0123456789abcdef01234567: {}
",
    );
    verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect("artifact-keyed git entry passes the structural gate");
}

#[tokio::test]
async fn rejects_invalid_importer_alias_even_with_no_verifiers() {
    for alias in ["../../../escape", "@scope/../../escape", ".bin", ".pnpm", "node_modules"] {
        let yaml = format!(
            "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      '{alias}':\n        specifier: ^1.0.0\n        version: 1.0.0\n\npackages:\n\n  real@1.0.0:\n    resolution: {{integrity: sha512-deadbeef}}\n\nsnapshots:\n\n  real@1.0.0: {{}}\n",
        );
        let lockfile = parse(&yaml);
        let err = verify_lockfile_resolutions::<SilentReporter>(
            &lockfile,
            &[],
            &VerifyLockfileResolutionsOptions::default(),
        )
        .await
        .expect_err("invalid importer alias must be rejected");
        let VerifyError::InvalidDependencyAlias { count, breakdown } = err else {
            panic!("expected InvalidDependencyAlias for {alias:?}, got {err:?}");
        };
        assert_eq!(count, 1);
        assert!(breakdown.contains(alias), "breakdown {breakdown:?} should mention {alias:?}");
    }
}

#[test]
fn verify_lockfile_dependency_names_rejects_a_packages_less_lockfile() {
    // A lockfile with only `link:` deps has no `packages:` section, so
    // the resolution fan-out short-circuits, but the offline name check
    // must still reject a traversal importer alias.
    let lockfile = parse(
        "lockfileVersion: '9.0'

importers:

  .:
    dependencies:
      '../../escaped-link':
        specifier: link:./local
        version: link:local
",
    );
    assert!(lockfile.packages.is_none(), "fixture must have no packages section");
    let err = super::super::verify_lockfile_dependency_names(&lockfile)
        .expect_err("a traversal alias in a packages-less lockfile must be rejected");
    assert!(matches!(err, VerifyError::InvalidDependencyAlias { .. }), "got {err:?}");
}

#[test]
fn verify_lockfile_dependency_names_accepts_a_clean_lockfile() {
    super::super::verify_lockfile_dependency_names(&parse(TWO_PKG_LOCKFILE))
        .expect("a lockfile with valid names must pass");
}

#[test]
fn verify_lockfile_importer_snapshot_links_rejects_a_missing_snapshot() {
    let lockfile = parse(
        "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      acme:\n        specifier: ^1.0.0\n        version: 1.0.0\n\npackages:\n\n  acme@1.0.0:\n    resolution: {integrity: sha512-deadbeef}\n",
    );
    let err = super::super::verify_lockfile_importer_snapshot_links(&lockfile)
        .expect_err("an importer reference with no snapshot must be rejected");
    let VerifyError::MissingDependency { dep_path } = err else {
        panic!("expected MissingDependency, got {err:?}");
    };
    assert_eq!(dep_path, "acme@1.0.0");
}

#[test]
fn verify_lockfile_importer_snapshot_links_accepts_a_clean_lockfile() {
    super::super::verify_lockfile_importer_snapshot_links(&parse(TWO_PKG_LOCKFILE))
        .expect("a lockfile whose references all resolve must pass");
}

#[tokio::test]
async fn verify_lockfile_resolutions_rejects_missing_snapshot_even_when_packages_absent() {
    let lockfile = parse(
        "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      acme:\n        specifier: ^1.0.0\n        version: 1.0.0\n",
    );
    assert!(lockfile.packages.is_none(), "fixture must have no packages section");
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions::default(),
    )
    .await
    .expect_err("missing snapshot must be rejected even with no packages section");
    let VerifyError::MissingDependency { dep_path } = err else {
        panic!("expected MissingDependency, got {err:?}");
    };
    assert_eq!(dep_path, "acme@1.0.0");
}

#[tokio::test]
async fn a_repairing_run_verifies_the_packages_of_a_lockfile_with_a_missing_snapshot() {
    let lockfile = parse(
        "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      acme:\n        specifier: ^1.0.0\n        version: 1.0.0\n\npackages:\n\n  acme@1.0.0:\n    resolution: {integrity: sha512-deadbeef}\n",
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let verifier: Arc<dyn ResolutionVerifier> =
        Arc::new(CapturingVerifier { seen: Arc::clone(&seen), policy: serde_json::Map::new() });

    verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[verifier],
        &VerifyLockfileResolutionsOptions { repairs_lockfile: true, ..Default::default() },
    )
    .await
    .expect("the repair re-resolves the missing snapshot");

    assert_eq!(seen.lock().expect("seen lock").len(), 1);
}

#[tokio::test]
async fn a_repairing_run_still_rejects_an_invalid_dependency_name() {
    let lockfile = parse(
        "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      '../escaped':\n        specifier: ^1.0.0\n        version: 1.0.0\n",
    );
    let err = verify_lockfile_resolutions::<SilentReporter>(
        &lockfile,
        &[],
        &VerifyLockfileResolutionsOptions { repairs_lockfile: true, ..Default::default() },
    )
    .await
    .expect_err("a traversal alias must be rejected");
    assert!(matches!(err, VerifyError::InvalidDependencyAlias { .. }), "got {err:?}");
}
