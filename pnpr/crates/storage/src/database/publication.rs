//! The types of an atomic publication: the documents a request commits
//! together, the publication that records what it introduced, and the
//! recorded outcome a retry of the request gets back.

use super::Generation;
use crate::HostedDocumentVersion;
use pnpr_package_name::Ecosystem;
use std::collections::BTreeMap;

/// The release record of each version a document introduces, by version:
/// the exact bytes the registry accepts with the version and serves at its
/// record route.
pub type ReleaseRecords = BTreeMap<String, Vec<u8>>;

/// One package document of a publication.
#[derive(Debug, Clone)]
pub struct BatchDocument {
    pub ecosystem: Ecosystem,
    /// The canonical package name.
    pub name: String,
    pub bytes: Vec<u8>,
    /// The stored document `bytes` was computed from; `None` when there was
    /// none.
    pub expected: Option<HostedDocumentVersion>,
    /// Who published the package, recorded with every dist-tag the document
    /// moves.
    pub principal: Option<String>,
    /// The release records of the versions the document introduces. A
    /// version the store already holds keeps the record it was accepted
    /// with.
    pub records: ReleaseRecords,
}

/// An artifact a publication introduced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactMember {
    pub ecosystem: Ecosystem,
    pub name: String,
    /// The version the artifact belongs to; empty when the ecosystem's
    /// document does not tie the artifact to one here.
    pub version: String,
    /// The artifact's identity: an npm archive's integrity, another
    /// ecosystem's file name.
    pub artifact: String,
}

/// How a publication's principal authenticated, recorded with the
/// publication and reported by its publication statement. A publication
/// recorded before this evidence existed has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationEvidence {
    /// The principal kind, as `PrincipalKind` spells it in kebab-case:
    /// `user-token`, `interactive-session`, or `oidc-workload`.
    pub principal_kind: String,
    /// The OIDC workload's issuer, subject, and matched claims as JSON, for
    /// an `oidc-workload` publication.
    pub workload: Option<String>,
    /// Whether the version was staged before it was released.
    pub staged: bool,
    /// The principal that approved a staged version.
    pub approver: Option<String>,
}

/// Who sent a publication request, what identifies it for a retry, and how
/// the principal authenticated.
#[derive(Debug, Clone)]
pub struct PublicationRequest {
    /// The stable principal that sent it.
    pub principal: String,
    /// The client's idempotency key, or one derived from `request_digest`
    /// for a client that sent none.
    pub idempotency_key: String,
    /// The digest of the whole request.
    pub request_digest: String,
    /// The name the publisher gave the publication.
    pub name: Option<String>,
    /// How the principal authenticated, when the request records it.
    pub evidence: Option<PublicationEvidence>,
}

/// What a committed request produced, as recorded for its retries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedOutcome {
    pub namespace: String,
    pub generation: u64,
    pub publication: Option<u64>,
}

/// The result of committing a publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicationCommit {
    /// The generation that holds the request's documents.
    pub generation: Generation,
    /// The publication the commit recorded, when it introduced an artifact.
    pub publication: Option<u64>,
    /// The request had already committed, and this is its recorded outcome.
    pub replayed: bool,
}

/// A committed publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub namespace: String,
    /// The generation that committed it.
    pub id: u64,
    pub name: Option<String>,
    pub publisher: Option<String>,
    pub committed_at: String,
    pub members: Vec<ArtifactMember>,
    /// How the publisher authenticated; `None` for a publication recorded
    /// before this evidence existed.
    pub principal_kind: Option<String>,
    /// The OIDC workload that published, as JSON, when it did.
    pub workload: Option<String>,
    /// Whether the version was staged before it was released.
    pub staged: bool,
    /// The principal that approved a staged version.
    pub approver: Option<String>,
}
