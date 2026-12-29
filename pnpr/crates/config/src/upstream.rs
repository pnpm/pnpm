use std::{
    fmt,
    sync::Arc,
    time::Duration,
};

use indexmap::IndexMap;
use pnpm_env_replace::EnvVar;
use reqwest::header::{
    AUTHORIZATION,
    HeaderMap,
    HeaderName,
    HeaderValue,
};
use serde::{
    Deserialize,
    Serialize,
};

use pnpr_error::RegistryError;
use pnpr_policy::PackageRules;

use super::tarball_trust::resolve_tarball_trust;

/// Runtime upstream declaration: the upstream `url`, the request headers
/// pnpr attaches to every fetch it makes to that upstream, and the
/// verdaccio per-upstream tuning knobs (`packument_ttl`, `timeout`, `max_fails`,
/// `fail_timeout`, `cache`).
///
/// [`Self::headers`] is resolved once, at config load, from the YAML
/// `auth:` block (an `Authorization` header derived from
/// `type`/`token`/`tokenEnv`) merged with the `headers:` map. The
/// parse-time shape lives in a private file type, which the loader turns
/// one into the other. Verdaccio fields pnpr doesn't model yet
/// (agent options, `strict_ssl`, ...) are accepted and dropped.
#[derive(Clone)]
pub struct UpstreamConfig {
    pub url: String,
    /// Auth + custom headers, fully resolved and ready to attach to
    /// every request pnpr makes to this upstream.
    pub headers: HeaderMap,
    pub caching: UpstreamCaching,
    /// Whether browser-facing discovery endpoints may query this upstream.
    /// Disabled by default to preserve local-only search behavior.
    pub search: bool,
    /// Whether the origin is fetched anonymously: no credential is sent to
    /// it, and it is never offered as a resolver private-route credential.
    pub public: bool,
    /// The patterns the registry claims and the grants that cover it.
    pub rules: PackageRules,
    pub requests: UpstreamRequestPolicy,
    /// The `minimumReleaseAge` of an npm upstream. `None` serves every
    /// version.
    pub release_age: Option<Arc<super::ReleaseAgePolicy>>,
}
/// What pnpr keeps of an upstream's responses, and for how long.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpstreamCaching {
    /// Per-upstream packument freshness window (`packumentTtl`).
    /// `None` when the YAML omits it, the proxy then falls back to the
    /// global [`super::HttpConfig::packument_ttl`], so the existing
    /// `--packument-ttl` flag still governs upstreams that don't set
    /// their own.
    pub packument_ttl: Option<Duration>,
    /// Whether tarballs fetched from this upstream are written to the local
    /// mirror (verdaccio's `cache`). `false` streams them through
    /// uncached. Defaults to `true`.
    pub tarballs: bool,
    pub tarball_trust: super::TarballTrust,
    /// Where a `files` upstream's checksums come from. A file with a checksum
    /// is verified and cached as an artifact. `None` serves every file as a
    /// size-limited document.
    pub checksums: Option<FileChecksums>,
}

/// The source of a `files` upstream's checksums.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChecksums {
    /// A manifest such as `SHASUMS256.txt` in each top-level directory of
    /// the upstream, listing the files under that directory.
    Manifest(String),
    /// The digest GitHub's API reports for each release asset. The upstream
    /// is the API (`https://api.github.com`), served in GitHub's own layout:
    /// see the `files` ecosystem's GitHub surface.
    GitHub,
}

#[derive(Debug, Clone)]
pub struct UpstreamRequestPolicy {
    /// How long a fetch from this upstream may wait for a response, and for
    /// each chunk of a body pnpr streams (verdaccio's `timeout`). A body
    /// pnpr buffers must arrive whole within it. Defaults to
    /// [`UpstreamConfig::DEFAULT_TIMEOUT`].
    pub timeout: Duration,
    /// Maximum upstream packument body size in bytes.
    /// Defaults to [`UpstreamConfig::DEFAULT_MAX_PACKUMENT_SIZE`].
    pub max_packument_size: usize,
    /// Consecutive failures before the upstream is treated as down
    /// (verdaccio's `max_fails`). Defaults to [`UpstreamConfig::DEFAULT_MAX_FAILS`].
    pub max_fails: u32,
    /// How long a down upstream stays down before pnpr retries it
    /// (verdaccio's `fail_timeout`). Defaults to
    /// [`UpstreamConfig::DEFAULT_FAIL_TIMEOUT`].
    pub fail_timeout: Duration,
}

