//! Verified callers of the contracts.

use crate::{
    jiff_model::{
        date_exists,
        duration_nanos,
        is_leap_year,
        is_timestamp_nanos,
        timestamp_nanos,
        timestamp_range,
    },
    node_semver_model::{
        admits,
        precedence,
    },
    str_model::occurs_at,
};
use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        ensures,
        proof_assert,
        requires,
    },
};
use jiff::{
    SignedDuration,
    Timestamp,
    civil::Date,
};
use node_semver::{
    Range,
    Version,
};
use pipe_trait::Pipe;
use split_first_char::SplitFirstChar;

#[ensures(match result {
    None => text@.len() == 0,
    Some(first) => text@.len() > 0 && text@[0] == first,
})]
pub fn first_char(text: &str) -> Option<char> {
    match text.split_first_char() {
        Some((first, _)) => Some(first),
        None => None,
    }
}

#[ensures(match result {
    None => text@.len() == 0,
    Some(rest) => rest@.len() + 1 == text@.len(),
})]
pub fn after_first_char(text: &str) -> Option<&str> {
    match split_first_char::split_first_char(text) {
        Some((_, rest)) => Some(rest),
        None => None,
    }
}

#[requires(value@ < u32::MAX@)]
#[ensures(result@ == value@ + 1)]
pub fn piped_successor(value: u32) -> u32 {
    value.pipe(
        #[requires(value@ < u32::MAX@)]
        #[ensures(result@ == value@ + 1)]
        |value: u32| value + 1,
    )
}

#[ensures(result == (items@.len() > 0 && items@[0]@ == 0))]
pub fn starts_with_zero(items: &[usize]) -> bool {
    !items.is_empty() && items[..1].contains(&0)
}

#[ensures(match result {
    None => !text@.contains('/'),
    Some(before) => before@.len() < text@.len() && !before@.contains('/'),
})]
pub fn before_first_slash(text: &str) -> Option<&str> {
    match text.split_once('/') {
        Some((before, _)) => Some(before),
        None => None,
    }
}

#[requires(value@ < u32::MAX@)]
#[ensures(result@ == value@ + 1)]
pub fn successor_through_pipe_ref(value: u32) -> u32 {
    value.pipe_ref(
        #[requires((*value)@ < u32::MAX@)]
        #[ensures(result@ == (*value)@ + 1)]
        |value: &u32| *value + 1,
    )
}

#[requires((*value)@ < u32::MAX@)]
#[ensures((^value)@ == (*value)@ + 1)]
pub fn increment_through_pipe_mut(value: &mut u32) {
    value.pipe_mut(
        #[requires((*value)@ < u32::MAX@)]
        #[ensures((^value)@ == (*value)@ + 1)]
        |value: &mut u32| *value += 1,
    );
}

#[ensures(result@ == text@.to_bytes().len())]
pub fn length_through_pipe_as_ref(text: &str) -> usize {
    text.pipe_as_ref(str::len)
}

#[ensures(result@ == text@.to_bytes().len())]
pub fn length_through_pipe_deref(text: &String) -> usize {
    text.pipe_deref(str::len)
}

/// Dividing by the CPU count needs no zero check.
#[ensures(result@ <= total@)]
pub fn share_per_cpu(total: usize) -> usize {
    total / num_cpus::get()
}

#[ensures(forall<index> 0 <= index && index < result@.len() ==>
    result@[index] != '/' && result@[index] != '\\')]
pub fn before_first_separator(text: &str) -> &str {
    match text.split_once(['/', '\\']) {
        Some((before, _)) => before,
        None => text,
    }
}

#[ensures(result == (text@.len() > 0 && (text@[0] == '/' || text@[0] == '\\')))]
pub fn starts_with_separator(text: &str) -> bool {
    text.starts_with(['/', '\\'])
}

#[ensures(result == exists<index> 0 <= index && index < text@.len() && text@[index] == ':')]
pub fn holds_a_colon(text: &str) -> bool {
    text.contains(':')
}

#[ensures(result@ == left@.concat(Seq::singleton('/')).concat(right@))]
pub fn joined_by_slash(left: &str, right: &str) -> String {
    let mut joined = String::new();
    joined.push_str(left);
    joined.push('/');
    joined.push_str(right);
    joined
}

#[ensures(result == ((65 <= letter@ && letter@ <= 90) || (97 <= letter@ && letter@ <= 122)))]
pub fn is_drive_letter(letter: char) -> bool {
    letter.is_ascii_alphabetic()
}

#[ensures(result == exists<at: Int> occurs_at(text@, part@, at))]
pub fn holds_text(text: &str, part: &str) -> bool {
    text.find(part).is_some()
}

#[ensures(match result {
    None => !occurs_at(text@, prefix@, 0)
        || !occurs_at(text@.subsequence(prefix@.len(), text@.len()), suffix@,
            text@.len() - prefix@.len() - suffix@.len()),
    Some(middle) => text@ == prefix@.concat(middle@).concat(suffix@),
})]
pub fn between<'text>(text: &'text str, prefix: &str, suffix: &str) -> Option<&'text str> {
    match text.strip_prefix(prefix) {
        Some(rest) => {
            proof_assert! { rest@ == text@.subsequence(prefix@.len(), text@.len()) };
            rest.strip_suffix(suffix)
        }
        None => None,
    }
}

