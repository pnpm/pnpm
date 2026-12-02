//! A `gh-release:` tool whose repository `ghReleaseTools` describes.

use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    sync::Arc,
};

use mockito::{
    Matcher,
    Server,
    ServerGuard,
};
use pnpm_lockfile::{
    BinarySpec,
    LockfileResolution,
    PlatformAssetResolution,
    VariationsResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    ReleaseToolEntry,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pretty_assertions::assert_eq;

use super::{
    host_asset_platform,
    serve,
    serve_programs,
    sha256,
    tar_gz,
};
use crate::ToolRegistryResolver;

fn resolver(server: &ServerGuard, entry: serde_json::Value) -> ToolRegistryResolver {
    let entry: ReleaseToolEntry = serde_json::from_value(entry).unwrap();
    ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &format!("{}/registry", server.url()))
    .with_release_tools(BTreeMap::from([("acme/kit".to_string(), entry)]))
}

fn wanted() -> WantedDependency {
    WantedDependency {
        alias: Some("kit-cli".to_string()),
        bare_specifier: Some("gh-release:acme/kit@^2".to_string()),
        ..WantedDependency::default()
    }
}

async fn resolve(server: &ServerGuard, entry: serde_json::Value) -> Result<ResolveResult, String> {
    resolver(server, entry)
        .resolve(&wanted(), &ResolveOptions::default())
        .await
        .map(Option::unwrap)
        .map_err(|error| error.to_string())
}

fn variants(result: ResolveResult) -> Vec<PlatformAssetResolution> {
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    variations.variants
}

/// The file name of each variant's download, with the platforms it is for
/// and its commands.
fn downloads(result: ResolveResult) -> Vec<(String, Vec<String>, BTreeMap<String, String>)> {
    variants(result)
        .into_iter()
        .map(|variant| {
            let LockfileResolution::Binary(binary) = variant.resolution else {
                panic!("a variant is a binary resolution");
            };
            let BinarySpec::Map(commands) = binary.bin else {
                panic!("a tool names its commands");
            };
            let file_name = binary.url
                .rsplit('/')
                .next()
                .unwrap()
                .to_string();
            let platforms = variant.targets
                .iter()
                .filter(|target| target.libc.is_none())
                .map(|target| format!("{}-{}", target.os, target.cpu))
                .collect();
            (file_name, platforms, commands)
        })
        .collect()
}

#[tokio::test]
async fn a_named_asset_settles_a_platform_with_several_assets() {
    let mut server = Server::new_async().await;
    serve_programs(&mut server, host_asset_platform()).await;
    let entry = serde_json::json!({"asset": "kit-{{.OS}}-{{.Arch}}"});
    let result = resolve(&server, entry).await.unwrap();
    let file_names: BTreeSet<String> = downloads(result)
        .into_iter()
        .map(|(file_name, _, _)| file_name)
        .collect();
    let expected = [
        "kit-darwin-amd64",
        "kit-darwin-arm64",
        "kit-linux-amd64",
        "kit-linux-arm64",
        "kit-windows-amd64.exe",
        "kit-windows-arm64.exe",
    ];
    assert_eq!(file_names, expected.map(str::to_string).into());
}

#[tokio::test]
async fn an_override_names_the_asset_of_the_platforms_it_is_for() {
    let mut server = Server::new_async().await;
    serve(
        &mut server,
        vec![("kit-linux-amd64", b"x".to_vec(), None), ("kit-windows.exe", b"y".to_vec(), None)],
    )
    .await;
    let entry = serde_json::json!({
        "overrides": [{"goos": "windows", "asset": "kit-windows.exe"}],
    });
    let mut found = downloads(resolve(&server, entry).await.unwrap());
    found.sort();
    let commands = |path: &str| BTreeMap::from([("kit-cli".to_string(), path.to_string())]);
    assert_eq!(
        found,
        [
            ("kit-linux-amd64".to_string(), vec!["linux-x64".to_string()], commands("kit-cli")),
            (
                "kit-windows.exe".to_string(),
                vec!["win32-x64".to_string(), "win32-arm64".to_string()],
                commands("kit-cli.exe"),
            ),
        ],
    );
}

/// The asset has no extension to read the format from.
#[tokio::test]
async fn a_declared_format_applies_to_an_asset_found_by_name() {
    let mut server = Server::new_async().await;
    let archive = tar_gz("kit", &[("kit-cli", 0o755)]);
    serve(&mut server, vec![("kit-linux-amd64", archive, None)]).await;
    let entry = serde_json::json!({"format": "tar.gz"});
    let variants = variants(resolve(&server, entry).await.unwrap());
    let LockfileResolution::Binary(binary) = &variants[0].resolution else {
        panic!("a variant is a binary resolution");
    };
    assert_eq!(binary.archive, pnpm_lockfile::BinaryArchive::Tarball);
    assert_eq!(binary.bin, BinarySpec::Map([("kit-cli".into(), "kit-cli".into())].into()));
}

