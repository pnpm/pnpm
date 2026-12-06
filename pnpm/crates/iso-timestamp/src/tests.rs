use super::{
    days_since_unix_epoch,
    decimal,
    is_date,
    unix_millis,
};
use jiff::{
    Timestamp,
    civil::Date,
};
use pretty_assertions::assert_eq;

/// A generator of reproducible pseudo-random numbers below a bound.
fn xorshift(mut state: u64) -> impl FnMut(u64) -> u64 {
    move |bound| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % bound
    }
}

#[test]
fn unix_millis_reads_the_ends_of_the_range() {
    for (input, expected) in [
        ("1970-01-01T00:00:00.000Z", Some(0)),
        ("1969-12-31T23:59:59.999Z", Some(-1)),
        ("0000-01-01T00:00:00.000Z", Some(-62_167_219_200_000)),
        ("9999-12-31T23:59:59.999Z", Some(253_402_300_799_999)),
        ("2016-12-31T23:59:60.000Z", None),
        ("2024-01-01T00:00:00.000+00:00", None),
        ("+2024-01-01T00:00:00.000Z", None),
    ] {
        assert_eq!(unix_millis(input.as_bytes()), expected, "{input}");
    }
}

/// Random spellings, a few of them of a date or a time that does not exist,
/// so the calendar arithmetic is checked across the whole four-digit year
/// range rather than at a few hand-picked dates.
#[test]
fn unix_millis_agrees_with_jiff_on_random_inputs() {
    let mut next = xorshift(0x2545_F491_4F6C_DD1D);
    for _ in 0..100_000 {
        let second = next(62);
        let input = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{second:02}.{:03}Z",
            next(10_000),
            next(14),
            next(33),
            next(25),
            next(61),
            next(1_000),
        );
        let expected = input
            .parse::<Timestamp>()
            .ok()
            .filter(|_| second < 60)
            .map(Timestamp::as_millisecond);
        assert_eq!(unix_millis(input.as_bytes()), expected, "{input}");
    }
}

/// A byte that is not a digit, in any field, refuses the whole input.
#[test]
fn unix_millis_refuses_a_non_digit_in_any_field() {
    let valid = b"2024-02-29T12:34:56.789Z";
    for position in (0..valid.len()).filter(|position| valid[*position].is_ascii_digit()) {
        for byte in *b"/: a" {
            let mut input = *valid;
            input[position] = byte;
            assert_eq!(unix_millis(&input), None, "{}", String::from_utf8_lossy(&input));
        }
    }
}

#[test]
fn decimal_reads_every_run_of_up_to_four_digits() {
    for (width, end) in [(1, 10), (2, 100), (3, 1_000), (4, 10_000)] {
        for value in 0..end {
            let digits = format!("{value:0width$}");
            assert_eq!(decimal(digits.as_bytes()), Some(value), "{digits}");
        }
    }
    assert_eq!(decimal(b""), Some(0));
}

#[test]
fn is_date_agrees_with_jiff_on_every_year_month_and_day() {
    for year in 0..=9999 {
        for month in 0..=13 {
            for day in 0..=32 {
                let exists = Date::new(year, month, day).is_ok();
                assert_eq!(
                    is_date(
                        year.unsigned_abs().into(),
                        month.unsigned_abs().into(),
                        day.unsigned_abs().into()
                    ),
                    exists,
                    "{year:04}-{month:02}-{day:02}",
                );
            }
        }
    }
}

/// On every date from 0000-01-01 to 9999-12-31, the count is one more than
/// on the date before it, and 1970-01-01 counts zero, so the count agrees
/// with jiff's calendar on that whole range.
#[test]
fn days_since_unix_epoch_counts_every_date() {
    let count = |date: Date| {
        days_since_unix_epoch(
            date.year().unsigned_abs().into(),
            date.month().unsigned_abs().into(),
            date.day().unsigned_abs().into(),
        )
    };
    assert_eq!(count(jiff::civil::date(1970, 1, 1)), 0);
    let mut date = jiff::civil::date(0, 1, 1);
    let mut days = count(date);
    while date < jiff::civil::date(9999, 12, 31) {
        let next_date = date.tomorrow().expect("a date before 9999-12-31 has a tomorrow");
        let next_days = count(next_date);
        assert_eq!(next_days, days + 1, "{next_date}");
        date = next_date;
        days = next_days;
    }
}
