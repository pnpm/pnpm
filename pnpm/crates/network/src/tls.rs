//! TLS + local-address configuration consumed by
//! [`crate::ThrottledClient::for_installs`].
//!
//! [`TlsConfig`] holds the resolved `(ca, client_identity_pem, strict_ssl,
//! local_address)` quadruple. Built by `pnpm-config` from the
//! `.npmrc` keys `ca`, `cafile`, `cert`, `key`, `strict-ssl`, and
//! `local-address`, and from the `strictSsl` and `localAddress`
//! settings. Lives in `pnpm-network` for the same reason
//! [`crate::ProxyConfig`] does.
//!
//! Parity policy: pnpm performs no PEM parsing in user-space (PEM
//! strings are handed directly to Node `tls` / undici, which parse
//! internally), emits no `ERR_PNPM_*` codes for malformed TLS
//! material, silently ignores a missing `cafile`, and consults no
//! environment variables. Pacquet mirrors each of those choices.
//!
//! Two deliberate exceptions sit *outside* this struct, both applied
//! at the client-builder layer and never folded into this
//! `.npmrc`-only [`TlsConfig`]:
//!
//! * pacquet honors the `NODE_EXTRA_CA_CERTS` environment variable as
//!   an additional trust root (see `load_node_extra_ca_certs` in
//!   `lib.rs`). pnpm-on-Node already trusts that bundle implicitly via
//!   Node's TLS runtime, so a native port must read it explicitly to
//!   preserve real-world parity.
//! * The default trust store is the platform's, but pacquet falls back
//!   to the Mozilla roots bundled into the binary when the platform
//!   verifier cannot be built at all (see `TrustRoots` in `lib.rs`).
//!   Android always uses bundled roots because the CLI has no JVM.
//!   Node ships those same roots, so the fallback keeps installs
//!   working on a machine with no system trust store, exactly as
//!   pnpm-on-Node does.

use crate::auth::nerf_dart;
use std::{
    collections::HashMap,
    net::IpAddr,
};

/// Resolved TLS + local-address configuration.
///
/// All fields are optional. `strict_ssl` is `None` here because the
/// `true` default is applied at client-build time rather than baked
/// into the config layer, so a user that explicitly sets
/// `strict-ssl=false` stays
/// distinguishable from "unset".
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TlsConfig {
    /// CA certificate chain to trust for TLS verification. Each
    /// element is a PEM-encoded certificate. Populated by `.npmrc`'s
    /// `ca` key (inline PEM, possibly multiple via array shape) or by
    /// reading `cafile` (which gets split on
    /// `-----END CERTIFICATE-----`). `cafile`-not-found is silently
    /// treated as unset, and so is an entry that carries no readable
    /// certificate.
    pub ca: Vec<String>,

    /// PEM-encoded client certificate, when client-cert auth is
    /// required by the registry. Set from `.npmrc`'s `cert` key.
    pub cert: Option<String>,

    /// PEM-encoded client private key. Paired with [`Self::cert`] when
    /// both are set, concatenated and handed to reqwest's
    /// `Identity::from_pem` (rustls single-buffer form). Accepts
    /// PKCS#1, PKCS#8, and EC PEM keys (the same surface Node's
    /// `tls` exposes to pnpm). Set from `.npmrc`'s `key` key.
    pub key: Option<String>,

    /// `strict-ssl` toggle. `None` = unset (defaults to `true` at
    /// apply time); `Some(true)` = explicit strict (same as default);
    /// `Some(false)` = disable both cert-chain and hostname
    /// verification (matches Node's `rejectUnauthorized=false` which
    /// short-circuits SNI / hostname checks too). Maps to reqwest's
    /// `ClientBuilder::danger_accept_invalid_certs`.
    pub strict_ssl: Option<bool>,

    /// Outbound interface IP. Maps to reqwest's
    /// `ClientBuilder::local_address`. pnpm passes the value as a
    /// bare string with no validation. Pacquet parses it as
    /// [`IpAddr`] in the config layer and silently drops anything
    /// that doesn't parse, mirroring pnpm's parity policy of letting
    /// the network layer surface the failure when (and if) the value
    /// actually gets used at connect time.
    pub local_address: Option<IpAddr>,
}

/// Failure to build an HTTP client with its configured TLS settings.
#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[non_exhaustive]
pub enum TlsError {
    /// `Identity::from_pem` rejected the concatenated `cert` +
    /// `key` PEM pair. Rustls accepts PKCS#1, PKCS#8, and EC keys,
    /// landing here means the bytes aren't a valid PEM in any of
    /// those formats (corrupt, base64-mangled, missing the
    /// `-----BEGIN…-----` armor, etc.).
    #[display("Invalid client TLS cert/key: {reason}")]
    InvalidClientIdentity {
        #[error(source)]
        reason: reqwest::Error,
    },
    /// reqwest rejected the assembled client configuration, with both
    /// the platform trust store and the bundled Mozilla roots. The
    /// platform attempt is the source (it is the one that describes
    /// the environment); the retry's own failure is spelled out too,
    /// since the two can differ.
    #[display("Failed to build the HTTP client (retry with bundled CA roots: {bundled})")]
    ClientBuild {
        #[error(source)]
        platform: reqwest::Error,
        bundled: reqwest::Error,
    },
}

