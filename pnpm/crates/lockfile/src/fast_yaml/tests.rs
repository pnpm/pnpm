use super::from_str;
use pretty_assertions::assert_eq;
use std::path::Path;

const BIG_LOCKFILE: &str = include_str!("../../../testing-utils/src/fixtures/big/pnpm-lock.yaml");

/// The fast path and `serde_saphyr` must produce the same value for documents
/// inside the supported subset.
fn assert_matches_saphyr(text: &str) {
    let fast = from_str::<serde_json::Value>(text);
    let saphyr = serde_saphyr::from_str::<serde_json::Value>(text).expect("saphyr parses it");
    assert_eq!(fast, Some(saphyr), "fast path diverged for:\n{text}");
}

/// The production parse (fast path with per-chunk fallback) must equal a pure
/// `serde_saphyr` parse.
fn assert_lockfile_matches_saphyr(text: &str) {
    let parsed = crate::Lockfile::parse(text, Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("the lockfile has content");
    let saphyr: crate::Lockfile = serde_saphyr::from_str(text).expect("saphyr parses it");
    assert_eq!(parsed, saphyr);
}

#[test]
fn the_big_fixture_matches_saphyr_end_to_end() {
    assert_lockfile_matches_saphyr(BIG_LOCKFILE);
}

#[test]
fn supported_yaml_lockfile_versions_match_saphyr() {
    let version_12 = BIG_LOCKFILE.replacen("'9.0'", "'12.0'", 1);
    assert_matches_saphyr(&version_12);
    assert_lockfile_matches_saphyr(&version_12);
}

#[test]
fn next_yaml_lockfile_matches_saphyr() {
    let text = text_block_macros::text_block! {
        "lockfileVersion: '13.0'"
        ""
        "projects:"
        "  .:"
        "    dependencies:"
        "      a: 1.0.0"
        ""
        "packages:"
        "  a@1.0.0:"
        "    integrity: sha512-AAAA"
        "    snapshots: []"
    };
    let parsed = crate::Lockfile::parse(text, Path::new("pnpm-lock.yaml"))
        .expect("parse the lockfile")
        .expect("the lockfile has content");
    let next: crate::NextLockfile = serde_saphyr::from_str(text).expect("saphyr parses it");
    let saphyr = crate::Lockfile::from_next(next).expect("convert the next-format lockfile");
    assert_eq!(parsed, saphyr);
}

#[test]
fn the_big_fixture_sections_match_saphyr() {
    for marker in ["\nimporters:\n", "\npackages:\n", "\nsnapshots:\n"] {
        let start = BIG_LOCKFILE.find(marker).unwrap() + 1;
        let end = ["\nimporters:\n", "\npackages:\n", "\nsnapshots:\n"]
            .iter()
            .filter_map(|marker| {
                BIG_LOCKFILE[start..]
                    .find(marker)
                    .map(|offset| start + offset)
            })
            .filter(|&end| end > start)
            .min()
            .unwrap_or(BIG_LOCKFILE.len());
        assert_matches_saphyr(&BIG_LOCKFILE[start..end]);
    }
}

#[test]
fn block_sections_with_nested_maps_and_comments_match() {
    assert_matches_saphyr(text_block_macros::text_block! {
        "lockfileVersion: '9.0'"
        ""
        "# a comment"
        "settings:"
        "  autoInstallPeers: true # trailing comment"
        "  excludeLinksFromLockfile: false"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      is-odd:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0"
        ""
        "packages:"
        ""
        "  '@scope/pkg@1.0.0':"
        "    resolution: {integrity: sha512-AAAA}"
        "    engines: {node: '>=6.9.0'}"
        "    hasBin: true"
        "    deprecated: it's deprecated"
        "    peerDependencies:"
        "      react: ^18.0.0"
        "    os: [linux, darwin]"
        "    cpu:"
        "      - x64"
        "      - arm64"
        ""
        "snapshots:"
        ""
        "  is-odd@1.0.0: {}"
        "  '@scope/pkg@1.0.0(react@18.2.0)':"
        "    dependencies:"
        "      react: 18.2.0"
        "    transitivePeerDependencies:"
        "      - react"
        "    optional: true"
    });
}

#[test]
fn scalar_resolution_matches_saphyr() {
    assert_matches_saphyr(text_block_macros::text_block! {
        "a: 1"
        "b: -2"
        "c: 1.5"
        "d: 0x10"
        "e: true"
        "f: 'true'"
        "g: null"
        "h: ~"
        "i:"
        "j: ''"
        "k: 2.2.0"
        "l: '>=6.9.0'"
        "m: 1e3"
        "n: 10.5.0(postcss@8.5.10)"
    });
}

#[test]
fn a_sequence_of_maps_matches() {
    assert_matches_saphyr(text_block_macros::text_block! {
        "items:"
        "  - name: a"
        "    value: 1"
        "  - name: b"
        "    value: 2"
        "  - plain"
        "  - 'quoted'"
        "  - {flow: map}"
        "  -"
        "    nested: block"
    });
}

#[test]
fn block_scalars_match_saphyr() {
    assert_matches_saphyr("deprecated: |\n  line one\n  line two\n");
    assert_matches_saphyr("deprecated: |-\n  no trailing newline\n");
    assert_matches_saphyr("deprecated: |+\n  keep\n\n\n");
    assert_matches_saphyr("empty: |\n");
    // An explicit indentation indicator fixes the content's indent.
    assert_matches_saphyr("note: |2\n    hello\n");
    assert_matches_saphyr("empty: |+\n");
    assert_matches_saphyr("empty: |+\n\n");
    assert_matches_saphyr("note: |\r\n  text\r\n");
    assert_matches_saphyr("note: |-\n  first\n    \n  last\n");
    assert!(from_str::<serde_json::Value>("note: |\n  text").is_none());
}

#[test]
fn unicode_spaces_are_preserved_in_plain_keys_and_values() {
    let text = "app\u{2003}: value\u{2003}\n";
    assert_matches_saphyr(text);
    assert_eq!(
        from_str::<serde_json::Value>(text),
        Some(serde_json::json!({"app\u{2003}": "value\u{2003}"})),
    );
}

#[test]
fn duplicate_flow_mapping_keys_bail() {
    assert!(from_str::<serde_json::Value>("a: {key: first, key: second}\n").is_none());
    assert!(serde_saphyr::from_str::<serde_json::Value>("a: {key: first, key: second}\n").is_err());
}

#[test]
fn sequence_items_allow_extra_separator_spaces() {
    assert_matches_saphyr("os:\n  -  linux\nitems:\n  -   name: alpha\n      value: x\n");
}

#[test]
fn escaped_apostrophes_in_quoted_scalars_match() {
    assert_matches_saphyr("a: 'it''s'\n");
    assert_matches_saphyr("'it''s': 1\n");
    assert_matches_saphyr("a: 'x''''y'\n");
    assert_matches_saphyr("b: {'it''s': 'a''b'}\n");
}

#[test]
fn constructs_outside_the_subset_bail() {
    assert!(from_str::<serde_json::Value>(r#"{"a": 1}"#).is_none());
    assert!(from_str::<serde_json::Value>("a: &x 1\nb: *x\n").is_none());
    assert!(from_str::<serde_json::Value>("? key\n: value\n").is_none());
    assert!(from_str::<serde_json::Value>("a: one\n  two\n").is_none());
    assert!(from_str::<serde_json::Value>("a: 1\n---\nb: 2\n").is_none());
    // Folded scalars are left to `serde_saphyr`.
    assert!(from_str::<serde_json::Value>("text: >\n  folded\n  lines\n").is_none());
}

#[test]
fn mismatched_flow_brackets_bail() {
    assert!(from_str::<serde_json::Value>("a: [foo}\n").is_none());
    assert!(from_str::<serde_json::Value>("a: {b: 1]\n").is_none());
    assert!(serde_saphyr::from_str::<serde_json::Value>("a: [foo}\n").is_err());
}

#[test]
fn mapping_separator_inside_a_plain_value_bails() {
    assert!(from_str::<serde_json::Value>("pnpmfileChecksum: one: two\n").is_none());
    assert!(serde_saphyr::from_str::<serde_json::Value>("pnpmfileChecksum: one: two\n").is_err());
    // A colon not followed by a space is fine.
    assert_matches_saphyr("a: link:../foo\n");
    assert_matches_saphyr("a: https://example.com/x\n");
}

#[test]
fn deeply_nested_input_bails_instead_of_overflowing_the_stack() {
    let deep_flow = format!("a: {}b: 1{}", "[".repeat(500), "]".repeat(500));
    assert!(from_str::<serde_json::Value>(&deep_flow).is_none());
    let mut deep_block = String::new();
    for level in 0..500 {
        deep_block.push_str(&"  ".repeat(level));
        deep_block.push_str("k:\n");
    }
    assert!(from_str::<serde_json::Value>(&deep_block).is_none());

    let mut deep_indentless_seq = String::from("x:\n");
    for level in 0..500 {
        deep_indentless_seq.push_str(&"  ".repeat(level));
        deep_indentless_seq.push_str("- k:\n");
    }
    deep_indentless_seq.push_str(&"  ".repeat(500));
    deep_indentless_seq.push_str("- k: value\n");
    assert!(from_str::<serde_json::Value>(&deep_indentless_seq).is_none());
}

#[test]
fn oversized_flow_keys_bail() {
    let long_key = "k".repeat(1024 * 1024 + 1);
    let text = format!("a: {{{long_key}: 1}}\n");
    assert!(from_str::<serde_json::Value>(&text).is_none());
    let quoted = format!("a: {{'{long_key}': 1}}\n");
    assert!(from_str::<serde_json::Value>(&quoted).is_none());
}

#[test]
fn double_quoted_scalars_with_escapes_match() {
    assert_matches_saphyr("a: \"~0.14 || ^15.0.0 ||\\_^16.0.0\"\n");
    assert_matches_saphyr("a: \"tab\\tnewline\\n\"\n");
    assert_matches_saphyr("b: {key: \"quoted value\", other: plain}\n");
}

#[test]
fn malformed_input_bails_so_saphyr_reports_the_error() {
    assert!(from_str::<serde_json::Value>("a: 1\n  b: 2\n").is_none());
    assert!(serde_saphyr::from_str::<serde_json::Value>("a: 1\n  b: 2\n").is_err());
}

#[test]
fn plain_keys_starting_with_indicators_bail() {
    for text in ["|: 1\n", ">: 1\n", "]: 1\n", "}: 1\n", "a: 1\n|: 2\n"] {
        assert!(from_str::<serde_json::Value>(text).is_none(), "{text:?}");
        assert!(serde_saphyr::from_str::<serde_json::Value>(text).is_err(), "{text:?}");
    }
}

/// Differential fuzzing against `serde_saphyr`, folded into the crate so no
/// separate fuzz target is needed: seeded random mutations of a corpus must
/// never make the fast path diverge. A fast-path bail is always fine; a
/// divergence, or `serde_saphyr` rejecting something the fast path accepted,
/// fails the test.
#[test]
fn differential_fuzz_against_saphyr() {
    const CORPUS: [&str; 5] = [
        BIG_LOCKFILE,
        "a: 1\nb: 'x''y'\n",
        "packages:\n  x@1.0.0:\n    resolution: {integrity: sha512-AAAA, tarball: https://x/y.tgz}\n",
        "items:\n  - name: a\n    value: 1\n  - [nested, flow]\n",
        "a: {b: {c: [1, 2, {d: 'e'}]}}\ndeprecated: |\n  multi\n  line\n",
    ];
    let mut rng = XorShift(0x5eed_5eed_5eed_5eed);
    let mut parsed = 0_u64;
    // 1500 mutants of the small corpus plus 2 of the big fixture; the big
    // fixture is slow to parse in a debug build, so it gets few rounds.
    for round in 0..1502 {
        let corpus = if round < 2 { CORPUS[0] } else { CORPUS[1 + (rng.next() as usize) % 4] };
        let text = mutate(corpus, &mut rng);
        if let Some(fast) = from_str::<serde_json::Value>(&text) {
            parsed += 1;
            let saphyr = serde_saphyr::from_str::<serde_json::Value>(&text)
                .unwrap_or_else(|_| panic!("fast path parsed but serde_saphyr rejected: {text:?}"));
            assert_eq!(fast, saphyr, "fast path diverged for input: {text:?}");
        }
    }
    assert!(parsed > 200, "the fuzzer should exercise the fast path, parsed {parsed}");
}

/// A tiny xorshift so the test is deterministic without a dependency.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn mutate(text: &str, rng: &mut XorShift) -> String {
    let mut bytes = text.as_bytes().to_vec();
    for _ in 0..=(rng.next() % 8) {
        if bytes.is_empty() {
            break;
        }
        let at = (rng.next() as usize) % bytes.len();
        const ALPHABET: &[u8] = b"{}[]:,-'\"|># \t0123456789ab.\n";
        match rng.next() % 3 {
            0 => bytes[at] = ALPHABET[(rng.next() as usize) % ALPHABET.len()],
            1 => {
                bytes.remove(at);
            }
            _ => bytes.insert(at, ALPHABET[(rng.next() as usize) % ALPHABET.len()]),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
