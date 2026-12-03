use crate::resolve::AppliedPolicies;
use pnpm_lockfile::{
    Lockfile,
    TarballRevision,
};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Result of [`crate::PnprClient::resolve`].
#[derive(Debug)]
#[must_use]
pub struct ResolveOutcome {
    /// The resolved lockfile, ready for a headless install.
    pub lockfile: Lockfile,
    pub stats: Stats,
    pub applied_policies: Option<AppliedPolicies>,
    pub allowed_picks: Vec<String>,
}

/// Resolution statistics from the response. Field names mirror the
/// server's camelCase JSON.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Stats {
    pub total_packages: u64,
}

/// One resolved tarball package, surfaced from a streamed `package`
/// frame as the server's resolution yields it. Carries exactly what the
/// caller needs to start fetching the tarball before the full lockfile
/// arrives.
#[derive(Debug, Clone)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "Mirrors the /-/pnpr/v0/resolve package frame."
    )
)]
pub struct ResolvedPackage {
    /// Canonical `name@version` identifier.
    pub id: String,
    pub name: String,
    pub version: String,
    /// Subresource-integrity string (`sha512-...`).
    pub integrity: String,
    /// The resolver's `dist.tarball` URL.
    pub tarball: String,
    /// `dist.unpackedSize` from the server-side resolve, when the registry
    /// published one. Sizes the decompression buffer exactly and prioritizes
    /// the largest pending downloads when the connection pool is saturated.
    pub unpacked_size: Option<usize>,
    /// `dist.fileCount` from the server-side resolve, when the registry
    /// published one. The per-file term of the download priority's
    /// pipeline-work estimate.
    pub file_count: Option<usize>,
    /// Registry artifact revision, when the server resolved an immutable
    /// integrity-addressed artifact.
    pub revision: Option<TarballRevision>,
    /// `dist.pnpr.requiresBuild` from the server-side resolve, when the
    /// registry derived it from the tarball's own bytes.
    pub requires_build: Option<bool>,
}

/// Resolver protocol version this client speaks.
pub const RESOLVER_PROTOCOL_VERSION: u32 = 0;

/// Shared artifacts protocol version this client speaks.
pub const ARTIFACTS_PROTOCOL_VERSION: u32 = 0;

#[derive(Default, Deserialize)]
pub(super) struct HandshakeResponse {
    #[serde(default)]
    pub(super) pnpr: HandshakeCapability,
}

#[derive(Default, Clone, Deserialize)]
pub struct HandshakeCapability {
    #[serde(default)]
    pub protocols: BTreeMap<String, ProtocolCapability>,
}

#[derive(Default, Clone, Deserialize)]
pub struct ProtocolCapability {
    #[serde(default)]
    pub versions: Vec<u32>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub ecosystems: Vec<String>,
}

impl HandshakeCapability {
    pub(super) fn protocol(&self, name: &str) -> &ProtocolCapability {
        static UNSUPPORTED: ProtocolCapability = ProtocolCapability {
            versions: Vec::new(),
            features: Vec::new(),
            ecosystems: Vec::new(),
        };
        self.protocols.get(name).unwrap_or(&UNSUPPORTED)
    }
}

/// Inputs for a Python resolution. Send them only to a server that
/// advertises the Python ecosystem ([`crate::PnprClient::supports_ecosystem`]).
#[derive(Clone)]
pub struct PypiResolveOptions {
    /// PEP 508 requirement strings, as the project's manifest spells them.
    pub requirements: Vec<String>,
    /// The interpreter the environment being resolved is for.
    pub target: pnpm_python_resolver::Target,
    /// The Simple API base URL to resolve against.
    pub index: String,
    /// The project's own `requires-python`.
    pub requires_python: Option<String>,
    /// `Authorization` header identifying this caller to pnpr.
    pub authorization: Option<String>,
}

/// Inputs for a Cargo resolution. Send them only to a server that
/// advertises the Cargo ecosystem ([`crate::PnprClient::supports_ecosystem`]).
#[derive(Clone)]
pub struct CargoResolveOptions {
    /// `cargo metadata --no-deps --format-version 1` output for the
    /// workspace being resolved.
    pub metadata: String,
    /// Registry versions the existing `Cargo.lock` records, by crate name.
    /// The resolver keeps each one that still fits.
    pub preferred_versions: BTreeMap<String, Vec<String>>,
    /// The sparse index to resolve against.
    pub registry: String,
    /// `Authorization` header identifying this caller to pnpr.
    pub authorization: Option<String>,
}
