use super::{
    implicit::resolves_float,
    scalars::is_plain_safe,
    style::CollectionStyle::{
        Block,
        Flow,
    },
    to_string,
};
use serde_json::json;

#[test]
fn version_like_floats_are_single_quoted() {
    let yaml = to_string(json!({ "a": "9.0", "b": "11.5.2", "c": "1.0.0" }));
    assert_eq!(yaml, "a: '9.0'\n\nb: 11.5.2\n\nc: 1.0.0\n");
}

#[test]
fn leading_indicator_and_at_force_single_quotes() {
    let yaml = to_string(json!({
        "node": ">=10",
        "name": "@scope/pkg@1.0.0",
    }));
    assert_eq!(yaml, "name: '@scope/pkg@1.0.0'\n\nnode: '>=10'\n");
}

#[test]
fn booleans_and_numbers_render_plain() {
    let yaml = to_string(json!({ "hasBin": true, "max": 1000 }));
    assert_eq!(yaml, "hasBin: true\n\nmax: 1000\n");
}

#[test]
fn ambiguous_words_are_quoted() {
    let yaml = to_string(json!({ "a": "true", "b": "null", "c": "yes", "d": "no" }));
    assert_eq!(yaml, "a: 'true'\n\nb: 'null'\n\nc: yes\n\nd: no\n");
}

#[test]
fn blank_lines_between_top_level_and_named_section_entries() {
    let yaml = to_string(json!({
        "lockfileVersion": "9.0",
        "packages": {
            "a@1.0.0": { "x": 1 },
            "b@2.0.0": { "y": 2 },
        },
    }));
    assert_eq!(
        yaml,
        "lockfileVersion: '9.0'\n\npackages:\n\n  a@1.0.0:\n    x: 1\n\n  b@2.0.0:\n    y: 2\n",
    );
}

#[test]
fn single_line_keys_render_flow() {
    let yaml = to_string(json!({
        "resolution": { "integrity": "sha512-abc" },
        "engines": { "node": ">=10" },
        "cpu": ["x64"],
        "os": ["darwin", "linux"],
    }));
    assert_eq!(
        yaml,
        "cpu: [x64]\n\nengines: {node: '>=10'}\n\nos: [darwin, linux]\n\nresolution: {integrity: sha512-abc}\n",
    );
}

#[test]
fn variations_resolution_renders_block_not_flow() {
    let yaml = to_string(json!({
        "resolution": { "type": "variations", "variants": ["a"] },
    }));
    assert_eq!(yaml, "resolution:\n  type: variations\n  variants:\n    - a\n");
}

#[test]
fn crate_resolution_renders_block_not_flow() {
    let yaml = to_string(json!({
        "resolution": { "type": "crate", "crates": { "fake-dep@1.0.0": "sha256-abc" } },
    }));
    assert_eq!(yaml, "resolution:\n  type: crate\n  crates:\n    fake-dep@1.0.0: sha256-abc\n");
}

#[test]
fn nan_resolves_as_float() {
    assert!(resolves_float(".nan"));
    assert!(resolves_float("-.inf"));
    assert!(resolves_float("3.14"));
    assert!(!resolves_float("3.14.15"));
}

#[test]
fn signed_leading_dot_floats_are_quoted() {
    assert!(resolves_float("+.5"));
    let yaml = to_string(json!({ "a": "+.5", "b": "-.5" }));
    assert_eq!(yaml, "a: '+.5'\n\nb: '-.5'\n");
}

#[test]
fn timestamp_strings_are_quoted() {
    let yaml = to_string(json!({ "t": "2021-01-01" }));
    assert_eq!(yaml, "t: '2021-01-01'\n");
}

#[test]
fn key_over_simple_key_limit_renders_as_explicit_pair() {
    let long_key = "k".repeat(1030);
    let yaml = to_string(json!({ &long_key: { "b": "c" } }));
    assert_eq!(yaml, format!("? {long_key}\n: b: c\n"));
}

#[test]
fn key_at_simple_key_limit_renders_inline() {
    let key = "k".repeat(1024);
    let yaml = to_string(json!({ &key: { "b": "c" } }));
    assert_eq!(yaml, format!("{key}:\n  b: c\n"));
}

