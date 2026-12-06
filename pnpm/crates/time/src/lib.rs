//! Timestamp formats shared by pnpm and pnpr.

pub use pnpm_time_arithmetic::{
    release_cutoff,
    unix_millis,
};

use jiff::{
    Timestamp,
    civil::{
        Date,
        DateTime,
    },
    fmt::temporal::{
        DateTimeParser,
        DateTimePrinter,
    },
};

/// Parse an RFC 3339 timestamp, requiring seconds and an explicit offset.
pub fn parse_rfc3339(input: &str) -> Result<Timestamp, &'static str> {
    Timestamp::from_nanosecond(parse_rfc3339_nanos(input)?).map_err(|_| "timestamp out of range")
}

/// Parse RFC 3339 into Unix milliseconds, including the entire year 9999.
pub fn parse_rfc3339_millis(input: &str) -> Result<i64, &'static str> {
    i64::try_from(parse_rfc3339_nanos(input)?.div_euclid(1_000_000))
        .map_err(|_| "timestamp out of range")
}

fn parse_rfc3339_nanos(input: &str) -> Result<i128, &'static str> {
    utc_millis_nanos(input).map(Ok).unwrap_or_else(|| any_rfc3339_nanos(input))
}

fn any_rfc3339_nanos(input: &str) -> Result<i128, &'static str> {
    if input.len() < 20 || input.as_bytes().get(16) != Some(&b':') {
        return Err("invalid RFC 3339 timestamp");
    }
    let suffix = input
        .get(19..)
        .ok_or("invalid RFC 3339 timestamp")?;
    let offset = suffix
        .strip_prefix('.')
        .map(|fraction| fraction.trim_start_matches(|character: char| character.is_ascii_digit()))
        .unwrap_or(suffix);
    if !is_rfc3339_offset(offset) {
        return Err("invalid RFC 3339 offset");
    }
    let normalized;
    let parsed_input = if suffix.len() - offset.len() > 10 {
        normalized = format!("{}{offset}", &input[..29]);
        normalized.as_str()
    } else {
        input
    };
    let pieces = DateTimeParser::new()
        .parse_pieces(parsed_input)
        .map_err(|_| "invalid RFC 3339 timestamp")?;
    let civil = pieces
        .date()
        .to_datetime(pieces.time().ok_or("missing time")?);
    let offset = pieces.to_numeric_offset().ok_or("missing offset")?;
    let nanos = civil
        .duration_since(jiff::civil::date(1970, 1, 1).at(0, 0, 0, 0))
        .as_nanos()
        - i128::from(offset.seconds()) * 1_000_000_000;
    // Unix timestamps cannot represent leap seconds. Round forward so a release
    // never becomes eligible earlier than its recorded publication time.
    Ok(nanos + i128::from(input.get(17..19) == Some("60")) * 1_000_000_000)
}

/// Unix nanoseconds of `input` when it is spelled
/// `YYYY-MM-DDTHH:MM:SS.sssZ`, read without the general parser. That is the
/// spelling JavaScript's `Date#toISOString` writes, in which the npm registry
/// records publish times. `None` for any other spelling, and
/// for a second of `60` or a date or time that does not exist, all of which
/// [`any_rfc3339_nanos`] handles.
fn utc_millis_nanos(input: &str) -> Option<i128> {
    let bytes = input.as_bytes();
    if !has_utc_millis_layout(bytes) {
        return None;
    }
    let field = |range: std::ops::Range<usize>| decimal(&bytes[range]);
    let date = Date::new(
        i16::try_from(field(0..4)?).ok()?,
        i8::try_from(field(5..7)?).ok()?,
        i8::try_from(field(8..10)?).ok()?,
    )
    .ok()?;
    let time_of_day = second_of_day(field(11..13)?, field(14..16)?, field(17..19)?)?;
    let seconds = i128::from(days_since_unix_epoch(date)) * 86_400 + i128::from(time_of_day);
    Some(seconds * 1_000_000_000 + i128::from(field(20..23)?) * 1_000_000)
}

/// Whether `bytes` has the length and the separators of
/// `YYYY-MM-DDTHH:MM:SS.sssZ`. The digits are checked as they are read.
fn has_utc_millis_layout(bytes: &[u8]) -> bool {
    const SEPARATORS: [(usize, u8); 7] =
        [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':'), (19, b'.'), (23, b'Z')];
    bytes.len() == 24
        && SEPARATORS
            .iter()
            .all(|&(position, separator)| bytes[position] == separator)
}

/// Seconds since midnight, or `None` past `23:59:59`, which leaves a leap
/// second to the general parser.
fn second_of_day(hour: u32, minute: u32, second: u32) -> Option<u32> {
    (hour <= 23 && minute <= 59 && second <= 59).then(|| hour * 3_600 + minute * 60 + second)
}

/// The value of a run of ASCII digits, or `None` when one is not a digit
/// or the value does not fit in a `u32`.
fn decimal(digits: &[u8]) -> Option<u32> {
    digits
        .iter()
        .try_fold(0_u32, |value, &digit| {
            let digit_value = digit
                .is_ascii_digit()
                .then(|| u32::from(digit - b'0'))?;
            value.checked_mul(10)?.checked_add(digit_value)
        })
}

/// Days from 1970-01-01 to `date` in the proleptic Gregorian calendar,
/// counting the years from March so that a leap day ends its year.
fn days_since_unix_epoch(date: Date) -> i64 {
    let month = i64::from(date.month());
    let year = i64::from(date.year()) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + i64::from(date.day()) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn is_rfc3339_offset(offset: &str) -> bool {
    let bytes = offset.as_bytes();
    matches!(offset, "Z" | "z")
        || (bytes.len() == 6
            && matches!(bytes[0], b'+' | b'-')
            && bytes[3] == b':'
            && &bytes[1..3] <= b"23")
}

/// Parse registry timestamps, including UTC minute and date precision.
#[must_use]
pub fn parse_packument_timestamp(input: &str) -> Option<Timestamp> {
    if let Ok(timestamp) = parse_rfc3339(input) {
        return Some(timestamp);
    }
    let civil = DateTime::strptime("%Y-%m-%dT%H:%MZ", input)
        .ok()
        .or_else(|| {
            Date::strptime("%Y-%m-%d", input)
                .ok()
                .map(|date| date.at(0, 0, 0, 0))
        })?;
    civil
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()
        .map(|date| date.timestamp())
}

/// Format UTC with millisecond precision, as JavaScript's `Date#toISOString`.
#[must_use]
pub fn format_millis(timestamp: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(3))
        .timestamp_to_string(&timestamp)
}

/// Format UTC with whole-second precision.
#[must_use]
pub fn format_seconds(timestamp: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(0))
        .timestamp_to_string(&timestamp)
}

/// Format UTC with a numeric offset and fractional precision in groups of three.
#[must_use]
pub fn format_rfc3339(timestamp: Timestamp) -> String {
    let nanos = timestamp.subsec_nanosecond();
    let precision = if nanos == 0 {
        0
    } else if nanos % 1_000_000 == 0 {
        3
    } else if nanos % 1_000 == 0 {
        6
    } else {
        9
    };
    let mut text = DateTimePrinter::new()
        .precision(Some(precision))
        .timestamp_to_string(&timestamp);
    text.pop();
    text.push_str("+00:00");
    text
}

#[cfg(test)]
mod tests;
