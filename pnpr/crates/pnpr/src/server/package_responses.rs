pub(super) mod processing;

use super::{
    ABBREVIATED_CONTENT_TYPE,
    AppState,
    conditional_requests::is_not_modified,
    release_age::{
        PublishTime,
        time_entry,
    },
    tar_registry::DistView,
};
use axum::{
    body::Body,
    http::{
        HeaderMap,
        StatusCode,
        header,
    },
    response::Response,
};
use indexmap::IndexMap;
use pnpr_config::PackageDocumentsConfig;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::streaming;
use pnpr_upstream::{
    UpstreamTarballRoute,
    abbreviate_packument,
    tarball_basename_for_package,
};
use serde::de::IgnoredAny;
use serde_json::{
    Value,
    value::RawValue,
};
use ssri::Integrity;

/// The version a tarball request resolves to, plus that version's declared
/// `dist.integrity`. The version is found by matching `filename` against
/// each version's `dist.tarball` basename rather than parsing it out of
/// the filename, so a non-canonical name (see [`super::rewrite_tarball_urls`](pnpr_upstream::rewrite_tarball_urls))
/// resolves to the right version, integrity, and OSV identity.
#[derive(Clone)]
pub(super) struct TarballDist {
    pub(super) version: String,
    pub(super) route: UpstreamTarballRoute,
    pub(super) integrity: Integrity,
    pub(super) unpacked_size: Option<u64>,
    /// The version's `time` entry, read only for an upstream with a
    /// `minimumReleaseAge`.
    pub(super) published: PublishTime,
}

/// The `versions[v].dist` subset the tarball serve path reads. A tarball
/// request that misses [`super::BoundTarballDists`](super::upstream_tarballs::BoundTarballDists) reads its package's
/// packument to bind the filename to a declared version and integrity;
/// deserializing into this projection instead of a full `serde_json::Value`
/// skips building (and allocating) the rest of the document on that hot path.
///
/// `Time` is how the projection reads `time`: skipped by default, or kept
/// unparsed as `Option<Box<RawValue>>` so one version's entry can be read.
#[derive(serde::Deserialize)]
pub(super) struct PackumentDists<Time = IgnoredAny> {
    #[serde(default)]
    pub(super) versions: IndexMap<String, VersionDist>,
    #[serde(default)]
    pub(super) time: Time,
}

/// What a [`PackumentDists`] projection can say about a version's publish
/// time.
pub(super) trait PublishTimes {
    fn publish_time(&self, version: &str) -> PublishTime;
}

impl PublishTimes for IgnoredAny {
    fn publish_time(&self, _version: &str) -> PublishTime {
        PublishTime::Unread
    }
}

impl PublishTimes for Option<Box<RawValue>> {
    fn publish_time(&self, version: &str) -> PublishTime {
        PublishTime::Read(self.as_deref().and_then(|time| time_entry(time, version)))
    }
}

#[derive(serde::Deserialize)]
pub(super) struct VersionDist {
    #[serde(default)]
    pub(super) dist: Option<DistBlock>,
}

#[derive(serde::Deserialize)]
pub(super) struct DistBlock {
    #[serde(default)]
    pub(super) tarball: Option<String>,
    #[serde(default)]
    pub(super) integrity: Option<String>,
    /// Legacy hex sha1, the only hash pre-2017 npm publishes carry.
    #[serde(default)]
    pub(super) shasum: Option<String>,
    #[serde(default, rename = "unpackedSize")]
    pub(super) unpacked_size: Option<u64>,
}

pub(super) fn expected_tarball_dist(
    packument: &[u8],
    name: &CanonicalPackageName,
    filename: &str,
) -> Result<Option<TarballDist>, RegistryError> {
    bind_tarball_dist::<IgnoredAny>(packument, name, filename)
}

/// [`expected_tarball_dist`] with the version's publish time.
pub(super) fn expected_timed_tarball_dist(
    packument: &[u8],
    name: &CanonicalPackageName,
    filename: &str,
) -> Result<Option<TarballDist>, RegistryError> {
    bind_tarball_dist::<Option<Box<RawValue>>>(packument, name, filename)
}

fn bind_tarball_dist<Time>(
    packument: &[u8],
    name: &CanonicalPackageName,
    filename: &str,
) -> Result<Option<TarballDist>, RegistryError>
where
    Time: PublishTimes + Default + for<'de> serde::Deserialize<'de>,
{
    let packument: PackumentDists<Time> = serde_json::from_slice(packument)?;
    let mut matches = packument.versions
        .iter()
        .filter_map(|(version, manifest)| {
            let dist = manifest.dist.as_ref()?;
            dist.tarball
                .as_deref()
                .and_then(|url| tarball_basename_for_package(url, name))
                .is_some_and(|basename| basename == filename)
                .then_some((version, dist))
        });
    let Some((version, dist)) = matches.next() else {
        return Ok(None);
    };
    // A tarball name must identify exactly one declaring version, or the
    // integrity and OSV checks below could bind to the wrong one. Two
    // versions sharing a basename is a malformed/hostile packument, never a
    // legitimate registry, so fail closed rather than pick by iteration order.
    if matches.next().is_some() {
        return Err(tarball_integrity_error(
            name.as_str().to_owned(),
            filename.to_owned(),
            "packument declares the same dist.tarball basename for multiple versions".to_string(),
        ));
    }
    let integrity = declared_tarball_integrity(dist, name, filename, version)?;
    let route = UpstreamTarballRoute::from_dist_tarball(dist.tarball.as_deref(), name);
    Ok(Some(TarballDist {
        version: version.clone(),
        route,
        integrity,
        unpacked_size: dist.unpacked_size,
        published: packument.time.publish_time(version),
    }))
}

