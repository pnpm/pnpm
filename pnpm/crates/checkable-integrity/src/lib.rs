//! Subresource integrities that hold at least one hash.
//!
//! ssri parses an empty string into an [`Integrity`] that holds no hash, and
//! the methods that check bytes against an integrity read its first hash, so
//! they panic on that one. Each type here wraps only an integrity that holds
//! a hash.
//!
//! `.config/clippy.toml` forbids the panicking methods on [`Integrity`]
//! itself, and names the method here to call instead.

use ssri::{
    Algorithm,
    Error,
    Integrity,
    IntegrityChecker,
};

/// A borrowed [`Integrity`] that holds at least one hash.
#[derive(Debug, Clone, Copy)]
pub struct CheckableIntegrity<'integrity>(&'integrity Integrity);

impl<'integrity> CheckableIntegrity<'integrity> {
    /// `integrity`, or `None` when it holds no hash, which pins no bytes.
    #[must_use]
    pub fn new(integrity: &'integrity Integrity) -> Option<Self> {
        if integrity.hashes.is_empty() {
            return None;
        }
        Some(CheckableIntegrity(integrity))
    }

    #[must_use]
    pub fn integrity(self) -> &'integrity Integrity {
        self.0
    }

    /// The algorithm of the first hash, the one [`Self::check`] and
    /// [`Self::checker`] check bytes with.
    #[must_use]
    #[expect(clippy::disallowed_methods, reason = "the wrapper the lint points to")]
    pub fn pick_algorithm(self) -> Algorithm {
        self.0.pick_algorithm()
    }

    /// Check `data` against the integrity. `Ok` holds the algorithm that
    /// matched.
    #[expect(clippy::disallowed_methods, reason = "the wrapper the lint points to")]
    pub fn check<Data: AsRef<[u8]>>(self, data: Data) -> Result<Algorithm, Error> {
        self.0.check(data)
    }

    /// The integrity, owned.
    #[must_use]
    pub fn into_owned(self) -> OwnedCheckableIntegrity {
        OwnedCheckableIntegrity(self.0.clone())
    }

    /// A checker that takes the bytes in chunks.
    #[must_use]
    #[expect(clippy::disallowed_methods, reason = "the wrapper the lint points to")]
    pub fn checker(self) -> IntegrityChecker {
        IntegrityChecker::new(self.0.clone())
    }

    /// The algorithm of the integrity's first hash, when `candidate` holds a
    /// hash with that algorithm equal to one the integrity holds. `None`
    /// otherwise.
    #[must_use]
    #[expect(clippy::disallowed_methods, reason = "the wrapper the lint points to")]
    pub fn matched_by(self, candidate: &Integrity) -> Option<Algorithm> {
        candidate.matches(self.0)
    }
}

/// An owned [`Integrity`] that holds at least one hash.
#[derive(Debug, Clone)]
pub struct OwnedCheckableIntegrity(Integrity);

impl OwnedCheckableIntegrity {
    /// `integrity`, or `None` when it holds no hash.
    #[must_use]
    pub fn new(integrity: Integrity) -> Option<Self> {
        if integrity.hashes.is_empty() {
            return None;
        }
        Some(OwnedCheckableIntegrity(integrity))
    }

    /// The integrity whose one hash is `algorithm` with the digest that
    /// `hex` spells.
    pub fn from_hex(hex: &str, algorithm: Algorithm) -> Result<Self, Error> {
        Integrity::from_hex(hex, algorithm).map(OwnedCheckableIntegrity)
    }

    /// The integrity, borrowed.
    #[must_use]
    pub fn as_checkable(&self) -> CheckableIntegrity<'_> {
        CheckableIntegrity(&self.0)
    }

    #[must_use]
    pub fn integrity(&self) -> &Integrity {
        &self.0
    }

    #[must_use]
    pub fn into_integrity(self) -> Integrity {
        self.0
    }
}

#[cfg(test)]
mod tests;
