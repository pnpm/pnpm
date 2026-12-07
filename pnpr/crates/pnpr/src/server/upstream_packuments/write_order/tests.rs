use pnpr_package_name::CanonicalPackageName;

use super::{
    Currency,
    PackumentWriteOrder,
};

fn foo() -> CanonicalPackageName {
    CanonicalPackageName::parse("foo", pnpr_package_name::Ecosystem::Npm).unwrap()
}

fn mark(order: &PackumentWriteOrder, fetch_seq: u64) -> Option<(u64, Option<u64>)> {
    match order.currency("ns".to_owned(), &foo(), fetch_seq) {
        Currency::Current(mark) => mark.map(|mark| (mark.seq, mark.previous)),
        Currency::Superseded => panic!("fetch {fetch_seq} is superseded"),
    }
}

#[test]
fn a_fetch_stays_current_until_a_later_fetch_commits() {
    let order = PackumentWriteOrder::default();
    let first = order.begin_fetch();
    let second = order.begin_fetch();

    assert_eq!(mark(&order, first), None, "nothing committed yet");
    order.commit_stored("ns".to_owned(), &foo(), first);
    assert_eq!(mark(&order, first), Some((first, None)));
    assert_eq!(mark(&order, second), Some((first, None)), "a later fetch that stored nothing");

    order.commit_stored("ns".to_owned(), &foo(), second);
    assert_eq!(order.currency("ns".to_owned(), &foo(), first), Currency::Superseded);
    assert_eq!(mark(&order, second), Some((second, Some(first))));
}
