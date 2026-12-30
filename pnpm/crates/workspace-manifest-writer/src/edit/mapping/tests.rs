use super::replace_values_batch;

#[test]
fn fallback_batch_preserves_multiline_chomping_and_leading_indentation() {
    let original = concat!(
        "catalog:\n",
        "  strip: |-\n",
        "    old\n",
        "  keep: |+\n",
        "    old\n\n",
        "  indented: |2\n",
        "      old\n",
        "  'a: b': |\n",
        "    old\n",
    );
    let strip_val = "line1\n  indented";
    let keep_val = "line1\nline2\n\n";
    let indented_val = "  leading\nline2\n";
    let colon_val = "line1\n    deep\n";
    let fallbacks = vec![
        (vec!["catalog".into()], "strip".into(), strip_val.into()),
        (vec!["catalog".into()], "keep".into(), keep_val.into()),
        (vec!["catalog".into()], "indented".into(), indented_val.into()),
        (vec!["catalog".into()], "a: b".into(), colon_val.into()),
    ];

    let out = replace_values_batch(original, &fallbacks).expect("batch fallback");
    eprintln!("multiline fallback:\n{out}");
    let parsed: serde_json::Value = serde_saphyr::from_str(&out).expect("valid yaml");
    assert_eq!(parsed["catalog"]["strip"], strip_val);
    assert_eq!(parsed["catalog"]["keep"], keep_val);
    assert_eq!(parsed["catalog"]["indented"], indented_val);
    assert_eq!(parsed["catalog"]["a: b"], colon_val);
}

#[test]
fn fallback_batch_replaces_a_tag_that_contains_a_colon() {
    let original = "catalog:\n  react: !<tag:yaml.org,2002:str> 1.0\n  vue: !!str 2.0\n";
    let fallbacks = vec![
        (vec!["catalog".into()], "react".into(), "^19.0.0".into()),
        (vec!["catalog".into()], "vue".into(), "^3.0.0".into()),
    ];

    let out = replace_values_batch(original, &fallbacks).expect("batch fallback");
    eprintln!("tagged fallback:\n{out}");
    assert_eq!(out, "catalog:\n  react: ^19.0.0\n  vue: ^3.0.0\n");
}