impl UpstreamConfig {
    pub const DEFAULT_MAX_PACKUMENT_SIZE: usize = 64 * 1024 * 1024;
    /// Verdaccio's `timeout` default (`30s`).
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
    /// Verdaccio's `max_fails` default (`2`).
    pub const DEFAULT_MAX_FAILS: u32 = 2;
    /// Verdaccio's `fail_timeout` default (`5m`).
    pub const DEFAULT_FAIL_TIMEOUT: Duration = Duration::from_mins(5);

    /// Build a bare upstream with just a URL and headers, all tuning knobs
    /// at their verdaccio defaults. Used by programmatic upstream construction
    /// and tests.
    #[must_use]
    pub fn with_defaults(url: String, headers: HeaderMap) -> Self {
        Self {
            url,
            headers,
            caching: UpstreamCaching {
                packument_ttl: None,
                tarballs: true,
                tarball_trust: super::TarballTrust::default(),
                checksums: None,
            },
            requests: UpstreamRequestPolicy {
                timeout: Self::DEFAULT_TIMEOUT,
                max_packument_size: Self::DEFAULT_MAX_PACKUMENT_SIZE,
                max_fails: Self::DEFAULT_MAX_FAILS,
                fail_timeout: Self::DEFAULT_FAIL_TIMEOUT,
            },
            search: false,
            public: true,
            rules: PackageRules::default(),
            release_age: None,
        }
    }
}

impl UpstreamConfig {
    /// Make this an upstream that sends a credential and that the callers of
    /// `access` may read, keeping the patterns it claims. For an embedder
    /// that builds its routing in code.
    pub fn set_access(&mut self, access: pnpr_policy::AccessList) {
        self.public = false;
        self.rules = PackageRules::new(self.rules.snapshot().rules().to_vec(), Some(access));
    }
}

impl fmt::Debug for UpstreamConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpstreamConfig")
            .field("url", &self.url)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("caching", &self.caching)
            .field("timeout", &self.requests.timeout)
            .field("max_fails", &self.requests.max_fails)
            .field("fail_timeout", &self.requests.fail_timeout)
            .field("search", &self.search)
            .field("public", &self.public)
            .field("rules", &self.rules)
            .field("release_age", &self.release_age)
            .finish()
    }
}

/// Wraps a [`HeaderMap`] so its `Debug` lists header names with values
/// redacted. Upstream headers carry credentials (an `Authorization`, or
/// an API key in a custom header), and those must never reach a log
/// line, span, or diagnostic dump.
pub struct RedactedHeaders<'a>(pub &'a HeaderMap);

impl fmt::Debug for RedactedHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(
                self.0
                    .keys()
                    .map(|name| (name.as_str(), "<redacted>")),
            )
            .finish()
    }
}

/// The serving knobs of an upstream registry, in verdaccio's upstream shape for
/// the subset pnpr implements: `url`, an `auth:` block, and a free-form
/// `headers:` map. Built from an `upstream:` registry entry
/// ([`super::resolve_upstream_registry`](crate::registry_graph::resolve_upstream_registry)) and resolved into [`UpstreamConfig`] by
/// [`resolve_upstream_config`].
#[derive(Debug)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "Verdaccio upstream YAML configuration format is flat"
    )
)]
pub(super) struct UpstreamConfigFile {
    pub(super) url: String,
    pub(super) auth: Option<UpstreamAuthFile>,
    pub(super) headers: IndexMap<String, crate::Secret>,
    /// Interval strings (`"2m"`, `"30s"`, `"1h30m"`) or a bare
    /// number of seconds; parsed by [`parse_interval`] in
    /// [`resolve_upstream_config`]. Kept as raw strings here so an unparsable
    /// value surfaces as a config error rather than a serde failure.
    pub(super) packument_ttl: Option<Interval>,
    pub(super) timeout: Option<Interval>,
    pub(super) max_packument_size: Option<super::ByteSize>,
    pub(super) max_fails: Option<u32>,
    pub(super) fail_timeout: Option<Interval>,
    pub(super) cache: Option<bool>,
    pub(super) trust_tarballs_after: Option<Interval>,
    pub(super) search: bool,
    /// See [`UpstreamConfig::public`].
    pub(super) public: bool,
    pub(super) minimum_release_age: Option<Interval>,
    pub(super) minimum_release_age_exclude: Vec<String>,
}

