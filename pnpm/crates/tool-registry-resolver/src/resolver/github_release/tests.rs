use std::{
    io::{
        Cursor,
        Write,
    },
    sync::Arc,
};

use mockito::{
    Matcher,
    Server,
    ServerGuard,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinarySpec,
    LockfileResolution,
};
use pnpm_network::ThrottledClient;
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    Resolver,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use ssri::{
    Algorithm,
    IntegrityOpts,
};

use crate::ToolRegistryResolver;

mod mirror;
mod release_tools;

fn tar(top_level: &str, files: &[(&str, u32)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, mode) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(*mode);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{top_level}/{path}"), &b"x"[..])
            .unwrap();
    }
    builder.into_inner().unwrap()
}

fn tar_gz(top_level: &str, files: &[(&str, u32)]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder
        .write_all(&tar(top_level, files))
        .unwrap();
    encoder.finish().unwrap()
}

fn zip(files: &[&str]) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
    for path in files {
        writer
            .start_file(*path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"x").unwrap();
    }
    writer.finish().unwrap();
    buffer
}

fn sha256(bytes: &[u8]) -> String {
    let integrity = IntegrityOpts::new()
        .algorithm(Algorithm::Sha256)
        .chain(bytes)
        .result();
    format!("sha256:{}", integrity.to_hex().1)
}

/// Serve `assets` as the files of release `v2.0.0` of `acme/kit`, each with
/// its checksum unless the digest is given.
async fn serve(server: &mut ServerGuard, assets: Vec<(&str, Vec<u8>, Option<String>)>) {
    let mut listed = Vec::new();
    for (name, bytes, digest) in assets {
        listed.push(serde_json::json!({
            "name": name,
            "browser_download_url": format!("{}/download/{name}", server.url()),
            "digest": digest.unwrap_or_else(|| sha256(&bytes)),
        }));
        server
            .mock("GET", format!("/download/{name}").as_str())
            .with_body(bytes)
            .create_async()
            .await;
    }
    let releases = serde_json::json!([
        {"tag_name": "v2.0.0", "published_at": "2026-02-15T00:00:00Z", "assets": listed},
    ]);
    server
        .mock("GET", "/repos/acme/kit/releases")
        .match_query(Matcher::Regex("page=1$".to_string()))
        .with_body(releases.to_string())
        .create_async()
        .await;
}

async fn resolve(
    server: &ServerGuard,
    alias: &str,
) -> Result<pnpm_resolving_resolver_base::ResolveResult, String> {
    let resolver = ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &format!("{}/registry", server.url()));
    let wanted = WantedDependency {
        alias: Some(alias.to_string()),
        bare_specifier: Some("gh-release:acme/kit@^2".to_string()),
        ..WantedDependency::default()
    };
    resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .map(Option::unwrap)
        .map_err(|error| error.to_string())
}

/// Each variant's first target, archive, and command path.
fn variants(
    result: pnpm_resolving_resolver_base::ResolveResult,
) -> Vec<(String, BinaryArchive, String)> {
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    variations.variants
        .into_iter()
        .map(|variant| {
            let LockfileResolution::Binary(binary) = variant.resolution else {
                panic!("a variant is a binary resolution");
            };
            let BinarySpec::Map(commands) = binary.bin else {
                panic!("a tool names its commands");
            };
            let target = &variant.targets[0];
            (format!("{}-{}", target.os, target.cpu), binary.archive, commands["kit-cli"].clone())
        })
        .collect()
}

/// No registry is read: the registry's addresses are not served.
#[tokio::test]
async fn the_command_is_found_in_each_platform_archive() {
    let mut server = Server::new_async().await;
    let linux =
        tar_gz("kit-x86_64-unknown-linux-musl", &[("kit-cli", 0o755), ("README.md", 0o644)]);
    let darwin = tar_gz("kit-aarch64-apple-darwin", &[("bin/kit", 0o755)]);
    serve(
        &mut server,
        vec![
            ("kit-v2.0.0-x86_64-unknown-linux-musl.tar.gz", linux, None),
            ("kit-v2.0.0-aarch64-apple-darwin.tar.gz", darwin, None),
            ("kit-v2.0.0-x86_64-pc-windows-msvc.zip", zip(&["kit-cli.exe", "LICENSE"]), None),
            ("kit-v2.0.0-x86_64-unknown-linux-musl.tar.gz.sha256", b"x".to_vec(), None),
        ],
    )
    .await;
    let result = resolve(&server, "kit-cli").await.unwrap();
    assert_eq!(result.id.to_string(), "kit-cli@gh-release:acme/kit@2.0.0");
    assert_eq!(result.normalized_bare_specifier.as_deref(), Some("gh-release:acme/kit@^2"));
    assert_eq!(
        variants(result),
        [
            ("linux-x64".to_string(), BinaryArchive::Tarball, "kit-cli".to_string()),
            ("darwin-arm64".to_string(), BinaryArchive::Tarball, "bin/kit".to_string()),
            ("win32-x64".to_string(), BinaryArchive::Zip, "kit-cli.exe".to_string()),
        ],
    );
}

