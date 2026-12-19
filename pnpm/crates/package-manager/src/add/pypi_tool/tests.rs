use super::saved_specifiers;
use pnpm_registry::RangeSpecStyle;
use pretty_assertions::assert_eq;

#[test]
fn the_saved_specifiers_follow_the_range_style() {
    assert_eq!(saved_specifiers("4.0.1", RangeSpecStyle::Major), ">=4.0.1");
    assert_eq!(saved_specifiers("4.0.1", RangeSpecStyle::None), ">=4.0.1");
    assert_eq!(saved_specifiers("4.0.1", RangeSpecStyle::Minor), "~=4.0.1");
    assert_eq!(saved_specifiers("4.0.1", RangeSpecStyle::Patch), "==4.0.1");
    assert_eq!(saved_specifiers("4.0.1", RangeSpecStyle::Exact), "==4.0.1");
}
