use pnpm_network::AuthHeaders;

use super::GithubMirror;

#[test]
fn only_release_downloads_from_github_are_read_from_the_mirror() {
    let mirror =
        GithubMirror::new("https://pnpr.example.com/files/~releases/", AuthHeaders::default());
    assert_eq!(
        mirror.download_url("https://github.com/acme/tool/releases/download/v1.0.0/tool.tar.gz"),
        "https://pnpr.example.com/files/~releases/acme/tool/releases/download/v1.0.0/tool.tar.gz",
    );
    for url in [
        "https://github.com/acme/tool/archive/v1.0.0.tar.gz",
        "https://github.com.evil.example/acme/tool/releases/download/v1.0.0/tool.tar.gz",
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
