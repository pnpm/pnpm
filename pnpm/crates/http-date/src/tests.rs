use super::{
    http_date,
    normalize_http_date,
};
use jiff::Timestamp;

#[test]
fn http_date_is_none_exactly_before_1970() {
    let before = Timestamp::from_nanosecond(-1).unwrap();
    assert_eq!(http_date(before), None);
    assert_eq!(http_date(Timestamp::UNIX_EPOCH).as_deref(), Some("Thu, 01 Jan 1970 00:00:00 GMT"));
}

#[test]
fn http_date_formats_the_latest_timestamp() {
    assert_eq!(http_date(Timestamp::MAX).as_deref(), Some("Thu, 30 Dec 9999 22:00:00 GMT"));
}

#[test]
fn normalize_http_date_reads_every_form() {
    for text in [
        "Sun, 06 Nov 1994 08:49:37 GMT",
        "Sunday, 06-Nov-94 08:49:37 GMT",
        "Sun Nov  6 08:49:37 1994",
    ] {
        assert_eq!(
            normalize_http_date(text).as_deref(),
            Some("Sun, 06 Nov 1994 08:49:37 GMT"),
            "{text}",
        );
    }
}

#[test]
fn normalize_http_date_rejects_other_text() {
    assert_eq!(normalize_http_date("not-a-date"), None);
    assert_eq!(normalize_http_date("Wed, 31 Dec 1969 23:59:59 GMT"), None);
}