/// Its name has no platform words to find it by, and no extension.
#[tokio::test]
async fn a_named_asset_is_looked_up_as_written_when_extensions_are_not_completed() {
    let mut server = Server::new_async().await;
    let archive = tar_gz("kit", &[("kit-cli", 0o755)]);
    serve(
        &mut server,
        vec![("kit-download", archive, None), ("kit-for-windows", b"x".to_vec(), None)],
    )
    .await;
    let completed = serde_json::json!({"asset": "kit-download", "format": "tar.gz"});
    let error = resolve(&server, completed).await.unwrap_err();
    assert!(error.contains("no asset named kit-download.tar.gz"), "{error}");

    let entry = serde_json::json!({
        "asset": "kit-download",
        "format": "tar.gz",
        "append_ext": false,
        "supported_envs": ["linux/amd64", "windows/amd64"],
        "overrides": [{
            "goos": "windows",
            "asset": "kit-for-windows",
            "format": "raw",
            "complete_windows_ext": false,
        }],
    });
    let mut found: Vec<(String, Vec<String>)> = downloads(resolve(&server, entry).await.unwrap())
        .into_iter()
        .map(|(file_name, platforms, _)| (file_name, platforms))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            ("kit-download".to_string(), vec!["linux-x64".to_string()]),
            ("kit-for-windows".to_string(), vec!["win32-x64".to_string()]),
        ],
    );
}

/// As for an asset found by name: a musl host cannot run the program.
#[tokio::test]
async fn a_named_asset_linked_against_glibc_is_locked_for_glibc_only() {
    let mut server = Server::new_async().await;
    let assets = ["kit-x86_64-unknown-linux-gnu", "kit-aarch64-unknown-linux-musl"];
    serve(
        &mut server,
        assets
            .map(|name| (name, name.as_bytes().to_vec(), None))
            .into(),
    )
    .await;
    let entry = serde_json::json!({
        "asset": "kit-{{.Arch}}-unknown-linux-{{.OS}}",
        "replacements": {"amd64": "x86_64", "arm64": "aarch64"},
        "overrides": [
            {"goarch": "amd64", "replacements": {"linux": "gnu"}},
            {"goarch": "arm64", "replacements": {"linux": "musl"}},
        ],
        "supported_envs": ["linux"],
    });
    let mut libcs: Vec<(String, Vec<Option<String>>)> =
        variants(resolve(&server, entry).await.unwrap())
            .into_iter()
            .map(|variant| {
                let libcs = variant.targets
                    .iter()
                    .map(|target| target.libc.clone())
                    .collect();
                (variant.targets[0].cpu.clone(), libcs)
            })
            .collect();
    libcs.sort();
    assert_eq!(
        libcs,
        [
            ("arm64".to_string(), vec![None, Some("musl".to_string())]),
            ("x64".to_string(), vec![None]),
        ],
    );
}

