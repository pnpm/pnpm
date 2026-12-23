pub use routes::{
    revision_route_tarball_version,
    tarball_basename,
    tarball_basename_for_package,
    version_route_tarball_version,
};

mod routes;

use pnpm_checkable_integrity::OwnedCheckableIntegrity;
use pnpm_lockfile::{
    MAX_TARBALL_REVISION,
    TarballRevision,
    has_complete_sha512_digest,
    is_revision_registry_tarball_url,
    revision_registry_tarball_url,
};
use pnpr_package_name::CanonicalPackageName;
use routes::is_addressable_version;
use serde_json::Value;
use ssri::Integrity;

/// Rewrite every `dist.tarball` in `value` to a URL served by *this*
/// registry instead of whatever URL the source put there. When the version
/// has an addressable version string, the new URL is `{public_url}/{pkg}@{version}`,
/// and `serve_package_tarball` resolves the version's declared `dist.tarball`
/// filename and `dist.integrity` from its packument or version manifest. When
/// no addressable version is available (such as a top-level manifest without a
/// `version` field), the fallback URL is `{public_url}/{pkg}/-/{basename}`.
///
/// Walks both packument shape (`{ "versions": { v: { dist: ... } } }`)
/// and single-version manifest shape (`{ dist: ... }` at the top level)
/// so a single helper covers both endpoints.
pub fn rewrite_tarball_urls(value: &mut Value, pkg: &CanonicalPackageName, public_url: &str) {
    rewrite_tarball_urls_from_registry(value, pkg, None, public_url);
}

/// Rewrite tarball URLs from an upstream registry, preserving valid revision routes.
pub fn rewrite_upstream_tarball_urls(
    value: &mut Value,
    pkg: &CanonicalPackageName,
    source_registry: &str,
    public_url: &str,
) {
    rewrite_tarball_urls_from_registry(value, pkg, Some(source_registry), public_url);
}

pub(super) fn rewrite_tarball_urls_from_registry(
    value: &mut Value,
    pkg: &CanonicalPackageName,
    source_registry: Option<&str>,
    public_url: &str,
) {
    let public_url = public_url.trim_end_matches('/');
    if let Some(versions) = value.get_mut("versions").and_then(Value::as_object_mut) {
        for (version_key, manifest) in versions {
            rewrite_dist_tarball(manifest, pkg, Some(version_key), source_registry, public_url);
        }
    }
    rewrite_dist_tarball(value, pkg, None, source_registry, public_url);
}

pub(super) fn rewrite_dist_tarball(
    value: &mut Value,
    pkg: &CanonicalPackageName,
    expected_version: Option<&str>,
    source_registry: Option<&str>,
    public_url: &str,
) {
    // Every string `dist.tarball` must be rewritten to a route on *this*
    // server, where integrity and OSV are enforced, never passed through.
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .filter(|version| expected_version.is_none_or(|expected| *version == expected))
        .map(str::to_string);
    let Some(dist) = value.get_mut("dist").and_then(Value::as_object_mut) else {
        return;
    };
    dist.remove("pnpr");
    rewrite_dist_attestations(dist, pkg, version.as_deref(), public_url);
    if let (Some(source_registry), Some(version)) = (source_registry, version.as_deref()) {
        rewrite_upstream_revision_tarball_urls(dist, pkg, version, source_registry, public_url);
    }
    let revision_url = source_registry
        .zip(version.as_deref())
        .and_then(|(source_registry, version)| {
            unique_revision_url(dist, pkg, version, source_registry, public_url)
        });
    if let Some(revision_url) = revision_url {
        dist.insert("tarball".to_string(), Value::String(revision_url));
        // They sign or hash a source `.tgz`, not the revision's tar.
        for source_field in ["shasum", "signatures", "npm-signature"] {
            dist.remove(source_field);
        }
        return;
    }
    // Without a validated selection, the version is ordinary metadata.
    dist.remove("revision");
    dist.remove("revisions");
    let Some(tarball_value) = dist.get_mut("tarball") else { return };
    let Some(tarball) = tarball_value.as_str() else { return };
    let target_version = version.as_deref().or(expected_version);
    *tarball_value = Value::String(rewritten_tarball_url(pkg, target_version, tarball, public_url));
}

