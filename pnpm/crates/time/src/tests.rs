use super::{
    format_millis,
    format_rfc3339,
    format_seconds,
    parse_packument_timestamp,
    parse_rfc3339,
};

#[test]
fn serialized_precision_and_utc_offset_are_stable() {
    for (input, expected) in [
        ("2024-01-01T00:00:00Z", "2024-01-01T00:00:00+00:00"),
        ("2024-01-01T00:00:00.1Z", "2024-01-01T00:00:00.100+00:00"),
        ("2024-01-01T00:00:00.0001Z", "2024-01-01T00:00:00.000100+00:00"),
        ("2024-01-01T00:00:00.0000001Z", "2024-01-01T00:00:00.000000100+00:00"),
        ("2024-01-01T01:00:00+01:00", "2024-01-01T00:00:00+00:00"),
        ("1969-12-31T23:59:59.999999999Z", "1969-12-31T23:59:59.999999999+00:00"),
    ] {
        assert_eq!(format_rfc3339(parse_rfc3339(input).unwrap()), expected, "{input}");
    }
}

#[test]
fn fixed_precision_truncates_and_pads() {
    for (input, millis, seconds) in [
        ("2024-01-01T00:00:00Z", "2024-01-01T00:00:00.000Z", "2024-01-01T00:00:00Z"),
        ("2024-01-01T00:00:00.999999999Z", "2024-01-01T00:00:00.999Z", "2024-01-01T00:00:00Z"),
        ("1969-12-31T23:59:59.999999999Z", "1969-12-31T23:59:59.999Z", "1969-12-31T23:59:59Z"),
    ] {
        let timestamp = parse_rfc3339(input).unwrap();
        assert_eq!(format_millis(timestamp), millis);
        assert_eq!(format_seconds(timestamp), seconds);
    }
}

#[test]
fn strict_timestamps_require_seconds_and_an_offset() {
    for input in [
        "2024-01-01",
        "2024-01-01T00:00Z",
        "2024-01-01T00:00:00",
        "2024-01-01T00:00:00Z[UTC]",
        "2024-01-01T00:00:00+0000",
        "2024-02-30T00:00:00Z",
        "2024-01-01T00:00:éZ",
        "",
    ] {
        assert!(parse_rfc3339(input).is_err(), "{input}");
    }
}

#[test]
fn packument_timestamps_accept_only_documented_coarsened_forms() {
    for (input, expected) in [
        ("2024-02-29", "2024-02-29T00:00:00Z"),
        ("2024-02-29T10:15Z", "2024-02-29T10:15:00Z"),
        ("2024-02-29T10:15:30.123+01:00", "2024-02-29T09:15:30.123Z"),
    ] {
        assert_eq!(parse_packument_timestamp(input), Some(expected.parse().unwrap()));
    }
    for input in ["2024-02-29T10:15", "2024-02-29T10:15:30", "2024-02-30", "2024-02-29T10Z"] {
        assert_eq!(parse_packument_timestamp(input), None, "{input}");
    }
}

#[test]
fn long_fractions_keep_nanosecond_precision() {
    assert_eq!(
        parse_rfc3339("2024-01-01T00:00:00.123456789123Z").unwrap(),
        parse_rfc3339("2024-01-01T00:00:00.123456789Z").unwrap(),
    );
}

#[test]
fn leap_seconds_do_not_move_a_release_earlier() {
    assert_eq!(
        parse_rfc3339("2016-12-31T23:59:60.123Z").unwrap(),
        parse_rfc3339("2017-01-01T00:00:00.123Z").unwrap(),
    );
}

#[test]
fn scalar_timestamps_cover_the_entire_rfc3339_year_range() {
    for (input, expected) in [
        ("9999-12-31T23:59:59.999Z", 253_402_300_799_999),
        ("9999-12-31T22:59:59.999-01:00", 253_402_300_799_999),
        ("1969-12-31T23:59:59.999999999Z", -1),
        ("0000-01-01T00:00:00Z", -62_167_219_200_000),
    ] {
        assert_eq!(super::parse_rfc3339_millis(input), Ok(expected), "{input}");
    }
}

