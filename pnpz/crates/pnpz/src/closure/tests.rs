use super::reachable;
use crate::lockfile::{
    Closure,
    LockedPath,
};
use pnpz_nix_store::{
    NarHash,
    StorePath,
};
use pretty_assertions::assert_eq;

fn path(name: &str) -> StorePath {
    StorePath::from_base_name(&format!("1q8w6gl1ll0mwfkqc3c2yx005s6wwfrl-{name}")).unwrap()
}

fn closure(entries: &[(&str, &[&str])]) -> Closure {
    entries
        .iter()
        .map(|(name, references)| {
            let locked = LockedPath {
                nar_hash: NarHash::parse("sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=")
                    .unwrap(),
                nar_size: 120,
                references: references
                    .iter()
                    .copied()
                    .map(path)
                    .collect(),
            };
            (path(name), locked)
        })
        .collect()
}

#[test]
fn keeps_the_roots_and_what_they_refer_to() {
    let closure = closure(&[
        ("node", &["node", "openssl", "glibc"]),
        ("openssl", &["glibc"]),
        ("glibc", &[]),
        ("gcc", &["glibc"]),
    ]);

    let reached = reachable(&closure, &[&path("node")]).unwrap();

    let names: Vec<&str> = reached
        .keys()
        .map(StorePath::name)
        .collect();
    assert_eq!(names, ["glibc", "node", "openssl"]);
    assert_eq!(reached[&path("node")], closure[&path("node")]);
    assert_eq!(reachable(&closure, &[]).unwrap(), Closure::new());
}

#[test]
fn rejects_a_reference_the_closure_lacks() {
    let closure = closure(&[("node", &["openssl"])]);

    let error = reachable(&closure, &[&path("node")]).unwrap_err();

    let (node, openssl) = (path("node"), path("openssl"));
    assert_eq!(
        error.to_string(),
        format!("the lockfile names {openssl} as a reference of {node}, and does not lock it"),
    );
}