fn rewritten_tarball_url(
    pkg: &CanonicalPackageName,
    version: Option<&str>,
    tarball: &str,
    public_url: &str,
) -> String {
    if let Some(version) = version
        && is_addressable_version(version)
    {
        return format!("{public_url}/{pkg}@{version}", pkg = pkg.as_str());
    }
    let filename = tarball_basename_for_package(tarball, pkg)
        .map(std::borrow::Cow::into_owned)
        .or_else(|| version.map(|version| pkg.tarball_name_for_version(version)))
        .unwrap_or_default();
    format!("{public_url}/{}/-/{filename}", pkg.as_str())
}

fn rewrite_dist_attestations(
    dist: &mut serde_json::Map<String, Value>,
    pkg: &CanonicalPackageName,
    version: Option<&str>,
    public_url: &str,
) {
    if let Some(attestations) = dist.get_mut("attestations").and_then(Value::as_object_mut)
        && let Some(version) = version
    {
        attestations.insert(
            "url".to_string(),
            Value::String(format!("{public_url}/-/npm/v1/attestations/{}@{version}", pkg.as_str())),
        );
    }
}

/// The revision tarball route on this server for the packument's selected
/// revision, when the history lists revision 0 once and every revision number
/// in the history is unique.
pub(super) fn unique_revision_url(
    dist: &serde_json::Map<String, Value>,
    pkg: &CanonicalPackageName,
    version: &str,
    source_registry: &str,
    public_url: &str,
) -> Option<String> {
    let revision_num = dist.get("revision")?.as_u64()?;
    let revision = TarballRevision::try_from(revision_num).ok()?;
    let integrity: Integrity = dist
        .get("integrity")?
        .as_str()?
        .parse()
        .ok()?;
    if !has_complete_sha512_digest(&integrity) {
        return None;
    }
    let tarball = dist.get("tarball")?.as_str()?;
    if !is_revision_registry_tarball_url(tarball, pkg.as_str(), version, revision, source_registry)
    {
        return None;
    }
    let revision_url = revision_registry_tarball_url(pkg.as_str(), version, revision, public_url)?;
    let history = dist.get("revisions")?.as_array()?;
    let originals = history
        .iter()
        .filter(|entry| entry.get("revision").and_then(Value::as_u64) == Some(0))
        .count();
    if originals != 1 {
        return None;
    }
    let matches = history
        .iter()
        .filter(|entry| {
            entry.get("revision").and_then(Value::as_u64) == Some(revision_num)
                && entry
                    .get("integrity")
                    .and_then(Value::as_str)
                    .map(str::parse::<Integrity>)
                    .and_then(Result::ok)
                    .is_some_and(|candidate| candidate == integrity)
                && entry.get("tarball").and_then(Value::as_str) == Some(revision_url.as_str())
        })
        .count();
    (matches == 1).then_some(revision_url)
}

pub(super) fn rewrite_upstream_revision_tarball_urls(
    dist: &mut serde_json::Map<String, Value>,
    pkg: &CanonicalPackageName,
    version: &str,
    source_registry: &str,
    public_url: &str,
) {
    let Some(revisions) = dist.get_mut("revisions").and_then(Value::as_array_mut) else {
        return;
    };
    revisions.retain_mut(|revision| {
        revision
            .as_object_mut()
            .is_some_and(|revision| {
                rewrite_revision_tarball(revision, pkg, version, source_registry, public_url)
            })
    });
}

/// Point one revision's tarball at pnpr, dropping the revision when anything
/// about it fails to check out against the source registry.
pub(super) fn rewrite_revision_tarball(
    revision: &mut serde_json::Map<String, Value>,
    pkg: &CanonicalPackageName,
    version: &str,
    source_registry: &str,
    public_url: &str,
) -> bool {
    let Some(number) = revision.get("revision").and_then(Value::as_u64) else {
        return false;
    };
    let Ok(rev) = TarballRevision::try_from(number) else {
        return false;
    };
    if number > MAX_TARBALL_REVISION || !revision.get("manifest").is_some_and(Value::is_object) {
        return false;
    }
    let has_sha512 = revision
        .get("integrity")
        .and_then(Value::as_str)
        .map(str::parse::<Integrity>)
        .and_then(Result::ok)
        .is_some_and(|integrity| has_complete_sha512_digest(&integrity));
    if !has_sha512 {
        return false;
    }
    let addressed = revision
        .get("tarball")
        .and_then(Value::as_str)
        .is_some_and(|tarball| {
            is_revision_registry_tarball_url(tarball, pkg.as_str(), version, rev, source_registry)
        });
    if !addressed {
        return false;
    }
    let Some(tarball) = revision_registry_tarball_url(pkg.as_str(), version, rev, public_url)
    else {
        return false;
    };
    revision.insert("tarball".to_string(), Value::String(tarball));
    true
}

