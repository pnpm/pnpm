use super::{
    Footprint,
    LocalFetch,
    PrivateAccessDescriptor,
    ResolvedAlias,
    RouteClass,
    RouteContext,
    headers_credential_digest,
    url_credentials::{
        nerf_prefix,
        scheme_of,
    },
};
use pnpm_network::{
    AddressGuard,
    LocalResponse,
    MetadataCacheScope,
    UpstreamRouteHook,
};
use pnpr_config::UpstreamConfig;
use pnpr_policy::Identity;
use reqwest::header::AUTHORIZATION;
use std::{
    fmt,
    sync::{
        Arc,
        Mutex,
    },
};

/// The [`UpstreamRouteHook`] pnpr installs on a resolve's
/// [`AuthHeaders`](pnpm_network::AuthHeaders). Every metadata/tarball
/// fetch routes through [`UpstreamRouteHook::authorize`], which classifies
/// the route, records it into the shared [`Footprint`], and returns the
/// pnpr-managed credential (never a client-forwarded one).
pub struct RouteHook {
    pub(super) context: Arc<RouteContext>,
    pub(super) identity: Identity,
    pub(super) footprint: Arc<Mutex<Footprint>>,
    /// HMAC secret keying the per-descriptor metadata namespace
    /// ([`MetadataCacheScope::Private`]); the same server secret the
    /// resolution cache keys private footprints with.
    pub(super) secret: Arc<[u8]>,
    local_fetch: Option<Arc<LocalFetch>>,
}

impl fmt::Debug for RouteHook {
    /// Redacts `Self::secret`, the descriptor-HMAC key must never reach a
    /// log line or panic dump, or the private namespace becomes correlatable.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteHook")
            .field("context", &self.context)
            .field("identity", &self.identity)
            .field("footprint", &self.footprint)
            .field("secret", &"<redacted>")
            .field("local_fetch", &self.local_fetch.is_some())
            .finish()
    }
}

impl RouteHook {
    #[must_use]
    pub fn new(
        context: Arc<RouteContext>,
        identity: Identity,
        footprint: Arc<Mutex<Footprint>>,
        secret: Arc<[u8]>,
    ) -> Self {
        Self { context, identity, footprint, secret, local_fetch: None }
    }
}

impl RouteHook {
    #[must_use]
    pub fn with_local_fetch(mut self, fetch: Arc<LocalFetch>) -> Self {
        self.local_fetch = Some(fetch);
        self
    }
}

impl UpstreamRouteHook for RouteHook {
    fn fetch_local(&self, url: &str, headers: reqwest::header::HeaderMap) -> Option<LocalResponse> {
        if !self.context.allows_fetch(url) || !self.context.is_own_url(url) {
            return None;
        }
        self.local_fetch.as_ref()?(url, headers)
    }

    fn authorize(&self, url: &str, package: Option<&str>) -> Option<String> {
        self.request_headers(url, package)
            .get(AUTHORIZATION)?
            .to_str()
            .ok()
            .map(str::to_owned)
    }

    fn request_headers(&self, url: &str, package: Option<&str>) -> reqwest::header::HeaderMap {
        let candidates = candidate_packages(&self.context, url, package);
        let mut out = reqwest::header::HeaderMap::new();
        for candidate in &candidates {
            let headers = self.request_headers_for_candidate(url, candidate.as_deref());
            if out.is_empty() && !headers.is_empty() {
                out = headers;
            }
        }
        out
    }

    fn allows_fetch(&self, url: &str) -> bool {
        self.context.allows_fetch(url)
    }

    fn connect_guard(&self) -> Option<AddressGuard> {
        let context = Arc::clone(&self.context);
        Some(Arc::new(move |host, address| context.allows_address(host, address)))
    }

    fn metadata_scope(&self, url: &str, package: Option<&str>) -> MetadataCacheScope {
        let candidates = candidate_packages(&self.context, url, package);
        let mut private_ids = Vec::new();
        for candidate in &candidates {
            if let MetadataCacheScope::Private { descriptor_id } =
                self.candidate_metadata_scope(url, candidate.as_deref())
                && !private_ids.contains(&descriptor_id)
            {
                private_ids.push(descriptor_id);
            }
        }
        match private_ids.len() {
            0 => MetadataCacheScope::Public,
            1 => MetadataCacheScope::Private { descriptor_id: private_ids.remove(0) },
            _ => {
                private_ids.sort();
                MetadataCacheScope::Private {
                    descriptor_id: super::footprint::combined_digest_id(&private_ids, &self.secret),
                }
            }
        }
    }
}

