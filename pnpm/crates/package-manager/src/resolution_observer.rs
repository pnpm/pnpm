//! Resolver wrapper that reports each resolved tarball package as the
//! tree walk yields it.
//!
//! Unlike [`crate::PrefetchingResolver`], which kicks off a background
//! *download* per resolution, [`ObservingResolver`] does no I/O; it
//! forwards a lightweight fetch hint to a [`ResolutionObserver`]. The
//! pnpr server installs an observer that streams each hint to the client
//! as an NDJSON `package` frame, so the client begins fetching tarballs
//! while the server is still resolving.

use crate::install_package_from_registry::{
    extract_tarball,
    manifest_file_count,
    manifest_requires_build,
    manifest_unpacked_size,
};
use dashmap::DashSet;
use pnpm_resolving_resolver_base::{
    LatestQuery,
    PackageVersionGuard,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pnpm_tarball::SharedReportedProgressKeys;
use std::sync::Arc;

/// One resolved tarball-shaped package, surfaced as the resolver's tree
/// walk claims it. Carries exactly what a client needs to start fetching
/// the tarball before the full lockfile is assembled. Borrowed: the
/// observer copies whatever it needs out of the call.
pub struct ResolvedPackageHint<'a> {
    /// Subresource-integrity string (`sha512-...`).
    pub integrity: &'a str,
    /// The resolver's `dist.tarball` URL, the same string the install
    /// pass looks up in the shared mem cache.
    pub tarball_url: &'a str,
    /// `dist.unpackedSize` from the resolver-fetched manifest, when
    /// the registry published one. Lets the fetching side size its
    /// decompression buffer exactly and start the largest archives
    /// first when the connection pool is saturated.
    pub unpacked_size: Option<usize>,
    /// `dist.fileCount` from the resolver-fetched manifest, when the
    /// registry published one. The per-file term of the download
    /// priority's pipeline-work estimate.
    pub file_count: Option<usize>,
    /// Registry artifact revision. Its presence selects the immutable
    /// one-request, no-redirect download policy on the client.
    pub revision: Option<u64>,
    /// `dist.pnpr.requiresBuild` from the resolver-fetched manifest, when
    /// the registry published one.
    pub requires_build: Option<bool>,
    /// Whether the package resolved from a registry (npm / named / jsr), so
    /// [`Self::tarball_url`] is the registry packument's `dist.tarball`. A
    /// server router must classify such a package by its *registry* route, not
    /// by the tarball host (which can differ for a split-domain registry)
    /// to avoid emitting (and leaking) a private upstream tarball URL. `false`
    /// for a direct tarball/git/local dependency, whose tarball URL *is* its
    /// source.
    pub from_registry: bool,
    pub identity: ResolvedPackageIdentity<'a>,
}

pub struct ResolvedPackageIdentity<'a> {
    /// Canonical `name@version` identifier, the store-index
    /// `package_id` the install pass keys downloads by.
    pub id: &'a str,
    pub name: &'a str,
    pub version: &'a str,
}

/// Sink notified once per resolved tarball package during a resolve.
/// Implemented by the pnpr server to stream fetch frames to the client.
pub trait ResolutionObserver: Send + Sync {
    fn on_resolved(&self, hint: ResolvedPackageHint<'_>);

    /// Notified once per distinct [`pnpm_resolving_resolver_base::PkgResolutionId`]
    /// resolved during this tree walk, regardless of artifact shape.
    fn on_resolution_id(&self, _id: &str) {}

    fn package_version_guard(&self) -> Option<Arc<dyn PackageVersionGuard>> {
        None
    }

    /// Extra `minimumReleaseAgeExclude` specs to merge into the resolve's
    /// maturity-cutoff exclusions for this run. `pnpm audit --fix update`
    /// returns the patched versions here so the resolver may install them
    /// even when `minimumReleaseAge` would otherwise block a fresh release.
    /// `None`/empty leaves the config value untouched.
    fn minimum_release_age_exclude_override(&self) -> Option<Vec<String>> {
        None
    }

    /// Install-scoped package-status keys this observer coordinates with
    /// fetch and materialization paths.
    fn progress_reported(&self) -> Option<SharedReportedProgressKeys> {
        None
    }

    /// Emit deferred package progress after fetch and materialization paths
    /// settle, before `ImportingDone` and `Summary`. Called once on a
    /// successful fresh-resolution install.
    fn flush_progress(&self) {}

    /// Maximum peer-resolved package snapshots allowed in a workspace graph.
    fn max_snapshots(&self) -> Option<usize> {
        None
    }

    /// Cooperative cancellation probe polled during synchronous resolution passes.
    fn cancellation_check(&self) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
        None
    }
}

