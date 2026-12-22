use super::ParsedDocuments;
use pnpr_oci::ImageDocument;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use pnpr_storage::database::{
    Generation,
    PackageView,
};
use std::sync::Arc;

fn view(document: &ImageDocument, generation: u64) -> PackageView {
    PackageView {
        bytes: document.to_bytes().into(),
        generation: Generation { namespace: String::new(), value: generation },
    }
}

fn name() -> CanonicalPackageName {
    CanonicalPackageName::parse("demo", Ecosystem::Oci).unwrap()
}

#[test]
fn reuses_the_parse_of_the_same_generation() {
    let parsed = ParsedDocuments::default();
    let view = view(&ImageDocument::new("demo".to_owned()), 1);
    let first = parsed
        .parse::<ImageDocument>(&name(), &view)
        .unwrap();
    let second = parsed
        .parse::<ImageDocument>(&name(), &view)
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
}

#[test]
fn parses_again_at_a_new_generation() {
    let parsed = ParsedDocuments::default();
    let first =
        parsed.parse::<ImageDocument>(&name(), &view(&ImageDocument::new("demo".to_owned()), 1));
    let renamed = view(&ImageDocument::new("renamed".to_owned()), 2);
    let second = parsed
        .parse::<ImageDocument>(&name(), &renamed)
        .unwrap();
    assert_eq!(first.unwrap().name, "demo");
    assert_eq!(second.name, "renamed");
}

#[test]
fn keeps_the_newer_generation_when_an_older_read_finishes_last() {
    let parsed = ParsedDocuments::default();
    let newer = view(&ImageDocument::new("newer".to_owned()), 2);
    let cached = parsed
        .parse::<ImageDocument>(&name(), &newer)
        .unwrap();
    parsed
        .parse::<ImageDocument>(&name(), &view(&ImageDocument::new("older".to_owned()), 1))
        .unwrap();
    let again = parsed
        .parse::<ImageDocument>(&name(), &newer)
        .unwrap();
    assert!(Arc::ptr_eq(&cached, &again));
}
