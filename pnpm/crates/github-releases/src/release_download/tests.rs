use super::{
    GITHUB_DOWNLOAD_URL,
    ReleaseDownload,
    ReleaseDownloadFallback,
};
use crate::{
    GitHubAuth,
    GithubApiError,
    SystemEnv,
};
use mockito::{
    Matcher,
    ServerGuard,
};
use pnpm_network::ThrottledClient;
use pretty_assertions::assert_eq;

fn parse(url: &str) -> Option<(String, String, String)> {
    ReleaseDownload::parse(GITHUB_DOWNLOAD_URL, url)
        .map(|file| (file.repository, file.tag, file.name))
}

#[test]
fn a_release_download_names_its_repository_tag_and_file() {
    let read = |repository: &str, tag: &str, name: &str| {
        Some((repository.to_string(), tag.to_string(), name.to_string()))
    };
    assert_eq!(
        parse("https://github.com/acme/tool/releases/download/v1.2.3/tool_Linux_x86_64.tar.gz"),
        read("acme/tool", "v1.2.3", "tool_Linux_x86_64.tar.gz"),
    );
    assert_eq!(
        parse("https://github.com/acme/tool/releases/download/cli/v1.2.3/tool.zip"),
        read("acme/tool", "cli/v1.2.3", "tool.zip"),
    );
    assert_eq!(
        parse("https://github.com/acme/tool/releases/download/v1.0.0%2Bbuild/tool%2Bextra.zip"),
        read("acme/tool", "v1.0.0+build", "tool+extra.zip"),
    );
    assert_eq!(
        parse("https://github.com/acme/tool/releases/download/cli%2Fv1.2.3/tool.zip"),
        read("acme/tool", "cli/v1.2.3", "tool.zip"),
    );
}

#[test]
fn another_address_is_not_a_release_download() {
    for url in [
        "https://github.com.example.com/acme/tool/releases/download/v1/tool",
        "https://example.com/acme/tool/releases/download/v1/tool",
        "http://github.com/acme/tool/releases/download/v1/tool",
        "https://github.com/acme/tool/archive/v1.tar.gz",
        "https://github.com/acme/releases/download/v1/tool",
        "https://github.com/acme/../releases/download/v1/tool",
        "https://github.com/acme/tool/extra/releases/download/v1/tool",
        "https://github.com/acme/tool/releases/download/v1/",
        "https://github.com/acme/tool/releases/download/v1/../../../other/tool",
        "https://github.com/acme/tool/releases/download/v1/%2e%2e/tool",
        "https://github.com/acme/tool/releases/download/v1/.%2E/tool",
        "https://github.com/acme/tool/releases/download/v1%2F..%2Fother/tool",
        "https://github.com/acme/tool/releases/download/tool",
        "https://github.com/acme/tool/releases/download/v1/tool?token=1",
    ] {
        assert_eq!(parse(url), None, "{url}");
    }
}

fn fallback(server: &ServerGuard) -> ReleaseDownloadFallback {
    ReleaseDownloadFallback::new::<SystemEnv>(GitHubAuth::Anonymous)
        .with_sources(&format!("{}/downloads", server.url()), &format!("{}/api", server.url()))
}

async fn mock_release(server: &mut ServerGuard) -> mockito::Mock {
    server
        .mock("GET", "/api/repos/acme/tool/releases/tags/v1.2.3")
        .with_body(
            r#"{"tag_name": "v1.2.3", "assets": [
                {"id": 7, "name": "other.zip"},
                {"id": 8, "name": "tool.zip"}
            ]}"#,
        )
        .create_async()
        .await
}

#[tokio::test]
async fn the_storage_address_is_where_the_api_redirects_a_request_for_the_bytes() {
    let mut server = mockito::Server::new_async().await;
    let release = mock_release(&mut server).await;
    let asset = server
        .mock("GET", "/api/repos/acme/tool/releases/assets/8")
        .match_header("accept", "application/octet-stream")
        .match_header("authorization", Matcher::Missing)
        .with_status(302)
        .with_header("location", "https://storage.example/tool.zip?signature=1")
        .create_async()
        .await;
    let fallback = fallback(&server);
    let url = format!("{}/downloads/acme/tool/releases/download/v1.2.3/tool.zip", server.url());

    assert_eq!(fallback.covers(&url).as_deref(), Some("tool.zip"));
    let storage_url = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap();

    assert_eq!(storage_url.as_deref(), Some("https://storage.example/tool.zip?signature=1"));
    release.assert_async().await;
    asset.assert_async().await;
}

