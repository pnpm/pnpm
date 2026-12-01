//! The runtime a lockfile already records.

use super::{
    NodeResolver,
    NodeResolverError,
};
use crate::{
    normalize_arch::get_normalized_arch,
    parse_node_specifier::parse_node_specifier,
};
use pnpm_lockfile::{
    LockfileResolution,
    PlatformAssetResolution,
    PlatformSelector,
    VariationsResolution,
};
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    ResolveError,
};

impl NodeResolver {
    /// The resolution of the runtime locked at `version`. Its downloads are
    /// read again, from the release channel of `version`, when the lockfile
    /// records them for other platforms.
    pub(super) async fn locked_resolution(
        &self,
        current: &CurrentPkg,
        version: &str,
    ) -> Result<LockfileResolution, ResolveError> {
        if !self.platforms.refreshes("node", version)? {
            return Ok(current.resolution.clone());
        }
        let release_channel = parse_node_specifier(version)
            .map_err(|err| Box::new(NodeResolverError::InvalidReleaseChannel(err)) as ResolveError)?
            .release_channel;
        let mirror = self.mirrors.for_channel(&release_channel);
        let variants = self
            .read_node_assets(&mirror, version, &release_channel)
            .await
            .map_err(|err| Box::new(err) as ResolveError)?;
        Ok(LockfileResolution::Variations(VariationsResolution {
            variants: self.retain_variants(variants),
        }))
    }

    /// `variants` for the `resolve` platforms, whose CPUs are spelled as
    /// nodejs.org names its archives (`armv7l`, and `x86` on Windows).
    pub(super) fn retain_variants(
        &self,
        variants: Vec<PlatformAssetResolution>,
    ) -> Vec<PlatformAssetResolution> {
        self.platforms.retain_named(variants, |platform| PlatformSelector {
            cpu: get_normalized_arch(&platform.os, &platform.cpu, None),
            ..platform.clone()
        })
    }
}

/// Whether a runtime locked at `version` may serve `release_channel`. A
/// version without a channel's prerelease tag cannot be told apart from a
/// release of any channel, so it stays.
pub(super) fn locked_on_release_channel(version: &str, release_channel: &str) -> bool {
    parse_node_specifier(version)
        .is_ok_and(|locked| {
            locked.release_channel == "release" || locked.release_channel == release_channel
        })
}