/// Prefer SRI and fall back to legacy SHA-1, while refusing unverified bytes.
pub(super) fn declared_tarball_integrity(
    dist: &DistBlock,
    name: &CanonicalPackageName,
    filename: &str,
    version: &str,
) -> Result<Integrity, RegistryError> {
    let integrity = if let Some(declared) = dist.integrity.as_deref() {
        streaming::parse_integrity(declared)
            .map_err(|err| {
                tarball_integrity_error(
                    name.as_str().to_owned(),
                    filename.to_owned(),
                    format!("malformed dist.integrity: {err}"),
                )
            })?
    } else {
        let shasum = dist.shasum
            .as_deref()
            .ok_or_else(|| {
                tarball_integrity_error(
                    name.as_str().to_owned(),
                    filename.to_owned(),
                    format!("packument has no dist.integrity or dist.shasum for {version:?}"),
                )
            })?;
        Integrity::from_hex(shasum, ssri::Algorithm::Sha1)
            .map_err(|err| {
                tarball_integrity_error(
                    name.as_str().to_owned(),
                    filename.to_owned(),
                    format!("malformed dist.shasum: {err}"),
                )
            })?
    };
    Ok(integrity)
}

pub(super) fn tarball_stream_error(
    err: streaming::BlobStreamError,
    name: &CanonicalPackageName,
    filename: &str,
) -> RegistryError {
    tarball_stream_error_for_package(err, name.as_str(), filename)
}

pub(super) fn tarball_stream_error_for_package(
    err: streaming::BlobStreamError,
    package: &str,
    filename: &str,
) -> RegistryError {
    match err {
        streaming::BlobStreamError::Upstream { url, source } => {
            RegistryError::UpstreamBody { url, source }
        }
        streaming::BlobStreamError::Io(err) => RegistryError::Io(err),
        streaming::BlobStreamError::Integrity(err) => tarball_integrity_error(
            package.to_owned(),
            filename.to_owned(),
            format!("integrity verification failed: {err}"),
        ),
        streaming::BlobStreamError::TooLarge { limit, received } => tarball_integrity_error(
            package.to_owned(),
            filename.to_owned(),
            format!("tarball body exceeds {limit} byte limit (received {received} bytes)"),
        ),
    }
}

pub(super) fn tarball_integrity_error(
    package: String,
    filename: String,
    reason: String,
) -> RegistryError {
    RegistryError::TarballIntegrity { package, filename, reason }
}

/// True when the client's `Accept` header offers the
/// `application/vnd.npm.install-v1+json` abbreviated MIME. We do a
/// substring match rather than full RFC-7231 q-value parsing, the
/// npm client always sends it as the top-priority option and a
/// substring presence is a reliable signal.
pub(super) fn wants_abbreviated(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .map(reqwest::header::HeaderValue::to_str)
        .and_then(Result::ok)
        .is_some_and(|accept| accept.contains(ABBREVIATED_CONTENT_TYPE))
}

pub(super) async fn packument_response(
    name: &CanonicalPackageName,
    source: processing::PackumentSource,
    tarball_base: &str,
    view: DistView<'_>,
    state: &AppState,
    request: PackumentRequest<'_>,
    max_age: u64,
) -> Result<Response, RegistryError> {
    let (representation, validators) = match request {
        PackumentRequest::Read(headers) => (Representation::requested(headers), Some(headers)),
        PackumentRequest::Write => (Representation::Write, None),
    };
    let rendered =
        processing::render(name, source, tarball_base, view, state, representation).await?;
    if let Some(headers) = validators
        && is_not_modified(headers, &rendered.etag, rendered.last_modified.as_deref())
    {
        return Ok(packument_not_modified_response(
            &rendered.etag,
            rendered.last_modified.clone(),
            max_age,
        ));
    }
    Ok(packument_ok_response(
        rendered.body.clone(),
        rendered.content_type,
        &rendered.etag,
        rendered.last_modified.clone(),
        max_age,
    ))
}

#[derive(Clone, Copy)]
pub(super) enum PackumentRequest<'a> {
    Read(&'a HeaderMap),
    Write,
}

/// The form of a package document a client asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Representation {
    Full,
    Write,
    Abbreviated,
    /// pnpr's own format (see [`super::split_packuments`]).
    InstallV2,
}

