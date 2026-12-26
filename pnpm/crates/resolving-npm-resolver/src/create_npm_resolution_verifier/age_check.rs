use super::{
    NpmResolutionVerifier,
    uncheckable,
};
use crate::{
    lookup_context::{
        package_key,
        version_key,
    },
    pick_package::{
        SkippedTimeCheck,
        UndatedSubject,
        warn_missing_time_once,
    },
    registry_url::to_registry_url,
    violation_codes::MINIMUM_RELEASE_AGE_VIOLATION_CODE,
};
use jiff::Timestamp;
use pnpm_lockfile::PkgName;
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    parse_packument_timestamp,
};
use std::sync::Arc;
use tokio::sync::OnceCell;

impl NpmResolutionVerifier {
    /// Tolerate a version the registry does not date only when configured.
    /// A pin the packument does not list is not published and must still
    /// fail closed.
    pub(super) async fn missing_publish_time_verdict(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Option<ResolutionVerification> {
        // The preceding lookup has already populated the cache.
        let full = match self.fetch_full_meta_time(registry, name).await {
            Ok(full) => full,
            Err(message) => return Some(ResolutionVerification::FetchFailed { message }),
        };
        let reason = if !full.undated_versions.contains(version) {
            "version not present in registry manifest"
        } else if !pnpm_resolving_resolver_base::allow_missing_release_time(
            self.routing.registry_options_by_url.as_ref(),
            registry,
            self.metadata.ignore_missing_time_field,
        ) {
            "missing publish time"
        } else {
            let pkg_name = name.to_string();
            let subject = UndatedSubject {
                pkg_name: &pkg_name,
                version: full.time.is_some().then_some(version),
            };
            warn_missing_time_once(
                subject,
                SkippedTimeCheck::MinimumReleaseAge,
                self.metadata.http_client.warning_handler(),
            );
            return None;
        };
        Some(ResolutionVerification::Err {
            code: MINIMUM_RELEASE_AGE_VIOLATION_CODE,
            reason: uncheckable("minimumReleaseAge", reason),
        })
    }

    pub(super) async fn run_age_check(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
        registry_name: Option<&str>,
    ) -> Option<ResolutionVerification> {
        let cutoff = self.release_age.cutoff.expect("cutoff is Some when age check is active");
        // Cheapest layer: for an entry whose canonical tarball this
        // install fetches (existence fail-closed by the fetch itself),
        // a package-level `Last-Modified` older than the cutoff bounds
        // every version's publish time, no metadata body needed. The
        // evidence cell is consulted before the probe so installs that
        // never fill it (no materialization, or a resolver alongside)
        // send no extra request.
        let planned_key =
            (name.to_string(), version.to_string(), registry_name.map(str::to_string));
        if self.artifacts.canonical_fetches
            .as_ref()
            .and_then(|cell| cell.get())
            .is_some_and(|planned| planned.contains(&planned_key))
            && self.head_modified_is_before(registry, name, cutoff).await
        {
            return None;
        }
        let published = match self.fetch_published_at(registry, name, version).await {
            Ok(value) => value,
            // A transport failure propagates the registry's own fetch error so
            // the install aborts with it; a successful fetch that merely lacks a
            // timestamp is handled below.
            Err(message) => return Some(ResolutionVerification::FetchFailed { message }),
        };
        let Some(published) = published else {
            return self.missing_publish_time_verdict(registry, name, version).await;
        };
        let Some(parsed) = parse_packument_timestamp(&published) else {
            return Some(ResolutionVerification::Err {
                code: MINIMUM_RELEASE_AGE_VIOLATION_CODE,
                reason: "publish timestamp is not a valid date".to_string(),
            });
        };
        if parsed > cutoff {
            return Some(ResolutionVerification::Err {
                code: MINIMUM_RELEASE_AGE_VIOLATION_CODE,
                reason: format!(
                    "was published at {published}, within the minimumReleaseAge cutoff ({cutoff}{counted_from})",
                    cutoff = pnpm_time::format_millis(cutoff),
                    counted_from =
                        if self.now.is_some() { ", counted back from referenceTime" } else { "" },
                ),
            });
        }
        None
    }

    /// Whether the package-level `Last-Modified` a packument `HEAD`
    /// reports is older than `cutoff` by more than the header's own
    /// one-second resolution. HTTP dates carry whole seconds, and a
    /// registry that truncates a fractional `time.modified` understates
    /// it by up to 999ms, the guard band keeps the comparison an upper
    /// bound regardless of how the server rounds. `false` when the
    /// probe fails, the header is missing or unparsable, or the
    /// registry is unreachable, the caller falls through to the
    /// metadata-backed layers, so the probe can only ever *save* a
    /// body, never widen what passes. Trust-wise the header is the same
    /// statement as the packument body's `time.modified`, served by the
    /// same registry. One probe per `(registry, name)`, queued in the
    /// background network class.
    pub(super) async fn head_modified_is_before(
        &self,
        registry: &str,
        name: &PkgName,
        cutoff: Timestamp,
    ) -> bool {
        if self.metadata.offline {
            return false;
        }
        let key = package_key(registry, &name.to_string());
        let cell = {
            let mut cache = self.lookup_context.head_modified.lock().await;
            Arc::clone(
                cache
                    .entry(key)
                    .or_insert_with(|| Arc::new(OnceCell::new())),
            )
        };
        let modified = cell.get_or_init(|| self.fetch_head_modified(registry, name)).await;
        modified
            .as_deref()
            .map(httpdate::parse_http_date)
            .and_then(Result::ok)
            .map(Timestamp::try_from)
            .and_then(Result::ok)
            .and_then(|parsed| {
                parsed
                    .checked_add(jiff::SignedDuration::from_secs(1))
                    .ok()
            })
            .is_some_and(|upper_bound| upper_bound <= cutoff)
    }

    async fn fetch_head_modified(&self, registry: &str, name: &PkgName) -> Option<String> {
        let url = to_registry_url(registry, &name.to_string());
        let package = name.to_string();
        let sent = match self.metadata.auth_headers.fetch_local(
            &url,
            Some(&package),
            reqwest::header::HeaderMap::new(),
        ) {
            Some(response) => Ok(response.await),
            None => pnpm_network::PackageRequest {
                url: &url,
                package: &package,
                auth: &self.metadata.auth_headers,
                headers: reqwest::header::HeaderMap::new(),
                method: reqwest::Method::HEAD,
                priority: pnpm_network::BACKGROUND,
            }
            .send_once(&self.metadata.http_client)
            .await
            .map(|(_, response)| response),
        };
        let response = match sent {
            Ok(response) if response.status().is_success() => response,
            _ => return None,
        };
        response
            .headers()
            .get("last-modified")
            .map(reqwest::header::HeaderValue::to_str)
            .and_then(Result::ok)
            .map(str::to_string)
    }

    /// Per-`(registry, name, version)` lookup with a layered fallback.
    pub(super) async fn fetch_published_at(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Result<Option<String>, String> {
        let key = version_key(registry, &name.to_string(), version);
        let cell = {
            let mut cache = self.lookup_context.published_at.lock().await;
            Arc::clone(
                cache
                    .entry(key)
                    .or_insert_with(|| Arc::new(OnceCell::new())),
            )
        };
        cell.get_or_init(|| async { self.resolve_published_at(registry, name, version).await })
            .await
            .clone()
    }

    /// Layered publish-timestamp lookup:
    ///
    /// 1. **Abbreviated-`modified` shortcut.** Abbreviated metadata is
    ///    a small per-name document the resolver typically already
    ///    holds. Its package-level `modified` is an upper bound on
    ///    every version's publish time, if it's older than the
    ///    cutoff *and* the pinned version is still listed in
    ///    `versions`, the gate is satisfied without per-version
    ///    timestamps. Costs at most one abbreviated GET per name on
    ///    cold cache; the full-meta fallback below is hundreds of KB
    ///    bigger per package.
    /// 2. **Abbreviated per-version `time`.** When the document step 1
    ///    read carries a `time` map, it already holds the exact
    ///    per-version timestamp, so a recent `modified` does not have
    ///    to escalate to the per-version fallbacks below. Registries
    ///    that serve `time` in abbreviated metadata (Verdaccio 5.15.1+,
    ///    pnpr) do, and so does a mirror the resolver upgraded to the
    ///    full document for its own release-age check.
    /// 3. **On-disk full-meta mirror.** If a previous verification
    ///    populated `<cache_dir>/v12/metadata-full/.../<name>.jsonl`,
    ///    take the per-version timestamp from there with no network.
    /// 4. **Npm attestation endpoint.** Small payload, just this
    ///    version's Sigstore-anchored timestamp. Wins on cold cache
    ///    when the package was published with provenance.
    /// 5. **Full metadata fetch.** Last resort.
    pub(super) async fn resolve_published_at(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Result<Option<String>, String> {
        if let Some(value) = self.try_abbreviated_modified_shortcut(registry, name, version).await {
            return Ok(Some(value));
        }
        if let Some(value) = self.abbreviated_version_time(registry, name, version).await {
            return Ok(Some(value));
        }
        if let Some(map) = self.read_local_meta_time(registry, name).await
            && let Some(value) = map.get(version)
        {
            return Ok(Some(value.clone()));
        }
        if let Some(value) = self.fetch_attestation_time(registry, name, version).await? {
            return Ok(Some(value));
        }
        let full_meta_time = self.fetch_full_meta_time(registry, name).await?;
        Ok(full_meta_time.time
            .as_ref()
            .and_then(|time| time.get(version))
            .cloned())
    }

    /// Returns the package's `modified` timestamp *iff* it proves the
    /// gate would pass, i.e. it's strictly older than the policy
    /// cutoff *and* the pinned version is still listed in the
    /// package's current versions map.
    ///
    /// The version check is the fail-closed contract: an unpublished
    /// or never-published pin must not slip through on a stale
    /// package-level `modified` timestamp.
    pub(super) async fn try_abbreviated_modified_shortcut(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Option<String> {
        let cutoff = self.release_age.cutoff.expect("cutoff is Some when age check is active");
        // A fetch failure here is fine: ignore the error and fall back to
        // per-version lookups, the same as a successful-but-uninformative
        // metadata response.
        let Ok(meta) = self.fetch_abbreviated_meta(registry, name).await else {
            return None;
        };
        let modified = meta.modified.as_deref()?;
        let parsed = parse_packument_timestamp(modified)?;
        if parsed >= cutoff {
            return None;
        }
        meta.version(version)?;
        Some(modified.to_owned())
    }

    /// The pinned version's publish timestamp from the abbreviated
    /// document's `time` map. Reuses the same cached projection as the
    /// `modified` shortcut, so the whole lookup stays within the one
    /// document the verifier already holds. A fetch failure or an absent entry falls through to the
    /// per-version fallbacks, exactly like the shortcut above.
    pub(super) async fn abbreviated_version_time(
        &self,
        registry: &str,
        name: &PkgName,
        version: &str,
    ) -> Option<String> {
        let meta = self.fetch_abbreviated_meta(registry, name).await.ok()?;
        meta.version_time
            .as_ref()?
            .get(version)
            .cloned()
    }
}

impl super::ReleaseAgeCheck {
    pub(super) fn new(opts: super::VerificationReleaseAgeOptions, now: Option<Timestamp>) -> Self {
        let checked_at = now.unwrap_or_else(Timestamp::now);
        let cutoff = super::policy_snapshot::minimum_release_age_cutoff(&opts, Some(checked_at));
        let sorted_excludes = super::policy_snapshot::sorted_unique(opts.exclude_patterns);
        Self {
            minimum_minutes: opts.minimum_minutes,
            checked_at,
            cutoff,
            exclude: opts.exclude,
            sorted_excludes,
        }
    }

    pub(super) fn age_check_active(&self) -> bool {
        self.minimum_minutes.is_some_and(|minutes| minutes > 0)
    }
}
