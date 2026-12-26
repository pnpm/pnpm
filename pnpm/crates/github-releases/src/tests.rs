use super::{
    GITHUB_API_URL,
    GitHubAuth,
    GithubApi,
    Release,
    ReleaseAsset,
    status_help,
};
use pnpm_env_replace::EnvVar;
use pretty_assertions::assert_eq;

struct EnvWithBoth;
impl EnvVar for EnvWithBoth {
    fn var(name: &str) -> Option<String> {
        match name {
            "GH_TOKEN" => Some("gh-token".to_string()),
            "GITHUB_TOKEN" => Some("github-token".to_string()),
            _ => None,
        }
    }
}

struct EnvWithWhitespaceGhToken;
impl EnvVar for EnvWithWhitespaceGhToken {
    fn var(name: &str) -> Option<String> {
        match name {
            "GH_TOKEN" => Some("   ".to_string()),
            "GITHUB_TOKEN" => Some("  github-token\n".to_string()),
            _ => None,
        }
    }
}

struct EmptyEnv;
impl EnvVar for EmptyEnv {
    fn var(_name: &str) -> Option<String> {
        None
    }
}

struct BlankEnv;
impl EnvVar for BlankEnv {
    fn var(_name: &str) -> Option<String> {
        Some("  ".to_string())
    }
}

#[test]
fn a_release_reads_what_the_resolver_needs() {
    let body = r#"[{
        "tag_name": "v1.2.3",
        "published_at": "2026-01-02T03:04:05Z",
        "prerelease": true,
        "assets": [
            {"name": "tool.tar.gz", "browser_download_url": "https://example.com/tool.tar.gz", "digest": "sha256:ab"},
            {"name": "old.zip", "browser_download_url": "https://example.com/old.zip", "digest": null}
        ]
    }, {"tag_name": "v1.0.0"}]"#;
    let releases: Vec<Release> = serde_json::from_str(body).unwrap();
    assert_eq!(releases.len(), 2);
    assert_eq!(releases[0].tag, "v1.2.3");
    assert_eq!(
        releases[0]
            .published_time()
            .unwrap()
            .to_string(),
        "2026-01-02T03:04:05Z",
    );
    assert!(releases[0].prerelease);
    assert_eq!(
        releases[0].assets[0],
        ReleaseAsset {
            name: "tool.tar.gz".to_string(),
            url: "https://example.com/tool.tar.gz".to_string(),
            digest: Some("sha256:ab".to_string()),
        },
    );
    assert_eq!(releases[0].assets[1].digest, None);
    assert_eq!((releases[1].published_time(), releases[1].assets.len()), (None, 0));
}

#[test]
fn a_credential_is_never_read_for_another_address_or_anonymous_policy() {
    let other_host = GithubApi::new::<EnvWithBoth>("http://127.0.0.1:1/", GitHubAuth::FromEnv);
    assert_eq!(other_host.url, "http://127.0.0.1:1");
    assert!(other_host.token.is_none());

    let anonymous = GithubApi::new::<EnvWithBoth>(GITHUB_API_URL, GitHubAuth::Anonymous);
    assert!(anonymous.token.is_none());
}

#[test]
fn only_addresses_on_the_api_get_its_credential() {
    let api = GithubApi::new::<EnvWithBoth>(GITHUB_API_URL, GitHubAuth::FromEnv);
    for url in [
        "https://api.github.com",
        "https://api.github.com/repos/acme/tool/releases",
        "https://api.github.com?page=2",
        "https://api.github.com#top",
    ] {
        assert!(api.is_own_url(url), "{url}");
    }
    for url in [
        "https://api.github.com.example.org/repos",
        "https://api.github.com@example.org/repos",
        "https://api.github.com:8443/repos",
        "https://api.github.community/repos",
        "http://api.github.com/repos",
    ] {
        assert!(!api.is_own_url(url), "{url}");
    }
}

