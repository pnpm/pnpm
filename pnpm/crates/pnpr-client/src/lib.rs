//! Client for pnpr's server-side resolver.
//!
//! Given a set of dependencies, it `POST`s them to `/-/pnpr/v0/resolve`, where
//! the server resolves against the client's registries, verifies the
//! input lockfile under the client's policy, and streams the result back
//! as NDJSON: one `package` frame per resolved tarball as the server's
//! tree walk yields it, then a terminal `done` frame carrying the full
//! lockfile (or an `error` / `violations` frame). The caller consumes
//! the `package` frames to begin fetching tarballs *while the server is
//! still resolving* ([pnpm/pnpm#12234](https://github.com/pnpm/pnpm/issues/12234)),
//! then fetches the rest in parallel like a normal install
//! ([pnpm/pnpm#12230](https://github.com/pnpm/pnpm/issues/12230)).
//!
//! The resolver itself is stateless: it materializes no store and the
//! `/resolve` endpoint persists no tarballs. Resolved tarballs are fetched
//! from upstream public URLs or, for a private proxied route, an upstream's
//! `/~<name>/` registry endpoint, which may cache them server-side under
//! its own private namespace. The opt-in shared-artifact `PoC` is a separate
//! stateful protocol surface.

#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use artifact_signer::{
    ArtifactSigner,
    ArtifactSignerSettings,
};
pub use artifact_store::{
    ArtifactStore,
    ArtifactStoreOptions,
    TurborepoArtifactStore,
};
pub use artifacts::{
    ArtifactBuildPolicy,
    RejectedArtifact,
    ResolveArtifactsOptions,
    VerifiedArtifact,
};
pub use blob_transfer::{
    ArtifactBlobSource,
    ArtifactPublication,
};
pub use ecosystem_cache::server_resolves;
pub use ecosystems::{
    CARGO_ECOSYSTEM,
    PYPI_ECOSYSTEM,
};
pub use error::PnprClientError;
pub use pipeline_runs::PublishPipelineRunRequest;
pub use pnpm_resolving_resolver_base::{
    PackageExtension,
    RegistryDeclaration,
    ResolutionMode,
    TrustPolicy,
};
pub use pnpm_shared_artifact_protocol::{
    ARTIFACT_KIND,
    ArtifactBlobRequest,
    ArtifactBlobUpload,
    ArtifactCandidate,
    ArtifactFile,
    ArtifactManifest,
    ArtifactPayload,
    ArtifactSubject,
    BuilderProfile,
    COMPATIBILITY_TAG_SCHEMA,
    CompatibilityConstraints,
    DEPENDENCY_SIDE_EFFECTS_ARTIFACT_KIND,
    DEPENDENCY_SIDE_EFFECTS_INPUT_KEY_PREFIX,
    INPUT_KEY_PREFIX,
    LinuxGlibcPlatform,
    MacOsPlatform,
    OwnerScope,
    PackageIdentity,
    PublishArtifactRequest,
    ResolveArtifactsRequest,
    SIGNATURE_ALGORITHM,
    SignedArtifactEnvelope,
    WORKSPACE_TASK_ARTIFACT_KIND,
    WORKSPACE_TASK_INPUT_KEY_PREFIX,
    WindowsPlatform,
    blob_id,
    decode_trusted_keys,
    linux_glibc_supported_tags,
    linux_glibc_tag,
    macos_supported_tags,
    macos_tag,
    platform_fingerprint,
    windows_supported_tags,
    windows_tag,
};
pub use resolve::AppliedPolicies;

use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    time::Duration,
};

use futures_util::StreamExt as _;
use indexmap::IndexMap;
use pnpm_catalogs_types::Catalogs;
use pnpm_graph_hasher::hash_object_nullable_with_prefix;
use pnpm_lockfile::{
    Lockfile,
    TarballRevision,
};
use pnpm_lockfile_verification::{
    RenderedViolation,
    VerifyError,
};
use pnpm_shared_artifact_protocol::{
    ArtifactVariant,
    MAX_CANDIDATES,
    MAX_RESOLVE_RESPONSE_SIZE,
    MAX_VARIANTS_PER_CANDIDATE,
    ResolveArtifactsResponse,
    ResolvedArtifact,
    compatibility_rank_prevalidated,
    validate_supported_tags,
};
use reqwest::Client;

