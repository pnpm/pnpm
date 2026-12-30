use super::{
    counters,
    decode,
    parse,
    serialize,
    sync,
    sync_parsed,
};
use serde_json::json;

#[test]
fn synchronizes_manifest_shapes() {
    let mut failures = Vec::new();
    for (source, target) in [
        ("# empty\n", json!({"name":"fixture"})),
        ("name: fixture\n", json!({})),
        ("name: fixture\ncustom: null # comment\n", json!({"name":"fixture","custom":{"one":1}})),
        ("name: fixture\ncustom:\n  one: 1\n", json!({"name":"fixture","custom":false})),
        ("name: fixture\ncustom: {}\n", json!({"name":"fixture","custom":{"one":1}})),
        (
            "name: fixture\ncustom: {one: 1, two: 2}\n",
            json!({"name":"fixture","custom":{"two":3,"three":4}}),
        ),
        (
            "name: fixture\ncustom: {\n  one: 1, # first\n  two: 2\n}\n",
            json!({"name":"fixture","custom":{"one":1,"two":2,"three":3}}),
        ),
        ("skills:\n  dirs:\n  - .agents/skills\n", json!({"skills":{"dirs":[]}})),
        ("name: fixture\ncustom: [one, two]\n", json!({"name":"fixture","custom":["one"]})),
        (
            "name: fixture\ncustom:\n  - one # first\n  - two\n",
            json!({"name":"fixture","custom":["one","three"]}),
        ),
        (
            "name: fixture\ncustom:\n  - one # first\n",
            json!({"name":"fixture","custom":["one","two"]}),
        ),
        (
            "name: fixture\ndependencies:\n  one: 1.0.0\n",
            json!({"name":"fixture","dependencies":{"two":"2.0.0"}}),
        ),
        (
            "name: fixture\ncustom:\n  'a:b': old # comment\n",
            json!({"name":"fixture","custom":{"a:b":"new"}}),
        ),
        (
            "name: fixture\ncustom:\n  null: value\n  42: number\n",
            json!({"name":"fixture","custom":{"null":"value","42":"number"},"version":"1.0.0"}),
        ),
    ] {
        let output = match sync(source, &target) {
            Ok(output) => output,
            Err(error) => {
                failures.push(format!("{source:?}: {error}"));
                continue;
            }
        };
        assert_eq!(parse(&output).unwrap(), target, "{source:?}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn collection_aliases_are_independent_when_edited() {
    let source =
        "name: fixture\ndefaults: &deps\n  alpha: 1.0.0 # keep\ndependencies: *deps # reference\n";
    for target in [
        json!({"name":"fixture","defaults":{"alpha":"1.0.0"},"dependencies":{"alpha":"2.0.0"}}),
        json!({"name":"fixture","defaults":{"alpha":"2.0.0"},"dependencies":{"alpha":"1.0.0"}}),
        json!({"name":"fixture","dependencies":{"alpha":"1.0.0"}}),
    ] {
        let output = sync(source, &target).unwrap();
        assert_eq!(parse(&output).unwrap(), target);
        assert!(output.contains("# reference"), "{output}");
    }
    let mut target = parse(source).unwrap();
    target["name"] = json!("renamed");
    assert_eq!(sync(source, &target).unwrap(), source.replace("fixture", "renamed"));
}

#[test]
fn edits_do_not_inject_yaml_through_keys_or_values() {
    let source = "name: fixture\ncustom: {existing: true}\n";
    let target = json!({"name":"fixture","custom":{"existing":true,"a: b\nc: d":"false","comma,key":"one,two","array":"[one, two]"}});
    let output = sync(source, &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
}

#[test]
fn unicode_line_separators_round_trip() {
    let target = json!({"name":"fixture","custom":{"separators":"line\u{0085}next\u{2028}paragraph\u{2029}end"}});
    let output = sync("name: fixture\n", &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
}

#[test]
fn serializes_unicode_line_separators_without_indentation() {
    for value in [
        json!({"a":"x\u{2028}y"}),
        json!({"a":"x\u{2029}y\nz"}),
        json!({"":{"":"\u{2028}\u{2029}"}}),
        json!({"x\u{2028}y":["\u{2029}"]}),
        json!("x\u{2028}y"),
    ] {
        let output = serialize(&value).unwrap();
        assert_eq!(parse(&output).unwrap(), value, "{output:?}");
    }
}

#[test]
fn preserves_sequence_and_flow_comments() {
    for (source, target, expected) in [
        (
            "items:\n  - one # keep\n  - two # remove\n",
            json!({"items":["one"]}),
            "items:\n  - one # keep\n",
        ),
        (
            "custom: {\n  one: 1, # first\n  two: 2 # second\n}\n",
            json!({"custom":{"one":1,"two":2,"three":3}}),
            "custom: {\n  one: 1, # first\n  two: 2, # second\n  three: 3\n}\n",
        ),
    ] {
        assert_eq!(sync(source, &target).unwrap(), expected);
    }
}

#[test]
fn preserves_yaml_metadata_while_adding_a_version() {
    for source in [
        "# project\nname: fixture\ncustom:\n  date: 2026-01-01 # date\n  binary: !!binary SGVsbG8= # binary\n",
        "name: fixture\ncustom:\n  defaults: &defaults {one: 1}\n  merged:\n    <<: *defaults\n    two: 2\n",
        "name: fixture\ncustom:\n  42: number\n  false: boolean\n  null: null-key\n",
    ] {
        let mut target = parse(source).unwrap();
        target["version"] = json!("1.0.0");
        assert_eq!(sync(source, &target).unwrap(), format!("{source}version: 1.0.0\n"));
    }
}

#[test]
fn fills_empty_documents_without_discarding_markers_or_comments() {
    for (source, expected) in [
        ("---\n# project\n", "---\n# project\nname: fixture\n"),
        ("---\n# project\n...\n# trailing\n", "---\n# project\nname: fixture\n...\n# trailing\n"),
        ("%YAML 1.2\n---\n", "%YAML 1.2\n---\nname: fixture\n"),
    ] {
        assert_eq!(sync(source, &json!({"name":"fixture"})).unwrap(), expected);
    }
}

#[test]
fn keeps_a_leading_byte_order_mark() {
    for (source, target, expected) in [
        (
            "\u{feff}name: fixture\n",
            json!({"name":"fixture","version":"1.0.0"}),
            "\u{feff}name: fixture\nversion: 1.0.0\n",
        ),
        (
            "\u{feff}name: fixture\nversion: 1.0.0\n",
            json!({"version":"1.0.0"}),
            "\u{feff}version: 1.0.0\n",
        ),
        ("\u{feff}# project\n", json!({"name":"fixture"}), "\u{feff}# project\nname: fixture\n"),
        ("\u{feff}", json!({"name":"fixture"}), "\u{feff}name: fixture\n"),
    ] {
        assert_eq!(sync(source, &target).unwrap(), expected);
    }
}

#[test]
fn preserves_explicit_scalar_tags_in_alias_groups() {
    let source =
        "name: fixture\nmetadata:\n  binary: &bytes !!binary SGVsbG8= # data\n  copy: *bytes\n";
    let mut target = parse(source).unwrap();
    target["version"] = json!("1.0.0");
    let output = sync(source, &target).unwrap();
    assert!(output.contains("!!binary"), "{output}");
    assert!(output.contains("copy: *bytes"), "{output}");
}

#[test]
fn changing_one_tagged_scalar_keeps_its_aliases_typed() {
    let source = "name: fixture\nmetadata:\n  binary: &bytes !!binary SGVsbG8= # data\n  copy: *bytes # copy\n";
    let mut target = parse(source).unwrap();
    target["metadata"]["binary"] = json!("changed");
    let output = sync(source, &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
    assert!(output.contains("copy: !!binary SGVsbG8= # copy"), "{output}");
}

#[test]
fn tagged_multiline_alias_values_survive_unrelated_edits() {
    let source = "name: fixture\nmetadata:\n  binary: &bytes !!binary | # encoded\n    SGVsbG8=\n  copy: *bytes\n";
    let mut target = parse(source).unwrap();
    target["version"] = json!("1.0.0");
    let output = sync(source, &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
    assert!(output.contains("!!binary"), "{output}");
    assert!(output.contains("copy: *bytes"), "{output}");
    assert_eq!(output, format!("{source}version: 1.0.0\n"));
}

#[test]
fn changing_an_alias_of_a_tagged_block_scalar_preserves_its_source() {
    let source = "name: fixture\nmetadata:\n  binary: &bytes !!binary | # encoded\n    SGVsbG8=\n  copy: *bytes\n";
    let mut target = parse(source).unwrap();
    target["metadata"]["copy"] = json!("changed");
    let output = sync(source, &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
    assert!(output.contains("!!binary"), "{output}");
    assert!(output.contains("# encoded"), "{output}");
}

#[test]
fn batches_mixed_mapping_and_sequence_edits() {
    for source in [
        "dependencies: {a: old, b: old, c: old, d: old}\nitems: [a, b, c, d]\n",
        "dependencies:\n  a: old\n  b: old\n  c: old\n  d: old\nitems:\n  - a\n  - b\n  - c\n  - d\n",
    ] {
        for keep in 0..16 {
            let mut target = parse(source).unwrap();
            let dependencies = target["dependencies"].as_object_mut().unwrap();
            dependencies.retain(|key, value| {
                *value = json!("new");
                let index = "abcd".find(key.as_str()).unwrap();
                keep & (1 << index) != 0
            });
            dependencies.insert("e".to_string(), json!("added"));
            dependencies.insert("f".to_string(), json!("added"));
            target["items"] = json!(["changed"]);
            assert_eq!(parse(&sync(source, &target).unwrap()).unwrap(), target);
        }
    }
}

#[test]
fn batches_insertions_at_shared_container_boundaries() {
    let source = "name: fixture\nnested:\n  existing: old\n";
    let target =
        json!({"name":"fixture","nested":{"existing":"old","added":"child"},"added":"parent"});
    assert_eq!(
        sync(source, &target).unwrap(),
        "name: fixture\nnested:\n  existing: old\n  added: child\nadded: parent\n",
    );
}

#[test]
fn rejects_mapping_keys_that_collide_after_coercion() {
    for (key, quoted) in [
        ("null", "null"),
        ("true", "true"),
        ("42", "42"),
        ("~", "null"),
        ("TRUE", "true"),
        ("0x2a", "42"),
    ] {
        let source = format!("metadata:\n  {key}: first\n  '{quoted}': second\n");
        assert!(parse(&source).is_err(), "{source}");
    }
}

#[test]
fn edits_values_beneath_noncanonical_scalar_keys() {
    for (key, canonical) in [("~", "null"), ("TRUE", "true"), ("0x2a", "42")] {
        let source =
            format!("metadata:\n  {key}:\n    keep: value\n    change: old\n    remove: value\n");
        let target =
            json!({"metadata":{canonical:{"keep":"value","change":"new","added":"value"}}});
        let output = sync(&source, &target).unwrap();
        assert_eq!(parse(&output).unwrap(), target);
        assert!(output.contains(&format!("  {key}:")), "{output}");
    }
}

#[test]
fn scalar_aliases_under_nested_noncanonical_keys_are_independent() {
    let source =
        "metadata:\n  0x2a:\n    - TRUE:\n        version: &version old\n        copy: *version\n";
    let mut target = parse(source).unwrap();
    target["metadata"]["42"][0]["true"]["version"] = json!("new");
    let output = sync(source, &target).unwrap();
    assert_eq!(parse(&output).unwrap(), target);
    assert!(output.contains("0x2a:"), "{output}");
    assert!(output.contains("TRUE:"), "{output}");
}

#[test]
fn yaml_1_1_boolean_words_stay_strings() {
    let words = ["y", "Y", "n", "N", "yes", "Yes", "no", "No", "NO", "on", "On", "off", "OFF"];
    for word in words {
        let manifest = json!({"dependencies": {word: word}});
        assert_eq!(parse(&format!("dependencies:\n  {word}: {word}\n")).unwrap(), manifest);
        assert_eq!(parse(&serialize(&manifest).unwrap()).unwrap(), manifest, "{word}");
        let synced = sync("name: fixture\ndependencies: {}\n", &manifest).unwrap();
        assert_eq!(parse(&synced).unwrap(), manifest, "{word}");
    }
}

#[test]
fn yaml_1_2_booleans_stay_booleans() {
    assert_eq!(
        parse("private: true\ncustom:\n  true: false\n").unwrap(),
        json!({"private": true, "custom": {"true": false}}),
    );
}

#[test]
fn aliased_yaml_1_1_boolean_words_survive_edits() {
    let source = "name: fixture\ndependencies:\n  a: &v yes\n  b: *v\n  c: *v\n";
    for dependencies in [
        json!({"a":"yes","b":"yes","c":"yes","d":"1.0.0"}),
        json!({"a":"no","b":"yes","c":"yes"}),
        json!({"a":"yes","b":true,"c":"yes"}),
    ] {
        let target = json!({"name":"fixture","dependencies":dependencies});
        let output = sync(source, &target).unwrap();
        assert_eq!(parse(&output).unwrap(), target, "{output}");
    }
}

#[test]
fn sync_parsed_matches_sync_and_minimizes_parses() {
    let source = "packages:\n  - 'packages/*'\n  - '!**/test/**'\ncatalog:\n  react: ^18.0.0\n  zod: ^3.0.0\nallowBuilds:\n  esbuild: true\n  sharp: false\n";
    let original = parse(source).unwrap();
    let mut single_phase_target = original.clone();
    single_phase_target["allowBuilds"]["sharp"] = json!(true);

    counters::reset();
    let via_sync = sync(source, &single_phase_target).unwrap();
    assert_eq!(
        counters::snapshot(),
        counters::Counts {
            parse: 1,
            full_verify: 0,
            scoped_verify: 1,
            document_new: 1,
            source_keys: 0
        },
    );

    counters::reset();
    let via_sync_parsed = sync_parsed(source, &original, &single_phase_target).unwrap();
    assert_eq!(
        counters::snapshot(),
        counters::Counts {
            parse: 0,
            full_verify: 0,
            scoped_verify: 1,
            document_new: 1,
            source_keys: 0
        },
    );
    assert_eq!(via_sync_parsed, via_sync);
    assert_eq!(parse(&via_sync_parsed).unwrap(), single_phase_target);

    let mut multi_phase_target = single_phase_target.clone();
    multi_phase_target["allowBuilds"]["canvas"] = json!(false);
    counters::reset();
    let multi_output = sync_parsed(source, &original, &multi_phase_target).unwrap();
    assert_eq!(
        counters::snapshot(),
        counters::Counts {
            parse: 0,
            full_verify: 0,
            scoped_verify: 1,
            document_new: 2,
            source_keys: 0
        },
    );
    assert_eq!(parse(&multi_output).unwrap(), multi_phase_target);

    counters::reset();
    let noop = sync_parsed(source, &original, &original).unwrap();
    assert_eq!(counters::snapshot(), counters::Counts::default());
    assert_eq!(noop, source);
}

#[test]
fn sync_parsed_handles_bom_empty_comments_and_collection_anchors() {
    for (source, mutate) in [
        ("\u{feff}# empty\n", json!({"name": "fixture"})),
        ("# comment\n", json!({"allowBuilds": {"esbuild": true}})),
    ] {
        let original = parse(source).unwrap();
        assert!(original.is_null());
        assert_eq!(
            sync_parsed(source, &original, &mutate).unwrap(),
            sync(source, &mutate).unwrap(),
        );
    }

    let source = "name: fixture\ndefaults: &deps\n  alpha: 1.0.0\ndependencies: *deps\n";
    let original = parse(source).unwrap();
    let mut target = original.clone();
    target["name"] = json!("renamed");
    counters::reset();
    let output = sync_parsed(source, &original, &target).unwrap();
    let counts = counters::snapshot();
    assert_eq!(counts.parse, 0);
    // Collection-only anchors skip `ScalarAliases`'s `SourceKeys`; only `collection_aliases` builds it once.
    assert_eq!(counts.source_keys, 1);
    assert_eq!(counts.full_verify, 1);
    assert_eq!(counts.scoped_verify, 0);
    assert_eq!(parse(&output).unwrap(), target);
}

#[test]
fn verify_matches_agrees_with_parse_across_types_and_errors() {
    for (yaml, expected, matches) in [
        ("", json!(null), true),
        ("# comment\n", json!(null), true),
        ("null\n", json!({}), false),
        ("true\n", json!(true), true),
        ("yes\n", json!("yes"), true),
        ("yes\n", json!(true), false),
        ("items:\n  - 1\n  - 1.5\n", json!({"items": [1, 1.5]}), true),
        ("items:\n  - 1\n", json!({"items": [1, 2]}), false),
        ("items:\n  - 1\n  - 2\n", json!({"items": [1]}), false),
        ("a: 1\nb: 2\n", json!({"a": 1}), false),
        ("a: 1\n", json!({"a": 1, "b": 2}), false),
        ("a: !!binary SGVsbG8=\n", json!({"a": "Hello"}), true),
        (
            "42: answer\nnull: empty\nTRUE: yes\n",
            json!({"42": "answer", "null": "empty", "true": "yes"}),
            true,
        ),
    ] {
        assert_eq!(decode::verify_matches(yaml, &expected).unwrap(), matches, "{yaml:?}");
    }

    for (invalid_yaml, expected) in [
        ("metadata:\n  ~ : first\n  'null': second\n", json!({"metadata": {"null": "first"}})),
        ("metadata:\n  [1]: non-scalar\n", json!({"metadata": {}})),
        ("bad: !!binary not-base64!\n", json!({"bad": "x"})),
        ("bad: .nan\n", json!({"bad": 0.0})),
    ] {
        assert!(parse(invalid_yaml).is_err(), "{invalid_yaml:?}");
        assert!(decode::verify_matches(invalid_yaml, &expected).is_err(), "{invalid_yaml:?}");
    }
}

#[test]
fn rejects_edits_that_do_not_round_trip_to_target() {
    // Editing a value merged via `<<: *defaults` cannot be detached by `yamlpath`
    // and would silently change the merged mapping without round-trip verification.
    let merge_source =
        "name: fixture\ndefaults: &defaults\n  one: 1\nmerged:\n  <<: *defaults\n  two: 2\n";
    let mut merge_target = parse(merge_source).unwrap();
    merge_target["defaults"]["one"] = json!(99);
    let error = sync(merge_source, &merge_target).unwrap_err();
    assert!(
        error.to_string().contains("The YAML edit did not produce the requested manifest"),
        "{error}",
    );

    // Replacing an explicitly tagged scalar replaces the tag as well when the type changes.
    let tag_source = "name: fixture\ncount: !!str 42\n";
    let mut tag_target = parse(tag_source).unwrap();
    tag_target["count"] = json!(42);
    let output = sync(tag_source, &tag_target).unwrap();
    assert_eq!(parse(&output).unwrap(), tag_target);
}

#[test]
fn replacing_a_tagged_value_replaces_its_tag() {
    for (source, expected) in [
        ("count: !!str 42 # keep\nother: 1\n", "count: 7 # keep\nother: 1\n"),
        ("count: !<tag:yaml.org,2002:str> 42\n", "count: 7\n"),
        ("count: !!str |\n  text\nother: 1\n", "count: 7\nother: 1\n"),
        ("count: !!str | # header\n  text\nother: 1\n", "count: 7\nother: 1\n"),
        ("count: !!map # note\n  a: 1\nother: 1\n", "count: 7\nother: 1\n"),
        ("count: !!map &unused { a: 1 }\n", "count: 7\n"),
        ("count: !!str\n", "count: 7\n"),
        ("count: !!map { a: 1 }\n", "count: 7\n"),
        ("count: !!map\n  !!str a: 1\nother: 1\n", "count: 7\nother: 1\n"),
        ("count: !!seq\n- 1\nother: 1\n", "count: 7\nother: 1\n"),
        ("empty: !!str\ncount: 42\n", "empty: !!str\ncount: 7\n"),
    ] {
        let mut target = parse(source).unwrap();
        target["count"] = json!(7);
        let output = sync(source, &target).unwrap_or_else(|error| panic!("{source:?}: {error}"));
        eprintln!("OUTPUT:\n{output}\n");
        assert_eq!(output, expected, "{source:?}");
    }
}

#[test]
fn scoped_verification_falls_back_when_boundary_is_not_clean() {
    // Trailing inline comment after a flow value sits outside `pair_end`,
    // forcing fallback to full verification while still succeeding.
    let source = "packages:\n  - 'packages/*'\nallowBuilds: { esbuild: true } # keep\n";
    let mut target = parse(source).unwrap();
    target["allowBuilds"]["sharp"] = json!(true);
    counters::reset();
    let output = sync(source, &target).unwrap();
    let counts = counters::snapshot();
    assert_eq!(counts.scoped_verify, 0);
    assert_eq!(counts.full_verify, 1);
    assert_eq!(parse(&output).unwrap(), target);
    assert!(output.contains("# keep"), "{output}");
}

#[test]
fn scoped_verification_falls_back_when_slice_parse_disagrees_on_keep_chomp() {
    for (source, expected_scoped, expected_full) in [
        ("section:\n  notes: |+\n    keep\n\n  flag: old\n\nother: value\n", 1, 0),
        ("section:\n  flag: old\n  notes: |+\n    keep\n\n\nother: value\n", 0, 1),
    ] {
        let mut target = parse(source).unwrap();
        target["section"]["flag"] = json!("new");
        counters::reset();
        let output = sync(source, &target).unwrap();
        let counts = counters::snapshot();
        assert_eq!(counts.scoped_verify, expected_scoped, "{output}");
        assert_eq!(counts.full_verify, expected_full, "{output}");
        assert_eq!(parse(&output).unwrap(), target, "{output}");
    }
}

#[test]
fn verify_single_entry_matches_handles_match_mismatch_and_errors() {
    assert!(decode::verify_single_entry_matches("a: 1\n", "a", &json!(1)).unwrap());
    assert!(!decode::verify_single_entry_matches("a: 2\n", "a", &json!(1)).unwrap());
    assert!(!decode::verify_single_entry_matches("b: 1\n", "a", &json!(1)).unwrap());
    assert!(!decode::verify_single_entry_matches("a: 1\nb: 2\n", "a", &json!(1)).unwrap());
    assert!(!decode::verify_single_entry_matches("{}\n", "a", &json!(1)).unwrap());
    assert!(!decode::verify_single_entry_matches("\n", "a", &json!(null)).unwrap());
    assert!(decode::verify_single_entry_matches("a: 1\na: 2\n", "a", &json!(1)).is_err());
    assert!(decode::verify_single_entry_matches("a: -42\n", "a", &json!(-42)).unwrap());
    assert!(decode::verify_single_entry_matches("a: -1.5\n", "a", &json!(-1.5)).unwrap());
}