#[tokio::test]
async fn a_file_the_release_no_longer_has_gets_no_storage_address() {
    let mut server = mockito::Server::new_async().await;
    mock_release(&mut server).await;
    let fallback = fallback(&server);
    let url = format!("{}/downloads/acme/tool/releases/download/v1.2.3/gone.zip", server.url());

    let storage_url = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap();

    assert_eq!(storage_url, None);
}

#[tokio::test]
async fn an_address_that_is_not_a_release_download_sends_no_request() {
    let mut server = mockito::Server::new_async().await;
    let any = server
        .mock("GET", Matcher::Any)
        .expect(0)
        .create_async()
        .await;
    let fallback = fallback(&server);
    let url = format!("{}/elsewhere/tool.zip", server.url());

    assert_eq!(fallback.covers(&url), None);
    let storage_url = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap();

    assert_eq!(storage_url, None);
    any.assert_async().await;
}

#[tokio::test]
async fn a_refused_request_is_an_error() {
    let mut server = mockito::Server::new_async().await;
    mock_release(&mut server).await;
    server
        .mock("GET", "/api/repos/acme/tool/releases/assets/8")
        .with_status(403)
        .create_async()
        .await;
    let fallback = fallback(&server);
    let url = format!("{}/downloads/acme/tool/releases/download/v1.2.3/tool.zip", server.url());

    let error = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap_err();

    assert!(matches!(error, GithubApiError::StatusNotOk { status: 403, .. }), "{error:?}");
}

#[test]
fn a_tag_is_escaped_once_and_keeps_its_slashes() {
    let file = |tag: &str| ReleaseDownload {
        repository: "acme/tool".to_string(),
        tag: tag.to_string(),
        name: "tool.zip".to_string(),
    };
    assert_eq!(file("cli/v1.2.3").tag_path(), "cli/v1.2.3");
    assert_eq!(file("v1.0.0+build").tag_path(), "v1.0.0%2Bbuild");
    assert_eq!(file("v1?x#y z").tag_path(), "v1%3Fx%23y%20z");
}

#[tokio::test]
async fn a_redirect_within_the_api_is_followed_to_the_storage_address() {
    let mut server = mockito::Server::new_async().await;
    mock_release(&mut server).await;
    server
        .mock("GET", "/api/repos/acme/tool/releases/assets/8")
        .with_status(301)
        .with_header("location", &format!("{}/api/repositories/1/releases/assets/8", server.url()))
        .create_async()
        .await;
    let moved = server
        .mock("GET", "/api/repositories/1/releases/assets/8")
        .match_header("accept", "application/octet-stream")
        .with_status(302)
        .with_header("location", "https://storage.example/tool.zip")
        .create_async()
        .await;
    let fallback = fallback(&server);
    let url = format!("{}/downloads/acme/tool/releases/download/v1.2.3/tool.zip", server.url());

    let storage_url = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap();

    assert_eq!(storage_url.as_deref(), Some("https://storage.example/tool.zip"));
    moved.assert_async().await;
}

#[tokio::test]
async fn an_api_that_keeps_redirecting_to_itself_gives_no_storage_address() {
    let mut server = mockito::Server::new_async().await;
    mock_release(&mut server).await;
    let asset_path = "/api/repos/acme/tool/releases/assets/8";
    let looping = server
        .mock("GET", asset_path)
        .with_status(301)
        .with_header("location", &format!("{}{asset_path}", server.url()))
        .expect(4)
        .create_async()
        .await;
    let fallback = fallback(&server);
    let url = format!("{}/downloads/acme/tool/releases/download/v1.2.3/tool.zip", server.url());

    let storage_url = fallback
        .storage_url(&ThrottledClient::default(), &url)
        .await
        .unwrap();

    assert_eq!(storage_url, None);
    looping.assert_async().await;
}
