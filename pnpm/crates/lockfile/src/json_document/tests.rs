use super::{
    from_json_str,
    is_json_document,
    json_lockfile_version,
};
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use text_block_macros::text_block_fnl;

#[test]
fn allows_a_trailing_comma_and_keeps_one_in_a_string() {
    let value = from_json_str::<Value>(text_block_fnl! {
        "{"
        r#"	"a": "x,]","#
        r#"	"b": [1, 2,],"#
        r#"	"c": {"d": "\",}",},"#
        "}"
    })
    .expect("parse");
    assert_eq!(value, json!({"a": "x,]", "b": [1, 2], "c": {"d": r#"",}"#}}));
}

#[test]
fn an_error_names_the_line_and_column_of_the_document() {
    let error = from_json_str::<Value>("{\n\t\"a\": [1,],\n\t\"b\": ?,\n}").unwrap_err();
    assert_eq!((error.line(), error.column()), (3, 7));
}

#[test]
fn a_comma_without_an_entry_before_the_bracket_is_still_one_comma() {
    assert!(from_json_str::<Value>("[1,,]").is_err());
}

#[test]
fn tells_json_from_block_yaml() {
    assert!(is_json_document("\n{\"lockfileVersion\": \"13.0\"}"));
    assert!(!is_json_document("lockfileVersion: '9.0'\n"));
}

#[test]
fn the_root_version_is_read_past_a_nested_field_of_the_same_name() {
    let document = r#"{"settings": {"lockfileVersion": "13.0"}, "lockfileVersion": "9.0"}"#;
    assert_eq!(json_lockfile_version(document), Some("9.0"));
    let document =
        r#"{"x": ["lockfileVersion", {"lockfileVersion": "13.0"}], "lockfileVersion": "9.0"}"#;
    assert_eq!(json_lockfile_version(document), Some("9.0"));
    let document = r#"{"name": "say \"lockfileVersion\"", "lockfileVersion": "13.0"}"#;
    assert_eq!(json_lockfile_version(document), Some("13.0"));
    assert_eq!(json_lockfile_version(r#"{"packages": {}}"#), None);
    assert_eq!(json_lockfile_version(r#"{"lockfileVersion": 9}"#), None);
}
