use super::{
    ReadYarnReleasesError,
    YarnRelease,
    asset_variants,
    releases_from_github,
    yarn_status_help,
};
use pnpm_github_releases::GithubApi;
use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
    PlatformSelector,
    select_platform_variant,
};
use pretty_assertions::assert_eq;

const RELEASES_URL: &str = "https://api.github.com/repos/yarnpkg/zpm/releases?per_page=100";

pub(crate) fn parse_releases(body: &str) -> Result<Vec<YarnRelease>, ReadYarnReleasesError> {
    let releases = GithubApi::parse_releases(RELEASES_URL, body)?;
    Ok(releases_from_github(releases))
}

/// Shaped like the `yarnpkg/zpm` release API's answer, down to the
/// target triples and `sha256:<hex>` digests it reports.
fn releases_body(extra_assets: &str) -> String {
    format!(
        r#"[
          {{
            "tag_name": "v6.0.0-rc.19",
            "assets": [
              {{
                "name": "yarn-aarch64-apple-darwin.zip",
                "browser_download_url": "https://github.com/yarnpkg/zpm/releases/download/v6.0.0-rc.19/yarn-aarch64-apple-darwin.zip",
                "digest": "sha256:3485e3aec467ec56d26e3b3fed027abe82138fafdb7d8ae4f068ec32f6fe40ad"
              }},
              {{
                "name": "yarn-x86_64-unknown-linux-musl.zip",
                "browser_download_url": "https://github.com/yarnpkg/zpm/releases/download/v6.0.0-rc.19/yarn-x86_64-unknown-linux-musl.zip",
                "digest": "sha256:d2fee036a3a79d224e73c1dc5af68742034ca40a2c2daf954ae7a6a7fbcde593"
              }}{extra_assets}
            ]
          }},
          {{
            "tag_name": "v6.0.0-rc.18",
            "assets": []
          }}
        ]"#,
    )
}

#[test]
fn a_rejected_credential_is_not_reported_as_an_anonymous_rate_limit() {
    assert!(yarn_status_help(401, true, None).contains("rejected the credential"));
    assert!(yarn_status_help(403, true, None).contains("authenticated request"));
    assert!(yarn_status_help(403, false, None).contains("rate-limits anonymous"));
    let not_found = yarn_status_help(404, false, None);
    assert!(not_found.contains("Yarn repository"), "{not_found}");
    assert!(!not_found.contains("aqua"), "{not_found}");
    assert!(!not_found.contains("reset"), "{not_found}");
}

#[test]
fn releases_are_read_with_the_v_prefix_stripped() {
    let releases = parse_releases(&releases_body("")).expect("parse the release list");
    assert_eq!(
        releases
            .iter()
            .map(|release| release.version.as_str())
            .collect::<Vec<_>>(),
        ["6.0.0-rc.19", "6.0.0-rc.18"],
    );
}

#[test]
fn archives_become_platform_variants_with_sri_integrities() {
    let releases = parse_releases(&releases_body("")).expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");

    let described: Vec<(String, String, Option<String>, String)> = variants
        .iter()
        .map(|variant| {
            let target = &variant.targets[0];
            let integrity = match &variant.resolution {
                LockfileResolution::Binary(binary) => binary.integrity.to_string(),
                other => panic!("expected a binary resolution, got {other:?}"),
            };
            (target.os.clone(), target.cpu.clone(), target.libc.clone(), integrity)
        })
        .collect();
    assert_eq!(
        described,
        [
            (
                "darwin".to_string(),
                "arm64".to_string(),
                None,
                "sha256-NIXjrsRn7FbSbjs/7QJ6voITj6/bfYrk8GjsMvb+QK0=".to_string(),
            ),
            (
                "linux".to_string(),
                "x64".to_string(),
                None,
                "sha256-0v7gNqOnnSJOc8HcWvaHQgNMpAosLa+VSuemp/vN5ZM=".to_string(),
            ),
        ],
    );
}

/// The URL of the archive a Linux host with `cpu` and `libc` installs.
fn installed_url(variants: &[PlatformAssetResolution], cpu: &str, libc: &str) -> Option<String> {
    let selector = PlatformSelector {
        os: "linux".to_string(),
        cpu: cpu.to_string(),
        libc: Some(libc.to_string()),
    };
    match &select_platform_variant(variants, &selector)?.resolution {
        LockfileResolution::Binary(binary) => Some(binary.url.clone()),
        other => panic!("expected a binary resolution, got {other:?}"),
    }
}

