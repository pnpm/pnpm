use pnpr_package_name::CanonicalPackageName;

use super::PackumentWriteOrder;

fn foo() -> CanonicalPackageName {
    CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap()
}

#[test]
fn a_fetch_stays_current_until_a_later_fetch_commits() {
    let order = PackumentWriteOrder::default();
    let first = order.begin_fetch();
    let second = order.begin_fetch();

    order.commit_stored("ns".to_owned(), &foo(), first);
    assert!(order.is_current("ns".to_owned(), &foo(), first));
    assert!(order.is_current("ns".to_owned(), &foo(), second), "a later fetch that stored nothing");

    order.commit_stored("ns".to_owned(), &foo(), second);
    assert!(!order.is_current("ns".to_owned(), &foo(), first));
    assert!(order.is_current("ns".to_owned(), &foo(), second));
}
