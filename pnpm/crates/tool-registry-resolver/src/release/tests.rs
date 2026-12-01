use super::{
    GITHUB_API_URL,
    GithubApi,
    Release,
    ReleaseAsset,
    status_help,
};
use pretty_assertions::assert_eq;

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
fn a_credential_is_never_read_for_another_address() {
    let api = GithubApi::new("http://127.0.0.1:1/", true);
    assert_eq!(api.url, "http://127.0.0.1:1");
    assert!(api.token.is_none());
    assert!(GithubApi::new(GITHUB_API_URL, false).token.is_none());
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
