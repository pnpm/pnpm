use super::fold_path_names;
use pretty_assertions::assert_eq;

#[test]
fn folds_spellings_of_one_entry_together() {
    for (left, right) in [
        ("a/Link", "A/link"),
        ("café/x", "CAFE\u{301}/X"),
        ("ΣΑΣ", "σας"),
        ("node_moduleſ", "node_modules"),
        ("package.jſon", "package.json"),
        ("straße", "STRASSE"),
        ("straße", "STRAẞE"),
    ] {
        assert_eq!(fold_path_names(left), fold_path_names(right), "{left} and {right}");
    }
}

#[test]
fn keeps_different_names_apart() {
    for (left, right) in [("café", "cafe"), ("a/b", "ab"), ("lib", "lib2")] {
        assert_ne!(fold_path_names(left), fold_path_names(right), "{left} and {right}");
    }
}