/// The `registries` a request declares, keyed by registry URL.
pub type RegistryDeclarations = IndexMap<String, RegistryDeclaration>;
use serde::{
    Deserialize,
    Serialize,
};

/// Dependency map (`name` -> `version range`).
pub type DepMap = BTreeMap<String, String>;

/// A client bound to one pnpr server.
#[must_use]
pub struct PnprClient {
    http: Client,
    authenticated_http: tokio::sync::OnceCell<Client>,
    base_url: String,
    artifact_request_timeout: Duration,
    capability: tokio::sync::OnceCell<HandshakeCapability>,
}

/// Inputs for a single-project resolution.
#[derive(Clone)]
pub struct ResolveOptions {
    pub dependencies: DepMap,
    pub dev_dependencies: DepMap,
    pub optional_dependencies: DepMap,
    pub routing: RegistryRouting,
    pub transforms: ManifestTransforms,
    pub resolution: ResolutionSettings,
    pub reuse: LockfileReuseOptions,
    pub verification: VerificationPolicy,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryRouting {
    /// The client's default registry. The server resolves against this
    /// (and the registries declared alongside it) rather than its own
    /// configuration.
    pub registry: String,
    /// The registries the client declares, keyed by URL, in the shape
    /// of the `registries` setting. The default registry is not among
    /// them: it travels as `registry`.
    pub registries: RegistryDeclarations,
    /// `Authorization` for the pnpr server's own URL (`None` if it needs
    /// none): identifies the caller to pnpr. The client never forwards its
    /// own registry credentials, pnpr selects upstream credentials from
    /// its route policy, so none are placed in the request body.
    #[serde(skip)]
    pub authorization: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestTransforms {
    /// The client's `overrides` (selector -> spec) as raw JSON, applied
    /// at resolve time server-side. Sent unresolved: `catalog:` references
    /// in them are resolved server-side against [`Self::catalogs`].
    pub overrides: Option<serde_json::Value>,
    /// The client's `patchedDependencies`, with paths replaced by their
    /// SHA-256 hashes. The server uses these to key patched snapshots;
    /// materialization and patch application remain client-side.
    pub patched_dependencies: Option<IndexMap<String, String>>,
    /// The client's manifest extensions, applied during server resolution.
    pub package_extensions: Option<IndexMap<String, PackageExtension>>,
    pub allow_unused_patches: bool,
    /// The client's workspace catalogs (`catalog:` / `catalogs:` from
    /// `pnpm-workspace.yaml`). The workspace the server reconstructs from
    /// this request carries no catalog sections, so without these it
    /// cannot resolve a `catalog:` specifier in either dependencies or
    /// overrides ([pnpm/pnpm#13232](https://github.com/pnpm/pnpm/issues/13232)).
    pub catalogs: Option<Catalogs>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolutionSettings {
    /// The client's current values for the settings that shape the lockfile
    /// the server resolves. `None` is not `Some(false)`: it leaves the
    /// setting to the server, which takes the input lockfile's value on a
    /// frozen request and its own default otherwise, what a client too old
    /// to send them gets
    /// ([pnpm/pnpm#13389](https://github.com/pnpm/pnpm/issues/13389)).
    pub auto_install_peers: Option<bool>,
    pub dedupe_peers: Option<bool>,
    pub exclude_links_from_lockfile: Option<bool>,
    pub add_missing_peer_types: Option<bool>,
    /// Whether `projectScopedOptionalPeers` takes effect for the client,
    /// which it does only while `dedupePeerDependents` is on.
    pub project_scoped_optional_peers: Option<bool>,
    /// The client's `resolutionMode`. The server picks versions the way
    /// the client would, instead of falling back to its own default.
    pub resolution_mode: ResolutionMode,
    #[serde(flatten)]
    pub dependency_graph: DependencyGraphSettings,
}

/// Settings that decide which dependencies the resolved graph holds and how
/// workspace projects join it. Each is omitted at its default, so a request
/// that does not change them is accepted by servers that predate them.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyGraphSettings {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub inject_workspace_packages: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dedupe_injected_deps: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ignored_optional_dependencies: Option<Vec<String>>,
    /// pnpr refuses `false`: it does not fetch exotic subdependencies, and the
    /// client resolves locally instead.
    #[serde(skip_serializing_if = "is_true")]
    pub block_exotic_subdeps: bool,
}

impl Default for DependencyGraphSettings {
    fn default() -> Self {
        Self {
            inject_workspace_packages: false,
            dedupe_injected_deps: None,
            ignored_optional_dependencies: None,
            block_exotic_subdeps: true,
        }
    }
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's skip_serializing_if passes a reference"
)]
fn is_true(value: &bool) -> bool {
    *value
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "fields mirror pnpr's resolve request")]
pub struct LockfileReuseOptions {
    /// The client's existing on-disk lockfile, when present. Sent both
    /// as the verification target and the resolution-reuse seed.
    pub lockfile: Option<Lockfile>,
    /// Frozen (use the lockfile as-is) vs reuse-and-update resolution
    /// behavior. Does not affect whether the input lockfile is verified.
    pub frozen_lockfile: bool,
    /// `preferFrozenLockfile`. `Some(false)` forces the server to
    /// re-resolve; `None` lets it default to reuse.
    pub prefer_frozen_lockfile: Option<bool>,
    /// Refresh registry artifacts while retaining every locked package
    /// version.
    pub update_patches: bool,
    /// `--update-checksums`. Omitted when off, like the settings of
    /// [`ResolutionSettings`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub update_checksums: bool,
    /// `ignoreManifestCheck`: skip the manifest ↔ lockfile freshness
    /// comparison during the frozen resolve.
    pub ignore_manifest_check: bool,
    /// The client's effective `trustLockfile`. When `true` the server
    /// skips verifying the input lockfile (it still reuses it for
    /// resolution), mirroring the local `--trust-lockfile` opt-out.
    pub trust_lockfile: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationPolicy {
    /// The client's verification policy. The server verifies the input
    /// lockfile under *this* policy (not its own) before resolving.
    pub minimum_release_age: Option<u64>,
    pub minimum_release_age_exclude: Option<Vec<String>>,
    pub minimum_release_age_ignore_missing_time: bool,
    pub minimum_release_age_strict: bool,
    pub trust_policy: TrustPolicy,
    pub trust_policy_exclude: Option<Vec<String>>,
    pub trust_policy_ignore_after: Option<u64>,
}

/// Workspace link target for one project. `directory` is the publish
/// directory the manifest declares, relative to the project; `linkDirectory`
/// is forwarded verbatim (`true` and absent both mean "link it").
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishConfig {
    pub directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_directory: Option<bool>,
}

/// One workspace project sent to the pnpr resolver.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "mirrors the flat project object of the pnpr resolve request"
    )
)]
pub struct ResolveProject {
    /// Importer directory relative to the lockfile directory, in POSIX form.
    pub dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Omitted when the manifest declares no `publishConfig.directory`, so a
    /// project that links its own root sends the same body to servers that
    /// predate the field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publish_config: Option<PublishConfig>,
    pub dependencies: DepMap,
    pub dev_dependencies: DepMap,
    pub optional_dependencies: DepMap,
    /// Omitted when empty, so projects without peers send the same body to
    /// servers that predate the field.
    #[serde(skip_serializing_if = "DepMap::is_empty")]
    pub peer_dependencies: DepMap,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies_meta: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Inputs for a multi-project workspace resolution.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveProjectsOptions {
    pub projects: Vec<ResolveProject>,
    /// Regenerate derived lockfile metadata while retaining compatible pins.
    pub fix_lockfile: bool,
    #[serde(flatten)]
    pub routing: RegistryRouting,
    #[serde(flatten)]
    pub transforms: ManifestTransforms,
    #[serde(flatten)]
    pub resolution: ResolutionSettings,
    #[serde(flatten)]
    pub reuse: LockfileReuseOptions,
    #[serde(flatten)]
    pub verification: VerificationPolicy,
}

impl From<ResolveOptions> for ResolveProjectsOptions {
    fn from(opts: ResolveOptions) -> Self {
        Self {
            projects: vec![ResolveProject {
                dir: ".".to_string(),
                name: None,
                version: None,
                publish_config: None,
                dependencies: opts.dependencies,
                dev_dependencies: opts.dev_dependencies,
                optional_dependencies: opts.optional_dependencies,
                peer_dependencies: DepMap::new(),
                dependencies_meta: None,
            }],
            fix_lockfile: false,
            routing: opts.routing,
            transforms: opts.transforms,
            resolution: opts.resolution,
            reuse: opts.reuse,
            verification: opts.verification,
        }
    }
}

/// Inputs for `/-/pnpr/v0/verify-lockfile`, the resolution-free trust verdict
/// used by frozen restores that already know the local lockfile is fresh.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyLockfileOptions {
    pub overrides: Option<serde_json::Value>,
    pub lockfile: Lockfile,
    pub trust_lockfile: bool,
    #[serde(flatten)]
    pub routing: RegistryRouting,
    #[serde(flatten)]
    pub verification: VerificationPolicy,
}

