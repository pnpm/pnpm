//! The [`ssri`] methods on an [`Integrity`]. Those that read its first hash
//! panic on an integrity that holds none, such as the one an empty string
//! parses into.
//!
//! No test runs these methods. Each contract was checked against the
//! method's source when it was written.
//!
//! These contracts leave out [`Integrity::to_hex`], which also decodes the
//! first hash's digest as base64 and panics when it is not base64.

use creusot_std::macros::{
    ensures,
    extern_spec,
    logic,
    requires,
};
use ssri::{
    Algorithm,
    Error,
    Integrity,
    IntegrityChecker,
};

/// Whether `integrity` holds at least one hash.
#[logic(open)]
pub fn has_hash(integrity: Integrity) -> bool {
    pearlite! { integrity.hashes@.len() > 0 }
}

extern_spec! {
    impl Integrity {
        #[requires(has_hash(*self))]
        fn pick_algorithm(&self) -> Algorithm;

        #[requires(has_hash(*self))]
        fn check<Data: AsRef<[u8]>>(&self, data: Data) -> Result<Algorithm, Error>;

        #[requires(has_hash(*other))]
        fn matches(&self, other: &Integrity) -> Option<Algorithm>;

        #[ensures(match result {
            Ok(integrity) => integrity.hashes@.len() == 1,
            Err(_) => true,
        })]
        fn from_hex<Hex: AsRef<[u8]>>(hex: Hex, algorithm: Algorithm) -> Result<Integrity, Error>;
    }

    impl Clone for Integrity {
        #[ensures(result == *self)]
        fn clone(&self) -> Integrity;
    }

    impl IntegrityChecker {
        #[requires(has_hash(sri))]
        fn new(sri: Integrity) -> IntegrityChecker;
    }
}
