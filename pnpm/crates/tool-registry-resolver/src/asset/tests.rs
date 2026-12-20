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
fn a_gzipped_program_is_one_command_stored_under_its_name() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_owner": "acme",
        "repo_name": "tool",
        "asset": "tool-{{.OS}}-{{.Arch}}.{{.Format}}",
        "format": "gz",
        "files": [{"name": "tool", "src": "tool-{{.OS}}-{{.Arch}}"}],
    });
    assert_eq!(
        asset(tool.clone(), "linux", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-linux-amd64.gz".to_string()),
            format: Format::Gz,
            commands: commands(&[("tool", "tool")]),
        })),
    );
    assert_eq!(
        asset(tool, "windows", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-windows-amd64.gz".to_string()),
            format: Format::Gz,
            commands: commands(&[("tool", "tool.exe")]),
        })),
    );
    let by_suffix =
        serde_json::json!({"type": "github_release", "repo_name": "tool", "asset": "tool.gz"});
    assert_eq!(asset(by_suffix, "linux", "amd64").unwrap().unwrap().format, Format::Gz);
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
fn an_xz_tar_archive_is_stored_without_its_top_level_directory() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_owner": "acme",
        "repo_name": "tool",
        "asset": "tool-{{.Version}}-{{.OS}}.{{.Format}}",
        "format": "tar.xz",
        "files": [{"name": "tool", "src": "{{.AssetWithoutExt}}/tool"}],
    });
    assert_eq!(
        asset(tool, "linux", "amd64"),
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-v1.2.3-linux.tar.xz".to_string()),
            format: Format::TarXz,
            commands: commands(&[("tool", "tool")]),
        })),
    );
    let by_suffix =
        serde_json::json!({"type": "github_release", "repo_name": "tool", "asset": "tool.txz"});
    assert_eq!(asset(by_suffix, "linux", "amd64").unwrap().unwrap().format, Format::TarXz);
}

