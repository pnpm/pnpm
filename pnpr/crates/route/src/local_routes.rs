use super::{
    RouteContext,
    url_credentials::addressed_registry_segment,
};
use pnpm_network::nerf_dart;
use pnpr_policy::Identity;
use pnpr_registry::{
    ConcreteKind,
    Ecosystem,
    Resolved,
};

impl RouteContext {
    /// Whether a fetch addresses this server's configured public URL.
    #[must_use]
    pub(super) fn is_own_url(&self, url: &str) -> bool {
        self.hosted_origin
            .as_ref()
            .is_some_and(|origin| nerf_dart(url).starts_with(origin))
    }

    pub(super) fn resolve_own_origin<'a>(
        &'a self,
        fetch: &str,
        hosted: &str,
        package: &str,
    ) -> Resolved<'a> {
        let base = hosted.trim_end_matches('/');
        for ecosystem in Ecosystem::all() {
            let endpoint = format!("{base}{}/", ecosystem.base_path());
            if let Some(registry) = addressed_registry_segment(fetch, &endpoint) {
                let decoded = pnpm_network::percent_decode_str(registry);
                return self.registries.resolve(&decoded, ecosystem, package);
            }
            if fetch.starts_with(&endpoint) {
                return self.registries.resolve_default(ecosystem, package);
            }
        }
        self.registries.resolve_default(Ecosystem::Npm, package)
    }

    /// Whether `url` targets a package on this server's own origin that
    /// `identity` is not permitted to read, so `metadata_scope` must not
    /// consult or fall back to the shared public mirror.
    pub(super) fn is_denied_own_package(
        &self,
        identity: &Identity,
        url: &str,
        package: Option<&str>,
    ) -> bool {
        let Some(package) = package else {
            return false;
        };
        let fetch = nerf_dart(url);
        let Some(hosted) = self.hosted_origin.as_deref() else {
            return false;
        };
        if !fetch.starts_with(hosted) {
            return false;
        }
        match self.resolve_own_origin(&fetch, hosted, package) {
            Resolved::Concrete {
                registry,
                kind: ConcreteKind::Hosted,
            } => self.hosted_rules
                .get(registry)
                .is_some_and(|rules| !rules.access_admits(package, identity)),
            Resolved::Concrete {
                registry,
                kind: ConcreteKind::Upstream,
            } => {
                let has_alias = self.aliases
                    .iter()
                    .any(|alias| alias.name == registry);
                has_alias
                    && self
                        .authorized_alias(identity, registry)
                        .is_none_or(|alias| {
                            !self.upstream_admits(&alias.name, identity, Some(package))
                        })
            }
            Resolved::Unclaimed | Resolved::UnknownRegistry => true,
        }
    }

    #[cfg(test)]
    pub(super) fn local_package(&self, url: &str) -> Option<String> {
        self.local_package_candidates(url)
            .into_iter()
            .next()
    }

    pub(super) fn local_package_candidates(&self, url: &str) -> Vec<String> {
        let Some(url) = url.split(['?', '#']).next() else {
            return Vec::new();
        };
        let fetch = nerf_dart(&format!("{url}/"));
        let Some(hosted) = self.hosted_origin.as_deref() else {
            return Vec::new();
        };
        let Some(tail) = fetch.strip_prefix(hosted) else {
            return Vec::new();
        };
        let Some((ecosystem, path)) = tail.split_once('/') else {
            return Vec::new();
        };
        if ecosystem == "maven" {
            return self.maven_local_package_candidates(&fetch, hosted, path);
        }
        if ecosystem != "npm" {
            return index_package(ecosystem, path).into_iter().collect();
        }
        npm_local_package(path).into_iter().collect()
    }

    fn maven_local_package_candidates(&self, fetch: &str, hosted: &str, path: &str) -> Vec<String> {
        let Some(stripped) = (if path.starts_with('~') {
            path.split_once('/').map(|(_, rest)| rest)
        } else {
            Some(path)
        }) else {
            return Vec::new();
        };
        let Some((primary, fallback)) = maven_package_candidates(stripped.trim_end_matches('/'))
        else {
            return Vec::new();
        };
        let Some(fallback) = fallback else {
            return vec![primary];
        };
        let primary_resolved = self.resolve_own_origin(fetch, hosted, &primary);
        let fallback_resolved = self.resolve_own_origin(fetch, hosted, &fallback);
        let prefer_fallback = matches!(
            (&primary_resolved, &fallback_resolved),
            (Resolved::Unclaimed | Resolved::UnknownRegistry, Resolved::Concrete { .. },)
                | (
                    Resolved::Concrete { kind: ConcreteKind::Upstream, .. },
                    Resolved::Concrete { kind: ConcreteKind::Hosted, .. },
                ),
        );
        if prefer_fallback { vec![fallback, primary] } else { vec![primary, fallback] }
    }
}