// The threshold counts UTF-16 code units like js-yaml's `.length`: 513
// astral characters are 513 Rust chars but 1026 code units.
#[test]
fn key_length_is_measured_in_utf16_code_units() {
    let key = "😀".repeat(513);
    let yaml = to_string(json!({ &key: { "b": "c" } }));
    assert_eq!(yaml, format!("? {key}\n: b: c\n"));
}

/// A section past [`super::PARALLEL_ENTRY_THRESHOLD`] takes the
/// chunked parallel render (and the parallel deep-sort), which must
/// stitch to the same bytes the serial path produces: entries in key
/// order, blank-line separated, inner keys sorted.
#[test]
fn a_large_section_renders_identically_through_the_parallel_path() {
    let count = super::PARALLEL_ENTRY_THRESHOLD + 9;
    let mut packages = serde_json::Map::new();
    // Reverse insertion order, so unsorted input is visible if either
    // parallel stage loses the ordering.
    for index in (0..count).rev() {
        packages.insert(
            format!("pkg-{index:03}@1.0.0"),
            json!({ "version": "1.0.0", "dev": false }),
        );
    }
    let yaml = to_string(serde_json::Value::Object(
        [
            ("lockfileVersion".to_string(), json!("9.0")),
            ("packages".to_string(), serde_json::Value::Object(packages)),
        ]
        .into_iter()
        .collect(),
    ));

    use std::fmt::Write;
    let mut expected = String::from("lockfileVersion: '9.0'\n\npackages:\n");
    for index in 0..count {
        write!(expected, "\n  pkg-{index:03}@1.0.0:\n    version: 1.0.0\n    dev: false\n").expect(
            "write to a String is infallible",
        );
    }
    assert_eq!(yaml, expected);
}

#[test]
fn a_line_feed_in_a_key_forces_double_quotes() {
    let yaml = to_string(json!({ "a\nb": "c" }));
    assert_eq!(yaml, "\"a\\nb\": c\n");
}

/// Every rule `is_plain_safe` decides: a `#` is plain only after a non-space,
/// a `:` is plain only before one, and a flow collection rules out its own
/// indicators. The `:` rule outranks the flow one, as it does in the fork.
#[test]
fn plain_safety_depends_on_the_neighbour_and_the_collection() {
    let cases = [
        ('#', Some('a'), Block, true),
        ('#', Some(':'), Block, true),
        ('#', Some(' '), Block, false),
        ('#', Some('\n'), Block, false),
        ('#', None, Block, false),
        ('#', Some('a'), Flow, true),
        ('b', Some(':'), Block, true),
        (',', Some(':'), Flow, true),
        (' ', Some(':'), Block, false),
        ('\t', Some(':'), Block, false),
        ('\n', Some(':'), Block, false),
        (' ', Some('a'), Block, true),
        (',', Some('a'), Block, true),
        (',', Some('a'), Flow, false),
        ('[', Some('a'), Flow, false),
        (']', Some('a'), Flow, false),
        ('{', Some('a'), Flow, false),
        ('}', Some('a'), Flow, false),
        ('a', None, Flow, true),
        ('\n', Some('a'), Block, false),
        ('\r', Some('a'), Block, false),
        ('\u{FEFF}', Some('a'), Block, false),
        ('\u{2028}', Some('a'), Block, false),
    ];
    for (code, prev, style, expected) in cases {
        let actual = is_plain_safe(u32::from(code), prev.map(u32::from), style);
        assert_eq!(actual, expected, "{code:?} after {prev:?} in {style:?}");
    }
}

#[test]
fn a_comment_marker_after_a_space_forces_quotes() {
    let yaml = to_string(json!({ "a": "x#y", "b": "x #y", "c": "x:y", "d": "x: y" }));
    assert_eq!(yaml, "a: x#y\n\nb: 'x #y'\n\nc: x:y\n\nd: 'x: y'\n");
}

#[test]
fn a_flow_indicator_is_quoted_only_inside_a_flow_collection() {
    let yaml = to_string(json!({ "os": ["a,b"], "sep": "a,b" }));
    assert_eq!(yaml, "os: ['a,b']\n\nsep: a,b\n");
}
