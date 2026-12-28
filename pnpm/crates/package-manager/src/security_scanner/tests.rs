use super::scanner_specifier;

#[test]
fn removes_credentials_and_query_parameters_but_keeps_git_revisions() {
    assert_eq!(
        scanner_specifier("git+https://user:secret@example.test/pkg?token=hidden#abc"),
        "git+https://example.test/pkg#abc",
    );
    assert_eq!(
        scanner_specifier("https://example.test/pkg?token=hidden"),
        "https://example.test/pkg",
    );
}

#[test]
fn scans_tarball_sources_without_requiring_download_integrity() {
    let lockfile = pnpm_lockfile::Lockfile::parse(
        "lockfileVersion: '9.0'
importers:
  .: {}
packages:
  'example@https://example.test/pkg.tgz':
    version: 1.0.0
    resolution: {tarball: 'https://user:secret@example.test/pkg.tgz?token=hidden'}
snapshots:
  'example@https://example.test/pkg.tgz': {}
",
        std::path::Path::new("pnpm-lock.yaml"),
    )
    .unwrap()
    .unwrap();
    let packages = super::scanner_packages(&lockfile, &pnpm_config::Config::default()).unwrap();
    assert_eq!(packages[0]["version"], "https://example.test/pkg.tgz");
    assert_eq!(packages[0]["tarball"], "https://example.test/pkg.tgz");
}