impl VerifyLockfileOptions {
    #[must_use]
    pub fn from_resolve_options(opts: &ResolveOptions) -> Option<Self> {
        Self::from_owned_resolve_projects_options(opts.clone().into())
    }

    #[must_use]
    pub fn from_resolve_projects_options(opts: &ResolveProjectsOptions) -> Option<Self> {
        Self::from_owned_resolve_projects_options(opts.clone())
    }

    fn from_owned_resolve_projects_options(opts: ResolveProjectsOptions) -> Option<Self> {
        Some(Self {
            overrides: opts.transforms.overrides,
            lockfile: opts.reuse.lockfile?,
            trust_lockfile: opts.reuse.trust_lockfile,
            routing: opts.routing,
            verification: opts.verification,
        })
    }
}

/// Result of [`PnprClient::resolve`].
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
    /// `dist.unpackedSize` from the server-side resolve, when the
    /// registry published one. Sizes the decompression buffer exactly
    /// and prioritizes the largest pending downloads when the
    /// connection pool is saturated.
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
struct HandshakeResponse {
    #[serde(default)]
    pnpr: HandshakeCapability,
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
    fn protocol(&self, name: &str) -> &ProtocolCapability {
        static UNSUPPORTED: ProtocolCapability = ProtocolCapability {
            versions: Vec::new(),
            features: Vec::new(),
            ecosystems: Vec::new(),
        };
        self.protocols.get(name).unwrap_or(&UNSUPPORTED)
    }
}