/// A verdaccio interval scalar as written in YAML: either a string
/// (`"2m"`, `"30s"`) or a bare number (a count of seconds). Both YAML
/// shapes are accepted (verdaccio configs use either) and kept as the
/// raw string so [`parse_interval`] handles them uniformly and an
/// unparsable value surfaces as a precise config error.
#[derive(Debug, Clone)]
pub(super) struct Interval(pub(super) String);

impl Serialize for Interval {
    fn serialize<Ser>(&self, serializer: Ser) -> Result<Ser::Ok, Ser::Error>
    where
        Ser: serde::Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<De>(deserializer: De) -> Result<Self, De::Error>
    where
        De: serde::Deserializer<'de>,
    {
        struct IntervalVisitor;
        impl serde::de::Visitor<'_> for IntervalVisitor {
            type Value = Interval;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(r#"an interval string like "2m" or a number of seconds"#)
            }
            fn visit_str<DeError>(self, value: &str) -> Result<Interval, DeError> {
                Ok(Interval(value.to_string()))
            }
            fn visit_i64<DeError>(self, value: i64) -> Result<Interval, DeError> {
                Ok(Interval(value.to_string()))
            }
            fn visit_u64<DeError>(self, value: u64) -> Result<Interval, DeError> {
                Ok(Interval(value.to_string()))
            }
            fn visit_f64<DeError>(self, value: f64) -> Result<Interval, DeError> {
                Ok(Interval(value.to_string()))
            }
        }
        deserializer.deserialize_any(IntervalVisitor)
    }
}

/// The YAML `auth:` block on an upstream. `token` takes priority over
/// `tokenEnv`; either resolves to the credential placed in the
/// `Authorization` header, encoded per [`UpstreamAuthType`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct UpstreamAuthFile {
    pub(super) r#type: UpstreamAuthType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) token: Option<crate::Secret>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) token_env: Option<TokenEnv>,
}

/// How the resolved token is encoded into the `Authorization` header:
/// `bearer` → `Bearer <token>`, `basic` → `Basic <token>` (the token
/// is used verbatim, matching verdaccio's assumption that a `basic`
/// token is already a base64 `user:pass`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum UpstreamAuthType {
    Bearer,
    Basic,
}

/// Verdaccio's `token_env`: either the boolean `true` (read the
/// default `NPM_TOKEN` env var) or a string naming the env var to
/// read. `false` reads nothing.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum TokenEnv {
    Flag(bool),
    Named(String),
}

impl TokenEnv {
    /// Default env var name verdaccio reads for `token_env: true`.
    const DEFAULT_VAR: &'static str = "NPM_TOKEN";

    /// The env var name to read, or `None` for `token_env: false`.
    pub(super) fn var_name(&self) -> Option<&str> {
        match self {
            TokenEnv::Flag(true) => Some(Self::DEFAULT_VAR),
            TokenEnv::Flag(false) => None,
            TokenEnv::Named(name) => Some(name),
        }
    }
}