#[test]
fn a_zstd_tar_archive_is_stored_without_its_top_level_directory() {
    let tool = serde_json::json!({
        "type": "github_release",
        "repo_owner": "acme",
        "repo_name": "tool",
        "asset": "tool-{{.Version}}-{{.OS}}.{{.Format}}",
        "format": "tar.zst",
        "files": [{"name": "tool", "src": "{{.AssetWithoutExt}}/tool"}],
    });
    let found = asset(tool, "linux", "amd64");
    dbg!(&found);
    assert_eq!(
        found,
        Ok(Some(Asset {
            source: Source::ReleaseAsset("tool-v1.2.3-linux.tar.zst".to_string()),
            format: Format::TarZst,
            commands: commands(&[("tool", "tool")]),
        })),
    );
    let by_suffix =
        serde_json::json!({"type": "github_release", "repo_name": "tool", "asset": "tool.tar.zst"});
    assert_eq!(asset(by_suffix, "linux", "amd64").unwrap().unwrap().format, Format::TarZst);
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
        reason(serde_json::json!({"type": "github_release", "asset": "a.zst", "format": "zst"})),
        AssetError::UnsupportedFormat("zst".to_string()),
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

#[test]
fn a_query_is_not_part_of_the_file_name_of_a_url() {
    let tool = serde_json::json!({
        "type": "http",
        "repo_name": "tool",
        "url": "https://example.com/tool-{{.OS}}.tar.gz?download=1",
    });
    let found = asset(tool, "linux", "amd64").unwrap().unwrap();
    assert_eq!(found.format, Format::TarGz);
    assert_eq!(
        found.source,
        Source::Url("https://example.com/tool-linux.tar.gz?download=1".to_string()),
    );
}

#[test]
fn the_dots_of_a_version_are_not_an_extension_on_windows() {
    let tool = |asset: &str| serde_json::json!({"type": "github_release", "repo_name": "tool", "asset": asset});
    let name = |asset: &str| match asset_of(tool(asset)).source {
        Source::ReleaseAsset(name) => name,
        Source::Url(url) => url,
    };
    assert_eq!(name("tool-{{.Version}}-{{.OS}}-{{.Arch}}"), "tool-v1.2.3-windows-amd64.exe");
    assert_eq!(name("tool-{{.OS}}-{{.Arch}}.zip"), "tool-windows-amd64.zip");
    assert_eq!(name("tool-{{.OS}}-{{.Arch}}.jar"), "tool-windows-amd64.jar");
}

fn asset_of(fields: serde_json::Value) -> Asset {
    asset(fields, "windows", "amd64").unwrap().unwrap()
}

#[test]
fn a_name_without_the_extension_of_its_format_gets_it() {
    let tool = |append_ext: Option<bool>| {
        serde_json::json!({
            "type": "github_release",
            "repo_name": "tool",
            "asset": "tool-{{.OS}}-{{.Arch}}",
            "format": "tar.gz",
            "append_ext": append_ext,
        })
    };
    let name = |append_ext| match asset(tool(append_ext), "linux", "amd64").unwrap().unwrap().source
    {
        Source::ReleaseAsset(name) => name,
        Source::Url(url) => url,
    };
    assert_eq!(name(None), "tool-linux-amd64.tar.gz");
    assert_eq!(name(Some(false)), "tool-linux-amd64");
}

#[test]
fn a_file_name_is_the_release_asset_name_or_the_last_url_segment() {
    let with = |source: Source| Asset { source, format: Format::File, commands: BTreeMap::new() };
    assert_eq!(
        with(Source::ReleaseAsset("tool-linux-gnu".to_string())).file_name(),
        "tool-linux-gnu",
    );
    let url = "https://example.com/v1/tool-linux-gnu.tar.gz?raw=1#top".to_string();
    assert_eq!(with(Source::Url(url)).file_name(), "tool-linux-gnu.tar.gz");
}

#[test]
fn golang_go_entry_retains_tag_for_url_template_and_exposes_both_commands() {
    let yaml = text_block_macros::text_block_fnl! {
        "packages:"
        "  - repo_owner: golang"
        "    repo_name: go"
        "    type: http"
        r#"    url: https://golang.org/dl/go{{trimPrefix "go" .Version}}.{{.OS}}-{{.Arch}}.{{.Format}}"#
        "    format: tar.gz"
        "    version_source: github_tag"
        r#"    version_filter: Version startsWith "go" and not (Version contains "rc" or Version contains "beta")"#
        "    files:"
        "      - name: go"
        "        src: go/bin/go"
        "      - name: gofmt"
        "        src: go/bin/gofmt"
        "    overrides:"
        "      - goos: windows"
        "        format: zip"
    };
    let entry = Entry::parse(yaml)
        .unwrap()
        .for_version("go1.23.12")
        .unwrap();
    let context = entry.version_context("go1.23.12");

    let linux = Target { goos: "linux", goarch: "amd64", libc: None };
    let linux_asset = asset_for(&linux.fields_of(&entry), &linux, context);
    dbg!(&linux_asset);
    assert_eq!(
        linux_asset,
        Ok(Some(Asset {
            source: Source::Url("https://golang.org/dl/go1.23.12.linux-amd64.tar.gz".to_string()),
            format: Format::TarGz,
            commands: commands(&[("go", "bin/go"), ("gofmt", "bin/gofmt")]),
        })),
    );

    let windows = Target { goos: "windows", goarch: "amd64", libc: None };
    let windows_asset = asset_for(&windows.fields_of(&entry), &windows, context);
    dbg!(&windows_asset);
    assert_eq!(
        windows_asset,
        Ok(Some(Asset {
            source: Source::Url("https://golang.org/dl/go1.23.12.windows-amd64.zip".to_string()),
            format: Format::Zip,
            commands: commands(&[("go", "go/bin/go.exe"), ("gofmt", "go/bin/gofmt.exe")]),
        })),
    );
}