/// Inputs for a Python resolution. Send them only to a server that
/// advertises the Python ecosystem ([`PnprClient::supports_ecosystem`]).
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
/// advertises the Cargo ecosystem ([`PnprClient::supports_ecosystem`]).
#[derive(Clone)]
pub struct CargoResolveOptions {
    /// `cargo metadata --no-deps --format-version 1` output for the
    /// workspace being resolved.
    pub metadata: String,
    /// Registry versions the existing `Cargo.lock` records, by crate name.
    /// The resolver keeps each one that still fits.
    pub preferred_versions: std::collections::BTreeMap<String, Vec<String>>,
    /// The sparse index to resolve against.
    pub registry: String,
    /// `Authorization` header identifying this caller to pnpr.
    pub authorization: Option<String>,
}

impl PnprClient {
    pub fn new(base_url: impl Into<String>) -> Self {
        let mut base_url = base_url.into();
        pnpm_network::strip_insecure_url_credentials(&mut base_url);
        if !base_url.ends_with('/') {
            base_url.push('/');
        }
        PnprClient {
            http: Client::new(),
            authenticated_http: tokio::sync::OnceCell::new(),
            base_url,
            artifact_request_timeout: ARTIFACT_REQUEST_TIMEOUT,
            capability: tokio::sync::OnceCell::new(),
        }
    }