/// The fixed-format reading must give the general parser's answer for
/// every string it accepts, and must leave a leap second, a date or time
/// that does not exist, and a timestamp out of range to the general parser.
#[test]
fn utc_millis_spelling_agrees_with_the_general_parser() {
    let accepted = [
        "1970-01-01T00:00:00.000Z",
        "1969-12-31T23:59:59.999Z",
        "2000-02-29T12:34:56.789Z",
        "2024-03-01T00:00:00.001Z",
        "0000-01-01T00:00:00.000Z",
        "0000-02-29T00:00:00.000Z",
        "9999-12-31T23:59:59.999Z",
    ];
    for input in accepted {
        assert_eq!(
            super::utc_millis_nanos(input).map(Ok),
            Some(super::any_rfc3339_nanos(input)),
            "{input}",
        );
    }
    let refused = [
        "2016-12-31T23:59:60.000Z",
        "2023-02-29T00:00:00.000Z",
        "2024-04-31T00:00:00.000Z",
        "2024-13-01T00:00:00.000Z",
        "2024-00-01T00:00:00.000Z",
        "2024-01-00T00:00:00.000Z",
        "2024-01-01T24:00:00.000Z",
        "2024-01-01T00:60:00.000Z",
        "2024-01-01T00:00:00.000z",
        "2024-01-01t00:00:00.000Z",
        "2024-01-01T00:00:00.00Z",
        "2024-01-01T00:00:00.0000Z",
        "2024-01-01T00:00:00Z",
        "2024-01-01T00:00:00.000+00:00",
        "+2024-01-01T00:00:00.000Z",
        "2024-01-01T0a:00:00.000Z",
    ];
    for input in refused {
        assert_eq!(super::utc_millis_nanos(input), None, "{input}");
    }
}

/// Random timestamps in the fixed spelling, most of them valid, so the
/// calendar arithmetic is checked against the general parser across the
/// whole four-digit year range rather than at a few hand-picked dates.
#[test]
fn utc_millis_spelling_agrees_with_the_general_parser_on_random_dates() {
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % bound
    };
    for _ in 0..100_000 {
        let input = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            next(10_000),
            next(14),
            next(33),
            next(25),
            next(61),
            next(62),
            next(1_000),
        );
        let general = super::any_rfc3339_nanos(&input);
        match super::utc_millis_nanos(&input) {
            Some(nanos) => assert_eq!(Ok(nanos), general, "{input}"),
            None => assert!(
                general.is_err() || input.get(17..19) == Some("60"),
                "{input} is left to the general parser, which accepts it",
            ),
        }
    }
}

/// The bound on `decimal` is the value, not the number of digits, so a
/// run of digits too large for a `u32` is refused.
#[test]
fn decimal_reads_every_u32_and_refuses_larger_values() {
    assert_eq!(super::decimal(b"4294967295"), Some(u32::MAX));
    assert_eq!(super::decimal(b"00000000000000000001"), Some(1));
    assert_eq!(super::decimal(b"4294967296"), None);
}

/// On every date jiff can hold, the count is one more than on the date
/// before it, and 1970-01-01 counts zero, so the count agrees with jiff's
/// calendar on its whole domain.
#[test]
fn days_since_unix_epoch_counts_every_date() {
    assert_eq!(super::days_since_unix_epoch(jiff::civil::date(1970, 1, 1)), 0);
    let mut date = jiff::civil::Date::MIN;
    let mut days = super::days_since_unix_epoch(date);
    while let Ok(next_date) = date.tomorrow() {
        let next_days = super::days_since_unix_epoch(next_date);
        assert_eq!(next_days, days + 1, "{next_date}");
        date = next_date;
        days = next_days;
    }
    assert_eq!(date, jiff::civil::Date::MAX);
}
