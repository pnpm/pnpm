use super::{
    Asset,
    AssetError,
    Format,
    Source,
    asset_for,
};
use crate::{
    entry::Entry,
    expression::VersionContext,
    platform::Target,
};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

const VERSION: VersionContext<'static> = VersionContext { version: "v1.2.3", semver: "1.2.3" };

fn asset(
    fields: serde_json::Value,
    goos: &'static str,
    goarch: &'static str,
) -> Result<Option<Asset>, AssetError> {
    let serde_json::Value::Object(fields) = fields else {
        panic!("an entry is a map");
    };
    let target = Target { goos, goarch, libc: None };
    let entry = target.fields_of(&Entry::from_fields(fields));
    asset_for(&entry, &target, VERSION)
}

fn commands(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(command, path)| (command.to_string(), path.to_string()))
        .collect()
}

#[test]
fn a_program_released_on_its_own_is_one_command_named_after_the_repository() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_owner": "acme",
        "repo_name": "tool",
        "asset": "tool-{{.OS}}-{{.Arch}}",
        "format": "raw",
        "replacements": {"darwin": "macos"},
    });
    assert_eq!(
        asset(tool.clone(), "darwin", "arm64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-macos-arm64".to_string()),
            format: Format::File,
            commands: commands(&[("tool", "tool")]),
        })),
    );
    assert_eq!(
        asset(tool, "windows", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-windows-amd64.exe".to_string()),
            format: Format::File,
            commands: commands(&[("tool", "tool.exe")]),
        })),
    );
}

#[test]
fn a_tar_archive_is_stored_without_its_top_level_directory() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_owner": "acme",
        "repo_name": "cli",
        "asset": "cli_{{trimV .Version}}_{{.OS}}_{{.Arch}}.{{.Format}}",
        "format": "tar.gz",
        "files": [
            {"name": "acme", "src": "{{.AssetWithoutExt}}/bin/acme"},
            {"name": "helper"},
        ],
        "overrides": [{"goos": "windows", "format": "zip"}],
    });
    assert_eq!(
        asset(tool.clone(), "linux", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("cli_1.2.3_linux_amd64.tar.gz".to_string()),
            format: Format::TarGz,
            commands: commands(&[("acme", "bin/acme"), ("helper", "helper")]),
        })),
    );
    assert_eq!(
        asset(tool, "windows", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("cli_1.2.3_windows_amd64.zip".to_string()),
            format: Format::Zip,
            commands: commands(&[
                ("acme", "cli_1.2.3_windows_amd64/bin/acme.exe"),
                ("helper", "helper.exe"),
            ]),
        })),
    );
}

#[test]
fn an_emulated_target_downloads_the_amd64_asset() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool_{{.OS}}_{{.Arch}}.zip",
        "rosetta2": true,
        "replacements": {"amd64": "x86_64"},
    });
    let source = |goarch| asset(tool.clone(), "darwin", goarch).unwrap().unwrap().source;
    assert_eq!(source("arm64"), Source::ReleaseAsset("tool_darwin_x86_64.zip".to_string()));
    assert_eq!(source("amd64"), Source::ReleaseAsset("tool_darwin_x86_64.zip".to_string()));
}

#[test]
fn a_target_the_entry_does_not_list_has_no_asset() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_name": "tool",
        "asset": "tool.zip",
        "supported_envs": ["darwin"],
    });
    assert_eq!(asset(tool, "linux", "amd64"), Ok(None));
}

#[test]
fn an_http_tool_is_downloaded_from_its_url() {
    let tool = serde_json::json!({
        "type": "http",
        "name": "acme/tools/widget",
        "url": "https://example.com/{{.Version}}/widget-{{.OS}}.tar.gz",
    });
    assert_eq!(
        asset(tool, "linux", "amd64"),
        Ok(Some(Asset {
            source: Source::Url("https://example.com/v1.2.3/widget-linux.tar.gz".to_string()),
            format: Format::TarGz,
            commands: commands(&[("widget", "widget")]),
        })),
    );
    let plain = serde_json::json!({"type": "http", "url": "http://example.com/widget"});
    assert_eq!(
        asset(plain, "linux", "amd64"),
        Err(
            AssetError::NotInstallable("http://example.com/widget is not an HTTPS URL".to_string())
        ),
    );
}

#[test]
fn what_pnpm_cannot_install_is_an_error_that_names_the_reason() {
    let reason = |fields| asset(fields, "linux", "amd64").unwrap_err();
    assert_eq!(
        reason(serde_json::json!({"type": "go_install"})),
        AssetError::UnsupportedType("go_install".to_string()),
    );
    assert_eq!(
        reason(
            serde_json::json!({"type": "github_release", "asset": "a.tar.xz", "format": "tar.xz"})
        ),
        AssetError::UnsupportedFormat("tar.xz".to_string()),
    );
    assert_eq!(
        reason(serde_json::json!({"type": "github_release", "asset": "a.tar.bz2"})),
        AssetError::UnsupportedFormat("tar.bz2".to_string()),
    );
    assert_eq!(
        reason(serde_json::json!({"type": "github_release", "no_asset": true})),
        AssetError::NotInstallable("this version has no download".to_string()),
    );
    assert_eq!(
        reason(serde_json::json!({"type": "github_release", "error_message": "use v2\n"})),
        AssetError::NotInstallable("use v2".to_string()),
    );
    assert!(matches!(
        reason(serde_json::json!({"type": "github_release", "asset": "{{.Vars.channel}}"})),
        AssetError::Template(_),
    ));
}