impl TlsError {
    pub(crate) fn for_registry(self, registry: &str, request_url: &str) -> reqwest::Error {
        let error = match self {
            Self::InvalidClientIdentity { reason } => reason,
            Self::ClientBuild { platform, bundled } => {
                tracing::warn!(error = ?bundled, "Registry TLS client also failed with bundled CA roots");
                platform
            }
        };
        let url = reqwest::Url::parse(request_url)
            .and_then(|base| base.join(registry))
            .ok()
            .and_then(crate::auth::url_without_secrets);
        match url {
            Some(url) => error.with_url(url),
            None => error,
        }
    }
}

/// Per-registry TLS overrides keyed by nerf-darted registry URI.
///
/// Each entry is the `(ca, cert, key)` triple a request to that
/// registry should use *instead of* the corresponding top-level fields,
/// with per-registry values overriding the top-level ones
/// **field-by-field**.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PerRegistryTls {
    by_uri: PerRegistryMap<RegistryTls>,
}

/// Routing table from nerf-darted registry URI to the per-registry
/// state a request needs: the [`RegistryTls`] overrides, or the
/// clients [`crate::ThrottledClient`] derives from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PerRegistryMap<Value> {
    /// Keys are nerf-darted URIs (`//host[:port]/path/` form).
    by_uri: HashMap<String, Value>,
    /// Cache of `key.split('/').count()` maxed across `by_uri.keys()`.
    /// Bounds the path-prefix walk in [`Self::pick_for_url`] so the
    /// loop stops after the longest user-supplied prefix instead of
    /// down to `//`.
    max_parts: usize,
}

impl<Value> Default for PerRegistryMap<Value> {
    fn default() -> Self {
        Self { by_uri: HashMap::new(), max_parts: 0 }
    }
}

/// `(ca, cert, key)` triple for a single registry override. Each field
/// is post-`\n`-expansion / post-file-read PEM string, the parser in
/// `pnpm-config::npmrc_auth` normalizes both shapes (`:ca=` inline
/// and `:cafile=<path>` file-read) into the same `Option<String>` slot
/// so the network layer sees one form.
///
/// Why `Option<String>` for `ca` (not `Vec<String>` like
/// [`TlsConfig::ca`]): the per-registry parser stores a single
/// string per `(uri, field)` slot, multi-cert bundles arrive as one
/// PEM string with embedded `-----END CERTIFICATE-----` delimiters,
/// which `reqwest::Certificate::from_pem` accepts.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RegistryTls {
    /// Per-registry CA override.
    pub ca: Option<String>,
    /// Per-registry client certificate PEM.
    pub cert: Option<String>,
    /// Per-registry client private key PEM.
    pub key: Option<String>,
}

impl RegistryTls {
    /// `true` when no field is set. Used by callers that want to skip
    /// building a per-registry client for an empty override.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ca.is_none() && self.cert.is_none() && self.key.is_none()
    }
}

impl PerRegistryTls {
    /// Build from a nerf-darted → [`RegistryTls`] map. Drops empty
    /// entries.
    #[must_use]
    pub fn from_map(by_uri: HashMap<String, RegistryTls>) -> Self {
        let by_uri: HashMap<_, _> = by_uri
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .collect();
        PerRegistryTls { by_uri: PerRegistryMap::from_map(by_uri) }
    }

    /// `true` when there are no per-registry overrides. Lets the
    /// network layer skip the per-registry-client construction path.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_uri.is_empty()
    }

    /// Look up the per-registry override for `url` via the 5-step
    /// fallback chain:
    ///
    /// 1. Exact URL match.
    /// 2. Nerf-darted URL.
    /// 3. URL without port (recurse).
    /// 4. Progressively shorter nerf-darted path prefixes.
    /// 5. Retry recursively without port.
    ///
    /// Returns the **nerf-darted key** that matched, not the
    /// [`RegistryTls`] itself; pass it to [`Self::get`] to borrow the
    /// override.
    #[must_use]
    pub fn pick_for_url(&self, url: &str) -> Option<&str> {
        self.by_uri.pick_for_url(url).map(|(key, _)| key)
    }

    /// Borrow the inner [`RegistryTls`] for a nerf-darted key. Returns
    /// `None` when the key wasn't registered.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&RegistryTls> {
        self.by_uri.get(key)
    }

    /// Derive a routing table that answers [`Self::pick_for_url`]
    /// identically but carries `map_value`'s output per route.
    pub(crate) fn map<Mapped>(
        &self,
        map_value: impl FnMut(&RegistryTls) -> Mapped,
    ) -> PerRegistryMap<Mapped> {
        self.by_uri.map(map_value)
    }
}

