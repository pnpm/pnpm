//! The contracts in `ssri_model`. Those with a precondition and no
//! postcondition are checked by the method returning.

use super::config;
use proptest::{
    collection::vec,
    prelude::*,
    sample::select,
};
use ssri::{
    Algorithm,
    Hash,
    Integrity,
    IntegrityChecker,
};

/// `ssri_model::has_hash`.
fn has_hash(integrity: &Integrity) -> bool {
    !integrity.hashes.is_empty()
}

fn algorithms() -> impl Strategy<Value = Algorithm> {
    select(vec![
        Algorithm::Sha512,
        Algorithm::Sha384,
        Algorithm::Sha256,
        Algorithm::Sha1,
        Algorithm::Xxh3,
    ])
}

/// Integrities of `hash_counts` hashes, whose digests need not be base64,
/// since the fields are public and any value of them is an integrity.
fn integrities(hash_counts: std::ops::Range<usize>) -> impl Strategy<Value = Integrity> {
    let hash = (algorithms(), "[A-Za-z0-9+/=]{0,12}").prop_map(|(algorithm, digest)| Hash {
        algorithm,
        digest,
    });
    vec(hash, hash_counts).prop_map(|hashes| Integrity { hashes })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    #[expect(clippy::disallowed_methods, reason = "these are the methods the contracts describe")]
    fn methods_return_where_model_admits(
        integrity in integrities(1..4),
        other in integrities(0..4),
        data in vec(any::<u8>(), 0..32),
    ) {
        prop_assert!(has_hash(&integrity));
        integrity.pick_algorithm();
        let _ = integrity.check(&data);
        other.matches(&integrity);
        IntegrityChecker::new(integrity);
    }

    #[test]
    fn from_hex_matches_model(hex in "[0-9a-fA-Fg]{0,9}", algorithm in algorithms()) {
        if let Ok(integrity) = Integrity::from_hex(&hex, algorithm) {
            prop_assert_eq!(integrity.hashes.len(), 1);
        }
    }

    #[test]
    fn clone_matches_model(integrity in integrities(0..4)) {
        prop_assert_eq!(&integrity.clone(), &integrity);
    }
}
