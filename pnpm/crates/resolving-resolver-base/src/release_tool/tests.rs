use super::ReleaseToolEntry;
use pretty_assertions::assert_eq;
use serde_json::json;

fn read(value: serde_json::Value) -> Result<ReleaseToolEntry, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

#[test]
fn an_entry_is_written_back_with_only_the_fields_it_sets() {
    let written = json!({
        "version_prefix": "widget-",
        "asset": "widget-{{.Arch}}-{{.OS}}",
        "files": [{"name": "widget", "src": "bin/widget"}, {"name": "widgetctl"}],
        "replacements": {"amd64": "x86_64"},
        "append_ext": false,
        "overrides": [
            {"goos": "windows", "goarch": "arm64", "format": "zip", "complete_windows_ext": false},
        ],
    });
    let entry = read(written.clone()).unwrap();
    assert_eq!(serde_json::to_value(&entry).unwrap(), written);
}

#[test]
fn a_field_that_names_another_source_is_refused() {
    for field in ["type", "url", "repo_owner", "repo_name", "version_overrides"] {
        let error = read(json!({ field: "x" })).unwrap_err();
        assert!(error.contains(&format!("unknown field `{field}`")), "{error}");
    }
    let error = read(json!({"overrides": [{"goos": "linux", "url": "x"}]})).unwrap_err();
    assert!(error.contains("unknown field `url`"), "{error}");
}

#[test]
fn an_override_names_only_the_platforms_pnpm_installs_tools_on() {
    let error = read(json!({"overrides": [{"goos": "macos"}]})).unwrap_err();
    assert!(error.contains("unknown variant `macos`"), "{error}");
    let error = read(json!({"overrides": [{"goarch": "x64"}]})).unwrap_err();
    assert!(error.contains("unknown variant `x64`"), "{error}");
}