/// The download URL of the `yarn-<triple>.zip` archive in the fixture release.
fn asset_url(triple: &str) -> String {
    format!("https://github.com/yarnpkg/zpm/releases/download/v6.0.0-rc.19/yarn-{triple}.zip")
}

/// An extra fixture asset for `triple`, with a well-formed placeholder digest.
fn verifiable_asset(triple: &str) -> String {
    let url = asset_url(triple);
    let digest = "0".repeat(64);
    format!(
        r#",
              {{
                "name": "yarn-{triple}.zip",
                "browser_download_url": "{url}",
                "digest": "sha256:{digest}"
              }}"#,
    )
}

const MUSL_X64: &str = "x86_64-unknown-linux-musl";
const GLIBC_X64: &str = "x86_64-unknown-linux-gnu";

/// zpm's Linux archive is a static musl build, so it installs on glibc
/// and musl hosts alike.
#[test]
fn a_musl_only_archive_installs_on_glibc_and_musl_hosts() {
    let releases = parse_releases(&releases_body("")).expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");

    assert_eq!(
        installed_url(&variants, "x64", "glibc").as_deref(),
        Some(asset_url(MUSL_X64).as_str()),
    );
    assert_eq!(
        installed_url(&variants, "x64", "musl").as_deref(),
        Some(asset_url(MUSL_X64).as_str()),
    );
}

#[test]
fn a_glibc_archive_takes_glibc_hosts_from_the_musl_one() {
    let releases = parse_releases(&releases_body(&verifiable_asset(GLIBC_X64)))
        .expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");

    assert_eq!(
        installed_url(&variants, "x64", "glibc").as_deref(),
        Some(asset_url(GLIBC_X64).as_str()),
    );
    assert_eq!(
        installed_url(&variants, "x64", "musl").as_deref(),
        Some(asset_url(MUSL_X64).as_str()),
    );
}

/// A glibc archive for one CPU is no alternative for a host of another.
#[test]
fn a_glibc_archive_constrains_only_the_musl_archive_of_its_cpu() {
    let musl_arm64 = "aarch64-unknown-linux-musl";
    let extra_assets = format!("{}{}", verifiable_asset(GLIBC_X64), verifiable_asset(musl_arm64));
    let releases = parse_releases(&releases_body(&extra_assets)).expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");

    let musl_arm64_url = asset_url(musl_arm64);
    assert_eq!(
        installed_url(&variants, "arm64", "glibc").as_deref(),
        Some(musl_arm64_url.as_str()),
    );
    assert_eq!(installed_url(&variants, "arm64", "musl").as_deref(), Some(musl_arm64_url.as_str()));
}

/// A glibc build pnpm cannot verify is not a build to choose between, so
/// it must not push the musl archive out of reach of a glibc host.
#[test]
fn an_unverifiable_glibc_build_leaves_the_musl_archive_unconstrained() {
    let unsigned_glibc = r#",
              {
                "name": "yarn-x86_64-unknown-linux-gnu.zip",
                "browser_download_url": "https://github.com/yarnpkg/zpm/releases/download/v6.0.0-rc.19/yarn-x86_64-unknown-linux-gnu.zip",
                "digest": "md5:0123456789abcdef0123456789abcdef"
              }"#;
    let releases = parse_releases(&releases_body(unsigned_glibc)).expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");

    assert_eq!(
        installed_url(&variants, "x64", "glibc").as_deref(),
        Some(asset_url(MUSL_X64).as_str()),
    );
    assert_eq!(
        installed_url(&variants, "x64", "musl").as_deref(),
        Some(asset_url(MUSL_X64).as_str()),
    );
}

#[test]
fn an_asset_without_a_usable_digest_is_skipped() {
    let unsigned = r#",
              {
                "name": "yarn-i686-unknown-linux-musl.zip",
                "browser_download_url": "https://github.com/yarnpkg/zpm/releases/download/v6.0.0-rc.19/yarn-i686-unknown-linux-musl.zip",
                "digest": "md5:0123456789abcdef0123456789abcdef"
              }"#;
    let releases = parse_releases(&releases_body(unsigned)).expect("parse the release list");
    let variants = asset_variants(&releases[0]).expect("decode the archives");
    assert!(
        variants
            .iter()
            .all(|variant| variant.targets[0].cpu != "ia32"),
        "an archive pnpm cannot verify must not be installable",
    );
}

#[test]
fn a_release_without_archives_is_an_error() {
    let releases = parse_releases(&releases_body("")).expect("parse the release list");
    let error = asset_variants(&releases[1]).expect_err("a release with no assets cannot resolve");
    assert!(matches!(error, ReadYarnReleasesError::NoUsableAssets { .. }), "{error:?}");
}