/// Wraps an inner [`Resolver`], forwarding each tarball-shaped result to
/// a [`ResolutionObserver`] as the deps-resolver claims it.
///
/// Non-tarball resolutions (git, directory, registry-shape, binary,
/// variations) and results missing a structured `name@version` are
/// skipped, the client fetches those through their own protocol paths,
/// not a plain tarball download.
pub struct ObservingResolver {
    inner: Box<dyn Resolver>,
    observer: Arc<dyn ResolutionObserver>,
    /// Cache identities already reported. The deps-resolver calls
    /// `resolve` once per `(parent, child)` edge, so the same package
    /// surfaces many times; dedup collapses those to a single frame.
    /// Two resolutions naming one URL are two archives when they pin
    /// different hashes, and the prefetch the frame starts keys them
    /// apart, so the identity is what dedups here too. Mirrors
    /// `PrefetchingResolver::spawned_downloads`.
    seen: DashSet<String>,
    /// Distinct [`pnpm_resolving_resolver_base::PkgResolutionId`]s claimed
    /// during this walk, including non-tarball resolutions.
    seen_ids: DashSet<String>,
}

impl ObservingResolver {
    pub fn new(inner: Box<dyn Resolver>, observer: Arc<dyn ResolutionObserver>) -> Self {
        ObservingResolver { inner, observer, seen: DashSet::new(), seen_ids: DashSet::new() }
    }

    fn maybe_report(&self, result: &ResolveResult) {
        // Gate on the same tarball shape `extract_tarball` accepts,
        // other resolution shapes aren't fetched as plain tarballs.
        let Ok((tarball_url, integrity)) = extract_tarball(&result.resolution) else {
            return;
        };
        let Some(name_ver) = result.package.name_ver.as_ref() else {
            return;
        };
        let revision = match &result.resolution {
            pnpm_lockfile::LockfileResolution::Tarball(tarball) => {
                tarball.revision.map(pnpm_lockfile::TarballRevision::get)
            }
            _ => None,
        };
        if !self.seen.insert(pnpm_tarball::package_mem_cache_key(
            tarball_url,
            Some(integrity.integrity()),
            revision.is_some(),
        )) {
            return;
        }
        let id = name_ver.to_string();
        let name = name_ver.name.to_string();
        let version = name_ver.suffix.to_string();
        let integrity = integrity.integrity().to_string();
        self.observer.on_resolved(ResolvedPackageHint {
            integrity: &integrity,
            tarball_url,
            unpacked_size: manifest_unpacked_size(result.package.manifest.as_deref()),
            file_count: manifest_file_count(result.package.manifest.as_deref()),
            revision,
            requires_build: manifest_requires_build(result.package.manifest.as_deref()),
            from_registry: is_registry_resolution(&result.resolved_via),
            identity: crate::ResolvedPackageIdentity { id: &id, name: &name, version: &version },
        });
    }
}

/// Whether `resolved_via` denotes a registry protocol whose `dist.tarball`
/// comes from a packument (and so can point at a split-domain host).
fn is_registry_resolution(resolved_via: &str) -> bool {
    matches!(resolved_via, "npm-registry" | "named-registry" | "jsr-registry")
}

impl Resolver for ObservingResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(async move {
            let result = self.inner.resolve(wanted_dependency, opts).await?;
            if let Some(result_ref) = result.as_ref() {
                if self.seen_ids.insert(result_ref.id.as_str().to_string()) {
                    self.observer.on_resolution_id(result_ref.id.as_str());
                }
                self.maybe_report(result_ref);
            }
            Ok(result)
        })
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        self.inner.resolve_latest(query, opts)
    }

    fn on_reused(&self, result: &ResolveResult) {
        if self.seen_ids.insert(result.id.as_str().to_string()) {
            self.observer.on_resolution_id(result.id.as_str());
        }
        self.inner.on_reused(result);
    }
}