#[tokio::test]
async fn listed_files_are_the_commands_and_no_archive_is_downloaded() {
    let mut server = Server::new_async().await;
    let archive = tar_gz("kit-2.0.0", &[("bin/kit", 0o755), ("bin/kitctl", 0o755)]);
    let name = "kit-linux-amd64.tar.gz";
    let releases = serde_json::json!([{
        "tag_name": "v2.0.0",
        "assets": [{
            "name": name,
            "browser_download_url": format!("{}/download/{name}", server.url()),
            "digest": sha256(&archive),
        }],
    }]);
    server
        .mock("GET", "/repos/acme/kit/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(releases.to_string())
        .create_async()
        .await;
    let download = server
        .mock("GET", format!("/download/{name}").as_str())
        .with_body(archive)
        .expect(0)
        .create_async()
        .await;
    let entry = serde_json::json!({
        "files": [
            {"name": "kit", "src": "kit-{{trimV .Version}}/bin/kit"},
            {"name": "kitctl", "src": "kit-{{trimV .Version}}/bin/kitctl"},
        ],
    });
    let found = downloads(resolve(&server, entry).await.unwrap());
    let commands = BTreeMap::from([
        ("kit".to_string(), "bin/kit".to_string()),
        ("kitctl".to_string(), "bin/kitctl".to_string()),
    ]);
    assert_eq!(found, [(name.to_string(), vec!["linux-x64".to_string()], commands)]);
    download.assert_async().await;
}

#[tokio::test]
async fn a_version_prefix_reads_the_tags_that_have_it() {
    let mut server = Server::new_async().await;
    let asset = |name: &str| {
        serde_json::json!({
            "name": name,
            "browser_download_url": format!("{}/download/{name}", server.url()),
            "digest": sha256(b"x"),
        })
    };
    let releases = serde_json::json!([
        {"tag_name": "other-2.9.0", "assets": [asset("other-linux-amd64")]},
        {"tag_name": "kit-2.1.0", "assets": [asset("kit-linux-amd64")]},
    ]);
    server
        .mock("GET", "/repos/acme/kit/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(releases.to_string())
        .create_async()
        .await;
    let entry = serde_json::json!({"version_prefix": "kit-"});
    let result = resolve(&server, entry).await.unwrap();
    assert_eq!(result.id.to_string(), "kit-cli@gh-release:acme/kit@2.1.0");
}

#[tokio::test]
async fn supported_envs_leaves_the_other_platforms_out() {
    let mut server = Server::new_async().await;
    serve_programs(&mut server, ("none", "none")).await;
    let entry = serde_json::json!({"supported_envs": ["linux/arm64", "windows"]});
    let mut platforms: Vec<String> = downloads(resolve(&server, entry).await.unwrap())
        .into_iter()
        .flat_map(|(_, platforms, _)| platforms)
        .collect();
    platforms.sort();
    assert_eq!(platforms, ["linux-arm64", "win32-arm64", "win32-x64"]);
}

#[tokio::test]
async fn a_named_asset_the_release_lacks_is_an_error_on_the_host() {
    let mut server = Server::new_async().await;
    serve_programs(&mut server, ("none", "none")).await;
    let entry = serde_json::json!({"asset": "kit-{{.Version}}-{{.OS}}-{{.Arch}}"});
    let error = resolve(&server, entry).await.unwrap_err();
    assert!(error.contains("the release has no asset named kit-v2.0.0-"), "{error}");
    assert!(error.contains("which ghReleaseTools names for"), "{error}");
}

#[tokio::test]
async fn a_template_pnpm_cannot_render_is_an_error_on_the_host() {
    let mut server = Server::new_async().await;
    serve_programs(&mut server, ("none", "none")).await;
    let entry = serde_json::json!({"asset": "kit-{{.OS}}-{{.Unknown}}"});
    let error = resolve(&server, entry).await.unwrap_err();
    assert!(error.contains("ghReleaseTools cannot be applied to"), "{error}");
}

fn locked() -> ResolveOptions {
    let mut opts = ResolveOptions::default();
    opts.refresh.current_pkg = Some(CurrentPkg {
        id: "kit-cli@gh-release:acme/kit@2.0.0".to_string().into(),
        name: Some("kit-cli".to_string()),
        version: Some("acme/kit@2.0.0".to_string()),
        resolution: LockfileResolution::Variations(VariationsResolution { variants: Vec::new() }),
        published_at: None,
        manifest: None,
    });
    opts
}

#[tokio::test]
async fn a_locked_tool_keeps_its_downloads_while_its_entry_is_unchanged() {
    let server = Server::new_async().await;
    let entry = serde_json::json!({"asset": "kit-{{.OS}}-{{.Arch}}"});
    let result = resolver(&server, entry)
        .resolve(&wanted(), &locked())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(variants(result), []);
}

/// A newer release also matches the range, so a fresh resolution would
/// pick it.
#[tokio::test]
async fn a_locked_tool_whose_entry_changed_keeps_its_version_and_resolves_its_downloads_again() {
    let mut server = Server::new_async().await;
    let url = server.url();
    let release = |tag: &str| {
        serde_json::json!({
            "tag_name": tag,
            "assets": [{
                "name": "kit-linux-amd64",
                "browser_download_url": format!("{url}/download/{tag}/kit-linux-amd64"),
                "digest": sha256(tag.as_bytes()),
            }],
        })
    };
    let releases = serde_json::json!([release("v2.1.0"), release("v2.0.0")]);
    server
        .mock("GET", "/repos/acme/kit/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(releases.to_string())
        .create_async()
        .await;
    let entry = serde_json::json!({
        "asset": "kit-{{.OS}}-{{.Arch}}",
        "supported_envs": ["linux/amd64"],
    });
    let result = resolver(&server, entry)
        .with_changed_release_tools(BTreeSet::from(["acme/kit".to_string()]))
        .resolve(&wanted(), &locked())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.id.to_string(), "kit-cli@gh-release:acme/kit@2.0.0");
    let variants = variants(result);
    let [variant] = variants.as_slice() else {
        panic!("the release has one asset: {variants:?}");
    };
    let LockfileResolution::Binary(binary) = &variant.resolution else {
        panic!("a variant is a binary resolution");
    };
    assert!(binary.url.ends_with("/download/v2.0.0/kit-linux-amd64"), "{}", binary.url);
}