impl<Value> PerRegistryMap<Value> {
    pub(super) fn map<Mapped>(
        &self,
        mut map_value: impl FnMut(&Value) -> Mapped,
    ) -> PerRegistryMap<Mapped> {
        PerRegistryMap {
            by_uri: self.by_uri
                .iter()
                .map(|(key, value)| (key.clone(), map_value(value)))
                .collect(),
            max_parts: self.max_parts,
        }
    }

    fn from_map(by_uri: HashMap<String, Value>) -> Self {
        let max_parts = by_uri
            .keys()
            .map(|key| key.split('/').count())
            .max()
            .unwrap_or(0);
        Self { by_uri, max_parts }
    }

    fn is_empty(&self) -> bool {
        self.by_uri.is_empty()
    }

    /// Step numbers below index the chain documented on
    /// [`PerRegistryTls::pick_for_url`].
    pub(crate) fn pick_for_url(&self, url: &str) -> Option<(&str, &Value)> {
        if self.by_uri.is_empty() {
            return None;
        }
        // Step 1: exact URL.
        if let Some((key, value)) = self.by_uri.get_key_value(url) {
            return Some((key.as_str(), value));
        }
        // Step 2: nerf-darted URL.
        let nerf = nerf_dart(url);
        if !nerf.is_empty()
            && let Some((key, value)) = self.by_uri.get_key_value(nerf.as_str())
        {
            return Some((key.as_str(), value));
        }
        if let Some(found) = self.pick_by_nerf_prefix(&nerf) {
            return Some(found);
        }
        // Steps 3 + 5: strip any port from the URL and retry. We do
        // this *after* the nerf-dart walk because the walk already
        // handles host-prefix shortening; the port-strip only matters
        // when the user keyed `//host/` (no port) but the request URL
        // carries an explicit port.
        let stripped = strip_port(url);
        if stripped != url {
            return self.pick_for_url(&stripped);
        }
        None
    }

    /// Step 4: walk progressively shorter prefixes of the nerf-darted form.
    ///
    /// `nerf` is `//host[:port]/path/`, so splitting on `/` yields
    /// `["", "", "host[:port]", "path", "", ""]` or similar; the walk runs from
    /// the longest meaningful prefix down to `//host[:port]/`.
    fn pick_by_nerf_prefix(&self, nerf: &str) -> Option<(&str, &Value)> {
        if nerf.is_empty() {
            return None;
        }
        let parts: Vec<&str> = nerf.split('/').collect();
        let upper = parts.len().min(self.max_parts);
        for count in (3..upper).rev() {
            let key = format!("{}/", parts[..count].join("/"));
            if let Some((found, value)) = self.by_uri.get_key_value(key.as_str()) {
                return Some((found.as_str(), value));
            }
        }
        None
    }

    fn get(&self, key: &str) -> Option<&Value> {
        self.by_uri.get(key)
    }
}

/// Strip an explicit `:port` from an `http(s)://host[:port]/path...`
/// URL, returning the modified URL string with a trailing `/` when
/// the input had one. Returns the original string when there's no
/// port to strip.
///
/// The contract: only HTTP-family URLs flow through here, ports are
/// always numeric, and authority is the `[user@]host[:port]` segment
/// before the first `/`.
fn strip_port(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path_tail) = split_authority(rest);
    // Skip past any `user[:pw]@` userinfo. The port-bearing colon is
    // the one in the host segment, not in the userinfo.
    let host_segment = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let userinfo = authority.strip_suffix(host_segment).unwrap_or("");
    let Some(idx) = port_colon_index(host_segment) else {
        return url.to_string();
    };
    let host_no_port = &host_segment[..idx];
    match path_tail {
        Some(path) => format!("{scheme}://{userinfo}{host_no_port}/{path}"),
        None => format!("{scheme}://{userinfo}{host_no_port}/"),
    }
}

fn split_authority(rest: &str) -> (&str, Option<&str>) {
    match rest.split_once('/') {
        Some((authority, path)) => (authority, Some(path)),
        None => (rest, None),
    }
}

/// IPv6 literals like `[::1]:8080` have `:` inside the brackets; the port
/// colon is found only after a closing `]` when present.
fn port_colon_index(host_segment: &str) -> Option<usize> {
    if let Some(bracket_end) = host_segment.find(']') {
        host_segment[bracket_end..]
            .find(':')
            .map(|offset| bracket_end + offset)
    } else {
        host_segment.find(':')
    }
}

#[cfg(test)]
mod tests;
