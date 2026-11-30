use super::{
    Fields,
    TemplateError,
    render,
};
use pretty_assertions::assert_eq;

fn fields() -> Fields<'static> {
    Fields::from([
        ("Version", "v1.2.3".to_string()),
        ("SemVer", "1.2.3".to_string()),
        ("OS", "linux".to_string()),
        ("Arch", "x86_64".to_string()),
        ("Format", "tar.gz".to_string()),
        ("Asset", "tool_1.2.3_linux.tar.gz".to_string()),
    ])
}

fn rendered(template: &str) -> Result<String, TemplateError> {
    render(template, &fields())
}

#[test]
fn text_outside_an_action_is_kept() {
    assert_eq!(rendered("plain-name"), Ok("plain-name".to_string()));
    assert_eq!(
        rendered("tool_{{.Version}}_{{.OS}}_{{.Arch}}.{{.Format}}"),
        Ok("tool_v1.2.3_linux_x86_64.tar.gz".to_string()),
    );
}

#[test]
fn functions_take_the_text_as_their_last_argument() {
    assert_eq!(rendered("{{trimV .Version}}"), Ok("1.2.3".to_string()));
    assert_eq!(rendered(r#"{{trimPrefix "v1." .Version}}"#), Ok("2.3".to_string()));
    assert_eq!(rendered(r#"{{trimSuffix ".tar.gz" .Asset}}"#), Ok("tool_1.2.3_linux".to_string()));
    assert_eq!(rendered(r#"{{replace "." "_" .Version}}"#), Ok("v1_2_3".to_string()));
    assert_eq!(rendered("{{title .OS}}"), Ok("Linux".to_string()));
}

#[test]
fn a_pipe_passes_its_value_on() {
    assert_eq!(rendered("{{.Version | trimV}}"), Ok("1.2.3".to_string()));
    assert_eq!(rendered("{{.Version|trimV}}"), Ok("1.2.3".to_string()));
    assert_eq!(rendered(r#"{{trimPrefix "v" .Version | trimV}}"#), Ok("1.2.3".to_string()));
    assert_eq!(
        rendered(r#"{{trimV .Version | replace "." "-" | trimSuffix "-3"}}"#),
        Ok("1-2".to_string()),
    );
}

#[test]
fn a_number_of_a_version_is_read_through_semver() {
    assert_eq!(rendered("{{(semver .Version).Major}}"), Ok("1".to_string()));
    assert_eq!(rendered("{{(semver .SemVer).Minor}}"), Ok("2".to_string()));
    assert_eq!(rendered("v{{(semver .Version).Patch}}"), Ok("v3".to_string()));
}

#[test]
fn an_unknown_action_is_an_error_that_quotes_the_template() {
    for template in [
        "{{.Vars.channel}}",
        r#"{{.Version | regexFind "[0-9]+"}}"#,
        r#"{{index (splitList "." (trimV .Version)) 0}}"#,
        r#"{{if eq .GOOS "windows"}}a{{else}}b{{end}}"#,
        "{{semver .Version}}",
        "{{.Version",
        "{{trimV}}",
        "{{.Version .OS}}",
    ] {
        assert_eq!(
            rendered(template),
            Err(TemplateError::Unsupported(template.to_string())),
            "{template}",
        );
    }
}

#[test]
fn a_trim_marker_takes_the_whitespace_next_to_the_action() {
    assert_eq!(rendered("tool_ \n{{- .Version -}}\n _linux"), Ok("tool_v1.2.3_linux".to_string()));
    assert_eq!(rendered("tool_ {{ .Version }} _linux"), Ok("tool_ v1.2.3 _linux".to_string()));
    assert!(rendered("tool_{{-.Version}}").is_err());
}