#[tokio::test]
async fn the_command_is_found_in_a_zstd_archive() {
    let mut server = Server::new_async().await;
    let linux = zstd::encode_all(tar("kit", &[("bin/kit-cli", 0o755)]).as_slice(), 1).unwrap();
    serve(&mut server, vec![("kit-linux-amd64.tar.zst", linux, None)]).await;
    let variants = variants(resolve(&server, "kit-cli").await.unwrap());
    dbg!(&variants);
    assert_eq!(
        variants,
        [("linux-x64".to_string(), BinaryArchive::TarZst, "bin/kit-cli".to_string())],
    );
}

#[tokio::test]
async fn an_archive_that_does_not_match_its_reported_checksum_is_an_error() {
    let mut server = Server::new_async().await;
    let linux = tar_gz("kit", &[("kit-cli", 0o755)]);
    let wrong = Some(sha256(b"other"));
    serve(&mut server, vec![("kit-linux-amd64.tar.gz", linux, wrong)]).await;
    let error = resolve(&server, "kit-cli").await.unwrap_err();
    assert!(error.contains("does not match the checksum GitHub reports"), "{error}");
}

#[tokio::test]
async fn a_release_without_an_asset_for_a_known_platform_is_an_error() {
    let mut server = Server::new_async().await;
    serve(&mut server, vec![("kit-source.tar.gz", tar_gz("kit", &[]), None)]).await;
    let error = resolve(&server, "kit-cli").await.unwrap_err();
    assert!(error.contains("has no asset built for a platform"), "{error}");
}

/// The command is the alias, so it is part of the package's identity: two
/// aliases of one release lock two packages.
#[tokio::test]
async fn each_alias_locks_its_own_command() {
    let mut server = Server::new_async().await;
    let archive = tar_gz("kit", &[("first", 0o755), ("second", 0o755)]);
    serve(&mut server, vec![("kit-linux-amd64.tar.gz", archive, None)]).await;
    for alias in ["first", "second"] {
        let result = resolve(&server, alias).await.unwrap();
        assert_eq!(result.id.to_string(), format!("{alias}@gh-release:acme/kit@2.0.0"));
        let LockfileResolution::Variations(variations) = result.resolution else {
            panic!("a tool resolves to variations");
        };
        let LockfileResolution::Binary(binary) = &variations.variants[0].resolution else {
            panic!("a variant is a binary resolution");
        };
        let BinarySpec::Map(commands) = &binary.bin else {
            panic!("a tool names its commands");
        };
        assert_eq!(commands[alias], alias);
    }
}

/// The platform pnpm runs on, as an asset name spells it.
fn host_asset_platform() -> (&'static str, &'static str) {
    let host = crate::resolver::result::host();
    let goos = match host.os.as_str() {
        "win32" => "windows",
        "darwin" => "darwin",
        _ => "linux",
    };
    (goos, if host.cpu == "arm64" { "arm64" } else { "amd64" })
}

/// One program per platform, with the program for `ambiguous` released twice.
async fn serve_programs(server: &mut ServerGuard, ambiguous: (&str, &str)) {
    let mut assets = Vec::new();
    for (goos, goarch) in crate::platform::PLATFORMS {
        let suffix = if goos == "windows" { ".exe" } else { "" };
        assets.push((format!("kit-{goos}-{goarch}{suffix}"), b"x".to_vec(), None));
        if (goos, goarch) == ambiguous {
            assets.push((format!("kit-{goos}-{goarch}-static{suffix}"), b"y".to_vec(), None));
        }
    }
    let assets = assets
        .iter()
        .map(|(name, bytes, digest)| (name.as_str(), bytes.clone(), digest.clone()))
        .collect();
    serve(server, assets).await;
}

