use super::calc_env_hash;
use pretty_assertions::{
    assert_eq,
    assert_ne,
};

#[test]
fn unset_differs_from_empty() {
    assert_ne!(calc_env_hash([("CC", None)]), calc_env_hash([("CC", Some(""))]));
}

#[test]
fn order_does_not_change_the_hash() {
    assert_eq!(
        calc_env_hash([("CC", Some("gcc")), ("CXX", Some("g++"))]),
        calc_env_hash([("CXX", Some("g++")), ("CC", Some("gcc"))]),
    );
}

#[test]
fn names_are_part_of_the_hash() {
    assert_ne!(calc_env_hash([("CC", Some("gcc"))]), calc_env_hash([("CXX", Some("gcc"))]));
}

#[test]
fn values_are_part_of_the_hash() {
    assert_ne!(calc_env_hash([("CC", Some("gcc"))]), calc_env_hash([("CC", Some("clang"))]));
}
