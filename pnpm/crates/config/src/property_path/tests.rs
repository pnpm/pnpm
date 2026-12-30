use super::{
    ParsePropertyPathError,
    Segment,
    get_object_value_by_property_path,
    number_to_property_key,
    parse_property_path,
};
use serde_json::json;

fn keys(path: &str) -> Vec<Segment> {
    parse_property_path(path).expect("parse")
}

#[test]
fn parses_dotted_and_bracketed_forms() {
    assert_eq!(
        keys("foo.bar.baz"),
        vec![Segment::Key("foo".into()), Segment::Key("bar".into()), Segment::Key("baz".into()),],
    );
    assert_eq!(keys(".foo.bar"), vec![Segment::Key("foo".into()), Segment::Key("bar".into())]);
    assert_eq!(
        keys(r#"foo["bar"].baz"#),
        vec![Segment::Key("foo".into()), Segment::Key("bar".into()), Segment::Key("baz".into()),],
    );
    assert_eq!(keys("foo['bar']"), vec![Segment::Key("foo".into()), Segment::Key("bar".into())]);
    assert_eq!(
        keys(r#"["foo"].bar"#),
        vec![Segment::Key("foo".into()), Segment::Key("bar".into())],
    );
    assert_eq!(keys("foo[123]"), vec![Segment::Key("foo".into()), Segment::Index(123.0)]);
    assert_eq!(
        keys("foo[0]bar"),
        vec![Segment::Key("foo".into()), Segment::Index(0.0), Segment::Key("bar".into())],
    );
    assert_eq!(keys(" foo . bar "), vec![Segment::Key("foo".into()), Segment::Key("bar".into())]);
    assert!(keys("").is_empty());
}

#[test]
fn parses_scoped_package_keys() {
    assert_eq!(
        keys(r#"packageExtensions["@babel/parser"].peerDependencies"#),
        vec![
            Segment::Key("packageExtensions".into()),
            Segment::Key("@babel/parser".into()),
            Segment::Key("peerDependencies".into()),
        ],
    );
    assert_eq!(
        keys("dependencies.@babel/core"),
        vec![Segment::Key("dependencies".into()), Segment::Key("@babel/core".into())],
    );
    assert_eq!(
        keys("dependenciesMeta.@babel/core.injected"),
        vec![
            Segment::Key("dependenciesMeta".into()),
            Segment::Key("@babel/core".into()),
            Segment::Key("injected".into()),
        ],
    );
    assert_eq!(
        keys("overrides.@babel/core@7"),
        vec![Segment::Key("overrides".into()), Segment::Key("@babel/core@7".into())],
    );
}

#[test]
fn parses_keys_with_colons() {
    assert_eq!(
        keys("scripts.build:prod"),
        vec![Segment::Key("scripts".into()), Segment::Key("build:prod".into())],
    );
}

#[test]
fn parses_hyphenated_keys() {
    assert_eq!(
        keys("dependencies.some-package-name"),
        vec![Segment::Key("dependencies".into()), Segment::Key("some-package-name".into())],
    );
    assert_eq!(
        keys("devDependencies.another-package"),
        vec![Segment::Key("devDependencies".into()), Segment::Key("another-package".into())],
    );
    assert_eq!(
        keys("a.b-c.d-e"),
        vec![Segment::Key("a".into()), Segment::Key("b-c".into()), Segment::Key("d-e".into())],
    );
    assert_eq!(keys("foo-bar[0]"), vec![Segment::Key("foo-bar".into()), Segment::Index(0.0)]);
    assert_eq!(
        keys(r#"dependencies["some-package-name"]"#),
        vec![Segment::Key("dependencies".into()), Segment::Key("some-package-name".into())],
    );
}

#[test]
fn parse_errors() {
    assert_eq!(
        parse_property_path("foo..bar"),
        Err(ParsePropertyPathError::UnexpectedToken { token: ".".into() }),
    );
    assert_eq!(parse_property_path("foo["), Err(ParsePropertyPathError::UnexpectedEndOfInput));
    // A hyphen still cannot start an identifier.
    assert_eq!(
        parse_property_path("dependencies.-foo"),
        Err(ParsePropertyPathError::UnexpectedToken { token: "-".into() }),
    );
    assert_eq!(
        parse_property_path("scripts.build prod"),
        Err(ParsePropertyPathError::UnexpectedIdentifier { token: "prod".into() }),
    );
}

#[test]
fn gets_nested_values() {
    let value = json!({
        "packageExtensions": {
            "@babel/parser": { "peerDependencies": { "@babel/types": "*" } },
        },
        "trustPolicyExclude": ["foo", "bar"],
    });

    assert_eq!(
        get_object_value_by_property_path(&value, &keys("trustPolicyExclude[0]")),
        Some(&json!("foo")),
    );
    assert_eq!(
        get_object_value_by_property_path(&value, &keys("trustPolicyExclude[1]")),
        Some(&json!("bar")),
    );
    assert_eq!(
        get_object_value_by_property_path(
            &value,
            &keys(r#"packageExtensions["@babel/parser"].peerDependencies["@babel/types"]"#)
        ),
        Some(&json!("*")),
    );
    // out-of-range index, missing key, and non-numeric array index → None
    assert_eq!(get_object_value_by_property_path(&value, &keys("trustPolicyExclude[2]")), None);
    assert_eq!(get_object_value_by_property_path(&value, &keys("nope")), None);
    assert_eq!(get_object_value_by_property_path(&value, &keys("trustPolicyExclude.foo")), None);
}

/// An object reads a numeric segment under the key JavaScript spells for it,
/// which differs from the decimal digits typed at and above 1e21 and below
/// 1e-6.
#[test]
fn numeric_object_keys_follow_javascript_number_spelling() {
    let value = json!({
        "custom": {
            "1e+21": "exponent",
            "1000000000000000000000": "digits",
            "1e-7": "small",
            "2": "two",
        },
    });

    assert_eq!(
        get_object_value_by_property_path(&value, &keys("custom[1000000000000000000000]")),
        Some(&json!("exponent")),
    );
    assert_eq!(
        get_object_value_by_property_path(&value, &keys("custom[0.0000001]")),
        Some(&json!("small")),
    );
    assert_eq!(get_object_value_by_property_path(&value, &keys("custom[2]")), Some(&json!("two")));
    assert_eq!(number_to_property_key(1.5), "1.5");
    assert_eq!(number_to_property_key(f64::NAN), "NaN");
}