#[tokio::test]
async fn ambiguous_assets_of_another_platform_leave_it_out() {
    let mut server = Server::new_async().await;
    let host = host_asset_platform();
    let other = if host.0 == "darwin" { ("linux", "amd64") } else { ("darwin", "amd64") };
    serve_programs(&mut server, other).await;
    let result = resolve(&server, "kit-cli").await.unwrap();
    let LockfileResolution::Variations(variations) = result.resolution else {
        panic!("a tool resolves to variations");
    };
    let other_os = if other.0 == "darwin" { "darwin" } else { "linux" };
    let covers_other = variations.variants
        .iter()
        .flat_map(|variant| &variant.targets)
        .any(|target| target.os == other_os && target.cpu == "x64");
    assert!(!covers_other, "{:?}", variations.variants);
    assert_eq!(variations.variants.len(), 5);
}

#[tokio::test]
async fn ambiguous_assets_of_the_host_are_an_error() {
    let mut server = Server::new_async().await;
    serve_programs(&mut server, host_asset_platform()).await;
    let error = resolve(&server, "kit-cli").await.unwrap_err();
    assert!(error.contains("several assets match"), "{error}");
}

#[tokio::test]
async fn an_archive_is_downloaded_once_for_every_alias() {
    let mut server = Server::new_async().await;
    let archive = tar_gz("kit", &[("first", 0o755), ("second", 0o755)]);
    let releases = serde_json::json!([{
        "tag_name": "v2.0.0",
        "assets": [{
            "name": "kit-linux-amd64.tar.gz",
            "browser_download_url": format!("{}/download/kit-linux-amd64.tar.gz", server.url()),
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
        .mock("GET", "/download/kit-linux-amd64.tar.gz")
        .with_body(archive)
        .expect(1)
        .create_async()
        .await;
    let resolver = ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &format!("{}/registry", server.url()));
    for alias in ["first", "second"] {
        let wanted = WantedDependency {
            alias: Some(alias.to_string()),
            bare_specifier: Some("gh-release:acme/kit@^2".to_string()),
            ..WantedDependency::default()
        };
        resolver
            .resolve(&wanted, &ResolveOptions::default())
            .await
            .unwrap()
            .unwrap();
    }
    download.assert_async().await;
}

/// Adding a tool matches assets with the alias it is added under, as
/// resolution does: `wasm-opt` names no WebAssembly build.
#[tokio::test]
async fn the_selected_version_reads_asset_names_with_the_alias() {
    let mut server = Server::new_async().await;
    serve(&mut server, vec![("wasm-opt-linux-x86_64", b"x".to_vec(), None)]).await;
    let resolver = ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &format!("{}/registry", server.url()));
    let spec = crate::spec::ToolSpec::parse("gh-release:acme/kit@^2").unwrap();
    let version = resolver
        .selected_version(&spec, Some("wasm-opt"), None)
        .await
        .unwrap();
    assert_eq!(version, "2.0.0");
    assert!(resolver.selected_version(&spec, None, None).await.is_err());
}

/// A glibc build does not serve a musl host, so locking only for musl
/// leaves no download, which is an error.
#[tokio::test]
async fn no_download_for_the_resolved_platforms_is_an_error() {
    let mut server = Server::new_async().await;
    serve(&mut server, vec![("kit-x86_64-unknown-linux-gnu", b"x".to_vec(), None)]).await;
    let musl = crate::PlatformSelector {
        os: "linux".to_string(),
        cpu: "x64".to_string(),
        libc: Some("musl".to_string()),
    };
    let resolver = ToolRegistryResolver::new(
        Arc::new(ThrottledClient::new_for_installs()),
        crate::GitHubAuth::Anonymous,
    )
    .with_sources(&server.url(), &format!("{}/registry", server.url()))
    .with_platforms(Some(vec![musl]), Vec::new());
    let wanted = WantedDependency {
        alias: Some("kit-cli".to_string()),
        bare_specifier: Some("gh-release:acme/kit@^2".to_string()),
        ..WantedDependency::default()
    };
    let error = resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("no download pnpm can verify"), "{error}");
}