fn candidate_packages(
    context: &RouteContext,
    url: &str,
    package: Option<&str>,
) -> Vec<Option<String>> {
    let local = context.local_package_candidates(url);
    if local.is_empty() {
        vec![package.map(str::to_owned)]
    } else {
        local.into_iter().map(Some).collect()
    }
}

impl RouteHook {
    fn request_headers_for_candidate(
        &self,
        url: &str,
        package: Option<&str>,
    ) -> reqwest::header::HeaderMap {
        match self.context.classify(&self.identity, url, package) {
            RouteClass::Public => reqwest::header::HeaderMap::new(),
            RouteClass::Hosted { policy_id } => {
                self.record(PrivateAccessDescriptor::Hosted { policy_id });
                reqwest::header::HeaderMap::new()
            }
            RouteClass::Proxied { alias, credential_digest } => {
                let upstream = self.context.aliases
                    .iter()
                    .find(|candidate| candidate.name == alias);
                self.record(self.context.proxied_descriptor(
                    url,
                    (alias, credential_digest),
                    package,
                ));
                upstream
                    .filter(|_| !self.context.is_own_url(url))
                    .map(|candidate| candidate.headers.clone())
                    .unwrap_or_default()
            }
        }
    }

    fn candidate_metadata_scope(&self, url: &str, package: Option<&str>) -> MetadataCacheScope {
        match self.context.classify(&self.identity, url, package) {
            RouteClass::Public => {
                if self.context.is_denied_own_package(&self.identity, url, package) {
                    MetadataCacheScope::Private {
                        descriptor_id: super::footprint::denied_digest_id(
                            &self.identity,
                            url,
                            package,
                            &self.secret,
                        ),
                    }
                } else {
                    MetadataCacheScope::Public
                }
            }
            RouteClass::Hosted { policy_id } => MetadataCacheScope::Private {
                descriptor_id: PrivateAccessDescriptor::Hosted { policy_id }.digest_id(
                    &self.secret,
                ),
            },
            RouteClass::Proxied { alias, credential_digest } => MetadataCacheScope::Private {
                descriptor_id: self.context
                    .proxied_descriptor(url, (alias, credential_digest), package)
                    .digest_id(&self.secret),
            },
        }
    }
}

impl RouteHook {
    pub(super) fn record(&self, descriptor: PrivateAccessDescriptor) {
        self.footprint
            .lock()
            .expect("footprint poisoned")
            .add(descriptor);
    }
}

impl ResolvedAlias {
    /// Resolve upstream access and credential state for route classification.
    pub(super) fn from_upstream(name: String, upstream: &UpstreamConfig) -> Option<Self> {
        Some(Self {
            name,
            credential_digest: headers_credential_digest(&upstream.headers),
            registry: upstream.url.clone(),
            origin: nerf_prefix(&upstream.url)?,
            scheme: scheme_of(&upstream.url)?.to_string(),
            headers: if upstream.public {
                reqwest::header::HeaderMap::new()
            } else {
                upstream.headers.clone()
            },
            rules: upstream.rules.clone(),
        })
    }

    /// Whether a descriptor recorded for `package` can no longer be checked:
    /// one without a package was recorded while the grants treated every
    /// package alike, and once they differ it names no package to check.
    pub(super) fn outgrew(&self, package: Option<&str>) -> bool {
        package.is_none() && self.refines_selection()
    }

    /// Whether the grants that decide who may select this alias differ
    /// between packages.
    pub(super) fn refines_selection(&self) -> bool {
        self.rules.refines_access() || self.rules.refines_action(pnpr_policy::Action::Cache)
    }

    /// Whether `identity` may select this alias: it may read something
    /// through the upstream and have the origin fetched. A fetch through an
    /// alias always reaches the origin, so `read` alone does not select one.
    pub(super) fn admits(&self, identity: &Identity) -> bool {
        self.rules.any_access_admits(identity)
            && self.rules.any_admits(pnpr_policy::Action::Cache, identity)
    }
}
