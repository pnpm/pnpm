use super::{
    Layout,
    PARALLEL_ENTRY_THRESHOLD,
    to_string,
};
use crate::json_document::from_json_str;
use pretty_assertions::assert_eq;
use serde_json::{
    Map,
    Value,
    json,
};
use text_block_macros::text_block_fnl;

/// Blank lines between the document's entries, and `flat` on one line.
struct Sections;

impl Layout for Sections {
    fn separates_with_blank_lines(&self, level: usize, _: Option<&str>) -> bool {
        level == 0
    }

    fn is_one_line_map(&self, _: usize, key: Option<&str>, _: &Map<String, Value>) -> bool {
        key == Some("flat")
    }

    fn is_one_line_list(&self, _: usize, key: Option<&str>) -> bool {
        key == Some("flat")
    }
}

#[test]
fn a_collection_spans_lines_with_a_trailing_comma_after_every_entry() {
    let text = to_string(&json!({"a": {"b": [1, "two", null], "c": true}, "d": 1.5}), &Sections);
    assert_eq!(
        text,
        text_block_fnl! {
            "{"
            r#"	"a": {"#
            r#"		"b": ["#
            "			1,"
            r#"			"two","#
            "			null,"
            "		],"
            r#"		"c": true,"#
            "	},"
            ""
            r#"	"d": 1.5,"#
            "}"
        },
    );
}

#[test]
fn a_one_line_collection_keeps_what_it_nests_on_the_line() {
    let text = to_string(
        &json!({"list": {"flat": [1, [2, 3], {"a": 4}]}, "map": {"flat": {"a": [1], "b": {}}}}),
        &Sections,
    );
    assert_eq!(
        text,
        text_block_fnl! {
            "{"
            r#"	"list": {"#
            r#"		"flat": [1, [2, 3], {"a": 4}],"#
            "	},"
            ""
            r#"	"map": {"#
            r#"		"flat": {"a": [1], "b": {}},"#
            "	},"
            "}"
        },
    );
}

#[test]
fn an_empty_collection_is_its_brackets() {
    let text = to_string(&json!({"a": {}, "b": []}), &Sections);
    assert_eq!(
        text,
        text_block_fnl! {
            "{"
            r#"	"a": {},"#
            ""
            r#"	"b": [],"#
            "}"
        },
    );
    assert_eq!(to_string(&json!({}), &Sections), "{}\n");
}

#[test]
fn a_string_is_escaped_as_json_requires() {
    let value = json!({r#"quote " and \"#: "line\nbreak\ttab\r\u{1}"});
    let text = to_string(&value, &Sections);
    assert_eq!(
        text,
        text_block_fnl! {
            "{"
            r#"	"quote \" and \\": "line\nbreak\ttab\r\u0001","#
            "}"
        },
    );
    assert_eq!(from_json_str::<Value>(&text).unwrap(), value);
}

#[test]
fn a_large_map_keeps_the_order_of_its_entries() {
    let entries: Map<String, Value> = (0..PARALLEL_ENTRY_THRESHOLD * 2)
        .map(|index| (format!("entry-{index}"), json!({"index": index})))
        .collect();
    let value = Value::Object(entries);
    let text = to_string(&value, &Sections);
    let start = text_block_fnl! {
        "{"
        r#"	"entry-0": {"#
        r#"		"index": 0,"#
        "	},"
        ""
        r#"	"entry-1": {"#
    };
    assert!(text.starts_with(start), "{text}");
    let read = from_json_str::<Value>(&text).unwrap();
    assert_eq!(read, value);
    let (read, written) = (read.as_object().unwrap(), value.as_object().unwrap());
    assert!(read.keys().eq(written.keys()));
}
