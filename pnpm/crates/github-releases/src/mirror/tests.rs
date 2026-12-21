use std::collections::HashMap;

use pnpm_network::AuthHeaders;

use super::GithubMirror;

#[test]
fn only_release_downloads_from_github_are_read_from_the_mirror() {
    let mirror = GithubMirror::new(
        "https://pnpr.example.com/files/~releases/".to_string(),
        AuthHeaders::default(),
    );
    assert_eq!(
        mirror.download_url("https://github.com/acme/tool/releases/download/v1.0.0/tool.tar.gz"),
        "https://pnpr.example.com/files/~releases/acme/tool/releases/download/v1.0.0/tool.tar.gz",
    );
    for url in [
        "https://github.com/acme/tool/releases/download/v1.0.0/..",
        "https://github.com/acme/tool/releases/download/v1.0.0/%2e%2e",
        "https://github.com/acme/tool/releases/download/v1.0.0/a%2Fb",
        "https://github.com/acme/tool/releases/download/v1.0.0/a%5Cb",
        "https://github.com/acme/tool/releases/download/v1.0.0/.",
        "https://github.com/acme/tool/archive/v1.0.0.tar.gz",
        "https://github.com.evil.example/acme/tool/releases/download/v1.0.0/tool.tar.gz",
        "https://github.com.example/tool/releases/download/v1.0.0/tool.tar.gz",
        "https://github.comacme/tool/releases/download/v1.0.0/tool.tar.gz",
        "https://example.com/acme/tool/releases/download/v1.0.0/tool.tar.gz",
    ] {
        assert_eq!(mirror.download_url(url), url);
    }
    assert_eq!(mirror.api().url, "https://pnpr.example.com/files/~releases/-/api");
    assert_eq!(
        mirror.raw_url("aquaproj/aqua-registry"),
        "https://pnpr.example.com/files/~releases/aquaproj/aqua-registry/raw",
    );
}

#[test]
fn a_credential_reaches_a_mirror_only_over_tls_or_loopback() {
    let auth = AuthHeaders::from_map(HashMap::from([
        ("//mirror.example.com/".to_string(), "Bearer token".to_string()),
        ("//127.0.0.1:4873/".to_string(), "Bearer local".to_string()),
    ]));
    let mirror = GithubMirror::new("https://mirror.example.com".to_string(), auth);
    assert_eq!(
        mirror.authorization("https://mirror.example.com/x").as_deref(),
        Some("Bearer token"),
    );
    assert_eq!(mirror.authorization("http://mirror.example.com/x"), None);
    assert_eq!(mirror.authorization("http://127.0.0.1:4873/x").as_deref(), Some("Bearer local"));
}

#[test]
fn userinfo_in_the_mirror_url_is_dropped_off_plain_http() {
    let download = "https://github.com/acme/tool/releases/download/v1.0.0/tool.tar.gz";
    let mirror = GithubMirror::new(
        "http://user:pass@mirror.example.com/".to_string(),
        AuthHeaders::default(),
    );
    assert_eq!(mirror.api().url, "http://mirror.example.com/-/api");
    assert_eq!(
        mirror.download_url(download),
        "http://mirror.example.com/acme/tool/releases/download/v1.0.0/tool.tar.gz",
    );
    assert_eq!(
        super::mirrored_download_url(Some("http://user:pass@mirror.example.com"), download),
        "http://mirror.example.com/acme/tool/releases/download/v1.0.0/tool.tar.gz",
    );
    let spaced = "https://github.com/acme/tool/releases/download/v1.0.0/tool café.tar.gz";
    assert_eq!(
        mirror.download_url(spaced),
        super::mirrored_download_url(Some("http://user:pass@mirror.example.com"), spaced),
    );
    let mirror = GithubMirror::new(
        "https://user:pass@mirror.example.com".to_string(),
        AuthHeaders::default(),
    );
    assert_eq!(mirror.api().url, "https://user:pass@mirror.example.com/-/api");
}
