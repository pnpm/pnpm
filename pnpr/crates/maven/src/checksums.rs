use base64::{
    Engine as _,
    engine::general_purpose::STANDARD,
};
use serde::{
    Deserialize,
    Serialize,
};
use sha2::{
    Digest as _,
    Sha256,
    Sha512,
};
use ssri::{
    Algorithm,
    Integrity,
    IntegrityOpts,
};
use std::fmt::Write as _;

/// Sidecar checksum algorithms supported by Maven 2 repositories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChecksumAlgorithm {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl ChecksumAlgorithm {
    /// Lowercase file extension without a leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
        }
    }

    /// Parses a file extension (without leading dot) into an algorithm.
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "md5" => Some(Self::Md5),
            "sha1" => Some(Self::Sha1),
            "sha256" => Some(Self::Sha256),
            "sha512" => Some(Self::Sha512),
            _ => None,
        }
    }

    /// Number of lowercase hexadecimal characters expected for this digest.
    #[must_use]
    pub const fn expected_hex_len(self) -> usize {
        match self {
            Self::Md5 => 32,
            Self::Sha1 => 40,
            Self::Sha256 => 64,
            Self::Sha512 => 128,
        }
    }

    /// Maps SHA algorithms to SRI algorithms for verified streaming; returns `None` for MD5.
    #[must_use]
    pub const fn ssri_algorithm(self) -> Option<Algorithm> {
        match self {
            Self::Md5 => None,
            Self::Sha1 => Some(Algorithm::Sha1),
            Self::Sha256 => Some(Algorithm::Sha256),
            Self::Sha512 => Some(Algorithm::Sha512),
        }
    }
}

/// Hexadecimal digests stored for each Maven artifact file.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ArtifactDigests {
    pub md5: Option<String>,
    pub sha1: Option<String>,
    pub sha256: String,
    pub sha512: Option<String>,
}

impl ArtifactDigests {
    /// Computes all four Maven sidecar digests for a complete artifact payload.
    #[must_use]
    pub fn compute_all(bytes: &[u8]) -> Self {
        let mut hasher = DigestHasher::new();
        hasher.update(bytes);
        hasher.finalize()
    }

    /// Returns the stored lowercase hex digest for `algorithm`, if available.
    #[must_use]
    pub fn get(&self, algorithm: ChecksumAlgorithm) -> Option<&str> {
        match algorithm {
            ChecksumAlgorithm::Md5 => self.md5.as_deref(),
            ChecksumAlgorithm::Sha1 => self.sha1.as_deref(),
            ChecksumAlgorithm::Sha256 => Some(self.sha256.as_str()),
            ChecksumAlgorithm::Sha512 => self.sha512.as_deref(),
        }
    }

    /// Verifies that `checksum_text` encodes the same digest as this artifact.
    #[must_use]
    pub fn verify(&self, algorithm: ChecksumAlgorithm, checksum_text: &str) -> bool {
        let Some(expected) = self.get(algorithm) else {
            return false;
        };
        let Some(actual) = parse_checksum_text(checksum_text, algorithm) else {
            return false;
        };
        actual == expected
    }
}

/// Streaming multi-algorithm digest builder for Maven artifacts.
pub struct DigestHasher {
    md5: crate::md5::Md5Hasher,
    sha1: IntegrityOpts,
    sha256: Sha256,
    sha512: Sha512,
}

impl Default for DigestHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl DigestHasher {
    /// Creates an empty incremental hasher for MD5, SHA-1, SHA-256, and SHA-512.
    #[must_use]
    pub fn new() -> Self {
        Self {
            md5: crate::md5::Md5Hasher::new(),
            sha1: IntegrityOpts::new().algorithm(Algorithm::Sha1),
            sha256: Sha256::new(),
            sha512: Sha512::new(),
        }
    }

    /// Feeds the next chunk of artifact bytes into all four hashers.
    pub fn update(&mut self, bytes: &[u8]) {
        self.md5.update(bytes);
        self.sha1.input(bytes);
        self.sha256.update(bytes);
        self.sha512.update(bytes);
    }

    /// Finalizes all four digests into an [`ArtifactDigests`].
    #[must_use]
    pub fn finalize(self) -> ArtifactDigests {
        let md5 = lower_hex(&self.md5.finalize());
        let sha1_encoded = &self.sha1.result().hashes[0].digest;
        let sha1 = lower_hex(&STANDARD.decode(sha1_encoded).unwrap_or_default());
        let sha256 = lower_hex(&self.sha256.finalize());
        let sha512 = lower_hex(&self.sha512.finalize());
        ArtifactDigests { md5: Some(md5), sha1: Some(sha1), sha256, sha512: Some(sha512) }
    }
}

/// Extracts a normalized lowercase hex digest from Maven checksum file text.
///
/// Accepts bare hex strings, GNU coreutils `<hex>  <filename>` lines, and
/// BSD-style `<ALG> (<filename>) = <hex>` lines.
#[must_use]
pub fn parse_checksum_text(text: &str, algorithm: ChecksumAlgorithm) -> Option<String> {
    let trimmed = text.trim();
    let expected_len = algorithm.expected_hex_len();
    let first = trimmed.split_whitespace().next()?;
    let candidate = if is_hex_digest(first, expected_len) {
        first
    } else if let Some((_, after_eq)) = trimmed.rsplit_once('=') {
        after_eq.trim()
    } else {
        return None;
    };
    is_hex_digest(candidate, expected_len).then(|| candidate.to_ascii_lowercase())
}

fn is_hex_digest(candidate: &str, expected_len: usize) -> bool {
    candidate.len() == expected_len && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Converts a Maven `.sha1`/`.sha256`/`.sha512` checksum body into an `ssri::Integrity`.
#[must_use]
pub fn parse_upstream_integrity(text: &str, algorithm: ChecksumAlgorithm) -> Option<Integrity> {
    let ssri_alg = algorithm.ssri_algorithm()?;
    let hex = parse_checksum_text(text, algorithm)?;
    Integrity::from_hex(&hex, ssri_alg).ok()
}

fn lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
