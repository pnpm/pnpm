use std::collections::{
    BTreeMap,
    HashMap,
};

use pretty_assertions::assert_eq;
use serde::Serialize;
use serde_json::{
    Value,
    json,
};

use super::{
    RootEntrySubstitute,
    to_canonical_json,
    write_canonical_json,
};

fn via_value_tree<Input: Serialize>(input: &Input) -> String {
    let mut value = serde_json::to_value(input).expect("lower to a Value tree");
    value.sort_all_objects();
    serde_json::to_string(&value).expect("serialize the Value tree")
}

fn canonical<Input: Serialize>(input: &Input) -> String {
    let json = to_canonical_json(input).expect("serialize canonically");
    String::from_utf8(json).expect("JSON is UTF-8")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum Shape {
    Unit,
    Newtype(u8),
    Tuple(i64, Option<String>),
    Struct { zeta: bool, alpha: Vec<Shape> },
}

#[derive(Serialize)]
struct Marker;

#[derive(Serialize)]
struct Record {
    zulu: Option<u32>,
    marker: Marker,
    ratio: f32,
    big: u128,
    pair: (char, f64),
    shapes: Vec<Shape>,
    by_name: HashMap<String, BTreeMap<String, Value>>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[test]
fn matches_the_sorted_value_tree() {
    let by_name = (0..50)
        .map(|index| {
            let inner =
                BTreeMap::from([(format!("k{}", 50 - index), json!({ "b": index, "a": [] }))]);
            (format!("name-{index}"), inner)
        })
        .collect();
    let record = Record {
        zulu: None,
        marker: Marker,
        ratio: 0.1,
        big: u128::from(u64::MAX),
        pair: ('é', -2.5),
        shapes: vec![
            Shape::Unit,
            Shape::Newtype(7),
            Shape::Tuple(-1, Some("x".into())),
            Shape::Struct { zeta: true, alpha: vec![Shape::Unit, Shape::Newtype(0)] },
        ],
        by_name,
        extra: BTreeMap::from([(
            "aardvark".to_string(),
            json!({ "z": null, "y": { "b": 1, "a": 2 } }),
        )]),
    };
    assert_eq!(canonical(&record), via_value_tree(&record));
}

/// Escaping does not preserve order (`"` escapes to a backslash, which
/// sorts after most characters), so keys sort by their unescaped text.
#[test]
fn keys_sort_by_their_unescaped_text() {
    let value = json!({
        r#"a""#: 1,
        "a#": 2,
        "a\u{1}": 3,
        "a": { "雪": 4, "snow": [{ r"b\": 5, "b]": 6 }] },
        "": 7,
    });
    assert_eq!(canonical(&value), via_value_tree(&value));
}

/// A flattened map can repeat a field's key; a `serde_json::Map` keeps the
/// last value written.
#[test]
fn a_repeated_key_keeps_its_last_value() {
    #[derive(Serialize)]
    struct Repeated {
        key: u8,
        #[serde(flatten)]
        extra: BTreeMap<String, u8>,
    }
    let repeated = Repeated { key: 1, extra: BTreeMap::from([("key".to_string(), 2)]) };
    assert_eq!(canonical(&repeated), r#"{"key":2}"#);
    assert_eq!(canonical(&repeated), via_value_tree(&repeated));
}

#[test]
fn the_root_substitute_replaces_only_the_root_entry() {
    let value = json!({ "time": { "a": 1 }, "nested": { "time": { "b": 2 } } });
    let substitute = RootEntrySubstitute { key: "time", json: b"{}".to_vec() };
    let mut json = Vec::new();
    write_canonical_json(&value, Some(substitute), &mut json).expect("serialize canonically");
    assert_eq!(
        String::from_utf8(json).expect("JSON is UTF-8"),
        r#"{"nested":{"time":{"b":2}},"time":{}}"#,
    );
}

#[test]
fn the_root_substitute_skips_objects_in_a_root_array() {
    let value = json!([{ "time": 1 }]);
    let substitute = RootEntrySubstitute { key: "time", json: b"{}".to_vec() };
    let mut json = Vec::new();
    write_canonical_json(&value, Some(substitute), &mut json).expect("serialize canonically");
    assert_eq!(String::from_utf8(json).expect("JSON is UTF-8"), r#"[{"time":1}]"#);
}

#[test]
fn a_non_string_key_is_an_error() {
    let numbered = HashMap::from([(1_u8, "one")]);
    to_canonical_json(&numbered).expect_err("an integer key is rejected");
}

#[test]
fn keys_may_be_chars_unit_variants_and_newtypes() {
    #[derive(PartialEq, Eq, Hash, Serialize)]
    enum Variant {
        Zeta,
    }
    #[derive(PartialEq, Eq, Hash, Serialize)]
    struct Wrapped(&'static str);
    let chars = HashMap::from([('b', 1), ('a', 2)]);
    let variants = HashMap::from([(Variant::Zeta, 1)]);
    let newtypes = HashMap::from([(Wrapped("y"), 1), (Wrapped("x"), 2)]);
    assert_eq!(canonical(&chars), via_value_tree(&chars));
    assert_eq!(canonical(&variants), via_value_tree(&variants));
    assert_eq!(canonical(&newtypes), via_value_tree(&newtypes));
}