/// Resolve one parsed [`UpstreamConfigFile`] into a runtime [`UpstreamConfig`],
/// baking the `auth:` credential and `headers:` map into a single
/// [`HeaderMap`]. Reads env vars (for `token_env`) through `Sys` so
/// the resolution is testable.
///
/// The auth-derived `Authorization` header is inserted first, then the
/// custom `headers:` are merged on top, so a custom `Authorization`
/// entry overrides the one derived from `auth:`, matching verdaccio's
/// merge order. A configured `auth:` block that resolves to no token,
/// an unknown header name, or a non-ASCII header value is a config
/// error rather than a silent unauthenticated request.
pub(super) fn resolve_upstream_config<Sys: EnvVar>(
    name: &str,
    file: UpstreamConfigFile,
) -> Result<UpstreamConfig, RegistryError> {
    let headers = upstream_headers::<Sys>(name, &file)?;

    // Parse the verdaccio interval knobs, turning a typo'd value into a
    // config error (named for the offending field) rather than silently
    // falling back to the default.
    let parse_field =
        |field: &str, raw: &Option<Interval>| -> Result<Option<Duration>, RegistryError> {
            raw.as_ref()
                .map(|Interval(value)| {
                    parse_interval(value)
                        .ok_or_else(|| RegistryError::InvalidConfig {
                            reason: format!(
                                "upstream {name:?} has an invalid {field} interval {value:?}",
                            ),
                        })
                })
                .transpose()
        };
    let packument_ttl = parse_field("packumentTtl", &file.packument_ttl)?;
    let timeout = parse_field("timeout", &file.timeout)?.unwrap_or(UpstreamConfig::DEFAULT_TIMEOUT);
    let fail_timeout = parse_field("failTimeout", &file.fail_timeout)?
        .unwrap_or(UpstreamConfig::DEFAULT_FAIL_TIMEOUT);
    let release_age = resolve_release_age(name, &file)?;

    Ok(UpstreamConfig {
        url: file.url,
        headers,
        caching: UpstreamCaching {
            packument_ttl,
            tarballs: file.cache.unwrap_or(true),
            tarball_trust: resolve_tarball_trust(name, file.trust_tarballs_after.as_ref())?,
            checksums: None,
        },
        requests: UpstreamRequestPolicy {
            timeout,
            max_packument_size: resolve_packument_limit(name, file.max_packument_size.as_ref())?,
            max_fails: file.max_fails.unwrap_or(UpstreamConfig::DEFAULT_MAX_FAILS),
            fail_timeout,
        },
        search: file.search,
        public: file.public,
        // The claimed patterns are attached by the caller
        // (`build_registries`); this resolver only handles the serving
        // knobs shared with programmatic construction.
        rules: PackageRules::default(),
        release_age,
    })
}

/// An age counted from a version's publish time. It needs a unit: pnpm reads
/// a bare number as minutes and every other pnpr interval as seconds, so a
/// bare number is refused rather than read either way.
pub(super) fn parse_age(raw: &str) -> Option<Duration> {
    raw.trim()
        .parse::<f64>()
        .is_err()
        .then(|| parse_interval(raw))
        .flatten()
}

/// The `minimumReleaseAge` policy an upstream declares.
fn resolve_release_age(
    name: &str,
    file: &UpstreamConfigFile,
) -> Result<Option<Arc<super::ReleaseAgePolicy>>, RegistryError> {
    let Some(Interval(raw)) = &file.minimum_release_age else {
        if file.minimum_release_age_exclude.is_empty() {
            return Ok(None);
        }
        return Err(RegistryError::InvalidConfig {
            reason: format!(
                "upstream {name:?} declares minimumReleaseAgeExclude without minimumReleaseAge",
            ),
        });
    };
    let minimum_age = parse_age(raw)
        .ok_or_else(|| RegistryError::InvalidConfig {
            reason: format!(
                r#"upstream {name:?} has an invalid minimumReleaseAge {raw:?}; give it a unit, such as "3d" or "12h""#,
            ),
        })?;
    let policy =
        super::ReleaseAgePolicy::new(name, minimum_age, file.minimum_release_age_exclude.clone())?;
    // A zero age holds nothing back, not even a version without a publish time.
    Ok((!minimum_age.is_zero()).then(|| Arc::new(policy)))
}

/// The upstream's request headers: the resolved auth header, then the
/// declared ones.
fn upstream_headers<Sys: EnvVar>(
    name: &str,
    file: &UpstreamConfigFile,
) -> Result<HeaderMap, RegistryError> {
    let mut headers = HeaderMap::new();
    if let Some(auth) = &file.auth {
        let token = resolve_upstream_token::<Sys>(auth)
            .ok_or_else(|| RegistryError::InvalidConfig {
                reason: format!(
                    "upstream {name:?} has an auth block but no token could be resolved \
                     (set auth.token or point auth.tokenEnv at a set env var)",
                ),
            })?;
        let value = match auth.r#type {
            UpstreamAuthType::Bearer => format!("Bearer {token}"),
            UpstreamAuthType::Basic => format!("Basic {token}"),
        };
        let value = HeaderValue::from_str(&value)
            .map_err(|_| RegistryError::InvalidConfig {
                reason: format!("upstream {name:?} auth token is not a valid header value"),
            })?;
        headers.insert(AUTHORIZATION, value);
    }
    for (raw_name, raw_value) in &file.headers {
        let header_name = HeaderName::from_bytes(raw_name.as_bytes())
            .map_err(|_| RegistryError::InvalidConfig {
                reason: format!("upstream {name:?} has an invalid header name {raw_name:?}"),
            })?;
        let header_value = HeaderValue::from_str(raw_value)
            .map_err(|_| RegistryError::InvalidConfig {
                reason: format!("upstream {name:?} header {raw_name:?} has an invalid value"),
            })?;
        headers.insert(header_name, header_value);
    }
    Ok(headers)
}

