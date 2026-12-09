//! Each test runs the real function on inputs its model's precondition
//! admits and checks the postcondition the model states, written as Rust.
//! The tests of a third-party crate's model are in a submodule named after
//! the model.

mod httpdate_model;
mod jiff_model;
mod node_semver_model;
mod ssri_model;
mod tlog_tiles_model;

use pipe_trait::Pipe;
use proptest::{
    collection::vec,
    prelude::*,
    test_runner::RngSeed,
};
use split_first_char::SplitFirstChar;
use std::time::{
    SystemTime,
    UNIX_EPOCH,
};

fn config() -> ProptestConfig {
    let from_env = ProptestConfig::default();
    let cases = if std::env::var_os("PROPTEST_CASES").is_some() { from_env.cases } else { 512 };
    let rng_seed = match from_env.rng_seed {
        RngSeed::Random => RngSeed::Fixed(2026),
        seed @ RngSeed::Fixed(_) => seed,
    };
    ProptestConfig { cases, rng_seed, failure_persistence: None, ..from_env }
}

/// `system_time_model::system_time_nanos`: the nanoseconds from
/// 1970-01-01T00:00:00Z to `time`, negative before it.
fn system_time_nanos(time: SystemTime) -> i128 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap(),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap(),
    }
}

/// `utf8::is_boundary(text@, offset)`: some count of `text`'s first
/// characters holds `offset` bytes.
fn is_boundary(text: &str, offset: usize) -> bool {
    text.char_indices()
        .map(|(index, _)| index)
        .chain([text.len()])
        .any(|index| index == offset)
}

/// The characters of `text` whose encoding starts within `bytes`.
fn chars_in(text: &str, bytes: std::ops::Range<usize>) -> String {
    text.char_indices()
        .filter(|(index, _)| bytes.contains(index))
        .map(|(_, character)| character)
        .collect()
}

