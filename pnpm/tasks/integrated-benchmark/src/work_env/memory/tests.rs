use super::parse_peak_rss_bytes;

#[test]
fn parses_gnu_time_maximum_resident_set_size_as_bytes() {
    let output = "\
\tCommand being timed: \"bash install.bash\"
\tUser time (seconds): 1.23
\tSystem time (seconds): 0.45
\tMaximum resident set size (kbytes): 1048576
\tExit status: 0
";
    assert_eq!(parse_peak_rss_bytes(output), Some(1_048_576 * 1024));
}

#[test]
fn missing_maximum_resident_set_size_line_yields_none() {
    let output = "\
\tCommand being timed: \"bash install.bash\"
\tUser time (seconds): 1.23
\tExit status: 0
";
    assert_eq!(parse_peak_rss_bytes(output), None);
}

#[test]
fn non_numeric_kbytes_yields_none() {
    assert_eq!(parse_peak_rss_bytes("Maximum resident set size (kbytes): not-a-number\n"), None);
}