/// Parse a verdaccio-style interval string into a [`Duration`].
///
/// Accepts the suffixes verdaccio's `parseInterval` understands
/// (`ms`, `s`, `m`, `h`, `d`, `w`) optionally chained without or with
/// whitespace (`"1h30m"`, `"2m 30s"`), and a bare number, which (like
/// verdaccio) is read as **seconds**. A trailing number with no suffix
/// is also seconds. Returns `None` for anything unparsable so the
/// caller can surface a precise config error.
#[must_use]
pub fn parse_interval(raw: &str) -> Option<Duration> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // A bare number is seconds, matching verdaccio (`interval * 1000` ms).
    if let Ok(seconds) = raw.parse::<f64>() {
        // `try_from_secs_f64` rejects negative, non-finite, and
        // out-of-range values, so an absurd config (`"1e30"`) surfaces as
        // a config error rather than panicking pnpr at startup.
        return Duration::try_from_secs_f64(seconds).ok();
    }
    let mut total_seconds = 0f64;
    let mut rest = raw;
    while !rest.is_empty() {
        let (seconds, tail) = parse_interval_term(rest)?;
        total_seconds += seconds;
        rest = tail;
    }
    // Fallible conversion so an overflowing compound (`"999999999999w"`)
    // is rejected as unparsable rather than panicking.
    Duration::try_from_secs_f64(total_seconds).ok()
}

/// One `<number><unit>` term of a compound interval and whatever follows it.
/// Leading whitespace is skipped and a missing unit means seconds, so `"90"`
/// and `"1m 30s"` both parse.
fn parse_interval_term(raw: &str) -> Option<(f64, &str)> {
    let raw = raw.trim_start();
    let number_end = raw
        .bytes()
        .position(|byte| !(byte.is_ascii_digit() || byte == b'.'))
        .unwrap_or(raw.len());
    if number_end == 0 {
        return None;
    }
    let number: f64 = raw[..number_end].parse().ok()?;
    let rest = &raw[number_end..];
    let unit_end = rest
        .bytes()
        .position(|byte| !byte.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let seconds = match &rest[..unit_end] {
        "ms" => number / 1000.0,
        "s" | "" => number,
        "m" => number * 60.0,
        "h" => number * 3600.0,
        "d" => number * 86_400.0,
        "w" => number * 604_800.0,
        _ => return None,
    };
    Some((seconds, &rest[unit_end..]))
}

/// Pick the credential for an upstream's `auth:` block: an explicit
/// `token` wins; otherwise read the env var named by `token_env`.
fn resolve_upstream_token<Sys: EnvVar>(auth: &UpstreamAuthFile) -> Option<String> {
    if let Some(token) = &auth.token {
        return non_empty_token(token);
    }
    let var_name = auth.token_env.as_ref()?.var_name()?;
    Sys::var(var_name).and_then(|token| non_empty_token(&token))
}

fn non_empty_token(token: &str) -> Option<String> {
    (!token.trim().is_empty()).then(|| token.to_string())
}

fn resolve_packument_limit(
    name: &str,
    value: Option<&super::ByteSize>,
) -> Result<usize, RegistryError> {
    let Some(value) = value else {
        return Ok(UpstreamConfig::DEFAULT_MAX_PACKUMENT_SIZE);
    };
    super::parse_byte_size(&value.0)
        .map(usize::try_from)
        .and_then(Result::ok)
        .filter(|size| *size > 0)
        .ok_or_else(|| RegistryError::InvalidConfig {
            reason: format!("upstream {name:?} maxPackumentSize must be a positive byte size"),
        })
}

/// Whether `segment` is a plain file name: it adds no path, query, fragment, or
/// escape to a URL it is appended to. The paths of a `files` upstream and its
/// `checksums` manifest are built from such names.
#[must_use]
pub fn is_plain_file_name(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-+@=~".contains(&byte))
}
