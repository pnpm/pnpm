use super::is_supported_hyperfine;

#[test]
fn only_hyperfine_2_is_supported() {
    assert!(is_supported_hyperfine("hyperfine 2.0.0\n"));
    assert!(!is_supported_hyperfine("hyperfine 1.18.0\n"));
    assert!(!is_supported_hyperfine("hyperfine 20.0.0\n"));
    assert!(!is_supported_hyperfine(""));
}
