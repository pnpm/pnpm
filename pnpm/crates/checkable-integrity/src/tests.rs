use super::{
    CheckableIntegrity,
    OwnedCheckableIntegrity,
};
use ssri::{
    Algorithm,
    Integrity,
    IntegrityOpts,
};

fn sha512_of(data: &[u8]) -> Integrity {
    IntegrityOpts::new()
        .algorithm(Algorithm::Sha512)
        .chain(data)
        .result()
}

#[test]
fn an_integrity_with_no_hash_is_not_checkable() {
    let empty: Integrity = "".parse().unwrap();
    assert!(CheckableIntegrity::new(&empty).is_none());
    assert!(OwnedCheckableIntegrity::new(empty).is_none());
}

#[test]
fn checks_bytes_against_its_hash() {
    let integrity = sha512_of(b"bytes");
    let checkable = CheckableIntegrity::new(&integrity).unwrap();
    assert_eq!(checkable.pick_algorithm(), Algorithm::Sha512);
    assert_eq!(checkable.check(b"bytes").unwrap(), Algorithm::Sha512);
    assert!(checkable.check(b"other").is_err());
    let mut checker = checkable.checker();
    checker.input(b"by");
    checker.input(b"tes");
    assert_eq!(checker.result().unwrap(), Algorithm::Sha512);
}

#[test]
fn from_hex_holds_the_one_hash_it_spells() {
    let hex = "e21bf1d18b7ce29d1cd45f6d8e0e8bcd0a4ca8ba";
    let owned = OwnedCheckableIntegrity::from_hex(hex, Algorithm::Sha1).unwrap();
    assert_eq!(owned.integrity().to_string(), "sha1-4hvx0Yt84p0c1F9tjg6LzQpMqLo=");
    assert_eq!(owned.as_checkable().pick_algorithm(), Algorithm::Sha1);
    assert!(OwnedCheckableIntegrity::from_hex("not hex", Algorithm::Sha1).is_err());
}

#[test]
fn matched_by_compares_the_hashes_of_the_first_algorithm() {
    let integrity = sha512_of(b"bytes");
    let checkable = CheckableIntegrity::new(&integrity).unwrap();
    let both = sha512_of(b"bytes").concat("sha1-AAAA".parse().unwrap());
    assert_eq!(checkable.matched_by(&both), Some(Algorithm::Sha512));
    assert_eq!(checkable.matched_by(&sha512_of(b"other")), None);
    assert_eq!(checkable.matched_by(&"".parse().unwrap()), None);
}
