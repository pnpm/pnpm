//! Which upstream alias, if any, lends its credential to a fetch.

use super::{
    PrivateAccessDescriptor,
    ResolvedAlias,
    RouteContext,
};
use pnpr_policy::{
    Action,
    Identity,
};
use pnpr_registry::{
    ConcreteKind,
    Resolved,
};

impl RouteContext {
    /// Whether `identity` may read `package` through the upstream registry:
    /// the upstream's `packages:` namespace claims the name, and a grant lets
    /// the caller read it. A non-package fetch gates at the registry level
    /// only, which alias selection already checked. An upstream with no rules
    /// entry (a programmatically folded one) skips the access check.
    pub(super) fn upstream_admits(
        &self,
        registry: &str,
        identity: &Identity,
        package: Option<&str>,
    ) -> bool {
        let Some(package) = package else {
            return true;
        };
        self.upstream_claims(registry, package)
            && self.upstream_rules
                .get(registry)
                .is_none_or(|rules| rules.access_admits(package, identity))
    }

    /// Whether `identity` may both read `package` through `registry` and have
    /// the origin fetched into the cache when the cache lacks it.
    pub(super) fn upstream_caches(
        &self,
        registry: &str,
        identity: &Identity,
        package: Option<&str>,
    ) -> bool {
        self.upstream_admits(registry, identity, package)
            && package.is_none_or(|package| {
                self.upstream_rules
                    .get(registry)
                    .is_none_or(|rules| rules.permits(package, Action::Cache, identity))
            })
    }

    /// Reuse the cached resolution only if `identity` would *select*
    /// this exact alias for its origin, the first authorized alias
    /// [`Self::select_alias`] returns there, and its credential
    /// still hashes to the same digest. Not merely an alias the
    /// caller is authorized for: with overlapping upstream access
    /// (several aliases on one origin a caller can use), an
    /// authorization-only check could replay a lockfile routed
    /// through a different `/~<name>/` endpoint than this caller
    /// resolves through. A since-removed alias (`find` → `None`) or
    /// a rotated credential also fails closed here.
    pub(super) fn allows_alias(
        &self,
        identity: &Identity,
        (alias, credential_digest): (&str, &str),
        package: Option<&str>,
    ) -> bool {
        self.aliases
            .iter()
            .find(|candidate| candidate.name == alias)
            .is_some_and(|candidate| {
                if candidate.outgrew(package) {
                    return false;
                }
                self.select_alias(identity, &candidate.origin, package)
                    .is_some_and(|selected| {
                        selected.name == alias && selected.credential_digest == credential_digest
                    })
            })
    }

    /// Whether `identity` may reuse what was read through this server's own
    /// endpoint for `upstream`. The endpoint names the upstream, so no alias
    /// is selected, and `read` alone admits the caller to what the cache holds.
    pub(super) fn allows_upstream(
        &self,
        identity: &Identity,
        (upstream, credential_digest): (&str, &str),
        package: Option<&str>,
    ) -> bool {
        self.readable_alias(identity, upstream, package)
            .is_some_and(|alias| {
                alias.credential_digest == credential_digest
                    && (package.is_some() || !alias.rules.refines_access())
            })
    }

    /// The alias of the upstream `registry`, when `identity` may read
    /// `package` through it.
    pub(super) fn readable_alias(
        &self,
        identity: &Identity,
        registry: &str,
        package: Option<&str>,
    ) -> Option<&ResolvedAlias> {
        self.aliases
            .iter()
            .find(|alias| alias.name == registry)
            .filter(|alias| {
                alias.rules.any_access_admits(identity)
                    && self.upstream_admits(registry, identity, package)
            })
    }

    /// The descriptor of a proxied fetch of `url`.
    pub(super) fn proxied_descriptor(
        &self,
        url: &str,
        (alias, credential_digest): (String, String),
        package: Option<&str>,
    ) -> PrivateAccessDescriptor {
        if !self.is_own_url(url) {
            let package = self.alias_package_qualifier(&alias, package);
            return PrivateAccessDescriptor::Alias { alias, credential_digest, package };
        }
        let package = package
            .filter(|_| {
                self.upstream_rules
                    .get(&alias)
                    .is_some_and(pnpr_policy::PackageRules::refines_access)
            })
            .map(str::to_owned);
        PrivateAccessDescriptor::Upstream { upstream: alias, credential_digest, package }
    }

    /// Whether `registry`'s declared namespace claims `package`, resolved in
    /// the ecosystem the upstream serves.
    pub(super) fn upstream_claims(&self, registry: &str, package: &str) -> bool {
        self.registries
            .ecosystem(registry)
            .is_some_and(|ecosystem| {
                self.registries.resolve(registry, ecosystem, package)
                    == Resolved::Concrete { registry, kind: ConcreteKind::Upstream }
            })
    }

    /// The descriptor package qualifier for a fetch from an upstream's origin:
    /// `Some(package)` only when the name steers alias selection, so the cache
    /// descriptor re-checks it on replay. That is when who may select the alias
    /// differs between packages, or when an earlier alias on the same origin
    /// may skip the name (a package-less replay would select that alias).
    /// Other names stay registry-scoped, keeping the common footprint one
    /// descriptor per alias.
    pub(super) fn alias_package_qualifier(
        &self,
        alias: &str,
        package: Option<&str>,
    ) -> Option<String> {
        let package = package?;
        let selected = self.aliases
            .iter()
            .find(|candidate| candidate.name == alias)?;
        (selected.refines_selection() || self.earlier_alias_may_skip(selected, package)).then(
            || package.to_string(),
        )
    }

    /// Whether an alias ahead of `selected` in selection order matches its
    /// origin but does not claim `package`, or admits callers by package.
    fn earlier_alias_may_skip(&self, selected: &ResolvedAlias, package: &str) -> bool {
        self.aliases
            .iter()
            .take_while(|candidate| candidate.name != selected.name)
            .any(|candidate| {
                selected.origin.starts_with(&candidate.origin)
                    && (candidate.refines_selection()
                        || !self.upstream_claims(&candidate.name, package))
            })
    }

    pub(super) fn select_alias(
        &self,
        identity: &Identity,
        fetch: &str,
        package: Option<&str>,
    ) -> Option<&ResolvedAlias> {
        self.aliases
            .iter()
            .find(|alias| {
                !alias.headers.is_empty()
                    && fetch.starts_with(&alias.origin)
                    && alias.admits(identity)
                    && self.upstream_caches(&alias.name, identity, package)
            })
    }
}
