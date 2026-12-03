use super::variants;
use crate::{
    asset::AssetError,
    entry::Entry,
    platform::Libc,
};
use pnpm_github_releases::Release;
use pnpm_lockfile::{
    BinaryArchive,
    BinarySpec,
    LockfileResolution,
    PlatformSelector,
};
use pretty_assertions::assert_eq;

const DIGEST: &str = "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

fn downloads(
    entry: &Entry,
    release: &Release,
    host: &PlatformSelector,
) -> Result<Vec<super::Download>, AssetError> {
    super::downloads_for(entry, release, host, None)
}

fn entry(fields: serde_json::Value) -> Entry {
    let serde_json::Value::Object(fields) = fields else {
        panic!("an entry is a map");
    };
    Entry::from_fields(fields)
}

fn release(assets: &[(&str, Option<&str>)]) -> Release {
    let assets: Vec<_> = assets
        .iter()
        .map(|(name, digest)| {
            serde_json::json!({
                "name": name,
                "browser_download_url": format!("https://example.com/{name}"),
                "digest": digest,
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({"tag_name": "v1.2.3", "assets": assets})).unwrap()
}

fn host(os: &str) -> PlatformSelector {
    PlatformSelector { os: os.to_string(), cpu: "x64".to_string(), libc: None }
}

fn tool() -> Entry {
    entry(serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool-{{.OS}}-{{.Arch}}",
        "format": "raw",
        "rosetta2": true,
    }))
}

#[test]
fn a_platform_whose_asset_the_release_lacks_is_left_out() {
    let release =
        release(&[("tool-linux-amd64", Some(DIGEST)), ("tool-darwin-amd64", Some(DIGEST))]);
    let found = downloads(&tool(), &release, &host("linux")).unwrap();
    let platforms: Vec<_> = found
        .iter()
        .map(|download| (download.target.goos, download.target.goarch))
        .collect();
    assert_eq!(platforms, [("linux", "amd64"), ("darwin", "amd64"), ("darwin", "arm64")]);
    assert!(found.iter().all(|download| download.integrity.is_some()));
}

#[test]
fn platforms_that_share_a_download_share_a_variant() {
    let release =
        release(&[("tool-linux-amd64", Some(DIGEST)), ("tool-darwin-amd64", Some(DIGEST))]);
    let variants = variants(&downloads(&tool(), &release, &host("linux")).unwrap(), None);
    assert_eq!(variants.len(), 2);
    let targets = |index: usize| -> Vec<_> {
        variants[index].targets
            .iter()
            .map(|target| (target.os.as_str(), target.cpu.as_str(), target.libc.as_deref()))
            .collect()
    };
    assert_eq!(targets(0), [("linux", "x64", None), ("linux", "x64", Some("musl"))]);
    assert_eq!(targets(1), [("darwin", "x64", None), ("darwin", "arm64", None)]);
    let LockfileResolution::Binary(binary) = &variants[0].resolution else {
        panic!("a variant is a binary resolution");
    };
    assert_eq!(binary.url, "https://example.com/tool-linux-amd64");
    assert_eq!(binary.archive, BinaryArchive::File);
    assert_eq!(binary.integrity.to_string(), "sha256-n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=");
    let commands = [("tool".to_string(), "tool".to_string())];
    assert_eq!(binary.bin, BinarySpec::Map(commands.into_iter().collect()));
}

#[test]
fn a_download_without_a_hash_is_not_a_variant() {
    let release =
        release(&[("tool-linux-amd64", None), ("tool-linux-arm64", Some("sha256:nothex"))]);
    let found = downloads(&tool(), &release, &host("linux")).unwrap();
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|download| download.integrity.is_none()));
    assert_eq!(variants(&found, None), []);
}

#[test]
fn an_entry_that_tells_the_c_libraries_apart_gets_a_variant_for_each() {
    let tool = entry(serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool-{{.OS}}-{{.Arch}}",
        "format": "raw",
        "supported_envs": ["linux/amd64"],
        "overrides": [{
            "goos": "linux",
            "asset": "tool-{{.OS}}-{{.Arch}}-musl",
            "variants": [{"key": "libc", "value": "musl"}],
        }],
    }));
    let release =
        release(&[("tool-linux-amd64", Some(DIGEST)), ("tool-linux-amd64-musl", Some(DIGEST))]);
    let variants = variants(&downloads(&tool, &release, &host("linux")).unwrap(), None);
    let libcs: Vec<Vec<_>> = variants
        .iter()
        .map(|variant| {
            variant.targets
                .iter()
                .map(|target| target.libc.as_deref())
                .collect()
        })
        .collect();
    assert_eq!(libcs, [vec![None], vec![Some("musl")]]);
}