#[test]
fn gh_token_outranks_github_token_and_whitespace_is_ignored() {
    let both = GithubApi::new::<EnvWithBoth>(GITHUB_API_URL, GitHubAuth::FromEnv);
    assert_eq!(both.token.as_deref(), Some("gh-token"));

    let fallback = GithubApi::new::<EnvWithWhitespaceGhToken>(GITHUB_API_URL, GitHubAuth::FromEnv);
    assert_eq!(fallback.token.as_deref(), Some("github-token"));

    assert!(GithubApi::new::<EmptyEnv>(GITHUB_API_URL, GitHubAuth::FromEnv).token.is_none());
    assert!(GithubApi::new::<BlankEnv>(GITHUB_API_URL, GitHubAuth::FromEnv).token.is_none());
}

#[test]
fn from_strict_ssl_maps_tls_setting_to_auth_policy() {
    for (strict_ssl, expected_auth, expects_token) in [
        (Some(false), GitHubAuth::Anonymous, false),
        (Some(true), GitHubAuth::FromEnv, true),
        (None, GitHubAuth::FromEnv, true),
    ] {
        let auth = GitHubAuth::from_strict_ssl(strict_ssl);
        assert_eq!(auth, expected_auth, "strict_ssl={strict_ssl:?}");
        let api = GithubApi::new::<EnvWithBoth>(GITHUB_API_URL, auth);
        assert_eq!(api.token.is_some(), expects_token, "strict_ssl={strict_ssl:?}");
    }
}

#[test]
fn the_help_follows_the_request_that_was_made() {
    let reset = jiff::Timestamp::from_second(1_800_000_000).ok();
    let anonymous = status_help(403, false, reset);
    assert!(anonymous.contains("60 an hour"), "{anonymous}");
    assert!(anonymous.contains("resets at 2027-01-15T08:00:00Z"), "{anonymous}");
    assert!(status_help(403, true, None).contains("authenticated request"));
    assert!(status_help(401, true, None).contains("rejected the credential"));
    assert!(status_help(404, false, None).contains("no such file or release"));
}

#[test]
fn tags_parse_as_undated_releases_without_assets() {
    let body = r#"[
        {"name": "go1.24.0", "commit": {"sha": "abc"}},
        {"name": "go1.23.12"}
    ]"#;
    let tags = GithubApi::parse_tags("https://example.invalid/tags", body).unwrap();
    dbg!(&tags);
    assert_eq!(
        tags,
        vec![
            Release {
                tag: "go1.24.0".to_string(),
                published_at: None,
                prerelease: false,
                draft: false,
                assets: Vec::new(),
            },
            Release {
                tag: "go1.23.12".to_string(),
                published_at: None,
                prerelease: false,
                draft: false,
                assets: Vec::new(),
            },
        ],
    );
}

#[test]
fn tag_ref_matches_only_the_exact_tag_reference() {
    let url = "https://example.invalid/git/ref/tags/go1.23.12";
    let exact =
        GithubApi::parse_tag_ref(url, r#"{"ref": "refs/tags/go1.23.12"}"#, "go1.23.12").unwrap();
    assert_eq!(exact.map(|release| release.tag), Some("go1.23.12".to_string()));

    let multiple = GithubApi::parse_tag_ref(
        url,
        r#"[{"ref": "refs/tags/go1.23.120"}, {"ref": "refs/tags/go1.23.12"}]"#,
        "go1.23.12",
    )
    .unwrap();
    assert_eq!(multiple.map(|release| release.tag), Some("go1.23.12".to_string()));

    let prefix_only =
        GithubApi::parse_tag_ref(url, r#"[{"ref": "refs/tags/go1.23.120"}]"#, "go1.23.12").unwrap();
    assert_eq!(prefix_only, None);

    let branch_ref =
        GithubApi::parse_tag_ref(url, r#"{"ref": "refs/heads/go1.23.12"}"#, "go1.23.12").unwrap();
    assert_eq!(branch_ref, None);

    assert!(GithubApi::parse_tag_ref(url, "not json", "go1.23.12").is_err());
}
