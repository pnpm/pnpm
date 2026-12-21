use std::{
    collections::HashMap,
    sync::Arc,
};

use mockito::{
    Matcher,
    Server,
};
use pnpm_lockfile::LockfileResolution;
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    Resolver,
    WantedDependency,
};
use pretty_assertions::assert_eq;

use super::{
    host_asset_platform,
    sha256,
    tar_gz,
};
use crate::{
    GithubMirror,
    ToolRegistryResolver,
};

const AUTHORIZATION: &str = "Bearer mirror-token";

/// The mirror answers the API reads and the download. github.com is never
/// asked, and the lockfile still names it.
#[tokio::test]
async fn a_mirror_serves_the_release_while_the_lockfile_names_github() {
    let mut server = Server::new_async().await;
    let (goos, goarch) = host_asset_platform();
    let asset = format!("kit-{goos}-{goarch}.tar.gz");
    let download_path = format!("/acme/kit/releases/download/v2.0.0/{asset}");
    let archive = tar_gz("kit", &[("kit-cli", 0o755), ("kit-cli.exe", 0o755)]);
    let releases = serde_json::json!([{
        "tag_name": "v2.0.0",
        "published_at": "2026-02-15T00:00:00Z",
        "assets": [{
            "name": asset,
            "browser_download_url": format!("https://github.com{download_path}"),
            "digest": sha256(&archive),
        }],
    }]);
    let api = server
        .mock("GET", "/mirror/-/api/repos/acme/kit/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .match_header("authorization", AUTHORIZATION)
        .with_body(releases.to_string())
        .create_async()
        .await;
    let download = server
        .mock("GET", format!("/mirror{download_path}").as_str())
        .match_header("authorization", AUTHORIZATION)
        .with_body(archive)
        .create_async()
        .await;
    let base = format!("{}/mirror", server.url());
    let cached = Arc::new(std::sync::Mutex::new(Vec::new()));
    let nerf_dart = format!("{}/", base.trim_start_matches("http:"));
    let auth = AuthHeaders::from_map(HashMap::from([(nerf_dart, AUTHORIZATION.to_string())]));
    let resolver = ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_github_mirror(Some(GithubMirror::new(base.clone(), auth)))
    .with_download_cache({
        let cached = Arc::clone(&cached);
        move |url, _, _| {
            cached
                .lock()
                .unwrap()
                .push(url.to_string());
        }
    });
    let wanted = WantedDependency {
        alias: Some("kit-cli".to_string()),
        bare_specifier: Some("gh-release:acme/kit@^2".to_string()),
        ..WantedDependency::default()
    };
    let result = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap()
        .unwrap();
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    let urls: Vec<String> = variations.variants
        .into_iter()
        .map(|variant| match variant.resolution {
            LockfileResolution::Binary(binary) => binary.url,
            other => panic!("a variant is a binary resolution, not {other:?}"),
        })
        .collect();
    assert_eq!(urls, [format!("https://github.com{download_path}")]);
    api.assert_async().await;
    download.assert_async().await;
    assert_eq!(*cached.lock().unwrap(), [format!("{base}{download_path}")]);
}