/// `pnpm_time::unix_millis`: its `expect` never fails, because every
/// timestamp's milliseconds fit in an `i64`. The tests check
/// `pnpm_time::unix_millis` against this postcondition.
#[ensures(result@ == timestamp_nanos(timestamp).div_euclid(1_000_000))]
pub fn unix_millis(timestamp: Timestamp) -> i64 {
    proof_assert! { timestamp_range(timestamp); true };
    i64::try_from(timestamp.as_nanosecond().div_euclid(1_000_000))
        .expect("timestamp milliseconds fit in i64")
}

/// `pnpm_time::duration_minutes`: `None` exactly when the milliseconds
/// overflow an `i64`. The tests check `pnpm_time::duration_minutes` against
/// this postcondition.
#[ensures(match result {
    None => minutes@ * 60_000 < i64::MIN@ || i64::MAX@ < minutes@ * 60_000,
    Some(duration) => i64::MIN@ <= minutes@ * 60_000 && minutes@ * 60_000 <= i64::MAX@
        && duration_nanos(duration) == minutes@ * 60_000_000_000,
})]
pub fn duration_minutes(minutes: i64) -> Option<SignedDuration> {
    minutes.checked_mul(60_000).map(SignedDuration::from_millis)
}

/// Five minutes as a [`SignedDuration`], which `from_mins` makes with no
/// overflow to panic on.
#[ensures(duration_nanos(result) == 300_000_000_000)]
pub fn five_minutes() -> SignedDuration {
    SignedDuration::from_mins(5)
}

/// Reading a timestamp's milliseconds returns the count that made it.
#[ensures(match result {
    None => !is_timestamp_nanos(millis@ * 1_000_000),
    Some(read_back) => read_back == millis,
})]
pub fn millisecond_round_trip(millis: i64) -> Option<i64> {
    match Timestamp::from_millisecond(millis) {
        Ok(timestamp) => Some(timestamp.as_millisecond()),
        Err(_) => None,
    }
}

/// The time `age` before `now`, and the duration from it to `now`, which is
/// `age`.
#[ensures(match result {
    None => !is_timestamp_nanos(timestamp_nanos(now) - duration_nanos(age)),
    Some((cutoff, elapsed)) => timestamp_nanos(cutoff) == timestamp_nanos(now) - duration_nanos(age)
        && duration_nanos(elapsed) == duration_nanos(age),
})]
pub fn release_cutoff(now: Timestamp, age: SignedDuration) -> Option<(Timestamp, SignedDuration)> {
    match now.checked_sub(age) {
        Ok(cutoff) => Some((cutoff, now.duration_since(cutoff))),
        Err(_) => None,
    }
}

/// Whether `year` has a 29 February that jiff accepts.
#[ensures(result == (-9999 <= year@ && year@ <= 9999 && is_leap_year(year@)))]
pub fn has_leap_day(year: i16) -> bool {
    Date::new(year, 2, 29).is_ok()
}

/// The month of a date, which `date_exists` bounds.
#[ensures(1 <= result@ && result@ <= 12)]
pub fn month_of(date: Date) -> i8 {
    proof_assert! { date_exists(date); true };
    date.month()
}

/// The version `text` names, and the first release of the next major
/// version, such as the exclusive upper bound of a caret range. The
/// increment cannot overflow, because [`Version::parse`] bounds the major
/// number.
#[ensures(match result {
    None => true,
    Some((version, next)) => next.major@ == version.major@ + 1
        && precedence(version) < precedence(next),
})]
pub fn next_major(text: &str) -> Option<(Version, Version)> {
    match Version::parse(text) {
        Ok(version) => {
            let next = Version::new(version.major + 1, 0, 0);
            Some((version, next))
        }
        Err(_) => None,
    }
}

/// Whether [`Range::any`] admits `version`, which it does for a release
/// alone.
#[ensures(result == (version.pre_release@.len() == 0))]
pub fn admitted_by_any(version: &Version) -> bool {
    version.satisfies(&Range::any())
}

/// Whether `left` and `right` both admit the release `version`, read off
/// their intersection.
#[requires(version.pre_release@.len() == 0)]
#[ensures(result == (admits(*left, *version) && admits(*right, *version)))]
pub fn admitted_by_both(left: &Range, right: &Range, version: &Version) -> bool {
    match left.intersect(right) {
        Some(both) => both.satisfies(version),
        None => false,
    }
}

/// Whether `left` and `right` have no intersection, which shows that no
/// version satisfies both, prereleases included.
#[ensures(result ==> forall<version: Version> !(admits(*left, version) && admits(*right, version)))]
pub fn no_intersection(left: &Range, right: &Range) -> bool {
    left.intersect(right).is_none()
}
