use super::override_conflict_warning;
use std::collections::BTreeSet;

#[test]
fn conflict_warning_sanitizes_selectors() {
    let warning = override_conflict_warning(
        "foo@>=1\n[WARN] forged",
        &BTreeSet::from(["foo@<2\u{1b}[31m".to_string()]),
    );
    assert!(!warning.contains('\n'), "{warning}");
    assert!(!warning.contains('\u{1b}'), "{warning}");
}