fn rejoins(text: &str, split: Option<(char, &str)>) -> bool {
    match split {
        None => text.is_empty(),
        Some((first, rest)) => {
            let mut rejoined = String::from(first);
            rejoined.push_str(rest);
            rejoined == text
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn split_first_char_function_matches_model(text in any::<String>()) {
        prop_assert!(rejoins(&text, split_first_char::split_first_char(&text)));
    }

    #[test]
    fn split_first_char_method_matches_model(text in any::<String>()) {
        prop_assert!(rejoins(&text, text.as_str().split_first_char()));
    }

    #[test]
    fn pipe_matches_model(value in any::<u32>()) {
        prop_assert_eq!(value.pipe(u64::from), u64::from(value));
    }

    #[test]
    fn pipe_ref_matches_model(value in any::<u32>()) {
        prop_assert_eq!(value.pipe_ref(|value| u64::from(*value)), u64::from(value));
    }

    #[test]
    fn pipe_mut_matches_model(value in any::<u32>()) {
        let mut piped = value;
        piped.pipe_mut(|piped| *piped = piped.wrapping_add(1));
        prop_assert_eq!(piped, value.wrapping_add(1));
    }

    #[test]
    fn pipe_as_ref_passes_what_as_ref_returns(text in any::<String>()) {
        let passed = text.pipe_as_ref(|param: &str| (param.as_ptr(), param.len()));
        let as_ref: &str = text.as_ref();
        prop_assert_eq!(passed, (as_ref.as_ptr(), as_ref.len()));
    }

    #[test]
    fn pipe_deref_passes_what_deref_returns(text in any::<String>()) {
        let passed = text.pipe_deref(|param: &str| (param.as_ptr(), param.len()));
        let dereferenced: &str = &text;
        prop_assert_eq!(passed, (dereferenced.as_ptr(), dereferenced.len()));
    }

    #[test]
    fn result_map_err_matches_model(result in any::<Result<u32, u32>>()) {
        let expected: Result<u32, u64> = match result {
            Ok(value) => Ok(value),
            Err(error) => Err(u64::from(error)),
        };
        prop_assert_eq!(result.map_err(u64::from), expected);
    }

    #[test]
    fn split_once_matches_model(text in "[a@/é]{0,12}", delimiter in prop::sample::select(vec!['@', '/', 'é'])) {
        match text.split_once(delimiter) {
            None => prop_assert!(!text.chars().any(|character| character == delimiter)),
            Some((before, after)) => {
                prop_assert_eq!(format!("{before}{delimiter}{after}"), text.as_str());
                prop_assert!(!before.chars().any(|character| character == delimiter));
            }
        }
    }

    #[test]
    fn split_once_on_a_pair_matches_model(text in r"[a/\\é]{0,12}") {
        let is_separator = |character: char| character == '/' || character == '\\';
        match text.split_once(['/', '\\']) {
            None => prop_assert!(!text.chars().any(is_separator)),
            Some((before, after)) => {
                let separator = text[before.len()..].chars().next().unwrap();
                prop_assert!(is_separator(separator));
                prop_assert_eq!(format!("{before}{separator}{after}"), text.as_str());
                prop_assert!(!before.chars().any(is_separator));
            }
        }
    }

    #[test]
    fn starts_with_and_contains_match_model(text in r"[a/\\é:]{0,8}") {
        let first = text.chars().next();
        prop_assert_eq!(text.starts_with('/'), first == Some('/'));
        prop_assert_eq!(text.starts_with(['/', '\\']), matches!(first, Some('/' | '\\')));
        prop_assert_eq!(text.contains(':'), text.chars().any(|character| character == ':'));
        prop_assert_eq!(
            text.contains([':', '\\']),
            text.chars().any(|character| matches!(character, ':' | '\\')),
        );
    }

    #[test]
    fn string_building_matches_model(pieces in vec("[a/é]{0,4}", 0..6), last in any::<char>()) {
        let mut built = String::new();
        let mut expected = Vec::new();
        for piece in &pieces {
            built.push_str(piece);
            expected.extend(piece.chars());
        }
        built.push(last);
        expected.push(last);
        prop_assert_eq!(built.chars().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn str_range_index_matches_model(text in "[a/é𝄞]{0,6}", start in 0_usize..16, end in 0_usize..16) {
        let in_bounds =
            start <= end && end <= text.len() && is_boundary(&text, start) && is_boundary(&text, end);
        prop_assert_eq!(text.get(start..end).is_some(), in_bounds);
        if in_bounds {
            prop_assert_eq!(&text[start..end], chars_in(&text, start..end));
        }
    }

    #[test]
    fn str_range_from_index_matches_model(text in "[a/é𝄞]{0,6}", start in 0_usize..16) {
        let in_bounds = start <= text.len() && is_boundary(&text, start);
        prop_assert_eq!(text.get(start..).is_some(), in_bounds);
        if in_bounds {
            prop_assert_eq!(&text[start..], chars_in(&text, start..text.len()));
        }
    }

    #[test]
    fn str_range_to_index_matches_model(text in "[a/é𝄞]{0,6}", end in 0_usize..16) {
        let in_bounds = end <= text.len() && is_boundary(&text, end);
        prop_assert_eq!(text.get(..end).is_some(), in_bounds);
        if in_bounds {
            prop_assert_eq!(&text[..end], chars_in(&text, 0..end));
        }
    }

    #[test]
    fn is_empty_matches_model(text in "[a/é]{0,3}") {
        prop_assert_eq!(str::is_empty(&text), text.chars().count() == 0);
        prop_assert_eq!(String::is_empty(&text), text.chars().count() == 0);
    }

    #[test]
    fn find_matches_model(text in "[ab/é]{0,10}", part in "[ab/é]{0,3}") {
        let text_chars: Vec<char> = text.chars().collect();
        let part_chars: Vec<char> = part.chars().collect();
        let occurs_at = |at: usize| {
            at + part_chars.len() <= text_chars.len()
                && text_chars[at..at + part_chars.len()] == part_chars[..]
        };
        match text.find(part.as_str()) {
            None => prop_assert!(!(0..=text_chars.len()).any(occurs_at)),
            Some(index) => {
                prop_assert!(is_boundary(&text, index));
                let at = text[..index].chars().count();
                prop_assert!(occurs_at(at));
                prop_assert!(!(0..at).any(occurs_at));
            }
        }
    }

    #[test]
    fn strip_prefix_and_suffix_match_model(text in "[ab/é]{0,8}", part in "[ab/é]{0,3}") {
        let text_chars: Vec<char> = text.chars().collect();
        let part_chars: Vec<char> = part.chars().collect();
        let fits = part_chars.len() <= text_chars.len();
        match text.strip_prefix(part.as_str()) {
            None => prop_assert!(!(fits && text_chars[..part_chars.len()] == part_chars[..])),
            Some(rest) => prop_assert_eq!(format!("{part}{rest}"), text.as_str()),
        }
        match text.strip_suffix(part.as_str()) {
            None => prop_assert!(
                !(fits && text_chars[text_chars.len() - part_chars.len()..] == part_chars[..])
            ),
            Some(rest) => prop_assert_eq!(format!("{rest}{part}"), text.as_str()),
        }
    }

    #[test]
    fn slice_contains_matches_model(items in vec(0_u8..8, 0..16), item in 0_u8..8) {
        let found_at_an_index = (0..items.len()).any(|index| items[index] == item);
        prop_assert_eq!(items.contains(&item), found_at_an_index);
    }

    #[test]
    fn slice_sort_matches_model(items in vec((0_u8..4, "[ab]?"), 0..24)) {
        let mut sorted = items.clone();
        sorted.sort();
        for later in 0..sorted.len() {
            for earlier in 0..=later {
                prop_assert!(sorted[earlier] <= sorted[later]);
            }
        }
        for item in &items {
            let count_in = |list: &[(u8, String)]| list.iter().filter(|listed| *listed == item).count();
            prop_assert_eq!(count_in(&sorted), count_in(&items));
        }
        prop_assert_eq!(sorted.len(), items.len());
    }

}

#[test]
fn split_first_char_models_hold_at_the_edges() {
    for text in ["", "a", "ab", "é", "éa", "𝄞x"] {
        assert!(rejoins(text, split_first_char::split_first_char(text)), "{text:?}");
    }
}

#[test]
fn num_cpus_counts_at_least_one() {
    assert!(num_cpus::get() >= 1);
}

#[test]
fn is_ascii_alphabetic_matches_model_for_every_char() {
    for character in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
        let code = u32::from(character);
        let letter = (65..=90).contains(&code) || (97..=122).contains(&code);
        assert_eq!(character.is_ascii_alphabetic(), letter, "{character:?}");
    }
}

#[test]
fn is_ascii_digit_matches_model_for_every_byte() {
    for byte in 0..=u8::MAX {
        assert_eq!(byte.is_ascii_digit(), (48..=57).contains(&byte), "{byte}");
    }
}

#[test]
fn non_ascii_characters_encode_to_high_bytes_for_every_char() {
    let mut buffer = [0; 4];
    for character in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
        let encoded = character.encode_utf8(&mut buffer).as_bytes();
        if !character.is_ascii() {
            assert!(encoded.iter().all(|byte| *byte >= 0x80), "{character:?}");
        }
    }
}
