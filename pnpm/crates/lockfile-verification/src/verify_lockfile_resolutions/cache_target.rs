use super::VerifyLockfileResolutionsOptions;
use crate::cache::LockfileStat;
use pnpm_resolving_resolver_base::ResolutionVerifier;
use std::{
    path::Path,
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VerificationCacheMode {
    ReadWrite,
    /// Reuse verdicts by content without updating the path index or recording new verdicts.
    ReadOnly,
}

impl VerificationCacheMode {
    pub(super) fn writable<Target>(self, target: Option<Target>) -> Option<Target> {
        match self {
            Self::ReadWrite => target,
            Self::ReadOnly => None,
        }
    }
}

pub(super) fn resolve_cache_target<'a>(
    opts: &'a VerifyLockfileResolutionsOptions<'a>,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    mode: VerificationCacheMode,
) -> Option<(&'a Path, Option<(&'a Path, &'a LockfileStat)>)> {
    // Even a cache hit by hash refreshes the path index when a stat is supplied.
    let stat_source = mode.writable(opts.lockfile_path.zip(opts.lockfile_stat.as_ref()));
    let has_policy_verifiers = !verifiers.is_empty() || opts.exotic_subdeps.is_enforced();
    opts.cache_dir
        .filter(|_| stat_source.is_some() || has_policy_verifiers)
        .map(|cache_dir| (cache_dir, stat_source))
}