fn npm_local_package(path: &str) -> Option<String> {
    let decoded = pnpm_network::percent_decode_str(path);
    let mut segments = decoded.split('/');
    let mut first = segments.next()?;
    if first.starts_with('~') {
        first = segments.next()?;
    }
    let identifier = if first.starts_with('@') {
        format!("{first}/{}", segments.next()?)
    } else if !first.is_empty() && first != "-" {
        first.to_string()
    } else {
        return None;
    };
    Some(
        split_package_identifier(&identifier)
            .map(|(name, _)| name.to_string())
            .unwrap_or_else(|| identifier.clone()),
    )
}

fn index_package(ecosystem: &str, path: &str) -> Option<String> {
    let path = if path.starts_with('~') { path.split_once('/')?.1 } else { path };
    let trimmed = path.trim_end_matches('/');
    let (endpoint, rest) = trimmed.split_once('/')?;
    let (ecosystem, raw_name) = match (ecosystem, endpoint) {
        ("cargo", "index") => (Ecosystem::Cargo, rest.rsplit('/').next()?),
        ("pypi", "simple" | "files") => (Ecosystem::Pypi, rest.split('/').next()?),
        _ => return None,
    };
    let name = pnpm_network::percent_decode_str(raw_name);
    pnpr_package_name::CanonicalPackageName::parse(&name, ecosystem)
        .ok()
        .map(|package| package.as_str().to_owned())
}

fn maven_package_candidates(path: &str) -> Option<(String, Option<String>)> {
    let segments: Vec<String> = path
        .split('/')
        .map(pnpm_network::percent_decode_str)
        .collect();
    let last = segments.last()?.as_str();
    let is_metadata = last == "maven-metadata.xml"
        || last
            .strip_prefix("maven-metadata.xml.")
            .is_some_and(|ext| matches!(ext, "md5" | "sha1" | "sha256" | "sha512"));
    if !is_metadata {
        return Some((canonical_maven_at(&segments, segments.len().checked_sub(3)?)?, None));
    }
    let parent = segments.get(segments.len().checked_sub(2)?)?;
    if segments.len() >= 4 && parent.ends_with("-SNAPSHOT") {
        let primary = canonical_maven_at(&segments, segments.len().checked_sub(3)?);
        let fallback = canonical_maven_at(&segments, segments.len().checked_sub(2)?);
        return match (primary, fallback) {
            (Some(prim), alt) => Some((prim, alt)),
            (None, Some(alt)) => Some((alt, None)),
            (None, None) => None,
        };
    }
    Some((canonical_maven_at(&segments, segments.len().checked_sub(2)?)?, None))
}

fn canonical_maven_at(segments: &[String], artifact_index: usize) -> Option<String> {
    if artifact_index == 0 {
        return None;
    }
    let group_id = segments[..artifact_index].join(".");
    let artifact_id = &segments[artifact_index];
    let coordinate = format!("{group_id}/{artifact_id}");
    pnpr_package_name::CanonicalPackageName::parse(&coordinate, Ecosystem::Maven)
        .ok()
        .map(|package| package.as_str().to_owned())
}

/// Split `<name>@<version>` into its parts. A package name holds `@` only as
/// its scope prefix, so the version follows the last `@` past the first byte.
#[must_use]
pub fn split_package_identifier(identifier: &str) -> Option<(&str, &str)> {
    let at = identifier
        .rfind('@')
        .filter(|at| *at > 0)?;
    let (name, version) = (&identifier[..at], &identifier[at + 1..]);
    (!version.is_empty() && !name.ends_with('/')).then_some((name, version))
}

#[cfg(test)]
mod tests;