#[test]
fn a_tool_pnpm_cannot_install_is_an_error() {
    let compiled = entry(serde_json::json!({"type": "cargo"}));
    assert_eq!(
        downloads(&compiled, &release(&[]), &host("linux")),
        Err(AssetError::UnsupportedType("cargo".to_string())),
    );
    let packed = entry(serde_json::json!({
        "type": "github_release",
        "asset": "tool.tar.zst",
        "format": "tar.zst",
    }));
    assert_eq!(
        downloads(&packed, &release(&[("tool.tar.zst", Some(DIGEST))]), &host("linux")),
        Err(AssetError::UnsupportedFormat("tar.zst".to_string())),
    );
    assert_eq!(downloads(&tool(), &release(&[]), &host("linux")), Ok(Vec::new()));
}

#[test]
fn a_platform_the_tool_cannot_be_installed_on_fails_only_on_that_platform() {
    let tool = entry(serde_json::json!({
        "type": "github_release",
        "asset": "tool-{{.OS}}-{{.Arch}}",
        "format": "raw",
        "overrides": [{"goos": "windows", "type": "cargo"}],
    }));
    let release = release(&[("tool-linux-amd64", Some(DIGEST))]);
    let found = downloads(&tool, &release, &host("linux")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        downloads(&tool, &release, &host("win32")),
        Err(AssetError::UnsupportedType("cargo".to_string())),
    );
}

#[test]
fn a_glibc_build_is_not_offered_to_musl() {
    let tool = entry(serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool-{{.Arch}}-unknown-linux-{{.OS}}.tar.gz",
        "format": "tar.gz",
        "supported_envs": ["linux"],
        "replacements": {"amd64": "x86_64", "arm64": "aarch64"},
        "overrides": [
            {"goarch": "amd64", "replacements": {"linux": "musl"}},
            {"goarch": "arm64", "replacements": {"linux": "gnu"}},
        ],
    }));
    let release = release(&[
        ("tool-x86_64-unknown-linux-musl.tar.gz", Some(DIGEST)),
        ("tool-aarch64-unknown-linux-gnu.tar.gz", Some(DIGEST)),
    ]);
    let found = downloads(&tool, &release, &host("linux")).unwrap();
    let variants = variants(&found, None);
    let targets: Vec<Vec<_>> = variants
        .iter()
        .map(|variant| {
            variant.targets
                .iter()
                .map(|target| (target.cpu.as_str(), target.libc.as_deref()))
                .collect()
        })
        .collect();
    assert_eq!(targets, [vec![("x64", None), ("x64", Some("musl"))], vec![("arm64", None)]]);
    let musl_arm64 = PlatformSelector {
        os: "linux".to_string(),
        cpu: "arm64".to_string(),
        libc: Some("musl".to_string()),
    };
    dbg!(&found);
    assert!(
        !found
            .iter()
            .any(|download| download.is_for(&musl_arm64)),
    );
    let for_musl_arm64 =
        super::downloads_for(&tool, &release, &host("linux"), Some(&[musl_arm64])).unwrap();
    assert_eq!(for_musl_arm64, []);
}

#[test]
fn a_glibc_build_picked_for_a_musl_target_is_left_out() {
    let tool = entry(serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool-{{.Arch}}-unknown-linux-gnu.tar.gz",
        "format": "tar.gz",
        "supported_envs": ["linux"],
        "replacements": {"amd64": "x86_64", "arm64": "aarch64"},
        "overrides": [{
            "goarch": "amd64",
            "asset": "tool-{{.Arch}}-unknown-linux-musl.tar.gz",
            "variants": [{"key": "libc", "value": "musl"}],
        }],
    }));
    let release = release(&[
        ("tool-x86_64-unknown-linux-gnu.tar.gz", Some(DIGEST)),
        ("tool-x86_64-unknown-linux-musl.tar.gz", Some(DIGEST)),
        ("tool-aarch64-unknown-linux-gnu.tar.gz", Some(DIGEST)),
    ]);
    let found = downloads(&tool, &release, &host("linux")).unwrap();
    let targets: Vec<_> = found
        .iter()
        .map(|download| (download.target.goarch, download.target.libc.map(Libc::as_str)))
        .collect();
    assert_eq!(
        targets,
        [("amd64", Some("glibc")), ("amd64", Some("musl")), ("arm64", Some("glibc"))],
    );
}