impl Representation {
    fn requested(headers: &HeaderMap) -> Self {
        if super::split_packuments::wants_install_v2(headers) {
            Representation::InstallV2
        } else if wants_abbreviated(headers) {
            Representation::Abbreviated
        } else {
            Representation::Full
        }
    }

    /// The document's body and content type. pnpr's facts about the archives
    /// and the revision protocol's fields are only in pnpr's format: npm's
    /// documents keep the versions as npm clients read them.
    fn render(
        self,
        mut doc: Value,
        documents: &PackageDocumentsConfig,
        now: jiff::Timestamp,
        view: DistView<'_>,
    ) -> Result<(Vec<u8>, &'static str), RegistryError> {
        if self == Representation::InstallV2 {
            let anchor = super::split_packuments::document_anchor(&doc).unwrap_or(now);
            let trimmed = abbreviate_packument(&doc, anchor);
            // A hosted tar route's archive digest differs from its accepted record's.
            let body = if view.hosted && view.tar_registry {
                serde_json::to_vec(&super::split_packuments::install_v2(&trimmed, documents))?
            } else {
                super::split_packuments::install_v2_body(&trimmed, documents)?
            };
            return Ok((body, super::split_packuments::INSTALL_V2_CONTENT_TYPE));
        }
        super::split_packuments::without_pnpr_facts_in(&mut doc);
        if self == Representation::Abbreviated {
            let trimmed = abbreviate_packument(&doc, now);
            return Ok((serde_json::to_vec(&trimmed)?, ABBREVIATED_CONTENT_TYPE));
        }
        Ok((serde_json::to_vec(&doc)?, "application/json"))
    }
}

/// The response header that tells a client a package document comes from
/// pnpr, so pnpm can warn about a registry not declared `serverType: pnpr`.
/// Its value names no build, which would only help fingerprint the server.
const PNPR_REGISTRY_HEADER: &str = "pnpr-registry";
const PNPR_REGISTRY_HEADER_VALUE: &str = "1";

fn packument_not_modified_response(
    etag: &str,
    last_modified: Option<String>,
    max_age: u64,
) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .header(header::VARY, "Accept")
        .header(header::CACHE_CONTROL, format!("public, max-age={max_age}"))
        .header(PNPR_REGISTRY_HEADER, PNPR_REGISTRY_HEADER_VALUE);
    if let Some(last_modified) = last_modified {
        builder = builder.header(header::LAST_MODIFIED, last_modified);
    }
    builder
        .body(Body::empty())
        .expect("static-shape response always builds")
}

fn packument_ok_response(
    body: axum::body::Bytes,
    content_type: &'static str,
    etag: &str,
    last_modified: Option<String>,
    max_age: u64,
) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::ETAG, etag)
        .header(header::VARY, "Accept")
        .header(header::CACHE_CONTROL, format!("public, max-age={max_age}"))
        .header(PNPR_REGISTRY_HEADER, PNPR_REGISTRY_HEADER_VALUE);
    if let Some(last_modified) = last_modified {
        builder = builder.header(header::LAST_MODIFIED, last_modified);
    }
    builder
        .body(Body::from(body))
        .expect("static-shape response always builds")
}

pub(super) fn packument_bytes_response(bytes: Vec<u8>, content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(bytes))
        .expect("static-shape response always builds")
}

/// `Last-Modified` value for a served packument: the document's
/// `time.modified` in HTTP-date form. Lets a client's release-age check
/// (pnpm's `minimumReleaseAge`) learn the package-level last-publish
/// upper bound from response headers alone, a `HEAD` costs ~no bytes
/// where the abbreviated body runs to hundreds of KB. Fractional
/// seconds round *up* to the next whole second: the header must stay
/// an upper bound on the publish time, and truncating would understate
/// it by up to 999ms, exactly the window a release-age check guards.
/// `None` when the document carries no parsable `time.modified`; the
/// header is omitted then.
pub(super) fn packument_last_modified(doc: &Value) -> Option<String> {
    let modified = doc
        .get("time")?
        .get("modified")?
        .as_str()?;
    let parsed = pnpm_time::parse_rfc3339(modified).ok()?;
    let whole_seconds = parsed
        .round(jiff::TimestampRound::new().smallest(jiff::Unit::Second).mode(jiff::RoundMode::Ceil))
        .ok()?;
    Some(whole_seconds.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

pub(super) fn tarball_response(body: Body, content_length: Option<u64>) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream");
    if let Some(len) = content_length {
        builder = builder.header(header::CONTENT_LENGTH, len);
    }
    builder.body(body).expect("static-shape response always builds")
}

/// `response` with the generation its package view was rendered from.
pub(super) fn with_generation(
    mut response: Response,
    generation: Option<&pnpr_storage::database::Generation>,
) -> Response {
    let value = generation.and_then(|generation| {
        axum::http::HeaderValue::from_str(&generation.to_string()).ok()
    });
    if let Some(value) = value {
        response.headers_mut().insert(super::GENERATION_HEADER, value);
    }
    response
}