    /// Obtain cached handshake capability from the server.
    pub async fn ensure_handshake(&self) -> Result<&HandshakeCapability, PnprClientError> {
        self.capability.get_or_try_init(|| self.fetch_handshake()).await
    }

    /// Negotiate the highest common resolver protocol version with the server.
    pub async fn negotiated_resolver_version(&self) -> Result<u32, PnprClientError> {
        let capability = self.ensure_handshake().await?;
        Self::require_resolver_protocol(capability)?;
        Ok(RESOLVER_PROTOCOL_VERSION)
    }

    /// Confirm the server speaks a compatible protocol version. Errors
    /// if it's unreachable, isn't a pnpr (404 at `/-/pnpr`), or shares
    /// no protocol version with this client.
    pub async fn handshake(&self) -> Result<(), PnprClientError> {
        let capability = self.ensure_handshake().await?;
        Self::require_resolver_protocol(capability)
    }

    async fn handshake_fix_lockfile(&self) -> Result<(), PnprClientError> {
        let capability = self.ensure_handshake().await?;
        Self::require_resolver_protocol(capability)?;
        if !capability
            .protocol("resolver")
            .features
            .iter()
            .any(|feature| feature == "fixLockfile")
        {
            return Err(PnprClientError::server(format!(
                "pnpr server does not advertise lockfile repair support for resolver protocol v{RESOLVER_PROTOCOL_VERSION}",
            )));
        }
        Ok(())
    }

    fn require_resolver_protocol(capability: &HandshakeCapability) -> Result<(), PnprClientError> {
        if !capability.protocol("resolver").versions.contains(&RESOLVER_PROTOCOL_VERSION) {
            return Err(PnprClientError::server(format!(
                "pnpr server speaks protocol versions {:?}, but this client requires v{RESOLVER_PROTOCOL_VERSION}",
                capability.protocol("resolver").versions,
            )));
        }
        Ok(())
    }

    async fn fetch_handshake(&self) -> Result<HandshakeCapability, PnprClientError> {
        self.send_handshake(self.handshake_request()).await
    }

    fn handshake_request(&self) -> reqwest::RequestBuilder {
        self.http.get(format!("{}-/pnpr", self.base_url))
    }

    async fn send_handshake(
        &self,
        get: reqwest::RequestBuilder,
    ) -> Result<HandshakeCapability, PnprClientError> {
        let response = get.send().await?;
        let response = check_status(response, &format!("GET {}-/pnpr", self.base_url)).await?;
        let body: HandshakeResponse = response.json().await?;
        Ok(body.pnpr)
    }
}

impl PnprClient {
    /// Whether the server resolves `ecosystem` through
    /// `/-/pnpr/v0/resolve`. A server advertising no ecosystems resolves
    /// npm alone.
    pub async fn supports_ecosystem(&self, ecosystem: &str) -> Result<bool, PnprClientError> {
        let capability = self.fetch_handshake().await?;
        Self::require_resolver_protocol(&capability)?;
        Ok(capability
            .protocol("resolver")
            .ecosystems
            .iter()
            .any(|supported| supported == ecosystem))
    }
}

async fn response_body_bounded(
    response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, PnprClientError> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(PnprClientError::Protocol(format!("response exceeds the {limit}-byte limit")));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if body.len().saturating_add(chunk.len()) > limit {
            return Err(PnprClientError::Protocol(format!(
                "response exceeds the {limit}-byte limit",
            )));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests;

mod artifact_signer;
mod artifact_store;
mod artifacts;
mod blob_transfer;
mod pipeline_runs;
use artifacts::ARTIFACT_REQUEST_TIMEOUT;

mod resolution_request;
mod resolve;
use resolve::{
    NdjsonLimits,
    read_ndjson_frames,
};

mod ecosystem_cache;
mod ecosystems;
mod error;
use error::check_status;
mod lockfile_format;

use ecosystems::{
    WireViolation,
    build_verify_error,
};