/// Look up the version manifest for `version_or_tag` inside a parsed
/// packument: if the string matches a dist-tag it resolves through
/// `dist-tags[tag]` first, otherwise it's taken as a literal version.
/// Returns the version's manifest *with* the `dist.tarball` rewritten
/// to point at this server.
#[must_use]
pub fn extract_version_manifest(
    packument: &Value,
    pkg: &CanonicalPackageName,
    version_or_tag: &str,
    public_url: &str,
) -> Option<Value> {
    extract_version_manifest_from_registry(packument, pkg, version_or_tag, None, public_url)
}

/// Extract a version manifest while preserving valid upstream revision routes.
#[must_use]
pub fn extract_upstream_version_manifest(
    packument: &Value,
    pkg: &CanonicalPackageName,
    version_or_tag: &str,
    source_registry: &str,
    public_url: &str,
) -> Option<Value> {
    extract_version_manifest_from_registry(
        packument,
        pkg,
        version_or_tag,
        Some(source_registry),
        public_url,
    )
}

pub(super) fn extract_version_manifest_from_registry(
    packument: &Value,
    pkg: &CanonicalPackageName,
    version_or_tag: &str,
    source_registry: Option<&str>,
    public_url: &str,
) -> Option<Value> {
    let resolved = packument
        .get("dist-tags")
        .and_then(|tags| tags.get(version_or_tag))
        .and_then(Value::as_str)
        .unwrap_or(version_or_tag);
    let mut manifest = packument
        .get("versions")?
        .get(resolved)?
        .clone();
    rewrite_dist_tarball(
        &mut manifest,
        pkg,
        Some(resolved),
        source_registry,
        public_url.trim_end_matches('/'),
    );
    Some(manifest)
}

#[derive(serde::Deserialize)]
struct PackumentRevisionDists {
    #[serde(default)]
    versions: std::collections::HashMap<String, VersionRevisionDist>,
}

#[derive(serde::Deserialize)]
struct VersionRevisionDist {
    #[serde(default)]
    version: Option<Value>,
    #[serde(default)]
    dist: Option<Value>,
}

/// Extract the verified `sha512` integrity of `revision` for `version` from
/// an upstream packument. Returns `Ok(None)` when the version is absent, is not
/// a valid revision-aware version, or does not advertise `revision` uniquely.
///
/// # Errors
///
/// Returns an error if `packument` is not valid JSON.
pub fn extract_upstream_revision_integrity(
    packument: &[u8],
    pkg: &CanonicalPackageName,
    version: &str,
    revision: TarballRevision,
    source_registry: &str,
) -> Result<Option<OwnedCheckableIntegrity>, serde_json::Error> {
    let mut parsed: PackumentRevisionDists = serde_json::from_slice(packument)?;
    Ok(extract_version_revision_integrity(
        parsed.versions.remove(version),
        pkg,
        version,
        revision,
        source_registry.trim_end_matches('/'),
    ))
}

fn extract_version_revision_integrity(
    manifest: Option<VersionRevisionDist>,
    pkg: &CanonicalPackageName,
    version: &str,
    revision: TarballRevision,
    source_registry: &str,
) -> Option<OwnedCheckableIntegrity> {
    let manifest = manifest?;
    if manifest.version.as_ref().and_then(Value::as_str) != Some(version) {
        return None;
    }
    let Value::Object(mut dist) = manifest.dist? else {
        return None;
    };
    rewrite_upstream_revision_tarball_urls(
        &mut dist,
        pkg,
        version,
        source_registry,
        source_registry,
    );
    unique_revision_url(&dist, pkg, version, source_registry, source_registry)?;
    let revisions = dist.get("revisions")?.as_array()?;
    let mut matches = revisions
        .iter()
        .filter(|entry| entry.get("revision").and_then(Value::as_u64) == Some(revision.get()));
    let matched = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    matched
        .get("integrity")?
        .as_str()?
        .parse::<Integrity>()
        .ok()
        .filter(has_complete_sha512_digest)
        .and_then(OwnedCheckableIntegrity::new)
}
